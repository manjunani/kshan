//! Timeline: one activity feed with what agents did (audit log), recipe runs, the owner's
//! changes, backups the app finished, delete requests and video jobs. Undo where it is cheap and
//! safe: turn a recipe off, cancel a video job, remove an SD card or folder (its files stay).
//! Deleted clips cannot be brought back, and the feed says so.

use super::log::{self, LogRow};
use super::recipes::RECIPE_PREFIX;
use super::rules;
use crate::agentlink::AuditEntry;
use crate::backup::{BackupManager, DeleteRequest};
use crate::crew::{self, Board, VideoJob};
use crate::crew_app::OWNER;
use crate::error::{CamError, Result};

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TimelineEntry {
    /// Unique across sources, for example "audit:12" or "job:vj-...:created".
    pub id: String,
    /// Unix seconds.
    pub time: i64,
    /// "You", an agent's name (self-reported) or "Recipe: <name>".
    pub who: String,
    /// "you", "agent" or "recipe" (for the filters).
    pub who_kind: String,
    pub what: String,
    pub result: String,
    /// What Undo would do, or why there is no undo (for example for deletes).
    pub undo_hint: Option<String>,
    /// Pass to `harness_undo`; None when there is nothing to undo.
    pub undo_token: Option<String>,
}

pub const NO_UNDO_DELETE: &str = "Deleted clips can't be brought back.";

fn who_kind(who: &str) -> &'static str {
    if who.starts_with(RECIPE_PREFIX) {
        "recipe"
    } else if who == OWNER || who.eq_ignore_ascii_case("you") || who == "Kshan" {
        "you"
    } else {
        "agent"
    }
}

fn who_name(who: &str) -> String {
    if who == OWNER {
        "You".into()
    } else {
        who.to_string()
    }
}

/// The decision word of an audit row in plain words.
fn decision_words(decision: &str, note: &str) -> String {
    match decision {
        "auto" => "done".into(),
        "allowed" => "done (your rules allow it)".into(),
        "approved" => "approved by you".into(),
        "denied" => "you said no".into(),
        "expired" => "no answer, so not done".into(),
        "off" => "refused: Agent Link was off".into(),
        "requested" => "sent to you to decide".into(),
        "blocked" => format!("refused by your rules: {note}"),
        "error" => format!("failed: {note}"),
        other => other.to_string(),
    }
}

/// Undo for what an audit row did, from its note ("added source <id>: ...", "started job <id>").
fn audit_undo(e: &AuditEntry, live: &Live) -> (Option<String>, Option<String>) {
    let word_after = |prefix: &str| e.note.strip_prefix(prefix).and_then(|r| r.split([':', ' ']).next()).map(str::to_string);
    match e.tool.as_str() {
        "add_source" => match word_after("added source ") {
            Some(id) if live.sources.contains(&id) => (Some("Remove this SD card or folder from Kshan (files stay)".into()), Some(format!("remove_source:{id}"))),
            _ => (None, None),
        },
        "start_video_job" => match word_after("started job ") {
            Some(id) if live.active_jobs.contains(&id) => (Some("Cancel this video job".into()), Some(format!("cancel_job:{id}"))),
            _ => (None, None),
        },
        "set_recipe_enabled" => match word_after("turned on recipe ") {
            Some(id) if live.enabled_recipes.contains(&id) => (Some("Turn this recipe off".into()), Some(format!("recipe_off:{id}"))),
            _ => (None, None),
        },
        _ => (None, None),
    }
}

/// What can still be undone right now.
#[derive(Debug, Default, Clone)]
pub struct Live {
    pub sources: Vec<String>,
    pub active_jobs: Vec<String>,
    pub enabled_recipes: Vec<String>,
}

fn token_live(token: &str, live: &Live) -> bool {
    match token.split_once(':') {
        Some(("recipe_off", id)) => live.enabled_recipes.iter().any(|r| r == id),
        Some(("cancel_job", id)) => live.active_jobs.iter().any(|r| r == id),
        Some(("remove_source", id)) => live.sources.iter().any(|r| r == id),
        _ => false,
    }
}

