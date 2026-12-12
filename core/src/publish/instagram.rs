//! Instagram Reels publishing (R-014, R-071), resumable upload flow through Facebook Login for
//! Business (the resumable upload is only available to such apps). `<graph>` is graph.facebook.com.
//!
//! 0. GET `<graph>/<ver>/me/accounts?fields=name,instagram_business_account` -> IG user id
//!    (done once at sign-in and saved; again here only when none is saved).
//! 1. POST `<graph>/<ver>/<ig-user-id>/media` {media_type: REELS, upload_type: resumable, caption}
//!    -> {id, uri} (container id saved in the queue).
//! 2. POST the file to `<rupload>/ig-api-upload/<ver>/<container-id>` with headers
//!    `Authorization: OAuth <token>`, `offset`, `file_size`. On resume the offset comes from
//!    `video_status.uploading_phase.bytes_transferred`.
//! 3. Poll GET `<graph>/<ver>/<container-id>?fields=status_code` until FINISHED (ERROR/EXPIRED fail).
//! 4. POST `<graph>/<ver>/<ig-user-id>/media_publish` {creation_id}.

use super::http::{with_query, Body, Http};
use super::{stopped, upload_err, PublishPlatform, Published, UploadObserver};
use crate::error::Result;
use std::path::Path;
use std::time::Duration;

const P: PublishPlatform = PublishPlatform::Instagram;

pub struct InstagramClient<'a> {
    pub http: &'a Http,
    pub graph: &'a str,
    pub rupload: &'a str,
    pub version: &'a str,
    pub token: &'a str,
    pub poll_interval: Duration,
    pub max_polls: u32,
    pub retry_delay: Duration,
}

impl<'a> InstagramClient<'a> {
    fn g(&self, path: &str) -> String {
        format!("{}/{}/{}", self.graph.trim_end_matches('/'), self.version, path)
    }
    fn bearer(&self) -> (&'static str, String) {
        ("Authorization", format!("Bearer {}", self.token))
    }
    fn check(&self, r: &super::http::Resp, what: &str) -> Result<serde_json::Value> {
        if !r.ok() {
            return Err(upload_err(P, format!("{what} returned {}: {}", r.status, r.text())));
        }
        r.json()
    }

    /// The Instagram business account id linked to one of the user's Facebook Pages
    /// (`GET /me/accounts?fields=instagram_business_account`, first Page that has one).
    pub fn user_id(&self) -> Result<String> {
        let url = with_query(&self.g("me/accounts"), &[("fields", "name,instagram_business_account")])?;
        let r = self.http.send("GET", &url, &[self.bearer()], Body::Empty)?;
        let v = self.check(&r, "me/accounts")?;
        v["data"]
            .as_array()
            .into_iter()
            .flatten()
            .find_map(|page| {
                let id = &page["instagram_business_account"]["id"];
                id.as_str().map(String::from).or_else(|| id.as_u64().map(|n| n.to_string()))
            })
            .ok_or_else(|| {
                upload_err(
                    P,
                    "no Instagram professional account is linked to a Facebook Page you manage; link one in Instagram settings and sign in again",
                )
            })
    }

    pub fn create_container(&self, user_id: &str, caption: &str) -> Result<String> {
        let body = serde_json::json!({
            "media_type": "REELS",
            "upload_type": "resumable",
            "caption": caption,
        });
        // The docs put upload_type in the query string; it is sent in the body as well.
        let url = with_query(&self.g(&format!("{user_id}/media")), &[("upload_type", "resumable")])?;
        let r = self.http.send("POST", &url, &[self.bearer()], Body::Json(body))?;
        let v = self.check(&r, "create container")?;
        v["id"].as_str().map(String::from).ok_or_else(|| upload_err(P, "no container id"))
    }

    fn container_status(&self, id: &str) -> Result<serde_json::Value> {
        let url = with_query(&self.g(id), &[("fields", "status_code,video_status")])?;
        let r = self.http.send("GET", &url, &[self.bearer()], Body::Empty)?;
        self.check(&r, "container status")
    }

    /// Bytes the server already has for this container (0 when unknown).
    fn uploaded_bytes(&self, id: &str) -> Result<u64> {
        let v = self.container_status(id)?;
        Ok(v["video_status"]["uploading_phase"]["bytes_transferred"].as_u64().unwrap_or(0))
    }

