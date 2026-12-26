# Plan 006: Squash host migrations, remove unused checkout strategies & `yaml-rust 0.4`, and unify `general_chats.rs` lifecycle helpers

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md` — unless a reviewer dispatched you and told you they
> maintain the index.
>
> **Drift check (run first)**: `git diff --stat b5ba2a7..HEAD -- crates/host/Cargo.toml crates/host/migrations/ crates/host/src/db/ crates/host/src/checkouts.rs crates/host/examples/checkout_bench.rs crates/host/tests/checkouts.rs crates/host/src/wiki/document.rs crates/host/src/general_chats.rs crates/host/src/orchestrator.rs`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P2
- **Effort**: M
- **Risk**: MED
- **Depends on**: plans/003-batch-sqlite-queries-spawn-blocking-and-wiki-cache.md, plans/005-harden-mcp-config-editor-paths-pr-urls-and-task-concurrency.md (soft — squash after 003/005 schema additions so they fold cleanly into `0001.sql`)
- **Category**: tech-debt, security
- **Planned at**: commit `b5ba2a7`, 2026-12-13

## Why this matters

Per `AGENTS.md` ("Private, single-user project... No backward compatibility... Keep the codebase lean"), several layers of historical accretion are pure maintenance drag:
1. **13 incremental SQLite migrations (`host_0001..0011.sql`, `workspace_0001..0002.sql`) + dead `app_settings` table**: multiple `ALTER TABLE` additions/drops/renames and an imperative `host_0003` directory migration shim complicate schema reading and testing.
2. **Dead `CheckoutStrategy` implementations**: `LinkedWorktreeStrategy` and `HardlinkCloneStrategy` are never used in production (`CopyOnWriteCloneStrategy` is the sole production strategy and already falls back to hardlinks on non-reflink filesystems).
3. **Unmaintained `yaml-rust = "0.4"`** (last released 2020, RUSTSEC-2024-0320): used only in `crates/host/src/wiki/document.rs` for Markdown frontmatter.
4. **3,017 lines of duplicated attempt lifecycle in `crates/host/src/general_chats.rs`**: mirrors `orchestrator.rs`'s dispatch, event loop, runtime-request handling, settlement, watchdog cancellation, retry, and startup recovery solely because general chats live in `host.db` rather than `workspace.db`.

## Current state

- **Migrations**:
  - `crates/host/migrations/host_0001.sql`..`host_0011.sql` embedded in `crates/host/src/db/host_db.rs:18-28` and applied in `HostDb::open` (`host_db.rs:46-67`), including custom imperative `host_0003` hook `crate::profiles::migrate_profile_directories` (`host_db.rs:48-57`) + test (`host_db.rs:227-289`).
  - `app_settings` table in `crates/host/migrations/host_0001.sql:168-172` — 0 references anywhere else in the repo.
  - `crates/host/migrations/workspace_0001.sql`..`workspace_0002.sql` embedded in `crates/host/src/db/workspace_db.rs:17, 62-67`.
- **Checkout strategies (`crates/host/src/checkouts.rs`)**:
  - `CheckoutStrategy` trait (`176-181`), `DEFAULT_CHECKOUT_STRATEGY_ID = "cow_clone"` (`132`).
  - `CopyOnWriteCloneStrategy` (`254-275`) — only strategy used in production (`workspaces.rs:1961`, `server.rs:425`).
  - `LinkedWorktreeStrategy` (`184-247`) and `HardlinkCloneStrategy` (`280-301`) — referenced only in `strategy_by_id` (`666-667`), `crates/host/tests/checkouts.rs`, and `crates/host/examples/checkout_bench.rs`.
- **YAML parser**:
  - `crates/host/Cargo.toml:34`: `yaml-rust = "0.4"`.
  - `crates/host/src/wiki/document.rs:6, 40-45, 57-70, 104-130`: parses/emits YAML frontmatter (`title`, `tags`, arbitrary extra keys).
- **General chats duplication**:
  - `crates/host/src/general_chats.rs` (3,017 lines) is an `impl Orchestrator` extension duplicating `spawn_dispatched_general_attempt` (`1138-1785`), `ensure_general_cancel_watchdog` (`2281`), `handle_general_runtime_request` (`1786`), `settle_confirmed_general_attempt` (`1879`), `cancel_general_attempt` (`2137`), `retry_general_attempt` (`2339`), `resolve_uncertain_general_attempt` (`2473`), `answer_general_request` (`2667`), and `recover_general_attempts_on_startup` (`2834`).

## Commands you will need

| Purpose | Command | Expected on success |
|---|---|---|
| Rust format | `cargo fmt --all -- --check` | exit 0 |
| Rust workspace tests | `cargo test --workspace --locked` | exit 0 |
| Checkout benchmark build | `cargo check --locked -p devcroft-next-host --example checkout_bench` | exit 0 |
| Coexistence test | `mise run test-coexistence` | exit 0 |

## Scope

**In scope** (the only files you should modify):
- `crates/host/Cargo.toml` and `Cargo.lock` (only for swapping `yaml-rust` → `yaml-rust2`)
- `crates/host/migrations/*`
- `crates/host/src/db/host_db.rs`, `crates/host/src/db/workspace_db.rs`, `crates/host/src/profiles.rs` (remove obsolete `migrate_profile_directories` if unused after squash)
- `crates/host/src/checkouts.rs`, `crates/host/tests/checkouts.rs`, `crates/host/examples/checkout_bench.rs`
- `crates/host/src/wiki/document.rs`
- `crates/host/src/general_chats.rs`, `crates/host/src/orchestrator.rs`

**Out of scope** (do NOT touch):
- Splitting `orchestrator.rs` into submodules — covered in Plan 007 (Wave 3).
- Removing `HostInfo.checkout_strategy` from `host.proto` — keep reporting `"cow_clone"` in `HostInfo` so no protocol churn is required.

## Git workflow

- Branch: `advisor/006-simplify-host-schema-checkouts-yaml-and-general-chats`
- Commit per step (1. squash migrations + drop `app_settings`, 2. prune unused checkout strategies, 3. replace `yaml-rust`, 4. deduplicate `general_chats.rs` shared runtime loops).
- Do NOT push or open a PR unless instructed.

## Steps

### Step 1: Squash SQLite migrations into `host_0001.sql` and `workspace_0001.sql` and drop `app_settings`

1. Capture the exact final post-migration schema of `host.db` and `workspace.db` (e.g., open a fresh DB in a test or inspect all migrations in order, including any indexes/columns added by Plans 003 and 005).
2. Fold `host_0002..*.sql` into `crates/host/migrations/host_0001.sql` and delete the superseded migration files + `CREATE TABLE IF NOT EXISTS app_settings`.
3. Fold `workspace_0002..*.sql` into `crates/host/migrations/workspace_0001.sql` and delete the superseded migration files.
4. Simplify `HostDb::open` (`crates/host/src/db/host_db.rs:18-67`) and `WorkspaceDb::open` (`crates/host/src/db/workspace_db.rs:17, 62-67`) to apply only `0001.sql`, removing the imperative `host_0003` `migrate_profile_directories` hook and its obsolete migration test (`host_db.rs:227-289`, plus `migrate_profile_directories` in `profiles.rs` if now dead).
5. **Important note for local dev DB**: document in the commit message / PR description that existing local `~/.devcroft-next/` DBs from before this commit should be wiped (or schema version reset) per `AGENTS.md` rule 3.

**Verify**: `cargo test --workspace --locked` → exit 0; `grep -rn "app_settings" crates/ desktop/` → 0 matches.

### Step 2: Remove unused `LinkedWorktreeStrategy` and `HardlinkCloneStrategy`

1. In `crates/host/src/checkouts.rs`:
   - Delete `LinkedWorktreeStrategy` (`184-247`), `HardlinkCloneStrategy` (`280-301`), and any helper functions only they called (verify with compiler dead-code warnings!).
   - Keep `CopyOnWriteCloneStrategy` (`"cow_clone"`) and its internal hardlink fallback (`materialize_clean_git_clone`).
   - Simplify `strategy_by_id` (or remove trait indirection if `CopyOnWriteCloneStrategy` is the sole concrete implementation).
2. Update `crates/host/tests/checkouts.rs` and `crates/host/examples/checkout_bench.rs` to benchmark/test `"cow_clone"` directly without referencing the deleted strategies.

**Verify**: `cargo test -p devcroft-next-host --locked && cargo check --locked -p devcroft-next-host --example checkout_bench` → exit 0.

### Step 3: Replace unmaintained `yaml-rust 0.4` with `yaml-rust2`

1. In `crates/host/Cargo.toml`: replace `yaml-rust = "0.4"` with the current maintained `yaml-rust2` crate (`cargo update` / update `Cargo.lock` — note: requires network access when resolving the crate; if offline, STOP and report).
2. In `crates/host/src/wiki/document.rs`: update `use yaml_rust::{Yaml, YamlEmitter, YamlLoader};` to `use yaml_rust2::{Yaml, YamlEmitter, YamlLoader};` and fix any minor API signature adjustments.

**Verify**: `cargo test -p devcroft-next-host --locked wiki` → exit 0; `grep -rn "yaml-rust\"" crates/ Cargo.toml` → 0 matches.

### Step 4: Deduplicate shared attempt runtime & event-driving logic between `general_chats.rs` and `orchestrator.rs`

Instead of maintaining two parallel ~650-line provider event loops + cancel watchdogs + runtime-request dispatchers:
1. Audit the exact duplicated blocks between `general_chats.rs` (`spawn_dispatched_general_attempt`, `ensure_general_cancel_watchdog`, `handle_general_runtime_request`, `cancel_general_attempt` / `answer_general_request` runtime handle signaling) and `orchestrator.rs` (`spawn_dispatched_attempt`, `ensure_cancel_watchdog`, `drive_attempt_events`, `handle_runtime_request`).
2. Extract a small internal `AttemptStorage` trait (or enum `AttemptTarget { Workspace { workspace_id, db }, General { host_db } }`) parameterized only over the DB persistence hooks (append timeline item, persist native session, record runtime request, settle attempt, mark uncertain), and share the single provider event loop, cancel watchdog, and runtime handle lifecycle across both workspace conversations and general chats.
3. Keep `general_chats.rs` focused strictly on the `host.db` SQL queries/mappers (~500–800 lines instead of 3,017 lines).

**Verify**: `cargo fmt --all -- --check && cargo test --workspace --locked && mise run test-coexistence` → exit 0.

## Test plan

- Existing host integration suites (`threads`, `general_chats`, `orchestrator`, `wiki`, `checkouts`, `profiles`, `workspaces`) must all pass unchanged (except removed `LinkedWorktreeStrategy`/`HardlinkCloneStrategy` test cases and obsolete `host_0003` migration test).
- Confirm `crates/host/examples/checkout_bench.rs` still builds and runs cleanly (`cargo check --locked -p devcroft-next-host --example checkout_bench`).

## Done criteria

- [ ] Only `host_0001.sql` and `workspace_0001.sql` exist under `crates/host/migrations/`, with `app_settings` removed
- [ ] `LinkedWorktreeStrategy` and `HardlinkCloneStrategy` deleted and `checkout_bench` still builds
- [ ] `yaml-rust` removed from `Cargo.toml`/`Cargo.lock` and replaced with `yaml-rust2`
- [ ] Shared attempt event loop & cancel watchdog unified between `orchestrator.rs` and `general_chats.rs` (net reduction ≥ 1,000 lines in `general_chats.rs`)
- [ ] `cargo fmt --all -- --check && cargo test --workspace --locked && mise run test-coexistence` exit 0
- [ ] No files outside the in-scope list are modified (`git status`)
- [ ] `plans/README.md` status row updated (unless reviewer manages index)

## STOP conditions

Stop and report back (do not improvise) if:
- The environment has no network access to fetch `yaml-rust2` for `Cargo.lock` (report so the user can approve network access or pre-fetch).
- Squashing `host_0001..0011.sql` reveals a subtle column constraint/default difference causing an existing host test to fail that isn't obvious from the migration SQL.
- Deduplicating `general_chats.rs` starts requiring changes to the public gRPC `ThreadService` API or workspace/general SQLite table schemas (keep both tables as-is; only unify the Rust orchestration loop).

## Maintenance notes

- **Local data directory note**: Because `host_0001.sql` and `workspace_0001.sql` are squashed in place, existing dev databases with `schema_migrations` version > 1 won't re-run `0001.sql` (which is fine if already at latest schema), while fresh databases initialize cleanly in one step.
- Step 4's `AttemptTarget` / shared driver makes Plan 007 (`orchestrator.rs` decomposition) significantly cleaner.
