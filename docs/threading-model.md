# Devcroft Workspace Threading Model

This document specifies the workspace conversation and execution model for **Devcroft Next**, which runs inside **`workspace-service`** (see [docs/devcroft-v2-architecture.md](devcroft-v2-architecture.md) for the service topology and per-workspace `workspace.db` ownership). It implements the user experience defined in [docs/devcroft-ux.md](devcroft-ux.md), building on [T3 Code’s Orchestration V2 study](t3code/README.md), [Milestone 1 Findings](milestone-1-findings.md), and [Devcroft V2 Ideas](devcroft-v2.md), following the repository's simplicity-first and no-backward-compatibility rules ([AGENTS.md](../AGENTS.md)).

Companion desktop UI spec: [docs/threading-ui.md](threading-ui.md).

---

## 1. Core Invariant & Design Goals

**One universal execution rule:** **Every writable provider attempt operates in exactly one repository checkout**, serialized by a single queue and checkout reservation per `(task_id, workspace_repo_id)`.

This single invariant drives the entire design:
- **Zero overhead for 1-repo tasks:** Opening a single-repo task takes the developer straight to that repository's implementation conversation and diff. Prompts run directly in that checkout with no coordinator turn required.
- **Seamless multi-repo scale-up:** Adding a second repository exposes **Overview** (the task-level main conversation, shared brief, cross-repo decisions, and assignment status) beside the per-repo conversations. The first repo's conversation keeps its ID and history; its writer sandbox never expands when another repo is added.
- **Parallel repos, safe single-repo serialization:** Different repositories within a task run concurrently in isolated self-contained CoW checkouts. Concurrent work requests for the *same* repository (user prompts or Overview assignments) share one visible queue.
- **Independent user interaction & safe checkout takeover:** Every repo conversation can be opened and steered directly by the user. **Take over checkout** lets the developer pause agent dispatch and edit safely in the Editor or Terminal, returning control when done.
- **Clean, runnable reviews:** Each review pass runs in a fresh disposable CoW snapshot pinned to a completed attempt's checkpoint commit and brief revision—writable inside the snapshot so tests/builds run while implementation continues in parallel.
- **Human-in-the-loop coordination (no autonomous loops in v1):** Running attempts finish against the brief revision they received; plan edits coalesce in affected repos' queues without waking unaffected repos. Blockers and proposed shared-contract changes surface in Overview / Inbox rather than triggering autonomous `Main ↔ Child` ping-pong loops.
- **Fresh per-workspace schema:** Each workspace owns its own isolated `<workspace-dir>/workspace.db` inside `workspace-service` (updated in place with fresh `.proto` contracts—no legacy `0001 → 0002` compatibility shims).

### Non-Goals (First Working Release)
- Standalone global/general chats outside workspaces (owned by `main-service` with a simpler single-thread scratch model).
- Cross-repo atomic Git commits, built-in push/PR creation, or arbitrary multi-level agent nesting.
- Autonomous coordinator wake-up loops (can layer on top of the same per-checkout queue and revisioned brief later if daily usage proves the value).
- Same-thread provider switching (kept as a clean follow-up; conversation identity stays decoupled from provider-native sessions).
- Adversarial OS-level filesystem read confinement (OS/provider sandboxes enforce **write** confinement per checkout; sibling and review context isolation are orchestration/MCP boundaries).

---

## 2. System Topology & Conversation Kinds

```mermaid
flowchart TB
    User["User"] <--> Overview["Task Overview\n(Multi-repo Main Conversation + Brief)"]
    User -. "Review / edit brief\nAccept shared proposals" .-> BriefUI["Task Brief & Status UI"]

    Overview -->|"Final structured result:\nbrief patch + repo assignments\n(workspace-service validates & auto-queues once)"| Host["workspace-service Orchestrator"]
    BriefUI -->|"Direct gRPC: UpdateBrief (expected_rev)\nTakeOverCheckout / ReturnCheckout"| Host

    subgraph State["Per-Workspace SQLite State (<ws>/workspace.db)"]
        Brief["Task Brief Revisions\n(shared decisions + per-repo sections)"]
        Queues["Per-Repo Queues & Checkout Reservations\n(holder: attempt | user | free)"]
        Checkpoints["Attempt-Keyed Checkpoints & Reports\n(refs/devcroft/checkpoints/<attempt-id>)"]
    end

    Host --> State
    Host -->|"Queue & reserve checkout\n(only affected repos)"| ImplA["Repo Conversation: api\n(impl · CWD=repos/api)"]
    Host -. "Unchanged repo:\nstays idle" .-> ImplB["Repo Conversation: web\n(impl · CWD=repos/web)"]
    Host -->|"Fresh CoW snapshot @ pinned checkpoint OID\n(writable snapshot for tests; no impl history)"| RevA["Review Conversation: api\n(review · disposable snapshot)"]

    User <--> ImplA
    User <--> ImplB
    User <--> RevA

    ImplA -->|"Completed checkpoint + report\n(blockers / shared-change proposals -> Overview & Inbox)"| Checkpoints
    RevA -->|"Review findings linked to pinned OID & brief rev"| Checkpoints
```

