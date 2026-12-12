//! R-015: X chunked media upload + post, happy path against a mock; asserts the call sequence.
#[path = "support_publish/mod.rs"]
mod support;

use camhub_core::publish::x::{self, XClient};
use camhub_core::publish::NoObserver;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use support::{MockServer, Reply};

#[test]
fn post_with_video_happy_path() {
    let dir = tempfile::tempdir().unwrap();
    const LEN: usize = 150_000; // 3 segments of 64 KiB
    let file = support::make_blob(dir.path(), "clip.mp4", LEN);
    let expected = std::fs::read(&file).unwrap();
    let got = Arc::new(Mutex::new(Vec::<u8>::new()));
    let polls = Arc::new(AtomicU32::new(0));
    let (g2, p2) = (got.clone(), polls.clone());
    let mock = MockServer::start(move |req| {
        assert_eq!(req.header("authorization"), Some("Bearer tok"));
        match (req.method.as_str(), req.path_only()) {
            ("POST", "/2/media/upload/initialize") => {
                let v = req.json();
                assert_eq!(v["media_type"], "video/mp4");
                assert_eq!(v["total_bytes"], LEN as u64);
                assert_eq!(v["media_category"], "tweet_video");
                Reply::json(200, serde_json::json!({ "data": { "id": "MID", "media_key": "7_MID" } }))
            }
            ("POST", "/2/media/upload/MID/append") => {
                let parts = req.multipart();
                let idx = parts.iter().find(|p| p.0 == "segment_index").unwrap();
                let media = parts.iter().find(|p| p.0 == "media").unwrap();
                let mut g = g2.lock().unwrap();
                let expected_idx = g.len() / (64 * 1024);
                assert_eq!(String::from_utf8_lossy(&idx.1), expected_idx.to_string());
                g.extend_from_slice(&media.1);
                Reply::json(200, serde_json::json!({ "data": { "expires_at": 1 } }))
            }
            ("POST", "/2/media/upload/MID/finalize") => Reply::json(
                200,
                serde_json::json!({ "data": { "id": "MID", "processing_info": { "state": "pending", "check_after_secs": 0 } } }),
            ),
            ("GET", "/2/media/upload") => {
                assert_eq!(req.query("command").as_deref(), Some("STATUS"));
                assert_eq!(req.query("media_id").as_deref(), Some("MID"));
                let n = p2.fetch_add(1, Ordering::SeqCst);
                let state = if n == 0 { "in_progress" } else { "succeeded" };
                Reply::json(200, serde_json::json!({ "data": { "id": "MID", "processing_info": { "state": state } } }))
            }
            ("POST", "/2/tweets") => {
                let v = req.json();
                assert_eq!(v["text"], "Trail day");
                assert_eq!(v["media"]["media_ids"][0], "MID");
                Reply::json(201, serde_json::json!({ "data": { "id": "T42", "text": "Trail day" } }))
            }
            _ => Reply::empty(404),
        }
    });
    let http = camhub_core::publish::http::Http::new();
    let client = XClient {
        http: &http,
        api: &mock.url,
        token: "tok",
        chunk: 64 * 1024,
        poll_interval: Duration::from_millis(5),
        max_polls: 10,
        retry_delay: Duration::from_millis(5),
    };
    let out = x::publish(&client, &file, "Trail day", &serde_json::json!({}), &NoObserver).unwrap();
    assert_eq!(out.remote_id, "T42");
    assert_eq!(out.url, "https://x.com/i/web/status/T42");
    assert_eq!(
        mock.calls(),
        vec![
            "POST /2/media/upload/initialize",
            "POST /2/media/upload/MID/append",
            "POST /2/media/upload/MID/append",
            "POST /2/media/upload/MID/append",
            "POST /2/media/upload/MID/finalize",
            "GET /2/media/upload",
            "GET /2/media/upload",
            "POST /2/tweets",
        ]
    );
    assert!(*got.lock().unwrap() == expected);
}
