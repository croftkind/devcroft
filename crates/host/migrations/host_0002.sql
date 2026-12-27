-- Session and checkpoint IDs identify working directories. The first checkout
-- keeps the original repository ID, including on upgraded databases.
CREATE TABLE checkout_sources (
    workspace_id TEXT NOT NULL DEFAULT (current_workspace()) REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
    checkout_id TEXT PRIMARY KEY,
    source_repo_id TEXT NOT NULL REFERENCES workspace_repos(workspace_repo_id) ON DELETE CASCADE,
    checkout_name TEXT NOT NULL,
    session_id TEXT REFERENCES sessions(session_id) ON DELETE CASCADE
);
INSERT INTO checkout_sources (workspace_id, checkout_id, source_repo_id, checkout_name)
    SELECT workspace_id, workspace_repo_id, workspace_repo_id, repo_name FROM workspace_repos;
CREATE TRIGGER register_primary_checkout AFTER INSERT ON workspace_repos BEGIN
    INSERT INTO checkout_sources (workspace_id, checkout_id, source_repo_id, checkout_name)
    VALUES (NEW.workspace_id, NEW.workspace_repo_id, NEW.workspace_repo_id, NEW.repo_name);
END;

ALTER TABLE session_repos RENAME TO old_session_repos;
CREATE TABLE session_repos (
    workspace_id TEXT NOT NULL DEFAULT (current_workspace()) REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
    session_id TEXT NOT NULL REFERENCES sessions(session_id) ON DELETE CASCADE,
    workspace_repo_id TEXT NOT NULL REFERENCES checkout_sources(checkout_id),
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
INSERT INTO session_repos SELECT * FROM old_session_repos ORDER BY rowid;
DROP TABLE old_session_repos;

ALTER TABLE attempt_checkpoints RENAME TO old_attempt_checkpoints;
CREATE TABLE attempt_checkpoints (
    workspace_id TEXT NOT NULL DEFAULT (current_workspace()) REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
    attempt_id TEXT NOT NULL REFERENCES attempts(attempt_id) ON DELETE CASCADE,
    workspace_repo_id TEXT NOT NULL REFERENCES checkout_sources(checkout_id),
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
INSERT INTO attempt_checkpoints SELECT * FROM old_attempt_checkpoints ORDER BY rowid;
DROP TABLE old_attempt_checkpoints;
