//! Confidence ladder (R-055): six practice levels; three passing takes at the current level
//! unlock the next. State lives in `data_dir()/coach.db`, table `ladder` (one row).

use crate::coach::SpeechStats;
use crate::common::data_dir;
use crate::error::Result;
use rusqlite::{params, Connection, OptionalExtension};

/// (title, target length in seconds) per level, level 1 first.
pub const LEVELS: [(&str, f64); 6] = [
    ("10 s at your desk", 10.0),
    ("30 s about your day", 30.0),
    ("60 s about something you love", 60.0),
    ("30 s standing, outdoors", 30.0),
    ("60 s in a public place", 60.0),
    ("2 min story, one take", 120.0),
];
pub const PASSES_TO_UNLOCK: u32 = 3;
pub const MAX_FILLERS_PER_MIN: f64 = 4.0;
pub const MIN_EYE_CONTACT: f64 = 0.5;

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct LadderStatus {
    /// 1..=6.
    pub level: u32,
    pub title: String,
    pub target_s: f64,
    pub takes_at_level: u32,
    pub passed_at_level: u32,
    pub next_unlock_hint: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct LadderTake {
    take_id: i64,
    level: u32,
    passed: bool,
}

/// A take passes with at most 4 fillers per minute and at least 50% eye contact
/// (no eye-contact measurement = not passed).
pub fn take_passes(stats: &SpeechStats) -> bool {
    stats.fillers_per_minute <= MAX_FILLERS_PER_MIN && stats.eye_contact_ratio.is_some_and(|e| e >= MIN_EYE_CONTACT)
}

fn open_db() -> Result<Connection> {
    let dir = data_dir();
    std::fs::create_dir_all(&dir)?;
    let conn = Connection::open(dir.join("coach.db"))?;
    conn.busy_timeout(std::time::Duration::from_secs(10))?;
    conn.execute_batch("CREATE TABLE IF NOT EXISTS ladder (level INTEGER NOT NULL, takes TEXT NOT NULL);")?;
    Ok(conn)
}

fn load(conn: &Connection) -> Result<(u32, Vec<LadderTake>)> {
    let row: Option<(u32, String)> =
        conn.query_row("SELECT level, takes FROM ladder LIMIT 1", [], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    match row {
        Some((level, takes)) => Ok((level.clamp(1, LEVELS.len() as u32), serde_json::from_str(&takes)?)),
        None => Ok((1, Vec::new())),
    }
}

fn store(conn: &Connection, level: u32, takes: &[LadderTake]) -> Result<()> {
    conn.execute("DELETE FROM ladder", [])?;
    conn.execute("INSERT INTO ladder (level, takes) VALUES (?1, ?2)", params![level, serde_json::to_string(takes)?])?;
    Ok(())
}

fn status(level: u32, takes: &[LadderTake]) -> LadderStatus {
    let (title, target_s) = LEVELS[(level - 1) as usize];
    let at: Vec<&LadderTake> = takes.iter().filter(|t| t.level == level).collect();
    let passed = at.iter().filter(|t| t.passed).count() as u32;
    let next_unlock_hint = if level as usize == LEVELS.len() {
        if passed >= PASSES_TO_UNLOCK {
            "You've climbed the whole ladder. Keep practising to stay sharp.".to_string()
        } else {
            let left = PASSES_TO_UNLOCK - passed;
            format!("Top level: {left} more passing take{} to complete the ladder.", if left == 1 { "" } else { "s" })
        }
    } else {
        let left = PASSES_TO_UNLOCK.saturating_sub(passed);
        let (next_title, _) = LEVELS[level as usize];
        format!(
            "{left} more passing take{} (4 or fewer fillers a minute, eye contact 50% or more) unlocks level {}: {next_title}",
            if left == 1 { "" } else { "s" },
            level + 1
        )
    };
    LadderStatus {
        level,
        title: title.to_string(),
        target_s,
        takes_at_level: at.len() as u32,
        passed_at_level: passed,
        next_unlock_hint,
    }
}

/// Current level and progress.
#[uniffi::export]
pub fn ladder_status() -> Result<LadderStatus> {
    let conn = open_db()?;
    let (level, takes) = load(&conn)?;
    Ok(status(level, &takes))
}

/// Records a take at the current level; the third passing take unlocks the next level.
/// Recording the same take id twice changes nothing.
#[uniffi::export]
pub fn ladder_record_take(take_id: i64, stats: SpeechStats) -> Result<LadderStatus> {
    let conn = open_db()?;
    let (mut level, mut takes) = load(&conn)?;
    if !takes.iter().any(|t| t.take_id == take_id) {
        takes.push(LadderTake { take_id, level, passed: take_passes(&stats) });
        let passed = takes.iter().filter(|t| t.level == level && t.passed).count() as u32;
        if passed >= PASSES_TO_UNLOCK && (level as usize) < LEVELS.len() {
            level += 1;
        }
        store(&conn, level, &takes)?;
    }
    Ok(status(level, &takes))
}

/// Starts the ladder again at level 1.
#[uniffi::export]
pub fn ladder_reset() -> Result<LadderStatus> {
    let conn = open_db()?;
    store(&conn, 1, &[])?;
    Ok(status(1, &[]))
}
