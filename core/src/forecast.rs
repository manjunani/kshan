//! Heat and battery forecasts (R-051).
//!
//! Heating follows T(t) = Tinf - (Tinf - T0) * exp(-t / tau). For a fixed tau the model is linear
//! in (Tinf, T0), so the fit is a grid search over tau with a 2-parameter least squares at each
//! step. Per-clip fits are kept in `data_dir()/forecast.db` and averaged per preset.

use crate::common::data_dir;
use crate::error::Result;
use rusqlite::{params, Connection};

/// GoPro HERO12 shuts down at about this camera temperature (°C).
pub const DEFAULT_SHUTDOWN_C: f32 = 72.0;
/// tau grid, seconds (log-spaced).
const TAU_MIN_S: f64 = 20.0;
const TAU_MAX_S: f64 = 6.0 * 3600.0;
const TAU_STEPS: usize = 400;

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ThermalForecast {
    /// None when the fitted plateau stays below the shutdown temperature.
    pub minutes_to_shutdown: Option<f64>,
    /// Fitted steady-state temperature (°C).
    pub plateau_c: f64,
    /// Fitted time constant (minutes).
    pub tau_min: f64,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct BatteryPoint {
    pub t_s: f64,
    pub percent: f64,
}

/// Fitted heating curve.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeatFit {
    pub t0_c: f64,
    pub plateau_c: f64,
    pub tau_s: f64,
}

/// Fits the heating model to samples spread evenly over `duration_s`. None with < 3 samples.
pub fn fit_heating(samples: &[f32], duration_s: f64) -> Option<HeatFit> {
    let n = samples.len();
    if n < 3 || !(duration_s > 0.0) {
        return None;
    }
    let dt = duration_s / (n - 1) as f64;
    let ys: Vec<f64> = samples.iter().map(|&v| v as f64).collect();
    let mut best: Option<(f64, HeatFit)> = None;
    for k in 0..TAU_STEPS {
        let tau = TAU_MIN_S * (TAU_MAX_S / TAU_MIN_S).powf(k as f64 / (TAU_STEPS - 1) as f64);
        // y = a * (1 - e) + b * e, with a = Tinf, b = T0, e = exp(-t / tau)
        let (mut s11, mut s12, mut s22, mut s1y, mut s2y) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for (i, &y) in ys.iter().enumerate() {
            let e = (-(i as f64 * dt) / tau).exp();
            let (x1, x2) = (1.0 - e, e);
            s11 += x1 * x1;
            s12 += x1 * x2;
            s22 += x2 * x2;
            s1y += x1 * y;
            s2y += x2 * y;
        }
        let det = s11 * s22 - s12 * s12;
        if det.abs() < 1e-12 {
            continue;
        }
        let a = (s1y * s22 - s2y * s12) / det;
        let b = (s2y * s11 - s1y * s12) / det;
        let sse: f64 = ys
            .iter()
            .enumerate()
            .map(|(i, &y)| {
                let e = (-(i as f64 * dt) / tau).exp();
                let r = y - (a * (1.0 - e) + b * e);
                r * r
            })
            .sum();
        if best.as_ref().is_none_or(|(s, _)| sse < *s) {
            best = Some((sse, HeatFit { t0_c: b, plateau_c: a, tau_s: tau }));
        }
    }
    best.map(|(_, f)| f)
}

/// Minutes from `current_c` until `shutdown_c` on a curve with this plateau and tau.
pub fn minutes_until(plateau_c: f64, tau_s: f64, current_c: f64, shutdown_c: f64) -> Option<f64> {
    if current_c >= shutdown_c {
        return Some(0.0);
    }
    if plateau_c <= shutdown_c {
        return None;
    }
    Some(tau_s * ((plateau_c - current_c) / (plateau_c - shutdown_c)).ln() / 60.0)
}

fn to_forecast(fit: &HeatFit, current_c: f64, shutdown_c: f64) -> ThermalForecast {
    ThermalForecast {
        minutes_to_shutdown: minutes_until(fit.plateau_c, fit.tau_s, current_c, shutdown_c),
        plateau_c: fit.plateau_c,
        tau_min: fit.tau_s / 60.0,
    }
}

/// Fits TMPC samples (evenly spaced over `duration_s`) and predicts minutes until
/// `shutdown_c` (72 °C on a HERO12) starting from `current_temp_c`.
#[uniffi::export]
pub fn forecast_shutdown(samples: Vec<f32>, duration_s: f64, current_temp_c: f32, shutdown_c: f32) -> Option<ThermalForecast> {
    let fit = fit_heating(&samples, duration_s)?;
    Some(to_forecast(&fit, current_temp_c as f64, shutdown_c as f64))
}

