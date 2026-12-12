//! Backup engine against a fake camera and folder destinations (R-006, R-007, R-029, R-030).

mod support;

use camhub_core::backup::WriteHook;
use camhub_core::common::NoProgress;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use support::*;

fn camera(dir: &std::path::Path, n: usize, size: usize) -> FakeSource {
    let src = FakeSource::new(&dir.join("camera"));
    for i in 0..n {
        src.add(&format!("100GOPRO/GX01{:04}.MP4", 1480 + i), &bytes(i as u64 + 1, size + i));
    }
    src
}

#[test]
fn r006_second_run_copies_nothing() {
    let (tmp, m) = manager();
    let src = camera(tmp.path(), 3, 300_000);
    let out = tmp.path().join("backup");
    std::fs::create_dir_all(&out).unwrap();
    let d = m.add_folder_destination("Disk".into(), out.to_string_lossy().into()).unwrap();

    let r1 = m.run_backup(&src, Arc::new(NoProgress)).unwrap();
    assert_eq!((r1.copied, r1.skipped, r1.failed), (3, 0, 0), "{:?}", r1.errors);
    for c in src.list_paths() {
        assert_eq!(std::fs::read(out.join(&c)).unwrap(), std::fs::read(src.root.join(&c)).unwrap());
    }
    assert_eq!(r1.pending_by_destination[0].count, 0);
    assert_eq!(src.fetches.load(Ordering::SeqCst), 3);

    let r2 = m.run_backup(&src, Arc::new(NoProgress)).unwrap();
    assert_eq!((r2.copied, r2.skipped, r2.failed), (0, 3, 0));
    assert_eq!(src.fetches.load(Ordering::SeqCst), 3, "second run must not download again");

    let copies = m.clip_copies(src.list_paths()).unwrap();
    assert!(copies.iter().all(|c| c.verified_destination_ids == vec![d.id.clone()]));
    assert!(!m.has_verified_copy("100GOPRO/NOPE.MP4".into()).unwrap());
}

#[test]
fn r007_abort_leaves_no_final_file_and_next_run_completes() {
    let (tmp, m) = manager();
    let src = FakeSource::new(&tmp.path().join("camera"));
    let clip = "100GOPRO/GX011483.MP4";
    let data = bytes(7, 5 * 1024 * 1024);
    src.add(clip, &data);
    let out = tmp.path().join("backup");
    std::fs::create_dir_all(&out).unwrap();
    m.add_folder_destination("Disk".into(), out.to_string_lossy().into()).unwrap();

    // 1. Cancelled while copying to the destination.
    let r = m.run_backup(&src, CancelAfter::new("Copying", 1024 * 1024)).unwrap();
    assert!(r.cancelled);
    assert_eq!(r.copied, 0);
    assert!(!out.join(clip).exists(), "no file under the final name");
    assert!(files_under(&out).is_empty(), "no partial file either: {:?}", files_under(&out));
    assert!(files_under(&m.data_dir().join("staging")).is_empty());

    // 2. Cable pulled mid-download.
    *src.fail_after.lock().unwrap() = Some(1024 * 1024);
    let r = m.run_backup(&src, Arc::new(NoProgress)).unwrap();
    assert_eq!((r.copied, r.failed), (0, 1));
    assert!(!out.join(clip).exists());
    assert!(files_under(&m.data_dir().join("staging")).is_empty());
    assert_eq!(r.pending_by_destination[0].count, 1);
    assert!(!m.has_verified_copy(clip.into()).unwrap());

    // 3. Next run completes.
    *src.fail_after.lock().unwrap() = None;
    let r = m.run_backup(&src, Arc::new(NoProgress)).unwrap();
    assert_eq!((r.copied, r.failed), (1, 0), "{:?}", r.errors);
    assert_eq!(std::fs::read(out.join(clip)).unwrap(), data);
    assert_eq!(files_under(&out), vec![clip.to_string()]);
    assert!(m.has_verified_copy(clip.into()).unwrap());
}

