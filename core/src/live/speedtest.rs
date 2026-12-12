//! Upload speed test before going live (R-021).

use crate::error::{CamError, Result};
use std::time::{Duration, Instant};

pub const DEFAULT_URL: &str = "https://speed.cloudflare.com/__up";
pub const UPLOAD_BYTES: usize = 8 * 1024 * 1024;

/// POSTs `bytes` to `url`, times it and returns megabits per second.
pub fn measure_upload_mbps_at(url: &str, bytes: usize) -> Result<f64> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(90))
        .build()
        .map_err(|e| CamError::Network { msg: e.to_string() })?;
    let body: Vec<u8> = (0..bytes).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect();
    let t0 = Instant::now();
    let resp = client
        .post(url)
        .header("Content-Type", "application/octet-stream")
        .body(body)
        .send()
        .map_err(|e| CamError::Network { msg: format!("speed test: {e}") })?;
    let secs = t0.elapsed().as_secs_f64().max(1e-3);
    if !resp.status().is_success() {
        return Err(CamError::Network { msg: format!("speed test: HTTP {}", resp.status()) });
    }
    Ok(bytes as f64 * 8.0 / secs / 1_000_000.0)
}
