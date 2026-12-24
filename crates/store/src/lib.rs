//! The database: meetings, transcripts, search and the queue of work.
//!
//! Recordings do not depend on it. Meetings can be rebuilt from the recordings folder, and
//! transcripts can be made again.

mod jobs;
mod transcripts;

use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, Row, params};

pub use jobs::{Job, JobState, MAX_ATTEMPTS};
pub use transcripts::{Hit, Speaker, Transcript, Utterance, Word};

const MIGRATIONS: &[&str] = &[include_str!("schema/1.sql")];

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("database: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("stored data is unreadable: {0}")]
    Data(#[from] serde_json::Error),
    #[error("the database was made by a newer version of Seatmate")]
    TooNew,
}

pub type Result<T> = std::result::Result<T, Error>;

pub struct Store {
    connection: Connection,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Meeting {
    pub id: String,
    /// Folder name inside the recordings folder.
    pub directory: String,
    pub started_unix_ms: i64,
    pub duration_ms: i64,
    pub consent: Option<String>,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        Self::prepare(Connection::open(path)?)
    }

    pub fn in_memory() -> Result<Self> {
        Self::prepare(Connection::open_in_memory()?)
    }

    fn prepare(mut connection: Connection) -> Result<Self> {
        connection.busy_timeout(Duration::from_secs(10))?;
        use_wal(&connection)?;
        connection.pragma_update(None, "synchronous", "FULL")?;
        // Without these two, macOS may keep a commit in the drive's cache and lose it with the
        // power. They are off by default.
        connection.pragma_update(None, "fullfsync", true)?;
        connection.pragma_update(None, "checkpoint_fullfsync", true)?;
        connection.pragma_update(None, "foreign_keys", true)?;

        // One transaction, so that two processes starting together cannot both migrate.
        let migration =
            connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let version: u32 = migration.pragma_query_value(None, "user_version", |row| row.get(0))?;
        let pending = MIGRATIONS.get(version as usize..).ok_or(Error::TooNew)?;
        for sql in pending {
            migration.execute_batch(sql)?;
        }
        if !pending.is_empty() {
            migration.pragma_update(None, "user_version", MIGRATIONS.len() as u32)?;
        }
        migration.commit()?;
        Ok(Self { connection })
    }

    /// Adds a meeting, or updates what the recording says about it.
    pub fn save_meeting(&self, meeting: &Meeting) -> Result<()> {
        self.connection.execute(
            "INSERT INTO meetings (id, directory, started_unix_ms, duration_ms, consent)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (id) DO UPDATE SET directory = ?2, duration_ms = ?4",
            params![
                meeting.id,
                meeting.directory,
                meeting.started_unix_ms,
                meeting.duration_ms,
                meeting.consent
            ],
        )?;
        Ok(())
    }

    /// Newest first.
    pub fn meetings(&self) -> Result<Vec<Meeting>> {
        let mut query = self.connection.prepare(
            "SELECT id, directory, started_unix_ms, duration_ms, consent FROM meetings
             ORDER BY started_unix_ms DESC",
        )?;
        let meetings = query.query_map([], meeting)?;
        Ok(meetings.collect::<rusqlite::Result<_>>()?)
    }

    pub fn meeting(&self, id: &str) -> Result<Option<Meeting>> {
        let sql = "SELECT id, directory, started_unix_ms, duration_ms, consent FROM meetings
                   WHERE id = ?1";
        Ok(self.connection.query_row(sql, [id], meeting).optional()?)
    }
}

/// SQLite does not wait for other processes during this one change, so it is tried again here.
fn use_wal(connection: &Connection) -> Result<()> {
    let mut tries = 0;
    loop {
        match connection.pragma_update(None, "journal_mode", "WAL") {
            Err(error)
                if error.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy)
                    && tries < 200 =>
            {
                tries += 1;
                std::thread::sleep(Duration::from_millis(20));
            }
            other => return Ok(other?),
        }
    }
}

fn meeting(row: &Row<'_>) -> rusqlite::Result<Meeting> {
    Ok(Meeting {
        id: row.get(0)?,
        directory: row.get(1)?,
        started_unix_ms: row.get(2)?,
        duration_ms: row.get(3)?,
        consent: row.get(4)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_survives_power_loss_settings_and_reopening() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("seatmate.db");
        let store = Store::open(&path).unwrap();
        let read = |name: &str| -> i64 {
            store.connection.pragma_query_value(None, name, |row| row.get(0)).unwrap()
        };
        assert_eq!(
            [read("synchronous"), read("fullfsync"), read("checkpoint_fullfsync")],
            [2, 1, 1]
        );
        let meeting = Meeting {
            id: "a".into(),
            directory: "a".into(),
            started_unix_ms: 5,
            duration_ms: 7,
            consent: Some("everyone".into()),
        };
        store.save_meeting(&meeting).unwrap();
        store.save_meeting(&meeting).unwrap();
        drop(store);
        assert_eq!(Store::open(&path).unwrap().meetings().unwrap(), [meeting]);
    }

    #[test]
    fn a_newer_database_is_left_alone() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("seatmate.db");
        Store::open(&path).unwrap().connection.pragma_update(None, "user_version", 99).unwrap();
        assert!(matches!(Store::open(&path), Err(Error::TooNew)));
    }

    #[test]
    fn processes_can_open_a_new_database_together() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("seatmate.db");
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| Store::open(&path).unwrap());
            }
        });
    }
}
