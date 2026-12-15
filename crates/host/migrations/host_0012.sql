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

CREATE TRIGGER invalidate_provider_models AFTER UPDATE OF provider, config_json ON provider_instances
WHEN OLD.provider <> NEW.provider OR OLD.config_json <> NEW.config_json
BEGIN
    DELETE FROM provider_model_catalogs WHERE provider_instance_id = OLD.provider_instance_id;
END;
