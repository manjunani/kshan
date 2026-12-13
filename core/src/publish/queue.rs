//! Publish queue in SQLite.
//!
//! Each target of a request is its own job: export step, then upload step. Status goes
//! queued -> exporting -> uploading -> processing -> done | failed | cancelled.
//! Resumable state (YouTube session URI, Instagram container id, X media id) is saved as
//! JSON after every step, so a job left in exporting/uploading/processing by a crash or quit
//! resumes on the next `run`: re-export if the export file is missing, else continue the upload.

use super::instagram::InstagramClient;
use super::x::XClient;
use super::{
    account, is_stopped, oauth, stopped, youtube, PublishAspect, PublishJobStatus, PublishPlatform, PublishPrivacy, PublishEnv,
    PublishJob, PublishRequest, Published, UploadObserver,
};
use crate::common::ProgressSink;
use crate::error::{CamError, Result};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub struct PublishQueue {
    conn: Mutex<Connection>,
    env: PublishEnv,
    cancelled: Mutex<HashSet<i64>>,
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS jobs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    request_id TEXT NOT NULL,
    platform TEXT NOT NULL,
    source_path TEXT NOT NULL,
    title TEXT NOT NULL,
    caption TEXT NOT NULL,
    privacy TEXT NOT NULL,
    aspect TEXT NOT NULL,
    crop_x REAL NOT NULL,
    trim_start REAL,
    trim_end REAL,
    status TEXT NOT NULL,
    bytes_sent INTEGER NOT NULL DEFAULT 0,
    total_bytes INTEGER NOT NULL DEFAULT 0,
    export_path TEXT,
    remote_id TEXT,
    url TEXT,
    error TEXT,
    state_json TEXT NOT NULL DEFAULT '{}',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);";

/// Internal view of a job row.
#[derive(Debug, Clone)]
struct Row {
    id: i64,
    platform: PublishPlatform,
    source: String,
    title: String,
    caption: String,
    privacy: PublishPrivacy,
    aspect: PublishAspect,
    crop_x: f64,
    trim: Option<(f64, f64)>,
    status: PublishJobStatus,
    export_path: Option<String>,
    state: serde_json::Value,
}

fn ts() -> String {
    chrono::Utc::now().to_rfc3339()
}

fn aspect_key(a: PublishAspect) -> &'static str {
    match a {
        PublishAspect::Landscape => "16:9",
        PublishAspect::Vertical => "9:16",
    }
}

fn aspect_from(s: &str) -> PublishAspect {
    if s == "9:16" {
        PublishAspect::Vertical
    } else {
        PublishAspect::Landscape
    }
}

struct JobObserver<'a> {
    q: &'a PublishQueue,
    id: i64,
    platform: PublishPlatform,
    sink: &'a dyn ProgressSink,
}

impl UploadObserver for JobObserver<'_> {
    fn save_state(&self, state: &serde_json::Value) {
        let _ = self.q.exec(
            "UPDATE jobs SET state_json = ?1, updated_at = ?2 WHERE id = ?3",
            params![state.to_string(), ts(), self.id],
        );
    }
    fn progress(&self, sent: u64, total: u64) {
        let _ = self.q.exec(
            "UPDATE jobs SET bytes_sent = ?1, total_bytes = ?2, updated_at = ?3 WHERE id = ?4",
            params![sent as i64, total as i64, ts(), self.id],
        );
        self.sink.progress(format!("upload:{}:{}", self.id, self.platform.key()), sent, total);
    }
    fn processing(&self) {
        let _ = self.q.exec(
            "UPDATE jobs SET status = 'processing', updated_at = ?1 WHERE id = ?2 AND status != 'cancelled'",
            params![ts(), self.id],
        );
    }
    fn should_stop(&self) -> bool {
        self.sink.is_cancelled() || self.q.cancelled.lock().unwrap().contains(&self.id)
    }
}

/// Adapts the job observer to ffmpeg's progress sink.
struct ExportSink<'a> {
    obs: &'a JobObserver<'a>,
}
impl ProgressSink for ExportSink<'_> {
    fn progress(&self, _label: String, done: u64, total: u64) {
        self.obs
            .sink
            .progress(format!("export:{}:{}", self.obs.id, self.obs.platform.key()), done, total);
    }
    fn is_cancelled(&self) -> bool {
        self.obs.should_stop()
    }
}

