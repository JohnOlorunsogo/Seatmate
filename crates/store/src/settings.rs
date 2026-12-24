use std::collections::HashSet;

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::{Result, Store};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Leave the filler words out of new transcripts.
    pub remove_fillers: bool,
    /// Words and phrases without any meaning, such as "um".
    pub fillers: Vec<String>,
    /// Those that have a meaning unless they are set off by commas, such as "you know".
    pub comma_fillers: Vec<String>,
    /// Who writes summaries and minutes. Nobody does until the user has chosen.
    pub writer: Option<Writer>,
}

impl Default for Settings {
    fn default() -> Self {
        let list = |words: &[&str]| words.iter().map(|word| (*word).to_owned()).collect();
        Self {
            remove_fillers: true,
            fillers: list(&["um", "uh", "uhm", "er", "erm", "hmm", "mm"]),
            comma_fillers: list(&["you know", "I mean", "like"]),
            writer: None,
        }
    }
}

impl Settings {
    /// Brings what the user typed into the lists in order: no empty entries, none twice.
    pub fn tidy(&mut self) {
        let mut seen = HashSet::new();
        for list in [&mut self.fillers, &mut self.comma_fillers] {
            for entry in list.iter_mut() {
                let words = entry.split_whitespace();
                let words = words.map(|word| word.trim_matches(|c: char| !c.is_alphanumeric()));
                *entry = words.filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" ");
            }
            list.retain(|entry| !entry.is_empty() && seen.insert(entry.to_lowercase()));
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_from_before_the_lists_get_the_usual_words() {
        let old: Settings = serde_json::from_str(r#"{"remove_fillers": false}"#).unwrap();
        assert_eq!(old, Settings { remove_fillers: false, ..Settings::default() });
        // An empty list is a choice, and stays empty.
        let none: Settings = serde_json::from_str(r#"{"fillers": []}"#).unwrap();
        assert!(none.fillers.is_empty());
    }

    #[test]
    fn typed_words_are_tidied() {
        let list = |words: &[&str]| words.iter().map(|word| (*word).to_owned()).collect();
        let mut settings = Settings {
            fillers: list(&[" um, ", "UM", "", "...", "sort  of", "let\u{2019}s"]),
            comma_fillers: list(&["Um", "I mean"]),
            ..Settings::default()
        };
        settings.tidy();
        assert_eq!(settings.fillers, ["um", "sort of", "let\u{2019}s"]);
        assert_eq!(settings.comma_fillers, ["I mean"]);
        let mut usual = Settings::default();
        usual.tidy();
        assert_eq!(usual, Settings::default());
    }
}
