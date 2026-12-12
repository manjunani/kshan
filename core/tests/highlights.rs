//! R-066, R-067: highlight finder (GPMF motion, DJI speed, audio loudness) and reels.

use camhub_core::common::NoProgress;
use camhub_core::edit::{ffmpeg_path, probe_path};
use camhub_core::highlights::{find_highlights, imu_streams, make_reel, Highlight, ReelPart};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

const REASONS: [&str; 5] = ["jump", "fast turn", "loud moment", "fast flight", "impact"];

fn check_bounds(h: &[Highlight], duration: f64) {
    assert!(h.len() <= 8);
    for w in h.windows(2) {
        assert!(w[0].score >= w[1].score, "best first: {h:?}");
    }
    for x in h {
        assert!(x.start_s >= 0.0 && x.end_s <= duration + 0.01, "{x:?}");
        let len = x.end_s - x.start_s;
        assert!((2.99..=8.01).contains(&len), "length {len}: {x:?}");
        assert!((0.0..=1.0).contains(&x.score));
        assert!(REASONS.contains(&x.reason.as_str()), "{x:?}");
    }
    for (i, a) in h.iter().enumerate() {
        for b in &h[i + 1..] {
            let (ca, cb) = ((a.start_s + a.end_s) / 2.0, (b.start_s + b.end_s) / 2.0);
            // Peaks are 4 s apart; window centres can shift by up to half a window.
            assert!((ca - cb).abs() >= 0.5, "{a:?} {b:?}");
        }
    }
}

#[test]
fn gpmf_motion_highlights() {
    let gpmf = std::fs::read(fixture("GX011483.gpmf")).unwrap();
    let (accl, gyro) = imu_streams(&gpmf);
    assert!(accl.mag.len() > 10_000, "ACCL samples: {}", accl.mag.len());
    assert!(gyro.mag.len() > 10_000, "GYRO samples: {}", gyro.mag.len());
    // At rest the accelerometer reads about 1 g.
    let mut sorted = accl.mag.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let median = sorted[sorted.len() / 2];
    assert!((7.0..13.0).contains(&median), "median |a| {median}");
    let duration = *accl.t_s.last().unwrap();
    assert!((100.0..130.0).contains(&duration), "telemetry length {duration}");

    // The path is not a playable clip: motion alone drives the result.
    let path = fixture("GX011483.gpmf").to_string_lossy().into_owned();
    let h = find_highlights(path, Some(gpmf), None, Arc::new(NoProgress)).unwrap();
    assert!(!h.is_empty());
    check_bounds(&h, duration + 1.0);
    assert!(h.iter().all(|x| x.reason != "loud moment" && x.reason != "fast flight"), "{h:?}");
}

#[test]
fn loud_moment_in_generated_clip() {
    let dir = tempfile::tempdir().unwrap();
    let clip = dir.path().join("loud.mp4");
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
    let h = find_highlights(clip.to_string_lossy().into_owned(), None, None, Arc::new(NoProgress)).unwrap();
    check_bounds(&h, 12.1);
    let best = &h[0];
    assert_eq!(best.reason, "loud moment", "{h:?}");
    assert!(best.start_s < 8.0 && best.end_s > 6.0, "overlaps 6-8 s: {best:?}");

    // Reel: three parts of the clip, 3 + 4 + 2 = 9 s.
    let reel = dir.path().join("reel.mp4");
    let parts = vec![
        ReelPart { path: clip.to_string_lossy().into_owned(), start_s: 0.0, end_s: 3.0 },
        ReelPart { path: clip.to_string_lossy().into_owned(), start_s: best.start_s, end_s: best.start_s + 4.0 },
        ReelPart { path: clip.to_string_lossy().into_owned(), start_s: 10.0, end_s: 14.0 }, // clamps to 12
    ];
    make_reel(parts, reel.to_string_lossy().into_owned(), Arc::new(NoProgress)).unwrap();
    let info = probe_path(&reel).unwrap();
    assert!((info.duration_s - 9.0).abs() < 0.3, "reel {}", info.duration_s);
    assert_eq!((info.width, info.height), (1920, 1080));
    assert!((info.fps - 25.0).abs() < 0.1);
    assert_eq!(info.video_codec, "h264");
}

#[test]
fn reel_is_capped_at_60_seconds() {
    let dir = tempfile::tempdir().unwrap();
    let clip = dir.path().join("long.mp4");
    // Video only: the reel adds silent audio.
    let st = Command::new(ffmpeg_path())
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"])
        .args(["-f", "lavfi", "-i", "testsrc=size=160x120:rate=10:duration=40"])
        .args(["-c:v", "mpeg4", "-q:v", "10"])
        .arg(&clip)
        .status()
        .unwrap();
    assert!(st.success());
    let p = clip.to_string_lossy().into_owned();
    let parts: Vec<ReelPart> = (0..3).map(|_| ReelPart { path: p.clone(), start_s: 5.0, end_s: 35.0 }).collect();
    let reel = dir.path().join("reel.mp4");
    make_reel(parts, reel.to_string_lossy().into_owned(), Arc::new(NoProgress)).unwrap();
    let d = probe_path(&reel).unwrap().duration_s;
    assert!(d <= 60.3 && d >= 59.0, "reel {d}");
    assert!(make_reel(vec![], reel.to_string_lossy().into_owned(), Arc::new(NoProgress)).is_err());
}

#[test]
fn dji_flight_speed_highlights() {
    use camhub_core::djisrt::FlightSample;
    use camhub_core::highlights::{build_signals, pick_highlights};
    // 30 s flight: hovering, then 15 m/s between 12 and 16 s.
    let log: Vec<FlightSample> = (0..30)
        .map(|t| FlightSample {
            t_s: t as f64,
            lat: -12.97,
            lon: 57.59,
            alt_m: 30.0,
            speed_mps: Some(if (12..16).contains(&t) { 15.0 } else { 1.0 }),
        })
        .collect();
    let (sig, dur) = build_signals(None, &log, &[]);
    let h = pick_highlights(&sig, dur);
    assert!(!h.is_empty());
    check_bounds(&h, dur);
    assert_eq!(h[0].reason, "fast flight");
    assert!(h[0].start_s < 16.0 && h[0].end_s > 12.0, "{h:?}");
    assert!(h.iter().all(|x| x.start_s < 17.0 && x.end_s > 11.0), "calm parts are not highlights: {h:?}");
}
