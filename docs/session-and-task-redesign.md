# Session & Task Architecture Redesign Plan

This plan separates **Sessions** (the frictionless agent execution gateway) from **Tasks** (durable issue/ticket work tracking) across `crates/protocol`, `crates/agent-runtime`, `crates/host`, `crates/client`, and `desktop/`.

Per [AGENTS.md](../AGENTS.md), this is a clean break with **no backward-compatibility shims**—legacy `workspace_chat`, `task_main` checkout ownership, drift disclosure, and upfront creation dialogs are removed outright.

---

## 1. Core Domain Model

```mermaid
flowchart LR
    WS["Workspace"] --> S["Sessions (Sidebar)\nPrimary gateway"]
    WS --> T["Tasks (Dedicated Tab)\nIssues / Tickets"]
    WS --> A["Artifacts\nRFCs / Plans / Mockups"]
    WS --> PR["Pull Requests\nGitHub PRs & Reviews"]
    WS --> R["Repositories\nClean read-only mirrors"]

    S <-->|"many-to-many\n(session_tasks)"| T
    T <-->|"parent_task_id"| Sub["Subtasks"]
    T <-->|"task_artifacts"| A
    T <-->|"task_pull_requests"| PR
    S -->|"lazy cow_clone\n(session_repos)"| SC["sessions/<id>/repos/<repo>"]
    S -->|"child & review\nthreads"| Th["session_main / child / review"]
```

### Sessions (Work Execution)
- **Instant start, zero modal:** Clicking `+` focuses a blank draft composer immediately (no dialog, no upfront title, no upfront git cloning). Persists on first prompt via a single RPC and auto-titles from the first message (editable anytime).
- **One unified conversation family:** `session_main`, `session_child`, `session_review` (plus `pr_review` on PRs and `general` in `host.db`). `workspace_chat` is deleted.
- **Lazy per-repo isolation:** Starts with an empty `<ws>/sessions/<session-id>/repos/` directory and zero checkouts. Checkouts are materialized on demand per repo via `cow_clone`—never locking other repos or other sessions.
- **Independent lifecycle:** Archiving or deleting a Session cleans up its checkouts after warning about dirty or unpushed work. Linked Tasks, their Artifacts, and PRs survive. Explicit artifact cleanup can remove artifacts produced by the session that have no Task links.

### Tasks (Work Tracking)
- **Real issues/tickets with zero git machinery:** Workspace-scoped, sequential human-readable numbers (`#1`, `#2`, ...), `title`, Markdown `description`, `status` (`todo` | `in_progress` | `done`), optional `parent_task_id` (subtasks), and soft `archived_at_ms`.
- **Auto-derived progress (computed on read):**
  - Subtasks: `subtask_done / subtask_total`
  - Description Markdown checklists: `checklist_done / checklist_total`
  - Linked PRs: `pr_merged / pr_total`
  - Live session count (`active_session_count` / `session_count`)
- **Comments & cross-session continuity:** GitHub-style `task_comments` authored by `user`, `agent`, or `system`. Starting a new Session from a Task automatically injects the Task description, subtask status, linked artifact summaries, linked PR statuses, and recent comments into the agent's launch context.
- **Many-to-many linking:** Tasks link to `0..N` Sessions (`session_tasks`), `0..N` Artifacts (`task_artifacts` with relation like `plan`, `rfc`, `design`, `mockup`, `reference`), and `0..N` Pull Requests (`task_pull_requests`).
- **Sync-ready schema (not built yet):** Nullable `external_source`, `external_id`, `external_url`, `external_synced_at_ms` on `tasks` and `external_comment_id` on `task_comments`.

---

## 2. Lazy Checkout & Zero-Confusion Execution Design

