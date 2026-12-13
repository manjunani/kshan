//! kshan-mcp crew tools and the one_prompt_video prompt, over stdio. Offline: publishing is only
//! ever refused or denied here, and upload URLs point at a closed local port as a second guard.
//! Parts that need a real clip run only when ffmpeg is available.

mod support_mcp;

use camhub_core::agentlink::{audit_log, decide_approval, pending_approvals, set_agent_link_settings, AgentLinkSettings};
use camhub_core::edit::ffmpeg_path;
use serde_json::{json, Value};
use std::process::Command;
use std::time::{Duration, Instant};
use support_mcp::{result_text, Server};

fn have_ffmpeg() -> bool {
    Command::new(ffmpeg_path()).arg("-version").output().is_ok_and(|o| o.status.success())
}

fn call(s: &mut Server, id: i64, tool: &str, args: Value) -> Value {
    s.call(id, "tools/call", json!({ "name": tool, "arguments": args }))
}

fn body(v: &Value) -> Value {
    serde_json::from_str(&result_text(v)).unwrap_or(Value::Null)
}

fn is_error(v: &Value) -> bool {
    v["result"]["isError"] == true
}

/// Sends a tool call that needs approval, answers it with `approve`, returns (summary, reply).
fn call_and_decide(s: &mut Server, id: i64, tool: &str, args: Value, approve: bool) -> (String, Value) {
    s.send(json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": { "name": tool, "arguments": args } }));
    let deadline = Instant::now() + Duration::from_secs(10);
    let req = loop {
        if let Some(r) = pending_approvals().unwrap().into_iter().next() {
            break r;
        }
        assert!(Instant::now() < deadline, "no approval request appeared for {tool}");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(req.tool, tool);
    decide_approval(req.id, approve).unwrap();
    (req.summary, s.wait(id, Duration::from_secs(90)))
}

#[test]
fn crew_tools_prompt_and_publish_gates() {
    let data = tempfile::tempdir().unwrap();
    std::env::set_var("CAMHUB_DATA_DIR", data.path());
    std::env::set_var("CAMHUB_LOG_DIR", data.path());
    set_agent_link_settings(AgentLinkSettings { enabled: true }).unwrap();
    let ff = have_ffmpeg();
    let closed = "http://127.0.0.1:9/";
    let mut s = Server::start(
        &[
            ("CAMHUB_DATA_DIR", data.path().as_os_str()),
            ("CAMHUB_LOG_DIR", data.path().as_os_str()),
            ("CAMHUB_APPROVAL_TIMEOUT_S", "5".as_ref()),
            ("CAMHUB_YOUTUBE_UPLOAD_URL", closed.as_ref()),
            ("CAMHUB_GOOGLE_TOKEN_URL", closed.as_ref()),
        ],
        "lead-agent",
    );

    // Tools and the prompt are listed.
    let list = s.call(2, "tools/list", json!({}));
    let tools = list["result"]["tools"].as_array().unwrap();
    for t in ["start_video_job", "get_video_job", "claim_task", "submit_task", "publish_video", "render_edit"] {
        assert!(tools.iter().any(|x| x["name"] == t), "{t} missing");
    }
    let prompts = s.call(3, "prompts/list", json!({}));
    let p = &prompts["result"]["prompts"][0];
    assert_eq!(p["name"], "one_prompt_video");
    assert_eq!(p["arguments"][0]["name"], "request");
    let got = s.call(4, "prompts/get", json!({ "name": "one_prompt_video", "arguments": { "request": "A 30 second recap, unlisted" } }));
    let text = got["result"]["messages"][0]["content"]["text"].as_str().unwrap().to_string();
    assert_eq!(got["result"]["messages"][0]["role"], "user");
    for want in ["A 30 second recap, unlisted", "start_video_job", "claim_task", "submit_task", "expected_version", "render_edit", "publish_video", "\"private\"", "subagents"] {
        assert!(text.contains(want), "prompt misses {want}: {text}");
    }
    assert_eq!(s.call(5, "prompts/get", json!({ "name": "one_prompt_video", "arguments": {} }))["error"]["code"], -32602);
    assert_eq!(s.call(6, "prompts/get", json!({ "name": "nope" }))["error"]["code"], -32602);

    // A job, two agents racing for one role, and a stale version.
    let r = call(&mut s, 10, "start_video_job", json!({ "prompt": "A 30 second recap of my ride" }));
    assert!(!is_error(&r), "{r}");
    let job = body(&r);
    let id = job["id"].as_str().unwrap().to_string();
    assert_eq!(job["version"], 1);
    assert_eq!(job["claim_stale_after_s"], 900);
    let r = call(&mut s, 11, "claim_task", json!({ "job_id": id, "role": "writer", "agent": "writer-1" }));
    assert_eq!(body(&r)["version"], 2);
    let r = call(&mut s, 12, "claim_task", json!({ "job_id": id, "role": "writer", "agent": "writer-2" }));
    assert!(is_error(&r) && result_text(&r).contains("claim conflict"), "{r}");
    let r = call(&mut s, 13, "submit_task", json!({ "job_id": id, "role": "writer", "agent": "writer-1",
        "result": { "title": "Ride recap", "description": "Morning loop.", "tags": ["gopro"] }, "expected_version": 1 }));
    assert!(is_error(&r) && result_text(&r).contains("version conflict"), "{r}");
    let r = call(&mut s, 14, "submit_task", json!({ "job_id": id, "role": "writer", "agent": "writer-1",
        "result": { "title": "Ride recap", "description": "Morning loop.", "tags": ["gopro"] }, "expected_version": 2 }));
    assert!(!is_error(&r), "{r}");
    assert_eq!(body(&r)["tasks"][2]["status"], "done");
    // An editor plan is checked against the clips on disk.
    call(&mut s, 15, "claim_task", json!({ "job_id": id, "role": "editor", "agent": "editor-1" }));
    let v = body(&call(&mut s, 16, "get_video_job", json!({ "job_id": id })))["version"].as_u64().unwrap();
    let r = call(&mut s, 17, "submit_task", json!({ "job_id": id, "role": "editor", "agent": "editor-1", "expected_version": v,
        "result": { "plan": { "name": "Ride", "aspect": "16:9", "segments": [{ "path": "/no/such/clip.mp4", "in_s": 0, "out_s": 2 }] } } }));
    assert!(is_error(&r) && result_text(&r).contains("no such local file"), "{r}");
    // Not reviewed: publish is refused without asking.
    let r = call(&mut s, 18, "publish_video", json!({ "job_id": id }));
    assert!(is_error(&r) && result_text(&r).contains("reviewer has not passed"), "{r}");
    let r = call(&mut s, 19, "publish_video", json!({ "job_id": id, "privacy": "everyone" }));
    assert!(is_error(&r) && result_text(&r).contains("privacy must be"), "{r}");
    assert!(pending_approvals().unwrap().is_empty());

    if ff {
        let clip = data.path().join("ride.mp4");
        let st = Command::new(ffmpeg_path())
            .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"])
            .args(["-f", "lavfi", "-i", "testsrc=size=320x240:rate=25:duration=6"])
            .args(["-f", "lavfi", "-i", "sine=frequency=440:duration=6"])
            .args(["-c:v", "mpeg4", "-q:v", "8", "-c:a", "aac", "-shortest"])
            .arg(&clip)
            .status()
            .unwrap();
        assert!(st.success());
        let plan = json!({ "name": "Ride recap", "aspect": "16:9", "segments": [{ "path": clip, "in_s": 1.0, "out_s": 3.0 }] });
        let v = body(&call(&mut s, 30, "get_video_job", json!({ "job_id": id })))["version"].as_u64().unwrap();
        let r = call(&mut s, 31, "submit_task", json!({ "job_id": id, "role": "editor", "agent": "editor-1", "expected_version": v, "result": { "plan": plan } }));
        assert!(!is_error(&r), "{r}");
        call(&mut s, 32, "claim_task", json!({ "job_id": id, "role": "reviewer", "agent": "reviewer-1" }));
        let v = body(&call(&mut s, 33, "get_video_job", json!({ "job_id": id })))["version"].as_u64().unwrap();
        let r = call(&mut s, 34, "submit_task", json!({ "job_id": id, "role": "reviewer", "agent": "reviewer-1", "expected_version": v, "result": { "passed": true, "notes": "fits" } }));
        assert_eq!(body(&r)["review_passed"], true, "{r}");
        // Reviewed but not rendered.
        let r = call(&mut s, 35, "publish_video", json!({ "job_id": id }));
        assert!(is_error(&r) && result_text(&r).contains("nothing rendered"), "{r}");
        // A plan other than the editor's is refused for a job render.
        let other = json!({ "name": "Other", "aspect": "16:9", "segments": [{ "path": clip, "in_s": 0.0, "out_s": 1.0 }] });
        let r = call(&mut s, 36, "render_edit", json!({ "job_id": id, "plan": other }));
        assert!(is_error(&r) && result_text(&r).contains("differs"), "{r}");
        // Render the job's plan with approval; the file is recorded on the job.
        let (summary, r) = call_and_decide(&mut s, 37, "render_edit", json!({ "job_id": id }), true);
        assert!(summary.contains("2-second 16:9 edit"), "{summary}");
        assert!(!is_error(&r), "{r}");
        let path = body(&r)["path"].as_str().unwrap().to_string();
        let job = body(&call(&mut s, 38, "get_video_job", json!({ "job_id": id })));
        assert_eq!(job["rendered"]["path"], path);
        // Publish asks; the user denies; nothing is queued.
        let (summary, r) = call_and_decide(&mut s, 39, "publish_video", json!({ "job_id": id }), false);
        assert_eq!(summary, "lead-agent (self-reported) wants to upload \"Ride recap\" to YouTube as private: Ride recap.mp4");
        assert!(is_error(&r) && result_text(&r).contains("denied by the user"), "{r}");
        let job = body(&call(&mut s, 40, "get_video_job", json!({ "job_id": id })));
        assert!(job["publish"].is_null(), "{job}");
        let qdb = rusqlite::Connection::open(data.path().join("publish.db")).unwrap();
        let n: i64 = qdb.query_row("SELECT COUNT(*) FROM jobs", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
    } else {
        eprintln!("ffmpeg not found: skipping the render and approval parts");
    }

    // Switch off: every crew tool refuses.
    set_agent_link_settings(AgentLinkSettings::default()).unwrap();
    for (n, tool) in [(50, "start_video_job"), (51, "get_video_job"), (52, "publish_video")] {
        let r = call(&mut s, n, tool, json!({ "job_id": id, "prompt": "x" }));
        assert_eq!(result_text(&r), "Agent Link is off");
    }
    assert!(pending_approvals().unwrap().is_empty());

    let rows = audit_log(200).unwrap();
    let publish: Vec<&str> = rows.iter().rev().filter(|r| r.tool == "publish_video").map(|r| r.decision.as_str()).collect();
    let want: Vec<&str> = if ff { vec!["error", "error", "error", "denied", "off"] } else { vec!["error", "error", "off"] };
    assert_eq!(publish, want);
    assert!(rows.iter().any(|r| r.tool == "claim_task" && r.decision == "auto"));
    assert!(rows.iter().any(|r| r.tool == "submit_task" && r.decision == "error"));
}
