# Devcroft Workspace Threading & Execution Model

This document specifies the conversation, delegation, locking, and execution model for **Devcroft Next** inside `devcroft-next-host` (see [devcroft-v2-architecture.md](devcroft-v2-architecture.md)). It implements the user experience defined in [devcroft-ux.md](devcroft-ux.md), incorporating empirical findings from [milestone-1-findings.md](milestone-1-findings.md).

Companion desktop UI spec: [threading-ui.md](threading-ui.md).

---

## 1. Core Invariants & Design Goals

Two simple invariants drive the entire model:
1. **Isolated task workspace view:** Every Task owns an isolated directory `<task-root>/repos/` containing all workspace repositories at their familiar relative paths (`api/`, `web/`, `shared/`). Every thread in the task has unrestricted read access across all sibling repositories (starting at `<task-root>/repos/`, or `<task-root>/repos/<first-locked-repo>` with `DEVCROFT_TASK_ROOT=<task-root>/repos` on Codex when holding a strict subset write lock).
2. **Per-repo write lock:** Within a Task, at most one active attempt holds the write lock on any given repository (`task_repos.write_lock_attempt_id`) at a time, and every lock release is preceded by confirmed stop and attempt-keyed Git checkpoint capture.

What this gives the developer:
- **One seamless Task model:** No 1-repo vs. multi-repo mode switching, no upfront repo picker, and no separate "Task Brief" entity—a task starts directly from the first prompt in its main thread.
- **Direct work OR on-demand child delegation:** The main thread can explore and edit directly in one flow, or spawn interactive child threads on demand for parallel work across repos, a different provider/model/effort, or an independent code review.
- **Open sibling exploration, safe parallel writes:** An agent working on `web` can freely inspect `api` (including uncommitted edits from the same task), while per-repo write locks guarantee two parallel threads never clobber the same repository.
- **Lock-aware Editor without takeover friction:** When a repository is unlocked, the built-in Editor is immediately writable; while an agent holds a repo's write lock, the Editor renders that repo read-only until the agent releases it.
- **Clean, runnable independent reviews:** Review threads start with zero implementation history and materialize a lightweight disposable CoW snapshot pinned to the latest code state (completed checkpoint or manual working-tree edits)—so tests, builds, and linters run freely while implementation continues.
- **First-class PR reviews & selection anchors:** PR Review threads (`pr_review`) and structured selection anchors (for Artifacts, PR diffs, and Task diffs) are built directly into the same conversation and timeline schema.

---

## 2. Conversation Topology & Kinds

Durable conversation identity (`conversation_id`, transcript, lineage, anchors) is decoupled from transient execution (`work_requests`, `attempts`, `native_sessions`), keeping same-thread provider switching cleanly pluggable later.

```mermaid
flowchart TB
    User["Developer"] <--> WsChat["workspace_chat\nCWD: <ws>/repos (read-only)\nExplores & spawns 0..N tasks"]
    WsChat -. "create_task\n(prompt, artifacts, turn-start pins)" .-> Main

    subgraph Task["Task (<task-root>/repos/ — isolated workspace view)"]
        Main["task_main\nDirect edits OR delegates children\n(reads all repos)"]
        ChildA["task_child (optional)\nWrite lock: api (Codex CWD: repos/api)\nInteractive · any provider · reads all repos"]
        ChildB["task_child (optional)\nWrite lock: web (Codex CWD: repos/web)\nInteractive · any provider · reads all repos"]
        Rev["task_review (optional)\nCWD: <task-root>/review-snapshots/<id>\nFresh context · disposable CoW snapshot"]

        Main -->|"MCP delegate_child (async)"| ChildA
        Main -->|"MCP delegate_child (async)"| ChildB
        Main -->|"MCP start_review"| Rev
        ChildA -->|"Result / blocker -> Main\n(optional bounded wake-up)"| Main
        ChildB -->|"Result / blocker -> Main\n(optional bounded wake-up)"| Main
    end

    User <--> Main
    User <--> ChildA
    User <--> ChildB
    User <--> Rev
    User <--> PR["pr_review\nWorkspace PR diff + comments + lazy read-only PR head checkout"]
```

### Conversation Kinds (`<ws>/workspace.db`)

*(Standalone `general` chats live in `host.db` with a dedicated scratch directory outside this workspace schema.)*

| Kind | Scope & CWD | Write Authority | Lifecycle |
| --- | --- | --- | --- |
| **`workspace_chat`** | `<workspace>/repos` (`read_only` FS; git ops via host MCP tools) | Host MCP `sync_repo` / `checkout_ref` under short per-repo lock; creates artifacts & spawns `0..N` tasks (never promoted into a task); also hosts artifact-initiated chats started outside a task | Persistent single thread |
| **`task_main`** | `<task-root>/repos` (or first locked repo on Codex when writing a subset; full sibling reads via `DEVCROFT_TASK_ROOT`) | Edits unlocked repos directly (holding per-repo write locks) or spawns child/review threads; receives child results & optional bounded wake-ups | **1 per task**, created with the task |
| **`task_child`** | `<task-root>/repos` (or first locked repo on Codex when writing a subset; full sibling reads via `DEVCROFT_TASK_ROOT`) | Exclusive write lock on its assigned/acquired repo(s); directly interactive; supports any provider/model/effort within the workspace Profile | `0..N` per task, spawned by `task_main` or the user |
| **`task_review`** | `<task-root>/review-snapshots/<conversation-id>` | Writable **only** inside its disposable snapshot of modified repo(s) so tests/builds/linters run in parallel with implementation; zero implementation chat history | Fresh per review pass; snapshot dir cleaned up after stop (re-materialized on follow-up); review refs retained until task archive/delete |
| **`pr_review`** | Workspace PR (diff/comments API + lazy read-only checkout at `<workspace>/pr-checkouts/<repo>/<pr-number>`) | Never writes to task repos or posts to GitHub autonomously; can draft suggested PR review comments for user approval | **1 persistent thread per reviewed PR** (`pull_request_id`) |

---

## 3. Exploration (`workspace_chat`) & Task Creation