### Conversation Kinds

Durable conversation state (`conversation_id`, history, brief cursor, repo binding) is decoupled from transient execution (`work_requests`, `attempts`, `native_sessions`):

| Conversation Kind | Scope & Sandbox CWD | Write Authority | Lifecycle |
| --- | --- | --- | --- |
| **`workspace_chat`** | `<workspace-root>/repos` (`read_only` FS; git ops via host MCP tools) | Host MCP `sync_repo` / `checkout_ref` under short per-repo lock; produces artifacts and spawns 0..N tasks (never promoted into a task) | Persistent single thread |
| **`task_overview`** | Task-level (read-only across task checkpoints/bases + Repository Index + untouched repos via MCP) | Never writes repository files directly; owns Task Brief proposals and multi-repo coordination | Created lazily when a task has ≥ 2 repos (or created explicitly as a multi-repo task); 0 or 1 per task |
| **`task_repo_impl`** | `<task-root>/repos/<repo>` (`write` only while holding that repo's checkout reservation) | Exclusive write access to its single checkout + external temp dir | Persistent **1 per `(task_id, workspace_repo_id)`**; created with the task repo (a 1-repo task opens directly here) |
| **`task_repo_review`** | `<task-root>/review-snapshots/<conversation-id>/<repo>` (`write` inside disposable snapshot only) | Writable inside its disposable snapshot + external temp dir so tests/builds run; never touches canonical checkout | Fresh per review pass; snapshot deleted after confirmed stop/exit and release |

---

## 3. Exploration (`workspace_chat`) & Task Creation

1. **Read-only live workspace exploration:** `workspace_chat` launches with CWD `<workspace-root>/repos` (never `<workspace-root>`, keeping `<workspace-root>/tasks/*` unreachable) and `read_only` filesystem mode. Multiple workspace chats can run concurrently without per-chat clone overhead.
2. **Host-managed workspace git operations:** Pulling latest commits or switching branches runs through host MCP tools (`sync_repo`, `checkout_ref`, `git_status`), which acquire a short per-repo lock (`workspace_repo_locks[workspace_repo_id]`) shared with `prepare_task`, `AddTaskRepo`, and Repository Index refresh—keeping `indexed_commit_sha` current.
3. **Turn-start base tracking & drift disclosure:** At the start of every `workspace_chat` turn (and on `sync_repo` / `checkout_ref`), the host records each workspace repo's `HEAD` (`ref_name`, `commit_oid`) in `workspace_chat_repo_refs`.
   - Shared live workspace reads are intentional so exploration stays fast and lightweight.
   - When `workspace_chat` creates a task (`create_task`, leaving the chat open so it can spawn 0..N tasks with brief + artifact links + `source_chat_id`), each selected repo defaults to that chat's turn-start `commit_oid` (displaying `base: <ref_name> @ <short_oid>`).
   - Inside `create_task` under `workspace_repo_locks`, the host compares the workspace clone's live `HEAD` and dirty state against the turn-start OID and explicitly discloses any branch movement or uncommitted edits in the UI confirmation.
4. **Strict explicit `base_ref` resolution:** If the caller passes an explicit `base_ref`, resolve in order: (1) exact OID / detached `HEAD`, (2) local branch `refs/heads/<ref>`, (3) `refs/remotes/origin/<ref>`. If an explicit `base_ref` cannot be resolved (e.g., typo), fail with `InvalidArgument` rather than silently falling back to `origin/<default_branch>`. Fallback (`origin/<default_branch>` → local `<default_branch>` → `HEAD`) applies only when no explicit `base_ref` is given on a task created outside a chat.
5. **Safe CoW staging & `git clean` policy:** Materialize each task repo via APFS CoW / reflink (`cow_clone`) into `<task-root>/repos/<repo>` (`validate_checkout_git_state` after `cp -cR` with 1 retry if a user terminal mutated the workspace clone mid-copy). Default `git clean -fdx` initially for pristine checkouts, with a planned per-workspace `clean_ignored_files` toggle (`git clean -fd`) to preserve warm CoW build caches and `.env*` files.

---

## 4. Concurrency, Checkout Reservations & Checkpoints

### 4.1 Serialize at the Checkout

Every task repository has one canonical checkout (`task_repos`) with an explicit reservation (`holder_kind`: `'free' | 'attempt' | 'user'`, `holder_attempt_id`):
- **Admission:** In one SQLite transaction, the host claims the next eligible queued `work_request` (user prompt or Overview assignment) for `(task_id, workspace_repo_id)` and sets `holder_kind = 'attempt'`, `holder_attempt_id = attempt_id`.
- **Parallel across repos, queued within a repo:** `api` and `web` execute concurrently; a second prompt or assignment for a busy repo enters its queue visibly.
- **Independent repo addition (`AddTaskRepo`):** Staging and publishing a new repo checkout (`web`) cannot race with a live `api` writer because `api`'s sandbox is anchored strictly at `<task-root>/repos/api`. `web` becomes schedulable only once its checkout is published and marked `ready`.

### 4.2 Confirmed Stop & Attempt-Keyed Checkpoints Before Handover

1. **Progress reports never end an attempt:** A provider emitting a progress report or tool result stays `running` until the adapter emits the provider's terminal turn event or confirms subprocess exit.
2. **Durable `cancelling` & subprocess verification:** Cancelling an active attempt transitions `attempts.status` to `'cancelling'` and sends the native interrupt (`turn/interrupt`, `control_request: interrupt`, `session/cancel`). Each attempt persists `(process_pid, process_start_ms)`.
   - The checkout reservation is held until the adapter confirms native turn stop or process exit.
   - On host restart, any attempt in `running`, `waiting_for_input`, or `cancelling` transitions to `interrupted`/`cancelled` only if the host confirms the recorded process has exited (verified dead or killed and reaped). Otherwise it transitions to `uncertain` and **retains the checkout reservation** until the user inspects or releases it.
3. **Checkpoint before release:** On confirmed stop, while still holding the checkout reservation:
   - Capture the final working tree (including staged, unstaged, and untracked files) under `refs/devcroft/checkpoints/<attempt-id>/after` (paired with `before` captured at attempt start) and record immutable `before_oid` and `after_oid` on `attempt_checkpoints(attempt_id, workspace_repo_id, canonical_path, brief_rev, before_ref, after_ref, before_oid, after_oid)`.
   - Commit the checkpoint row, attempt outcome, report summary, and checkout release (`holder_kind = 'free'`) in **one SQLite transaction**.
   - If checkpoint capture fails or is interrupted, retain the reservation as `uncertain` and reconcile any already-written `<attempt-id>` Git ref on recovery. A retry always creates a new `attempt_id`.

### 4.3 Human Takeover (`Take over checkout` / `Return to agent`)

When the developer wants to edit files directly in the Editor or Terminal without colliding with queued agent work:
1. User clicks **Take over checkout** on a task repo.
2. Host persists `takeover_requested = 1` on `task_repos`, blocking any new agent dispatch for that repo.
3. Once any active attempt stops and records its checkpoint (or immediately if `free`), the host sets `holder_kind = 'user'` in SQLite (surviving desktop reopen and host restart).
4. When finished, user clicks **Return to agent**, releasing `holder_kind = 'free'` so the next queued work request resumes from the developer's edited tree (with external shell/editor changes visible in the diff).

### 4.4 Short External Temp Directories Under Sandbox Flags

Because Codex runs lock `excludeTmpdirEnvVar: true` and `excludeSlashTmp: true` ([milestone-1-findings.md:57](milestone-1-findings.md#L57))—and placing temp directories inside `<task-root>/repos/<repo>` breaks macOS's 104-byte `AF_UNIX` socket path limit and tree-walking tools (`pytest`, `tsc`, `eslint`, watchers):
- Each writable attempt provisions a short external scratch directory separate from the host UDS directory (`Paths::resolve` uses `/tmp/devcroft-next-<uid>` in [paths.rs:64](../crates/client/src/paths.rs#L64)): e.g. canonical `/private/tmp/devcroft-next-tmp-<uid>/<8-hex-id>` (mode `0o700`, ~45 bytes).
- Export `TMPDIR`, `TMP`, and `TEMP` to that scratch directory: add it to Codex `sandboxPolicy.writableRoots`, allow it in Claude `can_use_tool`, and probe extra-writable-root vs. fallback behavior on Antigravity. Clean up after confirmed attempt stop and on startup orphan reconciliation.

---

## 5. Brief Revisions, Overview Assignments & Review Snapshots

### 5.1 Revisioned Brief & Selective Auto-Queueing

Each multi-repo task maintains a revisioned **Task Brief** (`task_brief_revisions`, compare-and-swap via `expected_rev` on both coordinator commits and UI edits):
- **Structure:** Shared task overview + cross-repo decisions/contracts (each naming its `affected_repo_ids`) + per-repo instruction sections keyed by `workspace_repo_id` (rendered with `repo_name` in Markdown/UI).
- **Overview coordinator output (distinct decisions vs. provider output):**
  - Overview reads each repo's latest completed canonical checkpoint (or pinned base) and unread repo reports.
  - At the end of a turn, Overview returns proposed brief updates and repo assignments in its **final structured result** (using a host-validated typed command payload with `command_id` idempotency; adapters lacking structured results present editable draft assignments in Overview).
  - The host validates profile/provider scope, `expected_rev`, and `command_id`, commits the new `brief_rev` once, advances `desired_brief_rev` for **affected repos only**, and **auto-queues** follow-up work requests for those affected repos immediately. Unaffected repos stay idle.
- **Coalescing without conversation loops:**
  - A running repo attempt finishes against the `brief_rev` it started with.
  - If the brief updates again while that repo is busy (e.g., `rev 2`, then `rev 3`), pending coordinator work requests for that repo **coalesce in place** to a single queued request targeting the latest `desired_brief_rev` (`rev 3`).
  - A stale completion (finishing `rev 1` when `desired_brief_rev = 3`) remains visible in the timeline and reports, but does not mark `rev 3` done—the coalesced `rev 3` request runs next automatically.
- **Blockers & shared-change proposals:**
  - Repo reports update Overview status immediately; blockers surface in the developer's **Inbox**.
  - A repo conversation can propose a shared contract/brief change (stored as a durable proposal on Overview); accepting it in Overview records the new brief revision and auto-queues the affected repos.

### 5.2 Disposable CoW Snapshot Reviews

Clicking **Review** on a repo (or Overview scheduling a review):
1. **Pin canonical checkpoint + brief revision:** Selects the latest completed canonical-checkout `attempt_checkpoints` row for `(task_id, workspace_repo_id)` (never a review run; falling back to `task_repos.base_oid` before the first completed checkpoint) and pins `(pinned_commit_oid, pinned_brief_rev)` together on the new `task_repo_review` conversation.
2. **Materialize disposable CoW snapshot:** Clones the canonical repo object store into `<task-root>/review-snapshots/<conversation-id>/<repo>` checked out at `pinned_commit_oid` (~90 ms on APFS CoW / reflink), with its own short external temp dir.
3. **Run tests & report independently:** The reviewer runs with write access **inside its disposable snapshot only** (so `cargo test`, `npm test`, and linters execute safely while implementation continues in parallel). The orchestrator supplies only the pinned brief slice and review prompt—never implementation-conversation history.
4. **Cleanup:** Review runs never write to canonical `attempt_checkpoints`. The host deletes `<task-root>/review-snapshots/<conversation-id>/` only after confirmed stop/exit and release, plus startup orphan cleanup.

---

## 6. Provider Scope, MCP & Fresh SQLite Schema

### 6.1 Provider & MCP Scope

- **Provider routing:** Workspace settings store optional default `(provider_instance_id, model, effort)` by role or repo; Overview or the user selects targets validated against the workspace's **Profile** (resolved from `main-service` locally, or machine-local auth on remote `workspace-service` hosts).
- **Scoped MCP tools (read-heavy; mutations validated by `workspace-service`):**
  - `workspace_chat`: `query_repo_index`, `refresh_repo_index`, `sync_repo`, `checkout_ref`, `git_status`, `create_artifact`, `update_artifact`, `create_task`.
  - `task_overview`: `list_available_targets`, `get_brief`, `read_repo_reports`, `read_workspace_file` (untouched repos, read-only), `create_artifact`, `update_artifact` (proposed brief patches and repo assignments return in Overview's final structured result, validated and committed once by `workspace-service`).
  - `task_repo_impl`: `read_brief` (scoped to shared decisions affecting its repo + its repo section), `report_progress`, `propose_shared_change`, `create_artifact`.
  - `task_repo_review`: `read_brief` (at `pinned_brief_rev`, its repo slice only), `create_artifact`.
  - **Wiki tools (Milestone 4):** Handled by `workspace-service`'s embedded MCP server via that execution host's configured `workspace_wiki_endpoint` (`WikiServiceClient`), returning a structured `wiki_unavailable` result when unreachable (e.g., laptop offline with local-only Wiki) so unrelated workspace operations continue normally.
- **Attention & Inbox:** `workspace-service` emits per-workspace sequenced `AttentionEvent`s (`(host_id, workspace_id, event_id, workspace_seq)`) on `SubscribeAttention(workspace_after_seq)` with workspace-list reconciliation on connect/reconnect (including workspaces deleted while offline) so `main-service` deduplicates and persists per-workspace cursors atomically with Inbox updates.
- **Attempt isolation:** Each attempt receives a fresh `attempt_id`, scratch temp dir, and isolated or cleanly drained channel; MCP calls arriving with no active attempt are refused, and non-clean turn termination revokes the session token before resuming.

### 6.2 Fresh Schema (`workspace.db`)

Owned per workspace inside `<workspace-dir>/workspace.db` by `workspace-service` (no legacy `0001 → 0002` migration shims; includes a single-row `workspace_meta`/`workspaces` header so `workspace_id` remains explicit in snapshots and events):

```sql
CREATE TABLE workspace_chat_repo_refs (
    conversation_id TEXT NOT NULL REFERENCES conversations(conversation_id) ON DELETE CASCADE,
    workspace_repo_id TEXT NOT NULL REFERENCES workspace_repos(workspace_repo_id) ON DELETE CASCADE,
    ref_name TEXT NOT NULL,
    commit_oid TEXT NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (conversation_id, workspace_repo_id)
);

CREATE TABLE task_repos (
    task_id TEXT NOT NULL REFERENCES tasks(task_id) ON DELETE CASCADE,
    workspace_repo_id TEXT NOT NULL REFERENCES workspace_repos(workspace_repo_id) ON DELETE CASCADE,
    strategy TEXT NOT NULL,
    canonical_path TEXT NOT NULL,
    branch_name TEXT NOT NULL,
    base_ref TEXT NOT NULL,
    base_oid TEXT NOT NULL,
    checkout_phase TEXT NOT NULL CHECK(checkout_phase IN ('pending', 'ready', 'failed')),
    checkout_error TEXT,
    impl_conversation_id TEXT REFERENCES conversations(conversation_id),
    desired_brief_rev INTEGER NOT NULL DEFAULT 0,
    completed_brief_rev INTEGER NOT NULL DEFAULT 0,
    holder_kind TEXT NOT NULL DEFAULT 'free' CHECK(holder_kind IN ('free', 'attempt', 'user')),
    holder_attempt_id TEXT REFERENCES attempts(attempt_id),
    takeover_requested INTEGER NOT NULL DEFAULT 0,
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (task_id, workspace_repo_id),
    CHECK(
        (holder_kind = 'attempt' AND holder_attempt_id IS NOT NULL)
        OR (holder_kind IN ('free', 'user') AND holder_attempt_id IS NULL)
    )
);

CREATE TABLE conversations (
    conversation_id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
    task_id TEXT REFERENCES tasks(task_id) ON DELETE CASCADE,
    workspace_repo_id TEXT REFERENCES workspace_repos(workspace_repo_id) ON DELETE SET NULL,
    kind TEXT NOT NULL CHECK(kind IN ('workspace_chat', 'task_overview', 'task_repo_impl', 'task_repo_review')),
    title TEXT NOT NULL DEFAULT '',
    pinned_brief_rev INTEGER,
    pinned_commit_oid TEXT,
    snapshot_path TEXT,
    revision INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    CHECK(
        (kind = 'workspace_chat' AND task_id IS NULL AND workspace_repo_id IS NULL)
        OR (kind = 'task_overview' AND task_id IS NOT NULL AND workspace_repo_id IS NULL)
        OR (kind IN ('task_repo_impl', 'task_repo_review') AND task_id IS NOT NULL AND workspace_repo_id IS NOT NULL)
    )
);

CREATE UNIQUE INDEX idx_conversations_unique_overview
    ON conversations(task_id) WHERE kind = 'task_overview';

CREATE UNIQUE INDEX idx_conversations_unique_impl_per_repo
    ON conversations(task_id, workspace_repo_id) WHERE kind = 'task_repo_impl';

CREATE TABLE task_brief_revisions (
    task_id TEXT NOT NULL REFERENCES tasks(task_id) ON DELETE CASCADE,
    rev INTEGER NOT NULL,
    author_kind TEXT NOT NULL CHECK(author_kind IN ('overview', 'user')),
    author_attempt_id TEXT REFERENCES attempts(attempt_id),
    structured_json TEXT NOT NULL,
    rendered_md TEXT NOT NULL,
    affected_repo_ids_json TEXT NOT NULL DEFAULT '[]',
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (task_id, rev)
);

CREATE TABLE work_requests (
    request_id TEXT PRIMARY KEY,
    command_id TEXT NOT NULL UNIQUE,
    conversation_id TEXT NOT NULL REFERENCES conversations(conversation_id) ON DELETE CASCADE,
    task_id TEXT REFERENCES tasks(task_id) ON DELETE CASCADE,
    workspace_repo_id TEXT REFERENCES workspace_repos(workspace_repo_id),
    source_kind TEXT NOT NULL CHECK(source_kind IN ('user', 'overview_assignment', 'brief_update')),
    brief_rev INTEGER NOT NULL DEFAULT 0,
    provider_instance_id TEXT NOT NULL,
    model TEXT NOT NULL,
    prompt TEXT NOT NULL,
    status TEXT NOT NULL CHECK(status IN ('queued', 'running', 'completed', 'failed', 'cancelled', 'superseded')),
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE UNIQUE INDEX idx_work_requests_one_queued_brief_update
    ON work_requests(conversation_id)
    WHERE source_kind = 'brief_update' AND status = 'queued';

CREATE TABLE attempts (
    attempt_id TEXT PRIMARY KEY,
    request_id TEXT NOT NULL REFERENCES work_requests(request_id) ON DELETE CASCADE,
    attempt_no INTEGER NOT NULL,
    status TEXT NOT NULL CHECK(status IN (
        'dispatching', 'running', 'waiting_for_input', 'cancelling',
        'completed', 'failed', 'cancelled', 'interrupted', 'uncertain'
    )),
    checkout_root TEXT NOT NULL,
    temp_dir TEXT NOT NULL DEFAULT '',
    process_pid INTEGER,
    process_start_ms INTEGER,
    native_conversation_id TEXT NOT NULL DEFAULT '',
    native_turn_id TEXT NOT NULL DEFAULT '',
    summary TEXT NOT NULL DEFAULT '',
    error_message TEXT NOT NULL DEFAULT '',
    created_at_ms INTEGER NOT NULL,
    acknowledged_at_ms INTEGER,
    completed_at_ms INTEGER,
    UNIQUE(request_id, attempt_no)
);

CREATE TABLE attempt_checkpoints (
    attempt_id TEXT NOT NULL REFERENCES attempts(attempt_id) ON DELETE CASCADE,
    workspace_repo_id TEXT NOT NULL REFERENCES workspace_repos(workspace_repo_id) ON DELETE CASCADE,
    canonical_path TEXT NOT NULL,
    brief_rev INTEGER NOT NULL DEFAULT 0,
    before_ref TEXT NOT NULL,
    after_ref TEXT,
    before_oid TEXT NOT NULL,
    after_oid TEXT,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (attempt_id, workspace_repo_id)
);

CREATE TABLE shared_change_proposals (
    proposal_id TEXT PRIMARY KEY,
    command_id TEXT NOT NULL UNIQUE,
    task_id TEXT NOT NULL REFERENCES tasks(task_id) ON DELETE CASCADE,
    source_conversation_id TEXT NOT NULL REFERENCES conversations(conversation_id) ON DELETE CASCADE,
    source_attempt_id TEXT NOT NULL REFERENCES attempts(attempt_id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK(kind IN ('blocker', 'shared_change')),
    summary TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'open' CHECK(status IN ('open', 'accepted', 'dismissed')),
    resolved_brief_rev INTEGER,
    created_at_ms INTEGER NOT NULL,
    resolved_at_ms INTEGER
);
```

### 6.3 Desktop Recovery Snapshots (`workspace.proto` & `thread.proto`)

- **`GetWorkspace`:** returns `tasks` and `workspace_chats` (`conversation_id`, `title`, `status`, `updated_at_ms`).
- **`GetTask`:** returns `overview_conversation_id`, `current_brief_rev`, `task_repos` (checkout status, `impl_conversation_id`, `holder_kind`, `holder_attempt_id`, `takeover_requested`, `desired_brief_rev`, `completed_brief_rev`, queued request count, latest checkpoint OID), `review_conversations`, and open `shared_change_proposals`.
- **`GetConversation`:** returns paginated messages, queued/active `work_requests` + `attempts`, pending `runtime_requests`, and conversation metadata.

---

## 7. Vertical-Slice Delivery & Acceptance Criteria

### Delivery Sequence
1. **Slice 1 (Single-repo vertical slice with scripted adapter + Codex):** Fresh schema → `workspace_chat` (turn-start pin + `sync_repo`/`checkout_ref` + drift disclosure) → `create_task` → 1-repo `task_repo_impl` queue + checkout reservation + external temp dir + attempt-keyed checkpoint → `Take over checkout` / `Return to agent` → diff view → reopen after restart.
2. **Slice 2 (Multi-repo coordination & reviews):** `AddTaskRepo` (preserving repo 1's conversation and exposing Overview) → revisioned Task Brief (`expected_rev` CAS) → Overview structured assignments auto-queueing affected repos → busy-repo coalescing → `shared_change_proposals` / Inbox blockers → disposable CoW snapshot `task_repo_review` anchored to completed canonical `attempt_checkpoints`.
3. **Slice 3 (Multi-provider & follow-ups):** Claude and Antigravity adapters (with workspace provider routing), then optional post-v1 additions (same-thread provider switching, automatic Overview wake-ups if daily usage calls for them).

### Acceptance Criteria
- **Checkout takeover:** Take over a checkout with work queued, reopen the desktop, and edit a file; queued work stays paused until **Return to agent** and then runs against the edited tree.
- **Branch movement & drift:** Move a branch in the workspace clone after exploration; a task created from that chat still pins the turn-start commit and surfaces live drift; an unresolvable explicit `base_ref` fails with `InvalidArgument`.
- **1-repo to multi-repo expansion:** A 1-repo prompt runs in one attempt with no Overview turn. Adding a 2nd repo preserves the 1st conversation's ID and history, exposes Overview, runs both repos in parallel, and serializes two writers on the same checkout.
- **Selective coalescing:** Update only Web's brief section twice while Web is running; Web receives one coalesced follow-up at the latest revision; API stays idle.
- **Confirmed stop & restart recovery:** Cancel a writer, delay its terminal event, and restart the host; its successor waits until process exit is confirmed (or stays `uncertain` with reservation held). Reopening the desktop reconstructs task repos, queue, takeover state, proposals, and diffs from `GetTask`.
- **Retry & isolated review:** Fail attempt 1, retry successfully as attempt 2 with different edits, and review attempt 2; reviewer runs tests in its disposable snapshot on attempt 2's tree without touching the canonical checkout, and a second review after modifying and deleting the first snapshot still starts from attempt 2's canonical tree.

---

## 8. Open Probes (Validate in Slice 1 / 3)

1. **Short external scratch temp dir across providers:** Verify `/private/tmp/devcroft-next-tmp-<uid>/<8-hex-id>` in Codex `sandboxPolicy.writableRoots` (with `excludeTmpdirEnvVar: true`, `excludeSlashTmp: true`) runs `cargo test` and Unix sockets; verify Claude `can_use_tool` and Antigravity `--sandbox` behavior in Slice 3.
2. **Structured Overview output across adapters:** Verify reliable structured assignment output on Codex (Slice 2), Claude, and Antigravity (Slice 3), with editable draft assignments in Overview as the fallback when structured output is unavailable or malformed.
3. **Provider session continuity & scratch isolation:** Measure launch/resume latency with per-attempt scratch dirs and token revocation on non-clean turn ends; if a provider cannot resume cleanly under the required profile/scope, fall back to starting a fresh native session seeded with the Task Brief and repo conversation summary.