impl PublishQueue {
    /// Opens (or creates) the queue database at `path`.
    pub fn open(path: &Path, env: PublishEnv) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch(SCHEMA)?;
        Ok(PublishQueue { conn: Mutex::new(conn), env, cancelled: Mutex::new(HashSet::new()) })
    }

    fn exec(&self, sql: &str, p: impl rusqlite::Params) -> Result<usize> {
        Ok(self.conn.lock().unwrap().execute(sql, p)?)
    }

    fn set_status(&self, id: i64, s: PublishJobStatus) -> Result<()> {
        self.exec(
            "UPDATE jobs SET status = ?1, updated_at = ?2 WHERE id = ?3",
            params![s.key(), ts(), id],
        )?;
        Ok(())
    }

    /// Adds one job per target; returns the job ids.
    pub fn enqueue(&self, req: &PublishRequest) -> Result<Vec<i64>> {
        if req.targets.is_empty() {
            return Err(CamError::Other { msg: "choose at least one platform".into() });
        }
        if !Path::new(&req.source_path).exists() {
            return Err(CamError::Io { msg: format!("clip not found: {}", req.source_path) });
        }
        let trim = match (req.trim_start_s, req.trim_end_s) {
            (Some(a), Some(b)) if b > a && a >= 0.0 => Some((a, b)),
            (None, None) => None,
            _ => return Err(CamError::Other { msg: "invalid trim range".into() }),
        };
        let request_id = format!("{:016x}", rand::random::<u64>());
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let mut ids = Vec::new();
        for t in &req.targets {
            let now = ts();
            tx.execute(
                "INSERT INTO jobs (request_id, platform, source_path, title, caption, privacy, aspect, crop_x,
                    trim_start, trim_end, status, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'queued', ?11, ?11)",
                params![
                    request_id,
                    t.platform.key(),
                    req.source_path,
                    t.title,
                    t.caption,
                    t.privacy.key(),
                    aspect_key(t.aspect),
                    t.crop_x,
                    trim.map(|x| x.0),
                    trim.map(|x| x.1),
                    now
                ],
            )?;
            ids.push(tx.last_insert_rowid());
        }
        tx.commit()?;
        Ok(ids)
    }

    pub fn list_jobs(&self) -> Result<Vec<PublishJob>> {
        let conn = self.conn.lock().unwrap();
        let mut st = conn.prepare(
            "SELECT id, request_id, platform, source_path, title, caption, aspect, status, bytes_sent,
                    total_bytes, remote_id, url, error, created_at, updated_at FROM jobs ORDER BY id",
        )?;
        let rows = st.query_map([], |r| {
            Ok(PublishJob {
                id: r.get(0)?,
                request_id: r.get(1)?,
                platform: PublishPlatform::from_key(&r.get::<_, String>(2)?).unwrap_or(PublishPlatform::YouTube),
                source_path: r.get(3)?,
                title: r.get(4)?,
                caption: r.get(5)?,
                aspect: aspect_from(&r.get::<_, String>(6)?),
                status: PublishJobStatus::from_key(&r.get::<_, String>(7)?),
                bytes_sent: r.get::<_, i64>(8)? as u64,
                total_bytes: r.get::<_, i64>(9)? as u64,
                remote_id: r.get(10)?,
                url: r.get(11)?,
                error: r.get(12)?,
                created_at: r.get(13)?,
                updated_at: r.get(14)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    fn load(&self, id: i64) -> Result<Option<Row>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT id, platform, source_path, title, caption, privacy, aspect, crop_x, trim_start,
                        trim_end, status, export_path, state_json FROM jobs WHERE id = ?1",
                [id],
                |r| {
                    let ts: Option<f64> = r.get(8)?;
                    let te: Option<f64> = r.get(9)?;
                    Ok(Row {
                        id: r.get(0)?,
                        platform: PublishPlatform::from_key(&r.get::<_, String>(1)?).unwrap_or(PublishPlatform::YouTube),
                        source: r.get(2)?,
                        title: r.get(3)?,
                        caption: r.get(4)?,
                        privacy: PublishPrivacy::from_key(&r.get::<_, String>(5)?),
                        aspect: aspect_from(&r.get::<_, String>(6)?),
                        crop_x: r.get(7)?,
                        trim: ts.zip(te),
                        status: PublishJobStatus::from_key(&r.get::<_, String>(10)?),
                        export_path: r.get(11)?,
                        state: serde_json::from_str(&r.get::<_, String>(12)?).unwrap_or_default(),
                    })
                },
            )
            .optional()?)
    }

    /// Runs every unfinished job in order. A failing job is marked failed and the others go on
    ///. When `sink.is_cancelled()` turns true the queue pauses: the current job keeps
    /// its status and saved state, and resumes on the next run.
    pub fn run(&self, sink: &dyn ProgressSink) -> Result<()> {
        let mut tried = HashSet::new();
        loop {
            if sink.is_cancelled() {
                return Ok(());
            }
            let next: Option<i64> = {
                let conn = self.conn.lock().unwrap();
                let mut st = conn.prepare(
                    "SELECT id FROM jobs WHERE status IN ('queued','exporting','uploading','processing') ORDER BY id",
                )?;
                let ids = st
                    .query_map([], |r| r.get::<_, i64>(0))?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                ids.into_iter().find(|i| !tried.contains(i))
            };
            let Some(id) = next else { return Ok(()) };
            tried.insert(id);
            match self.process(id, sink) {
                Ok(()) => {}
                Err(e) if is_stopped(&e) => {
                    if self.cancelled.lock().unwrap().remove(&id) {
                        continue; // cancel_job already set the status
                    }
                    return Ok(()); // paused
                }
                Err(e) => {
                    log::warn!("publish job {id} failed: {e}");
                    self.exec(
                        "UPDATE jobs SET status = 'failed', error = ?1, updated_at = ?2 WHERE id = ?3",
                        params![e.to_string(), ts(), id],
                    )?;
                }
            }
        }
    }

    /// Runs one job and nothing else (other queued jobs stay queued), then returns it. A failed
    /// upload is marked failed and returned with its error; a paused one keeps its state.
    pub fn run_job(&self, id: i64, sink: &dyn ProgressSink) -> Result<PublishJob> {
        let row = self.load(id)?.ok_or_else(|| CamError::Other { msg: format!("no publish job {id}") })?;
        if !row.status.is_finished() {
            match self.process(id, sink) {
                Ok(()) => {}
                Err(e) if is_stopped(&e) => {
                    self.cancelled.lock().unwrap().remove(&id);
                }
                Err(e) => {
                    log::warn!("publish job {id} failed: {e}");
                    self.exec(
                        "UPDATE jobs SET status = 'failed', error = ?1, updated_at = ?2 WHERE id = ?3",
                        params![e.to_string(), ts(), id],
                    )?;
                }
            }
        }
        self.list_jobs()?
            .into_iter()
            .find(|j| j.id == id)
            .ok_or_else(|| CamError::Other { msg: format!("no publish job {id}") })
    }

    fn exports_dir(&self) -> PathBuf {
        self.env.data_dir.join("exports")
    }

    /// Whether the job needs an export file rather than the source clip as is.
    fn needs_export(&self, row: &Row) -> Result<bool> {
        if row.trim.is_some() || row.aspect == PublishAspect::Vertical {
            return Ok(true);
        }
        // X wants H.264; GoPro clips are often HEVC.
        if row.platform == PublishPlatform::X {
            return Ok(crate::edit::probe_path(Path::new(&row.source))?.video_codec != "h264");
        }
        Ok(false)
    }

    fn export(&self, row: &Row, obs: &JobObserver) -> Result<String> {
        self.set_status(row.id, PublishJobStatus::Exporting)?;
        if !self.needs_export(row)? {
            return Ok(row.source.clone());
        }
        let out = self.exports_dir().join(format!("job-{}.mp4", row.id));
        if out.exists() {
            return Ok(out.to_string_lossy().into_owned());
        }
        let src = Path::new(&row.source);
        let (start, end) = match row.trim {
            Some(t) => t,
            None => (0.0, crate::edit::probe_path(src)?.duration_s),
        };
        let es = ExportSink { obs };
        let res = match row.aspect {
            PublishAspect::Vertical => crate::edit::export_vertical_path(src, &out, start, end, row.crop_x, &es),
            PublishAspect::Landscape if row.platform == PublishPlatform::X => {
                crate::edit::export_trim_h264_path(src, &out, start, end, &es)
            }
            PublishAspect::Landscape => crate::edit::export_trim_path(src, &out, start, end, &es),
        };
        if let Err(e) = res {
            if obs.should_stop() {
                return Err(stopped(row.platform));
            }
            return Err(e);
        }
        Ok(out.to_string_lossy().into_owned())
    }

    fn process(&self, id: i64, sink: &dyn ProgressSink) -> Result<()> {
        let Some(mut row) = self.load(id)? else { return Ok(()) };
        let obs = JobObserver { q: self, id, platform: row.platform, sink };
        // Export step (again if the export file went missing).
        let have_file = row.export_path.as_deref().map(|p| Path::new(p).exists()).unwrap_or(false);
        if row.status == PublishJobStatus::Queued || row.status == PublishJobStatus::Exporting || !have_file {
            let restarted = row.status != PublishJobStatus::Queued && row.status != PublishJobStatus::Exporting;
            let path = self.export(&row, &obs)?;
            let total = std::fs::metadata(&path)?.len();
            if restarted {
                // A new export file: the old upload session no longer matches.
                self.exec("UPDATE jobs SET state_json = '{}' WHERE id = ?1", [id])?;
                row.state = serde_json::json!({});
            }
            self.exec(
                "UPDATE jobs SET export_path = ?1, total_bytes = ?2, bytes_sent = 0, status = 'uploading', updated_at = ?3 WHERE id = ?4",
                params![path, total as i64, ts(), id],
            )?;
            row.export_path = Some(path);
        } else if row.status != PublishJobStatus::Processing {
            self.set_status(id, PublishJobStatus::Uploading)?;
        }
        let path = PathBuf::from(row.export_path.clone().unwrap_or_default());
        let published = self.upload(&row, &path, &obs)?;
        self.exec(
            "UPDATE jobs SET status = 'done', remote_id = ?1, url = ?2, error = NULL,
                bytes_sent = total_bytes, updated_at = ?3 WHERE id = ?4",
            params![published.remote_id, published.url, ts(), id],
        )?;
        // Remove our own export file once published (never the source itself, which may be a
        // rendered edit kept in the exports folder).
        if path.starts_with(self.exports_dir()) && path != Path::new(&row.source) {
            let _ = std::fs::remove_file(&path);
        }
        Ok(())
    }

    fn upload(&self, row: &Row, path: &Path, obs: &JobObserver) -> Result<Published> {
        let env = &self.env;
        let token = oauth::access_token(env, row.platform)?;
        let http = env.http();
        let e = &env.endpoints;
        match row.platform {
            PublishPlatform::YouTube => youtube::publish(
                &http,
                &e.youtube_upload,
                &token,
                env.youtube_chunk,
                env.retry_delay,
                path,
                &youtube::VideoMeta {
                    title: &row.title,
                    description: &row.caption,
                    privacy: row.privacy.key(),
                },
                &row.state,
                obs,
            ),
            PublishPlatform::Instagram => {
                let client = InstagramClient {
                    http: &http,
                    graph: &e.instagram_graph,
                    rupload: &e.instagram_rupload,
                    version: &e.instagram_version,
                    token: &token,
                    poll_interval: env.poll_interval,
                    max_polls: env.max_polls,
                    retry_delay: env.retry_delay,
                };
                let uid = env.store.get(&account(PublishPlatform::Instagram, "user_id"))?;
                super::instagram::publish(&client, uid, path, &row.caption, &row.state, obs)
            }
            PublishPlatform::X => {
                let client = XClient {
                    http: &http,
                    api: &e.x_api,
                    token: &token,
                    chunk: env.x_chunk,
                    poll_interval: env.poll_interval,
                    max_polls: env.max_polls,
                    retry_delay: env.retry_delay,
                };
                super::x::publish(&client, path, &row.caption, &row.state, obs)
            }
        }
    }

    /// Puts a failed or cancelled job back in the queue, starting its upload afresh.
    pub fn retry_job(&self, id: i64) -> Result<()> {
        self.cancelled.lock().unwrap().remove(&id);
        self.exec(
            "UPDATE jobs SET status = 'queued', error = NULL, bytes_sent = 0, state_json = '{}', updated_at = ?1
             WHERE id = ?2 AND status IN ('failed','cancelled')",
            params![ts(), id],
        )?;
        Ok(())
    }

    /// Cancels a job; a running upload stops at its next chunk.
    pub fn cancel_job(&self, id: i64) -> Result<()> {
        let n = self.exec(
            "UPDATE jobs SET status = 'cancelled', updated_at = ?1 WHERE id = ?2
             AND status NOT IN ('done','failed','cancelled')",
            params![ts(), id],
        )?;
        if n > 0 {
            self.cancelled.lock().unwrap().insert(id);
        }
        Ok(())
    }
}
