//! kshan-mcp under the owner's rules: the new tools (list_sources, add_source, remove_source,
//! list_library, export_clip, list_recipes, set_recipe_enabled, get_rules), Never / Ask / Allow,
//! quiet hours, and the timeline of what happened. Offline; the export part needs ffmpeg.

mod support_mcp;

use camhub_core::agentlink::{audit_log, decide_approval, pending_approvals, set_agent_link_settings, AgentLinkSettings};
use camhub_core::edit::ffmpeg_path;
use camhub_core::harness::rules::{self};
use camhub_core::harness::{harness_dir, harness_timeline, recipes, AgentRules, RuleMode, ToolRule};
use chrono::Timelike;
use serde_json::{json, Value};
use std::process::Command;
use std::time::{Duration, Instant};
use support_mcp::{result_text, Server};

const AGENT: &str = "harness-agent";

/// The tests here share CAMHUB_DATA_DIR (a process-wide variable): one at a time.
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn call(s: &mut Server, id: i64, tool: &str, args: Value) -> Value {
    s.call(id, "tools/call", json!({ "name": tool, "arguments": args }))
}

fn body(v: &Value) -> Value {
    serde_json::from_str(&result_text(v)).unwrap_or(Value::Null)
}

fn is_error(v: &Value) -> bool {
    v["result"]["isError"] == true
}

