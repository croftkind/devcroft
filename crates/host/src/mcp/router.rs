use super::schema::{is_tool_allowed, requires_attempt, tools_for_conversation_kind};
use super::*;

pub(super) enum McpToolResult {
    Json(Value),
    Image(Value),
}
pub(super) struct RecentCall {
    attempt: String,
    id: String,
    fingerprint: String,
    value: Value,
}

impl McpServer {
    pub(super) async fn handle_jsonrpc(self: &Arc<Self>, token: &str, body: &[u8]) -> HttpResponse {
        let parsed: Value = match serde_json::from_slice(body) {
            Ok(v) => v,
            Err(err) => {
                return jsonrpc_http_response(
                    400,
                    None,
                    json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": {
                            "code": -32700,
                            "message": format!("Parse error: {err}"),
                        }
                    }),
                );
            }
        };

        let Some(obj) = parsed.as_object() else {
            return jsonrpc_http_response(
                400,
                None,
                json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": {
                        "code": -32600,
                        "message": "Invalid Request: expected JSON-RPC object",
                    }
                }),
            );
        };

        let req_id = obj.get("id").cloned();
        let Some(method) = obj.get("method").and_then(Value::as_str) else {
            return jsonrpc_http_response(
                400,
                None,
                json!({
                    "jsonrpc": "2.0",
                    "id": req_id.unwrap_or(Value::Null),
                    "error": {
                        "code": -32600,
                        "message": "Invalid Request: missing method",
                    }
                }),
            );
        };
        let params = obj.get("params").cloned().unwrap_or_else(|| json!({}));

        let guard = match self.begin_authorized_call(token) {
            Ok(guard) => guard,
            Err(AuthFailure::Unauthorized(msg)) => {
                return jsonrpc_http_response(
                    401,
                    None,
                    json!({
                        "jsonrpc": "2.0",
                        "id": req_id.unwrap_or(Value::Null),
                        "error": {
                            "code": -32001,
                            "message": msg,
                        }
                    }),
                );
            }
            Err(AuthFailure::Fenced(msg)) => {
                return jsonrpc_http_response(
                    403,
                    None,
                    json!({
                        "jsonrpc": "2.0",
                        "id": req_id.unwrap_or(Value::Null),
                        "error": {
                            "code": -32001,
                            "message": msg,
                        }
                    }),
                );
            }
        };

        // Notifications (no `id` or `notifications/*`) receive 202 Accepted per Streamable HTTP spec.
        if req_id.is_none() || method.starts_with("notifications/") {
            return response(202, Some(token.to_owned()), Vec::new());
        }
        let id = req_id.unwrap_or(Value::Null);

        match method {
            "initialize" => {
                let requested_version = params
                    .get("protocolVersion")
                    .and_then(Value::as_str)
                    .unwrap_or("2025-03-26");
                let protocol_version = match requested_version {
                    "2024-11-05" | "2025-03-26" | "2025-06-18" => requested_version,
                    _ => "2025-03-26",
                };
                jsonrpc_http_response(
                    200,
                    Some(token.to_owned()),
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "protocolVersion": protocol_version,
                            "capabilities": {
                                "tools": { "listChanged": false }
                            },
                            "serverInfo": {
                                "name": "devcroft-host",
                                "version": env!("CARGO_PKG_VERSION"),
                            }
                        }
                    }),
                )
            }
            "ping" => jsonrpc_http_response(
                200,
                Some(token.to_owned()),
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {}
                }),
            ),
            "tools/list" => {
                let tools = tools_for_conversation_kind(
                    &guard.context.conversation_kind,
                    guard.attempt_scoped,
                );
                jsonrpc_http_response(
                    200,
                    Some(token.to_owned()),
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "tools": tools
                        }
                    }),
                )
            }
            "tools/call" => {
                let Some(tool_name) = params.get("name").and_then(Value::as_str) else {
                    return jsonrpc_http_response(
                        200,
                        Some(token.to_owned()),
                        json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "error": {
                                "code": -32602,
                                "message": "Invalid params: missing tool name",
                            }
                        }),
                    );
                };
                if !is_tool_allowed(&guard.context.conversation_kind, tool_name) {
                    return jsonrpc_http_response(
                        200,
                        Some(token.to_owned()),
                        json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "error": {
                                "code": -32601,
                                "message": format!(
                                    "tool '{tool_name}' is not permitted for conversation kind '{}'",
                                    guard.context.conversation_kind
                                ),
                            }
                        }),
                    );
                }
                if requires_attempt(tool_name) && !guard.attempt_scoped {
                    return jsonrpc_http_response(
                        200,
                        Some(token.to_owned()),
                        json!({"jsonrpc": "2.0", "id": id, "error": {
                            "code": -32601, "message": format!("{tool_name} requires an attempt-scoped lease")
                        }}),
                    );
                }

                let arguments = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                if !arguments.is_object() {
                    return jsonrpc_http_response(
                        200,
                        Some(token.to_owned()),
                        json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "error": {
                                "code": -32602,
                                "message": "Invalid params: tool arguments must be a JSON object",
                            }
                        }),
                    );
                }

                let tool_call_id = crate::orchestrator::trace::provider_id(&extract_tool_call_id(
                    &params, &arguments, &id,
                ));
                let workspaces = Arc::clone(&self.workspaces);
                let content = Arc::clone(&self.content);
                let wiki = Arc::clone(&self.wiki);
                let tasks = Arc::clone(&self.tasks);
                let pull_requests_mgr = Arc::clone(&self.pull_requests);
                let orchestrator = self.upgrade_orchestrator();
                let ctx = guard.context.clone();
                let tool_name_owned = tool_name.to_owned();
                #[cfg(any(test, feature = "dev-seed"))]
                let hook = self
                    .test_hooks()
                    .and_then(|h| h.before_tool_execute.clone());

                // A transport disconnect can lose a successful tool response. Only replay
                // mutations in the same live attempt, never reads or transient errors.
                let cacheable = !ctx.attempt_id.is_empty()
                    && matches!(
                        tool_name,
                        "delegate_child"
                            | "start_review"
                            | "report_progress"
                            | "report_blocker"
                            | "acquire_repo_write_lock"
                            | "attach_screenshot"
                            | "create_artifact"
                            | "update_artifact"
                            | "restore_artifact_revision"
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
                            | pull_requests::DRAFT_COMMENT
                    );
                let key = cacheable.then(|| {
                    (
                        ctx.attempt_id.clone(),
                        tool_call_id.clone(),
                        crate::error::hash_payload(&json!([tool_name, arguments])),
                    )
                });
                let cached = key.as_ref().and_then(|(attempt, id, fingerprint)| {
                    let state = self.state.lock().expect("MCP state");
                    let call = state
                        .recent_calls
                        .iter()
                        .find(|entry| entry.attempt == *attempt && entry.id == *id)?;
                    if call.fingerprint != *fingerprint {
                        return Some(Err(HostError::CommandConflict(
                            "tool_call_id reused with different arguments".into(),
                        )));
                    }
                    let mut value = call.value.clone();
                    if let Some(flag) = value.get_mut("deduplicated") {
                        *flag = Value::Bool(true);
                    }
                    Some(Ok(value))
                });
                let replay = cached.is_some();
                let call_res = if let Some(result) = cached {
                    Ok(result.map(McpToolResult::Json))
                } else if matches!(
                    tool_name,
                    pull_requests::READ_DIFF
                        | pull_requests::READ_COMMENTS
                        | pull_requests::DRAFT_COMMENT
                        | pull_requests::MATERIALIZE_CHECKOUT
                ) {
                    #[cfg(any(test, feature = "dev-seed"))]
                    if let Some(hook) = hook {
                        let att_for_hook = ctx.attempt_id.clone();
                        let name_for_hook = tool_name_owned.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            hook(&att_for_hook, &name_for_hook);
                        })
                        .await;
                    }
                    let res = pull_requests::execute(
                        &pull_requests_mgr,
                        &ctx,
                        &tool_name_owned,
                        &arguments,
                    )
                    .await;
                    Ok(res.map(McpToolResult::Json))
                } else if tool_name == "start_review" {
                    let shared_command_id = format!("mcp:{}:{tool_call_id}", ctx.attempt_id);
                    #[cfg(any(test, feature = "dev-seed"))]
                    if let Some(hook) = hook {
                        let att_for_hook = ctx.attempt_id.clone();
                        let name_for_hook = tool_name_owned.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            hook(&att_for_hook, &name_for_hook);
                        })
                        .await;
                    }
                    let parsed = parse_start_review_input(&arguments);
                    let res = match (orchestrator, parsed) {
                        (None, _) => Err(HostError::FailedPrecondition(
                            "host orchestrator is not attached or is shutting down".to_owned(),
                        )),
                        (_, Err(err)) => Err(err),
                        (Some(orch), Ok(input)) => {
                            orch.mcp_start_review_and_admit(ctx, input, shared_command_id)
                                .await
                        }
                    };
                    Ok(res.map(McpToolResult::Json))
                } else {
                    let rpc_id = id.clone();
                    let permit = if matches!(tool_name, "attach_screenshot" | "read_media") {
                        Some(crate::content::media::IMAGE_JOBS.acquire().await.unwrap())
                    } else {
                        None
                    };
                    tokio::task::spawn_blocking(move || {
                        let _permit = permit;
                        if tool_name_owned == "read_media" {
                            return media::read(&content, &ctx, &arguments, &rpc_id);
                        }
                        #[cfg(any(test, feature = "dev-seed"))]
                        if let Some(hook) = hook {
                            hook(&ctx.attempt_id, &tool_name_owned);
                        }
                        execute_mcp_tool(
                            &workspaces,
                            &content,
                            &wiki,
                            &tasks,
                            orchestrator.as_deref(),
                            &ctx,
                            &tool_name_owned,
                            &arguments,
                            &tool_call_id,
                        )
                        .map(McpToolResult::Json)
                    })
                    .await
                };

                if !replay
                    && let Some((attempt, id, fingerprint)) = key
                    && let Ok(Ok(McpToolResult::Json(value))) = &call_res
                    && value.to_string().len() <= 128 * 1024
                {
                    let mut state = self.state.lock().expect("MCP state");
                    if state.recent_calls.len() >= 64 {
                        state.recent_calls.pop_front();
                    }
                    state.recent_calls.push_back(RecentCall {
                        attempt,
                        id,
                        fingerprint,
                        value: value.clone(),
                    });
                }
                // Hold `guard` alive through execution completion before dropping.
                drop(guard);

                let tool_result = match call_res {
                    Ok(Ok(McpToolResult::Image(response))) => {
                        return jsonrpc_http_response(200, Some(token.to_owned()), response);
                    }
                    Ok(Ok(McpToolResult::Json(value))) => {
                        let text = if tool_name == "search_conversation_history" {
                            value.to_string()
                        } else {
                            serde_json::to_string_pretty(&value)
                                .unwrap_or_else(|_| value.to_string())
                        };
                        json!({
                            "content": [{ "type": "text", "text": text }],
                            "structuredContent": value,
                            "isError": false
                        })
                    }
                    Ok(Err(host_err)) => {
                        let (code, message) = host_error_code_and_message(&host_err);
                        let err_payload = json!({
                            "error": {
                                "code": code,
                                "message": message,
                            }
                        });
                        let text = serde_json::to_string_pretty(&err_payload)
                            .unwrap_or_else(|_| err_payload.to_string());
                        json!({
                            "content": [{ "type": "text", "text": text }],
                            "structuredContent": err_payload,
                            "isError": true
                        })
                    }
                    Err(join_err) => {
                        let err_payload = json!({
                            "error": {
                                "code": "internal",
                                "message": format!("MCP tool worker panicked: {join_err}"),
                            }
                        });
                        json!({
                            "content": [{ "type": "text", "text": err_payload.to_string() }],
                            "structuredContent": err_payload,
                            "isError": true
                        })
                    }
                };

                jsonrpc_http_response(
                    200,
                    Some(token.to_owned()),
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": tool_result
                    }),
                )
            }
            _ => jsonrpc_http_response(
                200,
                Some(token.to_owned()),
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {
                        "code": -32601,
                        "message": format!("Method not found: {method}"),
                    }
                }),
            ),
        }
    }
}

fn extract_tool_call_id(params: &Value, arguments: &Value, rpc_id: &Value) -> String {
    if let Some(id) = arguments
        .get("tool_call_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return id.to_owned();
    }
    if let Some(meta) = params.get("_meta").and_then(Value::as_object)
        && let Some(id) = meta
            .get("tool_call_id")
            .or_else(|| meta.get("call_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        return id.to_owned();
    }
    match rpc_id {
        Value::String(s) if !s.trim().is_empty() => format!("rpc-{}", s.trim()),
        Value::Number(n) => format!("rpc-{n}"),
        _ => format!("ephemeral-{}", Uuid::new_v4()),
    }
}

fn host_error_code_and_message(err: &HostError) -> (&'static str, String) {
    match err {
        HostError::InvalidArgument(msg) => ("invalid_argument", msg.clone()),
        HostError::CommandConflict(msg) => ("command_conflict", msg.clone()),
        HostError::NotFound(msg) => ("not_found", msg.clone()),
        HostError::FailedPrecondition(msg) => ("failed_precondition", msg.clone()),
        HostError::Unimplemented(msg) => ("unimplemented", msg.clone()),
        HostError::Internal(inner) => ("internal", format!("{inner:#}")),
    }
}
