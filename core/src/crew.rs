//! Agent crew: a shared "video job" board, so several agents can work on one video at once.
//!
//! Kshan stays bring-your-own-agent. The user's agent client (Claude Code, Claude Desktop, Cursor
//! and others) splits the work and runs the agents; Kshan keeps the shared state and the safety
//! gates. A job holds the user's prompt and one task per role:
//!
//! - `scout`: finds the best moments in the chosen clips (`find_highlights`).
//! - `editor`: writes the edit plan (see `crate::studio::EditPlan`).
//! - `writer`: writes the YouTube title, description and tags.
//! - `reviewer`: checks the plan and the text against the prompt and passes or fails the job.
//!
//! An agent claims a task, works, then submits a JSON result. A claim older than 15 minutes is
//! stale and another agent may take the task over.
//!
//! Storage: one JSON file per job in `<data dir>/crew/`. Every write holds an exclusive lock on
//! `<data dir>/crew/.lock`, writes a temp file and renames it into place, so readers never see a
//! half-written job. Every write adds one to `version`. `submit_task` must pass the version the
//! agent last read and fails with a version conflict otherwise (optimistic locking), so parallel
//! agents never overwrite each other's work.
//!
//! Publishing (`publish_video`) uploads the rendered edit to YouTube through the normal publish
//! queue, only after the reviewer passed the job and the user tapped Approve in the app. It is
//! never automatic.

use crate::agentlink::{self, store, ApprovalOutcome};
use crate::common::{data_dir, ProgressSink};
use crate::error::{CamError, Result};
use crate::publish::{
    PublishAspect, PublishJobStatus, PublishPlatform, PublishPrivacy, PublishQueue, PublishRequest, PublishTarget,
};
use crate::studio::{self, EditPlan};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};

/// The default roles, in the order they usually finish.
pub const ROLES: [&str; 4] = ["scout", "editor", "writer", "reviewer"];
/// A claim older than this (15 minutes) may be taken over by another agent.
pub const STALE_CLAIM_S: i64 = 15 * 60;
/// Longest prompt, in characters.
pub const MAX_PROMPT_CHARS: usize = 4000;
/// Most clips one job may name.
pub const MAX_CLIPS: usize = 20;
/// Longest agent name, in characters.
pub const MAX_AGENT_CHARS: usize = 60;
/// YouTube's title limit, in characters.
pub const MAX_TITLE_CHARS: usize = 100;
/// Longest description, in characters (YouTube allows 5000; tags are added as hashtags).
pub const MAX_DESCRIPTION_CHARS: usize = 4500;
/// Most tags, and the longest tag in characters.
pub const MAX_TAGS: usize = 15;
pub const MAX_TAG_CHARS: usize = 30;
/// Largest task result, in bytes of JSON.
pub const MAX_RESULT_BYTES: usize = 64 * 1024;
/// Privacy values `publish_video` accepts.
pub const PRIVACY_VALUES: [&str; 3] = ["private", "unlisted", "public"];
/// Tool name used in approval requests and audit rows.
pub const PUBLISH_TOOL: &str = "publish_video";

/// One role's task on the board.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrewTask {
    pub role: String,
    /// "open", "claimed" or "done".
    pub status: String,
    /// The agent that claimed (or last submitted) the task.
    pub agent: Option<String>,
    /// Unix seconds of the latest claim.
    pub claimed_at: Option<i64>,
    /// Unix seconds of the latest submit.
    pub submitted_at: Option<i64>,
    pub result: Option<Value>,
}

/// The edit Kshan rendered for a job.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenderedVideo {
    pub path: String,
    pub total_s: f64,
    /// The plan that was rendered; publishing checks it still matches the editor's plan.
    pub plan: EditPlan,
    pub at: i64,
}

/// Where the YouTube upload stands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PublishState {
    /// "uploading", "done" or "failed".
    pub status: String,
    pub privacy: String,
    pub title: String,
    pub file: String,
    /// Id of the job in the publish queue.
    pub queue_job_id: Option<i64>,
    pub url: Option<String>,
    pub error: Option<String>,
    pub at: i64,
}