#[test]
fn r029_corrupt_copy_stays_unmarked() {
    let (mut_tmp, mut m) = manager();
    let tmp = mut_tmp;
    let src = camera(tmp.path(), 2, 200_000);
    let a_dir = tmp.path().join("a");
    let b_dir = tmp.path().join("b");
    std::fs::create_dir_all(&a_dir).unwrap();
    std::fs::create_dir_all(&b_dir).unwrap();
    let a = m.add_folder_destination("A".into(), a_dir.to_string_lossy().into()).unwrap();
    let b = m.add_folder_destination("B".into(), b_dir.to_string_lossy().into()).unwrap();

    // Flip one byte of every copy stored on B, after the write and before verification.
    let b_id = b.id.clone();
    let hook: WriteHook = Arc::new(move |dest: &str, file: &std::path::Path| {
        if dest == b_id {
            let mut d = std::fs::read(file).unwrap();
            d[1000] ^= 0xFF;
            std::fs::write(file, d).unwrap();
        }
    });
    m.set_write_hook(Some(hook));

    let r = m.run_backup(&src, Arc::new(NoProgress)).unwrap();
    assert_eq!((r.copied, r.failed), (2, 2));
    assert!(r.errors.iter().any(|e| e.contains("does not match")), "{:?}", r.errors);
    for c in m.clip_copies(src.list_paths()).unwrap() {
        assert_eq!(c.verified_destination_ids, vec![a.id.clone()], "B must stay unmarked for {}", c.path);
    }
    let pending_b = r.pending_by_destination.iter().find(|p| p.destination_id == b.id).unwrap();
    assert_eq!(pending_b.count, 2);

    // Without corruption the next run fixes B and leaves A alone.
    m.set_write_hook(None);
    let r = m.run_backup(&src, Arc::new(NoProgress)).unwrap();
    assert_eq!((r.copied, r.failed), (2, 0));
    for c in m.clip_copies(src.list_paths()).unwrap() {
        let mut want = vec![a.id.clone(), b.id.clone()];
        want.sort();
        assert_eq!(c.verified_destination_ids, want);
    }
}

#[test]
fn r030_offline_destination_pending_then_caught_up() {
    let (tmp, m) = manager();
    let src = camera(tmp.path(), 2, 150_000);
    let a_dir = tmp.path().join("a");
    std::fs::create_dir_all(&a_dir).unwrap();
    // B is an unplugged drive / unmounted share: its folder does not exist.
    let b_dir = tmp.path().join("Volumes/NAS/Backups");
    let a = m.add_folder_destination("A".into(), a_dir.to_string_lossy().into()).unwrap();
    let b = m.add_folder_destination("NAS".into(), b_dir.to_string_lossy().into()).unwrap();

    let r = m.run_backup(&src, Arc::new(NoProgress)).unwrap();
    assert_eq!(r.copied, 2, "reachable destination still gets the clips: {:?}", r.errors);
    let pa = r.pending_by_destination.iter().find(|p| p.destination_id == a.id).unwrap();
    let pb = r.pending_by_destination.iter().find(|p| p.destination_id == b.id).unwrap();
    assert_eq!((pa.count, pa.reachable), (0, true));
    assert_eq!((pb.count, pb.reachable), (2, false));
    assert!(!b_dir.exists(), "an offline folder is not created");

    std::fs::create_dir_all(&b_dir).unwrap(); // drive plugged back in
    let r = m.run_backup(&src, Arc::new(NoProgress)).unwrap();
    assert_eq!((r.copied, r.skipped), (2, 0));
    let pb = r.pending_by_destination.iter().find(|p| p.destination_id == b.id).unwrap();
    assert_eq!((pb.count, pb.reachable), (0, true));

    // Disabled destinations are left out.
    m.set_destination_enabled(b.id.clone(), false).unwrap();
    let r = m.run_backup(&src, Arc::new(NoProgress)).unwrap();
    assert_eq!(r.pending_by_destination.len(), 1);
}

trait Paths {
    fn list_paths(&self) -> Vec<String>;
}
impl Paths for FakeSource {
    fn list_paths(&self) -> Vec<String> {
        use camhub_core::backup::BackupSource;
        self.list().unwrap().into_iter().map(|m| m.path).collect()
    }
}
