ALTER TABLE general_attempts ADD COLUMN launch_started_at_ms INTEGER;
ALTER TABLE general_attempts ADD COLUMN requires_session_close INTEGER NOT NULL DEFAULT 0;
