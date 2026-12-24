//! A simulated audio device. What it "hears" depends only on the host clock, so a test can work
//! out exactly which sound belongs at every moment of a recording.

use std::f64::consts::TAU;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::{AudioSource, CaptureError};

pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

/// The sound at a moment: a rising sweep that begins at a different pitch every second. A steady
/// tone would match itself one period later and hide errors of a few milliseconds.
pub fn signal(ns: u64) -> f32 {
    let pitch = 300 + 100 * (ns / 1_000_000_000 % 11);
    let fraction = (ns % 1_000_000_000) as f64 / 1e9;
    (0.4 * (TAU * (pitch as f64 + 300.0 * fraction) * fraction).sin()) as f32
}

#[derive(Debug, Clone)]
pub struct Settings {
    pub sample_rate: u32,
    /// How far the device's clock is off, in parts per million.
    pub drift_ppm: f64,
    /// Delivers perfect silence, like a tap without permission.
    pub muted: bool,
    /// Runs but delivers nothing.
    pub stalled: bool,
    /// Cannot be opened.
    pub missing: bool,
}

struct State {
    settings: Settings,
    generation: u64,
    opened: u32,
    /// Audio captured in this window is lost without notice.
    lost: std::ops::Range<u64>,
}

#[derive(Clone)]
pub struct FakeDevice {
    state: Arc<Mutex<State>>,
    clock: Clock,
}

impl FakeDevice {
    pub fn new(sample_rate: u32, clock: Clock) -> Self {
        let settings =
            Settings { sample_rate, drift_ppm: 0.0, muted: false, stalled: false, missing: false };
        let state = State { settings, generation: 0, opened: 0, lost: 0..0 };
        Self { state: Arc::new(Mutex::new(state)), clock }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes a fault that affects sources already open.
    pub fn set(&self, change: impl FnOnce(&mut Settings)) {
        change(&mut self.lock().settings);
    }

    /// Acts as if the user switched to another device. Open sources become stale but keep working.
    pub fn replace(&self, change: impl FnOnce(&mut Settings)) {
        let mut state = self.lock();
        change(&mut state.settings);
        state.generation += 1;
    }

    /// Silently loses the next stretch of audio, as macOS does under load.
    pub fn lose_ns(&self, ns: u64) {
        let now = (self.clock)();
        self.lock().lost = now..now + ns;
    }

    pub fn times_opened(&self) -> u32 {
        self.lock().opened
    }

    pub fn open(&self) -> Result<FakeSource, CaptureError> {
        let mut state = self.lock();
        if state.settings.missing {
            return Err(CaptureError::NoInputDevice);
        }
        state.opened += 1;
        Ok(FakeSource {
            device: self.clone(),
            generation: state.generation,
            sample_rate: state.settings.sample_rate,
            true_rate: f64::from(state.settings.sample_rate)
                * (1.0 + state.settings.drift_ppm / 1e6),
            started_ns: (self.clock)(),
            frames: 0,
        })
    }
}

pub struct FakeSource {
    device: FakeDevice,
    generation: u64,
    sample_rate: u32,
    true_rate: f64,
    started_ns: u64,
    frames: u64,
}

impl FakeSource {
    fn time_of(&self, frame: u64) -> u64 {
        self.started_ns + (frame as f64 / self.true_rate * 1e9) as u64
    }
}

impl AudioSource for FakeSource {
    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn read(&mut self, out: &mut Vec<f32>) -> Option<u64> {
        let now = (self.device.clock)();
        let block = u64::from(self.sample_rate / 100);
        loop {
            let (begin, end) = (self.time_of(self.frames), self.time_of(self.frames + block));
            if end > now {
                return None;
            }
            let state = self.device.lock();
            let (muted, stalled) = (state.settings.muted, state.settings.stalled);
            let lost = state.lost.contains(&begin);
            drop(state);
            let first = self.frames;
            self.frames += block;
            if stalled || lost {
                continue;
            }
            out.extend(
                (first..first + block).map(
                    |frame| {
                        if muted { 0.0 } else { signal(self.time_of(frame)) }
                    },
                ),
            );
            return Some(begin);
        }
    }

    fn is_stale(&self) -> bool {
        self.device.lock().generation != self.generation
    }
}
