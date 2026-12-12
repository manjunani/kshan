//! Saved camera sources (R-063): folders the user added (an SD card, a DJI or Insta360 export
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

/// Saves a folder as a source. Adding the same folder again updates its label.
#[uniffi::export]
pub fn add_source(path: String, label: String) -> Result<ClipSource> {
    let dir = std::path::absolute(Path::new(&path))?;
    if !dir.is_dir() {
        return Err(CamError::Io { msg: format!("not a folder: {}", dir.display()) });
    }
    let dir = dir.to_string_lossy().into_owned();
    let label = if label.trim().is_empty() { crate::import::LABEL_FOLDER.to_string() } else { label.trim().to_string() };
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut list = load()?;
    if let Some(s) = list.iter_mut().find(|s| s.path == dir) {
        s.label = label;
        let s = s.clone();
        save(&list)?;
        return Ok(s);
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
