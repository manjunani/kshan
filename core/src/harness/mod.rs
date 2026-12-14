//! Kshan as its own agent harness: rules for what agents (and recipes) may do, recipes that act
//! on events, and one timeline of everything that happened.
//!
//! - `rules`: Allow / Ask / Never per tool, per agent and for everyone; daily GB limit, quiet
//!   hours, allowed backup destinations; protections no rule can weaken.
//! - `recipes`: "When → Then" automations run inside the app (`Engine`), under the same rules.
//! - `timeline`: the merged activity feed with Undo where it is cheap and safe.
//! - `log`: the harness's own history rows.
//!
//! The MCP server (kshan-mcp) calls `gate` before every tool call. The app calls
//! `harness_start` once at launch and `harness_event` when something happens (camera connected,
//! backup finished). New SD cards or folders and finished video jobs are noticed by the
//! scheduler itself, as are times of day.
//!
//! Files: `data_dir()/harness/` (rules.json, usage.json, recipes.json, state.json); history rows
//! in `agentlink.db`.

pub mod app;
pub mod log;
pub mod recipes;
pub mod rules;
pub mod timeline;

pub use recipes::{Recipe, RecipeStep, RecipeTrigger};
pub use rules::{AgentRules, Gate, HarnessRules, HarnessTool, RuleLimits, RuleMode, ToolRule};
pub use timeline::TimelineEntry;

use crate::common::data_dir;
use crate::crew_app::OWNER;
use crate::error::Result;
use chrono::NaiveDateTime;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

/// `data_dir()/harness`.
pub fn harness_dir() -> PathBuf {
    data_dir().join("harness")
}

fn local_now() -> NaiveDateTime {
    chrono::Local::now().naive_local()
}

// ---- for the MCP server ----

/// What the owner's rules say about one tool call of `caller` (see `rules::evaluate`).
pub fn gate(caller: &str, tool: &str, args: &serde_json::Value) -> Gate {
    let dir = harness_dir();
    let now = local_now();
    rules::evaluate(&rules::load_in(&dir), caller, tool, args, rules::day_usage_in(&dir, caller, now), now)
}

/// Refusal message when `extra` more bytes today would pass `caller`'s daily limit.
pub fn over_daily_limit(caller: &str, extra: u64) -> Option<String> {
    let dir = harness_dir();
    let now = local_now();
    rules::over_limit(&rules::load_in(&dir), caller, rules::day_usage_in(&dir, caller, now), extra)
}

/// Checks `bytes` more against `caller`'s daily limits and counts them in one step (parallel
/// calls cannot both pass). Err: the refusal message.
pub fn reserve_usage(caller: &str, bytes: u64) -> std::result::Result<(), String> {
    rules::reserve_usage_in(&harness_dir(), caller, bytes, local_now())
}

/// Replaces a reservation with the bytes really written.
pub fn settle_usage(caller: &str, reserved: u64, actual: u64) {
    if let Err(e) = rules::settle_usage_in(&harness_dir(), caller, reserved, actual, local_now()) {
        ::log::warn!("harness usage not saved: {e}");
    }
}

/// Counts `bytes` copied or rendered by `caller` today.
pub fn add_usage(caller: &str, bytes: u64) {
    if let Err(e) = rules::add_usage_in(&harness_dir(), caller, bytes, local_now()) {
        ::log::warn!("harness usage not saved: {e}");
    }
}

/// Destinations `caller` may back up to; None: every switched-on one.
pub fn allowed_destinations(caller: &str) -> Option<Vec<String>> {
    rules::allowed_destinations(&rules::load_in(&harness_dir()), caller)
}

/// The rules for `caller` as JSON (read-only for agents).
pub fn rules_json_for(caller: &str) -> serde_json::Value {
    rules::rules_json(&rules::load_in(&harness_dir()), caller)
}

// ---- notifications ----

/// Posts macOS notifications for recipes; the app implements it.
#[uniffi::export(with_foreign)]
pub trait HarnessNotifier: Send + Sync {
    fn notify(&self, title: String, body: String);
}

fn notifier() -> &'static Mutex<Option<Arc<dyn HarnessNotifier>>> {
    static N: OnceLock<Mutex<Option<Arc<dyn HarnessNotifier>>>> = OnceLock::new();
    N.get_or_init(Default::default)
}

