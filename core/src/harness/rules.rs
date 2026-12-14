//! Rules: what each agent (and each recipe) may do, set by the owner in the app.
//!
//! Every tool has one of three modes: Allow (run and log), Ask (the approvals bar in the app) or
//! Never (refused with a clear message). There is one rule set for everyone and optional rule sets
//! per agent name. Limits: most GB copied or rendered per day, quiet hours (no actions), and which
//! backup destinations backups may use.
//!
//! Some protections cannot be weakened by any rule:
//! - a clip is deleted from the camera only when it has a checked backup copy (the backup module
//!   checks this on every delete, whatever the rule says);
//! - publishing as public always asks, even when publishing is set to Allow;
//! - agents can read the rules (`get_rules`) but there is no tool to change them.
//!
//! Stored in `data_dir()/harness/rules.json`; usage per day in `harness/usage.json`.

use crate::error::{CamError, Result};
use chrono::{NaiveDateTime, Timelike};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "lowercase")]
pub enum RuleMode {
    /// Runs at once and is logged.
    Allow,
    /// Waits for Approve or Deny in the app.
    Ask,
    /// Refused.
    Never,
}

impl RuleMode {
    pub fn word(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Ask => "ask",
            Self::Never => "never",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct ToolRule {
    pub tool: String,
    pub mode: RuleMode,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct RuleLimits {
    /// Most GB copied by backups plus rendered by edits and exports per day; None: no limit.
    #[serde(default)]
    pub max_gb_per_day: Option<f64>,
    /// Quiet hours in minutes after local midnight (0-1439). Both set: no actions from start to
    /// end (may cross midnight). Reading stays allowed.
    #[serde(default)]
    pub quiet_start_minute: Option<u32>,
    #[serde(default)]
    pub quiet_end_minute: Option<u32>,
    /// Backup destinations backups may use; None: every switched-on destination.
    #[serde(default)]
    pub allowed_destination_ids: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct AgentRules {
    /// Agent name as the agent reports it (without "(self-reported)"), or "Recipe: <name>".
    /// Empty for the rules that apply to everyone.
    pub agent: String,
    /// One rule per tool. In a per-agent set, a tool left out follows the rules for everyone.
    pub tools: Vec<ToolRule>,
    pub limits: RuleLimits,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct HarnessRules {
    /// Rules for every agent and recipe without its own set.
    pub default_rules: AgentRules,
    /// Rules for one agent each; they replace the rules for everyone for that agent.
    pub agents: Vec<AgentRules>,
}

/// What a tool does, for the rules screen.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HarnessTool {
    pub tool: String,
    /// Plain words, for example "Record a clip".
    pub label: String,
    /// "read" (looks only), "action" (changes or creates something) or "delete".
    pub kind: String,
    pub default_mode: RuleMode,
    /// A fixed protection shown under the picker, when there is one.
    pub note: Option<String>,
}

/// (tool, label, kind, default mode). Defaults keep the behaviour from before rules existed.
const CATALOG: &[(&str, &str, &str, RuleMode)] = &[
    ("camera_status", "See the camera's battery and storage", "read", RuleMode::Allow),
    ("list_clips", "See the clips on the camera", "read", RuleMode::Allow),
    ("latest_take_feedback", "Read your latest practice feedback", "read", RuleMode::Allow),
    ("snapshot", "Take a picture from the camera", "action", RuleMode::Ask),
    ("record_clip", "Record a clip", "action", RuleMode::Ask),
    ("find_highlights", "Find the best moments in a clip", "read", RuleMode::Allow),
    ("propose_edit", "Suggest an edit", "read", RuleMode::Allow),
    ("render_edit", "Make a video file from an edit", "action", RuleMode::Ask),
    ("export_clip", "Export a trimmed clip", "action", RuleMode::Ask),
    ("start_video_job", "Start a video job", "action", RuleMode::Allow),
    ("get_video_job", "Read a video job", "read", RuleMode::Allow),
    ("claim_task", "Take a task in a video job", "action", RuleMode::Allow),
    ("submit_task", "Hand in work on a video job", "action", RuleMode::Allow),
    ("publish_video", "Upload a video to YouTube", "action", RuleMode::Ask),
    ("list_destinations", "See your backup places", "read", RuleMode::Allow),
    ("backup_status", "See which clips are backed up", "read", RuleMode::Allow),
    ("start_backup", "Back up clips", "action", RuleMode::Allow),
    ("backup_progress", "Follow a backup", "read", RuleMode::Allow),
    ("cancel_backup", "Stop a backup", "action", RuleMode::Allow),
    ("delete_from_camera", "Delete clips from the camera", "delete", RuleMode::Ask),
    ("list_sources", "See your SD cards and folders", "read", RuleMode::Allow),
    ("add_source", "Add an SD card or folder", "action", RuleMode::Ask),
    ("remove_source", "Remove an SD card or folder from Kshan", "action", RuleMode::Ask),
    ("list_library", "See your library", "read", RuleMode::Allow),
    ("list_recipes", "See your recipes", "read", RuleMode::Allow),
    ("set_recipe_enabled", "Turn a recipe on or off", "action", RuleMode::Ask),
    ("get_rules", "Read these rules", "read", RuleMode::Allow),
];

/// Tools whose work counts toward the daily GB limit.
pub const BYTE_TOOLS: [&str; 3] = ["start_backup", "render_edit", "export_clip"];

/// Suffix the MCP server adds to the name a client reports.
pub const SELF_REPORTED: &str = " (self-reported)";

fn catalog_entry(tool: &str) -> Option<&'static (&'static str, &'static str, &'static str, RuleMode)> {
    CATALOG.iter().find(|(t, ..)| *t == tool)
}

/// Plain label of a tool ("Record a clip"); the tool name itself when unknown.
pub fn tool_label(tool: &str) -> String {
    catalog_entry(tool).map(|e| e.1.to_string()).unwrap_or_else(|| tool.to_string())
}

/// "read", "action" or "delete"; unknown tools count as actions.
pub fn tool_kind(tool: &str) -> &'static str {
    catalog_entry(tool).map(|e| e.2).unwrap_or("action")
}

fn note_for(tool: &str) -> Option<String> {
    match tool {
        "delete_from_camera" => Some(
            "Only clips with a checked backup copy can ever be deleted. Allow deletes them without asking; Ask sends you a request."
                .into(),
        ),
        "publish_video" => Some("Uploading as public always asks you, even when this is set to Allow.".into()),
        _ => None,
    }
}

/// Every tool with its label, kind, default and fixed protection.
pub fn tools() -> Vec<HarnessTool> {
    CATALOG
        .iter()
        .map(|(t, l, k, m)| HarnessTool { tool: t.to_string(), label: l.to_string(), kind: k.to_string(), default_mode: *m, note: note_for(t) })
        .collect()
}

/// The rules before the owner changes anything: today's behaviour, no limits.
pub fn default_rules() -> HarnessRules {
    HarnessRules {
        default_rules: AgentRules {
            agent: String::new(),
            tools: CATALOG.iter().map(|(t, _, _, m)| ToolRule { tool: t.to_string(), mode: *m }).collect(),
            limits: RuleLimits::default(),
        },
        agents: Vec::new(),
    }
}

/// The name rules are matched on: without "(self-reported)", trimmed, lower case.
pub fn agent_key(caller: &str) -> String {
    strip_self_reported(caller).to_lowercase()
}

/// The name without " (self-reported)", trimmed.
pub fn strip_self_reported(caller: &str) -> String {
    let t = caller.trim();
    t.strip_suffix(SELF_REPORTED.trim()).unwrap_or(t).trim().to_string()
}

fn check_limits(l: &RuleLimits, who: &str) -> Result<()> {
    let bad = |m: String| Err(CamError::Other { msg: m });
    if let Some(g) = l.max_gb_per_day {
        if !(g.is_finite() && g > 0.0) {
            return bad(format!("{who}: the daily limit must be more than 0 GB"));
        }
    }
    for m in [l.quiet_start_minute, l.quiet_end_minute].into_iter().flatten() {
        if m >= 24 * 60 {
            return bad(format!("{who}: quiet hours must be times of day"));
        }
    }
    if l.quiet_start_minute.is_some() != l.quiet_end_minute.is_some() {
        return bad(format!("{who}: quiet hours need a start and an end"));
    }
    Ok(())
}

/// Checks and tidies rules: unknown tools dropped, missing tools added to the rules for everyone
/// with their default, agent names unique.
pub fn normalize(mut r: HarnessRules) -> Result<HarnessRules> {
    let known = |t: &str| catalog_entry(t).is_some();
    r.default_rules.agent = String::new();
    r.default_rules.tools.retain(|t| known(&t.tool));
    for (t, _, _, m) in CATALOG {
        if !r.default_rules.tools.iter().any(|x| x.tool == *t) {
            r.default_rules.tools.push(ToolRule { tool: t.to_string(), mode: *m });
        }
    }
    check_limits(&r.default_rules.limits, "Rules for everyone")?;
    let mut seen = std::collections::HashSet::new();
    for a in &mut r.agents {
        a.agent = strip_self_reported(&a.agent);
        if a.agent.is_empty() {
            return Err(CamError::Other { msg: "each agent's rules need the agent's name".into() });
        }
        if !seen.insert(agent_key(&a.agent)) {
            return Err(CamError::Other { msg: format!("there are two rule sets for {}", a.agent) });
        }
        a.tools.retain(|t| known(&t.tool));
        check_limits(&a.limits, &a.agent)?;
    }
    Ok(r)
}

/// The rule set that applies to `caller`: its own, else the rules for everyone.
pub fn rules_for<'a>(r: &'a HarnessRules, caller: &str) -> &'a AgentRules {
    let key = agent_key(caller);
    r.agents.iter().find(|a| agent_key(&a.agent) == key).unwrap_or(&r.default_rules)
}

