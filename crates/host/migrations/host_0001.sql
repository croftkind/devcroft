CREATE TABLE IF NOT EXISTS schema_migrations (
    version INTEGER PRIMARY KEY,
    applied_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS profiles (
    profile_id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    gh_config_dir TEXT NOT NULL DEFAULT '',
    git_author_name TEXT NOT NULL DEFAULT '',
    git_author_email TEXT NOT NULL DEFAULT '',
    ssh_command TEXT NOT NULL DEFAULT '',
    instructions_md TEXT NOT NULL DEFAULT '',
    skills_dir TEXT NOT NULL DEFAULT '',
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_profiles_name_nocase
    ON profiles(name COLLATE NOCASE);

CREATE TABLE IF NOT EXISTS provider_instances (
    provider_instance_id TEXT PRIMARY KEY,
    profile_id TEXT NOT NULL REFERENCES profiles(profile_id) ON DELETE CASCADE,
    provider TEXT NOT NULL CHECK(provider IN ('codex', 'claude', 'antigravity', 'scripted')),
    display_name TEXT NOT NULL,
    home_dir TEXT NOT NULL DEFAULT '',
    app_data_dir TEXT NOT NULL DEFAULT '',
    shared_default_account INTEGER NOT NULL DEFAULT 0,
    default_model TEXT NOT NULL DEFAULT '',
    default_effort TEXT NOT NULL DEFAULT '',
    config_json TEXT NOT NULL DEFAULT '{}',
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_provider_instances_profile
    ON provider_instances(profile_id, created_at_ms);

CREATE TABLE IF NOT EXISTS general_conversations (
    conversation_id TEXT PRIMARY KEY,
    profile_id TEXT NOT NULL REFERENCES profiles(profile_id) ON DELETE RESTRICT,
    title TEXT NOT NULL DEFAULT '',
    provider_instance_id TEXT NOT NULL DEFAULT '',
    revision INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_general_conversations_profile
    ON general_conversations(profile_id, updated_at_ms DESC);

CREATE TABLE IF NOT EXISTS general_work_requests (
    request_id TEXT PRIMARY KEY,
    command_id TEXT NOT NULL UNIQUE,
    conversation_id TEXT NOT NULL REFERENCES general_conversations(conversation_id) ON DELETE CASCADE,
    provider_instance_id TEXT NOT NULL,
    model TEXT NOT NULL,
    effort TEXT NOT NULL DEFAULT '',
    options_json TEXT NOT NULL DEFAULT '{}',
    anchors_json TEXT NOT NULL DEFAULT '[]',
    prompt TEXT NOT NULL,
    status TEXT NOT NULL CHECK(status IN (
        'queued', 'running', 'completed', 'failed', 'cancelled', 'interrupted', 'uncertain'
    )),
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_general_work_requests_one_running
    ON general_work_requests(conversation_id) WHERE status = 'running';

CREATE TABLE IF NOT EXISTS general_attempts (
    attempt_id TEXT PRIMARY KEY,
    request_id TEXT NOT NULL REFERENCES general_work_requests(request_id) ON DELETE CASCADE,
    attempt_no INTEGER NOT NULL,
    status TEXT NOT NULL CHECK(status IN (
        'dispatching', 'running', 'waiting_for_input', 'cancelling',
        'completed', 'failed', 'cancelled', 'interrupted', 'uncertain'
    )),
    cwd TEXT NOT NULL,
    temp_dir TEXT NOT NULL DEFAULT '',
    process_pid INTEGER,
    process_start_ms INTEGER,
    native_conversation_id TEXT NOT NULL DEFAULT '',
    native_turn_id TEXT NOT NULL DEFAULT '',
    summary TEXT NOT NULL DEFAULT '',
    error_message TEXT NOT NULL DEFAULT '',
    created_at_ms INTEGER NOT NULL,
    acknowledged_at_ms INTEGER,
    completed_at_ms INTEGER,
    UNIQUE(request_id, attempt_no)
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_general_attempts_one_active
    ON general_attempts(request_id)
    WHERE status IN ('dispatching', 'running', 'waiting_for_input', 'cancelling');

CREATE TABLE IF NOT EXISTS general_timeline_items (
    item_id TEXT PRIMARY KEY,
    conversation_id TEXT NOT NULL REFERENCES general_conversations(conversation_id) ON DELETE CASCADE,
    item_seq INTEGER NOT NULL,
    role TEXT NOT NULL,
    kind TEXT NOT NULL,
    content TEXT NOT NULL,
    anchors_json TEXT NOT NULL DEFAULT '[]',
    attempt_id TEXT REFERENCES general_attempts(attempt_id) ON DELETE SET NULL,
    metadata_json TEXT NOT NULL DEFAULT '{}',
    created_at_ms INTEGER NOT NULL,
    UNIQUE(conversation_id, item_seq)
);

CREATE TABLE IF NOT EXISTS general_native_sessions (
    native_session_id TEXT PRIMARY KEY,
    conversation_id TEXT NOT NULL REFERENCES general_conversations(conversation_id) ON DELETE CASCADE,
    provider_instance_id TEXT NOT NULL,
    cwd TEXT NOT NULL,
    native_ref TEXT NOT NULL,
    coverage_item_seq INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS general_runtime_requests (
    runtime_request_id TEXT PRIMARY KEY,
    attempt_id TEXT NOT NULL REFERENCES general_attempts(attempt_id) ON DELETE CASCADE,
    conversation_id TEXT NOT NULL REFERENCES general_conversations(conversation_id) ON DELETE CASCADE,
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
    UNIQUE(attempt_id, native_request_id)
);

CREATE TABLE IF NOT EXISTS inbox_items (
    inbox_item_id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL DEFAULT '',
    task_id TEXT NOT NULL DEFAULT '',
    conversation_id TEXT NOT NULL DEFAULT '',
    source_kind TEXT NOT NULL,
    source_id TEXT NOT NULL,
    severity TEXT NOT NULL DEFAULT 'attention' CHECK(severity IN ('info', 'attention', 'error')),
    title TEXT NOT NULL,
    body TEXT NOT NULL DEFAULT '',
    read_at_ms INTEGER,
    resolved_at_ms INTEGER,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    UNIQUE(workspace_id, source_kind, source_id)
);

CREATE INDEX IF NOT EXISTS idx_inbox_items_open_updated
    ON inbox_items(resolved_at_ms, updated_at_ms DESC);

CREATE TABLE IF NOT EXISTS workspace_deletions (
    workspace_id TEXT PRIMARY KEY,
    command_id TEXT NOT NULL,
    payload_hash TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS app_settings (
    key TEXT PRIMARY KEY,
    value_json TEXT NOT NULL,
    updated_at_ms INTEGER NOT NULL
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

CREATE INDEX IF NOT EXISTS idx_host_stream_events_scope_seq
    ON stream_events(scope, seq);
