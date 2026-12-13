# Plan 003: Batch SQLite N+1 queries, move blocking RPCs onto `spawn_blocking`, and cache Wiki FTS indexing

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md` — unless a reviewer dispatched you and told you they
> maintain the index.
>
> **Drift check (run first)**: `git diff --stat b5ba2a7..HEAD -- crates/host/migrations/ crates/host/src/workspaces.rs crates/host/src/tasks.rs crates/host/src/profiles.rs crates/host/src/server.rs crates/host/src/wiki.rs crates/host/src/wiki/index.rs`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P1
- **Effort**: M
- **Risk**: MED
- **Depends on**: none (note: if running before Plan 006, add indexes via new migrations or directly if Plan 006 squashes migrations later)
- **Category**: perf
- **Planned at**: commit `b5ba2a7`, 2026-12-13

## Why this matters

Three host-side bottlenecks grow linearly with daily workspace history:
1. **N+1 SQLite queries**: `load_workspace` runs `7N + 11` queries per workspace (`8` queries in `load_workspace_summary` + `7` per-session queries in `load_session_summary`), `list_tasks` runs `N + 1` queries (each with 6 correlated subqueries in `apply_progress`), and `load_all_profiles` runs `2N + 1` queries, while several hot join columns lack indexes.
2. **Blocking SQLite on Tokio worker threads**: While `WorkspaceServiceImpl`, `TaskServiceImpl`, `WikiServiceImpl`, and `TerminalServiceImpl` already use `tokio::task::spawn_blocking`, `ProfileServiceImpl`, `InboxServiceImpl`, `ThreadServiceImpl`, and `WorkspaceContentServiceImpl`'s PR RPCs still acquire `Mutex<Connection>` directly on async Tokio workers, risking stalls on active gRPC event/terminal streams under DB contention.
3. **Wiki full-tree rescan on every read**: Every `WikiStore::list()`, `search()`, and `get()` walks the entire `entries/` directory, reads every `.md` file into memory, parses YAML frontmatter, SHA-256 hashes every file, opens a fresh `rusqlite::Connection`, and executes the full `SCHEMA` batch.

## Current state

- `crates/host/src/db/host_db.rs:37-40` & `crates/host/src/db/workspace_db.rs:51-55` — both wrap `Mutex<rusqlite::Connection>` with WAL + `busy_timeout(5s)`.
- **N+1 queries**:
  - `crates/host/src/workspaces.rs:3010-3085` (`load_workspace_summary`): 1 `workspace_meta` query + 7 separate `SELECT COUNT(*)` queries.
  - `crates/host/src/workspaces.rs:3087-3148` (`load_workspace`): calls `load_workspace_summary`, re-queries `workspace_meta`, fetches repos + `session_id`s, then loops `load_session_summary` (`workspaces.rs:3150-3241`, 7 queries per session: `sessions`, `session_repos`, active `attempts`, pending `runtime_requests`, blocked `delegations`, uncertain `attempts`, `tasks::linked_tasks`).
  - `crates/host/src/tasks.rs:48-80` (`list_tasks`): fetches rows from `tasks`, then calls `apply_progress(conn, row)` (`tasks.rs:569-603`, 6 scalar subqueries per task).
  - `crates/host/src/profiles.rs:1646-1660` (`load_all_profiles`): fetches `profile_id`s, then loops calling `load_profile` (2 queries each).
- **Missing indexes**:
  - `workspace.db` (`crates/host/migrations/workspace_0001.sql`): `conversations(session_id)`, `delegations(child_conversation_id, status)`, `pull_requests(session_id)`, `pr_draft_comments(pull_request_id)`, `native_sessions(conversation_id)`, `session_repos(workspace_repo_id)`.
  - `host.db` (`crates/host/migrations/host_0001.sql`): `general_work_requests(conversation_id)`, `general_runtime_requests(status, conversation_id)`, `general_attempts(status)`, `general_native_sessions(conversation_id)`, `command_receipts(command_kind)`.
- **Unwrapped synchronous SQLite RPCs in `crates/host/src/server.rs`**:
  - `ProfileServiceImpl` (`server.rs:515-585`): `list_profiles`, `get_profile`, `upsert_profile`, `delete_profile`, `get_usage_summary`.
  - `InboxServiceImpl` (`server.rs:596-637`): `list_inbox_feed`, `mark_inbox_read`, `subscribe_inbox_feed` (replay step).
  - `ThreadServiceImpl` (`server.rs:986-1036, 1118`): `list_conversations`, `get_conversation`, `create_conversation`, `delete_general_chat`, `rename_conversation`, `subscribe_events` (replay step).
  - `WorkspaceContentServiceImpl` PR RPCs (`server.rs:1487-1645`): `list_pull_requests`, `get_pull_request`, `set_pull_request_watched`, `list_pr_watch_rules`, `upsert_pr_watch_rule`, `delete_pr_watch_rule`, `list_pr_draft_comments`, `upsert_pr_draft_comment`, `discard_pr_draft_comment`.
  - Pattern to match: `WorkspaceServiceImpl::execute` at `crates/host/src/server.rs:646-656` and `TaskServiceImpl::execute` at `server.rs:841-851`.
- **Wiki full rescan**:
  - `crates/host/src/wiki.rs:100-148` — `list()`, `search()`, `get()` all call `self.open()` + `self.refresh_index()`, which runs `scan(&self.root.join("entries"), ...)` (`wiki.rs:637-661`) reading, YAML-parsing, and SHA-256 hashing every `.md` file, then calls `index::synchronized(&self.root, &entries)` (`crates/host/src/wiki/index.rs:29-57`) which opens a new SQLite connection and runs `SCHEMA` + `sync_entries`.

## Commands you will need

| Purpose | Command | Expected on success |
|---|---|---|
| Rust format | `cargo fmt --all -- --check` | exit 0 |
| Host unit/integration tests | `cargo test --workspace --locked` | exit 0 |
| Wiki-focused tests | `cargo test -p devcroft-next-host --locked wiki` | exit 0 |
| Workspace/task tests | `cargo test -p devcroft-next-host --locked workspace` | exit 0 |

## Scope

**In scope** (the only files you should modify):
- `crates/host/migrations/host_0001.sql` and/or new migration `host_0012.sql` (follow existing `HostDb` migration list in `crates/host/src/db/host_db.rs`)
- `crates/host/migrations/workspace_0001.sql` and/or new migration `workspace_0003.sql` (follow existing `WorkspaceDb` migration list in `crates/host/src/db/workspace_db.rs`)
- `crates/host/src/db/host_db.rs`, `crates/host/src/db/workspace_db.rs` (only if registering new migration files)
- `crates/host/src/workspaces.rs`
- `crates/host/src/tasks.rs`
- `crates/host/src/profiles.rs`
- `crates/host/src/server.rs`
- `crates/host/src/wiki.rs`
- `crates/host/src/wiki/index.rs`

**Out of scope** (do NOT touch):
- `crates/host/src/orchestrator.rs`, `crates/host/src/general_chats.rs`, `crates/host/src/pull_requests.rs` — async orchestrator internals are refactored in Plans 006/007.
- Squashing `host_0001..0011.sql` — covered in Plan 006.
- Protocol / desktop files — zero wire-format changes in this plan.

## Git workflow

- Branch: `advisor/003-batch-sqlite-queries-spawn-blocking-and-wiki-cache`
- Commit per step (1. indexes, 2. batched queries, 3. `spawn_blocking` RPCs, 4. Wiki index cache).
- Do NOT push or open a PR unless instructed.

## Steps

### Step 1: Add missing SQLite indexes to `host.db` and `workspace.db`

Add the missing `CREATE INDEX IF NOT EXISTS` statements (via `host_0012.sql` / `workspace_0003.sql` registered in `host_db.rs` / `workspace_db.rs`, OR directly in `host_0001.sql`/`workspace_0001.sql` if Plan 006 has already landed — check `crates/host/migrations/` first):
- `workspace.db`:
  - `idx_conversations_session ON conversations(session_id)`
  - `idx_delegations_child_conv_status ON delegations(child_conversation_id, status)`
  - `idx_pull_requests_session ON pull_requests(session_id)`
  - `idx_pr_draft_comments_pr ON pr_draft_comments(pull_request_id)`
  - `idx_native_sessions_conversation ON native_sessions(conversation_id)`
  - `idx_session_repos_workspace_repo ON session_repos(workspace_repo_id)`
- `host.db`:
  - `idx_general_work_requests_conv ON general_work_requests(conversation_id)`
  - `idx_general_runtime_requests_status_conv ON general_runtime_requests(status, conversation_id)`
  - `idx_general_attempts_status ON general_attempts(status)`
  - `idx_general_native_sessions_conv ON general_native_sessions(conversation_id)`
  - `idx_command_receipts_kind ON command_receipts(command_kind)`

**Verify**: `cargo test -p devcroft-next-host --locked` → exit 0.

### Step 2: Collapse N+1 SQLite queries in `workspaces.rs`, `tasks.rs`, and `profiles.rs`

1. **`crates/host/src/workspaces.rs`**:
   - In `load_workspace_summary` (`3010-3085`): collapse the 7 separate `SELECT COUNT(*)` queries into a single scalar-subquery `SELECT` (returning all 7 counts in 1 round-trip).
   - In `load_workspace` (`3087-3148`): reuse `workspace_meta` instead of querying it twice, fetch all `sessions` rows in 1 query, and batch the 6 per-session aggregations (`session_repos`, active `attempts`, pending `runtime_requests`, blocked `delegations`, uncertain `attempts`, and `session_tasks` joined with `tasks`) via `GROUP BY session_id` maps (total constant ~9 queries regardless of session count `N`, instead of `7N + 11`). Keep `load_session_summary` intact for single-session callers (`GetSession`).
2. **`crates/host/src/tasks.rs`**:
   - In `list_tasks` (`48-80`): replace the per-row `apply_progress` loop (`569-603`) with batched aggregate lookups (or a single `WITH` CTE query joining `GROUP BY parent_task_id` subtask counts, `GROUP BY task_id` PR counts, and `GROUP BY task_id` session counts). Keep `apply_progress` for single-task `load_task`.
3. **`crates/host/src/profiles.rs`**:
   - In `load_all_profiles` (`1646-1660`): fetch all `profiles JOIN profile_directories` in 1 query and all `provider_instances` in 1 query, grouping instances by `profile_id` in Rust (2 queries total instead of `2N + 1`).

**Verify**: `cargo test -p devcroft-next-host --locked` → exit 0.

### Step 3: Wrap synchronous SQLite RPCs in `crates/host/src/server.rs` with `spawn_blocking`

Using the exact `execute` helper pattern already in `WorkspaceServiceImpl` (`server.rs:646-656`) and `TaskServiceImpl` (`server.rs:841-851`):
- Add `execute` (wrapping `tokio::task::spawn_blocking`) to `ProfileServiceImpl` (`515-585`), `InboxServiceImpl` (`596-637`), and `ThreadServiceImpl` (`986-1036`) and wrap all synchronous DB RPCs plus the initial `replay_events` call inside `subscribe_inbox_feed` (`633`) and `subscribe_events` (`1118`).
- In `WorkspaceContentServiceImpl` (`1487-1645`): route the 9 synchronous PR RPCs (`list_pull_requests`, `get_pull_request`, `set_pull_request_watched`, `list_pr_watch_rules`, `upsert_pr_watch_rule`, `delete_pr_watch_rule`, `list_pr_draft_comments`, `upsert_pr_draft_comment`, `discard_pr_draft_comment`) through the existing `self.execute(...)` helper (`server.rs:1352-1362`).

**Verify**: `cargo test --workspace --locked` → exit 0.

### Step 4: Cache the Wiki SQLite index connection and avoid full-file rescans on unchanged trees

In `crates/host/src/wiki.rs` and `crates/host/src/wiki/index.rs`:
1. Hold a persistent `Mutex<Option<WikiIndexCache>>` on `WikiStore` containing:
   - The open `rusqlite::Connection` to `<wiki-root>/.devcroft-wiki.db` (opened + schema-initialized once instead of on every call).
   - A `BTreeMap<String, (SystemTime, u64)>` fingerprint of `(modified_time, byte_len)` for every `.md` file under `entries/`, plus a `git_initialized: bool` flag so `git::ensure_repository` runs once per `WikiStore` lifecycle (re-checking only if `.git` is missing).
2. In `refresh_index()`:
   - Walk `entries/` calling `fs::metadata` only (no file reads, no YAML parsing, no SHA-256).
   - If the `(rel_path -> (mtime, len))` map matches the cached map AND the cached connection is open, **return immediately** without reading a single file or opening a write transaction.
   - Only when a file is added, removed, or its `(mtime, len)` changed (or on write mutations via `write`/`delete`/`rename` which mark the cache dirty), read/parse/hash the changed entries and run `sync_entries` on the cached connection.
   - Preserve external-edit detection (because `fs::metadata` detects files edited outside Devcroft immediately while avoiding O(total_bytes) file reads + YAML + SHA-256 on unchanged reads).

**Verify**: `cargo test -p devcroft-next-host --locked wiki` → exit 0.

## Test plan

- Add unit/integration tests in:
  - `crates/host/src/workspaces.rs` (or `crates/host/tests/`): `load_workspace` with multiple sessions + linked tasks + active/uncertain attempts returns identical summaries to `load_session_summary`.
  - `crates/host/src/tasks.rs`: `list_tasks` with subtasks, PRs, and active/inactive sessions matches `load_task` progress counts.
  - `crates/host/src/wiki.rs`: verify (a) repeated `list()` / `search()` / `get()` return identical results with cached index, and (b) editing or adding a `.md` file directly on disk (outside `WikiStore`) is picked up on the next `search()` / `get()`.
- Verification: `cargo fmt --all -- --check && cargo test --workspace --locked` → exit 0.

## Done criteria

- [ ] Missing indexes added to both `host.db` and `workspace.db`
- [ ] `load_workspace`, `list_tasks`, and `load_all_profiles` execute O(1) queries regardless of item count
- [ ] All synchronous SQLite RPCs in `ProfileServiceImpl`, `InboxServiceImpl`, `ThreadServiceImpl`, and `WorkspaceContentServiceImpl` run via `tokio::task::spawn_blocking`
- [ ] `WikiStore` reuses its SQLite connection and skips reading/hashing `.md` files when `(mtime, len)` metadata is unchanged, while still detecting external on-disk edits
- [ ] `cargo fmt --all -- --check && cargo test --workspace --locked` exits 0
- [ ] No files outside the in-scope list are modified (`git status`)
- [ ] `plans/README.md` status row updated (unless reviewer manages index)

## STOP conditions

Stop and report back (do not improvise) if:
- Any existing `WikiStore` test creates two separate `WikiStore` instances against the same directory and mutates one while expecting the other to observe changes immediately — verify our `fs::metadata` check handles that case (note: coarse filesystem mtime granularity of 1s on some FS can hide same-second same-size writes; if a test fails due to identical `(mtime, len)` within the same second, include inode/ctime or invalidate on same-second mtime `<= now`!).
- `load_workspace` batched counts diverge from `load_session_summary` on any existing test.
- Moving an RPC into `spawn_blocking` fails to compile due to non-`Send` state (stop and report the exact type rather than adding `unsafe`).

## Maintenance notes

- Watch out for filesystem timestamp granularity in tests: if a file is modified within the same second to the exact same byte length, `(mtime, len)` could collide unless `file_id`/nanosecond mtime (standard on APFS/ext4) is compared. On macOS APFS and Linux ext4, `SystemTime` has nanosecond resolution.
- When Plan 006 squashes `host_0001..0012.sql` and `workspace_0001..0003.sql`, ensure all indexes added in Step 1 are folded into `host_0001.sql` and `workspace_0001.sql`.
