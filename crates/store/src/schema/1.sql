CREATE TABLE meetings (
    id TEXT PRIMARY KEY,
    directory TEXT NOT NULL,
    started_unix_ms INTEGER NOT NULL,
    duration_ms INTEGER NOT NULL,
    consent TEXT
) STRICT;

CREATE TABLE jobs (
    id INTEGER PRIMARY KEY,
    meeting_id TEXT NOT NULL REFERENCES meetings (id) ON DELETE CASCADE,
    model TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'queued' CHECK (state IN ('queued', 'running', 'done', 'failed')),
    -- Tries since the job last made progress.
    attempts INTEGER NOT NULL DEFAULT 0,
    not_before_unix_ms INTEGER NOT NULL DEFAULT 0,
    pieces_total INTEGER NOT NULL DEFAULT 0,
    error TEXT,
    UNIQUE (meeting_id, model)
) STRICT;

-- Finished parts of unfinished jobs, so that a crash costs one piece and not the meeting.
CREATE TABLE pieces (
    job_id INTEGER NOT NULL REFERENCES jobs (id) ON DELETE CASCADE,
    piece TEXT NOT NULL,
    words TEXT NOT NULL,
    PRIMARY KEY (job_id, piece)
) STRICT, WITHOUT ROWID;

CREATE TABLE transcripts (
    id INTEGER PRIMARY KEY,
    meeting_id TEXT NOT NULL REFERENCES meetings (id) ON DELETE CASCADE,
    model TEXT NOT NULL,
    created_unix_ms INTEGER NOT NULL
) STRICT;
CREATE INDEX transcripts_by_meeting ON transcripts (meeting_id, id);

CREATE TABLE utterances (
    id INTEGER PRIMARY KEY,
    transcript_id INTEGER NOT NULL REFERENCES transcripts (id) ON DELETE CASCADE,
    speaker TEXT NOT NULL CHECK (speaker IN ('me', 'others')),
    start_ms INTEGER NOT NULL,
    end_ms INTEGER NOT NULL,
    text TEXT NOT NULL,
    -- JSON list of [text, start_ms, end_ms].
    words TEXT NOT NULL
) STRICT;
CREATE INDEX utterances_by_transcript ON utterances (transcript_id, start_ms);

CREATE VIRTUAL TABLE utterance_search USING fts5 (
    text, content = 'utterances', content_rowid = 'id', tokenize = "unicode61 remove_diacritics 2"
);
CREATE TRIGGER utterances_added AFTER INSERT ON utterances BEGIN
    INSERT INTO utterance_search (rowid, text) VALUES (new.id, new.text);
END;
CREATE TRIGGER utterances_removed AFTER DELETE ON utterances BEGIN
    INSERT INTO utterance_search (utterance_search, rowid, text) VALUES ('delete', old.id, old.text);
END;
CREATE TRIGGER utterances_edited AFTER UPDATE OF text ON utterances BEGIN
    INSERT INTO utterance_search (utterance_search, rowid, text) VALUES ('delete', old.id, old.text);
    INSERT INTO utterance_search (rowid, text) VALUES (new.id, new.text);
END;
