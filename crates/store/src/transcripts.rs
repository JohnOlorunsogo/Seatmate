use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ValueRef};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use crate::{Result, Store};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Speaker {
    /// The microphone.
    Me,
    /// Everything the computer played.
    Others,
}

impl Speaker {
    pub fn name(self) -> &'static str {
        match self {
            Self::Me => "me",
            Self::Others => "others",
        }
    }
}

impl FromSql for Speaker {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        match value.as_str()? {
            "me" => Ok(Self::Me),
            "others" => Ok(Self::Others),
            _ => Err(FromSqlError::InvalidType),
        }
    }
}

/// A word with its place in the meeting. Stored as `[text, start_ms, end_ms]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "(String, i64, i64)", into = "(String, i64, i64)")]
pub struct Word {
    pub text: String,
    pub start_ms: i64,
    pub end_ms: i64,
}

impl From<(String, i64, i64)> for Word {
    fn from((text, start_ms, end_ms): (String, i64, i64)) -> Self {
        Self { text, start_ms, end_ms }
    }
}

impl From<Word> for (String, i64, i64) {
    fn from(word: Word) -> Self {
        (word.text, word.start_ms, word.end_ms)
    }
}

/// Something one side said without a long pause.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Utterance {
    pub speaker: Speaker,
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
    pub words: Vec<Word>,
}

/// One version of a meeting's text. Earlier versions are kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transcript {
    pub meeting_id: String,
    pub model: String,
    pub created_unix_ms: i64,
    pub utterances: Vec<Utterance>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub meeting_id: String,
    pub speaker: Speaker,
    pub start_ms: i64,
    /// The text around the match, with matches in `[brackets]`.
    pub excerpt: String,
}

