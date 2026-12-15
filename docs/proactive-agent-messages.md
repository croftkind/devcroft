# Proactive Agent Messages & Persistent Provider Sessions Proposal

This proposal outlines how to support **proactive messages from agents**—for example, when Claude kicks off background tests, builds, or a background review subagent, finishes the current turn, and later delivers the result autonomously—across `crates/agent-runtime`, `crates/host`, `crates/protocol`, `crates/client`, and `desktop/`.

Per [AGENTS.md](../AGENTS.md), this design optimizes for simplicity and clean architecture with **no backward-compatibility shims**.

---

## 1. Problem Statement

Today, all provider adapters (`ClaudeAdapter`, `CodexAdapter`, `AntigravityAdapter`) follow a strict **one-process-per-turn** model (`ProviderAdapter::dispatch_turn` in `crates/agent-runtime/src/lib.rs`):

1. Each turn spawns a fresh provider subprocess in its own process group (`process_group(0)` / `setsid`), optionally resuming a persisted `native_sessions` reference.
2. When the provider finishes the turn (e.g., Claude emits a `"result"` frame), the adapter immediately calls `shutdown_child(...)`, closing `stdin` and terminating/reaping the **entire process group**—including any background shells or subagents spawned during the turn.
3. If the process group fails to exit, the host marks the attempt `uncertain` and holds repository write locks.

Because no provider process survives between turns, an agent cannot keep background tasks running inside its CLI or proactively emit follow-up messages once those checks complete.

*(Note: Devcroft already supports host-orchestrated background work via `delegate_child` with `wake_parent: true` and `start_review`. This proposal specifically addresses **provider-native** background tasks and unsolicited/proactive agent turns within a single conversation.)*

---

## 2. Goals & Non-Goals

### Goals
- Keep a provider subprocess alive across turns while background tasks are running (and optionally during a short warm idle window).
- Stream and persist unsolicited/proactive agent turns as first-class conversation history—complete with live text deltas, tool activity, permission/question prompts, Git checkpoints, and Inbox/desktop notifications.
- Preserve Devcroft's safety invariants: advisory repo write locks, before/after Git checkpoints, attempt-bound MCP fencing, cancellation, and host crash recovery.
- Surface active background tasks clearly in the Desktop UI with an explicit **Stop** action.
- Support Claude first with a shared runtime abstraction that extends cleanly to Codex (`app-server`) and Antigravity (`acp`).

### Non-Goals
- Persisting or resuming live OS child processes across a host daemon restart (if the host restarts, orphaned provider processes are reaped and interrupted background tasks are reported cleanly).
- Keeping disposable `session_review` snapshot processes alive after review settlement.
- Multi-user concurrency or distributed process supervision.

---

## 3. Architectural Overview

The design introduces two core primitives:

1. **Resident `ProviderSession` (per conversation)** — A long-lived provider subprocess managed by `Orchestrator`, kept alive across turns instead of torn down after each `"result"`.
2. **Proactive Turn as a First-Class `WorkRequest` + `Attempt`** — When an idle resident session wakes up to deliver background results, the host creates a durable `WorkRequest` (`source_kind = 'provider_proactive'`) and `Attempt`. This reuses the entire existing turn pipeline: streaming deltas, runtime requests, checkpoints, timeline items, Inbox notifications, and user prompt queueing.

```mermaid
stateDiagram-v2
    [*] --> IdleNoProcess
    IdleNoProcess --> ActiveTurn: User turn (spawn session + bind MCP attempt)
    ActiveTurn --> IdleWithBgTasks: Clean Completed & bg_tasks > 0\n(settle attempt, capture checkpoint, release locks)
    ActiveTurn --> IdleWarm: Clean Completed & bg_tasks == 0\n(settle attempt, capture checkpoint, release locks)
    ActiveTurn --> IdleNoProcess: Cancelled / Failed / Uncertain\n(kill process group, revoke session MCP token)

    IdleWithBgTasks --> ActiveTurn: User turn OR Proactive wakeup\n(re-bind MCP attempt on live session)
    IdleWithBgTasks --> IdleWarm: Last bg task ends (no proactive turn)
    IdleWithBgTasks --> IdleNoProcess: User clicks Stop / Host shutdown

    IdleWarm --> ActiveTurn: User turn OR Proactive wakeup
    IdleWarm --> IdleNoProcess: Idle TTL / LRU eviction / Login / Config change
```

