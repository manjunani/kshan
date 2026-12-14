//! The app side of the video-job board: the owner hands clips to agents from the Library, follows
//! the crew's work, adjusts the editor's plan, renders, and cancels. With the owner's own Claude key,
//! Kshan's built-in crew can also fill the open roles.
//!
//! - `start_video_job` starts a job as the owner ("you"), with the same checks as the MCP tool.
//! - `get_video_job` returns the job in plain words: each role's state and result, the plan as
//!   segments, the writer's text, the review and the rendered file.
//! - `update_job_plan` lets the owner reorder, trim or remove segments. The plan is checked with the
//!   same checker as `propose_edit` and saved only when it passes. A new plan reopens the review.
//! - `render_job` renders the current plan. The owner's click on Render in the app is the approval.
//! - `cancel_video_job` stops the job: agents can no longer claim, submit, render or publish it.
//! - `run_builtin_crew` lets Kshan's own Claude (the owner's API key) do scout, editor, writer and
//!   reviewer, each submitted to the board like any other agent, as "Kshan (built-in)". It never
//!   renders or publishes; the owner does that.

use crate::claude::ClaudeClient;
use crate::common::ProgressSink;
use crate::crew::{now, other, Board, CrewTask, OwnerEdit, VideoJob, VideoJobView, STALE_CLAIM_S};
use crate::edit::probe_path;
use crate::error::{CamError, Result};
use crate::highlights::{find_highlights_path, Highlight};
use crate::studio::{self, EditPlan, EditSegment};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Arc;

/// Name recorded for the owner's own actions in the app.
pub const OWNER: &str = "you";
/// Agent name of Kshan's built-in crew.
pub const BUILTIN_AGENT: &str = "Kshan (built-in)";

/// A clip a job names.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct JobClip {
    pub path: String,
    pub name: String,
    /// False when the file is gone.
    pub exists: bool,
}

/// One role's task, in plain words.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct JobTaskDetail {
    /// "scout", "editor", "writer" or "reviewer".
    pub role: String,
    /// "open", "claimed", "stale" (claim older than 15 minutes) or "done".
    pub state: String,
    pub claimed_by: Option<String>,
    /// What happened, in one or two plain sentences.
    pub summary: String,
    /// Unix seconds of the latest claim or result.
    pub updated_at: Option<i64>,
}

/// One segment of the editor's plan.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PlanSegment {
    /// Position in the video, from 1.
    pub order: u32,
    pub path: String,
    /// File name of the clip.
    pub name: String,
    pub start_s: f64,
    pub end_s: f64,
    pub duration_s: f64,
}

/// A segment as the owner edited it.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PlanSegmentInput {
    pub path: String,
    pub start_s: f64,
    pub end_s: f64,
}

/// A video job with everything the job page shows.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct VideoJobDetail {
    pub job: VideoJobView,
    pub clips: Vec<JobClip>,
    pub tasks: Vec<JobTaskDetail>,
    /// The editor's output name, when there is a plan.
    pub plan_name: Option<String>,
    /// The editor's plan in order; empty when there is none yet.
    pub segments: Vec<PlanSegment>,
    /// Sum of the segment lengths in seconds.
    pub total_s: f64,
    /// Length asked for in the prompt (for example "30-second"), when it names one.
    pub target_s: Option<f64>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub tags: Vec<String>,
    pub rendered_path: Option<String>,
    /// True when the rendered file is from the current plan.
    pub rendered_is_current: bool,
    /// The reviewer's verdict, when the reviewer is done.
    pub review_passed: Option<bool>,
    pub review_notes: Option<String>,
    /// The owner's changes, oldest first, in plain words.
    pub owner_edits: Vec<String>,
    pub cancelled: bool,
}

/// Result of checking (and saving) an owner-edited plan.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PlanCheck {
    pub ok: bool,
    /// Every problem found; empty when ok.
    pub problems: Vec<String>,
    pub total_s: f64,
    /// True when the plan was saved on the job (only when ok).
    pub saved: bool,
}

fn file_name(path: &str) -> String {
    Path::new(path).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string())
}

fn secs(s: f64) -> String {
    let r = (s * 10.0).round() / 10.0;
    if r.fract() == 0.0 {
        format!("{r:.0} s")
    } else {
        format!("{r:.1} s")
    }
}

