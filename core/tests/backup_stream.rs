//! Backup engine v2: one read from the camera streamed to several destinations at once,
//! per-run destination choice, pause/cancel, bounded memory, and deleting from the camera.

mod support;

use camhub_core::backup::{BackupEvent, BackupObserver, BackupPhase, BackupSource, ChunkHook, CHANNEL_CAP, CHUNK};
use camhub_core::error::CamError;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use support::*;

const MIB: usize = 1024 * 1024;

/// Records events; cancels or pauses when a Copying event reaches `at` bytes.
#[derive(Default)]
struct Rec {
    events: Mutex<Vec<BackupEvent>>,
    cancel_at: Option<u64>,
    pause_at: Option<u64>,
    cancelled: AtomicBool,
    paused: AtomicBool,
    /// The pause fires once; after resume the run goes on.
    pause_fired: AtomicBool,
    copied_max: AtomicU64,
}

impl Rec {
    fn phases(&self, dest: Option<&str>) -> Vec<BackupPhase> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| e.destination_id.as_deref() == dest)
            .map(|e| e.phase.clone())
            .collect()
    }
}

impl BackupObserver for Rec {
    fn event(&self, e: BackupEvent) {
        if e.phase == BackupPhase::Copying {
            self.copied_max.fetch_max(e.bytes_done, Ordering::SeqCst);
            if self.cancel_at.is_some_and(|a| e.bytes_done >= a) {
                self.cancelled.store(true, Ordering::SeqCst);
            }
            if self.pause_at.is_some_and(|a| e.bytes_done >= a) && !self.pause_fired.swap(true, Ordering::SeqCst) {
                self.paused.store(true, Ordering::SeqCst);
            }
        }
        self.events.lock().unwrap().push(e);
    }
    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
    fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }
}

/// Ends a paused run when a test assertion fails inside `thread::scope` (else the scope waits
/// forever for the paused run).
struct Unpause<'a>(&'a Rec);
impl Drop for Unpause<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.cancelled.store(true, Ordering::SeqCst);
        }
        self.0.paused.store(false, Ordering::SeqCst);
    }
}

