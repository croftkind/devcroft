-- Existing sessions have no title provenance. Preserve possible manual renames.
ALTER TABLE sessions ADD COLUMN title_manually_set INTEGER NOT NULL DEFAULT 1;
