//! Video-job board: job creation, claims, stale-claim takeover, optimistic locking, results.
//! Offline; every test uses its own folder.

use camhub_core::crew::{Board, STALE_CLAIM_S};
use serde_json::json;
use std::sync::{Arc, Barrier};

fn board() -> (tempfile::TempDir, Board) {
    let d = tempfile::tempdir().unwrap();
    let b = Board::at(d.path().join("crew"));
    (d, b)
}

fn err(r: camhub_core::Result<impl std::fmt::Debug>) -> String {
    r.expect_err("should fail").to_string()
}

fn plan() -> serde_json::Value {
    json!({ "name": "Ride", "aspect": "16:9", "segments": [{ "path": "/clips/a.mp4", "in_s": 1.0, "out_s": 4.0 }] })
}

#[test]
fn creates_a_job_with_one_open_task_per_role() {
    let (_d, b) = board();
    let j = b.start_job("  A 30 second recap of the ride  ", &[], None).unwrap();
    assert!(j.id.starts_with("vj-"), "{}", j.id);
    assert_eq!(j.prompt, "A 30 second recap of the ride");
    assert_eq!(j.aspect, "16:9");
    assert_eq!(j.version, 1);
    let roles: Vec<_> = j.tasks.iter().map(|t| (t.role.as_str(), t.status.as_str())).collect();
    assert_eq!(roles, [("scout", "open"), ("editor", "open"), ("writer", "open"), ("reviewer", "open")]);
    assert_eq!(b.get_job(&j.id).unwrap(), j);
    let j2 = b.start_job("a short", &[], Some("9:16")).unwrap();
    assert_eq!(j2.aspect, "9:16");
    let ids: Vec<_> = b.list_jobs().unwrap().into_iter().map(|j| j.id).collect();
    assert_eq!(ids.len(), 2);
    assert!(ids.contains(&j.id) && ids.contains(&j2.id));

    // Rejected input.
    assert!(err(b.start_job("   ", &[], None)).contains("prompt"));
    assert!(err(b.start_job("x", &[], Some("4:3"))).contains("aspect"));
    assert!(err(b.start_job("x", &["/no/such/clip.mp4".into()], None)).contains("no such local file"));
    assert!(err(b.start_job("x", &["relative.mp4".into()], None)).contains("absolute"));
    assert!(err(b.get_job("../etc/passwd")).contains("not a video job id"));
    assert!(err(b.get_job("vj-000000000000")).contains("no video job"));
    // The board folder holds only job files and the lock (no temp files left behind).
    let mut names: Vec<_> = std::fs::read_dir(b.dir()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    assert_eq!(names.len(), 3, "{names:?}");
    assert!(names.contains(&".lock".to_string()));
}

#[test]
fn a_claim_held_by_another_agent_conflicts() {
    let (_d, b) = board();
    let j = b.start_job("recap", &[], None).unwrap();
    let j = b.claim_task(&j.id, "scout", "scout-1").unwrap();
    assert_eq!(j.version, 2);
    let t = j.task("scout").unwrap();
    assert_eq!((t.status.as_str(), t.agent.as_deref()), ("claimed", Some("scout-1")));

    let e = err(b.claim_task(&j.id, "scout", "scout-2"));
    assert!(e.contains("claim conflict") && e.contains("scout-1"), "{e}");
    // The failed claim changed nothing.
    assert_eq!(b.get_job(&j.id).unwrap().version, 2);
    // The holder may claim again (refresh).
    assert_eq!(b.claim_task(&j.id, "scout", "scout-1").unwrap().version, 3);
    // Other roles are free.
    b.claim_task(&j.id, "writer", "scout-2").unwrap();

    assert!(err(b.claim_task(&j.id, "director", "a")).contains("role must be one of"));
    assert!(err(b.claim_task(&j.id, "scout", "   ")).contains("agent must be"));
    // Submitting someone else's claim fails.
    let v = b.get_job(&j.id).unwrap().version;
    let e = err(b.submit_task(&j.id, "scout", "scout-2", &json!({ "highlights": [] }), v));
    assert!(e.contains("claimed by scout-1"), "{e}");
    // Submitting without a claim fails.
    let e = err(b.submit_task(&j.id, "editor", "editor-1", &json!({ "plan": plan() }), v));
    assert!(e.contains("claim editor"), "{e}");
}

#[test]
fn a_stale_claim_can_be_taken_over() {
    let (_d, b) = board();
    let j = b.start_job("recap", &[], None).unwrap();
    let t0 = chrono::Utc::now().timestamp() - 2 * STALE_CLAIM_S;
    b.claim_task_at(&j.id, "editor", "editor-1", t0).unwrap();
    let e = err(b.claim_task_at(&j.id, "editor", "editor-2", t0 + STALE_CLAIM_S - 1));
    assert!(e.contains("claim conflict"), "{e}");
    let j = b.claim_task_at(&j.id, "editor", "editor-2", t0 + STALE_CLAIM_S).unwrap();
    assert_eq!(j.task("editor").unwrap().agent.as_deref(), Some("editor-2"));
    // The old holder lost the task.
    let e = err(b.submit_task(&j.id, "editor", "editor-1", &json!({ "plan": plan() }), j.version));
    assert!(e.contains("claimed by editor-2"), "{e}");
    let j = b.submit_task(&j.id, "editor", "editor-2", &json!({ "plan": plan() }), j.version).unwrap();
    assert_eq!(j.task("editor").unwrap().status, "done");

    // The app shows a stale claim as "stale".
    let j = b.claim_task_at(&j.id, "scout", "scout-1", t0).unwrap();
    let view = camhub_core::crew::VideoJobView::from_job(&j, t0 + STALE_CLAIM_S + 5);
    let scout = view.tasks.iter().find(|t| t.role == "scout").unwrap();
    assert_eq!(scout.status, "stale");
}

#[test]
fn a_stale_version_conflicts_and_parallel_writes_never_overwrite() {
    let (_d, b) = board();
    let j = b.start_job("recap", &[], None).unwrap();
    b.claim_task(&j.id, "scout", "scout-1").unwrap();
    let j = b.claim_task(&j.id, "writer", "writer-1").unwrap();
    assert_eq!(j.version, 3);
    let e = err(b.submit_task(&j.id, "scout", "scout-1", &json!({ "highlights": [] }), 2));
    assert!(e.contains("version conflict") && e.contains("version 3"), "{e}");
    let j2 = b.submit_task(&j.id, "scout", "scout-1", &json!({ "highlights": [] }), 3).unwrap();
    assert_eq!(j2.version, 4);

    // Two agents submit at the same moment with the same version: exactly one wins, and the
    // winner's result is kept whole.
    let b = Arc::new(b);
    let j = b.claim_task(&j.id, "editor", "editor-1").unwrap();
    let start = Arc::new(Barrier::new(2));
    let runs: Vec<_> = [("editor", "editor-1", json!({ "plan": plan() })), ("writer", "writer-1", json!({ "title": "Ride" }))]
        .into_iter()
        .map(|(role, agent, result)| {
            let (b, start, id, v) = (b.clone(), start.clone(), j.id.clone(), j.version);
            std::thread::spawn(move || {
                start.wait();
                b.submit_task(&id, role, agent, &result, v).map(|_| role)
            })
        })
        .collect();
    let outcomes: Vec<_> = runs.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(outcomes.iter().filter(|r| r.is_ok()).count(), 1, "{outcomes:?}");
    let loser = outcomes.iter().find_map(|r| r.as_ref().err()).unwrap().to_string();
    assert!(loser.contains("version conflict"), "{loser}");
    let winner = *outcomes.iter().find_map(|r| r.as_ref().ok()).unwrap();
    let after = b.get_job(&j.id).unwrap();
    assert_eq!(after.version, j.version + 1);
    assert_eq!(after.task(winner).unwrap().status, "done");

    // Many claims from many threads: every write lands, versions count every one.
    let before = b.get_job(&j.id).unwrap().version;
    let hs: Vec<_> = (0..8)
        .map(|i| {
            let (b, id) = (b.clone(), j.id.clone());
            std::thread::spawn(move || b.claim_task(&id, "reviewer", &format!("r-{}", i % 1)).unwrap())
        })
        .collect();
    for h in hs {
        h.join().unwrap();
    }
    assert_eq!(b.get_job(&j.id).unwrap().version, before + 8);
}

#[test]
fn results_are_checked_and_a_new_plan_reopens_the_review() {
    let (_d, b) = board();
    let j = b.start_job("recap", &[], None).unwrap();
    let id = j.id.clone();
    for (role, agent) in [("scout", "s"), ("editor", "e"), ("writer", "w"), ("reviewer", "r")] {
        b.claim_task(&id, role, agent).unwrap();
    }
    let v = || b.get_job(&id).unwrap().version;
    assert!(err(b.submit_task(&id, "scout", "s", &json!("not json"), v())).contains("not JSON"));
    assert!(err(b.submit_task(&id, "scout", "s", &json!(5), v())).contains("scout result"));
    assert!(err(b.submit_task(&id, "editor", "e", &json!({ "cut": [] }), v())).contains("plan"));
    assert!(err(b.submit_task(&id, "editor", "e", &json!({ "plan": { "name": "x" } }), v())).contains("not a valid edit plan"));
    assert!(err(b.submit_task(&id, "writer", "w", &json!({ "description": "d" }), v())).contains("title"));
    assert!(err(b.submit_task(&id, "writer", "w", &json!({ "title": "x".repeat(101) }), v())).contains("title"));
    assert!(err(b.submit_task(&id, "writer", "w", &json!({ "title": "<b>x</b>" }), v())).contains("title"));
    assert!(err(b.submit_task(&id, "writer", "w", &json!({ "title": "ok", "tags": ["two words"] }), v())).contains("tags"));
    // Reviewer only after editor and writer.
    assert!(err(b.submit_task(&id, "reviewer", "r", &json!({ "passed": true }), v())).contains("after the editor and the writer"));

    // A JSON text result is accepted too.
    b.submit_task(&id, "scout", "s", &json!(r#"{"highlights":[]}"#), v()).unwrap();
    b.submit_task(&id, "editor", "e", &json!({ "plan": plan(), "notes": "tight" }), v()).unwrap();
    b.submit_task(&id, "writer", "w", &json!({ "title": "Ride", "description": "d", "tags": ["gopro", "#ride"] }), v()).unwrap();
    assert!(err(b.submit_task(&id, "reviewer", "r", &json!({ "notes": "ok" }), v())).contains("passed"));
    let j = b.submit_task(&id, "reviewer", "r", &json!({ "passed": true, "notes": "ok" }), v()).unwrap();
    assert!(j.review_passed());
    assert!(err(b.submit_task(&id, "writer", "w", &json!({ "title": "Again" }), v())).contains("already done"));

    // The editor reworks the plan: the review no longer counts.
    b.claim_task(&id, "editor", "e").unwrap();
    let j = b.submit_task(&id, "editor", "e", &json!({ "plan": plan() }), v()).unwrap();
    assert!(!j.review_passed());
    assert_eq!(j.task("reviewer").unwrap().status, "open");
}
