# Plan 005: Move Claude `--mcp-config` secrets out of `argv`, harden `openExternalEditor`, encode PR URLs, and add `UpdateTask` optimistic concurrency

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md` — unless a reviewer dispatched you and told you they
> maintain the index.
>
> **Drift check (run first)**: `git diff --stat b5ba2a7..HEAD -- crates/agent-runtime/src/claude.rs desktop/src/bridge.rs crates/host/src/pull_requests.rs crates/protocol/proto/devcroft/v1/task.proto crates/host/migrations/workspace_0001.sql crates/host/src/tasks.rs crates/host/src/mcp/tasks.rs desktop/src/workspaces.rs desktop/screens/TasksView.tsx`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P1
- **Effort**: S
- **Risk**: LOW
- **Depends on**: none
- **Category**: security, bug
- **Planned at**: commit `b5ba2a7`, 2026-12-13

## Why this matters

Four small, high-signal security and correctness gaps remain in the host and desktop bridge:
1. **MCP secrets in process `argv`**: `crates/agent-runtime/src/claude.rs:431-434` passes the entire MCP server JSON — including resolved `Authorization: Bearer <token>` headers and stdio `env` secrets — on the `claude` command line, exposing them to `ps`, crash reports, and process monitors. Claude CLI natively accepts a file path for `--mcp-config`.
2. **Path traversal in `HostBridge::open_external_editor`**: `desktop/src/bridge.rs:1428-1510` never validates `workspace_id` and uses purely lexical `starts_with` without `fs::canonicalize`, so `..` segments or symlinks inside a workspace escape the workspace root.
3. **Unencoded branch names in GitHub REST queries**: `crates/host/src/pull_requests.rs:3529-3532` and `1224` interpolate branch names raw into query strings and ref paths, breaking on branches with `#`, `+`, `&`, `?`, `%`, or spaces.
4. **Silent lost updates in `UpdateTask`**: `tasks` has no `revision` column and `TaskManager::update_task` performs an unconditional `UPDATE`, allowing concurrent edits between the desktop UI and MCP agent tools to silently overwrite each other.

## Current state

- **Claude `--mcp-config` (`crates/agent-runtime/src/claude.rs:403, 431-434, 481-516`)**:
  - `build_mcp_config(&req.mcp_servers, &req.launch_context.env_vars)` resolves `bearer_token_env_var` into `"Authorization": "Bearer ..."` and copies `http_headers` + `env`.
  - Lines `431-434` pass `.args(["--strict-mcp-config", "--mcp-config"]).arg(mcp_config.to_string())`.
  - Verified via `claude --help`: `--mcp-config <configs...> Load MCP servers from JSON files or strings (space-separated)`.
  - Note: `list_models` at `claude.rs:157-159` passes empty `r#"{"mcpServers":{}}"#` (no secrets).
- **`open_external_editor` (`desktop/src/bridge.rs:1428-1510`)**:
  - `let ws_root = paths.root.join("workspaces").join(&workspace_id);` (`1435`) — no `workspace_id` validation.
  - `candidate.starts_with(&ws_root)` (`1439-1443`) — lexical only, bypassed by `..` and symlinks.
  - Note: per `desktop/screens/editorPreference.ts`, user-configured `"Custom"` editor paths are intentional by design — keep custom editor support, only harden `workspace_id` + path canonicalization.
- **PR branch URLs (`crates/host/src/pull_requests.rs`)**:
  - `find_open_pr_for_head_and_base` (`3521-3546`, lines `3529-3532`): `format!("repos/{}/pulls?head={owner}:{head}&base={base}&state=open", repo.slug)`.
  - `merge_pull_request` (`1223-1233`, line `1224`): `format!("repos/{head_repo_slug}/git/refs/heads/{head_ref}")`.
- **`UpdateTask` (`crates/host/migrations/workspace_0001.sql:65-80`, `crates/protocol/proto/devcroft/v1/task.proto:16-32, 133-142`, `crates/host/src/tasks.rs:121-147`)**:
  - `tasks` table has no `revision` column.
  - `TaskSummary` has fields `1..15` (`updated_at_ms = 15`); `UpdateTaskRequest` has fields `1..8`.
  - `TaskManager::update_task` does `UPDATE tasks SET ... WHERE task_id = ?1`.
  - Desktop callers: `desktop/src/workspaces.rs:1071-1095` (`TaskHost::update`) and `desktop/screens/TasksView.tsx:256`.
  - MCP caller: `crates/host/src/mcp/tasks.rs:167-176`.
  - Remember `AGENTS.md`: private single-user app, **no backward compatibility** needed — update schema/proto directly and cleanly.

## Commands you will need

