ALTER TABLE workspace_meta ADD COLUMN accent_color TEXT NOT NULL DEFAULT '';
UPDATE workspace_meta SET accent_color = json_extract(routing_rules_json, '$.accentColor')
WHERE json_type(routing_rules_json, '$.accentColor') = 'text';
ALTER TABLE workspace_meta DROP COLUMN routing_rules_json;
