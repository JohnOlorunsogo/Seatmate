//! Device faults, run against the real engine and real files with a simulated clock.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use common::{Decoded, Folder, RATE, decode, events, logged_gaps, offset_ms, worst_offset};
use seatmate_capture::fake::{FakeDevice, signal};
use seatmate_capture::{BoxedSource, CaptureError};
use seatmate_recorder::engine::{Engine, Opener};
use seatmate_recorder::output::Output;
use seatmate_session::{Event, Info, Recording, TrackId, repair};

const SECOND: u64 = 1_000_000_000;
const ORIGIN: u64 = 1000 * SECOND;

/// Opens the fake device after a delay, or never while `blocked`.
struct SlowOpener {
    device: FakeDevice,
    clock: Arc<AtomicU64>,
    blocked: Arc<AtomicBool>,
    delay: u64,
    ready_at: Option<u64>,
}

impl Opener for SlowOpener {
    fn begin(&mut self) {
        self.ready_at = Some(self.clock.load(Ordering::Relaxed) + self.delay);
    }

    fn poll(&mut self) -> Option<Result<BoxedSource, CaptureError>> {
        let ready = self.ready_at? <= self.clock.load(Ordering::Relaxed);
        if !ready || self.blocked.load(Ordering::Relaxed) {
            return None;
        }
        self.ready_at = None;
        Some(self.device.open().map(|source| Box::new(source) as BoxedSource))
    }
}

struct Rig {
    folder: Folder,
    recording: Recording,
    device: FakeDevice,
    clock: Arc<AtomicU64>,
    blocked: Arc<AtomicBool>,
    engine: Engine,
}

impl Rig {
    fn new(sample_rate: u32) -> Self {
        let folder = Folder::new();
        let info = Info {
            format: 1,
            id: "test".into(),
            started_unix_ms: 0,
            started_host_ns: ORIGIN,
            boot_id: "boot".into(),
            consent: None,
        };
        let recording = Recording::create(&folder.0.join("r"), info).unwrap();
        let log = Arc::new(Mutex::new(recording.event_log().unwrap()));
        let clock = Arc::new(AtomicU64::new(ORIGIN));
        let read_clock = clock.clone();
        let device =
            FakeDevice::new(sample_rate, Arc::new(move || read_clock.load(Ordering::Relaxed)));
        let blocked = Arc::new(AtomicBool::new(false));
        let opener = SlowOpener {
            device: device.clone(),
            clock: clock.clone(),
            blocked: blocked.clone(),
            delay: SECOND * 3 / 10,
            ready_at: None,
        };
        let output = Output::new(recording.clone(), log, TrackId::Mic, None);
        let engine = Engine::new(output, Box::new(opener), ORIGIN);
        Self { folder, recording, device, clock, blocked, engine }
    }

    fn now(&self) -> u64 {
        self.clock.load(Ordering::Relaxed)
    }

    fn run(&mut self, seconds: f64) {
        let end = self.now() + (seconds * SECOND as f64) as u64;
        while self.now() < end {
            self.clock.fetch_add(20_000_000, Ordering::Relaxed);
            self.engine.tick(self.now());
        }
    }

    /// Runs until a warning appears or disappears. Returns the seconds it took.
    fn run_until_warning(&mut self, present: bool) -> f64 {
        let begun = self.now();
        while self.engine.warning(self.now()).is_some() != present {
            self.run(0.02);
            assert!(self.now() - begun < 120 * SECOND, "the warning never changed");
        }
        (self.now() - begun) as f64 / SECOND as f64
    }

    fn finish(mut self) -> (Folder, Recording) {
        self.engine.finish(self.now());
        let report = repair(self.recording.dir(), 0).unwrap();
        assert!(report.unreadable.is_empty() && report.damaged.is_empty());
        (self.folder, self.recording)
    }
}

#[test]
fn the_offset_check_itself_can_be_trusted() {
    for shift in [0i64, 5, -5, 144, -144, 1920] {
        let sample = |i: u64| signal(ORIGIN + (i as i64 - shift).max(0) as u64 * 1_000_000 / 48);
        let segment = Decoded { at: 0, audio: (0..13 * RATE).map(sample).collect() };
        for second in 1..12 {
            let (offset, quality) = offset_ms(&segment, second * RATE, ORIGIN);
            assert!((offset - shift as f64 / 48.0).abs() < 0.03, "{shift} read as {offset} ms");
            assert!(quality > 0.99);
        }
    }
}

