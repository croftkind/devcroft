ALTER TABLE profiles ADD COLUMN use_managed_github_config INTEGER NOT NULL DEFAULT 0
    CHECK (use_managed_github_config IN (0, 1));