/// One change the owner made to a job in the app (for example to the editor's plan).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OwnerEdit {
    pub at: i64,
    /// Who made the change: always the owner ("you").
    pub by: String,
    /// What changed, in plain words.
    pub what: String,
}

/// A video job: the user's prompt and the crew's work on it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VideoJob {
    pub id: String,
    pub prompt: String,
    /// Absolute paths of local clips the user chose (may be empty: the scout then picks).
    pub clips: Vec<String>,
    /// "16:9", "9:16" or "1:1".
    pub aspect: String,
    pub created_at: i64,
    pub updated_at: i64,
    /// Goes up by one with every write.
    pub version: u64,
    pub tasks: Vec<CrewTask>,
    pub rendered: Option<RenderedVideo>,
    pub publish: Option<PublishState>,
    /// Who started the job: "you" when started in the app, else unknown (an agent over MCP).
    #[serde(default)]
    pub created_by: Option<String>,
    /// Unix seconds when the owner cancelled the job. A cancelled job takes no more claims or results.
    #[serde(default)]
    pub cancelled_at: Option<i64>,
    /// Changes the owner made in the app, oldest first.
    #[serde(default)]
    pub owner_edits: Vec<OwnerEdit>,
}

impl VideoJob {
    pub fn task(&self, role: &str) -> Option<&CrewTask> {
        self.tasks.iter().find(|t| t.role == role)
    }

    pub(crate) fn task_mut(&mut self, role: &str) -> Result<&mut CrewTask> {
        self.tasks.iter_mut().find(|t| t.role == role).ok_or_else(|| other(format!("no {role} task in this job")))
    }

    /// The editor's plan, once the editor has submitted.
    pub fn editor_plan(&self) -> Option<EditPlan> {
        let t = self.task("editor").filter(|t| t.status == "done")?;
        studio::parse_plan(t.result.as_ref()?.get("plan")?).ok()
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled_at.is_some()
    }

    /// Fails when the job was cancelled.
    pub fn ensure_open(&self) -> Result<()> {
        if self.is_cancelled() {
            return Err(other("this job was cancelled by the owner"));
        }
        Ok(())
    }

    /// True when the reviewer submitted `"passed": true` for the current plan and text.
    pub fn review_passed(&self) -> bool {
        self.task("reviewer")
            .filter(|t| t.status == "done")
            .and_then(|t| t.result.as_ref())
            .and_then(|r| r.get("passed"))
            .and_then(|p| p.as_bool())
            == Some(true)
    }
}

/// Title, description (with tags as hashtags) and file that `publish_video` would upload.
#[derive(Debug, Clone, PartialEq)]
pub struct PublishPlan {
    pub title: String,
    pub description: String,
    pub file: String,
    pub privacy: String,
}

pub(crate) fn other(msg: impl Into<String>) -> CamError {
    CamError::Other { msg: msg.into() }
}

pub(crate) fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Folder the app keeps video jobs in: `<data dir>/crew`.
pub fn crew_dir() -> PathBuf {
    data_dir().join("crew")
}

fn valid_id(id: &str) -> Result<()> {
    let ok = id.starts_with("vj-")
        && (6..=40).contains(&id.len())
        && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if ok {
        Ok(())
    } else {
        Err(other(format!("{id:?} is not a video job id")))
    }
}

fn valid_role(role: &str) -> Result<()> {
    if ROLES.contains(&role) {
        Ok(())
    } else {
        Err(other(format!("role must be one of {}, not {role:?}", ROLES.join(", "))))
    }
}

pub(crate) fn valid_agent(agent: &str) -> Result<String> {
    let a = agent.trim();
    if a.is_empty() || a.chars().count() > MAX_AGENT_CHARS || a.chars().any(|c| c.is_control()) {
        return Err(other(format!("agent must be a name of 1 to {MAX_AGENT_CHARS} characters")));
    }
    Ok(a.to_string())
}