#[test]
fn twenty_device_changes_lose_nothing_and_stay_aligned() {
    let mut rig = Rig::new(48_000);
    rig.run(10.0);
    for i in 0..20 {
        // Built-in microphone, USB, Bluetooth call mode and an old interface, each a bit off.
        let rate = [44_100, 48_000, 24_000, 96_000][i % 4];
        rig.device.replace(|settings| {
            settings.sample_rate = rate;
            settings.drift_ppm = [80.0, -60.0, 120.0, -30.0][i % 4];
        });
        rig.run(12.0 + i as f64 * 0.37);
    }
    assert_eq!(rig.device.times_opened(), 21);
    assert_eq!(rig.engine.output.missing, 0);
    let (_folder, recording) = rig.finish();

    let segments = decode(&recording, TrackId::Mic);
    assert_eq!(segments.len(), 1, "a device change does not need a new file");
    let events = events(&recording);
    let joins = events.iter().filter_map(|event| match event {
        Event::DeviceChanged { at, .. } => Some(*at),
        _ => None,
    });
    let joins: Vec<_> = joins.collect();
    assert_eq!(joins.len(), 20);
    assert!(worst_offset(&segments[0], ORIGIN, &[], &joins, 1) < 1.0);
}

#[test]
fn an_hour_with_a_drifting_clock_stays_aligned() {
    let mut rig = Rig::new(48_000);
    // Uncorrected, this device would be 360 ms out by the end.
    rig.device.set(|settings| settings.drift_ppm = 100.0);
    rig.run(3600.0);
    let (_folder, recording) = rig.finish();
    let segments = decode(&recording, TrackId::Mic);
    assert_eq!(segments.len(), 1);
    assert!(logged_gaps(&recording, TrackId::Mic).is_empty());
    assert!(worst_offset(&segments[0], ORIGIN, &[], &[], 97) < 1.0);
}

#[test]
fn complete_silence_is_flagged_within_ten_seconds_and_retried_gently() {
    let mut rig = Rig::new(48_000);
    rig.device.set(|settings| settings.muted = true);
    let seconds = rig.run_until_warning(true);
    assert!((5.0..=10.0).contains(&seconds), "took {seconds} s");

    rig.run(300.0);
    let retries = rig.device.times_opened() - 1;
    assert!((3..=8).contains(&retries), "{retries} retries in five minutes");

    // The rebuilt source works: the warning goes away and nothing was lost meanwhile.
    rig.device.set(|settings| settings.muted = false);
    assert!(rig.run_until_warning(false) < 0.1);
    rig.run(5.0);
    assert_eq!(rig.engine.output.missing, 0);
    let (_folder, recording) = rig.finish();
    assert_eq!(decode(&recording, TrackId::Mic).len(), 1);
}

#[test]
fn a_pause_after_sound_is_mentioned_without_a_warning() {
    let mut rig = Rig::new(48_000);
    rig.run(20.0);
    assert_eq!(rig.engine.pause_ms(rig.now()), None);
    let opened = rig.device.times_opened();
    rig.device.set(|settings| settings.muted = true);
    rig.run(10.0);
    let pause = rig.engine.pause_ms(rig.now()).unwrap();
    assert!((9_000..=10_100).contains(&pause), "{pause} ms");
    rig.run(300.0);
    assert_eq!(rig.engine.warning(rig.now()), None);
    // It looks the same as a broken connection, so it still reconnects.
    assert!(rig.device.times_opened() > opened);

    rig.device.set(|settings| settings.muted = false);
    rig.run(1.0);
    assert_eq!(rig.engine.pause_ms(rig.now()), None);
    // Other faults still get a warning.
    rig.device.set(|settings| settings.stalled = true);
    assert!(rig.run_until_warning(true) < 2.5);
}

#[test]
fn audio_macos_loses_silently_is_noticed_and_nothing_shifts() {
    let mut rig = Rig::new(48_000);
    for lost_ms in [10, 120, 2000] {
        rig.run(10.0);
        rig.device.lose_ns(lost_ms * 1_000_000);
    }
    rig.run(10.0);
    let (_folder, recording) = rig.finish();
    let gaps = logged_gaps(&recording, TrackId::Mic);
    let lengths: Vec<_> = gaps.iter().map(|(_, samples)| *samples as f64 / 48.0).collect();
    assert_eq!(lengths.len(), 3, "{lengths:?}");
    for (length, lost) in lengths.iter().zip([10.0, 120.0, 2000.0]) {
        assert!((length - lost).abs() <= 11.0, "{length} ms logged for {lost} ms lost");
    }
    let segments = decode(&recording, TrackId::Mic);
    assert_eq!(segments.len(), 1);
    assert!(worst_offset(&segments[0], ORIGIN, &gaps, &[], 1) < 5.0);
}