/// The video length a prompt asks for, in seconds: "30-second", "45 s", "1-minute", "2 min",
/// "90 sec". None when it names none.
pub fn target_seconds(prompt: &str) -> Option<f64> {
    let lower = prompt.to_lowercase();
    let chars: Vec<char> = lower.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].is_ascii_digit() || (i > 0 && (chars[i - 1].is_ascii_digit() || chars[i - 1] == ':' || chars[i - 1] == '.')) {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
            i += 1;
        }
        let number: f64 = match chars[start..i].iter().collect::<String>().parse() {
            Ok(n) => n,
            Err(_) => continue,
        };
        let mut j = i;
        while j < chars.len() && (chars[j] == ' ' || chars[j] == '-') {
            j += 1;
        }
        let word: String = chars[j..].iter().take_while(|c| c.is_ascii_alphabetic()).collect();
        let unit = match word.as_str() {
            "s" | "sec" | "secs" | "second" | "seconds" => 1.0,
            "m" | "min" | "mins" | "minute" | "minutes" => 60.0,
            _ => continue,
        };
        let s = number * unit;
        if s > 0.0 && s <= studio::MAX_TOTAL_S {
            return Some(s);
        }
    }
    None
}

fn task_summary(t: &CrewTask, state: &str) -> String {
    let who = t.agent.clone().unwrap_or_else(|| "an agent".into());
    match state {
        "open" => return "Waiting for an agent to pick this up.".into(),
        "claimed" => return format!("{who} is working on it."),
        "stale" => return format!("{who} has not answered for over {} minutes; another agent can take over.", STALE_CLAIM_S / 60),
        _ => {}
    }
    let r = t.result.as_ref().cloned().unwrap_or(Value::Null);
    let notes = r.get("notes").and_then(|n| n.as_str()).map(str::trim).filter(|n| !n.is_empty());
    let with_notes = |s: String| match notes {
        Some(n) => format!("{s} {n}"),
        None => s,
    };
    match t.role.as_str() {
        "scout" => {
            let list = r.get("highlights").and_then(|h| h.as_array()).or_else(|| r.as_array());
            match list {
                Some(l) => {
                    let n = l.len();
                    let clips: std::collections::HashSet<&str> =
                        l.iter().filter_map(|h| h.get("path").and_then(|p| p.as_str())).collect();
                    let s = match (n, clips.len()) {
                        (0, _) => "Found no strong moments.".to_string(),
                        (n, 0 | 1) => format!("Found {n} good moment{}.", if n == 1 { "" } else { "s" }),
                        (n, c) => format!("Found {n} good moments in {c} clips."),
                    };
                    with_notes(s)
                }
                None => with_notes("Done.".into()),
            }
        }
        "editor" => match r.get("plan").map(studio::parse_plan) {
            Some(Ok(p)) => {
                let total: f64 = p.segments.iter().map(|s| s.out_s - s.in_s).sum();
                let n = p.segments.len();
                let edited = if r.get("edited_by").and_then(|e| e.as_str()) == Some(OWNER) { " You changed it." } else { "" };
                with_notes(format!("Made a plan: {n} part{}, {} in total.{edited}", if n == 1 { "" } else { "s" }, secs(total)))
            }
            _ => with_notes("Done.".into()),
        },
        "writer" => match r.get("title").and_then(|t| t.as_str()) {
            Some(title) => format!("Wrote the title \u{201C}{}\u{201D} and a description.", title.trim()),
            None => "Done.".into(),
        },
        "reviewer" => {
            let passed = r.get("passed").and_then(|p| p.as_bool()) == Some(true);
            let s = if passed { "Passed the video." } else { "Asked for changes." };
            with_notes(s.into())
        }
        _ => "Done.".into(),
    }
}

