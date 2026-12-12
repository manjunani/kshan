//! Live director (R-049): turns face and speech events into short spoken cues.
//!
//! Pure logic; Swift feeds face detection results, the running word count from live speech
//! recognition and a clock tick, and speaks the returned cues. Nothing leaves the Mac (R-050).

use std::collections::VecDeque;
use std::sync::Mutex;

/// Face absent this long (s) -> "out of frame".
const OUT_OF_FRAME_S: f64 = 2.0;
/// Face present but not looking at the lens longer than this (s) -> "look at the lens".
const LOOK_AWAY_S: f64 = 4.0;
/// Pace window (s) and limit (words per minute).
const PACE_WINDOW_S: f64 = 15.0;
const FAST_WPM: f64 = 180.0;
/// "Wrap up" this many seconds before the target length.
const WRAP_UP_LEAD_S: f64 = 20.0;
/// "Good job" after this long looking at the lens with a pace in GOOD_WPM, at most once per GOOD_GAP_S.
const GOOD_LOOK_S: f64 = 30.0;
const GOOD_WPM: (f64, f64) = (120.0, 170.0);
const GOOD_GAP_S: f64 = 60.0;
/// Same cue kind is not repeated within this many seconds.
const COOLDOWN_S: f64 = 10.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum CueKind {
    OutOfFrame,
    LookAtLens,
    SlowDown,
    WrapUp,
    GoodJob,
}

impl CueKind {
    fn index(self) -> usize {
        self as usize
    }
    fn text(self) -> &'static str {
        match self {
            CueKind::OutOfFrame => "You're out of frame",
            CueKind::LookAtLens => "Look at the lens",
            CueKind::SlowDown => "Slow down a little",
            CueKind::WrapUp => "Twenty seconds left, start wrapping up",
            CueKind::GoodJob => "Nice, keep going",
        }
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Cue {
    pub kind: CueKind,
    pub text: String,
    pub t_s: f64,
}

#[derive(Debug, Default)]
struct State {
    absent_since: Option<f64>,
    not_looking_since: Option<f64>,
    looking_since: Option<f64>,
    /// (time, cumulative words), oldest first.
    words: VecDeque<(f64, u32)>,
    target_s: Option<f64>,
    wrap_up_done: bool,
    last_good: Option<f64>,
    last_cue: [Option<f64>; 5],
}

impl State {
    /// Words per minute over the last PACE_WINDOW_S; None until a full window of data exists.
    fn pace(&self, t: f64) -> Option<f64> {
        let (_, latest) = *self.words.iter().rev().find(|(ts, _)| *ts <= t)?;
        let &(base_t, base_n) = self.words.iter().rev().find(|(ts, _)| *ts <= t - PACE_WINDOW_S)?;
        let span = t - base_t;
        if span <= 0.0 {
            return None;
        }
        Some(latest.saturating_sub(base_n) as f64 / span * 60.0)
    }

    fn try_fire(&mut self, kind: CueKind, t: f64, out: &mut Vec<Cue>) {
        if let Some(last) = self.last_cue[kind.index()] {
            if t - last < COOLDOWN_S {
                return;
            }
        }
        self.last_cue[kind.index()] = Some(t);
        out.push(Cue { kind, text: kind.text().to_string(), t_s: t });
    }

    fn evaluate(&mut self, t: f64) -> Vec<Cue> {
        let mut out = Vec::new();
        if self.absent_since.is_some_and(|a| t - a >= OUT_OF_FRAME_S) {
            self.try_fire(CueKind::OutOfFrame, t, &mut out);
        }
        if self.not_looking_since.is_some_and(|n| t - n > LOOK_AWAY_S) {
            self.try_fire(CueKind::LookAtLens, t, &mut out);
        }
        let pace = self.pace(t);
        if pace.is_some_and(|p| p > FAST_WPM) {
            self.try_fire(CueKind::SlowDown, t, &mut out);
        }
        if let Some(target) = self.target_s {
            if !self.wrap_up_done && t >= target - WRAP_UP_LEAD_S {
                self.wrap_up_done = true;
                self.try_fire(CueKind::WrapUp, t, &mut out);
            }
        }
        let good_pace = pace.is_some_and(|p| p >= GOOD_WPM.0 && p <= GOOD_WPM.1);
        let looked_long = self.looking_since.is_some_and(|l| t - l >= GOOD_LOOK_S);
        let gap_ok = self.last_good.is_none_or(|g| t - g >= GOOD_GAP_S);
        if good_pace && looked_long && gap_ok {
            self.last_good = Some(t);
            self.try_fire(CueKind::GoodJob, t, &mut out);
        }
        out
    }
}

/// Cue engine for one recording. Times are seconds since the recording started.
#[derive(uniffi::Object)]
pub struct DirectorEngine {
    state: Mutex<State>,
}

impl Default for DirectorEngine {
    fn default() -> Self {
        Self { state: Mutex::new(State::default()) }
    }
}

#[uniffi::export]
impl DirectorEngine {
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self::default()
    }

    /// Face detection result at `t_s`.
    pub fn face(&self, t_s: f64, present: bool, looking_at_lens: bool) -> Vec<Cue> {
        let mut s = self.state.lock().unwrap();
        if !present {
            s.absent_since.get_or_insert(t_s);
            s.not_looking_since = None;
            s.looking_since = None;
        } else {
            s.absent_since = None;
            if looking_at_lens {
                s.not_looking_since = None;
                s.looking_since.get_or_insert(t_s);
            } else {
                s.looking_since = None;
                s.not_looking_since.get_or_insert(t_s);
            }
        }
        s.evaluate(t_s)
    }

    /// Cumulative word count from live speech at `t_s`.
    pub fn words(&self, t_s: f64, total_words: u32) -> Vec<Cue> {
        let mut s = self.state.lock().unwrap();
        s.words.push_back((t_s, total_words));
        // Keep one sample older than the pace window as its base.
        while s.words.len() > 2 && s.words[1].0 <= t_s - PACE_WINDOW_S {
            s.words.pop_front();
        }
        s.evaluate(t_s)
    }

    /// Clock tick; `target_s` is the planned take length, when there is one.
    pub fn tick(&self, t_s: f64, target_s: Option<f64>) -> Vec<Cue> {
        let mut s = self.state.lock().unwrap();
        if s.target_s != target_s {
            s.target_s = target_s;
            s.wrap_up_done = false;
        }
        s.evaluate(t_s)
    }

    /// Clears all state for a new recording.
    pub fn reset(&self) {
        *self.state.lock().unwrap() = State::default();
    }
}