fn undo_words(token: &str) -> String {
    match token.split_once(':').map(|t| t.0) {
        Some("recipe_off") => "Turn this recipe off".into(),
        Some("cancel_job") => "Cancel this video job".into(),
        Some("remove_source") => "Remove this SD card or folder from Kshan (files stay)".into(),
        _ => "Undo".into(),
    }
}

pub fn from_audit(e: &AuditEntry, live: &Live) -> Option<TimelineEntry> {
    // Delete requests have their own entry (with the owner's decision).
    if e.tool == "delete_from_camera" && e.decision == "requested" {
        return None;
    }
    let (mut hint, token) = audit_undo(e, live);
    if e.tool == "delete_from_camera" {
        hint = Some(NO_UNDO_DELETE.into());
    }
    let mut what = rules::tool_label(&e.tool);
    if e.decision == "approved" || e.decision == "auto" || e.decision == "allowed" {
        if let Some(rest) = e.note.strip_prefix("rendered ") {
            what = format!("{what}: {}", file_name(rest));
        }
    }
    Some(TimelineEntry {
        id: format!("audit:{}", e.id),
        time: e.at,
        who: who_name(&e.caller),
        who_kind: who_kind(&e.caller).into(),
        what,
        result: decision_words(&e.decision, &e.note),
        undo_hint: hint,
        undo_token: token,
    })
}

pub fn from_log(r: &LogRow, live: &Live) -> TimelineEntry {
    let token = r.undo.clone().filter(|t| token_live(t, live));
    TimelineEntry {
        id: format!("log:{}", r.id),
        time: r.at,
        who: who_name(&r.who),
        who_kind: match r.kind.as_str() {
            "recipe" => "recipe".into(),
            "agent" => "agent".into(),
            _ => "you".into(),
        },
        what: r.what.clone(),
        result: r.result.clone(),
        undo_hint: token.as_deref().map(undo_words),
        undo_token: token,
    }
}

fn file_name(p: &str) -> String {
    std::path::Path::new(p.trim()).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| p.to_string())
}

pub fn from_delete(d: &DeleteRequest) -> TimelineEntry {
    let result = match (d.status.as_str(), &d.note) {
        ("approved", Some(n)) => format!("approved by you: {n}"),
        ("approved", None) => "approved by you".into(),
        ("denied", _) => "you said no; nothing deleted".into(),
        _ => "waiting for you".into(),
    };
    TimelineEntry {
        id: format!("delete:{}", d.id),
        time: d.created_at,
        who: who_name(&d.caller),
        who_kind: who_kind(&d.caller).into(),
        what: format!("Asked to delete {} clips from the camera ({:.1} GB)", d.paths.len(), d.total_bytes as f64 / rules::GB),
        result,
        undo_hint: Some(NO_UNDO_DELETE.into()),
        undo_token: None,
    }
}

