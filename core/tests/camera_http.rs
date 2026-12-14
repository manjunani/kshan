//! Camera HTTP client against a local fake camera serving the recorded fixtures. Offline only.

use camhub_core::camera::{camera_ip_from_ifconfig, Camera, MediaKind};
use camhub_core::common::{NoProgress, ProgressSink};
use camhub_core::CamError;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

const BIG: &str = "100GOPRO/GX019999.MP4";
/// Served whole (200) even when a Range is asked for.
const NO_RANGE: &str = "100GOPRO/GX019998.MP4";

fn big_file() -> Vec<u8> {
    (0..(3 * 1024 * 1024 + 12345u32)).map(|i| (i.wrapping_mul(2654435761) >> 24) as u8).collect()
}

struct Fake {
    base: String,
    deleted: Arc<Mutex<Vec<String>>>,
}

fn respond(mut s: TcpStream, deleted: &Mutex<Vec<String>>) {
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
    let range: Option<usize> = String::from_utf8_lossy(&req)
        .lines()
        .find_map(|l| l.to_ascii_lowercase().strip_prefix("range: bytes=").map(str::to_string))
        .and_then(|r| r.split('-').next().and_then(|n| n.trim().parse().ok()));
    if target == format!("/videos/DCIM/{BIG}") {
        if let Some(from) = range {
            let all = big_file();
            let head = format!(
                "HTTP/1.1 206 X\r\nContent-Length: {}\r\nContent-Range: bytes {from}-{}/{}\r\nConnection: close\r\n\r\n",
                all.len() - from,
                all.len() - 1,
                all.len()
            );
            let _ = s.write_all(head.as_bytes());
            let _ = s.write_all(&all[from..]);
            return;
        }
    }
    let fx = |n: &str| std::fs::read(format!("{}/tests/fixtures/{n}", env!("CARGO_MANIFEST_DIR"))).unwrap();
    let (code, body): (u16, Vec<u8>) = match target.as_str() {
        "/gopro/camera/info" => (200, fx("camera_info.json")),
        "/gopro/camera/state" => (200, fx("camera_state.json")),
        "/gopro/media/list" => (200, fx("media_list.json")),
        "/gopro/media/info?path=100GOPRO/GX011483.MP4" => (200, fx("media_info_video.json")),
        "/gopro/media/thumbnail?path=100GOPRO/GX011483.MP4" => (200, fx("thumb.jpg")),
        "/gopro/media/telemetry?path=100GOPRO/GX011483.MP4" => (200, fx("GX011483.gpmf")),
        "/gopro/media/delete/file?path=100GOPRO/GX011431.MP4" => {
            deleted.lock().unwrap().push("100GOPRO/GX011431.MP4".into());
            (200, b"{}".to_vec())
        }
        t if t == format!("/videos/DCIM/{BIG}") || t == format!("/videos/DCIM/{NO_RANGE}") => (200, big_file()),
        _ => (404, br#"{"error":"not found"}"#.to_vec()),
    };
    let head = format!("HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    let _ = s.write_all(head.as_bytes());
    let _ = s.write_all(&body);
}

fn fake_camera() -> Fake {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    let deleted = Arc::new(Mutex::new(Vec::new()));
    let d = deleted.clone();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let d = d.clone();
            std::thread::spawn(move || respond(s, &d));
        }
    });
    Fake { base, deleted }
}

#[test]
fn info_and_status() {
    let f = fake_camera();
    let cam = Camera::with_base_url(f.base.clone());
    let info = cam.info().unwrap();
    assert_eq!(info.model, "HERO12 Black");
    assert_eq!(info.firmware, "H23.01.02.44.00");
    assert!(!info.serial.is_empty());

    let st = cam.status().unwrap();
    assert_eq!(st.battery_percent, 100);
    assert_eq!(st.sd_free_bytes, 105164439 * 1024);
    assert!(!st.encoding && !st.busy && !st.system_hot);
    assert_eq!(st.active_preset, 7);
}

