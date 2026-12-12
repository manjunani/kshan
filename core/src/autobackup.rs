//! Auto-backup when a camera connects (R-068).
//!
//! Setting `auto_backup` (default false) lives in `data_dir()/autobackup.json`. When it is on,
//! `auto_backup_on_connect` runs one backup per connection: the app passes a connection id (for
//! example the camera serial plus the time it connected) and a second call with the same id does
//! nothing. The free-space plan (R-034) runs first; when it is not ok the run is skipped and the
//! reason logged.

use crate::backup::{BackupManager, BackupReport, BackupSource};
use crate::camera::Camera;
use crate::common::{data_dir, ProgressSink};
use crate::error::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

const FILE: &str = "autobackup.json";

#[derive(Debug, Default, Serialize, Deserialize)]
struct Settings {
    #[serde(default)]
    auto_backup: bool,
}

fn settings_path(dir: &Path) -> PathBuf {
    dir.join(FILE)
}

/// Reads the setting from `dir/autobackup.json`; a missing or broken file means off.
pub fn enabled_in(dir: &Path) -> bool {
    std::fs::read(settings_path(dir))
        .ok()
        .and_then(|b| serde_json::from_slice::<Settings>(&b).ok())
        .map(|s| s.auto_backup)
        .unwrap_or(false)
}

/// Writes the setting to `dir/autobackup.json` (temp file then rename).
pub fn set_enabled_in(dir: &Path, enabled: bool) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("{FILE}.tmp"));
    std::fs::write(&tmp, serde_json::to_vec_pretty(&Settings { auto_backup: enabled })?)?;
    std::fs::rename(&tmp, settings_path(dir))?;
    Ok(())
}

/// Connection ids that already had their auto-backup, per data folder.
fn seen() -> &'static Mutex<HashSet<String>> {
    static SEEN: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    SEEN.get_or_init(Default::default)
}

/// Runs one auto-backup for `connection_id` with `manager` (settings read from its data folder).
/// Returns None when the setting is off, the id already ran, the space plan is not ok, or the
/// backup failed to start (each logged).
pub fn auto_backup_with(
    manager: &BackupManager,
    source: &dyn BackupSource,
    connection_id: &str,
    sink: Arc<dyn ProgressSink>,
) -> Option<BackupReport> {
    let dir = manager.data_dir();
    if !enabled_in(dir) {
        return None;
    }
    let key = format!("{}\u{1f}{connection_id}", dir.display());
    if !seen().lock().unwrap_or_else(|e| e.into_inner()).insert(key) {
        log::info!("auto-backup: already ran for connection {connection_id}");
        return None;
    }
    match manager.backup_plan(source, None) {
        Ok(plan) if !plan.ok => {
            log::warn!("auto-backup skipped for {connection_id}: {}", plan.message);
            return None;
        }
        Ok(plan) if plan.clip_count == 0 => {
            log::info!("auto-backup for {connection_id}: nothing new to copy");
        }
        Ok(_) => {}
        Err(e) => {
            log::warn!("auto-backup skipped for {connection_id}: cannot plan ({e})");
            return None;
        }
    }
    match manager.run_backup(source, sink) {
        Ok(r) => {
            log::info!(
                "auto-backup for {connection_id}: {} copied, {} skipped, {} failed",
                r.copied, r.skipped, r.failed
            );
            Some(r)
        }
        Err(e) => {
            log::warn!("auto-backup for {connection_id} failed: {e}");
            None
        }
    }
}

// ---- UniFFI exports ----

/// Whether a backup starts by itself when a camera connects (default off).
#[uniffi::export]
pub fn auto_backup_enabled() -> bool {
    enabled_in(&data_dir())
}

#[uniffi::export]
pub fn set_auto_backup_enabled(enabled: bool) -> Result<()> {
    set_enabled_in(&data_dir(), enabled)
}

/// Call when a camera connects. Runs at most once per `connection_id`; None when the setting is
/// off, it already ran, or the destinations are short of space (see the log for the reason).
#[uniffi::export]
pub fn auto_backup_on_connect(
    camera: Arc<Camera>,
    connection_id: String,
    sink: Arc<dyn ProgressSink>,
) -> Option<BackupReport> {
    auto_backup_with(&BackupManager::system(), camera.as_ref(), &connection_id, sink)
}
