//! One recording from start to stop, across recorder restarts.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use seatmate_capture::{KeepAwake, host_now_ns};
use seatmate_proto as proto;
use seatmate_session::{
    Event, FORMAT_VERSION, Info, Recording, RepairReport, SAMPLE_RATE, TrackId, repair,
};

use crate::output::{Output, SharedLog};
use crate::system::{awake_and_asleep_ns, boot_id, free_bytes, unix_ms};
use crate::track::Track;
use crate::{Config, OpenSource};

/// Stopping waits this long at most, whatever the disk is doing.
const STOP_LIMIT: Duration = Duration::from_secs(5);
/// After a longer interruption the meeting is probably over, so recording again would be a
/// surprise.
const RESUME_WITHIN_NS: u64 = 5 * 60 * 1_000_000_000;
/// Give up if a recording keeps crashing the recorder: this many new files within a minute.
const CRASH_LOOP_SEGMENTS: usize = 10;
const SHORTEST_SLEEP_NS: u64 = 2_000_000_000;

pub struct Session {
    recording: Recording,
    log: SharedLog,
    tracks: Vec<(TrackId, Track)>,
    pointer: PathBuf,
    warnings: Vec<String>,
    /// Difference between the clock that counts sleep and the one that does not.
    slept_ns: u64,
    _awake: Option<KeepAwake>,
}

impl Session {
    pub fn start(config: &Config, consent: Option<String>) -> anyhow::Result<Self> {
        fs::create_dir_all(&config.data_dir)?;
        let free = free_bytes(&config.data_dir)?;
        if free < config.disk.warn_below {
            bail!("not enough free disk space to record: {} MB left", free >> 20);
        }
        let id = uuid::Uuid::now_v7().to_string();
        let info = Info {
            format: FORMAT_VERSION,
            id: id.clone(),
            started_unix_ms: unix_ms(),
            started_host_ns: host_now_ns(),
            boot_id: boot_id()?,
            consent,
        };
        let recording = Recording::create(&config.data_dir.join("recordings").join(&id), info)
            .context("creating the recording")?;
        write_pointer(&pointer_path(config), recording.dir())?;
        Self::run(config, recording, &RepairReport::default())
    }

