-- Given by the user.
ALTER TABLE meetings ADD COLUMN title TEXT;
-- The recorder was interrupted, so some of the meeting may be missing.
ALTER TABLE meetings ADD COLUMN interrupted INTEGER NOT NULL DEFAULT 0;