1. **Workspace exploration:** `workspace_chat` launches at `<workspace>/repos` (never `<workspace>`, keeping `tasks/*` and `workspace.db` unreachable) with `read_only` filesystem mode and access to the Repository Index.
2. **Branch inspection without disturbing Tasks:** Pulling commits or switching branches runs through host MCP tools (`sync_repo`, `checkout_ref`, `git_status`), acquiring a short per-repo lock (`workspace_repo_locks[workspace_repo_id]`) shared with `create_task` and Repository Index refresh. Because every Task owns its own isolated checkouts under `<workspace>/tasks/<task-id>/repos/`, Workspace Chat branch switches never affect in-progress Tasks.
3. **Turn-scoped base tracking & drift disclosure:** At the start of each `workspace_chat` attempt, the host inserts a turn-scoped row per repo in `workspace_chat_repo_refs(conversation_id, attempt_id, workspace_repo_id, turn_start_oid, discussed_ref_name, discussed_oid)`. Only explicit `sync_repo` or `checkout_ref` calls made by that turn update `discussed_ref_name`/`discussed_oid` (external branch switches or subsequent turns never overwrite an earlier turn's record).
   - When `create_task` spawns a task from a chat (via MCP during a turn, or via the UI **Create Task** action referencing the chat's latest completed turn; leaving the chat open so it can spawn `0..N` tasks), each repo defaults to that turn's `discussed_oid`. Under `workspace_repo_locks`, the host compares `discussed_oid` against the workspace clone's live `HEAD` and dirty working tree and explicitly discloses any external movement or uncommitted edits in the confirmation.
4. **Strict explicit `base_ref` resolution:** When the caller passes an explicit `base_ref` for a repo, resolve in order: (1) exact OID / detached `HEAD`, (2) local branch `refs/heads/<ref>`, (3) `refs/remotes/origin/<ref>`. If unresolvable, fail with `InvalidArgument` rather than silently falling back (replacing the Milestone 1 preview fallback resolver in `crates/host/src/checkouts.rs`). Default fallback (`origin/<default-branch>` → local `<default-branch>` → `HEAD`) applies only when no explicit `base_ref` is given on a task created outside a chat.
5. **Fast, isolated task workspace materialization:**
   - Under `workspace_repo_locks`, materialize clean self-contained checkouts for the workspace's repositories at `<task-root>/repos/<repo>` on branch `devcroft-next/<task-id>` at `base_oid`.
   - Clone `.git` using filesystem-optimal copy (APFS `clonefile` / Linux reflink / local object hardlinks) and check out `base_oid` cleanly—avoiding copying and immediately deleting massive ignored directories (`node_modules/`, `target/`) on APFS or falling back to multi-GB byte copies on Linux ext4. (An optional per-workspace cache-cloning setting can CoW-clone declared cache directories strictly when reflinks are available; target latency on large-ignored-dir repos and Linux ext4 is benchmarked in Milestone 2.)
   - Because untouched repos stay clean at `base_oid`, the Diff view and Task Inspector automatically surface only repositories that have commits ahead of base, dirty files, or active write locks.
6. **Adding or removing Workspace repositories (`AddWorkspaceRepo` / `RemoveWorkspaceRepo`):**
   - Adding a new repo to a Workspace clones it into `<workspace>/repos/<repo>` and creates `task_repos` rows (`checkout_phase = 'pending'`) for active (`cleanup_phase = 'active'`) tasks that do not already hold a checkout at `repos/<repo_name>`:
     - If an active task currently has a **root-writable attempt** (`cwd == <task-root>/repos` with `workspaceWrite`), materializing `<task-root>/repos/<repo>` is **deferred** until that root-writable turn settles (preventing a new directory from appearing inside a live recursive Seatbelt write root outside its lock set).
     - Otherwise, the host materializes `<task-root>/repos/<repo>` immediately under `workspace_repo_locks` and marks it `'ready'`.
   - Removing a repo from a Workspace is rejected while any active attempt or terminal references it; once idle, the host removes `<workspace>/repos/<repo>` and sets `workspace_repos.removed_at_ms` (soft-removal) so historical and existing active tasks' `task_repos` / `attempt_checkpoints` stay intact. If a new repo with the same `repo_name` is later re-added, existing active tasks that still hold an old checkout at `repos/<repo_name>` keep their checkout undisturbed, while new tasks receive the newly added repo.

---

## 4. Per-Repo Write Locks, Checkpoints & Confirmed Stop

### 4.1 Per-Conversation Serialization, Write Locking, and Provider Enforcement
Two transactional constraints serialize execution cleanly:
- **One active attempt per conversation:** Enforced in SQLite (`idx_work_requests_one_running_per_conversation` and `idx_attempts_one_active_per_request`) so rapid prompts on *any* conversation—including lock-free conversations (`workspace_chat`, `pr_review`, `task_review`, read-only `task_child`)—queue and execute strictly one turn at a time without corrupting transcripts or native sessions.
- **One active writer per task repository:** Every repository in a task (`task_repos`) has `write_lock_attempt_id TEXT REFERENCES attempts(attempt_id) ON DELETE SET NULL` (`NULL` = unlocked).

- **Admission & queueing:**
  - **Explicit `target_repos` (e.g., `task_child` targeting `["api"]`):** In **one SQLite transaction**, the orchestrator checks that the conversation has no active request and every target repo has `write_lock_attempt_id IS NULL`. If free, it atomically marks the request `running`, sets `write_lock_attempt_id = attempt_id` on those repos, and dispatches; otherwise the `work_request` stays `queued` and is admitted automatically once the blocking attempt confirms stop and releases its lock.
  - **Direct `task_main` turn (no explicit `target_repos`):**
    - If no child threads hold locks, `task_main` acquires a **task-wide unlocked-repo lease** across all unlocked repos for the duration of the turn (capturing checkpoints only for repos actually modified and releasing untouched repos cleanly on stop). If `task_main` calls `delegate_child(target_repos=["api"])` mid-turn, the host **never** hands off a write lock from the still-running attempt; the child is persisted as `queued` and admitted immediately once `task_main`'s turn confirms stop and releases its locks (so multiple delegated children start in parallel right after `task_main` settles).
    - If child threads currently hold locks (e.g., `api` is locked by a child), `task_main` defaults to **read-only mode at `cwd = <task-root>/repos`** (keeping `task_main`'s `cwd` invariant for `native_sessions` reuse while informing `task_main` which repos are currently locked by active children). If the user explicitly targets a non-overlapping unlocked repo subset (`target_repos`), `task_main` acquires those locks directly.
  - **Dynamic lock acquisition (`acquire_repo_write_lock`):** A thread running without pre-declared locks on Claude/Antigravity can claim an unlocked repo on demand via MCP (enforced immediately by `can_use_tool` / `request_permission`). To eliminate AB-BA deadlocks between concurrent threads, `acquire_repo_write_lock(repo)` is **strictly non-blocking**: under the per-repo `checkout_io_lock`, if unlocked, it atomically sets `write_lock_attempt_id`, persists the repo's baseline `before` checkpoint ref + row, and returns `acquired`; if currently locked, it immediately returns a structured `locked_by` response naming the holding thread.
  - **Pre-Milestone-5 provider scope:** In Milestones 2–4, `provider_instance_id` is fixed when a conversation is created (follow-up prompts in the same thread must use the same provider instance while `model` and `effort` remain selectable per turn; to use a different provider on the same task, spawn a `task_child`). Milestone 5 lifts this check for same-thread cross-provider switching.
- **Provider sandbox enforcement & `native_sessions` `cwd` matching:**
  - Because Codex's `workspaceWrite` Seatbelt policy always makes `cwd` itself recursively writable (so subdirectories of `cwd` cannot be excluded via `writableRoots`), the host sets Codex's sandbox mode and `cwd` directly from the attempt's `locked_repos`:
    - **`locked_repos = []` (no write locks):** Codex runs in `readOnly` mode at `cwd = <task-root>/repos`.
    - **`locked_repos` is a strict subset of task repos (e.g., `["api"]` or `["api", "web"]`):** Codex runs in `workspaceWrite` mode with `cwd = <task-root>/repos/<first-locked-repo>`, any additional locked repos + scratch temp dir in `writableRoots`, and `DEVCROFT_TASK_ROOT=<task-root>/repos` in env/prompt context—preserving full read access to sibling repos (`../web`, `../shared`) while OS Seatbelt strictly blocks writes into sibling-locked or unlocked repos.
    - **`locked_repos` covers all task repos (e.g., direct `task_main` turn with no active children):** Codex runs in `workspaceWrite` mode at `cwd = <task-root>/repos` + scratch temp dir.
  - Claude (`can_use_tool`) and Antigravity (`request_permission`) keep `cwd = <task-root>/repos` and enforce exact path-level write checks against `locked_repos` on every mutating tool call.
  - `native_sessions` lookup matches `(conversation_id, provider_instance_id, cwd)`. If a conversation's effective `cwd` changes between turns (for example, an explicit subset-locked turn), the host opens a fresh native session seeded with bounded conversation context rather than resuming a mismatched-`cwd` session.
- **Built-in Editor lock enforcement & write-exclusion boundary:**
  - Strict write exclusion is enforced between **agents and the built-in Editor**. For Task-scoped file refs, `WorkspaceContentService.SaveFile` acquires an in-memory per-`(task_id, workspace_repo_id)` `checkout_io_lock` (the same mutex held around agent repo-lock admission and baseline `before` checkpoint capture), verifies `tasks.cleanup_phase == 'active'` and `task_repos.write_lock_attempt_id IS NULL`, and holds that lock through file write completion—eliminating save-vs-admission races. If locked, `SaveFile` rejects with `FailedPrecondition` (`repo_locked_by_agent`) and the Editor renders files in that repo read-only until released. (Workspace-level files like `AGENTS.md` or `<workspace>/repos/` are never blocked by task locks; Task Terminals show a live lock badge and external IDE edits are user-managed.)
  - On lock release, clean Editor buffers auto-reload from disk; buffers with unsaved local drafts are **never silently overwritten**—they surface a non-destructive `Compare / Reload from disk / Keep draft` banner.

### 4.2 Confirmed Stop, Recovery State Machine & Attempt-Keyed Checkpoints
1. **Progress reports never end an attempt:** An attempt stays `running` until the provider adapter emits its terminal turn event or confirms subprocess exit.
2. **Joint `(work_requests.status, attempts.status)` transitions & host-restart recovery:**

   | Attempt state at crash/stop | Condition verified on stop/restart | Attempt → Request outcome | Repo write locks |
   | --- | --- | --- | --- |
   | `dispatching` | `process_pid IS NULL` AND `acknowledged_at_ms IS NULL` (proven unspawned) | `interrupted` → `interrupted` | Released (no-op baselines cleaned) |
   | `dispatching` / `running` / `waiting_for_input` | `process_pid` confirmed dead (or killed & reaped) AND checkpoint reconciled | `interrupted` → `interrupted` | Released after checkpoint commit |
   | `cancelling` | Native stop confirmed OR `process_pid` confirmed dead AND checkpoint reconciled | `cancelled` → `cancelled` | Released after checkpoint commit |
   | `dispatching` / `running` / `waiting_for_input` / `cancelling` | Process alive/unreaped, PID unknown after spawn began, OR checkpoint capture/reconciliation failed | `uncertain` → `uncertain` | **Retained** until `ResolveUncertainAttempt` |
   | `running` / `waiting_for_input` | Clean native turn finish + checkpoint committed | `completed` / `failed` → `completed` / `failed` | Released in settlement transaction |

   - Cancelling an active attempt persists `attempts.status = 'cancelling'` and `(process_pid, process_start_ms)` before sending the native interrupt (`turn/interrupt`, `control_request: interrupt`, `session/cancel`).
   - All repo write locks stay held until confirmed stop + checkpoint finalization.
3. **Persist `before` baseline before dispatch; finalize or prune after confirmed stop:**
   - **Before** launching the provider (or before returning `acquired` from `acquire_repo_write_lock`), under `checkout_io_lock`, capture each locked repo's starting tree (staged, unstaged, and untracked files via temporary `GIT_INDEX_FILE` parented on `HEAD`, reusing `HEAD` directly when clean) under `refs/devcroft/checkpoints/<attempt-id>/before` and persist the baseline row in `attempt_checkpoints(attempt_id, workspace_repo_id, canonical_rel_path, before_ref, before_oid, before_head_oid, after_ref = NULL, after_oid = NULL, head_oid = NULL)`. This guarantees a crash on a dirty checkout never loses the pre-attempt baseline.
   - On confirmed stop—while still holding the write locks—compute each locked repo's final working tree (`after_oid`, `head_oid`):
     - If changed (`after_oid != before_oid` or `head_oid != before_head_oid`), retain `refs/devcroft/checkpoints/<attempt-id>/after` and finalize `after_ref`, `after_oid`, and `head_oid` on `attempt_checkpoints`.
     - If genuinely untouched (`after_oid == before_oid` and `head_oid == before_head_oid`), delete the no-op `before` ref and baseline `attempt_checkpoints` row inside the settlement transaction so untouched repos leave zero checkpoint clutter.
   - Commit checkpoint finalization/pruning, attempt + work-request outcome, summary, and lock release (`write_lock_attempt_id = NULL`) in **one SQLite transaction**.
4. **Explicit retries (`RetryAttempt`):** Retrying a terminal `failed`, `cancelled`, or `interrupted` `work_request` (or an `uncertain` request after `ResolveUncertainAttempt` clears it) transitions `work_requests.status` back to `'queued'`, allocates `attempt_no + 1` with a fresh `attempt_id`, and updates any linked child card status cleanly without firing stale batch auto-wakes.

### 4.3 Short External Scratch Temp Directories
Because Codex locks `excludeTmpdirEnvVar: true` and `excludeSlashTmp: true` ([milestone-1-findings.md](milestone-1-findings.md#L57))—and placing temp dirs inside `<task-root>/repos/` breaks Unix socket path limits (104 bytes on macOS, 108 bytes on Linux) and tree-walking tools:
- Each writable attempt provisions a platform-appropriate short private scratch directory separate from the host UDS directory: canonical `/private/tmp/devcroft-next-tmp-<uid>/<8-hex-id>` on macOS and `/tmp/devcroft-next-tmp-<uid>/<8-hex-id>` on Linux (mode `0o700`), exports `TMPDIR`/`TMP`/`TEMP` there, whitelists it in provider sandbox writable roots, and cleans it up after confirmed attempt stop and on startup orphan reconciliation.

---

## 5. Child Delegation, Bounded Wake-Up & Independent Reviews

### 5.1 Async Child Delegation (`delegate_child`)
- `task_main` (or the developer via UI) can spawn a `task_child` conversation with:
  - `prompt`: clear instruction for the child thread
  - optional `target_repos[]`: repos to write-lock before dispatch (empty = read-only exploration or dynamic lock acquisition)
  - optional `(provider_instance_id, model, effort)`: validated against the workspace's Profile
  - optional `batch_id` & `wake_parent` flag (`true` by default when delegated by `task_main` via `delegate_child`; `false` by default when spawned directly by the developer via UI `+ Child thread`)
- Each delegation is persisted durably in `delegations` linked to its exact `child_request_id` (with idempotency key `(parent_attempt_id, tool_call_id)`) inside the same transaction that creates the `task_child` conversation and enqueues its initial `work_request`.
- **Interactive steering:** The developer can open any `task_child` conversation directly at any time to send follow-up prompts, cancel/retry attempts, or answer approval/question prompts. Direct user follow-up prompts inside a `task_child` (`source_kind = 'user'`) run normally without re-settling the original delegation or auto-waking `task_main`.
- **Completion, blockers & bounded parent wake-up:**
  - When a delegated `child_request_id` completes, the host posts a compact completion card to `task_main` (linking the child conversation and checkpoint diff summary).
  - If `task_child` hits a blocker (`report_blocker`), fails, becomes `uncertain`, or needs approval/input, the host surfaces it immediately in `task_main` and the header’s **Agents** menu and **does not** auto-wake `task_main`.
  - When all delegations in a `wake_parent = 1` batch succeed cleanly, the host checks `tasks.cleanup_phase == 'active'` inside the same SQLite transaction (so archive/delete cleanup never races with a wake-up). User prompts start at `wake_depth = 0`, and a `child_completion_wake` sets `wake_depth = parent_request.wake_depth + 1`: wakes run for `wake_depth <= 3` (allowing up to 3 automatic continuations per user turn: depths 1, 2, 3); a 4th wake (`wake_depth > 3`) is skipped and posts a notice in **Agents** (*"Children finished — automatic wake limit reached; review in Main"*).

### 5.2 Independent Disposable-Snapshot Reviews (`task_review`)
Starting a Review (from the UI `Review` button or via `start_review` in `task_main`):
1. **Pin exact code state across the full task repo set:** Selects target review repos (defaulting to all modified repos) AND pins every remaining unchanged sibling repo in the task so relative cross-repo build paths (such as `../shared`) remain intact and deterministic:
   - If `task_repos.write_lock_attempt_id IS NOT NULL` (an agent is currently mid-write), **never inspect the live working tree**—pin strictly to the latest completed canonical `attempt_checkpoints.after_oid` (or `base_oid` if no attempt has completed yet) so reviews never snapshot half-written files.
   - If `write_lock_attempt_id IS NULL` (repo is idle):
     - When the working tree is **dirty** (staged, unstaged, or untracked edits), capture a hidden review-pin commit under `refs/devcroft/reviews/<conversation-id>/<repo>` using a temporary `GIT_INDEX_FILE` parented on current `HEAD` and pin that OID.
     - When the working tree is **clean**, pin current **`HEAD`** directly—covering both the latest agent checkpoint and any clean manual `git commit`s made in a terminal—and write `refs/devcroft/reviews/<conversation-id>/<repo>` pointing to `HEAD` whenever `HEAD` is not already retained by an `attempt_checkpoints` row (protecting it against later amends/rebases/`git gc`).
   - Persist the full per-repo manifest (`{ workspace_repo_id -> { repo_name, pinned_oid, modified } }`) in `conversations.pinned_refs_json`.
2. **Always materialize a full-layout disposable snapshot:** Clones every repo in `pinned_refs_json` into `<task-root>/review-snapshots/<conversation-id>/<repo>` checked out at its `pinned_oid` (using the clean `.git` CoW/reflink/hardlink copy, plus its own short external temp dir). Preserving all task relative paths (`api/`, `web/`, `shared/`) guarantees cross-repo builds, tests, and linters run cleanly in isolation even while implementation continues in parallel.
3. **Clean context execution:** Launches `task_review` with the task goal / review prompt and pinned diff metadata—**never** any implementation conversation history. The reviewer has write permission strictly inside `<task-root>/review-snapshots/<conversation-id>/`.
4. **Cleanup & follow-up turns:** Review runs never write to canonical `attempt_checkpoints` or acquire canonical `task_repos` write locks. The host deletes the working directory `<task-root>/review-snapshots/<conversation-id>/` after confirmed stop/exit (plus startup orphan reconciliation) to reclaim disk space, while **retaining `refs/devcroft/reviews/<conversation-id>/*` until the Task is archived or deleted**—so reviewed diff links never break under `git gc` and sending a follow-up prompt in `task_review` cleanly re-materializes the exact same repo manifest (including sibling dependencies and manual commits) from `pinned_refs_json`.

### 5.3 Pull Request Review Threads (`pr_review`) & Selection Anchors
- Opening a PR in the Workspace PR Review surface opens (or creates) the unique persistent `pr_review` conversation linked to `pull_requests(pull_request_id)`.
- Initially the agent inspects the PR diff, metadata, CI checks, and GitHub comments via MCP without disk overhead. If deeper cross-file code inspection is needed, the host lazily materializes a read-only checkout at `<workspace>/pr-checkouts/<repo>/<pr-number>/` pinned to `head_oid` (fast-forwarding/updating cleanly when `head_oid` advances, and automatically pruning the checkout when the PR is closed/merged or the workspace is deleted).
- Selecting code lines in a PR diff, text/HTML elements in an Artifact, or lines in a Task diff attaches a typed **selection anchor** (`anchors_json`) onto the user's message in `work_requests` and `timeline_items`.
- Agent-suggested PR review comments are stored locally in `pr_draft_comments` (`status = 'draft'`) pinned to `head_oid`; nothing posts to GitHub until the developer explicitly approves/submits them as a single comment or batched GitHub pending review. Before posting to GitHub, the host transitions the target drafts to `status = 'submitting'` durably in SQLite; if the host crashes before receiving confirmation, startup reconciliation inspects live GitHub PR comments/reviews before allowing retry so comments are never posted twice. If the PR receives new commits before submission (`draft.head_oid != pull_requests.head_oid`), Devcroft flags the draft as outdated for review/relocation rather than posting stale line numbers.

---

## 6. MCP Scoping & Fresh SQLite Schema

### 6.1 Attempt-Bound MCP Fencing
A delayed MCP request from a finished Attempt A must **never** be attributed to a subsequent Attempt B in the same conversation:
- **Per-attempt bound credentials (preferred where supported):** Adapters that inject per-attempt MCP config or carry trusted native turn correlation bind each MCP token/header directly to `attempt_id`, and the server verifies `caller_attempt_id == active_attempt_id` (refusing any mismatch immediately).
- **Reused long-lived provider sessions (`codex app-server`, persistent `claude`, `agy acp`):** When MCP config is bound once at session creation, the host guarantees no cross-attempt leakage by:
  1. Never admitting Attempt B until Attempt A reaches confirmed stop AND all in-flight MCP HTTP handlers on that session have drained or been cancelled/rejected while `active_attempt_id IS NULL`.
  2. Immediately tearing down and recreating the provider subprocess/session after any non-clean termination (cancel timeout, crash, restart, or `uncertain` resolution) before starting the next turn.
- Every mutating MCP tool carries a deterministic idempotency key derived from `(attempt_id, tool_call_id)` so retries never duplicate delegations, artifacts, or tasks.

### 6.2 Fresh Schema (`workspace.db`)

Each workspace owns its own isolated `workspace.db` (fresh Devcroft Next schema, foreign keys enabled, opaque host-generated IDs, no redundant `pending_effects` outbox). Durable entity paths (`*_rel_path`) are stored **relative to `<workspace-dir>`** so moving `<data-root>` or relocating a workspace directory across disks/machines leaves zero broken paths; only transient process/session records (`attempts.cwd`, `attempts.temp_dir`, `native_sessions.cwd`) store absolute runtime paths:

```sql
CREATE TABLE workspace_meta (
    workspace_id TEXT PRIMARY KEY,
    profile_id TEXT NOT NULL,
    name TEXT NOT NULL,
    routing_rules_json TEXT NOT NULL DEFAULT '{}',
    repo_index_md TEXT NOT NULL DEFAULT '',
    repo_index_updated_at_ms INTEGER,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE workspace_repos (
    workspace_repo_id TEXT PRIMARY KEY,
    repo_name TEXT NOT NULL,
    clone_url TEXT NOT NULL,
    discovery_rel_path TEXT NOT NULL,
    default_branch TEXT NOT NULL,
    indexed_commit_sha TEXT,
    removed_at_ms INTEGER,
    created_at_ms INTEGER NOT NULL
);

CREATE UNIQUE INDEX idx_workspace_repos_active_name
    ON workspace_repos(repo_name) WHERE removed_at_ms IS NULL;

CREATE TABLE tasks (
    task_id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    user_state TEXT NOT NULL DEFAULT 'todo' CHECK(user_state IN ('todo', 'in_progress', 'done')),
    source_chat_id TEXT REFERENCES conversations(conversation_id) ON DELETE SET NULL,
    task_rel_path TEXT NOT NULL,
    cleanup_op TEXT CHECK(cleanup_op IN ('archive', 'delete')),
    cleanup_phase TEXT NOT NULL DEFAULT 'active' CHECK(cleanup_phase IN ('active', 'confirming', 'deleting_files', 'archived')),
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    CHECK(
        (cleanup_phase = 'active' AND cleanup_op IS NULL)
        OR (cleanup_phase = 'archived' AND cleanup_op = 'archive')
        OR (cleanup_phase IN ('confirming', 'deleting_files') AND cleanup_op IS NOT NULL)
    )
);

CREATE TABLE task_repos (
    task_id TEXT NOT NULL REFERENCES tasks(task_id) ON DELETE CASCADE,
    workspace_repo_id TEXT NOT NULL REFERENCES workspace_repos(workspace_repo_id),
    strategy TEXT NOT NULL,
    canonical_rel_path TEXT NOT NULL,
    branch_name TEXT NOT NULL,
    base_ref TEXT NOT NULL,
    base_oid TEXT NOT NULL,
    checkout_phase TEXT NOT NULL CHECK(checkout_phase IN ('pending', 'ready', 'failed')),
    checkout_error TEXT,
    write_lock_attempt_id TEXT REFERENCES attempts(attempt_id) ON DELETE SET NULL,
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (task_id, workspace_repo_id)
);

CREATE TABLE pull_requests (
    pull_request_id TEXT PRIMARY KEY,
    workspace_repo_id TEXT NOT NULL REFERENCES workspace_repos(workspace_repo_id) ON DELETE CASCADE,
    pr_number INTEGER NOT NULL,
    title TEXT NOT NULL,
    author TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('open', 'closed', 'merged')),
    base_ref TEXT NOT NULL,
    head_ref TEXT NOT NULL,
    base_oid TEXT NOT NULL,
    head_oid TEXT NOT NULL,
    watched INTEGER NOT NULL DEFAULT 0,
    task_id TEXT REFERENCES tasks(task_id) ON DELETE SET NULL,
    checks_json TEXT NOT NULL DEFAULT '[]',
    synced_at_ms INTEGER NOT NULL,
    UNIQUE(workspace_repo_id, pr_number)
);

CREATE TABLE conversations (
    conversation_id TEXT PRIMARY KEY,
    kind TEXT NOT NULL CHECK(kind IN (
        'workspace_chat', 'task_main', 'task_child', 'task_review', 'pr_review'
    )),
    task_id TEXT REFERENCES tasks(task_id) ON DELETE CASCADE,
    parent_conversation_id TEXT REFERENCES conversations(conversation_id) ON DELETE SET NULL,
    pull_request_id TEXT REFERENCES pull_requests(pull_request_id) ON DELETE CASCADE,
    title TEXT NOT NULL DEFAULT '',
    pinned_refs_json TEXT NOT NULL DEFAULT '{}',
    snapshot_rel_path TEXT,
    revision INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    CHECK(
        (kind = 'workspace_chat' AND task_id IS NULL AND pull_request_id IS NULL)
        OR (kind = 'task_main' AND task_id IS NOT NULL AND parent_conversation_id IS NULL AND pull_request_id IS NULL)
        OR (kind IN ('task_child', 'task_review') AND task_id IS NOT NULL AND pull_request_id IS NULL)
        OR (kind = 'pr_review' AND task_id IS NULL AND pull_request_id IS NOT NULL)
    )
);

CREATE UNIQUE INDEX idx_conversations_unique_task_main
    ON conversations(task_id) WHERE kind = 'task_main';

CREATE UNIQUE INDEX idx_conversations_unique_pr_review
    ON conversations(pull_request_id) WHERE kind = 'pr_review';

CREATE TABLE workspace_chat_repo_refs (
    conversation_id TEXT NOT NULL REFERENCES conversations(conversation_id) ON DELETE CASCADE,
    attempt_id TEXT NOT NULL REFERENCES attempts(attempt_id) ON DELETE CASCADE,
    workspace_repo_id TEXT NOT NULL REFERENCES workspace_repos(workspace_repo_id) ON DELETE CASCADE,
    turn_start_oid TEXT NOT NULL,
    discussed_ref_name TEXT NOT NULL,
    discussed_oid TEXT NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (conversation_id, attempt_id, workspace_repo_id)
);

CREATE TABLE work_requests (
    request_id TEXT PRIMARY KEY,
    command_id TEXT NOT NULL UNIQUE,
    conversation_id TEXT NOT NULL REFERENCES conversations(conversation_id) ON DELETE CASCADE,
    source_kind TEXT NOT NULL CHECK(source_kind IN ('user', 'parent_delegation', 'child_completion_wake')),
    provider_instance_id TEXT NOT NULL,
    model TEXT NOT NULL,
    effort TEXT NOT NULL DEFAULT '',
    options_json TEXT NOT NULL DEFAULT '{}',
    target_repos_json TEXT NOT NULL DEFAULT '[]',
    anchors_json TEXT NOT NULL DEFAULT '[]',
    prompt TEXT NOT NULL,
    wake_depth INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL CHECK(status IN (
        'queued', 'running', 'completed', 'failed', 'cancelled', 'interrupted', 'uncertain'
    )),
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE UNIQUE INDEX idx_work_requests_one_running_per_conversation
    ON work_requests(conversation_id) WHERE status = 'running';

CREATE TABLE attempts (
    attempt_id TEXT PRIMARY KEY,
    request_id TEXT NOT NULL REFERENCES work_requests(request_id) ON DELETE CASCADE,
    attempt_no INTEGER NOT NULL,
    status TEXT NOT NULL CHECK(status IN (
        'dispatching', 'running', 'waiting_for_input', 'cancelling',
        'completed', 'failed', 'cancelled', 'interrupted', 'uncertain'
    )),
    cwd TEXT NOT NULL,
    temp_dir TEXT NOT NULL DEFAULT '',
    locked_repos_json TEXT NOT NULL DEFAULT '[]',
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

CREATE UNIQUE INDEX idx_attempts_one_active_per_request
    ON attempts(request_id)
    WHERE status IN ('dispatching', 'running', 'waiting_for_input', 'cancelling');

CREATE TABLE delegations (
    delegation_id TEXT PRIMARY KEY,
    command_id TEXT NOT NULL UNIQUE,
    task_id TEXT NOT NULL REFERENCES tasks(task_id) ON DELETE CASCADE,
    parent_conversation_id TEXT NOT NULL REFERENCES conversations(conversation_id) ON DELETE CASCADE,
    parent_attempt_id TEXT REFERENCES attempts(attempt_id) ON DELETE SET NULL,
    child_conversation_id TEXT NOT NULL REFERENCES conversations(conversation_id) ON DELETE CASCADE,
    child_request_id TEXT NOT NULL REFERENCES work_requests(request_id) ON DELETE CASCADE,
    batch_id TEXT NOT NULL,
    wake_parent INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL DEFAULT 'active' CHECK(status IN ('active', 'completed', 'blocked', 'failed', 'cancelled')),
    result_summary TEXT NOT NULL DEFAULT '',
    created_at_ms INTEGER NOT NULL,
    settled_at_ms INTEGER
);

CREATE TABLE attempt_checkpoints (
    attempt_id TEXT NOT NULL REFERENCES attempts(attempt_id) ON DELETE CASCADE,
    workspace_repo_id TEXT NOT NULL REFERENCES workspace_repos(workspace_repo_id),
    canonical_rel_path TEXT NOT NULL,
    before_ref TEXT NOT NULL,
    after_ref TEXT,
    before_oid TEXT NOT NULL,
    before_head_oid TEXT NOT NULL,
    after_oid TEXT,
    head_oid TEXT,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (attempt_id, workspace_repo_id)
);

CREATE TABLE timeline_items (
    item_id TEXT PRIMARY KEY,
    conversation_id TEXT NOT NULL REFERENCES conversations(conversation_id) ON DELETE CASCADE,
    item_seq INTEGER NOT NULL,
    role TEXT NOT NULL,
    kind TEXT NOT NULL,
    content TEXT NOT NULL,
    anchors_json TEXT NOT NULL DEFAULT '[]',
    attempt_id TEXT REFERENCES attempts(attempt_id) ON DELETE SET NULL,
    metadata_json TEXT NOT NULL DEFAULT '{}',
    created_at_ms INTEGER NOT NULL,
    UNIQUE(conversation_id, item_seq)
);

CREATE TABLE native_sessions (
    native_session_id TEXT PRIMARY KEY,
    conversation_id TEXT NOT NULL REFERENCES conversations(conversation_id) ON DELETE CASCADE,
    provider_instance_id TEXT NOT NULL,
    cwd TEXT NOT NULL,
    native_ref TEXT NOT NULL,
    coverage_item_seq INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE runtime_requests (
    runtime_request_id TEXT PRIMARY KEY,
    attempt_id TEXT NOT NULL REFERENCES attempts(attempt_id) ON DELETE CASCADE,
    conversation_id TEXT NOT NULL REFERENCES conversations(conversation_id) ON DELETE CASCADE,
    native_request_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('permission', 'question')),
    status TEXT NOT NULL CHECK(status IN ('pending', 'answered', 'expired', 'cancelled')),
    title TEXT NOT NULL,
    detail TEXT NOT NULL,
    options_json TEXT NOT NULL DEFAULT '[]',
    decision TEXT NOT NULL DEFAULT '',
    answer_json TEXT NOT NULL DEFAULT '',
    created_at_ms INTEGER NOT NULL,
    resolved_at_ms INTEGER,
    UNIQUE(attempt_id, native_request_id)
);

CREATE TABLE artifacts (
    artifact_id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    mime_type TEXT NOT NULL,
    latest_rev INTEGER NOT NULL DEFAULT 1,
    created_by_conversation_id TEXT REFERENCES conversations(conversation_id) ON DELETE SET NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE artifact_revisions (
    artifact_id TEXT NOT NULL REFERENCES artifacts(artifact_id) ON DELETE CASCADE,
    rev INTEGER NOT NULL,
    storage_rel_path TEXT NOT NULL,
    summary TEXT NOT NULL DEFAULT '',
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (artifact_id, rev)
);

CREATE TABLE task_artifacts (
    task_id TEXT NOT NULL REFERENCES tasks(task_id) ON DELETE CASCADE,
    artifact_id TEXT NOT NULL REFERENCES artifacts(artifact_id) ON DELETE CASCADE,
    relation TEXT NOT NULL CHECK(relation IN ('produced', 'consumed')),
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (task_id, artifact_id, relation)
);

CREATE TABLE pr_draft_comments (
    draft_id TEXT PRIMARY KEY,
    pull_request_id TEXT NOT NULL REFERENCES pull_requests(pull_request_id) ON DELETE CASCADE,
    author_kind TEXT NOT NULL CHECK(author_kind IN ('user', 'agent')),
    head_oid TEXT NOT NULL,
    file_path TEXT NOT NULL,
    line_start INTEGER NOT NULL,
    line_end INTEGER NOT NULL,
    side TEXT NOT NULL DEFAULT 'RIGHT',
    body TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'draft' CHECK(status IN ('draft', 'submitting', 'submitted', 'discarded')),
    created_at_ms INTEGER NOT NULL
);

CREATE TABLE command_receipts (
    command_id TEXT PRIMARY KEY,
    command_kind TEXT NOT NULL,
    payload_hash TEXT NOT NULL,
    response_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
);

CREATE TABLE stream_events (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    scope TEXT NOT NULL,
    kind TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
);
```

### 6.3 Desktop Recovery Snapshots
- **`GetWorkspace`:** returns workspace metadata, `workspace_repos`, `tasks` (with summary status badges), and `workspace_chats`.
- **`GetTask`:** returns task metadata, `main_conversation_id`, `child_conversations`, `review_conversations`, `task_repos` (checkout status, `write_lock_attempt_id`, modified/diff summary, latest checkpoint OID), linked `artifacts`, and linked `pull_requests`.
- **`GetConversation`:** returns paginated `timeline_items` (including structured `anchors_json`), queued/active `work_requests` + `attempts`, pending `runtime_requests`, `delegations`, and `high_water_seq`.

---

## 7. Vertical-Slice Delivery & Acceptance Criteria

### Delivery Sequence
1. **Milestone 2 — Slice 1 (Core workspace chat + seamless direct Task execution with Scripted + Codex):** Fresh `host.db` + per-workspace `workspace.db` → `workspace_chat` (`sync_repo`/`checkout_ref` + turn-start pins + drift disclosure + strict `base_ref`) → `create_task` (isolated `<task-root>/repos/` view) → `task_main` direct execution with per-repo write locks, external scratch temp dir, confirmed-stop cancellation, and attempt-keyed checkpoints → lock-aware task-scoped Editor & grouped Diff view (`base` vs. `uncommitted` + checkpoint diffs) → task-scoped & workspace-root (`<workspace>/repos`) `libghostty-vt` terminals → reopen & host-kill recovery (`ResolveUncertainAttempt`).
2. **Milestone 2 — Slice 2 (Interactive child delegation, parallel repo locks & disposable snapshot reviews):** `delegate_child` (`task_child` with sibling reads, per-repo write locking, Codex subset-repo `cwd`/`writableRoots` enforcement, parallel repo execution, same-repo queueing, interactive direct chat, async result delivery + bounded parent wake-up) → `task_review` (fresh context, always-materialized disposable CoW snapshot of modified repos including manual edits, runnable tests in parallel with implementation).
3. **Milestone 3 (Multi-provider, Artifacts & Inbox):** Claude and Antigravity adapters in `crates/agent-runtime` (cross-provider child delegation within Profile boundaries), versioned Markdown & sandboxed HTML Artifacts with structured selection anchors, rich chat UI, separate agent activity and global notifications.
4. **Milestone 4 (Wiki, PR Review, General Chats, Tools & Linux):** Git-backed versioned Markdown Wiki + FTS5 + built-in Wiki editor & 1-click undo, `pr_review` threads + lazy PR head checkouts + batched/drafted GitHub reviews, General Chats, Tools, and Linux desktop packaging.

### Acceptance Criteria
- **Seamless Task + sibling exploration:** A task starts without picking repos upfront; `task_main` can inspect any repo in `<task-root>/repos/` and edit one or multiple repos seamlessly, and Diff view automatically discovers only modified repos with working `against base` / `uncommitted` / checkpoint toggles.
- **Turn-scoped pins, branch movement & task isolation:** Switching a branch in `workspace_chat` updates `<workspace>/repos/` without disturbing any active Task's `<task-root>/repos/`. A turn starting on commit A, switching to B, and spawning a task pins the discussed commit accurately and discloses external drift; an unresolvable explicit `base_ref` fails with `InvalidArgument`.
- **Delayed MCP attribution & `AddWorkspaceRepo` deferral:** Delivering a delayed MCP request from Attempt A during Attempt B creates no task, artifact, or child. Adding a workspace repo during a root-writable Codex turn defers materialization into that task until settlement; removing and re-adding a repo name leaves existing active task checkouts intact.
- **Parallel children, per-repo write locks & Editor serialization:** Two `task_child` threads targeting `api` and `web` run in parallel (both able to read sibling repos while blocked from writing into each other's locked repo), while two write requests targeting `api` serialize cleanly. `SaveFile` racing agent admission serializes cleanly under `checkout_io_lock`; while an agent holds `api`'s write lock, the Editor renders `api` read-only and rejects `SaveFile`; once unlocked, clean buffers reload and dirty drafts preserve a compare/reload banner.
- **Confirmed stop, dirty-start crash checkpoints & restart recovery:** Killing/restarting the host during `dispatching` (after spawn), `running`, or `cancelling` retains repo write locks as `uncertain` until `ResolveUncertainAttempt`, keeping queued writers waiting through restart; a crash starting from uncommitted manual edits still preserves the `before` baseline ref so `before/after` diff remains intact. Interrupting archive vs. delete after removing the first checkout resumes accurately to `archived` vs. deleted.
- **Retry & full-layout disposable snapshot review:** Failing attempt 1, retrying successfully as attempt 2 with different edits, and starting a `task_review` runs cross-repo builds/tests (including unchanged sibling dependencies like `../shared`) inside a disposable CoW snapshot of attempt 2 without touching `<task-root>/repos/`; starting a review after clean manual terminal commits OR dirty Editor edits pins and reviews those changes accurately and reproduces the same manifest on follow-up review turns.
- **Bounded parent wake-up:** Delegating 2 parallel `task_child` threads with `wake_parent = 1` wakes `task_main` once both succeed (allowing wakes at `wake_depth = 1, 2, 3`, skipping the 4th with a notice in **Agents**, and never auto-waking on blockers, approvals, cleanup, or direct user follow-up turns inside a child thread).

---

## 8. Open Probes (Validate in Milestone 2 / 3)

1. **Short external scratch temp dirs across OSes & providers:** Verify `/private/tmp/devcroft-next-tmp-<uid>/<8-hex-id>` (macOS) and `/tmp/devcroft-next-tmp-<uid>/<8-hex-id>` (Linux) bind Unix sockets and run `cargo test` in Codex `sandboxPolicy.writableRoots` (with `excludeTmpdirEnvVar: true`, `excludeSlashTmp: true`); verify equivalent behavior on Claude (`can_use_tool`) and Antigravity (`--sandbox`) in Milestone 3.
2. **Subset-repo lock enforcement with sibling reads on Codex & Antigravity:** Verify that running a single-repo/subset-repo `task_child` on Codex with `cwd = <task-root>/repos/<first-locked-repo>` (plus any remaining locked repos in `writableRoots`) permits reading sibling repos (`../web`, `../shared`) under Seatbelt while blocking writes outside the locked repos; verify equivalent behavior on Antigravity `--sandbox` in Milestone 3.
3. **Provider session continuity:** Measure launch/resume latency with attempt-bound MCP fencing; if a provider cannot resume cleanly under the required profile/scope, start a fresh native session seeded with bounded conversation context.
