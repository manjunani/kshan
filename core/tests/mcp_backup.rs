//! kshan-mcp backup tools over stdio against a fake camera that serves files: list_destinations,
//! backup_status, start_backup (one job at a time), backup_progress, cancel_backup and
//! delete_from_camera (a request only; the owner approves in the app). Offline only.

mod support_mcp;

use camhub_core::agentlink::{audit_log, set_agent_link_settings, AgentLinkSettings};
use camhub_core::backup::{add_folder_destination, approve_delete_request, pending_delete_requests};
use camhub_core::camera::Camera;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use support_mcp::{result_text, Server};

const SLOW: &str = "GX011802.MP4";

#[derive(Default)]
struct Cam {
    files: BTreeMap<String, Vec<u8>>,
    deleted: Vec<String>,
}

fn respond(mut s: TcpStream, cam: Arc<Mutex<Cam>>) {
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
    let (code, body) = if target == "/gopro/media/list" {
        let c = cam.lock().unwrap();
        let fs: Vec<Value> = c
            .files
            .iter()
            .map(|(n, d)| json!({ "n": n, "cre": "1790000000", "mod": "1790000000", "s": d.len().to_string() }))
            .collect();
        (200, json!({ "id": "1", "media": [{ "d": "100GOPRO", "fs": fs }] }).to_string().into_bytes())
    } else if let Some(name) = target.strip_prefix("/videos/DCIM/100GOPRO/") {
        if name == SLOW {
            std::thread::sleep(Duration::from_millis(1500));
        }
        match cam.lock().unwrap().files.get(name) {
            Some(d) => (200, d.clone()),
            None => (404, b"{}".to_vec()),
        }
    } else if let Some(p) = target.strip_prefix("/gopro/media/delete/file?path=100GOPRO/") {
        let mut c = cam.lock().unwrap();
        c.files.remove(p);
        c.deleted.push(p.to_string());
        (200, b"{}".to_vec())
    } else {
        (404, br#"{"error":"not found"}"#.to_vec())
    };
    let head = format!("HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    let _ = s.write_all(head.as_bytes());
    let _ = s.write_all(&body);
}

fn fake_camera(cam: Arc<Mutex<Cam>>) -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let cam = cam.clone();
            std::thread::spawn(move || respond(s, cam));
        }
    });
    base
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

