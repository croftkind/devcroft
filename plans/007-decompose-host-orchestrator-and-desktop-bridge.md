# Plan 007 (Wave 3): Decompose `crates/host/src/orchestrator.rs` and `desktop/src/bridge.rs` into domain modules

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md` — unless a reviewer dispatched you and told you they
> maintain the index.
>
> **Drift check (run first)**: `git diff --stat b5ba2a7..HEAD -- crates/host/src/orchestrator.rs crates/host/src/lib.rs desktop/src/bridge.rs desktop/src/lib.rs desktop/src/terminal.rs`
> If any in-scope file changed since this plan was written (especially after Plan 005/006), reconcile line ranges against live code before starting.

## Status

- **Priority**: P2
- **Effort**: L
- **Risk**: MED
- **Depends on**: plans/005-harden-mcp-config-editor-paths-pr-urls-and-task-concurrency.md, plans/006-simplify-host-schema-checkouts-yaml-and-general-chats.md (recommended — avoids merging large file moves with Wave 2 edits)
- **Category**: tech-debt
- **Planned at**: commit `b5ba2a7`, 2026-12-13

## Why this matters

Two Rust monoliths account for nearly 15,000 lines of core logic in single files:
- `crates/host/src/orchestrator.rs` (**11,036 lines**) mixes runtime handle state machines, startup recovery, public gRPC commands, admission/dispatch/settlement, MCP delegation tools, and pinned-diff review flows.
- `desktop/src/bridge.rs` (**3,860 lines**) mixes gRPC channel caching, DTO mappers, event subscriptions, `InboxHost`, `HostBridge`, local macOS OS utilities (`open_external_editor`, `pick_directory`, `paste_clipboard_image`), `ThreadHost`, `ContentHost` (both PRs and Artifacts/Files), and `TerminalHost`.

Splitting both along their existing natural domain boundaries — **pure structural refactor, zero behavior changes** — dramatically speeds up navigation, code review, incremental builds, and agent context windows.

## Current state

- **`crates/host/src/orchestrator.rs` (11,036 lines) natural seams**:
  1. Core types, `ActiveAttemptRuntime`, `SettlementOutcome`, `Orchestrator` struct (`1-437`).
  2. Startup recovery & scheduling (`438-575`, `3598-3775`, `7501-7533`, `8973-9020`).
  3. Public command mutations (`enqueue_work`, `create_session`, `cancel_attempt`, `retry_attempt`, `resolve_uncertain_attempt`, `answer_request`, receipts: `576-2229`, `9552-9657`).
  4. Admission, dispatch, event loop & settlement (`2230-3597`, `3776-3912`, `7548-8972`).
  5. Delegation & MCP orchestration tools (`3913-6428`, `9308-9372`, `9706-10644`).
  6. Review conversations & pinned diffs (`6429-7500`, `10645-10773`).
  7. Shared DB/handoff/policy helpers & unit tests (`9021-9307`, `9373-9551`, `9658-9705`, `10785-11036`).
- **`desktop/src/bridge.rs` (3,860 lines) natural seams** (note `desktop/src/` already split out `workspaces.rs`, `wiki.rs`, `terminal.rs`, `mermaid.rs`, `artifact_webview.rs`):
  1. gRPC client cache & transport helper (`1-199`, tests `3798-3860`).
  2. DTO definitions & protobuf-to-DTO mappers (`201-920`, `962-1043`, `3372-3796`).
  3. `EventSubscription` (`922-960`).
  4. `InboxHost` (`962-1168`).
  5. `HostBridge` host/profile RPCs (`1169-1425`) + local OS/native utilities (`1428-1844`: `open_external_editor`, `pick_directory`, `pick_files`, `paste_clipboard_image`, `detect_environment`).
  6. `ThreadHost` (`1846-2295`).
  7. `ContentHost` — Pull Requests (`2302-2865`) & Artifacts/Files (`2866-3262`).
  8. `TerminalHost` (`3264-3371`) — natural fit alongside `desktop/src/terminal.rs`.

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

**In scope** (the only files you should modify/create):
- Convert `crates/host/src/orchestrator.rs` into `crates/host/src/orchestrator/` (`mod.rs`, `commands.rs`, `dispatch.rs`, `recovery.rs`, `delegation.rs`, `reviews.rs`, `helpers.rs`)
- Convert `desktop/src/bridge.rs` into `desktop/src/bridge/` (`mod.rs`, `client.rs`, `dto.rs`, `inbox.rs`, `host.rs`, `os.rs`, `threads.rs`, `content_prs.rs`, `content_files.rs`, `terminal_host.rs`) — keeping `pub use` re-exports in `bridge/mod.rs` and `orchestrator/mod.rs` so **zero external import paths or JS native bindings change**
- `desktop/src/lib.rs` (only if module declarations need updating for `nsh` native exports)

**Out of scope** (do NOT touch):
- Any behavioral change, bug fix, or API signature change — keep this a strict, reviewable mechanical decomposition.
- `crates/host/src/pull_requests.rs`, `checkouts.rs`, `workspaces.rs` — defer unless needed later.
- Any TypeScript file under `desktop/screens/` (native JS exports from `devcroft-next/native` must remain 100% identical!).

## Git workflow

- Branch: `advisor/007-decompose-host-orchestrator-and-desktop-bridge`
- Commit per extracted module (keeps git blame / `git log --follow` clean and makes review effortless).
- Do NOT push or open a PR unless instructed.

## Steps

### Step 1: Convert `crates/host/src/orchestrator.rs` to `crates/host/src/orchestrator/mod.rs` and extract submodules

1. Move `crates/host/src/orchestrator.rs` → `crates/host/src/orchestrator/mod.rs` (verify `cargo test -p devcroft-next-host --locked` passes with zero edits).
2. Extract one domain per commit using `impl Orchestrator` blocks in submodules (keeping `pub` / `pub(crate)` visibility re-exported from `orchestrator/mod.rs` so callers like `server.rs`, `mcp.rs`, `general_chats.rs`, and tests need zero import changes):
   - `orchestrator/helpers.rs` — handoff formatting, native session upserts, provider/approval/grace resolvers.
   - `orchestrator/recovery.rs` — startup recovery & scheduling.
   - `orchestrator/reviews.rs` — review conversations, pinned diffs, `mcp_start_review_and_admit`, `mcp_read_session_diff`.
   - `orchestrator/delegation.rs` — child delegation, MCP orchestration tools, repo write lock, parent wakeups.
   - `orchestrator/dispatch.rs` — `schedule_session`, admission, `spawn_dispatched_attempt`, event driving, cancel watchdog, settlement, uncertain marking.
   - `orchestrator/commands.rs` — public mutations (`enqueue_work`, `create_session`, `cancel_attempt`, `retry_attempt`, `resolve_uncertain_attempt`, `answer_request`, command receipts).
3. Target: no single file in `crates/host/src/orchestrator/` exceeds ~2,000 lines.

**Verify**: `cargo fmt --all -- --check && cargo test --workspace --locked` → exit 0.

### Step 2: Convert `desktop/src/bridge.rs` to `desktop/src/bridge/mod.rs` and extract submodules

1. Move `desktop/src/bridge.rs` → `desktop/src/bridge/mod.rs` and verify `cargo test --manifest-path desktop/Cargo.toml --locked` and `cd desktop && mise exec -- nsh check App.tsx` pass before splitting.
2. Check how NSH discovers `#[nsh::export]` / native bridge classes in `desktop/src/lib.rs` (confirm whether NSH macros scan submodules or require re-exports from `lib.rs` / `bridge/mod.rs`).
3. Extract submodules while preserving exact JS class/method names (`HostBridge`, `InboxHost`, `ThreadHost`, `ContentHost`, `TerminalHost`, `EventSubscription`):
   - `bridge/client.rs` — `HostClientCache`, `connect_client_async`, `call_host`, `is_transport_error`, transport tests.
   - `bridge/dto.rs` — DTO structs & protobuf-to-DTO conversion helpers.
   - `bridge/os.rs` — `open_external_editor`, `pick_directory`, `pick_files`, `paste_clipboard_image`, `detect_environment` (delegated from `HostBridge`).
   - `bridge/inbox.rs` — `InboxHost` + `EventSubscription`.
   - `bridge/host.rs` — `HostBridge` RPC methods.
   - `bridge/threads.rs` — `ThreadHost`.
   - `bridge/content.rs` (or `content_prs.rs` + `content_files.rs`) — `ContentHost`.
   - `bridge/terminal_host.rs` — `TerminalHost`.
