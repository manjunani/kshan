//! Shared types used by several modules.

/// Progress reporting from long jobs (download, backup, upload) back to Swift.
/// Swift implements this; Rust calls it from worker threads.
#[uniffi::export(with_foreign)]
pub trait ProgressSink: Send + Sync {
    /// `done` and `total` are bytes (or items when the job counts items). `label` says what is running.
    fn progress(&self, label: String, done: u64, total: u64);
    /// Rust polls this between chunks; returning true stops the job cleanly.
    fn is_cancelled(&self) -> bool;
}

/// A sink that ignores progress, for tests and internal use.
pub struct NoProgress;
impl ProgressSink for NoProgress {
    fn progress(&self, _label: String, _done: u64, _total: u64) {}
    fn is_cancelled(&self) -> bool {
        false
    }
}

/// Folder for app data: ~/Library/Application Support/Kshan (override with CAMHUB_DATA_DIR for tests).
pub fn data_dir() -> std::path::PathBuf {
    if let Ok(d) = std::env::var("CAMHUB_DATA_DIR") {
        return std::path::PathBuf::from(d);
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    let base = std::path::PathBuf::from(home).join("Library/Application Support");
    let dir = base.join("Kshan");
    // One-time move from the working name CamHub.
    let old = base.join("CamHub");
    if !dir.exists() && old.exists() {
        let _ = std::fs::rename(&old, &dir);
    }
    dir
}
