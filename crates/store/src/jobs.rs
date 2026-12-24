//! Transcription jobs. Only one engine runs at a time, guarded by a lock file, so a job marked
//! as running when the engine starts was interrupted.

use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ValueRef};
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::{Error, Result, Store, Transcript, Word, notes, settings, transcripts};

/// Tries without any progress before a job is given up.
pub const MAX_ATTEMPTS: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobState {
    Queued,
    Running,
    Done,
    Failed,
}

impl FromSql for JobState {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        match value.as_str()? {
            "queued" => Ok(Self::Queued),
            "running" => Ok(Self::Running),
            "done" => Ok(Self::Done),
            "failed" => Ok(Self::Failed),
            _ => Err(FromSqlError::InvalidType),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub id: i64,
    pub meeting_id: String,
    pub model: String,
    pub state: JobState,
    pub attempts: u32,
    pub pieces_done: u32,
    pub pieces_total: u32,
    pub error: Option<String>,
}

const JOB: &str = "SELECT id, meeting_id, model, state, attempts,
    (SELECT count(*) FROM pieces WHERE job_id = jobs.id), pieces_total, error FROM jobs";

impl Store {
    /// Asks for a transcript. Asking again changes nothing, unless `again` is set, which also
    /// restarts jobs that are finished or were given up.
    pub fn enqueue(&self, meeting_id: &str, model: &str, again: bool) -> Result<()> {
        self.connection.execute(
            "INSERT INTO jobs (meeting_id, model) VALUES (?1, ?2) ON CONFLICT DO NOTHING",
            [meeting_id, model],
        )?;
        if again {
            self.connection.execute(
                "UPDATE jobs SET state = 'queued', attempts = 0, not_before_unix_ms = 0, error = NULL
                 WHERE meeting_id = ?1 AND model = ?2 AND state IN ('done', 'failed')",
                [meeting_id, model],
            )?;
        }
        Ok(())
    }

    pub fn jobs(&self) -> Result<Vec<Job>> {
        let mut query = self.connection.prepare(&format!("{JOB} ORDER BY id"))?;
        Ok(query.query_map([], job)?.collect::<rusqlite::Result<_>>()?)
    }

    /// Puts back jobs that a dead engine was working on. Call once, holding the engine lock.
    pub fn recover_jobs(&self) -> Result<()> {
        self.connection.execute(
            "UPDATE jobs SET state = 'failed',
                 error = 'the transcription engine crashed ' || attempts || ' times in a row'
             WHERE state = 'running' AND attempts >= ?1",
            [MAX_ATTEMPTS],
        )?;
        self.connection.execute("UPDATE jobs SET state = 'queued' WHERE state = 'running'", [])?;
        notes::recover(&self.connection)
    }

    /// Takes the next job, newest meeting first.
    pub fn next_job(&self, now_unix_ms: i64) -> Result<Option<Job>> {
        let id: Option<i64> = self
            .connection
            .query_row(
                "UPDATE jobs SET state = 'running', attempts = attempts + 1, error = NULL
                 WHERE id = (
                     SELECT jobs.id FROM jobs JOIN meetings ON meetings.id = meeting_id
                     WHERE state = 'queued' AND not_before_unix_ms <= ?1
                     ORDER BY started_unix_ms DESC, jobs.id LIMIT 1
                 ) RETURNING id",
                [now_unix_ms],
                |row| row.get(0),
            )
            .optional()?;
        let Some(id) = id else { return Ok(None) };
        Ok(Some(self.connection.query_row(&format!("{JOB} WHERE id = ?1"), [id], job)?))
    }

    /// Fails with [`Error::Deleted`] if the meeting is gone.
    pub fn set_piece_count(&self, job: &Job, total: u32) -> Result<()> {
        update(&self.connection, job, &format!("pieces_total = {total}"))
    }

    /// The words of a piece finished earlier, if any.
    pub fn piece(&self, job: i64, piece: &str) -> Result<Option<Vec<Word>>> {
        let sql = "SELECT words FROM pieces WHERE job_id = ?1 AND piece = ?2";
        let words: Option<String> =
            self.connection.query_row(sql, params![job, piece], |row| row.get(0)).optional()?;
        Ok(words.map(|words| serde_json::from_str(&words)).transpose()?)
    }

