//! kshan-mcp editing tools: find_highlights, propose_edit, render_edit (approval, switch, audit).
//! Offline. Parts that need real clips run only when ffmpeg is available.

mod support_mcp;

use camhub_core::agentlink::{audit_log, decide_approval, pending_approvals, set_agent_link_settings, AgentLinkSettings};
use camhub_core::edit::{ffmpeg_path, probe_path};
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

/// Sends render_edit and answers the approval prompt with `approve`; returns the reply.
fn render_and_decide(s: &mut Server, id: i64, plan: &Value, approve: bool) -> Value {
    s.send(json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": { "name": "render_edit", "arguments": { "plan": plan } } }));
    let deadline = Instant::now() + Duration::from_secs(5);
    let req = loop {
        if let Some(r) = pending_approvals().unwrap().into_iter().next() {
            break r;
        }
        assert!(Instant::now() < deadline, "no approval request appeared");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(req.tool, "render_edit");
    assert!(req.summary.starts_with("test-agent (self-reported) wants to render a 3-second 9:16 edit from 1 clip"), "{}", req.summary);
    decide_approval(req.id, approve).unwrap();
    s.wait(id, Duration::from_secs(60))
}

#[test]
fn editing_tools_need_the_switch_and_render_needs_approval() {
    let data = tempfile::tempdir().unwrap();
    std::env::set_var("CAMHUB_DATA_DIR", data.path());
    std::env::set_var("CAMHUB_LOG_DIR", data.path());
    set_agent_link_settings(AgentLinkSettings { enabled: true }).unwrap();
    let ff = have_ffmpeg();

    let clips = tempfile::tempdir().unwrap();
    let clip = clips.path().join("loud.mp4");
    if ff {
        let st = Command::new(ffmpeg_path())
            .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"])
            .args(["-f", "lavfi", "-i", "testsrc=size=320x240:rate=25:duration=12"])
            .args(["-f", "lavfi", "-i", "sine=frequency=440:duration=12"])
            .args(["-af", "volume=0.02,volume=40:enable='between(t,6,8)'"])
            .args(["-c:v", "mpeg4", "-q:v", "8", "-c:a", "aac", "-shortest"])
            .arg(&clip)
            .status()
            .unwrap();
        assert!(st.success());
    }
    let clip_s = clip.to_string_lossy().into_owned();
    let exports = data.path().join("exports").join("studio");

    let mut s = Server::start(
        &[
            ("CAMHUB_DATA_DIR", data.path().as_os_str()),
            ("CAMHUB_LOG_DIR", data.path().as_os_str()),
            ("CAMHUB_APPROVAL_TIMEOUT_S", "2".as_ref()),
        ],
        "test-agent",
    );
    let list = s.call(2, "tools/list", json!({}));
    let tools = list["result"]["tools"].as_array().unwrap();
    for t in ["find_highlights", "propose_edit", "render_edit"] {
        assert!(tools.iter().any(|x| x["name"] == t), "{t} missing");
    }
    let mut want: Vec<(&str, &str)> = Vec::new();

    // Invalid plans: listed problems from propose_edit, refusal (and no prompt) from render_edit.
    let bad = json!({ "name": "../x", "aspect": "16:9", "segments": [{ "path": "/no/such/clip.mp4", "in_s": 0, "out_s": 2 }] });
    let r = call(&mut s, 3, "propose_edit", json!({ "plan": bad }));
    assert!(r["result"].get("isError").is_none(), "{r}");
    let b = body(&r);
    assert_eq!(b["valid"], false);
    assert_eq!(b["errors"].as_array().unwrap().len(), 2, "{b}");
    want.push(("propose_edit", "auto"));
    let r = call(&mut s, 4, "render_edit", json!({ "plan": bad }));
    assert_eq!(r["result"]["isError"], true);
    assert!(result_text(&r).contains("invalid"), "{r}");
    want.push(("render_edit", "error"));
    let r = call(&mut s, 5, "propose_edit", json!({ "plan": { "name": "x" } }));
    assert_eq!(r["result"]["isError"], true);
    want.push(("propose_edit", "error"));
    let r = call(&mut s, 6, "find_highlights", json!({ "path": "/etc/hosts" }));
    assert_eq!(r["result"]["isError"], true);
    assert!(result_text(&r).contains("not a video file"), "{r}");
    want.push(("find_highlights", "error"));
    assert!(pending_approvals().unwrap().is_empty());

    let good = json!({ "name": "Agent cut", "aspect": "9:16", "segments": [
        { "path": clip_s, "in_s": 6.0, "out_s": 8.0 }, { "path": clip_s, "in_s": 0.0, "out_s": 1.0 } ] });
    if ff {
        let r = call(&mut s, 7, "find_highlights", json!({ "path": clip_s }));
        assert!(r["result"].get("isError").is_none(), "{r}");
        let h = body(&r)["highlights"].as_array().unwrap().clone();
        assert_eq!(h[0]["reason"], "loud moment", "{h:?}");
        want.push(("find_highlights", "auto"));

        let r = call(&mut s, 8, "propose_edit", json!({ "plan": good }));
        let b = body(&r);
        assert_eq!(b["valid"], true, "{b}");
        assert_eq!(b["total_s"], 3.0);
        assert_eq!(b["plan"]["segments"].as_array().unwrap().len(), 2);
        want.push(("propose_edit", "auto"));

        // Nobody answers: expires, nothing written.
        let t0 = Instant::now();
        let r = call(&mut s, 9, "render_edit", json!({ "plan": good }));
        assert!(t0.elapsed() >= Duration::from_secs(2));
        assert_eq!(r["result"]["isError"], true);
        assert!(result_text(&r).contains("expired"), "{r}");
        want.push(("render_edit", "expired"));
        // Denied: nothing written.
        let r = render_and_decide(&mut s, 10, &good, false);
        assert!(result_text(&r).contains("denied"), "{r}");
        want.push(("render_edit", "denied"));
        assert!(!exports.exists() || std::fs::read_dir(&exports).unwrap().next().is_none());

        // Approved: a new MP4 in the exports folder.
        let r = render_and_decide(&mut s, 11, &good, true);
        assert!(r["result"].get("isError").is_none(), "{r}");
        let path = body(&r)["path"].as_str().unwrap().to_string();
        assert!(std::fs::canonicalize(&path).unwrap().starts_with(std::fs::canonicalize(&exports).unwrap()), "{path}");
        let info = probe_path(std::path::Path::new(&path)).unwrap();
        assert_eq!((info.width, info.height), (1080, 1920));
        assert!((info.duration_s - 3.0).abs() < 0.3, "{}", info.duration_s);
        want.push(("render_edit", "approved"));
    } else {
        eprintln!("ffmpeg not found: skipping the clip-based parts");
    }

    // Switch off: every editing tool refuses, no prompt.
    set_agent_link_settings(AgentLinkSettings::default()).unwrap();
    for (id, tool) in [(20, "find_highlights"), (21, "propose_edit"), (22, "render_edit")] {
        let args = if tool == "find_highlights" { json!({ "path": clip_s }) } else { json!({ "plan": good }) };
        let r = call(&mut s, id, tool, args);
        assert_eq!(r["result"]["isError"], true);
        assert_eq!(result_text(&r), "Agent Link is off");
        want.push((tool, "off"));
    }
    assert!(pending_approvals().unwrap().is_empty());

    let rows = audit_log(50).unwrap();
    let seen: Vec<(String, String)> = rows.iter().rev().map(|r| (r.tool.clone(), r.decision.clone())).collect();
    let want: Vec<(String, String)> = want.iter().map(|(t, d)| (t.to_string(), d.to_string())).collect();
    assert_eq!(seen, want);
    if ff {
        let rendered = rows.iter().find(|r| r.tool == "render_edit" && r.decision == "approved").unwrap();
        assert!(rendered.note.starts_with("rendered ") && rendered.note.ends_with("Agent cut.mp4"), "{}", rendered.note);
    }
}
