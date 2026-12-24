//! Summaries and minutes, and the queue for writing them. What they contain is up to the crate
//! that writes them.

use rusqlite::{Connection, OptionalExtension, params};

use crate::{Error, JobState, MAX_ATTEMPTS, Result, Store};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notes {
    pub state: JobState,
    pub parts_done: u32,
    pub parts_total: u32,
    /// Why it failed, or what it is waiting for.
    pub error: Option<String>,
    /// JSON, from the last time it worked.
    pub content: Option<String>,
    pub model: Option<String>,
}

pub(crate) fn enqueue(connection: &Connection, meeting_id: &str) -> Result<()> {
    connection.execute(
        "INSERT INTO notes (meeting_id) VALUES (?1) ON CONFLICT (meeting_id) DO UPDATE
         SET state = 'queued', attempts = 0, not_before_unix_ms = 0, parts_done = 0,
             parts_total = 0, error = NULL
         WHERE state != 'running'",
        [meeting_id],
    )?;
    Ok(())
}

pub(crate) fn recover(connection: &Connection) -> Result<()> {
    connection.execute(
        "UPDATE notes SET state = 'failed', error = 'the engine crashed while writing them'
         WHERE state = 'running' AND attempts >= ?1",
        [MAX_ATTEMPTS],
    )?;
    connection.execute("UPDATE notes SET state = 'queued' WHERE state = 'running'", [])?;
    Ok(())
}

impl Store {
    pub fn notes(&self, meeting_id: &str) -> Result<Option<Notes>> {
        let sql = "SELECT state, parts_done, parts_total, error, content, model FROM notes
                   WHERE meeting_id = ?1";
        let notes = self.connection.query_row(sql, [meeting_id], |row| {
            Ok(Notes {
                state: row.get(0)?,
                parts_done: row.get(1)?,
                parts_total: row.get(2)?,
                error: row.get(3)?,
                content: row.get(4)?,
                model: row.get(5)?,
            })
        });
        Ok(notes.optional()?)
    }

    /// Asks for a summary and minutes. Existing ones stay until the new ones are finished.
    pub fn enqueue_notes(&self, meeting_id: &str) -> Result<()> {
        enqueue(&self.connection, meeting_id)
    }

    /// Takes the next meeting to write about, newest first. Returns its id and which try this is.
    pub fn next_notes(&self, now_unix_ms: i64) -> Result<Option<(String, u32)>> {
        let next = self.connection.query_row(
            "UPDATE notes SET state = 'running', attempts = attempts + 1, error = NULL
             WHERE meeting_id = (
                 SELECT meeting_id FROM notes JOIN meetings ON meetings.id = meeting_id
                 WHERE state = 'queued' AND not_before_unix_ms <= ?1
                 ORDER BY started_unix_ms DESC, meeting_id LIMIT 1
             ) RETURNING meeting_id, attempts",
            [now_unix_ms],
            |row| Ok((row.get(0)?, row.get(1)?)),
        );
        Ok(next.optional()?)
    }

