//! kshan-mcp: Kshan's Agent Link as a local MCP server.
//!
//! Stdio, JSON-RPC 2.0, one message per line, protocol 2025-06-18. Tools that capture data or write
//! files (snapshot, record_clip, render_edit) wait for Approve/Deny in the Kshan app; every
//! tools/call writes an audit row. The caller is the `clientInfo.name` sent with initialize.
//!
//! Env: CAMHUB_DATA_DIR (shared with the app), CAMHUB_CAMERA_URL (fixed camera address),
//! CAMHUB_APPROVAL_TIMEOUT_S (default 60).

use base64::Engine;
use camhub_core::agentlink::{self, store, ApprovalOutcome, OFF_MSG};
use camhub_core::coach::list_takes;
use camhub_core::common::NoProgress;
use camhub_core::studio;
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const PROTOCOL: &str = "2025-06-18";

type Out = Arc<Mutex<std::io::Stdout>>;

fn write(out: &Out, msg: &Value) {
    let mut o = out.lock().unwrap_or_else(|e| e.into_inner());
    let _ = writeln!(o, "{msg}");
    let _ = o.flush();
}

fn reply(out: &Out, id: Value, result: Value) {
    write(out, &json!({ "jsonrpc": "2.0", "id": id, "result": result }));
}

fn error(out: &Out, id: Value, code: i64, message: &str) {
    write(out, &json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }));
}

fn tools() -> Value {
    let none = json!({ "type": "object", "properties": {}, "additionalProperties": false });
    let tools = json!([
        { "name": "camera_status", "description": "Battery, free SD space, recording and heat state of the GoPro.", "inputSchema": none },
        { "name": "list_clips", "description": "Clips on the camera: name, path, size in bytes and creation time.", "inputSchema": none },
        { "name": "latest_take_feedback", "description": "Numbers and transcript of the latest practice-coach take (text only).", "inputSchema": none },
        { "name": "snapshot", "description": "A JPEG from the camera: the live viewfinder frame when the Camera screen is open (under 5 s old), else the thumbnail of the newest clip. Needs the user's approval in Kshan.", "inputSchema": none },
        { "name": "record_clip", "description": "Records a clip of 1 to 60 seconds and returns its name. Needs the user's approval in Kshan.",
          "inputSchema": { "type": "object", "properties": { "seconds": { "type": "integer", "minimum": 1, "maximum": 60 } }, "required": ["seconds"], "additionalProperties": false } },
        { "name": "find_highlights", "description": "Best moments in a local clip (downloaded or imported) from GoPro motion telemetry and audio loudness: start_s, end_s, score 0-1 and reason, best first.",
          "inputSchema": { "type": "object", "properties": { "path": { "type": "string", "description": "Absolute path of a local video file." } }, "required": ["path"], "additionalProperties": false } },
        { "name": "propose_edit", "description": "Checks a non-destructive edit plan against the clips and returns it with its total duration, or the list of problems. Renders nothing.",
          "inputSchema": { "type": "object", "properties": { "plan": plan_schema() }, "required": ["plan"], "additionalProperties": false } },
        { "name": "render_edit", "description": "Renders an edit plan (trims each segment and joins them) into a new MP4 in Kshan's exports folder and returns its path. Source clips are never changed. Needs the user's approval in Kshan.",
          "inputSchema": { "type": "object", "properties": { "plan": plan_schema() }, "required": ["plan"], "additionalProperties": false } },
    ]);
    tools
}

/// JSON schema of an edit plan (see `camhub_core::studio::EditPlan`).
fn plan_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "name": { "type": "string", "description": "Output file name without extension: letters, digits, spaces, '-', '_', '.'; at most 80 characters." },
            "aspect": { "type": "string", "enum": ["16:9", "9:16"] },
            "segments": {
                "type": "array", "minItems": 1, "maxItems": studio::MAX_SEGMENTS,
                "description": "Played in order; at most 10 minutes in total.",
                "items": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string", "description": "Absolute path of a local clip." },
                        "in_s": { "type": "number", "minimum": 0 },
                        "out_s": { "type": "number" }
                    },
                    "required": ["path", "in_s", "out_s"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["name", "aspect", "segments"],
        "additionalProperties": false
    })
}

/// What a tool produced: MCP content blocks.
struct Done {
    content: Vec<Value>,
}

