# Plan 004: Fix synchronous process-group kill for Claude/Antigravity and terminal stream cleanup on unmount

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md` — unless a reviewer dispatched you and told you they
> maintain the index.
>
> **Drift check (run first)**: `git diff --stat 366541f..HEAD -- crates/agent-runtime/src/claude.rs crates/agent-runtime/src/antigravity.rs crates/agent-runtime/tests/runtime_tests.rs desktop/src/terminal.rs`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P1
- **Effort**: S
- **Risk**: LOW
- **Depends on**: none
- **Category**: bug
- **Planned at**: commit `366541f`, 2026-12-13

## Why this matters

Two resource-teardown bugs affect daily reliability:
1. `ClaudeHandle::force_kill` and Antigravity's `Handle::force_kill` only enqueue an async `mpsc` control message instead of synchronously terminating the spawned OS process group (`-pgid`) like `CodexTurnHandle::force_kill` does. When the host shuts down (`terminate_in_memory_handles`) or force-kills a wedged turn, child CLIs and spawned tool subprocesses (`cargo`, `npm`, etc.) can survive as orphans and mutate checkouts or leave `uncertain` recovery locks on next launch.
2. In `desktop/src/terminal.rs`, `GhosttyTerminal`'s `attach_terminal` effect cancels the previous `stream_task` only when `terminal_id` changes—it never registers a `cleanup(...)` hook on component unmount, leaking a live bidirectional gRPC stream and host PTY broadcast subscriber every time a terminal drawer/dialog closes.

## Current state

- **Exemplar** — `crates/agent-runtime/src/codex.rs:433-448`:
  ```rust
  fn force_kill(&self) -> Result<()> {
      self.force_killed.store(true, Ordering::Release);
      let _ = self.control_tx.send(CodexControl::ForceKill);
      if self.pid != 0 && self.group_alive.load(Ordering::Acquire) {
          if !self.leader_reaped.load(Ordering::Acquire) {
              if is_process_alive(self.pid, self.process_start_ms)
                  || is_process_group_alive(self.pid)
              {
                  let _ = terminate_process_group(self.pid, Duration::from_millis(500));
              }
          } else if is_process_group_alive(self.pid) {
              let _ = terminate_remaining_process_group(self.pid, Duration::from_millis(500));
          }
      }
      Ok(())
  }
  ```
- `crates/agent-runtime/src/process.rs:26-73` already exports `is_process_alive`, `is_process_group_alive`, `terminate_process_group`, `terminate_remaining_process_group`, and `process_start_time_ms`.
- `crates/agent-runtime/src/claude.rs:261-276`:
  ```rust
  struct ClaudeHandle {
      pid: u32,
      control: mpsc::UnboundedSender<Control>,
      alive: Arc<AtomicBool>,
  }

  impl ProviderTurnHandle for ClaudeHandle {
      fn cancel(&self) -> Result<()> {
          let _ = self.control.send(Control::Cancel { force: false });
          Ok(())
      }

      fn force_kill(&self) -> Result<()> {
          let _ = self.control.send(Control::Cancel { force: true });
          Ok(())
      }
  ```
  Note also `crates/agent-runtime/src/claude.rs:452` spawns the child with `.process_group(0)` so `pid == pgid`. And at `claude.rs:1002-1013`, receiving `Control::Cancel { force: true }` currently awaits `stream.send(&build_deny_response(...))` in a loop before returning `Ok(ProviderEvent::Cancelled)` — if the child is wedged, `force: true` should return immediately without waiting on stdin writes.
- `crates/agent-runtime/src/antigravity.rs:276-291`:
  ```rust
  struct Handle {
      pid: u32,
      alive: Arc<AtomicBool>,
      control: mpsc::UnboundedSender<Control>,
  }

  impl ProviderTurnHandle for Handle {
      fn cancel(&self) -> Result<()> {
          let _ = self.control.send(Control::Cancel);
          Ok(())
      }

      fn force_kill(&self) -> Result<()> {
          let _ = self.control.send(Control::Kill);
          Ok(())
      }
  ```
  (Check where `antigravity.rs` spawns the child and ensure `.process_group(0)` is set; verify `process_start_ms` capture.)
- `desktop/src/terminal.rs:488-501` shows the NSH `cleanup(...)` idiom right above the terminal stream effect:
  ```rust
  let task = set_interval(Duration::from_millis(530), move || { ... });
  cleanup(move || task.cancel());
  ```
- `desktop/src/terminal.rs:572-677` — `effect(move || { ... *stream_task.borrow_mut() = Some(spawned); })` never registers a `cleanup(...)` to cancel `stream_task` and clear `input_tx` on unmount.

## Commands you will need

| Purpose | Command | Expected on success |
| --- | --- | --- |
| Root format check | `cargo fmt --all -- --check` | exit 0 |
| Desktop format check | `cargo fmt --manifest-path desktop/Cargo.toml -- --check` | exit 0 |
| Agent runtime tests | `cargo test --locked -p devcroft-next-agent-runtime` | exit 0, all tests pass |
| Workspace tests | `cargo test --workspace --locked` | exit 0, all tests pass |
| Desktop Rust tests | `cargo test --manifest-path desktop/Cargo.toml --locked` | exit 0, all tests pass |

## Scope

**In scope** (the only files you should modify):
- `crates/agent-runtime/src/claude.rs`
- `crates/agent-runtime/src/antigravity.rs`
- `crates/agent-runtime/tests/runtime_tests.rs`
- `desktop/src/terminal.rs`

**Out of scope** (do NOT touch, even though they look related):
- `crates/agent-runtime/src/codex.rs` — already implements synchronous process-group termination properly.
- `crates/agent-runtime/src/process.rs` — already exposes the required helpers.
- `crates/host/src/orchestrator.rs` — already calls `request_force_kill()` synchronously on shutdown.
- `desktop/src/bridge.rs` — channel reuse is handled in `plans/001-reuse-shared-host-client-channel.md`.

## Git workflow

- Branch: `advisor/004-fix-process-group-kill-and-terminal-stream-cleanup`
- Commit message style: `Synchronously terminate Claude/Antigravity process groups and cancel terminal stream on unmount`
- Do NOT push or open a PR unless instructed.

## Steps

### Step 1: Implement synchronous process-group kill in `crates/agent-runtime/src/claude.rs`

1. Inspect where `ClaudeHandle` is constructed (`crates/agent-runtime/src/claude.rs:210-250`) and where the child is waited/reaped.
2. Add `process_start_ms: Option<i64>` (captured right after spawn via `crate::process::process_start_time_ms(pid)`), `leader_reaped: Arc<AtomicBool>`, and `group_alive: Arc<AtomicBool>` (initialized `true` while `pid != 0`, set `false` after child + group are confirmed reaped/terminated on exit) to `ClaudeHandle` — mirroring `CodexTurnHandle` in `crates/agent-runtime/src/codex.rs:420-448`.
3. Update `ClaudeHandle::force_kill(&self)`:
   - Send `Control::Cancel { force: true }`.
   - Synchronously terminate the process group when `self.pid != 0 && self.group_alive.load(Ordering::Acquire)`:
     - If `!self.leader_reaped.load(Ordering::Acquire)` and `(is_process_alive(self.pid, self.process_start_ms) || is_process_group_alive(self.pid))`, call `let _ = terminate_process_group(self.pid, Duration::from_millis(500));`.
     - Else if `is_process_group_alive(self.pid)`, call `let _ = terminate_remaining_process_group(self.pid, Duration::from_millis(500));`.
4. At `crates/agent-runtime/src/claude.rs:1002-1013`: when `Control::Cancel { force: true }` arrives, return `Ok(ProviderEvent::Cancelled)` immediately **before** looping over `pending_requests` with `stream.send(...).await`, so a wedged child cannot block force cancellation.

**Verify**: `cargo test --locked -p devcroft-next-agent-runtime` → exit 0.

### Step 2: Implement synchronous process-group kill in `crates/agent-runtime/src/antigravity.rs`

1. Inspect where Antigravity spawns its child process and constructs `Handle` in `crates/agent-runtime/src/antigravity.rs`. Confirm `.process_group(0)` is set on the spawned command (if missing, add `.process_group(0)` so `-pid` targets only Antigravity's process group and never the host daemon!).
2. Add `process_start_ms: Option<i64>`, `leader_reaped: Arc<AtomicBool>`, and `group_alive: Arc<AtomicBool>` to `Handle`, updating `leader_reaped` / `group_alive` when the child exits/reaps.
3. Update `Handle::force_kill(&self)` to send `Control::Kill` and synchronously invoke `terminate_process_group` / `terminate_remaining_process_group` with the exact same PID-reuse guard (`is_process_alive(self.pid, self.process_start_ms)`) as `CodexTurnHandle::force_kill`.

**Verify**: `cargo test --locked -p devcroft-next-agent-runtime` → exit 0.

### Step 3: Add unmount `cleanup(...)` for `attach_terminal` in `desktop/src/terminal.rs`

In `desktop/src/terminal.rs:572-678`:
1. Inside the `effect(move || { ... })` block (or as a sibling component-level `cleanup(...)` right after it, capturing cloned `Rc`s of `stream_task` and `input_tx`), register:
   ```rust
   {
       let stream_task = Rc::clone(&stream_task);
       let input_tx = Rc::clone(&input_tx);
       cleanup(move || {
           if let Some(prev) = stream_task.borrow_mut().take() {
               prev.cancel();
           }
           *input_tx.borrow_mut() = None;
       });
   }
   ```
   Confirm that when `cleanup(...)` is registered inside the `effect` body vs at component top level, it runs both when `terminal_id` changes AND when `GhosttyTerminal` unmounts (note: putting `cleanup` at component level guarantees unmount cleanup even if the effect ran with an empty `terminal_id`, while the existing top-of-effect cancel handles `terminal_id` changes; cancelling inside `cleanup` is idempotent thanks to `.take()`).

**Verify**: `cargo test --manifest-path desktop/Cargo.toml --locked` → exit 0.

### Step 4: Add regression tests in `crates/agent-runtime/tests/runtime_tests.rs`

Add two focused tests in `crates/agent-runtime/tests/runtime_tests.rs` (using small local fake CLI scripts in a `tempfile::tempdir()`, matching existing adapter tests in `runtime_tests.rs`):
1. **Claude `force_kill` terminates child + grandchild process group**: Spawn a fake `claude` script that forks a background `sleep 30` grandchild, writes its PID + grandchild PID to a file, and ignores stdin; call `handle.force_kill()`; assert both parent and grandchild PIDs are dead within 1s (`!is_process_group_alive(pid)`).
2. **Antigravity `force_kill` terminates child + grandchild process group**: Same pattern with a fake Antigravity binary/script spawning a `sleep 30` grandchild; call `handle.force_kill()`; assert `!is_process_group_alive(pid)` within 1s.

**Verify**:
- `cargo fmt --all -- --check` → exit 0
- `cargo fmt --manifest-path desktop/Cargo.toml -- --check` → exit 0
- `cargo test --workspace --locked` → exit 0, including the 2 new process-group kill tests
- `cargo test --manifest-path desktop/Cargo.toml --locked` → exit 0

## Test plan

- `crates/agent-runtime/tests/runtime_tests.rs`:
  - `claude_force_kill_terminates_process_group_synchronously`
  - `antigravity_force_kill_terminates_process_group_synchronously`
- Model after the existing fake-CLI adapter tests in `crates/agent-runtime/tests/runtime_tests.rs` and `codex.rs`.
- Verification: `cargo test --locked -p devcroft-next-agent-runtime` → all tests pass, no orphan `sleep` processes remain.

## Done criteria

- [ ] `cargo fmt --all -- --check` exits 0
- [ ] `cargo fmt --manifest-path desktop/Cargo.toml -- --check` exits 0
- [ ] `cargo test --workspace --locked` exits 0 with both new Claude and Antigravity process-group kill tests passing
- [ ] `cargo test --manifest-path desktop/Cargo.toml --locked` exits 0
- [ ] `desktop/src/terminal.rs` cancels `stream_task` and drops `input_tx` inside a `cleanup(...)` hook
- [ ] No files outside the in-scope list are modified (`git status`)
- [ ] `plans/README.md` status row updated

## STOP conditions

Stop and report back (do not improvise) if:
- `antigravity.rs` reuses a shared daemon process across multiple concurrent turns where killing `-pgid` would kill unrelated active turns (verify whether each turn owns a dedicated process group before adding `terminate_process_group`).
- `claude.rs:261-276`, `antigravity.rs:276-291`, or `desktop/src/terminal.rs:572-677` no longer matches the excerpts above.
- Any test hangs waiting for a fake CLI process to exit.

## Maintenance notes

- Never call `terminate_process_group(pid, ...)` unless the spawned command explicitly set `.process_group(0)` — otherwise `kill(-pid, SIGKILL)` could target the host daemon's own process group.
- Keeping `ClaudeHandle`, `Antigravity` `Handle`, and `CodexTurnHandle` aligned on `process_start_ms` + `leader_reaped` + `group_alive` prevents PID-reuse hazards on fast-recycling systems.
