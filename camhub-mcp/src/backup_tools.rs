//! Backup tools: list_destinations, backup_status, start_backup, backup_progress, cancel_backup
//! and delete_from_camera. A backup runs in a background thread of this process (one job at a
//! time); deleting from the camera only records a request the owner approves in the Kshan app.

use camhub_core::agentlink;
use camhub_core::harness;
use camhub_core::backup::{BackupEvent, BackupManager, BackupObserver, BackupPhase, BackupReport, DestinationKind};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

/// Progress of one background job, filled by its observer.
#[derive(Default)]
struct JobState {
    /// Last clip-level phase per clip path.
    clip_phase: BTreeMap<String, BackupPhase>,
    clip_count: u32,
    current_clip: Option<String>,
    /// destination id -> (name, clip, phase, bytes_done, bytes_total, bytes_per_sec)
    dests: BTreeMap<String, (String, String, BackupPhase, u64, u64, u64)>,
    finished: Option<Result<BackupReport, String>>,
}

struct Job {
    id: String,
    cancel: AtomicBool,
    state: Mutex<JobState>,
}

impl BackupObserver for Job {
    fn event(&self, e: BackupEvent) {
        let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        s.clip_count = e.clip_count;
        match &e.destination_id {
            None => {
                if matches!(e.phase, BackupPhase::Reading) {
                    s.current_clip = Some(e.clip_path.clone());
                }
                s.clip_phase.insert(e.clip_path.clone(), e.phase.clone());
            }
            Some(id) => {
                let name = e.destination_name.clone().unwrap_or_default();
                s.dests.insert(id.clone(), (name, e.clip_path.clone(), e.phase, e.bytes_done, e.bytes_total, e.bytes_per_sec));
            }
        }
    }
    fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
    fn is_paused(&self) -> bool {
        false
    }
}

struct Running {
    job: Arc<Job>,
    thread: Option<std::thread::JoinHandle<()>>,
}

fn jobs() -> &'static Mutex<Vec<Running>> {
    static J: OnceLock<Mutex<Vec<Running>>> = OnceLock::new();
    J.get_or_init(Default::default)
}

fn phase_name(p: &BackupPhase) -> &'static str {
    match p {
        BackupPhase::Queued => "queued",
        BackupPhase::Reading => "reading",
        BackupPhase::Copying => "copying",
        BackupPhase::Verifying => "verifying",
        BackupPhase::Done => "done",
        BackupPhase::Skipped => "skipped",
        BackupPhase::Failed => "failed",
    }
}

fn report_json(r: &BackupReport) -> Value {
    json!({
        "copied": r.copied, "skipped": r.skipped, "failed": r.failed, "cancelled": r.cancelled,
        "errors": r.errors,
        "pending_by_destination": r.pending_by_destination.iter().map(|p| json!({
            "destination_id": p.destination_id, "destination_name": p.destination_name,
            "count": p.count, "reachable": p.reachable })).collect::<Vec<_>>(),
    })
}

/// Optional list of strings under `key`.
pub fn str_list(args: &Value, key: &str) -> Result<Option<Vec<String>>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(a)) => a
            .iter()
            .map(|v| v.as_str().map(String::from).ok_or_else(|| format!("{key} must be a list of strings")))
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
        _ => Err(format!("{key} must be a list of strings")),
    }
}

/// Destinations without secrets, user names or keys.
pub fn list_destinations() -> Result<String, String> {
    let all = BackupManager::system().list_destinations_with_space().map_err(|e| e.to_string())?;
    let out: Vec<Value> = all
        .iter()
        .map(|s| {
            let d = &s.destination;
            let kind = match &d.kind {
                DestinationKind::Folder { .. } => "folder",
                DestinationKind::Smb { .. } => "smb",
                DestinationKind::S3 { .. } => "s3",
            };
            json!({ "id": d.id, "name": d.name, "kind": kind, "enabled": d.enabled,
                "reachable": s.reachable, "free_bytes": s.free_bytes, "last_backup_unix": s.last_backup_unix })
        })
        .collect();
    Ok(Value::Array(out).to_string())
}

