//! X post with video (R-015), chunked media upload v2.
//!
//! 1. POST `/2/media/upload/initialize` {media_type, total_bytes, media_category: tweet_video} -> data.id
//! 2. POST `/2/media/upload/<id>/append` multipart (segment_index, media), segments <= 4 MiB
//! 3. POST `/2/media/upload/<id>/finalize` -> data.processing_info
//! 4. Poll GET `/2/media/upload?command=STATUS&media_id=<id>` until state = succeeded
//! 5. POST `/2/tweets` {text, media: {media_ids: [id]}}
//!
//! Saved state `{media_id, next_segment, finalized}` lets an interrupted upload continue.

use super::http::{multipart, with_query, Body, Http, Resp};
use super::{stopped, upload_err, PublishPlatform, Published, UploadObserver};
use crate::error::Result;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Duration;

const P: PublishPlatform = PublishPlatform::X;

pub struct XClient<'a> {
    pub http: &'a Http,
    /// e.g. https://api.x.com
    pub api: &'a str,
    pub token: &'a str,
    pub chunk: usize,
    pub poll_interval: Duration,
    pub max_polls: u32,
    pub retry_delay: Duration,
}

impl<'a> XClient<'a> {
    fn u(&self, path: &str) -> String {
        format!("{}{}", self.api.trim_end_matches('/'), path)
    }
    fn bearer(&self) -> (&'static str, String) {
        ("Authorization", format!("Bearer {}", self.token))
    }
    fn check(&self, r: &Resp, what: &str) -> Result<serde_json::Value> {
        if !r.ok() {
            return Err(upload_err(P, format!("{what} returned {}: {}", r.status, r.text())));
        }
        r.json()
    }

    pub fn initialize(&self, total: u64) -> Result<String> {
        let body = serde_json::json!({
            "media_type": "video/mp4",
            "total_bytes": total,
            "media_category": "tweet_video",
        });
        let r = self.http.send("POST", &self.u("/2/media/upload/initialize"), &[self.bearer()], Body::Json(body))?;
        let v = self.check(&r, "media initialize")?;
        v["data"]["id"]
            .as_str()
            .map(String::from)
            .ok_or_else(|| upload_err(P, format!("no media id: {v}")))
    }

    pub fn append(&self, id: &str, index: u64, data: &[u8]) -> Result<Resp> {
        let idx = index.to_string();
        let body = multipart(&[("segment_index", &idx)], &[("media", "blob", "application/octet-stream", data)]);
        self.http.send("POST", &self.u(&format!("/2/media/upload/{id}/append")), &[self.bearer()], body)
    }

    pub fn finalize(&self, id: &str) -> Result<serde_json::Value> {
        let r = self.http.send(
            "POST",
            &self.u(&format!("/2/media/upload/{id}/finalize")),
            &[self.bearer()],
            Body::Empty,
        )?;
        self.check(&r, "media finalize")
    }

    pub fn wait_processed(&self, id: &str, mut info: serde_json::Value, obs: &dyn UploadObserver) -> Result<()> {
        for _ in 0..self.max_polls.max(1) {
            if obs.should_stop() {
                return Err(stopped(P));
            }
            match info["state"].as_str() {
                None | Some("succeeded") => return Ok(()),
                Some("failed") => {
                    return Err(upload_err(P, format!("X could not process the video: {}", info["error"])))
                }
                _ => {}
            }
            let wait = Duration::from_secs(info["check_after_secs"].as_u64().unwrap_or(0));
            std::thread::sleep(self.poll_interval.max(wait.min(Duration::from_secs(60))));
            let url = with_query(&self.u("/2/media/upload"), &[("command", "STATUS"), ("media_id", id)])?;
            let r = self.http.send("GET", &url, &[self.bearer()], Body::Empty)?;
            let v = self.check(&r, "media status")?;
            info = v["data"]["processing_info"].clone();
        }
        Err(upload_err(P, "timed out waiting for X media processing"))
    }

