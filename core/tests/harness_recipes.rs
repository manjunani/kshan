//! Recipe engine with fake events and fake actions (no camera): triggers, chaining, the rules
//! (Never, Ask, quiet hours), one copy at a time, times of day, new sources and finished jobs.

use camhub_core::error::Result;
use camhub_core::harness::recipes::{self, BackupDone, Engine, HarnessEvent, RecipeActions};
use camhub_core::harness::rules::{self};
use camhub_core::harness::{RecipeStep, RecipeTrigger, RuleMode, ToolRule};
use chrono::{NaiveDate, NaiveDateTime};
use std::path::Path;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// One data folder for the whole file (the timeline rows live in data_dir()).
fn data() -> &'static Path {
    static D: OnceLock<tempfile::TempDir> = OnceLock::new();
    D.get_or_init(|| {
        let d = tempfile::tempdir().unwrap();
        std::env::set_var("CAMHUB_DATA_DIR", d.path());
        std::env::set_var("CAMHUB_LOG_DIR", d.path());
        d
    })
    .path()
}

#[derive(Default)]
struct Fake {
    calls: Mutex<Vec<String>>,
    notes: Mutex<Vec<String>>,
    approve: Mutex<bool>,
    not_backed_up: Mutex<Option<(u32, u64)>>,
    sources: Mutex<Vec<String>>,
    jobs: Mutex<Vec<String>>,
    /// When set, back_up waits for a message before returning.
    gate: Mutex<Option<Receiver<()>>>,
    started: Mutex<Option<Sender<()>>>,
}

impl Fake {
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
    fn push(&self, s: String) {
        self.calls.lock().unwrap().push(s);
    }
}

impl RecipeActions for Fake {
    fn back_up(&self, ids: Option<Vec<String>>, max: Option<u64>) -> Result<BackupDone> {
        self.push(format!("back_up {ids:?} {max:?}"));
        if let Some(tx) = self.started.lock().unwrap().as_ref() {
            let _ = tx.send(());
        }
        let rx = self.gate.lock().unwrap().take();
        if let Some(rx) = rx {
            let _ = rx.recv_timeout(Duration::from_secs(10));
        }
        Ok(BackupDone { message: "Backed up 2 copies.".into(), bytes: 2_000, clips: vec!["/b/one.mp4".into(), "/b/two.mp4".into()] })
    }
    fn find_highlights(&self, clips: &[String]) -> Result<String> {
        self.push(format!("highlights {}", clips.join(",")));
        Ok(format!("Found 3 good moments in {} clips.", clips.len()))
    }
    fn start_video_job(&self, caller: &str, prompt: &str, aspect: &str, clips: &[String]) -> Result<String> {
        self.push(format!("job {caller} | {aspect} | {} | {}", clips.join(","), &prompt[..10]));
        Ok("Started video job vj-1; it waits for a connected agent.".into())
    }
    fn notify(&self, title: &str, body: &str) {
        self.notes.lock().unwrap().push(format!("{title}: {body}"));
    }
    fn not_backed_up(&self) -> Result<Option<(u32, u64)>> {
        Ok(*self.not_backed_up.lock().unwrap())
    }
    fn deletable(&self) -> Result<Option<(u32, u64)>> {
        Ok(Some((4, 8_000_000_000)))
    }
    fn new_clips_on_camera(&self) -> Result<u32> {
        Ok(self.not_backed_up.lock().unwrap().map(|n| n.0).unwrap_or(0))
    }
    fn recent_local_clips(&self, _n: usize) -> Vec<String> {
        vec!["/b/recent.mp4".into()]
    }
    fn source_ids(&self) -> Vec<String> {
        self.sources.lock().unwrap().clone()
    }
    fn source_clips(&self, id: &str) -> Vec<String> {
        vec![format!("/sd/{id}/a.mp4")]
    }
    fn finished_job_ids(&self) -> Vec<String> {
        self.jobs.lock().unwrap().clone()
    }
    fn ask(&self, caller: &str, tool: &str, _summary: &str) -> bool {
        self.push(format!("ask {caller} {tool}"));
        *self.approve.lock().unwrap()
    }
}

