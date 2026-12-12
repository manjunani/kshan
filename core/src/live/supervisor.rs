//! Owns the outputs during a live session (R-022, R-023, R-024).
//!
//! `tick()` runs about once a second:
//! - Green when speed >= 0.97, Yellow when 0.85..0.97 or reconnecting, Red when the speed is
//!   lower or the output failed or is paused.
//! - Two consecutive slow polls (Yellow/Red by speed) lower the bitrate one ladder rung, so a
//!   drop reacts within about 2 s (limit 5 s). 30 s of steady Green raises it one rung, never
//!   above the plan.
//! - A failed output is stopped and restarted with backoff 1, 2, 5, 10, 30 s; the other
//!   outputs are not touched. Its status says "paused" with the reason.
//!
//! Time comes from a [`Clock`] so tests can run minutes of simulated time instantly.

use super::output::{OutputHealth, StreamOutput};
use super::planner::{next_bitrate, PlannedOutput};
use super::{Health, Platform};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const BACKOFF_S: [u64; 5] = [1, 2, 5, 10, 30];
pub const BAD_POLLS_TO_LOWER: u32 = 2;
pub const GREEN_TO_RAISE: Duration = Duration::from_secs(30);
pub const GREEN_SPEED: f64 = 0.97;
pub const YELLOW_SPEED: f64 = 0.85;

pub trait Clock: Send + Sync {
    /// Monotonic time since an arbitrary start.
    fn now(&self) -> Duration;
}

pub struct SystemClock {
    start: Instant,
}
impl SystemClock {
    pub fn new() -> Self {
        Self { start: Instant::now() }
    }
}
impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}
impl Clock for SystemClock {
    fn now(&self) -> Duration {
        self.start.elapsed()
    }
}

/// A clock tests move by hand.
#[derive(Default)]
pub struct ManualClock {
    t: Mutex<Duration>,
}
impl ManualClock {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn advance(&self, d: Duration) {
        *self.t.lock().unwrap() += d;
    }
}
impl Clock for ManualClock {
    fn now(&self) -> Duration {
        *self.t.lock().unwrap()
    }
}

/// One row of the live dashboard.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct OutputStatus {
    pub platform: Platform,
    pub state: Health,
    pub bitrate_kbps: u32,
    pub message: String,
}

/// Colour for a health reading.
pub fn classify(h: &OutputHealth) -> Health {
    if h.error.is_some() {
        return Health::Red;
    }
    if h.reconnecting {
        return Health::Yellow;
    }
    match h.speed {
        None => Health::Yellow,
        Some(s) if s >= GREEN_SPEED => Health::Green,
        Some(s) if s >= YELLOW_SPEED => Health::Yellow,
        Some(_) => Health::Red,
    }
}

struct Failure {
    retry_at: Duration,
    reason: String,
}

struct Slot {
    output: Box<dyn StreamOutput>,
    plan: PlannedOutput,
    current_kbps: u32,
    state: Health,
    message: String,
    bad_polls: u32,
    green_since: Option<Duration>,
    fail_streak: usize,
    failure: Option<Failure>,
}

impl Slot {
    fn schedule_retry(&mut self, now: Duration, reason: String) {
        let wait = Duration::from_secs(BACKOFF_S[self.fail_streak.min(BACKOFF_S.len() - 1)]);
        self.fail_streak += 1;
        self.state = Health::Red;
        self.message = format!("paused: {reason}; reconnecting in {} s", wait.as_secs());
        self.failure = Some(Failure { retry_at: now + wait, reason });
        self.bad_polls = 0;
        self.green_since = None;
    }
}

pub struct Supervisor {
    slots: Vec<Slot>,
    clock: Arc<dyn Clock>,
}