/// Entries for a video job: started (when the owner or a recipe started it; agents' starts are in
/// the audit log), rendered, uploaded, cancelled.
pub fn from_job(j: &VideoJob) -> Vec<TimelineEntry> {
    let mut out = Vec::new();
    let status = crew::job_status(j);
    let active = !matches!(status.as_str(), "cancelled" | "published");
    let short = crate::agentlink::cut(&j.prompt, 60);
    if let Some(by) = &j.created_by {
        out.push(TimelineEntry {
            id: format!("job:{}:created", j.id),
            time: j.created_at,
            who: who_name(by),
            who_kind: who_kind(by).into(),
            what: format!("Started a video job: {short}"),
            result: status.clone(),
            undo_hint: active.then(|| "Cancel this video job".into()),
            undo_token: active.then(|| format!("cancel_job:{}", j.id)),
        });
    }
    if let Some(r) = &j.rendered {
        out.push(TimelineEntry {
            id: format!("job:{}:rendered", j.id),
            time: r.at,
            who: "Kshan".into(),
            who_kind: "you".into(),
            what: format!("Made the video for \"{short}\": {}", file_name(&r.path)),
            result: format!("{:.0} seconds", r.total_s),
            undo_hint: None,
            undo_token: None,
        });
    }
    if let Some(p) = &j.publish {
        out.push(TimelineEntry {
            id: format!("job:{}:published", j.id),
            time: p.at,
            who: "Kshan".into(),
            who_kind: "you".into(),
            what: format!("Upload to YouTube ({}): {}", p.privacy, p.title),
            result: match (&p.url, &p.error) {
                (Some(u), _) => format!("{}: {u}", p.status),
                (_, Some(e)) => format!("{}: {e}", p.status),
                _ => p.status.clone(),
            },
            undo_hint: Some("Remove the video on YouTube if you want it gone.".into()),
            undo_token: None,
        });
    }
    if let Some(c) = j.cancelled_at {
        out.push(TimelineEntry {
            id: format!("job:{}:cancelled", j.id),
            time: c,
            who: "You".into(),
            who_kind: "you".into(),
            what: format!("Cancelled the video job: {short}"),
            result: "cancelled".into(),
            undo_hint: None,
            undo_token: None,
        });
    }
    out
}

/// Newest first, only entries older than `before` (when given), at most `limit`. Equal times keep
/// a stable order by id.
pub fn merge(mut all: Vec<TimelineEntry>, limit: u32, before: Option<i64>) -> Vec<TimelineEntry> {
    if let Some(b) = before {
        all.retain(|e| e.time < b);
    }
    all.sort_by(|a, b| b.time.cmp(&a.time).then_with(|| b.id.cmp(&a.id)));
    all.dedup_by(|a, b| a.id == b.id);
    all.truncate(limit.max(1) as usize);
    all
}

/// The feed from the app's stores.
pub fn timeline(limit: u32, before: Option<i64>) -> Result<Vec<TimelineEntry>> {
    let limit = limit.clamp(1, 500);
    let board = Board::app();
    let jobs = board.list_recent_jobs(200).unwrap_or_default();
    let live = Live {
        sources: crate::sources::list_sources().unwrap_or_default().into_iter().map(|s| s.id).collect(),
        active_jobs: jobs
            .iter()
            .filter(|j| !matches!(crew::job_status(j).as_str(), "cancelled" | "published"))
            .map(|j| j.id.clone())
            .collect(),
        enabled_recipes: super::recipes::load_in(&super::harness_dir()).into_iter().filter(|r| r.enabled).map(|r| r.id).collect(),
    };
    let mut all: Vec<TimelineEntry> = Vec::new();
    all.extend(log::audit_rows(limit, before)?.iter().filter_map(|e| from_audit(e, &live)));
    all.extend(log::rows(limit, before)?.iter().map(|r| from_log(r, &live)));
    all.extend(BackupManager::system().delete_requests(None).unwrap_or_default().iter().map(from_delete));
    for j in &jobs {
        all.extend(from_job(j));
    }
    Ok(merge(all, limit, before))
}

/// Does what an entry's undo token says. Returns what was done, in plain words.
pub fn undo(token: &str) -> Result<String> {
    let bad = || CamError::Other { msg: format!("nothing to undo for {token:?}") };
    let (kind, id) = token.split_once(':').ok_or_else(bad)?;
    let done = match kind {
        "recipe_off" => {
            let r = super::recipes::set_enabled_in(&super::harness_dir(), OWNER, id, false)?;
            return Ok(format!("Turned off \"{}\".", r.name));
        }
        "cancel_job" => {
            Board::app().cancel_job(id)?;
            "Cancelled the video job.".to_string()
        }
        "remove_source" => {
            crate::sources::remove_source(id.to_string())?;
            "Removed the SD card or folder from Kshan. Its files are still there.".to_string()
        }
        _ => return Err(bad()),
    };
    log::note(OWNER, "you", &format!("Undo: {}", undo_words(token).to_lowercase()), &done, None);
    Ok(done)
}
