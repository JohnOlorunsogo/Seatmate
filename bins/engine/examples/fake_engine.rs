//! The engine with a pretend speech model, for the fault tests.
//!
//! `FAKE_PIECE_MS` slows it down. `FAKE_CRASH_LONGER_THAN` makes it die on every piece with
//! more samples than that, like a bug in a speech library would. `FAKE_LOG`
//! names a file that gets a line for every piece. `FAKE_PARENT` keeps it running until the
//! process with that id is gone.

use std::io::Write;
use std::time::Duration;

use seatmate_asr::{Transcriber, Word};
use seatmate_engine::{Config, run};

struct Fake {
    delay: Duration,
    crash_longer_than: Option<usize>,
}

impl Transcriber for Fake {
    /// Every piece gives words that depend on all of its audio.
    fn transcribe(&mut self, audio: &[f32]) -> anyhow::Result<Vec<Word>> {
        std::thread::sleep(self.delay);
        if let Some(path) = std::env::var_os("FAKE_LOG") {
            let mut log = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
            writeln!(log, "{}", audio.len())?;
        }
        if self.crash_longer_than.is_some_and(|limit| audio.len() > limit) {
            std::process::abort();
        }
        let sum = audio.iter().fold(0u32, |sum, sample| sum.rotate_left(5) ^ sample.to_bits());
        let word = |text, start: f32| Word { text, start, end: start + 0.3 };
        Ok(vec![word(format!("{sum:08x}"), 0.2), word(format!("{}.", audio.len()), 0.6)])
    }
}

fn number(name: &str) -> Option<usize> {
    std::env::var(name).ok()?.parse().ok()
}

fn main() -> anyhow::Result<()> {
    run(&Config {
        data_dir: seatmate_proto::data_dir()?,
        model: "fake".into(),
        load_model: Box::new(|_, _| {
            Ok(Box::new(Fake {
                delay: Duration::from_millis(number("FAKE_PIECE_MS").unwrap_or(0) as u64),
                crash_longer_than: number("FAKE_CRASH_LONGER_THAN"),
            }))
        }),
        until_idle: number("FAKE_PARENT").is_none(),
        // The tests use a server that wants no key.
        notes: Some(seatmate_engine::SharedKey::default()),
        parent: number("FAKE_PARENT").map(|id| id as u32),
    })
}
