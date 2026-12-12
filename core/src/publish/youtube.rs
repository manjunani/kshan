//! YouTube resumable upload (R-013).
//!
//! 1. POST `<upload>?uploadType=resumable&part=snippet,status` with the metadata
//!    -> `Location` session URI (saved in the queue so it survives a restart).
//! 2. PUT chunks (multiples of 256 KiB) with `Content-Range: bytes a-b/total`; 308 = continue,
//!    200/201 = done with the video resource.
//! 3. After a dropped request (or on resume) PUT an empty body with `Content-Range: bytes */total`;
//!    the 308 `Range: bytes=0-N` header gives the confirmed offset N+1.

use super::http::{with_query, Body, Http};
use super::{stopped, upload_err, PublishPlatform, Published, UploadObserver};
use crate::error::{CamError, Result};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Duration;

const P: PublishPlatform = PublishPlatform::YouTube;
const MAX_RETRIES: u32 = 8;

pub struct VideoMeta<'a> {
    pub title: &'a str,
    pub description: &'a str,
    pub privacy: &'a str,
}

pub struct YouTubeClient<'a> {
    pub http: &'a Http,
    /// e.g. https://www.googleapis.com/upload/youtube/v3/videos
    pub upload_url: &'a str,
    pub token: &'a str,
    pub chunk: usize,
    pub retry_delay: Duration,
}

/// Where an interrupted upload stands, from the server's point of view.
enum Status {
    Offset(u64),
    Done(Published),
}

fn published(v: &serde_json::Value) -> Result<Published> {
    let id = v["id"]
        .as_str()
        .ok_or_else(|| upload_err(P, format!("no video id in response: {v}")))?;
    Ok(Published { remote_id: id.into(), url: format!("https://youtu.be/{id}") })
}

fn range_end(range: Option<&str>) -> Option<u64> {
    // "bytes=0-12345"
    range?.trim().strip_prefix("bytes=")?.split('-').nth(1)?.trim().parse().ok()
}

impl<'a> YouTubeClient<'a> {
    fn auth(&self) -> (&'static str, String) {
        ("Authorization", format!("Bearer {}", self.token))
    }

    /// Starts a resumable session; returns the session URI.
    pub fn start_session(&self, meta: &VideoMeta, total: u64) -> Result<String> {
        let url = with_query(self.upload_url, &[("uploadType", "resumable"), ("part", "snippet,status")])?;
        let body = serde_json::json!({
            "snippet": { "title": meta.title, "description": meta.description, "categoryId": "22" },
            "status": { "privacyStatus": meta.privacy, "selfDeclaredMadeForKids": false },
        });
        let r = self.http.send(
            "POST",
            &url,
            &[
                self.auth(),
                ("X-Upload-Content-Type", "video/*".into()),
                ("X-Upload-Content-Length", total.to_string()),
            ],
            Body::Json(body),
        )?;
        if !r.ok() {
            return Err(upload_err(P, format!("starting upload returned {}: {}", r.status, r.text())));
        }
        r.header("Location")
            .map(String::from)
            .ok_or_else(|| upload_err(P, "no session URI in response"))
    }

    /// Asks the server how many bytes it has.
    fn query(&self, session: &str, total: u64) -> Result<Status> {
        let r = self.http.send(
            "PUT",
            session,
            &[self.auth(), ("Content-Range", format!("bytes */{total}"))],
            Body::Raw { content_type: "video/*".into(), bytes: Vec::new() },
        )?;
        match r.status {
            200 | 201 => Ok(Status::Done(published(&r.json()?)?)),
            308 => Ok(Status::Offset(range_end(r.header("Range")).map(|e| e + 1).unwrap_or(0))),
            404 | 410 => Err(upload_err(P, "upload session expired")),
            s => Err(CamError::Network { msg: format!("status query returned {s}") }),
        }
    }