#[test]
fn a_device_that_stops_responding_is_replaced() {
    let mut rig = Rig::new(48_000);
    rig.run(10.0);
    rig.device.set(|settings| settings.stalled = true);
    assert!(rig.run_until_warning(true) < 2.5);
    rig.run(20.0);
    rig.device.set(|settings| settings.stalled = false);
    rig.run(20.0);
    assert_eq!(rig.engine.warning(rig.now()), None);
    let (_folder, recording) = rig.finish();
    let segments = decode(&recording, TrackId::Mic);
    assert_eq!(segments.len(), 2, "a long gap starts a new file");
    for segment in &segments {
        assert!(worst_offset(segment, ORIGIN, &[], &[], 1) < 5.0);
    }
    assert_eq!(logged_gaps(&recording, TrackId::Mic).len(), 1);
}

#[test]
fn a_missing_device_is_reported_and_picked_up_when_it_appears() {
    let mut rig = Rig::new(48_000);
    rig.device.set(|settings| settings.missing = true);
    assert!(rig.run_until_warning(true) < 1.0);
    rig.run(60.0);
    rig.device.set(|settings| settings.missing = false);
    assert!(rig.run_until_warning(false) <= 31.0);
    rig.run(5.0);
    let (_folder, recording) = rig.finish();
    let segments = decode(&recording, TrackId::Mic);
    assert!(worst_offset(&segments[0], ORIGIN, &[], &[], 1) < 5.0);
}

#[test]
fn unplugging_without_a_replacement_keeps_what_was_recorded() {
    let mut rig = Rig::new(48_000);
    rig.run(10.0);
    rig.device.set(|settings| {
        settings.stalled = true;
        settings.missing = true;
    });
    rig.run(30.0);
    assert!(rig.engine.warning(rig.now()).is_some());
    let (_folder, recording) = rig.finish();
    let kept: usize = decode(&recording, TrackId::Mic).iter().map(|s| s.audio.len()).sum();
    assert!(kept as u64 > 9 * RATE);
}

#[test]
fn a_permission_prompt_left_open_blocks_nothing() {
    let mut rig = Rig::new(48_000);
    rig.blocked.store(true, Ordering::Relaxed);
    rig.run(120.0);
    assert!(!rig.engine.is_live());
    rig.blocked.store(false, Ordering::Relaxed);
    rig.run(5.0);
    let (_folder, recording) = rig.finish();
    let segments = decode(&recording, TrackId::Mic);
    assert!((120 * RATE..121 * RATE).contains(&segments[0].at));
    assert!(worst_offset(&segments[0], ORIGIN, &[], &[], 1) < 5.0);
}

#[test]
fn a_prompt_during_a_device_change_does_not_interrupt_the_old_device() {
    let mut rig = Rig::new(48_000);
    rig.run(10.0);
    rig.blocked.store(true, Ordering::Relaxed);
    rig.device.replace(|_| {});
    rig.run(60.0);
    assert_eq!(rig.engine.output.missing, 0);
    let (_folder, recording) = rig.finish();
    assert!(decode(&recording, TrackId::Mic)[0].end() > 69 * RATE);
}

#[test]
fn recording_resumes_after_disk_errors() {
    let mut rig = Rig::new(48_000);
    let lock = |mode| {
        let dir = rig.recording.dir().to_owned();
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    lock(0o500);
    rig.run(6.0);
    let warning = rig.engine.warning(rig.now()).unwrap();
    assert!(warning.contains("cannot save audio"), "{warning}");
    std::fs::set_permissions(rig.recording.dir(), std::fs::Permissions::from_mode(0o700)).unwrap();
    rig.run(10.0);
    assert_eq!(rig.engine.warning(rig.now()), None);
    let (_folder, recording) = rig.finish();
    let segments = decode(&recording, TrackId::Mic);
    assert!(worst_offset(&segments[0], ORIGIN, &[], &[], 1) < 5.0);
    assert_eq!(logged_gaps(&recording, TrackId::Mic).len(), 1, "the unsaved part is on record");
}
