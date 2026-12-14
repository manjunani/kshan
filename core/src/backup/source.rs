//! Backing up from an SD card reader, a drone's card or any folder (no camera needed).
//!
//! A saved source (`crate::sources`) becomes a [`FolderSource`], a [`BackupSource`] the normal
//! engine reads from: same streaming, resume, leftover cleanup, run lock and read-back check.
//!
//! # Index key and destination layout
//!
//! Camera clips are keyed by their camera path ("100GOPRO/GX011483.MP4"). A file from a folder
//! source is keyed `<source name>/<path inside it>`, and the same key is its place under each
//! destination (`<destination>/<source name>/<path inside it>`):
//!
//! - On a card or drive (a path under `/Volumes/<name>`): `<name>-<first 8 of the volume UUID>`,
//!   and the path is taken from the top of the card ("Untitled-1A2B3C4D/DCIM/100GOPRO/GX011483.MP4").
//!   The same card inserted again maps to the same copies, whichever of its folders was added;
//!   two cards both called "Untitled" with the same file names do not collide. When the UUID
//!   cannot be read the name alone is used.
//! - Any other folder: `<folder name>-<first 8 hex of SHA-256 of its absolute path>`, path from
//!   that folder. Moving the folder makes its files count as new.
//!
//! No key holds an absolute path. The UniFFI functions take and return absolute file paths (what
//! the Library lists); events of a run carry absolute paths too.
//!
//! # Deleting
//!
//! `delete_source_files` never deletes for good: it moves files to the macOS Trash (the home
//! Trash on the startup disk, `<volume>/.Trashes/<uid>` on a card), and with `require_verified`
//! only files with a checked copy on every switched-on destination.

use super::{BackupManager, BackupObserver, BackupEvent, BackupPlan, BackupReport, BackupSource, ClipBackupStatus,
    DeleteReport};
use crate::camera::{MediaItem, MediaKind};
use crate::error::{CamError, Result};
use crate::sources::ClipSource;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};

/// File types a folder source backs up: what the Library shows plus DJI flight logs.
const EXTENSIONS: [&str; 7] = ["mp4", "mov", "insv", "jpg", "jpeg", "dng", "srt"];

/// A folder or card as a backup source.
pub struct FolderSource {
    /// The folder the user added (scanned).
    root: PathBuf,
    /// Paths inside keys are relative to this (the card's top for volumes, else `root`).
    base: PathBuf,
    /// First component of every key.
    prefix: String,
    /// Where `delete` moves files; None: the macOS Trash for that disk.
    trash: Option<PathBuf>,
}

/// Makes `s` safe as one path component of a key.
fn component(s: &str) -> String {
    let c: String = s
        .chars()
        .map(|c| if c == '/' || c == ':' || c == '\\' || c.is_control() { '_' } else { c })
        .collect();
    let c = c.trim().trim_start_matches('.').trim().to_string();
    if c.is_empty() { "Folder".into() } else { c }
}