    pub fn upload_file(&self, id: &str, path: &Path, resume: bool, obs: &dyn UploadObserver) -> Result<()> {
        let total = std::fs::metadata(path)?.len();
        let url = format!("{}/ig-api-upload/{}/{}", self.rupload.trim_end_matches('/'), self.version, id);
        let mut offset = if resume { self.uploaded_bytes(id)?.min(total) } else { 0 };
        let mut retries = 0;
        loop {
            if obs.should_stop() {
                return Err(stopped(P));
            }
            obs.progress(offset, total);
            let res = self.http.send(
                "POST",
                &url,
                &[
                    ("Authorization", format!("OAuth {}", self.token)),
                    ("offset", offset.to_string()),
                    ("file_size", total.to_string()),
                ],
                Body::File {
                    content_type: "application/octet-stream".into(),
                    path: path.to_path_buf(),
                    offset,
                    len: total - offset,
                },
            );
            match res {
                Ok(r) if r.ok() => {
                    obs.progress(total, total);
                    return Ok(());
                }
                Ok(r) if r.status < 500 => {
                    return Err(upload_err(P, format!("upload returned {}: {}", r.status, r.text())));
                }
                other => {
                    retries += 1;
                    if retries > 5 {
                        return Err(match other {
                            Err(e) => e,
                            Ok(r) => upload_err(P, format!("upload returned {}", r.status)),
                        });
                    }
                    std::thread::sleep(self.retry_delay * retries);
                    offset = self.uploaded_bytes(id)?.min(total);
                }
            }
        }
    }

    pub fn wait_finished(&self, id: &str, obs: &dyn UploadObserver) -> Result<()> {
        for _ in 0..self.max_polls.max(1) {
            if obs.should_stop() {
                return Err(stopped(P));
            }
            let v = self.container_status(id)?;
            match v["status_code"].as_str().unwrap_or("") {
                "FINISHED" | "PUBLISHED" => return Ok(()),
                "ERROR" => {
                    return Err(upload_err(P, format!("Instagram could not process the video: {}", v["status"])))
                }
                "EXPIRED" => return Err(upload_err(P, "container expired")),
                _ => std::thread::sleep(self.poll_interval),
            }
        }
        Err(upload_err(P, "timed out waiting for Instagram processing"))
    }

    pub fn publish(&self, user_id: &str, container: &str) -> Result<String> {
        let r = self.http.send(
            "POST",
            &self.g(&format!("{user_id}/media_publish")),
            &[self.bearer()],
            Body::Json(serde_json::json!({ "creation_id": container })),
        )?;
        let v = self.check(&r, "media_publish")?;
        v["id"].as_str().map(String::from).ok_or_else(|| upload_err(P, "no media id"))
    }

    pub fn permalink(&self, media_id: &str) -> Option<String> {
        let url = with_query(&self.g(media_id), &[("fields", "permalink")]).ok()?;
        let r = self.http.send("GET", &url, &[self.bearer()], Body::Empty).ok()?;
        r.json().ok()?["permalink"].as_str().map(String::from)
    }
}

/// Full publish with saved state `{container_id, uploaded}`.
pub fn publish(
    client: &InstagramClient,
    user_id: Option<String>,
    path: &Path,
    caption: &str,
    state: &serde_json::Value,
    obs: &dyn UploadObserver,
) -> Result<Published> {
    let user_id = match user_id {
        Some(u) => u,
        None => client.user_id()?,
    };
    let (container, resume, uploaded) = match state["container_id"].as_str() {
        Some(c) => (c.to_string(), true, state["uploaded"].as_bool().unwrap_or(false)),
        None => {
            let c = client.create_container(&user_id, caption)?;
            obs.save_state(&serde_json::json!({ "container_id": c, "uploaded": false }));
            (c, false, false)
        }
    };
    if !uploaded {
        client.upload_file(&container, path, resume, obs)?;
        obs.save_state(&serde_json::json!({ "container_id": container, "uploaded": true }));
    }
    obs.processing();
    client.wait_finished(&container, obs)?;
    let media_id = client.publish(&user_id, &container)?;
    let url = client
        .permalink(&media_id)
        .unwrap_or_else(|| "https://www.instagram.com/".to_string());
    Ok(Published { remote_id: media_id, url })
}
