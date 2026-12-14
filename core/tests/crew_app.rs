//! The app side of the video-job board: jobs started by the owner, the job page's detail, owner plan
//! edits, cancel, the built-in crew (mock Claude, fake clip tools) and a real render when ffmpeg is
//! available.
#[path = "support_publish/mod.rs"]
mod support;

use camhub_core::claude::ClaudeClient;
use camhub_core::common::{NoProgress, ProgressSink};
use camhub_core::crew::{job_status, Board};
use camhub_core::crew_app::{
    job_detail, render_job_into, run_crew_with, target_seconds, update_plan_with, CrewTools, PlanSegmentInput,
    BUILTIN_AGENT, OWNER,
};
use camhub_core::error::{CamError, Result};
use camhub_core::highlights::Highlight;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use support::{MockServer, Reply};

fn board() -> (tempfile::TempDir, Board) {
    let d = tempfile::tempdir().unwrap();
    let b = Board::at(d.path().join("crew"));
    (d, b)
}

fn touch(dir: &Path, name: &str) -> String {
    let p = dir.join(name);
    std::fs::write(&p, b"not really a video").unwrap();
    p.to_string_lossy().into_owned()
}

/// Every clip is 30 s long.
fn thirty(_: &Path) -> Result<f64> {
    Ok(30.0)
}

fn seg(path: &str, start_s: f64, end_s: f64) -> PlanSegmentInput {
    PlanSegmentInput { path: path.into(), start_s, end_s }
}

/// A job with clips a and b, and an editor plan a 0-5, b 10-14 from "editor-1".
fn job_with_plan(b: &Board, dir: &Path) -> (String, String, String) {
    let a = touch(dir, "a.MP4");
    let c = touch(dir, "b.mov");
    let j = b.start_job_by("A 10-second recap of the ride", &[a.clone(), c.clone()], Some("16:9"), Some(OWNER)).unwrap();
    let j2 = b.claim_task(&j.id, "editor", "editor-1").unwrap();
    let plan = json!({ "name": "Ride", "aspect": "16:9", "segments": [
        { "path": a, "in_s": 0.0, "out_s": 5.0 }, { "path": c, "in_s": 10.0, "out_s": 14.0 } ] });
    b.submit_task(&j.id, "editor", "editor-1", &json!({ "plan": plan, "notes": "Best bits." }), j2.version).unwrap();
    (j.id, a, c)
}

#[test]
fn target_lengths_come_from_the_prompt() {
    assert_eq!(target_seconds("30-second highlight reel"), Some(30.0));
    assert_eq!(target_seconds("Calm 1-minute recap"), Some(60.0));
    assert_eq!(target_seconds("about 45 s please"), Some(45.0));
    assert_eq!(target_seconds("a 2 min edit"), Some(120.0));
    assert_eq!(target_seconds("90 sec"), Some(90.0));
    assert_eq!(target_seconds("Vertical reel for Instagram with the best moments"), None);
    assert_eq!(target_seconds("a 9:16 reel from 3 clips"), None);
    assert_eq!(target_seconds("an 11-minute film"), None, "longer than an edit may be");
}

