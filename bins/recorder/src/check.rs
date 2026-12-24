//! Listens without recording, so that the user can see that both sources work.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use seatmate_proto::{TrackState, TrackStatus};
use seatmate_session::TrackId;

use crate::{Config, OpenSource};

/// The sources close shortly after this is dropped.
pub struct SoundCheck {
    tracks: Vec<Arc<Mutex<TrackStatus>>>,
}

impl SoundCheck {
    pub fn start(config: &Config) -> Self {
        let sources = [(TrackId::Mic, &config.mic), (TrackId::System, &config.system)];
        Self { tracks: sources.map(|(id, open)| listen(id, open.clone())).into() }
    }

    pub fn status(&self) -> Vec<TrackStatus> {
        self.tracks.iter().map(|track| lock(track).clone()).collect()
    }
}

fn listen(id: TrackId, open: OpenSource) -> Arc<Mutex<TrackStatus>> {
    let status = Arc::new(Mutex::new(TrackStatus::opening(id.name())));
    let watched = Arc::downgrade(&status);
    // Opening blocks while macOS asks for permission.
    std::thread::spawn(move || {
        let opened = open();
        let Some(status) = watched.upgrade() else { return };
        let mut source = match opened {
            Ok(source) => source,
            Err(error) => {
                let mut status = lock(&status);
                status.state = TrackState::Failed;
                status.warning = Some(error.to_string());
                return;
            }
        };
        lock(&status).state = TrackState::Recording;
        drop(status);

        let mut block = Vec::new();
        while let Some(status) = watched.upgrade() {
            block.clear();
            while source.read(&mut block).is_some() {}
            let peak = block.iter().fold(0.0f32, |peak, sample| peak.max(sample.abs()));
            let mut status = lock(&status);
            status.level = peak.max(status.level * 0.9).min(1.0);
            status.seconds += block.len() as f64 / f64::from(source.sample_rate());
            drop(status);
            std::thread::sleep(Duration::from_millis(20));
        }
    });
    status
}

fn lock(status: &Mutex<TrackStatus>) -> MutexGuard<'_, TrackStatus> {
    status.lock().unwrap_or_else(PoisonError::into_inner)
}