/// The mode of `tool` for `caller`, before the fixed protections.
pub fn mode_for(r: &HarnessRules, caller: &str, tool: &str) -> RuleMode {
    let own = rules_for(r, caller);
    own.tools
        .iter()
        .chain(r.default_rules.tools.iter())
        .find(|t| t.tool == tool)
        .map(|t| t.mode)
        .or_else(|| catalog_entry(tool).map(|e| e.3))
        .unwrap_or(RuleMode::Ask)
}

/// True when `now` falls inside the quiet hours of `l`.
pub fn in_quiet_hours(l: &RuleLimits, now: NaiveDateTime) -> bool {
    let (Some(s), Some(e)) = (l.quiet_start_minute, l.quiet_end_minute) else { return false };
    if s == e {
        return false;
    }
    let m = now.hour() * 60 + now.minute();
    if s < e {
        (s..e).contains(&m)
    } else {
        m >= s || m < e
    }
}

/// "21:00".
pub fn hhmm(minute: u32) -> String {
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

pub const GB: f64 = 1_000_000_000.0;

/// What the rules say about one call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gate {
    /// Run it now (no approval).
    Run,
    /// Ask the owner first.
    Ask,
    /// Refused, with the reason in plain words.
    Refuse(String),
}

/// Decides one call. `used_bytes_today`: bytes this caller already copied or rendered today.
/// `args` are the tool's arguments (privacy and destination ids are read from them).
pub fn evaluate(r: &HarnessRules, caller: &str, tool: &str, args: &Value, used_bytes_today: u64, now: NaiveDateTime) -> Gate {
    let own = rules_for(r, caller);
    let who = caller.trim();
    let mode = mode_for(r, caller, tool);
    if mode == RuleMode::Never {
        return Gate::Refuse(format!(
            "Not allowed: the owner's rules in Kshan say {who} may never do this ({}).",
            tool_label(tool).to_lowercase()
        ));
    }
    let kind = tool_kind(tool);
    if kind != "read" && in_quiet_hours(&own.limits, now) {
        let (s, e) = (own.limits.quiet_start_minute.unwrap_or(0), own.limits.quiet_end_minute.unwrap_or(0));
        return Gate::Refuse(format!("Quiet hours in Kshan ({} to {}): no actions now. Try again after {}.", hhmm(s), hhmm(e), hhmm(e)));
    }
    if BYTE_TOOLS.contains(&tool) {
        if let Some(g) = own.limits.max_gb_per_day {
            let limit = (g * GB) as u64;
            if used_bytes_today >= limit {
                return Gate::Refuse(format!(
                    "Daily limit reached: {:.1} GB of {g} GB copied or rendered today. The owner can raise it in Kshan.",
                    used_bytes_today as f64 / GB
                ));
            }
        }
    }
    if tool == "start_backup" {
        if let (Some(allowed), Some(Value::Array(ids))) = (&own.limits.allowed_destination_ids, args.get("destination_ids")) {
            let bad: Vec<&str> = ids.iter().filter_map(|v| v.as_str()).filter(|id| !allowed.iter().any(|a| a == id)).collect();
            if !bad.is_empty() {
                return Gate::Refuse(format!("Not allowed: the owner's rules do not let {who} back up to {}.", bad.join(", ")));
            }
        }
    }
    // Fixed protection: public uploads always ask.
    if tool == "publish_video" && args.get("privacy").and_then(|p| p.as_str()) == Some("public") {
        return Gate::Ask;
    }
    match mode {
        RuleMode::Allow => Gate::Run,
        _ => Gate::Ask,
    }
}

