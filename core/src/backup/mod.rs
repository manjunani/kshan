//! Backup of camera clips to one or more destinations.
//!
//! # Exported API (UniFFI free functions, all blocking: call them off the main thread)
//!
//! Destinations:
//! - `list_destinations() -> [Destination]`
//! - `list_destinations_with_space() -> [DestinationStatus]` reachability, free space and last
//!   backup time; never mounts an SMB share (unmounted shares and S3 report `reachable: None`)
//! - `add_folder_destination(name, path) -> Destination`
//! - `add_smb_destination(name, url, username, password) -> Destination` (url: smb://host/share/sub)
//! - `add_s3_destination(name, endpoint, bucket, region, prefix, access_key_id, secret_key) -> Destination`
//! - `set_destination_enabled(id, enabled)`, `remove_destination(id)`
//! - `test_destination(id) -> TestResult` (writes, reads back and deletes "camhub-test-<random>.txt")
//!
//! Runs (`paths` None = every clip on the camera; `destination_ids` None = every enabled
//! destination, a listed destination runs even when disabled):
//! - `backup_plan_to(camera, paths, destination_ids) -> BackupPlan` free-space check
//! - `run_backup_to(camera, paths, destination_ids, observer) -> BackupReport`; refuses with
//!   `CamError::Destination` when the plan is not ok or another backup is running
//! - `BackupObserver` (Swift implements it): `event(BackupEvent)`, `is_cancelled()`, `is_paused()`.
//!   Byte progress is throttled to about 5 events a second per clip and destination.
//! - Older wrappers kept for the app: `run_backup(camera, sink)`, `run_backup_selected(camera,
//!   paths, sink)`, `backup_plan(camera, paths)` (all enabled destinations, `ProgressSink` labels
//!   "Reading <clip>", "Copying <clip> to <dest>", "Verifying <clip> on <dest>", "Backing up clips";
//!   when an interrupted copy is picked up: "Checking the part already copied of <clip>",
//!   "Resuming at <size> of <clip>").
//! - Folder/SMB copies interrupted by a quit, crash or pulled cable leave "<clip>.part" plus a
//!   sidecar ".<clip>.part.kshan"; the next run resumes them (HTTP Range from the camera) and
//!   removes leftovers it cannot use (`BackupReport.resumed_bytes`, `freed_bytes`).
//!
//! Copies and deleting from the camera:
//! - `clip_copies(paths) -> [ClipCopies]`, `has_verified_copy(path) -> bool`
//! - `clip_backup_status(camera, paths) -> [ClipBackupStatus]` verified and missing destinations
//! - `deletable_clips(clips, destination_ids) -> [path]` clips safe to delete from the camera
//! - `delete_clips(camera, paths, require_verified) -> DeleteReport`
//! - `pending_delete_requests()`, `approve_delete_request(camera, id)`, `deny_delete_request(id)`:
//!   delete requests made by agents (MCP `delete_from_camera`) wait for the owner here
//! - `local_backups() -> [LocalBackup]` verified copies readable on this Mac
//!
//! SD cards, drone cards and folders (saved sources, no camera needed; see `source.rs` for the
//! index key `<source name>/<path inside it>` and the destination layout):
//! - `source_backup_items(source_id) -> [MediaItem]` (path = absolute file path)
//! - `backup_plan_source(source_id, paths, destination_ids) -> BackupPlan`
//! - `run_backup_source(source_id, paths, destination_ids, observer) -> BackupReport`
//! - `source_backup_status(source_id) -> [ClipBackupStatus]`
//! - `delete_source_files(source_id, paths, require_verified) -> DeleteReport` moves files to the
//!   Trash, only those with a checked copy on every switched-on destination when required
//!
//! Storage: `data_dir()/destinations.json` holds names, kinds, paths and Keychain account ids only
//!; secrets live in the Keychain under service "io.github.manjunani.kshan", account "dest:<id>".
//! `data_dir()/backup.db` (SQLite, WAL) holds verified copies, pending S3 multipart uploads and
//! delete requests.
//!
//! How a run works (see `engine.rs`): each clip is read once from the camera and streamed to every
//! chosen destination that lacks a verified copy, at the same time, through bounded channels of
//! 4 MiB chunks; nothing is staged on the Mac. A copy counts only after its size and SHA-256 read
//! back equal the stream's. Reader and writer threads run at utility QoS. One run at a time per
//! data folder (the app has one).
//!
//! Rust callers (and tests) can use [`BackupManager`] directly with their own data folder and
//! [`SecretStore`], and any [`BackupSource`] in place of the camera.

mod destination;
mod engine;
mod folder;
mod index;
mod s3;
pub mod smb;
mod source;
mod space;

pub use destination::{KeychainStore, MemoryStore, SecretStore};
pub use engine::{ChunkHook, ChunkStats, CHANNEL_CAP, CHUNK, PROGRESS_INTERVAL};
pub use source::{diskutil_volume_uuid, key_base, move_to_trash, trash_dir_for, FolderSource};
pub use space::{human_bytes, BackupPlan, DestinationSpace, FreeSpaceProbe, StatvfsProbe, HEADROOM_BYTES};

use crate::camera::{Camera, MediaItem};
use crate::common::{data_dir, ProgressSink};
use crate::error::{CamError, Result};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// Clips larger than this are uploaded to S3 with multipart upload; smaller ones are buffered in
/// memory for one PUT, so this is also the most one S3 destination holds besides one part.
pub const MULTIPART_THRESHOLD: u64 = 16 * 1024 * 1024;
/// Multipart part size.
pub const PART_SIZE: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, uniffi::Enum)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum DestinationKind {
    Folder { path: String },
    Smb { url: String, username: String },
    S3 { endpoint: String, bucket: String, region: String, prefix: String, access_key_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, uniffi::Record)]
