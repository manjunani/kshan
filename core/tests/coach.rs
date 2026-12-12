//! Practice coach numbers and history (R-046, R-048).

use camhub_core::coach::{analyze_speech, compare_takes, delete_take, list_takes, save_take, FillerCount, SpeechStats, TimedWord};

fn w(text: &str, start_s: f64, duration_s: f64) -> TimedWord {
    TimedWord { text: text.into(), start_s, duration_s }
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

#[test]
fn r046_numbers_from_timed_words() {
    let words = vec![
        w("So", 0.0, 0.3), // filler: first word
        w("um,", 0.4, 0.2),
        w("I", 0.7, 0.1),
        w("mean", 0.8, 0.2), // "i mean"
        w("this", 1.1, 0.2),
        w("is", 1.3, 0.1),
        w("LIKE", 1.5, 0.2),
        w("great.", 1.8, 0.3), // ends 2.1
        w("So", 4.6, 0.2),     // 2.5 s pause before: filler
        w("you", 4.9, 0.1),
        w("know,", 5.0, 0.2), // "you know"
        w("it", 5.3, 0.1),    // ends 5.4
        w("works", 8.4, 0.4), // 3.0 s pause
        w("so", 8.9, 0.2),    // 0.1 s after "works": not a filler
        w("Basically", 9.1, 0.4),
        w("—", 9.6, 0.0), // punctuation only: not a word
    ];
    let s = analyze_speech(words, 30.0, Some(0.8));
    assert_eq!(s.words, 15);
    assert!(close(s.words_per_minute, 30.0), "{}", s.words_per_minute);
    assert_eq!(s.fillers, 7);
    assert!(close(s.fillers_per_minute, 14.0), "{}", s.fillers_per_minute);
    let fc = |w: &str, c: u32| FillerCount { word: w.into(), count: c };
    assert_eq!(
        s.filler_breakdown,
        vec![fc("so", 2), fc("basically", 1), fc("i mean", 1), fc("like", 1), fc("um", 1), fc("you know", 1)]
    );
    assert_eq!(s.pauses_over_2s, 2);
    assert!(close(s.longest_pause_s, 3.0), "{}", s.longest_pause_s);
    assert_eq!(s.eye_contact_ratio, Some(0.8));

    let empty = analyze_speech(vec![], 0.0, None);
    assert_eq!((empty.words, empty.fillers, empty.pauses_over_2s), (0, 0, 0));
    assert_eq!((empty.words_per_minute, empty.longest_pause_s), (0.0, 0.0));
}

fn stats(wpm: f64, fpm: f64, pauses: u32, eye: Option<f64>) -> SpeechStats {
    SpeechStats {
        words: (wpm * 2.0) as u32,
        words_per_minute: wpm,
        fillers: (fpm * 2.0) as u32,
        fillers_per_minute: fpm,
        filler_breakdown: vec![FillerCount { word: "um".into(), count: (fpm * 2.0) as u32 }],
        pauses_over_2s: pauses,
        longest_pause_s: 2.5,
        eye_contact_ratio: eye,
    }
}

#[test]
fn r048_history_and_comparison() {
    let dir = tempfile::tempdir().unwrap();
    std::env::set_var("CAMHUB_DATA_DIR", dir.path());

    assert!(list_takes().unwrap().is_empty());
    assert_eq!(compare_takes().unwrap(), None);

    let a = save_take("/takes/1.mov".into(), 120.0, "first take".into(), stats(120.0, 6.0, 3, Some(0.40))).unwrap();
    assert_eq!(compare_takes().unwrap(), None, "one take has nothing to compare");
    let b = save_take("/takes/2.mov".into(), 118.0, "second".into(), stats(130.0, 4.0, 2, None)).unwrap();
    let c = save_take("/takes/3.mov".into(), 121.5, "third".into(), stats(150.0, 2.0, 1, Some(0.75))).unwrap();

    let takes = list_takes().unwrap();
    assert_eq!(takes.iter().map(|t| t.id).collect::<Vec<_>>(), vec![a, b, c]);
    assert_eq!(takes[2].source_path, "/takes/3.mov");
    assert_eq!(takes[2].transcript, "third");
    assert!(close(takes[2].duration_s, 121.5));
    assert_eq!(takes[2].stats, stats(150.0, 2.0, 1, Some(0.75)));
    assert!(takes[0].created_at > 1_700_000_000);
    assert!(dir.path().join("coach.db").is_file());

    let cmp = compare_takes().unwrap().unwrap();
    assert_eq!((cmp.first_id, cmp.latest_id), (a, c));
    assert!(close(cmp.wpm_change, 30.0));
    assert!(close(cmp.fillers_per_minute_change, -4.0));
    assert_eq!(cmp.pauses_change, -2);
    assert!(close(cmp.eye_contact_change.unwrap(), 0.35));

    // Without the latest take, eye contact is unknown on the latest (take 2).
    delete_take(c).unwrap();
    let cmp = compare_takes().unwrap().unwrap();
    assert_eq!((cmp.first_id, cmp.latest_id), (a, b));
    assert_eq!(cmp.eye_contact_change, None);
    assert_eq!(list_takes().unwrap().len(), 2);
}
