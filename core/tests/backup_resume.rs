//! Resuming folder copies interrupted by a killed app or a pulled cable, and cleaning up
//! leftover half-copies (".part" files, AppleDouble files, sidecars).

mod support;

use camhub_core::backup::{BackupEvent, BackupObserver, BackupPhase, NoObserver};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};
use support::*;

const MIB: u64 = 1024 * 1024;
const CLIP: &str = "100GOPRO/GX011800.MP4";

#[derive(Default)]
struct Rec(Mutex<Vec<BackupEvent>>);

impl BackupObserver for Rec {
    fn event(&self, e: BackupEvent) {
        self.0.lock().unwrap().push(e);
    }
    fn is_cancelled(&self) -> bool {
        false
    }
    fn is_paused(&self) -> bool {
        false
    }
}

fn folder(tmp: &Path, name: &str) -> PathBuf {
    let p = tmp.join(name);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn part(dest: &Path, clip: &str) -> PathBuf {
    dest.join(format!("{clip}.part"))
}

fn sidecar(dest: &Path, clip: &str) -> PathBuf {
    let (dir, name) = clip.rsplit_once('/').unwrap();
    dest.join(dir).join(format!(".{name}.part.kshan"))
}

/// Leaves what a killed app leaves: a part file holding `prefix` and its sidecar.
fn leave_part(dest: &Path, clip: &str, prefix: &[u8], size: u64) {
    let p = part(dest, clip);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, prefix).unwrap();
    let side = serde_json::json!({ "clip_path": clip, "size_bytes": size, "created_unix": 0 });
    std::fs::write(sidecar(dest, clip), side.to_string()).unwrap();
}

fn set_age(p: &Path, age: Duration) {
    let f = std::fs::File::options().write(true).open(p).unwrap();
    f.set_modified(SystemTime::now() - age).unwrap();
}

#[test]
fn killed_copy_resumes_at_the_rounded_offset() {
    let (tmp, m) = manager();
    let src = FakeSource::new(&tmp.path().join("camera"));
    let data = bytes(11, (20 * MIB + 12_345) as usize);
    src.add(CLIP, &data);
    let a = folder(tmp.path(), "a");
    m.add_folder_destination("A".into(), a.to_string_lossy().into()).unwrap();
    // Killed after 7 MiB and a torn bit of the next write.
    let cut = (7 * MIB + 300_000) as usize;
    leave_part(&a, CLIP, &data[..cut], data.len() as u64);

    let rec = Rec::default();
    let r = m.run_backup_to(&src, None, None, &rec).unwrap();
    assert_eq!((r.copied, r.failed), (1, 0), "{:?}", r.errors);
    assert_eq!(r.resumed_bytes, 7 * MIB);
    // The ranged request starts 1 MiB early: that overlap is compared with the part's end.
    assert_eq!(*src.range_requests.lock().unwrap(), vec![6 * MIB]);
    assert_eq!(src.fetches.load(Ordering::SeqCst), 1);
    assert_eq!(std::fs::read(a.join(CLIP)).unwrap(), data);
    assert!(!part(&a, CLIP).exists() && !sidecar(&a, CLIP).exists());
    assert_eq!(files_under(&a), vec![CLIP.to_string()]);
    assert!(m.has_verified_copy(CLIP.into()).unwrap());

    let ev = rec.0.lock().unwrap();
    let resuming: Vec<_> = ev.iter().filter(|e| e.message.as_deref().is_some_and(|m| m.starts_with("Resuming at"))).collect();
    assert_eq!(resuming.len(), 1);
    assert_eq!(resuming[0].message.as_deref(), Some("Resuming at 7.0 MB"));
    assert!(ev.iter().any(|e| e.message.as_deref() == Some("Checking the part already copied")));
    let copying: Vec<u64> = ev.iter().filter(|e| e.phase == BackupPhase::Copying).map(|e| e.bytes_done).collect();
    assert_eq!(copying.first(), Some(&(7 * MIB)), "progress counts the resumed bytes");
    assert_eq!(copying.last(), Some(&(data.len() as u64)));
}

