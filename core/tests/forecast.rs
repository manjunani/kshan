//! R-051: heating fit, shutdown and battery forecasts, per-preset history.

use camhub_core::forecast::{
    fit_heating, forecast_battery, forecast_preset, forecast_shutdown, heat_profile, record_clip_heat, BatteryPoint,
};
use camhub_core::gpmf::temperatures;

/// T(t) = 85 - 50 exp(-t / 15 min), one sample every 10 s, small deterministic noise.
fn synthetic(minutes: f64) -> Vec<f32> {
    let n = (minutes * 6.0) as usize + 1;
    (0..n)
        .map(|i| {
            let t_min = i as f64 / 6.0;
            let noise = ((i * 7919) % 13) as f64 / 13.0 * 0.4 - 0.2;
            (85.0 - 50.0 * (-t_min / 15.0).exp() + noise) as f32
        })
        .collect()
}

#[test]
fn fit_on_60_percent_predicts_crossing_within_20_percent() {
    let full = synthetic(30.0);
    let part_len = (full.len() as f64 * 0.6) as usize;
    let part = &full[..part_len];
    let part_dur_s = (part_len - 1) as f64 * 10.0;

    // True crossing of 72 °C on the full (noiseless) curve.
    let truth_min = 15.0 * (50.0f64 / 13.0).ln();
    let crossing_idx = full.iter().position(|&v| v >= 72.0).unwrap();
    assert!(((crossing_idx as f64 / 6.0) - truth_min).abs() < 0.5);

    let current = *part.last().unwrap();
    let f = forecast_shutdown(part.to_vec(), part_dur_s, current, 72.0).unwrap();
    let predicted = part_dur_s / 60.0 + f.minutes_to_shutdown.expect("plateau above 72");
    assert!(
        (predicted - truth_min).abs() <= 0.2 * truth_min,
        "predicted crossing {predicted:.2} min vs true {truth_min:.2} min ({f:?})"
    );
    assert!((f.plateau_c - 85.0).abs() < 5.0, "{f:?}");
    assert!((f.tau_min - 15.0).abs() < 5.0, "{f:?}");
}

#[test]
fn plateau_below_limit_means_no_shutdown() {
    let samples: Vec<f32> = (0..100).map(|i| (60.0 - 20.0 * (-(i as f64) / 20.0).exp()) as f32).collect();
    let f = forecast_shutdown(samples, 990.0, 55.0, 72.0).unwrap();
    assert_eq!(f.minutes_to_shutdown, None);
    assert!((f.plateau_c - 60.0).abs() < 1.0, "{f:?}");
    // Already at the limit -> 0.
    let g = forecast_shutdown(synthetic(10.0), 600.0, 73.0, 72.0).unwrap();
    assert_eq!(g.minutes_to_shutdown, Some(0.0));
}

#[test]
fn real_fixture_gives_sane_plateau() {
    let bytes = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/GX011483.gpmf")).unwrap();
    let temps = temperatures(&bytes);
    assert!(temps.len() >= 3, "fixture has {} TMPC samples", temps.len());
    // TMPC is about one sample per second.
    let fit = fit_heating(&temps, temps.len() as f64).unwrap();
    let max = temps.iter().copied().fold(f32::MIN, f32::max) as f64;
    let min = temps.iter().copied().fold(f32::MAX, f32::min) as f64;
    assert!(fit.plateau_c > 20.0 && fit.plateau_c < 120.0, "plateau {fit:?}");
    assert!(fit.plateau_c >= min - 2.0, "plateau {fit:?} below the data (min {min}, max {max})");
    assert!(fit.tau_s > 0.0);
}

#[test]
fn battery_linear_fit_over_last_10_minutes() {
    // Old points (draining slowly) are ignored; last 10 min drain 1 % per minute from 50 %.
    let mut pts: Vec<BatteryPoint> = (0..10).map(|i| BatteryPoint { t_s: i as f64 * 60.0, percent: 100.0 - i as f64 * 0.1 }).collect();
    for i in 0..=10 {
        pts.push(BatteryPoint { t_s: 1200.0 + i as f64 * 60.0, percent: 50.0 - i as f64 });
    }
    let m = forecast_battery(pts).unwrap();
    assert!((m - 40.0).abs() < 0.5, "minutes to empty {m}");
    assert_eq!(forecast_battery(vec![BatteryPoint { t_s: 0.0, percent: 80.0 }]), None);
    assert_eq!(
        forecast_battery(vec![BatteryPoint { t_s: 0.0, percent: 80.0 }, BatteryPoint { t_s: 60.0, percent: 81.0 }]),
        None,
        "charging"
    );
}

#[test]
fn history_per_preset() {
    let dir = tempfile::tempdir().unwrap();
    std::env::set_var("CAMHUB_DATA_DIR", dir.path());
    assert_eq!(heat_profile("4K60".into()).unwrap(), None);
    let a = record_clip_heat("/clips/a.mp4".into(), "4K60".into(), 1800.0, synthetic(30.0)).unwrap().unwrap();
    record_clip_heat("/clips/b.mp4".into(), "4K60".into(), 1800.0, synthetic(30.0)).unwrap().unwrap();
    record_clip_heat("/clips/c.mp4".into(), "1080p30".into(), 990.0, (0..100).map(|i| 40.0 + (i as f32) * 0.01).collect())
        .unwrap();
    let p = heat_profile("4K60".into()).unwrap().unwrap();
    assert!((p.plateau_c - a.plateau_c).abs() < 1e-6);
    let start_to_72 = p.minutes_to_shutdown.unwrap();
    assert!((start_to_72 - 15.0 * (50.0f64 / 13.0).ln()).abs() < 4.0, "{p:?}");
    let now = forecast_preset("4K60".into(), 70.0, 72.0).unwrap().unwrap();
    assert!(now.minutes_to_shutdown.unwrap() < start_to_72);
    assert_eq!(forecast_preset("none".into(), 50.0, 72.0).unwrap(), None);
}
