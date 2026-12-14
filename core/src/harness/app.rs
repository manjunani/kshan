//! The real work behind recipe steps, inside the app process.

use super::recipes::{BackupDone, RecipeActions};
use crate::agentlink::{self, ApprovalOutcome};
use crate::backup::{BackupManager, NoObserver};
use crate::common::NoProgress;
use crate::crew::{self, Board};
use crate::error::{CamError, Result};
use std::path::Path;

/// How long a recipe waits for Approve or Deny.
pub const ASK_TIMEOUT_S: u64 = 120;

pub struct AppActions;

fn other(m: impl Into<String>) -> CamError {
    CamError::Other { msg: m.into() }
}

impl RecipeActions for AppActions {
    fn back_up(&self, destination_ids: Option<Vec<String>>, max_bytes: Option<u64>) -> Result<BackupDone> {
        let cam = agentlink::camera().map_err(|e| other(format!("no camera connected ({e})")))?;
        let m = BackupManager::system();
        if m.is_running() {
            return Err(other("a backup is already running"));
        }
        let plan = m.backup_plan_to(cam.as_ref(), None, destination_ids.clone())?;
        if !plan.ok {
            return Err(other(plan.message));
        }
        if plan.clip_count == 0 {
            return Ok(BackupDone { message: "Nothing new to back up.".into(), bytes: 0, clips: Vec::new() });
        }
        if let Some(max) = max_bytes {
            if plan.bytes_needed > max {
                return Err(other(format!(
                    "the daily limit leaves {:.1} GB but this backup needs {:.1} GB",
                    max as f64 / super::rules::GB,
                    plan.bytes_needed as f64 / super::rules::GB
                )));
            }
        }
        let started = chrono::Utc::now().timestamp();
        let r = m.run_backup_to(cam.as_ref(), None, destination_ids, &NoObserver)?;
        let mut clips: Vec<String> = m
            .local_backups()
            .unwrap_or_default()
            .into_iter()
            .filter(|b| b.verified_at >= started)
            .map(|b| b.local_file)
            .collect();
        clips.dedup();
        let mut msg = format!("Backed up {} copies ({:.1} GB).", r.copied, plan.bytes_needed as f64 / super::rules::GB);
        if r.failed > 0 {
            msg.push_str(&format!(" {} failed.", r.failed));
        }
        Ok(BackupDone { message: msg, bytes: plan.bytes_needed, clips })
    }

    fn find_highlights(&self, clips: &[String]) -> Result<String> {
        let mut found = 0usize;
        let mut looked = 0usize;
        for c in clips {
            if let Ok(h) = crate::highlights::find_highlights_path(Path::new(c), None, None, &NoProgress) {
                found += h.len();
                looked += 1;
            }
        }
        if looked == 0 {
            return Err(other("could not read any of the clips"));
        }
        Ok(format!("Found {found} good moments in {looked} clips."))
    }

    fn start_video_job(&self, caller: &str, prompt: &str, aspect: &str, clips: &[String]) -> Result<String> {
        let clips: Vec<String> = clips.iter().take(crew::MAX_CLIPS).cloned().collect();
        let job = Board::app().start_job_by(prompt, &clips, Some(aspect), Some(caller))?;
        if crate::claude::api_key().is_err() {
            return Ok(format!("Started video job {}; it waits for a connected agent.", job.id));
        }
        match crate::crew_app::run_builtin_crew(job.id.clone(), std::sync::Arc::new(NoProgress)) {
            Ok(s) => Ok(format!("Started video job {}. {s}", job.id)),
            Err(e) => Ok(format!("Started video job {}; the built-in crew stopped: {e}", job.id)),
        }
    }

    fn notify(&self, title: &str, body: &str) {
        super::notify(title, body);
    }

    fn not_backed_up(&self) -> Result<Option<(u32, u64)>> {
        let Ok(cam) = agentlink::camera() else { return Ok(None) };
        let Ok(st) = BackupManager::system().clip_backup_status(cam.as_ref(), None) else { return Ok(None) };
        let missing: Vec<_> = st.iter().filter(|c| c.verified_destination_ids.is_empty()).collect();
        Ok(Some((missing.len() as u32, missing.iter().map(|c| c.size_bytes).sum())))
    }

    fn deletable(&self) -> Result<Option<(u32, u64)>> {
        let Ok(cam) = agentlink::camera() else { return Ok(None) };
        let Ok(clips) = cam.media_list() else { return Ok(None) };
        let ok = BackupManager::system().deletable_clips(&clips, None)?;
        let bytes = clips.iter().filter(|c| ok.contains(&c.path)).map(|c| c.size_bytes).sum();
        Ok(Some((ok.len() as u32, bytes)))
    }

    fn new_clips_on_camera(&self) -> Result<u32> {
        Ok(self.not_backed_up()?.map(|(n, _)| n).unwrap_or(0))
    }

    fn recent_local_clips(&self, n: usize) -> Vec<String> {
        let mut all = BackupManager::system().local_backups().unwrap_or_default();
        all.sort_by(|a, b| b.verified_at.cmp(&a.verified_at));
        let mut out: Vec<String> = Vec::new();
        for b in all {
            if out.len() >= n {
                break;
            }
            if !out.contains(&b.local_file) {
                out.push(b.local_file);
            }
        }
        out
    }

    fn source_ids(&self) -> Vec<String> {
        crate::sources::list_sources().unwrap_or_default().into_iter().map(|s| s.id).collect()
    }

    fn source_clips(&self, id: &str) -> Vec<String> {
        crate::sources::source_clips(id.to_string())
            .unwrap_or_default()
            .into_iter()
            .filter(|c| matches!(c.kind, crate::camera::MediaKind::Video))
            .map(|c| c.path).take(crew::MAX_CLIPS).collect()
    }

    fn finished_job_ids(&self) -> Vec<String> {
        Board::app()
            .list_recent_jobs(100)
            .unwrap_or_default()
            .iter()
            .filter(|j| matches!(crew::job_status(j).as_str(), "rendered" | "published"))
            .map(|j| j.id.clone())
            .collect()
    }

    fn ask(&self, caller: &str, tool: &str, summary: &str) -> bool {
        matches!(agentlink::ask_owner(caller, tool, summary, ASK_TIMEOUT_S), Ok(ApprovalOutcome::Approved))
    }
}
