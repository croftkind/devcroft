ALTER TABLE pull_requests ADD COLUMN body TEXT NOT NULL DEFAULT '';
ALTER TABLE pull_requests ADD COLUMN is_draft INTEGER NOT NULL DEFAULT 0;
ALTER TABLE pull_requests ADD COLUMN review_decision TEXT NOT NULL DEFAULT '';
ALTER TABLE pull_requests ADD COLUMN participating INTEGER NOT NULL DEFAULT 0;
ALTER TABLE pull_requests ADD COLUMN repo_name TEXT NOT NULL DEFAULT '';
ALTER TABLE pull_requests ADD COLUMN updated_at_ms INTEGER NOT NULL DEFAULT 0;
ALTER TABLE pull_requests ADD COLUMN notification_fingerprint TEXT NOT NULL DEFAULT '';

ALTER TABLE pr_draft_comments ADD COLUMN submit_command_id TEXT NOT NULL DEFAULT '';
ALTER TABLE pr_draft_comments ADD COLUMN github_comment_id TEXT NOT NULL DEFAULT '';
ALTER TABLE pr_draft_comments ADD COLUMN github_review_id TEXT NOT NULL DEFAULT '';
ALTER TABLE pr_draft_comments ADD COLUMN submit_error TEXT NOT NULL DEFAULT '';
ALTER TABLE pr_draft_comments ADD COLUMN updated_at_ms INTEGER NOT NULL DEFAULT 0;
ALTER TABLE pr_draft_comments ADD COLUMN submitting_started_at_ms INTEGER NOT NULL DEFAULT 0;
