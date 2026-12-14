//! Folder destination (local or external drive, and mounted SMB shares). A clip is written to
//! "<final>.part", fsynced and renamed, so no partial file ever carries the final name.

use super::engine::{hash_reader, ObjectWriter, Store, Tick};
use super::WriteHook;
use crate::error::{CamError, Result};
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};

pub(crate) struct FolderStore {
    root: PathBuf,
    dest_id: String,
    hook: Option<WriteHook>,
}

fn part_path(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".part");
    PathBuf::from(s)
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
}

/// Writes "<final>.part"; dropped before `finish`, it removes the part file.
struct FolderWriter<'a> {
    store: &'a FolderStore,
    dst: PathBuf,
    part: PathBuf,
    file: Option<File>,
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
        if let Err(e) = synced.map_err(CamError::from).and_then(|_| Ok(std::fs::rename(&self.part, &self.dst)?)) {
            let _ = std::fs::remove_file(&self.part);
            return Err(e);
        }
        if let Some(h) = &self.store.hook {
            h(&self.store.dest_id, &self.dst);
        }
        Ok(())
    }
}

impl Drop for FolderWriter<'_> {
    fn drop(&mut self) {
        if let Some(f) = self.file.take() {
            drop(f);
            let _ = std::fs::remove_file(&self.part);
        }
    }
}

impl Store for FolderStore {
    fn begin(&self, rel: &str, _size: u64) -> Result<Box<dyn ObjectWriter + '_>> {
        let dst = self.path(rel)?;
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let part = part_path(&dst);
        let file = File::create(&part)?;
        Ok(Box::new(FolderWriter { store: self, dst, part, file: Some(file) }))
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
