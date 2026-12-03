CREATE TABLE provider_usage_snapshots (
    provider_instance_id TEXT PRIMARY KEY
        REFERENCES provider_instances(provider_instance_id) ON DELETE CASCADE,
    summary_json TEXT NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