fn text(t: impl Into<String>) -> Done {
    Done { content: vec![json!({ "type": "text", "text": t.into() })] }
}

fn camera_status() -> Result<Done, String> {
    let cam = agentlink::camera().map_err(|e| e.to_string())?;
    agentlink::camera_status_text(&cam).map(text).map_err(|e| e.to_string())
}

fn list_clips() -> Result<Done, String> {
    let cam = agentlink::camera().map_err(|e| e.to_string())?;
    let mut items = cam.media_list().map_err(|e| e.to_string())?;
    items.sort_by_key(|m| m.created_unix);
    let clips: Vec<Value> = items
        .iter()
        .map(|m| json!({ "name": m.name, "path": m.path, "size_bytes": m.size_bytes, "created_unix": m.created_unix }))
        .collect();
    Ok(text(Value::Array(clips).to_string()))
}

fn latest_take_feedback() -> Result<Done, String> {
    let takes = list_takes().map_err(|e| e.to_string())?;
    let Some(t) = takes.last() else { return Ok(text("No practice takes yet.")) };
    let fillers: Vec<String> = t.stats.filler_breakdown.iter().map(|f| format!("{} x{}", f.word, f.count)).collect();
    let eye = t.stats.eye_contact_ratio.map(|r| format!("{:.0}%", r * 100.0)).unwrap_or_else(|| "not measured".into());
    Ok(text(format!(
        "Take {} (unix {}), {:.0} s\nWords: {}, {:.0} per minute\nFillers: {} ({:.1}/min){}\nPauses over 2 s: {}, longest {:.1} s\nEye contact: {eye}\nTranscript:\n{}",
        t.id,
        t.created_at,
        t.duration_s,
        t.stats.words,
        t.stats.words_per_minute,
        t.stats.fillers,
        t.stats.fillers_per_minute,
        if fillers.is_empty() { String::new() } else { format!(": {}", fillers.join(", ")) },
        t.stats.pauses_over_2s,
        t.stats.longest_pause_s,
        t.transcript
    )))
}

/// A live frame counts as fresh for this long.
const LIVE_FRAME_MAX_AGE: Duration = Duration::from_secs(5);

/// The viewfinder's saved frame and its age, when it was written less than 5 s ago.
fn fresh_live_frame() -> Option<(Vec<u8>, Duration)> {
    let path = camhub_core::viewfinder::live_frame_path();
    let modified = std::fs::metadata(&path).ok()?.modified().ok()?;
    // A time in the future (clock change) counts as brand new.
    let age = modified.elapsed().unwrap_or(Duration::ZERO);
    if age >= LIVE_FRAME_MAX_AGE {
        return None;
    }
    let jpeg = std::fs::read(&path).ok()?;
    (!jpeg.is_empty()).then_some((jpeg, age))
}

fn snapshot() -> Result<Done, String> {
    let image = |jpeg: &[u8]| {
        json!({ "type": "image", "data": base64::engine::general_purpose::STANDARD.encode(jpeg), "mimeType": "image/jpeg" })
    };
    if let Some((jpeg, age)) = fresh_live_frame() {
        return Ok(Done {
            content: vec![
                image(&jpeg),
                json!({ "type": "text", "text": format!("Live viewfinder frame, {:.1} s old ({} bytes).", age.as_secs_f64(), jpeg.len()) }),
            ],
        });
    }
    let cam = agentlink::camera().map_err(|e| e.to_string())?;
    let (path, jpeg) = agentlink::newest_thumbnail(&cam).map_err(|e| e.to_string())?;
    Ok(Done {
        content: vec![
            image(&jpeg),
            json!({ "type": "text", "text": format!("Thumbnail of the newest clip {path} ({} bytes); no live viewfinder frame in the last 5 s.", jpeg.len()) }),
        ],
    })
}

