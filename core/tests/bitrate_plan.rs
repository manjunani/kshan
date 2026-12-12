//! R-021: the bitrate plan keeps the total under 80% of the measured upload.

use camhub_core::live::planner::{
    next_bitrate, plan, resolution_for_kbps, AUDIO_KBPS, FLOOR_KBPS, PAUSED_TOO_SLOW,
};
use camhub_core::live::{Health, Platform};

const Y: Platform = Platform::Youtube;
const I: Platform = Platform::Instagram;
const X: Platform = Platform::X;

fn total(p: &[camhub_core::live::PlannedOutput]) -> u32 {
    p.iter().map(|o| o.total_kbps()).sum()
}

fn get(p: &[camhub_core::live::PlannedOutput], pl: Platform) -> camhub_core::live::PlannedOutput {
    p.iter().find(|o| o.platform == pl).cloned().unwrap()
}

#[test]
fn total_stays_under_80_percent_for_all_inputs() {
    let sets: [&[Platform]; 7] = [&[Y], &[I], &[X], &[Y, I], &[Y, X], &[I, X], &[Y, I, X]];
    for mbps in [5.0, 10.0, 20.0, 40.0] {
        for set in sets {
            let p = plan(mbps, set);
            assert_eq!(p.len(), set.len());
            let budget = (mbps * 1000.0 * 0.8) as u32;
            assert!(total(&p) <= budget, "{mbps} Mbps {set:?}: {} > {budget}", total(&p));
            for o in &p {
                if !o.is_paused() {
                    assert!(o.video_kbps >= FLOOR_KBPS && o.video_kbps <= 6000);
                    assert_eq!(o.audio_kbps, AUDIO_KBPS);
                    assert_eq!((o.width, o.height), resolution_for_kbps(o.platform, o.video_kbps));
                }
            }
        }
    }
}

#[test]
fn plenty_of_upload_gives_full_1080p() {
    let p = plan(40.0, &[Y, I, X]);
    for o in &p {
        assert_eq!(o.video_kbps, 6000);
        assert!(o.paused_reason.is_none());
    }
    assert_eq!((get(&p, Y).width, get(&p, Y).height), (1920, 1080));
    assert_eq!((get(&p, X).width, get(&p, X).height), (1920, 1080));
    assert_eq!((get(&p, I).width, get(&p, I).height), (1080, 1920), "Instagram is 9:16");
    assert_eq!(get(&p, I).fps, 30);
}

#[test]
fn exact_plans_for_reference_speeds() {
    // 20 Mbps, three outputs: budget 16000 -> 4500 + 4500 + 6000 (YouTube and Instagram lowered first).
    let p = plan(20.0, &[Y, I, X]);
    assert_eq!((get(&p, Y).video_kbps, get(&p, I).video_kbps, get(&p, X).video_kbps), (4500, 4500, 6000));
    // 10 Mbps, three outputs: budget 8000 -> all at 720p 2500.
    let p = plan(10.0, &[Y, I, X]);
    assert_eq!((get(&p, Y).video_kbps, get(&p, I).video_kbps, get(&p, X).video_kbps), (2500, 2500, 2500));
    assert_eq!(get(&p, I).height, 1280);
    // 10 Mbps, one output: full quality.
    assert_eq!(plan(10.0, &[X])[0].video_kbps, 6000);
    // 5 Mbps, one output: budget 4000 -> 3000.
    assert_eq!(plan(5.0, &[Y])[0].video_kbps, 3000);
    // 5 Mbps, two outputs: budget 4000 -> 1500 + 1500.
    let p = plan(5.0, &[Y, X]);
    assert_eq!((get(&p, Y).video_kbps, get(&p, X).video_kbps), (1500, 1500));
}

#[test]
fn youtube_lowered_first_then_instagram_then_x() {
    for mbps in [5.0, 10.0, 12.0, 15.0, 20.0, 25.0, 40.0] {
        let p = plan(mbps, &[X, I, Y]); // input order must not matter
        let (y, i, x) = (get(&p, Y).video_kbps, get(&p, I).video_kbps, get(&p, X).video_kbps);
        assert!(y <= i && i <= x, "{mbps} Mbps: yt {y} ig {i} x {x}");
    }
    // Output order follows the input.
    let p = plan(20.0, &[X, I, Y]);
    assert_eq!(p.iter().map(|o| o.platform).collect::<Vec<_>>(), vec![X, I, Y]);
}

#[test]
fn too_slow_pauses_lowest_priority_instead_of_dropping() {
    // 3 Mbps: budget 2400; floors 3 x 1128 = 3384 do not fit -> YouTube paused.
    let p = plan(3.0, &[Y, I, X]);
    assert_eq!(p.len(), 3, "nothing is dropped silently");
    assert_eq!(get(&p, Y).paused_reason.as_deref(), Some(PAUSED_TOO_SLOW));
    assert!(get(&p, I).paused_reason.is_none());
    assert!(get(&p, X).paused_reason.is_none());
    assert!(total(&p) <= 2400);

    // 2 Mbps: budget 1600 -> only X fits.
    let p = plan(2.0, &[Y, I, X]);
    assert!(get(&p, Y).is_paused() && get(&p, I).is_paused());
    assert_eq!(get(&p, X).video_kbps, 1000);
    assert!(total(&p) <= 1600);

    // 1 Mbps: nothing fits; all paused with the reason.
    let p = plan(1.0, &[Y, I, X]);
    assert!(p.iter().all(|o| o.paused_reason.as_deref() == Some(PAUSED_TOO_SLOW)));
    assert_eq!(total(&p), 0);

    // 0 or nonsense input never panics.
    assert!(plan(0.0, &[Y]).iter().all(|o| o.is_paused()));
    assert!(plan(f64::NAN, &[Y]).iter().all(|o| o.is_paused()));
}

#[test]
fn duplicates_are_planned_once() {
    assert_eq!(plan(40.0, &[Y, Y, X]).len(), 2);
}

#[test]
fn next_bitrate_steps_the_ladder_within_limits() {
    assert_eq!(next_bitrate(6000, Health::Yellow, 6000), 4500);
    assert_eq!(next_bitrate(4500, Health::Red, 6000), 3000);
    assert_eq!(next_bitrate(1500, Health::Red, 6000), 1000);
    assert_eq!(next_bitrate(1000, Health::Red, 6000), 1000, "floor");
    assert_eq!(next_bitrate(1000, Health::Green, 6000), 1500);
    assert_eq!(next_bitrate(3000, Health::Green, 6000), 4500);
    assert_eq!(next_bitrate(4500, Health::Green, 4500), 4500, "never above the plan");
    assert_eq!(next_bitrate(2500, Health::Green, 2500), 2500);
}
