use super::*;

pub fn allowed_tool_names(conversation_kind: &str) -> &'static [&'static str] {
    macro_rules! tools {
        (write_task, $($tool:literal),* $(,)?) => { &[
            wiki::SEARCH, wiki::READ, wiki::UPSERT, wiki::DELETE, "attach_screenshot", "read_media",
            "list_tasks", "get_task", "create_task", "update_task", "add_task_comment", "update_task_comment",
            "link_session_task", "unlink_session_task", "link_task_artifact", "unlink_task_artifact",
            "link_task_pull_request", "unlink_task_pull_request", $($tool),*
        ] };
        (review_task, $($tool:literal),* $(,)?) => { &[
            wiki::SEARCH, wiki::READ, wiki::UPSERT, wiki::DELETE, "attach_screenshot", "read_media",
            "list_tasks", "get_task", "add_task_comment", $($tool),*
        ] };
        () => { &[wiki::SEARCH, wiki::READ, wiki::UPSERT, wiki::DELETE, "attach_screenshot", "read_media"] };
    }
    match conversation_kind {
        "session_main" => tools![
            write_task,
            "search_conversation_history",
            "query_repo_index",
            "refresh_repo_index",
            "checkout_repo",
            "list_session_repos",
            "acquire_repo_write_lock",
            "delegate_child",
            "start_review",
            "list_child_threads",
            "read_child_result",
            "list_artifact_topics",
            "list_artifacts",
            "read_artifact",
            "read_artifact_asset",
            "create_artifact",
            "update_artifact",
            "restore_artifact_revision",
        ],
        "session_child" => tools![
            write_task,
            "search_conversation_history",
            "query_repo_index",
            "refresh_repo_index",
            "checkout_repo",
            "list_session_repos",
            "acquire_repo_write_lock",
            "report_progress",
            "report_blocker",
            "list_artifact_topics",
            "list_artifacts",
            "read_artifact",
            "read_artifact_asset",
            "create_artifact",
            "update_artifact",
            "restore_artifact_revision",
        ],
        "session_review" => tools![
            review_task,
            "read_session_diff",
            "list_artifact_topics",
            "list_artifacts",
            "read_artifact",
            "read_artifact_asset",
        ],
        "pr_review" => tools![
            review_task,
            "read_pr_diff",
            "read_pr_comments",
            "draft_pr_comment",
            "materialize_pr_checkout",
            "list_artifact_topics",
            "list_artifacts",
            "read_artifact",
            "read_artifact_asset",
            "create_artifact",
            "update_artifact",
        ],
        "general" => tools![],
        _ => &[],
    }
}

pub(super) fn is_tool_allowed(conversation_kind: &str, tool_name: &str) -> bool {
    allowed_tool_names(conversation_kind).contains(&tool_name)
}

pub(super) fn requires_attempt(name: &str) -> bool {
    matches!(
        name,
        "search_conversation_history"
            | "attach_screenshot"
            | "read_media"
            | "create_artifact"
            | "update_artifact"
            | "restore_artifact_revision"
            | wiki::UPSERT
            | wiki::DELETE
            | pull_requests::DRAFT_COMMENT
            | "checkout_repo"
            | "acquire_repo_write_lock"
            | "refresh_repo_index"
            | "create_task"
            | "update_task"
            | "add_task_comment"
            | "update_task_comment"
            | "link_session_task"
            | "unlink_session_task"
            | "link_task_artifact"
            | "unlink_task_artifact"
            | "link_task_pull_request"
            | "unlink_task_pull_request"
    )
}

pub(super) fn tools_for_conversation_kind(
    conversation_kind: &str,
    attempt_scoped: bool,
) -> Vec<Value> {
    allowed_tool_names(conversation_kind)
        .iter()
        .filter(|&&name| attempt_scoped || !requires_attempt(name))
        .map(|name| tool_schema(name))
        .collect()
}

