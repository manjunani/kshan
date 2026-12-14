//! Saved camera sources: folders the user added (an SD card, a DJI or Insta360 export
//! folder), kept in data_dir()/sources.json so the library can rescan them.

use crate::common::data_dir;
use crate::error::{CamError, Result};
use crate::import::{import_folder_path, ImportedClip};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct ClipSource {
    pub id: String,
    /// Absolute folder path.
    pub path: String,
    /// "Folder", "DJI", "Insta360", "GoPro (SD card)" or a name the user chose.
    pub label: String,
    pub added_unix: i64,
}

static LOCK: Mutex<()> = Mutex::new(());

fn file() -> PathBuf {
    data_dir().join("sources.json")
}

fn load() -> Result<Vec<ClipSource>> {
    match std::fs::read(file()) {
        Ok(b) if b.is_empty() => Ok(vec![]),
        Ok(b) => Ok(serde_json::from_slice(&b)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e.into()),
    }
}

fn save(list: &[ClipSource]) -> Result<()> {
    let path = file();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(list)?)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Text safe to show: no control characters and no invisible direction or zero-width marks.
pub fn visible_text(s: &str) -> String {
    s.chars()
        .filter(|c| {
            !c.is_control() && !matches!(*c as u32, 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2069 | 0xFEFF)
        })
        .collect()
}

/// Folders that are never a source by themselves.
const REFUSED_EXACT: [&str; 9] = ["/", "/private", "/private/var", "/var", "/Users", "/Volumes", "/Applications", "/tmp", "/private/tmp"];
/// Folders that are never a source, nor anything inside them.
const REFUSED_TREES: [&str; 9] = ["/System", "/Library", "/usr", "/bin", "/sbin", "/etc", "/private/etc", "/dev", "/cores"];

/// The real folder `path` names (symlinks resolved), or why it cannot be a source: it must
/// exist, be a folder, and not be the root, the home folder itself, its Library, or a system
/// folder.
pub fn source_folder(path: &str) -> Result<PathBuf> {
    let shown = visible_text(path);
    let dir = std::fs::canonicalize(Path::new(path)).map_err(|_| CamError::Io { msg: format!("no such folder: {shown}") })?;
    if !dir.is_dir() {
        return Err(CamError::Io { msg: format!("not a folder: {}", visible_text(&dir.to_string_lossy())) });
    }
    let home = std::env::var("HOME").ok().map(PathBuf::from).and_then(|h| std::fs::canonicalize(&h).ok().or(Some(h)));
    let refused = REFUSED_EXACT.iter().any(|r| dir == Path::new(r))
        || REFUSED_TREES.iter().any(|r| dir.starts_with(r))
        || home.as_ref().is_some_and(|h| dir == *h || dir.starts_with(h.join("Library")));
    if refused {
        return Err(CamError::Other {
            msg: format!(
                "{} cannot be added: choose the folder with your clips (an SD card or an export folder), not the whole disk, your home folder or a system folder",
                visible_text(&dir.to_string_lossy())
            ),
        });
    }
    Ok(dir)
}

/// Saves a folder as a source. The path is stored with symlinks resolved; a folder that is
/// already a source is refused ("already added") and nothing changes.
#[uniffi::export]
pub fn add_source(path: String, label: String) -> Result<ClipSource> {
    let dir = source_folder(&path)?.to_string_lossy().into_owned();
    let label: String = visible_text(label.trim()).trim().chars().take(80).collect();
    let label = if label.is_empty() { crate::import::LABEL_FOLDER.to_string() } else { label };
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut list = load()?;
    let same = |s: &ClipSource| {
        s.path == dir || std::fs::canonicalize(&s.path).is_ok_and(|p| p.to_string_lossy() == dir.as_str())
    };
    if let Some(s) = list.iter().find(|s| same(s)) {
        return Err(CamError::Other { msg: format!("already added: {} is the source \"{}\"", visible_text(&dir), s.label) });
    }
    let src = ClipSource {
        id: format!("{:016x}", rand::random::<u64>()),
        path: dir,
        label,
        added_unix: now_unix(),
    };
    list.push(src.clone());
    save(&list)?;
    Ok(src)
}

/// Saved sources in the order they were added.
#[uniffi::export]
pub fn list_sources() -> Result<Vec<ClipSource>> {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    load()
}

/// Forgets a source (the files stay where they are).
#[uniffi::export]
pub fn remove_source(id: String) -> Result<()> {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut list = load()?;
    let before = list.len();
    list.retain(|s| s.id != id);
    if list.len() == before {
        return Err(CamError::Other { msg: format!("no source with id {id}") });
    }
    save(&list)
}

/// Rescans a saved source and returns its clips.
#[uniffi::export]
pub fn source_clips(id: String) -> Result<Vec<ImportedClip>> {
    let src = {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        load()?.into_iter().find(|s| s.id == id)
    };
    let src = src.ok_or_else(|| CamError::Other { msg: format!("no source with id {id}") })?;
    import_folder_path(Path::new(&src.path))
}
