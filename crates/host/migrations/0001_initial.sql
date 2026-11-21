CREATE TABLE IF NOT EXISTS schema_migrations (
    version INTEGER PRIMARY KEY,
    applied_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS workspaces (
    workspace_id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    profile_id TEXT NOT NULL,
    root_path TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS workspace_repos (
    workspace_repo_id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
    repo_name TEXT NOT NULL,
    clone_url TEXT NOT NULL,
    discovery_path TEXT NOT NULL,
    default_branch TEXT NOT NULL,
    indexed_commit_sha TEXT,
    UNIQUE(workspace_id, repo_name)
);

CREATE TABLE IF NOT EXISTS tasks (
    task_id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    description TEXT NOT NULL,
    user_state TEXT NOT NULL CHECK(user_state IN ('todo', 'in_progress', 'done')),
    prep_phase TEXT NOT NULL CHECK(prep_phase IN ('preparing', 'ready', 'failed')),
    task_root TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS task_checkouts (
    checkout_id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES tasks(task_id) ON DELETE CASCADE,
    workspace_repo_id TEXT NOT NULL REFERENCES workspace_repos(workspace_repo_id) ON DELETE CASCADE,
    strategy TEXT NOT NULL,
    canonical_path TEXT NOT NULL,
    branch_name TEXT NOT NULL,
    base_ref TEXT NOT NULL,
    base_oid TEXT NOT NULL,
    phase TEXT NOT NULL CHECK(phase IN ('pending', 'ready', 'failed')),
    error_message TEXT,
    updated_at_ms INTEGER NOT NULL,
    UNIQUE(task_id, workspace_repo_id)
);

CREATE TABLE IF NOT EXISTS threads (
    thread_id TEXT PRIMARY KEY,
    workspace_id TEXT,
    task_id TEXT,
    kind TEXT NOT NULL CHECK(kind IN ('discovery', 'task_parent', 'anchored_reply', 'general')),
    write_mode TEXT NOT NULL CHECK(write_mode IN ('read_only', 'write')),
    revision INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_threads_unique_task_parent
    ON threads(task_id)
    WHERE task_id IS NOT NULL AND kind = 'task_parent';

CREATE TABLE IF NOT EXISTS timeline_items (
    item_id TEXT PRIMARY KEY,
    thread_id TEXT NOT NULL REFERENCES threads(thread_id) ON DELETE CASCADE,
    item_seq INTEGER NOT NULL,
    role TEXT NOT NULL,
    kind TEXT NOT NULL,
    content TEXT NOT NULL,
    run_id TEXT,
    created_at_ms INTEGER NOT NULL,
    metadata_json TEXT NOT NULL DEFAULT '{}',
    UNIQUE(thread_id, item_seq)
);

CREATE TABLE IF NOT EXISTS runs (
    run_id TEXT PRIMARY KEY,
    thread_id TEXT NOT NULL REFERENCES threads(thread_id) ON DELETE CASCADE,
    task_id TEXT,
    provider_instance_id TEXT NOT NULL,
    model TEXT NOT NULL,
    write_mode TEXT NOT NULL CHECK(write_mode IN ('read_only', 'write')),
    status TEXT NOT NULL CHECK(status IN (
        'queued', 'dispatching', 'running', 'waiting_for_input',
        'completed', 'failed', 'cancelled', 'interrupted', 'uncertain'
    )),
    prompt TEXT NOT NULL,
    script_spec_json TEXT NOT NULL DEFAULT '',
    error_message TEXT NOT NULL DEFAULT '',
    created_at_ms INTEGER NOT NULL,
    acknowledged_at_ms INTEGER,
    completed_at_ms INTEGER
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_runs_single_active_writer_task
    ON runs(task_id)
    WHERE task_id IS NOT NULL AND write_mode = 'write'
      AND status IN ('dispatching', 'running', 'waiting_for_input');

CREATE INDEX IF NOT EXISTS idx_runs_thread_created ON runs(thread_id, created_at_ms);
CREATE INDEX IF NOT EXISTS idx_runs_task_status_created ON runs(task_id, status, created_at_ms);

CREATE TABLE IF NOT EXISTS attempts (
    attempt_id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL REFERENCES runs(run_id) ON DELETE CASCADE,
    attempt_no INTEGER NOT NULL,
    status TEXT NOT NULL CHECK(status IN (
        'dispatching', 'running', 'waiting_for_input',
        'completed', 'failed', 'cancelled', 'interrupted', 'uncertain'
    )),
    checkout_root TEXT NOT NULL DEFAULT '',
    native_conversation_id TEXT NOT NULL DEFAULT '',
    native_turn_id TEXT NOT NULL DEFAULT '',
    created_at_ms INTEGER NOT NULL,
    acknowledged_at_ms INTEGER,
    completed_at_ms INTEGER,
    UNIQUE(run_id, attempt_no)
);

CREATE TABLE IF NOT EXISTS native_conversations (
    native_conversation_id TEXT PRIMARY KEY,
    provider_instance_id TEXT NOT NULL,
    thread_id TEXT NOT NULL REFERENCES threads(thread_id) ON DELETE CASCADE,
    checkout_root TEXT NOT NULL,
    native_ref TEXT NOT NULL,
    coverage_watermark INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS runtime_requests (
    request_id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL REFERENCES runs(run_id) ON DELETE CASCADE,
    attempt_id TEXT NOT NULL REFERENCES attempts(attempt_id) ON DELETE CASCADE,
    thread_id TEXT NOT NULL REFERENCES threads(thread_id) ON DELETE CASCADE,
    native_request_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('permission', 'question')),
    status TEXT NOT NULL CHECK(status IN ('pending', 'answered', 'expired', 'cancelled')),
    title TEXT NOT NULL,
    detail TEXT NOT NULL,
    options_json TEXT NOT NULL DEFAULT '[]',
    decision TEXT NOT NULL DEFAULT '',
    answer_json TEXT NOT NULL DEFAULT '',
    created_at_ms INTEGER NOT NULL,
    resolved_at_ms INTEGER,
    UNIQUE(run_id, native_request_id)
);

CREATE TABLE IF NOT EXISTS turn_checkpoints (
    checkpoint_id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL REFERENCES runs(run_id) ON DELETE CASCADE,
    workspace_repo_id TEXT NOT NULL REFERENCES workspace_repos(workspace_repo_id) ON DELETE CASCADE,
    before_ref TEXT NOT NULL,
    after_ref TEXT,
    created_at_ms INTEGER NOT NULL,
    UNIQUE(run_id, workspace_repo_id)
);

CREATE TABLE IF NOT EXISTS command_receipts (
    command_id TEXT PRIMARY KEY,
    command_kind TEXT NOT NULL,
    payload_hash TEXT NOT NULL,
    response_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS stream_events (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    scope TEXT NOT NULL,
    kind TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS pending_effects (
    effect_id TEXT PRIMARY KEY,
    effect_kind TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    status TEXT NOT NULL CHECK(status IN ('pending', 'done', 'failed')),
    created_at_ms INTEGER NOT NULL
);