### On-Disk Layout
```text
<data-root>/workspaces/<workspace-id>/
  workspace.db
  AGENTS.md
  skills/
  artifacts/
  repos/
    <repo>/                                # Clean read-only default-branch mirrors (fetch-only)
  sessions/
    <session-id>/
      repos/
        <repo>/                            # Lazily materialized via cow_clone ONLY when touched
      review-snapshots/
        <conversation-id>/<repo>/          # Disposable CoW snapshot of session's checked-out repos
  pr-checkouts/
    <repo>/<pr-number>/
```

### Execution Model: No OS Sandboxing (Simplified `agent-runtime`)
Devcroft **does not enforce OS sandboxing** (no `/usr/bin/sandbox-exec` Seatbelt wrapper for Antigravity, no Codex `read-only`/`workspace-write`/`excludeTmpdirEnvVar`/`excludeSlashTmp` confinement, no Claude path-denial blocking in `can_use_tool`, and no per-attempt external `ScratchTempDir`). Toolchains like `cargo`, `rustup`, shared `CARGO_TARGET_DIR`, `npm`, `mise`, `docker`, SSH agent, and `gh` work without friction.

What **is** kept:
- **Profile credential isolation (`ScrubbedEnv`):** Work/Personal accounts stay strictly separated (`CODEX_HOME`, `CLAUDE_CONFIG_DIR`, Antigravity profile home, `GH_CONFIG_DIR`, Git author/SSH identity).
- **Provider approval policies:** Interactive approvals remain controlled by the user's composer execution options.
- **Isolated `cow_clone` checkouts & checkpoints:** Parallel sessions never collide on files or branches, and per-turn `before`/`after` Git checkpoints still power turn diffs.
- **Within-session child coordination:** Per-repo `session_repos.write_lock_attempt_id` serializes writes only between sibling child threads inside the same session.

### Continuing task work

- **Run in Child** opens the child thread dialog for an unfinished subtask in a linked active session. The prompt includes the parent and subtask descriptions, asks the child to update the subtask, and requests a short handoff on the parent so the next session receives it in task context.
- **New session** from a task defaults to a fresh branch. Select **Continue existing branch** to prepare a clean checkout before the first turn. Active sessions supply committed changes only. Archived sessions supply a branch name to fetch from origin. Linked PRs use the GitHub pull ref and track origin only when the branch points to that commit.
- For MCP, pass `continue_branch: true` and `branch_name` to `checkout_repo`. Optionally pass `source_session_id` for an independent local copy with no upstream or `pr_number` for a PR head. The diff and PR base stays separate in `base_ref`. Missing refs fail the checkout. A duplicate branch within one session is rejected.

### CWD & Mid-Turn `checkout_repo` Flow
- Every session creates `<ws>/sessions/<session-id>/repos/` on disk. It starts empty unless a continuation is selected.
- `session_main` runs with:
  - `cwd = <ws>/sessions/<session-id>/repos` (stays stable across all turns so `native_sessions` never resets, and prevents accidental relative-path edits into `<ws>/repos`)
  - `DEVCROFT_WORKSPACE_REPOS = <ws>/repos` (shared exploration mirror — agents read here, never edit here)
  - `DEVCROFT_SESSION_ROOT = <ws>/sessions/<session-id>/repos`
- **Mid-turn `checkout_repo` works seamlessly on all 3 providers:** When an agent calls MCP `checkout_repo(repos: ["api"], base_ref?, branch_name?)`:
  1. Host validates `base_ref` (defaulting to `origin/<default-branch>` → local `<default-branch>` → `HEAD` in `<ws>/repos/api`).
  2. Host runs clean `.git`-only `cow_clone` into `<ws>/sessions/<session-id>/repos/api` on `devcroft/<session-short-id>` (or custom branch name).
  3. Host inserts `session_repos`, marks `write_lock_attempt_id = active_attempt_id`, captures baseline `before` checkpoint, emits a live stream event, and returns `{ repo_name, path, branch_name, base_ref, base_oid }`.
  4. The agent edits, builds, and tests `./api/...` immediately **in the same turn** with zero restart and full toolchain access.
