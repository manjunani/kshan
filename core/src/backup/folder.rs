//! Folder destination (local or external drive, and mounted SMB shares).

use super::engine::{cancelled_err, hash_reader, Store, CHUNK};
use super::index::Index;
use super::WriteHook;
use crate::common::ProgressSink;
use crate::error::{CamError, Result};
use std::fs::File;
use std::io::{Read, Write};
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

    fn copy(src: &Path, dst: &Path, size: u64, label: &str, sink: &dyn ProgressSink) -> Result<()> {
        let mut input = File::open(src)?;
        let mut out = File::create(dst)?;
        let mut buf = vec![0u8; CHUNK];
        let mut done = 0u64;
        loop {
            if sink.is_cancelled() {
                return Err(cancelled_err());
            }
            let n = input.read(&mut buf)?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])?;
            done += n as u64;
            sink.progress(label.to_string(), done, size);
        }
        out.sync_all()?;
        Ok(())
    }
}

impl Store for FolderStore {
    fn put(&self, rel: &str, src: &Path, size: u64, _sha: &str, _idx: &Index, label: &str, sink: &dyn ProgressSink)
        -> Result<()> {
        let dst = self.path(rel)?;
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let part = part_path(&dst);
        if let Err(e) = Self::copy(src, &part, size, label, sink) {
            let _ = std::fs::remove_file(&part);
            return Err(e);
        }
        std::fs::rename(&part, &dst)?;
        if let Some(h) = &self.hook {
            h(&self.dest_id, &dst);
        }
        Ok(())
    }

    fn read_back(&self, rel: &str, label: &str, sink: &dyn ProgressSink) -> Result<(u64, String)> {
        let p = self.path(rel)?;
        let total = std::fs::metadata(&p)?.len();
        hash_reader(&mut File::open(&p)?, total, label, sink)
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
