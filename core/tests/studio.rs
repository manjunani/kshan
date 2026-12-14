//! Agent editing studio: edit plan rules (offline, no ffprobe needed) and a real render when ffmpeg
//! is available.

use camhub_core::common::NoProgress;
use camhub_core::edit::{ffmpeg_path, probe_path};
use camhub_core::error::{CamError, Result};
use camhub_core::studio::{
    approval_summary, check_plan, check_plan_with, clip_file, estimate_bytes, parse_plan, render_plan_into, CheckedPlan, EditPlan,
    EditSegment, MAX_SEGMENTS,
};
use std::path::{Path, PathBuf};
use std::process::Command;

fn seg(path: &Path, in_s: f64, out_s: f64) -> EditSegment {
    EditSegment { path: path.to_string_lossy().into_owned(), in_s, out_s }
}

fn plan(name: &str, aspect: &str, segments: Vec<EditSegment>) -> EditPlan {
    EditPlan { name: name.into(), aspect: aspect.into(), segments }
}

/// Every clip is 30 s long; files named `broken.*` cannot be read.
fn fake_probe(p: &Path) -> Result<f64> {
    if p.file_stem().is_some_and(|s| s == "broken") {
        return Err(CamError::Ffmpeg { msg: "no video stream".into() });
    }
    Ok(30.0)
}

fn touch(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, b"not really a video").unwrap();
    p
}

fn errors(p: &EditPlan) -> Vec<String> {
    check_plan_with(p, fake_probe).expect_err("plan should be invalid")
}

#[test]
fn valid_plan_totals_and_counts_clips() {
    let t = tempfile::tempdir().unwrap();
    let a = touch(t.path(), "a.MP4");
    let b = touch(t.path(), "b.mov");
    let p = plan("Beach day", "9:16", vec![seg(&a, 0.0, 10.0), seg(&b, 5.0, 20.0), seg(&a, 25.0, 30.0)]);
    let c = check_plan_with(&p, fake_probe).unwrap();
    assert!((c.total_s - 30.0).abs() < 1e-9);
    assert_eq!(c.clips, 2);
    assert_eq!(
        approval_summary("test-agent (self-reported)", &c),
        "test-agent (self-reported) wants to render a 30-second 9:16 edit from 2 clips (\"Beach day\")"
    );
    let one = check_plan_with(&plan("x", "16:9", vec![seg(&a, 1.0, 1.4)]), fake_probe).unwrap();
    assert!(approval_summary("me", &one).ends_with("a 1-second 16:9 edit from 1 clip (\"x\")"));
}