    /// Continues a recording that this recorder's previous life left open, if that makes sense.
    pub fn resume(config: &Config) -> anyhow::Result<Option<Self>> {
        let pointer = pointer_path(config);
        let directory = match fs::read_to_string(&pointer) {
            Ok(directory) => PathBuf::from(directory),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let prepared = Self::prepare_resume(&directory);
        if !matches!(prepared, Ok(Some(_))) {
            // Never try the same recording twice if it cannot be continued.
            remove_pointer(&pointer)?;
        }
        match prepared? {
            Some((recording, report)) => Self::run(config, recording, &report).map(Some),
            None => Ok(None),
        }
    }

    fn prepare_resume(directory: &Path) -> anyhow::Result<Option<(Recording, RepairReport)>> {
        let recording = Recording::open(directory).context("opening the interrupted recording")?;
        let now_ms = unix_ms();
        let recent_starts = recording
            .events()?
            .iter()
            .filter(|event| {
                matches!(event, Event::SegmentStarted { unix_ms, .. }
                    if now_ms.saturating_sub(*unix_ms) < 60_000)
            })
            .count();
        let report = repair(directory, now_ms).context("repairing the interrupted recording")?;
        eprintln!("repaired {}: {report:?}", directory.display());

        let same_boot = recording.info.boot_id == boot_id()?;
        let ended_ns = recording.info.started_host_ns
            + report.samples() * 1_000_000 / u64::from(SAMPLE_RATE / 1000);
        let recent = host_now_ns().saturating_sub(ended_ns) < RESUME_WITHIN_NS;
        let resume =
            report.was_interrupted && same_boot && recent && recent_starts < CRASH_LOOP_SEGMENTS;
        Ok(resume.then_some((recording, report)))
    }

    fn run(config: &Config, recording: Recording, before: &RepairReport) -> anyhow::Result<Self> {
        let log = Arc::new(Mutex::new(recording.event_log()?));
        let mut session = Self {
            recording,
            log,
            tracks: Vec::new(),
            pointer: pointer_path(config),
            warnings: Vec::new(),
            slept_ns: sleep_clock(),
            _awake: KeepAwake::new(),
        };
        for id in TrackId::ALL {
            let track = session.start_track(config, id, before.ends.get(&id).copied())?;
            session.tracks.push((id, track));
        }
        Ok(session)
    }

    fn start_track(
        &self,
        config: &Config,
        id: TrackId,
        resume_from: Option<u64>,
    ) -> anyhow::Result<Track> {
        let output = Output::new(self.recording.clone(), self.log.clone(), id, resume_from);
        Track::spawn(output, open_source(config, id), self.recording.info.started_host_ns)
    }

    /// Housekeeping, called about twice a second. Returns a reason if the recording has to end.
    pub fn check(&mut self, config: &Config) -> Option<String> {
        let slept = sleep_clock().saturating_sub(self.slept_ns);
        if slept > SHORTEST_SLEEP_NS {
            self.slept_ns += slept;
            self.note(&Event::Slept { at: self.now(), seconds: slept / 1_000_000_000 });
        }

        for i in 0..self.tracks.len() {
            let (id, track) = &self.tracks[i];
            if track.has_crashed() {
                let id = *id;
                self.note(&Event::Warning {
                    at: self.now(),
                    message: format!("the {} track crashed and was restarted", id.name()),
                });
                match self.start_track(config, id, None) {
                    Ok(track) => self.tracks[i].1 = track,
                    Err(error) => eprintln!("cannot restart the {} track: {error:#}", id.name()),
                }
            }
        }

        self.warnings.clear();
        match free_bytes(&config.data_dir) {
            Ok(free) if free < config.disk.stop_below => {
                return Some("the disk is almost full".into());
            }
            Ok(free) if free < config.disk.warn_below => {
                self.warnings.push(format!("the disk is filling up: {} MB left", free >> 20));
            }
            Ok(_) => {}
            Err(error) => eprintln!("cannot read free disk space: {error}"),
        }
        None
    }

    pub fn status(&self) -> proto::Recording {
        self.describe(self.tracks.iter().map(|(_, track)| track.status()).collect())
    }

    pub fn stop(mut self, reason: &str) -> proto::Recording {
        for (_, track) in &self.tracks {
            track.request_stop();
        }
        let deadline = Instant::now() + STOP_LIMIT;
        let tracks = std::mem::take(&mut self.tracks);
        let tracks = tracks.into_iter().map(|(_, track)| track.finish(deadline)).collect();
        self.note(&Event::Stopped { at: self.now(), reason: reason.into() });
        if let Err(error) = remove_pointer(&self.pointer) {
            eprintln!("cannot close the recording: {error}");
        }
        self.describe(tracks)
    }

    /// Current position on the timeline.
    fn now(&self) -> u64 {
        let elapsed = host_now_ns().saturating_sub(self.recording.info.started_host_ns);
        elapsed / 1000 * u64::from(SAMPLE_RATE / 1000) / 1000
    }

    fn describe(&self, tracks: Vec<proto::TrackStatus>) -> proto::Recording {
        proto::Recording {
            id: self.recording.info.id.clone(),
            directory: self.recording.dir().into(),
            started_unix_ms: self.recording.info.started_unix_ms,
            elapsed_ms: self.now() / u64::from(SAMPLE_RATE / 1000),
            warnings: self.warnings.clone(),
            tracks,
        }
    }

    fn note(&self, event: &Event) {
        let mut log = self.log.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(error) = log.append(event) {
            eprintln!("cannot write to the event log: {error}");
        }
    }
}

fn open_source(config: &Config, id: TrackId) -> OpenSource {
    match id {
        TrackId::Mic => config.mic.clone(),
        TrackId::System => config.system.clone(),
    }
}

fn sleep_clock() -> u64 {
    awake_and_asleep_ns().saturating_sub(host_now_ns())
}

/// Names the recording in progress, so that a restarted recorder can find it.
fn pointer_path(config: &Config) -> PathBuf {
    config.data_dir.join("run/recording")
}

fn write_pointer(pointer: &Path, recording: &Path) -> io::Result<()> {
    let folder = pointer.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(folder)?;
    let temporary = pointer.with_extension("tmp");
    let mut file = File::create(&temporary)?;
    file.write_all(recording.as_os_str().as_encoded_bytes())?;
    file.sync_all()?;
    fs::rename(&temporary, pointer)?;
    File::open(folder)?.sync_all()
}

fn remove_pointer(pointer: &Path) -> io::Result<()> {
    match fs::remove_file(pointer) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}
