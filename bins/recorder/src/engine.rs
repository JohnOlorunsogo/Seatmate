//! Keeps one track recording whatever its device does.
//!
//! Replacing a device is make-before-break: the new source opens in the background while the old
//! one keeps recording, and takes over once it delivers audio. All blocks carry host timestamps,
//! so the overlap is trimmed to the sample and a healthy swap loses nothing.
//!
//! The engine never sleeps or reads a clock. `tick` gets the time, so tests can run hours of
//! recording in seconds.

use std::sync::mpsc::{self, Receiver, TryRecvError};

use seatmate_capture::{BoxedSource, CaptureError};
use seatmate_session::{Event, SAMPLE_RATE};

use crate::OpenSource;
use crate::align::{Aligner, Chunk};
use crate::output::Output;

const SECOND: u64 = 1_000_000_000;
const HEALTH_CHECK: u64 = SECOND / 2;
/// A running device that delivers nothing for this long is broken.
const STALLED_AFTER: u64 = 2 * SECOND;
/// A replacement that delivers nothing for this long is given up on.
const REPLACEMENT_LIMIT: u64 = 5 * SECOND;
/// Digital silence for this long is suspicious. The promise is a warning within 10 seconds of
/// a check, so this leaves room for the check interval.
const SILENT_AFTER: u64 = 9 * SECOND;
const LONGEST_RETRY: u64 = 30 * SECOND;
const LONGEST_SILENCE_RETRY: u64 = 300 * SECOND;

/// Opens sources. The result may arrive much later: macOS blocks the call while it asks the user
/// for permission.
pub trait Opener: Send {
    fn begin(&mut self);
    fn poll(&mut self) -> Option<Result<BoxedSource, CaptureError>>;
}

/// Opens each source on its own thread, so a blocked call cannot hold up the track.
pub struct ThreadOpener {
    open: OpenSource,
    pending: Option<Receiver<Result<BoxedSource, CaptureError>>>,
}

impl ThreadOpener {
    pub fn new(open: OpenSource) -> Self {
        Self { open, pending: None }
    }
}

impl Opener for ThreadOpener {
    fn begin(&mut self) {
        let (send, receive) = mpsc::channel();
        let open = self.open.clone();
        // If nobody is waiting any more, the send fails and the source closes itself.
        std::thread::spawn(move || drop(send.send(open())));
        self.pending = Some(receive);
    }

    fn poll(&mut self) -> Option<Result<BoxedSource, CaptureError>> {
        let result = match self.pending.as_ref()?.try_recv() {
            Err(TryRecvError::Empty) => return None,
            Ok(result) => result,
            Err(TryRecvError::Disconnected) => {
                Err(CaptureError::Format("opening the device crashed".into()))
            }
        };
        self.pending = None;
        Some(result)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reason {
    Start,
    DeviceChanged,
    Stalled,
    Silent,
}

impl Reason {
    fn describe(self) -> &'static str {
        match self {
            Self::Start => "recorder was interrupted",
            Self::DeviceChanged => "device changed",
            Self::Stalled => "device stopped responding",
            Self::Silent => "reconnected after silence",
        }
    }
}

struct Running {
    source: BoxedSource,
    aligner: Aligner,
    since: u64,
    last_block: u64,
}

pub struct Engine {
    pub output: Output,
    opener: Box<dyn Opener>,
    /// Host time at position 0 of the timeline.
    origin: u64,
    current: Option<Running>,
    replacement: Option<Running>,
    opening: Option<Reason>,
    /// Why the current source replaced the one before.
    reason: Reason,
    /// The current source has not produced a chunk yet.
    just_switched: bool,
    failures: u32,
    retry_at: u64,
    next_check: u64,
    silent_since: Option<u64>,
    /// Any sound at all has arrived, so permissions and connections are in order.
    heard: bool,
    silence_retries: u32,
    silence_retry_at: u64,
    open_error: Option<String>,
    peak: f32,
    block: Vec<f32>,
    chunks: Vec<Chunk>,
}

impl Engine {
    pub fn new(output: Output, opener: Box<dyn Opener>, origin: u64) -> Self {
        Self {
            output,
            opener,
            origin,
            current: None,
            replacement: None,
            opening: None,
            reason: Reason::Start,
            just_switched: true,
            failures: 0,
            retry_at: 0,
            next_check: 0,
            silent_since: None,
            heard: false,
            silence_retries: 0,
            silence_retry_at: 0,
            open_error: None,
            peak: 0.0,
            block: Vec::new(),
            chunks: Vec::new(),
        }
    }

    pub fn is_live(&self) -> bool {
        self.current.is_some()
    }

    /// The loudest sample since the last call.
    pub fn take_peak(&mut self) -> f32 {
        std::mem::take(&mut self.peak)
    }

    /// What the user should know right now, if anything.
    pub fn warning(&self, now: u64) -> Option<String> {
        if let Some(error) = &self.output.error {
            return Some(error.clone());
        }
        if let Some(error) = &self.open_error {
            return Some(error.clone());
        }
        let current = self.current.as_ref()?;
        if now.saturating_sub(current.last_block) >= STALLED_AFTER {
            return Some("the audio device stopped responding, reconnecting".into());
        }
        let never_heard = !self.heard && self.is_silent(now);
        never_heard.then(|| "no sound is arriving, only complete silence".into())
    }

    /// Length of the current complete silence, if there was sound before. Most likely nobody is
    /// speaking: call apps play perfect silence during pauses.
    pub fn pause_ms(&self, now: u64) -> Option<u64> {
        let since = self.silent_since.filter(|_| self.heard && self.is_silent(now))?;
        Some(now.saturating_sub(since) / 1_000_000)
    }

