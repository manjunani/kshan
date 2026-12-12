//! kshan-mcp over stdio against a fake camera (R-057 to R-059). Offline only.
//! Builds the kshan-mcp binary into the same target dir, then speaks JSON-RPC to it.

use base64::Engine;
use camhub_core::agentlink::{audit_log, decide_approval, pending_approvals, set_agent_link_settings, AgentLinkSettings};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

fn fixture(n: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/fixtures/{n}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn respond(mut s: TcpStream) {
    let mut req = Vec::new();
    let mut b = [0u8; 1024];
    while !req.windows(4).any(|w| w == b"\r\n\r\n") {
        match s.read(&mut b) {
            Ok(0) | Err(_) => return,
            Ok(n) => req.extend_from_slice(&b[..n]),
        }
    }
    let line = String::from_utf8_lossy(&req).lines().next().unwrap_or_default().to_string();
    let target = line.split_whitespace().nth(1).unwrap_or("/").to_string();
    let (code, body) = match target.as_str() {
        "/gopro/camera/state" => (200, fixture("camera_state.json")),
        "/gopro/media/list" => (200, fixture("media_list.json")),
        t if t.starts_with("/gopro/media/thumbnail?path=") => (200, fixture("thumb.jpg")),
        _ => (404, br#"{"error":"not found"}"#.to_vec()),
    };
    let head = format!("HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    let _ = s.write_all(head.as_bytes());
    let _ = s.write_all(&body);
}

fn fake_camera() -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            std::thread::spawn(move || respond(s));
        }
    });
    base
}

/// Builds kshan-mcp (a no-op when up to date) and returns its path in the target directory.
fn mcp_binary() -> std::path::PathBuf {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf();
    let args = ["build", "-q", "-p", "camhub-mcp"];
    let st = Command::new(cargo).args(&args).current_dir(&root).status().unwrap();
    assert!(st.success(), "building kshan-mcp failed");
    // `cargo build` puts binaries in <target>/debug, wherever the test binary itself lives
    // (newer Cargo keeps test binaries under a separate build directory).
    let target = std::env::var_os("CARGO_TARGET_DIR").map(std::path::PathBuf::from).unwrap_or_else(|| root.join("target"));
    let bin = target.join("debug").join("kshan-mcp");
    assert!(bin.exists(), "kshan-mcp not found at {}", bin.display());
    bin
}

struct Server {
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<Value>,
    early: HashMap<i64, Value>,
}

impl Server {
    fn send(&mut self, v: Value) {
        writeln!(self.stdin, "{v}").unwrap();
        self.stdin.flush().unwrap();
    }