/// The job as the job page shows it, at unix time `at`.
pub fn job_detail(j: &VideoJob, at: i64) -> VideoJobDetail {
    let tasks = j
        .tasks
        .iter()
        .map(|t| {
            let stale = t.status == "claimed" && t.claimed_at.is_some_and(|c| at - c >= STALE_CLAIM_S);
            let state = if stale { "stale".to_string() } else { t.status.clone() };
            JobTaskDetail {
                role: t.role.clone(),
                summary: task_summary(t, &state),
                claimed_by: t.agent.clone(),
                updated_at: match (t.submitted_at, t.claimed_at) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    (a, b) => a.or(b),
                },
                state,
            }
        })
        .collect();
    let plan = j.editor_plan();
    let segments: Vec<PlanSegment> = plan
        .as_ref()
        .map(|p| {
            p.segments
                .iter()
                .enumerate()
                .map(|(i, s)| PlanSegment {
                    order: i as u32 + 1,
                    path: s.path.clone(),
                    name: file_name(&s.path),
                    start_s: s.in_s,
                    end_s: s.out_s,
                    duration_s: s.out_s - s.in_s,
                })
                .collect()
        })
        .unwrap_or_default();
    let writer = j.task("writer").filter(|t| t.status == "done").and_then(|t| t.result.as_ref());
    let text = |k: &str| writer.and_then(|w| w.get(k)).and_then(|v| v.as_str()).map(|s| s.trim().to_string());
    let reviewer = j.task("reviewer").filter(|t| t.status == "done").and_then(|t| t.result.as_ref());
    VideoJobDetail {
        job: VideoJobView::from_job(j, at),
        clips: j.clips.iter().map(|c| JobClip { path: c.clone(), name: file_name(c), exists: Path::new(c).is_file() }).collect(),
        tasks,
        plan_name: plan.as_ref().map(|p| p.name.clone()),
        total_s: segments.iter().map(|s| s.duration_s).sum(),
        segments,
        target_s: target_seconds(&j.prompt),
        title: text("title"),
        description: text("description").filter(|d| !d.is_empty()),
        tags: writer
            .and_then(|w| w.get("tags"))
            .and_then(|t| t.as_array())
            .map(|a| a.iter().filter_map(|t| t.as_str()).map(|t| t.trim_start_matches('#').to_string()).collect())
            .unwrap_or_default(),
        rendered_path: j.rendered.as_ref().map(|r| r.path.clone()),
        rendered_is_current: matches!((&j.rendered, &plan), (Some(r), Some(p)) if &r.plan == p),
        review_passed: reviewer.and_then(|r| r.get("passed")).and_then(|p| p.as_bool()),
        review_notes: reviewer.and_then(|r| r.get("notes")).and_then(|n| n.as_str()).map(str::to_string),
        owner_edits: j.owner_edits.iter().map(|e| e.what.clone()).collect(),
        cancelled: j.is_cancelled(),
    }
}

/// Plain words for what changed between two plans, for example "removed 1 part, reordered".
fn describe_change(old: &EditPlan, new: &EditPlan) -> String {
    let mut parts = Vec::new();
    if old.aspect != new.aspect {
        parts.push(format!("changed the shape to {}", new.aspect));
    }
    let key = |s: &EditSegment| s.path.clone();
    let old_keys: Vec<String> = old.segments.iter().map(key).collect();
    let new_keys: Vec<String> = new.segments.iter().map(key).collect();
    if new.segments.len() < old.segments.len() {
        let n = old.segments.len() - new.segments.len();
        parts.push(format!("removed {n} part{}", if n == 1 { "" } else { "s" }));
    } else if new.segments.len() > old.segments.len() {
        let n = new.segments.len() - old.segments.len();
        parts.push(format!("added {n} part{}", if n == 1 { "" } else { "s" }));
    }
    let mut sorted_old = old_keys.clone();
    let mut sorted_new = new_keys.clone();
    sorted_old.sort();
    sorted_new.sort();
    if sorted_old == sorted_new && old_keys != new_keys {
        parts.push("changed the order".into());
    }
    let trimmed = new.segments.iter().any(|n| {
        !old.segments.iter().any(|o| o.path == n.path && (o.in_s - n.in_s).abs() < 1e-6 && (o.out_s - n.out_s).abs() < 1e-6)
    });
    if trimmed {
        parts.push("changed start or end times".into());
    }
    if parts.is_empty() {
        parts.push("saved the plan unchanged".into());
    }
    let total: f64 = new.segments.iter().map(|s| s.out_s - s.in_s).sum();
    format!("You {} ({} part{}, {}).", parts.join(", "), new.segments.len(), if new.segments.len() == 1 { "" } else { "s" }, secs(total))
}

