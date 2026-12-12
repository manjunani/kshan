//! R-055: confidence ladder unlock decisions.

use camhub_core::coach::SpeechStats;
use camhub_core::ladder::{ladder_record_take, ladder_reset, ladder_status, take_passes};

fn stats(fpm: f64, eye: Option<f64>) -> SpeechStats {
    SpeechStats {
        words: 100,
        words_per_minute: 140.0,
        fillers: 0,
        fillers_per_minute: fpm,
        filler_breakdown: vec![],
        pauses_over_2s: 0,
        longest_pause_s: 0.0,
        eye_contact_ratio: eye,
    }
}

#[test]
fn pass_rule() {
    assert!(take_passes(&stats(4.0, Some(0.5))));
    assert!(take_passes(&stats(0.0, Some(0.9))));
    assert!(!take_passes(&stats(4.1, Some(0.9))));
    assert!(!take_passes(&stats(1.0, Some(0.49))));
    assert!(!take_passes(&stats(1.0, None)), "missing eye contact does not pass");
}

/// One test so the shared data dir is not raced.
#[test]
fn unlocks_after_three_passing_takes() {
    let dir = tempfile::tempdir().unwrap();
    std::env::set_var("CAMHUB_DATA_DIR", dir.path());

    let s = ladder_status().unwrap();
    assert_eq!((s.level, s.title.as_str(), s.target_s), (1, "10 s at your desk", 10.0));
    assert_eq!((s.takes_at_level, s.passed_at_level), (0, 0));
    assert!(s.next_unlock_hint.contains("level 2"), "{}", s.next_unlock_hint);

    let good = stats(2.0, Some(0.8));
    let bad = stats(6.0, Some(0.8));
    assert_eq!(ladder_record_take(1, good.clone()).unwrap().passed_at_level, 1);
    let s = ladder_record_take(2, bad.clone()).unwrap();
    assert_eq!((s.level, s.takes_at_level, s.passed_at_level), (1, 2, 1));
    assert_eq!(ladder_record_take(3, stats(1.0, None)).unwrap().passed_at_level, 1);
    // Same take again changes nothing.
    assert_eq!(ladder_record_take(1, good.clone()).unwrap().passed_at_level, 1);
    let s = ladder_record_take(4, good.clone()).unwrap();
    assert_eq!((s.level, s.passed_at_level), (1, 2));
    assert!(s.next_unlock_hint.starts_with("1 more passing take "), "{}", s.next_unlock_hint);
    let s = ladder_record_take(5, good.clone()).unwrap();
    assert_eq!((s.level, s.title.as_str(), s.target_s), (2, "30 s about your day", 30.0));
    assert_eq!((s.takes_at_level, s.passed_at_level), (0, 0));
    assert_eq!(ladder_status().unwrap(), s, "persisted");

    // Climb to the top; level 6 stays 6.
    let mut id = 100;
    for level in 2..=6u32 {
        for _ in 0..3 {
            assert_eq!(ladder_status().unwrap().level, level);
            id += 1;
            ladder_record_take(id, good.clone()).unwrap();
        }
    }
    let s = ladder_status().unwrap();
    assert_eq!((s.level, s.title.as_str(), s.target_s, s.passed_at_level), (6, "2 min story, one take", 120.0, 3));
    assert!(s.next_unlock_hint.contains("whole ladder"), "{}", s.next_unlock_hint);

    assert_eq!(ladder_reset().unwrap().level, 1);
    assert_eq!(ladder_status().unwrap().level, 1);
}
