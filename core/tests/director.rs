//! R-049: live director cue rules and timings.

use camhub_core::director::{Cue, CueKind, DirectorEngine};

/// Runs `f` every 0.5 s from `from` to `to` (inclusive) and collects the cues.
fn run(from: f64, to: f64, mut f: impl FnMut(f64) -> Vec<Cue>) -> Vec<Cue> {
    let mut out = Vec::new();
    let mut t = from;
    while t <= to + 1e-9 {
        out.extend(f(t));
        t += 0.5;
    }
    out
}

fn of(cues: &[Cue], kind: CueKind) -> Vec<f64> {
    cues.iter().filter(|c| c.kind == kind).map(|c| c.t_s).collect()
}

#[test]
fn out_of_frame_within_3s_with_cooldown() {
    let d = DirectorEngine::new();
    let mut cues = run(0.0, 9.5, |t| d.face(t, true, true));
    assert!(cues.is_empty(), "{cues:?}");
    cues = run(10.0, 25.0, |t| d.face(t, false, false));
    let times = of(&cues, CueKind::OutOfFrame);
    assert_eq!(times, vec![12.0, 22.0], "fires at 2 s absent, repeats after the 10 s cooldown");
    assert!(times[0] - 10.0 <= 3.0);
    assert_eq!(cues[0].text, "You're out of frame");
    // Coming back clears it.
    cues = run(25.5, 30.0, |t| d.face(t, true, true));
    assert!(of(&cues, CueKind::OutOfFrame).is_empty());
}

#[test]
fn brief_absence_does_not_fire() {
    let d = DirectorEngine::new();
    let mut cues = run(0.0, 5.0, |t| d.face(t, true, true));
    cues.extend(run(5.5, 6.5, |t| d.face(t, false, false)));
    cues.extend(run(7.0, 20.0, |t| d.face(t, true, true)));
    assert!(cues.is_empty(), "{cues:?}");
}

#[test]
fn look_at_lens_after_more_than_4s() {
    let d = DirectorEngine::new();
    run(0.0, 4.5, |t| d.face(t, true, true));
    let cues = run(5.0, 12.0, |t| d.face(t, true, false));
    assert_eq!(of(&cues, CueKind::LookAtLens), vec![9.5], "{cues:?}");
    assert_eq!(cues[0].text, "Look at the lens");
}

#[test]
fn slow_down_when_pace_over_180_for_15s() {
    let d = DirectorEngine::new();
    // 200 wpm from t = 0: 10 words every 3 s.
    let mut cues = Vec::new();
    let mut t = 0.0;
    while t <= 30.0 + 1e-9 {
        cues.extend(d.words(t, (t / 3.0 * 10.0).round() as u32));
        t += 1.0;
    }
    let times = of(&cues, CueKind::SlowDown);
    assert_eq!(times.first().copied(), Some(15.0), "first slow-down once 15 s of fast speech exist: {cues:?}");
    assert_eq!(times, vec![15.0, 25.0], "10 s cooldown");
}

#[test]
fn steady_pace_does_not_fire_slow_down() {
    let d = DirectorEngine::new();
    let mut cues = Vec::new();
    let mut t = 0.0;
    while t <= 60.0 + 1e-9 {
        cues.extend(d.words(t, (t * 150.0 / 60.0) as u32)); // 150 wpm
        t += 1.0;
    }
    assert!(of(&cues, CueKind::SlowDown).is_empty(), "{cues:?}");
}

#[test]
fn wrap_up_once_20s_before_target() {
    let d = DirectorEngine::new();
    let cues = run(0.0, 60.0, |t| d.tick(t, Some(60.0)));
    assert_eq!(of(&cues, CueKind::WrapUp), vec![40.0]);
    assert_eq!(cues[0].text, "Twenty seconds left, start wrapping up");
    let none = run(0.0, 60.0, |t| DirectorEngine::new().tick(t, None));
    assert!(none.is_empty());
}

#[test]
fn good_job_after_30s_looking_with_good_pace_at_most_once_per_minute() {
    let d = DirectorEngine::new();
    let mut cues = Vec::new();
    let mut t = 0.0;
    while t <= 120.0 + 1e-9 {
        cues.extend(d.face(t, true, true));
        cues.extend(d.words(t, (t * 150.0 / 60.0) as u32)); // 150 wpm
        t += 0.5;
    }
    assert_eq!(of(&cues, CueKind::GoodJob), vec![30.0, 90.0], "{cues:?}");
    assert!(cues.iter().all(|c| c.kind == CueKind::GoodJob));
    assert_eq!(cues[0].text, "Nice, keep going");
}

#[test]
fn reset_clears_state() {
    let d = DirectorEngine::new();
    run(0.0, 1.5, |t| d.face(t, false, false));
    d.reset();
    let cues = run(0.0, 1.5, |t| d.face(t, false, false));
    assert!(cues.is_empty(), "absence timer restarted at 0: {cues:?}");
    assert_eq!(of(&run(2.0, 2.0, |t| d.face(t, false, false)), CueKind::OutOfFrame), vec![2.0]);
}
