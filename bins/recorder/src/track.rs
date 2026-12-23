use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use seatmate_capture::{AudioSource, CaptureError};
use seatmate_proto::{TrackState, TrackStatus};

const POLL: Duration = Duration::from_millis(20);
const FLUSH: Duration = Duration::from_secs(1);

struct State {
    stop: bool,
    status: TrackStatus,
}

struct Shared {
    state: Mutex<State>,
    ended: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Marks the track as ended however its thread exits, including a panic.
struct EndGuard(Arc<Shared>);

impl Drop for EndGuard {
    fn drop(&mut self) {
        let mut state = self.0.lock();
        if std::thread::panicking() {
            state.status.error = Some("the track thread crashed".into());
        }
        let failed = state.status.error.is_some();
        state.status.state = if failed { TrackState::Failed } else { TrackState::Finished };
        self.0.ended.notify_all();
    }
}

pub struct Track {
    shared: Arc<Shared>,
}

impl Track {
    pub fn spawn<S: AudioSource + 'static>(
        name: &'static str,
        directory: PathBuf,
        open: impl FnOnce() -> Result<S, CaptureError> + Send + 'static,
    ) -> anyhow::Result<Self> {
        let status = TrackStatus {
            name: name.into(),
            state: TrackState::Opening,
            sample_rate: 0,
            frames_written: 0,
            frames_dropped: 0,
            peak: 0.0,
            error: None,
        };
        let shared = Arc::new(Shared {
            state: Mutex::new(State { stop: false, status }),
            ended: Condvar::new(),
        });
        let guard = EndGuard(shared.clone());
        std::thread::Builder::new().name(name.into()).spawn(move || {
            if let Err(error) = record(name, &directory, open, &guard.0) {
                eprintln!("{name}: {error:#}");
                guard.0.lock().status.error = Some(format!("{error:#}"));
            }
        })?;
        Ok(Self { shared })
    }

    pub fn status(&self) -> TrackStatus {
        self.shared.lock().status.clone()
    }

    pub fn request_stop(&self) {
        self.shared.lock().stop = true;
    }

    /// Stops the track and waits until its file is complete, or until `deadline`.
    ///
    /// Core Audio can block without limit, for example while a permission prompt is open. The
    /// thread is then left behind; it sees the stop flag and exits as soon as the call returns.
    pub fn finish(self, deadline: Instant) -> TrackStatus {
        self.request_stop();
        let running = |state: &mut State| {
            matches!(state.status.state, TrackState::Opening | TrackState::Recording)
        };
        let wait = deadline.saturating_duration_since(Instant::now());
        self.shared
            .ended
            .wait_timeout_while(self.shared.lock(), wait, running)
            .unwrap_or_else(PoisonError::into_inner)
            .0
            .status
            .clone()
    }
}

fn record<S: AudioSource>(
    name: &str,
    directory: &Path,
    open: impl FnOnce() -> Result<S, CaptureError>,
    shared: &Shared,
) -> anyhow::Result<()> {
    let mut source = open()?;
    if shared.lock().stop {
        return Ok(());
    }
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: source.sample_rate(),
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut wav = hound::WavWriter::create(directory.join(format!("{name}.wav")), spec)?;
    let mut clock = File::create(directory.join(format!("{name}.clock.csv")))?;
    writeln!(clock, "host_ns,frames_before")?;
    {
        let mut state = shared.lock();
        state.status.state = TrackState::Recording;
        state.status.sample_rate = spec.sample_rate;
    }

    let (mut frames, mut peak) = (0u64, 0.0f32);
    let mut block = Vec::with_capacity(spec.sample_rate as usize);
    let mut last_flush = Instant::now();
    let mut note_clock = true;
    loop {
        // Read the flag before draining, so audio captured up to the stop request is kept.
        let stopping = shared.lock().stop;
        loop {
            block.clear();
            let Some(host_ns) = source.read(&mut block) else { break };
            if std::mem::take(&mut note_clock) {
                writeln!(clock, "{host_ns},{frames}")?;
            }
            for sample in &block {
                peak = peak.max(sample.abs());
                wav.write_sample((sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16)?;
            }
            frames += block.len() as u64;
        }
        if last_flush.elapsed() >= FLUSH {
            wav.flush()?;
            last_flush = Instant::now();
            note_clock = true;
        }
        {
            let mut state = shared.lock();
            state.status.frames_written = frames;
            state.status.frames_dropped = source.dropped_frames();
            state.status.peak = peak;
        }
        if stopping {
            break;
        }
        std::thread::sleep(POLL);
    }
    wav.finalize()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    /// Ten blocks of a known signal, then nothing.
    struct Fake(u64);

    impl AudioSource for Fake {
        fn sample_rate(&self) -> u32 {
            48_000
        }
        fn read(&mut self, out: &mut Vec<f32>) -> Option<u64> {
            self.0 = self.0.checked_sub(1)?;
            out.extend([0.5; 480]);
            Some(0)
        }
        fn dropped_frames(&self) -> u64 {
            0
        }
    }

    fn folder(name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("seatmate-test-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn stopping_keeps_everything_captured_so_far() {
        let dir = folder("keeps");
        let track = Track::spawn("mic", dir.clone(), || Ok(Fake(10))).unwrap();
        let status = track.finish(Instant::now() + Duration::from_secs(5));
        // Stop may win the race with opening; otherwise every frame must be on disk.
        assert_eq!(status.state, TrackState::Finished);
        if status.frames_written > 0 {
            assert_eq!(status.frames_written, 4800);
            assert_eq!(hound::WavReader::open(dir.join("mic.wav")).unwrap().duration(), 4800);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn stopping_does_not_wait_for_a_blocked_device() {
        let dir = folder("blocked");
        let (unblock, blocked) = mpsc::channel::<()>();
        let track = Track::spawn("mic", dir.clone(), move || {
            blocked.recv().ok();
            Ok(Fake(10))
        })
        .unwrap();
        let shared = track.shared.clone();
        let begun = Instant::now();
        let status = track.finish(begun + Duration::from_millis(50));
        assert!(begun.elapsed() < Duration::from_secs(2));
        assert_eq!(status.state, TrackState::Opening);

        // Once the device call returns, the thread ends without recording anything.
        unblock.send(()).unwrap();
        while shared.lock().status.state == TrackState::Opening {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(shared.lock().status.state, TrackState::Finished);
        assert!(!dir.join("mic.wav").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_crash_or_refusal_is_reported() {
        let dir = folder("crash");
        let crash = Track::spawn("mic", dir.clone(), || -> Result<Fake, _> { panic!("boom") });
        let refuse =
            Track::spawn("mic", dir.clone(), || Err::<Fake, _>(CaptureError::NoInputDevice));
        for track in [crash.unwrap(), refuse.unwrap()] {
            let status = track.finish(Instant::now() + Duration::from_secs(5));
            assert_eq!(status.state, TrackState::Failed);
            assert!(status.error.is_some());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
