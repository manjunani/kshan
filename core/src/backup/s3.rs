//! S3-compatible destinations (rust-s3, sync, path-style). Clips over 100 MB use multipart upload
//! with 16 MiB parts; the upload id and completed parts are kept in the index so an interrupted
//! upload resumes and skips completed parts (R-032).

use super::engine::{cancelled_err, Store};
use super::index::{Index, PendingUpload};
use crate::common::ProgressSink;
use crate::error::{CamError, Result};
use s3::creds::Credentials;
use s3::error::S3Error;
use s3::serde_types::Part;
use s3::{Bucket, Region};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::Duration;

const CONTENT_TYPE: &str = "application/octet-stream";

pub(crate) struct S3Store {
    bucket: Box<Bucket>,
    prefix: String,
    dest_id: String,
    threshold: u64,
    part_size: u64,
}

fn s3err(e: S3Error) -> CamError {
    match e {
        S3Error::HttpFailWithBody(code, body) => CamError::Destination { msg: format!("S3 returned HTTP {code}: {body}") },
        other => CamError::Network { msg: format!("S3: {other}") },
    }
}

fn status_ok(code: u16, what: &str, body: &[u8]) -> Result<()> {
    if (200..300).contains(&code) {
        Ok(())
    } else {
        Err(CamError::Destination {
            msg: format!("S3 {what} returned HTTP {code}: {}", String::from_utf8_lossy(body).chars().take(300).collect::<String>()),
        })
    }
}

/// Hashes everything written to it, honouring cancellation.
struct HashWriter<'a> {
    h: Sha256,
    n: u64,
    total: u64,
    label: &'a str,
    sink: &'a dyn ProgressSink,
}

impl Write for HashWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.sink.is_cancelled() {
            return Err(std::io::Error::other("cancelled"));
        }
        self.h.update(buf);
        self.n += buf.len() as u64;
        self.sink.progress(self.label.to_string(), self.n, self.total);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl S3Store {
    pub fn connect(
        endpoint: &str,
        bucket: &str,
        region: &str,
        prefix: &str,
        access_key_id: &str,
        secret_key: &str,
        dest_id: &str,
        multipart: (u64, u64),
    ) -> Result<Self> {
        let creds = Credentials::new(Some(access_key_id), Some(secret_key), None, None, None)
            .map_err(|e| CamError::Destination { msg: format!("S3 credentials: {e}") })?;
        let region = Region::Custom { region: region.to_string(), endpoint: endpoint.trim_end_matches('/').to_string() };
        let bucket = Bucket::new(bucket, region, creds).map_err(s3err)?.with_path_style();
        let store = Self { bucket, prefix: prefix.trim_matches('/').to_string(), dest_id: dest_id.to_string(),
            threshold: multipart.0,
            part_size: multipart.1,
        };
        store.probe()?;
        Ok(store)
    }

    fn key(&self, rel: &str) -> String {
        if self.prefix.is_empty() {
            rel.to_string()
        } else {
            format!("{}/{}", self.prefix, rel)
        }
    }

    /// HEAD on a key that need not exist: any answer other than auth/server errors means reachable.
    fn probe(&self) -> Result<()> {
        let b = self.bucket.with_request_timeout(Duration::from_secs(10)).map_err(s3err)?;
        let (_, code) = b.head_object(self.key(".camhub-probe")).map_err(s3err)?;
        match code {
            200..=299 | 404 => Ok(()),
            403 => Err(CamError::Destination { msg: "S3 access denied (check the keys and bucket)".into() }),
            c => Err(CamError::Destination { msg: format!("S3 bucket check returned HTTP {c}") }),
        }
    }

    fn put_multipart(
        &self,
        clip: &str,
        key: &str,
        src: &Path,
        size: u64,
        sha: &str,
        idx: &Index,
        label: &str,
        sink: &dyn ProgressSink,
    ) -> Result<()> {
        // Resume only an upload of the very same file to the same key.
        let pending = match idx.pending_upload(&self.dest_id, clip)? {
            Some(p) if p.key == key && p.size == size && p.sha256 == sha => Some(p),
            Some(p) => {
                let _ = self.bucket.abort_upload(&p.key, &p.upload_id);
                idx.clear_pending_upload(&self.dest_id, clip)?;
                None
            }
            None => None,
        };
        let upload_id = match pending {
            Some(p) => p.upload_id,
            None => {
                let r = self.bucket.initiate_multipart_upload(key, CONTENT_TYPE).map_err(s3err)?;
                let p = PendingUpload { key: key.to_string(), upload_id: r.upload_id, size, sha256: sha.to_string() };
                idx.save_pending_upload(&self.dest_id, clip, &p)?;
                p.upload_id
            }
        };

        let done_parts = idx.completed_parts(&upload_id)?;
        let n_parts = size.div_ceil(self.part_size) as u32;
        let mut parts: Vec<Part> = Vec::with_capacity(n_parts as usize);
        let mut file = File::open(src)?;
        let mut buf = vec![0u8; self.part_size as usize];
        for n in 1..=n_parts {
            let offset = (n as u64 - 1) * self.part_size;
            let len = self.part_size.min(size - offset) as usize;
            if let Some((_, etag)) = done_parts.iter().find(|(p, _)| *p == n) {
                parts.push(Part { part_number: n, etag: etag.clone() });
                sink.progress(label.to_string(), offset + len as u64, size);
                continue;
            }
            if sink.is_cancelled() {
                return Err(cancelled_err());
            }
            file.seek(SeekFrom::Start(offset))?;
            file.read_exact(&mut buf[..len])?;
            let part = match self.bucket.put_multipart_chunk(&buf[..len], key, n, &upload_id, CONTENT_TYPE) {
                Ok(p) => p,
                Err(e) => {
                    // rust-s3 aborts the upload on an HTTP error, so it cannot be resumed.
                    if matches!(e, S3Error::HttpFailWithBody(..)) {
                        idx.clear_pending_upload(&self.dest_id, clip)?;
                    }
                    return Err(s3err(e));
                }
            };
            idx.record_part(&upload_id, n, &part.etag)?;
            parts.push(part);
            sink.progress(label.to_string(), offset + len as u64, size);
        }
        if sink.is_cancelled() {
            return Err(cancelled_err());
        }
        let r = self.bucket.complete_multipart_upload(key, &upload_id, parts).map_err(s3err)?;
        if !(200..300).contains(&r.status_code()) {
            // e.g. NoSuchUpload after the server expired it: start over next run.
            idx.clear_pending_upload(&self.dest_id, clip)?;
            return status_ok(r.status_code(), "complete multipart upload", r.as_slice());
        }
        // Some servers report errors inside a 200 response.
        if String::from_utf8_lossy(r.as_slice()).contains("<Error>") {
            idx.clear_pending_upload(&self.dest_id, clip)?;
            return Err(CamError::Destination {
                msg: format!("S3 complete multipart upload failed: {}", String::from_utf8_lossy(r.as_slice())),
            });
        }
        idx.clear_pending_upload(&self.dest_id, clip)?;
        Ok(())
    }
}

