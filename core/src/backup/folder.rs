//! Folder destination (local or external drive, and mounted SMB shares). A clip is written to
//! "<final>.part", fsynced and renamed, so no partial file ever carries the final name.
//!
//! Next to each part file sits a small sidecar ".<name>.part.kshan" (JSON: clip path, size and
//! camera time) naming the clip it belongs to. When the app is killed mid-copy, the part and its
//! sidecar stay behind and the next run picks the copy up where it stopped (see the engine).
//! Leftovers that can no longer be used are removed by [`FolderStore::clean_leftovers`].

use super::engine::{hash_reader, ObjectWriter, Store, Tick};
use super::WriteHook;
use crate::camera::MediaItem;
use crate::error::{CamError, Result};
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// A part file without a usable sidecar is removed only after this long (it may belong to a
/// copy still running in an older app version, or to a clip the camera no longer lists).
pub const STALE_PART_AGE: Duration = Duration::from_secs(24 * 60 * 60);

pub(crate) struct FolderStore {
    root: PathBuf,
    dest_id: String,
    hook: Option<WriteHook>,
}

/// What the sidecar of a part file records: the clip the bytes belong to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartSidecar {
    pub clip_path: String,
    pub size_bytes: u64,
    pub created_unix: i64,
}

impl PartSidecar {
    pub fn of(clip: &MediaItem) -> Self {
        Self { clip_path: clip.path.clone(), size_bytes: clip.size_bytes, created_unix: clip.created_unix }
    }
}

fn part_path(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".part");
    PathBuf::from(s)
}

/// ".<name>.part.kshan" next to "<name>.part".
pub fn sidecar_path(dst: &Path) -> PathBuf {
    let name = dst.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    dst.with_file_name(format!(".{name}.part.kshan"))
}

fn read_sidecar(p: &Path) -> Option<PartSidecar> {
    let meta = std::fs::symlink_metadata(p).ok()?;
    if !meta.is_file() || meta.len() > 64 * 1024 {
        return None;
    }
    serde_json::from_slice(&std::fs::read(p).ok()?).ok()
}

fn write_sidecar(p: &Path, s: &PartSidecar) -> Result<()> {
    let mut f = File::create(p)?;
    f.write_all(&serde_json::to_vec(s)?)?;
    f.sync_all()?;
    Ok(())
}

/// Removes a regular file (never a symlink or folder); returns its size when removed.
fn remove_plain(p: &Path) -> u64 {
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.is_file() => {
            if std::fs::remove_file(p).is_ok() {
                m.len()
            } else {
                0
            }
        }
        _ => 0,
    }
}

fn older_than(m: &std::fs::Metadata, age: Duration, now: SystemTime) -> bool {
    m.modified().ok().and_then(|t| now.duration_since(t).ok()).is_some_and(|d| d >= age)
}

impl FolderStore {
    /// `create_root`: make the folder if missing (SMB sub-folders). A missing local folder means
    /// the drive is unplugged, so it is reported offline instead of created.
    pub fn open(root: PathBuf, dest_id: &str, hook: Option<WriteHook>, create_root: bool) -> Result<Self> {
        if create_root {
            std::fs::create_dir_all(&root)?;
        }
        if !root.is_dir() {
            return Err(CamError::Destination { msg: format!("folder not found: {}", root.display()) });
        }
        Ok(Self { root, dest_id: dest_id.to_string(), hook })
    }

    fn path(&self, rel: &str) -> Result<PathBuf> {
        if rel.split('/').any(|c| c == ".." || c.is_empty()) {
            return Err(CamError::Destination { msg: format!("bad clip path: {rel}") });
        }
        Ok(self.root.join(rel))
    }