/// `(base, prefix)` for a source folder. `volume_uuid` reads a volume's UUID (by its mount
/// point); it is only called for paths under `/Volumes`.
pub fn key_base(root: &Path, volume_uuid: &dyn Fn(&Path) -> Option<String>) -> (PathBuf, String) {
    let comps: Vec<Component> = root.components().collect();
    let is_volume = comps.len() >= 3
        && matches!(comps[0], Component::RootDir)
        && comps[1].as_os_str() == "Volumes"
        && matches!(comps[2], Component::Normal(_));
    if is_volume {
        let base: PathBuf = comps[..3].iter().collect();
        let name = component(&comps[2].as_os_str().to_string_lossy());
        let prefix = match volume_uuid(&base) {
            Some(u) => {
                let short: String = u.chars().filter(|c| c.is_ascii_hexdigit()).take(8).collect();
                if short.is_empty() { name } else { format!("{name}-{}", short.to_ascii_uppercase()) }
            }
            None => name,
        };
        return (base, prefix);
    }
    let name = component(&root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
    let hash = hex::encode(Sha256::digest(root.to_string_lossy().as_bytes()));
    (root.to_path_buf(), format!("{name}-{}", &hash[..8]))
}

/// The volume UUID `diskutil` reports for a mount point (FAT/exFAT cards have one too).
pub fn diskutil_volume_uuid(mount: &Path) -> Option<String> {
    let out = std::process::Command::new("/usr/sbin/diskutil")
        .args(["info", "-plist"])
        .arg(mount)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let after = text.split("<key>VolumeUUID</key>").nth(1)?;
    let start = after.find("<string>")? + "<string>".len();
    let end = after[start..].find("</string>")? + start;
    let uuid = after[start..end].trim().to_string();
    (!uuid.is_empty()).then_some(uuid)
}

fn ext_lower(name: &str) -> String {
    name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default()
}

fn kind_of(name: &str) -> MediaKind {
    match ext_lower(name).as_str() {
        "mp4" | "mov" | "insv" => MediaKind::Video,
        "jpg" | "jpeg" | "dng" => MediaKind::Photo,
        _ => MediaKind::Other,
    }
}

fn scan(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue; // hidden files, macOS "._" files, .Trashes, our own .part files
        }
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            if depth < crate::import::MAX_DEPTH {
                scan(&e.path(), depth + 1, out);
            }
        } else if ft.is_file() && EXTENSIONS.contains(&ext_lower(&name).as_str()) {
            out.push(e.path());
        }
    }
}

impl FolderSource {
    /// A source for `root` (absolute), keyed as described in the module docs.
    pub fn new(root: impl Into<PathBuf>) -> Result<Self> {
        let root = std::path::absolute(root.into())?;
        let (base, prefix) = key_base(&root, &diskutil_volume_uuid);
        Ok(Self { root, base, prefix, trash: None })
    }

    /// A source with a chosen key prefix (paths inside keys relative to `root`). For tests.
    pub fn with_prefix(root: impl Into<PathBuf>, prefix: &str) -> Self {
        let root = root.into();
        Self { base: root.clone(), root, prefix: component(prefix), trash: None }
    }

    /// The saved source `src`; errors when its card or folder is not there.
    pub fn of(src: &ClipSource) -> Result<Self> {
        if !Path::new(&src.path).is_dir() {
            return Err(CamError::Io { msg: format!("{} is not connected ({})", src.label, src.path) });
        }
        Self::new(&src.path)
    }

    /// Moves deleted files into `dir` instead of the macOS Trash. For tests.
    pub fn set_trash_dir(&mut self, dir: Option<PathBuf>) {
        self.trash = dir;
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// First component of this source's keys (also its folder on each destination).
    pub fn prefix(&self) -> &str {
        &self.prefix
    }

    /// Index key of a file on this source; None when it is not inside it.
    pub fn key_of(&self, file: &Path) -> Option<String> {
        let rel = file.strip_prefix(&self.base).ok()?;
        let mut parts = vec![self.prefix.clone()];
        for c in rel.components() {
            match c {
                Component::Normal(s) => parts.push(s.to_string_lossy().into_owned()),
                _ => return None,
            }
        }
        (parts.len() > 1).then(|| parts.join("/"))
    }

    /// The file behind a key of this source.
    pub fn file_of(&self, key: &str) -> Option<PathBuf> {
        let rest = key.strip_prefix(&self.prefix)?.strip_prefix('/')?;
        if rest.split('/').any(|c| c.is_empty() || c == "." || c == "..") {
            return None;
        }
        Some(self.base.join(rest))
    }

    /// A path given by the app (absolute file path, or already a key) as a key.
    fn to_key(&self, p: &str) -> String {
        if p.starts_with('/') { self.key_of(Path::new(p)).unwrap_or_else(|| p.to_string()) } else { p.to_string() }
    }

    fn to_file(&self, key: &str) -> String {
        self.file_of(key).map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| key.to_string())
    }

    fn keys(&self, paths: Option<Vec<String>>) -> Option<Vec<String>> {
        paths.map(|ps| ps.iter().map(|p| self.to_key(p)).collect())
    }