impl Store for S3Store {
    fn put(&self, rel: &str, src: &Path, size: u64, sha: &str, idx: &Index, label: &str, sink: &dyn ProgressSink)
        -> Result<()> {
        let key = self.key(rel);
        if size > self.threshold {
            return self.put_multipart(rel, &key, src, size, sha, idx, label, sink);
        }
        if sink.is_cancelled() {
            return Err(cancelled_err());
        }
        let data = std::fs::read(src)?;
        let r = self.bucket.put_object(&key, &data).map_err(s3err)?;
        status_ok(r.status_code(), "upload", r.as_slice())?;
        sink.progress(label.to_string(), size, size);
        Ok(())
    }

    fn read_back(&self, rel: &str, label: &str, sink: &dyn ProgressSink) -> Result<(u64, String)> {
        let mut w = HashWriter { h: Sha256::new(), n: 0, total: 0, label, sink };
        let code = match self.bucket.get_object_to_writer(self.key(rel), &mut w) {
            Ok(c) => c,
            Err(_) if sink.is_cancelled() => return Err(cancelled_err()),
            Err(e) => return Err(s3err(e)),
        };
        status_ok(code, "read back", b"")?;
        Ok((w.n, hex::encode(w.h.finalize())))
    }

    fn put_small(&self, rel: &str, data: &[u8]) -> Result<()> {
        let r = self.bucket.put_object(self.key(rel), data).map_err(s3err)?;
        status_ok(r.status_code(), "write", r.as_slice())
    }

    fn get_small(&self, rel: &str) -> Result<Vec<u8>> {
        let r = self.bucket.get_object(self.key(rel)).map_err(s3err)?;
        status_ok(r.status_code(), "read", r.as_slice())?;
        Ok(r.to_vec())
    }

    fn delete(&self, rel: &str) -> Result<()> {
        let r = self.bucket.delete_object(self.key(rel)).map_err(s3err)?;
        status_ok(r.status_code(), "delete", r.as_slice())
    }

    fn reachable(&self) -> bool {
        self.probe().is_ok()
    }
}
