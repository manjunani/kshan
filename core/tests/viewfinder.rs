//! Viewfinder decoding (R-040): a test MPEG-TS stream over UDP becomes JPEG frames.

use camhub_core::viewfinder::{take_jpegs, Viewfinder};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn ffmpeg() -> Option<String> {
    let bin = std::env::var("CAMHUB_FFMPEG").unwrap_or_else(|_| "ffmpeg".into());
    let ok = Command::new(&bin).arg("-version").stdout(Stdio::null()).stderr(Stdio::null()).status();
    ok.map(|s| s.success()).unwrap_or(false).then_some(bin)
}

fn free_udp_port() -> u16 {
    std::net::UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

#[test]
fn jpeg_splitter_handles_split_markers() {
    let a = vec![0xFF, 0xD8, 1, 2, 0xFF, 0xD9];
    let b = vec![0xFF, 0xD8, 3, 0xFF, 0xD9];
    let mut stream = vec![9, 9];
    stream.extend(&a);
    stream.extend(&b);
    let mut got = Vec::new();
    let mut buf = Vec::new();
    for byte in stream {
        buf.push(byte); // one byte at a time: markers arrive split across reads
        take_jpegs(&mut buf, |f| got.push(f));
    }
    assert_eq!(got, vec![a, b]);
    assert!(buf.is_empty());
}

#[test]
fn r040_frames_from_udp_mpegts() {
    let Some(bin) = ffmpeg() else {
        eprintln!("ffmpeg not found; skipping viewfinder test");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let ts = dir.path().join("test.ts");
    let made = Command::new(&bin)
        .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc=size=640x360:rate=30"])
        .args(["-t", "8", "-c:v", "h264_videotoolbox", "-allow_sw", "1", "-b:v", "2M", "-g", "15", "-pix_fmt", "yuv420p", "-f", "mpegts"])
        .arg(&ts)
        .status()
        .unwrap();
    assert!(made.success(), "could not make the test stream");

    let port = free_udp_port();
    let vf = Viewfinder::with_port(port);
    vf.start_decoder().unwrap();
    assert!(vf.is_running());
    std::thread::sleep(Duration::from_millis(500)); // let ffmpeg bind the port

    let mut sender = Command::new(&bin)
        .args(["-hide_banner", "-loglevel", "error", "-re", "-i"])
        .arg(&ts)
        .args(["-c", "copy", "-f", "mpegts", &format!("udp://127.0.0.1:{port}?pkt_size=1316")])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    let t0 = Instant::now();
    while vf.frames_received() < 10 && t0.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(100));
    }
    let n = vf.frames_received();
    let frame = vf.latest_frame();
    let _ = sender.kill();
    let _ = sender.wait();
    vf.stop();
    assert!(!vf.is_running());

    assert!(n >= 10, "only {n} frames in 10 s");
    let frame = frame.expect("a frame");
    assert_eq!(&frame[..2], &[0xFF, 0xD8]);
    assert_eq!(&frame[frame.len() - 2..], &[0xFF, 0xD9]);
}