#[test]
fn invalid_plans_list_every_problem() {
    let t = tempfile::tempdir().unwrap();
    let a = touch(t.path(), "a.mp4");
    let ok = || vec![seg(&a, 0.0, 5.0)];

    // Name and aspect.
    for bad in ["", " lead", "trail ", "../escape", "a/b", ".hidden", "semi;colon", &"x".repeat(81)] {
        assert!(errors(&plan(bad, "16:9", ok())).iter().any(|e| e.starts_with("name")), "{bad:?}");
    }
    assert!(errors(&plan("ok", "4:3", ok()))[0].contains("aspect"));
    // Square is allowed.
    assert!(check_plan_with(&plan("ok", "1:1", ok()), fake_probe).is_ok());

    // Segment counts.
    assert!(errors(&plan("ok", "16:9", vec![]))[0].contains("at least one segment"));
    let many: Vec<EditSegment> = (0..MAX_SEGMENTS + 1).map(|_| seg(&a, 0.0, 1.0)).collect();
    assert!(errors(&plan("ok", "16:9", many))[0].contains("at most 20"));

    // Paths: relative, missing, not a video, a folder, unreadable.
    let e = errors(&plan("ok", "16:9", vec![EditSegment { path: "clip.mp4".into(), in_s: 0.0, out_s: 1.0 }]));
    assert!(e[0].contains("absolute path"), "{e:?}");
    let e = errors(&plan("ok", "16:9", vec![seg(&t.path().join("gone.mp4"), 0.0, 1.0)]));
    assert!(e[0].contains("no such local file"), "{e:?}");
    let e = errors(&plan("ok", "16:9", vec![seg(&touch(t.path(), "notes.txt"), 0.0, 1.0)]));
    assert!(e[0].contains("not a video file"), "{e:?}");
    std::fs::create_dir(t.path().join("dir.mp4")).unwrap();
    let e = errors(&plan("ok", "16:9", vec![seg(&t.path().join("dir.mp4"), 0.0, 1.0)]));
    assert!(e[0].contains("not a file"), "{e:?}");
    let e = errors(&plan("ok", "16:9", vec![seg(&touch(t.path(), "broken.mp4"), 0.0, 1.0)]));
    assert!(e[0].contains("cannot read"), "{e:?}");

    // Times: reversed, empty, negative, not finite, past the end (30 s clips).
    for (i, o) in [(5.0, 2.0), (3.0, 3.0), (-1.0, 2.0), (f64::NAN, 2.0), (0.0, f64::INFINITY)] {
        let e = errors(&plan("ok", "16:9", vec![seg(&a, i, o)]));
        assert!(e[0].contains("0 <= in_s < out_s"), "{i} {o}: {e:?}");
    }
    let e = errors(&plan("ok", "16:9", vec![seg(&a, 20.0, 31.0)]));
    assert!(e[0].contains("past the end"), "{e:?}");
    assert!(check_plan_with(&plan("ok", "16:9", vec![seg(&a, 20.0, 30.04)]), fake_probe).is_ok(), "rounding slack");

    // Total over 10 minutes: 20 x 30 s is exactly 600 s (fine), plus a bit more is not.
    let full: Vec<EditSegment> = (0..20).map(|_| seg(&a, 0.0, 30.0)).collect();
    assert!((check_plan_with(&plan("ok", "16:9", full.clone()), fake_probe).unwrap().total_s - 600.0).abs() < 1e-9);
    let mut over = full;
    over[0] = seg(&a, 0.0, 30.04);
    assert!(errors(&plan("ok", "16:9", over))[0].contains("at most 600 s"));

    // Several problems come back together.
    let e = errors(&plan("", "4:3", vec![seg(&a, 4.0, 2.0), seg(&t.path().join("gone.mp4"), 0.0, 1.0)]));
    assert_eq!(e.len(), 4, "{e:?}");
}

#[test]
fn plans_parse_from_json_strictly() {
    let v = serde_json::json!({ "name": "n", "aspect": "16:9", "segments": [{ "path": "/a.mp4", "in_s": 0, "out_s": 2.5 }] });
    let p = parse_plan(&v).unwrap();
    assert_eq!(p.segments[0].out_s, 2.5);
    assert_eq!(parse_plan(&serde_json::Value::String(v.to_string())).unwrap(), p, "a JSON string works too");
    let typo = serde_json::json!({ "name": "n", "aspect": "16:9", "segments": [{ "path": "/a.mp4", "start": 0, "out_s": 2 }] });
    assert!(parse_plan(&typo).is_err());
    assert!(parse_plan(&serde_json::json!({ "name": "n" })).is_err());
}

fn have_ffmpeg() -> bool {
    Command::new(ffmpeg_path()).arg("-version").output().is_ok_and(|o| o.status.success())
}

fn make_clip(path: &Path, seconds: u32, size: &str, audio: bool) {
    let mut c = Command::new(ffmpeg_path());
    c.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"])
        .args(["-f", "lavfi", "-i", &format!("testsrc=size={size}:rate=10:duration={seconds}")]);
    if audio {
        c.args(["-f", "lavfi", "-i", &format!("sine=frequency=440:duration={seconds}"), "-c:a", "aac", "-shortest"]);
    }
    assert!(c.args(["-c:v", "mpeg4", "-q:v", "10"]).arg(path).status().unwrap().success());
}