    fn wait(&mut self, id: i64, within: Duration) -> Value {
        if let Some(v) = self.early.remove(&id) {
            return v;
        }
        let deadline = Instant::now() + within;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let v = self.rx.recv_timeout(left).unwrap_or_else(|_| panic!("no reply to id {id}"));
            match v.get("id").and_then(|x| x.as_i64()) {
                Some(i) if i == id => return v,
                Some(i) => {
                    self.early.insert(i, v);
                }
                None => {}
            }
        }
    }

    fn call(&mut self, id: i64, method: &str, params: Value) -> Value {
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        self.wait(id, Duration::from_secs(20))
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn result_text(v: &Value) -> String {
    v["result"]["content"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c.get("text").and_then(|t| t.as_str()))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn mcp_server_tools_approvals_and_audit() {
    let data = tempfile::tempdir().unwrap();
    std::env::set_var("CAMHUB_DATA_DIR", data.path());
    std::env::set_var("CAMHUB_LOG_DIR", data.path());
    set_agent_link_settings(AgentLinkSettings { enabled: true, ..AgentLinkSettings::default() }).unwrap();
    let stats = camhub_core::coach::analyze_speech(vec![], 30.0, Some(0.5));
    camhub_core::coach::save_take("/tmp/take.mov".into(), 30.0, "Hello team, today I fixed the viewfinder.".into(), stats).unwrap();

    let cam = fake_camera();
    let mut child = Command::new(mcp_binary())
        .env("CAMHUB_DATA_DIR", data.path())
        .env("CAMHUB_LOG_DIR", data.path())
        .env("CAMHUB_CAMERA_URL", &cam)
        .env("CAMHUB_APPROVAL_TIMEOUT_S", "2")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let v: Value = serde_json::from_str(&line).expect("server wrote a non-JSON line");
            if tx.send(v).is_err() {
                break;
            }
        }
    });
    let mut s = Server { child, stdin, rx, early: HashMap::new() };

    let init = s.call(1, "initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test-agent", "version": "1" } }));
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(init["result"]["serverInfo"]["name"], "kshan-mcp");
    s.send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
    assert_eq!(s.call(2, "ping", json!({}))["result"], json!({}));

    let list = s.call(3, "tools/list", json!({}));
    let mut names: Vec<&str> = list["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    names.sort();
    assert_eq!(names, ["camera_status", "latest_take_feedback", "list_clips", "record_clip", "snapshot"]);

    let st = s.call(4, "tools/call", json!({ "name": "camera_status", "arguments": {} }));
    assert!(st["result"].get("isError").is_none(), "{st}");
    assert!(result_text(&st).contains("battery_percent"));
    let clips = s.call(5, "tools/call", json!({ "name": "list_clips", "arguments": {} }));
    assert!(result_text(&clips).contains("GX011431.MP4"));
    let fb = s.call(6, "tools/call", json!({ "name": "latest_take_feedback", "arguments": {} }));
    assert!(result_text(&fb).contains("fixed the viewfinder"));
    assert!(result_text(&fb).contains("Eye contact: 50%"));

    // Bad input and unknown tools.
    let bad = s.call(7, "tools/call", json!({ "name": "record_clip", "arguments": { "seconds": 90 } }));
    assert_eq!(bad["result"]["isError"], true);
    let unknown = s.call(8, "tools/call", json!({ "name": "format_sd", "arguments": {} }));
    assert_eq!(unknown["error"]["code"], -32602);
    assert_eq!(s.call(9, "resources/list", json!({}))["error"]["code"], -32601);

    // Snapshot approved from "the app".
    let approved_snapshot = |s: &mut Server, id: i64| -> (Vec<u8>, String) {
        s.send(json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": { "name": "snapshot", "arguments": {} } }));
        let deadline = Instant::now() + Duration::from_secs(5);
        let req = loop {
            if let Some(r) = pending_approvals().unwrap().into_iter().next() {
                break r;
            }
            assert!(Instant::now() < deadline, "no approval request appeared");
            std::thread::sleep(Duration::from_millis(50));
        };
        assert_eq!((req.caller.as_str(), req.tool.as_str(), req.status.as_str()), ("test-agent (self-reported)", "snapshot", "pending"));
        decide_approval(req.id, true).unwrap();
        let snap = s.wait(id, Duration::from_secs(10));
        let img = &snap["result"]["content"][0];
        assert_eq!(img["type"], "image");
        assert_eq!(img["mimeType"], "image/jpeg");
        let bytes = base64::engine::general_purpose::STANDARD.decode(img["data"].as_str().unwrap()).unwrap();
        (bytes, result_text(&snap))
    };
    let (bytes, said) = approved_snapshot(&mut s, 10);
    assert_eq!(bytes, fixture("thumb.jpg"));
    assert!(said.contains("Thumbnail of the newest clip"), "{said}");

    // R-069: a live viewfinder frame under 5 s old wins over the thumbnail.
    let live = data.path().join("live_frame.jpg");
    let frame = b"\xFF\xD8live-frame\xFF\xD9".to_vec();
    camhub_core::viewfinder::write_live_frame(&live, &frame).unwrap();
    let (bytes, said) = approved_snapshot(&mut s, 20);
    assert_eq!(bytes, frame);
    assert!(said.contains("Live viewfinder frame"), "{said}");
    // An old frame (10 s) is ignored again.
    let old = std::time::SystemTime::now() - Duration::from_secs(10);
    std::fs::File::options().write(true).open(&live).unwrap().set_modified(old).unwrap();
    let (bytes, said) = approved_snapshot(&mut s, 21);
    assert_eq!(bytes, fixture("thumb.jpg"));
    assert!(said.contains("no live viewfinder frame"), "{said}");

    // Snapshot nobody answers: expires after CAMHUB_APPROVAL_TIMEOUT_S.
    let t0 = Instant::now();
    let late = s.call(11, "tools/call", json!({ "name": "snapshot", "arguments": {} }));
    assert!(t0.elapsed() >= Duration::from_secs(2));
    assert_eq!(late["result"]["isError"], true);
    assert!(result_text(&late).contains("expired"), "{late}");
    assert!(pending_approvals().unwrap().is_empty());

    // Switch off: tools refuse.
    set_agent_link_settings(AgentLinkSettings::default()).unwrap();
    let off = s.call(12, "tools/call", json!({ "name": "camera_status", "arguments": {} }));
    assert_eq!(off["result"]["isError"], true);
    assert_eq!(result_text(&off), "Agent Link is off");

    let rows = audit_log(50).unwrap();
    let seen: Vec<(String, String, String)> =
        rows.iter().rev().map(|r| (r.caller.clone(), r.tool.clone(), r.decision.clone())).collect();
    let want = [
        ("camera_status", "auto"),
        ("list_clips", "auto"),
        ("latest_take_feedback", "auto"),
        ("record_clip", "error"),
        ("snapshot", "approved"),
        ("snapshot", "approved"),
        ("snapshot", "approved"),
        ("snapshot", "expired"),
        ("camera_status", "off"),
    ];
    assert_eq!(seen.len(), want.len(), "{seen:?}");
    for ((caller, tool, decision), (wt, wd)) in seen.iter().zip(want) {
        assert_eq!((caller.as_str(), tool.as_str(), decision.as_str()), ("test-agent (self-reported)", wt, wd));
    }
    let approved = rows.iter().find(|r| r.decision == "approved").unwrap();
    assert!(approved.result_bytes > fixture("thumb.jpg").len() as u64);
    assert!(rows.iter().filter(|r| r.decision == "auto").all(|r| r.result_bytes > 0));
    assert!(rows.iter().all(|r| r.at > 0));
}