    /// The files as the app shows them: `path` is the absolute file path.
    pub fn media(&self) -> Result<Vec<MediaItem>> {
        Ok(self
            .list()?
            .into_iter()
            .map(|mut m| {
                m.path = self.to_file(&m.path);
                m
            })
            .collect())
    }
}

fn mtime_unix(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

impl BackupSource for FolderSource {
    /// Files oldest first. `created_unix` is the modification time (stable across scans, so an
    /// interrupted copy's sidecar still matches).
    fn list(&self) -> Result<Vec<MediaItem>> {
        if !self.root.is_dir() {
            return Err(CamError::Io { msg: format!("{} is not connected", self.root.display()) });
        }
        let mut files = Vec::new();
        scan(&self.root, 0, &mut files);
        let mut out = Vec::new();
        for f in files {
            let (Some(key), Ok(meta)) = (self.key_of(&f), std::fs::metadata(&f)) else { continue };
            let (folder, name) = match key.rsplit_once('/') {
                Some((d, n)) => (d.to_string(), n.to_string()),
                None => (String::new(), key.clone()),
            };
            out.push(MediaItem {
                kind: kind_of(&name),
                path: key,
                folder,
                name,
                created_unix: mtime_unix(&meta),
                size_bytes: meta.len(),
                lrv_size: None,
            });
        }
        out.sort_by(|a, b| a.created_unix.cmp(&b.created_unix).then_with(|| a.path.cmp(&b.path)));
        Ok(out)
    }

    fn open(&self, path: &str) -> Result<Box<dyn Read + Send>> {
        Ok(self.open_at(path, 0)?.0)
    }

    fn open_at(&self, path: &str, offset: u64) -> Result<(Box<dyn Read + Send>, u64)> {
        let file = self.file_of(path).ok_or_else(|| CamError::Io { msg: format!("not on this source: {path}") })?;
        let mut f = File::open(&file)?;
        let at = if offset > 0 { f.seek(SeekFrom::Start(offset))? } else { 0 };
        Ok((Box::new(f), at))
    }

    /// Moves the file to the Trash (never deletes it for good).
    fn delete(&self, path: &str) -> Result<()> {
        let file = self.file_of(path).ok_or_else(|| CamError::Io { msg: format!("not on this source: {path}") })?;
        move_to_trash(&file, self.trash.as_deref()).map(|_| ())
    }
}

#[cfg(unix)]
fn dev_of(p: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(p).ok().map(|m| m.dev())
}

/// The Trash folder for `file`: `~/.Trash` when it is on the same disk as the home folder,
/// otherwise `<top of its disk>/.Trashes/<uid>` (as Finder does on cards and drives).
#[cfg(unix)]
pub fn trash_dir_for(file: &Path) -> Result<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from).ok_or_else(|| CamError::Io { msg: "no home folder".into() })?;
    let dev = dev_of(file).ok_or_else(|| CamError::Io { msg: format!("cannot read {}", file.display()) })?;
    if dev_of(&home) == Some(dev) {
        return Ok(home.join(".Trash"));
    }
    let mut top = file.to_path_buf();
    for a in file.ancestors().skip(1) {
        if dev_of(a) != Some(dev) {
            break;
        }
        top = a.to_path_buf();
    }
    let uid = unsafe { libc::getuid() };
    Ok(top.join(".Trashes").join(uid.to_string()))
}