/// Checks a role's result and returns it as stored.
pub fn check_result(role: &str, result: &Value) -> Result<Value> {
    valid_role(role)?;
    let result = match result {
        // Some clients send objects as JSON text.
        Value::String(s) => serde_json::from_str(s).map_err(|e| other(format!("result is not JSON: {e}")))?,
        v => v.clone(),
    };
    if result.to_string().len() > MAX_RESULT_BYTES {
        return Err(other(format!("result is larger than {} KB", MAX_RESULT_BYTES / 1024)));
    }
    let obj = result.as_object();
    match role {
        "scout" => {
            if !(result.is_object() || result.is_array()) {
                return Err(other("scout result must be a JSON object or array (for example the highlights found)"));
            }
        }
        "editor" => {
            let plan = obj.and_then(|o| o.get("plan")).ok_or_else(|| other("editor result needs \"plan\" (an edit plan)"))?;
            studio::parse_plan(plan).map_err(other)?;
        }
        "writer" => {
            let o = obj.ok_or_else(|| other("writer result must be an object with title, description and tags"))?;
            let title = o.get("title").and_then(|t| t.as_str()).unwrap_or_default();
            if title.trim().is_empty() || title.chars().count() > MAX_TITLE_CHARS || title.contains(['<', '>']) {
                return Err(other(format!("title must be 1 to {MAX_TITLE_CHARS} characters, without < or >")));
            }
            match o.get("description") {
                None | Some(Value::Null) => {}
                Some(Value::String(d)) if d.chars().count() <= MAX_DESCRIPTION_CHARS && !d.contains(['<', '>']) => {}
                _ => return Err(other(format!("description must be text of at most {MAX_DESCRIPTION_CHARS} characters, without < or >"))),
            }
            match o.get("tags") {
                None | Some(Value::Null) => {}
                Some(Value::Array(tags)) => {
                    let ok = tags.len() <= MAX_TAGS
                        && tags.iter().all(|t| {
                            t.as_str().is_some_and(|s| {
                                let n = s.trim_start_matches('#').chars().count();
                                (1..=MAX_TAG_CHARS).contains(&n) && s.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '#')
                            })
                        });
                    if !ok {
                        return Err(other(format!(
                            "tags must be at most {MAX_TAGS} words of letters, digits or _ (at most {MAX_TAG_CHARS} characters each)"
                        )));
                    }
                }
                _ => return Err(other("tags must be a list of words")),
            }
        }
        "reviewer" => {
            let ok = obj.and_then(|o| o.get("passed")).is_some_and(|p| p.is_boolean());
            if !ok {
                return Err(other("reviewer result needs \"passed\": true or false, and \"notes\""));
            }
        }
        _ => unreachable!("checked above"),
    }
    Ok(result)
}

/// The board: video jobs in one folder.
#[derive(Debug, Clone)]
pub struct Board {
    dir: PathBuf,
}

/// Exclusive lock on the board, released on drop.
struct BoardLock(File);

impl Drop for BoardLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

impl Board {
    /// The app's board in `crew_dir()`.
    pub fn app() -> Board {
        Board { dir: crew_dir() }
    }