impl Supervisor {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self { slots: Vec::new(), clock }
    }

    pub fn add(&mut self, output: Box<dyn StreamOutput>, plan: PlannedOutput) {
        let paused = plan.paused_reason.clone();
        self.slots.push(Slot {
            output,
            current_kbps: plan.video_kbps,
            state: if paused.is_some() { Health::Red } else { Health::Yellow },
            message: match paused {
                Some(r) => format!("paused: {r}"),
                None => "starting".into(),
            },
            plan,
            bad_polls: 0,
            green_since: None,
            fail_streak: 0,
            failure: None,
        });
    }

    /// Starts every output that the plan did not pause. A start failure is retried with backoff.
    pub fn start_all(&mut self) {
        let now = self.clock.now();
        for slot in &mut self.slots {
            if slot.plan.is_paused() {
                continue;
            }
            let plan = slot.plan.clone();
            if let Err(e) = slot.output.start(&plan) {
                slot.schedule_retry(now, e.to_string());
            }
        }
    }

    pub fn tick(&mut self) {
        let now = self.clock.now();
        for slot in &mut self.slots {
            if slot.plan.is_paused() {
                continue;
            }

            if let Some(f) = &slot.failure {
                if now < f.retry_at {
                    let left = (f.retry_at - now).as_secs_f64().ceil() as u64;
                    slot.message = format!("paused: {}; reconnecting in {} s", f.reason, left.max(1));
                    continue;
                }
                let plan = slot.plan.at_bitrate(slot.current_kbps);
                match slot.output.start(&plan) {
                    Ok(()) => {
                        slot.failure = None;
                        slot.state = Health::Yellow;
                        slot.message = "reconnecting".into();
                        slot.bad_polls = 0;
                        slot.green_since = None;
                    }
                    Err(e) => slot.schedule_retry(now, e.to_string()),
                }
                continue;
            }

            let h = slot.output.poll();
            if let Some(reason) = h.error.clone() {
                slot.output.stop();
                slot.schedule_retry(now, reason);
                continue;
            }
            let state = classify(&h);
            slot.state = state;
            if h.reconnecting || h.speed.is_none() {
                // Starting up: not a sign of a slow uplink, so no bitrate change.
                slot.message = "reconnecting".into();
                slot.bad_polls = 0;
                slot.green_since = None;
                continue;
            }
            let speed = h.speed.unwrap_or(0.0);
            match state {
                Health::Green => {
                    slot.fail_streak = 0;
                    slot.bad_polls = 0;
                    slot.message = "live".into();
                    let since = *slot.green_since.get_or_insert(now);
                    if now.saturating_sub(since) >= GREEN_TO_RAISE && slot.current_kbps < slot.plan.video_kbps {
                        let up = next_bitrate(slot.current_kbps, Health::Green, slot.plan.video_kbps);
                        if up > slot.current_kbps && slot.output.set_bitrate(up).is_ok() {
                            slot.current_kbps = up;
                            slot.message = format!("live; raised to {up} kbps");
                        }
                        slot.green_since = Some(now);
                    }
                }
                Health::Yellow | Health::Red => {
                    slot.green_since = None;
                    slot.bad_polls += 1;
                    slot.message = format!("slow upload ({speed:.2}x)");
                    if slot.bad_polls >= BAD_POLLS_TO_LOWER {
                        let down = next_bitrate(slot.current_kbps, state, slot.plan.video_kbps);
                        if down < slot.current_kbps {
                            match slot.output.set_bitrate(down) {
                                Ok(()) => {
                                    slot.current_kbps = down;
                                    slot.message = format!("slow upload; lowered to {down} kbps");
                                }
                                Err(e) => {
                                    slot.output.stop();
                                    slot.schedule_retry(now, e.to_string());
                                    continue;
                                }
                            }
                        }
                        slot.bad_polls = 0;
                    }
                }
            }
        }
    }

    pub fn stop_all(&mut self) {
        for slot in &mut self.slots {
            if !slot.plan.is_paused() {
                slot.output.stop();
            }
        }
    }

    pub fn snapshot(&self) -> Vec<OutputStatus> {
        self.slots
            .iter()
            .map(|s| OutputStatus {
                platform: s.plan.platform,
                state: s.state,
                bitrate_kbps: if s.plan.is_paused() || s.failure.is_some() { 0 } else { s.current_kbps },
                message: s.message.clone(),
            })
            .collect()
    }
}
