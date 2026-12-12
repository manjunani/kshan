//! R-068: auto-backup on connect runs once per connection, never when off, and not when space is short.

mod support;

use camhub_core::autobackup::{auto_backup_with, enabled_in, set_enabled_in};
use camhub_core::backup::FreeSpaceProbe;
use camhub_core::common::NoProgress;
use camhub_core::error::Result;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use support::*;

struct NoSpace;
impl FreeSpaceProbe for NoSpace {
    fn free_bytes(&self, _path: &Path) -> Result<u64> {
        Ok(0)
    }
}

fn setup() -> (tempfile::TempDir, camhub_core::backup::BackupManager, FakeSource) {
    let (tmp, m) = manager();
    let src = FakeSource::new(&tmp.path().join("camera"));
    for i in 0..2 {
        src.add(&format!("100GOPRO/GX01{:04}.MP4", 1600 + i), &bytes(i as u64 + 3, 50_000));
    }
    let out = tmp.path().join("backup");
    std::fs::create_dir_all(&out).unwrap();
    m.add_folder_destination("Disk".into(), out.to_string_lossy().into()).unwrap();
    (tmp, m, src)
}

#[test]
fn off_by_default_and_never_runs_when_off() {
    let (_tmp, m, src) = setup();
    assert!(!enabled_in(m.data_dir()), "default is off");
    assert!(auto_backup_with(&m, &src, "conn-off", Arc::new(NoProgress)).is_none());
    assert_eq!(src.fetches.load(Ordering::SeqCst), 0);

    set_enabled_in(m.data_dir(), true).unwrap();
    set_enabled_in(m.data_dir(), false).unwrap();
    assert!(!enabled_in(m.data_dir()));
    assert!(auto_backup_with(&m, &src, "conn-off-2", Arc::new(NoProgress)).is_none());
    assert_eq!(src.fetches.load(Ordering::SeqCst), 0);
}

#[test]
fn runs_once_per_connection() {
    let (_tmp, m, src) = setup();
    set_enabled_in(m.data_dir(), true).unwrap();
    assert!(enabled_in(m.data_dir()));
    assert!(m.data_dir().join("autobackup.json").is_file());

    let r = auto_backup_with(&m, &src, "GP123-boot1", Arc::new(NoProgress)).expect("first call runs");
    assert_eq!((r.copied, r.failed), (2, 0), "{:?}", r.errors);
    assert!(auto_backup_with(&m, &src, "GP123-boot1", Arc::new(NoProgress)).is_none(), "same connection: no second run");
    assert_eq!(src.fetches.load(Ordering::SeqCst), 2);

    // A new connection runs again (nothing left to copy).
    src.add("100GOPRO/GX011700.MP4", &bytes(99, 40_000));
    let r = auto_backup_with(&m, &src, "GP123-boot2", Arc::new(NoProgress)).expect("new connection runs");
    assert_eq!((r.copied, r.skipped), (1, 2));
}

#[test]
fn skips_when_plan_is_not_ok() {
    let (_tmp, mut m, src) = setup();
    m.set_free_space_probe(Arc::new(NoSpace));
    set_enabled_in(m.data_dir(), true).unwrap();
    assert!(auto_backup_with(&m, &src, "conn-full", Arc::new(NoProgress)).is_none());
    assert_eq!(src.fetches.load(Ordering::SeqCst), 0);
}