/// Checks the owner's plan for job `id` and saves it as the editor's plan when it passes. Clip
/// lengths come from `duration_of` (ffprobe in the app). Owner edits are recorded on the job and
/// reopen the review, like a new plan from the editor.
pub fn update_plan_with(
    board: &Board,
    id: &str,
    segments: &[PlanSegmentInput],
    aspect: Option<&str>,
    duration_of: impl Fn(&Path) -> Result<f64>,
) -> Result<PlanCheck> {
    let job = board.get_job(id)?;
    job.ensure_open()?;
    let old = job.editor_plan().ok_or_else(|| editor_not_ready(&job))?;
    let plan = EditPlan {
        name: old.name.clone(),
        aspect: aspect.map(str::trim).filter(|a| !a.is_empty()).unwrap_or(&old.aspect).to_string(),
        segments: segments.iter().map(|s| EditSegment { path: s.path.clone(), in_s: s.start_s, out_s: s.end_s }).collect(),
    };
    let rough_total: f64 = plan.segments.iter().map(|s| (s.out_s - s.in_s).max(0.0)).filter(|d| d.is_finite()).sum();
    let checked = match studio::check_plan_with(&plan, duration_of) {
        Ok(c) => c,
        Err(problems) => return Ok(PlanCheck { ok: false, problems, total_s: rough_total, saved: false }),
    };
    let what = describe_change(&old, &plan);
    board.update(id, now(), |j| {
        j.ensure_open()?;
        if j.publish.as_ref().is_some_and(|p| p.status != "failed") {
            return Err(other("this job is already published or being published"));
        }
        if j.editor_plan().is_none() {
            return Err(editor_not_ready(j));
        }
        let at = now();
        let t = j.task_mut("editor")?;
        let mut result = t.result.clone().unwrap_or_else(|| json!({}));
        result["plan"] = serde_json::to_value(&plan)?;
        result["edited_by"] = json!(OWNER);
        t.result = Some(result);
        t.submitted_at = Some(at);
        j.aspect = plan.aspect.clone();
        let r = j.task_mut("reviewer")?;
        if r.status == "done" {
            r.status = "open".into();
            r.agent = None;
            r.claimed_at = None;
            r.result = None;
        }
        j.owner_edits.push(OwnerEdit { at, by: OWNER.into(), what: what.clone() });
        Ok(())
    })?;
    Ok(PlanCheck { ok: true, problems: vec![], total_s: checked.total_s, saved: true })
}

fn editor_not_ready(j: &VideoJob) -> CamError {
    match j.task("editor") {
        Some(t) if t.status == "claimed" => other(format!(
            "{} is working on the plan right now; wait until it is done",
            t.agent.clone().unwrap_or_else(|| "an agent".into())
        )),
        _ => other("the editor has not made a plan yet"),
    }
}

/// Renders the current plan of job `id` into `out_dir` and records the file on the job.
pub fn render_job_into(board: &Board, id: &str, out_dir: &Path, sink: &dyn ProgressSink) -> Result<String> {
    let job = board.get_job(id)?;
    job.ensure_open()?;
    let plan = job.editor_plan().ok_or_else(|| editor_not_ready(&job))?;
    let r = studio::render_plan_into(&plan, out_dir, sink)?;
    let path = r.path.to_string_lossy().into_owned();
    board.update(id, now(), |j| {
        // The plan may have changed while rendering; the file still records which plan it shows.
        j.rendered = Some(crate::crew::RenderedVideo { path: path.clone(), total_s: r.total_s, plan: plan.clone(), at: now() });
        Ok(())
    })?;
    if let Err(e) = crate::agentlink::store::record_audit(OWNER, "render_edit", "approved", 0, &format!("rendered {path}")) {
        log::warn!("audit write failed: {e}");
    }
    Ok(path)
}

// ---- Built-in crew ----

/// What the built-in crew uses to read clips; real ffprobe and highlight finder in the app, fakes in tests.
pub struct CrewTools<'a> {
    pub duration_of: &'a dyn Fn(&Path) -> Result<f64>,
    pub highlights: &'a dyn Fn(&Path, &dyn ProgressSink) -> Result<Vec<Highlight>>,
}

/// Passes cancellation through but keeps inner progress labels out of the app's progress line.
struct Quiet<'a>(&'a dyn ProgressSink);
impl ProgressSink for Quiet<'_> {
    fn progress(&self, _label: String, _done: u64, _total: u64) {}
    fn is_cancelled(&self) -> bool {
        self.0.is_cancelled()
    }
}

