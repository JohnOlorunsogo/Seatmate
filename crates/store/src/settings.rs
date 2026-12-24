use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::{Result, Store};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Leave "um", "uh" and the like out of new transcripts.
    pub remove_fillers: bool,
    /// Who writes summaries and minutes. Nobody does until the user has chosen.
    pub writer: Option<Writer>,
}

impl Default for Settings {
    fn default() -> Self {
        Self { remove_fillers: true, writer: None }
    }
}

/// A language model and where to reach it. The key for it, if any, is in the Keychain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Writer {
    pub service: Service,
    pub address: String,
    pub model: String,
    /// Write as soon as a meeting is transcribed.
    pub automatic: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Service {
    LmStudio,
    Ollama,
    /// Anything else that understands OpenAI's chat format.
    Other,
}

pub(crate) fn read(connection: &Connection) -> Result<Settings> {
    let sql = "SELECT value FROM settings WHERE name = 'settings'";
    let value: Option<String> = connection.query_row(sql, [], |row| row.get(0)).optional()?;
    Ok(value.map(|value| serde_json::from_str(&value)).transpose()?.unwrap_or_default())
}

impl Store {
    pub fn settings(&self) -> Result<Settings> {
        read(&self.connection)
    }

    pub fn save_settings(&mut self, settings: &Settings) -> Result<()> {
        let change = self.connection.transaction()?;
        change.execute(
            "INSERT OR REPLACE INTO settings (name, value) VALUES ('settings', ?1)",
            [serde_json::to_string(settings)?],
        )?;
        if settings.writer.is_some() {
            // Whatever was in the way may be gone now.
            change.execute("UPDATE notes SET not_before_unix_ms = 0 WHERE state = 'queued'", [])?;
        } else {
            // Work left waiting must not go to a service chosen some other day.
            change.execute("DELETE FROM notes WHERE state != 'done' AND content IS NULL", [])?;
            change.execute("UPDATE notes SET state = 'done', error = NULL", [])?;
        }
        change.commit()?;
        Ok(())
    }
}
