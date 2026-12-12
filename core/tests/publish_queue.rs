//! R-016: a failing platform does not stop the others.
//! R-017: a queue reopened from the same database resumes an unfinished upload.
//! R-012: no token in any file under the data folder.
#[path = "support_publish/mod.rs"]
mod support;

use camhub_core::common::{NoProgress, ProgressSink};
use camhub_core::publish::{
    save_client_config, PublishAspect, PublishJobStatus, PublishPlatform, PublishPrivacy,
    PublishQueue, PublishRequest, PublishTarget,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use support::{MockServer, Reply, Req};

/// YouTube session server state shared by the mock handler.
#[derive(Default)]
struct Yt {
    received: Vec<u8>,
    total: usize,
    sessions: u32,
}

fn youtube(req: &Req, yt: &Mutex<Yt>, base: &str) -> Option<Reply> {
    let mut s = yt.lock().unwrap();
    match (req.method.as_str(), req.path_only()) {
        ("POST", "/upload/youtube/v3/videos") => {
            s.sessions += 1;
            s.total = req.header("x-upload-content-length").unwrap().parse().unwrap();
            Some(Reply::empty(200).with_header("Location", &format!("{base}/yt-session")))
        }
        ("PUT", "/yt-session") => {
            let range = req.header("content-range").unwrap();
            if !range.starts_with("bytes */") {
                let start: usize = range[6..].split('-').next().unwrap().parse().unwrap();
                assert_eq!(start, s.received.len(), "chunk must continue at the confirmed offset");
                s.received.extend_from_slice(&req.body);
            }
            if s.received.len() == s.total {
                Some(Reply::json(200, serde_json::json!({ "id": "YT1" })))
            } else if s.received.is_empty() {
                Some(Reply::empty(308))
            } else {
                Some(Reply::empty(308).with_header("Range", &format!("bytes=0-{}", s.received.len() - 1)))
            }
        }
        _ => None,
    }
}

fn instagram(req: &Req) -> Option<Reply> {
    Some(match (req.method.as_str(), req.path_only()) {
        ("POST", "/v24.0/1784/media") => Reply::json(200, serde_json::json!({ "id": "C1" })),
        ("POST", "/ig-api-upload/v24.0/C1") => Reply::json(200, serde_json::json!({ "success": true })),
        ("GET", "/v24.0/C1") => Reply::json(200, serde_json::json!({ "status_code": "FINISHED" })),
        ("POST", "/v24.0/1784/media_publish") => Reply::json(200, serde_json::json!({ "id": "IG1" })),
        ("GET", "/v24.0/IG1") => Reply::json(200, serde_json::json!({ "permalink": "https://www.instagram.com/reel/x/" })),
        _ => return None,
    })
}

fn target(p: PublishPlatform, aspect: PublishAspect) -> PublishTarget {
    PublishTarget {
        platform: p,
        title: "Ride".into(),
        caption: format!("caption for {}", p.key()),
        privacy: PublishPrivacy::Unlisted,
        aspect,
        crop_x: 0.5,
    }
}

/// Every file under `dir`, recursively.
fn all_files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            out.extend(all_files(&p));
        } else {
            out.push(p);
        }
    }
    out
}

