//! R-013: a dropped connection mid-upload resumes from the server's confirmed offset;
//! the mock receives every byte exactly once, in order.
#[path = "support_publish/mod.rs"]
mod support;

use camhub_core::publish::{youtube, NoObserver};
use support::{MockServer, Reply};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Default)]
struct Server {
    received: Vec<u8>,
    dropped_once: bool,
    total: u64,
}

#[test]
fn resumes_after_dropped_connection() {
    let dir = tempfile::tempdir().unwrap();
    const LEN: usize = 1024 * 1024 + 12345; // 4 full 256 KiB chunks plus a tail
    let file = support::make_blob(dir.path(), "clip.mp4", LEN);
    let expected = std::fs::read(&file).unwrap();

    let st = Arc::new(Mutex::new(Server::default()));
    let (s1, s2) = (st.clone(), st.clone());
    let mock = MockServer::start_with(
        move |req| {
            // Drop the second chunk after 100 000 bytes, once.
            let s = s1.lock().unwrap();
            let second = req.method == "PUT"
                && req.header("content-range").map(|r| r.starts_with("bytes 262144-")).unwrap_or(false);
            (second && !s.dropped_once).then_some(100_000)
        },
        move |req| {
            let mut s = s2.lock().unwrap();
            if req.method == "POST" {
                assert_eq!(req.query("uploadType").as_deref(), Some("resumable"));
                assert_eq!(req.query("part").as_deref(), Some("snippet,status"));
                let meta = req.json();
                assert_eq!(meta["snippet"]["title"], "My ride");
                assert_eq!(meta["snippet"]["description"], "desc");
                assert_eq!(meta["status"]["privacyStatus"], "unlisted");
                s.total = req.header("x-upload-content-length").unwrap().parse().unwrap();
                return Reply::empty(200).with_header("Location", "SESSION_URL");
            }
            let range = req.header("content-range").unwrap().to_string();
            if req.dropped {
                // The server keeps what it got before the connection died.
                s.dropped_once = true;
                let start: usize = range[6..].split('-').next().unwrap().parse().unwrap();
                assert_eq!(start, s.received.len());
                s.received.extend_from_slice(&req.body);
                return Reply::empty(500);
            }
            if range.starts_with("bytes */") {
                assert!(req.body.is_empty());
                let n = s.received.len();
                return Reply::empty(308).with_header("Range", &format!("bytes=0-{}", n - 1));
            }
            let (start, rest) = range[6..].split_once('-').unwrap();
            let start: usize = start.parse().unwrap();
            let end: usize = rest.split('/').next().unwrap().parse().unwrap();
            assert_eq!(start, s.received.len(), "chunk must start at the confirmed offset");
            assert_eq!(end + 1 - start, req.body.len());
            s.received.extend_from_slice(&req.body);
            if s.received.len() as u64 == s.total {
                Reply::json(200, serde_json::json!({ "id": "VIDEO123" }))
            } else {
                Reply::empty(308).with_header("Range", &format!("bytes=0-{}", s.received.len() - 1))
            }
        },
    );
    // The session URI is absolute in real life; point it at the mock.
    let upload_url = format!("{}/upload/youtube/v3/videos", mock.url);
    let http = camhub_core::publish::http::Http::new();
    let client = youtube::YouTubeClient {
        http: &http,
        upload_url: &upload_url,
        token: "tok",
        chunk: 256 * 1024,
        retry_delay: Duration::from_millis(5),
    };
    let meta = youtube::VideoMeta { title: "My ride", description: "desc", privacy: "unlisted" };
    let session = client.start_session(&meta, LEN as u64).unwrap();
    assert_eq!(session, "SESSION_URL");
    let session = format!("{}/session/abc", mock.url);
    let published = client.upload(&session, &file, false, &NoObserver).unwrap();
    assert_eq!(published.remote_id, "VIDEO123");

    let s = st.lock().unwrap();
    assert!(s.dropped_once, "the mock should have dropped a request");
    assert_eq!(s.received.len(), LEN);
    assert!(s.received == expected, "bytes differ from the file");

    // After the drop the client asked for the offset, then resumed at 262144 + 100000.
    let reqs = mock.requests();
    let i = reqs.iter().position(|r| r.dropped).unwrap();
    assert_eq!(reqs[i + 1].header("content-range"), Some(format!("bytes */{LEN}").as_str()));
    let resumed = reqs[i + 2].header("content-range").unwrap();
    assert!(resumed.starts_with("bytes 362144-"), "resumed with {resumed}");
    assert!(reqs.iter().all(|r| r.method == "POST" || r.header("authorization") == Some("Bearer tok")));
}
