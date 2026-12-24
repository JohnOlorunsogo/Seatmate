use std::fs;
use std::io;
use std::path::Path;

use seatmate_session::{Event, Recording, SAMPLE_RATE};

use crate::{Meeting, Result, Store};

#[derive(Debug, Default)]
pub struct Imported {
    pub added: usize,
    /// Recordings that could not be read, by folder name.
    pub skipped: Vec<(String, seatmate_session::Error)>,
}

impl Store {
    /// Adds finished recordings that the database does not know yet, and queues them for
    /// `model`. Safe to run in several processes at once.
    pub fn import(&self, recordings: &Path, model: &str) -> Result<Imported> {
        let mut imported = Imported::default();
        let entries = match fs::read_dir(recordings) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(imported),
            entries => entries?,
        };
        let known = self.meetings()?;
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if !entry.path().is_dir() || known.iter().any(|meeting| meeting.directory == name) {
                continue;
            }
            match read_meeting(&entry.path(), &name) {
                Ok(Some(meeting)) => {
                    self.save_meeting(&meeting)?;
                    self.enqueue(&meeting.id, model, false)?;
                    imported.added += 1;
                }
                Ok(None) => {}
                Err(error) => imported.skipped.push((name, error)),
            }
        }
        Ok(imported)
    }
}

/// `None` while the recording is still going on.
fn read_meeting(
    path: &Path,
    name: &str,
) -> std::result::Result<Option<Meeting>, seatmate_session::Error> {
    let recording = Recording::open(path)?;
    if !recording.is_closed()? {
        return Ok(None);
    }
    let ends = recording
        .segments()?
        .into_iter()
        .filter_map(|segment| segment.reader().ok().map(|reader| segment.at + reader.samples()));
    let duration = ends.max().unwrap_or(0) * 1000 / u64::from(SAMPLE_RATE);
    let recovered = |event: &Event| matches!(event, Event::Recovered { .. });
    Ok(Some(Meeting {
        id: recording.info.id.clone(),
        directory: name.into(),
        title: None,
        attendees: None,
        started_unix_ms: i64::try_from(recording.info.started_unix_ms).unwrap_or(i64::MAX),
        duration_ms: i64::try_from(duration).unwrap_or(i64::MAX),
        interrupted: recording.events()?.iter().any(recovered),
        consent: recording.info.consent,
    }))
}