#[test]
fn owner_jobs_show_in_plain_words() {
    let (d, b) = board();
    let a = touch(d.path(), "GX010001.MP4");
    let j = b.start_job_by("Square 30-second reel", &[a.clone()], Some("1:1"), Some(OWNER)).unwrap();
    assert_eq!(j.aspect, "1:1");
    assert_eq!(j.created_by.as_deref(), Some("you"));
    let det = job_detail(&j, j.created_at);
    assert_eq!(det.job.status, "waiting");
    assert!(det.job.active);
    assert_eq!(det.job.clip_count, 1);
    assert_eq!(det.clips[0].name, "GX010001.MP4");
    assert!(det.clips[0].exists);
    assert_eq!(det.target_s, Some(30.0));
    assert!(det.segments.is_empty() && det.title.is_none() && !det.cancelled);
    assert_eq!(det.tasks.len(), 4);
    assert!(det.tasks.iter().all(|t| t.state == "open" && t.summary.contains("Waiting")));

    // Claims, stale claims and results read as sentences.
    let j = b.claim_task(&j.id, "scout", "scout-1").unwrap();
    let det = job_detail(&j, j.updated_at);
    assert_eq!(det.job.status, "working");
    assert_eq!(det.tasks[0].summary, "scout-1 is working on it.");
    let det = job_detail(&j, j.updated_at + 16 * 60);
    assert_eq!(det.tasks[0].state, "stale");
    assert!(det.tasks[0].summary.contains("another agent can take over"), "{}", det.tasks[0].summary);
    let hl = json!({ "highlights": [{ "path": a, "start_s": 1.0, "end_s": 3.0 }, { "path": a, "start_s": 8.0, "end_s": 9.0 }] });
    let j = b.submit_task(&j.id, "scout", "scout-1", &hl, j.version).unwrap();
    assert_eq!(job_detail(&j, j.updated_at).tasks[0].summary, "Found 2 good moments.");
    // The app's own start uses the same checks as the MCP tool.
    assert!(b.start_job_by("x", &["relative.mp4".into()], Some("1:1"), Some(OWNER)).is_err());
    assert!(b.start_job_by("x", &[], Some("4:3"), Some(OWNER)).is_err());
}

#[test]
fn the_owner_edits_the_plan_and_the_review_reopens() {
    let (d, b) = board();
    let (id, a, c) = job_with_plan(&b, d.path());
    // Writer and a passing review.
    let j = b.claim_task(&id, "writer", "writer-1").unwrap();
    b.submit_task(&id, "writer", "writer-1", &json!({ "title": "Ride", "description": "A ride.", "tags": ["ride"] }), j.version).unwrap();
    let j = b.claim_task(&id, "reviewer", "rev-1").unwrap();
    let j = b.submit_task(&id, "reviewer", "rev-1", &json!({ "passed": true, "notes": "Good." }), j.version).unwrap();
    let det = job_detail(&j, j.updated_at);
    assert_eq!(det.job.status, "plan ready");
    assert_eq!(det.segments.len(), 2);
    assert_eq!((det.segments[1].order, det.segments[1].name.as_str(), det.segments[1].duration_s), (2, "b.mov", 4.0));
    assert!((det.total_s - 9.0).abs() < 1e-9);
    assert_eq!(det.title.as_deref(), Some("Ride"));
    assert_eq!(det.tags, ["ride"]);
    assert_eq!((det.review_passed, det.review_notes.as_deref()), (Some(true), Some("Good.")));
    assert!(det.tasks[1].summary.starts_with("Made a plan: 2 parts, 9 s in total."), "{}", det.tasks[1].summary);

    // A bad edit is reported and not saved.
    let before = b.get_job(&id).unwrap();
    let check = update_plan_with(&b, &id, &[seg(&c, 10.0, 40.0), seg(&a, 3.0, 2.0)], None, thirty).unwrap();
    assert!(!check.ok && !check.saved);
    assert_eq!(check.problems.len(), 2, "{:?}", check.problems);
    assert!((check.total_s - 30.0).abs() < 1e-9);
    assert_eq!(b.get_job(&id).unwrap(), before);

    // Reorder, trim and change the shape.
    let check = update_plan_with(&b, &id, &[seg(&c, 10.0, 12.0), seg(&a, 0.0, 5.0)], Some("9:16"), thirty).unwrap();
    assert!(check.ok && check.saved && check.problems.is_empty());
    assert!((check.total_s - 7.0).abs() < 1e-9);
    let j = b.get_job(&id).unwrap();
    let plan = j.editor_plan().unwrap();
    assert_eq!((plan.name.as_str(), plan.aspect.as_str(), plan.segments[0].path.as_str()), ("Ride", "9:16", c.as_str()));
    assert_eq!(j.aspect, "9:16");
    assert!(!j.review_passed(), "a new plan reopens the review");
    assert_eq!(j.task("reviewer").unwrap().status, "open");
    assert_eq!(j.owner_edits.len(), 1);
    assert_eq!(j.owner_edits[0].by, "you");
    assert_eq!(j.owner_edits[0].what, "You changed the shape to 9:16, changed the order, changed start or end times (2 parts, 7 s).");
    let det = job_detail(&j, j.updated_at);
    assert!(det.tasks[1].summary.contains("You changed it."), "{}", det.tasks[1].summary);
    assert_eq!(det.owner_edits.len(), 1);

    // Remove a part.
    update_plan_with(&b, &id, &[seg(&a, 0.0, 5.0)], None, thirty).unwrap();
    assert!(b.get_job(&id).unwrap().owner_edits[1].what.starts_with("You removed 1 part"));

    // While an agent reworks the plan, the owner waits.
    b.claim_task(&id, "editor", "editor-2").unwrap();
    let e = update_plan_with(&b, &id, &[seg(&a, 0.0, 5.0)], None, thirty).unwrap_err().to_string();
    assert!(e.contains("editor-2 is working on the plan"), "{e}");
    // No plan yet.
    let fresh = b.start_job_by("x", &[a.clone()], None, Some(OWNER)).unwrap();
    let e = update_plan_with(&b, &fresh.id, &[seg(&a, 0.0, 5.0)], None, thirty).unwrap_err().to_string();
    assert!(e.contains("has not made a plan"), "{e}");
}

