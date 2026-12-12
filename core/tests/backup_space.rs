//! Free-space check, selected backup and offline library copies (R-033, R-034, R-035).

mod support;

use camhub_core::backup::{BackupSource, FreeSpaceProbe, HEADROOM_BYTES};
use camhub_core::common::NoProgress;
use camhub_core::error::Result;
use camhub_core::CamError;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use support::*;

const GB: u64 = 1024 * 1024 * 1024;

/// Free bytes by path prefix (longest match wins); everything else has `default`.
struct FakeProbe {
    rules: Mutex<Vec<(PathBuf, u64)>>,
    default: u64,
}

impl FakeProbe {
    fn new(default: u64) -> Arc<Self> {
        Arc::new(Self { rules: Mutex::new(Vec::new()), default })
    }
    fn set(&self, prefix: &Path, free: u64) {
        self.rules.lock().unwrap().push((prefix.to_path_buf(), free));
    }
}

impl FreeSpaceProbe for FakeProbe {
    fn free_bytes(&self, path: &Path) -> Result<u64> {
        let rules = self.rules.lock().unwrap();
        Ok(rules
            .iter()
            .filter(|(p, _)| path.starts_with(p))
            .max_by_key(|(p, _)| p.as_os_str().len())
            .map(|(_, f)| *f)
            .unwrap_or(self.default))
    }
}

fn camera(dir: &Path, n: usize) -> FakeSource {
    let src = FakeSource::new(&dir.join("camera"));
    for i in 0..n {
        src.add(&format!("100GOPRO/GX01{:04}.MP4", 1500 + i), &bytes(i as u64 + 11, 100_000 + i * 1000));
    }
    src
}

fn paths(src: &FakeSource) -> Vec<String> {
    src.list().unwrap().into_iter().map(|m| m.path).collect()
}

