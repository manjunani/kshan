//! The backup run (v2). Each clip is read once from the source and streamed to every destination
//! that needs it at the same time; nothing is staged on the Mac.
//!
//! Per clip: one reader thread reads the source stream, hashes it (SHA-256) and pushes 4 MiB chunks
//! into one bounded channel per destination (capacity [`CHANNEL_CAP`]), so memory stays bounded
//! whatever the clip size. One writer thread per destination writes the chunks (folder/SMB:
//! `<final>.part`, fsync, rename; S3: single PUT or multipart from the chunks), then reads the copy
//! back and hashes it. The run records a copy as verified only when the size and SHA-256 read back
//! equal what the reader saw. A failing writer drops its channel and the others go on; the reader
//! never waits on a dead writer (a send to a dropped receiver returns at once).

use super::folder::FolderStore;
use super::index::Index;
use super::s3::S3Store;
use super::{
    smb, BackupEvent, BackupObserver, BackupPhase, BackupReport, BackupSource, Destination, DestinationKind,
    PendingCount, SecretStore, WriteHook,
};
use crate::camera::MediaItem;
use crate::error::{CamError, Result};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Size of one chunk read from the source.
pub const CHUNK: usize = 4 * 1024 * 1024;
/// Chunks that may wait in one destination's channel.
pub const CHANNEL_CAP: usize = 4;
/// Read-back buffer.
const READ_BUF: usize = 1024 * 1024;
/// Sleep step while paused, and the longest a writer waits before re-checking cancel/pause.
pub(crate) const PAUSE_STEP: Duration = Duration::from_millis(200);
/// Default minimum time between two byte-progress events of one clip/destination stream.
pub const PROGRESS_INTERVAL: Duration = Duration::from_millis(200);

/// Test hook called by a writer after each chunk: (destination id, bytes written so far). An
/// `Err` makes that writer fail like a disk error.
pub type ChunkHook = Arc<dyn Fn(&str, u64) -> std::result::Result<(), String> + Send + Sync>;

/// Counts chunk buffers alive at once (for the memory-bound test).
#[derive(Default)]
pub struct ChunkStats {
    live: AtomicUsize,
    peak: AtomicUsize,
}

impl ChunkStats {
    pub fn peak(&self) -> usize {
        self.peak.load(Ordering::SeqCst)
    }
    pub fn reset(&self) {
        self.peak.store(self.live.load(Ordering::SeqCst), Ordering::SeqCst);
    }
}

pub(crate) struct Chunk {
    pub data: Vec<u8>,
    stats: Arc<ChunkStats>,
}

impl Chunk {
    fn new(data: Vec<u8>, stats: Arc<ChunkStats>) -> Self {
        let now = stats.live.fetch_add(1, Ordering::SeqCst) + 1;
        stats.peak.fetch_max(now, Ordering::SeqCst);
        Self { data, stats }
    }
}

impl Drop for Chunk {
    fn drop(&mut self) {
        self.stats.live.fetch_sub(1, Ordering::SeqCst);
    }
}

enum Msg {
    Chunk(Arc<Chunk>),
    /// All bytes sent; the source's SHA-256 hex.
    End(String),
}

/// Progress and stop checks for one stream (read, write or read-back).
pub(crate) trait Tick: Sync {
    fn tick(&self, done: u64, total: u64);
    /// Blocks while paused; true when the job should stop.
    fn stop(&self) -> bool;
}

/// A connected destination. Shared by the writer threads of one run.
pub(crate) trait Store: Send + Sync {
    /// Starts storing `rel` (`size` bytes). Nothing shows under the final name before
    /// [`ObjectWriter::finish`].
    fn begin(&self, rel: &str, size: u64) -> Result<Box<dyn ObjectWriter + '_>>;
    /// Reads the stored copy back and returns (size, sha256 hex).
    fn read_back(&self, rel: &str, tick: &dyn Tick) -> Result<(u64, String)>;
    fn put_small(&self, rel: &str, data: &[u8]) -> Result<()>;
    fn get_small(&self, rel: &str) -> Result<Vec<u8>>;
    fn delete(&self, rel: &str) -> Result<()>;
    /// Cheap check whether the destination still answers (used after a write error).
    fn reachable(&self) -> bool;
}

/// One object being written. Dropping it without `finish` discards the partial copy.
pub(crate) trait ObjectWriter {
    fn write(&mut self, data: &[u8]) -> Result<()>;
    /// All bytes written; `sha` is the source's SHA-256. Makes the copy visible under its name.
    fn finish(self: Box<Self>, sha: &str) -> Result<()>;
}

pub(crate) fn cancelled_err() -> CamError {
    CamError::Other { msg: "cancelled".into() }
}