/// Bytes `extra` more would pass the daily limit: the refusal message.
pub fn over_limit(r: &HarnessRules, caller: &str, used_bytes_today: u64, extra: u64) -> Option<String> {
    let g = rules_for(r, caller).limits.max_gb_per_day?;
    let limit = (g * GB) as u64;
    (used_bytes_today.saturating_add(extra) > limit).then(|| {
        format!(
            "Daily limit: this needs {:.1} GB but only {:.1} GB of {g} GB is left today. The owner can raise it in Kshan.",
            extra as f64 / GB,
            limit.saturating_sub(used_bytes_today) as f64 / GB
        )
    })
}

/// Destinations `caller` may back up to; None: every switched-on destination.
pub fn allowed_destinations(r: &HarnessRules, caller: &str) -> Option<Vec<String>> {
    rules_for(r, caller).limits.allowed_destination_ids.clone()
}

/// The rules that apply to `caller`, as JSON for agents (`get_rules`).
pub fn rules_json(r: &HarnessRules, caller: &str) -> Value {
    let own = rules_for(r, caller);
    let tools: Vec<Value> = CATALOG
        .iter()
        .map(|(t, l, k, _)| json!({ "tool": t, "label": l, "kind": k, "mode": mode_for(r, caller, t).word(), "note": note_for(t) }))
        .collect();
    let l = &own.limits;
    json!({
        "agent": caller,
        "rule_set": if own.agent.is_empty() { "everyone".to_string() } else { own.agent.clone() },
        "tools": tools,
        "limits": {
            "max_gb_per_day": l.max_gb_per_day,
            "quiet_hours": match (l.quiet_start_minute, l.quiet_end_minute) {
                (Some(s), Some(e)) => json!({ "start": hhmm(s), "end": hhmm(e) }),
                _ => Value::Null,
            },
            "allowed_destination_ids": l.allowed_destination_ids,
        },
        "fixed": [
            "Clips are deleted from the camera only when they have a checked backup copy.",
            "Uploading as public always asks the owner.",
            "Agents cannot change these rules; only the owner can, in the Kshan app."
        ],
    })
}