#[test]
fn r034_refuses_when_destination_short_and_names_it() {
    let (tmp, mut m) = manager();
    let src = camera(tmp.path(), 3);
    let disk = tmp.path().join("disk");
    let nas = tmp.path().join("nas");
    std::fs::create_dir_all(&disk).unwrap();
    std::fs::create_dir_all(&nas).unwrap();
    m.add_folder_destination("Disk".into(), disk.to_string_lossy().into()).unwrap();
    m.add_folder_destination("Big NAS".into(), nas.to_string_lossy().into()).unwrap();
    let total: u64 = src.list().unwrap().iter().map(|c| c.size_bytes).sum();

    let probe = FakeProbe::new(500 * GB);
    probe.set(&disk, GB); // 1 GB free < clips + 2 GB headroom
    m.set_free_space_probe(probe.clone());

    let plan = m.backup_plan(&src, None).unwrap();
    assert!(!plan.ok);
    assert_eq!(plan.clip_count, 3);
    assert_eq!(plan.bytes_needed, total);
    assert_eq!(plan.staging_free_bytes, 500 * GB);
    let d = plan.destinations.iter().find(|d| d.name == "Disk").unwrap();
    assert_eq!((d.free_bytes, d.needed_bytes, d.ok, d.kind_label.as_str()), (Some(GB), total, false, "Folder"));
    let n = plan.destinations.iter().find(|d| d.name == "Big NAS").unwrap();
    assert!(n.ok);
    assert!(plan.message.contains("Not enough space on Disk"), "{}", plan.message);
    assert!(plan.message.contains("2 GB headroom"), "{}", plan.message);
    assert!(!plan.message.contains("Big NAS"), "{}", plan.message);

    match m.run_backup(&src, Arc::new(NoProgress)) {
        Err(CamError::Destination { msg }) => assert_eq!(msg, plan.message),
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert!(files_under(&disk).is_empty() && files_under(&nas).is_empty(), "nothing copied after a refusal");

    // Exactly needed + 2 GB is enough.
    probe.set(&disk, total + HEADROOM_BYTES);
    let r = m.run_backup(&src, Arc::new(NoProgress)).unwrap();
    assert_eq!((r.copied, r.failed), (6, 0), "{:?}", r.errors);

    // Nothing left to copy: no space needed, even on a full disk.
    probe.set(&disk, 0);
    let plan = m.backup_plan(&src, None).unwrap();
    assert!(plan.ok, "{}", plan.message);
    assert_eq!((plan.clip_count, plan.bytes_needed), (0, 0));
}

#[test]
fn r034_staging_needs_largest_clip_plus_headroom() {
    let (tmp, mut m) = manager();
    let src = camera(tmp.path(), 3);
    let disk = tmp.path().join("disk");
    std::fs::create_dir_all(&disk).unwrap();
    m.add_folder_destination("Disk".into(), disk.to_string_lossy().into()).unwrap();
    let largest = src.list().unwrap().iter().map(|c| c.size_bytes).max().unwrap();

    let probe = FakeProbe::new(500 * GB);
    probe.set(&m.data_dir().join("staging"), largest + HEADROOM_BYTES - 1);
    m.set_free_space_probe(probe.clone());
    let plan = m.backup_plan(&src, None).unwrap();
    assert!(!plan.ok);
    assert!(plan.message.contains("staging"), "{}", plan.message);
    assert!(plan.destinations.iter().all(|d| d.ok));

    probe.set(&m.data_dir().join("staging"), largest + HEADROOM_BYTES);
    assert!(m.backup_plan(&src, None).unwrap().ok);
}

#[test]
fn r034_offline_folder_is_not_a_refusal() {
    let (tmp, mut m) = manager();
    let src = camera(tmp.path(), 2);
    let gone = tmp.path().join("Volumes/Unplugged");
    m.add_folder_destination("Unplugged".into(), gone.to_string_lossy().into()).unwrap();
    m.set_free_space_probe(FakeProbe::new(0));
    // Staging is full too, but that is only checked against clips to copy, which there are.
    let plan = m.backup_plan(&src, None).unwrap();
    assert_eq!(plan.destinations[0].free_bytes, None);
    assert!(plan.destinations[0].ok);
    assert!(!plan.ok, "staging with 0 bytes free must refuse: {}", plan.message);
}

#[test]
fn r035_backs_up_only_selected_clips() {
    let (tmp, mut m) = manager();
    let src = camera(tmp.path(), 5);
    let disk = tmp.path().join("disk");
    std::fs::create_dir_all(&disk).unwrap();
    m.add_folder_destination("Disk".into(), disk.to_string_lossy().into()).unwrap();
    m.set_free_space_probe(FakeProbe::new(500 * GB));
    let all = paths(&src);
    let chosen = vec![all[1].clone(), all[3].clone()];

    let plan = m.backup_plan(&src, Some(chosen.clone())).unwrap();
    assert_eq!(plan.clip_count, 2);

    let r = m.run_backup_selected(&src, chosen.clone(), Arc::new(NoProgress)).unwrap();
    assert_eq!((r.copied, r.failed, r.skipped), (2, 0, 0), "{:?}", r.errors);
    let mut want = chosen.clone();
    want.sort();
    assert_eq!(files_under(&disk), want);
    assert_eq!(src.fetches.load(std::sync::atomic::Ordering::SeqCst), 2);
    // Pending still counts every clip on the camera.
    assert_eq!(r.pending_by_destination[0].count, 3);
    for p in &all {
        assert_eq!(m.has_verified_copy(p.clone()).unwrap(), chosen.contains(p), "{p}");
    }
}

#[test]
fn r033_local_backups_lists_existing_files_only() {
    let (tmp, mut m) = manager();
    let src = camera(tmp.path(), 3);
    let disk = tmp.path().join("disk");
    let other = tmp.path().join("other");
    std::fs::create_dir_all(&disk).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let d = m.add_folder_destination("Disk".into(), disk.to_string_lossy().into()).unwrap();
    let o = m.add_folder_destination("Other".into(), other.to_string_lossy().into()).unwrap();
    m.set_free_space_probe(FakeProbe::new(500 * GB));
    let r = m.run_backup(&src, Arc::new(NoProgress)).unwrap();
    assert_eq!(r.copied, 6, "{:?}", r.errors);

    let all = paths(&src);
    std::fs::remove_file(disk.join(&all[0])).unwrap(); // deleted by hand on the drive
    std::fs::rename(&other, tmp.path().join("other-unplugged")).unwrap(); // drive unplugged

    let local = m.local_backups().unwrap();
    assert_eq!(local.len(), 2, "{local:?}");
    for b in &local {
        assert_eq!(b.destination_id, d.id);
        assert_eq!(b.destination_name, "Disk");
        assert_ne!(b.destination_id, o.id);
        assert!(Path::new(&b.local_file).is_absolute() && Path::new(&b.local_file).is_file());
        assert_eq!(b.local_file, disk.join(&b.clip_path).to_string_lossy());
        assert_eq!(b.size_bytes, std::fs::metadata(&b.local_file).unwrap().len());
        assert!(b.verified_at > 0);
    }
    let listed: Vec<&str> = local.iter().map(|b| b.clip_path.as_str()).collect();
    assert_eq!(listed, vec![all[1].as_str(), all[2].as_str()]);
}