/// Reads `r` to the end, reporting progress and honouring pause/cancel; returns (bytes, sha256 hex).
pub(crate) fn hash_reader(r: &mut dyn Read, total: u64, tick: &dyn Tick) -> Result<(u64, String)> {
    let mut h = Sha256::new();
    let mut buf = vec![0u8; READ_BUF];
    let mut done = 0u64;
    loop {
        if tick.stop() {
            return Err(cancelled_err());
        }
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        done += n as u64;
        tick.tick(done, total);
    }
    Ok((done, hex::encode(h.finalize())))
}

/// Lowers the current thread to the utility QoS class so the Mac stays responsive.
pub(crate) fn low_qos() {
    #[cfg(target_os = "macos")]
    // SAFETY: only changes the scheduling class of the calling thread.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0);
    }
}

pub(crate) fn connect(
    dest: &Destination,
    secrets: &dyn SecretStore,
    hook: Option<WriteHook>,
    multipart: (u64, u64),
    index_path: &Path,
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
            Ok(Box::new(S3Store::connect(
                endpoint,
                bucket,
                region,
                prefix,
                access_key_id,
                &secret_key,
                &dest.id,
                multipart,
                index_path.to_path_buf(),
            )?))
        }
    }
}

/// write, read back and delete "camhub-test-<random>.txt". Returns the file name.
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

/// Pause/cancel and event delivery shared by every thread of a run.
pub(crate) struct Ctl<'a> {
    pub obs: &'a dyn BackupObserver,
    pub interval: Duration,
}

impl Ctl<'_> {
    pub fn cancelled(&self) -> bool {
        self.obs.is_cancelled()
    }
    /// Sleeps in 200 ms steps while paused. True when the run is cancelled.
    pub fn wait_paused(&self) -> bool {
        loop {
            if self.obs.is_cancelled() {
                return true;
            }
            if !self.obs.is_paused() {
                return false;
            }
            std::thread::sleep(PAUSE_STEP);
        }
    }
}

/// Throttled byte-progress events for one stream.
struct Meter<'a> {
    ctl: &'a Ctl<'a>,
    tmpl: BackupEvent,
    phase: BackupPhase,
    start: Instant,
    last: Mutex<Option<Instant>>,
}

impl<'a> Meter<'a> {
    fn new(ctl: &'a Ctl<'a>, tmpl: &BackupEvent, phase: BackupPhase) -> Self {
        Self { ctl, tmpl: tmpl.clone(), phase, start: Instant::now(), last: Mutex::new(None) }
    }

    fn emit(&self, done: u64, total: u64, force: bool) {
        let now = Instant::now();
        {
            let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
            if !force && last.is_some_and(|l| now.duration_since(l) < self.ctl.interval) {
                return;
            }
            *last = Some(now);
        }
        let ms = now.duration_since(self.start).as_millis().max(1) as u64;
        let mut e = self.tmpl.clone();
        e.phase = self.phase.clone();
        e.bytes_done = done;
        e.bytes_total = total;
        e.bytes_per_sec = done.saturating_mul(1000) / ms;
        self.ctl.obs.event(e);
    }
}

impl Tick for Meter<'_> {
    fn tick(&self, done: u64, total: u64) {
        self.emit(done, total, done == total);
    }
    fn stop(&self) -> bool {
        self.ctl.wait_paused()
    }
}

fn event(tmpl: &BackupEvent, phase: BackupPhase, done: u64, message: Option<String>) -> BackupEvent {
    let mut e = tmpl.clone();
    e.phase = phase;
    e.bytes_done = done;
    e.message = message;
    e
}

/// Reader thread: streams the clip into every channel and returns (bytes, sha256 hex).
fn read_clip(
    ctl: &Ctl,
    source: &dyn BackupSource,
    clip: &MediaItem,
    mut txs: Vec<Option<SyncSender<Msg>>>,
    tmpl: &BackupEvent,
    stats: Arc<ChunkStats>,
) -> Result<(u64, String)> {
    let meter = Meter::new(ctl, tmpl, BackupPhase::Reading);
    let total = clip.size_bytes;
    meter.emit(0, total, true);
    let mut r = source.open(&clip.path)?;
    let mut h = Sha256::new();
    let mut done = 0u64;
    loop {
        if ctl.wait_paused() {
            return Err(cancelled_err());
        }
        if txs.iter().all(Option::is_none) {
            return Err(CamError::Destination { msg: "every destination failed".into() });
        }
        let mut buf = vec![0u8; CHUNK];
        let mut filled = 0;
        while filled < CHUNK {
            let n = r.read(&mut buf[filled..]).map_err(|e| CamError::Network { msg: e.to_string() })?;
            if n == 0 {
                break;
            }
            filled += n;
        }
        if filled == 0 {
            break;
        }
        buf.truncate(filled);
        h.update(&buf);
        done += filled as u64;
        let chunk = Arc::new(Chunk::new(buf, stats.clone()));
        for slot in txs.iter_mut() {
            if let Some(tx) = slot {
                // Blocks while that writer's channel is full; returns at once when it is gone.
                if tx.send(Msg::Chunk(chunk.clone())).is_err() {
                    *slot = None;
                }
            }
        }
        drop(chunk);
        meter.emit(done, total, false);
    }
    if done != total {
        return Err(CamError::Io { msg: format!("read {done} bytes but the camera lists {total}") });
    }
    let sha = hex::encode(h.finalize());
    for tx in txs.into_iter().flatten() {
        let _ = tx.send(Msg::End(sha.clone()));
    }
    meter.emit(done, total, true);
    Ok((done, sha))
}

