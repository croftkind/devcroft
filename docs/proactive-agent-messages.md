# Proactive Agent Messages & Persistent Provider Sessions Proposal

This proposal defines how `devcroft-next` supports **proactive agent messages and provider-native background work**—such as Claude launching background tests, builds, or a background review subagent, finishing the current foreground response, and later reporting results autonomously—across `crates/agent-runtime`, `crates/host`, `crates/protocol`, `crates/client`, and `desktop/`.

Per [AGENTS.md](../AGENTS.md), this design optimizes for clarity and clean invariants with **no backward-compatibility shims**.

---

## 1. Problem Statement

Today, all provider adapters (`ClaudeAdapter`, `CodexAdapter`, `AntigravityAdapter`) use a **one-process-per-turn** model (`ProviderAdapter::dispatch_turn` in `crates/agent-runtime/src/lib.rs`):

1. Each turn spawns a fresh provider subprocess in its own process group (`process_group(0)` / `setsid`), optionally resuming a persisted `native_sessions` reference.
2. As soon as the provider emits its turn-terminal event (e.g., Claude's `"result"` frame), the adapter immediately calls `shutdown_child(...)`, closing `stdin` and terminating/reaping the **entire process group**—killing any background shell commands or subagents spawned during the turn.
3. If the process group fails to exit cleanly, the host marks the attempt `uncertain` and retains repository write locks until resolved.

Because no provider process survives beyond the first `"result"`, an agent cannot keep background tasks running inside its CLI or proactively deliver results once those checks complete.

*(Note: Devcroft already supports host-orchestrated background work via `delegate_child` with `wake_parent: true` and `start_review`. This proposal specifically addresses **provider-native** background tasks and proactive turns within a single conversation.)*

---

## 2. First-Release (v1) Decisions & Scope

To keep v1 simple and preserve Devcroft's safety invariants:

1. **Start with Claude** (`session_main`, `general`, `pr_review`, and interactive `session_child` turns). Keep delegated `session_child` runs and disposable `session_review` snapshots one-shot until their completion and cleanup semantics are covered by tests. Extend to Codex (`app-server`) and Antigravity (`acp`) in a follow-up phase using the same runtime abstraction.
2. **Defer warm idle retention.** Keep the provider process alive only while tracked background work (or a follow-up/proactive turn) is active. Once tracked work ends and pending notifications have been consumed, shut down the process group cleanly and resume future turns through the existing `native_sessions` (`--resume`) path.
3. **Retain execution ownership (write locks, checkpoint baseline, MCP authority) across potentially writable background work.** A completed foreground response unlocks the composer immediately, while the host holds the original write locks and Git checkpoint baseline until all writers in that process group have stopped and shutdown is confirmed. Release locks early only when enforceable isolation or read-only access exists (not in v1).

### Non-Goals
- Persisting or reattaching live OS child processes across a host daemon restart (startup recovery verifies process-group exit and marks surviving/unknown processes `uncertain`).
- Keeping disposable `session_review` snapshot processes alive after settlement.
- Multi-owner token rebinding across unrelated attempts unless a provider supplies verifiable per-task/per-turn caller identity.

---

## 3. Core Ownership Model (Three Lifetimes)

The key design principle is separating **visible conversation turns** from **durable execution ownership** and **OS process lifetime**:

| Lifetime | Owns | Representation | Ends when |
|---|---|---|---|
| **Provider session** | Process group (`-pgid`), stdio transport, native session reference, account shared lock | In-memory `LiveProviderSession` bound to an active owner attempt | Host confirms full process-group reap (otherwise owner transitions to `uncertain`) |
| **Execution ownership** | Repository write locks, Git `before` checkpoint baseline, MCP authority, cleanup & recovery guards | Single active `attempts` row (`owner_attempt_id`) with active status including `background_running` | All writers (foreground + background) have stopped, MCP calls have drained, process group is confirmed dead, and settlement commits |
| **Conversation turn** | Visible assistant response, streaming deltas, user questions/permissions, timeline item, Inbox completion notification | `work_requests` row (`user` or `provider_proactive`) referencing `owner_attempt_id` | Provider completes that visible response |

```mermaid
stateDiagram-v2
    [*] --> IdleNoProcess
    IdleNoProcess --> ActiveTurn: User turn (wr_1, att_1=running)\nAcquire locks + before checkpoint + MCP token

    ActiveTurn --> BackgroundRunning: Clean foreground result & bg_tasks > 0\n(wr_1=completed, composer unlocked;\natt_1=background_running retains locks, baseline, PID)
    ActiveTurn --> Settling: Clean result & bg_tasks == 0\n(shutdown process group, drain MCP)
    ActiveTurn --> TeardownNonClean: Cancel / Failed / ForceKill\n(kill process group, revoke MCP token)

    BackgroundRunning --> ActiveTurn: Proactive wake (wr_k: provider_proactive, owner=att_1)\nOR compatible user follow-up (wr_k: user, owner=att_1)
    BackgroundRunning --> Settling: Last bg task finishes (no further turn)\n(shutdown process group, drain MCP)
    BackgroundRunning --> TeardownNonClean: User Stop / Host shutdown / Unexpected EOF

    Settling --> IdleNoProcess: Process group confirmed dead\n(capture canonical after checkpoint, release locks, att_1=completed)
    Settling --> Uncertain: Stop unconfirmed or checkpoint error\n(att_1=uncertain, retain locks)

    TeardownNonClean --> IdleNoProcess: Process group confirmed dead\n(reconcile checkpoint, release locks, att_1=cancelled/failed/interrupted)
    TeardownNonClean --> Uncertain: Descendants survive in -pgid\n(att_1=uncertain, retain locks)
```

---

## 4. Detailed Design by Layer

### 4.1 `crates/agent-runtime` — Persistent `ProviderSession`

Introduce a persistent session interface alongside the existing one-shot `ProviderAdapter::dispatch_turn` (so `session_review`, delegated runs, and non-migrated providers remain untouched while Claude moves onto `ProviderSession`):

```rust
pub struct StartSessionRequest {
    pub owner_attempt_id: String,
    pub conversation_id: String,
    pub provider_instance_id: String,
    pub account: ProfileAccountConfig,
    pub cwd: PathBuf,
    pub approval_policy: ApprovalPolicy,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub launch_context: MaterializedLaunchContext,
    pub resume_session: Option<NativeSessionRecord>,
    pub mcp_servers: Vec<McpServerSpec>,
    pub options_json: String,
}

pub struct SendTurnRequest {
    pub request_id: String,
    pub prompt: String,
    pub attachments: Vec<PromptAttachment>,
    /// Fresh per-turn execution scope (checked-out repos, write-locked repos, read-only siblings,
    /// linked tasks) prepended so a resident process never acts on stale launch-time instructions.
    pub turn_scope_refresh_md: Option<String>,
}

pub trait ProviderSessionHandle: Send + Sync {
    fn send_turn(&self, req: SendTurnRequest) -> Result<()>;
    fn cancel_turn(&self) -> Result<()>;
    fn stop_task(&self, task_id: &str) -> Result<()>;
    fn answer_request(
        &self,
        native_request_id: &str,
        decision: &str,
        answer_json: &str,
    ) -> Result<()>;
    fn shutdown(&self, force: bool) -> Result<()>;
    fn process_pid(&self) -> Option<u32>;
}
```

#### New `ProviderEvent` Variants (`crates/agent-runtime/src/lib.rs`)
Separate **turn completion** from **process exit** and track background tasks explicitly:
- `BackgroundTaskStarted { task_id: String, kind: String, title: String }`
- `BackgroundTaskUpdated { task_id: String, detail: String }`
- `BackgroundTaskCompleted { task_id: String, status: String, summary: String }`
- `ProactiveTurnPending { trigger_task_id: Option<String>, summary: String }` — emitted when unsolicited assistant output or a `control_request` arrives while foreground-idle; the session **buffers subsequent output and withholds tool authorization** until the host explicitly admits or denies the wake!
- `TurnCompleted { final_text: String }` / `TurnFailed { message: String }` / `TurnCancelled`
- `SessionClosed` / `SessionStopUnconfirmed { process_pid: u32, message: String }`

#### Claude Session (`crates/agent-runtime/src/claude.rs`)
- Launch `claude` once per execution owner with:
  - `--print --input-format stream-json --output-format stream-json --verbose --include-partial-messages --permission-prompt-tool stdio --replay-user-messages`
  - Evaluate `--system-prompt-snapshot off` on fresh launches (see §4.3 Stale Execution Context and §6 Phase 0 findings).
- Keep the event loop running across turns while `active_background_tasks` is non-empty:
  - Parse `type == "system"` subtypes `task_started`, `task_progress` / `task_updated`, and `task_notification`.
  - On `"result"`, emit `TurnCompleted` and transition the reader to `BackgroundRunning` (keeping `stdin` open and reading `stdout`).
  - **Spontaneous wake gating:** If `stdout` emits unsolicited `stream_event`, `assistant`, or `control_request` (`can_use_tool`) while foreground-idle:
    - Emit `ProactiveTurnPending` and **pause forwarding/authorizing any `can_use_tool` (even under `ApprovalPolicy::Never`)** until the host responds with `Control::AdmitProactiveTurn` or `Control::DenyProactiveTurn`.
    - If denied (e.g., wake limit reached, cleanup fence active, or user cancelled), deny pending `can_use_tool` requests and immediately execute `shutdown_child(...)`.
    - `AskUserQuestion` remains **interactive under every `ApprovalPolicy`** (including `ApprovalPolicy::Never`), preserving existing behavior in `claude.rs:812`.
  - **No speculative timeout heuristic:** Do **not** inject synthetic wake prompts after an arbitrary 500 ms–1 s timer. If Phase 0 shows Claude emits only a `task_notification` without auto-starting a turn, surface that completion notification directly in the timeline until a deterministic wake mechanism is verified.
  - **Unexpected EOF:** If `stdout` reaches EOF while `BackgroundRunning`, run `shutdown_child(...)` to reap `-pgid`. Emit `SessionStopUnconfirmed` if any descendant survives in the process group.
- **Scripted (`crates/agent-runtime/src/scripted.rs`):** Extend `ScriptSpec` with background task events, delayed file writes after foreground `result`, delayed MCP calls, spontaneous wakes, and unconfirmed-stop simulation so all acceptance tests run deterministically in `cargo test`.

---

### 4.2 `crates/host/src/mcp.rs` — Owner-Bound MCP Authority (No Cross-Owner Rebinding)

Because v1 keeps **one execution owner (`owner_attempt_id`)** for the entire duration of native background work and tears down the process when tracked work finishes:

1. **Keep `TokenScope::Attempt` bound strictly to `owner_attempt_id`.**
   - Never rebind a shared token from one execution owner to a different owner. Any delayed MCP call from Turn 1's background work can never execute with another owner's authority.
   - Multi-owner session token reuse (`TokenScope::Session`) is explicitly deferred unless a provider supplies verifiable per-task/per-turn caller identity.
2. **Gate idle MCP calls strictly by default (explicit allowlist only if needed):**
   - Add an `accepting_turn_calls: bool` flag on `ConversationFenceState` (set `true` while a foreground or admitted proactive turn is active under `owner_attempt_id`, set `false` and drained when entering `background_running`).
   - While `accepting_turn_calls == false` (foreground-idle during `background_running`): **deny all MCP calls by default with `403 Fenced`.**
   - Only if Phase 0 demonstrates that Claude background subagents genuinely require read-only Devcroft MCP lookups while foreground-idle, permit strictly an **explicit read-only allowlist**:
     `query_repo_index`, `list_session_repos`, `search_wiki`, `read_wiki_entry`, `list_tasks`, `get_task`, `list_artifacts`, `read_artifact`, `read_artifact_asset`, `read_session_diff`, `read_pr_diff`, `read_pr_comments`.
   - **Never** use `!requires_attempt(name)` as a read-only predicate (`crates/host/src/mcp.rs:1042-1147` omits mutating/coordinating tools including `delegate_child`, `start_review`, `report_progress`, and `report_blocker`).
   - Test `tools/list` discovery and `tools/call` invocation separately during idle windows.
3. **Permanent revocation on settlement or non-clean stop:**
   - When `owner_attempt_id` finally settles (or on Cancel/Fail/Uncertain), `fence_and_drain_attempt` permanently revokes the token and drains `in_flight == 0` before committing checkpoint finalization and releasing repo write locks.

---

### 4.3 `crates/host/src/orchestrator.rs` & `general_chats.rs` — Execution Ownership, Locks, Context & Cleanup

#### 1. How Work Requests Reference the Execution Owner
- **Initiating turn (`wr_1`):** Creates `att_1` (`owner_attempt_id` on `wr_1` is `NULL`, making `att_1` the root owner).
  - If Turn 1 finishes with `bg_tasks == 0`: `wr_1 = 'completed'`, process shuts down cleanly, `att_1` finalizes `after` checkpoints, releases locks, and settles as `att_1 = 'completed'`.
  - If Turn 1 finishes with `bg_tasks > 0`:
    - `wr_1` transitions to `'completed'` (freeing `idx_work_requests_one_running_per_conversation` and unlocking the composer).
    - `att_1` transitions to **`'background_running'`** (retaining `session_repos.write_lock_attempt_id = att_1`, original `attempt_checkpoints.before_oid`, `process_pid`, `process_start_ms`, and `account_lock`).
    - Turn 1's assistant `TimelineItem` is persisted immediately (`attempt_id = att_1`, `metadata_json` records `request_id = wr_1`).
- **Proactive wake turn (`wr_k`, `source_kind = 'provider_proactive'`)**:
  - Serialized under a per-conversation mutex with user turn admission and cleanup fences.
  - Checks: (a) conversation/session/workspace is not entering cleanup, (b) `proactive_chain_depth < MAX_PROACTIVE_CHAIN_DEPTH` (default `5`, reset to `0` on every user turn), and (c) no `wr` is currently `'running'` on this conversation.
  - Inserts `wr_k` with `status = 'running'`, `source_kind = 'provider_proactive'`, `owner_attempt_id = att_1`, empty prompt, and **no** user timeline item; transitions `att_1.status` back to `'running'`; opens `mcp.accepting_turn_calls = true`; and sends `Control::AdmitProactiveTurn` to the adapter.
  - If admission fails (e.g., cleanup fence active or wake limit reached), sends `Control::DenyProactiveTurn`, appends a system timeline notice if wake limit was hit, and tears down `att_1`'s process group cleanly.
  - When `wr_k`'s visible response finishes, `wr_k.status = 'completed'`, its assistant `TimelineItem` is persisted (`attempt_id = att_1`, `metadata_json: {"request_id": wr_k, "proactive": true, ...}`), and an Inbox/Agent Activity notification is emitted. If `bg_tasks > 0`, `att_1` returns to `'background_running'`; if `bg_tasks == 0` (and no compatible queued turn is waiting), `att_1` shuts down the process group, verifies reap, captures final `after` checkpoints, releases write locks, and commits `att_1.status = 'completed'`.
- **Follow-up user turn while `att_1` is `'background_running'`:**
  - **Compatible follow-up** (same `provider_instance_id`, `approval_policy`, `cwd`, `model`/`effort`, and no conflicting newly requested repo lock): attaches via `owner_attempt_id = att_1`, refreshes execution scope (see below), and runs on `att_1`'s live process (resetting `proactive_chain_depth = 0`). The UI clearly indicates the shared execution/diff boundary with the ongoing background work.
  - **Incompatible follow-up** (different provider, approval policy, model/effort, or different ownership scope): stays `status = 'queued'` with `owner_attempt_id = NULL` until `att_1` finishes and settles (or the user stops background work).
  - **Concurrent user message while a proactive turn is actively streaming:** `wr_k` holds `status = 'running'`, so `EnqueueWork` naturally queues the user message (`status = 'queued'`) and dispatches it once `wr_k` finishes.

#### 2. Stale Execution Context Prevention
Claude receives repository ownership (`checked_out_repos`, `locked_repos`, `read_only_sibling_repos`) in `--append-system-prompt` at launch (`crates/agent-runtime/src/context.rs:340-383`, `crates/agent-runtime/src/claude.rs:457-460`). Furthermore, local inspection of `claude 2.1.332` revealed that `--system-prompt-snapshot` defaults to **`on`**, which caches the initial system prompt verbatim across subsequent turns and `--resume` launches until compaction.

To guarantee a resident (or resumed) process never acts on stale write permissions:
1. Recompute the live execution scope (`checked_out_repos`, `locked_repos`, `read_only_sibling_repos`, `linked_tasks_md`) before every turn.
2. When dispatching a compatible follow-up turn into an active `att_1`, prepend a concise `## Updated Session Execution Scope (Current Turn)` block to the user turn payload whenever any scope field differs from the previous turn.
3. For fresh process launches (including `--resume`), evaluate passing `--system-prompt-snapshot off` in Phase 0 so updated `--append-system-prompt` scopes take effect immediately.
4. Any follow-up turn that requires a *different* ownership scope (e.g., switching provider/policy or needing a newly locked repo held by another thread) is queued until `att_1` settles.

#### 3. Deletion, Archival & Cleanup Fences
All cleanup paths currently guard via active attempts (`crates/host/src/workspaces.rs:1188,2823`, `crates/host/src/threads.rs:277`):
1. Add `'background_running'` to every active-attempt SQL predicate (`has_active_attempts`, `has_active_attempts_for_session`, `delete_general_chat`, and `resolve_uncertain_attempt`).
2. Add a per-conversation/session/workspace **cleanup fence** checked inside the admission mutex before admitting any proactive wake or follow-up turn.
3. Archive/delete operations fail with a clear precondition error while any attempt is `background_running` or `uncertain`, and require confirmed process-group termination before deleting checkouts, workspace directories, or recovery records.

#### 4. Unconfirmed Shutdown, Crash Recovery & `/login`
- **Unconfirmed shutdown:** Because `att_1` stays in `background_running` with durable `process_pid` and `process_start_ms`, if stdout hits EOF or Stop/settlement cannot confirm `-pgid` is empty, `att_1` transitions to **`uncertain`**—retaining write locks and surfacing an Inbox attention item until resolved via `ResolveUncertainAttempt`.
- **Host restart recovery (`orchestrator.rs:3672`, `general_chats.rs`):** `recover_attempts_on_startup` treats `background_running` identically to `running`:
  - If `process_pid` / `-pgid` is confirmed dead -> reconcile checkpoints, release locks, mark `att_1 = 'interrupted'`, and append a timeline notice (`"Host restarted — background work was interrupted"`).
  - If `process_pid` / `-pgid` is still alive or PID is unknown -> mark `att_1 = 'uncertain'` and retain write locks.
- **Provider sign-in (`/login`):** `att_1` holds `profiles::lock_account_for_turn`'s shared `flock` while active (`running` or `background_running`), correctly preventing `/login` from mutating credentials mid-run. (Because warm idle retention is deferred in v1, no invisible idle process can block `/login`.)
- **Future warm idle note:** If warm idle retention is ever enabled in a later release, persist explicit `live_session_state` (`warm_idle` vs `background_running`) and evict `warm_idle` sessions before `/login` and cleanup, while still escalating any unconfirmed teardown to an unresolved lock/recovery state.

#### 5. Stop Semantics During Background Work & Foreground Turns
- Local CLI inspection of `claude 2.1.332` confirmed `control_request` subtype `stop_task` is accepted, though live verification is needed in Phase 0 to determine whether it stops a single background task without terminating an active foreground turn.
- **v1 default (unless Phase 0 verifies safe per-task stop):** Stop targets the full execution owner (`StopExecution` RPC, cancelling the active turn if any and tearing down the process group):
  - When foreground-idle (`background_running`): UI labels the button **"Stop background work"**.
  - When a foreground turn is also active: UI shows a single unambiguous **"Stop turn & background work"** action with tooltip/helper copy stating it stops both the active response and running background tasks.
- If Phase 0 confirms `stop_task` reliably stops an individual background task without disturbing an active foreground turn, expose per-task stop alongside full execution stop.

---

### 4.4 Storage, Protobuf & Inbox

#### SQLite Schema
- **`workspace.db`** (`crates/host/migrations/`):
  - `work_requests`:
    - Extend `source_kind` `CHECK` to `('user', 'parent_delegation', 'child_completion_wake', 'provider_proactive')`.
    - Add `owner_attempt_id TEXT REFERENCES attempts(attempt_id) ON DELETE SET NULL`.
  - `attempts`:
    - Extend `status` `CHECK` to include `'background_running'`.
    - Update active-attempt partial unique index to include `'background_running'`, and enforce at most one active owner attempt per conversation (via trigger or conversation-scoped active-attempt column/index).
- **`host.db`** (`crates/host/migrations/`):
  - `general_work_requests`:
    - Add `source_kind TEXT NOT NULL DEFAULT 'user' CHECK(source_kind IN ('user', 'provider_proactive'))`.
    - Add `owner_attempt_id TEXT REFERENCES general_attempts(attempt_id) ON DELETE SET NULL`.
  - `general_attempts`:
    - Extend `status` `CHECK` and `idx_general_attempts_one_active` to include `'background_running'`.
- Tracked background task metadata (`task_id`, `kind`, `title`, `detail`, `started_at_ms`) remains ephemeral in memory on `LiveProviderSession` (durable ownership/PID/lock state lives on `attempts`).

#### Protobuf (`crates/protocol/proto/devcroft/v1/thread.proto`)
- Add `WORK_REQUEST_SOURCE_PROVIDER_PROACTIVE = 4;` to `WorkRequestSource`.
- Add `ATTEMPT_STATUS_BACKGROUND_RUNNING = 10;` to `AttemptStatus`.
- Add `string owner_attempt_id = 16;` to `WorkRequestRecord`.
- Add `BackgroundTaskRecord`:
  ```protobuf
  message BackgroundTaskRecord {
    string task_id = 1;
    string kind = 2;       // "bash", "agent", "mcp", "other"
    string title = 3;
    string status = 4;     // "running", "completed", "failed", "stopped"
    string detail = 5;
    int64 started_at_ms = 6;
  }
  ```
- Extend `ConversationSummary` with `int32 active_background_task_count = 18;`.
- Extend `ConversationSnapshot` with `repeated BackgroundTaskRecord background_tasks = 10;`.
- Add RPC to `ThreadService` (or extend `CancelAttempt` cleanly):
  ```protobuf
  rpc StopBackgroundWork(StopBackgroundWorkRequest) returns (StopBackgroundWorkResponse);
  ```
- Emit ephemeral (`seq = 0`) `background_tasks_updated` events on `conversation:<id>`, plus durable `attempt_background_running` / `attempt_settled` / `timeline_item_added` events.

#### Inbox & Notifications (`crates/host/src/inbox.rs`)
- When a `provider_proactive` turn completes cleanly, publish to `COMPLETION_SOURCE` with a clear title (e.g., `"Background update"` or `"Background check finished: <task>"`), surfacing in Agent Activity and native macOS notifications.
- When `att_1` transitions to `uncertain` (unconfirmed shutdown or crash recovery), existing `uncertain_attempt` Inbox reconciliation surfaces it automatically.

---

### 4.5 Desktop UI (`desktop/`)

- **`desktop/screens/conversationStream.ts`**:
  - Track `backgroundTasksByConv` initialized from `ConversationSnapshot.backgroundTasks` and updated live via `background_tasks_updated`.
  - Treat `attempt_background_running` as a conversation lifecycle event (clearing foreground streaming buffers while keeping background task state visible).
- **`desktop/screens/WorkspaceConversation.tsx`**:
  - **Background task bar** (above composer when `backgroundTasks.length > 0`): displays task title(s), elapsed time, latest progress detail, and an unambiguously labeled **Stop background work** (or **Stop turn & background work** if a foreground turn is also running) button.
  - **Shared diff boundary & provisional diff indicator:** While `activeAttemptStatus === 'background_running'` (or a follow-up turn shares `owner_attempt_id`), show a subtle `"Diff provisional — background work running"` notice in the Diff view / thread header.
  - **Proactive assistant message:** Renders without a user bubble above it, carrying a subtle `"Background update"` badge (and triggering task label when available).
  - **Runtime requests:** Permissions and `AskUserQuestion` during proactive turns use existing `RuntimeRequestCard` and Inbox attention notifications.
- **Sidebar (`WorkspaceLayout.tsx`):**
  - Show a subtle distinct indicator when `activeAttemptStatus === 'background_running'` / `activeBackgroundTaskCount > 0`.

---

## 5. Failure Modes & Acceptance Tests

### Failure Modes Matrix

| Scenario | Required Behavior |
|---|---|
| Background task writes files after Turn 1's foreground response | `att_1` still holds write locks & original `before_oid`; sibling threads and Editor cannot acquire conflicting write access; final `after_oid` attributes the file to `att_1`. |
| Delayed MCP mutation from Turn 1 arrives after Turn 2 starts | No cross-owner token rebinding; `att_1` keeps its own token until all Turn-1 writers stop and drain. Idle MCP calls are denied by default (or restricted to an explicit read-only allowlist). |
| Spontaneous wake races with user prompt / admission denied / wake limit reached | Output buffered and `can_use_tool` withheld until admission succeeds (even under `ApprovalPolicy::Never`); each event belongs to exactly one owner; denied admission rejects tools and tears down the process group. |
| Compatible follow-up user turn runs while `background_running` | Attached via `owner_attempt_id = att_1`, receives refreshed per-turn execution scope, shares diff boundary visibly, resets `proactive_chain_depth = 0`. |
| Incompatible follow-up user turn (different provider/policy/scope) while `background_running` | Stays `queued` with `owner_attempt_id = NULL` until `att_1` settles or is stopped. |
| User triggers Archive/Delete Session, Delete Workspace, or Delete General Chat while `background_running` | Rejected by active-attempt guards; cleanup fence blocks new spontaneous wakes; files/rows deleted only after confirmed process-group termination. |
| Unexpected EOF or failed stop leaves descendant processes alive in `-pgid` | `shutdown_child(...)` reports unconfirmed -> `att_1` transitions to `uncertain`, retains locks, surfaces Inbox item until resolved via `ResolveUncertainAttempt`. |
| Host daemon restarts while `background_running` | Startup recovery checks `att_1.process_pid` / `-pgid`: confirmed dead -> reconcile checkpoint & mark `interrupted`; alive or unknown -> mark `uncertain` and retain locks. |

### Required Acceptance Tests (Blocking Gates Before Release)
1. **Delayed write attribution test:** Scripted provider delays a file write until after emitting foreground `result`. Verify sibling threads and built-in Editor cannot acquire conflicting write access during `background_running`, and final diff/checkpoint attributes the file to the original owner attempt.
2. **Delayed MCP mutation & idle gating test:** Deliver a delayed mutating MCP call from Turn 1 after Turn 2 begins and verify it cannot execute under another owner's authority. Separately test idle `tools/list` and `tools/call` against the default-deny policy (and explicit read-only allowlist if enabled).
3. **Spontaneous wake race & admission test:** Race a spontaneous wake with a user prompt while delaying host admission; repeat with admission denied (cleanup fence) and with `MAX_PROACTIVE_CHAIN_DEPTH` reached. Verify every event belongs to one owner, no unauthorized tool execution occurs under `ApprovalPolicy::Never`, and `AskUserQuestion` stays interactive.
4. **Cleanup & unconfirmed-shutdown recovery tests:** Verify session archival, workspace deletion, and general chat deletion reject `background_running`; verify surviving descendants on EOF or host restart transition `att_1` to `uncertain` and retain write locks.

---

## 6. Phase 0: Claude CLI Wire-Protocol Spike

### Local CLI Findings Verified Offline (`claude 2.1.332`, macOS)
Probed `/opt/homebrew/bin/claude` (`2.1.332`) locally without live API auth:
- **`--system-prompt-snapshot <on|off>`** defaults to **`on`**, recording `--append-system-prompt` on the first request and reusing it verbatim on every later request and `--resume` until compaction. Per-turn scope refresh (and/or `--system-prompt-snapshot off`) is required to prevent stale repository instructions.
- **`--replay-user-messages`** is available with `--input-format=stream-json --output-format=stream-json` to echo `stdin` user messages back on `stdout` for deterministic turn-boundary acknowledgment.
- **`--forward-subagent-text`** forwards subagent text/thinking blocks with `parent_tool_use_id` set.
- **`initialize` control response** reports `session_state: "idle"`, `pid`, and `claude_code_version`.
- **`control_request` subtype `stop_task`** is accepted by the control channel (`{"type":"control_response","response":{"subtype":"success",...}}`), though live behavior with a running background task and concurrent foreground turn remains to be verified.

### Live Phase 0 Decision Checklist (Requires Authenticated Claude Account)
Capture sanitized wire fixtures under `crates/host/tests/fixtures/providers/` for background Bash and Agent tasks, including failure and cancellation. Record the exact CLI version and flags with each fixture:

- [ ] Check which tasks emit reliable `task_started`, `task_progress`/`task_updated`, `task_notification`, and cancellation events.
- [ ] Determine whether background completion produces a new autonomous assistant turn, only a `task_notification`, or no output until the next `stdin` message.
- [ ] Check whether native tools can execute after a `result` without host authorization (`can_use_tool`) and whether withholding `control_response` pauses execution before admission.
- [ ] Determine whether MCP calls identify their originating task or turn.
- [ ] Verify whether `stop_task` stops a background task while preserving an active foreground turn (or if full shutdown is required).
- [ ] Race a user message (with `--replay-user-messages`) against background task completion and check for duplicate or misattributed results.
- [ ] Inspect surviving descendants in `-pgid` after normal exit, cancellation, `stop_task`, and an unexpected CLI crash.

**Decision Criterion:**
- Enable independent proactive attempts only if the host can establish ownership before side effects and reliably attribute calls; otherwise keep **one execution owner (`att_1`)** across background work (the v1 design above).
- If the CLI emits only a completion notice without auto-starting a turn, surface that completion notice directly in the timeline until a reliable, deterministic wake mechanism is demonstrated. Do not rely on a 500 ms–1 s heuristic timeout.

---

## 7. Phased Implementation Plan

1. **Phase 0 — Live Claude CLI Wire-Protocol Spike:** Complete the 7-point checklist above with an authenticated Claude account and commit sanitized fixtures + CLI version metadata.
2. **Phase 1 — `crates/agent-runtime` & `ScriptedProvider`:** Implement `ProviderSession` / `ProviderSessionHandle`, `ClaudeSession` (with wake buffering/gating and per-turn scope refresh), and `ScriptedProvider` background/proactive test primitives.
3. **Phase 2 — `crates/host` & `crates/protocol`:** Add `background_running`, `owner_attempt_id`, `WORK_REQUEST_SOURCE_PROVIDER_PROACTIVE`, `BackgroundTaskRecord`, and `StopBackgroundWork` RPC; enforce default-deny idle MCP gating; wire `LiveProviderSession` ownership, cleanup fences, restart recovery, and all 4 acceptance test suites.
4. **Phase 3 — Desktop UI (`desktop/`):** Add background task strip with unambiguous Stop labels, provisional diff / shared-owner indicators, proactive message badge, sidebar status indicator, and Inbox completion titles.
5. **Phase 4 — Codex & Antigravity Persistent Sessions:** Move `CodexAdapter` (`app-server`) and `AntigravityAdapter` (`acp`) onto `ProviderSession` once Claude's ownership model is battle-tested.
