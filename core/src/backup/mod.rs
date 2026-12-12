//! Backup of camera clips to one or more destinations (R-006, R-007, R-026 to R-032).
//!
//! # Exported API (UniFFI free functions, all blocking: call them off the main thread)
//!
//! - `list_destinations() -> [Destination]`
//! - `add_folder_destination(name, path) -> Destination`
//! - `add_smb_destination(name, url, username, password) -> Destination` (url: smb://host/share/sub)
//! - `add_s3_destination(name, endpoint, bucket, region, prefix, access_key_id, secret_key) -> Destination`
//! - `set_destination_enabled(id, enabled)`, `remove_destination(id)`
//! - `test_destination(id) -> TestResult` (writes, reads back and deletes "camhub-test-<random>.txt", R-027)
//! - `run_backup(camera, sink) -> BackupReport` (R-006, R-007, R-029, R-030, R-032)
//! - `clip_copies(paths) -> [ClipCopies]`, `has_verified_copy(path) -> bool` (R-031 data side)
//! - `backup_plan(camera, paths) -> BackupPlan` free-space check (R-034); `run_backup` and
//!   `run_backup_selected` refuse with `CamError::Destination` when it is not ok
//! - `run_backup_selected(camera, paths, sink) -> BackupReport` (R-035)
//! - `local_backups() -> [LocalBackup]` verified copies readable on this Mac (R-033)
//!
//! Storage: `data_dir()/destinations.json` holds names, kinds, paths and Keychain account ids only
//! (R-028); secrets live in the Keychain under service "in.kshan.app", account "dest:<id>".
//! `data_dir()/backup.db` (SQLite) holds verified copies and pending S3 multipart uploads.
//! Clips are staged once under `data_dir()/staging` and copied to every destination that lacks a
//! verified copy; a copy counts only after its size and SHA-256 read back equal the camera file's.
//!
//! Rust callers (and tests) can use [`BackupManager`] directly with their own data folder and
//! [`SecretStore`], and any [`BackupSource`] in place of the camera.

mod destination;
mod engine;
mod folder;
mod index;
mod s3;
pub mod smb;
mod space;

pub use destination::{KeychainStore, MemoryStore, SecretStore};
pub use space::{human_bytes, BackupPlan, DestinationSpace, FreeSpaceProbe, StatvfsProbe, HEADROOM_BYTES};

use crate::camera::{Camera, MediaItem};
use crate::common::{data_dir, ProgressSink};
use crate::error::{CamError, Result};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Clips larger than this are uploaded to S3 with multipart upload (R-032).
pub const MULTIPART_THRESHOLD: u64 = 100 * 1024 * 1024;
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
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct ClipCopies {
    pub path: String,
    pub verified_destination_ids: Vec<String>,
}

/// A verified copy that can be played from this Mac without the camera (R-033).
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
pub trait BackupSource {
    fn list(&self) -> Result<Vec<MediaItem>>;
    /// Downloads `path` to `dest` (via "<dest>.part" then rename) and returns its SHA-256 hex.
    fn fetch(&self, path: &str, dest: &Path, sink: Arc<dyn ProgressSink>) -> Result<String>;
}

impl BackupSource for Camera {
    fn list(&self) -> Result<Vec<MediaItem>> {
        self.media_list()
    }
    fn fetch(&self, path: &str, dest: &Path, sink: Arc<dyn ProgressSink>) -> Result<String> {
        self.download_to(path.to_string(), dest.to_string_lossy().into_owned(), sink)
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
    multipart: (u64, u64),
    probe: Arc<dyn FreeSpaceProbe>,
}

impl BackupManager {
    pub fn new(dir: impl Into<PathBuf>, secrets: Arc<dyn SecretStore>) -> Self {
        Self {
            dir: dir.into(),
            secrets,
            write_hook: None,
            multipart: (MULTIPART_THRESHOLD, PART_SIZE),
            probe: Arc::new(StatvfsProbe),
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

    /// Overrides the S3 multipart threshold and part size (defaults 100 MiB and 16 MiB), for tests.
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

    fn index(&self) -> Result<index::Index> {
        std::fs::create_dir_all(&self.dir)?;
        index::Index::open(&self.dir.join("backup.db"))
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

    /// Writes, reads back and deletes a small file (R-027). Never fails: errors go in the message.
    pub fn test_destination(&self, id: String) -> TestResult {
        let run = || -> Result<String> {
            let dest = self.find(&id)?;
            let store = engine::connect(&dest, self.secrets.as_ref(), None, self.multipart)?;
            engine::test_store(store.as_ref())
        };
        match run() {
            Ok(name) => TestResult { ok: true, message: format!("OK: wrote, read back and deleted {name}") },
            Err(e) => TestResult { ok: false, message: e.to_string() },
        }
    }

    /// Bytes to copy against free space of the staging folder and each enabled destination (R-034).
    /// `paths`: only these clips (None: every clip on the camera). Never mounts an SMB share: an
    /// unmounted share is treated as offline here.
    pub fn backup_plan(&self, source: &dyn BackupSource, paths: Option<Vec<String>>) -> Result<BackupPlan> {
        self.plan(source, paths.as_deref(), false)
    }

    fn plan(&self, source: &dyn BackupSource, only: Option<&[String]>, mount: bool) -> Result<BackupPlan> {
        let dests: Vec<Destination> = self.list_destinations()?.into_iter().filter(|d| d.enabled).collect();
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
        let largest = to_copy.iter().map(|c| c.size_bytes).max().unwrap_or(0);
        let bytes_needed: u64 = to_copy.iter().map(|c| c.size_bytes).sum();
        let staging = self.dir.join("staging");
        std::fs::create_dir_all(&staging)?;
        let staging_free = self.probe.free_bytes(&staging)?;
        if !space::fits(staging_free, largest) {
            shortfalls.insert(0, space::shortfall("this Mac (staging folder)", staging_free, largest));
        }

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
            staging_free_bytes: staging_free,
            destinations: spaces,
            ok,
            message,
        })
    }

    fn run_checked(&self, source: &dyn BackupSource, only: Option<&[String]>, sink: Arc<dyn ProgressSink>)
        -> Result<BackupReport> {
        let plan = self.plan(source, only, true)?;
        if !plan.ok {
            return Err(CamError::Destination { msg: plan.message });
        }
        let dests: Vec<Destination> = self.list_destinations()?.into_iter().filter(|d| d.enabled).collect();
        let idx = self.index()?;
        engine::run(&self.dir, &dests, self.secrets.as_ref(), self.write_hook.clone(), self.multipart, &idx, source, only, sink)
    }

    /// Backs up every clip; refuses with `CamError::Destination` when space is short (R-034).
    pub fn run_backup(&self, source: &dyn BackupSource, sink: Arc<dyn ProgressSink>) -> Result<BackupReport> {
        self.run_checked(source, None, sink)
    }

    /// Backs up only `paths` (R-035); same space check as `run_backup`.
    pub fn run_backup_selected(&self, source: &dyn BackupSource, paths: Vec<String>, sink: Arc<dyn ProgressSink>)
        -> Result<BackupReport> {
        self.run_checked(source, Some(&paths), sink)
    }

    /// Verified copies on folder destinations and currently mounted SMB shares whose file exists
    /// on disk (R-033). Never mounts anything.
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

    /// Verified destinations per clip, limited to destinations that still exist (R-031).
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
