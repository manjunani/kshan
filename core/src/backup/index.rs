//! SQLite index of verified copies and pending S3 multipart uploads (backup.db).

use crate::error::Result;
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;

pub(crate) struct Index {
    conn: Connection,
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
            "CREATE TABLE IF NOT EXISTS copies (
                clip_path TEXT NOT NULL, dest_id TEXT NOT NULL, size INTEGER NOT NULL,
                sha256 TEXT NOT NULL, verified_at INTEGER NOT NULL,
                PRIMARY KEY (clip_path, dest_id));
             CREATE TABLE IF NOT EXISTS uploads (
                dest_id TEXT NOT NULL, clip_path TEXT NOT NULL, key TEXT NOT NULL,
                upload_id TEXT NOT NULL, size INTEGER NOT NULL, sha256 TEXT NOT NULL,
                PRIMARY KEY (dest_id, clip_path));
             CREATE TABLE IF NOT EXISTS upload_parts (
                upload_id TEXT NOT NULL, part_number INTEGER NOT NULL, etag TEXT NOT NULL,
                PRIMARY KEY (upload_id, part_number));",
        )?;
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

    pub fn completed_parts(&self, upload_id: &str) -> Result<Vec<(u32, String)>> {
        let mut st = self
            .conn
            .prepare("SELECT part_number, etag FROM upload_parts WHERE upload_id = ?1 ORDER BY part_number")?;
        let rows = st.query_map(params![upload_id], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, String>(1)?)))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn record_part(&self, upload_id: &str, part: u32, etag: &str) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO upload_parts (upload_id, part_number, etag) VALUES (?1, ?2, ?3)",
            params![upload_id, part, etag],
        )?;
        Ok(())
    }
}
