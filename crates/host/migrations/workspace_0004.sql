ALTER TABLE tasks ADD COLUMN description TEXT NOT NULL DEFAULT '';

UPDATE tasks
SET description = COALESCE((
    SELECT i.content
    FROM conversations c
    JOIN timeline_items i ON i.conversation_id = c.conversation_id
    WHERE c.task_id = tasks.task_id AND c.kind = 'task_main' AND i.kind = 'task_seed'
    ORDER BY i.item_seq
    LIMIT 1
), '');

UPDATE timeline_items
SET metadata_json = json_remove(
    json_set(metadata_json, '$.description', json_extract(metadata_json, '$.initial_prompt')),
    '$.initial_prompt'
)
WHERE kind = 'task_draft' AND json_type(metadata_json, '$.initial_prompt') = 'text';