#[test]
fn mismatched_sidecar_starts_from_zero() {
    let (tmp, m) = manager();
    let src = FakeSource::new(&tmp.path().join("camera"));
    let data = bytes(12, (9 * MIB + 77) as usize);
    src.add(CLIP, &data);
    let a = folder(tmp.path(), "a");
    m.add_folder_destination("A".into(), a.to_string_lossy().into()).unwrap();
    // A part of an earlier clip with the same name but another size.
    leave_part(&a, CLIP, &data[..(3 * MIB) as usize], data.len() as u64 + 1);

    let r = m.run_backup_to(&src, None, None, &NoObserver).unwrap();
    assert_eq!((r.copied, r.failed, r.resumed_bytes), (1, 0, 0), "{:?}", r.errors);
    assert!(src.range_requests.lock().unwrap().is_empty());
    assert_eq!(std::fs::read(a.join(CLIP)).unwrap(), data);
    assert_eq!(files_under(&a), vec![CLIP.to_string()]);
}

#[test]
fn garbage_part_fails_once_then_copies_from_zero() {
    let (tmp, m) = manager();
    let src = FakeSource::new(&tmp.path().join("camera"));
    let data = bytes(13, (12 * MIB + 5) as usize);
    src.add(CLIP, &data);
    let a = folder(tmp.path(), "a");
    m.add_folder_destination("A".into(), a.to_string_lossy().into()).unwrap();
    leave_part(&a, CLIP, &bytes(999, (5 * MIB) as usize), data.len() as u64);

    let r = m.run_backup_to(&src, None, None, &NoObserver).unwrap();
    assert_eq!((r.copied, r.failed, r.resumed_bytes), (0, 1, 0));
    assert!(r.errors.iter().any(|e| e.contains("does not match")), "{:?}", r.errors);
    assert!(files_under(&a).is_empty(), "part, sidecar and final are gone: {:?}", files_under(&a));
    assert!(!m.has_verified_copy(CLIP.into()).unwrap());

    let r = m.run_backup_to(&src, None, None, &NoObserver).unwrap();
    assert_eq!((r.copied, r.failed, r.resumed_bytes), (1, 0, 0), "{:?}", r.errors);
    assert_eq!(std::fs::read(a.join(CLIP)).unwrap(), data);
    assert_eq!(src.range_requests.lock().unwrap().len(), 1, "only the first run asked for a range");
}

#[test]
fn source_ignoring_range_falls_back_to_zero() {
    let (tmp, m) = manager();
    let src = FakeSource::new(&tmp.path().join("camera"));
    src.ignore_range.store(true, Ordering::SeqCst);
    let data = bytes(14, (10 * MIB + 3) as usize);
    src.add(CLIP, &data);
    let a = folder(tmp.path(), "a");
    m.add_folder_destination("A".into(), a.to_string_lossy().into()).unwrap();
    leave_part(&a, CLIP, &data[..(6 * MIB) as usize], data.len() as u64);

    let r = m.run_backup_to(&src, None, None, &NoObserver).unwrap();
    assert_eq!((r.copied, r.failed, r.resumed_bytes), (1, 0, 0), "{:?}", r.errors);
    assert_eq!(src.range_requests.lock().unwrap().len(), 1);
    assert_eq!(src.fetches.load(Ordering::SeqCst), 1, "the 200 answer is used as the full stream");
    assert_eq!(std::fs::read(a.join(CLIP)).unwrap(), data);
    assert_eq!(files_under(&a), vec![CLIP.to_string()]);
}

