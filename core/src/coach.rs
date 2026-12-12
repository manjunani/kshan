//! Practice coach analysis and history (R-046, R-048).
//!
//! `analyze_speech` turns timed words from the on-device transcriber into the take's numbers;
//! takes are kept in `data_dir()/coach.db` (SQLite).

use crate::common::data_dir;
use crate::error::Result;
use rusqlite::{params, Connection};

/// Pauses longer than this count in `pauses_over_2s`.
const LONG_PAUSE_S: f64 = 2.0;
/// "so" counts as a filler when it starts the take or follows a pause longer than this.
const SO_PAUSE_S: f64 = 0.6;
const SINGLE_FILLERS: &[&str] =
    &["um", "uh", "umm", "uhh", "er", "ah", "like", "basically", "actually", "literally"];
const TWO_WORD_FILLERS: &[(&str, &str)] = &[("you", "know"), ("i", "mean")];

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TimedWord {
    pub text: String,
    pub start_s: f64,
    pub duration_s: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, uniffi::Record)]
pub struct FillerCount {
    pub word: String,
    pub count: u32,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize, uniffi::Record)]
pub struct SpeechStats {
    pub words: u32,
    pub words_per_minute: f64,
    pub fillers: u32,
    pub fillers_per_minute: f64,
    /// Most frequent first.
    pub filler_breakdown: Vec<FillerCount>,
    pub pauses_over_2s: u32,
    pub longest_pause_s: f64,
    /// Share of sampled frames looking at the lens (0..1), when measured.
    pub eye_contact_ratio: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Take {
    pub id: i64,
    /// Unix seconds.
    pub created_at: i64,
    pub source_path: String,
    pub duration_s: f64,
    pub transcript: String,
    pub stats: SpeechStats,
}

/// Latest take minus first take.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TakeComparison {
    pub first_id: i64,
    pub latest_id: i64,
    pub wpm_change: f64,
    pub fillers_per_minute_change: f64,
    pub pauses_change: i64,
    /// None unless both takes have an eye-contact ratio.
    pub eye_contact_change: Option<f64>,
}

fn normalize(word: &str) -> String {
    word.chars().filter(|c| c.is_alphanumeric() || *c == '\'').collect::<String>().to_lowercase()
}

/// Words per minute, fillers, pauses (R-046).
#[uniffi::export]
pub fn analyze_speech(words: Vec<TimedWord>, total_duration_s: f64, eye_contact_ratio: Option<f64>) -> SpeechStats {
    // Tokens that are pure punctuation are not words.
    let words: Vec<&TimedWord> = words.iter().filter(|w| !normalize(&w.text).is_empty()).collect();
    let norm: Vec<String> = words.iter().map(|w| normalize(&w.text)).collect();
    let gap_before = |i: usize| -> f64 {
        if i == 0 {
            return f64::INFINITY;
        }
        let prev = words[i - 1];
        words[i].start_s - (prev.start_s + prev.duration_s)
    };

    let mut counts: Vec<FillerCount> = Vec::new();
    let mut bump = |w: &str| match counts.iter_mut().find(|c| c.word == w) {
        Some(c) => c.count += 1,
        None => counts.push(FillerCount { word: w.to_string(), count: 1 }),
    };
    let mut i = 0;
    while i < norm.len() {
        if let Some((a, b)) = TWO_WORD_FILLERS.iter().find(|(a, b)| norm[i] == *a && norm.get(i + 1).map(String::as_str) == Some(*b)) {
            bump(&format!("{a} {b}"));
            i += 2;
            continue;
        }
        let w = norm[i].as_str();
        if SINGLE_FILLERS.contains(&w) || (w == "so" && gap_before(i) > SO_PAUSE_S) {
            bump(w);
        }
        i += 1;
    }
    counts.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.word.cmp(&b.word)));
    let fillers: u32 = counts.iter().map(|c| c.count).sum();

    let mut pauses_over_2s = 0u32;
    let mut longest = 0f64;
    for i in 1..words.len() {
        let gap = gap_before(i);
        if gap > LONG_PAUSE_S {
            pauses_over_2s += 1;
        }
        longest = longest.max(gap);
    }

    let minutes = total_duration_s / 60.0;
    let per_min = |n: u32| if minutes > 0.0 { n as f64 / minutes } else { 0.0 };
    SpeechStats {
        words: words.len() as u32,
        words_per_minute: per_min(words.len() as u32),
        fillers,
        fillers_per_minute: per_min(fillers),
        filler_breakdown: counts,
        pauses_over_2s,
        longest_pause_s: longest,
        eye_contact_ratio,
    }
}

fn open_db() -> Result<Connection> {
    let dir = data_dir();
    std::fs::create_dir_all(&dir)?;
    let conn = Connection::open(dir.join("coach.db"))?;
    conn.busy_timeout(std::time::Duration::from_secs(10))?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS takes (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            created_at INTEGER NOT NULL,
            source_path TEXT NOT NULL,
            duration_s REAL NOT NULL,
            transcript TEXT NOT NULL,
            stats TEXT NOT NULL);",
    )?;
    Ok(conn)
}

/// Stores a take and returns its id (R-048).
#[uniffi::export]
pub fn save_take(source_path: String, duration_s: f64, transcript: String, stats: SpeechStats) -> Result<i64> {
    let conn = open_db()?;
    conn.execute(
        "INSERT INTO takes (created_at, source_path, duration_s, transcript, stats) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![chrono::Utc::now().timestamp(), source_path, duration_s, transcript, serde_json::to_string(&stats)?],
    )?;
    Ok(conn.last_insert_rowid())
}

/// All takes, oldest first.
#[uniffi::export]
pub fn list_takes() -> Result<Vec<Take>> {
    let conn = open_db()?;
    let mut st = conn
        .prepare("SELECT id, created_at, source_path, duration_s, transcript, stats FROM takes ORDER BY id")?;
    let rows = st.query_map([], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?, r.get::<_, f64>(3)?,
            r.get::<_, String>(4)?, r.get::<_, String>(5)?))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (id, created_at, source_path, duration_s, transcript, stats) = row?;
        out.push(Take { id, created_at, source_path, duration_s, transcript, stats: serde_json::from_str(&stats)? });
    }
    Ok(out)
}

#[uniffi::export]
pub fn delete_take(id: i64) -> Result<()> {
    open_db()?.execute("DELETE FROM takes WHERE id = ?1", params![id])?;
    Ok(())
}

/// Latest take compared with the first; None with fewer than two takes (R-048).
#[uniffi::export]
pub fn compare_takes() -> Result<Option<TakeComparison>> {
    let takes = list_takes()?;
    if takes.len() < 2 {
        return Ok(None);
    }
    let (first, latest) = (&takes[0].stats, &takes[takes.len() - 1].stats);
    Ok(Some(TakeComparison {
        first_id: takes[0].id,
        latest_id: takes[takes.len() - 1].id,
        wpm_change: latest.words_per_minute - first.words_per_minute,
        fillers_per_minute_change: latest.fillers_per_minute - first.fillers_per_minute,
        pauses_change: latest.pauses_over_2s as i64 - first.pauses_over_2s as i64,
        eye_contact_change: match (latest.eye_contact_ratio, first.eye_contact_ratio) {
            (Some(l), Some(f)) => Some(l - f),
            _ => None,
        },
    }))
}