fn folder(tmp: &Path, name: &str) -> std::path::PathBuf {
    let p = tmp.join(name);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn paths(src: &FakeSource) -> Vec<String> {
    src.list().unwrap().into_iter().map(|m| m.path).collect()
}

#[test]
fn streams_each_clip_once_to_two_folders() {
    let (tmp, m) = manager();
    let src = FakeSource::new(&tmp.path().join("camera"));
    for i in 0..3 {
        src.add(&format!("100GOPRO/GX01{:04}.MP4", 1600 + i), &bytes(i + 1, 5 * MIB + i as usize * 777));
    }
    let (a, b) = (folder(tmp.path(), "a"), folder(tmp.path(), "b"));
    let da = m.add_folder_destination("A".into(), a.to_string_lossy().into()).unwrap();
    let db = m.add_folder_destination("B".into(), b.to_string_lossy().into()).unwrap();

    let rec = Rec::default();
    let r = m.run_backup_to(&src, None, None, &rec).unwrap();
    assert_eq!((r.copied, r.failed, r.skipped), (6, 0, 0), "{:?}", r.errors);
    assert_eq!(src.fetches.load(Ordering::SeqCst), 3, "each clip is read from the camera once");
    for c in paths(&src) {
        let want = std::fs::read(src.root.join(&c)).unwrap();
        assert_eq!(std::fs::read(a.join(&c)).unwrap(), want);
        assert_eq!(std::fs::read(b.join(&c)).unwrap(), want);
    }
    assert!(!m.data_dir().join("staging").exists(), "nothing is staged on the Mac");
    for d in [&da.id, &db.id] {
        let ph = rec.phases(Some(d));
        assert!(ph.contains(&BackupPhase::Copying) && ph.contains(&BackupPhase::Verifying), "{ph:?}");
        assert_eq!(ph.iter().filter(|p| **p == BackupPhase::Done).count(), 3);
    }
    let clip_level = rec.phases(None);
    assert_eq!(clip_level.iter().filter(|p| **p == BackupPhase::Queued).count(), 3);
    assert_eq!(clip_level.iter().filter(|p| **p == BackupPhase::Done).count(), 3);
    let ev = rec.events.lock().unwrap();
    assert!(ev.iter().all(|e| e.clip_count == 3 && e.clip_index < 3));

    drop(ev);
    let rec = Rec::default();
    let r = m.run_backup_to(&src, None, None, &rec).unwrap();
    assert_eq!((r.copied, r.skipped), (0, 3));
    assert_eq!(rec.phases(None).iter().filter(|p| **p == BackupPhase::Skipped).count(), 3);
}

#[test]
fn one_destination_failing_mid_write_does_not_stop_the_other() {
    let (tmp, mut m) = manager();
    let src = FakeSource::new(&tmp.path().join("camera"));
    let clip = "100GOPRO/GX011700.MP4";
    src.add(clip, &bytes(9, 13 * MIB));
    let (a, b) = (folder(tmp.path(), "a"), folder(tmp.path(), "b"));
    let da = m.add_folder_destination("A".into(), a.to_string_lossy().into()).unwrap();
    let db = m.add_folder_destination("B".into(), b.to_string_lossy().into()).unwrap();
    let a_id = da.id.clone();
    let hook: ChunkHook = Arc::new(move |dest: &str, done: u64| {
        if dest == a_id && done >= 4 * MIB as u64 {
            Err("disk full (test)".into())
        } else {
            Ok(())
        }
    });
    m.set_chunk_hook(Some(hook));

    let rec = Rec::default();
    let r = m.run_backup_to(&src, None, None, &rec).unwrap();
    assert_eq!((r.copied, r.failed), (1, 1), "{:?}", r.errors);
    assert!(r.errors.iter().any(|e| e.contains("disk full")), "{:?}", r.errors);
    assert!(files_under(&a).is_empty(), "no final or partial file on A: {:?}", files_under(&a));
    assert_eq!(files_under(&b), vec![clip.to_string()]);
    assert_eq!(m.clip_copies(vec![clip.into()]).unwrap()[0].verified_destination_ids, vec![db.id.clone()]);
    assert!(rec.phases(Some(&da.id)).contains(&BackupPhase::Failed));
}

#[test]
fn every_destination_failing_stops_reading() {
    let (tmp, mut m) = manager();
    let src = FakeSource::new(&tmp.path().join("camera"));
    src.add("100GOPRO/GX011701.MP4", &bytes(4, 40 * MIB));
    let a = folder(tmp.path(), "a");
    m.add_folder_destination("A".into(), a.to_string_lossy().into()).unwrap();
    m.set_chunk_hook(Some(Arc::new(|_: &str, _: u64| Err("broken (test)".to_string()))));
    let r = m.run_backup_to(&src, None, None, &Rec::default()).unwrap();
    assert_eq!((r.copied, r.failed), (0, 1), "{:?}", r.errors);
    assert!(r.errors.iter().any(|e| e.contains("broken")), "{:?}", r.errors);
    assert!(files_under(&a).is_empty());
}

#[test]
fn cancel_mid_stream_leaves_no_final_name_file() {
    let (tmp, m) = manager();
    let src = FakeSource::new(&tmp.path().join("camera"));
    let clip = "100GOPRO/GX011710.MP4";
    src.add(clip, &bytes(5, 24 * MIB));
    let (a, b) = (folder(tmp.path(), "a"), folder(tmp.path(), "b"));
    m.add_folder_destination("A".into(), a.to_string_lossy().into()).unwrap();
    m.add_folder_destination("B".into(), b.to_string_lossy().into()).unwrap();

    let rec = Rec { cancel_at: Some(CHUNK as u64), ..Default::default() };
    let r = m.run_backup_to(&src, None, None, &rec).unwrap();
    assert!(r.cancelled);
    assert_eq!(r.copied, 0);
    assert!(files_under(&a).is_empty() && files_under(&b).is_empty(), "{:?} {:?}", files_under(&a), files_under(&b));
    assert!(!m.has_verified_copy(clip.into()).unwrap());
}

#[test]
fn pause_holds_the_run_and_resume_finishes_it() {
    let (tmp, m) = manager();
    let src = FakeSource::new(&tmp.path().join("camera"));
    let clip = "100GOPRO/GX011720.MP4";
    src.add(clip, &bytes(6, 20 * MIB));
    let a = folder(tmp.path(), "a");
    m.add_folder_destination("A".into(), a.to_string_lossy().into()).unwrap();

    let rec = Arc::new(Rec { pause_at: Some(CHUNK as u64), ..Default::default() });
    std::thread::scope(|s| {
        let rec2 = rec.clone();
        let m = &m;
        let src = &src;
        let run = s.spawn(move || m.run_backup_to(src, None, None, rec2.as_ref()));
        let _unpause = Unpause(&rec);
        while !rec.paused.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(10));
        }
        // Let chunks already in flight drain (slow CI machines need longer), then check that no
        // more bytes are written while the pause holds.
        std::thread::sleep(Duration::from_millis(800));
        let held = rec.copied_max.load(Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(700));
        assert_eq!(rec.copied_max.load(Ordering::SeqCst), held, "no bytes copied while paused");
        assert!(held < 20 * MIB as u64);
        assert!(!run.is_finished());
        rec.paused.store(false, Ordering::SeqCst);
        let r = run.join().unwrap().unwrap();
        assert_eq!((r.copied, r.failed), (1, 0), "{:?}", r.errors);
    });
    assert_eq!(std::fs::read(a.join(clip)).unwrap(), std::fs::read(src.root.join(clip)).unwrap());
}

