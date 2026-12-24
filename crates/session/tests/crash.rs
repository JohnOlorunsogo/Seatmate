//! What a crash, a power cut or a bad disk may do to a recording, and what must survive.

use std::f32::consts::TAU;
use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use proptest::prelude::*;
use seatmate_session::{
    Durable, Event, Info, Recording, SAMPLE_RATE, SegmentReader, SegmentWriter, TrackId, repair,
};

const SECOND: usize = SAMPLE_RATE as usize;
/// The promise made to users.
const MAX_LOSS: u64 = 2 * SAMPLE_RATE as u64;

/// A disk that remembers what was flushed when the power went out.
#[derive(Clone, Default)]
struct Disk(Arc<Mutex<(Vec<u8>, usize)>>);

impl Write for Disk {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().0.extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Durable for Disk {
    fn sync(&mut self) -> io::Result<()> {
        let mut disk = self.0.lock().unwrap();
        disk.1 = disk.0.len();
        Ok(())
    }
}

fn pitch(second: usize) -> f32 {
    300.0 + 100.0 * (second % 12) as f32
}

/// A tone that changes pitch every second, so misplaced audio can be told from correct audio.
fn signal(samples: usize) -> Vec<f32> {
    (0..samples)
        .map(|i| 0.4 * (TAU * pitch(i / SECOND) * (i % SECOND) as f32 / SECOND as f32).sin())
        .collect()
}

/// Strength of one frequency, 0 to about 1.
fn tone(audio: &[f32], hz: f32) -> f32 {
    let (mut re, mut im) = (0.0, 0.0);
    for (i, sample) in audio.iter().enumerate() {
        let angle = TAU * hz * i as f32 / SECOND as f32;
        re += sample * angle.cos();
        im += sample * angle.sin();
    }
    (re * re + im * im).sqrt() * 2.0 / audio.len() as f32 / 0.4
}

/// Whether the middle of this second holds the tone that belongs there.
fn second_is_right(audio: &[f32], second: usize) -> bool {
    let middle = &audio[second * SECOND + SECOND / 4..second * SECOND + SECOND * 3 / 4];
    tone(middle, pitch(second)) > 0.7
}

fn decode(data: Vec<u8>) -> (Vec<f32>, bool) {
    let mut reader = SegmentReader::from_bytes(data).unwrap();
    let mut audio = Vec::new();
    while reader.read(&mut audio).unwrap() {}
    assert_eq!(audio.len() as u64, reader.samples());
    (audio, reader.is_complete())
}

/// File size and safely stored samples after each flush.
type Flushes = Vec<(usize, u64)>;

/// Ten seconds and a bit, complete.
static SAMPLE: LazyLock<(Vec<u8>, Flushes)> = LazyLock::new(|| {
    let disk = Disk::default();
    let mut writer = SegmentWriter::new(disk.clone(), 7).unwrap();
    let mut flushed = vec![(disk.0.lock().unwrap().1, 0)];
    for block in signal(SECOND * 10 + 1234).chunks(512) {
        writer.push(block).unwrap();
        let size = disk.0.lock().unwrap().1;
        if size > flushed.last().unwrap().0 {
            flushed.push((size, writer.durable_samples()));
        }
    }
    writer.finish().unwrap();
    let data = disk.0.lock().unwrap().0.clone();
    (data, flushed)
});

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        Self(std::env::temp_dir().join(format!("seatmate-session-{}-{n}", std::process::id())))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn stopped(at: u64) -> Event {
    Event::Stopped { at, reason: "user".into() }
}

fn info() -> Info {
    Info {
        format: 1,
        id: "test".into(),
        started_unix_ms: 1,
        started_host_ns: 1,
        boot_id: "boot".into(),
        consent: Some("everyone".into()),
    }
}

#[test]
fn a_finished_segment_comes_back_whole() {
    let (audio, complete) = decode(SAMPLE.0.clone());
    assert!(complete);
    assert_eq!(audio.len(), SECOND * 10 + 1234);
    assert!((0..10).all(|second| second_is_right(&audio, second)));
}

#[test]
fn awkward_lengths_are_exact() {
    // Around frame ends, page ends and the codec's 312-sample delay.
    for samples in [0, 1, 647, 648, 649, 960, 47_687, 47_688, 47_689, 48_000, 48_648, 96_001] {
        let disk = Disk::default();
        let mut writer = SegmentWriter::new(disk.clone(), 7).unwrap();
        writer.push(&signal(samples)).unwrap();
        assert_eq!(writer.finish().unwrap(), samples as u64);
        let (audio, complete) = decode(disk.0.lock().unwrap().0.clone());
        assert_eq!((audio.len(), complete), (samples, true));
    }
}

#[test]
fn loud_audio_from_the_system_tap_is_accepted() {
    // The real tap delivers peaks above 1.0.
    let disk = Disk::default();
    let mut writer = SegmentWriter::new(disk.clone(), 7).unwrap();
    writer.push(&signal(SECOND * 2).iter().map(|s| s * 4.0).collect::<Vec<_>>()).unwrap();
    writer.finish().unwrap();
    assert!(second_is_right(&decode(disk.0.lock().unwrap().0.clone()).0, 1));
}

#[test]
fn a_cut_at_any_flush_boundary_keeps_everything_flushed() {
    let (data, flushed) = &*SAMPLE;
    for &(size, durable) in flushed {
        for cut in size..=(size + 3).min(data.len()) {
            let (audio, _) = decode(data[..cut].to_vec());
            assert_eq!(audio.len() as u64, durable, "cut at byte {cut}");
        }
    }
}

#[test]
fn damage_in_the_middle_silences_only_that_second() {
    let (data, flushed) = &*SAMPLE;
    let mut data = data.clone();
    data[flushed[4].0 + 100] ^= 0x55;
    let (audio, complete) = decode(data);
    assert!(!complete);
    assert_eq!(audio.len(), SECOND * 10 + 1234, "later audio must not move");
    let wrong: Vec<_> = (0..10).filter(|&second| !second_is_right(&audio, second)).collect();
    assert_eq!(wrong, [4]);
}

#[test]
fn an_interrupted_recording_is_repaired_and_can_continue() {
    let folder = Folder::new();
    let recording = Recording::create(&folder.0, info()).unwrap();
    let mut log = recording.event_log().unwrap();
    let mut mic = recording.start_segment(&mut log, TrackId::Mic, 0, 10, 20).unwrap();
    mic.push(&signal(SECOND * 5)).unwrap();
    let durable = mic.durable_samples();
    // A crash: nothing is closed properly, and both files end in half-written data.
    drop((mic, log));
    let path = recording.segments().unwrap()[0].path.clone();
    let append = |path, junk: &[u8]| {
        fs::OpenOptions::new().append(true).open(path).unwrap().write_all(junk).unwrap();
    };
    append(path.clone(), b"OggS half a page");
    append(folder.0.join("events.jsonl"), b"deadbeef {\"event\":\"st");

    let report = repair(&folder.0, 99).unwrap();
    assert!(report.was_interrupted);
    assert_eq!((report.bytes_cut, report.samples()), (16, durable));
    assert!(SECOND as u64 * 5 - durable <= MAX_LOSS);

    // Running it again changes nothing.
    let before = (fs::read(&path).unwrap(), recording.events().unwrap());
    let again = repair(&folder.0, 100).unwrap();
    assert!(!again.was_interrupted && again.bytes_cut == 0);
    assert_eq!(before, (fs::read(&path).unwrap(), recording.events().unwrap()));

    // A restarted recorder adds a segment and never touches the first.
    let mut log = recording.event_log().unwrap();
    let at = SECOND as u64 * 7;
    let mut mic = recording.start_segment(&mut log, TrackId::Mic, at, 30, 40).unwrap();
    mic.push(&signal(SECOND)).unwrap();
    mic.finish().unwrap();
    log.append(&stopped(at + SECOND as u64)).unwrap();
    let segments = Recording::open(&folder.0).unwrap().segments().unwrap();
    assert_eq!(segments.iter().map(|s| (s.segment, s.at)).collect::<Vec<_>>(), [(1, 0), (2, at)]);
    assert_eq!(fs::read(&path).unwrap(), before.0);
    let report = repair(&folder.0, 101).unwrap();
    assert!(!report.was_interrupted);
    assert_eq!(report.samples(), at + SECOND as u64);
}

#[test]
fn a_lost_or_empty_audio_file_does_not_block_the_rest() {
    let folder = Folder::new();
    let recording = Recording::create(&folder.0, info()).unwrap();
    let mut log = recording.event_log().unwrap();
    for track in TrackId::ALL {
        let mut writer = recording.start_segment(&mut log, track, 0, 0, 0).unwrap();
        writer.push(&signal(SECOND * 2)).unwrap();
        writer.finish().unwrap();
    }
    fs::write(folder.0.join("mic-0001.opus"), b"").unwrap();
    let report = repair(&folder.0, 5).unwrap();
    assert_eq!(report.unreadable, [folder.0.join("mic-0001.opus")]);
    assert_eq!(report.samples(), SECOND as u64 * 2);
}

#[test]
fn a_newer_format_is_refused_not_misread() {
    let folder = Folder::new();
    Recording::create(&folder.0, Info { format: 2, ..info() }).unwrap();
    assert!(repair(&folder.0, 1).is_err());
}

#[test]
fn a_damaged_log_line_loses_only_itself() {
    let folder = Folder::new();
    let recording = Recording::create(&folder.0, info()).unwrap();
    let mut log = recording.event_log().unwrap();
    for at in 0..3 {
        log.append(&Event::Warning { at, message: "x".into() }).unwrap();
    }
    let path = folder.0.join("events.jsonl");
    let text = fs::read_to_string(&path).unwrap().replacen("\"at\":1", "\"at\":7", 1);
    fs::write(&path, text).unwrap();
    // Reopening for more events must keep the good line after the damaged one.
    recording.event_log().unwrap().append(&stopped(9)).unwrap();
    let left = recording.events().unwrap();
    assert_eq!(left.len(), 3);
    assert_eq!(left[2], stopped(9));
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 400, failure_persistence: None, ..Default::default() })]

    /// Unflushed data can vanish, turn to zeros or come back as noise. Flushed data stays.
    #[test]
    fn a_power_cut_loses_at_most_two_seconds(
        pushed in 0..SECOND * 6,
        block in 64usize..4096,
        tail in prop_oneof![
            Just(Vec::new()),
            (1usize..5000).prop_map(|n| vec![0; n]),
            prop::collection::vec(any::<u8>(), 1..5000),
        ],
        kept in 0.0f64..1.0,
    ) {
        let disk = Disk::default();
        let mut writer = SegmentWriter::new(disk.clone(), 7).unwrap();
        for chunk in signal(pushed).chunks(block) {
            writer.push(chunk).unwrap();
        }
        let durable = writer.durable_samples();
        std::mem::forget(writer);
        let (data, synced) = disk.0.lock().unwrap().clone();
        let survivors = synced + ((data.len() - synced) as f64 * kept) as usize;
        let mut after = data[..survivors].to_vec();
        after.extend(tail);

        let (audio, _) = decode(after);
        prop_assert!(audio.len() as u64 >= durable);
        prop_assert!(audio.len() <= pushed);
        prop_assert!(pushed as u64 - audio.len() as u64 <= MAX_LOSS);
    }

    /// Whatever happens to the bytes after the header, reading works and audio stays in place.
    #[test]
    fn random_damage_never_breaks_or_shifts_audio(
        hits in prop::collection::vec((0.0f64..1.0, any::<u8>()), 1..12),
        cut in 0.3f64..1.0,
    ) {
        let (data, flushed) = &*SAMPLE;
        let start = flushed[0].0;
        let mut data = data[..start + ((data.len() - start) as f64 * cut) as usize].to_vec();
        let span = data.len() - start;
        for (place, value) in hits {
            data[start + (span as f64 * place) as usize] ^= value;
        }
        let (audio, _) = decode(data);
        for second in 0..audio.len() / SECOND {
            let middle = &audio[second * SECOND + SECOND / 4..second * SECOND + SECOND * 3 / 4];
            let silent = middle.iter().all(|sample| sample.abs() < 0.01);
            prop_assert!(silent || second_is_right(&audio, second), "second {second} is wrong");
        }
    }

    #[test]
    fn garbage_is_rejected_without_panicking(data in prop::collection::vec(any::<u8>(), 0..2000)) {
        prop_assert!(SegmentReader::from_bytes(data).is_err());
    }
}
