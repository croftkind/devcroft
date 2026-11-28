ALTER TABLE artifact_revisions ADD COLUMN author_kind TEXT NOT NULL DEFAULT 'unknown'
    CHECK (author_kind IN ('unknown', 'user', 'agent'));
ALTER TABLE artifact_revisions ADD COLUMN author_conversation_id TEXT NOT NULL DEFAULT '';
ALTER TABLE artifact_revisions ADD COLUMN author_attempt_id TEXT NOT NULL DEFAULT '';

CREATE TABLE artifact_revision_assets (
    artifact_id TEXT NOT NULL,
    rev INTEGER NOT NULL,
    logical_path TEXT NOT NULL,
    mime_type TEXT NOT NULL,
    size_bytes INTEGER NOT NULL,
    content_sha256 TEXT NOT NULL,
    storage_slot INTEGER NOT NULL,
    PRIMARY KEY (artifact_id, rev, logical_path),
    UNIQUE (artifact_id, rev, storage_slot),
    FOREIGN KEY (artifact_id, rev) REFERENCES artifact_revisions (artifact_id, rev) ON DELETE CASCADE
);