| Purpose | Command | Expected on success |
|---|---|---|
| Rust format | `cargo fmt --all -- --check` | exit 0 |
| Desktop Rust format | `cargo fmt --manifest-path desktop/Cargo.toml -- --check` | exit 0 |
| Rust workspace tests | `cargo test --workspace --locked` | exit 0 |
| Desktop Rust tests | `cargo test --manifest-path desktop/Cargo.toml --locked` | exit 0 |
| Desktop typecheck | `cd desktop && mise exec -- nsh check App.tsx` | exit 0 |
| Desktop UI tests | `cd desktop && mise exec -- nsh test App.test.tsx` | exit 0 |

## Scope

**In scope** (the only files you should modify):
- `crates/agent-runtime/src/claude.rs`
- `desktop/src/bridge.rs`
- `crates/host/src/pull_requests.rs`
- `crates/protocol/proto/devcroft/v1/task.proto` (and generated files if checked in — check `crates/protocol/build.rs`)
- `crates/host/migrations/workspace_0001.sql` (and/or `workspace_0003.sql` + `crates/host/src/db/workspace_db.rs` if Plan 006 hasn't squashed yet)
- `crates/host/src/tasks.rs`
- `crates/host/src/mcp/tasks.rs`
- `desktop/src/workspaces.rs`
- `desktop/screens/TasksView.tsx`
- `desktop/App.test.tsx` (update mock task fixtures with `revision` if needed)

**Out of scope** (do NOT touch):
- `desktop/screens/editorPreference.ts` — custom editor target selection stays supported.
- Other providers (`codex.rs`, `antigravity.rs`) — only `claude.rs` passes MCP config JSON in `argv`.

## Git workflow

- Branch: `advisor/005-harden-mcp-config-editor-paths-pr-urls-and-task-concurrency`
- Commit per step (1. Claude MCP temp file, 2. `open_external_editor` path hardening, 3. PR URL encoding, 4. `UpdateTask` revision check).
- Do NOT push or open a PR unless instructed.

## Steps

### Step 1: Write Claude `--mcp-config` to a `0o600` temp file instead of passing JSON in `argv`

In `crates/agent-runtime/src/claude.rs`:
1. Create a helper `write_mcp_config_tempfile(config: &serde_json::Value) -> Result<tempfile::NamedTempFile>`:
   - Use `tempfile::Builder::new().prefix("devcroft-claude-mcp-").suffix(".json").tempfile()`.
   - On Unix (`#[cfg(unix)]`), explicitly set permissions to `0o600` (`PermissionsExt::from_mode(0o600)`) before writing `serde_json::to_vec(config)` and flushing.
2. In the Claude turn spawn path (`claude.rs:403-436`):
   - Call `write_mcp_config_tempfile(&mcp_config)?`.
   - Pass `.args(["--strict-mcp-config", "--mcp-config"]).arg(mcp_config_file.path())` instead of `.arg(mcp_config.to_string())`.
   - Keep `mcp_config_file` owned inside the turn's runtime struct / background task (dropping it automatically when the child process exits) so the file exists for Claude CLI startup and is guaranteed cleaned up on exit or cancel.
3. Add a unit test verifying the written temp file has `0o600` permissions on Unix, valid JSON matching `build_mcp_config`, and is deleted when dropped.

**Verify**: `cargo test -p devcroft-next-agent-runtime --locked` → exit 0.

### Step 2: Validate `workspace_id` and canonicalize paths in `HostBridge::open_external_editor`

In `desktop/src/bridge.rs:1428-1510`:
1. Validate `workspace_id`: reject empty strings, `"."`, `".."`, or any character matching `/`, `\`, `\0`, or control chars (return `Err("invalid workspace_id".into())`).
2. Canonicalize `ws_root = std::fs::canonicalize(paths.root.join("workspaces").join(&workspace_id))` and `target = std::fs::canonicalize(ws_root.join(&rel_path))` (if `rel_path` is empty, `target = ws_root.clone()`).
3. Assert `target.starts_with(&ws_root)`; if not, return `Err("path escapes workspace root".into())`.
4. Add unit tests in `desktop/src/bridge.rs` (`#[cfg(test)]`) covering: valid nested file, `..` traversal in `rel_path`, `..` traversal in `workspace_id`, and symlink pointing outside `ws_root`.

**Verify**: `cargo test --manifest-path desktop/Cargo.toml --locked` → exit 0.

### Step 3: Percent-encode PR branch names in `crates/host/src/pull_requests.rs`

1. Add a small, dependency-free `percent_encode_component(s: &str) -> String` helper (RFC 3986 unreserved `A-Za-z0-9-._~` left intact, everything else `%XX`) and `percent_encode_ref_path(s: &str) -> String` (encodes each `/`-separated segment so `/` stays intact for GitHub's `/git/refs/heads/{ref}` path).
2. In `find_open_pr_for_head_and_base` (`pull_requests.rs:3529-3532`), encode `owner`, `head`, and `base` query values (or pass `-X GET -f head=... -f base=... -f state=open` to `gh api` — pick whichever matches `gh_api_json` calling convention in `pull_requests.rs` and add unit tests for branches containing `/`, `+`, `#`, `&`, `%`, and spaces).
3. In `merge_pull_request` (`pull_requests.rs:1224`), encode `head_ref` with `percent_encode_ref_path(&head_ref)`.

**Verify**: `cargo test -p devcroft-next-host --locked pull_request` → exit 0.

### Step 4: Add optimistic concurrency (`revision`) to `tasks` and `UpdateTask`

1. **Schema**: Add `revision INTEGER NOT NULL DEFAULT 1` to `tasks` (`crates/host/migrations/workspace_0001.sql`, plus `ALTER TABLE tasks ADD COLUMN revision INTEGER NOT NULL DEFAULT 1;` in a new migration if existing local DBs aren't being wiped yet — check `workspace_db.rs`).
2. **Proto (`crates/protocol/proto/devcroft/v1/task.proto`)**:
   - Add `int64 revision = 16;` to `TaskSummary`.
   - Add `optional int64 expected_revision = 9;` to `UpdateTaskRequest`.
3. **Host (`crates/host/src/tasks.rs`)**:
   - Select and populate `revision` in `load_task` / `list_tasks` / `TaskSummary` mapping.
   - In `TaskManager::update_task` (`121-147`): increment `revision = revision + 1`, add `AND (?N IS NULL OR revision = ?N)` when `expected_revision` is provided, and if `rows_affected == 0` when the task exists, return `HostError::FailedPrecondition("task was modified concurrently; reload and retry".into())`.
   - Also increment `revision = revision + 1` in `archive_task`.
   - Optionally expose `expected_revision` in MCP `update_task` (`crates/host/src/mcp/tasks.rs`) as an optional parameter.
4. **Desktop (`desktop/src/workspaces.rs`, `desktop/screens/TasksView.tsx`, `desktop/App.test.tsx`)**:
   - Expose `revision: i64` on the desktop `TaskSummary` DTO (`workspaces.rs`).
   - Pass `expected_revision: Option<i64>` from `TaskHost::update` (`workspaces.rs:1071-1095`), and send the currently loaded `task.revision` when editing in `TasksView.tsx:256` (showing the error banner cleanly on `FailedPrecondition`).

**Verify**: `cargo fmt --all -- --check && cargo test --workspace --locked && cargo test --manifest-path desktop/Cargo.toml --locked && cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` → all exit 0.

## Test plan

- `crates/agent-runtime/src/claude.rs`: unit test for `write_mcp_config_tempfile` (`0o600` mode, JSON content, cleanup on drop).
- `desktop/src/bridge.rs`: unit tests for `open_external_editor` path validation (`workspace_id` traversal, `rel_path` `..` traversal, symlink escape).
- `crates/host/src/pull_requests.rs`: unit tests for percent-encoding query params and ref paths (`feature/foo+bar#1&x=2`).
- `crates/host/src/tasks.rs`: integration test verifying `update_task` bumps `revision` from `1 -> 2`, succeeds when `expected_revision = Some(2)`, and fails with `FailedPrecondition` when `expected_revision = Some(1)`.

## Done criteria

- [ ] `claude.rs` passes a `0o600` temp file path to `--mcp-config` instead of raw JSON in `argv`
- [ ] `open_external_editor` validates `workspace_id` and canonicalizes `ws_root` + `target` before launching the editor
- [ ] PR branch names in `find_open_pr_for_head_and_base` and `merge_pull_request` are properly percent-encoded
- [ ] `tasks` table, `TaskSummary`, `UpdateTaskRequest`, host `update_task`, and desktop `TasksView` enforce optimistic concurrency via `revision`
- [ ] `cargo fmt --all -- --check`, `cargo test --workspace --locked`, `cargo test --manifest-path desktop/Cargo.toml --locked`, `nsh check App.tsx`, and `nsh test App.test.tsx` all exit 0
- [ ] No files outside the in-scope list are modified (`git status`)
- [ ] `plans/README.md` status row updated (unless reviewer manages index)

## STOP conditions

Stop and report back (do not improvise) if:
- `crates/protocol` protobuf codegen requires a separate manual codegen command beyond `cargo build` and fails to regenerate cleanly.
- Claude CLI's temp file lifetime needs changes outside `crates/agent-runtime/src/claude.rs` (check `ClaudeTurnHandle` / runtime spawn first).
- `desktop/src/bridge.rs` `open_external_editor` needs to open files that don't yet exist on disk (cannot `canonicalize` nonexistent target — if any caller opens a nonexistent file, stop and confirm whether canonicalizing the parent directory is required).

## Maintenance notes

- On macOS, `tempfile::NamedTempFile` uses `$TMPDIR` (user-private `/var/folders/...`) + `0o600` mode, keeping MCP bearer tokens unreadable by other users and absent from `ps`/`KERN_PROCARGS2`.
- When Plan 006 squashes `workspace_0001..*.sql`, ensure the `revision` column stays in `workspace_0001.sql`.