/// Moves `file` into `trash` (None: [`trash_dir_for`]) by renaming it, so it can be put back
/// from the Trash. A name already in the Trash gets " 2", " 3"... Never copies across disks.
/// Returns the new path.
pub fn move_to_trash(file: &Path, trash: Option<&Path>) -> Result<PathBuf> {
    let dir = match trash {
        Some(d) => d.to_path_buf(),
        None => trash_dir_for(file)?,
    };
    if !dir.is_dir() {
        #[cfg(unix)]
        if trash.is_none() {
            use std::os::unix::fs::PermissionsExt;
            if let Some(parent) = dir.parent().filter(|p| p.ends_with(".Trashes") && !p.exists()) {
                std::fs::create_dir(parent)?;
                let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o1333));
            }
            std::fs::create_dir_all(&dir)?;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        std::fs::create_dir_all(&dir)?;
    }
    let name = file.file_name().ok_or_else(|| CamError::Io { msg: format!("not a file: {}", file.display()) })?;
    let name = name.to_string_lossy().into_owned();
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.clone(), String::new()),
    };
    let mut target = dir.join(&name);
    let mut n = 2;
    while std::fs::symlink_metadata(&target).is_ok() {
        target = dir.join(format!("{stem} {n}{ext}"));
        n += 1;
    }
    std::fs::rename(file, &target).map_err(|e| CamError::Io {
        msg: format!("cannot move {} to the Trash: {e}", file.display()),
    })?;
    Ok(target)
}

/// Reports events with absolute file paths instead of keys.
struct FileObserver<'a> {
    inner: &'a dyn BackupObserver,
    src: &'a FolderSource,
}

impl BackupObserver for FileObserver<'_> {
    fn event(&self, mut e: BackupEvent) {
        e.clip_path = self.src.to_file(&e.clip_path);
        self.inner.event(e)
    }
    fn is_cancelled(&self) -> bool {
        self.inner.is_cancelled()
    }
    fn is_paused(&self) -> bool {
        self.inner.is_paused()
    }
}

impl BackupManager {
    /// Free-space check for backing up `paths` (absolute file paths or keys; None: every file) of
    /// a folder source to the chosen destinations (None: every enabled one).
    pub fn backup_plan_source(
        &self,
        src: &FolderSource,
        paths: Option<Vec<String>>,
        destination_ids: Option<Vec<String>>,
    ) -> Result<BackupPlan> {
        self.backup_plan_to(src, src.keys(paths), destination_ids)
    }

    /// Backs up files of a folder source with the normal engine. Events carry absolute paths.
    pub fn run_backup_source(
        &self,
        src: &FolderSource,
        paths: Option<Vec<String>>,
        destination_ids: Option<Vec<String>>,
        observer: &dyn BackupObserver,
    ) -> Result<BackupReport> {
        self.run_backup_to(src, src.keys(paths), destination_ids, &FileObserver { inner: observer, src })
    }

    /// Backup status of every file on a folder source; `path` is the absolute file path.
    pub fn source_backup_status(&self, src: &FolderSource) -> Result<Vec<ClipBackupStatus>> {
        Ok(self
            .clip_backup_status(src, None)?
            .into_iter()
            .map(|mut s| {
                s.path = src.to_file(&s.path);
                s
            })
            .collect())
    }

    /// Moves `paths` of a folder source to the Trash. With `require_verified`, only files with a
    /// checked copy of their current size on every switched-on destination (none switched on:
    /// nothing moves). Paths are absolute file paths or keys; the report uses absolute paths.
    pub fn delete_source_files(&self, src: &FolderSource, paths: &[String], require_verified: bool)
        -> Result<DeleteReport> {
        let listed = src.list()?;
        let keys: Vec<String> = paths.iter().map(|p| src.to_key(p)).collect();
        let on_source: Vec<MediaItem> =
            keys.iter().filter_map(|k| listed.iter().find(|c| &c.path == k).cloned()).collect();
        let allowed: Vec<String> = if require_verified {
            let enabled: Vec<String> =
                self.list_destinations()?.into_iter().filter(|d| d.enabled).map(|d| d.id).collect();
            self.deletable_clips(&on_source, Some(&enabled))?
        } else {
            on_source.iter().map(|c| c.path.clone()).collect()
        };
        let mut report = DeleteReport { deleted: Vec::new(), skipped: Vec::new(), errors: Vec::new() };
        for k in &keys {
            let shown = src.to_file(k);
            if !allowed.contains(k) {
                report.skipped.push(shown);
                continue;
            }
            match src.delete(k) {
                Ok(()) => report.deleted.push(shown),
                Err(e) => report.errors.push(format!("{shown}: {e}")),
            }
        }
        Ok(report)
    }
}

