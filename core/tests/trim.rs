//! R-010: trim export within one frame; R-011: vertical export is 1080x1920.
#[path = "support_publish/mod.rs"]
mod support;

use camhub_core::common::NoProgress;
use camhub_core::edit::{export_trim_path, export_vertical_path, probe_path};

#[test]
fn trim_is_frame_accurate() {
    let dir = tempfile::tempdir().unwrap();
    let src = support::make_clip(dir.path(), "src.mp4", 10, 640, 360);
    let info = probe_path(&src).unwrap();
    assert!((info.duration_s - 10.0).abs() < 0.1, "fixture duration {}", info.duration_s);
    assert!((info.fps - 25.0).abs() < 0.01);

    let out = dir.path().join("trim.mp4");
    export_trim_path(&src, &out, 2.0, 6.0, &NoProgress).unwrap();
    let got = probe_path(&out).unwrap();
    assert_eq!(got.video_codec, "hevc");
    assert!(
        (got.duration_s - 4.0).abs() <= 0.04,
        "trimmed duration {} not within one frame of 4.0",
        got.duration_s
    );
    assert_eq!((got.width, got.height), (640, 360));
}

#[test]
fn vertical_export_is_1080x1920() {
    let dir = tempfile::tempdir().unwrap();
    let src = support::make_clip(dir.path(), "src.mp4", 3, 640, 360);
    let out = dir.path().join("vertical.mp4");
    export_vertical_path(&src, &out, 0.5, 2.5, 0.25, &NoProgress).unwrap();
    let got = probe_path(&out).unwrap();
    assert_eq!((got.width, got.height), (1080, 1920));
    assert_eq!(got.video_codec, "h264");
    assert!((got.duration_s - 2.0).abs() <= 0.04, "duration {}", got.duration_s);
}

#[test]
fn bad_range_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("missing.mp4");
    assert!(export_trim_path(&src, &dir.path().join("o.mp4"), 3.0, 1.0, &NoProgress).is_err());
}
