# Plan 005: Replace `git add -A` in `GetSession` and event-drive dirty-session checks

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md` — unless a reviewer dispatched you and told you they
> maintain the index.
>
> **Drift check (run first)**: `git diff --stat 366541f..HEAD -- crates/host/src/checkouts.rs crates/host/src/workspaces.rs desktop/screens/WorkspaceLayout.tsx crates/host/tests/checkouts.rs desktop/App.test.tsx`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P1
- **Effort**: M
- **Risk**: MED
- **Depends on**: plans/002-coalesce-workspace-event-refreshes.md
- **Category**: perf
- **Planned at**: commit `366541f`, 2026-12-13

## Why this matters

Two Git hot paths severely hurt daily-driver responsiveness and battery life:
1. Every `GetSession` RPC calls `compute_repo_stat_against_base`, which calls `prepare_worktree_snapshot_index` — copying the entire `.git/index`, running `git ls-files -v -z`, and executing `git add --sparse -A` (hashing all modified/untracked files and writing unreachable loose blob objects into `.git/objects` on every read!) plus 6 more `git` subprocesses per repo.
2. Whenever the Sessions sidebar is open with any checked-out repo, `WorkspaceLayout.tsx` polls `WorkspaceHost.listDirtySessions(workspaceId)` every **2.5 seconds** nonstop, spawning `git status --porcelain=v1 --untracked-files=all` sequentially for every ready repo across every active session even when the app is idle or unfocused.

Replacing `compute_repo_stat_against_base` with a strictly read-only Git stat computation (zero index copy, zero `git add -A`, zero `.git/objects` writes) and making dirty-session checks event-driven + focus-aware with `--untracked-files=normal` keeps exact UI accuracy while cutting idle Git spawns to near zero.

## Current state

- `crates/host/src/workspaces.rs:1976-2012` — `get_session` loops over every ready repo and calls `compute_repo_stat_against_base(&repo_path, &base_oid)` to populate `repo.lines_added`, `repo.lines_deleted`, and `repo.modified`.
  - Existing tests assert these exact fields on `GetSession` (e.g. `crates/host/tests/host_recovery.rs:6859-6861, 8012`), and `SessionInspector.tsx:140-141, 337` renders `+linesAdded`, `-linesDeleted`, and `modified`.
- `crates/host/src/checkouts.rs:1986-2016` — `compute_repo_stat_against_base`:
  ```rust
  pub fn compute_repo_stat_against_base(repo_path: &Path, base_oid: &str) -> Result<RepoDiffStat> {
      let head_oid = repo_head_oid(repo_path)?;
      let temp_dir = tempfile::tempdir()?;
      let temp_index = temp_dir.path().join("diff.index");
      prepare_worktree_snapshot_index(repo_path, &temp_index)?;
      let numstat = git_output_bytes_with_index(
          repo_path,
          &temp_index,
          ["diff", "--cached", "--numstat", "-z", base_oid, "--"],
      )?;
      let (mut lines_added, mut lines_deleted) = parse_numstat_z(&numstat);
      let mut has_diff = !git_index_diff_quiet(repo_path, &temp_index, base_oid)?;
      ...
  ```
- `crates/host/src/workspaces.rs:730-759` — `list_dirty_sessions` calls `repo_status_porcelain(&path)` sequentially for every ready `session_repos` row.
- `crates/host/src/checkouts.rs:1796-1806`:
  ```rust
  pub fn repo_status_porcelain(repo_path: &Path) -> Result<String> {
      git_checked(
          repo_path,
          [
              "--no-optional-locks",
              "status",
              "--porcelain=v1",
              "--untracked-files=all",
          ],
      )
  }
  ```
- `desktop/screens/WorkspaceLayout.tsx:766-797`:
  ```ts
  const dirtySessionWorkspace = computed(() => {
    const workspace = activeWorkspace();
    if (page() !== "sessions" || !sidebarOpen() || !workspace?.sessions.some(hasLiveCheckout)) {
      return undefined;
    }
    return workspace.summary.workspaceId;
  });
  effect(() => {
    const workspaceId = dirtySessionWorkspace();
    if (!workspaceId) return;
    ...
    if (!cancelled) timer = setTimeout(refresh, 2500);
    ...
  });
  ```
- NSH exposes `lifecycle` (`Accessor<"active" | "inactive" | "background">`) from `"nsh"` (`desktop/.nsh/types/nsh/index.d.ts:305`).

## Commands you will need

| Purpose | Command | Expected on success |
| --- | --- | --- |
| Root format check | `cargo fmt --all -- --check` | exit 0 |
| Checkout tests | `cargo test --locked -p devcroft-next-host --test checkouts` | exit 0 |
| Host recovery tests | `cargo test --locked -p devcroft-next-host --test host_recovery` | exit 0 |
| Full Rust workspace tests | `cargo test --workspace --locked` | exit 0 |
| Desktop TS check & tests | `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` | exit 0 |

## Scope

**In scope** (the only files you should modify):
- `crates/host/src/checkouts.rs`
- `crates/host/src/workspaces.rs`
- `crates/host/tests/checkouts.rs`
- `desktop/screens/WorkspaceLayout.tsx`
- `desktop/App.test.tsx`

**Out of scope** (do NOT touch, even though they look related):
- `prepare_worktree_snapshot_index` itself — **DO NOT delete or weaken it**; it is still legitimately used for durable Git turn checkpoints (`capture_checkpoint_tree`) and full unified patch rendering (`compute_repo_diff_*`), where exact tree OIDs and git-formatted diffs are required.
- `crates/protocol/**` — keep `GetSession` and `ListDirtySessions` protobuf contracts unchanged.

## Git workflow

- Branch: `advisor/005-decouple-session-git-stats-and-dirty-polling`
- Commit message style: `Make GetSession git stats read-only and event-drive dirty session checks`
- Do NOT push or open a PR unless instructed.

## Steps

### Step 1: Replace `compute_repo_stat_against_base` with a strictly read-only implementation in `crates/host/src/checkouts.rs`

Rewrite `compute_repo_stat_against_base(repo_path: &Path, base_oid: &str)` in `crates/host/src/checkouts.rs:1986-2016` so it **never** copies `.git/index`, never creates a tempdir, never calls `prepare_worktree_snapshot_index`, and never runs `git add`:

1. Read `head_oid` via `repo_head_oid(repo_path)?` (or `git --no-optional-locks rev-parse HEAD`).
2. Run **1** read-only diff command against the worktree + index:
   `git --no-optional-locks diff --numstat -z <base_oid> --`
   - Parse `(lines_added, lines_deleted)` via existing `parse_numstat_z(&numstat)`.
   - Note: `git diff --numstat -z <base_oid> --` compares `base_oid` directly against the working tree (for tracked files, including staged additions that exist in the index!). If `numstat` is non-empty, `has_diff = true`.
3. Run **1** read-only status command:
   `git --no-optional-locks status --porcelain=v1 -z --untracked-files=all`
   - `dirty = !status_bytes.is_empty()`.
   - Parse NUL-delimited entries (`XY <path>\0`, skipping the second path after `R`/`C` rename/copy entries):
     - For untracked entries (`XY == "??"`): mark `has_diff = true`, and count lines directly in Rust by reading the file (skipping symlinks/dirs and treating files with a NUL byte in the first 8 KiB as binary with 0 lines, matching Git's binary heuristic; cap individual file reads at e.g. 16 MiB so huge generated artifacts never stall). Add line count to `lines_added`.
     - For index-only staged changes whose worktree edit reverted them back to `base_oid` (edge case: `X != ' ' && X != '?' && Y != ' '`), check if any staged path wasn't already covered by `numstat` and run `numstat_real_index_paths` **only** when such a dual-modified `XY` entry exists (almost never in normal workflows — 0 extra git calls in the 99% case!).
4. Check `has_diff`: if `!has_diff` and `!numstat.is_empty()` or `dirty` or `head_oid != base_oid` — wait: preserve the exact semantics of `has_diff` (binary tracked changes have `-\t-\t<path>\0` in `--numstat -z`, so `!numstat.is_empty()` already catches binary/mode-only diffs!). Confirm whether mode-only or empty-file tracked changes show up in `git diff --numstat -z <base_oid> --` (if not, `--raw` or checking `git diff --quiet <base_oid> --` only when `numstat.is_empty()` handles it in 1 tiny call).

**Verify**: `cargo test --locked -p devcroft-next-host --test checkouts && cargo test --locked -p devcroft-next-host --test host_recovery` → exit 0, all existing stat assertions pass!

### Step 2: Add a fast boolean dirty helper (`repo_has_uncommitted_changes`) for `list_dirty_sessions`

1. In `crates/host/src/checkouts.rs`, add a lightweight helper alongside `repo_status_porcelain`:
   ```rust
   /// Fast boolean dirty check for sidebar indicators. Uses `--untracked-files=normal`
   /// so large untracked build directories are reported as a single `?? dir/` entry
   /// instead of walking every file inside them.
   pub fn repo_has_uncommitted_changes(repo_path: &Path) -> Result<bool> {
       let out = git_checked(
           repo_path,
           [
               "--no-optional-locks",
               "status",
               "--porcelain=v1",
               "--untracked-files=normal",
           ],
       )?;
       Ok(!out.is_empty())
   }
   ```
2. In `crates/host/src/workspaces.rs:730-759`, switch `list_dirty_sessions` from `repo_status_porcelain(&path).is_ok_and(|status| !status.is_empty())` to `repo_has_uncommitted_changes(&path).unwrap_or(false)`.

**Verify**: `cargo test --locked -p devcroft-next-host --test grpc_integration list_dirty_sessions` → exit 0.

### Step 3: Replace the 2.5s `listDirtySessions` polling loop in `WorkspaceLayout.tsx` with event-driven + focus-aware refreshes

In `desktop/screens/WorkspaceLayout.tsx`:
1. Import `lifecycle` from `"nsh"` (already exported by `"nsh"` per `desktop/.nsh/types/nsh/index.d.ts:305`).
2. Add a small `dirtyCheckRevision = signal(0)` signal.
3. Bump `dirtyCheckRevision.update((n) => n + 1)` on events that can change a session's dirty status:
   - inside `handleWorkspaceEvent` when `env.kind` is one of `"attempt_settled"`, `"attempt_uncertain_resolved"`, `"session_checkout_changed"`, `"file_saved"`, `"session_created"`, `"session_archived"`, `"session_deleted"`;
   - after `discardSessionChanges` / `checkoutSessionRepo` mutations in `WorkspaceLayout.tsx`.
4. Update the `dirtySessionWorkspace` effect (`WorkspaceLayout.tsx:773-797`):
   - Track `dirtySessionWorkspace()`, `dirtyCheckRevision()`, and `lifecycle()`.
   - When `!workspaceId` or `lifecycle() !== "active"`, do **not** run or schedule a timer (pause background polling completely when the app window is inactive/backgrounded).
   - Run an immediate refresh when `workspaceId` becomes active, when `lifecycle()` returns to `"active"`, or when `dirtyCheckRevision()` bumps (debounced by ~250ms if multiple events arrive together).
   - Keep only a gentle fallback poll (e.g., `20_000` ms — 20 seconds instead of 2.5 seconds) while `lifecycle() === "active"` to catch edits made in external IDEs/terminals.

**Verify**: `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` → exit 0.

### Step 4: Add regression tests (Rust & Desktop)

1. In `crates/host/tests/checkouts.rs`, add a unit/integration test `compute_repo_stat_against_base_does_not_write_git_objects`:
   - Initialize a git repo with a base commit, create a modified tracked file + a 3-line untracked file, snapshot the set of files under `.git/objects/` before calling `compute_repo_stat_against_base`, call `compute_repo_stat_against_base`, assert exact `lines_added` / `lines_deleted` / `dirty` / `has_diff`, AND assert the file list under `.git/objects/` is **identical** (zero loose blobs written!).
   - Also test a staged + opposing unstaged edit case and a binary untracked file case.
2. In `desktop/App.test.tsx`, verify that `listDirtySessions` triggers when a workspace event (`attempt_settled` / `file_saved`) fires and does not spam multiple calls within 2.5 seconds when idle.

**Verify**:
- `cargo fmt --all -- --check` → exit 0
- `cargo test --workspace --locked` → exit 0
- `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` → exit 0

## Test plan

- `crates/host/tests/checkouts.rs`:
  - `compute_repo_stat_against_base_does_not_write_git_objects` (modified tracked + untracked text + untracked binary + staged/unstaged edge case; verifies `.git/objects` unchanged).
  - `repo_has_uncommitted_changes_detects_untracked_and_modified` (including untracked file inside a nested directory under `--untracked-files=normal`).
- `desktop/App.test.tsx`:
  - Dirty session list refreshes on `attempt_settled` / `file_saved` without 2.5s tight polling.
- Verification: `cargo test --workspace --locked` and `cd desktop && mise exec -- nsh test App.test.tsx`.

## Done criteria

- [ ] `cargo fmt --all -- --check` exits 0
- [ ] `cargo test --workspace --locked` exits 0, including the `.git/objects` non-mutation test
- [ ] `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` exits 0
- [ ] `compute_repo_stat_against_base` no longer calls `prepare_worktree_snapshot_index` or `git add`
- [ ] `WorkspaceLayout.tsx` no longer polls `listDirtySessions` every `2500` ms (`grep -n '2500' desktop/screens/WorkspaceLayout.tsx` has no `listDirtySessions` timer)
- [ ] No files outside the in-scope list are modified (`git status`)
- [ ] `plans/README.md` status row updated

## STOP conditions

Stop and report back (do not improvise) if:
- Any test in `crates/host/tests/host_recovery.rs` fails because of a subtle `lines_added` / `lines_deleted` / `modified` discrepancy (e.g., `assume-unchanged`, sparse-checkout, or rename handling) — inspect that exact test case and report if the read-only algorithm needs an additional read-only flag rather than reintroducing `git add -A`.
- `lifecycle` from `"nsh"` is not available or behaves differently in `nsh test` (check `desktop/.nsh/types/nsh/index.d.ts:305` and existing `App.test.tsx` harness).
- Excerpts at `checkouts.rs:1986-2016`, `workspaces.rs:730-759`, or `WorkspaceLayout.tsx:766-797` have drifted.

## Maintenance notes

- `compute_repo_stat_against_base` is now safe to call frequently without bloating `.git/objects` or locking `.git/index`. Keep `prepare_worktree_snapshot_index` strictly for checkpoint creation and unified patch generation.
- If a future filesystem watcher (`notify`) is added to the host daemon for session checkouts, the 20s fallback timer in `WorkspaceLayout.tsx` can be removed altogether.