    pub fn post(&self, text: &str, media_id: &str) -> Result<String> {
        let body = serde_json::json!({ "text": text, "media": { "media_ids": [media_id] } });
        let r = self.http.send("POST", &self.u("/2/tweets"), &[self.bearer()], Body::Json(body))?;
        let v = self.check(&r, "create post")?;
        v["data"]["id"]
            .as_str()
            .map(String::from)
            .ok_or_else(|| upload_err(P, format!("no post id: {v}")))
    }

    /// Sends segments from `first` on; saves progress after each one.
    fn append_all(&self, id: &str, path: &Path, first: u64, obs: &dyn UploadObserver) -> Result<()> {
        let mut file = std::fs::File::open(path)?;
        let total = file.metadata()?.len();
        let chunk = self.chunk.max(1) as u64;
        let segments = total.div_ceil(chunk);
        let mut buf = vec![0u8; chunk as usize];
        for seg in first..segments {
            if obs.should_stop() {
                return Err(stopped(P));
            }
            let off = seg * chunk;
            let len = (total - off).min(chunk) as usize;
            file.seek(SeekFrom::Start(off))?;
            file.read_exact(&mut buf[..len])?;
            let mut tries = 0;
            loop {
                tries += 1;
                match self.append(id, seg, &buf[..len]) {
                    Ok(r) if r.ok() => break,
                    Ok(r) if r.status < 500 => {
                        return Err(upload_err(P, format!("media append returned {}: {}", r.status, r.text())))
                    }
                    Ok(r) if tries > 5 => return Err(upload_err(P, format!("media append returned {}", r.status))),
                    Err(e) if tries > 5 => return Err(e),
                    _ => std::thread::sleep(self.retry_delay * tries),
                }
            }
            obs.save_state(&serde_json::json!({ "media_id": id, "next_segment": seg + 1 }));
            obs.progress(off + len as u64, total);
        }
        Ok(())
    }
}

/// Full publish with saved state.
pub fn publish(
    client: &XClient,
    path: &Path,
    text: &str,
    state: &serde_json::Value,
    obs: &dyn UploadObserver,
) -> Result<Published> {
    let total = std::fs::metadata(path)?.len();
    let mut resumed = false;
    let media_id = match state["media_id"].as_str() {
        Some(id) => {
            resumed = true;
            id.to_string()
        }
        None => String::new(),
    };
    let media_id = if resumed && !state["finalized"].as_bool().unwrap_or(false) {
        let next = state["next_segment"].as_u64().unwrap_or(0);
        match client.append_all(&media_id, path, next, obs) {
            Ok(()) => media_id,
            Err(e) if super::is_stopped(&e) => return Err(e),
            Err(e) => {
                // The media id may have expired: start a fresh upload.
                log::warn!("x resume failed ({e}); restarting upload");
                let id = client.initialize(total)?;
                obs.save_state(&serde_json::json!({ "media_id": id, "next_segment": 0 }));
                client.append_all(&id, path, 0, obs)?;
                id
            }
        }
    } else if resumed {
        media_id
    } else {
        let id = client.initialize(total)?;
        obs.save_state(&serde_json::json!({ "media_id": id, "next_segment": 0 }));
        client.append_all(&id, path, 0, obs)?;
        id
    };
    obs.processing();
    let fin = client.finalize(&media_id);
    let info = match fin {
        Ok(v) => v["data"]["processing_info"].clone(),
        // Already finalized on an earlier run: go straight to status polling.
        Err(e) if state["finalized"].as_bool().unwrap_or(false) => {
            log::info!("x finalize again: {e}");
            serde_json::json!({ "state": "pending" })
        }
        Err(e) => return Err(e),
    };
    obs.save_state(&serde_json::json!({ "media_id": media_id, "finalized": true }));
    client.wait_processed(&media_id, info, obs)?;
    let post_id = client.post(text, &media_id)?;
    Ok(Published { url: format!("https://x.com/i/web/status/{post_id}"), remote_id: post_id })
}