    /// Removes leftovers in the root and the clip folders below it (one level, symlinks never
    /// followed): "<clip>.part", its AppleDouble "._<clip>.part" and sidecars
    /// ".<clip>.part.kshan". A part goes when its clip already has a verified copy here
    /// (`verified(rel)`), or when its sidecar is missing or names no clip in `clips` and it is
    /// older than [`STALE_PART_AGE`]. A sidecar goes with its part, or alone when its part is
    /// gone. Returns the bytes freed.
    pub fn clean_leftovers_at(&self, clips: &[MediaItem], verified: &dyn Fn(&str) -> bool, now: SystemTime) -> u64 {
        let mut dirs = vec![(self.root.clone(), String::new())];
        if let Ok(rd) = std::fs::read_dir(&self.root) {
            for e in rd.flatten() {
                // file_type() does not follow symlinks.
                if e.file_type().is_ok_and(|t| t.is_dir()) {
                    let name = e.file_name().to_string_lossy().into_owned();
                    dirs.push((e.path(), format!("{name}/")));
                }
            }
        }
        // Folders of deeper clips (SD card and folder sources: "Card-1A2B/DCIM/100GOPRO/x.MP4"),
        // only when every level is a real folder (no symlinks).
        for c in clips {
            let Some((parent, _)) = c.path.rsplit_once('/') else { continue };
            if !parent.contains('/') || dirs.iter().any(|(_, p)| p.strip_suffix('/') == Some(parent)) {
                continue;
            }
            if parent.split('/').any(|s| s.is_empty() || s == "..") {
                continue;
            }
            let mut dir = self.root.clone();
            let real = parent.split('/').all(|s| {
                dir.push(s);
                std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir())
            });
            if real {
                dirs.push((dir, format!("{parent}/")));
            }
        }
        let mut freed = 0u64;
        for (dir, prefix) in dirs {
            freed += self.clean_dir(&dir, &prefix, clips, verified, now);
        }
        freed
    }

    fn clean_dir(
        &self,
        dir: &Path,
        prefix: &str,
        clips: &[MediaItem],
        verified: &dyn Fn(&str) -> bool,
        now: SystemTime,
    ) -> u64 {
        let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
        let mut names: Vec<String> = Vec::new();
        for e in rd.flatten() {
            if e.file_type().is_ok_and(|t| t.is_file()) {
                names.push(e.file_name().to_string_lossy().into_owned());
            }
        }
        let mut freed = 0u64;
        // Clip names ("GX011483.MP4") with a part, AppleDouble or sidecar here.
        let mut clip_names: Vec<String> = names
            .iter()
            .filter_map(|n| {
                if let Some(c) = n.strip_prefix("._").and_then(|c| c.strip_suffix(".part")) {
                    Some(c.to_string())
                } else if let Some(c) = n.strip_prefix('.').and_then(|c| c.strip_suffix(".part.kshan")) {
                    Some(c.to_string())
                } else {
                    n.strip_suffix(".part").filter(|c| !c.starts_with("._")).map(str::to_string)
                }
            })
            .filter(|c| !c.is_empty() && !c.contains('/'))
            .collect();
        clip_names.sort();
        clip_names.dedup();
        for c in clip_names {
            let rel = format!("{prefix}{c}");
            let dst = dir.join(&c);
            let part = part_path(&dst);
            let apple = dir.join(format!("._{c}.part"));
            let side = sidecar_path(&dst);
            let sidecar_ok = read_sidecar(&side).is_some_and(|s| clips.iter().any(|k| PartSidecar::of(k) == s));
            let is_verified = verified(&rel);
            let stale = |p: &Path| -> bool {
                std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file() && older_than(&m, STALE_PART_AGE, now))
            };
            let part_meta = std::fs::symlink_metadata(&part).ok().filter(|m| m.is_file());
            let mut part_gone = part_meta.is_none();
            if part_meta.is_some() && (is_verified || (!sidecar_ok && stale(&part))) {
                let n = remove_plain(&part);
                if n > 0 || !part.exists() {
                    freed += n;
                    part_gone = true;
                }
            }
            if std::fs::symlink_metadata(&apple).is_ok_and(|m| m.is_file())
                && (part_gone || is_verified || (!sidecar_ok && stale(&apple)))
            {
                freed += remove_plain(&apple);
            }
            if part_gone || is_verified {
                freed += remove_plain(&side);
            }
        }
        freed
    }
}

/// Writes "<final>.part"; dropped before `finish`, it removes the part file and its sidecar,
/// unless [`ObjectWriter::keep_partial`] was called (the source stopped: the copy can resume).
struct FolderWriter<'a> {
    store: &'a FolderStore,
    dst: PathBuf,
    part: PathBuf,
    file: Option<File>,
    keep: bool,
}

