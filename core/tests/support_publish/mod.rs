//! Test helpers: fixture clips made with ffmpeg, a hand-rolled HTTP mock server on
//! 127.0.0.1:0, and a publish environment with in-memory secrets. Offline only.
#![allow(dead_code)]

use camhub_core::publish::{account, Endpoints, MemoryStore, PublishEnv, PublishPlatform, SecretStore};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Writes a `secs`-second 25 fps test clip (testsrc2 + sine) into `dir`.
pub fn make_clip(dir: &Path, name: &str, secs: u32, w: u32, h: u32) -> PathBuf {
    let out = dir.join(name);
    let status = std::process::Command::new(camhub_core::edit::ffmpeg_path())
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(["-f", "lavfi", "-i", &format!("testsrc2=size={w}x{h}:rate=25:duration={secs}")])
        .args(["-f", "lavfi", "-i", &format!("sine=frequency=440:sample_rate=48000:duration={secs}")])
        .args(["-c:v", "h264_videotoolbox", "-allow_sw", "1", "-b:v", "2M", "-g", "25", "-pix_fmt", "yuv420p"])
        .args(["-c:a", "aac", "-b:a", "64k", "-shortest"])
        .arg(&out)
        .status()
        .expect("run ffmpeg");
    assert!(status.success(), "ffmpeg fixture failed");
    out
}

/// A file of `len` pseudo-random bytes.
pub fn make_blob(dir: &Path, name: &str, len: usize) -> PathBuf {
    let p = dir.join(name);
    let data: Vec<u8> = (0..len).map(|i| ((i * 31 + i / 7) % 251) as u8).collect();
    std::fs::write(&p, data).unwrap();
    p
}

#[derive(Debug, Clone)]
pub struct Req {
    pub method: String,
    /// Path with query string.
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// True when the mock dropped the connection after reading only part of the body.
    pub dropped: bool,
}

impl Req {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
    pub fn path_only(&self) -> &str {
        self.path.split('?').next().unwrap_or("")
    }
    pub fn query(&self, key: &str) -> Option<String> {
        let q = self.path.split_once('?')?.1;
        url::form_urlencoded::parse(q.as_bytes())
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.into_owned())
    }
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap_or(serde_json::Value::Null)
    }
    /// Parts of a multipart/form-data body: (name, bytes).
    pub fn multipart(&self) -> Vec<(String, Vec<u8>)> {
        let ct = self.header("content-type").unwrap_or("");
        let boundary = ct.split("boundary=").nth(1).unwrap_or("").trim_matches('"').to_string();
        let delim = format!("--{boundary}").into_bytes();
        let mut parts = Vec::new();
        let b = &self.body;
        let mut starts = Vec::new();
        let mut i = 0;
        while i + delim.len() <= b.len() {
            if b[i..i + delim.len()] == delim[..] {
                starts.push(i);
                i += delim.len();
            } else {
                i += 1;
            }
        }
        for w in starts.windows(2) {
            let seg = &b[w[0] + delim.len() + 2..w[1] - 2]; // skip "\r\n", drop trailing "\r\n"
            let Some(split) = seg.windows(4).position(|x| x == b"\r\n\r\n") else { continue };
            let head = String::from_utf8_lossy(&seg[..split]).to_string();
            let name = head
                .split("name=\"")
                .nth(1)
                .and_then(|s| s.split('"').next())
                .unwrap_or("")
                .to_string();
            parts.push((name, seg[split + 4..].to_vec()));
        }
        parts
    }
}

pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Reply {
    pub fn json(status: u16, v: serde_json::Value) -> Reply {
        Reply {
            status,
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: v.to_string().into_bytes(),
        }
    }
    pub fn empty(status: u16) -> Reply {
        Reply { status, headers: vec![], body: vec![] }
    }
    pub fn with_header(mut self, k: &str, v: &str) -> Reply {
        self.headers.push((k.into(), v.into()));
        self
    }
}

type DropRule = dyn Fn(&Req) -> Option<usize> + Send + Sync;
type Handler = dyn Fn(&Req) -> Reply + Send + Sync;

pub struct MockServer {
    pub url: String,
    pub log: Arc<Mutex<Vec<Req>>>,
}

impl MockServer {
    pub fn start(handler: impl Fn(&Req) -> Reply + Send + Sync + 'static) -> MockServer {
        Self::start_with(|_| None, handler)
    }