struct Setup {
    dir: tempfile::TempDir,
    fake: Arc<Fake>,
    clock: Arc<Mutex<NaiveDateTime>>,
    engine: Arc<Engine>,
}

fn at(day: u32, h: u32, m: u32) -> NaiveDateTime {
    NaiveDate::from_ymd_opt(2026, 12, day).unwrap().and_hms_opt(h, m, 0).unwrap()
}

fn setup() -> Setup {
    data();
    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(Fake::default());
    let clock = Arc::new(Mutex::new(at(14, 12, 0)));
    let c = clock.clone();
    let engine = Engine::new(dir.path(), fake.clone(), Arc::new(move || *c.lock().unwrap()));
    Setup { dir, fake, clock, engine }
}

fn enable(s: &Setup, id: &str) {
    recipes::set_enabled_in(s.dir.path(), "you", id, true).unwrap();
}

fn ev(kind: &str, detail: &str) -> HarnessEvent {
    HarnessEvent::parse(kind, detail)
}

fn recipe(s: &Setup, id: &str) -> recipes::Recipe {
    recipes::load_in(s.dir.path()).into_iter().find(|r| r.id == id).unwrap()
}

#[test]
fn ready_recipes_are_off_and_read_plainly() {
    let s = setup();
    let all = recipes::load_in(s.dir.path());
    assert_eq!(all.len(), 3);
    assert!(all.iter().all(|r| !r.enabled));
    assert_eq!(all[0].words(), "When the camera is plugged in, back up new clips.");
    assert!(all[1].words().starts_with("After a backup finishes, find the best moments, then draft a video (9:16)"));
    assert_eq!(all[2].when, RecipeTrigger::TimeOfDay { minute: 21 * 60 });
    assert!(all[2].words().starts_with("Every day at 21:00"));
    // Off: nothing runs.
    assert!(s.engine.handle(ev("camera_connected", "cam-1"), true).is_empty());
    assert!(s.fake.calls().is_empty());
}