#[test]
fn a_cancelled_job_takes_no_more_work() {
    let (d, b) = board();
    let (id, a, _) = job_with_plan(&b, d.path());
    let j = b.cancel_job(&id).unwrap();
    assert!(j.cancelled_at.is_some());
    assert_eq!(job_status(&j), "cancelled");
    let det = job_detail(&j, j.updated_at);
    assert!(det.cancelled && !det.job.active);
    let again = b.cancel_job(&id).unwrap();
    assert_eq!(again.cancelled_at, j.cancelled_at, "cancelling twice keeps the first time");

    let cancelled = |e: CamError| assert!(e.to_string().contains("cancelled"), "{e}");
    cancelled(b.claim_task(&id, "writer", "writer-1").unwrap_err());
    cancelled(b.submit_task(&id, "writer", "writer-1", &json!({ "title": "x" }), again.version).unwrap_err());
    cancelled(update_plan_with(&b, &id, &[seg(&a, 0.0, 1.0)], None, thirty).unwrap_err());
    cancelled(render_job_into(&b, &id, d.path(), &NoProgress).unwrap_err());
    cancelled(b.publish_plan(&again, "private").unwrap_err());
}

// ---- Built-in crew ----

fn message(v: serde_json::Value) -> serde_json::Value {
    json!({ "id": "msg_1", "type": "message", "role": "assistant", "model": "claude-opus-5-5", "stop_reason": "end_turn",
            "content": [{ "type": "text", "text": v.to_string() }], "usage": { "input_tokens": 10, "output_tokens": 10 } })
}

/// Mock Claude: the first editor answer runs past the clip's end, the second is valid; the writer
/// answer has characters the board refuses.
fn mock_claude(a: String, c: String) -> (MockServer, Arc<AtomicUsize>) {
    let editor_calls = Arc::new(AtomicUsize::new(0));
    let calls = editor_calls.clone();
    let server = MockServer::start(move |req| {
        let body = req.json();
        let system = body["system"].as_str().unwrap_or_default().to_string();
        if system.contains("video editor") {
            let n = calls.fetch_add(1, Ordering::SeqCst);
            let end = if n == 0 { 45.0 } else { 9.0 };
            return Reply::json(200, message(json!({ "name": "Ride / recap!", "notes": "Jump first.", "segments": [
                { "path": a, "in_s": 2.0, "out_s": end }, { "path": c, "in_s": 20.0, "out_s": 23.0 } ] })));
        }
        Reply::json(200, message(json!({ "title": "Ride <day>", "description": "A fast ride.",
                                           "tags": ["#ride", "mountain bike", "", "x".repeat(40)] })))
    });
    (server, editor_calls)
}