    /// Whether a transcription is waiting, which matters more than notes.
    pub fn transcription_waits(&self, now_unix_ms: i64) -> Result<bool> {
        let sql = "SELECT EXISTS (
                       SELECT 1 FROM jobs WHERE state = 'queued' AND not_before_unix_ms <= ?1)";
        Ok(self.connection.query_row(sql, [now_unix_ms], |row| row.get(0))?)
    }

    pub fn notes_part(&self, meeting_id: &str, part: &str) -> Result<Option<String>> {
        let sql = "SELECT content FROM notes_parts WHERE meeting_id = ?1 AND part = ?2";
        Ok(self.connection.query_row(sql, [meeting_id, part], |row| row.get(0)).optional()?)
    }

    pub fn set_notes_progress(&self, meeting_id: &str, done: u32, total: u32) -> Result<()> {
        self.update_notes(
            meeting_id,
            "parts_done = ?2, parts_total = ?3",
            params![meeting_id, done, total],
        )
    }

    /// Like everything here that changes notes, fails with [`Error::Deleted`] if the meeting is
    /// gone or its notes are not wanted any more.
    pub fn save_notes_part(&self, meeting_id: &str, part: &str, content: &str) -> Result<()> {
        self.update_notes(meeting_id, "attempts = 1", [meeting_id])?;
        self.connection.execute(
            "INSERT OR REPLACE INTO notes_parts (meeting_id, part, content) VALUES (?1, ?2, ?3)",
            [meeting_id, part, content],
        )?;
        Ok(())
    }

    pub fn finish_notes(&self, meeting_id: &str, content: &str, model: &str) -> Result<()> {
        self.update_notes(
            meeting_id,
            "state = 'done', error = NULL, content = ?2, model = ?3",
            [meeting_id, content, model],
        )?;
        // Not needed any more. If this is lost in a crash, they are merely left over.
        self.connection.execute("DELETE FROM notes_parts WHERE meeting_id = ?1", [meeting_id])?;
        Ok(())
    }

    /// Puts the work back for later. With `forgive`, this try does not count.
    pub fn postpone_notes(
        &self,
        meeting_id: &str,
        reason: Option<&str>,
        until_unix_ms: i64,
        forgive: bool,
    ) -> Result<()> {
        self.update_notes(
            meeting_id,
            "state = 'queued', error = ?2, not_before_unix_ms = ?3, attempts = attempts - ?4",
            params![meeting_id, reason, until_unix_ms, forgive],
        )
    }

    pub fn fail_notes(&self, meeting_id: &str, error: &str) -> Result<()> {
        self.update_notes(meeting_id, "state = 'failed', error = ?2", [meeting_id, error])
    }

    fn update_notes(
        &self,
        meeting_id: &str,
        change: &str,
        values: impl rusqlite::Params,
    ) -> Result<()> {
        debug_assert!(!meeting_id.is_empty());
        // Not running any more means that the user has turned it off.
        let sql = format!("UPDATE notes SET {change} WHERE meeting_id = ?1 AND state = 'running'");
        match self.connection.execute(&sql, values)? {
            0 => Err(Error::Deleted),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Meeting, Service, Settings, Transcript, Writer};

    fn writer(automatic: bool) -> Settings {
        let (address, model) = ("http://localhost:1/v1".into(), "m".into());
        let writer = Writer { service: Service::Other, address, model, automatic };
        Settings { writer: Some(writer), ..Settings::default() }
    }

    /// Transcribes a meeting with these settings.
    fn transcribe(store: &mut Store, id: &str, started_unix_ms: i64) {
        let meeting = Meeting {
            id: id.into(),
            directory: id.into(),
            title: None,
            attendees: None,
            started_unix_ms,
            duration_ms: 0,
            interrupted: false,
            consent: None,
        };
        store.save_meeting(&meeting).unwrap();
        store.enqueue(id, "speech", false).unwrap();
        let job = store.next_job(0).unwrap().unwrap();
        let (meeting_id, model) = (id.into(), "speech".into());
        let transcript =
            Transcript { meeting_id, model, created_unix_ms: 0, utterances: Vec::new() };
        store.finish_job(&job, &transcript).unwrap();
    }

    #[test]
    fn notes_follow_a_transcript_only_if_the_user_wants_that() {
        let mut store = Store::in_memory().unwrap();
        transcribe(&mut store, "before", 1);
        store.save_settings(&writer(false)).unwrap();
        transcribe(&mut store, "by hand", 2);
        assert_eq!(store.next_notes(0).unwrap(), None);
        store.save_settings(&writer(true)).unwrap();
        transcribe(&mut store, "automatic", 3);
        assert_eq!(store.next_notes(0).unwrap(), Some(("automatic".into(), 1)));
        // Older meetings must not be sent anywhere just because a service was set up.
        assert_eq!(store.next_notes(0).unwrap(), None);
        store.enqueue_notes("before").unwrap();
        assert_eq!(store.next_notes(0).unwrap(), Some(("before".into(), 1)));
    }

    #[test]
    fn old_notes_stay_until_new_ones_are_ready() {
        let mut store = Store::in_memory().unwrap();
        store.save_settings(&writer(true)).unwrap();
        transcribe(&mut store, "a", 1);
        store.next_notes(0).unwrap().unwrap();
        store.save_notes_part("a", "1", "{}").unwrap();
        store.finish_notes("a", "first", "m").unwrap();
        assert_eq!(store.notes_part("a", "1").unwrap(), None);

        store.enqueue_notes("a").unwrap();
        store.next_notes(0).unwrap().unwrap();
        store.fail_notes("a", "no such model").unwrap();
        let notes = store.notes("a").unwrap().unwrap();
        assert_eq!((notes.state, notes.content.as_deref()), (JobState::Failed, Some("first")));
        assert_eq!(notes.error.as_deref(), Some("no such model"));

        // Turning the feature off keeps what is written and forgets what is waiting.
        store.enqueue_notes("a").unwrap();
        transcribe(&mut store, "b", 2);
        store.save_settings(&Settings::default()).unwrap();
        assert_eq!(store.notes("a").unwrap().unwrap().state, JobState::Done);
        assert_eq!(store.notes("b").unwrap(), None);
        store.save_settings(&writer(true)).unwrap();
        assert_eq!(store.next_notes(0).unwrap(), None);

        // Also in the middle of the work.
        store.enqueue_notes("a").unwrap();
        store.next_notes(0).unwrap().unwrap();
        store.save_settings(&Settings::default()).unwrap();
        assert!(matches!(store.finish_notes("a", "second", "m"), Err(Error::Deleted)));
        assert_eq!(store.notes("a").unwrap().unwrap().content.as_deref(), Some("first"));
    }

    #[test]
    fn waiting_is_forgiven_and_crashes_are_not() {
        let mut store = Store::in_memory().unwrap();
        store.save_settings(&writer(true)).unwrap();
        transcribe(&mut store, "a", 1);
        for now in 0..10 {
            assert_eq!(store.next_notes(now).unwrap(), Some(("a".into(), 1)));
            store.postpone_notes("a", Some("not reachable"), now + 1, true).unwrap();
            assert_eq!(store.next_notes(now).unwrap(), None, "it must wait first");
        }
        for _ in 0..MAX_ATTEMPTS {
            assert!(store.next_notes(99).unwrap().is_some());
            store.recover_jobs().unwrap();
        }
        assert_eq!(store.next_notes(99).unwrap(), None);
        assert_eq!(store.notes("a").unwrap().unwrap().state, JobState::Failed);
    }

    #[test]
    fn notes_of_a_deleted_meeting_are_refused() {
        let mut store = Store::in_memory().unwrap();
        store.save_settings(&writer(true)).unwrap();
        transcribe(&mut store, "a", 1);
        store.next_notes(0).unwrap().unwrap();
        store.save_notes_part("a", "1", "{}").unwrap();
        store.delete("a").unwrap();
        assert!(matches!(store.save_notes_part("a", "2", "{}"), Err(Error::Deleted)));
        assert!(matches!(store.finish_notes("a", "{}", "m"), Err(Error::Deleted)));
        assert_eq!(store.notes("a").unwrap(), None);
        assert_eq!(store.notes_part("a", "1").unwrap(), None);
    }
}
