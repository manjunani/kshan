//! Shared helpers for the kshan-mcp tests: build the binary, speak JSON-RPC to it over stdio.
#![allow(dead_code)]

use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

/// Builds kshan-mcp (a no-op when up to date) and returns its path in the target directory.
pub fn mcp_binary() -> std::path::PathBuf {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf();
    let args = ["build", "-q", "-p", "camhub-mcp"];
    let st = Command::new(cargo).args(&args).current_dir(&root).status().unwrap();
    assert!(st.success(), "building kshan-mcp failed");
    // `cargo build` puts binaries in <target>/debug, wherever the test binary itself lives
    // (newer Cargo keeps test binaries under a separate build directory).
    let target = std::env::var_os("CARGO_TARGET_DIR").map(std::path::PathBuf::from).unwrap_or_else(|| root.join("target"));
    let bin = target.join("debug").join("kshan-mcp");
    assert!(bin.exists(), "kshan-mcp not found at {}", bin.display());
    bin
}

pub struct Server {
    pub child: Child,
    pub stdin: ChildStdin,
    pub rx: Receiver<Value>,
    pub early: HashMap<i64, Value>,
}

impl Server {
    pub fn send(&mut self, v: Value) {
        writeln!(self.stdin, "{v}").unwrap();
        self.stdin.flush().unwrap();
    }

    pub fn wait(&mut self, id: i64, within: Duration) -> Value {
        if let Some(v) = self.early.remove(&id) {
            return v;
        }
        let deadline = Instant::now() + within;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let v = self.rx.recv_timeout(left).unwrap_or_else(|_| panic!("no reply to id {id}"));
            match v.get("id").and_then(|x| x.as_i64()) {
                Some(i) if i == id => return v,
                Some(i) => {
                    self.early.insert(i, v);
                }
                None => {}
            }
        }
    }

    pub fn call(&mut self, id: i64, method: &str, params: Value) -> Value {
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        self.wait(id, Duration::from_secs(20))
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn result_text(v: &Value) -> String {
    v["result"]["content"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c.get("text").and_then(|t| t.as_str()))
        .collect::<Vec<_>>()
        .join("\n")
}

impl Server {
    /// Starts kshan-mcp with `envs` and sends initialize as `client`.
    pub fn start(envs: &[(&str, &std::ffi::OsStr)], client: &str) -> Server {
        let mut cmd = Command::new(mcp_binary());
        for (k, v) in envs {
            cmd.env(k, v);
        }
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let v: Value = serde_json::from_str(&line).expect("server wrote a non-JSON line");
                if tx.send(v).is_err() {
                    break;
                }
            }
        });
        let mut s = Server { child, stdin, rx, early: HashMap::new() };
        let init = s.call(1, "initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": client, "version": "1" } }));
        assert_eq!(init["result"]["serverInfo"]["name"], "kshan-mcp");
        s.send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
        s
    }
}