4. Target: no single file in `desktop/src/bridge/` exceeds ~800 lines.

**Verify**: `cargo fmt --manifest-path desktop/Cargo.toml -- --check && cargo test --manifest-path desktop/Cargo.toml --locked && cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` → all exit 0.

## Test plan

- Pure structural refactor: every existing Rust host test, desktop Rust test, and desktop UI test must pass unchanged with zero regressions.
- Check generated TypeScript bindings (`cd desktop && mise exec -- nsh check App.tsx`) to verify `devcroft-next/native` exports are 100% identical.

## Done criteria

- [ ] `crates/host/src/orchestrator.rs` replaced by `crates/host/src/orchestrator/` with every submodule < 2,200 lines
- [ ] `desktop/src/bridge.rs` replaced by `desktop/src/bridge/` with every submodule < 900 lines
- [ ] `cargo fmt --all -- --check` and `cargo fmt --manifest-path desktop/Cargo.toml -- --check` exit 0
- [ ] `cargo test --workspace --locked` and `cargo test --manifest-path desktop/Cargo.toml --locked` exit 0
- [ ] `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` exit 0
- [ ] No unintended behavior changes or edits outside the in-scope list
- [ ] `plans/README.md` status row updated (unless reviewer manages index)

## STOP conditions

Stop and report back (do not improvise) if:
- NSH's proc-macro / native binding generator fails to discover exported methods split across `impl ContentHost` blocks in separate files (if NSH requires all exported methods of a `#[export]` struct in a single `impl` block, keep the thin `#[export]` wrapper methods together and delegate bodies to submodule functions).
- Any test fails after a mechanical move — stop immediately and fix the missed visibility/import before extracting the next module.

## Maintenance notes

- Keep each commit strictly one module move so reviewers can verify `git diff --color-moved` with zero noise.
- If `pull_requests.rs` (3,992 lines) or `workspaces.rs` (3,497 lines) becomes a bottleneck later, apply the exact same submodule pattern.