#[test]
fn two_folders_resume_from_the_shorter_part() {
    let (tmp, m) = manager();
    let src = FakeSource::new(&tmp.path().join("camera"));
    let data = bytes(15, (16 * MIB + 999) as usize);
    src.add(CLIP, &data);
    let (a, b) = (folder(tmp.path(), "a"), folder(tmp.path(), "b"));
    m.add_folder_destination("A".into(), a.to_string_lossy().into()).unwrap();
    m.add_folder_destination("B".into(), b.to_string_lossy().into()).unwrap();
    leave_part(&a, CLIP, &data[..(9 * MIB + 5) as usize], data.len() as u64);
    leave_part(&b, CLIP, &data[..(5 * MIB + 777) as usize], data.len() as u64);

    let r = m.run_backup_to(&src, None, None, &NoObserver).unwrap();
    assert_eq!((r.copied, r.failed), (2, 0), "{:?}", r.errors);
    assert_eq!(r.resumed_bytes, 5 * MIB);
    assert_eq!(*src.range_requests.lock().unwrap(), vec![4 * MIB]);
    for d in [&a, &b] {
        assert_eq!(std::fs::read(d.join(CLIP)).unwrap(), data);
        assert_eq!(files_under(d), vec![CLIP.to_string()]);
    }
}

#[test]
fn pulled_cable_keeps_the_part_and_the_next_run_resumes() {
    let (tmp, m) = manager();
    let src = FakeSource::new(&tmp.path().join("camera"));
    let data = bytes(16, (14 * MIB + 1) as usize);
    src.add(CLIP, &data);
    let a = folder(tmp.path(), "a");
    m.add_folder_destination("A".into(), a.to_string_lossy().into()).unwrap();

    *src.fail_after.lock().unwrap() = Some(9 * MIB);
    let r = m.run_backup_to(&src, None, None, &NoObserver).unwrap();
    assert_eq!((r.copied, r.failed), (0, 1));
    assert_eq!(std::fs::metadata(part(&a, CLIP)).unwrap().len(), 8 * MIB, "two whole chunks kept");
    assert!(sidecar(&a, CLIP).exists());

    *src.fail_after.lock().unwrap() = None;
    let r = m.run_backup_to(&src, None, None, &NoObserver).unwrap();
    assert_eq!((r.copied, r.failed, r.resumed_bytes), (1, 0, 8 * MIB), "{:?}", r.errors);
    assert_eq!(std::fs::read(a.join(CLIP)).unwrap(), data);
    assert_eq!(files_under(&a), vec![CLIP.to_string()]);
}

