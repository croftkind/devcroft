CREATE TABLE IF NOT EXISTS conversation_media (
    workspace_id TEXT DEFAULT (current_workspace())
        REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
    media_id TEXT PRIMARY KEY,
    conversation_id TEXT NOT NULL
        REFERENCES conversations(conversation_id) ON DELETE CASCADE,
    attempt_id TEXT
        REFERENCES attempts(attempt_id) ON DELETE SET NULL,
    source_kind TEXT NOT NULL CHECK (source_kind IN ('user', 'agent')),
    filename TEXT NOT NULL,
    alt_text TEXT NOT NULL DEFAULT '',
    mime_type TEXT NOT NULL,
    width INTEGER NOT NULL DEFAULT 0,
    height INTEGER NOT NULL DEFAULT 0,
    size_bytes INTEGER NOT NULL,
    content_sha256 TEXT NOT NULL,
    storage_rel_path TEXT NOT NULL,
    tool_call_id TEXT,
    tool_call_fingerprint TEXT,
    created_at_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_conversation_media_ws_conv
    ON conversation_media (workspace_id, conversation_id, created_at_ms);
CREATE INDEX IF NOT EXISTS idx_conversation_media_conv
    ON conversation_media (conversation_id, created_at_ms);
CREATE INDEX IF NOT EXISTS idx_conversation_media_attempt
    ON conversation_media (attempt_id) WHERE attempt_id IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS idx_conversation_media_attempt_tool_call
    ON conversation_media (attempt_id, tool_call_id)
    WHERE attempt_id IS NOT NULL AND tool_call_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS review_media (
    workspace_id TEXT NOT NULL DEFAULT (current_workspace()) REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
    conversation_id TEXT NOT NULL REFERENCES conversations(conversation_id) ON DELETE CASCADE,
    media_id TEXT NOT NULL REFERENCES conversation_media(media_id) ON DELETE CASCADE,
    PRIMARY KEY (conversation_id, media_id)
);

-- Retry eligibility checks the entire history even for a one-item timeline page.
CREATE INDEX IF NOT EXISTS idx_user_timeline_request
    ON timeline_items (conversation_id, CAST(json_extract(metadata_json, '$.request_id') AS TEXT))
    WHERE role = 'user' AND json_valid(metadata_json);
