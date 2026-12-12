//! GPMF (GoPro Metadata Format) KLV parser, enough to read camera temperature (TMPC).
//!
//! Each KLV entry: 4-byte key, 1-byte type, 1-byte struct size, 2-byte big-endian repeat count,
//! then `struct_size * repeat` payload bytes padded to a multiple of 4. Type 0 means the payload
//! is itself a list of KLV entries (DEVC, STRM, ...).
//!
//! The camera's /gopro/media/telemetry endpoint returns an MP4 holding only the metadata track,
//! so input that starts with an MP4 `ftyp` box is unwrapped to its `mdat` payloads first.
//! Raw GPMF streams are parsed as they are.

use crate::error::{CamError, Result};

/// Temperature at or above this (°C) is flagged hot (R-009).
pub const HOT_THRESHOLD_C: f32 = 60.0;

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TempSummary {
    pub samples: u32,
    pub first_c: f32,
    pub max_c: f32,
    pub last_c: f32,
    pub hot: bool,
}

/// One KLV entry, borrowed from the input.
#[derive(Debug, Clone, Copy)]
pub struct Klv<'a> {
    pub key: [u8; 4],
    pub typ: u8,
    pub struct_size: u8,
    pub repeat: u16,
    /// Unpadded payload (`struct_size * repeat` bytes).
    pub data: &'a [u8],
}

fn valid_key(k: &[u8]) -> bool {
    k.iter().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c.is_ascii_lowercase())
}

/// Parses one KLV at `pos`; returns the entry and the offset of the next one.
fn klv_at(bytes: &[u8], pos: usize) -> Option<(Klv<'_>, usize)> {
    let hdr = bytes.get(pos..pos + 8)?;
    let key: [u8; 4] = hdr[0..4].try_into().ok()?;
    if !valid_key(&key) {
        return None;
    }
    let typ = hdr[4];
    let struct_size = hdr[5];
    let repeat = u16::from_be_bytes([hdr[6], hdr[7]]);
    let len = struct_size as usize * repeat as usize;
    let start = pos + 8;
    let data = bytes.get(start..start + len)?;
    let next = start + len.div_ceil(4) * 4;
    Some((Klv { key, typ, struct_size, repeat, data }, next.min(bytes.len())))
}

/// Walks a KLV list, calling `f` for every leaf entry (nested lists are descended).
/// Stops a list at the first malformed entry; at the top level it resyncs on the next "DEVC".
fn walk<'a>(bytes: &'a [u8], top: bool, f: &mut dyn FnMut(&Klv<'a>)) {
    walk_depth(bytes, top, f, 0);
}

/// Real GPMF nests a few levels (DEVC > STRM > ...); the cap stops crafted files from overflowing the stack.
const MAX_GPMF_DEPTH: usize = 16;

fn walk_depth<'a>(bytes: &'a [u8], top: bool, f: &mut dyn FnMut(&Klv<'a>), depth: usize) {
    if depth > MAX_GPMF_DEPTH {
        return;
    }
    let mut pos = 0;
    while pos + 8 <= bytes.len() {
        // GPMF pads with zero words between samples; skip them.
        if bytes[pos..pos + 4] == [0, 0, 0, 0] {
            pos += 4;
            continue;
        }
        match klv_at(bytes, pos) {
            Some((k, next)) => {
                if k.typ == 0 {
                    walk_depth(k.data, false, f, depth + 1);
                } else {
                    f(&k);
                }
                if next <= pos {
                    break;
                }
                pos = next;
            }
            None if top => match find(&bytes[pos + 1..], b"DEVC") {
                Some(off) => pos = pos + 1 + off,
                None => break,
            },
            None => break,
        }
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Returns the GPMF payload regions: the `mdat` boxes of an MP4, or the whole input.
fn gpmf_regions(bytes: &[u8]) -> Vec<&[u8]> {
    if bytes.len() < 8 || &bytes[4..8] != b"ftyp" {
        return vec![bytes];
    }
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 8 <= bytes.len() {
        let size32 = u32::from_be_bytes(bytes[pos..pos + 4].try_into().unwrap()) as u64;
        let typ = &bytes[pos + 4..pos + 8];
        let (hdr, size) = match size32 {
            0 => (8u64, (bytes.len() - pos) as u64),
            1 => {
                let Some(b) = bytes.get(pos + 8..pos + 16) else { break };
                (16, u64::from_be_bytes(b.try_into().unwrap()))
            }
            s => (8, s),
        };
        if size < hdr {
            break;
        }
        let end = (pos as u64).saturating_add(size).min(bytes.len() as u64) as usize;
        if typ == b"mdat" {
            out.push(&bytes[pos + hdr as usize..end]);
        }
        pos = end;
    }
    if out.is_empty() {
        out.push(bytes);
    }
    out
}

/// Calls `f` for every leaf KLV entry in a GPMF stream or telemetry MP4.
pub fn for_each_klv<'a>(bytes: &'a [u8], f: &mut dyn FnMut(&Klv<'a>)) {
    for region in gpmf_regions(bytes) {
        walk(region, true, f);
    }
}

/// All TMPC (camera temperature, °C) samples in stream order.
pub fn temperatures(bytes: &[u8]) -> Vec<f32> {
    let mut out = Vec::new();
    for_each_klv(bytes, &mut |k| {
        if &k.key == b"TMPC" && k.typ == b'f' {
            for c in k.data.chunks_exact(4) {
                let v = f32::from_be_bytes([c[0], c[1], c[2], c[3]]);
                if v.is_finite() {
                    out.push(v);
                }
            }
        }
    });
    out
}

/// Summarises the TMPC samples; pure Rust, also used by `Camera::temperature`.
pub fn summarize(temps: &[f32]) -> Result<TempSummary> {
    let (Some(&first), Some(&last)) = (temps.first(), temps.last()) else {
        return Err(CamError::Parse { msg: "no TMPC temperature samples in telemetry".into() });
    };
    let max = temps.iter().copied().fold(f32::MIN, f32::max);
    Ok(TempSummary {
        samples: temps.len() as u32,
        first_c: first,
        max_c: max,
        last_c: last,
        hot: max >= HOT_THRESHOLD_C,
    })
}

/// Temperature summary of GPMF telemetry bytes (raw GPMF or the telemetry MP4).
#[uniffi::export]
pub fn temperature_summary(gpmf: Vec<u8>) -> Result<TempSummary> {
    summarize(&temperatures(&gpmf))
}