// ---- storage ----

static LOCK: Mutex<()> = Mutex::new(());

pub(crate) fn rules_path(dir: &Path) -> PathBuf {
    dir.join("rules.json")
}

pub(crate) fn write_json(path: &Path, v: &impl Serialize) -> Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(v)?)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Rules stored in `dir`; defaults when there is no file. A broken file also gives the defaults
/// (today's behaviour), never fewer protections.
pub fn load_in(dir: &Path) -> HarnessRules {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    std::fs::read(rules_path(dir))
        .ok()
        .and_then(|b| serde_json::from_slice::<HarnessRules>(&b).ok())
        .and_then(|r| normalize(r).ok())
        .unwrap_or_else(default_rules)
}

pub fn save_in(dir: &Path, r: HarnessRules) -> Result<HarnessRules> {
    let r = normalize(r)?;
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    write_json(&rules_path(dir), &r)?;
    Ok(r)
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Usage {
    /// Local date, "2026-12-14".
    day: String,
    /// agent key -> bytes copied or rendered that day.
    bytes: std::collections::BTreeMap<String, u64>,
}

fn usage_path(dir: &Path) -> PathBuf {
    dir.join("usage.json")
}

fn day_of(now: NaiveDateTime) -> String {
    now.date().format("%Y-%m-%d").to_string()
}

/// Bytes `caller` copied or rendered on `now`'s day.
pub fn usage_in(dir: &Path, caller: &str, now: NaiveDateTime) -> u64 {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let u: Usage = std::fs::read(usage_path(dir)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    if u.day != day_of(now) {
        return 0;
    }
    u.bytes.get(&agent_key(caller)).copied().unwrap_or(0)
}

/// Adds `bytes` to `caller`'s count for `now`'s day (a new day starts from zero).
pub fn add_usage_in(dir: &Path, caller: &str, bytes: u64, now: NaiveDateTime) -> Result<()> {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut u: Usage = std::fs::read(usage_path(dir)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let day = day_of(now);
    if u.day != day {
        u = Usage { day, bytes: Default::default() };
    }
    *u.bytes.entry(agent_key(caller)).or_default() += bytes;
    write_json(&usage_path(dir), &u)
}
