//! publish_video: refused before review, before rendering and without approval; with approval it
//! uploads through the publish queue to a MOCK YouTube endpoint on 127.0.0.1. No real network.
#[path = "support_publish/mod.rs"]
mod support;

use camhub_core::agentlink::{audit_log, decide_approval, pending_approvals, set_agent_link_settings, AgentLinkSettings};
use camhub_core::common::NoProgress;
use camhub_core::crew::{self, Board};
use camhub_core::publish::PublishQueue;
use serde_json::json;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use support::{MockServer, Reply};

#[derive(Default)]
struct Yt {
    received: Vec<u8>,
    total: usize,
    meta: serde_json::Value,
}

/// Answers the next approval request with `approve` and returns its summary.
fn decide_next(approve: bool) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(r) = pending_approvals().unwrap().into_iter().next() {
                assert_eq!(r.tool, "publish_video");
                decide_approval(r.id, approve).unwrap();
                return r.summary;
            }
            assert!(Instant::now() < deadline, "no approval request appeared");
            std::thread::sleep(Duration::from_millis(20));
        }
    })
}

#[test]
fn publish_needs_review_render_and_approval_then_uploads_to_the_mock() {
    let data = support::data_dir();
    set_agent_link_settings(AgentLinkSettings { enabled: true }).unwrap();

    let yt = Arc::new(Mutex::new(Yt::default()));
    let y2 = yt.clone();
    let base = Arc::new(Mutex::new(String::new()));
    let b2 = base.clone();
    let mock = MockServer::start(move |req| {
        let mut s = y2.lock().unwrap();
        match (req.method.as_str(), req.path_only()) {
            ("POST", "/upload/youtube/v3/videos") => {
                s.total = req.header("x-upload-content-length").unwrap().parse().unwrap();
                s.meta = req.json();
                Reply::empty(200).with_header("Location", &format!("{}/yt-session", b2.lock().unwrap()))
            }
            ("PUT", "/yt-session") => {
                s.received.extend_from_slice(&req.body);
                if s.received.len() == s.total {
                    Reply::json(200, json!({ "id": "YTCREW1" }))
                } else {
                    Reply::empty(308).with_header("Range", &format!("bytes=0-{}", s.received.len() - 1))
                }
            }
            _ => Reply::empty(404),
        }
    });
    *base.lock().unwrap() = mock.url.clone();
    let (env, _store) = support::test_env(&mock.url, data.path());
    let queue = PublishQueue::open(&data.path().join("publish.db"), env).unwrap();
    let board = Board::at(data.path().join("crew"));
    let publish = |privacy: &str, timeout: u64| {
        crew::publish_video(&board, &queue, "lead (self-reported)", &job_id(&board), privacy, timeout, &NoProgress)
    };
    fn job_id(b: &Board) -> String {
        b.list_jobs().unwrap()[0].id.clone()
    }

    // A "rendered edit" in the studio folder (any bytes do: it is uploaded as is).
    let studio = data.path().join("exports").join("studio");
    std::fs::create_dir_all(&studio).unwrap();
    let file = support::make_blob(&studio, "Ride recap.mp4", 600 * 1024);
    let file_s = file.to_string_lossy().into_owned();
    let plan = json!({ "name": "Ride recap", "aspect": "16:9", "segments": [{ "path": "/clips/a.mp4", "in_s": 0.0, "out_s": 3.0 }] });

    let j = board.start_job("A short recap of my ride, private", &[], None).unwrap();
    let id = j.id.clone();
    for (role, agent) in [("scout", "scout-1"), ("editor", "editor-1"), ("writer", "writer-1")] {
        board.claim_task(&id, role, agent).unwrap();
    }
    let v = || board.get_job(&id).unwrap().version;
    board.submit_task(&id, "scout", "scout-1", &json!({ "highlights": [] }), v()).unwrap();
    board.submit_task(&id, "editor", "editor-1", &json!({ "plan": plan }), v()).unwrap();
    board
        .submit_task(&id, "writer", "writer-1", &json!({ "title": "Ride recap", "description": "Morning loop.", "tags": ["gopro", "ride"] }), v())
        .unwrap();

    // 1. No review yet: refused at once, nobody asked, nothing sent.
    let e = publish("private", 5).unwrap_err().to_string();
    assert!(e.contains("reviewer has not passed"), "{e}");
    // 2. Reviewer failed it: still refused.
    board.claim_task(&id, "reviewer", "reviewer-1").unwrap();
    board.submit_task(&id, "reviewer", "reviewer-1", &json!({ "passed": false, "notes": "too long" }), v()).unwrap();
    assert!(publish("private", 5).unwrap_err().to_string().contains("reviewer has not passed"));
    board.claim_task(&id, "reviewer", "reviewer-1").unwrap();
    board.submit_task(&id, "reviewer", "reviewer-1", &json!({ "passed": true, "notes": "good" }), v()).unwrap();
    // 3. Nothing rendered: refused.
    assert!(publish("private", 5).unwrap_err().to_string().contains("nothing rendered"));
    // 4. Rendered from an older plan: refused.
    let old: camhub_core::studio::EditPlan = serde_json::from_value(json!({ "name": "Old", "aspect": "16:9", "segments": [] })).unwrap();
    board.set_rendered(&id, &file_s, 3.0, &old).unwrap();
    assert!(publish("private", 5).unwrap_err().to_string().contains("older plan"));
    let current = board.get_job(&id).unwrap().editor_plan().unwrap();
    board.set_rendered(&id, &file_s, 3.0, &current).unwrap();
    // 5. Bad privacy: refused.
    assert!(publish("friends", 5).unwrap_err().to_string().contains("privacy must be"));
    assert!(pending_approvals().unwrap().is_empty());
    assert!(mock.calls().is_empty(), "{:?}", mock.calls());

    // 6. Denied: no upload, no queue job.
    let answer = decide_next(false);
    let e = publish("unlisted", 10).unwrap_err().to_string();
    assert!(e.contains("denied by the user"), "{e}");
    let summary = answer.join().unwrap();
    assert_eq!(summary, "lead (self-reported) wants to upload \"Ride recap\" to YouTube as unlisted: Ride recap.mp4");
    // 7. Nobody answers: expires, no upload.
    let e = publish("private", 1).unwrap_err().to_string();
    assert!(e.contains("expired"), "{e}");
    assert!(mock.calls().is_empty(), "{:?}", mock.calls());
    assert!(queue.list_jobs().unwrap().is_empty());
    assert!(board.get_job(&id).unwrap().publish.is_none());

    // 8. Approved: one YouTube upload through the queue, to the mock.
    let answer = decide_next(true);
    let j = publish("private", 10).unwrap();
    assert!(answer.join().unwrap().contains("as private"));
    let p = j.publish.clone().unwrap();
    assert_eq!(p.status, "done");
    assert_eq!(p.url.as_deref(), Some("https://youtu.be/YTCREW1"));
    {
        let s = yt.lock().unwrap();
        assert_eq!(s.meta["snippet"]["title"], "Ride recap");
        assert_eq!(s.meta["snippet"]["description"], "Morning loop.\n\n#gopro #ride");
        assert_eq!(s.meta["status"]["privacyStatus"], "private");
        assert!(s.received == std::fs::read(&file).unwrap(), "uploaded bytes differ from the rendered file");
    }
    assert!(mock.requests().iter().all(|r| r.header("authorization") == Some(&*format!("Bearer {}_youtube", support::TOKEN))));
    let jobs = queue.list_jobs().unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].source_path, file_s);
    // The rendered edit is kept after upload.
    assert!(file.exists());

    // 9. Once published: no second upload, no more claims.
    assert!(publish("private", 5).unwrap_err().to_string().contains("already published"));
    assert!(board.claim_task(&id, "editor", "editor-2").is_err());

    // Every attempt is in the audit log, oldest first.
    let rows: Vec<(String, String)> = audit_log(100)
        .unwrap()
        .into_iter()
        .rev()
        .filter(|r| r.tool == "publish_video")
        .map(|r| (r.decision, r.note))
        .collect();
    let decisions: Vec<&str> = rows.iter().map(|(d, _)| d.as_str()).collect();
    assert_eq!(decisions, ["error", "error", "error", "error", "error", "denied", "expired", "approved", "error"], "{rows:?}");
    assert!(rows[7].1.contains("uploaded https://youtu.be/YTCREW1 (private)"), "{rows:?}");

    // No token in any job file.
    for e in std::fs::read_dir(board.dir()).unwrap() {
        let text = std::fs::read_to_string(e.unwrap().path()).unwrap_or_default();
        assert!(!text.contains("TESTSECRET"));
    }
}
