# Claude Code 2.1.332 live observations

Authenticated macOS CLI in disposable directories. Each JSONL preserves ordered
selected stdout fields. IDs are stable replacements within a file. Assistant
blocks, partials, control responses, usage, paths, most text and unrelated
system frames are omitted. These are projections, not input for a full CLI replay.

```
claude --print --input-format stream-json --output-format stream-json --verbose --include-partial-messages --permission-prompt-tool stdio --replay-user-messages --system-prompt-snapshot off --strict-mcp-config --mcp-config '{"mcpServers":{"probe":{"command":"python3","args":["mcp.py"]}}}' --append-system-prompt 'Current codeword is blue'
```

The stdio server advertised a no-argument ping returning pong. Initialize
before sending a UUID-tagged user message. Keep stdin open.

* normal/fail ran background Bash sleep 12 followed by echo ok or exit 1.
  Both gave a foreground result, task_updated (patch), task_notification
  (completed/failed) then init and an autonomous result without further stdin.
  No progress heartbeat is required. The uuid run with CLAUDE_AUTO_BACKGROUND_TASKS=1
  and the guard below also woke. Replayed user UUID matched input.
* agent/agentfail delegated those commands. Agent emitted task_progress.
  Nested Bash had its own ID and status. The agent reporting a failed
  command still completed successfully. Never infer agent failure from
  a child exit code. agentstop used stop_task on start and got stopped.
* stop sent another foreground prompt, then stop_task 500 ms later.
  Bash reported stopped and foreground counting finished normally.
  In race the second prompt arrived about 50 ms before Bash completion.
  Notification preceded the replay, then one RACE result and one separate
  autonomous result. Use replay UUID for attribution, never init alone.
* A spontaneous Bash touch marker and MCP ping ran without can_use_tool.
  In guard, initialize included hooks.PreToolUse = [{"hookCallbackIds":["guard"]}].
  Holding hook_callback for two seconds kept marker absent until response.
  MCP tools/call params carried name, arguments and _meta with
  claudecode/toolUseId and progressToken, no explicit task/turn ID.
* On stdin close, interrupt plus close (cancel), stop_task plus close and
  SIGKILL of the leader (crash), kill(-pgid, 0) found no group 250 ms
  after wait. This cannot rule out detached descendants. Always verify cleanup.
* resume repeated the codeword prompt with --resume <session-id> and changed
  the appended codeword to green. Replies changed from blue to green.

## v1 decision

Proceed with tracked work under one retained owner only. Require the
PreToolUse callback as well as permission gating, bound admission time
below hook timeout and terminate on denial or ambiguity. Do not rely on
output buffering to prevent execution. Keep MCP fenced by the host.
No synthetic wake needed on this version. These samples do not establish
guarantees across CLI versions or cover an internal Agent service failure.
