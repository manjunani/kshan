//! S3-compatible destinations (rust-s3, sync, path-style). Clips up to 16 MiB go up with one PUT
//! from memory; larger ones use multipart upload with 16 MiB parts built from the streamed chunks.
//! The upload id and completed parts (ETag and SHA-256) are kept in the index, so an interrupted
//! upload resumes and skips parts already sent.

use super::engine::{cancelled_err, ObjectWriter, Store, Tick};
use super::index::{Index, PendingUpload};
use crate::camera::MediaItem;
use crate::error::{CamError, Result};
use s3::creds::Credentials;
use s3::error::S3Error;
use s3::serde_types::Part;
use s3::{Bucket, Region};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

const CONTENT_TYPE: &str = "application/octet-stream";

pub(crate) struct S3Store {
    bucket: Box<Bucket>,
    prefix: String,
    dest_id: String,
    threshold: u64,
    part_size: u64,
    index_path: PathBuf,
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
    tick: &'a dyn Tick,
    stopped: bool,
}

impl Write for HashWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.tick.stop() {
            self.stopped = true;
            return Err(std::io::Error::other("cancelled"));
        }
        self.h.update(buf);
        self.n += buf.len() as u64;
        // The total is not known before the response arrives.
        self.tick.tick(self.n, 0);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl S3Store {
    #[allow(clippy::too_many_arguments)]
    pub fn connect(
        endpoint: &str,
        bucket: &str,
        region: &str,
        prefix: &str,
        access_key_id: &str,
        secret_key: &str,
        dest_id: &str,
        multipart: (u64, u64),
        index_path: PathBuf,
    ) -> Result<Self> {
        let creds = Credentials::new(Some(access_key_id), Some(secret_key), None, None, None)
            .map_err(|e| CamError::Destination { msg: format!("S3 credentials: {e}") })?;
        let region = Region::Custom { region: region.to_string(), endpoint: endpoint.trim_end_matches('/').to_string() };
        let bucket = Bucket::new(bucket, region, creds).map_err(s3err)?.with_path_style();
        let store = Self { bucket, prefix: prefix.trim_matches('/').to_string(), dest_id: dest_id.to_string(),
            threshold: multipart.0,
            part_size: multipart.1,
            index_path,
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

}

/// Single PUT: buffers the clip (at most the multipart threshold, 16 MiB by default).
struct SingleWriter<'a> {
    store: &'a S3Store,
    key: String,
    buf: Vec<u8>,
}

impl ObjectWriter for SingleWriter<'_> {
    fn write(&mut self, data: &[u8]) -> Result<()> {
        if (self.buf.len() + data.len()) as u64 > self.store.threshold {
            return Err(CamError::Io { msg: "clip is larger than the camera listed".into() });
        }
        self.buf.extend_from_slice(data);
        Ok(())
    }

    fn finish(self: Box<Self>, _sha: &str) -> Result<()> {
        let r = self.store.bucket.put_object(&self.key, &self.buf).map_err(s3err)?;
        status_ok(r.status_code(), "upload", r.as_slice())
    }
}

/// Multipart upload assembled from the streamed chunks; holds one part in memory. The upload id
/// and each part's ETag and SHA-256 are kept in the index, so a resumed upload of the same key
/// and size skips parts whose bytes hash the same.
struct MultiWriter<'a> {
    store: &'a S3Store,
    idx: Index,
    clip: String,
    key: String,
    upload_id: String,
    size: u64,
    done_parts: Vec<(u32, String, Option<String>)>,
    parts: Vec<Part>,
    part: Vec<u8>,
}

impl MultiWriter<'_> {
    fn flush_part(&mut self) -> Result<()> {
        let n = self.parts.len() as u32 + 1;
        let sha = hex::encode(Sha256::digest(&self.part));
        let reuse = self
            .done_parts
            .iter()
            .find(|(p, _, h)| *p == n && h.as_deref() == Some(sha.as_str()))
            .map(|(_, etag, _)| etag.clone());
        let part = match reuse {
            Some(etag) => Part { part_number: n, etag },
            None => {
                let s = self.store;
                match s.bucket.put_multipart_chunk(&self.part, &self.key, n, &self.upload_id, CONTENT_TYPE) {
                    Ok(p) => {
                        self.idx.record_part(&self.upload_id, n, &p.etag, &sha)?;
                        p
                    }
                    Err(e) => {
                        // rust-s3 aborts the upload on an HTTP error, so it cannot be resumed.
                        if matches!(e, S3Error::HttpFailWithBody(..)) {
                            self.idx.clear_pending_upload(&s.dest_id, &self.clip)?;
                        }
                        return Err(s3err(e));
                    }
                }
            }
        };
        self.parts.push(part);
        self.part.clear();
        Ok(())
    }
}