const EDITOR_SYSTEM: &str = "You are the video editor in Kshan, a Mac app for action-camera footage. \
You turn the owner's request and the highlights a scout found into an edit plan: an ordered list of segments, \
each a part of one clip with an in point and an out point in seconds. Rules: use only the clip paths given, \
exactly as written; 0 <= in_s < out_s <= the clip's duration_s; at most 20 segments; at most 600 seconds in total; \
if the request names a length, get within a few seconds of it. Prefer the highest-scoring highlights, keep moments \
in a sensible order, and avoid cutting the same moment twice. name is a short output file name of letters, digits, \
spaces, '-', '_' or '.'. notes is one or two plain sentences about the choices.";

const WRITER_SYSTEM: &str = "You are the writer in Kshan, a Mac app for action-camera footage. Write the YouTube \
text for a video made from the owner's request: a title of at most 90 characters, a description of two to five \
short sentences, and up to 8 single-word tags (letters and digits only, no '#'). Plain, friendly words. Do not use \
'<' or '>'. Do not invent facts that the request and the plan do not support.";

fn editor_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "name": { "type": "string" },
            "segments": { "type": "array", "items": {
                "type": "object",
                "properties": { "path": { "type": "string" }, "in_s": { "type": "number" }, "out_s": { "type": "number" } },
                "required": ["path", "in_s", "out_s"], "additionalProperties": false } },
            "notes": { "type": "string" }
        },
        "required": ["name", "segments", "notes"],
        "additionalProperties": false
    })
}

fn writer_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "title": { "type": "string" },
            "description": { "type": "string" },
            "tags": { "type": "array", "items": { "type": "string" } }
        },
        "required": ["title", "description", "tags"],
        "additionalProperties": false
    })
}

/// A valid output name from Claude's suggestion (or the prompt), at most 60 characters.
fn clean_name(s: &str) -> String {
    let kept: String = s
        .chars()
        .map(|c| if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.') { c } else { ' ' })
        .collect();
    let words: Vec<&str> = kept.split_whitespace().collect();
    let mut name = words.join(" ");
    name = name.trim_start_matches('.').trim().chars().take(60).collect::<String>().trim().to_string();
    if name.is_empty() {
        "Kshan edit".into()
    } else {
        name
    }
}

/// The writer's text made safe for the board's rules.
fn clean_writer(v: &Value) -> Value {
    let strip = |s: &str| s.replace(['<', '>'], "").trim().to_string();
    let title: String = strip(v["title"].as_str().unwrap_or_default()).chars().take(crate::crew::MAX_TITLE_CHARS).collect();
    let description: String =
        strip(v["description"].as_str().unwrap_or_default()).chars().take(crate::crew::MAX_DESCRIPTION_CHARS).collect();
    let tags: Vec<String> = v["tags"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|t| t.as_str())
                .map(|t| t.chars().filter(|c| c.is_alphanumeric() || *c == '_').take(crate::crew::MAX_TAG_CHARS).collect::<String>())
                .filter(|t| !t.is_empty())
                .take(crate::crew::MAX_TAGS)
                .collect()
        })
        .unwrap_or_default();
    json!({ "title": title.trim(), "description": description, "tags": tags })
}

/// What the built-in crew does with a role right now.
enum Step {
    /// The role is done already (by anyone): use its result.
    Done,
    /// Another agent holds a fresh claim.
    Busy,
    /// Free (open, stale, or ours): claim it and work.
    Work,
}

fn step(job: &VideoJob, role: &str, at: i64) -> Step {
    match job.task(role) {
        Some(t) if t.status == "done" => Step::Done,
        Some(t) if t.status == "claimed" => match (&t.agent, t.claimed_at) {
            (Some(a), Some(c)) if a != BUILTIN_AGENT && at - c < STALE_CLAIM_S => Step::Busy,
            _ => Step::Work,
        },
        _ => Step::Work,
    }
}

struct Crew<'a> {
    board: &'a Board,
    id: &'a str,
    client: &'a ClaudeClient,
    tools: &'a CrewTools<'a>,
    sink: &'a dyn ProgressSink,
    claimed: Vec<&'static str>,
}