    /// A board in `dir` (tests).
    pub fn at(dir: impl Into<PathBuf>) -> Board {
        Board { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn lock(&self) -> Result<BoardLock> {
        std::fs::create_dir_all(&self.dir)?;
        let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(self.dir.join(".lock"))?;
        f.lock()?;
        Ok(BoardLock(f))
    }

    fn path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    fn read(&self, id: &str) -> Result<VideoJob> {
        valid_id(id)?;
        match std::fs::read(self.path(id)) {
            Ok(b) => Ok(serde_json::from_slice(&b)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(other(format!("no video job {id}"))),
            Err(e) => Err(e.into()),
        }
    }

    /// Writes `job` to a temp file and renames it into place. Call with the lock held.
    fn write(&self, job: &VideoJob) -> Result<()> {
        let tmp = self.dir.join(format!(".{}.{}.tmp", job.id, std::process::id()));
        let mut f = File::create(&tmp)?;
        f.write_all(&serde_json::to_vec_pretty(job)?)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, self.path(&job.id))?;
        Ok(())
    }

    /// Reads, changes and writes one job under the lock; bumps its version.
    pub(crate) fn update(&self, id: &str, at: i64, change: impl FnOnce(&mut VideoJob) -> Result<()>) -> Result<VideoJob> {
        valid_id(id)?;
        let _lock = self.lock()?;
        let mut job = self.read(id)?;
        change(&mut job)?;
        job.version += 1;
        job.updated_at = at;
        self.write(&job)?;
        Ok(job)
    }

    /// Starts a job with one open task per role.
    pub fn start_job(&self, prompt: &str, clips: &[String], aspect: Option<&str>) -> Result<VideoJob> {
        self.start_job_by(prompt, clips, aspect, None)
    }

    /// Starts a job and records who started it (`Some("you")` from the app).
    pub fn start_job_by(&self, prompt: &str, clips: &[String], aspect: Option<&str>, by: Option<&str>) -> Result<VideoJob> {
        let prompt = prompt.trim();
        if prompt.is_empty() || prompt.chars().count() > MAX_PROMPT_CHARS {
            return Err(other(format!("prompt must be 1 to {MAX_PROMPT_CHARS} characters")));
        }
        let aspect = aspect.map(str::trim).filter(|a| !a.is_empty()).unwrap_or("16:9");
        if !studio::ASPECTS.contains(&aspect) {
            return Err(other(format!("aspect must be \"16:9\", \"9:16\" or \"1:1\", not {aspect:?}")));
        }
        if clips.len() > MAX_CLIPS {
            return Err(other(format!("{} clips; at most {MAX_CLIPS}", clips.len())));
        }
        for c in clips {
            studio::clip_file(c).map_err(other)?;
        }
        let at = now();
        let job = VideoJob {
            id: format!("vj-{:012x}", rand::random::<u64>() & 0xffff_ffff_ffff),
            prompt: prompt.to_string(),
            clips: clips.to_vec(),
            aspect: aspect.to_string(),
            created_at: at,
            updated_at: at,
            version: 1,
            tasks: ROLES
                .iter()
                .map(|r| CrewTask {
                    role: r.to_string(),
                    status: "open".into(),
                    agent: None,
                    claimed_at: None,
                    submitted_at: None,
                    result: None,
                })
                .collect(),
            rendered: None,
            publish: None,
            created_by: by.map(String::from),
            cancelled_at: None,
            owner_edits: Vec::new(),
        };
        let _lock = self.lock()?;
        self.write(&job)?;
        Ok(job)
    }

    pub fn get_job(&self, id: &str) -> Result<VideoJob> {
        self.read(id)
    }

    /// Every job, newest first. Unreadable files are skipped.
    pub fn list_jobs(&self) -> Result<Vec<VideoJob>> {
        let mut jobs = Vec::new();
        let entries = match std::fs::read_dir(&self.dir) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(jobs),
            Err(e) => return Err(e.into()),
        };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if let Some(id) = name.strip_suffix(".json").filter(|n| n.starts_with("vj-")) {
                if let Ok(j) = self.read(id) {
                    jobs.push(j);
                }
            }
        }
        jobs.sort_by(|a, b| (b.created_at, &b.id).cmp(&(a.created_at, &a.id)));
        Ok(jobs)
    }