#[test]
fn failing_x_does_not_stop_youtube_and_instagram() {
    let data = support::data_dir();
    let clips = tempfile::tempdir().unwrap();
    let src = support::make_clip(clips.path(), "clip.mp4", 2, 640, 360);

    let yt = Arc::new(Mutex::new(Yt::default()));
    let base = Arc::new(Mutex::new(String::new()));
    let (yt2, base2) = (yt.clone(), base.clone());
    let mock = MockServer::start(move |req| {
        if req.path.starts_with("/2/") {
            return Reply::json(500, serde_json::json!({ "title": "Internal Error" }));
        }
        let b = base2.lock().unwrap().clone();
        youtube(req, &yt2, &b).or_else(|| instagram(req)).unwrap_or_else(|| Reply::empty(404))
    });
    *base.lock().unwrap() = mock.url.clone();

    let (env, store) = support::test_env(&mock.url, data.path());
    save_client_config(data.path(), store.as_ref(), PublishPlatform::YouTube, "yt-client-id", Some("CLIENTSECRET_yt")).unwrap();
    let q = PublishQueue::open(&data.path().join("publish.db"), env).unwrap();
    let ids = q
        .enqueue(&PublishRequest {
            source_path: src.to_string_lossy().into(),
            trim_start_s: None,
            trim_end_s: None,
            targets: vec![
                target(PublishPlatform::X, PublishAspect::Landscape),
                target(PublishPlatform::YouTube, PublishAspect::Landscape),
                target(PublishPlatform::Instagram, PublishAspect::Vertical),
            ],
        })
        .unwrap();
    assert_eq!(ids.len(), 3);
    q.run(&NoProgress).unwrap();

    let jobs = q.list_jobs().unwrap();
    let by = |p| jobs.iter().find(|j| j.platform == p).unwrap();
    let x = by(PublishPlatform::X);
    assert_eq!(x.status, PublishJobStatus::Failed);
    assert!(x.error.as_deref().unwrap_or("").contains("500"), "x error: {:?}", x.error);
    let y = by(PublishPlatform::YouTube);
    assert_eq!(y.status, PublishJobStatus::Done, "youtube: {:?}", y.error);
    assert_eq!(y.remote_id.as_deref(), Some("YT1"));
    assert_eq!(y.url.as_deref(), Some("https://youtu.be/YT1"));
    let i = by(PublishPlatform::Instagram);
    assert_eq!(i.status, PublishJobStatus::Done, "instagram: {:?}", i.error);
    assert_eq!(i.remote_id.as_deref(), Some("IG1"));
    assert_eq!(yt.lock().unwrap().received, std::fs::read(&src).unwrap());

    // R-012: tokens and client secrets live in the store, never in files.
    drop(q);
    let files = all_files(data.path());
    assert!(files.iter().any(|f| f.ends_with("publish.json")));
    for f in files {
        let bytes = std::fs::read(&f).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains("TESTSECRET"), "token found in {}", f.display());
        assert!(!text.contains("CLIENTSECRET"), "client secret found in {}", f.display());
    }
}

/// Pauses the queue (like quitting the app) after the first confirmed upload chunk.
struct PauseAfterFirstChunk {
    stop: AtomicBool,
}
impl ProgressSink for PauseAfterFirstChunk {
    fn progress(&self, label: String, done: u64, total: u64) {
        if label.starts_with("upload:") && done > 0 && done < total {
            self.stop.store(true, Ordering::SeqCst);
        }
    }
    fn is_cancelled(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }
}

#[test]
fn reopened_queue_resumes_unfinished_upload() {
    let data = support::data_dir();
    let clips = tempfile::tempdir().unwrap();
    // Landscape without trim uploads the source as is, so a blob works.
    let src = support::make_blob(clips.path(), "clip.mp4", 1024 * 1024 + 777);

    let yt = Arc::new(Mutex::new(Yt::default()));
    let base = Arc::new(Mutex::new(String::new()));
    let (yt2, base2) = (yt.clone(), base.clone());
    let mock = MockServer::start(move |req| {
        let b = base2.lock().unwrap().clone();
        youtube(req, &yt2, &b).unwrap_or_else(|| Reply::empty(404))
    });
    *base.lock().unwrap() = mock.url.clone();
    let db = data.path().join("publish.db");

    let (env, _store) = support::test_env(&mock.url, data.path());
    let id = {
        let q = PublishQueue::open(&db, env.clone()).unwrap();
        let ids = q
            .enqueue(&PublishRequest {
                source_path: src.to_string_lossy().into(),
                trim_start_s: None,
                trim_end_s: None,
                targets: vec![target(PublishPlatform::YouTube, PublishAspect::Landscape)],
            })
            .unwrap();
        q.run(&PauseAfterFirstChunk { stop: AtomicBool::new(false) }).unwrap();
        ids[0]
        // queue dropped here: the "crash"
    };

    let q = PublishQueue::open(&db, env).unwrap();
    let job = q.list_jobs().unwrap().into_iter().find(|j| j.id == id).unwrap();
    assert_eq!(job.status, PublishJobStatus::Uploading, "unfinished job shows again");
    assert_eq!(job.bytes_sent, 256 * 1024, "with its progress");
    assert_eq!(job.total_bytes, 1024 * 1024 + 777);

    q.run(&NoProgress).unwrap();
    let job = q.list_jobs().unwrap().into_iter().find(|j| j.id == id).unwrap();
    assert_eq!(job.status, PublishJobStatus::Done, "{:?}", job.error);
    let s = yt.lock().unwrap();
    assert_eq!(s.sessions, 1, "the saved session was resumed, not restarted");
    assert!(s.received == std::fs::read(&src).unwrap());
    // The resumed run first asked the server for its offset.
    let calls: Vec<_> = mock.requests().iter().map(|r| r.header("content-range").unwrap_or("").to_string()).collect();
    assert_eq!(calls[2], format!("bytes */{}", 1024 * 1024 + 777));
}