/// Writer thread: stores the chunks, then reads the copy back. Returns (size, sha256) read back.
fn write_clip(
    ctl: &Ctl,
    store: &dyn Store,
    dest_id: &str,
    clip: &MediaItem,
    rx: Receiver<Msg>,
    tmpl: &BackupEvent,
    hook: Option<ChunkHook>,
) -> Result<(u64, String)> {
    let total = clip.size_bytes;
    let meter = Meter::new(ctl, tmpl, BackupPhase::Copying);
    meter.emit(0, total, true);
    let mut w = store.begin(&clip.path, total)?;
    let mut done = 0u64;
    let sha = loop {
        if ctl.wait_paused() {
            return Err(cancelled_err());
        }
        match rx.recv_timeout(PAUSE_STEP) {
            Ok(Msg::Chunk(c)) => {
                w.write(&c.data)?;
                done += c.data.len() as u64;
                drop(c);
                if let Some(h) = &hook {
                    h(dest_id, done).map_err(|m| CamError::Io { msg: m })?;
                }
                meter.emit(done, total, false);
            }
            Ok(Msg::End(sha)) => break sha,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => {
                return Err(CamError::Other { msg: "the source stream stopped".into() })
            }
        }
    };
    drop(rx);
    meter.emit(done, total, true);
    if ctl.cancelled() {
        return Err(cancelled_err());
    }
    w.finish(&sha)?;
    let verify = Meter::new(ctl, tmpl, BackupPhase::Verifying);
    verify.emit(0, total, true);
    store.read_back(&clip.path, &verify)
}

type StreamResult = (Result<(u64, String)>, Vec<Result<(u64, String)>>);

/// Streams one clip to `targets` at once.
fn stream_clip(
    ctl: &Ctl,
    source: &dyn BackupSource,
    clip: &MediaItem,
    targets: &[(&Destination, &dyn Store)],
    tmpl: &BackupEvent,
    hook: Option<ChunkHook>,
    stats: Arc<ChunkStats>,
) -> StreamResult {
    let mut txs = Vec::with_capacity(targets.len());
    let mut rxs = Vec::with_capacity(targets.len());
    for _ in targets {
        let (tx, rx) = sync_channel::<Msg>(CHANNEL_CAP);
        txs.push(Some(tx));
        rxs.push(rx);
    }
    let panicked = || CamError::Other { msg: "backup thread panicked".into() };
    std::thread::scope(|s| {
        let reader = s.spawn(move || {
            low_qos();
            read_clip(ctl, source, clip, txs, tmpl, stats)
        });
        let writers: Vec<_> = targets
            .iter()
            .zip(rxs)
            .map(|((d, store), rx)| {
                let mut t = tmpl.clone();
                t.destination_id = Some(d.id.clone());
                t.destination_name = Some(d.name.clone());
                let hook = hook.clone();
                let store: &dyn Store = *store;
                s.spawn(move || {
                    low_qos();
                    write_clip(ctl, store, &d.id, clip, rx, &t, hook)
                })
            })
            .collect();
        let r = reader.join().unwrap_or_else(|_| Err(panicked()));
        let w = writers.into_iter().map(|h| h.join().unwrap_or_else(|_| Err(panicked()))).collect();
        (r, w)
    })
}

pub(crate) struct RunOpts<'a> {
    pub dests: &'a [Destination],
    pub secrets: &'a dyn SecretStore,
    pub hook: Option<WriteHook>,
    pub chunk_hook: Option<ChunkHook>,
    pub multipart: (u64, u64),
    pub index_path: PathBuf,
    pub interval: Duration,
    pub stats: Arc<ChunkStats>,
}