#[test]
fn memory_stays_bounded_with_a_slow_destination() {
    let (tmp, mut m) = manager();
    let src = FakeSource::new(&tmp.path().join("camera"));
    let clip = "100GOPRO/GX011730.MP4";
    src.add(clip, &bytes(8, 64 * MIB));
    let (a, b) = (folder(tmp.path(), "a"), folder(tmp.path(), "b"));
    m.add_folder_destination("Fast".into(), a.to_string_lossy().into()).unwrap();
    let slow = m.add_folder_destination("Slow".into(), b.to_string_lossy().into()).unwrap();
    let slow_id = slow.id.clone();
    m.set_chunk_hook(Some(Arc::new(move |dest: &str, _| {
        if dest == slow_id {
            std::thread::sleep(Duration::from_millis(40));
        }
        Ok(())
    })));
    let stats = m.chunk_stats();
    let r = m.run_backup_to(&src, None, None, &Rec::default()).unwrap();
    assert_eq!((r.copied, r.failed), (2, 0), "{:?}", r.errors);
    let peak = stats.peak();
    // Reader's new chunk + a full channel + the chunk the slow writer is on.
    assert!(peak <= CHANNEL_CAP + 2, "peak {peak} chunks alive");
    assert!(peak * CHUNK < 64 * MIB / 2, "peak {} MiB for a 64 MiB clip", peak * CHUNK / MIB);
}

#[test]
fn per_run_destination_choice() {
    let (tmp, m) = manager();
    let src = FakeSource::new(&tmp.path().join("camera"));
    src.add("100GOPRO/GX011740.MP4", &bytes(1, 300_000));
    src.add("100GOPRO/GX011741.MP4", &bytes(2, 300_000));
    let (a, b) = (folder(tmp.path(), "a"), folder(tmp.path(), "b"));
    let da = m.add_folder_destination("A".into(), a.to_string_lossy().into()).unwrap();
    let db = m.add_folder_destination("B".into(), b.to_string_lossy().into()).unwrap();
    m.set_destination_enabled(db.id.clone(), false).unwrap();

    let plan = m.backup_plan_to(&src, None, Some(vec![db.id.clone()])).unwrap();
    assert_eq!(plan.destinations.len(), 1);
    assert_eq!(plan.destinations[0].id, db.id);

    // A disabled destination runs when listed explicitly; A is left alone.
    let one = vec![paths(&src)[0].clone()];
    let r = m.run_backup_to(&src, Some(one.clone()), Some(vec![db.id.clone()]), &Rec::default()).unwrap();
    assert_eq!(r.copied, 1, "{:?}", r.errors);
    assert_eq!(r.pending_by_destination.len(), 1);
    assert_eq!(files_under(&b), one);
    assert!(files_under(&a).is_empty());

    // None = enabled destinations only.
    let r = m.run_backup_to(&src, None, None, &Rec::default()).unwrap();
    assert_eq!(r.copied, 2);
    assert_eq!(r.pending_by_destination[0].destination_id, da.id);

    match m.run_backup_to(&src, None, Some(vec!["nope".into()]), &Rec::default()) {
        Err(CamError::Destination { msg }) => assert!(msg.contains("no destination nope"), "{msg}"),
        other => panic!("expected an error, got {other:?}"),
    }
}

