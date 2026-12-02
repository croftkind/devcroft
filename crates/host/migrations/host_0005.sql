ALTER TABLE profiles ADD COLUMN agent_roles_json TEXT NOT NULL DEFAULT '[{"name":"worker","description":"Normal day-to-day implementation"},{"name":"expert-worker","description":"Complex or security-sensitive implementation"},{"name":"reviewer","description":"Normal day-to-day code review"},{"name":"expert-reviewer","description":"Complex, security-sensitive, or architectural review"}]';
ALTER TABLE profiles ADD COLUMN routing_rules_md TEXT NOT NULL DEFAULT '';
ALTER TABLE provider_instances ADD COLUMN role_bindings_json TEXT NOT NULL DEFAULT '[]';
