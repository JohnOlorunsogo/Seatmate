//! Runs an engine on its own thread.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use seatmate_capture::host_now_ns;
use seatmate_proto::{TrackState, TrackStatus};
use seatmate_session::SAMPLE_RATE;

use crate::OpenSource;
use crate::engine::{Engine, ThreadOpener};
use crate::output::Output;

const TICK: Duration = Duration::from_millis(20);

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
        state.status.state = if std::thread::panicking() {
            state.status.warning = Some("the track crashed".into());
            TrackState::Failed
        } else {
            TrackState::Finished
        };
        self.0.ended.notify_all();
    }
}

pub struct Track {
    shared: Arc<Shared>,
}

impl Track {
    pub fn spawn(output: Output, open: OpenSource, origin: u64) -> anyhow::Result<Self> {
        let name = output.track().name();
        let status = TrackStatus {
            name: name.into(),
            state: TrackState::Opening,
            level: 0.0,
            seconds: 0.0,
            missing_ms: 0,
            gaps: 0,
            warning: None,
        };
        let shared = Arc::new(Shared {
            state: Mutex::new(State { stop: false, status }),
            ended: Condvar::new(),
        });
        let mut engine = Engine::new(output, Box::new(ThreadOpener::new(open)), origin);
        let guard = EndGuard(shared.clone());
        std::thread::Builder::new().name(name.into()).spawn(move || {
            loop {
                let now = host_now_ns();
                engine.tick(now);
                if publish(&mut engine, now, &guard.0) {
                    break;
                }
                std::thread::sleep(TICK);
            }
            let now = host_now_ns();
            engine.finish(now);
            publish(&mut engine, now, &guard.0);
            // Report the track as finished before closing the device, which can block.
            drop(guard);
        })?;
        Ok(Self { shared })
    }

    pub fn status(&self) -> TrackStatus {
        self.shared.lock().status.clone()
    }

    pub fn has_crashed(&self) -> bool {
        self.shared.lock().status.state == TrackState::Failed
    }

    pub fn request_stop(&self) {
        self.shared.lock().stop = true;
    }

    /// Waits until the track's file is complete, or until `deadline`.
    pub fn finish(self, deadline: Instant) -> TrackStatus {
        self.request_stop();
        let wait = deadline.saturating_duration_since(Instant::now());
        let running = |state: &mut State| {
            !matches!(state.status.state, TrackState::Finished | TrackState::Failed)
        };
        self.shared
            .ended
            .wait_timeout_while(self.shared.lock(), wait, running)
            .unwrap_or_else(PoisonError::into_inner)
            .0
            .status
            .clone()
    }
}

/// Copies the engine's condition to the status. Returns whether the track should stop.
fn publish(engine: &mut Engine, now: u64, shared: &Shared) -> bool {
    let (peak, warning) = (engine.take_peak(), engine.warning(now));
    let mut state = shared.lock();
    let status = &mut state.status;
    if engine.is_live() {
        status.state = TrackState::Recording;
    }
    // Rise at once, fall slowly, like a level meter.
    status.level = peak.max(status.level * 0.9).min(1.0);
    status.seconds = engine.output.written as f64 / f64::from(SAMPLE_RATE);
    status.missing_ms = engine.output.missing * 1000 / u64::from(SAMPLE_RATE);
    status.gaps = engine.output.gaps;
    status.warning = warning;
    state.stop
}