    fn is_silent(&self, now: u64) -> bool {
        self.silent_since.is_some_and(|since| now.saturating_sub(since) >= SILENT_AFTER)
    }

    pub fn tick(&mut self, now: u64) {
        self.collect_opened(now);
        self.switch_if_ready(now);
        self.drain_current(now);
        if now >= self.next_check {
            self.next_check = now + HEALTH_CHECK;
            self.check_health(now);
        }
    }

    /// Saves everything captured so far. The engine records nothing after this.
    pub fn finish(&mut self, now: u64) {
        self.drain_current(now);
        self.flush_current();
        self.output.finish();
    }

    fn collect_opened(&mut self, now: u64) {
        let Some(result) = self.opener.poll() else { return };
        let reason = self.opening.take().unwrap_or(Reason::Start);
        let opened = result.map_err(anyhow::Error::from).and_then(|source| {
            let aligner = Aligner::new(source.sample_rate())?;
            Ok(Running { source, aligner, since: now, last_block: now })
        });
        match opened {
            Ok(running) => {
                self.reason = reason;
                self.open_error = None;
                self.replacement = Some(running);
            }
            Err(error) => self.failed(now, format!("{error:#}")),
        }
    }

    fn failed(&mut self, now: u64, message: String) {
        // Say nothing while the old source still works.
        if self.current.is_none() {
            self.open_error = Some(message);
        }
        self.retry_at = now + (SECOND << self.failures.min(5)).min(LONGEST_RETRY);
        self.failures += 1;
    }

    fn switch_if_ready(&mut self, now: u64) {
        let Some(replacement) = &mut self.replacement else { return };
        self.block.clear();
        let Some(host_ns) = replacement.source.read(&mut self.block) else {
            if now.saturating_sub(replacement.since) >= REPLACEMENT_LIMIT {
                retire(self.replacement.take());
                self.failed(now, "the audio device opened but delivers nothing".into());
            }
            return;
        };
        let first = std::mem::take(&mut self.block);
        // Everything the old source heard goes first.
        self.drain_current(now);
        self.flush_current();
        if self.current.is_some() && self.reason == Reason::DeviceChanged {
            let at = self.output.next();
            self.output.note(&Event::DeviceChanged { track: self.output.track(), at });
        }
        retire(self.current.take());
        self.current = self.replacement.take();
        self.just_switched = true;
        self.failures = 0;
        self.block = first;
        self.accept(now, host_ns);
    }

    fn drain_current(&mut self, now: u64) {
        loop {
            self.block.clear();
            let Some(running) = &mut self.current else { return };
            let Some(host_ns) = running.source.read(&mut self.block) else { return };
            self.accept(now, host_ns);
        }
    }

    /// Takes `self.block`, first heard at `host_ns`, from the current source.
    fn accept(&mut self, now: u64, host_ns: u64) {
        let Some(running) = &mut self.current else { return };
        running.last_block = now;
        let peak = self.block.iter().fold(0.0f32, |peak, sample| peak.max(sample.abs()));
        self.peak = self.peak.max(peak);
        if peak > 0.0 {
            self.heard = true;
            self.silent_since = None;
            self.silence_retries = 0;
            self.silence_retry_at = 0;
        } else {
            self.silent_since.get_or_insert(now);
        }
        // Audio from before the recording began does not belong in it.
        let Some(since_start) = host_ns.checked_sub(self.origin) else { return };
        let position = since_start as f64 * f64::from(SAMPLE_RATE) / SECOND as f64;
        if let Err(error) = running.aligner.push(position, &self.block, &mut self.chunks) {
            eprintln!("cannot align audio: {error:#}");
        }
        self.save_chunks();
    }

    fn flush_current(&mut self) {
        if let Some(running) = &mut self.current {
            if let Err(error) = running.aligner.flush(&mut self.chunks) {
                eprintln!("cannot align audio: {error:#}");
            }
            self.save_chunks();
        }
    }

    fn save_chunks(&mut self) {
        for chunk in self.chunks.drain(..) {
            let switched = std::mem::take(&mut self.just_switched);
            let reason = if switched { self.reason.describe() } else { "audio was not delivered" };
            self.output.place(&chunk, reason);
        }
    }

    fn check_health(&mut self, now: u64) {
        if self.opening.is_some() || self.replacement.is_some() {
            return;
        }
        let Some(current) = &self.current else {
            if now >= self.retry_at {
                self.reopen(self.reason);
            }
            return;
        };
        if self.silent_since.is_some() && !current.source.sound_expected() {
            self.silent_since = None;
        }
        let stalled = now.saturating_sub(current.last_block) >= STALLED_AFTER;
        if now >= self.retry_at && (stalled || current.source.is_stale()) {
            self.reopen(if stalled { Reason::Stalled } else { Reason::DeviceChanged });
        } else if self.is_silent(now) && now >= self.silence_retry_at {
            // True silence looks the same, so try again less and less often.
            let wait = (10 * SECOND) << self.silence_retries.min(5);
            self.silence_retry_at = now + wait.min(LONGEST_SILENCE_RETRY);
            self.silence_retries += 1;
            self.reopen(Reason::Silent);
        }
    }

    fn reopen(&mut self, reason: Reason) {
        self.opening = Some(reason);
        self.opener.begin();
    }
}

/// Closing a broken device can block, so it never happens on the track's own thread.
fn retire(running: Option<Running>) {
    if let Some(running) = running {
        std::thread::spawn(move || drop(running));
    }
}