/// Minutes until the battery is empty from a linear fit over the last 10 minutes.
/// None with fewer than two points in that window or when the level is not falling.
#[uniffi::export]
pub fn forecast_battery(points: Vec<BatteryPoint>) -> Option<f64> {
    let last = points.iter().map(|p| p.t_s).fold(f64::NEG_INFINITY, f64::max);
    let win: Vec<&BatteryPoint> = points.iter().filter(|p| p.t_s >= last - 600.0).collect();
    if win.len() < 2 {
        return None;
    }
    let n = win.len() as f64;
    let mt = win.iter().map(|p| p.t_s).sum::<f64>() / n;
    let mp = win.iter().map(|p| p.percent).sum::<f64>() / n;
    let sxx: f64 = win.iter().map(|p| (p.t_s - mt).powi(2)).sum();
    if sxx <= 0.0 {
        return None;
    }
    let slope = win.iter().map(|p| (p.t_s - mt) * (p.percent - mp)).sum::<f64>() / sxx; // % per s
    if slope >= 0.0 {
        return None;
    }
    let now_pct = (mp + slope * (last - mt)).max(0.0);
    Some(now_pct / -slope / 60.0)
}

/// TMPC temperature samples from GPMF telemetry bytes (raw GPMF or the telemetry MP4).
#[uniffi::export]
pub fn gpmf_temperatures(gpmf: Vec<u8>) -> Vec<f32> {
    crate::gpmf::temperatures(&gpmf)
}

fn open_db() -> Result<Connection> {
    let dir = data_dir();
    std::fs::create_dir_all(&dir)?;
    let conn = Connection::open(dir.join("forecast.db"))?;
    conn.busy_timeout(std::time::Duration::from_secs(10))?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS clip_heat (
            clip_path TEXT PRIMARY KEY,
            preset_label TEXT NOT NULL,
            duration_s REAL NOT NULL,
            first_c REAL NOT NULL,
            max_c REAL NOT NULL,
            tau_min REAL NOT NULL,
            plateau_c REAL NOT NULL);",
    )?;
    Ok(conn)
}

/// Fits one clip's TMPC samples and stores the fit under its preset. Returns the fit with
/// minutes from the clip's first temperature to 72 °C; None when the samples cannot be fitted.
#[uniffi::export]
pub fn record_clip_heat(clip_path: String, preset_label: String, duration_s: f64, samples: Vec<f32>) -> Result<Option<ThermalForecast>> {
    let Some(fit) = fit_heating(&samples, duration_s) else { return Ok(None) };
    let first = samples[0] as f64;
    let max = samples.iter().copied().fold(f32::MIN, f32::max) as f64;
    open_db()?.execute(
        "INSERT OR REPLACE INTO clip_heat (clip_path, preset_label, duration_s, first_c, max_c, tau_min, plateau_c)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![clip_path, preset_label, duration_s, first, max, fit.tau_s / 60.0, fit.plateau_c],
    )?;
    Ok(Some(to_forecast(&fit, first, DEFAULT_SHUTDOWN_C as f64)))
}

/// Averaged heating profile of a preset, with minutes from its average starting temperature
/// to 72 °C. None when no clip of that preset has been recorded.
#[uniffi::export]
pub fn heat_profile(preset_label: String) -> Result<Option<ThermalForecast>> {
    let row: (i64, Option<f64>, Option<f64>, Option<f64>) = open_db()?.query_row(
        "SELECT COUNT(*), AVG(first_c), AVG(tau_min), AVG(plateau_c) FROM clip_heat WHERE preset_label = ?1",
        params![preset_label],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    let (n, Some(first), Some(tau_min), Some(plateau)) = row else { return Ok(None) };
    if n == 0 {
        return Ok(None);
    }
    let fit = HeatFit { t0_c: first, plateau_c: plateau, tau_s: tau_min * 60.0 };
    Ok(Some(to_forecast(&fit, first, DEFAULT_SHUTDOWN_C as f64)))
}

/// The preset's averaged profile applied to the camera's current temperature (Camera screen).
#[uniffi::export]
pub fn forecast_preset(preset_label: String, current_temp_c: f32, shutdown_c: f32) -> Result<Option<ThermalForecast>> {
    Ok(heat_profile(preset_label)?.map(|p| ThermalForecast {
        minutes_to_shutdown: minutes_until(p.plateau_c, p.tau_min * 60.0, current_temp_c as f64, shutdown_c as f64),
        ..p
    }))
}