#[test]
fn renders_vertical_and_wide_edits_without_touching_sources() {
    if !have_ffmpeg() {
        eprintln!("skipped: ffmpeg not found");
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let a = t.path().join("a.mp4");
    let b = t.path().join("b.mov");
    make_clip(&a, 6, "320x240", true);
    make_clip(&b, 4, "240x320", false); // no audio track: silence is added
    let before = (std::fs::read(&a).unwrap(), std::fs::read(&b).unwrap());

    // Real probe: out past the end is refused.
    let e = check_plan(&plan("x", "16:9", vec![seg(&a, 0.0, 9.0)])).unwrap_err();
    assert!(e[0].contains("past the end"), "{e:?}");

    let out = t.path().join("exports");
    let p = plan("Agent cut", "9:16", vec![seg(&a, 1.0, 3.0), seg(&b, 0.5, 2.0), seg(&a, 4.0, 5.0)]);
    let r = render_plan_into(&p, &out, &NoProgress).unwrap();
    assert_eq!(r.path, out.join("Agent cut.mp4"));
    assert!((r.total_s - 4.5).abs() < 1e-9);
    let info = probe_path(&r.path).unwrap();
    assert_eq!((info.width, info.height), (1080, 1920));
    assert_eq!(info.video_codec, "h264");
    assert!((info.duration_s - 4.5).abs() < 0.3, "duration {}", info.duration_s);

    // Same name again: a new file, the first one stays.
    let wide = plan("Agent cut", "16:9", vec![seg(&b, 0.0, 2.0)]);
    let r2 = render_plan_into(&wide, &out, &NoProgress).unwrap();
    assert_eq!(r2.path, out.join("Agent cut 2.mp4"));
    assert!(r.path.exists());
    let info = probe_path(&r2.path).unwrap();
    assert_eq!((info.width, info.height), (1920, 1080));

    assert_eq!((std::fs::read(&a).unwrap(), std::fs::read(&b).unwrap()), before, "sources unchanged");
    let leftovers: Vec<_> = std::fs::read_dir(&out).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains("partial")).collect();
    assert!(leftovers.is_empty());

    // An invalid plan renders nothing.
    assert!(render_plan_into(&plan("bad", "16:9", vec![seg(&a, 3.0, 1.0)]), &out, &NoProgress).is_err());
    assert!(!out.join("bad.mp4").exists());
}

#[test]
fn clip_links_must_point_at_video_files() {
    let dir = tempfile::tempdir().unwrap();
    let real = touch(dir.path(), "real.mp4");
    let secret = touch(dir.path(), "notes.txt");
    let good = dir.path().join("good.mov");
    std::os::unix::fs::symlink(&real, &good).unwrap();
    let bad = dir.path().join("sneaky.mp4");
    std::os::unix::fs::symlink(&secret, &bad).unwrap();
    assert_eq!(clip_file(&good.to_string_lossy()).unwrap(), std::fs::canonicalize(&real).unwrap());
    let e = clip_file(&bad.to_string_lossy()).unwrap_err();
    assert!(e.contains("not a video file"), "{e}");
    assert!(clip_file(&secret.to_string_lossy()).is_err());
    assert!(clip_file("relative.mp4").is_err());
}

#[test]
fn render_estimate_is_generous() {
    let dir = tempfile::tempdir().unwrap();
    let a = touch(dir.path(), "a.mp4");
    let c: CheckedPlan = check_plan_with(&plan("x", "16:9", vec![seg(&a, 0.0, 10.0)]), fake_probe).unwrap();
    let est = estimate_bytes(&c);
    // 10 s at the 15 Mbit/s peak plus audio is about 19 MB; the estimate covers it.
    assert!(est >= 10 * 15_000_000 / 8 && est < 40_000_000, "{est}");
    let longer = check_plan_with(&plan("x", "16:9", vec![seg(&a, 0.0, 20.0)]), fake_probe).unwrap();
    assert!(estimate_bytes(&longer) > est);
}