#[test]
fn second_run_while_one_is_running_is_refused() {
    let (tmp, m) = manager();
    let src = FakeSource::new(&tmp.path().join("camera"));
    src.add("100GOPRO/GX011750.MP4", &bytes(3, 12 * MIB));
    let a = folder(tmp.path(), "a");
    m.add_folder_destination("A".into(), a.to_string_lossy().into()).unwrap();
    let rec = Arc::new(Rec { pause_at: Some(0), ..Default::default() });
    std::thread::scope(|s| {
        let (m, src, rec2) = (&m, &src, rec.clone());
        let run = s.spawn(move || m.run_backup_to(src, None, None, rec2.as_ref()));
        let _unpause = Unpause(&rec);
        while !rec.paused.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(m.is_running());
        match m.run_backup_to(src, None, None, &Rec::default()) {
            Err(CamError::Destination { msg }) => assert_eq!(msg, "a backup is already running"),
            other => panic!("expected a refusal, got {other:?}"),
        }
        rec.paused.store(false, Ordering::SeqCst);
        assert_eq!(run.join().unwrap().unwrap().copied, 1);
    });
    assert!(!m.is_running());
}

#[test]
fn deletable_and_delete_clips() {
    let (tmp, m) = manager();
    let src = FakeSource::new(&tmp.path().join("camera"));
    for i in 0..3 {
        src.add(&format!("100GOPRO/GX01{:04}.MP4", 1760 + i), &bytes(i + 20, 200_000));
    }
    let (a, b) = (folder(tmp.path(), "a"), folder(tmp.path(), "b"));
    let da = m.add_folder_destination("A".into(), a.to_string_lossy().into()).unwrap();
    let db = m.add_folder_destination("B".into(), b.to_string_lossy().into()).unwrap();
    let all = paths(&src);
    // Clips 0 and 1 on A, only clip 0 on B.
    m.run_backup_to(&src, Some(all[..2].to_vec()), Some(vec![da.id.clone()]), &Rec::default()).unwrap();
    m.run_backup_to(&src, Some(all[..1].to_vec()), Some(vec![db.id.clone()]), &Rec::default()).unwrap();

    let items = src.list().unwrap();
    assert_eq!(m.deletable_clips(&items, None).unwrap(), all[..2].to_vec());
    assert_eq!(m.deletable_clips(&items, Some(&[da.id.clone(), db.id.clone()])).unwrap(), all[..1].to_vec());
    assert!(m.deletable_clips(&items, Some(&[])).unwrap().is_empty());
    assert!(m.deletable_clips(&items, Some(&["gone".into()])).unwrap().is_empty());
    let mut changed = items.clone();
    changed[0].size_bytes += 1; // a different file under the same name
    assert_eq!(m.deletable_clips(&changed, None).unwrap(), all[1..2].to_vec());

    src.refuse_delete.lock().unwrap().push(all[1].clone());
    let r = m.delete_clips(&src, &[all[0].clone(), all[1].clone(), all[2].clone(), "100GOPRO/NOPE.MP4".into()], true).unwrap();
    assert_eq!(r.deleted, vec![all[0].clone()]);
    assert_eq!(r.skipped, vec![all[2].clone(), "100GOPRO/NOPE.MP4".to_string()]);
    assert_eq!(r.errors.len(), 1);
    assert!(r.errors[0].starts_with(&all[1]), "{:?}", r.errors);
    assert!(!src.root.join(&all[0]).exists());
    assert!(src.root.join(&all[2]).exists(), "unverified clip stays on the camera");

    let r = m.delete_clips(&src, &[all[2].clone()], false).unwrap();
    assert_eq!(r.deleted, vec![all[2].clone()]);
}

#[test]
fn delete_rechecks_the_copy_on_disk() {
    let (tmp, m) = manager();
    let src = FakeSource::new(&tmp.path().join("camera"));
    for i in 0..3 {
        src.add(&format!("100GOPRO/GX01{:04}.MP4", 1790 + i), &bytes(i + 40, 150_000));
    }
    let a = folder(tmp.path(), "a");
    m.add_folder_destination("A".into(), a.to_string_lossy().into()).unwrap();
    let all = paths(&src);
    m.run_backup_to(&src, None, None, &Rec::default()).unwrap();
    let items = src.list().unwrap();
    assert_eq!(m.deletable_clips(&items, None).unwrap(), all, "all three checked and on disk");

    // The index still says verified, but one copy is gone and one was cut short.
    std::fs::remove_file(a.join(&all[0])).unwrap();
    std::fs::OpenOptions::new().write(true).open(a.join(&all[1])).unwrap().set_len(10).unwrap();
    assert_eq!(m.deletable_clips(&items, None).unwrap(), all[2..].to_vec());
    let r = m.delete_clips(&src, &all, true).unwrap();
    assert_eq!(r.deleted, all[2..].to_vec());
    assert_eq!(r.skipped, all[..2].to_vec());
    assert!(src.root.join(&all[0]).exists() && src.root.join(&all[1]).exists(), "clips without a copy on disk stay");
}

