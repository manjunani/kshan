//! Timeline: merge order and paging, entries from every source, and Undo (recipe off, cancel a
//! job, remove a source; never for deletes). Offline.

use camhub_core::agentlink::store::record_audit;
use camhub_core::backup::DeleteRequest;
use camhub_core::crew::Board;
use camhub_core::harness::timeline::{self, TimelineEntry, NO_UNDO_DELETE};
use camhub_core::harness::{harness_dir, harness_timeline, harness_undo, recipes};

fn e(id: &str, time: i64) -> TimelineEntry {
    TimelineEntry {
        id: id.into(),
        time,
        who: "x".into(),
        who_kind: "agent".into(),
        what: "w".into(),
        result: "r".into(),
        undo_hint: None,
        undo_token: None,
    }
}

#[test]
fn merge_orders_pages_and_limits() {
    let all = vec![e("audit:1", 100), e("log:1", 300), e("job:a:created", 200), e("audit:2", 300), e("delete:1", 50)];
    let ids = |v: Vec<TimelineEntry>| v.into_iter().map(|x| x.id).collect::<Vec<_>>();
    assert_eq!(ids(timeline::merge(all.clone(), 10, None)), ["log:1", "audit:2", "job:a:created", "audit:1", "delete:1"]);
    assert_eq!(ids(timeline::merge(all.clone(), 2, None)), ["log:1", "audit:2"]);
    // The next page: older than the last time seen.
    assert_eq!(ids(timeline::merge(all.clone(), 2, Some(300))), ["job:a:created", "audit:1"]);
    assert!(timeline::merge(all, 10, Some(50)).is_empty());
}

#[test]
fn deletes_say_they_cannot_be_undone() {
    let d = DeleteRequest {
        id: 4,
        created_at: 10,
        caller: "bot (self-reported)".into(),
        paths: vec!["100GOPRO/A.MP4".into(), "100GOPRO/B.MP4".into()],
        total_bytes: 3_000_000_000,
        status: "approved".into(),
        note: Some("deleted 2, skipped 0, errors 0".into()),
    };
    let t = timeline::from_delete(&d);
    assert_eq!(t.undo_token, None);
    assert_eq!(t.undo_hint.as_deref(), Some(NO_UNDO_DELETE));
    assert!(t.what.contains("2 clips") && t.what.contains("3.0 GB"), "{}", t.what);
    assert_eq!(t.who_kind, "agent");
}

#[test]
fn feed_from_the_stores_with_undo() {
    let data = tempfile::tempdir().unwrap();
    std::env::set_var("CAMHUB_DATA_DIR", data.path());
    std::env::set_var("CAMHUB_LOG_DIR", data.path());

    // An agent's calls (one adds a folder), a job the owner started, a recipe turned on.
    let folder = data.path().join("sd");
    std::fs::create_dir_all(&folder).unwrap();
    let src = camhub_core::sources::add_source(folder.to_string_lossy().into(), "SD card".into()).unwrap();
    record_audit("bot (self-reported)", "list_clips", "auto", 10, "ok").unwrap();
    record_audit("bot (self-reported)", "add_source", "approved", 10, &format!("added source {}: {}", src.id, src.path)).unwrap();
    record_audit("bot (self-reported)", "record_clip", "blocked", 0, "Quiet hours in Kshan").unwrap();
    let job = Board::app().start_job_by("A short recap", &[], None, Some("you")).unwrap();
    recipes::set_enabled_in(&harness_dir(), "you", "ready-backup-on-connect", true).unwrap();

    let feed = harness_timeline(50, None).unwrap();
    assert!(feed.windows(2).all(|w| w[0].time >= w[1].time), "newest first");
    let find = |f: &[TimelineEntry], what: &str| f.iter().find(|x| x.what.contains(what)).cloned();
    let added = find(&feed, "Add an SD card or folder").unwrap();
    assert_eq!(added.who, "bot (self-reported)");
    assert_eq!(added.who_kind, "agent");
    assert_eq!(added.result, "approved by you");
    assert_eq!(added.undo_token, Some(format!("remove_source:{}", src.id)));
    let blocked = find(&feed, "Record a clip").unwrap();
    assert!(blocked.result.starts_with("refused by your rules"), "{}", blocked.result);
    let started = find(&feed, "Started a video job").unwrap();
    assert_eq!((started.who.as_str(), started.who_kind.as_str()), ("You", "you"));
    assert_eq!(started.undo_token, Some(format!("cancel_job:{}", job.id)));
    let turned = find(&feed, "Turned on recipe").unwrap();
    assert_eq!(turned.undo_token.as_deref(), Some("recipe_off:ready-backup-on-connect"));

    // Undo each; the files of the source stay.
    assert!(harness_undo(added.undo_token.unwrap()).unwrap().contains("files are still there"));
    assert!(folder.is_dir());
    assert!(camhub_core::sources::list_sources().unwrap().is_empty());
    harness_undo(started.undo_token.unwrap()).unwrap();
    assert!(Board::app().get_job(&job.id).unwrap().is_cancelled());
    assert!(harness_undo(turned.undo_token.unwrap()).unwrap().contains("Turned off"));
    assert!(!recipes::load_in(&harness_dir())[0].enabled);
    assert!(harness_undo("delete:1".into()).is_err());

    // Undone things no longer offer Undo; the cancel shows up.
    let feed = harness_timeline(50, None).unwrap();
    assert!(find(&feed, "Add an SD card or folder").unwrap().undo_token.is_none());
    assert!(find(&feed, "Started a video job").unwrap().undo_token.is_none());
    assert!(find(&feed, "Turned on recipe").unwrap().undo_token.is_none());
    assert!(find(&feed, "Cancelled the video job").is_some());
    assert!(feed.iter().any(|x| x.what.starts_with("Undo:")));
    // Paging.
    let first = harness_timeline(2, None).unwrap();
    assert_eq!(first.len(), 2);
    let older = harness_timeline(50, Some(first[1].time)).unwrap();
    assert!(older.iter().all(|x| x.time < first[1].time));
}
