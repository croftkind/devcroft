CREATE TABLE IF NOT EXISTS schema_migrations (
    version INTEGER PRIMARY KEY,
    applied_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS workspace_meta (
    workspace_id TEXT PRIMARY KEY,
    profile_id TEXT NOT NULL,
    name TEXT NOT NULL,
    routing_rules_json TEXT NOT NULL DEFAULT '{}',
    repo_index_md TEXT NOT NULL DEFAULT '',
    repo_index_updated_at_ms INTEGER,
    next_task_number INTEGER NOT NULL DEFAULT 1,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS workspace_repos (
    workspace_repo_id TEXT PRIMARY KEY,
    repo_name TEXT NOT NULL,
    clone_url TEXT NOT NULL,
    discovery_rel_path TEXT NOT NULL,
    default_branch TEXT NOT NULL,
    indexed_commit_sha TEXT,
    removed_at_ms INTEGER,
    created_at_ms INTEGER NOT NULL
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_workspace_repos_active_name
    ON workspace_repos(repo_name) WHERE removed_at_ms IS NULL;

CREATE TABLE IF NOT EXISTS sessions (
    session_id TEXT PRIMARY KEY,
    title TEXT NOT NULL DEFAULT '',
    session_rel_path TEXT NOT NULL,
    cleanup_op TEXT CHECK(cleanup_op IN ('archive', 'delete')),
    cleanup_phase TEXT NOT NULL DEFAULT 'active' CHECK(cleanup_phase IN ('active', 'confirming', 'deleting_files', 'archived')),
    cleanup_command_id TEXT,
    cleanup_payload_hash TEXT,
    cleanup_delete_artifacts INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    CHECK(
        (cleanup_phase = 'active' AND cleanup_op IS NULL)
        OR (cleanup_phase = 'archived' AND cleanup_op IS 'archive')
        OR (cleanup_phase IN ('confirming', 'deleting_files') AND cleanup_op IS NOT NULL)
    )
);

CREATE TABLE IF NOT EXISTS session_repos (
    session_id TEXT NOT NULL REFERENCES sessions(session_id) ON DELETE CASCADE,
    workspace_repo_id TEXT NOT NULL REFERENCES workspace_repos(workspace_repo_id),
    strategy TEXT NOT NULL,
    canonical_rel_path TEXT NOT NULL,
    branch_name TEXT NOT NULL,
    base_ref TEXT NOT NULL,
    base_oid TEXT NOT NULL,
    checkout_phase TEXT NOT NULL CHECK(checkout_phase IN ('pending', 'ready', 'failed')),
    checkout_error TEXT,
    write_lock_attempt_id TEXT REFERENCES attempts(attempt_id) ON DELETE SET NULL,
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (session_id, workspace_repo_id)
);

CREATE TABLE IF NOT EXISTS tasks (
    task_id TEXT PRIMARY KEY,
    task_number INTEGER NOT NULL UNIQUE,
    parent_task_id TEXT REFERENCES tasks(task_id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL DEFAULT 'todo' CHECK(status IN ('todo', 'in_progress', 'done')),
    sort_order INTEGER NOT NULL DEFAULT 0,
    external_source TEXT,
    external_id TEXT,
    external_url TEXT,
    external_synced_at_ms INTEGER,
    archived_at_ms INTEGER,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_tasks_parent
    ON tasks(parent_task_id, sort_order, task_number);

CREATE INDEX IF NOT EXISTS idx_tasks_status_archived
    ON tasks(archived_at_ms, status, updated_at_ms DESC);

CREATE TABLE IF NOT EXISTS session_tasks (
    session_id TEXT NOT NULL REFERENCES sessions(session_id) ON DELETE CASCADE,
    task_id TEXT NOT NULL REFERENCES tasks(task_id) ON DELETE CASCADE,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (session_id, task_id)
);

CREATE INDEX IF NOT EXISTS idx_session_tasks_task
    ON session_tasks(task_id, created_at_ms DESC);

CREATE TABLE IF NOT EXISTS pull_requests (
    pull_request_id TEXT PRIMARY KEY,
    workspace_repo_id TEXT NOT NULL REFERENCES workspace_repos(workspace_repo_id) ON DELETE CASCADE,
    pr_number INTEGER NOT NULL,
    title TEXT NOT NULL,
    author TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('open', 'closed', 'merged')),
    base_ref TEXT NOT NULL,
    head_ref TEXT NOT NULL,
    base_oid TEXT NOT NULL,
    head_oid TEXT NOT NULL,
    watched INTEGER NOT NULL DEFAULT 0,
    session_id TEXT REFERENCES sessions(session_id) ON DELETE SET NULL,
    checks_json TEXT NOT NULL DEFAULT '[]',
    synced_at_ms INTEGER NOT NULL,
    url TEXT NOT NULL DEFAULT '',
    refresh_error TEXT NOT NULL DEFAULT '',
    body TEXT NOT NULL DEFAULT '',
    is_draft INTEGER NOT NULL DEFAULT 0,
    review_decision TEXT NOT NULL DEFAULT '',
    participating INTEGER NOT NULL DEFAULT 0,
    repo_name TEXT NOT NULL DEFAULT '',
    updated_at_ms INTEGER NOT NULL DEFAULT 0,
    notification_fingerprint TEXT NOT NULL DEFAULT '',
    UNIQUE(workspace_repo_id, pr_number)
);

CREATE TABLE IF NOT EXISTS task_pull_requests (
    task_id TEXT NOT NULL REFERENCES tasks(task_id) ON DELETE CASCADE,
    pull_request_id TEXT NOT NULL REFERENCES pull_requests(pull_request_id) ON DELETE CASCADE,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (task_id, pull_request_id)
);

CREATE INDEX IF NOT EXISTS idx_task_pull_requests_pr
    ON task_pull_requests(pull_request_id);

CREATE TABLE IF NOT EXISTS conversations (
    conversation_id TEXT PRIMARY KEY,
    kind TEXT NOT NULL CHECK(kind IN (
        'session_main', 'session_child', 'session_review', 'pr_review'
    )),
    session_id TEXT REFERENCES sessions(session_id) ON DELETE CASCADE,
    parent_conversation_id TEXT REFERENCES conversations(conversation_id) ON DELETE SET NULL,
    pull_request_id TEXT REFERENCES pull_requests(pull_request_id) ON DELETE CASCADE,
    title TEXT NOT NULL DEFAULT '',
    provider_instance_id TEXT NOT NULL DEFAULT '',
    pinned_refs_json TEXT NOT NULL DEFAULT '{}',
    snapshot_rel_path TEXT,
    revision INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    CHECK(
        (kind = 'session_main' AND session_id IS NOT NULL AND parent_conversation_id IS NULL AND pull_request_id IS NULL)
        OR (kind IN ('session_child', 'session_review') AND session_id IS NOT NULL AND pull_request_id IS NULL)
        OR (kind = 'pr_review' AND session_id IS NULL AND pull_request_id IS NOT NULL)
    )
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_conversations_unique_session_main
    ON conversations(session_id) WHERE kind = 'session_main';

CREATE UNIQUE INDEX IF NOT EXISTS idx_conversations_unique_pr_review
    ON conversations(pull_request_id) WHERE kind = 'pr_review';

CREATE TABLE IF NOT EXISTS task_comments (
    comment_id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES tasks(task_id) ON DELETE CASCADE,
    author_kind TEXT NOT NULL CHECK(author_kind IN ('user', 'agent', 'system')),
    author_label TEXT NOT NULL DEFAULT '',
    session_id TEXT REFERENCES sessions(session_id) ON DELETE SET NULL,
    conversation_id TEXT REFERENCES conversations(conversation_id) ON DELETE SET NULL,
    body TEXT NOT NULL,
    external_comment_id TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_task_comments_task_created
    ON task_comments(task_id, created_at_ms ASC);

CREATE TABLE IF NOT EXISTS work_requests (
    request_id TEXT PRIMARY KEY,
    command_id TEXT NOT NULL UNIQUE,
    conversation_id TEXT NOT NULL REFERENCES conversations(conversation_id) ON DELETE CASCADE,
    source_kind TEXT NOT NULL CHECK(source_kind IN ('user', 'parent_delegation', 'child_completion_wake')),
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

CREATE UNIQUE INDEX IF NOT EXISTS idx_work_requests_one_running_per_conversation
    ON work_requests(conversation_id) WHERE status = 'running';

CREATE INDEX IF NOT EXISTS idx_work_requests_conv_created
    ON work_requests(conversation_id, created_at_ms);

CREATE TABLE IF NOT EXISTS attempts (
    attempt_id TEXT PRIMARY KEY,
    request_id TEXT NOT NULL REFERENCES work_requests(request_id) ON DELETE CASCADE,
    attempt_no INTEGER NOT NULL,
    status TEXT NOT NULL CHECK(status IN (
        'dispatching', 'running', 'waiting_for_input', 'cancelling',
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

CREATE UNIQUE INDEX IF NOT EXISTS idx_attempts_one_active_per_request
    ON attempts(request_id)
    WHERE status IN ('dispatching', 'running', 'waiting_for_input', 'cancelling');

CREATE INDEX IF NOT EXISTS idx_attempts_status
    ON attempts(status);

CREATE TABLE IF NOT EXISTS delegations (
    delegation_id TEXT PRIMARY KEY,
    command_id TEXT NOT NULL UNIQUE,
    session_id TEXT NOT NULL REFERENCES sessions(session_id) ON DELETE CASCADE,
    parent_conversation_id TEXT NOT NULL REFERENCES conversations(conversation_id) ON DELETE CASCADE,
    parent_attempt_id TEXT REFERENCES attempts(attempt_id) ON DELETE SET NULL,
    child_conversation_id TEXT NOT NULL REFERENCES conversations(conversation_id) ON DELETE CASCADE,
    child_request_id TEXT NOT NULL REFERENCES work_requests(request_id) ON DELETE CASCADE,
    batch_id TEXT NOT NULL,
    wake_parent INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL DEFAULT 'active' CHECK(status IN ('active', 'completed', 'blocked', 'failed', 'cancelled')),
    result_summary TEXT NOT NULL DEFAULT '',
    created_at_ms INTEGER NOT NULL,
    settled_at_ms INTEGER
);

CREATE INDEX IF NOT EXISTS idx_delegations_session_status
    ON delegations(session_id, status);

CREATE TABLE IF NOT EXISTS attempt_checkpoints (
    attempt_id TEXT NOT NULL REFERENCES attempts(attempt_id) ON DELETE CASCADE,
    workspace_repo_id TEXT NOT NULL REFERENCES workspace_repos(workspace_repo_id),
    canonical_rel_path TEXT NOT NULL,
    before_ref TEXT NOT NULL,
    after_ref TEXT,
    before_oid TEXT NOT NULL,
    before_head_oid TEXT NOT NULL,
    after_oid TEXT,
    head_oid TEXT,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (attempt_id, workspace_repo_id)
);

CREATE TABLE IF NOT EXISTS timeline_items (
    item_id TEXT PRIMARY KEY,
    conversation_id TEXT NOT NULL REFERENCES conversations(conversation_id) ON DELETE CASCADE,
    item_seq INTEGER NOT NULL,
    role TEXT NOT NULL,
    kind TEXT NOT NULL,
    content TEXT NOT NULL,
    anchors_json TEXT NOT NULL DEFAULT '[]',
    attempt_id TEXT REFERENCES attempts(attempt_id) ON DELETE SET NULL,
    metadata_json TEXT NOT NULL DEFAULT '{}',
    created_at_ms INTEGER NOT NULL,
    UNIQUE(conversation_id, item_seq)
);

CREATE TABLE IF NOT EXISTS native_sessions (
    native_session_id TEXT PRIMARY KEY,
    conversation_id TEXT NOT NULL REFERENCES conversations(conversation_id) ON DELETE CASCADE,
    provider_instance_id TEXT NOT NULL,
    cwd TEXT NOT NULL,
    native_ref TEXT NOT NULL,
    coverage_item_seq INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS runtime_requests (
    runtime_request_id TEXT PRIMARY KEY,
    attempt_id TEXT NOT NULL REFERENCES attempts(attempt_id) ON DELETE CASCADE,
    conversation_id TEXT NOT NULL REFERENCES conversations(conversation_id) ON DELETE CASCADE,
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

CREATE INDEX IF NOT EXISTS idx_runtime_requests_status
    ON runtime_requests(status, conversation_id);

CREATE TABLE IF NOT EXISTS artifacts (
    artifact_id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    mime_type TEXT NOT NULL,
    latest_rev INTEGER NOT NULL DEFAULT 1,
    created_by_conversation_id TEXT REFERENCES conversations(conversation_id) ON DELETE SET NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    archived_at_ms INTEGER
);

CREATE TABLE IF NOT EXISTS artifact_revisions (
    artifact_id TEXT NOT NULL REFERENCES artifacts(artifact_id) ON DELETE CASCADE,
    rev INTEGER NOT NULL,
    storage_rel_path TEXT NOT NULL,
    summary TEXT NOT NULL DEFAULT '',
    created_at_ms INTEGER NOT NULL,
    author_kind TEXT NOT NULL DEFAULT 'unknown' CHECK (author_kind IN ('unknown', 'user', 'agent')),
    author_conversation_id TEXT NOT NULL DEFAULT '',
    author_attempt_id TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (artifact_id, rev)
);

CREATE TABLE IF NOT EXISTS artifact_revision_assets (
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

CREATE TABLE IF NOT EXISTS session_artifacts (
    session_id TEXT NOT NULL REFERENCES sessions(session_id) ON DELETE CASCADE,
    artifact_id TEXT NOT NULL REFERENCES artifacts(artifact_id) ON DELETE CASCADE,
    relation TEXT NOT NULL CHECK(relation IN ('produced', 'consumed')),
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (session_id, artifact_id, relation)
);
CREATE INDEX IF NOT EXISTS idx_session_artifacts_artifact ON session_artifacts(artifact_id);

CREATE TABLE IF NOT EXISTS task_artifacts (
    task_id TEXT NOT NULL REFERENCES tasks(task_id) ON DELETE CASCADE,
    artifact_id TEXT NOT NULL REFERENCES artifacts(artifact_id) ON DELETE CASCADE,
    relation TEXT NOT NULL DEFAULT 'reference' CHECK(length(trim(relation)) > 0),
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (task_id, artifact_id, relation)
);

CREATE INDEX IF NOT EXISTS idx_task_artifacts_artifact
    ON task_artifacts(artifact_id);

CREATE TABLE IF NOT EXISTS pr_draft_comments (
    draft_id TEXT PRIMARY KEY,
    pull_request_id TEXT NOT NULL REFERENCES pull_requests(pull_request_id) ON DELETE CASCADE,
    author_kind TEXT NOT NULL CHECK(author_kind IN ('user', 'agent')),
    head_oid TEXT NOT NULL,
    file_path TEXT NOT NULL,
    line_start INTEGER NOT NULL,
    line_end INTEGER NOT NULL,
    side TEXT NOT NULL DEFAULT 'RIGHT',
    body TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'draft' CHECK(status IN ('draft', 'submitting', 'submitted', 'discarded')),
    created_at_ms INTEGER NOT NULL,
    submit_command_id TEXT NOT NULL DEFAULT '',
    github_comment_id TEXT NOT NULL DEFAULT '',
    github_review_id TEXT NOT NULL DEFAULT '',
    submit_error TEXT NOT NULL DEFAULT '',
    updated_at_ms INTEGER NOT NULL DEFAULT 0,
    submitting_started_at_ms INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS pr_watch_rules (
    rule_id TEXT PRIMARY KEY,
    rule_kind TEXT NOT NULL CHECK(rule_kind IN (
        'authored_by_me', 'review_requested', 'all_in_repo', 'author', 'label'
    )),
    workspace_repo_id TEXT NOT NULL DEFAULT '',
    match_value TEXT NOT NULL DEFAULT '',
    auto_watch INTEGER NOT NULL DEFAULT 1,
    include_drafts INTEGER NOT NULL DEFAULT 0,
    enabled INTEGER NOT NULL DEFAULT 1,
    created_at_ms INTEGER NOT NULL,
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

CREATE INDEX IF NOT EXISTS idx_ws_stream_events_scope_seq
    ON stream_events(scope, seq);
