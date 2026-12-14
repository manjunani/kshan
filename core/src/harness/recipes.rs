//! Recipes: "When this happens, then do that", set up by the owner and run inside the app.
//!
//! A recipe has one trigger (camera connected, backup finished, new clips found on the camera,
//! SD card or folder added, video job finished, a time of day) and a list of steps (back up, find
//! highlights, start a video job, notify me, remind me about clips not backed up, suggest freeing
//! camera space). Steps go through the same rules as agents, with the caller "Recipe: <name>":
//! Never stops the recipe, Ask waits for the approvals bar, quiet hours and the daily limit apply.
//! A recipe never deletes anything; "free up camera space" is only a suggestion.
//!
//! The same recipe never runs twice at once. A backup a recipe finishes is itself a "backup
//! finished" event, so recipes can chain (at most three deep).
//!
//! Stored in `harness/recipes.json`; trigger bookkeeping (sources and finished jobs already seen,
//! time recipes already run today) in `harness/state.json`.

use super::rules::{self, Gate};
use crate::error::{CamError, Result};
use chrono::{NaiveDateTime, Timelike};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Callers of recipe steps are named "Recipe: <name>".
pub const RECIPE_PREFIX: &str = "Recipe: ";
/// Chained events stop here.
pub const MAX_CHAIN: u32 = 3;
/// How long after its time a time-of-day recipe may still start (the Mac was asleep).
pub const TIME_WINDOW_MIN: u32 = 60;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RecipeTrigger {
    CameraConnected,
    BackupFinished,
    NewClipsFound,
    SourceAdded,
    VideoJobFinished,
    /// Minutes after local midnight.
    TimeOfDay { minute: u32 },
}

