//! R-009: TMPC temperature from GPMF telemetry, red flag at >= 60 °C.

use camhub_core::gpmf::{temperature_summary, temperatures, HOT_THRESHOLD_C};

const FIXTURE: &[u8] = include_bytes!("fixtures/GX011483.gpmf");

fn klv(key: &[u8; 4], typ: u8, size: u8, repeat: u16, data: &[u8]) -> Vec<u8> {
    let mut v = key.to_vec();
    v.push(typ);
    v.push(size);
    v.extend_from_slice(&repeat.to_be_bytes());
    v.extend_from_slice(data);
    while v.len() % 4 != 0 {
        v.push(0);
    }
    v
}

fn nest(key: &[u8; 4], children: &[Vec<u8>]) -> Vec<u8> {
    let body: Vec<u8> = children.concat();
    klv(key, 0, 1, body.len() as u16, &body)
}

/// One DEVC sample with a device name (odd-length string, so padding is exercised) and a TMPC stream.
fn sample(temps: &[f32]) -> Vec<u8> {
    let data: Vec<u8> = temps.iter().flat_map(|t| t.to_be_bytes()).collect();
    let strm = nest(b"STRM", &[klv(b"STNM", b'c', 1, 5, b"Temp."), klv(b"TMPC", b'f', 4, temps.len() as u16, &data)]);
    nest(b"DEVC", &[klv(b"DVNM", b'c', 1, 11, b"HERO12 Blac"), strm])
}

#[test]
fn reads_tmpc_from_real_telemetry() {
    let t = temperatures(FIXTURE);
    assert!(t.len() >= 50, "expected many TMPC samples, got {}", t.len());
    assert!(t.iter().all(|v| (0.0..100.0).contains(v)), "implausible value in {t:?}");
    let s = temperature_summary(FIXTURE.to_vec()).unwrap();
    assert_eq!(s.samples as usize, t.len());
    assert_eq!(s.first_c, t[0]);
    assert_eq!(s.last_c, *t.last().unwrap());
    // Values cross-checked with an independent byte scan of the fixture's mdat:
    // 226 TMPC samples, 59.32 °C at start, peaking at 68.19 °C, so this clip is flagged hot.
    assert_eq!(s.samples, 226);
    assert!((s.first_c - 59.324).abs() < 0.01, "first {}", s.first_c);
    assert!((s.max_c - 68.191).abs() < 0.01, "max {}", s.max_c);
    assert!((s.last_c - 68.191).abs() < 0.01, "last {}", s.last_c);
    assert!(s.hot);
    assert_eq!(s.hot, s.max_c >= HOT_THRESHOLD_C);
}

#[test]
fn synthetic_stream_values_and_hot_flag() {
    let stream = [sample(&[55.0]), sample(&[61.5, 59.0]), sample(&[58.25])].concat();
    assert_eq!(temperatures(&stream), vec![55.0, 61.5, 59.0, 58.25]);
    let s = temperature_summary(stream).unwrap();
    assert_eq!(s.samples, 4);
    assert_eq!((s.first_c, s.max_c, s.last_c), (55.0, 61.5, 58.25));
    assert!(s.hot);
}

#[test]
fn exactly_sixty_is_hot_and_below_is_not() {
    assert!(temperature_summary(sample(&[40.0, 60.0])).unwrap().hot);
    let cool = temperature_summary(sample(&[40.0, 59.9])).unwrap();
    assert!(!cool.hot);
    assert_eq!(cool.max_c, 59.9);
}

#[test]
fn no_tmpc_is_an_error() {
    assert!(temperature_summary(Vec::new()).is_err());
    assert!(temperature_summary(nest(b"DEVC", &[klv(b"DVNM", b'c', 1, 4, b"HERO")])).is_err());
}