    /// About the `limit` newest jobs, newest first: files are ordered by modification time and
    /// only the first `limit` readable ones are parsed (a job's file changes whenever it does, so
    /// this lists the recently active jobs without reading every file).
    pub fn list_recent_jobs(&self, limit: usize) -> Result<Vec<VideoJob>> {
        let entries = match std::fs::read_dir(&self.dir) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        let mut files: Vec<(std::time::SystemTime, String)> = entries
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let id = name.strip_suffix(".json").filter(|n| n.starts_with("vj-"))?.to_string();
                let mtime = e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
                Some((mtime, id))
            })
            .collect();
        files.sort_by(|a, b| b.cmp(a));
        let mut jobs = Vec::new();
        for (_, id) in files {
            if jobs.len() >= limit {
                break;
            }
            if let Ok(j) = self.read(&id) {
                jobs.push(j);
            }
        }
        jobs.sort_by(|a, b| (b.created_at, &b.id).cmp(&(a.created_at, &a.id)));
        Ok(jobs)
    }

    /// Claims `role` for `agent` now.
    pub fn claim_task(&self, id: &str, role: &str, agent: &str) -> Result<VideoJob> {
        self.claim_task_at(id, role, agent, now())
    }

    /// Claims `role` for `agent` at unix time `at`. Fails while another agent holds a claim younger
    /// than 15 minutes. Claiming a finished task again reopens it for rework.
    pub fn claim_task_at(&self, id: &str, role: &str, agent: &str, at: i64) -> Result<VideoJob> {
        valid_role(role)?;
        let agent = valid_agent(agent)?;
        self.update(id, at, |job| {
            job.ensure_open()?;
            if job.publish.as_ref().is_some_and(|p| p.status != "failed") {
                return Err(other("this job is already published or being published"));
            }
            let t = job.task_mut(role)?;
            if t.status == "claimed" {
                if let (Some(holder), Some(since)) = (&t.agent, t.claimed_at) {
                    let age = at - since;
                    if holder != &agent && age < STALE_CLAIM_S {
                        return Err(other(format!(
                            "claim conflict: {role} is claimed by {holder} ({}s ago); a claim goes stale after {} minutes",
                            age.max(0),
                            STALE_CLAIM_S / 60
                        )));
                    }
                }
            }
            t.status = "claimed".into();
            t.agent = Some(agent);
            t.claimed_at = Some(at);
            Ok(())
        })
    }

    /// Posts `agent`'s result for `role`. `expected_version` must be the job's current version.
    pub fn submit_task(&self, id: &str, role: &str, agent: &str, result: &Value, expected_version: u64) -> Result<VideoJob> {
        valid_role(role)?;
        let agent = valid_agent(agent)?;
        let result = check_result(role, result)?;
        let at = now();
        self.update(id, at, |job| {
            if job.version != expected_version {
                return Err(other(format!(
                    "version conflict: you passed version {expected_version} but the job is at version {}. \
                     Call get_video_job, check what changed, and submit again with the new version.",
                    job.version
                )));
            }
            job.ensure_open()?;
            if job.publish.as_ref().is_some_and(|p| p.status != "failed") {
                return Err(other("this job is already published or being published"));
            }
            if role == "reviewer" {
                let ready = ["editor", "writer"].iter().all(|r| job.task(r).is_some_and(|t| t.status == "done"));
                if !ready {
                    return Err(other("the reviewer can submit only after the editor and the writer are done"));
                }
            }
            let t = job.task_mut(role)?;
            match (t.status.as_str(), t.agent.as_deref()) {
                ("claimed", Some(holder)) if holder == agent => {}
                ("claimed", Some(holder)) => {
                    return Err(other(format!("{role} is claimed by {holder}, not {agent}; claim it first")))
                }
                ("done", _) => return Err(other(format!("{role} is already done; claim it again to redo it"))),
                _ => return Err(other(format!("claim {role} before submitting"))),
            }
            t.status = "done".into();
            t.submitted_at = Some(at);
            t.result = Some(result);
            // New plan or new text: the old review no longer counts.
            if matches!(role, "editor" | "writer") {
                let r = job.task_mut("reviewer")?;
                if r.status == "done" {
                    r.status = "open".into();
                    r.agent = None;
                    r.claimed_at = None;
                    r.result = None;
                }
            }
            Ok(())
        })
    }

    /// Puts `agent`'s claim on `role` back to open (an agent that stops before submitting).
    /// Does nothing when the task is not claimed by `agent`.
    pub fn release_task(&self, id: &str, role: &str, agent: &str) -> Result<VideoJob> {
        valid_role(role)?;
        let agent = valid_agent(agent)?;
        self.update(id, now(), |job| {
            let t = job.task_mut(role)?;
            if t.status == "claimed" && t.agent.as_deref() == Some(agent.as_str()) {
                // A task that was done before the claim keeps its old result and goes back to done.
                t.status = if t.result.is_some() { "done".into() } else { "open".into() };
                if t.result.is_none() {
                    t.agent = None;
                }
                t.claimed_at = None;
            }
            Ok(())
        })
    }

    /// Cancels a job: no more claims, results, renders or uploads. Cancelling twice is fine.
    pub fn cancel_job(&self, id: &str) -> Result<VideoJob> {
        let at = now();
        self.update(id, at, |job| {
            if job.publish.as_ref().is_some_and(|p| p.status == "uploading") {
                return Err(other("the job is being uploaded to YouTube; wait for the upload to finish"));
            }
            if job.cancelled_at.is_none() {
                job.cancelled_at = Some(at);
            }
            Ok(())
        })
    }

    /// Records the rendered edit of a job.
    pub fn set_rendered(&self, id: &str, path: &str, total_s: f64, plan: &EditPlan) -> Result<VideoJob> {
        let at = now();
        self.update(id, at, |job| {
            job.ensure_open()?;
            job.rendered = Some(RenderedVideo { path: path.to_string(), total_s, plan: plan.clone(), at });
            Ok(())
        })
    }

    /// What `publish_video` would upload, or why it may not.
    pub fn publish_plan(&self, job: &VideoJob, privacy: &str) -> Result<PublishPlan> {
        job.ensure_open()?;
        if !PRIVACY_VALUES.contains(&privacy) {
            return Err(other(format!("privacy must be private, unlisted or public, not {privacy:?}")));
        }
        match job.publish.as_ref().map(|p| p.status.as_str()) {
            Some("done") => {
                let url = job.publish.as_ref().and_then(|p| p.url.clone()).unwrap_or_default();
                return Err(other(format!("this job is already published: {url}")));
            }
            Some("uploading") => return Err(other("this job is already being published")),
            _ => {}
        }
        if !job.review_passed() {
            return Err(other(
                "the reviewer has not passed this job: the reviewer must submit {\"passed\": true} after the editor and writer are done",
            ));
        }
        let writer = job
            .task("writer")
            .filter(|t| t.status == "done")
            .and_then(|t| t.result.as_ref())
            .ok_or_else(|| other("the writer has not submitted a title and description"))?;
        let plan = job.editor_plan().ok_or_else(|| other("the editor has not submitted a plan"))?;
        let rendered = job
            .rendered
            .as_ref()
            .ok_or_else(|| other("nothing rendered yet: call render_edit with this job_id first"))?;
        if rendered.plan != plan {
            return Err(other("the rendered file is from an older plan: call render_edit with this job_id again"));
        }
        if !Path::new(&rendered.path).is_file() {
            return Err(other(format!("the rendered file is missing: {}", rendered.path)));
        }
        let title = writer["title"].as_str().unwrap_or_default().trim().to_string();
        let mut description = writer.get("description").and_then(|d| d.as_str()).unwrap_or_default().trim().to_string();
        let tags: Vec<String> = writer
            .get("tags")
            .and_then(|t| t.as_array())
            .map(|a| a.iter().filter_map(|t| t.as_str()).map(|t| format!("#{}", t.trim_start_matches('#'))).collect())
            .unwrap_or_default();
        if !tags.is_empty() {
            if !description.is_empty() {
                description.push_str("\n\n");
            }
            description.push_str(&tags.join(" "));
        }
        Ok(PublishPlan { title, description, file: rendered.path.clone(), privacy: privacy.to_string() })
    }
}

