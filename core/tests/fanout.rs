//! R-022, R-023: one failing output does not touch the others and reconnects with backoff;
//! slow health lowers the bitrate within 5 s and steady health raises it again.
//! Uses fake outputs through the StreamOutput trait and a manual clock (no network, no ffmpeg).

use camhub_core::error::{CamError, Result};
use camhub_core::live::ingest::Ingest;
use camhub_core::live::planner::plan;
use camhub_core::live::supervisor::{Clock, ManualClock};
use camhub_core::live::{Health, OutputHealth, Platform, PlannedOutput, StreamOutput, Supervisor};
use std::net::UdpSocket;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Default)]
struct FakeState {
    health: Option<OutputHealth>,
    fail_next_starts: u32,
    starts: Vec<Duration>,
    stops: u32,
    bitrates: Vec<(Duration, u32)>,
}

struct FakeOutput {
    platform: Platform,
    state: Arc<Mutex<FakeState>>,
    clock: Arc<ManualClock>,
}

impl StreamOutput for FakeOutput {
    fn platform(&self) -> Platform {
        self.platform
    }
    fn start(&mut self, _plan: &PlannedOutput) -> Result<()> {
        let mut s = self.state.lock().unwrap();
        s.starts.push(self.clock.now());
        if s.fail_next_starts > 0 {
            s.fail_next_starts -= 1;
            return Err(CamError::Live { msg: "connection refused".into() });
        }
        Ok(())
    }
    fn stop(&mut self) {
        self.state.lock().unwrap().stops += 1;
    }
    fn poll(&mut self) -> OutputHealth {
        self.state.lock().unwrap().health.clone().unwrap_or_else(|| OutputHealth::running(1.0))
    }
    fn set_bitrate(&mut self, kbps: u32) -> Result<()> {
        self.state.lock().unwrap().bitrates.push((self.clock.now(), kbps));
        Ok(())
    }
}

struct Rig {
    sup: Supervisor,
    clock: Arc<ManualClock>,
    states: Vec<(Platform, Arc<Mutex<FakeState>>)>,
}

impl Rig {
    fn new(upload_mbps: f64) -> Self {
        let clock = Arc::new(ManualClock::new());
        let mut sup = Supervisor::new(clock.clone());
        let mut states = Vec::new();
        for p in plan(upload_mbps, &[Platform::Youtube, Platform::Instagram, Platform::X]) {
            let st = Arc::new(Mutex::new(FakeState::default()));
            states.push((p.platform, st.clone()));
            sup.add(Box::new(FakeOutput { platform: p.platform, state: st, clock: clock.clone() }), p);
        }
        sup.start_all();
        Rig { sup, clock, states }
    }
    fn state(&self, p: Platform) -> Arc<Mutex<FakeState>> {
        self.states.iter().find(|(q, _)| *q == p).unwrap().1.clone()
    }
    /// One supervisor second.
    fn step(&mut self) {
        self.clock.advance(Duration::from_secs(1));
        self.sup.tick();
    }
    fn status(&self, p: Platform) -> camhub_core::live::OutputStatus {
        self.sup.snapshot().into_iter().find(|s| s.platform == p).unwrap()
    }
}

#[test]
fn one_failed_output_leaves_the_others_alone_and_reconnects_with_backoff() {
    let mut rig = Rig::new(40.0);
    for _ in 0..3 {
        rig.step();
    }
    for p in Platform::ALL {
        assert_eq!(rig.status(p).state, Health::Green);
    }

    // X's connection dies at t=3 s; its first two reconnect attempts are refused.
    let x = rig.state(Platform::X);
    {
        let mut s = x.lock().unwrap();
        s.health = Some(OutputHealth::failed("connection lost"));
        s.fail_next_starts = 2;
    }
    rig.step(); // t=4: failure seen, retry at 5
    let st = rig.status(Platform::X);
    assert_eq!(st.state, Health::Red);
    assert!(st.message.starts_with("paused: connection lost"), "{}", st.message);
    assert_eq!(st.bitrate_kbps, 0);
    x.lock().unwrap().health = Some(OutputHealth::running(1.0));

    for _ in 0..20 {
        rig.step();
        // The others keep streaming the whole time.
        assert_eq!(rig.status(Platform::Youtube).state, Health::Green);
        assert_eq!(rig.status(Platform::Instagram).state, Health::Green);
    }

    let s = x.lock().unwrap();
    assert_eq!(s.stops, 1);
    // Starts: initial at 0, then retries at 5 (+1 s), 7 (+2 s, refused twice so far), 12 (+5 s) -> succeeds.
    let secs: Vec<u64> = s.starts.iter().map(|d| d.as_secs()).collect();
    assert_eq!(secs, vec![0, 5, 7, 12], "backoff 1, 2, 5 s");
    drop(s);
    assert_eq!(rig.status(Platform::X).state, Health::Green, "X reconnected");
    assert_eq!(rig.status(Platform::X).bitrate_kbps, 6000);

    // Untouched: one start, no stop, no bitrate change.
    for p in [Platform::Youtube, Platform::Instagram] {
        let s = rig.state(p);
        let s = s.lock().unwrap();
        assert_eq!(s.starts.len(), 1, "{p:?} restarted");
        assert_eq!(s.stops, 0, "{p:?} stopped");
        assert!(s.bitrates.is_empty(), "{p:?} bitrate changed");
    }
}

