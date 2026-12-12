//! DJI .SRT flight logs (R-064). DJI drones write a subtitle file next to each clip with one
//! block per frame: newer models use `[latitude: ..] [longitude: ..] [rel_alt: .. abs_alt: ..]`,
//! older ones `GPS(lon,lat,alt)`, `HOME(..)` and `D 12.3m, H 30.2m, H.S 5.2m/s, V.S 0.1m/s`.
//! Both are reduced to one sample per second.

use crate::error::Result;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FlightSample {
    /// Seconds from the start of the clip.
    pub t_s: f64,
    pub lat: f64,
    pub lon: f64,
    pub alt_m: f64,
    /// Horizontal speed: H.S when the log has it, else computed from successive positions.
    pub speed_mps: Option<f64>,
}

/// One frame block before per-second reduction.
#[derive(Debug, Clone)]
struct Frame {
    t_s: f64,
    lat: f64,
    lon: f64,
    alt_m: f64,
    hs: Option<f64>,
}

/// "00:01:02,345" -> 62.345
fn parse_ts(s: &str) -> Option<f64> {
    let s = s.trim().replace(',', ".");
    let mut parts = s.split(':');
    let h: f64 = parts.next()?.trim().parse().ok()?;
    let m: f64 = parts.next()?.trim().parse().ok()?;
    let sec: f64 = parts.next()?.trim().parse().ok()?;
    Some(h * 3600.0 + m * 60.0 + sec)
}

/// Leading number of `s` ("-12.5m/s" -> -12.5).
fn lead_num(s: &str) -> Option<f64> {
    let end = s
        .char_indices()
        .find(|&(i, c)| !(c.is_ascii_digit() || c == '.' || ((c == '-' || c == '+') && i == 0)))
        .map(|(i, _)| i)
        .unwrap_or(s.len());
    s[..end].parse().ok()
}

/// Number after `key` (skipping spaces, ':' and '='), where `key` starts at a word boundary.
fn num_after(text: &str, key: &str) -> Option<f64> {
    let mut from = 0;
    while let Some(off) = text[from..].find(key) {
        let at = from + off;
        let boundary = text[..at]
            .chars()
            .next_back()
            .is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_' || c == '.'));
        if boundary {
            let rest = text[at + key.len()..].trim_start_matches([' ', ':', '=']);
            if let Some(v) = lead_num(rest) {
                return Some(v);
            }
        }
        from = at + key.len();
    }
    None
}

/// Values inside `NAME(a,b,c)`.
fn tuple_after(text: &str, key: &str) -> Option<Vec<f64>> {
    let at = text.find(&format!("{key}("))?;
    let rest = &text[at + key.len() + 1..];
    let inner = &rest[..rest.find(')')?];
    let vals: Vec<f64> = inner.split(',').filter_map(|v| lead_num(v.trim())).collect();
    Some(vals)
}

fn parse_frame(t_s: f64, text: &str) -> Option<Frame> {
    let (lat, lon, mut alt) = if let (Some(lat), Some(lon)) = (
        num_after(text, "latitude"),
        num_after(text, "longitude").or_else(|| num_after(text, "longtitude")),
    ) {
        let alt = num_after(text, "rel_alt")
            .or_else(|| num_after(text, "altitude"))
            .or_else(|| num_after(text, "abs_alt"));
        (lat, lon, alt)
    } else {
        let g = tuple_after(text, "GPS")?;
        if g.len() < 2 {
            return None;
        }
        (g[1], g[0], g.get(2).copied())
    };
    if let Some(h) = num_after(text, "H") {
        alt = Some(h); // old style height above take-off
    }
    if !lat.is_finite() || !lon.is_finite() || (lat == 0.0 && lon == 0.0) {
        return None; // no GPS fix yet
    }
    Some(Frame { t_s, lat, lon, alt_m: alt.unwrap_or(0.0), hs: num_after(text, "H.S") })
}

fn frames(text: &str) -> Vec<Frame> {
    let mut out = Vec::new();
    let mut cur: Option<(f64, String)> = None;
    let flush = |cur: &mut Option<(f64, String)>, out: &mut Vec<Frame>| {
        if let Some((t, body)) = cur.take() {
            if let Some(f) = parse_frame(t, &body) {
                out.push(f);
            }
        }
    };
    for line in text.trim_start_matches('\u{feff}').lines() {
        if let Some((start, _)) = line.split_once("-->") {
            flush(&mut cur, &mut out);
            if let Some(t) = parse_ts(start) {
                cur = Some((t, String::new()));
            }
        } else if let Some((_, body)) = cur.as_mut() {
            body.push(' ');
            body.push_str(line);
        }
    }
    flush(&mut cur, &mut out);
    out
}

/// Great-circle distance in metres.
pub fn haversine_m(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let r = 6_371_000.0;
    let (p1, p2) = (lat1.to_radians(), lat2.to_radians());
    let dp = p2 - p1;
    let dl = (lon2 - lon1).to_radians();
    let a = (dp / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2);
    2.0 * r * a.sqrt().asin()
}

/// Parses .SRT text into one sample per second (the first frame of each second).
pub fn parse_srt(text: &str) -> Vec<FlightSample> {
    let mut out: Vec<FlightSample> = Vec::new();
    let mut last_sec: Option<i64> = None;
    let mut hs_sum = 0.0;
    let mut hs_n = 0u32;
    for f in frames(text) {
        let sec = f.t_s.floor() as i64;
        if last_sec == Some(sec) {
            if let Some(h) = f.hs {
                hs_sum += h;
                hs_n += 1;
            }
            continue;
        }
        if let (Some(prev), true) = (out.last_mut(), hs_n > 0) {
            prev.speed_mps = Some(hs_sum / hs_n as f64);
        }
        hs_sum = f.hs.unwrap_or(0.0);
        hs_n = f.hs.is_some() as u32;
        last_sec = Some(sec);
        out.push(FlightSample { t_s: f.t_s, lat: f.lat, lon: f.lon, alt_m: f.alt_m, speed_mps: None });
    }
    if let (Some(prev), true) = (out.last_mut(), hs_n > 0) {
        prev.speed_mps = Some(hs_sum / hs_n as f64);
    }
    // No H.S in the log: speed from successive positions.
    if out.iter().all(|s| s.speed_mps.is_none()) {
        for i in 1..out.len() {
            let (a, b) = (&out[i - 1], &out[i]);
            let dt = b.t_s - a.t_s;
            if dt > 0.0 {
                let v = haversine_m(a.lat, a.lon, b.lat, b.lon) / dt;
                out[i].speed_mps = Some(v);
            }
        }
        if out.len() > 1 {
            out[0].speed_mps = out[1].speed_mps;
        }
    }
    out
}

/// Reads a DJI .SRT flight log into per-second samples (R-064).
#[uniffi::export]
pub fn read_flight_log(path: String) -> Result<Vec<FlightSample>> {
    let bytes = std::fs::read(Path::new(&path))?;
    Ok(parse_srt(&String::from_utf8_lossy(&bytes)))
}