/// One line for the approval card, for example
/// `my-agent (self-reported) wants to upload "Beach day" to YouTube as private: Beach day.mp4`.
pub fn publish_summary(caller: &str, p: &PublishPlan) -> String {
    let file = Path::new(&p.file).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| p.file.clone());
    format!("{caller} wants to upload \"{}\" to YouTube as {}: {file}", p.title, p.privacy)
}

fn audit(caller: &str, decision: &str, note: &str) {
    if let Err(e) = store::record_audit(caller, PUBLISH_TOOL, decision, 0, note) {
        log::warn!("audit write failed: {e}");
    }
}

/// Uploads a job's rendered edit to YouTube. Steps: check the job (reviewer passed, writer done,
/// current plan rendered), ask the user in the app (title, privacy and file on the card), then
/// queue one YouTube upload and run only that upload. Every outcome is written to the audit log.
/// Fails without asking when the job is not ready, and without uploading unless approved.
pub fn publish_video(
    board: &Board,
    queue: &PublishQueue,
    caller: &str,
    id: &str,
    privacy: &str,
    timeout_s: u64,
    sink: &dyn ProgressSink,
) -> Result<VideoJob> {
    let result = publish_inner(board, queue, caller, id, privacy, timeout_s, sink);
    if let Err((decision, e)) = &result {
        audit(caller, decision, &format!("{id}: {e}"));
    }
    result.map_err(|(_, e)| e)
}

