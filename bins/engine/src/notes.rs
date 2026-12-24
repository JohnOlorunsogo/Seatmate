//! Has summaries and minutes written, whenever there is nothing to transcribe.

use std::io::{BufRead, BufReader, Read};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::Context;
use seatmate_notes::{Client, Desk, Error, Key};
use seatmate_store::{MAX_ATTEMPTS, Store, Writer};

use crate::now_ms;

/// LM Studio or Ollama may be started at any time.
const RETRY_UNREACHABLE: Duration = Duration::from_secs(20);
const RETRY_BUSY: Duration = Duration::from_secs(60);

/// The key for the language model. The app hands it over and may replace it at any time.
pub type SharedKey = Arc<Mutex<Option<Key>>>;

/// Reads one key, or `null`, per line. Waits for the first and keeps following the others.
pub fn follow_key(input: impl Read + Send + 'static) -> anyhow::Result<SharedKey> {
    let mut lines = BufReader::new(input).lines();
    let first = lines.next().context("no key on the standard input")??;
    // The error could quote the key.
    let parse = |line: &str| serde_json::from_str(line).map_err(|_| anyhow::anyhow!("bad key"));
    let key = Arc::new(Mutex::new(parse(&first)?));
    let shared = Arc::clone(&key);
    std::thread::spawn(move || {
        for new in lines.map_while(Result::ok).filter_map(|line| parse(&line).ok()) {
            *shared.lock().unwrap_or_else(PoisonError::into_inner) = new;
        }
    });
    Ok(key)
}

/// Writes about the next meeting that is waiting. Returns false if there is none.
pub fn write_next(store: &Store, key: &SharedKey, gone: &dyn Fn() -> bool) -> anyhow::Result<bool> {
    let Some(writer) = store.settings()?.writer else { return Ok(false) };
    let Some((id, attempt)) = store.next_notes(now_ms())? else { return Ok(false) };
    let desk = Work { store, id: &id, writer: &writer, gone };
    let result = match write(&desk, key) {
        Ok(Some(notes)) => store.finish_notes(&id, &serde_json::to_string(&notes)?, &writer.model),
        Ok(None) => store.postpone_notes(&id, None, now_ms(), true),
        Err(error) => match error.downcast_ref::<Error>() {
            Some(Error::Unreachable(_)) => {
                store.postpone_notes(&id, Some(&error.to_string()), after(RETRY_UNREACHABLE), true)
            }
            Some(Error::Busy(_) | Error::Unreadable) if attempt < MAX_ATTEMPTS => store
                .postpone_notes(&id, Some(&error.to_string()), after(RETRY_BUSY * attempt), false),
            Some(_) => store.fail_notes(&id, &error.to_string()),
            None => match error.downcast::<seatmate_store::Error>() {
                Ok(error) => Err(error),
                Err(error) => store.fail_notes(&id, &format!("{error:#}")),
            },
        },
    };
    match result {
        // The meeting was deleted or the user changed their mind.
        Err(seatmate_store::Error::Deleted) => Ok(true),
        result => Ok(result.map(|()| true)?),
    }
}

fn write(desk: &Work<'_>, key: &SharedKey) -> anyhow::Result<Option<seatmate_notes::Notes>> {
    let Some(transcript) = desk.store.transcript(desk.id)? else {
        anyhow::bail!("there is no transcript");
    };
    let key = key.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let mut client = Client::new(desk.writer, key.as_ref())?;
    client.prepare()?;
    seatmate_notes::write(&client, &transcript.utterances, desk)
}

fn after(wait: Duration) -> i64 {
    now_ms() + wait.as_millis() as i64
}

struct Work<'a> {
    store: &'a Store,
    id: &'a str,
    writer: &'a Writer,
    gone: &'a dyn Fn() -> bool,
}

impl Work<'_> {
    /// Another model starts from the beginning.
    fn part(&self, name: &str) -> String {
        format!("{} {name}", self.writer.model)
    }
}

impl Desk for Work<'_> {
    fn saved(&self, name: &str) -> anyhow::Result<Option<String>> {
        Ok(self.store.notes_part(self.id, &self.part(name))?)
    }

    fn save(&self, name: &str, answer: &str) -> anyhow::Result<()> {
        Ok(self.store.save_notes_part(self.id, &self.part(name), answer)?)
    }

    fn progress(&self, done: usize, total: usize) -> anyhow::Result<()> {
        Ok(self.store.set_notes_progress(self.id, done as u32, total as u32)?)
    }

    fn interrupted(&self) -> anyhow::Result<bool> {
        // Nothing more may go to a service that the user has just turned off.
        let changed = self.store.settings()?.writer.as_ref() != Some(self.writer);
        Ok(changed || (self.gone)() || self.store.transcription_waits(now_ms())?)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    #[test]
    fn the_key_can_be_replaced_while_running() {
        let (read, mut write) = std::io::pipe().unwrap();
        writeln!(write, "null").unwrap();
        let key = follow_key(read).unwrap();
        let secret = || key.lock().unwrap().as_ref().map(|key| key.secret.clone());
        assert_eq!(secret(), None);
        writeln!(write, "nonsense").unwrap();
        writeln!(write, r#"{{"origin": "http://localhost:1", "secret": "test"}}"#).unwrap();
        while secret().is_none() {
            std::thread::sleep(Duration::from_millis(5));
        }
        // The app is gone. What was started can still be finished.
        drop(write);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(secret().as_deref(), Some("test"));
    }
}
