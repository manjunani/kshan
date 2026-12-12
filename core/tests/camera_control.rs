//! Camera control against a local fake camera (R-041 to R-044). Offline only.

use camhub_core::camera::{preset_title_name, set_date_time_query, Camera};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

struct Fake {
    base: String,
    hits: Arc<Mutex<Vec<String>>>,
    state: Arc<Mutex<String>>,
}

fn fixture(n: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/fixtures/{n}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn respond(mut s: TcpStream, hits: &Mutex<Vec<String>>, state: &Mutex<String>) {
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
    hits.lock().unwrap().push(target.clone());
    let path = target.split('?').next().unwrap_or_default();
    let (code, body): (u16, Vec<u8>) = match path {
        "/gopro/camera/presets/get" => (200, fixture("presets_get.json")),
        "/gopro/camera/state" => (200, state.lock().unwrap().clone().into_bytes()),
        "/gopro/camera/control/wired_usb"
        | "/gopro/camera/shutter/start"
        | "/gopro/camera/shutter/stop"
        | "/gopro/camera/presets/load"
        | "/gopro/camera/set_date_time" => (200, b"{}".to_vec()),
        _ => (404, br#"{"error":"not found"}"#.to_vec()),
    };
    let head = format!("HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    let _ = s.write_all(head.as_bytes());
    let _ = s.write_all(&body);
}

fn fake_camera() -> Fake {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    let hits = Arc::new(Mutex::new(Vec::new()));
    let state = Arc::new(Mutex::new(String::from_utf8(fixture("camera_state.json")).unwrap()));
    let (h, st) = (hits.clone(), state.clone());
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let (h, st) = (h.clone(), st.clone());
            std::thread::spawn(move || respond(s, &h, &st));
        }
    });
    Fake { base, hits, state }
}

#[test]
fn r042_presets_parsed_with_custom_names_and_active() {
    let f = fake_camera();
    let cam = Camera::with_base_url(f.base.clone());
    let presets = cam.presets().unwrap();
    let names: Vec<(&str, &str)> = presets.iter().map(|p| (p.group.as_str(), p.name.as_str())).collect();
    assert_eq!(
        names,
        vec![
            ("video", "Reels"),
            ("video", "Slow-Mo"),
            ("video", "Snow"),
            ("video", "B-Roll"),
            ("video", "Vlog"),
            ("video", "Walk Vlog"),
            ("video", "Video"),
            ("photo", "Photo"),
            ("photo", "Burst"),
            ("photo", "Night"),
            ("timelapse", "TimeWarp"),
            ("timelapse", "Star Trail"),
            ("timelapse", "Light Painting"),
            ("timelapse", "Light Trail"),
            ("timelapse", "Time Lapse"),
            ("timelapse", "Night Lapse"),
        ]
    );
    // Status 97 = 7 in the recorded state: "Vlog".
    let active: Vec<_> = presets.iter().filter(|p| p.active).collect();
    assert_eq!(active.len(), 1);
    assert_eq!((active[0].id, active[0].name.as_str()), (7, "Vlog"));
    assert_eq!(presets.iter().find(|p| p.name == "TimeWarp").unwrap().id, 131072);

    assert_eq!(preset_title_name("PRESET_TITLE_VIDEO"), "Video");
    assert_eq!(preset_title_name("PRESET_TITLE_SNOW"), "Snow");
    assert_eq!(preset_title_name("PRESET_TITLE_TIME_WARP"), "TimeWarp");

    cam.load_preset(65536).unwrap();
    let hits = f.hits.lock().unwrap().clone();
    let i = hits.iter().position(|h| h == "/gopro/camera/presets/load?id=65536").expect("load hit");
    assert!(hits[..i].iter().any(|h| h == "/gopro/camera/control/wired_usb?p=1"), "{hits:?}");
}

#[test]
fn r043_heat_flag_and_recording_status() {
    let f = fake_camera();
    let cam = Camera::with_base_url(f.base.clone());
    let st = cam.recording_status().unwrap();
    assert!(!st.encoding && !st.system_hot);
    assert_eq!((st.elapsed_s, st.battery_percent), (0, 100));

    *f.state.lock().unwrap() = r#"{"status":{"6":1,"10":1,"13":37,"70":64,"97":7},"settings":{}}"#.into();
    let st = cam.recording_status().unwrap();
    assert!(st.system_hot, "status 6 = 1 means system hot");
    assert!(st.encoding);
    assert_eq!((st.elapsed_s, st.battery_percent), (37, 64));
}

#[test]
fn r044_set_clock_sends_ist_local_time() {
    // 2026-11-28 06:30:05 UTC = 2026-11-28 12:00:05 IST.
    let unix = 1_795_847_405;
    assert_eq!(
        set_date_time_query(unix, 330, false).unwrap(),
        "date=2026_11_28&time=12_00_05&tzone=330&dst=0"
    );
    // Crossing midnight: 2026-12-31 20:00:00 UTC is 2027-01-01 01:30:00 IST.
    assert_eq!(
        set_date_time_query(1_798_747_200, 330, true).unwrap(),
        "date=2027_01_01&time=01_30_00&tzone=330&dst=1"
    );

    let f = fake_camera();
    let cam = Camera::with_base_url(f.base.clone());
    cam.set_clock(unix, 330, false).unwrap();
    let hits = f.hits.lock().unwrap().clone();
    assert_eq!(
        hits.last().unwrap(),
        "/gopro/camera/set_date_time?date=2026_11_28&time=12_00_05&tzone=330&dst=0"
    );
    assert!(hits.iter().any(|h| h == "/gopro/camera/control/wired_usb?p=1"));
}

#[test]
fn r041_shutter_endpoints_hit() {
    let f = fake_camera();
    let cam = Camera::with_base_url(f.base.clone());
    cam.shutter_start().unwrap();
    cam.shutter_stop().unwrap();
    let hits = f.hits.lock().unwrap().clone();
    assert_eq!(
        hits,
        vec![
            "/gopro/camera/control/wired_usb?p=1",
            "/gopro/camera/shutter/start",
            "/gopro/camera/control/wired_usb?p=1",
            "/gopro/camera/shutter/stop",
        ]
    );
}
