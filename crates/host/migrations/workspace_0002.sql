ALTER TABLE pull_requests ADD COLUMN authored_by_me INTEGER NOT NULL DEFAULT 0;
ALTER TABLE pull_requests ADD COLUMN review_requested INTEGER NOT NULL DEFAULT 0;
ALTER TABLE pull_requests ADD COLUMN labels_json TEXT NOT NULL DEFAULT '[]';
ALTER TABLE pull_requests ADD COLUMN additions INTEGER NOT NULL DEFAULT 0;
ALTER TABLE pull_requests ADD COLUMN deletions INTEGER NOT NULL DEFAULT 0;
ALTER TABLE pull_requests ADD COLUMN unresolved_threads INTEGER;
