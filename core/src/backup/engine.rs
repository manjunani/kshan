//! The backup run: list, stage once, copy to every destination that needs the clip, verify, record.

use super::folder::FolderStore;
use super::index::Index;
use super::s3::S3Store;
use super::{smb, BackupReport, BackupSource, Destination, DestinationKind, PendingCount, SecretStore, WriteHook};
use crate::common::ProgressSink;
use crate::error::{CamError, Result};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(crate) const CHUNK: usize = 1024 * 1024;

/// A connected destination.
pub(crate) trait Store {
    /// Stores `src` (whose size and SHA-256 are known) under `rel`. Never leaves a partial
    /// object under the final name.
    fn put(&self, rel: &str, src: &Path, size: u64, sha: &str, idx: &Index, label: &str, sink: &dyn ProgressSink)
        -> Result<()>;
    /// Reads the stored copy back and returns (size, sha256 hex).
    fn read_back(&self, rel: &str, label: &str, sink: &dyn ProgressSink) -> Result<(u64, String)>;
    fn put_small(&self, rel: &str, data: &[u8]) -> Result<()>;
    fn get_small(&self, rel: &str) -> Result<Vec<u8>>;
    fn delete(&self, rel: &str) -> Result<()>;
    /// Cheap check whether the destination still answers (used after a write error).
    fn reachable(&self) -> bool;
}

pub(crate) fn cancelled_err() -> CamError {
    CamError::Other { msg: "cancelled".into() }
}

/// Reads `r` to the end, reporting progress and honouring cancellation; returns (bytes, sha256 hex).
pub(crate) fn hash_reader(r: &mut dyn Read, total: u64, label: &str, sink: &dyn ProgressSink) -> Result<(u64, String)> {
    let mut h = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    let mut done = 0u64;
    loop {
        if sink.is_cancelled() {
            return Err(cancelled_err());
        }
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        done += n as u64;
        sink.progress(label.to_string(), done, total);
    }
    Ok((done, hex::encode(h.finalize())))
}

pub(crate) fn connect(dest: &Destination, secrets: &dyn SecretStore, hook: Option<WriteHook>,
    multipart: (u64, u64),
) -> Result<Box<dyn Store>> {
    let secret = || -> Result<Option<String>> {
        match &dest.keychain_account {
            Some(acct) => secrets.get(acct),
            None => Ok(None),
        }
    };
    match &dest.kind {
        DestinationKind::Folder { path } => Ok(Box::new(FolderStore::open(PathBuf::from(path), &dest.id, hook, false)?)),
        DestinationKind::Smb { url, username } => {
            let password = secret()?.unwrap_or_default();
            let root = smb::mount(url, username, &password)?;
            Ok(Box::new(FolderStore::open(root, &dest.id, hook, true)?))
        }
        DestinationKind::S3 { endpoint, bucket, region, prefix, access_key_id } => {
            let secret_key = secret()?
                .ok_or_else(|| CamError::Destination { msg: "S3 secret key not found in the Keychain".into() })?;
            Ok(Box::new(S3Store::connect(endpoint, bucket, region, prefix, access_key_id, &secret_key, &dest.id, multipart)?))
        }
    }
}

/// R-027: write, read back and delete "camhub-test-<random>.txt". Returns the file name.
pub(crate) fn test_store(store: &dyn Store) -> Result<String> {
    let name = format!("camhub-test-{}.txt", hex::encode(rand::random::<[u8; 6]>()));
    let data = format!("Kshan destination test {}\n", chrono::Utc::now().to_rfc3339()).into_bytes();
    store.put_small(&name, &data)?;
    let back = store.get_small(&name);
    let del = store.delete(&name);
    let back = back?;
    if back != data {
        return Err(CamError::Destination {
            msg: format!("read back {} bytes that differ from the {} bytes written", back.len(), data.len()),
        });
    }
    del?;
    Ok(name)
}

/// Removes a staged file and its ".part" sibling.
fn remove_staged(p: &Path) {
    let _ = std::fs::remove_file(p);
    let mut part = p.as_os_str().to_owned();
    part.push(".part");
    let _ = std::fs::remove_file(PathBuf::from(part));
}