fn publish_inner(
    board: &Board,
    queue: &PublishQueue,
    caller: &str,
    id: &str,
    privacy: &str,
    timeout_s: u64,
    sink: &dyn ProgressSink,
) -> std::result::Result<VideoJob, (&'static str, CamError)> {
    let err = |e: CamError| ("error", e);
    let job = board.get_job(id).map_err(err)?;
    let plan = board.publish_plan(&job, privacy).map_err(err)?;
    let summary = publish_summary(caller, &plan);
    match agentlink::request_approval_status(caller, PUBLISH_TOOL, &summary, timeout_s).map_err(err)? {
        ApprovalOutcome::Approved => {}
        o => {
            let why = if o == ApprovalOutcome::Denied { "denied by the user" } else { "no answer in Kshan; request expired" };
            return Err((o.as_str(), other(format!("publish_video was not run: {why}"))));
        }
    }
    // Claim the upload on the board, unless the job changed while the user was deciding.
    let seen = job.version;
    let at = now();
    board
        .update(id, at, |j| {
            if j.version != seen {
                return Err(other("the job changed while waiting for approval; nothing was uploaded. Call publish_video again"));
            }
            j.publish = Some(PublishState {
                status: "uploading".into(),
                privacy: plan.privacy.clone(),
                title: plan.title.clone(),
                file: plan.file.clone(),
                queue_job_id: None,
                url: None,
                error: None,
                at,
            });
            Ok(())
        })
        .map_err(|e| ("approved", e))?;
    let finish = |status: &str, qid: Option<i64>, url: Option<String>, error: Option<String>| {
        board.update(id, now(), |j| {
            if let Some(p) = j.publish.as_mut() {
                p.status = status.into();
                p.queue_job_id = qid.or(p.queue_job_id);
                p.url = url;
                p.error = error;
                p.at = now();
            }
            Ok(())
        })
    };
    let request = PublishRequest {
        source_path: plan.file.clone(),
        trim_start_s: None,
        trim_end_s: None,
        targets: vec![PublishTarget {
            platform: PublishPlatform::YouTube,
            title: plan.title.clone(),
            caption: plan.description.clone(),
            privacy: PublishPrivacy::from_key(&plan.privacy),
            // The rendered file is uploaded as is (no trim, no crop, no re-encode).
            aspect: PublishAspect::Landscape,
            crop_x: 0.5,
        }],
    };
    let qid = match queue.enqueue(&request) {
        Ok(ids) => ids[0],
        Err(e) => {
            let _ = finish("failed", None, None, Some(e.to_string()));
            return Err(("approved", e));
        }
    };
    let done = match queue.run_job(qid, sink) {
        Ok(j) => j,
        Err(e) => {
            let _ = finish("failed", Some(qid), None, Some(e.to_string()));
            return Err(("approved", e));
        }
    };
    let job = match done.status {
        PublishJobStatus::Done => {
            let url = done.url.clone().unwrap_or_default();
            audit(caller, "approved", &format!("{id}: uploaded {url} ({})", plan.privacy));
            finish("done", Some(qid), done.url.clone(), None)
        }
        s => {
            let msg = done.error.clone().unwrap_or_else(|| format!("upload stopped ({})", s.key()));
            let _ = finish("failed", Some(qid), None, Some(msg.clone()));
            return Err(("approved", CamError::Upload { platform: "youtube".into(), msg }));
        }
    };
    job.map_err(|e| ("approved", e))
}