---

## 4. Detailed Design by Layer

### 4.1 `crates/agent-runtime` — Persistent `ProviderSession`

Replace one-shot turn execution with a persistent session interface for stateful providers (keeping a simple wrapper or one-shot path only where a provider/thread kind explicitly opts out, such as `session_review` or `ScriptedProvider` one-shot tests).

#### Traits & Types (`crates/agent-runtime/src/lib.rs`)

```rust
pub struct StartSessionRequest {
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
    pub attempt_id: String,
    pub prompt: String,
    pub attachments: Vec<PromptAttachment>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub options_json: String,
}

pub trait ProviderSessionHandle: Send + Sync {
    fn send_turn(&self, req: SendTurnRequest) -> Result<()>;
    fn cancel_turn(&self) -> Result<()>;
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

Extend `ProviderEvent` to separate **turn lifecycle** from **process lifecycle** and add **background task tracking**:
- `BackgroundTaskStarted { task_id: String, kind: String, title: String }`
- `BackgroundTaskUpdated { task_id: String, detail: String }`
- `BackgroundTaskCompleted { task_id: String, status: String, summary: String }`
- `ProactiveTurnStarted { trigger_task_id: Option<String>, summary: String }`
- `TurnCompleted { final_text: String }` / `TurnFailed { message: String }` / `TurnCancelled`
- `SessionClosed` / `SessionStopUnconfirmed { process_pid: u32, message: String }`

#### Claude Adapter (`crates/agent-runtime/src/claude.rs`)
- Launch `claude` once per session with the existing stream-json flags:
  `--print --input-format stream-json --output-format stream-json --verbose --include-partial-messages --permission-prompt-tool stdio`
- After `initialize`, keep the event loop running across turns instead of returning on `"result"` and invoking `shutdown_child`:
  - **Active turn state:** streams `stream_event`, `assistant`, `user` (tool results), `control_request` (`can_use_tool`), and `rate_limit_event` as today. On `"result"`, emits `TurnCompleted` (or `TurnFailed` / `TurnCancelled`) and transitions to **Idle**.
  - **Background task tracking:** parse `type == "system"` frames for `subtype`:
    - `"task_started"` -> insert into active task map, emit `BackgroundTaskStarted`.
    - `"task_progress"` / `"task_updated"` -> emit `BackgroundTaskUpdated`.
    - `"task_notification"` -> remove from active task map, emit `BackgroundTaskCompleted`.
  - **Idle state:** keeps `stdin` open and continues reading `stdout` + `control` channel:
    - Incoming `Control::SendTurn` writes a new `{"type": "user", ...}` NDJSON frame to `stdin` and transitions back to **Active**.
    - Incoming unsolicited `stream_event`, `assistant`, or `control_request` from `stdout` emits `ProactiveTurnStarted`, transitions to **Active**, and streams until the next `"result"`.
    - **CLI idle-queue safeguard:** Some Claude CLI versions emit `task_notification` while idle without automatically starting an assistant turn, or enqueue it until `stdin` receives a message. Phase 0 verifies the exact installed CLI behavior. If `task_notification` arrives while idle and no assistant turn starts within a brief debounce (e.g., 500ms–1s), `ClaudeSession` can either inject a lightweight synthetic user wake frame into `stdin` (`"Background task '<title>' finished (<status>). Summarize the result for the user."`) or surface the notification directly.
    - Incoming `Control::Shutdown { force }` closes `stdin` and runs `shutdown_child(...)`, emitting `SessionClosed` or `SessionStopUnconfirmed`.

#### Codex & Antigravity Adapters (`codex.rs`, `antigravity.rs`)
- **Codex (`codex app-server --stdio`)**: Already speaks persistent JSON-RPC (`thread/start` / `thread/resume` + repeated `turn/start` + `turn/interrupt`). Fits `ProviderSession` directly.
- **Antigravity (`agy acp --stdio`)**: Already speaks persistent ACP (`session/new` / `session/load` + repeated `session/prompt` + `session/cancel`). Deferring `session/close` + `shutdown_child` until session teardown allows Antigravity's own background commands, subagents, and timers to deliver proactive `session/update` notifications.
- **Scripted (`scripted.rs`)**: Extend `ScriptSpec` with simulated background tasks and delayed proactive turns so host orchestration, MCP fencing, locking, and UI behavior are deterministically tested in `cargo test`.

---

### 4.2 `crates/host/src/mcp.rs` — Activate Session-Scoped MCP Leases

`McpServer` already includes `TokenScope::Session` and `register_session(...)`, originally designed for persistent provider sessions. Activating it requires minimal, focused updates:

1. **Carry full scope metadata on `TokenScope::Session`:** Include `provider`, `profile_id`, and `pull_request_id` so General Chats and PR Reviews work identically to Workspace Sessions.
2. **Add `bind_session_attempt(conversation_id, attempt_id)`:**
   - Rejects if `attempt_id` was already fenced, another attempt is active on `conversation_id`, or `in_flight > 0`.
   - Sets `conv.active_attempt_id = Some(attempt_id)`.
3. **Update `begin_authorized_call` for `TokenScope::Session`:**
   - When `conv.active_attempt_id` is `Some(id)`: execute with `attempt_scoped: true` (full tool access, including write/mutating tools like `checkout_repo`, `acquire_repo_write_lock`, `create_artifact`, `create_task`).
   - When `conv.active_attempt_id` is `None` (idle between turns):
     - If the conversation has active background tasks: optionally allow read-only tools (`!requires_attempt(name)`) so background subagents can inspect Wiki, Artifacts, Tasks, or the Repo Index while still fencing all write tools with `403 Fenced`.
     - If no background tasks are active: reject all calls with `403 Fenced`.
4. **Fence/drain behavior (already mostly in place):**
   - `fence_and_drain_attempt(..., clean_stop = true)` clears `active_attempt_id`, drains `in_flight` to `0`, and **keeps the session token valid** for the next turn or proactive wakeup.
   - `fence_and_drain_attempt(..., clean_stop = false)` immediately revokes the session token and triggers process teardown.
5. **Add `revoke_session(conversation_id)`:** Revokes session tokens cleanly during idle eviction, config-drift restart, or host shutdown.

---

### 4.3 `crates/host/src/orchestrator.rs` & `general_chats.rs` — Session Registry, Locks & Checkpoints

Add a live session registry to `Orchestrator`:

```rust
live_sessions: Mutex<HashMap<String, Arc<LiveProviderSession>>>
```

Each `LiveProviderSession` tracks:
- `fingerprint`: `(provider_instance_id, driver, cwd, account.login_generation, approval_policy, options_json, launch_context_hash)` — plus `model`/`effort` for providers that cannot switch them mid-session.
- `handle: Box<dyn ProviderSessionHandle>`
- `process_pid: u32`, `process_start_ms: i64`
- `account_lock: Option<std::fs::File>` (shared `flock` from `profiles::lock_account_for_turn`)
- `active_turn: Mutex<Option<ActiveTurnBinding>>`
- `background_tasks: Mutex<BTreeMap<String, BackgroundTaskState>>`
- `proactive_chain_depth: AtomicU32` (resets to `0` on every user turn; capped at `MAX_PROACTIVE_CHAIN_DEPTH = 5` to prevent runaway wakeup loops)
- `last_activity_ms: AtomicI64`

#### Turn Settlement, Repo Write Locks, and Checkpoints
1. **When Turn 1 finishes cleanly with background tasks still running:**
   - `settle_confirmed_attempt` runs normally:
     - Fences and drains MCP (`clean_stop = true`).
     - Captures `after` Git checkpoints for Turn 1 (so Turn 1's diff is immediately visible).
     - **Releases repo write locks** so the built-in Editor, `start_review`, and `delegate_child` are not blocked while a long background test/check runs.
     - Persists Turn 1's assistant timeline item and unlocks the composer.
   - The resident process stays alive; its background event loop keeps reading provider events.
2. **When a background task completes and triggers `ProactiveTurnStarted`:**
   - Serialized against user turn dispatch via a per-conversation mutex so a user turn and proactive turn can never collide on the same live session:
     - **If a user turn is already running:** The background notification is absorbed into the active attempt (normal provider behavior).
     - **If the conversation is idle:** The orchestrator atomically:
       1. Inserts a `work_requests` row (`source_kind = 'provider_proactive'`, `status = 'running'`, empty `prompt`, no user timeline item) and an `attempts` row (`status = 'running'`, carrying the session's `process_pid` / `process_start_ms`).
       2. Non-blockingly acquires write locks + captures `before` checkpoints on **currently unlocked** session repos (never stealing a lock held by a sibling `session_child` or an in-progress Editor save).
       3. Calls `mcp.bind_session_attempt(conversation_id, attempt_id)`.
       4. Streams `TextDelta`, `ToolActivity`, `CommandCompleted`, `RuntimeRequest`, and `UsageUpdated` through the existing `drive_attempt_events` pipeline.
       5. On `TurnCompleted`, runs `settle_confirmed_attempt`: captures `after` checkpoints (pruning unchanged repos), releases locks, persists the assistant `TimelineItem` with `metadata_json: {"proactive": true, "trigger_task_id": ..., "trigger_task_title": ...}`, and publishes an Inbox/Agent Activity notification.
   - **Concurrent user prompt while proactive turn is streaming:** Because the proactive turn owns the single `status = 'running'` slot (`idx_work_requests_one_running_per_conversation`), `EnqueueWork` naturally queues the user's message (`status = 'queued'`) and dispatches it to the same warm session as soon as the proactive turn settles.

#### Session Eviction, Account Locking & Crash Recovery
- **Idle TTL & LRU cap:**
  - While `background_tasks` is non-empty: never evicted for idleness.
  - When `background_tasks` is empty: evict after idle TTL (e.g., 10 minutes) or LRU cap (e.g., max 6 warm idle processes host-wide). Next turn transparently resumes via `native_sessions`.
- **Provider Sign-In (`lock_account_for_turn`):**
  - `profiles::lock_account_for_turn` takes a shared `flock` on the provider home's `login_marker`, while `/login` takes an exclusive `flock`.
  - Before starting `/login` for a provider instance, evict all warm idle sessions (`active_turn.is_none() && background_tasks.is_empty()`) for that `provider_instance_id` so warm idle processes never block re-authentication. Only active turns or running background tasks block `/login`.
- **Fingerprint / Config Drift Between Turns:**
  - If `background_tasks` is empty: gracefully close the old session and spawn with the new configuration.
  - If `background_tasks` is non-empty and the user switches provider/approval policy: either require stopping background tasks first (clean error) or tear down the old session on user confirmation.
- **Cancellation & Non-Clean Stops:**
  - Any `Cancelled`, `Failed`, `ForceKill`, or `Uncertain` outcome tears down the resident process group and revokes its session MCP token—matching the existing invariant in `docs/devcroft-v2-architecture.md` §7.2.
  - Only clean `TurnCompleted` retains the resident process.
- **Host Shutdown & Crash Recovery:**
  - On clean host shutdown (`devcroft-next-host stop`), `terminate_in_memory_handles()` shuts down all `live_sessions`.
  - Persist `live_session_pid` and `live_session_start_ms` on `conversations` (and `general_conversations`). On startup (`recover_attempts_on_startup`), any active attempt follows existing recovery; if no attempt was active but `live_session_pid` is still alive, terminate its process group cleanly and clear the columns so no orphaned background process survives a host crash.

#### Conversation Kind Policy
- `session_main`, `general`, `pr_review`, interactive `session_child`: Eligible for persistent `ProviderSession` + proactive turns.
- `session_review`: Remains one-shot because its disposable CoW snapshot directory is cleaned up immediately on settlement.
- Active `delegation` turn on `session_child`: Settles the delegation cleanly when the turn completes (or disables lingering background tasks during delegated runs so parent wake semantics remain deterministic).

---

### 4.4 Storage, Protobuf & Inbox

#### SQLite Schema
- **`workspace.db`** (`crates/host/migrations/workspace_0001.sql` or next migration):
  - Extend `work_requests.source_kind` `CHECK` constraint to include `'provider_proactive'`:
    `CHECK(source_kind IN ('user', 'parent_delegation', 'child_completion_wake', 'provider_proactive'))`
  - Add `live_session_pid INTEGER` and `live_session_start_ms INTEGER` to `conversations`.
- **`host.db`** (`crates/host/migrations/host_0001.sql` or next migration):
  - Add `source_kind TEXT NOT NULL DEFAULT 'user' CHECK(source_kind IN ('user', 'provider_proactive'))` to `general_work_requests`.
  - Add `live_session_pid INTEGER` and `live_session_start_ms INTEGER` to `general_conversations`.
- Active background tasks are **not** stored in SQLite—they are ephemeral in-memory state of the live process.

#### Protobuf (`crates/protocol/proto/devcroft/v1/thread.proto`)
- Add `WORK_REQUEST_SOURCE_PROVIDER_PROACTIVE = 4;` to `WorkRequestSource`.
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
- Add RPC to `ThreadService`:
  ```protobuf
  rpc StopBackgroundTasks(StopBackgroundTasksRequest) returns (StopBackgroundTasksResponse);
  ```
- Emit ephemeral (`seq = 0`) `background_tasks_updated` events on `conversation:<id>` containing the current `background_tasks` array. Proactive turns reuse existing durable events (`work_request_enqueued`, `attempt_started`, `text_delta`, `tool_activity`, `runtime_request_created`, `attempt_settled`, `timeline_item_added`).

#### Inbox & Notifications (`crates/host/src/inbox.rs`)
- When a `provider_proactive` attempt settles cleanly, publish to `COMPLETION_SOURCE` with a descriptive title (e.g., `"Background update"` or `"Background check finished: <task>"`) so it surfaces in Agent Activity and triggers a native macOS notification when the user is viewing another thread or app.

---

### 4.5 Desktop UI (`desktop/`)

- **`desktop/screens/conversationStream.ts`**:
  - Maintain `backgroundTasksByConv` initialized from `ConversationSnapshot.backgroundTasks` and updated live via `background_tasks_updated` stream events.
- **`desktop/screens/WorkspaceConversation.tsx`**:
  - **Background task status strip** (above the composer when `backgroundTasks.length > 0`): shows running task title(s), elapsed time, latest progress summary, and a **Stop** button wired to `ThreadHost.stopBackgroundTasks`.
  - **Proactive assistant messages**: render cleanly without a user message bubble above them, displaying a subtle `"Background update"` badge (and triggering task title when present).
  - **Permissions / questions during background or proactive execution**: handled automatically by existing `RuntimeRequestCard` and Inbox attention items.
- **Sidebar (`WorkspaceLayout.tsx`)**:
  - Show a subtle distinct indicator when `activeBackgroundTaskCount > 0` and no foreground attempt is active.

---

## 5. Failure Modes & Edge Cases

| Scenario | Handling |
|---|---|
| User sends a prompt while a background task is running | Dispatched directly into the live session's `stdin`; background task continues uninterrupted. |
| User sends a prompt while a proactive turn is streaming | Queued as `work_requests.status = 'queued'` and dispatched to the same live session immediately after the proactive turn settles. |
| Background task finishes mid-turn (during an active user turn) | Absorbed into the active attempt; no duplicate proactive attempt created. |
| Sibling `session_child` holds a repo write lock when proactive turn wakes up | Proactive attempt locks only currently free repos and never steals another thread's lock. |
| Background task requests tool permission (`can_use_tool`) while idle | Auto-allowed if `ApprovalPolicy::Never`; otherwise creates a `provider_proactive` attempt and surfaces a `RuntimeRequestCard` + Inbox attention alert. |
| Runaway loop (proactive turn repeatedly spawns background tasks) | Bounded by `MAX_PROACTIVE_CHAIN_DEPTH` (default `5`), resetting to `0` on next user message; appends a system notice when capped. |
| Resident process crashes while idle with active background tasks | Reader loop sees EOF -> removes live session, clears `live_session_pid`, marks tasks stopped, appends a brief system notice to timeline. |
| Host daemon crashes while resident process is running | Startup recovery checks persisted `live_session_pid` / `live_session_start_ms`, terminates surviving process group, clears columns. |

---

## 6. Phased Implementation Plan

1. **Phase 0 — Live Claude CLI Wire-Protocol Spike**
   - Probe the installed `claude` binary with `--print --input-format stream-json --output-format stream-json --verbose --include-partial-messages --permission-prompt-tool stdio`.
   - Verify exact JSON frames for background Bash (`run_in_background: true`) and background `Agent` tasks, confirm whether post-`result` completion auto-triggers a new assistant turn or requires a synthetic `stdin` wake, and check `CLAUDE_AUTO_BACKGROUND_TASKS` behavior.
   - Capture sanitized wire fixtures under `crates/host/tests/fixtures/providers/`.
2. **Phase 1 — `crates/agent-runtime` & `ScriptedProvider`**
   - Add `ProviderSession` / `ProviderSessionHandle` and background/proactive `ProviderEvent` variants.
   - Implement persistent `ClaudeSession` and scripted proactive test fixtures.
3. **Phase 2 — `crates/host` & `crates/protocol`**
   - Update `thread.proto`, SQLite schemas (`workspace.db` + `host.db`), and `crates/client`.
   - Activate `McpServer` `TokenScope::Session` binding and drain semantics.
   - Implement `Orchestrator::live_sessions`, `provider_proactive` attempt creation/settlement, idle TTL + `/login` eviction, crash recovery, `StopBackgroundTasks` RPC, and end-to-end integration tests.
4. **Phase 3 — Desktop UI (`desktop/`)**
   - Wire `backgroundTasks` through `desktop/src/` Rust bridge and `conversationStream.ts`.
   - Add background task strip + Stop action, proactive message badge, and sidebar indicator.
5. **Phase 4 — Codex & Antigravity Persistent Sessions**
   - Move `CodexAdapter` (`app-server`) and `AntigravityAdapter` (`acp`) onto `ProviderSession` so all providers share one resident session lifecycle.

---

## 7. Open Design Decisions

1. **Initial provider rollout:** Enable persistent sessions for **Claude first** (Phases 1–3) and follow with Codex & Antigravity (Phase 4), or move all three providers in one pass?
2. **Warm idle retention (when `background_tasks` is empty):** Keep idle processes warm for a short TTL (e.g., 5–10 minutes for faster follow-up turns and untracked background hooks), or shut down immediately after settlement whenever `background_tasks == 0`?
3. **Write locks while background tasks run:** Release repo write locks on Turn 1 settlement (unblocking the built-in Editor and `delegate_child`, and re-acquiring unlocked repos on proactive wakeup), or hold repo write locks until all background tasks complete?
