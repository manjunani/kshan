//! folder import with brand detection, saved sources, thumbnails, DJI .SRT logs.

use camhub_core::camera::MediaKind;
use camhub_core::djisrt::{parse_srt, read_flight_log};
use camhub_core::edit::ffmpeg_path;
use camhub_core::import::{clip_thumbnail, import_folder, INSV_NOTE};
use camhub_core::sources::{add_source, list_sources, remove_source, source_clips};
use std::path::{Path, PathBuf};
use std::process::Command;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

/// Writes a short test clip (mpeg4 + AAC, no GPL encoders). `extra` goes before the output.
fn make_clip(out: &Path, secs: u32, extra: &[&str]) {
    let st = Command::new(ffmpeg_path())
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"])
        .args(["-f", "lavfi", "-i", &format!("testsrc=size=320x240:rate=25:duration={secs}")])
        .args(["-f", "lavfi", "-i", &format!("sine=frequency=440:duration={secs}")])
        .args(["-c:v", "mpeg4", "-q:v", "8", "-c:a", "aac", "-shortest"])
        .args(extra)
        .arg(out)
        .status()
        .expect("ffmpeg runs");
    assert!(st.success(), "ffmpeg made {}", out.display());
}

fn build_card(root: &Path) {
    let dji = root.join("DCIM/100MEDIA");
    std::fs::create_dir_all(&dji).unwrap();
    make_clip(&dji.join("DJI_0001.MP4"), 2, &[]);
    std::fs::copy(fixture("dji_new.SRT"), dji.join("DJI_0001.SRT")).unwrap();
    let gp = root.join("DCIM/100GOPRO");
    std::fs::create_dir_all(&gp).unwrap();
    std::fs::copy(dji.join("DJI_0001.MP4"), gp.join("GX010042.MP4")).unwrap();
    let insta = root.join("Insta360");
    std::fs::create_dir_all(&insta).unwrap();
    std::fs::write(insta.join("VID_20240501_101203_00_001.insv"), b"not really a 360 file").unwrap();
    make_clip(&insta.join("VID_20240501_101500_00_002.mp4"), 1, &["-metadata", "comment=Insta360 ONE X2"]);
    make_clip(&root.join("holiday.mov"), 1, &[]);
    std::fs::write(root.join("._holiday.mov"), b"appledouble").unwrap();
    std::fs::write(root.join("notes.txt"), b"skip me").unwrap();
    let st = Command::new(ffmpeg_path())
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-f", "lavfi", "-i", "testsrc=size=640x480", "-frames:v", "1"])
        .arg(root.join("photo.jpg"))
        .status()
        .unwrap();
    assert!(st.success());
    // Deeper than 4 levels below the chosen folder: ignored.
    let deep = root.join("a/b/c/d/e");
    std::fs::create_dir_all(&deep).unwrap();
    std::fs::copy(root.join("holiday.mov"), deep.join("too_deep.mov")).unwrap();
}

#[test]
fn import_folder_detects_brands_and_probes() {
    let dir = tempfile::tempdir().unwrap();
    build_card(dir.path());
    let clips = import_folder(dir.path().to_string_lossy().into_owned()).unwrap();
    let names: Vec<&str> = clips.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(clips.len(), 6, "{names:?}");
    assert!(!names.contains(&"too_deep.mov") && !names.contains(&"._holiday.mov"));
    let by = |n: &str| clips.iter().find(|c| c.name == n).unwrap_or_else(|| panic!("{n} in {names:?}"));

    let dji = by("DJI_0001.MP4");
    assert_eq!(dji.source_label, "DJI");
    assert!(Path::new(&dji.path).is_absolute());
    assert_eq!(dji.kind, MediaKind::Video);
    assert!(dji.flight_log.as_deref().is_some_and(|p| p.ends_with("DJI_0001.SRT")));
    let d = dji.duration_s.unwrap();
    assert!((d - 2.0).abs() < 0.2, "duration {d}");
    assert_eq!((dji.width, dji.height), (Some(320), Some(240)));
    assert!((dji.fps.unwrap() - 25.0).abs() < 0.1);
    assert!(dji.size_bytes > 0);

    assert_eq!(by("GX010042.MP4").source_label, "GoPro (SD card)");
    let insv = by("VID_20240501_101203_00_001.insv");
    assert_eq!(insv.source_label, "Insta360");
    assert_eq!(insv.note.as_deref(), Some(INSV_NOTE));
    assert_eq!(insv.duration_s, None);
    assert_eq!(by("VID_20240501_101500_00_002.mp4").source_label, "Insta360");
    let mov = by("holiday.mov");
    assert_eq!(mov.source_label, "Folder");
    assert!(mov.flight_log.is_none() && mov.note.is_none());
    let photo = by("photo.jpg");
    assert_eq!(photo.kind, MediaKind::Photo);
    assert_eq!(photo.width, Some(640));
    assert_eq!(photo.duration_s, None);

    // Thumbnail: a JPEG 320 px wide.
    let jpg = clip_thumbnail(dji.path.clone()).unwrap();
    assert_eq!(&jpg[..2], &[0xFF, 0xD8]);
    let t = dir.path().join("thumb.jpg");
    std::fs::write(&t, &jpg).unwrap();
    let info = camhub_core::edit::probe_path(&t).unwrap();
    assert_eq!(info.width, 320);
    assert!(clip_thumbnail(insv.path.clone()).is_err());
    assert!(import_folder(dir.path().join("missing").to_string_lossy().into_owned()).is_err());
}

