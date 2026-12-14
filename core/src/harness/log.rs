//! The harness's own history rows (recipe runs, the owner's changes, backups the app finished),
//! in the `harness_log` table of `agentlink.db`. Agent calls stay in the `audit` table.

use crate::agentlink::store;
use crate::error::Result;
use rusqlite::params;

/// `kind`: "you" (the owner in the app), "recipe" or "event".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogRow {
    pub id: i64,
    pub at: i64,
    pub who: String,
    pub kind: String,
    pub what: String,
    pub result: String,
    /// Undo token, for example "recipe_off:<id>".
    pub undo: Option<String>,
}

pub fn record(who: &str, kind: &str, what: &str, result: &str, undo: Option<&str>) -> Result<()> {
    store::open()?.execute(
        "INSERT INTO harness_log (at, who, kind, what, result, undo) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![store::now(), who, kind, crate::agentlink::cut(what, 300), crate::agentlink::cut(result, 500), undo],
    )?;
    Ok(())
}

/// Logs and ignores a failure to log.
pub fn note(who: &str, kind: &str, what: &str, result: &str, undo: Option<&str>) {
    if let Err(e) = record(who, kind, what, result, undo) {
        log::warn!("harness log write failed: {e}");
    }
}

/// Newest first, older than `before` (unix seconds) when given.
pub fn rows(limit: u32, before: Option<i64>) -> Result<Vec<LogRow>> {
    let conn = store::open()?;
    let mut st = conn.prepare(
        "SELECT id, at, who, kind, what, result, undo FROM harness_log WHERE at < ?1 ORDER BY at DESC, id DESC LIMIT ?2",
    )?;
    let rows = st.query_map(params![before.unwrap_or(i64::MAX), limit.max(1) as i64], |r| {
        Ok(LogRow { id: r.get(0)?, at: r.get(1)?, who: r.get(2)?, kind: r.get(3)?, what: r.get(4)?, result: r.get(5)?, undo: r.get(6)? })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// Agent audit rows, newest first, older than `before` when given.
pub fn audit_rows(limit: u32, before: Option<i64>) -> Result<Vec<crate::agentlink::AuditEntry>> {
    let conn = store::open()?;
    let mut st = conn.prepare(
        "SELECT id, at, caller, tool, decision, result_bytes, note FROM audit WHERE at < ?1 ORDER BY at DESC, id DESC LIMIT ?2",
    )?;
    let rows = st.query_map(params![before.unwrap_or(i64::MAX), limit.max(1) as i64], |r| {
        Ok(crate::agentlink::AuditEntry {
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

/// Agent names seen in the audit log (without "(self-reported)"), newest first, no recipes.
pub fn known_agents() -> Result<Vec<String>> {
    let conn = store::open()?;
    let mut st = conn.prepare("SELECT caller, MAX(at) AS last FROM audit GROUP BY caller ORDER BY last DESC LIMIT 50")?;
    let rows = st.query_map([], |r| r.get::<_, String>(0))?;
    let mut out: Vec<String> = Vec::new();
    for c in rows.flatten() {
        let n = super::rules::strip_self_reported(&c);
        if n.is_empty() || n.starts_with(super::recipes::RECIPE_PREFIX) || out.iter().any(|o| o.eq_ignore_ascii_case(&n)) {
            continue;
        }
        out.push(n);
    }
    Ok(out)
}