fn fake_highlights(p: &Path, _: &dyn ProgressSink) -> Result<Vec<Highlight>> {
    if p.file_name().is_some_and(|n| n == "quiet.mp4") {
        return Err(CamError::Other { msg: "no motion, speed or audio data in this clip".into() });
    }
    Ok(vec![Highlight { start_s: 2.0, end_s: 6.0, score: 0.9, reason: "jump".into() }])
}

#[test]
fn the_builtin_crew_fills_every_open_role() {
    let (d, b) = board();
    let a = touch(d.path(), "a.mp4");
    let c = touch(d.path(), "b.mp4");
    let q = touch(d.path(), "quiet.mp4");
    let (server, editor_calls) = mock_claude(a.clone(), c.clone());
    let client = ClaudeClient::new(server.url.clone(), "test");
    let tools = CrewTools { duration_of: &thirty, highlights: &fake_highlights };
    let j = b.start_job_by("A 10-second recap", &[a.clone(), c.clone(), q], Some("9:16"), Some(OWNER)).unwrap();

    let summary = run_crew_with(&b, &j.id, &client, &tools, &NoProgress).unwrap();
    assert!(summary.contains("review passed"), "{summary}");
    assert_eq!(editor_calls.load(Ordering::SeqCst), 2, "one retry after the plan check failed");
    let reqs = server.requests();
    let retry = reqs.iter().map(|r| r.json()).filter(|b| b["system"].as_str().unwrap().contains("video editor")).nth(1).unwrap();
    let text = retry["messages"][0]["content"][0]["text"].as_str().unwrap().to_string();
    assert!(text.contains("previous plan had these problems") && text.contains("past the end"), "{text}");
    assert!(text.contains("\"target_seconds\": 10.0"), "{text}");

    let j = b.get_job(&j.id).unwrap();
    for t in &j.tasks {
        assert_eq!((t.status.as_str(), t.agent.as_deref()), ("done", Some(BUILTIN_AGENT)), "{}", t.role);
    }
    let scout = j.task("scout").unwrap().result.clone().unwrap();
    assert_eq!(scout["highlights"].as_array().unwrap().len(), 2);
    assert!(scout["notes"].as_str().unwrap().contains("quiet.mp4"));
    let plan = j.editor_plan().unwrap();
    assert_eq!((plan.name.as_str(), plan.aspect.as_str(), plan.segments.len()), ("Ride recap", "9:16", 2));
    let writer = j.task("writer").unwrap().result.clone().unwrap();
    assert_eq!(writer["title"], "Ride day");
    assert_eq!(writer["tags"], json!(["ride", "mountainbike", "x".repeat(30)]));
    assert!(j.review_passed());
    assert!(j.rendered.is_none() && j.publish.is_none(), "the crew never renders or publishes");
    let det = job_detail(&j, j.updated_at);
    assert_eq!(det.job.status, "plan ready");
    assert!(det.review_notes.unwrap().contains("The plan checks out: 2 parts, 10 s."));
}

#[test]
fn the_builtin_crew_leaves_other_agents_roles_alone() {
    let (d, b) = board();
    let a = touch(d.path(), "a.mp4");
    let c = touch(d.path(), "b.mp4");
    let (server, _) = mock_claude(a.clone(), c.clone());
    let client = ClaudeClient::new(server.url.clone(), "test");
    let tools = CrewTools { duration_of: &thirty, highlights: &fake_highlights };
    let j = b.start_job_by("recap", &[a, c], None, Some(OWNER)).unwrap();
    b.claim_task(&j.id, "writer", "writer-1").unwrap();

    let summary = run_crew_with(&b, &j.id, &client, &tools, &NoProgress).unwrap();
    assert!(summary.contains("still working as writer"), "{summary}");
    let j = b.get_job(&j.id).unwrap();
    assert_eq!(j.task("writer").unwrap().agent.as_deref(), Some("writer-1"));
    assert_eq!(j.task("writer").unwrap().status, "claimed");
    assert_eq!(j.task("editor").unwrap().status, "done");
    assert_eq!(j.task("reviewer").unwrap().status, "open", "the review waits for the writer");
    assert!(server.requests().iter().all(|r| !r.json()["system"].as_str().unwrap().contains("writer")));

    // No clips: nothing to do.
    let empty = b.start_job("recap", &[], None).unwrap();
    assert!(run_crew_with(&b, &empty.id, &client, &tools, &NoProgress).unwrap_err().to_string().contains("no clips"));
}

