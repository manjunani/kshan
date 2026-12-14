//! Agent Link storage: `data_dir()/agentlink.db` (settings, approvals, audit).

use crate::common::data_dir;
use crate::error::{CamError, Result};
use rusqlite::{params, Connection, OptionalExtension};

/// Pending rows older than this count as expired (the asking process died).
const STALE_PENDING_S: i64 = 600;

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AgentLinkSettings {
    /// Master switch; off by default.
    pub enabled: bool,
}

impl Default for AgentLinkSettings {
    fn default() -> Self {
        Self { enabled: false }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ApprovalRequest {
    pub id: i64,
    /// Unix seconds.
    pub created_at: i64,
    /// Who asks: the MCP client's self-reported name, or "Kshan".
    pub caller: String,
    pub tool: String,
    /// One line shown in the prompt.
    pub summary: String,
    /// "pending", "approved", "denied" or "expired".
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AuditEntry {
    pub id: i64,
    /// Unix seconds.
    pub at: i64,
    pub caller: String,
    pub tool: String,
    /// "auto" (no approval needed), "approved", "denied", "expired", "off" or "error".
    pub decision: String,
    /// Size of the result sent back to the caller.
    pub result_bytes: u64,
    pub note: String,
}

/// Database files already set up (WAL and tables) by this process.
fn initialized() -> &'static std::sync::Mutex<std::collections::HashSet<std::path::PathBuf>> {
    static I: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<std::path::PathBuf>>> =
        std::sync::OnceLock::new();
    I.get_or_init(Default::default)
}

pub(crate) fn open() -> Result<Connection> {
    let dir = data_dir();
    let path = dir.join("agentlink.db");
    let fresh = !initialized().lock().unwrap_or_else(|e| e.into_inner()).contains(&path);
    if fresh {
        std::fs::create_dir_all(&dir)?;
    }
    let conn = Connection::open(&path)?;
    conn.busy_timeout(std::time::Duration::from_secs(10))?;
    if !fresh && path.exists() {
        return Ok(conn);
    }
    conn.execute_batch(
        "PRAGMA journal_mode=WAL;
         CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS approvals (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            created_at INTEGER NOT NULL,
            caller TEXT NOT NULL,
            tool TEXT NOT NULL,
            summary TEXT NOT NULL,
            status TEXT NOT NULL,
            decided_at INTEGER);
         CREATE TABLE IF NOT EXISTS audit (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            at INTEGER NOT NULL,
            caller TEXT NOT NULL,
            tool TEXT NOT NULL,
            decision TEXT NOT NULL,
            result_bytes INTEGER NOT NULL,
            note TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS harness_log (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            at INTEGER NOT NULL,
            who TEXT NOT NULL,
            kind TEXT NOT NULL,
            what TEXT NOT NULL,
            result TEXT NOT NULL,
            undo TEXT);",
    )?;
    initialized().lock().unwrap_or_else(|e| e.into_inner()).insert(path);
    Ok(conn)
}

pub(crate) fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

pub fn load_settings() -> Result<AgentLinkSettings> {
    let conn = open()?;
    let raw: Option<String> =
        conn.query_row("SELECT value FROM settings WHERE key = 'agentlink'", [], |r| r.get(0)).optional()?;
    let Some(raw) = raw else { return Ok(AgentLinkSettings::default()) };
    let v: serde_json::Value = serde_json::from_str(&raw)?;
    Ok(AgentLinkSettings { enabled: v.get("enabled").and_then(|x| x.as_bool()).unwrap_or(false) })
}

/// Current settings (default: off).
#[uniffi::export]
pub fn agent_link_settings() -> Result<AgentLinkSettings> {
    load_settings()
}

#[uniffi::export]
pub fn set_agent_link_settings(s: AgentLinkSettings) -> Result<()> {
    let v = serde_json::json!({ "enabled": s.enabled });
    open()?.execute(
        "INSERT INTO settings (key, value) VALUES ('agentlink', ?1) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![v.to_string()],
    )?;
    Ok(())
}

fn approval_row(r: &rusqlite::Row) -> rusqlite::Result<ApprovalRequest> {
    Ok(ApprovalRequest {
        id: r.get(0)?,
        created_at: r.get(1)?,
        caller: r.get(2)?,
        tool: r.get(3)?,
        summary: r.get(4)?,
        status: r.get(5)?,
    })
}

/// Requests waiting for Approve or Deny, oldest first. The app polls this every second, so this
/// only reads: rows older than 10 minutes (the asking process died) are left out here and marked
/// expired when the next request is inserted.
#[uniffi::export]
pub fn pending_approvals() -> Result<Vec<ApprovalRequest>> {
    let conn = open()?;
    let mut st = conn.prepare(
        "SELECT id, created_at, caller, tool, summary, status FROM approvals
         WHERE status = 'pending' AND created_at >= ?1 ORDER BY id",
    )?;
    let rows = st.query_map(params![now() - STALE_PENDING_S], approval_row)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// Approves or denies one pending request. Errors when it is no longer pending.
#[uniffi::export]
pub fn decide_approval(id: i64, approve: bool) -> Result<()> {
    let status = if approve { "approved" } else { "denied" };
    let n = open()?.execute(
        "UPDATE approvals SET status = ?1, decided_at = ?2 WHERE id = ?3 AND status = 'pending'",
        params![status, now(), id],
    )?;
    if n == 0 {
        return Err(CamError::Other { msg: format!("approval request {id} is no longer pending") });
    }
    Ok(())
}

pub(crate) fn insert_approval(caller: &str, tool: &str, summary: &str) -> Result<i64> {
    let conn = open()?;
    conn.execute(
        "UPDATE approvals SET status = 'expired', decided_at = ?1 WHERE status = 'pending' AND created_at < ?2",
        params![now(), now() - STALE_PENDING_S],
    )?;
    conn.execute(
        "INSERT INTO approvals (created_at, caller, tool, summary, status) VALUES (?1, ?2, ?3, ?4, 'pending')",
        params![now(), caller, tool, summary],
    )?;
    Ok(conn.last_insert_rowid())
}

/// A request the owner's rules decided at once (no prompt), kept so the history stays complete.
pub(crate) fn insert_decided_approval(caller: &str, tool: &str, summary: &str, status: &str) -> Result<i64> {
    let conn = open()?;
    conn.execute(
        "INSERT INTO approvals (created_at, caller, tool, summary, status, decided_at) VALUES (?1, ?2, ?3, ?4, ?5, ?1)",
        params![now(), caller, tool, summary, status],
    )?;
    Ok(conn.last_insert_rowid())
}

pub(crate) fn approval_status(id: i64) -> Result<String> {
    Ok(open()?.query_row("SELECT status FROM approvals WHERE id = ?1", params![id], |r| r.get(0))?)
}

/// Marks a still-pending request expired; returns the final status (a late decision wins).
pub(crate) fn expire_approval(id: i64) -> Result<String> {
    let conn = open()?;
    conn.execute(
        "UPDATE approvals SET status = 'expired', decided_at = ?1 WHERE id = ?2 AND status = 'pending'",
        params![now(), id],
    )?;
    Ok(conn.query_row("SELECT status FROM approvals WHERE id = ?1", params![id], |r| r.get(0))?)
}

/// Appends one audit row.
pub fn record_audit(caller: &str, tool: &str, decision: &str, result_bytes: u64, note: &str) -> Result<()> {
    open()?.execute(
        "INSERT INTO audit (at, caller, tool, decision, result_bytes, note) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![now(), caller, tool, decision, result_bytes as i64, super::cut(note, 500)],
    )?;
    Ok(())
}

/// Newest audit rows first.
#[uniffi::export]
pub fn audit_log(limit: u32) -> Result<Vec<AuditEntry>> {
    let conn = open()?;
    let mut st = conn.prepare(
        "SELECT id, at, caller, tool, decision, result_bytes, note FROM audit ORDER BY id DESC LIMIT ?1",
    )?;
    let rows = st.query_map(params![limit.max(1) as i64], |r| {
        Ok(AuditEntry {
            id: r.get(0)?,
            at: r.get(1)?,
            caller: r.get(2)?,
            tool: r.get(3)?,
            decision: r.get(4)?,
            result_bytes: r.get::<_, i64>(5)?.max(0) as u64,
            note: r.get(6)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}
