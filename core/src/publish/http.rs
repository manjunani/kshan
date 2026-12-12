//! Small blocking HTTP helper over reqwest: raw status/headers/body, form and multipart bodies.

use crate::error::{CamError, Result};
use std::time::Duration;

pub struct Http {
    client: reqwest::blocking::Client,
}

#[derive(Debug)]
pub struct Resp {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Resp {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
    pub fn json(&self) -> Result<serde_json::Value> {
        if self.body.is_empty() {
            return Ok(serde_json::Value::Null);
        }
        Ok(serde_json::from_slice(&self.body)?)
    }
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
    pub fn text(&self) -> String {
        let t = String::from_utf8_lossy(&self.body);
        t.chars().take(500).collect()
    }
}

/// A body plus its content type.
pub enum Body {
    Empty,
    Json(serde_json::Value),
    Form(Vec<(String, String)>),
    Raw { content_type: String, bytes: Vec<u8> },
    /// `len` bytes of a file from `offset`, streamed.
    File { content_type: String, path: std::path::PathBuf, offset: u64, len: u64 },
}

impl Http {
    pub fn new() -> Self {
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(600))
            .connect_timeout(Duration::from_secs(20))
            .user_agent(concat!("Kshan/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("http client");
        Http { client }
    }

    /// Sends a request. Network failures are `CamError::Network`; HTTP error statuses are
    /// returned as a `Resp` for the caller to judge.
    pub fn send(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, String)],
        body: Body,
    ) -> Result<Resp> {
        let m = reqwest::Method::from_bytes(method.as_bytes())
            .map_err(|e| CamError::Other { msg: e.to_string() })?;
        let mut req = self.client.request(m, url);
        for (k, v) in headers {
            req = req.header(*k, v.as_str());
        }
        req = match body {
            Body::Empty => req,
            Body::Json(v) => req
                .header("Content-Type", "application/json")
                .body(serde_json::to_vec(&v)?),
            Body::Form(pairs) => req
                .header("Content-Type", "application/x-www-form-urlencoded")
                .body(form_encode(&pairs)),
            Body::Raw { content_type, bytes } => req.header("Content-Type", content_type).body(bytes),
            Body::File { content_type, path, offset, len } => {
                use std::io::{Read, Seek, SeekFrom};
                let mut f = std::fs::File::open(&path)?;
                f.seek(SeekFrom::Start(offset))?;
                req.header("Content-Type", content_type)
                    .body(reqwest::blocking::Body::sized(f.take(len), len))
            }
        };
        let resp = req.send().map_err(|e| CamError::Network { msg: error_chain(&e) })?;
        let status = resp.status().as_u16();
        let headers = resp
            .headers()
            .iter()
            .map(|(k, v)| (k.as_str().to_string(), v.to_str().unwrap_or("").to_string()))
            .collect();
        let body = resp
            .bytes()
            .map_err(|e| CamError::Network { msg: error_chain(&e) })?
            .to_vec();
        Ok(Resp { status, headers, body })
    }
}

impl Default for Http {
    fn default() -> Self {
        Self::new()
    }
}

fn error_chain(e: &dyn std::error::Error) -> String {
    let mut s = e.to_string();
    let mut src = e.source();
    while let Some(c) = src {
        s.push_str(": ");
        s.push_str(&c.to_string());
        src = c.source();
    }
    s
}

pub fn form_encode(pairs: &[(String, String)]) -> String {
    url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .finish()
}

/// `base` with query parameters appended.
pub fn with_query(base: &str, pairs: &[(&str, &str)]) -> Result<String> {
    let mut u = url::Url::parse(base).map_err(|e| CamError::Parse { msg: format!("{base}: {e}") })?;
    {
        let mut q = u.query_pairs_mut();
        for (k, v) in pairs {
            q.append_pair(k, v);
        }
    }
    Ok(u.to_string())
}

/// A multipart/form-data body. `files` are (field, filename, content type, bytes).
pub fn multipart(fields: &[(&str, &str)], files: &[(&str, &str, &str, &[u8])]) -> Body {
    let boundary = format!("camhub-{:016x}", rand::random::<u64>());
    let mut out = Vec::new();
    for (name, value) in fields {
        out.extend_from_slice(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n")
                .as_bytes(),
        );
    }
    for (name, filename, ctype, bytes) in files {
        out.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"; filename=\"{filename}\"\r\nContent-Type: {ctype}\r\n\r\n"
            )
            .as_bytes(),
        );
        out.extend_from_slice(bytes);
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    Body::Raw { content_type: format!("multipart/form-data; boundary={boundary}"), bytes: out }
}
