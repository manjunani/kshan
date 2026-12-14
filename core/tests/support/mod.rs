//! Shared helpers for the backup tests: a fake camera, cancelling sinks and an in-process S3 server.
#![allow(dead_code)]

use camhub_core::backup::{BackupManager, BackupSource, MemoryStore};
use camhub_core::camera::{MediaItem, MediaKind};
use camhub_core::common::ProgressSink;
use camhub_core::error::{CamError, Result};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// A temp data dir; also points CAMHUB_DATA_DIR at a temp dir so nothing reaches the real one.
pub fn manager() -> (tempfile::TempDir, BackupManager) {
    let dir = tempfile::tempdir().unwrap();
    if std::env::var("CAMHUB_DATA_DIR").is_err() {
        let guard = std::env::temp_dir().join(format!("camhub-test-data-{}", std::process::id()));
        std::env::set_var("CAMHUB_DATA_DIR", guard);
    }
    let mut m = BackupManager::new(dir.path().join("data"), Arc::new(MemoryStore::default()));
    // Every progress event, so label-based cancels fire at exact byte counts.
    m.set_progress_interval(std::time::Duration::ZERO);
    (dir, m)
}

/// Deterministic pseudo-random bytes.
pub fn bytes(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut v = Vec::with_capacity(len + 8);
    while v.len() < len {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        v.extend_from_slice(&x.to_le_bytes());
    }
    v.truncate(len);
    v
}

pub fn sha_hex(b: &[u8]) -> String {
    hex::encode(Sha256::digest(b))
}

/// Fake camera backed by a folder laid out like DCIM ("100GOPRO/GX01xxxx.MP4").
pub struct FakeSource {
    pub root: PathBuf,
    pub fetches: AtomicUsize,
    /// When set, a download fails (like a pulled cable) after this many bytes.
    pub fail_after: Mutex<Option<u64>>,
    /// Sleep before each read (slow camera).
    pub read_delay: Mutex<Option<std::time::Duration>>,
    /// Paths whose delete the camera refuses.
    pub refuse_delete: Mutex<Vec<String>>,
    /// Offsets of ranged opens (`open_at` with offset > 0), in order.
    pub range_requests: Mutex<Vec<u64>>,
    /// When true the camera ignores Range and sends the whole file (HTTP 200).
    pub ignore_range: std::sync::atomic::AtomicBool,
}

impl FakeSource {
    pub fn new(root: &Path) -> Self {
        Self { root: root.to_path_buf(), fetches: AtomicUsize::new(0), fail_after: Mutex::new(None),
            read_delay: Mutex::new(None), refuse_delete: Mutex::new(Vec::new()),
            range_requests: Mutex::new(Vec::new()), ignore_range: Default::default() }
    }

    pub fn add(&self, path: &str, data: &[u8]) {
        let p = self.root.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, data).unwrap();
    }
}

impl BackupSource for FakeSource {
    fn list(&self) -> Result<Vec<MediaItem>> {
        let mut out = Vec::new();
        for folder in std::fs::read_dir(&self.root)? {
            let folder = folder?;
            for f in std::fs::read_dir(folder.path())? {
                let f = f?;
                let folder_name = folder.file_name().to_string_lossy().into_owned();
                let name = f.file_name().to_string_lossy().into_owned();
                out.push(MediaItem {
                    path: format!("{folder_name}/{name}"),
                    folder: folder_name,
                    name,
                    kind: MediaKind::Video,
                    created_unix: 0,
                    size_bytes: f.metadata()?.len(),
                    lrv_size: None,
                });
            }
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(out)
    }

    fn open(&self, path: &str) -> Result<Box<dyn Read + Send>> {
        self.fetches.fetch_add(1, Ordering::SeqCst);
        let fail_after = *self.fail_after.lock().unwrap();
        let file = std::fs::File::open(self.root.join(path))?;
        Ok(Box::new(FakeStream { file, done: 0, fail_after, delay: *self.read_delay.lock().unwrap() }))
    }

    fn open_at(&self, path: &str, offset: u64) -> Result<(Box<dyn Read + Send>, u64)> {
        use std::io::{Seek, SeekFrom};
        if offset == 0 {
            return Ok((self.open(path)?, 0));
        }
        self.fetches.fetch_add(1, Ordering::SeqCst);
        self.range_requests.lock().unwrap().push(offset);
        let mut file = std::fs::File::open(self.root.join(path))?;
        let at = if self.ignore_range.load(Ordering::SeqCst) { 0 } else { offset };
        file.seek(SeekFrom::Start(at))?;
        let fail_after = *self.fail_after.lock().unwrap();
        Ok((Box::new(FakeStream { file, done: 0, fail_after, delay: *self.read_delay.lock().unwrap() }), at))
    }

    fn delete(&self, path: &str) -> Result<()> {
        if self.refuse_delete.lock().unwrap().iter().any(|p| p == path) {
            return Err(CamError::Camera { status: 500, msg: "busy".into() });
        }
        std::fs::remove_file(self.root.join(path))?;
        Ok(())
    }
}

/// Reads the fake camera file in small pieces; fails like a pulled cable after `fail_after` bytes.
struct FakeStream {
    file: std::fs::File,
    done: u64,
    fail_after: Option<u64>,
    delay: Option<std::time::Duration>,
}

impl Read for FakeStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if let Some(limit) = self.fail_after {
            if self.done >= limit {
                return Err(std::io::Error::new(std::io::ErrorKind::ConnectionReset, "connection reset (cable pulled)"));
            }
        }
        if let Some(d) = self.delay {
            std::thread::sleep(d);
        }
        let n = buf.len().min(256 * 1024);
        let n = self.file.read(&mut buf[..n])?;
        self.done += n as u64;
        Ok(n)
    }
}