pub fn backup_status(args: &Value) -> Result<String, String> {
    let paths = str_list(args, "paths")?;
    let cam = agentlink::camera().map_err(|e| e.to_string())?;
    let st = BackupManager::system().clip_backup_status(cam.as_ref(), paths.as_deref()).map_err(|e| e.to_string())?;
    let out: Vec<Value> = st
        .iter()
        .map(|c| json!({ "path": c.path, "name": c.name, "size_bytes": c.size_bytes,
            "verified_destination_ids": c.verified_destination_ids, "missing_destination_ids": c.missing_destination_ids }))
        .collect();
    Ok(Value::Array(out).to_string())
}

/// Starts a backup for `caller`. The owner's rules can narrow the destinations (when the agent
/// names none, only the allowed ones are used) and cap the bytes per day.
pub fn start_backup(caller: &str, args: &Value) -> Result<String, String> {
    let paths = str_list(args, "paths")?;
    let mut ids = str_list(args, "destination_ids")?;
    if ids.is_none() {
        if let Some(allowed) = harness::allowed_destinations(caller) {
            if allowed.is_empty() {
                return Err("Not allowed: the owner's rules allow no backup destinations for this agent.".into());
            }
            ids = Some(allowed);
        }
    }
    let mut all = jobs().lock().unwrap_or_else(|e| e.into_inner());
    if all.iter().any(|r| r.job.state.lock().map(|s| s.finished.is_none()).unwrap_or(false)) {
        return Err("a backup job is already running; check it with backup_progress or stop it with cancel_backup".into());
    }
    let m = BackupManager::system();
    if m.is_running() {
        return Err("a backup is already running".into());
    }
    let cam = agentlink::camera().map_err(|e| e.to_string())?;
    // Refuse at once (not in the job) when space is short or an id is unknown.
    let plan = m.backup_plan_to(cam.as_ref(), paths.clone(), ids.clone()).map_err(|e| e.to_string())?;
    if !plan.ok {
        return Err(plan.message);
    }
    if let Some(msg) = harness::over_daily_limit(caller, plan.bytes_needed) {
        return Err(msg);
    }
    harness::add_usage(caller, plan.bytes_needed);
    let id = format!("backup-{}-{}", chrono_now(), rand_hex());
    let job = Arc::new(Job { id: id.clone(), cancel: AtomicBool::new(false), state: Mutex::new(JobState::default()) });
    let j2 = job.clone();
    let thread = std::thread::Builder::new()
        .name("kshan-mcp-backup".into())
        .spawn(move || {
            let r = BackupManager::system().run_backup_to(cam.as_ref(), paths, ids, j2.as_ref()).map_err(|e| e.to_string());
            j2.state.lock().unwrap_or_else(|e| e.into_inner()).finished = Some(r);
        })
        .map_err(|e| e.to_string())?;
    all.retain(|r| r.job.state.lock().map(|s| s.finished.is_none()).unwrap_or(false));
    all.push(Running { job, thread: Some(thread) });
    Ok(json!({ "job_id": id, "clips_to_copy": plan.clip_count, "bytes_needed": plan.bytes_needed,
        "message": "Backup started; poll backup_progress with this job_id." }).to_string())
}

fn find(id: &str) -> Result<Arc<Job>, String> {
    jobs()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|r| r.job.id == id)
        .map(|r| r.job.clone())
        .ok_or_else(|| format!("no backup job {id} in this session"))
}