    /// `drop_rule` sees the request head (empty body); returning Some(n) makes the mock read
    /// only n body bytes, hand them to `handler` with `dropped = true`, and close the socket
    /// without replying.
    pub fn start_with(
        drop_rule: impl Fn(&Req) -> Option<usize> + Send + Sync + 'static,
        handler: impl Fn(&Req) -> Reply + Send + Sync + 'static,
    ) -> MockServer {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let log = Arc::new(Mutex::new(Vec::new()));
        let drop_rule: Arc<DropRule> = Arc::new(drop_rule);
        let handler: Arc<Handler> = Arc::new(handler);
        let log2 = log.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let (d, h, l) = (drop_rule.clone(), handler.clone(), log2.clone());
                std::thread::spawn(move || {
                    let _ = serve(stream, &*d, &*h, &l);
                });
            }
        });
        MockServer { url, log }
    }

    pub fn requests(&self) -> Vec<Req> {
        self.log.lock().unwrap().clone()
    }

    /// "METHOD /path" for each request, in order.
    pub fn calls(&self) -> Vec<String> {
        self.requests()
            .iter()
            .map(|r| format!("{} {}", r.method, r.path_only()))
            .collect()
    }
}

fn serve(stream: TcpStream, drop_rule: &DropRule, handler: &Handler, log: &Mutex<Vec<Req>>) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut it = line.split_whitespace();
    let method = it.next().unwrap_or("").to_string();
    let path = it.next().unwrap_or("").to_string();
    let mut headers = Vec::new();
    loop {
        let mut l = String::new();
        if reader.read_line(&mut l)? == 0 {
            break;
        }
        let l = l.trim_end();
        if l.is_empty() {
            break;
        }
        if let Some((k, v)) = l.split_once(':') {
            headers.push((k.trim().to_lowercase(), v.trim().to_string()));
        }
    }
    let mut req = Req { method, path, headers, body: Vec::new(), dropped: false };
    let chunked = req
        .header("transfer-encoding")
        .map(|v| v.eq_ignore_ascii_case("chunked"))
        .unwrap_or(false);
    let len: usize = req.header("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
    if let Some(n) = drop_rule(&req) {
        let mut buf = vec![0u8; n.min(len)];
        reader.read_exact(&mut buf)?;
        req.body = buf;
        req.dropped = true;
        let _ = handler(&req);
        log.lock().unwrap().push(req);
        let _ = stream.shutdown(std::net::Shutdown::Both);
        return Ok(());
    }
    if chunked {
        loop {
            let mut size = String::new();
            reader.read_line(&mut size)?;
            let n = usize::from_str_radix(size.trim().split(';').next().unwrap_or("0"), 16).unwrap_or(0);
            let mut buf = vec![0u8; n + 2];
            reader.read_exact(&mut buf)?;
            if n == 0 {
                break;
            }
            req.body.extend_from_slice(&buf[..n]);
        }
    } else {
        let mut buf = vec![0u8; len];
        reader.read_exact(&mut buf)?;
        req.body = buf;
    }
    let reply = handler(&req);
    log.lock().unwrap().push(req);
    let mut out = format!("HTTP/1.1 {} X\r\nContent-Length: {}\r\nConnection: close\r\n", reply.status, reply.body.len());
    for (k, v) in &reply.headers {
        out.push_str(&format!("{k}: {v}\r\n"));
    }
    out.push_str("\r\n");
    let mut s = stream;
    s.write_all(out.as_bytes())?;
    s.write_all(&reply.body)?;
    s.flush()?;
    Ok(())
}

pub const TOKEN: &str = "tok_TESTSECRET_123";

/// Publish env against one mock base URL, with signed-in tokens in a memory store.
pub fn test_env(base: &str, data_dir: &Path) -> (PublishEnv, Arc<MemoryStore>) {
    let store = Arc::new(MemoryStore::new());
    let far = (chrono::Utc::now().timestamp() + 30 * 86400).to_string();
    for p in [PublishPlatform::YouTube, PublishPlatform::Instagram, PublishPlatform::X] {
        store.set(&account(p, "access"), &format!("{TOKEN}_{}", p.key())).unwrap();
        store.set(&account(p, "refresh"), "refresh_TESTSECRET").unwrap();
        store.set(&account(p, "expires"), &far).unwrap();
    }
    store.set(&account(PublishPlatform::Instagram, "user_id"), "1784").unwrap();
    let env = PublishEnv {
        endpoints: Endpoints::all_at(base),
        store: store.clone(),
        data_dir: data_dir.to_path_buf(),
        youtube_chunk: 256 * 1024,
        x_chunk: 64 * 1024,
        poll_interval: Duration::from_millis(5),
        max_polls: 20,
        retry_delay: Duration::from_millis(5),
    };
    (env, store)
}

/// Temp dir used as CAMHUB_DATA_DIR for the test process.
pub fn data_dir() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    std::env::set_var("CAMHUB_DATA_DIR", d.path());
    d
}