#[test]
fn cleanup_removes_only_dead_leftovers() {
    let (tmp, m) = manager();
    let src = FakeSource::new(&tmp.path().join("camera"));
    src.add(CLIP, &bytes(17, (2 * MIB) as usize));
    let a = folder(tmp.path(), "a");
    m.add_folder_destination("A".into(), a.to_string_lossy().into()).unwrap();
    let r = m.run_backup_to(&src, None, None, &NoObserver).unwrap();
    assert_eq!((r.copied, r.freed_bytes), (1, 0));

    let dir = a.join("100GOPRO");
    let write = |name: &str, len: usize| {
        let p = dir.join(name);
        std::fs::write(&p, bytes(len as u64, len)).unwrap();
        p
    };
    // Removed: a part (with AppleDouble and sidecar) of the clip already verified here.
    write("GX011800.MP4.part", 300_000);
    write("._GX011800.MP4.part", 4096);
    let side = serde_json::json!({ "clip_path": CLIP, "size_bytes": 2 * MIB, "created_unix": 0 }).to_string();
    std::fs::write(dir.join(".GX011800.MP4.part.kshan"), &side).unwrap();
    // Removed: a part without sidecar, two days old, and its AppleDouble.
    let old = write("GX011801.MP4.part", 500_000);
    set_age(&old, Duration::from_secs(48 * 3600));
    let old_ad = write("._GX011801.MP4.part", 4096);
    set_age(&old_ad, Duration::from_secs(48 * 3600));
    // Removed: a sidecar whose part is gone.
    std::fs::write(dir.join(".GX011802.MP4.part.kshan"), "{}").unwrap();
    let removed = 300_000 + 4096 + side.len() as u64 + 500_000 + 4096 + 2;

    // Kept: a fresh part without sidecar, a part of a clip still on the camera (fresh or old
    // does not matter while its sidecar matches), unrelated files, a symlinked part, and
    // anything behind a symlinked folder.
    write("GX011803.MP4.part", 100_000);
    let other_clip = "100GOPRO/GX011804.MP4";
    src.add(other_clip, &bytes(18, (3 * MIB) as usize));
    leave_part(&a, other_clip, &bytes(18, (3 * MIB) as usize)[..MIB as usize], 3 * MIB);
    set_age(&part(&a, other_clip), Duration::from_secs(72 * 3600));
    write("notes.txt", 10);
    write("GX011805.MP4.part.bak", 10);
    write(".DS_Store", 10);
    std::fs::write(a.join("readme.part"), "x").unwrap();
    set_age(&a.join("readme.part"), Duration::from_secs(1));
    let outside = folder(tmp.path(), "outside");
    let target = outside.join("GX011806.MP4.part");
    std::fs::write(&target, "keep").unwrap();
    set_age(&target, Duration::from_secs(48 * 3600));
    std::os::unix::fs::symlink(&target, dir.join("GX011806.MP4.part")).unwrap();
    std::os::unix::fs::symlink(&outside, a.join("200GOPRO")).unwrap();

    let before = files_under(&a);
    // Only the selected clip is copied, so GX011804's part is left as it is by the run itself.
    let r = m.run_backup_to(&src, Some(vec![CLIP.into()]), None, &NoObserver).unwrap();
    assert_eq!((r.copied, r.skipped), (0, 1), "{:?}", r.errors);
    assert_eq!(r.freed_bytes, removed);
    let after = files_under(&a);
    let gone: Vec<_> = before.iter().filter(|f| !after.contains(f)).cloned().collect();
    let mut want = vec![
        "100GOPRO/.GX011800.MP4.part.kshan",
        "100GOPRO/.GX011802.MP4.part.kshan",
        "100GOPRO/GX011800.MP4.part",
        "100GOPRO/GX011801.MP4.part",
        "100GOPRO/._GX011800.MP4.part",
        "100GOPRO/._GX011801.MP4.part",
    ];
    want.sort();
    assert_eq!(gone, want);
    assert!(target.exists(), "symlink target untouched");
    assert!(part(&a, other_clip).exists() && sidecar(&a, other_clip).exists());
    assert!(a.join("readme.part").exists());
}

#[test]
fn failed_verify_after_resume_removes_the_copy() {
    let (tmp, mut m) = manager();
    let src = FakeSource::new(&tmp.path().join("camera"));
    let data = bytes(19, (6 * MIB + 9) as usize);
    src.add(CLIP, &data);
    let a = folder(tmp.path(), "a");
    m.add_folder_destination("A".into(), a.to_string_lossy().into()).unwrap();
    leave_part(&a, CLIP, &data[..(3 * MIB) as usize], data.len() as u64);
    // Flip a byte of the written file before it is read back.
    m.set_write_hook(Some(std::sync::Arc::new(|_: &str, f: &Path| {
        let mut d = std::fs::read(f).unwrap();
        d[10] ^= 0xFF;
        std::fs::write(f, d).unwrap();
    })));
    let r = m.run_backup_to(&src, None, None, &NoObserver).unwrap();
    assert_eq!((r.copied, r.failed), (0, 1));
    assert!(files_under(&a).is_empty(), "{:?}", files_under(&a));

    m.set_write_hook(None);
    let r = m.run_backup_to(&src, None, None, &NoObserver).unwrap();
    assert_eq!((r.copied, r.resumed_bytes), (1, 0), "{:?}", r.errors);
    assert_eq!(std::fs::read(a.join(CLIP)).unwrap(), data);
}