impl ObjectWriter for MultiWriter<'_> {
    fn write(&mut self, mut data: &[u8]) -> Result<()> {
        let ps = self.store.part_size as usize;
        while !data.is_empty() {
            let take = (ps - self.part.len()).min(data.len());
            self.part.extend_from_slice(&data[..take]);
            data = &data[take..];
            if self.part.len() == ps {
                self.flush_part()?;
            }
        }
        Ok(())
    }

    fn finish(mut self: Box<Self>, _sha: &str) -> Result<()> {
        if !self.part.is_empty() {
            self.flush_part()?;
        }
        let want = self.size.div_ceil(self.store.part_size) as usize;
        if self.parts.len() != want {
            return Err(CamError::Io { msg: format!("sent {} parts, expected {want}", self.parts.len()) });
        }
        let s = self.store;
        let parts = std::mem::take(&mut self.parts);
        let r = s.bucket.complete_multipart_upload(&self.key, &self.upload_id, parts).map_err(s3err)?;
        // A failed complete (e.g. NoSuchUpload after the server expired it) starts over next run.
        self.idx.clear_pending_upload(&s.dest_id, &self.clip)?;
        status_ok(r.status_code(), "complete multipart upload", r.as_slice())?;
        // Some servers report errors inside a 200 response.
        if String::from_utf8_lossy(r.as_slice()).contains("<Error>") {
            return Err(CamError::Destination {
                msg: format!("S3 complete multipart upload failed: {}", String::from_utf8_lossy(r.as_slice())),
            });
        }
        Ok(())
    }
}

impl Store for S3Store {
    fn begin(&self, rel: &str, clip: &MediaItem, _offset: u64) -> Result<Box<dyn ObjectWriter + '_>> {
        // S3 never reports a resumable part, so `_offset` is always 0 here; multipart uploads
        // resume on their own (see below).
        let size = clip.size_bytes;
        let key = self.key(rel);
        if size <= self.threshold {
            return Ok(Box::new(SingleWriter { store: self, key, buf: Vec::with_capacity(size as usize) }));
        }
        let idx = Index::open(&self.index_path)?;
        // Resume only an upload of the same key and size; parts are matched by their hash.
        let pending = match idx.pending_upload(&self.dest_id, rel)? {
            Some(p) if p.key == key && p.size == size => Some(p),
            Some(p) => {
                let _ = self.bucket.abort_upload(&p.key, &p.upload_id);
                idx.clear_pending_upload(&self.dest_id, rel)?;
                None
            }
            None => None,
        };
        let upload_id = match pending {
            Some(p) => p.upload_id,
            None => {
                let r = self.bucket.initiate_multipart_upload(&key, CONTENT_TYPE).map_err(s3err)?;
                let p = PendingUpload { key: key.clone(), upload_id: r.upload_id, size, sha256: String::new() };
                idx.save_pending_upload(&self.dest_id, rel, &p)?;
                p.upload_id
            }
        };
        let done_parts = idx.completed_parts(&upload_id)?;
        Ok(Box::new(MultiWriter {
            store: self,
            idx,
            clip: rel.to_string(),
            key,
            upload_id,
            size,
            done_parts,
            parts: Vec::new(),
            part: Vec::with_capacity(self.part_size as usize),
        }))
    }

    fn read_back(&self, rel: &str, tick: &dyn Tick) -> Result<(u64, String)> {
        let mut w = HashWriter { h: Sha256::new(), n: 0, tick, stopped: false };
        let code = match self.bucket.get_object_to_writer(self.key(rel), &mut w) {
            Ok(c) => c,
            Err(_) if w.stopped => return Err(cancelled_err()),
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