fn wait_state(s: &mut Server, id: &mut i64, job: &str, want: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        *id += 1;
        let p = body(&call(s, *id, "backup_progress", json!({ "job_id": job })));
        if p["state"] == want {
            return p;
        }
        assert!(Instant::now() < deadline, "job {job} never reached {want}: {p}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn mcp_backup_tools_and_delete_requests() {
    let data = tempfile::tempdir().unwrap();
    std::env::set_var("CAMHUB_DATA_DIR", data.path());
    std::env::set_var("CAMHUB_LOG_DIR", data.path());
    set_agent_link_settings(AgentLinkSettings { enabled: true }).unwrap();
    let out = data.path().join("backup-disk");
    std::fs::create_dir_all(&out).unwrap();
    let dest = add_folder_destination("Disk".into(), out.to_string_lossy().into()).unwrap();

    let cam = Arc::new(Mutex::new(Cam::default()));
    for (i, n) in ["GX011800.MP4", "GX011801.MP4", SLOW].iter().enumerate() {
        cam.lock().unwrap().files.insert(n.to_string(), vec![i as u8 + 1; 300_000 + i * 1000]);
    }
    let base = fake_camera(cam.clone());
    let mut s = Server::start(
        &[
            ("CAMHUB_DATA_DIR", data.path().as_os_str()),
            ("CAMHUB_LOG_DIR", data.path().as_os_str()),
            ("CAMHUB_CAMERA_URL", base.as_ref()),
        ],
        "backup-agent",
    );
    let tools = s.call(2, "tools/list", json!({}));
    let names: Vec<&str> = tools["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
    for t in ["list_destinations", "backup_status", "start_backup", "backup_progress", "cancel_backup", "delete_from_camera"] {
        assert!(names.contains(&t), "{t} missing from {names:?}");
    }

    let d = call(&mut s, 3, "list_destinations", json!({}));
    let text = result_text(&d);
    let list = body(&d);
    assert_eq!(list[0]["id"], dest.id.as_str());
    assert_eq!((list[0]["kind"].as_str(), list[0]["enabled"].as_bool(), list[0]["reachable"].as_bool()), (Some("folder"), Some(true), Some(true)));
    assert!(!text.contains("keychain") && !text.contains(out.to_string_lossy().as_ref()), "no secrets or paths: {text}");

    let st = body(&call(&mut s, 4, "backup_status", json!({})));
    assert_eq!(st.as_array().unwrap().len(), 3);
    assert!(st.as_array().unwrap().iter().all(|c| c["missing_destination_ids"] == json!([dest.id])));

    // Nothing is verified yet: a delete request is refused.
    let r = call(&mut s, 5, "delete_from_camera", json!({ "paths": ["100GOPRO/GX011800.MP4"] }));
    assert!(is_error(&r), "{r}");

    // Job 1 (slow clip): a second start is refused while it runs, then it is cancelled.
    let j1 = body(&call(&mut s, 6, "start_backup", json!({ "paths": [format!("100GOPRO/{SLOW}")] })));
    let job1 = j1["job_id"].as_str().unwrap().to_string();
    let again = call(&mut s, 7, "start_backup", json!({}));
    assert!(is_error(&again) && result_text(&again).contains("already running"), "{again}");
    let c = body(&call(&mut s, 8, "cancel_backup", json!({ "job_id": job1 })));
    assert_eq!(c["state"], "cancelling");
    let mut id = 100;
    let p = wait_state(&mut s, &mut id, &job1, "cancelled");
    assert_eq!(p["report"]["copied"], 0);
    assert!(!out.join("100GOPRO").join(SLOW).exists(), "no file under the final name after cancel");

    // Job 2: everything, to the listed destination.
    let j2 = body(&call(&mut s, 9, "start_backup", json!({ "destination_ids": [dest.id] })));
    let job2 = j2["job_id"].as_str().unwrap().to_string();
    assert_eq!(j2["clips_to_copy"], 3);
    let p = wait_state(&mut s, &mut id, &job2, "finished");
    assert_eq!(p["report"]["copied"], 3, "{p}");
    assert_eq!(p["clip_count"], 3);
    assert_eq!(p["clips_by_phase"]["done"], 3, "{p}");
    assert_eq!(p["destinations"][0]["destination_id"], dest.id.as_str());
    let c = body(&call(&mut s, 10, "cancel_backup", json!({ "job_id": job2 })));
    assert_eq!(c["state"], "already finished");
    assert!(is_error(&call(&mut s, 11, "backup_progress", json!({ "job_id": "nope" }))));

    let st = body(&call(&mut s, 12, "backup_status", json!({ "paths": ["100GOPRO/GX011800.MP4"] })));
    assert_eq!(st.as_array().unwrap().len(), 1);
    assert_eq!(st[0]["verified_destination_ids"], json!([dest.id]));
    assert_eq!(st[0]["missing_destination_ids"], json!([]));

    // A delete request: nothing is deleted until the owner approves in the app.
    let r = body(&call(&mut s, 13, "delete_from_camera", json!({ "paths": ["100GOPRO/GX011800.MP4", "100GOPRO/NOPE.MP4"] })));
    assert_eq!(r["accepted"], json!(["100GOPRO/GX011800.MP4"]));
    assert_eq!(r["rejected_without_verified_copy"], json!(["100GOPRO/NOPE.MP4"]));
    assert!(cam.lock().unwrap().deleted.is_empty(), "the MCP server never deletes");
    let pending = pending_delete_requests().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, r["request_id"].as_i64().unwrap());
    assert!(pending[0].caller.contains("backup-agent"));
    let rep = approve_delete_request(Camera::with_base_url(base.clone()), pending[0].id).unwrap();
    assert_eq!(rep.deleted, vec!["100GOPRO/GX011800.MP4".to_string()]);
    assert_eq!(cam.lock().unwrap().deleted, vec!["GX011800.MP4".to_string()]);
    assert!(pending_delete_requests().unwrap().is_empty());

    let log = audit_log(100).unwrap();
    assert!(log.iter().any(|e| e.tool == "delete_from_camera" && e.decision == "requested"), "{log:?}");
    assert!(log.iter().any(|e| e.tool == "start_backup" && e.decision == "auto"));
}