#[test]
fn sources_persist_in_data_dir() {
    let data = tempfile::tempdir().unwrap();
    std::env::set_var("CAMHUB_DATA_DIR", data.path());
    let card = tempfile::tempdir().unwrap();
    make_clip(&card.path().join("DJI_0007.MP4"), 1, &[]);
    let card_path = card.path().to_string_lossy().into_owned();

    assert!(list_sources().unwrap().is_empty());
    let s = add_source(card_path.clone(), "DJI".into()).unwrap();
    assert_eq!(s.label, "DJI");
    assert!(s.added_unix > 0);
    // The real path is stored (the temp folder is behind a link on macOS).
    assert_eq!(s.path, std::fs::canonicalize(card.path()).unwrap().to_string_lossy());
    // Same folder again, also through a link: refused, nothing changes.
    let e = add_source(card_path.clone(), "My drone".into()).unwrap_err().to_string();
    assert!(e.contains("already added"), "{e}");
    let link = data.path().join("card-link");
    std::os::unix::fs::symlink(card.path(), &link).unwrap();
    assert!(add_source(link.to_string_lossy().into_owned(), "x".into()).unwrap_err().to_string().contains("already added"));
    let list = list_sources().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].label, "DJI");
    assert!(data.path().join("sources.json").is_file());

    let clips = source_clips(s.id.clone()).unwrap();
    assert_eq!(clips.len(), 1);
    assert_eq!(clips[0].source_label, "DJI");

    assert!(add_source(card.path().join("nope").to_string_lossy().into_owned(), "x".into()).is_err());
    // Never the disk, the home folder, its Library or a system folder.
    let home = std::env::var("HOME").unwrap();
    for p in ["/".to_string(), "/System".into(), "/usr/bin".into(), "/etc".into(), "/private".into(), "/Library".into(), home.clone(), format!("{home}/Library")] {
        if Path::new(&p).is_dir() {
            let e = add_source(p.clone(), "x".into()).unwrap_err().to_string();
            assert!(e.contains("cannot be added"), "{p}: {e}");
        }
    }
    // Labels lose control and invisible characters.
    let other = tempfile::tempdir().unwrap();
    let o = add_source(other.path().to_string_lossy().into_owned(), "Card\u{202E}\n\u{7}X".into()).unwrap();
    assert_eq!(o.label, "CardX");
    remove_source(o.id).unwrap();
    assert!(source_clips("missing".into()).is_err());
    remove_source(s.id.clone()).unwrap();
    assert!(list_sources().unwrap().is_empty());
    assert!(remove_source(s.id).is_err());
}

#[test]
fn dji_srt_new_format() {
    let log = read_flight_log(fixture("dji_new.SRT").to_string_lossy().into_owned()).unwrap();
    assert_eq!(log.len(), 10, "{log:?}");
    let first = &log[0];
    assert_eq!(first.t_s, 0.0);
    assert!((first.lat + 12.971599).abs() < 1e-9);
    assert!((first.lon - 57.594566).abs() < 1e-9);
    assert!((first.alt_m - 30.2).abs() < 1e-6);
    for (i, s) in log.iter().enumerate() {
        assert!((s.t_s - i as f64).abs() < 0.01);
        // About 6.7 m north and 3.3 m east per second; this format has no H.S.
        let v = s.speed_mps.unwrap();
        assert!((v - 7.4).abs() < 0.3, "speed {v} at {i}");
    }
}

#[test]
fn dji_srt_old_format() {
    let log = read_flight_log(fixture("dji_old.SRT").to_string_lossy().into_owned()).unwrap();
    assert_eq!(log.len(), 10);
    assert!((log[0].lat + 12.971599).abs() < 1e-9, "GPS(lon,lat,alt) order");
    assert!((log[0].lon - 57.594566).abs() < 1e-9);
    assert!((log[0].alt_m - 30.2).abs() < 1e-6, "H wins over the GPS altitude");
    for (k, s) in log.iter().enumerate() {
        let want = 5.2 + k as f64 * 0.5;
        assert!((s.speed_mps.unwrap() - want).abs() < 1e-6, "H.S at {k}");
    }
}

#[test]
fn dji_srt_skips_no_fix_and_garbage() {
    let text = "1\r\n00:00:00,000 --> 00:00:00,033\r\n[latitude: 0.000000] [longitude: 0.000000] [rel_alt: 0.0 abs_alt: 0.0]\r\n\r\n\
                2\r\n00:00:01,000 --> 00:00:01,033\r\n[latitude: 1.5] [longtitude: 2.5] [altitude: 7.0]\r\n\r\nnonsense";
    let log = parse_srt(text);
    assert_eq!(log.len(), 1);
    assert_eq!((log[0].lat, log[0].lon, log[0].alt_m), (1.5, 2.5, 7.0));
    assert!(parse_srt("").is_empty());
}