#[test]
fn backoff_caps_at_30_seconds() {
    let mut rig = Rig::new(40.0);
    let y = rig.state(Platform::Youtube);
    {
        let mut s = y.lock().unwrap();
        s.health = Some(OutputHealth::failed("refused"));
        s.fail_next_starts = 100;
    }
    for _ in 0..200 {
        rig.step();
    }
    let s = y.lock().unwrap();
    let gaps: Vec<u64> = s.starts.windows(2).skip(1).map(|w| (w[1] - w[0]).as_secs()).collect();
    assert_eq!(&gaps[..4], &[2, 5, 10, 30]);
    assert!(gaps[4..].iter().all(|g| *g == 30), "{gaps:?}");
}

#[test]
fn slow_upload_lowers_within_5_seconds_and_recovers() {
    let mut rig = Rig::new(40.0);
    rig.step();
    let yt = rig.state(Platform::Youtube);
    let degraded_at = rig.clock.now();
    yt.lock().unwrap().health = Some(OutputHealth::running(0.90)); // Yellow

    for _ in 0..5 {
        rig.step();
    }
    let first = yt.lock().unwrap().bitrates.first().copied().expect("bitrate lowered");
    assert_eq!(first.1, 4500);
    assert!(first.0 - degraded_at <= Duration::from_secs(5), "lowered after {:?}", first.0 - degraded_at);
    assert_eq!(rig.status(Platform::Youtube).state, Health::Yellow);

    // Very slow keeps stepping down to the floor, never below.
    yt.lock().unwrap().health = Some(OutputHealth::running(0.5));
    for _ in 0..30 {
        rig.step();
    }
    assert_eq!(rig.status(Platform::Youtube).bitrate_kbps, 1000);
    assert_eq!(rig.status(Platform::Youtube).state, Health::Red);

    // Recovery: steady Green raises one rung per 30 s, up to the plan and no further.
    yt.lock().unwrap().health = Some(OutputHealth::running(1.0));
    let mark = yt.lock().unwrap().bitrates.len();
    for _ in 0..29 {
        rig.step();
    }
    assert_eq!(yt.lock().unwrap().bitrates.len(), mark, "no raise before 30 s of Green");
    for _ in 0..400 {
        rig.step();
    }
    let raises: Vec<u32> = yt.lock().unwrap().bitrates[mark..].iter().map(|b| b.1).collect();
    assert_eq!(raises, vec![1500, 2500, 3000, 4500, 6000]);
    assert_eq!(rig.status(Platform::Youtube).bitrate_kbps, 6000);
    assert_eq!(rig.status(Platform::Youtube).state, Health::Green);

    // The other outputs never changed.
    for p in [Platform::Instagram, Platform::X] {
        assert!(rig.state(p).lock().unwrap().bitrates.is_empty());
    }
}

#[test]
fn reconnecting_is_yellow_but_does_not_lower_bitrate() {
    let mut rig = Rig::new(40.0);
    let ig = rig.state(Platform::Instagram);
    ig.lock().unwrap().health = Some(OutputHealth::reconnecting());
    for _ in 0..10 {
        rig.step();
    }
    assert_eq!(rig.status(Platform::Instagram).state, Health::Yellow);
    assert!(ig.lock().unwrap().bitrates.is_empty());
}

#[test]
fn paused_by_plan_is_red_and_never_started() {
    let mut rig = Rig::new(3.0); // YouTube paused: upload too slow
    rig.step();
    let st = rig.status(Platform::Youtube);
    assert_eq!(st.state, Health::Red);
    assert_eq!(st.message, "paused: upload too slow");
    assert!(rig.state(Platform::Youtube).lock().unwrap().starts.is_empty());
    rig.sup.stop_all();
    assert_eq!(rig.state(Platform::Youtube).lock().unwrap().stops, 0);
    assert_eq!(rig.state(Platform::X).lock().unwrap().stops, 1);
}

#[test]
fn ingest_fans_every_packet_out_to_each_output_port() {
    let outs: Vec<UdpSocket> = (0..3).map(|_| UdpSocket::bind("127.0.0.1:0").unwrap()).collect();
    for o in &outs {
        o.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    }
    let ports: Vec<u16> = outs.iter().map(|o| o.local_addr().unwrap().port()).collect();
    let mut ingest = Ingest::start(0, &ports).unwrap();
    let cam = UdpSocket::bind("127.0.0.1:0").unwrap();
    let packets: Vec<Vec<u8>> = (0..20u8).map(|i| vec![0x47, i, 0xAB, i]).collect();
    for p in &packets {
        cam.send_to(p, ("127.0.0.1", ingest.port())).unwrap();
        std::thread::sleep(Duration::from_millis(2));
    }
    for o in &outs {
        let mut buf = [0u8; 64];
        for p in &packets {
            let (n, _) = o.recv_from(&mut buf).expect("packet forwarded");
            assert_eq!(&buf[..n], &p[..]);
        }
    }
    assert_eq!(ingest.packets(), 20);
    ingest.stop();
}