pub(crate) fn insert(connection: &Connection, transcript: &Transcript) -> Result<()> {
    connection.execute(
        "INSERT INTO transcripts (meeting_id, model, created_unix_ms) VALUES (?1, ?2, ?3)",
        params![transcript.meeting_id, transcript.model, transcript.created_unix_ms],
    )?;
    let id = connection.last_insert_rowid();
    let mut add = connection.prepare(
        "INSERT INTO utterances (transcript_id, speaker, start_ms, end_ms, text, words)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?;
    for said in &transcript.utterances {
        let words = serde_json::to_string(&said.words)?;
        add.execute(params![
            id,
            said.speaker.name(),
            said.start_ms,
            said.end_ms,
            said.text,
            words
        ])?;
    }
    Ok(())
}

impl Store {
    /// The latest transcript of a meeting.
    pub fn transcript(&self, meeting_id: &str) -> Result<Option<Transcript>> {
        let found = self
            .connection
            .query_row(
                "SELECT id, model, created_unix_ms FROM transcripts WHERE meeting_id = ?1
                 ORDER BY id DESC LIMIT 1",
                [meeting_id],
                |row| Ok((row.get::<_, i64>(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((id, model, created_unix_ms)) = found else { return Ok(None) };
        let mut query = self.connection.prepare(
            "SELECT speaker, start_ms, end_ms, text, words FROM utterances
             WHERE transcript_id = ?1 ORDER BY start_ms, id",
        )?;
        let mut utterances = Vec::new();
        let mut rows = query.query([id])?;
        while let Some(row) = rows.next()? {
            utterances.push(Utterance {
                speaker: row.get(0)?,
                start_ms: row.get(1)?,
                end_ms: row.get(2)?,
                text: row.get(3)?,
                words: serde_json::from_str(&row.get::<_, String>(4)?)?,
            });
        }
        Ok(Some(Transcript { meeting_id: meeting_id.into(), model, created_unix_ms, utterances }))
    }

    /// Corrects the text of the utterance at `position` in the latest transcript. The words keep
    /// what the model heard. Does nothing and returns false if the text is no longer `before`,
    /// for example because a new transcript has arrived.
    pub fn correct(
        &self,
        meeting_id: &str,
        position: u32,
        before: &str,
        after: &str,
    ) -> Result<bool> {
        let changed = self.connection.execute(
            "UPDATE utterances SET text = ?4 WHERE text = ?3 AND id = (
                 SELECT id FROM utterances WHERE transcript_id = (
                     SELECT max(id) FROM transcripts WHERE meeting_id = ?1
                 ) ORDER BY start_ms, id LIMIT 1 OFFSET ?2
             )",
            params![meeting_id, position, before, after],
        )?;
        Ok(changed > 0)
    }

    /// Finds utterances containing all the words, in the latest transcript of each meeting. The
    /// last word may be incomplete.
    pub fn search(&self, words: &str, limit: u32) -> Result<Vec<Hit>> {
        // Quoting makes every word literal, so user input cannot break the query syntax.
        let quoted: Vec<_> = words
            .split_whitespace()
            .map(|word| format!("\"{}\"", word.replace('"', "\"\"")))
            .collect();
        if quoted.is_empty() {
            return Ok(Vec::new());
        }
        let mut query = self.connection.prepare(
            "SELECT t.meeting_id, u.speaker, u.start_ms,
                    snippet(utterance_search, 0, '[', ']', '…', 16)
             FROM utterance_search
             JOIN utterances u ON u.id = utterance_search.rowid
             JOIN transcripts t ON t.id = u.transcript_id
             WHERE utterance_search MATCH ?1
               AND t.id = (SELECT max(id) FROM transcripts WHERE meeting_id = t.meeting_id)
             ORDER BY rank LIMIT ?2",
        )?;
        let hits = query.query_map(params![format!("{}*", quoted.join(" ")), limit], hit)?;
        Ok(hits.collect::<rusqlite::Result<_>>()?)
    }
}

fn hit(row: &Row<'_>) -> rusqlite::Result<Hit> {
    Ok(Hit {
        meeting_id: row.get(0)?,
        speaker: row.get(1)?,
        start_ms: row.get(2)?,
        excerpt: row.get(3)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Meeting;

    fn say(speaker: Speaker, start_ms: i64, text: &str) -> Utterance {
        let words =
            text.split(' ').map(|w| Word { text: w.into(), start_ms, end_ms: start_ms + 9 });
        Utterance {
            speaker,
            start_ms,
            end_ms: start_ms + 9,
            text: text.into(),
            words: words.collect(),
        }
    }

    fn store(versions: &[Vec<Utterance>]) -> (Store, Transcript) {
        let mut store = Store::in_memory().unwrap();
        let (id, directory) = ("a".to_owned(), "a".to_owned());
        store
            .save_meeting(&Meeting {
                id,
                directory,
                title: None,
                attendees: None,
                started_unix_ms: 0,
                duration_ms: 0,
                interrupted: false,
                consent: None,
            })
            .unwrap();
        let mut last = None;
        for (i, utterances) in versions.iter().enumerate() {
            let transcript = Transcript {
                meeting_id: "a".into(),
                model: "m".into(),
                created_unix_ms: i as i64,
                utterances: utterances.clone(),
            };
            store.enqueue("a", "m", true).unwrap();
            let job = store.next_job(0).unwrap().unwrap();
            store.finish_job(&job, &transcript).unwrap();
            last = Some(transcript);
        }
        (store, last.unwrap())
    }

    #[test]
    fn transcripts_come_back_whole_and_the_newest_wins() {
        let old = vec![say(Speaker::Me, 0, "budget draft")];
        let new = vec![
            say(Speaker::Me, 0, "Ọlá said hello"),
            say(Speaker::Others, 5, "the budget is \"done\""),
        ];
        let (store, expected) = store(&[old, new]);
        assert_eq!(store.transcript("a").unwrap(), Some(expected));
        assert_eq!(store.transcript("b").unwrap(), None);

        let found = store.search("budget", 10).unwrap();
        assert_eq!(found.len(), 1, "the older version must not show up");
        assert_eq!(found[0].excerpt, "the [budget] is \"done\"");
        assert_eq!(found[0].speaker, Speaker::Others);
    }

    #[test]
    fn corrections_are_searchable_and_never_hit_the_wrong_line() {
        let old = vec![say(Speaker::Me, 0, "first"), say(Speaker::Others, 5, "second")];
        let new = vec![say(Speaker::Others, 9, "Tundi agreed"), say(Speaker::Me, 0, "first")];
        let (store, _) = store(&[old, new]);
        assert!(store.correct("a", 1, "Tundi agreed", "Tunde agreed").unwrap());
        assert!(!store.correct("a", 1, "Tundi agreed", "late").unwrap(), "changed meanwhile");
        assert!(!store.correct("a", 7, "first", "x").unwrap());
        let said = store.transcript("a").unwrap().unwrap().utterances;
        assert_eq!([&*said[0].text, &*said[1].text], ["first", "Tunde agreed"]);
        assert_eq!(said[1].words[0].text, "Tundi");
        assert_eq!(store.search("tunde", 9).unwrap().len(), 1);
        assert_eq!(store.search("tundi", 9).unwrap().len(), 0);
    }

    #[test]
    fn a_deleted_meeting_leaves_no_words_behind() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("seatmate.db");
        let mut store = Store::open(&path).unwrap();
        // Another process has the database open, as in real use.
        let engine = Store::open(&path).unwrap();
        for (id, text) in [("a", "xylophone zanzibar"), ("b", "ordinary words")] {
            let meeting = Meeting {
                id: id.into(),
                directory: id.into(),
                title: Some(format!("{text} title")),
                attendees: None,
                started_unix_ms: 0,
                duration_ms: 0,
                interrupted: false,
                consent: None,
            };
            store.save_meeting(&meeting).unwrap();
            store.enqueue(id, "m", false).unwrap();
            let job = store.next_job(0).unwrap().unwrap();
            let said = say(Speaker::Me, 0, text);
            store.save_piece(&job, "mic-0", &said.words).unwrap();
            let utterances = vec![said; 50];
            let (meeting_id, model) = (id.into(), "m".into());
            let transcript = Transcript { meeting_id, model, created_unix_ms: 0, utterances };
            store.finish_job(&job, &transcript).unwrap();
        }
        store.correct("a", 3, "xylophone zanzibar", "quixotic").unwrap();
        let on_disk = |word: &str| {
            std::fs::read_dir(folder.path()).unwrap().any(|file| {
                let bytes = std::fs::read(file.unwrap().path()).unwrap();
                bytes.windows(word.len()).any(|part| part == word.as_bytes())
            })
        };
        assert!(on_disk("zanzibar") && on_disk("quixotic"));

        store.delete("a").unwrap();
        for word in ["xylophone", "zanzibar", "quixotic"] {
            assert!(!on_disk(word), "{word} is still in the files");
            assert_eq!(engine.search(word, 9).unwrap(), []);
        }
        assert_eq!(engine.transcript("a").unwrap(), None);
        assert_eq!(engine.meetings().unwrap().len(), 1);
        assert_eq!(engine.jobs().unwrap().len(), 1);
        assert_eq!(engine.search("ordinary", 99).unwrap().len(), 50);
        let check = "INSERT INTO utterance_search (utterance_search, rank)
                     VALUES ('integrity-check', 1)";
        store.connection.execute(check, []).unwrap();
        // Deleting twice does no harm.
        store.delete("a").unwrap();
    }

    #[test]
    fn search_forgives_accents_partial_words_and_odd_input() {
        let (store, _) = store(&[vec![say(Speaker::Me, 0, "Ọlá will send the invoices")]]);
        for words in ["ola", "OLA inv", "invoices", "send ola"] {
            assert_eq!(store.search(words, 10).unwrap().len(), 1, "{words}");
        }
        for words in ["", "  ", "\"", "AND", "a OR", "(*", "text:x", "receipt"] {
            assert_eq!(store.search(words, 10).unwrap().len(), 0, "{words}");
        }
    }
}