fn tool_schema(name: &str) -> Value {
    if let Some(schema) = tasks::schema(name) {
        return schema;
    }
    match name {
        "search_conversation_history" => json!({
            "name":name,
            "description":"Recover historical data only from this thread. Supply either a literal case-sensitive query (1–256 bytes) or 1–8 item IDs. Newest first, up to 8 matches / 8192 serialized bytes. Searches 128 timeline rows and the first 64 KiB per message. Repeat with returned before_seq for older results. Empty queries are rejected.",
            "inputSchema":{"type":"object","additionalProperties":false,
                "oneOf":[{"required":["query"]},{"required":["item_ids"]}],
                "properties":{"query":{"type":"string","minLength":1,"maxLength":256},
                "item_ids":{"type":"array","items":{"type":"string","maxLength":128},"uniqueItems":true,"minItems":1,"maxItems":8},
                "before_seq":{"type":"integer","minimum":1}}}
        }),
        "attach_screenshot" | "read_media" => media::schema(name),
        wiki::SEARCH | wiki::READ | wiki::UPSERT | wiki::DELETE => wiki::tool_schema(name),
        pull_requests::READ_DIFF
        | pull_requests::READ_COMMENTS
        | pull_requests::DRAFT_COMMENT
        | pull_requests::MATERIALIZE_CHECKOUT => pull_requests::tool_schema(name),
        "list_artifact_topics"
        | "list_artifacts"
        | "read_artifact"
        | "read_artifact_asset"
        | "create_artifact"
        | "update_artifact"
        | "restore_artifact_revision" => artifacts::tool_schema(name),
        "query_repo_index" => json!({
            "name": "query_repo_index",
            "description": "Read the workspace Repository Index markdown, staleness status, and live branch/commit head for each active workspace repository.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            },
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            }
        }),
        "refresh_repo_index" => json!({
            "name": "refresh_repo_index",
            "description": "Fetch current remote refs and rebuild the Repository Index. Workspace mirror branches and files stay in place.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tool_call_id": {
                        "type": "string",
                        "description": "Optional deterministic idempotency key within this attempt."
                    }
                },
                "additionalProperties": false
            },
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            }
        }),
        "checkout_repo" => json!({
            "name": name,
            "description": "Check out workspace repositories into this session and acquire write locks with before checkpoints. Use before editing a repository. A different branch_name creates a separate checkout. Use continue_branch=true with branch_name to fetch that branch from origin, or also supply source_session_id to copy only committed changes from that session, or pr_number for the exact GitHub PR head. Always use the returned path.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "repos": { "type": "array", "items": { "type": "string" }, "minItems": 1 },
                    "base_ref": { "type": "string" },
                    "branch_name": { "type": "string" },
                    "continue_branch": { "type": "boolean" },
                    "source_session_id": { "type": "string" },
                    "pr_number": { "type": "integer", "minimum": 1 }
                },
                "required": ["repos"],
                "additionalProperties": false
            }
        }),
        "list_session_repos" => json!({
            "name": name,
            "description": "List checked-out repositories, their branches, and write-lock holders.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        }),
        "acquire_repo_write_lock" => json!({
            "name": "acquire_repo_write_lock",
            "description": "Strictly non-blocking per-repo write-lock acquisition for the current session attempt. Returns status='acquired' (with baseline before checkpoint) if unlocked or already held, status='locked_by' naming the holding thread if another attempt owns the lock, or status='busy' if checkout I/O is currently in progress.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "repo": {
                        "type": "string",
                        "description": "Session repository name or workspace_repo_id."
                    },
                    "tool_call_id": {
                        "type": "string",
                        "description": "Optional deterministic idempotency key within this attempt."
                    }
                },
                "required": ["repo"],
                "additionalProperties": false
            },
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            }
        }),
        "delegate_child" => json!({
            "name": "delegate_child",
            "description": "Spawn an interactive session_child thread for parallel or cross-provider work within the session. Persists a durable delegation and queues the child until this session_main turn stops (never handing off locks mid-turn); disjoint target_repos execute in parallel once admitted while same-repo writers serialize.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "prompt": {
                        "type": "string",
                        "description": "Clear instruction for the delegated child thread."
                    },
                    "share_context":{"type":"boolean","description":"Explicitly share only the selected sources. Defaults to false."},
                    "brief_source_ids":{"type":"array","maxItems":4,"items":{"type":"string"},"description":"Delivered parent item IDs for text, or item_id#0 for its first exact reference. No automatic attachments."},
                    "title": {
                        "type": "string",
                        "description": "Optional concise human-readable title for the child thread."
                    },
                    "target_repos": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional list of session repository names or workspace_repo_ids to write-lock exclusively for this child (empty = read-only exploration)."
                    },
                    "provider_instance_id": {
                        "type": "string",
                        "description": "Optional provider_instance_id within the workspace's Profile. Omit to stay on session_main's current provider."
                    },
                    "provider": {
                        "type": "string",
                        "description": "Optional instance name or provider kind (codex, claude, antigravity/agy, scripted). Specifying a provider selects its defaults. Omit to stay on session_main's current provider."
                    },
                    "model": {
                        "type": "string",
                        "description": "Optional explicit model override for the child thread."
                    },
                    "effort": {
                        "type": "string",
                        "description": "Optional explicit effort override for the child thread."
                    },
                    "options_json": {
                        "type": "string",
                        "description": "Optional JSON object string of provider turn options."
                    },
                    "batch_id": {
                        "type": "string",
                        "description": "Optional batch identifier grouping sibling delegations; defaults to this turn's batch."
                    },
                    "wake_parent": {
                        "type": "boolean",
                        "description": "Automatically wake session_main once all delegations in batch_id succeed cleanly (default: true; bounded to wake_depth <= 3)."
                    },
                    "tool_call_id": {
                        "type": "string",
                        "description": "Optional deterministic idempotency key within this attempt."
                    }
                },
                "required": ["prompt"],
                "additionalProperties": false
            },
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            }
        }),
        "start_review" => json!({
            "name": "start_review",
            "description": "Start an independent fresh-context code review (`session_review`) in a full-layout disposable CoW snapshot of every session repository (zero implementation chat history). Locked repos pin strictly to their latest completed checkpoint (or base_oid) without reading live working trees; idle repos pin clean HEAD (with a protective review ref) or dirty working trees under refs/devcroft/reviews/<conversation-id>/<repo>. Runs in parallel with implementation.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "prompt": {
                        "type": "string",
                        "description": "Optional review focus or instructions for the independent reviewer."
                    },
                    "title": {
                        "type": "string",
                        "description": "Optional concise title for the review thread."
                    },
                    "target_repos": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional subset of session repository names or workspace_repo_ids to focus the review on (all sibling repos remain materialized for cross-repo builds/tests)."
                    },
                    "provider_instance_id": {
                        "type": "string",
                        "description": "Optional provider_instance_id within the workspace's Profile. Omit to stay on session_main's current provider."
                    },
                    "provider": {
                        "type": "string",
                        "description": "Optional instance name or provider kind (codex, claude, antigravity/agy, scripted). Specifying a provider selects its defaults. Omit to stay on session_main's current provider."
                    },
                    "model": {
                        "type": "string",
                        "description": "Optional explicit model override for the review thread."
                    },
                    "effort": {
                        "type": "string",
                        "description": "Optional explicit effort override for the review thread."
                    },
                    "options_json": {
                        "type": "string",
                        "description": "Optional JSON object string of provider turn options."
                    },
                    "tool_call_id": {
                        "type": "string",
                        "description": "Optional deterministic idempotency key within this attempt."
                    }
                },
                "additionalProperties": false
            },
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            }
        }),
        "read_session_diff" => json!({
            "name": "read_session_diff",
            "description": "Read the pinned repository diffs (`base_oid..pinned_oid`) for this `session_review` snapshot without inspecting live canonical working trees.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "repo": {
                        "type": "string",
                        "description": "Optional session repository name or workspace_repo_id filter."
                    },
                    "include_patch": {
                        "type": "boolean",
                        "description": "Include unified diff patch text for each repo (default: true)."
                    },
                    "include_unchanged": {
                        "type": "boolean",
                        "description": "Include unchanged sibling repositories in the response (default: false)."
                    }
                },
                "additionalProperties": false
            },
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            }
        }),
        "list_child_threads" => json!({
            "name": "list_child_threads",
            "description": "List child threads (session_child) in the current session along with their delegation status, active repo locks, queue counts, blockers, and summaries.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "include_settled": {
                        "type": "boolean",
                        "description": "Include completed/failed/cancelled child threads (default: true)."
                    },
                    "batch_id": {
                        "type": "string",
                        "description": "Optional delegation batch_id filter."
                    }
                },
                "additionalProperties": false
            },
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            }
        }),
        "read_child_result" => json!({
            "name": "read_child_result",
            "description": "Read detailed execution state, final assistant output, progress notes, blockers, pending approvals, and checkpoint diff stats for a child thread in this session.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "child_conversation_id": {
                        "type": "string",
                        "description": "Target session_child conversation_id."
                    },
                    "delegation_id": {
                        "type": "string",
                        "description": "Target delegation_id."
                    }
                },
                "additionalProperties": false
            },
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            }
        }),
        "report_progress" => json!({
            "name": "report_progress",
            "description": "Record an informational progress update for this child thread. Progress reports never end the attempt or settle the delegation.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "summary": {
                        "type": "string",
                        "description": "Concise progress summary."
                    },
                    "detail": {
                        "type": "string",
                        "description": "Optional additional detail."
                    },
                    "percent": {
                        "type": "integer",
                        "minimum": 0,
                        "maximum": 100,
                        "description": "Optional completion percentage (0-100)."
                    },
                    "tool_call_id": {
                        "type": "string",
                        "description": "Optional deterministic idempotency key within this attempt."
                    }
                },
                "required": ["summary"],
                "additionalProperties": false
            },
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            }
        }),
        "report_blocker" => json!({
            "name": "report_blocker",
            "description": "Report an explicit blocker requiring human input or decision. Surfaces immediately in session_main and the Inbox, marks a delegated child as blocked, and pauses automatic parent wake-up.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "reason": {
                        "type": "string",
                        "description": "Clear explanation of the blocker and what input is needed."
                    },
                    "suggested_options": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional suggested resolutions or choices for the developer."
                    },
                    "tool_call_id": {
                        "type": "string",
                        "description": "Optional deterministic idempotency key within this attempt."
                    }
                },
                "required": ["reason"],
                "additionalProperties": false
            },
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            }
        }),
        _ => json!({ "name": name }),
    }
}
