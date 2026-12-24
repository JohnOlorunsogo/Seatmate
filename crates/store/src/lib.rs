//! The database: meetings, transcripts, search and the queue of work.
//!
//! Recordings do not depend on it. Meetings can be rebuilt from the recordings folder, and
//! transcripts can be made again.

mod import;
mod jobs;
mod markdown;
mod notes;
mod settings;
mod transcripts;

use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, Row, params};

pub use import::Imported;
pub use jobs::{Job, JobState, MAX_ATTEMPTS};
pub use markdown::{clock, markdown};
pub use notes::Notes;
pub use settings::{Service, Settings, Writer};
pub use transcripts::{Hit, Speaker, Transcript, Utterance, Word};

const MIGRATIONS: &[&str] = &[
    include_str!("schema/1.sql"),
    include_str!("schema/2.sql"),
    include_str!("schema/3.sql"),
    include_str!("schema/4.sql"),
];

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("database: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("stored data is unreadable: {0}")]
    Data(#[from] serde_json::Error),
    #[error("the recordings folder: {0}")]
    Folder(#[from] std::io::Error),
    #[error("the meeting was deleted")]
    Deleted,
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
    /// Given by the user.
    pub title: Option<String>,
    /// Given by the user.
    pub attendees: Option<String>,
    pub started_unix_ms: i64,
    pub duration_ms: i64,
    /// The recorder was interrupted, so some of the meeting may be missing.
    pub interrupted: bool,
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
        // What a deleted meeting said is overwritten, not left behind in unused space.
        connection.pragma_update(None, "secure_delete", true)?;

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

    /// Adds a meeting, or updates what the recording says about it. Keeps what the
    /// user has entered.
    pub fn save_meeting(&self, meeting: &Meeting) -> Result<()> {
        self.connection.execute(
            "INSERT INTO meetings
                 (id, directory, title, started_unix_ms, duration_ms, interrupted, consent,
                  attendees)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT (id) DO UPDATE SET directory = ?2, duration_ms = ?5, interrupted = ?6",
            params![
                meeting.id,
                meeting.directory,
                meeting.title,
                meeting.started_unix_ms,
                meeting.duration_ms,
                meeting.interrupted,
                meeting.consent,
                meeting.attendees
            ],
        )?;
        Ok(())
    }

    /// Newest first.
    pub fn meetings(&self) -> Result<Vec<Meeting>> {
        let sql = format!("{MEETING} ORDER BY started_unix_ms DESC");
        let mut query = self.connection.prepare(&sql)?;
        let meetings = query.query_map([], meeting)?;
        Ok(meetings.collect::<rusqlite::Result<_>>()?)
    }

    pub fn meeting(&self, id: &str) -> Result<Option<Meeting>> {
        let sql = format!("{MEETING} WHERE id = ?1");
        Ok(self.connection.query_row(&sql, [id], meeting).optional()?)
    }

    /// `None` goes back to having no title.
    pub fn rename(&self, id: &str, title: Option<&str>) -> Result<()> {
        self.connection
            .execute("UPDATE meetings SET title = ?2 WHERE id = ?1", [Some(id), title])?;
        Ok(())
    }

    /// Who was there, for the minutes.
    pub fn set_attendees(&self, id: &str, names: Option<&str>) -> Result<()> {
        self.connection
            .execute("UPDATE meetings SET attendees = ?2 WHERE id = ?1", [Some(id), names])?;
        Ok(())
    }

    /// Forgets a meeting with its transcripts and work. Its recording has to be gone already, or
    /// the next import brings the meeting back.
    pub fn delete(&self, id: &str) -> Result<()> {
        self.connection.execute("DELETE FROM meetings WHERE id = ?1", [id])?;
        // The log still holds the old pages. If somebody is reading, a later one clears it.
        let _ = self.connection.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
        Ok(())
    }

    /// A number that differs from the last one if another connection changed the database.
    pub fn version(&self) -> Result<i64> {
        Ok(self.connection.pragma_query_value(None, "data_version", |row| row.get(0))?)
    }
}

const MEETING: &str =
    "SELECT id, directory, title, started_unix_ms, duration_ms, interrupted, consent, attendees
     FROM meetings";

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
        title: row.get(2)?,
        started_unix_ms: row.get(3)?,
        duration_ms: row.get(4)?,
        interrupted: row.get(5)?,
        consent: row.get(6)?,
        attendees: row.get(7)?,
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
            title: Some("Budget".into()),
            attendees: None,
            started_unix_ms: 5,
            duration_ms: 7,
            interrupted: true,
            consent: Some("everyone".into()),
        };
        store.save_meeting(&meeting).unwrap();
        // Importing the recording again must not lose the user's title.
        store.save_meeting(&Meeting { title: None, attendees: None, ..meeting.clone() }).unwrap();
        drop(store);
        assert_eq!(Store::open(&path).unwrap().meetings().unwrap(), [meeting]);
    }

    #[test]
    fn a_database_from_the_first_version_is_upgraded() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("seatmate.db");
        let old = Connection::open(&path).unwrap();
        old.execute_batch(MIGRATIONS[0]).unwrap();
        old.execute_batch("INSERT INTO meetings VALUES ('a', 'a', 5, 7, NULL)").unwrap();
        old.pragma_update(None, "user_version", 1).unwrap();
        drop(old);

        let store = Store::open(&path).unwrap();
        let watcher = Store::open(&path).unwrap();
        let before = watcher.version().unwrap();
        store.rename("a", Some("Budget")).unwrap();
        assert_ne!(watcher.version().unwrap(), before);
        let meeting = watcher.meeting("a").unwrap().unwrap();
        assert_eq!((meeting.title.as_deref(), meeting.interrupted), (Some("Budget"), false));
        assert_eq!((meeting.started_unix_ms, meeting.duration_ms), (5, 7));
        store.rename("a", None).unwrap();
        assert_eq!(watcher.meeting("a").unwrap().unwrap().title, None);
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
