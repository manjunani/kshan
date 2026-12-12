//! Automatic bitrate plan (R-021) and mid-stream adaptation steps (R-022).
//! Pure functions: no I/O.

use super::{Health, Platform};

pub const AUDIO_KBPS: u32 = 128;
pub const FPS: u32 = 30;
/// Share of the measured upload the streams may use together.
pub const BUDGET_SHARE: f64 = 0.8;
pub const PAUSED_TOO_SLOW: &str = "upload too slow";

/// Video bitrate ladder, best first: (kbps, short side in lines).
pub const LADDER: [(u32, u32); 6] =
    [(6000, 1080), (4500, 1080), (3000, 1080), (2500, 720), (1500, 720), (1000, 480)];
pub const FLOOR_KBPS: u32 = 1000;

/// Order in which outputs are lowered, and paused, when upload is short (user decision):
/// YouTube first, then Instagram, then X.
pub const LOWER_ORDER: [Platform; 3] = [Platform::Youtube, Platform::Instagram, Platform::X];

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PlannedOutput {
    pub platform: Platform,
    pub video_kbps: u32,
    pub audio_kbps: u32,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// Set when the upload cannot carry even the 480p floor for this output.
    pub paused_reason: Option<String>,
}

impl PlannedOutput {
    pub fn is_paused(&self) -> bool {
        self.paused_reason.is_some()
    }

    /// Video plus audio, 0 when paused.
    pub fn total_kbps(&self) -> u32 {
        if self.is_paused() {
            0
        } else {
            self.video_kbps + self.audio_kbps
        }
    }

    /// The same output at another video bitrate, with the matching ladder resolution.
    pub fn at_bitrate(&self, video_kbps: u32) -> PlannedOutput {
        let (width, height) = resolution_for_kbps(self.platform, video_kbps);
        PlannedOutput { video_kbps, width, height, ..self.clone() }
    }
}

/// Frame size for a platform at `lines` (short side): 16:9 landscape or 9:16 portrait.
pub fn frame_size(platform: Platform, lines: u32) -> (u32, u32) {
    let long = ((lines * 16 / 9) + 1) & !1; // even: 1080->1920, 720->1280, 480->854
    if platform.is_vertical() {
        (lines, long)
    } else {
        (long, lines)
    }
}

/// Resolution the ladder uses at `kbps` (the rung at or below it; 480p below the floor).
pub fn resolution_for_kbps(platform: Platform, kbps: u32) -> (u32, u32) {
    let lines = LADDER.iter().find(|(k, _)| *k <= kbps).map(|(_, l)| *l).unwrap_or(480);
    frame_size(platform, lines)
}

fn budget_kbps(upload_mbps: f64) -> u64 {
    if !upload_mbps.is_finite() || upload_mbps <= 0.0 {
        return 0;
    }
    (upload_mbps * 1000.0 * BUDGET_SHARE).floor() as u64
}

/// Plans one output per target so video plus audio stays within 80% of `upload_mbps`.
///
/// Every output starts at 1080p 6000 kbps. While over budget, outputs step down the ladder
/// one rung at a time in [`LOWER_ORDER`] (YouTube, Instagram, X, then again). If the 480p
/// floor cannot fit for all, the lowest-priority outputs (same order) are marked paused
/// with "upload too slow" and the rest are planned again. Output order follows `targets`.
pub fn plan(upload_mbps: f64, targets: &[Platform]) -> Vec<PlannedOutput> {
    let mut uniq: Vec<Platform> = Vec::new();
    for p in targets {
        if !uniq.contains(p) {
            uniq.push(*p);
        }
    }
    let budget = budget_kbps(upload_mbps);
    let floor_total = (FLOOR_KBPS + AUDIO_KBPS) as u64;
    let last = LADDER.len() - 1;

    let mut paused = vec![false; uniq.len()];
    let mut levels = vec![0usize; uniq.len()];
    let order: Vec<usize> = LOWER_ORDER
        .iter()
        .filter_map(|p| uniq.iter().position(|q| q == p))
        .collect();

    // Pause lowest-priority outputs until the floors fit.
    let active_count = |paused: &[bool]| paused.iter().filter(|x| !**x).count() as u64;
    for &i in &order {
        if active_count(&paused) * floor_total <= budget {
            break;
        }
        paused[i] = true;
    }

    let total = |levels: &[usize], paused: &[bool]| -> u64 {
        levels
            .iter()
            .zip(paused)
            .filter(|(_, p)| !**p)
            .map(|(l, _)| (LADDER[*l].0 + AUDIO_KBPS) as u64)
            .sum()
    };

    'outer: while total(&levels, &paused) > budget {
        let mut stepped = false;
        for &i in &order {
            if paused[i] || levels[i] >= last {
                continue;
            }
            levels[i] += 1;
            stepped = true;
            if total(&levels, &paused) <= budget {
                break 'outer;
            }
        }
        if !stepped {
            break; // all at floor; cannot happen after the pause pass, kept as a guard
        }
    }

    uniq.iter()
        .enumerate()
        .map(|(i, p)| {
            let (kbps, lines) = LADDER[levels[i]];
            let (width, height) = frame_size(*p, lines);
            if paused[i] {
                PlannedOutput {
                    platform: *p,
                    video_kbps: 0,
                    audio_kbps: 0,
                    width,
                    height,
                    fps: FPS,
                    paused_reason: Some(PAUSED_TOO_SLOW.into()),
                }
            } else {
                PlannedOutput {
                    platform: *p,
                    video_kbps: kbps,
                    audio_kbps: AUDIO_KBPS,
                    width,
                    height,
                    fps: FPS,
                    paused_reason: None,
                }
            }
        })
        .collect()
}

/// Next video bitrate for a running output: one rung down on Yellow/Red (never below the
/// floor), one rung up on Green (never above `max_kbps`, the planned bitrate).
pub fn next_bitrate(current_kbps: u32, health: Health, max_kbps: u32) -> u32 {
    match health {
        Health::Green => LADDER
            .iter()
            .rev()
            .map(|(k, _)| *k)
            .find(|k| *k > current_kbps)
            .unwrap_or(current_kbps)
            .min(max_kbps),
        Health::Yellow | Health::Red => LADDER
            .iter()
            .map(|(k, _)| *k)
            .find(|k| *k < current_kbps)
            .unwrap_or(FLOOR_KBPS)
            .max(FLOOR_KBPS),
    }
}