impl ObjectWriter for FolderWriter<'_> {
    fn write(&mut self, data: &[u8]) -> Result<()> {
        match self.file.as_mut() {
            Some(f) => Ok(f.write_all(data)?),
            None => Err(CamError::Other { msg: "write after finish".into() }),
        }
    }

    fn finish(mut self: Box<Self>, _sha: &str) -> Result<()> {
        let f = self.file.take().ok_or_else(|| CamError::Other { msg: "finished twice".into() })?;
        let synced = f.sync_all();
        drop(f);
        let side = sidecar_path(&self.dst);
        if let Err(e) = synced.map_err(CamError::from).and_then(|_| Ok(std::fs::rename(&self.part, &self.dst)?)) {
            let _ = std::fs::remove_file(&self.part);
            let _ = std::fs::remove_file(&side);
            return Err(e);
        }
        let _ = std::fs::remove_file(&side);
        if let Some(h) = &self.store.hook {
            h(&self.store.dest_id, &self.dst);
        }
        Ok(())
    }

    fn keep_partial(&mut self) {
        self.keep = true;
    }
}

impl Drop for FolderWriter<'_> {
    fn drop(&mut self) {
        if let Some(f) = self.file.take() {
            if self.keep {
                let _ = f.sync_all();
                return;
            }
            drop(f);
            let _ = std::fs::remove_file(&self.part);
            let _ = std::fs::remove_file(sidecar_path(&self.dst));
        }
    }
}

impl Store for FolderStore {
    fn begin(&self, rel: &str, clip: &MediaItem, offset: u64) -> Result<Box<dyn ObjectWriter + '_>> {
        let dst = self.path(rel)?;
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let part = part_path(&dst);
        let side = sidecar_path(&dst);
        let file = if offset > 0 {
            // Resume: keep the first `offset` bytes (the sidecar was checked by `resumable`).
            let mut f = OpenOptions::new().write(true).open(&part)?;
            if f.metadata()?.len() < offset {
                return Err(CamError::Io { msg: format!("part file is shorter than {offset} bytes") });
            }
            f.set_len(offset)?;
            f.seek(SeekFrom::End(0))?;
            f
        } else {
            write_sidecar(&side, &PartSidecar::of(clip))?;
            File::create(&part)?
        };
        Ok(Box::new(FolderWriter { store: self, dst, part, file: Some(file), keep: false }))
    }

    fn resumable(&self, clip: &MediaItem) -> Option<u64> {
        let dst = self.path(&clip.path).ok()?;
        let part = part_path(&dst);
        let side = sidecar_path(&dst);
        let meta = std::fs::symlink_metadata(&part).ok().filter(|m| m.is_file());
        let Some(meta) = meta else {
            // A sidecar without its part is of no use.
            let _ = remove_plain(&side);
            return None;
        };
        let len = meta.len();
        if len > 0 && len < clip.size_bytes && read_sidecar(&side) == Some(PartSidecar::of(clip)) {
            return Some(len);
        }
        let _ = remove_plain(&part);
        let _ = remove_plain(&side);
        None
    }

    fn open_part(&self, rel: &str) -> Result<Box<dyn Read + Send>> {
        Ok(Box::new(File::open(part_path(&self.path(rel)?))?))
    }

    fn discard_part(&self, rel: &str) {
        if let Ok(dst) = self.path(rel) {
            let _ = remove_plain(&part_path(&dst));
            let _ = remove_plain(&sidecar_path(&dst));
        }
    }

    fn clean_leftovers(&self, clips: &[MediaItem], verified: &dyn Fn(&str) -> bool) -> u64 {
        self.clean_leftovers_at(clips, verified, SystemTime::now())
    }

    fn read_back(&self, rel: &str, tick: &dyn Tick) -> Result<(u64, String)> {
        let p = self.path(rel)?;
        let total = std::fs::metadata(&p)?.len();
        hash_reader(&mut File::open(&p)?, total, tick)
    }

    fn put_small(&self, rel: &str, data: &[u8]) -> Result<()> {
        let mut f = File::create(self.path(rel)?)?;
        f.write_all(data)?;
        f.sync_all()?;
        Ok(())
    }

    fn get_small(&self, rel: &str) -> Result<Vec<u8>> {
        Ok(std::fs::read(self.path(rel)?)?)
    }

    fn delete(&self, rel: &str) -> Result<()> {
        Ok(std::fs::remove_file(self.path(rel)?)?)
    }

    fn reachable(&self) -> bool {
        self.root.is_dir()
    }
}
