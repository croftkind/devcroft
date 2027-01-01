CREATE TABLE profiles (
    profile_id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    gh_config_dir TEXT NOT NULL DEFAULT '',
    git_author_name TEXT NOT NULL DEFAULT '',
    git_author_email TEXT NOT NULL DEFAULT '',
    ssh_command TEXT NOT NULL DEFAULT '',
    instructions_md TEXT NOT NULL DEFAULT '',
    skills_dir TEXT NOT NULL DEFAULT '',
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    use_managed_github_config INTEGER NOT NULL DEFAULT 0
    CHECK (use_managed_github_config IN (0, 1)),
    github_host TEXT NOT NULL DEFAULT '',
    git_signing_format TEXT NOT NULL DEFAULT '',
    git_signing_key TEXT NOT NULL DEFAULT '',
    mcp_servers_json TEXT NOT NULL DEFAULT '[]'
);

CREATE TABLE provider_instances (
    provider_instance_id TEXT PRIMARY KEY,
    profile_id TEXT NOT NULL REFERENCES profiles(profile_id) ON DELETE CASCADE,
    provider TEXT NOT NULL CHECK(provider IN ('codex', 'claude', 'antigravity', 'opencode', 'scripted')),
    display_name TEXT NOT NULL,
    default_model TEXT NOT NULL DEFAULT '',
    default_effort TEXT NOT NULL DEFAULT '',
    config_json TEXT NOT NULL DEFAULT '{}',
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE inbox_items (
    inbox_item_id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL DEFAULT '',
    session_id TEXT NOT NULL DEFAULT '',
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

CREATE TABLE workspace_deletions (
    workspace_id TEXT PRIMARY KEY,
    created_at_ms INTEGER NOT NULL
);

CREATE TABLE profile_directories (
    profile_id TEXT PRIMARY KEY REFERENCES profiles(profile_id) ON DELETE CASCADE,
    directory_name TEXT NOT NULL UNIQUE
        CHECK(directory_name <> '' AND directory_name NOT GLOB '*[^a-z0-9-]*')
);

CREATE TABLE provider_usage_snapshots (
    provider_instance_id TEXT PRIMARY KEY
        REFERENCES provider_instances(provider_instance_id) ON DELETE CASCADE,
    summary_json TEXT NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE provider_model_catalogs (
    provider_instance_id TEXT PRIMARY KEY REFERENCES provider_instances(provider_instance_id) ON DELETE CASCADE,
    provider INTEGER NOT NULL,
    models_json TEXT NOT NULL,
    availability INTEGER NOT NULL,
    availability_detail TEXT NOT NULL,
    note TEXT NOT NULL,
    live INTEGER NOT NULL,
    fetched_at_ms INTEGER NOT NULL
);

CREATE TABLE workspaces (
    workspace_id TEXT PRIMARY KEY,
    profile_id TEXT NOT NULL REFERENCES profiles(profile_id) ON DELETE RESTRICT,
    name TEXT NOT NULL,
    repo_index_md TEXT NOT NULL DEFAULT '',
    repo_index_updated_at_ms INTEGER,
    next_task_number INTEGER NOT NULL DEFAULT 1,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    accent_color TEXT NOT NULL DEFAULT ''
);

CREATE TABLE workspace_cleanup_policies (
    workspace_id TEXT PRIMARY KEY DEFAULT (current_workspace()) REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
    auto_archive_merged_prs INTEGER NOT NULL DEFAULT 0 CHECK (auto_archive_merged_prs IN (0, 1)),
    merged_pr_grace_hours INTEGER NOT NULL DEFAULT 24 CHECK (merged_pr_grace_hours >= 0),
    auto_archive_idle_enabled INTEGER NOT NULL DEFAULT 0 CHECK (auto_archive_idle_enabled IN (0, 1)),
    idle_days INTEGER NOT NULL DEFAULT 14 CHECK (idle_days >= 1),
    prune_stale_pr_checkouts_enabled INTEGER NOT NULL DEFAULT 1 CHECK (prune_stale_pr_checkouts_enabled IN (0, 1)),
    pr_checkout_idle_days INTEGER NOT NULL DEFAULT 14 CHECK (pr_checkout_idle_days >= 1),
    updated_at_ms INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE workspace_repos (
    workspace_id TEXT NOT NULL DEFAULT (current_workspace()) REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
    workspace_repo_id TEXT PRIMARY KEY,
    repo_name TEXT NOT NULL,
    clone_url TEXT NOT NULL,
    discovery_rel_path TEXT NOT NULL,
    default_branch TEXT NOT NULL,
    indexed_commit_sha TEXT,
    removed_at_ms INTEGER,
    created_at_ms INTEGER NOT NULL
);

CREATE TABLE sessions (
    workspace_id TEXT NOT NULL DEFAULT (current_workspace()) REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
    session_id TEXT PRIMARY KEY,
    title TEXT NOT NULL DEFAULT '',
    session_rel_path TEXT NOT NULL,
    cleanup_op TEXT CHECK(cleanup_op IN ('archive', 'delete')),
    cleanup_phase TEXT NOT NULL DEFAULT 'active' CHECK(cleanup_phase IN ('active', 'archived')),
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    pinned INTEGER NOT NULL DEFAULT 0,
    title_manually_set INTEGER NOT NULL DEFAULT 1,
    CHECK(
        (cleanup_phase = 'active' AND cleanup_op IS NULL)
        OR (cleanup_phase = 'archived' AND cleanup_op IS 'archive')
    )
);

CREATE TABLE session_repos (
    workspace_id TEXT NOT NULL DEFAULT (current_workspace()) REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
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

CREATE TABLE tasks (
    workspace_id TEXT NOT NULL DEFAULT (current_workspace()) REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
    task_id TEXT PRIMARY KEY,
    task_number INTEGER NOT NULL,
    parent_task_id TEXT REFERENCES tasks(task_id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL DEFAULT 'todo' CHECK(status IN ('todo', 'in_progress', 'done')),
    sort_order INTEGER NOT NULL DEFAULT 0,
    archived_at_ms INTEGER,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE session_tasks (
    workspace_id TEXT NOT NULL DEFAULT (current_workspace()) REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
    session_id TEXT NOT NULL REFERENCES sessions(session_id) ON DELETE CASCADE,
    task_id TEXT NOT NULL REFERENCES tasks(task_id) ON DELETE CASCADE,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (session_id, task_id)
);

CREATE TABLE pull_requests (
    workspace_id TEXT NOT NULL DEFAULT (current_workspace()) REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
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
    authored_by_me INTEGER NOT NULL DEFAULT 0,
    review_requested INTEGER NOT NULL DEFAULT 0,
    labels_json TEXT NOT NULL DEFAULT '[]',
    additions INTEGER NOT NULL DEFAULT 0,
    deletions INTEGER NOT NULL DEFAULT 0, unresolved_threads INTEGER,
    UNIQUE(workspace_repo_id, pr_number)
);

CREATE TABLE task_pull_requests (
    workspace_id TEXT NOT NULL DEFAULT (current_workspace()) REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
    task_id TEXT NOT NULL REFERENCES tasks(task_id) ON DELETE CASCADE,
    pull_request_id TEXT NOT NULL REFERENCES pull_requests(pull_request_id) ON DELETE CASCADE,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (task_id, pull_request_id)
);

CREATE TABLE conversations (
    workspace_id TEXT DEFAULT (current_workspace()) REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
    conversation_id TEXT PRIMARY KEY,
    profile_id TEXT REFERENCES profiles(profile_id) ON DELETE RESTRICT,
    kind TEXT NOT NULL DEFAULT 'general' CHECK(kind IN ('general',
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
    CHECK((kind = 'general') = (workspace_id IS NULL)),
    CHECK((kind = 'general') = (profile_id IS NOT NULL)),
    CHECK(
        (kind = 'general' AND workspace_id IS NULL AND profile_id IS NOT NULL AND session_id IS NULL AND pull_request_id IS NULL)
        OR (kind = 'session_main' AND session_id IS NOT NULL AND parent_conversation_id IS NULL AND pull_request_id IS NULL)
        OR (kind IN ('session_child', 'session_review') AND session_id IS NOT NULL AND pull_request_id IS NULL)
        OR (kind = 'pr_review' AND session_id IS NULL AND pull_request_id IS NOT NULL)
    )
);

CREATE TABLE task_comments (
    workspace_id TEXT NOT NULL DEFAULT (current_workspace()) REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
    comment_id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES tasks(task_id) ON DELETE CASCADE,
    author_kind TEXT NOT NULL CHECK(author_kind IN ('user', 'agent', 'system')),
    author_label TEXT NOT NULL DEFAULT '',
    session_id TEXT REFERENCES sessions(session_id) ON DELETE SET NULL,
    conversation_id TEXT REFERENCES conversations(conversation_id) ON DELETE SET NULL,
    body TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE delegations (
    workspace_id TEXT NOT NULL DEFAULT (current_workspace()) REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
    delegation_id TEXT PRIMARY KEY,
    command_id TEXT NOT NULL,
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

CREATE TABLE attempt_checkpoints (
    workspace_id TEXT NOT NULL DEFAULT (current_workspace()) REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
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

CREATE TABLE timeline_items (
    workspace_id TEXT DEFAULT (current_workspace()) REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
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

CREATE TABLE native_sessions (
    workspace_id TEXT DEFAULT (current_workspace()) REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
    native_session_id TEXT PRIMARY KEY,
    conversation_id TEXT NOT NULL REFERENCES conversations(conversation_id) ON DELETE CASCADE,
    provider_instance_id TEXT NOT NULL,
    cwd TEXT NOT NULL,
    native_ref TEXT NOT NULL,
    observed_cache_ttl_ms INTEGER,
    coverage_item_seq INTEGER NOT NULL DEFAULT 0,
    last_scope_hash TEXT NOT NULL DEFAULT '',
    last_tasks_hash TEXT NOT NULL DEFAULT '',
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE runtime_requests (
    workspace_id TEXT DEFAULT (current_workspace()) REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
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

CREATE TABLE artifacts (
    workspace_id TEXT NOT NULL DEFAULT (current_workspace()) REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
    artifact_id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    mime_type TEXT NOT NULL,
    latest_rev INTEGER NOT NULL DEFAULT 1,
    created_by_conversation_id TEXT REFERENCES conversations(conversation_id) ON DELETE SET NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    archived_at_ms INTEGER
);

CREATE TABLE artifact_revisions (
    workspace_id TEXT NOT NULL DEFAULT (current_workspace()) REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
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

CREATE TABLE artifact_revision_assets (
    workspace_id TEXT NOT NULL DEFAULT (current_workspace()) REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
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

CREATE TABLE session_artifacts (
    workspace_id TEXT NOT NULL DEFAULT (current_workspace()) REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
    session_id TEXT NOT NULL REFERENCES sessions(session_id) ON DELETE CASCADE,
    artifact_id TEXT NOT NULL REFERENCES artifacts(artifact_id) ON DELETE CASCADE,
    relation TEXT NOT NULL CHECK(relation IN ('produced', 'consumed')),
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (session_id, artifact_id, relation)
);

CREATE TABLE task_artifacts (
    workspace_id TEXT NOT NULL DEFAULT (current_workspace()) REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
    task_id TEXT NOT NULL REFERENCES tasks(task_id) ON DELETE CASCADE,
    artifact_id TEXT NOT NULL REFERENCES artifacts(artifact_id) ON DELETE CASCADE,
    relation TEXT NOT NULL DEFAULT 'reference' CHECK(length(trim(relation)) > 0),
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (task_id, artifact_id, relation)
);

CREATE TABLE pr_draft_comments (
    workspace_id TEXT NOT NULL DEFAULT (current_workspace()) REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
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
    updated_at_ms INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE pr_watch_rules (
    workspace_id TEXT NOT NULL DEFAULT (current_workspace()) REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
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

CREATE TABLE stream_events (
    workspace_id TEXT DEFAULT (current_workspace()) REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    scope TEXT NOT NULL,
    kind TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
);

CREATE TABLE work_requests (
    workspace_id TEXT DEFAULT (current_workspace()) REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
    request_id TEXT PRIMARY KEY,
    command_id TEXT NOT NULL,
    conversation_id TEXT NOT NULL REFERENCES conversations(conversation_id) ON DELETE CASCADE,
    source_kind TEXT NOT NULL DEFAULT 'user' CHECK(source_kind IN ('user', 'parent_delegation', 'child_completion_wake', 'provider_proactive')),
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
    updated_at_ms INTEGER NOT NULL,
    owner_attempt_id TEXT REFERENCES attempts(attempt_id) ON DELETE SET NULL,
    cancelled_while_queued INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE attempts (
    workspace_id TEXT DEFAULT (current_workspace()) REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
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

CREATE TRIGGER invalidate_provider_models AFTER UPDATE OF provider, config_json ON provider_instances
WHEN OLD.provider <> NEW.provider OR OLD.config_json <> NEW.config_json
BEGIN
    DELETE FROM provider_model_catalogs WHERE provider_instance_id = OLD.provider_instance_id;
END;

CREATE UNIQUE INDEX idx_profiles_name_nocase
    ON profiles(name COLLATE NOCASE);

CREATE INDEX idx_provider_instances_profile
    ON provider_instances(profile_id, created_at_ms);

CREATE INDEX idx_inbox_items_open_updated
    ON inbox_items(resolved_at_ms, updated_at_ms DESC);

CREATE INDEX idx_host_stream_events_scope_seq
    ON stream_events(scope, seq);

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

CREATE UNIQUE INDEX idx_tasks_task_number ON tasks(COALESCE(workspace_id, ''), task_number);

CREATE UNIQUE INDEX idx_delegations_command_id ON delegations(COALESCE(workspace_id, ''), command_id);

CREATE UNIQUE INDEX idx_work_requests_command_id ON work_requests(COALESCE(workspace_id, ''), command_id);

CREATE UNIQUE INDEX idx_workspace_repos_active_name
    ON workspace_repos(workspace_id, repo_name) WHERE removed_at_ms IS NULL;

CREATE INDEX idx_tasks_parent
    ON tasks(parent_task_id, sort_order, task_number);

CREATE INDEX idx_tasks_status_archived
    ON tasks(archived_at_ms, status, updated_at_ms DESC);

CREATE INDEX idx_session_tasks_task
    ON session_tasks(task_id, created_at_ms DESC);

CREATE INDEX idx_task_pull_requests_pr
    ON task_pull_requests(pull_request_id);

CREATE UNIQUE INDEX idx_conversations_unique_session_main
    ON conversations(session_id) WHERE kind = 'session_main';

CREATE UNIQUE INDEX idx_conversations_unique_pr_review
    ON conversations(pull_request_id) WHERE kind = 'pr_review';

CREATE INDEX idx_task_comments_task_created
    ON task_comments(task_id, created_at_ms ASC);

CREATE INDEX idx_delegations_session_status
    ON delegations(session_id, status);

CREATE INDEX idx_runtime_requests_status
    ON runtime_requests(status, conversation_id);

CREATE INDEX idx_session_artifacts_artifact ON session_artifacts(artifact_id);

CREATE INDEX idx_task_artifacts_artifact
    ON task_artifacts(artifact_id);

CREATE UNIQUE INDEX idx_work_requests_one_running_per_conversation
    ON work_requests(conversation_id) WHERE status = 'running';

CREATE INDEX idx_work_requests_conv_created
    ON work_requests(conversation_id, created_at_ms);

CREATE UNIQUE INDEX idx_attempts_one_active_per_request
    ON attempts(request_id)
    WHERE status IN ('dispatching', 'running', 'background_running', 'waiting_for_input', 'cancelling');

CREATE INDEX idx_attempts_status
    ON attempts(status);

CREATE INDEX idx_general_profile ON conversations(profile_id, updated_at_ms DESC) WHERE workspace_id IS NULL;

CREATE TABLE background_tasks (
    conversation_id TEXT NOT NULL REFERENCES conversations(conversation_id) ON DELETE CASCADE,
    task_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    title TEXT NOT NULL,
    detail TEXT NOT NULL,
    started_at_ms INTEGER NOT NULL,
    PRIMARY KEY(conversation_id,task_id)
);
