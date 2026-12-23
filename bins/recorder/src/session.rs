use std::fs::DirBuilder;
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Context;
use seatmate_capture::{start_mic, start_system};
use seatmate_proto::Recording;

use crate::track::Track;

/// Stopping waits this long at most, whatever the audio devices are doing.
const STOP_LIMIT: Duration = Duration::from_secs(5);

pub struct Session {
    directory: PathBuf,
    tracks: Vec<Track>,
}

impl Session {
    pub fn start() -> anyhow::Result<Self> {
        let millis = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
        let directory =
            seatmate_proto::data_dir()?.join("recordings").join(format!("spike-{millis}"));
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&directory)
            .context("creating the recording folder")?;
        // Tracks are independent: if one source fails, the other still records.
        let tracks = vec![
            Track::spawn("mic", directory.clone(), start_mic)?,
            Track::spawn("system", directory.clone(), start_system)?,
        ];
        Ok(Self { directory, tracks })
    }

    pub fn status(&self) -> Recording {
        Recording {
            directory: self.directory.clone(),
            tracks: self.tracks.iter().map(Track::status).collect(),
        }
    }

    pub fn stop(self) -> Recording {
        for track in &self.tracks {
            track.request_stop();
        }
        let deadline = Instant::now() + STOP_LIMIT;
        Recording {
            directory: self.directory,
            tracks: self.tracks.into_iter().map(|track| track.finish(deadline)).collect(),
        }
    }
}