impl Crew<'_> {
    fn stopped(&self) -> Result<()> {
        if self.sink.is_cancelled() {
            return Err(other("stopped"));
        }
        self.board.get_job(self.id)?.ensure_open()
    }

    fn claim(&mut self, role: &'static str) -> Result<()> {
        self.board.claim_task(self.id, role, BUILTIN_AGENT)?;
        self.claimed.push(role);
        Ok(())
    }

    /// Submits with the current version, retrying when another agent wrote in between.
    fn submit(&mut self, role: &'static str, result: &Value) -> Result<VideoJob> {
        let mut last = None;
        for _ in 0..4 {
            let v = self.board.get_job(self.id)?.version;
            match self.board.submit_task(self.id, role, BUILTIN_AGENT, result, v) {
                Ok(j) => {
                    self.claimed.retain(|r| *r != role);
                    return Ok(j);
                }
                Err(e) if e.to_string().contains("version conflict") => last = Some(e),
                Err(e) => return Err(e),
            }
        }
        Err(last.unwrap_or_else(|| other("could not submit")))
    }

    fn progress(&self, label: &str, done: u64) {
        self.sink.progress(label.to_string(), done, 4);
    }

    /// Scout: highlights of every clip. Returns the scout result (ours or the one on the board).
    fn scout(&mut self, job: &VideoJob, clips: &[(String, f64)]) -> Result<Value> {
        let at = now();
        let work = match step(job, "scout", at) {
            Step::Done => return Ok(job.task("scout").and_then(|t| t.result.clone()).unwrap_or(Value::Null)),
            Step::Busy => false,
            Step::Work => true,
        };
        if work {
            self.claim("scout")?;
        }
        let mut highlights = Vec::new();
        let mut notes = Vec::new();
        for (i, (path, _)) in clips.iter().enumerate() {
            self.stopped()?;
            self.sink.progress(format!("Scout: finding the best moments ({} of {})", i + 1, clips.len()), 0, 4);
            match (self.tools.highlights)(Path::new(path), &Quiet(self.sink)) {
                Ok(hs) => highlights.extend(hs.into_iter().map(|h| {
                    json!({ "path": path, "start_s": h.start_s, "end_s": h.end_s, "score": h.score, "reason": h.reason })
                })),
                Err(e) => {
                    self.stopped()?;
                    notes.push(format!("{}: {e}", file_name(path)));
                }
            }
        }
        let mut result = json!({ "highlights": highlights });
        if !notes.is_empty() {
            result["notes"] = json!(format!("No moments found in {}.", notes.join("; ")));
        }
        if work {
            self.submit("scout", &result)?;
        }
        Ok(result)
    }

    fn ask_editor(&self, job: &VideoJob, brief: &Value, problems: &[String]) -> Result<EditPlan> {
        let mut text = format!("Make the edit plan.\n\n{}", serde_json::to_string_pretty(brief)?);
        if !problems.is_empty() {
            text.push_str(&format!(
                "\n\nYour previous plan had these problems. Fix every one:\n- {}",
                problems.join("\n- ")
            ));
        }
        let v = self.client.structured(EDITOR_SYSTEM, &text, &[], &editor_schema())?;
        let segments = v["segments"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|s| EditSegment {
                        path: s["path"].as_str().unwrap_or_default().to_string(),
                        in_s: s["in_s"].as_f64().unwrap_or(-1.0),
                        out_s: s["out_s"].as_f64().unwrap_or(-1.0),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let name = clean_name(v["name"].as_str().filter(|n| !n.trim().is_empty()).unwrap_or(&job.prompt));
        Ok(EditPlan { name, aspect: job.aspect.clone(), segments })
    }

    /// Editor: Claude turns highlights and the prompt into a plan, checked, with one retry.
    fn editor(&mut self, job: &VideoJob, clips: &[(String, f64)], scout: &Value) -> Result<bool> {
        match step(job, "editor", now()) {
            Step::Done => return Ok(true),
            Step::Busy => return Ok(false),
            Step::Work => {}
        }
        self.claim("editor")?;
        self.progress("Editor: planning the cut with Claude", 1);
        let brief = json!({
            "request": job.prompt,
            "aspect": job.aspect,
            "target_seconds": target_seconds(&job.prompt),
            "clips": clips.iter().map(|(p, d)| json!({ "path": p, "duration_s": d })).collect::<Vec<_>>(),
            "scout_result": scout,
        });
        let mut plan = self.ask_editor(job, &brief, &[])?;
        let mut check = studio::check_plan_with(&plan, self.tools.duration_of);
        if let Err(problems) = &check {
            self.stopped()?;
            self.progress("Editor: fixing the plan", 1);
            plan = self.ask_editor(job, &brief, problems)?;
            check = studio::check_plan_with(&plan, self.tools.duration_of);
        }
        let checked = check.map_err(|p| other(format!("Claude's plan still has problems: {}", p.join("; "))))?;
        self.stopped()?;
        let total = secs(checked.total_s);
        let notes = format!("{} ({total}, {} part{}.)", "Planned by Kshan's built-in Claude.", plan.segments.len(), if plan.segments.len() == 1 { "" } else { "s" });
        self.submit("editor", &json!({ "plan": plan, "notes": notes }))?;
        Ok(true)
    }

    /// Writer: Claude writes the title, description and tags.
    fn writer(&mut self, job: &VideoJob) -> Result<bool> {
        match step(job, "writer", now()) {
            Step::Done => return Ok(true),
            Step::Busy => return Ok(false),
            Step::Work => {}
        }
        self.claim("writer")?;
        self.progress("Writer: writing the title and description", 2);
        let current = self.board.get_job(self.id)?;
        let plan = current.editor_plan();
        let text = format!(
            "Request: {}\nAspect: {}\nPlan: {}",
            job.prompt,
            job.aspect,
            plan.map(|p| serde_json::to_string(&p).unwrap_or_default()).unwrap_or_else(|| "not made yet".into())
        );
        let v = self.client.structured(WRITER_SYSTEM, &text, &[], &writer_schema())?;
        let result = clean_writer(&v);
        self.stopped()?;
        self.submit("writer", &result)?;
        Ok(true)
    }

    /// Reviewer: checks the plan against the clips and the writer's text against the board's rules.
    fn reviewer(&mut self) -> Result<Option<bool>> {
        let job = self.board.get_job(self.id)?;
        match step(&job, "reviewer", now()) {
            Step::Done => return Ok(None),
            Step::Busy => return Ok(None),
            Step::Work => {}
        }
        let ready = ["editor", "writer"].iter().all(|r| job.task(r).is_some_and(|t| t.status == "done"));
        if !ready {
            return Ok(None);
        }
        self.claim("reviewer")?;
        self.progress("Reviewer: checking the plan", 3);
        let job = self.board.get_job(self.id)?;
        let mut problems = Vec::new();
        let mut summary = String::new();
        match job.editor_plan() {
            Some(p) => match studio::check_plan_with(&p, self.tools.duration_of) {
                Ok(c) => {
                    summary = format!("The plan checks out: {} part{}, {}.", p.segments.len(), if p.segments.len() == 1 { "" } else { "s" }, secs(c.total_s));
                    if let Some(t) = target_seconds(&job.prompt) {
                        if (c.total_s - t).abs() > (t * 0.25).max(5.0) {
                            summary.push_str(&format!(" It is {} long; the request asked for about {}.", secs(c.total_s), secs(t)));
                        }
                    }
                }
                Err(e) => problems.extend(e),
            },
            None => problems.push("there is no plan".into()),
        }
        let writer = job.task("writer").and_then(|t| t.result.clone()).unwrap_or(Value::Null);
        if let Err(e) = crate::crew::check_result("writer", &writer) {
            problems.push(e.to_string());
        }
        let passed = problems.is_empty();
        let notes = if passed { summary } else { format!("Problems: {}", problems.join("; ")) };
        self.submit("reviewer", &json!({ "passed": passed, "notes": notes }))?;
        Ok(Some(passed))
    }

    fn release_all(&mut self) {
        for role in std::mem::take(&mut self.claimed) {
            let _ = self.board.release_task(self.id, role, BUILTIN_AGENT);
        }
    }
}

/// Runs Kshan's built-in crew on job `id`: every role that is open (or stale) is claimed, worked on
/// and submitted as "Kshan (built-in)". Roles other agents hold are left alone. Stops cleanly when
/// `sink` is cancelled or the job is cancelled (its claims go back to open). Never renders or
/// publishes. Returns a plain summary of what happened.
pub fn run_crew_with(board: &Board, id: &str, client: &ClaudeClient, tools: &CrewTools, sink: &dyn ProgressSink) -> Result<String> {
    let job = board.get_job(id)?;
    job.ensure_open()?;
    if job.clips.is_empty() {
        return Err(other("this job has no clips; pick clips in the Library and start a new job"));
    }
    let mut clips = Vec::new();
    for c in &job.clips {
        let file = studio::clip_file(c).map_err(other)?;
        let d = (tools.duration_of)(&file).map_err(|e| other(format!("{}: {e}", file_name(c))))?;
        clips.push((c.clone(), d));
    }
    let mut crew = Crew { board, id, client, tools, sink, claimed: Vec::new() };
    let result = (|| -> Result<String> {
        let scout = crew.scout(&job, &clips)?;
        crew.stopped()?;
        let job = board.get_job(id)?;
        let mut waiting = Vec::new();
        if !crew.editor(&job, &clips, &scout)? {
            waiting.push("editor");
        }
        crew.stopped()?;
        let job = board.get_job(id)?;
        if !crew.writer(&job)? {
            waiting.push("writer");
        }
        crew.stopped()?;
        let verdict = crew.reviewer()?;
        sink.progress("Done".into(), 4, 4);
        let job = board.get_job(id)?;
        let mut s = match (verdict, job.review_passed()) {
            (Some(true), _) | (None, true) => "The crew is done and the review passed. Check the plan, then render the video.".to_string(),
            (Some(false), _) => "The crew is done, but the review found problems. Adjust the plan below.".to_string(),
            (None, false) => "The built-in crew did its part.".to_string(),
        };
        if !waiting.is_empty() {
            s.push_str(&format!(" Another agent is still working as {}.", waiting.join(" and ")));
        }
        Ok(s)
    })();
    if result.is_err() {
        crew.release_all();
    }
    result
}

// ---- UniFFI exports ----

/// Starts a video job as the owner. Clips are absolute paths of local video files (camera clips
/// are copied to this Mac first), checked like the MCP tool checks them. Aspect "16:9", "9:16" or "1:1".
#[uniffi::export]
pub fn start_video_job(prompt: String, clip_paths: Vec<String>, aspect: String) -> Result<VideoJobView> {
    let j = Board::app().start_job_by(&prompt, &clip_paths, Some(&aspect), Some(OWNER))?;
    Ok(VideoJobView::from_job(&j, now()))
}

/// A job with each role's work in plain words, the plan as segments and the rendered file.
#[uniffi::export]
pub fn get_video_job(id: String) -> Result<VideoJobDetail> {
    Ok(job_detail(&Board::app().get_job(&id)?, now()))
}

/// The owner's edit of the editor's plan: checked like `propose_edit`, saved only when it passes.
/// `aspect` None keeps the plan's aspect.
#[uniffi::export]
pub fn update_job_plan(id: String, segments: Vec<PlanSegmentInput>, aspect: Option<String>) -> Result<PlanCheck> {
    update_plan_with(&Board::app(), &id, &segments, aspect.as_deref(), |p| probe_path(p).map(|i| i.duration_s))
}

/// Renders the job's current plan into Kshan's exports folder and returns the new file's path.
/// The owner's click on Render is the approval. ffmpeg runs at low priority.
#[uniffi::export]
pub fn render_job(id: String, sink: Arc<dyn ProgressSink>) -> Result<String> {
    render_job_into(&Board::app(), &id, &studio::studio_dir(), sink.as_ref())
}

/// Cancels a job: agents can no longer claim, submit, render or publish it.
#[uniffi::export]
pub fn cancel_video_job(id: String) -> Result<VideoJobView> {
    let j = Board::app().cancel_job(&id)?;
    Ok(VideoJobView::from_job(&j, now()))
}

/// Lets Kshan's built-in Claude (the owner's API key) do the open roles of job `id`. See `run_crew_with`.
#[uniffi::export]
pub fn run_builtin_crew(id: String, sink: Arc<dyn ProgressSink>) -> Result<String> {
    let client = ClaudeClient::from_env()?;
    let duration_of = |p: &Path| probe_path(p).map(|i| i.duration_s);
    let highlights = |p: &Path, s: &dyn ProgressSink| find_highlights_path(p, None, None, s);
    let tools = CrewTools { duration_of: &duration_of, highlights: &highlights };
    run_crew_with(&Board::app(), &id, &client, &tools, sink.as_ref())
}
