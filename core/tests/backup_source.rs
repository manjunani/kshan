//! Backing up from SD cards and folders (no camera): copies, resume, keys, status and moving
//! backed-up files to the Trash. Temp folders only.

mod support;

use camhub_core::backup::{BackupEvent, BackupObserver, BackupSource, FolderSource, NoObserver};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use support::*;

const MIB: u64 = 1024 * 1024;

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

fn put(root: &Path, rel: &str, data: &[u8]) -> PathBuf {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, data).unwrap();
    p
}

fn dir(tmp: &Path, name: &str) -> PathBuf {
    let p = tmp.join(name);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

#[test]
fn folder_source_backs_up_to_two_folders() {
    let (tmp, m) = manager();
    let card = dir(tmp.path(), "card");
    let clip = bytes(1, (5 * MIB + 17) as usize);
    let photo = bytes(2, 4096);
    let f1 = put(&card, "DCIM/100MEDIA/DJI_0001.MP4", &clip);
    put(&card, "DCIM/100MEDIA/DJI_0001.SRT", b"1\n00:00:00,000 --> 00:00:01,000\n");
    put(&card, "DCIM/100MEDIA/DJI_0002.JPG", &photo);
    put(&card, "DCIM/100MEDIA/notes.txt", b"not a clip");
    put(&card, ".Spotlight-V100/x.MP4", b"hidden");
    let src = FolderSource::with_prefix(&card, "Mini 4");
    let a = dir(tmp.path(), "a");
    let b = dir(tmp.path(), "b");
    m.add_folder_destination("A".into(), s(&a)).unwrap();
    m.add_folder_destination("B".into(), s(&b)).unwrap();

    let items = src.media().unwrap();
    assert_eq!(items.len(), 3, "{items:?}");
    assert!(items.iter().all(|i| i.path.starts_with(&s(&card))), "the app sees absolute paths");

    let plan = m.backup_plan_source(&src, None, None).unwrap();
    assert!(plan.ok && plan.clip_count == 3, "{plan:?}");

    let rec = Rec::default();
    let r = m.run_backup_source(&src, None, None, &rec).unwrap();
    assert_eq!((r.copied, r.failed), (6, 0), "{:?}", r.errors);
    let key = "Mini 4/DCIM/100MEDIA/DJI_0001.MP4";
    for d in [&a, &b] {
        assert_eq!(std::fs::read(d.join(key)).unwrap(), clip);
        assert_eq!(std::fs::read(d.join("Mini 4/DCIM/100MEDIA/DJI_0002.JPG")).unwrap(), photo);
        assert!(d.join("Mini 4/DCIM/100MEDIA/DJI_0001.SRT").is_file());
        assert_eq!(files_under(d).len(), 3, "{:?}", files_under(d));
    }
    assert!(m.has_verified_copy(key.into()).unwrap(), "the index holds the source key");
    let ev = rec.0.lock().unwrap();
    assert!(ev.iter().all(|e| e.clip_path.starts_with(&s(&card))), "events carry absolute paths");
    assert!(ev.iter().any(|e| e.clip_path == s(&f1)));

    // Only some files, by absolute path.
    let r2 = m.run_backup_source(&src, Some(vec![s(&f1)]), None, &NoObserver).unwrap();
    assert_eq!((r2.copied, r2.skipped), (0, 1));
}

#[test]
fn rerun_skips_verified_and_status_reports_copies() {
    let (tmp, m) = manager();
    let card = dir(tmp.path(), "card");
    let f1 = put(&card, "DCIM/100GOPRO/GX011483.MP4", &bytes(3, 300_000));
    let f2 = put(&card, "DCIM/100GOPRO/GX011484.MP4", &bytes(4, 200_000));
    let src = FolderSource::new(&card).unwrap();
    let a = dir(tmp.path(), "a");
    let b = dir(tmp.path(), "b");
    let da = m.add_folder_destination("A".into(), s(&a)).unwrap();
    let db = m.add_folder_destination("B".into(), s(&b)).unwrap();

    // Only A first: the clip is on 1 of 2.
    let r = m.run_backup_source(&src, Some(vec![s(&f1)]), Some(vec![da.id.clone()]), &NoObserver).unwrap();
    assert_eq!(r.copied, 1);
    let st = m.source_backup_status(&src).unwrap();
    assert_eq!(st.len(), 2);
    let one = st.iter().find(|x| x.path == s(&f1)).unwrap();
    assert_eq!(one.verified_destination_ids, vec![da.id.clone()]);
    assert_eq!(one.missing_destination_ids, vec![db.id.clone()]);
    let two = st.iter().find(|x| x.path == s(&f2)).unwrap();
    assert!(two.verified_destination_ids.is_empty() && two.missing_destination_ids.len() == 2);

    let r = m.run_backup_source(&src, None, None, &NoObserver).unwrap();
    assert_eq!((r.copied, r.skipped, r.failed), (3, 0, 0), "{:?}", r.errors);
    let r = m.run_backup_source(&src, None, None, &NoObserver).unwrap();
    assert_eq!((r.copied, r.skipped), (0, 2), "a second run copies nothing");
    let plan = m.backup_plan_source(&src, None, None).unwrap();
    assert_eq!(plan.clip_count, 0);
    assert!(m.source_backup_status(&src).unwrap().iter().all(|x| x.missing_destination_ids.is_empty()));

    // A changed file (new size) needs a new copy.
    std::fs::write(&f2, bytes(5, 210_000)).unwrap();
    let r = m.run_backup_source(&src, None, None, &NoObserver).unwrap();
    assert_eq!((r.copied, r.skipped), (2, 1));
}

#[test]
fn same_file_names_on_two_cards_do_not_collide() {
    let (tmp, m) = manager();
    let c1 = dir(tmp.path(), "one/card");
    let c2 = dir(tmp.path(), "two/card");
    let d1 = bytes(6, 100_000);
    let d2 = bytes(7, 100_000); // same size, other bytes
    put(&c1, "DCIM/100GOPRO/GX011483.MP4", &d1);
    put(&c2, "DCIM/100GOPRO/GX011483.MP4", &d2);
    let s1 = FolderSource::new(&c1).unwrap();
    let s2 = FolderSource::new(&c2).unwrap();
    assert_ne!(s1.prefix(), s2.prefix(), "two folders named \"card\" get different keys");
    assert!(!s1.prefix().contains('/') && s1.prefix().starts_with("card-"));

    let a = dir(tmp.path(), "a");
    m.add_folder_destination("A".into(), s(&a)).unwrap();
    assert_eq!(m.run_backup_source(&s1, None, None, &NoObserver).unwrap().copied, 1);
    let r = m.run_backup_source(&s2, None, None, &NoObserver).unwrap();
    assert_eq!((r.copied, r.skipped), (1, 0), "the second card is not taken as backed up");
    assert_eq!(std::fs::read(a.join(s1.prefix()).join("DCIM/100GOPRO/GX011483.MP4")).unwrap(), d1);
    assert_eq!(std::fs::read(a.join(s2.prefix()).join("DCIM/100GOPRO/GX011483.MP4")).unwrap(), d2);

    // The same card read again (a new FolderSource for the same folder) maps to the same copies.
    let again = FolderSource::new(&c1).unwrap();
    assert_eq!(again.prefix(), s1.prefix());
    assert_eq!(m.run_backup_source(&again, None, None, &NoObserver).unwrap().skipped, 1);
    // Camera keys stay untouched by source copies.
    assert!(!m.has_verified_copy("100GOPRO/GX011483.MP4".into()).unwrap());
}

#[test]
fn interrupted_folder_source_copy_resumes() {
    let (tmp, m) = manager();
    let card = dir(tmp.path(), "card");
    let data = bytes(8, (12 * MIB + 999) as usize);
    put(&card, "DCIM/100MEDIA/DJI_0009.MP4", &data);
    let src = FolderSource::with_prefix(&card, "Card");
    let key = "Card/DCIM/100MEDIA/DJI_0009.MP4";
    let item = src.list().unwrap().into_iter().find(|c| c.path == key).unwrap();
    let a = dir(tmp.path(), "a");
    m.add_folder_destination("A".into(), s(&a)).unwrap();

    // What a killed app leaves: the part with the first 5 MiB and a little more, and its sidecar.
    let part = a.join(format!("{key}.part"));
    std::fs::create_dir_all(part.parent().unwrap()).unwrap();
    std::fs::write(&part, &data[..(5 * MIB + 1234) as usize]).unwrap();
    let side = serde_json::json!({ "clip_path": key, "size_bytes": item.size_bytes, "created_unix": item.created_unix });
    std::fs::write(a.join("Card/DCIM/100MEDIA/.DJI_0009.MP4.part.kshan"), side.to_string()).unwrap();
    // A stale leftover of a file no longer on the card, three folders down.
    let stale = a.join("Card/DCIM/100MEDIA/OLD.MP4.part");
    std::fs::write(&stale, b"old").unwrap();
    let f = std::fs::File::options().write(true).open(&stale).unwrap();
    f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(30 * 24 * 3600)).unwrap();

    let r = m.run_backup_source(&src, None, None, &NoObserver).unwrap();
    assert_eq!((r.copied, r.failed), (1, 0), "{:?}", r.errors);
    assert_eq!(r.resumed_bytes, 5 * MIB);
    assert_eq!(r.freed_bytes, 3, "leftovers in deep card folders are cleaned up");
    assert_eq!(std::fs::read(a.join(key)).unwrap(), data);
    assert_eq!(files_under(&a), vec![key.to_string()]);
}