- **Parallel sessions & child threads:**
  - Across different sessions: **zero locking**. Session A and Session B each own independent `cow_clone` checkouts of `api` and run fully in parallel.
  - Within a single session: `session_child` coordinates per-repo write locks on `session_repos` (just like today's `task_child`). If `delegate_child(target_repos=["web"])` targets a repo not yet checked out in the session, the host auto-materializes it before dispatching the child.
- **`<ws>/repos/` stays clean and race-free:** Multiple sessions read `<ws>/repos/` concurrently; no session switches branches in `<ws>/repos/` (`sync_repo`/`checkout_ref` are replaced by `fetch` + `checkout_repo(repo, base_ref)`).

### Keeping Empty Checkouts Invisible / Zero-Confusion in the UI
- **Draft composer:** Clicking `+` opens an empty composer without creating a DB row until the first message is sent.
- **Session Inspector (before first checkout):** Shows Linked Tasks, a clean subtle status (*"Exploring workspace read-only — repos check out automatically on edit"*) plus an optional manual **"Check out repo…"** button for users who want to open a repo in the Editor/Terminal before prompting.
- **Terminal:** If the session has checked-out repos, opens in `<ws>/sessions/<id>/repos` (or selected checked-out repo). If **no** repos are checked out yet, opens in `<ws>/repos` so the developer never lands in an empty folder.
- **Editor:** Shows checked-out repos as writable (lock-aware). Before any checkout, either opens workspace-root files read-only with a one-click **"Check out to edit"** action or lists workspace repos cleanly.
- **Diff:** Quiet/empty state until at least one repo is checked out; then shows grouped multi-repo diff (`against_base`, `uncommitted`, `attempt_checkpoint`) identically to today.

---

## 3. Fresh SQLite Schema (`workspace.db`)

Collapse `workspace_0001..0010.sql` into a single clean `workspace_0001.sql`:

| Table | Responsibility |
| --- | --- |
| `workspace_meta` | Workspace metadata + `next_task_number INTEGER NOT NULL DEFAULT 1` |
| `workspace_repos` | Active & soft-removed workspace repository mirrors |
| `sessions` | `session_id`, `title`, `session_rel_path`, `cleanup_op`, `cleanup_phase`, `cleanup_delete_artifacts`, timestamps |
| `session_repos` | Lazily checked-out repos for a session (`session_id`, `workspace_repo_id`, `strategy`, `canonical_rel_path`, `branch_name`, `base_ref`, `base_oid`, `checkout_phase`, `checkout_error`, `write_lock_attempt_id`) |
| `tasks` | `task_id`, `task_number` (UNIQUE), `parent_task_id`, `title`, `description`, `status` (`todo`/`in_progress`/`done`), `sort_order`, nullable `external_*` sync fields, `archived_at_ms`, timestamps |
| `task_comments` | `comment_id`, `task_id`, `author_kind` (`user`/`agent`/`system`), `author_label`, `session_id`, `conversation_id`, `body`, `external_comment_id`, timestamps |
| `session_tasks` | Many-to-many `(session_id, task_id, created_at_ms)` |
| `task_artifacts` | Many-to-many `(task_id, artifact_id, relation, created_at_ms)` |
| `task_pull_requests` | Many-to-many `(task_id, pull_request_id, created_at_ms)` |
| `conversations` | `kind IN ('session_main', 'session_child', 'session_review', 'pr_review')`, `session_id`, `parent_conversation_id`, `pull_request_id`, `pinned_refs_json`, `snapshot_rel_path`, `revision` |
| `work_requests`, `attempts`, `attempt_checkpoints`, `delegations`, `timeline_items`, `native_sessions`, `runtime_requests` | Scoped to `session_id` / `conversation_id` (unchanged reliability invariants) |
| `artifacts`, `artifact_revisions`, `artifact_revision_assets` | Unchanged versioned workspace artifacts |
| `pull_requests`, `pr_draft_comments`, `pr_watch_rules` | `pull_requests` drops `task_id` FK (replaced by `task_pull_requests`) and adds optional `session_id` |
| `command_receipts`, `stream_events` | Unchanged idempotency & live event log |

The fresh schema removes `workspace_chat_repo_refs` and per-attempt scratch directory paths. Existing workspace databases are rejected and must be recreated for this cutover.

The host migration renames `inbox_items.task_id` to `session_id` and drops the obsolete `general_attempts.temp_dir` column. General chat history, profiles, provider accounts, settings, and the Wiki are retained.

---

## 4. gRPC Contract & MCP Tooling

### gRPC Services (`crates/protocol/proto/devcroft/v1/`)
- **`workspace.proto` (`WorkspaceService`):** Workspace CRUD + **Session** lifecycle (`CreateSession`, `GetSession`, `RenameSession`, `CheckoutSessionRepos`, `RetrySessionCheckouts`, `ArchiveSession`, `DeleteSession`, `CancelSessionCleanup`, `GetSessionDiff`, `DiscardSessionChanges`). Remove `GetWorkspaceChatDrift` and all old task-checkout RPCs.
- **`task.proto` (new `TaskService`):**
  - `ListTasks(workspace_id, status?, parent_task_id?, include_archived?, query?)`
  - `GetTask(workspace_id, task_id)` — returns full task, computed progress, subtasks, comments, linked sessions, linked artifacts, linked PRs
  - `CreateTask` (title, description, status, optional `parent_task_id`, optional `session_ids`, `artifact_ids`)
  - `UpdateTask` (title, description, status, `parent_task_id`, `sort_order`)
  - `ArchiveTask` / `DeleteTask`
  - `AddTaskComment` / `UpdateTaskComment` / `DeleteTaskComment`
  - `LinkSessionTask` / `UnlinkSessionTask`
  - `LinkTaskArtifact` / `UnlinkTaskArtifact`
  - `LinkTaskPullRequest` / `UnlinkTaskPullRequest`
- **`thread.proto` (`ThreadService`):** Replace `task_id` with `session_id`; `ConversationKind` becomes `SESSION_MAIN`, `SESSION_CHILD`, `SESSION_REVIEW`, `PR_REVIEW`, `GENERAL`. Remove `DeleteWorkspaceChat` and `StartTask`.
- **`content.proto` & `terminal.proto`:** Use session IDs and scopes for checkouts, terminals, and session artifact/PR queries. Read task artifact and PR links through `TaskService`.
- **`host.proto`:** Replace `task_id` → `session_id` on `InboxItem` and `AgentSession`.

### Embedded MCP Tools (`crates/host/src/mcp.rs`)
- **Session repo tools:** `query_repo_index`, `refresh_repo_index`, `checkout_repo` (materializes 1+ repos into the session mid-turn), `list_session_repos`, `acquire_repo_write_lock` (child threads).
- **Task tools (direct execution with agent attribution, no approval prompt):**
  - `list_tasks`, `get_task` — inspect tasks, subtasks, progress, linked artifacts/PRs, and comment history.
  - `create_task` — create tasks or subtasks (`parent_task_id`), auto-linking to the current session.
  - `update_task` — update `title`, `description` (including checking off Markdown checklist items), `status` (`todo` | `in_progress` | `done`), `parent_task_id`, or `sort_order`.
  - `add_task_comment`, `update_task_comment` — post or refine Markdown progress/handoff/review comments, automatically attributed with `author_kind = 'agent'`, provider/session label, `session_id`, and `conversation_id`, streaming live to the UI.
  - `link_session_task`, `unlink_session_task`, `link_task_artifact`, `unlink_task_artifact`, `link_task_pull_request`, `unlink_task_pull_request` — manage many-to-many links directly.
  - **Scope by thread kind:** `session_main` and `session_child` have full task read/create/update/comment/link access (so a child working on a subtask can mark it done and leave a summary comment directly); `session_review` and `pr_review` have `list_tasks`, `get_task`, and `add_task_comment` (to post review findings on linked tasks).
- **Artifact & PR tools:** `create_artifact`, `update_artifact` (plus existing PR review tools).
- **Orchestration & Wiki:** `delegate_child`, `start_review`, `list_child_threads`, `read_child_result`, `report_progress`, `report_blocker`, `read_session_diff`, plus all Wiki tools.
- **Deleted MCP tools:** `sync_repo`, `checkout_ref`, `git_status` (on workspace mirror).

---

## 5. Desktop UI Design (`desktop/`)

### Workspace Navigation (Sidebar Footer)
Replace the old `Tasks` + `Workspace Chats` split tabs with 6 clean workspace views:
1. **Sessions** (`page = "sessions"`) — Left sidebar shows a flat list of Sessions (sorted by activity, showing live status dot + compact `#14` linked task chip if any) and a single `+` button that immediately focuses a blank draft composer.
2. **Tasks** (`page = "tasks"`) — Dedicated full-pane workspace view (matching Pull Requests' layout pattern).
3. **Artifacts** (`page = "artifacts"`)
4. **Pull Requests** (`page = "pull-requests"`)
5. **Repositories** (`page = "repositories"`)
6. **Workspace Settings** (`page = "workspace-settings"`)

### Session View (`page = "sessions"`)
- **Draft composer:** Immediate input + model selector + optional attached Task chips (e.g., pre-populated when launched from a Task). Sending the first message creates the session + enqueues the turn seamlessly.
- **Header:** Editable session title, thread strip (`Main`, `Child`, `Review`), tool switches (`Diff`, `Editor`, `Terminal`), `+ Child`, `Review`.
- **Right Inspector (`SessionInspector`):**
  - **Linked Tasks** (chips/cards with status dot & `#number`, click to jump to Task, `+ Link` / `+ Create`)
  - **Repositories** (checked-out repos with diff stats, branch name, lock badge, Diff/Editor/External IDE actions. Before checkout, show a read-only empty state and the manual `Check out repo…` picker.)
  - **Threads** (Main, Children, Reviews)
  - **Artifacts** & **Pull Requests**

### Dedicated Tasks View (`page = "tasks"`, new `TasksView.tsx`)
- **Left list / filter bar:** Search, status filter (`All` / `Todo` / `In Progress` / `Done` / `Archived`), flat or parent/subtask tree view, inline `+ New Task` button. Each row shows `#number`, status dot, title, derived progress (`3/5`), PR badges, and live agent indicator if an active session is linked.
- **Main detail pane:**
  - Header: `#number`, inline editable title, status switcher (`Todo` / `In Progress` / `Done`), **"+ New Session"** primary CTA (opens a fresh session composer pre-linked to this task), Archive/Delete menu.
  - **Description:** Markdown view with inline edit toggle (supports clickable checkboxes that update progress).
  - **Subtasks:** Checklist of child tasks with quick inline `+ Add subtask`, status toggle, and click-to-open.
  - **Linked Artifacts:** Cards for RFCs, plans, design docs, mockups (click to open in Artifact view, `+ Link artifact`).
  - **Linked Pull Requests:** PR cards showing repo, `#pr`, state (`open`/`merged`/`closed`), CI checks, click to open in PR Review view, `+ Link PR`.
  - **Linked Sessions:** Past and active sessions that worked on this task, with live status dots and click-to-jump.
  - **Comments & Activity:** Chronological Markdown comment thread (human notes + agent handoff summaries) with composer at the bottom.

### Deleted Desktop Files
- `desktop/screens/CreateChatDialog.tsx`
- `desktop/screens/CreateTaskDialog.tsx`
- `desktop/screens/WorkspaceChatStatusBar.tsx`

---

## 6. Phased Implementation Plan

### Phase 1: Docs, Protocol & Fresh DB Schema
- [x] Update the [UX specification](devcroft-ux.md) and [backend architecture](devcroft-v2-architecture.md). Fold the threading specs into those documents and this plan.
- [x] Refactor `crates/protocol/proto/devcroft/v1/` (`workspace.proto`, `task.proto`, `thread.proto`, `content.proto`, `terminal.proto`, `host.proto`) and `crates/client`.
- [x] Replace the workspace migration chain with `workspace_0001.sql`, add `host_0011.sql`, and update the low-level workspace DB helpers. Host service adoption follows in Phase 2.

### Phase 2: Host Backend & Agent Runtime

- [x] Simplify `crates/agent-runtime/`:
   - Remove OS sandboxing (`SandboxMode` confinement, `/usr/bin/sandbox-exec` Seatbelt wrapper in `antigravity.rs`, Codex `excludeTmpdirEnvVar`/`excludeSlashTmp` and `codex_path_allowed`, Claude path-blocking in `can_use_tool`, `TaskExecutionLayout`, and `ScratchTempDir` per-attempt temp dirs). Keep `ScrubbedEnv` profile account isolation and approval policies.
   - Update `crates/agent-runtime/src/context.rs` (`ConversationKindContext` + `DEVCROFT_WORKSPACE_REPOS` / `DEVCROFT_SESSION_ROOT` + linked Task context rendering).
- [x] Refactor `crates/host/src/` (`workspaces.rs`, `checkouts.rs`, `threads.rs`, `orchestrator.rs`, `terminal.rs`, `content.rs`, `pull_requests.rs`, `inbox.rs`, `server.rs`):
   - Move checkout ownership from tasks to sessions.
   - Implement lazy `checkout_repo` (mid-turn checkout + lock + baseline checkpoint; auto-materialize for `delegate_child`).
   - Delete `workspace_chat`, drift disclosure, eager all-repo cloning, retroactive `AddWorkspaceRepo` cloning, and per-attempt scratch handling in the orchestrator and general chat service.
- [x] Add `crates/host/src/tasks.rs` (`TaskManager`: CRUD, `#number`, subtasks, derived progress, comments, many-to-many session/artifact/PR linking, session launch context builder).
- [x] Update `crates/host/src/mcp.rs` with `checkout_repo` and Task MCP tools.
- [x] Update Rust integration tests and verify `cargo fmt --all -- --check` and `cargo test --workspace --locked`.

The Rust workspace run passed 171 tests. One live Antigravity test was skipped because it requires a signed-in account.

### Phase 3: Desktop Bridge & Session Experience
- [x] Update the desktop Rust bridge for the session RPCs and the TaskService operations used by the session composer and inspector.
- [x] Port [workspace navigation](../desktop/screens/WorkspaceLayout.tsx), the [session inspector](../desktop/screens/SessionInspector.tsx), conversations, Diff, Editor, Terminal, and keyboard actions to sessions.
- [x] Remove the obsolete creation dialogs and workspace chat status bar. The `+` button focuses a local draft, and the first message creates the session and queues the turn. Diff, Editor, and Terminal support sessions with no checkouts.

The desktop check and all 82 desktop tests passed. The macOS preview was verified with temporary seeded data.

### Phase 4: Dedicated Tasks View & Full Verification
- [x] Build the [dedicated Tasks view](../desktop/screens/TasksView.tsx) with search, status filters, hierarchy, task and subtask editing, Markdown checklists, derived progress, comments, and links to sessions, artifacts, and pull requests.
- [x] Open a prelinked session draft from a task. Carry selected tasks into PR creation and link existing PRs and artifacts from their viewers or the task detail.
- [x] Cover task management, draft preservation during workspace refresh, and PR task selection in `desktop/App.test.tsx`. Verify the native Tasks and artifact-link flows with isolated data.
- [x] Pass Rust formatting, `cargo test --workspace --locked`, `mise run test-isolation`, the desktop type check, and the desktop test suite.

Verification passed 172 Rust workspace tests, 84 desktop tests, two desktop bridge checklist tests, and all coexistence and packaging checks. The live Antigravity test was skipped because it requires a signed-in account.
