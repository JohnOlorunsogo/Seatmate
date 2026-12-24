CREATE TABLE settings (
    name TEXT PRIMARY KEY,
    value TEXT NOT NULL
) STRICT, WITHOUT ROWID;

-- Given by the user, for the minutes.
ALTER TABLE meetings ADD COLUMN attendees TEXT;

-- The summary and minutes of a meeting, and the work of writing them.
CREATE TABLE notes (
    meeting_id TEXT PRIMARY KEY REFERENCES meetings (id) ON DELETE CASCADE,
    state TEXT NOT NULL DEFAULT 'queued' CHECK (state IN ('queued', 'running', 'done', 'failed')),
    -- Tries since the work last made progress.
    attempts INTEGER NOT NULL DEFAULT 0,
    not_before_unix_ms INTEGER NOT NULL DEFAULT 0,
    parts_done INTEGER NOT NULL DEFAULT 0,
    parts_total INTEGER NOT NULL DEFAULT 0,
    -- Also set while waiting to try again.
    error TEXT,
    -- JSON. Stays while a new version is being written.
    content TEXT,
    model TEXT
) STRICT, WITHOUT ROWID;

-- Answers of the language model, so that a crash or a lost connection costs one and not all.
CREATE TABLE notes_parts (
    meeting_id TEXT NOT NULL REFERENCES meetings (id) ON DELETE CASCADE,
    part TEXT NOT NULL,
    content TEXT NOT NULL,
    PRIMARY KEY (meeting_id, part)
) STRICT, WITHOUT ROWID;