    /// Uploads `path` into `session`. With `resume`, asks the server for its offset first.
    pub fn upload(
        &self,
        session: &str,
        path: &Path,
        resume: bool,
        obs: &dyn UploadObserver,
    ) -> Result<Published> {
        let mut file = std::fs::File::open(path)?;
        let total = file.metadata()?.len();
        let mut retries = 0u32;
        let mut need_query = resume;
        let mut offset = 0u64;
        let mut buf = vec![0u8; self.chunk.max(256 * 1024)];
        loop {
            if obs.should_stop() {
                return Err(stopped(P));
            }
            if need_query {
                match self.query(session, total) {
                    Ok(Status::Done(p)) => {
                        obs.progress(total, total);
                        return Ok(p);
                    }
                    Ok(Status::Offset(o)) => {
                        offset = o;
                        need_query = false;
                        obs.progress(offset, total);
                    }
                    Err(e @ CamError::Network { .. }) => {
                        self.backoff(&mut retries, e)?;
                        continue;
                    }
                    Err(e) => return Err(e),
                }
            }
            let len = ((total - offset) as usize).min(buf.len());
            file.seek(SeekFrom::Start(offset))?;
            file.read_exact(&mut buf[..len])?;
            let range = if total == 0 {
                "bytes */0".to_string()
            } else {
                format!("bytes {}-{}/{}", offset, offset + len as u64 - 1, total)
            };
            let res = self.http.send(
                "PUT",
                session,
                &[self.auth(), ("Content-Range", range)],
                Body::Raw { content_type: "video/*".into(), bytes: buf[..len].to_vec() },
            );
            match res {
                Ok(r) if r.status == 200 || r.status == 201 => {
                    obs.progress(total, total);
                    return published(&r.json()?);
                }
                Ok(r) if r.status == 308 => {
                    retries = 0;
                    offset = range_end(r.header("Range")).map(|e| e + 1).unwrap_or(0);
                    obs.progress(offset, total);
                }
                Ok(r) if r.status >= 500 => {
                    self.backoff(&mut retries, upload_err(P, format!("server returned {}", r.status)))?;
                    need_query = true;
                }
                Ok(r) if r.status == 404 || r.status == 410 => {
                    return Err(upload_err(P, "upload session expired"));
                }
                Ok(r) => {
                    return Err(upload_err(P, format!("upload returned {}: {}", r.status, r.text())));
                }
                Err(e) => {
                    // Dropped connection: ask the server what it got, then continue from there.
                    self.backoff(&mut retries, e)?;
                    need_query = true;
                }
            }
        }
    }

    fn backoff(&self, retries: &mut u32, e: CamError) -> Result<()> {
        *retries += 1;
        if *retries > MAX_RETRIES {
            return Err(e);
        }
        log::warn!("youtube upload: {e}; retry {retries}");
        std::thread::sleep(self.retry_delay * 2u32.pow((*retries - 1).min(5)));
        Ok(())
    }
}

/// Full upload with saved state: `state` may hold `{"session_uri": ...}` from an earlier run.
pub fn publish(
    http: &Http,
    upload_url: &str,
    token: &str,
    chunk: usize,
    retry_delay: Duration,
    path: &Path,
    meta: &VideoMeta,
    state: &serde_json::Value,
    obs: &dyn UploadObserver,
) -> Result<Published> {
    let client = YouTubeClient { http, upload_url, token, chunk, retry_delay };
    let total = std::fs::metadata(path)?.len();
    if let Some(session) = state["session_uri"].as_str() {
        match client.upload(session, path, true, obs) {
            Err(CamError::Upload { msg, .. }) if msg == "upload session expired" => {
                log::warn!("youtube session expired; starting a new one");
            }
            other => return other,
        }
    }
    let session = client.start_session(meta, total)?;
    obs.save_state(&serde_json::json!({ "session_uri": session }));
    client.upload(&session, path, false, obs)
}