    /// Fails with [`Error::Deleted`] if the meeting is gone.
    pub fn save_piece(&mut self, job: &Job, piece: &str, words: &[Word]) -> Result<()> {
        let words = serde_json::to_string(words)?;
        let change = self.connection.transaction()?;
        update(&change, job, "attempts = 1")?;
        change.execute(
            "INSERT OR REPLACE INTO pieces (job_id, piece, words) VALUES (?1, ?2, ?3)",
            params![job.id, piece, words],
        )?;
        change.commit()?;
        Ok(())
    }

    /// Saves the transcript, closes the job and asks for notes if the user wants them, all
    /// together. Fails with [`Error::Deleted`] if the
    /// meeting is gone.
    pub fn finish_job(&mut self, job: &Job, transcript: &Transcript) -> Result<()> {
        let change = self.connection.transaction()?;
        update(&change, job, "state = 'done', error = NULL")?;
        transcripts::insert(&change, transcript)?;
        change.execute("DELETE FROM pieces WHERE job_id = ?1", [job.id])?;
        if settings::read(&change)?.writer.is_some_and(|writer| writer.automatic) {
            notes::enqueue(&change, &job.meeting_id)?;
        }
        change.commit()?;
        Ok(())
    }

    /// Records an error. The job is tried again later unless `permanent` or out of attempts.
    pub fn fail_job(
        &self,
        job: &Job,
        error: &str,
        permanent: bool,
        now_unix_ms: i64,
    ) -> Result<()> {
        let give_up = permanent || job.attempts >= MAX_ATTEMPTS;
        let wait_ms = 5_000 << (2 * job.attempts.min(5));
        self.connection.execute(
            "UPDATE jobs SET state = ?2, error = ?3, not_before_unix_ms = ?4
             WHERE id = ?1 AND meeting_id = ?5",
            params![
                job.id,
                if give_up { "failed" } else { "queued" },
                error,
                now_unix_ms + wait_ms,
                job.meeting_id
            ],
        )?;
        Ok(())
    }
}

/// Changes a job, unless its meeting was deleted meanwhile. The id alone does not tell: SQLite
/// gives the id of a deleted job to a new one.
fn update(connection: &Connection, job: &Job, change: &str) -> Result<()> {
    let sql = format!("UPDATE jobs SET {change} WHERE id = ?1 AND meeting_id = ?2");
    match connection.execute(&sql, params![job.id, job.meeting_id])? {
        0 => Err(Error::Deleted),
        _ => Ok(()),
    }
}

fn job(row: &Row<'_>) -> rusqlite::Result<Job> {
    Ok(Job {
        id: row.get(0)?,
        meeting_id: row.get(1)?,
        model: row.get(2)?,
        state: row.get(3)?,
        attempts: row.get(4)?,
        pieces_done: row.get(5)?,
        pieces_total: row.get(6)?,
        error: row.get(7)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Meeting;

    fn store_with(meetings: &[&str]) -> Store {
        let store = Store::in_memory().unwrap();
        for (i, id) in meetings.iter().enumerate() {
            store
                .save_meeting(&Meeting {
                    id: (*id).into(),
                    directory: (*id).into(),
                    title: None,
                    attendees: None,
                    started_unix_ms: i as i64,
                    duration_ms: 0,
                    interrupted: false,
                    consent: None,
                })
                .unwrap();
            store.enqueue(id, "m", false).unwrap();
        }
        store
    }

    fn transcript(meeting: &str) -> Transcript {
        Transcript {
            meeting_id: meeting.into(),
            model: "m".into(),
            created_unix_ms: 1,
            utterances: vec![],
        }
    }

    #[test]
    fn each_job_runs_once_newest_first() {
        let mut store = store_with(&["old", "new"]);
        store.enqueue("new", "m", false).unwrap();
        let first = store.next_job(0).unwrap().unwrap();
        assert_eq!((first.meeting_id.as_str(), first.state), ("new", JobState::Running));
        let second = store.next_job(0).unwrap().unwrap();
        assert_eq!(second.meeting_id, "old");
        assert_eq!(store.next_job(0).unwrap(), None);
        store.finish_job(&first, &transcript("new")).unwrap();
        store.enqueue("new", "m", false).unwrap();
        assert_eq!(store.next_job(0).unwrap(), None);
        store.enqueue("new", "m", true).unwrap();
        assert!(store.next_job(0).unwrap().is_some());
    }

    #[test]
    fn a_job_that_keeps_crashing_the_engine_is_parked() {
        let store = store_with(&["a"]);
        for _ in 0..MAX_ATTEMPTS {
            assert!(store.next_job(0).unwrap().is_some());
            store.recover_jobs().unwrap();
        }
        assert_eq!(store.next_job(0).unwrap(), None);
        let job = &store.jobs().unwrap()[0];
        assert_eq!(job.state, JobState::Failed);
        assert!(job.error.as_ref().unwrap().contains("crashed 3 times"));
    }

    #[test]
    fn a_crash_after_progress_keeps_the_finished_pieces_and_is_not_held_against_the_job() {
        let mut store = store_with(&["a"]);
        let word = Word { text: "hello".into(), start_ms: 1, end_ms: 2 };
        for i in 0..10 {
            let job = store.next_job(0).unwrap().unwrap();
            assert_eq!(job.pieces_done, i);
            store.save_piece(&job, &format!("mic-{i}"), std::slice::from_ref(&word)).unwrap();
            store.recover_jobs().unwrap();
        }
        let job = store.next_job(0).unwrap().unwrap();
        assert_eq!(store.piece(job.id, "mic-3").unwrap(), Some(vec![word]));
        assert_eq!(store.piece(job.id, "mic-10").unwrap(), None);
        store.finish_job(&job, &transcript("a")).unwrap();
        assert_eq!(store.jobs().unwrap()[0].pieces_done, 0);
    }

    #[test]
    fn work_on_a_deleted_meeting_never_reaches_another_one() {
        let mut store = store_with(&["old"]);
        let old = store.next_job(0).unwrap().unwrap();
        let word = Word { text: "secret".into(), start_ms: 1, end_ms: 2 };
        store.save_piece(&old, "mic-0", std::slice::from_ref(&word)).unwrap();
        store.delete("old").unwrap();
        store
            .save_meeting(&Meeting {
                id: "new".into(),
                directory: "new".into(),
                title: None,
                attendees: None,
                started_unix_ms: 9,
                duration_ms: 0,
                interrupted: false,
                consent: None,
            })
            .unwrap();
        store.enqueue("new", "m", false).unwrap();
        let before = store.jobs().unwrap();
        assert_eq!(before[0].id, old.id, "SQLite uses the id again, which this test is about");

        assert!(matches!(store.save_piece(&old, "mic-0", &[word]), Err(Error::Deleted)));
        assert!(matches!(store.set_piece_count(&old, 7), Err(Error::Deleted)));
        assert!(matches!(store.finish_job(&old, &transcript("old")), Err(Error::Deleted)));
        store.fail_job(&old, "too late", true, 0).unwrap();
        assert_eq!(store.jobs().unwrap(), before);
        assert_eq!(store.piece(before[0].id, "mic-0").unwrap(), None);
    }

    #[test]
    fn errors_are_retried_later_and_then_given_up() {
        let store = store_with(&["a"]);
        let mut now = 0;
        for attempt in 1..=MAX_ATTEMPTS {
            let job = store.next_job(now).unwrap().unwrap();
            assert_eq!(job.attempts, attempt);
            store.fail_job(&job, "disk error", false, now).unwrap();
            assert_eq!(store.next_job(now + 1).unwrap(), None, "it must wait first");
            now += 3_600_000;
        }
        assert_eq!(store.next_job(now).unwrap(), None);
        assert_eq!(store.jobs().unwrap()[0].error.as_deref(), Some("disk error"));
    }
}
