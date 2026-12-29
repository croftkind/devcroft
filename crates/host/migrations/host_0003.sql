DROP INDEX IF EXISTS idx_ws_stream_events_scope_seq;
CREATE INDEX IF NOT EXISTS idx_artifact_revisions_author ON artifact_revisions(author_conversation_id, created_at_ms);
CREATE INDEX IF NOT EXISTS idx_delegations_child_request ON delegations(child_request_id);
CREATE INDEX IF NOT EXISTS idx_delegations_child ON delegations(child_conversation_id, created_at_ms);
CREATE INDEX IF NOT EXISTS idx_delegations_parent ON delegations(parent_conversation_id);
CREATE INDEX IF NOT EXISTS idx_session_repos_lock ON session_repos(write_lock_attempt_id);
CREATE INDEX IF NOT EXISTS idx_work_requests_owner ON work_requests(owner_attempt_id);
CREATE INDEX IF NOT EXISTS idx_native_sessions_conversation ON native_sessions(conversation_id, provider_instance_id);
CREATE INDEX IF NOT EXISTS idx_conversations_session ON conversations(session_id);
CREATE INDEX IF NOT EXISTS idx_session_repo_path ON session_repos(session_id, canonical_rel_path);
CREATE INDEX IF NOT EXISTS idx_stream_workspace_seq ON stream_events(workspace_id, seq);

-- Global sequence numbers have gaps within a workspace. Track actual evictions
-- separately so an idle workspace cannot hide a gap in a busy workspace.
CREATE TABLE IF NOT EXISTS stream_retention (
    scope_key TEXT PRIMARY KEY,
    pending INTEGER NOT NULL DEFAULT 0,
    pruned_through INTEGER NOT NULL DEFAULT 0
);
CREATE TRIGGER IF NOT EXISTS clear_stream_retention AFTER DELETE ON workspaces
BEGIN DELETE FROM stream_retention WHERE scope_key = OLD.workspace_id; END;

CREATE INDEX IF NOT EXISTS idx_ws_workspace_repos ON workspace_repos(workspace_id);
CREATE INDEX IF NOT EXISTS idx_ws_sessions ON sessions(workspace_id);
CREATE INDEX IF NOT EXISTS idx_ws_session_repos ON session_repos(workspace_id, session_id);
CREATE INDEX IF NOT EXISTS idx_ws_checkout_sources ON checkout_sources(workspace_id);
CREATE INDEX IF NOT EXISTS idx_ws_tasks ON tasks(workspace_id, parent_task_id, archived_at_ms, status);
CREATE INDEX IF NOT EXISTS idx_ws_session_tasks ON session_tasks(workspace_id);
CREATE INDEX IF NOT EXISTS idx_ws_pull_requests ON pull_requests(workspace_id);
CREATE INDEX IF NOT EXISTS idx_ws_task_pull_requests ON task_pull_requests(workspace_id);
CREATE INDEX IF NOT EXISTS idx_ws_conversations ON conversations(workspace_id, session_id, created_at_ms);
CREATE INDEX IF NOT EXISTS idx_ws_task_comments ON task_comments(workspace_id, task_id, created_at_ms);
CREATE INDEX IF NOT EXISTS idx_ws_delegations ON delegations(workspace_id, command_id);
CREATE INDEX IF NOT EXISTS idx_ws_attempt_checkpoints ON attempt_checkpoints(workspace_id);
CREATE INDEX IF NOT EXISTS idx_ws_timeline_items ON timeline_items(workspace_id, conversation_id, item_seq);
CREATE INDEX IF NOT EXISTS idx_ws_native_sessions ON native_sessions(workspace_id);
CREATE INDEX IF NOT EXISTS idx_ws_runtime_requests ON runtime_requests(workspace_id);
CREATE INDEX IF NOT EXISTS idx_ws_artifacts ON artifacts(workspace_id);
CREATE INDEX IF NOT EXISTS idx_ws_artifact_revisions ON artifact_revisions(workspace_id);
CREATE INDEX IF NOT EXISTS idx_ws_artifact_revision_assets ON artifact_revision_assets(workspace_id);
CREATE INDEX IF NOT EXISTS idx_ws_session_artifacts ON session_artifacts(workspace_id);
CREATE INDEX IF NOT EXISTS idx_ws_task_artifacts ON task_artifacts(workspace_id);
CREATE INDEX IF NOT EXISTS idx_ws_pr_draft_comments ON pr_draft_comments(workspace_id);
CREATE INDEX IF NOT EXISTS idx_ws_pr_watch_rules ON pr_watch_rules(workspace_id);
CREATE INDEX IF NOT EXISTS idx_ws_work_requests ON work_requests(workspace_id, command_id);
CREATE INDEX IF NOT EXISTS idx_ws_attempts ON attempts(workspace_id, request_id, created_at_ms);