/// A task as the app shows it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CrewTaskView {
    pub role: String,
    /// "open", "claimed", "stale" (claim older than 15 minutes) or "done".
    pub status: String,
    pub agent: Option<String>,
}

/// A video job as the app shows it on the Agents screen.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct VideoJobView {
    pub id: String,
    pub prompt: String,
    /// "16:9", "9:16" or "1:1".
    pub aspect: String,
    /// Number of clips the job names.
    pub clip_count: u32,
    /// Where the job stands, in plain words: see [`job_status`].
    pub status: String,
    /// True while agents may still change the job (not cancelled, not published).
    pub active: bool,
    /// "you" when the job was started in the app.
    pub created_by: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub version: u64,
    pub tasks: Vec<CrewTaskView>,
    pub review_passed: bool,
    pub rendered_path: Option<String>,
    /// "uploading", "done" or "failed".
    pub publish_status: Option<String>,
    pub publish_url: Option<String>,
    pub publish_error: Option<String>,
}

impl VideoJobView {
    pub fn from_job(j: &VideoJob, at: i64) -> VideoJobView {
        let status = job_status(j);
        VideoJobView {
            id: j.id.clone(),
            prompt: j.prompt.clone(),
            aspect: j.aspect.clone(),
            clip_count: j.clips.len() as u32,
            active: !matches!(status.as_str(), "cancelled" | "published"),
            status,
            created_by: j.created_by.clone(),
            created_at: j.created_at,
            updated_at: j.updated_at,
            version: j.version,
            tasks: j
                .tasks
                .iter()
                .map(|t| {
                    let stale = t.status == "claimed" && t.claimed_at.is_some_and(|c| at - c >= STALE_CLAIM_S);
                    CrewTaskView {
                        role: t.role.clone(),
                        status: if stale { "stale".into() } else { t.status.clone() },
                        agent: t.agent.clone(),
                    }
                })
                .collect(),
            review_passed: j.review_passed(),
            rendered_path: j.rendered.as_ref().map(|r| r.path.clone()),
            publish_status: j.publish.as_ref().map(|p| p.status.clone()),
            publish_url: j.publish.as_ref().and_then(|p| p.url.clone()),
            publish_error: j.publish.as_ref().and_then(|p| p.error.clone()),
        }
    }
}

/// Where a job stands, one of: "cancelled", "published", "uploading", "upload failed", "rendered"
/// (the current plan is rendered), "plan ready" (the editor made a plan), "working" (an agent claimed
/// or finished a task) or "waiting" (no agent has started).
pub fn job_status(j: &VideoJob) -> String {
    if j.is_cancelled() {
        return "cancelled".into();
    }
    match j.publish.as_ref().map(|p| p.status.as_str()) {
        Some("done") => return "published".into(),
        Some("uploading") => return "uploading".into(),
        Some("failed") => return "upload failed".into(),
        _ => {}
    }
    let plan = j.editor_plan();
    if let (Some(r), Some(p)) = (&j.rendered, &plan) {
        if &r.plan == p {
            return "rendered".into();
        }
    }
    if plan.is_some() {
        return "plan ready".into();
    }
    if j.tasks.iter().any(|t| t.status != "open") {
        return "working".into();
    }
    "waiting".into()
}

/// The newest `limit` video jobs, for the Agents screen.
#[uniffi::export]
pub fn list_video_jobs(limit: u32) -> Result<Vec<VideoJobView>> {
    let at = now();
    Ok(Board::app().list_recent_jobs(limit.max(1) as usize)?.iter().map(|j| VideoJobView::from_job(j, at)).collect())
}

/// A job as JSON for agents, with the stale-claim rule spelled out.
pub fn job_json(j: &VideoJob) -> Value {
    let mut v = serde_json::to_value(j).unwrap_or(Value::Null);
    if let Some(o) = v.as_object_mut() {
        o.insert("claim_stale_after_s".into(), json!(STALE_CLAIM_S));
        o.insert("review_passed".into(), json!(j.review_passed()));
    }
    v
}