#[test]
fn camera_connected_backs_up_then_chains_into_the_reel() {
    let s = setup();
    enable(&s, "ready-backup-on-connect");
    enable(&s, "ready-highlights-reel");
    let started = s.engine.handle(ev("camera_connected", "cam-1"), true);
    assert_eq!(started, vec!["Back up when the camera is plugged in".to_string()]);
    let calls = s.fake.calls();
    assert_eq!(calls[0], "back_up None None");
    // The backup's new clips flow into the next recipe.
    assert_eq!(calls[1], "highlights /b/one.mp4,/b/two.mp4");
    assert!(calls[2].starts_with("job Recipe: Draft a reel after a backup | 9:16 | /b/one.mp4,/b/two.mp4"), "{}", calls[2]);
    let r = recipe(&s, "ready-backup-on-connect");
    assert!(r.last_run.is_some());
    assert_eq!(r.last_result.as_deref(), Some("Backed up 2 copies."));
    assert!(recipe(&s, "ready-highlights-reel").last_result.unwrap().contains("Found 3 good moments"));
    // Bytes count toward the recipe's daily usage.
    assert_eq!(rules::usage_in(s.dir.path(), "Recipe: Back up when the camera is plugged in", at(14, 12, 0)), 2_000);
    // The same connection is handled once.
    assert!(s.engine.handle(ev("camera_connected", "cam-1"), true).is_empty());
    assert_eq!(s.fake.calls().len(), 3);
    // A backup event from the app carries its clips.
    s.engine.handle(ev("backup_finished", r#"{"clips": ["/x/c.mp4"]}"#), true);
    assert_eq!(s.fake.calls()[3], "highlights /x/c.mp4");
}

#[test]
fn rules_stop_recipe_steps() {
    let s = setup();
    enable(&s, "ready-backup-on-connect");
    let caller = recipe(&s, "ready-backup-on-connect").caller();
    let mut r = rules::default_rules();
    r.agents.push(camhub_core::harness::AgentRules {
        agent: caller.clone(),
        tools: vec![ToolRule { tool: "start_backup".into(), mode: RuleMode::Never }],
        limits: Default::default(),
    });
    rules::save_in(s.dir.path(), r.clone()).unwrap();
    s.engine.handle(ev("camera_connected", "c1"), true);
    assert!(s.fake.calls().is_empty(), "Never: nothing ran");
    let res = recipe(&s, "ready-backup-on-connect").last_result.unwrap();
    assert!(res.starts_with("Stopped:") && res.contains("never"), "{res}");

    // Ask: the owner says no, then yes.
    r.agents[0].tools[0].mode = RuleMode::Ask;
    rules::save_in(s.dir.path(), r.clone()).unwrap();
    s.engine.handle(ev("camera_connected", "c2"), true);
    assert_eq!(s.fake.calls(), vec![format!("ask {caller} start_backup")]);
    assert!(recipe(&s, "ready-backup-on-connect").last_result.unwrap().contains("you said no"));
    *s.fake.approve.lock().unwrap() = true;
    s.engine.handle(ev("camera_connected", "c3"), true);
    assert_eq!(s.fake.calls().last().unwrap(), "back_up None None");

    // Quiet hours for everyone (the recipe's own set has no limits: use the default set).
    let mut q = rules::default_rules();
    q.default_rules.limits.quiet_start_minute = Some(11 * 60);
    q.default_rules.limits.quiet_end_minute = Some(13 * 60);
    q.default_rules.limits.max_gb_per_day = Some(1.0);
    q.default_rules.limits.allowed_destination_ids = Some(vec!["nas".into()]);
    rules::save_in(s.dir.path(), q).unwrap();
    let n = s.fake.calls().len();
    s.engine.handle(ev("camera_connected", "c4"), true);
    assert_eq!(s.fake.calls().len(), n);
    assert!(recipe(&s, "ready-backup-on-connect").last_result.unwrap().contains("Quiet hours"));
    // Outside quiet hours the limits narrow the backup (2,000 bytes were copied earlier today).
    *s.clock.lock().unwrap() = at(14, 14, 0);
    s.engine.handle(ev("camera_connected", "c5"), true);
    assert_eq!(s.fake.calls().last().unwrap(), "back_up Some([\"nas\"]) Some(999998000)");
}

#[test]
fn a_recipe_never_runs_twice_at_once() {
    let s = setup();
    enable(&s, "ready-backup-on-connect");
    let (release, gate) = channel();
    let (started_tx, started_rx) = channel();
    *s.fake.gate.lock().unwrap() = Some(gate);
    *s.fake.started.lock().unwrap() = Some(started_tx);
    assert_eq!(s.engine.run_now("ready-backup-on-connect", false).unwrap(), "\"Back up when the camera is plugged in\" started");
    started_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(s.engine.is_running("ready-backup-on-connect"));
    assert!(s.engine.recipes().iter().any(|r| r.running));
    assert!(s.engine.run_now("ready-backup-on-connect", false).unwrap_err().to_string().contains("already running"));
    // An event while it runs does not start a second copy.
    s.engine.handle(ev("camera_connected", "other"), true);
    release.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while s.engine.is_running("ready-backup-on-connect") {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(s.fake.calls().iter().filter(|c| c.starts_with("back_up")).count(), 1);
}

#[test]
fn time_of_day_new_sources_and_finished_jobs() {
    let s = setup();
    enable(&s, "ready-evening-reminder");
    *s.fake.not_backed_up.lock().unwrap() = Some((3, 6_000_000_000));
    *s.fake.sources.lock().unwrap() = vec!["old".into()];
    *s.fake.jobs.lock().unwrap() = vec!["vj-old".into()];
    // The first tick only records what is there.
    *s.clock.lock().unwrap() = at(14, 20, 59);
    assert!(s.engine.tick(true).is_empty());

    *s.clock.lock().unwrap() = at(14, 21, 5);
    assert_eq!(s.engine.tick(true), vec!["Evening backup reminder".to_string()]);
    let notes = s.fake.notes.lock().unwrap().clone();
    assert_eq!(notes.len(), 1);
    assert!(notes[0].contains("3 clips on the camera (6.0 GB) have no backup yet"), "{notes:?}");
    *s.clock.lock().unwrap() = at(14, 21, 30);
    assert!(s.engine.tick(true).is_empty(), "once a day");
    *s.clock.lock().unwrap() = at(15, 23, 0);
    assert!(s.engine.tick(true).is_empty(), "too long after its time");
    *s.clock.lock().unwrap() = at(16, 21, 0);
    assert_eq!(s.engine.tick(true).len(), 1);
    // Camera not connected: nothing to remind.
    *s.fake.not_backed_up.lock().unwrap() = None;
    *s.clock.lock().unwrap() = at(17, 21, 0);
    s.engine.tick(true);
    assert_eq!(s.fake.notes.lock().unwrap().len(), 2);
    assert!(recipe(&s, "ready-evening-reminder").last_result.unwrap().contains("not connected"));

    // A new SD card and a finished job fire their recipes (saved as custom recipes here).
    let mut all = recipes::load_in(s.dir.path());
    for (id, when, step) in [
        ("on-source", RecipeTrigger::SourceAdded, RecipeStep::FindHighlights),
        ("on-job", RecipeTrigger::VideoJobFinished, RecipeStep::NotifyMe { message: "Your video is ready.".into() }),
        ("space", RecipeTrigger::NewClipsFound, RecipeStep::SuggestFreeSpace),
    ] {
        let mut r = all[0].clone();
        r.id = id.into();
        r.name = id.into();
        r.enabled = true;
        r.when = when;
        r.then = vec![step];
        all.push(r);
    }
    std::fs::write(s.dir.path().join("recipes.json"), serde_json::to_vec(&all).unwrap()).unwrap();
    s.fake.sources.lock().unwrap().push("new-sd".into());
    s.fake.jobs.lock().unwrap().push("vj-new".into());
    let started = s.engine.tick(true);
    assert!(started.contains(&"on-source".to_string()) && started.contains(&"on-job".to_string()), "{started:?}");
    assert!(s.fake.calls().contains(&"highlights /sd/new-sd/a.mp4".to_string()));
    assert!(s.fake.notes.lock().unwrap().iter().any(|n| n == "on-job: Your video is ready."));
    assert!(s.engine.tick(true).is_empty(), "each source and job fires once");

    // New clips on the camera: a suggestion only, never a delete.
    *s.fake.not_backed_up.lock().unwrap() = Some((2, 10));
    s.engine.handle(ev("camera_connected", "cam-9"), true);
    let last = s.fake.notes.lock().unwrap().last().unwrap().clone();
    assert!(last.contains("safely backed up") && last.contains("Nothing was deleted"), "{last}");
}

#[test]
fn chains_stop() {
    let s = setup();
    // A recipe that backs up after every backup would loop; the chain stops it.
    let mut all = recipes::load_in(s.dir.path());
    all[0].when = RecipeTrigger::BackupFinished;
    all[0].enabled = true;
    std::fs::write(s.dir.path().join("recipes.json"), serde_json::to_vec(&all).unwrap()).unwrap();
    s.engine.handle(ev("backup_finished", ""), true);
    let n = s.fake.calls().iter().filter(|c| c.starts_with("back_up")).count();
    assert_eq!(n as u32, recipes::MAX_CHAIN + 1, "{:?}", s.fake.calls());
}