pub fn backup_progress(args: &Value) -> Result<String, String> {
    let id = args.get("job_id").and_then(|v| v.as_str()).ok_or("job_id is required")?;
    let job = find(id)?;
    let s = job.state.lock().unwrap_or_else(|e| e.into_inner());
    let mut counts: BTreeMap<&str, u32> = BTreeMap::new();
    for p in s.clip_phase.values() {
        *counts.entry(phase_name(p)).or_default() += 1;
    }
    let dests: Vec<Value> = s
        .dests
        .iter()
        .map(|(id, (name, clip, phase, done, total, bps))| json!({ "destination_id": id, "destination_name": name,
            "clip_path": clip, "phase": phase_name(phase), "bytes_done": done, "bytes_total": total, "bytes_per_sec": bps }))
        .collect();
    let (state, report, error) = match &s.finished {
        None => (if job.cancel.load(Ordering::SeqCst) { "cancelling" } else { "running" }, Value::Null, Value::Null),
        Some(Ok(r)) => (if r.cancelled { "cancelled" } else { "finished" }, report_json(r), Value::Null),
        Some(Err(e)) => ("failed", Value::Null, json!(e)),
    };
    Ok(json!({ "job_id": id, "state": state, "clip_count": s.clip_count, "clips_by_phase": counts,
        "current_clip": s.current_clip, "destinations": dests, "report": report, "error": error }).to_string())
}

pub fn cancel_backup(args: &Value) -> Result<String, String> {
    let id = args.get("job_id").and_then(|v| v.as_str()).ok_or("job_id is required")?;
    let job = find(id)?;
    if job.state.lock().unwrap_or_else(|e| e.into_inner()).finished.is_some() {
        return Ok(json!({ "job_id": id, "state": "already finished" }).to_string());
    }
    job.cancel.store(true, Ordering::SeqCst);
    Ok(json!({ "job_id": id, "state": "cancelling", "message": "No partial file is left under a clip's name." }).to_string())
}

/// Records a delete request; the owner approves or denies it in Kshan. Nothing is deleted here.
pub fn delete_from_camera(caller: &str, args: &Value) -> Result<String, String> {
    let paths = str_list(args, "paths")?.filter(|p| !p.is_empty()).ok_or("paths is required (a non-empty list)")?;
    let cam = agentlink::camera().map_err(|e| e.to_string())?;
    let (req, rejected) =
        BackupManager::system().request_delete(cam.as_ref(), caller, &paths).map_err(|e| e.to_string())?;
    Ok(json!({ "request_id": req.id, "status": req.status, "accepted": req.paths, "total_bytes": req.total_bytes,
        "rejected_without_verified_copy": rejected,
        "message": "Delete request sent to Kshan. Nothing is deleted until the owner approves it in the app; each clip is checked again for a verified copy then." }).to_string())
}

/// The owner's rules allow deleting without asking: records the request and approves it at once.
/// Each clip is deleted only when it still has a checked backup copy (never weakened by rules).
pub fn delete_from_camera_now(caller: &str, args: &Value) -> Result<String, String> {
    let paths = str_list(args, "paths")?.filter(|p| !p.is_empty()).ok_or("paths is required (a non-empty list)")?;
    let cam = agentlink::camera().map_err(|e| e.to_string())?;
    let m = BackupManager::system();
    let (req, rejected) = m.request_delete(cam.as_ref(), caller, &paths).map_err(|e| e.to_string())?;
    let rep = m.approve_delete_request(cam.as_ref(), req.id).map_err(|e| e.to_string())?;
    Ok(json!({ "request_id": req.id, "status": "approved", "deleted": rep.deleted, "skipped": rep.skipped, "errors": rep.errors,
        "rejected_without_verified_copy": rejected,
        "message": "The owner's rules allow this. Only clips with a checked backup copy were deleted." }).to_string())
}

/// Cancels a running job and waits for it (stdin closed: the client went away).
pub fn shutdown() {
    let running: Vec<Running> = std::mem::take(&mut *jobs().lock().unwrap_or_else(|e| e.into_inner()));
    for mut r in running {
        r.job.cancel.store(true, Ordering::SeqCst);
        if let Some(t) = r.thread.take() {
            let _ = t.join();
        }
    }
}

fn chrono_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn rand_hex() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    format!("{:08x}", h.finish() as u32)
}