pub struct Destination {
    pub id: String,
    pub name: String,
    pub kind: DestinationKind,
    pub enabled: bool,
    /// Keychain account of the password or secret key ("dest:<id>"), None for folders.
    pub keychain_account: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct TestResult {
    pub ok: bool,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PendingCount {
    pub destination_id: String,
    pub destination_name: String,
    /// Clips on the camera that still lack a verified copy on this destination.
    pub count: u32,
    /// False when the destination could not be reached during this run.
    pub reachable: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct BackupReport {
    /// Verified copies written in this run (one per clip and destination).
    pub copied: u32,
    /// Clips that already had a verified copy on every reachable destination.
    pub skipped: u32,
    /// Copies that failed (fetch, write or verification error).
    pub failed: u32,
    /// One entry per enabled destination; count 0 means fully backed up.
    pub pending_by_destination: Vec<PendingCount>,
    pub errors: Vec<String>,
    /// True when the sink asked to stop; no partial file is left under a final name.
    pub cancelled: bool,
    /// Bytes of interrupted copies picked up where they stopped instead of read again.
    pub resumed_bytes: u64,
    /// Bytes of leftover half-copies (".part" files) removed from folder destinations.
    pub freed_bytes: u64,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct ClipCopies {
    pub path: String,
    pub verified_destination_ids: Vec<String>,
}

/// A verified copy that can be played from this Mac without the camera.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LocalBackup {
    pub clip_path: String,
    pub destination_id: String,
    pub destination_name: String,
    /// Absolute path of the copy; it exists on disk.
    pub local_file: String,
    pub size_bytes: u64,
    /// Unix seconds.
    pub verified_at: i64,
}

/// Where clips come from. `Camera` implements it; tests use a fake.
pub trait BackupSource: Send + Sync {
    fn list(&self) -> Result<Vec<MediaItem>>;
    /// Opens the clip at `path` as a byte stream (read once per backup, from one thread).
    fn open(&self, path: &str) -> Result<Box<dyn Read + Send>>;
    /// Opens the clip from byte `offset` (used to resume an interrupted copy). Returns the stream
    /// and the offset it really starts at: 0 when the source cannot skip ahead (the default).
    fn open_at(&self, path: &str, offset: u64) -> Result<(Box<dyn Read + Send>, u64)> {
        let _ = offset;
        Ok((self.open(path)?, 0))
    }
    /// Deletes the clip from the source.
    fn delete(&self, path: &str) -> Result<()>;
}

impl BackupSource for Camera {
    fn list(&self) -> Result<Vec<MediaItem>> {
        self.media_list()
    }
    fn open(&self, path: &str) -> Result<Box<dyn Read + Send>> {
        Ok(Box::new(self.open_file(path)?.0))
    }
    fn open_at(&self, path: &str, offset: u64) -> Result<(Box<dyn Read + Send>, u64)> {
        let (r, at) = self.open_file_at(path, offset)?;
        Ok((Box::new(r), at))
    }
    fn delete(&self, path: &str) -> Result<()> {
        Camera::delete(self, path.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum BackupPhase {
    /// Listed at the start of a run (clip level).
    Queued,
    /// Bytes read from the camera (clip level).
    Reading,
    /// Bytes written to a destination.
    Copying,
    /// Bytes read back from a destination.
    Verifying,
    /// Verified (per destination), or every copy of the clip verified (clip level).
    Done,
    /// Already backed up on every chosen reachable destination (clip level).
    Skipped,
    /// See `message`.
    Failed,
}

/// One progress event of a run.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct BackupEvent {
    pub clip_path: String,
    pub clip_name: String,
    /// None for clip-level events.
    pub destination_id: Option<String>,
    pub destination_name: Option<String>,
    pub phase: BackupPhase,
    pub bytes_done: u64,
    pub bytes_total: u64,
    /// Average speed of this stream so far.
    pub bytes_per_sec: u64,
    pub message: Option<String>,
    /// 0-based position of the clip in this run.
    pub clip_index: u32,
    pub clip_count: u32,
}

/// Receives events of a run and controls it. Swift implements this; Rust calls it from several
/// threads at once. While `is_paused` is true the run sleeps in 200 ms steps.
#[uniffi::export(with_foreign)]
pub trait BackupObserver: Send + Sync {
    fn event(&self, e: BackupEvent);
    fn is_cancelled(&self) -> bool;
    fn is_paused(&self) -> bool;
}

/// Adapts a [`ProgressSink`] (the older API) to [`BackupObserver`]; never pauses.
pub struct SinkObserver(pub Arc<dyn ProgressSink>);

impl BackupObserver for SinkObserver {
    fn event(&self, e: BackupEvent) {
        let dest = e.destination_name.clone().unwrap_or_default();
        match e.phase {
            BackupPhase::Reading => {
                // "Checking the part already copied" / "Resuming at 1.7 GB" when picking up a copy.
                let label = match &e.message {
                    Some(m) => format!("{m} of {}", e.clip_name),
                    None => format!("Reading {}", e.clip_name),
                };
                self.0.progress(label, e.bytes_done, e.bytes_total)
            }
            BackupPhase::Copying => {
                self.0.progress(format!("Copying {} to {dest}", e.clip_name), e.bytes_done, e.bytes_total)
            }
            BackupPhase::Verifying => {
                self.0.progress(format!("Verifying {} on {dest}", e.clip_name), e.bytes_done, e.bytes_total)
            }
            BackupPhase::Done | BackupPhase::Skipped | BackupPhase::Failed if e.destination_id.is_none() => {
                self.0.progress("Backing up clips".into(), e.clip_index as u64 + 1, e.clip_count as u64)
            }
            _ => {}
        }
    }
    fn is_cancelled(&self) -> bool {
        self.0.is_cancelled()
    }
    fn is_paused(&self) -> bool {
        false
    }
}

/// Observer that ignores events and never stops.
pub struct NoObserver;
impl BackupObserver for NoObserver {
    fn event(&self, _e: BackupEvent) {}
    fn is_cancelled(&self) -> bool {
        false
    }
    fn is_paused(&self) -> bool {
        false
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DeleteReport {
    /// Deleted from the camera.
    pub deleted: Vec<String>,
    /// Left on the camera because no verified copy matches (when required) or not on the camera.
    pub skipped: Vec<String>,
    /// "<path>: <error>" for deletes the camera refused.
    pub errors: Vec<String>,
}

/// An agent's request to delete clips from the camera; the owner approves or denies it in the app.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DeleteRequest {
    pub id: i64,
    /// Unix seconds.
    pub created_at: i64,
    /// The MCP client's self-reported name.
    pub caller: String,
    /// Clips with a verified copy when the request was made (checked again on approval).
    pub paths: Vec<String>,
    pub total_bytes: u64,
    /// "pending", "approved" or "denied".
    pub status: String,
    /// Result summary after approval.
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DestinationStatus {
    pub destination: Destination,
    /// Some(true/false) for folders and mounted SMB shares; None when not checked (S3, or an SMB
    /// share that is not mounted: checking would mean mounting it).
    pub reachable: Option<bool>,
    /// Free bytes for reachable folders and mounted shares.
    pub free_bytes: Option<u64>,
    /// Newest verified copy on it (unix seconds).
    pub last_backup_unix: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ClipBackupStatus {
    pub path: String,
    pub name: String,
    pub size_bytes: u64,
    /// Destinations (still configured) holding a verified copy of this size.
    pub verified_destination_ids: Vec<String>,
    /// Enabled destinations without one.
    pub missing_destination_ids: Vec<String>,
}

/// Data folders with a run in progress.
fn running() -> &'static Mutex<HashSet<PathBuf>> {
    static R: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
    R.get_or_init(Default::default)
}

/// Held while a run is in progress; released on drop.
struct RunGuard(PathBuf);

impl RunGuard {
    fn take(dir: &Path) -> Result<Self> {
        let mut set = running().lock().unwrap_or_else(|e| e.into_inner());
        if !set.insert(dir.to_path_buf()) {
            return Err(CamError::Destination { msg: "a backup is already running".into() });
        }
        Ok(Self(dir.to_path_buf()))
    }
}

impl Drop for RunGuard {
    fn drop(&mut self) {
        running().lock().unwrap_or_else(|e| e.into_inner()).remove(&self.0);
    }
}

/// Test hook called after a file is written to a folder/SMB destination, before verification:
/// (destination id, written file).
pub type WriteHook = Arc<dyn Fn(&str, &Path) + Send + Sync>;

/// The backup service: destinations config, secrets, index and engine.
pub struct BackupManager {
    dir: PathBuf,
    secrets: Arc<dyn SecretStore>,
    write_hook: Option<WriteHook>,
    chunk_hook: Option<ChunkHook>,
    multipart: (u64, u64),
    probe: Arc<dyn FreeSpaceProbe>,
    interval: Duration,
    stats: Arc<ChunkStats>,
}

impl BackupManager {
    pub fn new(dir: impl Into<PathBuf>, secrets: Arc<dyn SecretStore>) -> Self {
        Self {
            dir: dir.into(),
            secrets,
            write_hook: None,
            chunk_hook: None,
            multipart: (MULTIPART_THRESHOLD, PART_SIZE),
            probe: Arc::new(StatvfsProbe),
            interval: PROGRESS_INTERVAL,
            stats: Arc::new(ChunkStats::default()),
        }
    }

    /// The app's manager: `data_dir()` and the macOS Keychain.
    pub fn system() -> Self {
        Self::new(data_dir(), Arc::new(KeychainStore))
    }

    #[doc(hidden)]
    pub fn set_write_hook(&mut self, hook: Option<WriteHook>) {
        self.write_hook = hook;
    }

    /// Called by each writer after every chunk; an `Err` fails that destination. For tests.
    #[doc(hidden)]
    pub fn set_chunk_hook(&mut self, hook: Option<ChunkHook>) {
        self.chunk_hook = hook;
    }

    /// Minimum time between byte-progress events of one stream (default 200 ms). For tests.
    #[doc(hidden)]
    pub fn set_progress_interval(&mut self, interval: Duration) {
        self.interval = interval;
    }

    /// Chunk buffers alive at once, across runs of this manager. For tests.
    #[doc(hidden)]
    pub fn chunk_stats(&self) -> Arc<ChunkStats> {
        self.stats.clone()
    }

    /// True while a run of this data folder is in progress.
    pub fn is_running(&self) -> bool {
        running().lock().unwrap_or_else(|e| e.into_inner()).contains(&self.dir)
    }

    /// Overrides the S3 multipart threshold and part size (defaults 16 MiB and 16 MiB), for tests.
    #[doc(hidden)]
    pub fn set_multipart(&mut self, threshold: u64, part_size: u64) {
        self.multipart = (threshold, part_size.max(5 * 1024 * 1024));
    }

    /// Replaces the free-space probe (statvfs by default), for tests.
    pub fn set_free_space_probe(&mut self, probe: Arc<dyn FreeSpaceProbe>) {
        self.probe = probe;
    }

    pub fn data_dir(&self) -> &Path {
        &self.dir
    }

    fn config_path(&self) -> PathBuf {
        self.dir.join("destinations.json")
    }

    fn index_path(&self) -> PathBuf {
        self.dir.join("backup.db")
    }

    fn index(&self) -> Result<index::Index> {
        std::fs::create_dir_all(&self.dir)?;
        index::Index::open(&self.index_path())
    }

    pub fn list_destinations(&self) -> Result<Vec<Destination>> {
        destination::load(&self.config_path())
    }

    fn add(&self, name: String, kind: DestinationKind, secret: Option<String>) -> Result<Destination> {
        let name = name.trim().to_string();
        if name.is_empty() {
            return Err(CamError::Destination { msg: "name is empty".into() });
        }
        let id = destination::new_id();
        let keychain_account = secret.as_ref().map(|_| format!("dest:{id}"));
        if let (Some(acct), Some(s)) = (&keychain_account, &secret) {
            self.secrets.set(acct, s)?;
        }
        let dest = Destination { id, name, kind, enabled: true, keychain_account };
        let mut all = self.list_destinations()?;
        all.push(dest.clone());
        destination::save(&self.config_path(), &all)?;
        Ok(dest)
    }

    pub fn add_folder_destination(&self, name: String, path: String) -> Result<Destination> {
        if !Path::new(&path).is_absolute() {
            return Err(CamError::Destination { msg: format!("folder path must be absolute: {path}") });
        }
        self.add(name, DestinationKind::Folder { path }, None)
    }

    pub fn add_smb_destination(
        &self,
        name: String,
        url: String,
        username: String,
        password: String,
    ) -> Result<Destination> {
        smb::SmbUrl::parse(&url)?;
        self.add(name, DestinationKind::Smb { url, username }, Some(password))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_s3_destination(
        &self,
        name: String,
        endpoint: String,
        bucket: String,
        region: String,
        prefix: String,
        access_key_id: String,
        secret_key: String,
    ) -> Result<Destination> {
        url::Url::parse(&endpoint)
            .map_err(|e| CamError::Destination { msg: format!("bad endpoint {endpoint}: {e}") })?;
        if bucket.trim().is_empty() {
            return Err(CamError::Destination { msg: "bucket is empty".into() });
        }
        let region = if region.trim().is_empty() { "us-east-1".to_string() } else { region };
        let prefix = prefix.trim_matches('/').to_string();
        self.add(
            name,
            DestinationKind::S3 { endpoint, bucket, region, prefix, access_key_id },
            Some(secret_key),
        )
    }

    pub fn set_destination_enabled(&self, id: String, enabled: bool) -> Result<()> {
        let mut all = self.list_destinations()?;
        let d = all
            .iter_mut()
            .find(|d| d.id == id)
            .ok_or_else(|| CamError::Destination { msg: format!("no destination {id}") })?;
        d.enabled = enabled;
        destination::save(&self.config_path(), &all)
    }

    pub fn remove_destination(&self, id: String) -> Result<()> {
        let mut all = self.list_destinations()?;
        let before = all.len();
        let removed: Vec<Destination> = all.iter().filter(|d| d.id == id).cloned().collect();
        all.retain(|d| d.id != id);
        if all.len() == before {
            return Err(CamError::Destination { msg: format!("no destination {id}") });
        }
        destination::save(&self.config_path(), &all)?;
        for d in removed {
            if let Some(acct) = d.keychain_account {
                self.secrets.delete(&acct)?;
            }
        }
        self.index()?.remove_destination(&id)
    }

    fn find(&self, id: &str) -> Result<Destination> {
        self.list_destinations()?
            .into_iter()
            .find(|d| d.id == id)
            .ok_or_else(|| CamError::Destination { msg: format!("no destination {id}") })
    }

    /// Writes, reads back and deletes a small file. Never fails: errors go in the message.
    pub fn test_destination(&self, id: String) -> TestResult {
        let run = || -> Result<String> {
            let dest = self.find(&id)?;
            std::fs::create_dir_all(&self.dir)?;
            let store = engine::connect(&dest, self.secrets.as_ref(), None, self.multipart, &self.index_path())?;
            engine::test_store(store.as_ref())
        };
        match run() {
            Ok(name) => TestResult { ok: true, message: format!("OK: wrote, read back and deleted {name}") },
            Err(e) => TestResult { ok: false, message: e.to_string() },
        }
    }

    /// The destinations a run uses: `ids` in that order (even disabled ones; an unknown id is an
    /// error), or every enabled destination when None.
    fn chosen(&self, ids: Option<&[String]>) -> Result<Vec<Destination>> {
        let all = self.list_destinations()?;
        match ids {
            None => Ok(all.into_iter().filter(|d| d.enabled).collect()),
            Some(ids) => {
                let mut out: Vec<Destination> = Vec::new();
                for id in ids {
                    let d = all
                        .iter()
                        .find(|d| &d.id == id)
                        .ok_or_else(|| CamError::Destination { msg: format!("no destination {id}") })?;
                    if !out.iter().any(|o| o.id == d.id) {
                        out.push(d.clone());
                    }
                }
                Ok(out)
            }
        }
    }

    /// Bytes to copy against free space of each enabled destination. `paths`: only these clips
    /// (None: every clip on the camera). Never mounts an SMB share: an unmounted share is treated
    /// as offline here.
    pub fn backup_plan(&self, source: &dyn BackupSource, paths: Option<Vec<String>>) -> Result<BackupPlan> {
        self.backup_plan_to(source, paths, None)
    }

    /// Like `backup_plan` for the chosen destinations (None: every enabled one). Clips stream
    /// straight to the destinations, so no space on this Mac is needed.
    pub fn backup_plan_to(
        &self,
        source: &dyn BackupSource,
        paths: Option<Vec<String>>,
        destination_ids: Option<Vec<String>>,
    ) -> Result<BackupPlan> {
        self.plan(source, paths.as_deref(), destination_ids.as_deref(), false)
    }

    fn plan(&self, source: &dyn BackupSource, only: Option<&[String]>, ids: Option<&[String]>, mount: bool)
        -> Result<BackupPlan> {
        let dests = self.chosen(ids)?;
        let idx = self.index()?;
        let clips: Vec<MediaItem> = source
            .list()?
            .into_iter()
            .filter(|c| only.map(|p| p.contains(&c.path)).unwrap_or(true))
            .collect();

        let mut shortfalls = Vec::new();
        let mut needs_copy = vec![false; clips.len()];
        let mut spaces = Vec::with_capacity(dests.len());
        for d in &dests {
            let mut needed = 0u64;
            for (i, c) in clips.iter().enumerate() {
                if idx.verified_size(&c.path, &d.id)? != Some(c.size_bytes) {
                    needed += c.size_bytes;
                    needs_copy[i] = true;
                }
            }
            let (kind_label, root) = match &d.kind {
                DestinationKind::Folder { path } => ("Folder", Some(PathBuf::from(path))),
                DestinationKind::Smb { url, username } => {
                    let root = if mount {
                        let password = match &d.keychain_account {
                            Some(acct) => self.secrets.get(acct)?.unwrap_or_default(),
                            None => String::new(),
                        };
                        smb::mount(url, username, &password).ok()
                    } else {
                        smb::mounted_folder(url)
                    };
                    ("NAS", root)
                }
                DestinationKind::S3 { .. } => ("S3", None),
            };
            // A missing folder is an unplugged drive (offline, skipped by the run). An SMB
            // sub-folder may not exist yet: measure the nearest existing parent on the share.
            let measured = match (&d.kind, root.as_deref()) {
                (DestinationKind::Folder { .. }, Some(r)) if r.is_dir() => Some(r.to_path_buf()),
                (DestinationKind::Smb { .. }, Some(r)) => r.ancestors().find(|a| a.is_dir()).map(Path::to_path_buf),
                _ => None,
            };
            let free = measured.and_then(|r| self.probe.free_bytes(&r).ok());
            let ok = free.map(|f| space::fits(f, needed)).unwrap_or(true);
            if let (false, Some(f)) = (ok, free) {
                shortfalls.push(space::shortfall(&d.name, f, needed));
            }
            spaces.push(DestinationSpace {
                id: d.id.clone(),
                name: d.name.clone(),
                kind_label: kind_label.into(),
                free_bytes: free,
                needed_bytes: needed,
                ok,
            });
        }

        let to_copy: Vec<&MediaItem> = clips.iter().zip(&needs_copy).filter(|(_, n)| **n).map(|(c, _)| c).collect();
        let bytes_needed: u64 = to_copy.iter().map(|c| c.size_bytes).sum();

        let ok = shortfalls.is_empty();
        let message = if !ok {
            shortfalls.join(" ")
        } else if to_copy.is_empty() {
            "Nothing to copy: every clip is already backed up.".to_string()
        } else {
            format!("Enough space to back up {} clips ({}).", to_copy.len(), human_bytes(bytes_needed))
        };
        Ok(BackupPlan {
            clip_count: to_copy.len() as u32,
            bytes_needed,
            staging_free_bytes: 0,
            destinations: spaces,
            ok,
            message,
        })
    }

    /// Backs up `paths` (None: every clip) to the chosen destinations (None: every enabled one).
    /// Refuses with `CamError::Destination` when space is short or a backup is already running.
    pub fn run_backup_to(
        &self,
        source: &dyn BackupSource,
        paths: Option<Vec<String>>,
        destination_ids: Option<Vec<String>>,
        observer: &dyn BackupObserver,
    ) -> Result<BackupReport> {
        let _guard = RunGuard::take(&self.dir)?;
        // Version 1 staged clips here; leftovers are never used.
        let staging = self.dir.join("staging");
        if staging.exists() {
            let _ = std::fs::remove_dir_all(&staging);
        }
        let plan = self.plan(source, paths.as_deref(), destination_ids.as_deref(), true)?;
        if !plan.ok {
            return Err(CamError::Destination { msg: plan.message });
        }
        let dests = self.chosen(destination_ids.as_deref())?;
        let idx = self.index()?;
        let opts = engine::RunOpts {
            dests: &dests,
            secrets: self.secrets.as_ref(),
            hook: self.write_hook.clone(),
            chunk_hook: self.chunk_hook.clone(),
            multipart: self.multipart,
            index_path: self.index_path(),
            interval: self.interval,
            stats: self.stats.clone(),
        };
        engine::run(&opts, &idx, source, paths.as_deref(), observer)
    }

    /// Backs up every clip to every enabled destination; refuses when space is short.
    pub fn run_backup(&self, source: &dyn BackupSource, sink: Arc<dyn ProgressSink>) -> Result<BackupReport> {
        self.run_backup_to(source, None, None, &SinkObserver(sink))
    }

    /// Backs up only `paths`; same checks as `run_backup`.
    pub fn run_backup_selected(&self, source: &dyn BackupSource, paths: Vec<String>, sink: Arc<dyn ProgressSink>)
        -> Result<BackupReport> {
        self.run_backup_to(source, Some(paths), None, &SinkObserver(sink))
    }

    /// Paths of `clips` that are safe to delete from the camera: each has a verified copy whose
    /// size equals the clip's `size_bytes` on every destination in `destination_ids`, or, when
    /// None, on at least one enabled destination. An empty id list allows nothing.
    ///
    /// On folder and SMB destinations the copy is also looked up on disk right now (a regular
    /// file of the right size at the clip's path); an SMB share that is not mounted cannot be
    /// checked and does not count. S3 copies are taken from the index.
    pub fn deletable_clips(&self, clips: &[MediaItem], destination_ids: Option<&[String]>) -> Result<Vec<String>> {
        let all = self.list_destinations()?;
        let idx = self.index()?;
        // Per destination: Some(root) check on disk there, None cannot check (SMB not mounted);
        // S3 destinations map to None at the outer level (index only).
        let roots: HashMap<String, Option<Option<PathBuf>>> = all
            .iter()
            .map(|d| {
                let r = match &d.kind {
                    DestinationKind::Folder { path } => Some(Some(PathBuf::from(path))),
                    DestinationKind::Smb { url, .. } => Some(smb::mounted_folder(url)),
                    DestinationKind::S3 { .. } => None,
                };
                (d.id.clone(), r)
            })
            .collect();
        let on_disk = |id: &str, c: &MediaItem| -> bool {
            match roots.get(id) {
                Some(None) => true,
                Some(Some(Some(root))) => {
                    if c.path.split('/').any(|p| p == ".." || p.is_empty()) {
                        return false;
                    }
                    std::fs::symlink_metadata(root.join(&c.path)).is_ok_and(|m| m.is_file() && m.len() == c.size_bytes)
                }
                _ => false,
            }
        };
        let mut out = Vec::new();
        for c in clips {
            let has = |id: &str| -> Result<bool> { Ok(idx.verified_size(&c.path, id)? == Some(c.size_bytes) && on_disk(id, c)) };
            let ok = match destination_ids {
                Some(ids) => {
                    let mut all_ok = !ids.is_empty();
                    for id in ids {
                        all_ok &= all.iter().any(|d| &d.id == id) && has(id)?;
                    }
                    all_ok
                }
                None => {
                    let mut any = false;
                    for d in all.iter().filter(|d| d.enabled) {
                        any |= has(&d.id)?;
                    }
                    any
                }
            };
            if ok {
                out.push(c.path.clone());
            }
        }
        Ok(out)
    }

    /// Deletes `paths` from the source. With `require_verified`, a path is skipped unless it has a
    /// verified copy of its current size on at least one enabled destination. Paths not on the
    /// source are skipped.
    pub fn delete_clips(&self, source: &dyn BackupSource, paths: &[String], require_verified: bool)
        -> Result<DeleteReport> {
        let listed = source.list()?;
        let mut report = DeleteReport { deleted: Vec::new(), skipped: Vec::new(), errors: Vec::new() };
        let on_source: Vec<MediaItem> = paths.iter().filter_map(|p| listed.iter().find(|c| &c.path == p).cloned()).collect();
        let allowed = if require_verified { self.deletable_clips(&on_source, None)? } else { paths.to_vec() };
        for p in paths {
            if !on_source.iter().any(|c| &c.path == p) || !allowed.contains(p) {
                report.skipped.push(p.clone());
                continue;
            }
            match source.delete(p) {
                Ok(()) => report.deleted.push(p.clone()),
                Err(e) => report.errors.push(format!("{p}: {e}")),
            }
        }
        Ok(report)
    }

    /// Per clip on the source (only `paths` when given): its verified and missing destinations.
    pub fn clip_backup_status(&self, source: &dyn BackupSource, paths: Option<&[String]>)
        -> Result<Vec<ClipBackupStatus>> {
        let dests = self.list_destinations()?;
        let idx = self.index()?;
        let mut out = Vec::new();
        for c in source.list()? {
            if paths.is_some_and(|p| !p.contains(&c.path)) {
                continue;
            }
            let mut verified = Vec::new();
            let mut missing = Vec::new();
            for d in &dests {
                if idx.verified_size(&c.path, &d.id)? == Some(c.size_bytes) {
                    verified.push(d.id.clone());
                } else if d.enabled {
                    missing.push(d.id.clone());
                }
            }
            out.push(ClipBackupStatus {
                path: c.path,
                name: c.name,
                size_bytes: c.size_bytes,
                verified_destination_ids: verified,
                missing_destination_ids: missing,
            });
        }
        Ok(out)
    }

    /// Records an agent's request to delete `paths` from the camera. Only clips that are on the
    /// source and have a verified copy are accepted; returns the request and the rejected paths.
    /// Errors when none is accepted. Nothing is deleted until `approve_delete_request`.
    pub fn request_delete(&self, source: &dyn BackupSource, caller: &str, paths: &[String])
        -> Result<(DeleteRequest, Vec<String>)> {
        let listed = source.list()?;
        let on_source: Vec<MediaItem> = paths.iter().filter_map(|p| listed.iter().find(|c| &c.path == p).cloned()).collect();
        let ok = self.deletable_clips(&on_source, None)?;
        let rejected: Vec<String> = paths.iter().filter(|p| !ok.contains(p)).cloned().collect();
        if ok.is_empty() {
            return Err(CamError::Destination {
                msg: "none of these clips has a verified backup copy; back them up first".into(),
            });
        }
        let total: u64 = on_source.iter().filter(|c| ok.contains(&c.path)).map(|c| c.size_bytes).sum();
        let idx = self.index()?;
        let id = idx.insert_delete_request(caller, &ok, total)?;
        let req = self
            .delete_requests(None)?
            .into_iter()
            .find(|r| r.id == id)
            .ok_or_else(|| CamError::Other { msg: "delete request not saved".into() })?;
        Ok((req, rejected))
    }

    /// Delete requests with `status` (None: all), oldest first.
    pub fn delete_requests(&self, status: Option<&str>) -> Result<Vec<DeleteRequest>> {
        Ok(self
            .index()?
            .delete_requests(status)?
            .into_iter()
            .map(|r| DeleteRequest {
                id: r.id,
                created_at: r.created_at,
                caller: r.caller,
                paths: r.paths,
                total_bytes: r.total_bytes,
                status: r.status,
                note: r.note,
            })
            .collect())
    }

    /// Approves a pending request and deletes its clips, each only if it still has a verified
    /// copy. Errors when the request is not pending.
    pub fn approve_delete_request(&self, source: &dyn BackupSource, id: i64) -> Result<DeleteReport> {
        let idx = self.index()?;
        let req = idx
            .delete_requests(Some("pending"))?
            .into_iter()
            .find(|r| r.id == id)
            .ok_or_else(|| CamError::Other { msg: format!("delete request {id} is not pending") })?;
        if !idx.decide_delete_request(id, "approved")? {
            return Err(CamError::Other { msg: format!("delete request {id} is not pending") });
        }
        let report = self.delete_clips(source, &req.paths, true);
        let note = match &report {
            Ok(r) => format!("deleted {}, skipped {}, errors {}", r.deleted.len(), r.skipped.len(), r.errors.len()),
            Err(e) => format!("failed: {e}"),
        };
        idx.set_delete_note(id, &note)?;
        report
    }

    /// Denies a pending request. Errors when it is not pending.
    pub fn deny_delete_request(&self, id: i64) -> Result<()> {
        if !self.index()?.decide_delete_request(id, "denied")? {
            return Err(CamError::Other { msg: format!("delete request {id} is not pending") });
        }
        Ok(())
    }

    /// Destinations with reachability, free space and last backup time. Never mounts anything
    /// and never contacts S3.
    pub fn list_destinations_with_space(&self) -> Result<Vec<DestinationStatus>> {
        let idx = self.index()?;
        let mut out = Vec::new();
        for d in self.list_destinations()? {
            let root = match &d.kind {
                DestinationKind::Folder { path } => Some(Some(PathBuf::from(path))),
                DestinationKind::Smb { url, .. } => smb::mounted_folder(url).map(Some),
                DestinationKind::S3 { .. } => None,
            };
            let (reachable, free) = match root {
                Some(Some(r)) => {
                    // An SMB sub-folder may not exist yet: measure the nearest existing parent.
                    let measured = match &d.kind {
                        DestinationKind::Folder { .. } => Some(r.clone()).filter(|r| r.is_dir()),
                        _ => r.ancestors().find(|a| a.is_dir()).map(Path::to_path_buf),
                    };
                    (Some(measured.is_some()), measured.and_then(|m| self.probe.free_bytes(&m).ok()))
                }
                _ => (None, None),
            };
            out.push(DestinationStatus {
                last_backup_unix: idx.last_verified(&d.id)?,
                destination: d,
                reachable,
                free_bytes: free,
            });
        }
        Ok(out)
    }

    /// Verified copies on folder destinations and currently mounted SMB shares whose file exists
    /// on disk. Never mounts anything.
    pub fn local_backups(&self) -> Result<Vec<LocalBackup>> {
        let idx = self.index()?;
        let mut out = Vec::new();
        for d in self.list_destinations()? {
            let root = match &d.kind {
                DestinationKind::Folder { path } => PathBuf::from(path),
                DestinationKind::Smb { url, .. } => match smb::mounted_folder(url) {
                    Some(p) => p,
                    None => continue,
                },
                DestinationKind::S3 { .. } => continue,
            };
            if !root.is_dir() {
                continue;
            }
            for (clip, size, verified_at) in idx.copies_on(&d.id)? {
                if clip.split('/').any(|c| c == ".." || c.is_empty()) {
                    continue;
                }
                let file = root.join(&clip);
                if file.is_file() {
                    out.push(LocalBackup {
                        clip_path: clip,
                        destination_id: d.id.clone(),
                        destination_name: d.name.clone(),
                        local_file: file.to_string_lossy().into_owned(),
                        size_bytes: size,
                        verified_at,
                    });
                }
            }
        }
        Ok(out)
    }

    /// Verified destinations per clip, limited to destinations that still exist.
    pub fn clip_copies(&self, paths: Vec<String>) -> Result<Vec<ClipCopies>> {
        let known: Vec<String> = self.list_destinations()?.into_iter().map(|d| d.id).collect();
        let idx = self.index()?;
        paths
            .into_iter()
            .map(|path| {
                let ids = idx.verified_destinations(&path)?.into_iter().filter(|id| known.contains(id)).collect();
                Ok(ClipCopies { path, verified_destination_ids: ids })
            })
            .collect()
    }

    pub fn has_verified_copy(&self, path: String) -> Result<bool> {
        Ok(self
            .clip_copies(vec![path])?
            .first()
            .map(|c| !c.verified_destination_ids.is_empty())
            .unwrap_or(false))
    }
}

// ---- UniFFI exports (system manager: data_dir() + Keychain) ----

#[uniffi::export]
pub fn list_destinations() -> Result<Vec<Destination>> {
    BackupManager::system().list_destinations()
}

#[uniffi::export]
pub fn add_folder_destination(name: String, path: String) -> Result<Destination> {
    BackupManager::system().add_folder_destination(name, path)
}

#[uniffi::export]
pub fn add_smb_destination(name: String, url: String, username: String, password: String) -> Result<Destination> {
    BackupManager::system().add_smb_destination(name, url, username, password)
}

#[uniffi::export]
pub fn add_s3_destination(
    name: String,
    endpoint: String,
    bucket: String,
    region: String,
    prefix: String,
    access_key_id: String,
    secret_key: String,
) -> Result<Destination> {
    BackupManager::system().add_s3_destination(name, endpoint, bucket, region, prefix, access_key_id, secret_key)
}

#[uniffi::export]
pub fn set_destination_enabled(id: String, enabled: bool) -> Result<()> {
    BackupManager::system().set_destination_enabled(id, enabled)
}

#[uniffi::export]
pub fn remove_destination(id: String) -> Result<()> {
    BackupManager::system().remove_destination(id)
}

#[uniffi::export]
pub fn test_destination(id: String) -> TestResult {
    BackupManager::system().test_destination(id)
}

#[uniffi::export]
pub fn run_backup(camera: Arc<Camera>, sink: Arc<dyn ProgressSink>) -> Result<BackupReport> {
    BackupManager::system().run_backup(camera.as_ref(), sink)
}

#[uniffi::export]
pub fn run_backup_selected(camera: Arc<Camera>, paths: Vec<String>, sink: Arc<dyn ProgressSink>) -> Result<BackupReport> {
    BackupManager::system().run_backup_selected(camera.as_ref(), paths, sink)
}

#[uniffi::export]
pub fn backup_plan(camera: Arc<Camera>, paths: Option<Vec<String>>) -> Result<BackupPlan> {
    BackupManager::system().backup_plan(camera.as_ref(), paths)
}

#[uniffi::export]
pub fn local_backups() -> Result<Vec<LocalBackup>> {
    BackupManager::system().local_backups()
}

#[uniffi::export]
pub fn clip_copies(paths: Vec<String>) -> Result<Vec<ClipCopies>> {
    BackupManager::system().clip_copies(paths)
}

#[uniffi::export]
pub fn has_verified_copy(path: String) -> Result<bool> {
    BackupManager::system().has_verified_copy(path)
}

#[uniffi::export]
pub fn backup_plan_to(
    camera: Arc<Camera>,
    paths: Option<Vec<String>>,
    destination_ids: Option<Vec<String>>,
) -> Result<BackupPlan> {
    BackupManager::system().backup_plan_to(camera.as_ref(), paths, destination_ids)
}

#[uniffi::export]
pub fn run_backup_to(
    camera: Arc<Camera>,
    paths: Option<Vec<String>>,
    destination_ids: Option<Vec<String>>,
    observer: Arc<dyn BackupObserver>,
) -> Result<BackupReport> {
    BackupManager::system().run_backup_to(camera.as_ref(), paths, destination_ids, observer.as_ref())
}

/// True while a backup of the app's data folder is running (in this process).
#[uniffi::export]
pub fn backup_running() -> bool {
    BackupManager::system().is_running()
}

#[uniffi::export]
pub fn list_destinations_with_space() -> Result<Vec<DestinationStatus>> {
    BackupManager::system().list_destinations_with_space()
}

/// Paths of `clips` (as listed by the camera) that are safe to delete: a verified copy with the
/// same size on every destination in `destination_ids`, or on at least one enabled destination
/// when None.
#[uniffi::export]
pub fn deletable_clips(clips: Vec<MediaItem>, destination_ids: Option<Vec<String>>) -> Result<Vec<String>> {
    BackupManager::system().deletable_clips(&clips, destination_ids.as_deref())
}

#[uniffi::export]
pub fn delete_clips(camera: Arc<Camera>, paths: Vec<String>, require_verified: bool) -> Result<DeleteReport> {
    BackupManager::system().delete_clips(camera.as_ref(), &paths, require_verified)
}

#[uniffi::export]
pub fn clip_backup_status(camera: Arc<Camera>, paths: Option<Vec<String>>) -> Result<Vec<ClipBackupStatus>> {
    BackupManager::system().clip_backup_status(camera.as_ref(), paths.as_deref())
}

/// Delete-from-camera requests made by agents that wait for the owner, oldest first.
#[uniffi::export]
pub fn pending_delete_requests() -> Result<Vec<DeleteRequest>> {
    BackupManager::system().delete_requests(Some("pending"))
}

/// Approves the request and deletes its clips that still have a verified copy.
#[uniffi::export]
pub fn approve_delete_request(camera: Arc<Camera>, id: i64) -> Result<DeleteReport> {
    BackupManager::system().approve_delete_request(camera.as_ref(), id)
}

#[uniffi::export]
pub fn deny_delete_request(id: i64) -> Result<()> {
    BackupManager::system().deny_delete_request(id)
}