impl RecipeTrigger {
    /// The event kind that fires it (see `harness_event`).
    pub fn event_kind(&self) -> &'static str {
        match self {
            Self::CameraConnected => "camera_connected",
            Self::BackupFinished => "backup_finished",
            Self::NewClipsFound => "new_clips_found",
            Self::SourceAdded => "source_added",
            Self::VideoJobFinished => "video_job_finished",
            Self::TimeOfDay { .. } => "time_of_day",
        }
    }

    pub fn words(&self) -> String {
        match self {
            Self::CameraConnected => "When the camera is plugged in".into(),
            Self::BackupFinished => "After a backup finishes".into(),
            Self::NewClipsFound => "When new clips are on the camera".into(),
            Self::SourceAdded => "When you add an SD card or folder".into(),
            Self::VideoJobFinished => "When a video job is finished".into(),
            Self::TimeOfDay { minute } => format!("Every day at {}", rules::hhmm(*minute)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RecipeStep {
    /// Back up new clips to the switched-on destinations (the rules may narrow them).
    BackUp,
    /// Find the best moments in the clips of the event (else the newest backed-up clips).
    FindHighlights,
    /// Start a video job with these clips. Kshan's built-in crew drafts it when a Claude key is
    /// set; otherwise the job waits for a connected agent.
    StartVideoJob { prompt: String, aspect: String },
    /// A macOS notification.
    NotifyMe { message: String },
    /// A notification when clips on the camera have no backup yet.
    RemindNotBackedUp,
    /// A notification naming clips that are safely backed up and could be removed. Never deletes.
    SuggestFreeSpace,
}

impl RecipeStep {
    /// The tool whose rule applies to this step (None: always allowed).
    pub fn tool(&self) -> Option<&'static str> {
        match self {
            Self::BackUp => Some("start_backup"),
            Self::FindHighlights => Some("find_highlights"),
            Self::StartVideoJob { .. } => Some("start_video_job"),
            Self::NotifyMe { .. } => None,
            Self::RemindNotBackedUp | Self::SuggestFreeSpace => Some("backup_status"),
        }
    }

    pub fn words(&self) -> String {
        match self {
            Self::BackUp => "back up new clips".into(),
            Self::FindHighlights => "find the best moments".into(),
            Self::StartVideoJob { prompt, aspect } => format!("draft a video ({aspect}): {}", crate::agentlink::cut(prompt, 80)),
            Self::NotifyMe { message } => format!("tell me: {}", crate::agentlink::cut(message, 80)),
            Self::RemindNotBackedUp => "remind me about clips not backed up".into(),
            Self::SuggestFreeSpace => "suggest clips I could remove from the camera (never deletes)".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct Recipe {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub when: RecipeTrigger,
    pub then: Vec<RecipeStep>,
    /// Unix seconds of the last run.
    #[serde(default)]
    pub last_run: Option<i64>,
    /// What the last run did, in plain words.
    #[serde(default)]
    pub last_result: Option<String>,
    /// True while it runs (filled in by the app's engine; not stored).
    #[serde(skip)]
    pub running: bool,
}

impl Recipe {
    /// "When the camera is plugged in, back up new clips."
    pub fn words(&self) -> String {
        let steps: Vec<String> = self.then.iter().map(|s| s.words()).collect();
        format!("{}, {}.", self.when.words(), steps.join(", then "))
    }

    pub fn caller(&self) -> String {
        format!("{RECIPE_PREFIX}{}", self.name)
    }
}

/// The three ready recipes, all off.
pub fn ready_recipes() -> Vec<Recipe> {
    let r = |id: &str, name: &str, when: RecipeTrigger, then: Vec<RecipeStep>| Recipe {
        id: id.into(),
        name: name.into(),
        enabled: false,
        when,
        then,
        last_run: None,
        last_result: None,
        running: false,
    };
    vec![
        r("ready-backup-on-connect", "Back up when the camera is plugged in", RecipeTrigger::CameraConnected, vec![RecipeStep::BackUp]),
        r(
            "ready-highlights-reel",
            "Draft a reel after a backup",
            RecipeTrigger::BackupFinished,
            vec![
                RecipeStep::FindHighlights,
                RecipeStep::StartVideoJob {
                    prompt: "A 30-second vertical reel of the best moments from these clips, upbeat, no private details.".into(),
                    aspect: "9:16".into(),
                },
            ],
        ),
        r(
            "ready-evening-reminder",
            "Evening backup reminder",
            RecipeTrigger::TimeOfDay { minute: 21 * 60 },
            vec![RecipeStep::RemindNotBackedUp],
        ),
    ]
}

// ---- storage ----

static STORE_LOCK: Mutex<()> = Mutex::new(());

fn recipes_path(dir: &Path) -> PathBuf {
    dir.join("recipes.json")
}

fn load_unlocked(dir: &Path) -> Vec<Recipe> {
    std::fs::read(recipes_path(dir))
        .ok()
        .and_then(|b| serde_json::from_slice::<Vec<Recipe>>(&b).ok())
        .unwrap_or_else(ready_recipes)
}

/// Stored recipes; the ready recipes (off) when nothing is stored yet.
pub fn load_in(dir: &Path) -> Vec<Recipe> {
    let _g = STORE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    load_unlocked(dir)
}

fn update_in(dir: &Path, id: &str, f: impl FnOnce(&mut Recipe)) -> Result<Recipe> {
    let _g = STORE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = load_unlocked(dir);
    let r = all.iter_mut().find(|r| r.id == id).ok_or_else(|| CamError::Other { msg: format!("no recipe with id {id}") })?;
    f(r);
    let out = r.clone();
    rules::write_json(&recipes_path(dir), &all)?;
    Ok(out)
}

/// Turns a recipe on or off; `who` is written to the timeline ("you", or an agent's name).
pub fn set_enabled_in(dir: &Path, who: &str, id: &str, enabled: bool) -> Result<Recipe> {
    let r = update_in(dir, id, |r| r.enabled = enabled)?;
    // Agents' changes are in the audit log already.
    if who == crate::crew_app::OWNER {
        let undo = if enabled { Some(format!("recipe_off:{id}")) } else { None };
        super::log::note(who, "you", &format!("Turned {} recipe \"{}\"", if enabled { "on" } else { "off" }, r.name), "done", undo.as_deref());
    }
    Ok(r)
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct State {
    /// False until the first look at sources and jobs (nothing fires for what was already there).
    #[serde(default)]
    baseline: bool,
    #[serde(default)]
    sources: Vec<String>,
    #[serde(default)]
    finished_jobs: Vec<String>,
    /// recipe id -> local date it last ran by time.
    #[serde(default)]
    time_ran: BTreeMap<String, String>,
}

fn state_path(dir: &Path) -> PathBuf {
    dir.join("state.json")
}

fn load_state(dir: &Path) -> State {
    std::fs::read(state_path(dir)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

// ---- engine ----

/// What happened, as the app (or the engine itself) reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HarnessEvent {
    /// "camera_connected", "backup_finished", "new_clips_found", "source_added",
    /// "video_job_finished" or "time_of_day".
    pub kind: String,
    /// Local clip files the event is about (a backup's new copies, a new folder's clips).
    pub clips: Vec<String>,
    /// Free text from the app, for example a connection id.
    pub detail: String,
    /// 0 for events from the app; one more for each event a recipe caused.
    pub depth: u32,
}

impl HarnessEvent {
    /// `detail` may be JSON with "clips" (a list of local files); anything else is kept as text.
    pub fn parse(kind: &str, detail: &str) -> Self {
        let clips = serde_json::from_str::<Value>(detail)
            .ok()
            .and_then(|v| v.get("clips").and_then(|c| c.as_array()).cloned())
            .map(|a| a.iter().filter_map(|c| c.as_str().map(String::from)).collect())
            .unwrap_or_default();
        Self { kind: kind.trim().to_string(), clips, detail: detail.to_string(), depth: 0 }
    }
}

/// What a recipe's backup step did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BackupDone {
    pub message: String,
    pub bytes: u64,
    /// Local files of clips copied in this run (for the next recipe).
    pub clips: Vec<String>,
}

/// The work behind each step; the app's real one is in `super::app`, tests use a fake.
pub trait RecipeActions: Send + Sync {
    /// Backs up new clips. `max_bytes`: refuse when the backup needs more.
    fn back_up(&self, destination_ids: Option<Vec<String>>, max_bytes: Option<u64>) -> Result<BackupDone>;
    fn find_highlights(&self, clips: &[String]) -> Result<String>;
    fn start_video_job(&self, caller: &str, prompt: &str, aspect: &str, clips: &[String]) -> Result<String>;
    fn notify(&self, title: &str, body: &str);
    /// (clips, bytes) on the camera without a checked copy; None when no camera is connected.
    fn not_backed_up(&self) -> Result<Option<(u32, u64)>>;
    /// (clips, bytes) on the camera with a checked copy; None when no camera is connected.
    fn deletable(&self) -> Result<Option<(u32, u64)>>;
    /// Clips on the connected camera without a checked copy.
    fn new_clips_on_camera(&self) -> Result<u32>;
    /// Newest backed-up clips playable from this Mac.
    fn recent_local_clips(&self, n: usize) -> Vec<String>;
    fn source_ids(&self) -> Vec<String>;
    fn source_clips(&self, id: &str) -> Vec<String>;
    /// Video jobs that are rendered or published.
    fn finished_job_ids(&self) -> Vec<String>;
    /// Asks the owner in the approvals bar; true when approved.
    fn ask(&self, caller: &str, tool: &str, summary: &str) -> bool;
}

pub type Clock = Arc<dyn Fn() -> NaiveDateTime + Send + Sync>;

pub struct Engine {
    dir: PathBuf,
    actions: Arc<dyn RecipeActions>,
    clock: Clock,
    running: Mutex<HashSet<String>>,
    connections: Mutex<HashSet<String>>,
    state_lock: Mutex<()>,
}

/// Removes the recipe from the running set when its run ends (also on panic).
struct RunGuard<'a>(&'a Engine, String);

impl Drop for RunGuard<'_> {
    fn drop(&mut self) {
        self.0.running.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.1);
    }
}

fn gb(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / rules::GB)
}

impl Engine {
    /// `dir`: the harness folder (rules, recipes, state).
    pub fn new(dir: impl Into<PathBuf>, actions: Arc<dyn RecipeActions>, clock: Clock) -> Arc<Self> {
        Arc::new(Self {
            dir: dir.into(),
            actions,
            clock,
            running: Mutex::default(),
            connections: Mutex::default(),
            state_lock: Mutex::default(),
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Recipes with their running flag.
    pub fn recipes(&self) -> Vec<Recipe> {
        let running = self.running.lock().unwrap_or_else(|e| e.into_inner()).clone();
        load_in(&self.dir).into_iter().map(|mut r| {
            r.running = running.contains(&r.id);
            r
        }).collect()
    }

    pub fn is_running(&self, id: &str) -> bool {
        self.running.lock().unwrap_or_else(|e| e.into_inner()).contains(id)
    }

    /// Handles one event: the enabled recipes it triggers run (in a background thread unless
    /// `wait`). Returns the names of the recipes that start. A camera connection with the same
    /// non-empty `detail` (connection id) is handled once.
    pub fn handle(self: &Arc<Self>, ev: HarnessEvent, wait: bool) -> Vec<String> {
        if ev.kind == "camera_connected" && !ev.detail.trim().is_empty() {
            if !self.connections.lock().unwrap_or_else(|e| e.into_inner()).insert(ev.detail.trim().to_string()) {
                return Vec::new();
            }
        }
        if ev.depth > MAX_CHAIN {
            log::info!("recipes: chain of events stopped at {} ({})", ev.depth, ev.kind);
            return Vec::new();
        }
        let all = load_in(&self.dir);
        let matching: Vec<Recipe> = all.iter().filter(|r| r.enabled && r.when.event_kind() == ev.kind).cloned().collect();
        let wants_new_clips = ev.kind == "camera_connected"
            && all.iter().any(|r| r.enabled && r.when == RecipeTrigger::NewClipsFound);
        let names: Vec<String> = matching.iter().map(|r| r.name.clone()).collect();
        if matching.is_empty() && !wants_new_clips {
            return names;
        }
        let me = self.clone();
        let work = move || {
            // New clips are counted before any backup recipe copies them.
            let new_clips = if wants_new_clips { me.actions.new_clips_on_camera().unwrap_or(0) } else { 0 };
            for r in matching {
                me.run(r, &ev);
            }
            if new_clips > 0 {
                let e = HarnessEvent { kind: "new_clips_found".into(), clips: Vec::new(), detail: format!("{new_clips} new clips"), depth: ev.depth + 1 };
                me.handle(e, true);
            }
        };
        if wait {
            work();
        } else {
            std::thread::Builder::new().name("kshan-recipe".into()).spawn(work).ok();
        }
        names
    }

    /// Runs one recipe now, on or off (the "Run now" button). Errors when it is already running.
    pub fn run_now(self: &Arc<Self>, id: &str, wait: bool) -> Result<String> {
        let r = load_in(&self.dir).into_iter().find(|r| r.id == id).ok_or_else(|| CamError::Other { msg: format!("no recipe with id {id}") })?;
        if self.is_running(id) {
            return Err(CamError::Other { msg: format!("\"{}\" is already running", r.name) });
        }
        let ev = HarnessEvent { kind: "run_now".into(), clips: Vec::new(), detail: String::new(), depth: 0 };
        if wait {
            return Ok(self.run(r, &ev));
        }
        let me = self.clone();
        let name = r.name.clone();
        std::thread::Builder::new().name("kshan-recipe".into()).spawn(move || {
            me.run(r, &ev);
        })?;
        Ok(format!("\"{name}\" started"))
    }

    /// Checks time-of-day recipes, new sources and finished video jobs. The app's scheduler calls
    /// it every 30 seconds. The first call only records what is already there.
    pub fn tick(self: &Arc<Self>, wait: bool) -> Vec<String> {
        let now = (self.clock)();
        let today = now.date().format("%Y-%m-%d").to_string();
        let minute = now.hour() * 60 + now.minute();
        let mut events = Vec::new();
        let mut due = Vec::new();
        {
            let _g = self.state_lock.lock().unwrap_or_else(|e| e.into_inner());
            let mut st = load_state(&self.dir);
            let sources = self.actions.source_ids();
            let jobs = self.actions.finished_job_ids();
            if st.baseline {
                for s in sources.iter().filter(|s| !st.sources.contains(s)) {
                    events.push(HarnessEvent { kind: "source_added".into(), clips: self.actions.source_clips(s), detail: s.clone(), depth: 0 });
                }
                for j in jobs.iter().filter(|j| !st.finished_jobs.contains(j)) {
                    events.push(HarnessEvent { kind: "video_job_finished".into(), clips: Vec::new(), detail: j.clone(), depth: 0 });
                }
            }
            st.baseline = true;
            st.sources = sources;
            st.finished_jobs = jobs;
            for r in load_in(&self.dir) {
                if let (true, RecipeTrigger::TimeOfDay { minute: at }) = (r.enabled, &r.when) {
                    let in_window = minute >= *at && minute < at + TIME_WINDOW_MIN;
                    if in_window && st.time_ran.get(&r.id) != Some(&today) && !self.is_running(&r.id) {
                        st.time_ran.insert(r.id.clone(), today.clone());
                        due.push(r);
                    }
                }
            }
            if let Err(e) = rules::write_json(&state_path(&self.dir), &st) {
                log::warn!("recipes: state not saved: {e}");
            }
        }
        let mut started: Vec<String> = Vec::new();
        for ev in events {
            started.extend(self.handle(ev, wait));
        }
        if !due.is_empty() {
            started.extend(due.iter().map(|r| r.name.clone()));
            let me = self.clone();
            let work = move || {
                let ev = HarnessEvent { kind: "time_of_day".into(), clips: Vec::new(), detail: String::new(), depth: 0 };
                for r in due {
                    me.run(r, &ev);
                }
            };
            if wait {
                work();
            } else {
                std::thread::Builder::new().name("kshan-recipe".into()).spawn(work).ok();
            }
        }
        started
    }

    /// Runs one recipe's steps and records the result. Never two copies of one recipe at once.
    fn run(self: &Arc<Self>, r: Recipe, ev: &HarnessEvent) -> String {
        if !self.running.lock().unwrap_or_else(|e| e.into_inner()).insert(r.id.clone()) {
            return format!("\"{}\" is already running", r.name);
        }
        let guard = RunGuard(self.as_ref(), r.id.clone());
        let caller = r.caller();
        let (result, ok, chained) = self.steps(&r, &caller, ev);
        let now = chrono::Utc::now().timestamp();
        if let Err(e) = update_in(&self.dir, &r.id, |s| {
            s.last_run = Some(now);
            s.last_result = Some(result.clone());
        }) {
            log::warn!("recipes: last run of {} not saved: {e}", r.id);
        }
        let trigger = if ev.kind == "run_now" { "run by you".to_string() } else { r.when.words().to_lowercase() };
        let undo = r.enabled.then(|| format!("recipe_off:{}", r.id));
        super::log::note(&caller, "recipe", &format!("Ran \"{}\" ({trigger})", r.name), &result, undo.as_deref());
        if !ok {
            log::info!("recipe {} stopped: {result}", r.id);
        }
        drop(guard);
        if let Some(e) = chained {
            self.handle(e, true);
        }
        result
    }

    /// (result text, completed, event caused by this run).
    fn steps(&self, r: &Recipe, caller: &str, ev: &HarnessEvent) -> (String, bool, Option<HarnessEvent>) {
        let mut done: Vec<String> = Vec::new();
        let mut clips = ev.clips.clone();
        let mut chained = None;
        let stop = |done: &[String], why: String| {
            let mut s = done.join(" ");
            if !s.is_empty() {
                s.push(' ');
            }
            s.push_str(&format!("Stopped: {why}"));
            s
        };
        for step in &r.then {
            let rules_now = rules::load_in(&self.dir);
            let now = (self.clock)();
            if let Some(tool) = step.tool() {
                let used = rules::usage_in(&self.dir, caller, now);
                match rules::evaluate(&rules_now, caller, tool, &json!({}), used, now) {
                    Gate::Run => {}
                    Gate::Refuse(why) => return (stop(&done, why), false, chained),
                    Gate::Ask => {
                        let summary = format!("{caller} wants to {}", step.words());
                        if !self.actions.ask(caller, tool, &summary) {
                            return (stop(&done, "you said no (or did not answer)".into()), false, chained);
                        }
                    }
                }
            }
            let out: Result<String> = match step {
                RecipeStep::BackUp => {
                    let used = rules::usage_in(&self.dir, caller, now);
                    let max = rules::rules_for(&rules_now, caller)
                        .limits
                        .max_gb_per_day
                        .map(|g| ((g * rules::GB) as u64).saturating_sub(used));
                    self.actions.back_up(rules::allowed_destinations(&rules_now, caller), max).map(|b| {
                        if b.bytes > 0 {
                            if let Err(e) = rules::add_usage_in(&self.dir, caller, b.bytes, now) {
                                log::warn!("recipes: usage not saved: {e}");
                            }
                        }
                        if !b.clips.is_empty() {
                            clips = b.clips.clone();
                            chained = Some(HarnessEvent {
                                kind: "backup_finished".into(),
                                clips: b.clips.clone(),
                                detail: format!("from {}", r.name),
                                depth: ev.depth + 1,
                            });
                        }
                        b.message
                    })
                }
                RecipeStep::FindHighlights => {
                    if clips.is_empty() {
                        clips = self.actions.recent_local_clips(5);
                    }
                    if clips.is_empty() {
                        Err(CamError::Other { msg: "no clips on this Mac to look at yet".into() })
                    } else {
                        self.actions.find_highlights(&clips)
                    }
                }
                RecipeStep::StartVideoJob { prompt, aspect } => {
                    if clips.is_empty() {
                        clips = self.actions.recent_local_clips(5);
                    }
                    self.actions.start_video_job(caller, prompt, aspect, &clips)
                }
                RecipeStep::NotifyMe { message } => {
                    self.actions.notify(&r.name, message);
                    Ok("Sent you a notification.".into())
                }
                RecipeStep::RemindNotBackedUp => match self.actions.not_backed_up() {
                    Ok(Some((0, _))) => Ok("Every clip on the camera is backed up.".into()),
                    Ok(Some((n, bytes))) => {
                        let msg = format!("{n} clips on the camera ({}) have no backup yet. Open Kshan to back them up.", gb(bytes));
                        self.actions.notify(&r.name, &msg);
                        Ok(format!("Reminded you: {n} clips not backed up."))
                    }
                    Ok(None) => Ok("The camera is not connected, so nothing was checked.".into()),
                    Err(e) => Err(e),
                },
                RecipeStep::SuggestFreeSpace => match self.actions.deletable() {
                    Ok(Some((0, _))) => Ok("No clips on the camera are backed up yet, so nothing to suggest.".into()),
                    Ok(Some((n, bytes))) => {
                        let msg = format!(
                            "{n} clips ({}) on the camera are safely backed up. You can remove them in Kshan's Library to free up space. Nothing was deleted.",
                            gb(bytes)
                        );
                        self.actions.notify(&r.name, &msg);
                        Ok(format!("Suggested freeing {} ({n} clips); nothing deleted.", gb(bytes)))
                    }
                    Ok(None) => Ok("The camera is not connected, so nothing was checked.".into()),
                    Err(e) => Err(e),
                },
            };
            match out {
                Ok(m) => done.push(m),
                Err(e) => return (stop(&done, e.to_string()), false, chained),
            }
        }
        let text = if done.is_empty() { "Nothing to do.".to_string() } else { done.join(" ") };
        (text, true, chained)
    }
}