pub(crate) fn run(
    dir: &Path,
    dests: &[Destination],
    secrets: &dyn SecretStore,
    hook: Option<WriteHook>,
    multipart: (u64, u64),
    idx: &Index,
    source: &dyn BackupSource,
    only: Option<&[String]>,
    sink: Arc<dyn ProgressSink>,
) -> Result<BackupReport> {
    let staging = dir.join("staging");
    std::fs::create_dir_all(&staging)?;
    // Leftovers from an interrupted run are never trusted.
    if let Ok(rd) = std::fs::read_dir(&staging) {
        for e in rd.flatten() {
            let _ = std::fs::remove_file(e.path());
        }
    }

    let mut report = BackupReport {
        copied: 0,
        skipped: 0,
        failed: 0,
        pending_by_destination: Vec::new(),
        errors: Vec::new(),
        cancelled: false,
    };

    let mut stores: Vec<Option<Box<dyn Store>>> = Vec::with_capacity(dests.len());
    for d in dests {
        match connect(d, secrets, hook.clone(), multipart) {
            Ok(s) => stores.push(Some(s)),
            Err(e) => {
                report.errors.push(format!("{}: offline: {e}", d.name));
                stores.push(None);
            }
        }
    }

    let all_clips = source.list()?;
    let clips: Vec<_> = match only {
        Some(paths) => all_clips.iter().filter(|c| paths.contains(&c.path)).cloned().collect(),
        None => all_clips.clone(),
    };
    let total = clips.len() as u64;

    'clips: for (n, clip) in clips.iter().enumerate() {
        if sink.is_cancelled() {
            report.cancelled = true;
            break;
        }
        sink.progress("Backing up clips".into(), n as u64, total);

        let mut needed = Vec::new();
        for (i, d) in dests.iter().enumerate() {
            if stores[i].is_some() && idx.verified_size(&clip.path, &d.id)? != Some(clip.size_bytes) {
                needed.push(i);
            }
        }
        if needed.is_empty() {
            if stores.iter().any(|s| s.is_some()) {
                report.skipped += 1;
            }
            continue;
        }

        let staged = staging.join(format!("{}-{}", hex::encode(rand::random::<[u8; 4]>()), clip.name));
        let fetched = source.fetch(&clip.path, &staged, sink.clone()).and_then(|sha| {
            let size = std::fs::metadata(&staged)?.len();
            if size != clip.size_bytes {
                return Err(CamError::Io {
                    msg: format!("downloaded {size} bytes but the camera lists {}", clip.size_bytes),
                });
            }
            Ok(sha.to_lowercase())
        });
        let sha = match fetched {
            Ok(s) => s,
            Err(e) => {
                remove_staged(&staged);
                if sink.is_cancelled() {
                    report.cancelled = true;
                    break;
                }
                report.failed += needed.len() as u32;
                report.errors.push(format!("{}: download failed: {e}", clip.path));
                continue;
            }
        };

        for i in needed {
            let d = &dests[i];
            let Some(store) = stores[i].as_ref() else { continue };
            let res = store
                .put(&clip.path, &staged, clip.size_bytes, &sha, idx, &format!("Copying {} to {}", clip.name, d.name), sink.as_ref())
                .and_then(|_| store.read_back(&clip.path, &format!("Verifying {} on {}", clip.name, d.name), sink.as_ref()));
            match res {
                Ok((size, hash)) if size == clip.size_bytes && hash == sha => {
                    idx.record_verified(&clip.path, &d.id, size, &sha)?;
                    report.copied += 1;
                }
                Ok((size, hash)) => {
                    idx.remove_verified(&clip.path, &d.id)?;
                    report.failed += 1;
                    report.errors.push(format!(
                        "{}: {}: stored copy does not match the camera file (size {size} vs {}, sha256 {hash} vs {sha})",
                        d.name, clip.path, clip.size_bytes
                    ));
                }
                Err(e) => {
                    if sink.is_cancelled() {
                        report.cancelled = true;
                        remove_staged(&staged);
                        break 'clips;
                    }
                    report.failed += 1;
                    report.errors.push(format!("{}: {}: {e}", d.name, clip.path));
                    if !store.reachable() {
                        report.errors.push(format!("{}: went offline, remaining clips stay pending", d.name));
                        stores[i] = None;
                    }
                }
            }
        }
        remove_staged(&staged);
    }

    for (i, d) in dests.iter().enumerate() {
        let mut count = 0u32;
        for c in &all_clips {
            if idx.verified_size(&c.path, &d.id)? != Some(c.size_bytes) {
                count += 1;
            }
        }
        report.pending_by_destination.push(PendingCount {
            destination_id: d.id.clone(),
            destination_name: d.name.clone(),
            count,
            reachable: stores[i].is_some(),
        });
    }
    if !report.cancelled {
        sink.progress("Backing up clips".into(), total, total);
    }
    Ok(report)
}