/// Cancels once a progress label starting with `prefix` reports at least `after` bytes.
pub struct CancelAfter {
    pub prefix: String,
    pub after: u64,
    pub hit: std::sync::atomic::AtomicBool,
}

impl CancelAfter {
    pub fn new(prefix: &str, after: u64) -> Arc<Self> {
        Arc::new(Self { prefix: prefix.into(), after, hit: Default::default() })
    }
}

impl ProgressSink for CancelAfter {
    fn progress(&self, label: String, done: u64, _total: u64) {
        if label.starts_with(&self.prefix) && done >= self.after {
            self.hit.store(true, Ordering::SeqCst);
        }
    }
    fn is_cancelled(&self) -> bool {
        self.hit.load(Ordering::SeqCst)
    }
}

/// Files under `dir` (recursive), relative paths.
pub fn files_under(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    fn walk(base: &Path, d: &Path, out: &mut Vec<String>) {
        if let Ok(rd) = std::fs::read_dir(d) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(base, &p, out);
                } else {
                    out.push(p.strip_prefix(base).unwrap().to_string_lossy().into_owned());
                }
            }
        }
    }
    walk(dir, dir, &mut out);
    out.sort();
    out
}

pub const S3_KEY: &str = "AKCAMHUBTEST";
pub const S3_SECRET: &str = "camhub-test-secret-Zq81";
pub const S3_BUCKET: &str = "camhub";

/// In-process S3 server (s3s-fs) on 127.0.0.1. Counts UploadPart requests.
pub struct S3Server {
    pub endpoint: String,
    pub part_uploads: Arc<AtomicU64>,
    pub root: tempfile::TempDir,
    _rt: tokio::runtime::Runtime,
}

pub fn start_s3() -> S3Server {
    use hyper_util::rt::{TokioExecutor, TokioIo};
    use hyper_util::server::conn::auto::Builder as ConnBuilder;
    use s3s::service::S3ServiceBuilder;

    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join(S3_BUCKET)).unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let fs = s3s_fs::FileSystem::new(root.path()).unwrap();
    let mut b = S3ServiceBuilder::new(fs);
    b.set_auth(s3s::auth::SimpleAuth::from_single(S3_KEY, S3_SECRET));
    let service = b.build();
    let listener = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let addr = listener.local_addr().unwrap();
    let counter = Arc::new(AtomicU64::new(0));
    let c2 = counter.clone();
    rt.spawn(async move {
        loop {
            let Ok((sock, _)) = listener.accept().await else { continue };
            let svc = service.clone();
            let c = c2.clone();
            tokio::spawn(async move {
                let f = hyper::service::service_fn(move |req: hyper::Request<hyper::body::Incoming>| {
                    if req.method() == hyper::Method::PUT
                        && req.uri().query().is_some_and(|q| q.contains("partNumber=") && q.contains("uploadId="))
                    {
                        c.fetch_add(1, Ordering::SeqCst);
                    }
                    let svc = svc.clone();
                    async move { hyper::service::Service::call(&svc, req).await }
                });
                let _ = ConnBuilder::new(TokioExecutor::new()).serve_connection(TokioIo::new(sock), f).await;
            });
        }
    });
    S3Server { endpoint: format!("http://{addr}"), part_uploads: counter, root, _rt: rt }
}