pub(crate) fn notify(title: &str, body: &str) {
    let n = notifier().lock().unwrap_or_else(|e| e.into_inner()).clone();
    match n {
        Some(n) => n.notify(title.to_string(), body.to_string()),
        None => ::log::info!("recipe notification (no notifier): {title}: {body}"),
    }
}

// ---- the app's engine ----

fn engine() -> Arc<recipes::Engine> {
    static E: OnceLock<Arc<recipes::Engine>> = OnceLock::new();
    E.get_or_init(|| recipes::Engine::new(harness_dir(), Arc::new(app::AppActions), Arc::new(local_now))).clone()
}

/// Seconds between scheduler checks (times of day, new sources, finished video jobs).
pub const TICK_S: u64 = 30;

/// Call once at app launch: sets how notifications are posted and starts the recipe scheduler
/// (a second call only replaces the notifier).
#[uniffi::export]
pub fn harness_start(notifier_impl: Arc<dyn HarnessNotifier>) {
    *notifier().lock().unwrap_or_else(|e| e.into_inner()) = Some(notifier_impl);
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        let _ = std::thread::Builder::new().name("kshan-recipes".into()).spawn(|| loop {
            engine().tick(false);
            std::thread::sleep(std::time::Duration::from_secs(TICK_S));
        });
    });
}

/// Tells the recipes something happened. `kind`: "camera_connected" (detail: a connection id, so
/// one connection runs its recipes once), "backup_finished" (detail: JSON {"clips": [local files]}
/// or empty), "new_clips_found", "source_added", "video_job_finished". Returns the names of the
/// recipes that start; they run in the background.
#[uniffi::export]
pub fn harness_event(kind: String, detail: String) -> Vec<String> {
    let ev = recipes::HarnessEvent::parse(&kind, &detail);
    if ev.kind == "backup_finished" {
        let result = if ev.clips.is_empty() { "done".to_string() } else { format!("{} clips copied", ev.clips.len()) };
        log::note(OWNER, "event", "Backup finished", &result, None);
    }
    engine().handle(ev, false)
}

/// Recipes with their last run and whether they are running now.
#[uniffi::export]
pub fn list_recipes() -> Vec<Recipe> {
    engine().recipes()
}

/// Turns a recipe on or off (the owner, in the app).
#[uniffi::export]
pub fn set_recipe_enabled(id: String, enabled: bool) -> Result<Recipe> {
    let mut r = recipes::set_enabled_in(&harness_dir(), OWNER, &id, enabled)?;
    r.running = engine().is_running(&id);
    Ok(r)
}

/// "Run now": runs a recipe in the background whether it is on or off. Errors when it is running.
#[uniffi::export]
pub fn run_recipe_now(id: String) -> Result<String> {
    engine().run_now(&id, false)
}

/// The recipe in plain words: "When the camera is plugged in, back up new clips."
#[uniffi::export]
pub fn recipe_words(recipe: Recipe) -> String {
    recipe.words()
}

/// The stored rules (defaults: today's behaviour, no limits).
#[uniffi::export]
pub fn harness_rules() -> HarnessRules {
    rules::load_in(&harness_dir())
}

/// Saves the owner's rules (checked and tidied) and returns what was saved.
#[uniffi::export]
pub fn set_harness_rules(rules_in: HarnessRules) -> Result<HarnessRules> {
    let saved = rules::save_in(&harness_dir(), rules_in)?;
    log::note(OWNER, "you", "Changed the rules for agents", "saved", None);
    Ok(saved)
}

/// Every tool with its plain label, kind, default and fixed protection.
#[uniffi::export]
pub fn harness_tools() -> Vec<HarnessTool> {
    rules::tools()
}

/// Agent names seen so far (self-reported), newest first, for per-agent rules.
#[uniffi::export]
pub fn harness_known_agents() -> Vec<String> {
    log::known_agents().unwrap_or_default()
}

/// One feed of what happened, newest first: entries older than `before` (unix seconds) when
/// given, at most `limit`.
#[uniffi::export]
pub fn harness_timeline(limit: u32, before: Option<i64>) -> Result<Vec<TimelineEntry>> {
    timeline::timeline(limit, before)
}

/// Does an entry's undo (its `undo_token`) and returns what was done.
#[uniffi::export]
pub fn harness_undo(token: String) -> Result<String> {
    timeline::undo(&token)
}
