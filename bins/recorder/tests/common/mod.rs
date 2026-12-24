//! Compares recordings with what the simulated device really played.
#![allow(dead_code, reason = "each test file uses a part of this")]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use seatmate_capture::fake::signal;
use seatmate_session::{Event, Recording, SAMPLE_RATE, TrackId};

pub const RATE: u64 = SAMPLE_RATE as u64;

pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        // Short, because Unix socket paths are limited to about 100 characters.
        let path = std::env::temp_dir().join(format!("sm{}-{n}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub struct Decoded {
    pub at: u64,
    pub audio: Vec<f32>,
}

impl Decoded {
    pub fn end(&self) -> u64 {
        self.at + self.audio.len() as u64
    }
}

pub fn decode(recording: &Recording, track: TrackId) -> Vec<Decoded> {
    let segments = recording.segments().unwrap();
    let mine = segments.iter().filter(|segment| segment.track == track);
    mine.map(|segment| {
        let (mut reader, mut audio) = (segment.reader().unwrap(), Vec::new());
        while reader.read(&mut audio).unwrap() {}
        Decoded { at: segment.at, audio }
    })
    .collect()
}

pub fn events(recording: &Recording) -> Vec<Event> {
    recording.events().unwrap()
}

/// Total missing samples logged for a track.
pub fn logged_gaps(recording: &Recording, wanted: TrackId) -> Vec<(u64, u64)> {
    events(recording)
        .into_iter()
        .filter_map(|event| match event {
            Event::Gap { track, at, samples, .. } if track == wanted => Some((at, samples)),
            _ => None,
        })
        .collect()
}

/// How far, in milliseconds, half a second of audio around `centre` is from its true place, and
/// how well it matches (1 is perfect).
pub fn offset_ms(segment: &Decoded, centre: u64, origin_ns: u64) -> (f64, f64) {
    const HALF: usize = RATE as usize / 4;
    const LAG: usize = RATE as usize * 60 / 1000;
    let from = centre - HALF as u64;
    let audio = &segment.audio[(from - segment.at) as usize..][..2 * HALF];
    let truth: Vec<f32> = (0..2 * (HALF + LAG) as u64)
        .map(|i| signal(origin_ns + (from + i) * 1_000_000 / 48 - LAG as u64 * 1_000_000 / 48))
        .collect();
    let quality = |start: usize| {
        let (mut product, mut mine, mut ideal) = (0.0, 0.0, 0.0);
        for (&a, &b) in audio.iter().zip(&truth[start..]).step_by(8) {
            product += a * b;
            mine += a * a;
            ideal += b * b;
        }
        f64::from(product / (mine * ideal).sqrt().max(1e-9))
    };
    let best = (0..2 * LAG).map(|start| (start, quality(start)));
    let (start, quality) = best.max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
    // Audio that matches an earlier moment of the truth was placed too late.
    ((LAG as f64 - start as f64) / 48.0, quality)
}

/// Checks every `every`-th second of a segment, skipping logged gaps, plus the half seconds just
/// before and after each of `joins`, where one device took over from another. Returns the worst
/// offset in milliseconds.
pub fn worst_offset(
    segment: &Decoded,
    origin_ns: u64,
    gaps: &[(u64, u64)],
    joins: &[u64],
    every: usize,
) -> f64 {
    const REACH: u64 = RATE / 4 + RATE / 100;
    let first_second = (origin_ns + segment.at * 1_000_000 / 48).div_ceil(1_000_000_000) + 1;
    let seconds = (first_second..)
        .step_by(every)
        .map(|second| (second * 1_000_000_000 - origin_ns) * 48 / 1_000_000)
        .take_while(|centre| centre + RATE / 2 <= segment.end())
        // Two devices are never off by exactly the same amount, so look at one at a time.
        .filter(|centre| joins.iter().all(|join| join.abs_diff(*centre) >= REACH));
    let beside_joins = joins.iter().flat_map(|join| [join - REACH, join + REACH]);

    let mut worst: f64 = 0.0;
    let mut checked = 0;
    for centre in seconds.chain(beside_joins) {
        let near = |&(at, samples): &(u64, u64)| {
            at < centre + RATE / 3 && at + samples > centre.saturating_sub(RATE / 3)
        };
        if gaps.iter().any(near) {
            continue;
        }
        let (offset, quality) = offset_ms(segment, centre, origin_ns);
        assert!(quality > 0.95, "wrong sound at sample {centre}: match {quality:.2}");
        worst = worst.max(offset.abs());
        checked += 1;
    }
    println!("{checked} places checked, at most {worst:.2} ms off");
    assert!(checked > 0, "nothing was long enough to check");
    worst
}

pub fn only_recording(data_dir: &Path) -> Recording {
    let mut found = std::fs::read_dir(data_dir.join("recordings")).unwrap();
    let recording = Recording::open(&found.next().unwrap().unwrap().path()).unwrap();
    assert!(found.next().is_none(), "more than one recording");
    recording
}
