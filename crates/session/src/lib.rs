//! How a recording is stored on disk, and how it is recovered after a crash.
//!
//! ```text
//! recordings/<id>/
//!   session.json       written once, atomically, before any audio
//!   events.jsonl       append-only, one checksummed line per event
//!   mic-0001.opus      a new segment after every restart or device change
//!   system-0001.opus
//! ```
//!
//! Rules that make recovery simple:
//! - Nothing already on disk is rewritten. Repair only cuts off an unreadable tail.
//! - Audio reaches the disk once a second as a complete, checksummed Ogg page.
//! - A segment's start event is on disk before any of its audio, so audio always has a place
//!   on the timeline.

mod events;
mod mixer;
mod page;
mod reader;
mod recording;
mod writer;

use std::fs::File;
use std::io;

pub use events::{Event, EventLog, LogContents, read_events};
pub use mixer::Mixer;
pub use reader::SegmentReader;
pub use recording::{Info, Recording, RepairReport, SegmentInfo, repair};
pub use writer::SegmentWriter;

/// Every track is stored at this rate, on a timeline that starts when the recording does.
pub const SAMPLE_RATE: u32 = 48_000;
pub const FORMAT_VERSION: u32 = 1;

pub(crate) const FRAME_SAMPLES: usize = SAMPLE_RATE as usize / 50;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error("audio codec error: {0}")]
    Codec(#[from] opus::Error),
    #[error("invalid recording details: {0}")]
    Json(#[from] serde_json::Error),
    #[error("not a readable audio segment")]
    NotASegment,
    #[error("recording uses format {0}, this version reads up to {FORMAT_VERSION}")]
    TooNew(u32),
}

/// Storage that can promise data has physically reached the disk.
pub trait Durable: io::Write {
    fn sync(&mut self) -> io::Result<()>;
}

impl Durable for File {
    fn sync(&mut self) -> io::Result<()> {
        // On macOS this issues F_FULLFSYNC, which also empties the drive's own cache.
        self.sync_all()
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum TrackId {
    /// The user's microphone.
    Mic,
    /// Everyone else, taken from what the computer plays.
    System,
}

impl TrackId {
    pub const ALL: [Self; 2] = [Self::Mic, Self::System];

    pub fn name(self) -> &'static str {
        match self {
            Self::Mic => "mic",
            Self::System => "system",
        }
    }
}