#[test]
fn media_list_details_thumbnail_telemetry() {
    let f = fake_camera();
    let cam = Camera::with_base_url(f.base.clone());
    let items = cam.media_list().unwrap();
    assert_eq!(items.len(), 28);
    assert_eq!(items[0].kind, MediaKind::Video);

    let d = cam.media_details("100GOPRO/GX011483.MP4".into()).unwrap();
    assert_eq!((d.width, d.height, d.duration_s), (Some(3840), Some(2160), Some(113)));

    let thumb = cam.thumbnail("100GOPRO/GX011483.MP4".into()).unwrap();
    // Byte-exact pass-through (the recorded thumb.jpg fixture is not a valid JPEG, so no magic check).
    assert_eq!(thumb, std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/thumb.jpg")).unwrap());

    let t = cam.temperature("100GOPRO/GX011483.MP4".into()).unwrap();
    assert!(t.samples > 0 && t.max_c >= t.first_c.min(t.last_c));
}

#[test]
fn download_hashes_and_renames() {
    let f = fake_camera();
    let cam = Camera::with_base_url(f.base.clone());
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("sub/GX019999.MP4");
    let dest_s = dest.to_str().unwrap().to_string();

    struct Count(AtomicU64, AtomicU64);
    impl ProgressSink for Count {
        fn progress(&self, _l: String, done: u64, total: u64) {
            self.0.store(done, Ordering::SeqCst);
            self.1.store(total, Ordering::SeqCst);
        }
        fn is_cancelled(&self) -> bool {
            false
        }
    }
    let sink = Arc::new(Count(AtomicU64::new(0), AtomicU64::new(0)));
    let hash = cam.download_to(BIG.into(), dest_s.clone(), sink.clone()).unwrap();

    let data = big_file();
    assert_eq!(hash, hex::encode(Sha256::digest(&data)));
    assert_eq!(std::fs::read(&dest).unwrap(), data);
    assert!(!std::path::Path::new(&format!("{dest_s}.part")).exists());
    assert_eq!(sink.0.load(Ordering::SeqCst), data.len() as u64);
    assert_eq!(sink.1.load(Ordering::SeqCst), data.len() as u64);
}

#[test]
fn cancelled_download_removes_part() {
    let f = fake_camera();
    let cam = Camera::with_base_url(f.base.clone());
    let dir = tempfile::tempdir().unwrap();
    let dest_s = dir.path().join("GX019999.MP4").to_str().unwrap().to_string();

    struct CancelAfterFirstChunk(AtomicU64);
    impl ProgressSink for CancelAfterFirstChunk {
        fn progress(&self, _l: String, done: u64, _t: u64) {
            self.0.store(done, Ordering::SeqCst);
        }
        fn is_cancelled(&self) -> bool {
            self.0.load(Ordering::SeqCst) > 0
        }
    }
    let r = cam.download_to(BIG.into(), dest_s.clone(), Arc::new(CancelAfterFirstChunk(AtomicU64::new(0))));
    assert!(r.is_err());
    assert!(!std::path::Path::new(&dest_s).exists());
    assert!(!std::path::Path::new(&format!("{dest_s}.part")).exists());
}

#[test]
fn missing_file_is_camera_error_and_leaves_nothing() {
    let f = fake_camera();
    let cam = Camera::with_base_url(f.base.clone());
    let dir = tempfile::tempdir().unwrap();
    let dest_s = dir.path().join("nope.MP4").to_str().unwrap().to_string();
    match cam.download_to("100GOPRO/NOPE.MP4".into(), dest_s.clone(), Arc::new(NoProgress)) {
        Err(CamError::Camera { status: 404, .. }) => {}
        other => panic!("expected Camera 404, got {other:?}"),
    }
    assert!(!std::path::Path::new(&format!("{dest_s}.part")).exists());
}

#[test]
fn delete_calls_camera() {
    let f = fake_camera();
    let cam = Camera::with_base_url(f.base.clone());
    cam.delete("100GOPRO/GX011431.MP4".into()).unwrap();
    assert_eq!(*f.deleted.lock().unwrap(), vec!["100GOPRO/GX011431.MP4".to_string()]);
    assert!(matches!(cam.delete("100GOPRO/MISSING.MP4".into()), Err(CamError::Camera { status: 404, .. })));
}

#[test]
fn unreachable_camera_is_not_connected() {
    // Bind then drop to get a port that refuses connections.
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let cam = Camera::with_base_url(format!("http://127.0.0.1:{port}"));
    assert!(matches!(cam.info(), Err(CamError::NotConnected { .. })));
}

#[test]
fn finds_camera_ip_in_ifconfig() {
    let out = "en0: flags=8863<UP>\n\tinet 192.168.1.4 netmask 0xffffff00\nen9: flags=8863<UP>\n\tinet 172.24.146.55 netmask 0xffffff00 broadcast 172.24.146.255\n";
    assert_eq!(camera_ip_from_ifconfig(out).as_deref(), Some("172.24.146.51"));
    assert_eq!(camera_ip_from_ifconfig("\tinet 172.16.0.2 netmask 0xffff0000\n"), None);
    assert_eq!(Camera::with_base_url("http://x:8080/".into()).file_url("100GOPRO/A.MP4".into()), "http://x:8080/videos/DCIM/100GOPRO/A.MP4");
}

#[test]
fn ranged_open_resumes_or_reports_a_whole_file() {
    use camhub_core::backup::BackupSource;
    let fake = fake_camera();
    let cam = Camera::with_base_url(fake.base.clone());
    let all = big_file();
    let from = 2 * 1024 * 1024u64;
    let (mut r, at) = cam.open_at(BIG, from).unwrap();
    assert_eq!(at, from);
    let mut got = Vec::new();
    r.read_to_end(&mut got).unwrap();
    assert_eq!(got, &all[from as usize..]);

    let (mut r, at) = cam.open_at(NO_RANGE, from).unwrap();
    assert_eq!(at, 0, "a 200 answer starts at byte 0");
    let mut got = Vec::new();
    r.read_to_end(&mut got).unwrap();
    assert_eq!(got, all);
}
