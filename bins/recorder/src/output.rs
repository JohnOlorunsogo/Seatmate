//! Writes one track to disk and keeps it honest: every sample goes to its place on the
//! timeline, and every stretch that is missing is recorded as missing.

use std::fs::File;
use std::sync::{Arc, Mutex, PoisonError};

use seatmate_session::{Event, EventLog, Recording, SAMPLE_RATE, SegmentWriter, TrackId};

use crate::align::Chunk;
use crate::system::unix_ms;

const SECOND: u64 = SAMPLE_RATE as u64;
/// Longer gaps start a new file instead of filling this one with silence.
const LONGEST_FILL: u64 = 5 * SECOND;
/// Wait this much audio before trying again after a disk error.
const RETRY_AFTER: u64 = 2 * SECOND;
/// Differences this small are rounding, not missing audio.
const ROUNDING: u64 = 2;

pub type SharedLog = Arc<Mutex<EventLog>>;

pub struct Output {
    recording: Recording,
    log: SharedLog,
    track: TrackId,
    writer: Option<SegmentWriter<File>>,
    /// Where the next sample belongs. `None` until the track has any audio.
    next: Option<u64>,
    retry_at: u64,
    pub written: u64,
    pub missing: u64,
    pub gaps: u32,
    pub error: Option<String>,
}

impl Output {
    /// `resume_from` is where the track ended before the recorder was interrupted.
    pub fn new(
        recording: Recording,
        log: SharedLog,
        track: TrackId,
        resume_from: Option<u64>,
    ) -> Self {
        Self {
            recording,
            log,
            track,
            writer: None,
            next: resume_from,
            retry_at: 0,
            written: 0,
            missing: 0,
            gaps: 0,
            error: None,
        }
    }

    pub fn place(&mut self, chunk: &Chunk, gap_reason: &str) {
        let next = self.next.unwrap_or(chunk.at);
        // A replacement device overlaps the old one for a moment. Keep what came first.
        let already = usize::try_from(next.saturating_sub(chunk.at)).unwrap_or(usize::MAX);
        let Some(samples) = chunk.samples.get(already..).filter(|rest| !rest.is_empty()) else {
            return;
        };
        let at = chunk.at.max(next);
        if self.writer.is_none() && at < self.retry_at {
            return;
        }
        match self.write(at, at - next, samples, gap_reason) {
            Ok(()) => self.error = None,
            Err(error) => {
                eprintln!("{}: cannot save audio: {error}", self.track.name());
                self.error = Some(format!("cannot save audio: {error}"));
                self.writer = None;
                self.retry_at = at + RETRY_AFTER;
                // The unsaved stretch shows up as a gap once writing works again.
                self.next.get_or_insert(at);
            }
        }
    }

    fn write(
        &mut self,
        at: u64,
        gap: u64,
        samples: &[f32],
        reason: &str,
    ) -> Result<(), seatmate_session::Error> {
        if gap > LONGEST_FILL
            && let Some(writer) = self.writer.take()
        {
            writer.finish()?;
        }
        let writer = match &mut self.writer {
            Some(writer) => {
                static SILENCE: [f32; 4800] = [0.0; 4800];
                let mut left = gap;
                while left > 0 {
                    let part = left.min(SILENCE.len() as u64);
                    writer.push(&SILENCE[..part as usize])?;
                    left -= part;
                }
                writer
            }
            none => {
                let host_ns =
                    self.recording.info.started_host_ns + at * 1_000_000 / (SECOND / 1000);
                let mut log = self.log.lock().unwrap_or_else(PoisonError::into_inner);
                let track = self.track;
                none.insert(self.recording.start_segment(
                    &mut log,
                    track,
                    at,
                    host_ns,
                    unix_ms(),
                )?)
            }
        };
        writer.push(samples)?;
        self.written += samples.len() as u64;
        self.next = Some(at + samples.len() as u64);
        if gap > ROUNDING {
            self.missing += gap;
            self.gaps += 1;
            self.note(&Event::Gap {
                track: self.track,
                at: at - gap,
                samples: gap,
                reason: reason.into(),
            });
        }
        Ok(())
    }

    /// Logs something worth knowing. Failing to log must never stop the audio.
    pub fn note(&self, event: &Event) {
        let mut log = self.log.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(error) = log.append(event) {
            eprintln!("{}: cannot write to the event log: {error}", self.track.name());
        }
    }

    pub fn track(&self) -> TrackId {
        self.track
    }

    pub fn next(&self) -> u64 {
        self.next.unwrap_or(0)
    }

    pub fn finish(&mut self) {
        if let Some(writer) = self.writer.take()
            && let Err(error) = writer.finish()
        {
            self.error = Some(format!("cannot finish the audio file: {error}"));
        }
    }
}