/// Cancels after the first check.
struct StopAfter(AtomicUsize, AtomicBool);
impl ProgressSink for StopAfter {
    fn progress(&self, _: String, _: u64, _: u64) {}
    fn is_cancelled(&self) -> bool {
        self.1.load(Ordering::SeqCst) || self.0.fetch_add(1, Ordering::SeqCst) >= 1
    }
}

#[test]
fn stopping_the_builtin_crew_releases_its_claims() {
    let (d, b) = board();
    let a = touch(d.path(), "a.mp4");
    let c = touch(d.path(), "b.mp4");
    let (server, _) = mock_claude(a.clone(), c.clone());
    let client = ClaudeClient::new(server.url.clone(), "test");
    let tools = CrewTools { duration_of: &thirty, highlights: &fake_highlights };
    let j = b.start_job("recap", &[a, c], None).unwrap();
    let e = run_crew_with(&b, &j.id, &client, &tools, &StopAfter(AtomicUsize::new(0), AtomicBool::new(false))).unwrap_err();
    assert!(e.to_string().contains("stopped"), "{e}");
    let j = b.get_job(&j.id).unwrap();
    assert!(j.tasks.iter().all(|t| t.status == "open" && t.agent.is_none()), "{:?}", j.tasks);
    assert!(server.requests().is_empty(), "stopped before asking Claude");

    // A cancelled job is refused up front.
    b.cancel_job(&j.id).unwrap();
    assert!(run_crew_with(&b, &j.id, &client, &tools, &NoProgress).unwrap_err().to_string().contains("cancelled"));
}

// ---- Render ----

fn have_ffmpeg() -> bool {
    std::process::Command::new(camhub_core::edit::ffmpeg_path()).arg("-version").output().is_ok_and(|o| o.status.success())
}

#[test]
fn render_job_renders_the_current_plan_and_records_it() {
    if !have_ffmpeg() {
        eprintln!("skipped: ffmpeg not found");
        return;
    }
    let d = tempfile::tempdir().unwrap();
    std::env::set_var("CAMHUB_DATA_DIR", d.path().join("data"));
    let b = Board::at(d.path().join("crew"));
    let clip: PathBuf = support::make_clip(d.path(), "src.mp4", 2, 320, 240);
    let clip = clip.to_string_lossy().into_owned();
    let j = b.start_job_by("square cut", &[clip.clone()], Some("1:1"), Some(OWNER)).unwrap();
    let j = b.claim_task(&j.id, "editor", "editor-1").unwrap();
    let plan = json!({ "name": "Square", "aspect": "1:1", "segments": [{ "path": clip, "in_s": 0.0, "out_s": 1.0 }] });
    b.submit_task(&j.id, "editor", "editor-1", &json!({ "plan": plan }), j.version).unwrap();

    let out = render_job_into(&b, &j.id, &d.path().join("out"), &NoProgress).unwrap();
    let info = camhub_core::edit::probe_path(Path::new(&out)).unwrap();
    assert_eq!((info.width, info.height), (1080, 1080), "{info:?}");
    let j = b.get_job(&j.id).unwrap();
    assert_eq!(j.rendered.as_ref().unwrap().path, out);
    let det = job_detail(&j, j.updated_at);
    assert!(det.rendered_is_current);
    assert_eq!(det.job.status, "rendered");
    // A new plan makes the render out of date.
    update_plan_with(&b, &j.id, &[seg(&clip, 0.5, 1.5)], None, |p| camhub_core::edit::probe_path(p).map(|i| i.duration_s)).unwrap();
    let j = b.get_job(&j.id).unwrap();
    assert!(!job_detail(&j, j.updated_at).rendered_is_current);
    assert_eq!(job_status(&j), "plan ready");
}
