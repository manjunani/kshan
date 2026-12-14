//! SQLite index (backup.db, WAL): verified copies, pending S3 multipart uploads and the
//! delete-from-camera requests agents make for the owner to approve.

use crate::error::Result;
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;

pub(crate) struct Index {
    conn: Connection,
}

pub(crate) struct DeleteRow {
    pub id: i64,
    pub created_at: i64,
    pub caller: String,
    pub paths: Vec<String>,
    pub total_bytes: u64,
    pub status: String,
    pub note: Option<String>,
}

pub(crate) struct PendingUpload {
    pub key: String,
    pub upload_id: String,
    pub size: u64,
    pub sha256: String,
}

impl Index {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_secs(10))?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE IF NOT EXISTS copies (
                clip_path TEXT NOT NULL, dest_id TEXT NOT NULL, size INTEGER NOT NULL,
                sha256 TEXT NOT NULL, verified_at INTEGER NOT NULL,
                PRIMARY KEY (clip_path, dest_id));
             CREATE TABLE IF NOT EXISTS uploads (
                dest_id TEXT NOT NULL, clip_path TEXT NOT NULL, key TEXT NOT NULL,
                upload_id TEXT NOT NULL, size INTEGER NOT NULL, sha256 TEXT NOT NULL,
                PRIMARY KEY (dest_id, clip_path));
             CREATE TABLE IF NOT EXISTS upload_parts (
                upload_id TEXT NOT NULL, part_number INTEGER NOT NULL, etag TEXT NOT NULL,
                PRIMARY KEY (upload_id, part_number));
             CREATE TABLE IF NOT EXISTS delete_requests (
                id INTEGER PRIMARY KEY AUTOINCREMENT, created_at INTEGER NOT NULL,
                caller TEXT NOT NULL, paths TEXT NOT NULL, total_bytes INTEGER NOT NULL,
                status TEXT NOT NULL, decided_at INTEGER, note TEXT);",
        )?;
        // Added in backup v2: the SHA-256 of each part, so a resumed upload can skip it.
        let has_sha: bool = conn
            .prepare("SELECT 1 FROM pragma_table_info('upload_parts') WHERE name = 'sha256'")?
            .exists([])?;
        if !has_sha {
            conn.execute_batch("ALTER TABLE upload_parts ADD COLUMN sha256 TEXT")?;
        }
        Ok(Self { conn })
    }

    /// Size of the verified copy of `clip` on `dest`, if any.
    pub fn verified_size(&self, clip: &str, dest: &str) -> Result<Option<u64>> {
        Ok(self
            .conn
            .query_row(
                "SELECT size FROM copies WHERE clip_path = ?1 AND dest_id = ?2",
                params![clip, dest],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .map(|s| s as u64))
    }

    pub fn record_verified(&self, clip: &str, dest: &str, size: u64, sha256: &str) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO copies (clip_path, dest_id, size, sha256, verified_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![clip, dest, size as i64, sha256, chrono::Utc::now().timestamp()],
        )?;
        Ok(())
    }

    pub fn remove_verified(&self, clip: &str, dest: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM copies WHERE clip_path = ?1 AND dest_id = ?2", params![clip, dest])?;
        Ok(())
    }

    pub fn verified_destinations(&self, clip: &str) -> Result<Vec<String>> {
        let mut st = self.conn.prepare("SELECT dest_id FROM copies WHERE clip_path = ?1 ORDER BY dest_id")?;
        let rows = st.query_map(params![clip], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Verified copies on `dest`: (clip path, size, verified_at unix seconds).
    pub fn copies_on(&self, dest: &str) -> Result<Vec<(String, u64, i64)>> {
        let mut st = self
            .conn
            .prepare("SELECT clip_path, size, verified_at FROM copies WHERE dest_id = ?1 ORDER BY clip_path")?;
        let rows = st.query_map(params![dest], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as u64, r.get::<_, i64>(2)?))
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn remove_destination(&self, dest: &str) -> Result<()> {
        self.conn.execute("DELETE FROM copies WHERE dest_id = ?1", params![dest])?;
        self.conn.execute(
            "DELETE FROM upload_parts WHERE upload_id IN (SELECT upload_id FROM uploads WHERE dest_id = ?1)",
            params![dest],
        )?;
        self.conn.execute("DELETE FROM uploads WHERE dest_id = ?1", params![dest])?;
        Ok(())
    }

    pub fn pending_upload(&self, dest: &str, clip: &str) -> Result<Option<PendingUpload>> {
        Ok(self
            .conn
            .query_row(
                "SELECT key, upload_id, size, sha256 FROM uploads WHERE dest_id = ?1 AND clip_path = ?2",
                params![dest, clip],
                |r| {
                    Ok(PendingUpload {
                        key: r.get(0)?,
                        upload_id: r.get(1)?,
                        size: r.get::<_, i64>(2)? as u64,
                        sha256: r.get(3)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn save_pending_upload(&self, dest: &str, clip: &str, p: &PendingUpload) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO uploads (dest_id, clip_path, key, upload_id, size, sha256)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![dest, clip, p.key, p.upload_id, p.size as i64, p.sha256],
        )?;
        Ok(())
    }

    pub fn clear_pending_upload(&self, dest: &str, clip: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM upload_parts WHERE upload_id IN
               (SELECT upload_id FROM uploads WHERE dest_id = ?1 AND clip_path = ?2)",
            params![dest, clip],
        )?;
        self.conn
            .execute("DELETE FROM uploads WHERE dest_id = ?1 AND clip_path = ?2", params![dest, clip])?;
        Ok(())
    }

    /// (part number, ETag, SHA-256 of the part's bytes when known).
    pub fn completed_parts(&self, upload_id: &str) -> Result<Vec<(u32, String, Option<String>)>> {
        let mut st = self.conn.prepare(
            "SELECT part_number, etag, sha256 FROM upload_parts WHERE upload_id = ?1 ORDER BY part_number",
        )?;
        let rows = st.query_map(params![upload_id], |r| {
            Ok((r.get::<_, u32>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?))
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn record_part(&self, upload_id: &str, part: u32, etag: &str, sha256: &str) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO upload_parts (upload_id, part_number, etag, sha256) VALUES (?1, ?2, ?3, ?4)",
            params![upload_id, part, etag, sha256],
        )?;
        Ok(())
    }

    /// Newest verified_at on `dest` (unix seconds).
    pub fn last_verified(&self, dest: &str) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row("SELECT MAX(verified_at) FROM copies WHERE dest_id = ?1", params![dest], |r| r.get(0))
            .optional()?
            .flatten())
    }

    pub fn insert_delete_request(&self, caller: &str, paths: &[String], total_bytes: u64) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO delete_requests (created_at, caller, paths, total_bytes, status)
             VALUES (?1, ?2, ?3, ?4, 'pending')",
            params![chrono::Utc::now().timestamp(), caller, serde_json::to_string(paths)?, total_bytes as i64],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Requests with `status` ("pending", ...), or every one when None; oldest first.
    pub fn delete_requests(&self, status: Option<&str>) -> Result<Vec<DeleteRow>> {
        let mut st = self.conn.prepare(
            "SELECT id, created_at, caller, paths, total_bytes, status, note FROM delete_requests
             WHERE ?1 IS NULL OR status = ?1 ORDER BY id",
        )?;
        let rows = st.query_map(params![status], |r| {
            let paths: String = r.get(3)?;
            Ok(DeleteRow {
                id: r.get(0)?,
                created_at: r.get(1)?,
                caller: r.get(2)?,
                paths: serde_json::from_str(&paths).unwrap_or_default(),
                total_bytes: r.get::<_, i64>(4)?.max(0) as u64,
                status: r.get(5)?,
                note: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Moves a pending request to `status`; false when it was not pending.
    pub fn decide_delete_request(&self, id: i64, status: &str) -> Result<bool> {
        let n = self.conn.execute(
            "UPDATE delete_requests SET status = ?1, decided_at = ?2 WHERE id = ?3 AND status = 'pending'",
            params![status, chrono::Utc::now().timestamp(), id],
        )?;
        Ok(n == 1)
    }

    pub fn set_delete_note(&self, id: i64, note: &str) -> Result<()> {
        self.conn.execute("UPDATE delete_requests SET note = ?1 WHERE id = ?2", params![note, id])?;
        Ok(())
    }
}
