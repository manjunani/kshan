//! R-003 / R-004: parse the recorded /gopro/media/list and /gopro/media/info responses.

use camhub_core::camera::{Camera, MediaKind};
use camhub_core::media::{kind_for, lrv_name, lrv_path, parse_media_info, parse_media_list};

const LIST: &[u8] = include_bytes!("fixtures/media_list.json");

#[test]
fn parses_every_entry_of_recorded_list() {
    let items = parse_media_list(LIST).unwrap();
    // Count must match the camera's media list.
    let raw: serde_json::Value = serde_json::from_slice(LIST).unwrap();
    let raw_count: usize = raw["media"].as_array().unwrap().iter().map(|f| f["fs"].as_array().unwrap().len()).sum();
    assert_eq!(items.len(), 28);
    assert_eq!(items.len(), raw_count);
    assert_eq!(items.iter().filter(|i| i.kind == MediaKind::Video).count(), 22);
    assert_eq!(items.iter().filter(|i| i.kind == MediaKind::Photo).count(), 6);
    assert!(items.iter().all(|i| i.folder == "100GOPRO" && i.path == format!("100GOPRO/{}", i.name)));
    assert!(items.iter().all(|i| i.created_unix > 1_700_000_000 && i.size_bytes > 0));
    // Every video reports an LRV, no photo does.
    assert!(items.iter().all(|i| i.lrv_size.is_some() == (i.kind == MediaKind::Video)));
}

#[test]
fn first_video_and_photo_fields() {
    let items = parse_media_list(LIST).unwrap();
    let v = items.iter().find(|i| i.name == "GX011431.MP4").unwrap();
    assert_eq!(v.path, "100GOPRO/GX011431.MP4");
    assert_eq!(v.kind, MediaKind::Video);
    assert_eq!(v.created_unix, 1790000965);
    assert_eq!(v.size_bytes, 506923162);
    assert_eq!(v.lrv_size, Some(45926564));
    let p = items.iter().find(|i| i.name == "GOPR1446.JPG").unwrap();
    assert_eq!(p.kind, MediaKind::Photo);
    assert_eq!(p.size_bytes, 6733108);
    assert_eq!(p.lrv_size, None);
}

#[test]
fn kinds_and_lrv_names() {
    assert_eq!(kind_for("GX011483.MP4"), MediaKind::Video);
    assert_eq!(kind_for("GOPR1446.JPG"), MediaKind::Photo);
    assert_eq!(kind_for("GOPR1446.GPR"), MediaKind::Photo);
    assert_eq!(kind_for("GL011483.LRV"), MediaKind::Other);
    assert_eq!(lrv_name("GX011483.MP4").as_deref(), Some("GL011483.LRV"));
    assert_eq!(lrv_name("GH021483.MP4").as_deref(), Some("GL021483.LRV"));
    assert_eq!(lrv_name("GOPR1446.JPG"), None);
    assert_eq!(lrv_path("100GOPRO/GX011483.MP4").as_deref(), Some("100GOPRO/GL011483.LRV"));

    let cam = Camera::with_base_url("http://172.24.146.51:8080".into());
    assert_eq!(
        cam.lrv_url("100GOPRO/GX011483.MP4".into()).as_deref(),
        Some("http://172.24.146.51:8080/videos/DCIM/100GOPRO/GL011483.LRV")
    );
    assert_eq!(cam.lrv_url("100GOPRO/GOPR1446.JPG".into()), None);
}

#[test]
fn media_info_video_and_photo() {
    let v = parse_media_info("100GOPRO/GX011483.MP4", include_bytes!("fixtures/media_info_video.json")).unwrap();
    assert_eq!(v.duration_s, Some(113));
    assert_eq!((v.width, v.height), (Some(3840), Some(2160)));
    assert!((v.fps.unwrap() - 100.0).abs() < 1e-9);

    let p = parse_media_info("100GOPRO/GOPR1446.JPG", include_bytes!("fixtures/media_info_photo.json")).unwrap();
    assert_eq!((p.width, p.height), (Some(5568), Some(4872)));
    assert_eq!(p.duration_s, None);
    assert_eq!(p.fps, None);
}