pub(crate) fn run(
    o: &RunOpts,
    idx: &Index,
    source: &dyn BackupSource,
    only: Option<&[String]>,
    obs: &dyn BackupObserver,
) -> Result<BackupReport> {
    let ctl = Ctl { obs, interval: o.interval };
    let dests = o.dests;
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
        match connect(d, o.secrets, o.hook.clone(), o.multipart, &o.index_path) {
            Ok(s) => stores.push(Some(s)),
            Err(e) => {
                report.errors.push(format!("{}: offline: {e}", d.name));
                stores.push(None);
            }
        }
    }

    let all_clips = source.list()?;
    let clips: Vec<MediaItem> = match only {
        Some(paths) => all_clips.iter().filter(|c| paths.contains(&c.path)).cloned().collect(),
        None => all_clips.clone(),
    };
    let count = clips.len() as u32;
    let tmpl_for = |k: usize, c: &MediaItem| BackupEvent {
        clip_path: c.path.clone(),
        clip_name: c.name.clone(),
        destination_id: None,
        destination_name: None,
        phase: BackupPhase::Queued,
        bytes_done: 0,
        bytes_total: c.size_bytes,
        bytes_per_sec: 0,
        message: None,
        clip_index: k as u32,
        clip_count: count,
    };
    for (k, c) in clips.iter().enumerate() {
        obs.event(tmpl_for(k, c));
    }

    for (k, clip) in clips.iter().enumerate() {
        if ctl.wait_paused() {
            report.cancelled = true;
            break;
        }
        let tmpl = tmpl_for(k, clip);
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
            obs.event(event(&tmpl, BackupPhase::Skipped, 0, Some("already backed up".into())));
            continue;
        }

        let targets: Vec<(&Destination, &dyn Store)> =
            needed.iter().map(|&i| (&dests[i], stores[i].as_deref().expect("connected"))).collect();
        let (read, writes) = stream_clip(&ctl, source, clip, &targets, &tmpl, o.chunk_hook.clone(), o.stats.clone());
        let mut clip_ok = true;
        match read {
            Err(e) => {
                if ctl.cancelled() {
                    report.cancelled = true;
                    break;
                }
                // A failing source fails every copy; a reader stopped because every writer
                // failed is reported per destination below.
                if !matches!(&e, CamError::Destination { msg } if msg == "every destination failed") {
                    report.failed += needed.len() as u32;
                    report.errors.push(format!("{}: download failed: {e}", clip.path));
                    obs.event(event(&tmpl, BackupPhase::Failed, 0, Some(format!("download failed: {e}"))));
                    continue;
                }
                for (&i, w) in needed.iter().zip(writes) {
                    let d = &dests[i];
                    let msg = match w {
                        Err(e) => e.to_string(),
                        Ok(_) => "stopped".to_string(),
                    };
                    report.failed += 1;
                    report.errors.push(format!("{}: {}: {msg}", d.name, clip.path));
                    let mut ev = event(&tmpl, BackupPhase::Failed, 0, Some(msg));
                    ev.destination_id = Some(d.id.clone());
                    ev.destination_name = Some(d.name.clone());
                    obs.event(ev);
                    if !stores[i].as_ref().is_some_and(|s| s.reachable()) {
                        stores[i] = None;
                    }
                }
                obs.event(event(&tmpl, BackupPhase::Failed, 0, Some("every destination failed".into())));
                continue;
            }
            Ok((size, sha)) => {
                let mut stop = false;
                for (&i, w) in needed.iter().zip(writes) {
                    let d = &dests[i];
                    let mut ev = tmpl.clone();
                    ev.destination_id = Some(d.id.clone());
                    ev.destination_name = Some(d.name.clone());
                    ev.bytes_done = size;
                    match w {
                        Ok((s2, h2)) if s2 == size && h2 == sha => {
                            idx.record_verified(&clip.path, &d.id, size, &sha)?;
                            report.copied += 1;
                            ev.phase = BackupPhase::Done;
                        }
                        Ok((s2, h2)) => {
                            idx.remove_verified(&clip.path, &d.id)?;
                            report.failed += 1;
                            clip_ok = false;
                            let msg = format!(
                                "stored copy does not match the camera file (size {s2} vs {size}, sha256 {h2} vs {sha})"
                            );
                            report.errors.push(format!("{}: {}: {msg}", d.name, clip.path));
                            ev.phase = BackupPhase::Failed;
                            ev.message = Some(msg);
                        }
                        Err(e) => {
                            if ctl.cancelled() {
                                stop = true;
                                continue;
                            }
                            report.failed += 1;
                            clip_ok = false;
                            report.errors.push(format!("{}: {}: {e}", d.name, clip.path));
                            ev.phase = BackupPhase::Failed;
                            ev.message = Some(e.to_string());
                            if !stores[i].as_ref().is_some_and(|s| s.reachable()) {
                                report.errors.push(format!("{}: went offline, remaining clips stay pending", d.name));
                                stores[i] = None;
                            }
                        }
                    }
                    obs.event(ev);
                }
                if stop {
                    report.cancelled = true;
                    break;
                }
                let phase = if clip_ok { BackupPhase::Done } else { BackupPhase::Failed };
                obs.event(event(&tmpl, phase, size, None));
            }
        }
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
    Ok(report)
}