// ---- UniFFI exports (saved sources by id, system manager) ----

fn saved(source_id: &str) -> Result<FolderSource> {
    let src = crate::sources::list_sources()?
        .into_iter()
        .find(|s| s.id == source_id)
        .ok_or_else(|| CamError::Other { msg: format!("no source with id {source_id}") })?;
    FolderSource::of(&src)
}

/// Files of a saved card or folder as backup items (fast: no video probing). `path` is the
/// absolute file path; `created_unix` the modification time.
#[uniffi::export]
pub fn source_backup_items(source_id: String) -> Result<Vec<MediaItem>> {
    saved(&source_id)?.media()
}

#[uniffi::export]
pub fn backup_plan_source(
    source_id: String,
    paths: Option<Vec<String>>,
    destination_ids: Option<Vec<String>>,
) -> Result<BackupPlan> {
    BackupManager::system().backup_plan_source(&saved(&source_id)?, paths, destination_ids)
}

#[uniffi::export]
pub fn run_backup_source(
    source_id: String,
    paths: Option<Vec<String>>,
    destination_ids: Option<Vec<String>>,
    observer: std::sync::Arc<dyn BackupObserver>,
) -> Result<BackupReport> {
    BackupManager::system().run_backup_source(&saved(&source_id)?, paths, destination_ids, observer.as_ref())
}

#[uniffi::export]
pub fn source_backup_status(source_id: String) -> Result<Vec<ClipBackupStatus>> {
    BackupManager::system().source_backup_status(&saved(&source_id)?)
}

/// Moves files of a saved card or folder to the Trash (see [`BackupManager::delete_source_files`]).
#[uniffi::export]
pub fn delete_source_files(source_id: String, paths: Vec<String>, require_verified: bool) -> Result<DeleteReport> {
    BackupManager::system().delete_source_files(&saved(&source_id)?, &paths, require_verified)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_keys_use_volume_name_and_uuid() {
        let (base, prefix) =
            key_base(Path::new("/Volumes/Untitled/DCIM"), &|_| Some("1a2b3c4d-0000-1111-2222-333344445555".into()));
        assert_eq!(base, PathBuf::from("/Volumes/Untitled"));
        assert_eq!(prefix, "Untitled-1A2B3C4D");
        let (_, other) = key_base(Path::new("/Volumes/Untitled"), &|_| Some("99887766-0000".into()));
        assert_ne!(prefix, other, "two cards with the same name differ");
        let (_, bare) = key_base(Path::new("/Volumes/DJI_MINI"), &|_| None);
        assert_eq!(bare, "DJI_MINI");
    }

    #[test]
    fn folder_keys_have_no_absolute_path() {
        let (base, prefix) = key_base(Path::new("/Users/me/Movies/DJI export"), &|_| panic!("not a volume"));
        assert_eq!(base, PathBuf::from("/Users/me/Movies/DJI export"));
        assert!(prefix.starts_with("DJI export-") && prefix.len() == "DJI export-".len() + 8, "{prefix}");
        assert!(!prefix.contains('/'));
        assert_eq!(component("..a/b:c"), "a_b_c");
        assert_eq!(component("..."), "Folder");
    }

    #[test]
    fn keys_map_back_to_files() {
        let s = FolderSource::with_prefix("/tmp/card", "Card");
        assert_eq!(s.key_of(Path::new("/tmp/card/DCIM/a.MP4")).as_deref(), Some("Card/DCIM/a.MP4"));
        assert_eq!(s.key_of(Path::new("/tmp/other/a.MP4")), None);
        assert_eq!(s.file_of("Card/DCIM/a.MP4"), Some(PathBuf::from("/tmp/card/DCIM/a.MP4")));
        assert_eq!(s.file_of("Card/../x"), None);
        assert_eq!(s.file_of("Other/a.MP4"), None);
    }
}
