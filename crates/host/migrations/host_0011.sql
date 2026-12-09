ALTER TABLE inbox_items RENAME COLUMN task_id TO session_id;
ALTER TABLE general_attempts DROP COLUMN temp_dir;
