use std::collections::BTreeMap;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Write};
use std::ops::Range;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::reader::{audio_pages, layout};
use crate::{
    Durable, Error, Event, EventLog, FORMAT_VERSION, SegmentReader, SegmentWriter, TrackId,
    read_events,
};

const INFO_FILE: &str = "session.json";
const EVENTS_FILE: &str = "events.jsonl";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Info {
    pub format: u32,
    pub id: String,
    pub started_unix_ms: u64,
    /// Host clock at position 0 of the timeline. Only comparable within the same `boot_id`.
    pub started_host_ns: u64,
    pub boot_id: String,
    /// How the user answered the consent prompt.
    pub consent: Option<String>,
}

/// A segment and its place on the timeline.
#[derive(Debug, Clone, PartialEq)]
pub struct SegmentInfo {
    pub track: TrackId,
    pub segment: u32,
    pub at: u64,
    pub path: PathBuf,
}

/// A recording folder.
#[derive(Debug, Clone)]
pub struct Recording {
    dir: PathBuf,
    pub info: Info,
}

impl Recording {
    /// Creates the folder. The recording exists only once this returns.
    pub fn create(dir: &Path, info: Info) -> Result<Self, Error> {
        DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        let temporary = dir.join(format!("{INFO_FILE}.tmp"));
        let mut file = File::create(&temporary)?;
        file.write_all(&serde_json::to_vec_pretty(&info)?)?;
        file.sync()?;
        fs::rename(&temporary, dir.join(INFO_FILE))?;
        sync_dir(dir)?;
        if let Some(parent) = dir.parent() {
            sync_dir(parent)?;
        }
        Ok(Self { dir: dir.into(), info })
    }

    pub fn open(dir: &Path) -> Result<Self, Error> {
        let info: Info = serde_json::from_slice(&fs::read(dir.join(INFO_FILE))?)?;
        if info.format > FORMAT_VERSION {
            return Err(Error::TooNew(info.format));
        }
        Ok(Self { dir: dir.into(), info })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn event_log(&self) -> Result<EventLog, Error> {
        let log = EventLog::open(&self.dir.join(EVENTS_FILE))?;
        sync_dir(&self.dir)?;
        Ok(log)
    }

    pub fn events(&self) -> Result<Vec<Event>, Error> {
        match read_events(&self.dir.join(EVENTS_FILE)) {
            Ok(contents) => Ok(contents.events),
            Err(Error::Io(error)) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }

    /// Whether the recording was stopped, or repaired after an interruption, and nothing was
    /// recorded since.
    pub fn is_closed(&self) -> Result<bool, Error> {
        let events = self.events()?;
        let closed =
            |event: &Event| matches!(event, Event::Stopped { .. } | Event::Recovered { .. });
        let started = |event: &Event| matches!(event, Event::SegmentStarted { .. });
        let last_start = events.iter().rposition(started);
        Ok(events.iter().skip(last_start.map_or(0, |i| i + 1)).any(closed))
    }

    /// Starts the next segment of a track at `at` on the timeline.
    pub fn start_segment(
        &self,
        log: &mut EventLog,
        track: TrackId,
        at: u64,
        host_ns: u64,
        unix_ms: u64,
    ) -> Result<SegmentWriter<File>, Error> {
        let mut segment = 1;
        let (file, path) = loop {
            let path = self.segment_path(track, segment);
            // `create_new` can never overwrite audio, even if the event log was lost.
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => break (file, path),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => segment += 1,
                Err(error) => return Err(error.into()),
            }
        };
        let serial = crc32fast::hash(format!("{}/{}", self.info.id, path.display()).as_bytes());
        let writer = SegmentWriter::new(file, serial)?;
        sync_dir(&self.dir)?;
        log.append(&Event::SegmentStarted { track, segment, at, host_ns, unix_ms })?;
        Ok(writer)
    }

    /// Segments of all tracks, in timeline order.
    pub fn segments(&self) -> Result<Vec<SegmentInfo>, Error> {
        let mut found = BTreeMap::new();
        for event in self.events()? {
            if let Event::SegmentStarted { track, segment, at, .. } = event {
                let path = self.segment_path(track, segment);
                found.insert((at, track.name(), segment), SegmentInfo { track, segment, at, path });
            }
        }
        Ok(found.into_values().collect())
    }

    fn segment_path(&self, track: TrackId, segment: u32) -> PathBuf {
        self.dir.join(format!("{}-{segment:04}.opus", track.name()))
    }
}

/// New and renamed files survive a power cut only once their folder is flushed too.
fn sync_dir(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

#[derive(Debug, Default, PartialEq)]
pub struct RepairReport {
    /// The recording had not been stopped normally.
    pub was_interrupted: bool,
    /// Unreadable bytes removed from the ends of files.
    pub bytes_cut: u64,
    /// Damage inside a file. Left in place and played back as silence.
    pub damaged: Vec<(PathBuf, Range<usize>)>,
    /// Audio files that could not be read at all. Left in place.
    pub unreadable: Vec<PathBuf>,
    /// Where the readable audio of each track ends on the timeline.
    pub ends: BTreeMap<TrackId, u64>,
}

/// Makes an interrupted recording whole again. Safe to run twice, and on healthy recordings.
/// Must not run while the recording is still being written.
pub fn repair(dir: &Path, now_unix_ms: u64) -> Result<RepairReport, Error> {
    let recording = Recording::open(dir)?;
    let mut report = RepairReport::default();
    for segment in recording.segments()? {
        let data = match fs::read(&segment.path) {
            Ok(data) => data,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                report.unreadable.push(segment.path);
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        let Some(layout) = layout(&data) else {
            report.unreadable.push(segment.path);
            continue;
        };
        let end = layout.scan.pages.last().map_or(0, |page| page.bytes.end);
        if end < data.len() {
            let file = OpenOptions::new().write(true).open(&segment.path)?;
            file.set_len(end as u64)?;
            file.sync_all()?;
            report.bytes_cut += (data.len() - end) as u64;
        }
        let inside = layout.scan.damaged.iter().filter(|range| range.end < data.len());
        report.damaged.extend(inside.map(|range| (segment.path.clone(), range.clone())));
        if let Some(page) = audio_pages(&layout.scan).last() {
            let samples = page.granule.saturating_sub(layout.pre_skip);
            let end = report.ends.entry(segment.track).or_default();
            *end = (*end).max(segment.at + samples);
        }
    }

    report.was_interrupted = !recording.is_closed()?;
    if report.was_interrupted {
        recording.event_log()?.append(&Event::Recovered { unix_ms: now_unix_ms })?;
    }
    Ok(report)
}

impl RepairReport {
    /// End of the last readable audio on any track.
    pub fn samples(&self) -> u64 {
        self.ends.values().copied().max().unwrap_or(0)
    }
}

impl SegmentInfo {
    pub fn reader(&self) -> Result<SegmentReader, Error> {
        SegmentReader::open(&self.path)
    }
}