#[test]
fn delete_source_files_moves_only_backed_up_files_to_the_trash() {
    let (tmp, m) = manager();
    let card = dir(tmp.path(), "card");
    let f1 = put(&card, "DCIM/100GOPRO/GX011483.MP4", &bytes(9, 50_000));
    let f2 = put(&card, "DCIM/100GOPRO/GX011484.MP4", &bytes(10, 60_000));
    let trash = tmp.path().join("trash");
    let mut src = FolderSource::with_prefix(&card, "Card");
    src.set_trash_dir(Some(trash.clone()));
    let a = dir(tmp.path(), "a");
    let b = dir(tmp.path(), "b");
    let da = m.add_folder_destination("A".into(), s(&a)).unwrap();
    m.add_folder_destination("B".into(), s(&b)).unwrap();

    // No copies yet: nothing moves.
    let r = m.delete_source_files(&src, &[s(&f1), s(&f2)], true).unwrap();
    assert!(r.deleted.is_empty() && r.skipped.len() == 2, "{r:?}");
    assert!(f1.exists() && f2.exists());

    // f1 on A only (1 of 2 switched on): still kept.
    m.run_backup_source(&src, Some(vec![s(&f1)]), Some(vec![da.id.clone()]), &NoObserver).unwrap();
    let r = m.delete_source_files(&src, &[s(&f1)], true).unwrap();
    assert_eq!(r.skipped, vec![s(&f1)]);
    assert!(f1.exists());

    // f1 on both: it moves to the trash folder (not deleted for good); f2 stays.
    m.run_backup_source(&src, Some(vec![s(&f1)]), None, &NoObserver).unwrap();
    let r = m.delete_source_files(&src, &[s(&f1), s(&f2)], true).unwrap();
    assert_eq!(r.deleted, vec![s(&f1)]);
    assert_eq!(r.skipped, vec![s(&f2)]);
    assert!(r.errors.is_empty(), "{r:?}");
    assert!(!f1.exists() && f2.exists());
    assert_eq!(std::fs::read(trash.join("GX011483.MP4")).unwrap(), bytes(9, 50_000));

    // Switching B off: A alone is "every switched-on destination".
    let dests = m.list_destinations().unwrap();
    m.set_destination_enabled(dests[1].id.clone(), false).unwrap();
    m.run_backup_source(&src, Some(vec![s(&f2)]), None, &NoObserver).unwrap();
    let r = m.delete_source_files(&src, &[s(&f2)], true).unwrap();
    assert_eq!(r.deleted, vec![s(&f2)]);

    // With every destination switched off nothing counts as safe.
    let f3 = put(&card, "DCIM/100GOPRO/GX011485.MP4", &bytes(11, 1000));
    m.run_backup_source(&src, None, None, &NoObserver).unwrap();
    m.set_destination_enabled(da.id.clone(), false).unwrap();
    let r = m.delete_source_files(&src, &[s(&f3)], true).unwrap();
    assert_eq!(r.skipped, vec![s(&f3)]);
    assert!(f3.exists());
}

#[test]
fn trash_names_do_not_overwrite() {
    let tmp = tempfile::tempdir().unwrap();
    let trash = tmp.path().join("trash");
    let a = put(tmp.path(), "x/GX01.MP4", b"one");
    let b = put(tmp.path(), "y/GX01.MP4", b"two");
    let t1 = camhub_core::backup::move_to_trash(&a, Some(&trash)).unwrap();
    let t2 = camhub_core::backup::move_to_trash(&b, Some(&trash)).unwrap();
    assert_eq!(t1, trash.join("GX01.MP4"));
    assert_eq!(t2, trash.join("GX01 2.MP4"));
    assert_eq!(std::fs::read(t2).unwrap(), b"two");
}
