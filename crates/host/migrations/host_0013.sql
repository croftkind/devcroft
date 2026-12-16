ALTER TABLE general_work_requests ADD COLUMN source_kind TEXT NOT NULL DEFAULT 'user' CHECK(source_kind IN ('user','provider_proactive'));
ALTER TABLE general_work_requests ADD COLUMN owner_attempt_id TEXT REFERENCES general_attempts(attempt_id) ON DELETE SET NULL;

CREATE TABLE general_attempts_new (
    attempt_id TEXT PRIMARY KEY,
    request_id TEXT NOT NULL REFERENCES general_work_requests(request_id) ON DELETE CASCADE,
    attempt_no INTEGER NOT NULL,
    status TEXT NOT NULL CHECK(status IN (
        'dispatching', 'running', 'background_running', 'waiting_for_input', 'cancelling',
        'completed', 'failed', 'cancelled', 'interrupted', 'uncertain'
    )),
    cwd TEXT NOT NULL,
    process_pid INTEGER,
    process_start_ms INTEGER,
    native_conversation_id TEXT NOT NULL DEFAULT '',
    native_turn_id TEXT NOT NULL DEFAULT '',
    summary TEXT NOT NULL DEFAULT '',
    error_message TEXT NOT NULL DEFAULT '',
    created_at_ms INTEGER NOT NULL,
    acknowledged_at_ms INTEGER,
    completed_at_ms INTEGER,
    launch_started_at_ms INTEGER,
    requires_session_close INTEGER NOT NULL DEFAULT 0,
    usage_json TEXT,
    UNIQUE(request_id, attempt_no)
);
INSERT INTO general_attempts_new SELECT * FROM general_attempts;
DROP TABLE general_attempts;
ALTER TABLE general_attempts_new RENAME TO general_attempts;

CREATE UNIQUE INDEX IF NOT EXISTS idx_general_attempts_one_active
    ON general_attempts(request_id)
    WHERE status IN ('dispatching', 'running', 'background_running', 'waiting_for_input', 'cancelling');

UPDATE general_work_requests SET owner_attempt_id=(
    SELECT attempt_id FROM general_attempts a
    WHERE a.request_id=general_work_requests.request_id ORDER BY attempt_no DESC LIMIT 1
) WHERE status!='queued';

CREATE TRIGGER general_one_owner_insert BEFORE INSERT ON general_attempts
WHEN NEW.status IN ('dispatching','running','background_running','waiting_for_input','cancelling','uncertain')
BEGIN
    SELECT RAISE(ABORT,'conversation already has an execution owner')
    WHERE EXISTS (
        SELECT 1 FROM general_attempts a JOIN general_work_requests w ON w.request_id=a.request_id
        WHERE a.attempt_id<>NEW.attempt_id AND a.status IN ('dispatching','running','background_running','waiting_for_input','cancelling','uncertain')
          AND w.conversation_id=(SELECT conversation_id FROM general_work_requests WHERE request_id=NEW.request_id)
    );
END;
CREATE TRIGGER general_one_owner_update BEFORE UPDATE OF status, request_id ON general_attempts
WHEN NEW.status IN ('dispatching','running','background_running','waiting_for_input','cancelling','uncertain')
BEGIN
    SELECT RAISE(ABORT,'conversation already has an execution owner')
    WHERE EXISTS (
        SELECT 1 FROM general_attempts a JOIN general_work_requests w ON w.request_id=a.request_id
        WHERE a.attempt_id<>NEW.attempt_id AND a.status IN ('dispatching','running','background_running','waiting_for_input','cancelling','uncertain')
          AND w.conversation_id=(SELECT conversation_id FROM general_work_requests WHERE request_id=NEW.request_id)
    );
END;
CREATE TRIGGER general_settle_attached AFTER UPDATE OF status ON general_attempts
WHEN NEW.status NOT IN ('dispatching','running','background_running','waiting_for_input','cancelling','uncertain') OR NEW.status='uncertain'
BEGIN
    UPDATE general_work_requests SET status=NEW.status,updated_at_ms=COALESCE(NEW.completed_at_ms,updated_at_ms)
    WHERE owner_attempt_id=NEW.attempt_id AND status IN ('running','uncertain');
END;

CREATE TRIGGER general_bind_execution_owner AFTER INSERT ON general_attempts
BEGIN
    UPDATE general_work_requests SET owner_attempt_id=NEW.attempt_id WHERE request_id=NEW.request_id;
END;
