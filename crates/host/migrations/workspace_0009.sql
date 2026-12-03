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