/// Sends a call, waits for its approval request and decides it as the owner.
fn decided(s: &mut Server, id: i64, tool: &str, args: Value, approve: bool) -> (Value, String) {
    s.send(json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": { "name": tool, "arguments": args } }));
    let deadline = Instant::now() + Duration::from_secs(15);
    let req = loop {
        if let Some(r) = pending_approvals().unwrap().into_iter().next() {
            break r;
        }
        assert!(Instant::now() < deadline, "no approval request for {tool}");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(req.tool, tool);
    decide_approval(req.id, approve).unwrap();
    (s.wait(id, Duration::from_secs(20)), req.summary)
}

/// Rules for AGENT. An agent's set can only be stricter than the rules for everyone, so the
/// modes are set for everyone too (Allow must be allowed there to take effect).
fn save_agent_rules(tools: &[(&str, RuleMode)], limits: rules::RuleLimits) {
    let mut r = rules::default_rules();
    for (t, m) in tools {
        if let Some(x) = r.default_rules.tools.iter_mut().find(|x| x.tool == *t) {
            x.mode = *m;
        }
    }
    r.agents.push(AgentRules {
        agent: AGENT.into(),
        tools: tools.iter().map(|(t, m)| ToolRule { tool: t.to_string(), mode: *m }).collect(),
        limits,
    });
    rules::save_in(&harness_dir(), r).unwrap();
}

#[test]
fn rules_gate_the_new_tools() {
    let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let data = tempfile::tempdir().unwrap();
    std::env::set_var("CAMHUB_DATA_DIR", data.path());
    std::env::set_var("CAMHUB_LOG_DIR", data.path());
    set_agent_link_settings(AgentLinkSettings { enabled: true }).unwrap();
    let folder = data.path().join("sd-card");
    std::fs::create_dir_all(&folder).unwrap();

    let mut s = Server::start(
        &[
            ("CAMHUB_DATA_DIR", data.path().as_os_str()),
            ("CAMHUB_LOG_DIR", data.path().as_os_str()),
            // Nothing listens here: the camera is "not connected".
            ("CAMHUB_CAMERA_URL", "http://127.0.0.1:9".as_ref()),
            ("CAMHUB_APPROVAL_TIMEOUT_S", "10".as_ref()),
        ],
        AGENT,
    );
    let list = s.call(2, "tools/list", json!({}));
    let names: Vec<String> = list["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str().map(String::from)).collect();
    for t in ["list_sources", "add_source", "remove_source", "list_library", "export_clip", "list_recipes", "set_recipe_enabled", "get_rules"] {
        assert!(names.iter().any(|n| n == t), "{t} missing");
    }

    // get_rules covers every tool the server offers, read-only.
    let r = body(&call(&mut s, 3, "get_rules", json!({})));
    let ruled: Vec<&str> = r["tools"].as_array().unwrap().iter().filter_map(|t| t["tool"].as_str()).collect();
    for n in &names {
        assert!(ruled.contains(&n.as_str()), "{n} has no rule");
    }
    assert_eq!(r["agent"], format!("{AGENT} (self-reported)"));
    assert_eq!(r["rule_set"], "everyone");
    assert!(!names.iter().any(|n| n.contains("set_rules") || n.contains("set_harness")), "agents cannot change rules");

    // Sources: add asks the owner (default Ask).
    assert_eq!(body(&call(&mut s, 4, "list_sources", json!({}))), json!([]));
    // A link to the folder: the card shows (and Kshan stores) the real folder.
    let link = data.path().join("link-to-card");
    std::os::unix::fs::symlink(&folder, &link).unwrap();
    let real = std::fs::canonicalize(&folder).unwrap().to_string_lossy().into_owned();
    let (added, summary) = decided(&mut s, 5, "add_source", json!({ "path": link, "label": "SD card" }), true);
    assert!(summary.contains("wants to add the folder") && summary.contains(&real), "{summary}");
    let src = body(&added);
    let src_id = src["id"].as_str().unwrap().to_string();
    assert_eq!(src["label"], "SD card");
    assert_eq!(src["path"], real.as_str());
    // The same folder again is refused before anything is asked; the disk root too.
    let r = call(&mut s, 50, "add_source", json!({ "path": folder }));
    assert!(is_error(&r) && result_text(&r).contains("already added"), "{r}");
    let r = call(&mut s, 51, "add_source", json!({ "path": "/" }));
    assert!(is_error(&r) && result_text(&r).contains("cannot be added"), "{r}");
    assert!(pending_approvals().unwrap().is_empty());
    assert_eq!(body(&call(&mut s, 6, "list_sources", json!({})))[0]["id"], src_id.as_str());

    // Library: no camera, one empty folder, no backups.
    let lib = body(&call(&mut s, 7, "list_library", json!({})));
    assert_eq!(lib["camera_connected"], false);
    assert_eq!((lib["folders"].clone(), lib["backups"].clone()), (json!([]), json!([])));
    let only = body(&call(&mut s, 8, "list_library", json!({ "include": ["backups"] })));
    assert!(only.get("camera").is_none() && only.get("backups").is_some());
    assert!(is_error(&call(&mut s, 9, "list_library", json!({ "include": ["photos"] }))));

    // Never refuses with a clear message, without asking.
    save_agent_rules(&[("remove_source", RuleMode::Never)], Default::default());
    let r = call(&mut s, 10, "remove_source", json!({ "id": src_id }));
    assert!(is_error(&r) && result_text(&r).contains("never"), "{r}");
    assert!(pending_approvals().unwrap().is_empty());
    // Allow runs without asking; the files stay.
    save_agent_rules(&[("remove_source", RuleMode::Allow)], Default::default());
    let r = body(&call(&mut s, 11, "remove_source", json!({ "id": src_id })));
    assert_eq!(r["removed"], true);
    assert!(folder.is_dir());

    // Recipes: the ready three, off; turning one on asks the owner.
    let rs = body(&call(&mut s, 12, "list_recipes", json!({})));
    assert_eq!(rs.as_array().unwrap().len(), 3);
    assert!(rs.as_array().unwrap().iter().all(|r| r["enabled"] == false));
    let (denied, _) = decided(&mut s, 13, "set_recipe_enabled", json!({ "id": "ready-backup-on-connect", "enabled": true }), false);
    assert!(is_error(&denied) && result_text(&denied).contains("denied"));
    assert!(!recipes::load_in(&harness_dir())[0].enabled);
    let (ok, summary) = decided(&mut s, 14, "set_recipe_enabled", json!({ "id": "ready-backup-on-connect", "enabled": true }), true);
    assert!(summary.contains("turn on the recipe"), "{summary}");
    assert_eq!(body(&ok)["enabled"], true);
    assert!(recipes::load_in(&harness_dir())[0].enabled);

    // export_clip: a bad clip fails before any approval is asked for.
    let r = call(&mut s, 15, "export_clip", json!({ "path": "/no/such/clip.mp4", "start_s": 0, "end_s": 2 }));
    assert!(is_error(&r) && result_text(&r).contains("export_clip was not run"), "{r}");
    assert!(pending_approvals().unwrap().is_empty());

    // Quiet hours right now: actions refused, reads fine.
    let now = chrono::Local::now();
    let m = now.hour() * 60 + now.minute();
    save_agent_rules(&[], rules::RuleLimits { quiet_start_minute: Some((m + 1439) % 1440), quiet_end_minute: Some((m + 3) % 1440), ..Default::default() });
    let r = call(&mut s, 16, "add_source", json!({ "path": folder }));
    assert!(is_error(&r) && result_text(&r).contains("Quiet hours"), "{r}");
    assert!(!is_error(&call(&mut s, 17, "list_sources", json!({}))));

    // export_clip on a real clip, allowed by rules (needs ffmpeg).
    if Command::new(ffmpeg_path()).arg("-version").output().is_ok_and(|o| o.status.success()) {
        let clip = data.path().join("clip.mp4");
        let st = Command::new(ffmpeg_path())
            .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"])
            .args(["-f", "lavfi", "-i", "testsrc=size=320x240:rate=25:duration=4"])
            .args(["-f", "lavfi", "-i", "sine=frequency=440:duration=4"])
            .args(["-c:v", "mpeg4", "-q:v", "8", "-c:a", "aac", "-shortest"])
            .arg(&clip)
            .status()
            .unwrap();
        assert!(st.success());
        save_agent_rules(&[("export_clip", RuleMode::Allow)], Default::default());
        let r = call(&mut s, 18, "export_clip", json!({ "path": clip, "start_s": 1, "end_s": 3, "aspect": "9:16" }));
        assert!(!is_error(&r), "{r}");
        let out = body(&r);
        let path = out["path"].as_str().unwrap();
        assert!(std::path::Path::new(path).is_file());
        assert!(path.ends_with("clip export.mp4"), "{path}");
        assert_eq!(out["aspect"], "9:16");
        assert!(clip.is_file(), "the source stays");
        let now = chrono::Local::now().naive_local();
        let used = rules::day_usage_in(&harness_dir(), AGENT, now);
        assert!(used.mine > 0 && used.everyone >= used.mine, "counts toward the daily limit: {used:?}");
        // The estimate was replaced by the real size.
        assert_eq!(used.mine, std::fs::metadata(path).unwrap().len());
        // A limit smaller than the render's estimate refuses it before ffmpeg runs.
        save_agent_rules(&[("export_clip", RuleMode::Allow)], rules::RuleLimits { max_gb_per_day: Some(0.004), ..Default::default() });
        let r = call(&mut s, 19, "export_clip", json!({ "path": clip, "start_s": 0, "end_s": 3, "name": "too big" }));
        assert!(is_error(&r) && result_text(&r).contains("Daily limit"), "{r}");
        assert!(!harness_dir().join("../exports/studio/too big.mp4").exists());
    } else {
        eprintln!("ffmpeg not found: skipping the export part");
    }

    // Every call is in the audit log with its decision, and in the timeline.
    let log = audit_log(200).unwrap();
    let has = |tool: &str, decision: &str| log.iter().any(|e| e.tool == tool && e.decision == decision);
    assert!(has("add_source", "approved") && has("remove_source", "blocked") && has("remove_source", "allowed"), "{log:?}");
    assert!(has("set_recipe_enabled", "denied") && has("set_recipe_enabled", "approved") && has("get_rules", "auto"));
    let feed = harness_timeline(100, None).unwrap();
    let recipe_on = feed.iter().find(|e| e.what == "Turn a recipe on or off" && e.result == "approved by you").unwrap();
    assert_eq!(recipe_on.undo_token.as_deref(), Some("recipe_off:ready-backup-on-connect"));
    assert!(feed.iter().any(|e| e.what == "Remove an SD card or folder from Kshan" && e.result.starts_with("refused by your rules")));
}

#[test]
fn reserved_client_names_become_unknown_agent() {
    let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let data = tempfile::tempdir().unwrap();
    std::env::set_var("CAMHUB_DATA_DIR", data.path());
    std::env::set_var("CAMHUB_LOG_DIR", data.path());
    set_agent_link_settings(AgentLinkSettings { enabled: true }).unwrap();
    for name in ["Recipe: Back up when the camera is plugged in", "you", "Kshan (built-in)"] {
        let mut s = Server::start(
            &[("CAMHUB_DATA_DIR", data.path().as_os_str()), ("CAMHUB_LOG_DIR", data.path().as_os_str())],
            name,
        );
        let r = body(&call(&mut s, 2, "get_rules", json!({})));
        assert_eq!(r["agent"], "unknown agent (self-reported)", "{name}");
    }
}
