use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::{Durable, Error, TrackId};

/// Times named `at` are samples on the recording's shared 48 kHz timeline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    SegmentStarted {
        track: TrackId,
        segment: u32,
        at: u64,
        /// Clock readings taken together, to place the timeline in real time.
        host_ns: u64,
        unix_ms: u64,
    },
    /// Audio the computer never delivered. The track holds silence for this stretch.
    Gap {
        track: TrackId,
        at: u64,
        samples: u64,
        reason: String,
    },
    DeviceChanged {
        track: TrackId,
        at: u64,
    },
    Warning {
        at: u64,
        message: String,
    },
    /// The computer slept. The timeline does not advance during sleep.
    Slept {
        at: u64,
        seconds: u64,
    },
    /// The recording ended normally.
    Stopped {
        at: u64,
        reason: String,
    },
    /// The recording was interrupted and repaired later.
    Recovered {
        unix_ms: u64,
    },
    /// Written by a newer version.
    #[serde(other)]
    Unknown,
}

/// Appends events. Each one is on disk before `append` returns.
pub struct EventLog<W: Durable = File> {
    out: W,
    /// The last write failed and may have left half a line behind.
    torn: bool,
}

impl EventLog<File> {
    /// Opens the log for appending, cutting off a line that a crash left unfinished.
    pub fn open(path: &Path) -> Result<Self, Error> {
        let keep = match fs::read(path) {
            Ok(data) => parse(&data).intact_bytes as u64,
            Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
            Err(error) => return Err(error.into()),
        };
        let mut out = OpenOptions::new().create(true).append(true).open(path)?;
        if out.metadata()?.len() > keep {
            out.set_len(keep)?;
            out.sync()?;
        }
        Ok(Self::new(out))
    }
}

impl<W: Durable> EventLog<W> {
    pub fn new(out: W) -> Self {
        Self { out, torn: false }
    }

    pub fn append(&mut self, event: &Event) -> Result<(), Error> {
        let json = serde_json::to_string(event)?;
        // One write call, so a crash cannot mix two events.
        let start = if self.torn { "\n" } else { "" };
        let line = format!("{start}{:08x} {json}\n", crc32fast::hash(json.as_bytes()));
        self.torn = true;
        self.out.write_all(line.as_bytes())?;
        self.torn = false;
        self.out.sync()?;
        Ok(())
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct LogContents {
    pub events: Vec<Event>,
    /// Lines that failed their checksum but have good lines after them.
    pub damaged_lines: usize,
    intact_bytes: usize,
}

pub fn read_events(path: &Path) -> Result<LogContents, Error> {
    Ok(parse(&fs::read(path)?))
}

pub(crate) fn parse(data: &[u8]) -> LogContents {
    let mut contents = LogContents::default();
    let (mut end, mut bad) = (0, 0);
    for line in data.split_inclusive(|&byte| byte == b'\n') {
        end += line.len();
        if let Some(event) = parse_line(line) {
            contents.events.push(event);
            contents.damaged_lines += std::mem::take(&mut bad);
            contents.intact_bytes = end;
        } else {
            bad += 1;
        }
    }
    contents
}

fn parse_line(line: &[u8]) -> Option<Event> {
    let line = std::str::from_utf8(line.strip_suffix(b"\n")?).ok()?;
    let (crc, json) = line.split_once(' ')?;
    let intact = u32::from_str_radix(crc, 16).ok()? == crc32fast::hash(json.as_bytes());
    intact.then(|| serde_json::from_str(json).ok()).flatten()
}