#[test]
fn delete_requests_wait_for_the_owner() {
    let (tmp, m) = manager();
    let src = FakeSource::new(&tmp.path().join("camera"));
    for i in 0..3 {
        src.add(&format!("100GOPRO/GX01{:04}.MP4", 1770 + i), &bytes(i + 30, 100_000));
    }
    let a = folder(tmp.path(), "a");
    m.add_folder_destination("A".into(), a.to_string_lossy().into()).unwrap();
    let all = paths(&src);
    m.run_backup_selected(&src, all[..2].to_vec(), Arc::new(camhub_core::common::NoProgress)).unwrap();

    assert!(m.request_delete(&src, "agent", &[all[2].clone()]).is_err(), "unverified only: refused");
    let (req, rejected) = m.request_delete(&src, "agent", &all).unwrap();
    assert_eq!(req.paths, all[..2].to_vec());
    assert_eq!(rejected, vec![all[2].clone()]);
    assert_eq!(req.status, "pending");
    assert_eq!(req.total_bytes, 200_000);
    assert!(all.iter().all(|p| src.root.join(p).exists()), "nothing deleted before approval");
    assert_eq!(m.delete_requests(Some("pending")).unwrap(), vec![req.clone()]);

    let r = m.approve_delete_request(&src, req.id).unwrap();
    assert_eq!(r.deleted, all[..2].to_vec());
    assert!(!src.root.join(&all[0]).exists() && src.root.join(&all[2]).exists());
    assert!(m.approve_delete_request(&src, req.id).is_err(), "approved once only");
    assert!(m.delete_requests(Some("pending")).unwrap().is_empty());
    let done = &m.delete_requests(None).unwrap()[0];
    assert_eq!(done.status, "approved");
    assert!(done.note.as_deref().unwrap_or_default().contains("deleted 2"));

    // Deny.
    m.run_backup_selected(&src, vec![all[2].clone()], Arc::new(camhub_core::common::NoProgress)).unwrap();
    let (req2, _) = m.request_delete(&src, "agent", &[all[2].clone()]).unwrap();
    m.deny_delete_request(req2.id).unwrap();
    assert!(m.deny_delete_request(req2.id).is_err());
    assert!(m.approve_delete_request(&src, req2.id).is_err());
    assert!(src.root.join(&all[2]).exists());
}

#[test]
fn destinations_with_space_and_clip_status() {
    let (tmp, m) = manager();
    let src = FakeSource::new(&tmp.path().join("camera"));
    src.add("100GOPRO/GX011780.MP4", &bytes(1, 50_000));
    src.add("100GOPRO/GX011781.MP4", &bytes(2, 50_000));
    let a = folder(tmp.path(), "a");
    let da = m.add_folder_destination("A".into(), a.to_string_lossy().into()).unwrap();
    let gone = m.add_folder_destination("Gone".into(), tmp.path().join("unplugged").to_string_lossy().into()).unwrap();
    m.run_backup_to(&src, Some(vec![paths(&src)[0].clone()]), None, &Rec::default()).unwrap();

    let st = m.list_destinations_with_space().unwrap();
    let sa = st.iter().find(|s| s.destination.id == da.id).unwrap();
    assert_eq!(sa.reachable, Some(true));
    assert!(sa.free_bytes.is_some_and(|f| f > 0));
    assert!(sa.last_backup_unix.is_some());
    let sg = st.iter().find(|s| s.destination.id == gone.id).unwrap();
    assert_eq!((sg.reachable, sg.free_bytes, sg.last_backup_unix), (Some(false), None, None));

    let cs = m.clip_backup_status(&src, None).unwrap();
    assert_eq!(cs.len(), 2);
    assert_eq!(cs[0].verified_destination_ids, vec![da.id.clone()]);
    assert_eq!(cs[0].missing_destination_ids, vec![gone.id.clone()]);
    assert_eq!(cs[1].missing_destination_ids.len(), 2);
    assert_eq!(m.clip_backup_status(&src, Some(&[cs[1].path.clone()])).unwrap().len(), 1);
}