fn record_clip(seconds: u64) -> Result<Done, String> {
    let cam = agentlink::camera().map_err(|e| e.to_string())?;
    let before: Vec<String> = cam.media_list().map(|l| l.into_iter().map(|m| m.path).collect()).unwrap_or_default();
    cam.shutter_start().map_err(|e| e.to_string())?;
    std::thread::sleep(std::time::Duration::from_secs(seconds));
    cam.shutter_stop().map_err(|e| e.to_string())?;
    // The camera needs a moment to close the file before it shows up in the list.
    for _ in 0..10 {
        let list = cam.media_list().map_err(|e| e.to_string())?;
        if let Some(new) = list.iter().filter(|m| !before.contains(&m.path)).max_by_key(|m| m.created_unix) {
            return Ok(text(format!("Recorded {} ({} bytes).", new.path, new.size_bytes)));
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    let list = cam.media_list().map_err(|e| e.to_string())?;
    let newest = list.iter().max_by_key(|m| m.created_unix).map(|m| m.path.clone()).unwrap_or_default();
    Ok(text(format!("Recording stopped; newest clip on the camera is {newest}.")))
}

fn find_highlights(path: &str) -> Result<Done, String> {
    let file = studio::clip_file(path)?;
    let found = camhub_core::highlights::find_highlights_path(&file, None, None, &NoProgress).map_err(|e| e.to_string())?;
    let items: Vec<Value> = found
        .iter()
        .map(|h| json!({ "start_s": h.start_s, "end_s": h.end_s, "score": h.score, "reason": h.reason }))
        .collect();
    Ok(text(json!({ "path": path, "highlights": items }).to_string()))
}

fn plan_json(c: &studio::CheckedPlan) -> Value {
    json!({ "valid": true, "plan": c.plan, "total_s": c.total_s, "clips": c.clips, "segments": c.plan.segments.len() })
}

fn render_edit(c: &studio::CheckedPlan) -> Result<Done, String> {
    let r = studio::render_plan(&c.plan, &NoProgress).map_err(|e| e.to_string())?;
    Ok(text(json!({ "path": r.path.to_string_lossy(), "total_s": r.total_s, "aspect": c.plan.aspect }).to_string()))
}

fn audit(caller: &str, tool: &str, decision: &str, bytes: u64, note: &str) {
    if let Err(e) = store::record_audit(caller, tool, decision, bytes, note) {
        eprintln!("kshan-mcp: audit write failed: {e}");
    }
}

/// Runs one tools/call and returns the MCP result object (errors become isError results).
fn call_tool(caller: &str, name: &str, args: &Value) -> Value {
    let fail = |msg: String| json!({ "content": [{ "type": "text", "text": msg }], "isError": true });
    if let Err(e) = agentlink::ensure_enabled() {
        let msg = if e.to_string().contains(OFF_MSG) { OFF_MSG.to_string() } else { e.to_string() };
        audit(caller, name, "off", 0, &msg);
        return fail(msg);
    }
    let needs_approval = matches!(name, "snapshot" | "record_clip" | "render_edit");
    // Edit plans are parsed and checked before any approval is asked for.
    let mut checked: Option<studio::CheckedPlan> = None;
    if matches!(name, "propose_edit" | "render_edit") {
        let plan = match studio::parse_plan(args.get("plan").unwrap_or(&Value::Null)) {
            Ok(p) => p,
            Err(e) => {
                audit(caller, name, "error", 0, &e);
                return fail(e);
            }
        };
        match studio::check_plan(&plan) {
            Ok(c) => checked = Some(c),
            Err(errors) => {
                let result = json!({ "valid": false, "errors": errors }).to_string();
                if name == "propose_edit" {
                    audit(caller, name, "auto", result.len() as u64, &format!("invalid plan: {} problem(s)", errors.len()));
                    return json!({ "content": [{ "type": "text", "text": result }] });
                }
                audit(caller, name, "error", 0, &format!("invalid plan: {}", errors.join("; ")));
                return fail(format!("render_edit was not run: the plan is invalid. {result}"));
            }
        }
    }
    let run: Box<dyn FnOnce() -> Result<Done, String>> = match name {
        "camera_status" => Box::new(camera_status),
        "list_clips" => Box::new(list_clips),
        "latest_take_feedback" => Box::new(latest_take_feedback),
        "snapshot" => Box::new(snapshot),
        "record_clip" => {
            let Some(s) = args.get("seconds").and_then(|s| s.as_u64()).filter(|s| (1..=60).contains(s)) else {
                audit(caller, name, "error", 0, "seconds must be 1 to 60");
                return fail("seconds must be an integer from 1 to 60".into());
            };
            Box::new(move || record_clip(s))
        }
        "find_highlights" => {
            let Some(p) = args.get("path").and_then(|p| p.as_str()).map(String::from) else {
                audit(caller, name, "error", 0, "path is required");
                return fail("path is required".into());
            };
            Box::new(move || find_highlights(&p))
        }
        "propose_edit" => {
            let c = checked.clone().expect("checked above");
            Box::new(move || Ok(text(plan_json(&c).to_string())))
        }
        "render_edit" => {
            let c = checked.clone().expect("checked above");
            Box::new(move || render_edit(&c))
        }
        _ => unreachable!("checked by the caller"),
    };
    let mut decision = "auto";
    if needs_approval {
        let summary = match name {
            "snapshot" => format!("{caller} wants a camera snapshot"),
            "render_edit" => studio::approval_summary(caller, checked.as_ref().expect("checked above")),
            _ => format!("{caller} wants to record a {}-second clip", args.get("seconds").and_then(|s| s.as_u64()).unwrap_or(0)),
        };
        match agentlink::request_approval_status(caller, name, &summary, agentlink::approvals::default_timeout_s()) {
            Ok(ApprovalOutcome::Approved) => decision = "approved",
            Ok(o) => {
                audit(caller, name, o.as_str(), 0, "not run");
                let why = if o == ApprovalOutcome::Denied { "denied by the user" } else { "no answer in Kshan; request expired" };
                return fail(format!("{name} was not run: {why}"));
            }
            Err(e) => {
                audit(caller, name, "error", 0, &e.to_string());
                return fail(e.to_string());
            }
        }
    }
    match run() {
        Ok(d) => {
            let result = json!({ "content": d.content });
            // A rendered edit's audit note is its output file, so the app can show it.
            let note = if name == "render_edit" {
                d.content.first().and_then(|c| c["text"].as_str()).and_then(|t| serde_json::from_str::<Value>(t).ok())
                    .and_then(|v| v["path"].as_str().map(|p| format!("rendered {p}")))
                    .unwrap_or_else(|| "ok".into())
            } else {
                "ok".into()
            };
            audit(caller, name, decision, result.to_string().len() as u64, &note);
            result
        }
        Err(e) => {
            audit(caller, name, "error", 0, &e);
            fail(e)
        }
    }
}

fn main() {
    let out: Out = Arc::new(Mutex::new(std::io::stdout()));
    let caller = Arc::new(Mutex::new("unknown client".to_string()));
    let tool_names: Vec<String> =
        tools().as_array().into_iter().flatten().filter_map(|t| t.get("name").and_then(|n| n.as_str()).map(String::from)).collect();
    let mut workers = Vec::new();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => {
                error(&out, Value::Null, -32700, "parse error");
                continue;
            }
        };
        let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or_default().to_string();
        let Some(id) = msg.get("id").cloned() else { continue }; // notifications (initialized, cancelled)
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        match method.as_str() {
            "initialize" => {
                if let Some(n) = params.pointer("/clientInfo/name").and_then(|n| n.as_str()).filter(|n| !n.trim().is_empty()) {
                    // The name is whatever the client says; mark it so approval prompts do not over-trust it.
                    *caller.lock().unwrap_or_else(|e| e.into_inner()) = format!("{} (self-reported)", agentlink::cut(n.trim(), 60));
                }
                reply(&out, id, json!({
                    "protocolVersion": PROTOCOL,
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": { "name": "kshan-mcp", "version": env!("CARGO_PKG_VERSION") },
                    "instructions": "Kshan camera and editing tools. find_highlights and propose_edit run at once; snapshot, record_clip and render_edit wait for the user's approval in the Kshan app.",
                }));
            }
            "ping" => reply(&out, id, json!({})),
            "tools/list" => reply(&out, id, json!({ "tools": tools() })),
            "tools/call" => {
                let name = params.get("name").and_then(|n| n.as_str()).unwrap_or_default().to_string();
                if !tool_names.contains(&name) {
                    error(&out, id, -32602, &format!("unknown tool: {name}"));
                    continue;
                }
                let args = params.get("arguments").cloned().unwrap_or(json!({}));
                let who = caller.lock().unwrap_or_else(|e| e.into_inner()).clone();
                let out = out.clone();
                // Approvals can take a minute; keep answering ping and other calls meanwhile.
                workers.push(std::thread::spawn(move || reply(&out, id, call_tool(&who, &name, &args))));
            }
            _ => error(&out, id, -32601, &format!("method not found: {method}")),
        }
    }
    for w in workers {
        let _ = w.join();
    }
}
