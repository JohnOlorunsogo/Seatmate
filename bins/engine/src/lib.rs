//! Turns finished recordings into transcripts. Runs as its own process, so that a crash inside
//! a speech library takes nothing else down.

mod assemble;
mod fillers;
mod notes;

use std::fs::{self, File};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Context;
use seatmate_asr::{RATE, Runtime, SpeechDetector, Transcriber, remove_echo, split};
use seatmate_session::Recording;
use seatmate_store::{Job, Store, Transcript, Word};

pub use assemble::assemble;
pub use notes::{SharedKey, follow_key};

const IDLE_WAIT: Duration = Duration::from_secs(2);

pub type LoadModel = Box<dyn Fn(&Runtime, &str) -> anyhow::Result<Box<dyn Transcriber>>>;

pub struct Config {
    pub data_dir: PathBuf,
    /// Used for new meetings.
    pub model: String,
    pub load_model: LoadModel,
    /// Return when there is nothing left to do now, instead of waiting for more.
    pub until_idle: bool,
    /// Return once this process is no longer the parent, after the job in progress.
    pub parent: Option<u32>,
    /// Also write summaries and minutes. Holds the key, if one is needed.
    pub notes: Option<SharedKey>,
}

#[derive(Debug, thiserror::Error)]
#[error("another engine is already running")]
pub struct AlreadyRunning;

pub fn run(config: &Config) -> anyhow::Result<()> {
    let run_dir = config.data_dir.join("run");
    fs::create_dir_all(&run_dir)?;
    let lock = File::create(run_dir.join("engine.lock"))?;
    // SAFETY: `lock` is an open file descriptor for the whole call.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(AlreadyRunning.into());
    }
    // Calls and recordings come first when the computer is busy.
    // SAFETY: plain system call without pointers.
    unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, 10) };

    let mut store = Store::open(&config.data_dir.join("seatmate.db"))?;
    // Holding the lock means no other engine is working on these.
    store.recover_jobs()?;
    let runtime = Runtime::new()?;
    let mut loaded: Option<(String, Box<dyn Transcriber>)> = None;
    let gone = || config.parent.is_some_and(|id| std::os::unix::process::parent_id() != id);
    loop {
        if gone() {
            return Ok(());
        }
        for (name, error) in
            store.import(&config.data_dir.join("recordings"), &config.model)?.skipped
        {
            eprintln!("skipped the recording {name}: {error}");
        }
        let Some(job) = store.next_job(now_ms())? else {
            // A loaded model takes gigabytes of memory.
            loaded = None;
            if let Some(key) = &config.notes
                && notes::write_next(&store, key, &gone)?
            {
                continue;
            }
            if config.until_idle {
                return Ok(());
            }
            std::thread::sleep(IDLE_WAIT);
            continue;
        };
        if loaded.as_ref().is_none_or(|(id, _)| *id != job.model) {
            // Free the old model before loading the next.
            loaded = None;
            match (config.load_model)(&runtime, &job.model) {
                Ok(model) => loaded = Some((job.model.clone(), model)),
                Err(error) => {
                    store.fail_job(&job, &format!("{error:#}"), true, now_ms())?;
                    continue;
                }
            }
        }
        let Some((_, model)) = &mut loaded else { continue };
        match transcribe(&mut store, &job, &config.data_dir, &runtime, model.as_mut()) {
            Ok(transcript) => match store.finish_job(&job, &transcript) {
                Err(seatmate_store::Error::Deleted) => {}
                saved => saved?,
            },
            // If the meeting was deleted meanwhile, there is no job left to change.
            Err(error) => store.fail_job(&job, &format!("{error:#}"), false, now_ms())?,
        }
    }
}

fn transcribe(
    store: &mut Store,
    job: &Job,
    data_dir: &Path,
    runtime: &Runtime,
    model: &mut dyn Transcriber,
) -> anyhow::Result<Transcript> {
    let meeting = store.meeting(&job.meeting_id)?.context("the meeting is gone")?;
    let recording = Recording::open(&data_dir.join("recordings").join(&meeting.directory))
        .context("opening the recording")?;
    let (mut tracks, warnings) = seatmate_asr::load(&recording)?;
    for warning in warnings {
        eprintln!("{}: {warning}", meeting.id);
    }
    remove_echo(&mut tracks.mic, &tracks.system)?;

    let mut detector = SpeechDetector::new(runtime)?;
    let mut pieces = Vec::new();
    for (name, audio) in [("mic", &tracks.mic), ("system", &tracks.system)] {
        let found = split(&detector.listen(audio)?, audio.len());
        pieces.extend(found.into_iter().map(|piece| (name, audio, piece)));
    }
    store.set_piece_count(job, u32::try_from(pieces.len())?)?;

    let (mut me, mut others) = (Vec::new(), Vec::new());
    for (name, audio, piece) in pieces {
        // The place is part of the name, so work saved by a version that cuts differently is
        // never mixed in.
        let key = format!("{name}-{}-{}", piece.start, piece.end);
        let words = match store.piece(job.id, &key)? {
            Some(words) => words,
            None => {
                let samples: Vec<f32> =
                    audio[piece.clone()].iter().map(|s| f32::from(*s) / 32_768.0).collect();
                let words = place(model.transcribe(&samples)?, &piece);
                store.save_piece(job, &key, &words)?;
                words
            }
        };
        if name == "mic" { &mut me } else { &mut others }.extend(words);
    }
    let mut utterances = assemble(me, others);
    let settings = store.settings()?;
    if settings.remove_fillers {
        fillers::remove(&mut utterances, &settings);
    }
    Ok(Transcript {
        meeting_id: job.meeting_id.clone(),
        model: job.model.clone(),
        created_unix_ms: now_ms(),
        utterances,
    })
}

/// Moves words from their piece to their place in the meeting.
fn place(words: Vec<seatmate_asr::Word>, piece: &seatmate_asr::Piece) -> Vec<Word> {
    let at = |seconds: f32| {
        let sample = piece.start + (seconds.max(0.0) * RATE as f32) as usize;
        (sample.min(piece.end) * 1000 / RATE) as i64
    };
    let place = |word: seatmate_asr::Word| Word {
        start_ms: at(word.start),
        end_ms: at(word.end.max(word.start)),
        text: word.text,
    };
    words.into_iter().map(place).collect()
}

fn now_ms() -> i64 {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
}
