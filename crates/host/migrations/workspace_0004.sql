CREATE TABLE work_requests_new (
    request_id TEXT PRIMARY KEY,
    command_id TEXT NOT NULL UNIQUE,
    conversation_id TEXT NOT NULL REFERENCES conversations(conversation_id) ON DELETE CASCADE,
    source_kind TEXT NOT NULL CHECK(source_kind IN ('user', 'parent_delegation', 'child_completion_wake', 'provider_proactive')),
    provider_instance_id TEXT NOT NULL,
    model TEXT NOT NULL,
    effort TEXT NOT NULL DEFAULT '',
    options_json TEXT NOT NULL DEFAULT '{}',
    target_repos_json TEXT NOT NULL DEFAULT '[]',
    anchors_json TEXT NOT NULL DEFAULT '[]',
    prompt TEXT NOT NULL,
    wake_depth INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL CHECK(status IN (
        'queued', 'running', 'completed', 'failed', 'cancelled', 'interrupted', 'uncertain'
    )),
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
INSERT INTO work_requests_new SELECT * FROM work_requests;
DROP TABLE work_requests;
ALTER TABLE work_requests_new RENAME TO work_requests;
ALTER TABLE work_requests ADD COLUMN owner_attempt_id TEXT REFERENCES attempts(attempt_id) ON DELETE SET NULL;

CREATE UNIQUE INDEX IF NOT EXISTS idx_work_requests_one_running_per_conversation
    ON work_requests(conversation_id) WHERE status = 'running';

CREATE INDEX IF NOT EXISTS idx_work_requests_conv_created
    ON work_requests(conversation_id, created_at_ms);

CREATE TABLE attempts_new (
    attempt_id TEXT PRIMARY KEY,
    request_id TEXT NOT NULL REFERENCES work_requests(request_id) ON DELETE CASCADE,
    attempt_no INTEGER NOT NULL,
    status TEXT NOT NULL CHECK(status IN (
        'dispatching', 'running', 'background_running', 'waiting_for_input', 'cancelling',
        'completed', 'failed', 'cancelled', 'interrupted', 'uncertain'
    )),
    cwd TEXT NOT NULL,
    locked_repos_json TEXT NOT NULL DEFAULT '[]',
    process_pid INTEGER,
    process_start_ms INTEGER,
    native_conversation_id TEXT NOT NULL DEFAULT '',
    native_turn_id TEXT NOT NULL DEFAULT '',
    summary TEXT NOT NULL DEFAULT '',
    error_message TEXT NOT NULL DEFAULT '',
    created_at_ms INTEGER NOT NULL,
    launch_started_at_ms INTEGER,
    acknowledged_at_ms INTEGER,
    completed_at_ms INTEGER,
    requires_session_close INTEGER NOT NULL DEFAULT 0,
    usage_json TEXT,
    UNIQUE(request_id, attempt_no)
);
INSERT INTO attempts_new SELECT * FROM attempts;
DROP TABLE attempts;
ALTER TABLE attempts_new RENAME TO attempts;

CREATE UNIQUE INDEX IF NOT EXISTS idx_attempts_one_active_per_request
    ON attempts(request_id)
    WHERE status IN ('dispatching', 'running', 'background_running', 'waiting_for_input', 'cancelling');

CREATE INDEX IF NOT EXISTS idx_attempts_status
    ON attempts(status);

UPDATE work_requests SET owner_attempt_id=(
    SELECT attempt_id FROM attempts a
    WHERE a.request_id=work_requests.request_id ORDER BY attempt_no DESC LIMIT 1
) WHERE status!='queued';

CREATE TRIGGER one_owner_insert BEFORE INSERT ON attempts
WHEN NEW.status IN ('dispatching','running','background_running','waiting_for_input','cancelling','uncertain')
BEGIN
    SELECT RAISE(ABORT,'conversation already has an execution owner')
    WHERE EXISTS (
        SELECT 1 FROM attempts a JOIN work_requests w ON w.request_id=a.request_id
        WHERE a.attempt_id<>NEW.attempt_id AND a.status IN ('dispatching','running','background_running','waiting_for_input','cancelling','uncertain')
          AND w.conversation_id=(SELECT conversation_id FROM work_requests WHERE request_id=NEW.request_id)
    );
END;
CREATE TRIGGER one_owner_update BEFORE UPDATE OF status, request_id ON attempts
WHEN NEW.status IN ('dispatching','running','background_running','waiting_for_input','cancelling','uncertain')
BEGIN
    SELECT RAISE(ABORT,'conversation already has an execution owner')
    WHERE EXISTS (
        SELECT 1 FROM attempts a JOIN work_requests w ON w.request_id=a.request_id
        WHERE a.attempt_id<>NEW.attempt_id AND a.status IN ('dispatching','running','background_running','waiting_for_input','cancelling','uncertain')
          AND w.conversation_id=(SELECT conversation_id FROM work_requests WHERE request_id=NEW.request_id)
    );
END;
CREATE TRIGGER settle_attached AFTER UPDATE OF status ON attempts
WHEN NEW.status NOT IN ('dispatching','running','background_running','waiting_for_input','cancelling','uncertain') OR NEW.status='uncertain'
BEGIN
    UPDATE work_requests SET status=NEW.status,updated_at_ms=COALESCE(NEW.completed_at_ms,updated_at_ms)
    WHERE owner_attempt_id=NEW.attempt_id AND status IN ('running','uncertain');
END;

CREATE TRIGGER bind_execution_owner AFTER INSERT ON attempts
BEGIN
    UPDATE work_requests SET owner_attempt_id=NEW.attempt_id WHERE request_id=NEW.request_id;
END;
