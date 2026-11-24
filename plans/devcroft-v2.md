# Devcroft v2 architecture plan

## Goal

Make a workspace the place to discover related work across 3–10 repositories and a task the place to deliver it. A developer can explore repositories and inspect branches in a Workspace Chat (producing artifacts and spawning `0..N` tasks), work seamlessly in a Task without upfront repo picking or a 1-repo vs. multi-repo mode split (working directly in the main thread or delegating interactive cross-provider child threads and disposable-snapshot reviews on demand), edit files in task-scoped built-in Editor instances guarded by per-repo write locks, switch between base/uncommitted/checkpoint grouped diffs, use task-scoped and workspace-root terminals, review GitHub PRs with interactive agent threads, and share a versioned Markdown Wiki between human and agents.

Build and test **Devcroft Next** alongside the installed Devcroft. The developer must be able to run either app, or both at once, throughout development. Run a **self-contained Rust host daemon** (`devcroft-next-host`, one process over one private Unix domain socket locally, with clean internal modules, `host.db`, per-workspace `<ws>/workspace.db`, and a Git-backed plain-Markdown Wiki) behind **gRPC (`tonic` + `prost` + `protox`)** boundaries, paired with a native **NSH** desktop client (`nsh/base` + `nsh-core` with TSX screens and a mixed-template Rust module). Reuse NSH's built-in `Editor`, `DiffView`, `TextView`, `WebView`, and `ResizablePanelGroup` components, and run a custom native GPU surface for the `libghostty-vt` terminal. Because every workspace is self-contained and the desktop speaks strictly over typed gRPC, future remote hosts and remote Wiki plug in without rewriting the core.

**Platform priority:** macOS first through daily use, then Linux desktop (keeping Linux host/protocol CI active from Milestone 0), then Windows.

The first daily-use milestone supports Codex, Claude, and Antigravity in one native desktop interface with provider choice, model, effort where available, permission requests, and questions visible in context. Preserve fast keyboard navigation (`Cmd+J` modal navigation and palettes) while making common actions discoverable on screen.

The canonical specifications live in [docs/devcroft-ux.md](../docs/devcroft-ux.md), [docs/devcroft-v2-architecture.md](../docs/devcroft-v2-architecture.md), [docs/threading-model.md](../docs/threading-model.md), [docs/threading-ui.md](../docs/threading-ui.md), and [docs/milestone-1-findings.md](../docs/milestone-1-findings.md).

**Current status:** Milestone 0 (coexisting preview app + bootstrap host) and Milestone 1 (gRPC IPC over UDS, provider/checkout boundary proofs in `docs/milestone-1-findings.md`, and macOS NSH vertical spike) are complete. **Start next work at [Milestone 2](#delivery-sequence)**: deliver the unified workspace/task host, seamless direct execution, child delegation, and disposable snapshot reviews with Codex.

## Non-goals

- Carrying data across incompatible pre-release Devcroft Next schemas. Development and tests start cleanly against fresh Next databases.
- Existing v1 data import, CLI compatibility, or portable multi-device state sync (future remote hosts connect directly over gRPC; Wiki can Git-sync cleanly).
- **Built-in Git commit, push, PR creation, conflict resolution, and Git history UI** in the daily-use milestone. Agents or integrated terminals handle commits, pushes, and PR creation; Devcroft focuses on multi-repo grouped diffs (`against base` / `uncommitted` / per-turn checkpoints), PR discovery, and GitHub PR review.
- Rebuilding v1's custom LSP/editor stack. Use NSH's built-in `Editor` for quick task-scoped edits and keep "Open in external IDE" (Zed / VS Code) for heavy editing.
- **OpenCode**, remote host transport/auth UX, same-thread cross-provider switching, and Windows packaging in the first daily-use milestone. Keep each as a distinct follow-up cleanly enabled by the core boundaries.
- A web frontend or GitHub Issues integration as prerequisites.

## Files that own this behavior

Reference owners in the original `devcroft` checkout (pinned at `224effb2228b585a3b0d2253a3943eccc8e155f2` / plan handoff `5dbe2ea402745e8a0568be73ad6caffedd714986`) to consult when porting pure-Rust logic or comparing behavior:

| Stable `devcroft` files | What `devcroft-next` needs from them |
| --- | --- |
| `src/navigation.rs`, `src/command_palette.rs` | `Cmd+J` keyboard navigation grammar, shortcut discipline, and focus rules rebuilt around workspace, task, and thread identities. |
| `src/agent_accounts.rs`, `src/agent_sessions/`, `src/agent_activity/` | Account env-var setup and credential scrubbing rules (e.g., `CODEX_HOME`, `CLAUDE_CONFIG_DIR`, unset lists) and Antigravity account-isolation caveats. Structured provider adapters replace terminal scraping. |
| `src/git/diff.rs`, `src/review/comments.rs`, `src/pull_requests.rs` | Diff calculation, anchor relocation logic, and `gh` PR status/CI check parsing. Scope reads and actions to task checkouts or reviewed PR revisions. |
| `src/session.rs`, `src/terminal_graphics.rs` | `libghostty-vt` + `portable-pty` engine, key/mouse encoding, DECSCUSR cursor state, and Kitty graphics handling. Split host PTY/snapshot ownership from client rendering. |
| `src/webview/mod.rs`, `src/tutorial_view.rs`, `src/tools/` | Hardened sandbox CSP policies for untrusted HTML artifacts and pure-Rust JSON/Diff/Base64 utility logic. |
| `Cargo.toml`, `mise.toml`, `Packager.toml`, `scripts/install-app.sh` | Stable install/bundle identities to avoid touching under the coexistence contract. |

**Planned repository layout (`devcroft-next`, see [docs/devcroft-v2-architecture.md](../docs/devcroft-v2-architecture.md)):**

```text
devcroft-next/
  Cargo.toml, Cargo.lock                 independent workspace and dependency pins
  mise.toml                              pinned Rust (1.98.0), Zig (0.17.0), and NSH (0.6.1) toolchains
  crates/protocol/
    proto/devcroft/v1/                   versioned .proto contracts (host, workspace, thread, terminal, content, wiki)
    build.rs                             tonic-prost-build + protox (pure Rust, no system protoc required)
    src/lib.rs                           generated gRPC types, service traits, version constants
  crates/client/src/
    paths.rs                             data-directory selection, socket/lock paths, stable-overlap rejection
    lib.rs                               gRPC clients over UDS (+ future TCP/TLS), auto-start, probe/stop, reconnect
  crates/agent-runtime/src/              provider adapters (Codex, Claude, Antigravity, Scripted) + Launch Context Materializer
  crates/host/src/                       unified `devcroft-next-host` daemon & CLI (`serve | status --json | stop`)
                                         clean modules: profiles, workspaces, checkouts, orchestrator, mcp,
                                         terminals, artifacts, pull_requests, wiki, inbox, general_chats
  desktop/
    nsh.json, App.tsx, App.test.tsx      NSH preview package identity (com.devcroft.desktop.next) & TSX entry
    Cargo.toml, src/lib.rs               mixed-template Rust bridge (crates/client + local libghostty-vt GPU surface)
    screens/                             workspaces, tasks, threads, diff, editor, artifacts, PR review, wiki, tools, inbox
  scripts/                               dev launcher, preview packager, coexistence installer tests
```

Keep wire types in `crates/protocol` free of NSH, GPUI, SQLite, and provider SDK types. TSX screens never open sockets or touch workspace files directly; `desktop/src/lib.rs` embeds `crates/client`, manages gRPC channels/subscriptions and local `libghostty-vt` rendering, and exposes typed methods and signals to TSX.

## Approach

### Coexistence contract (Running both versions)

| Surface | Stable `Devcroft` | `Devcroft Next` preview contract |
| --- | --- | --- |
| macOS application | `Devcroft.app`, ID `com.devcroft.desktop` | `Devcroft Next.app`, ID `com.devcroft.desktop.next`. Distinct window title and About panel. |
| Linux and CLI | `devcroft`, stable launcher and icon | `devcroft-next`, `devcroft-next-host`, `devcroft-next.desktop`, separate icon and window identity. |
| Durable files | Stable per-OS `devcroft` root or `DEVCROFT_DATA_DIR` | User-selectable data directory, with a separate `devcroft-next` default under Application Support (macOS) or XDG data home (Linux). Keep the absolute `DEVCROFT_NEXT_DATA_DIR` override. Reject roots overlapping the effective or default stable store (including symlinks) before creating files. |
| IPC and local preferences | Stable app | Preview-scoped singleton locks, socket paths (hashed canonical root under a private per-user runtime dir, owner-only permissions), keychain service names, window preferences, and notification identity. Reclaim stale endpoints only after checking lock and live listener. |
| Source repositories | User's existing checkouts | Fresh workspace clones under Next's workspace directory and isolated task checkouts. Never write into stable checkouts, provider configs, or global skill directories as a side effect. |
| Packaging and install | Stable build and install scripts | Stage and package strictly from `devcroft-next`, bundle the matching `devcroft-next-host`, ad-hoc sign the macOS bundle, and scope install/uninstall strictly to preview-owned paths. Removing the app leaves data intact. |

### Data directory and checkout layout

- Let users choose the local data directory at setup or in Settings (for example, `~/Documents/Devcroft`). Save the selected absolute path in per-user settings outside the data directory so the desktop and host CLI resolve the same store. Precedence: `DEVCROFT_NEXT_DATA_DIR` > saved selection > platform default.
- Validate the selected path with the same ownership and stable-store overlap checks. The selected store holds `host.db`, `general-scratch/<profile-id>/`, per-workspace directories (`<data-root>/workspaces/<workspace-id>/` containing `workspace.db`, `repos/<repo>`, `tasks/<task-id>/repos/<repo>`, `tasks/<task-id>/review-snapshots/`, `pr-checkouts/<repo>/<pr-number>/`, and `artifacts/`), and `wiki/` (`.git`, `entries/`, `.devcroft-wiki.db`). IPC sockets remain in `/tmp/devcroft-next-<uid>/`.

### Ownership and domain model

| Record | Ownership and behavior |
| --- | --- |
| **Profile (`host.db`)** | Owns provider credentials/homes (`CODEX_HOME`, `CLAUDE_CONFIG_DIR`, Antigravity `(HOME, --app-data-dir)` with explicit shared-account banner), GitHub auth (`GH_CONFIG_DIR`), optional Git author/SSH config, profile-level instructions and skills, and usage visibility. |
| **Workspace (`<ws>/workspace.db`)** | Belongs to one Profile. Dedicated directory holding 3–10 cloned repositories, workspace `AGENTS.md` and skills, provider routing defaults, and a staleness-aware Repository Index (`indexed_commit_sha`). |
| **Task & TaskRepo (`<ws>/workspace.db`)** | Deliverable (`todo` / `in_progress` / `done`, optional `source_chat_id`, distinguishable `cleanup_op` + `cleanup_phase`). Materializes an isolated workspace view at `<task-root>/repos/` containing all workspace repos at identical relative paths. Each `task_repos` row tracks pinned base (`base_ref`, `base_oid`), canonical checkout, and `write_lock_attempt_id` (`NULL` = free). |
| **Conversation (`<ws>/workspace.db`)** | Five workspace kinds in [docs/threading-model.md](../docs/threading-model.md): `workspace_chat` (exploration at `<workspace>/repos`, never promoted, spawns `0..N` tasks and hosts artifact-initiated chats), `task_main` (1 per task at `<task-root>/repos`), `task_child` (`0..N` interactive cross-provider child threads), `task_review` (fresh-context disposable-snapshot reviewer preserving full task repo layout), and `pr_review` (workspace PR review thread). Standalone `general` chats live in `host.db`. |
| **WorkRequest, Attempt, Checkpoint (`<ws>/workspace.db`)** | Every user prompt, child delegation, or bounded parent wake-up is a `work_request` capturing `(provider_instance_id, model, effort, options_json, target_repos_json, anchors_json)`. Each execution is an `attempt` with `(attempt_id, process_pid, process_start_ms, temp_dir, locked_repos_json)` and attempt-keyed Git checkpoints (`refs/devcroft/checkpoints/<attempt-id>/{before,after}` + immutable OIDs; `before` baseline persisted prior to dispatch, finalized or pruned on confirmed stop). |
| **Artifact & PR (`<ws>/workspace.db`)** | Artifacts are workspace-owned and versioned (Markdown or sandboxed interactive HTML) with explicit task producer/consumer links and structured selection anchors on messages. PRs track workspace repos (task-linked and external), watched status, CI checks, GitHub comments, and locally saved `pr_draft_comments` (pinned to `head_oid`, using `'submitting'` + reconciliation before retry, never posted without user review). |
| **General Chats & Inbox (`host.db`)** | General Chats are lightweight profile-scoped single-thread chats in `general-scratch/<profile-id>/` served via `ThreadService` (`workspace_id` empty + `profile_id` set). Inbox aggregates finished runs, pending approvals/questions, child blockers, and watched PR updates with OS notifications even while the window is closed (and reconciles missed workspace approvals/blockers/uncertain attempts on host startup). |
| **Versioned Global Wiki (`wiki/`)** | Plain Markdown files + assets inside `<data-root>/wiki/entries/` backed by a local Git repo (`wiki/.git`) plus a derived local SQLite FTS5 index (`wiki/.devcroft-wiki.db`). Writes serialize under `wiki_write_lock` with target-only Git commits (temp `GIT_INDEX_FILE` / `--only`) and `Devcroft-Command-Id` trailers; built-in Wiki UI enforces on-disk `expected_content_sha256` conflict detection and provides history/diff/1-click undo; agents snapshot external uncommitted edits before writing directly with attributed Git commits. |

### End-to-end workflow mechanics

1. **Workspace chat (exploration).** Runs at `<workspace>/repos` (`read_only` FS, keeping `tasks/*` unreachable) with access to the Repository Index. Updates (`sync_repo`, `checkout_ref`, `git_status`) route through host MCP tools under short per-repo `workspace_repo_locks` without affecting active Tasks. Tracks turn-scoped `turn_start_oid` and `discussed_oid` per `(conversation_id, attempt_id, workspace_repo_id)` in `workspace_chat_repo_refs` and discloses external live drift when spawning `0..N` tasks.
2. **Create task & clean isolated task checkouts.** Under `workspace_repo_locks`, resolve base commits (chat turn's `discussed_oid` with external drift disclosure; strict explicit `base_ref` failing with `InvalidArgument` if unresolvable—replacing the Milestone 1 preview fallback in `crates/host/src/checkouts.rs`; or default `origin/<default-branch>` → local → `HEAD`). Materialize clean self-contained checkouts at `<task-root>/repos/<repo>` on branch `devcroft-next/<task-id>` by cloning `.git` (APFS `clonefile` / Linux reflink / hardlinks) + checking out `base_oid` (benchmarking large ignored directories and Linux ext4 fallback in Milestone 2).
   - Provision platform-appropriate short external scratch temp dirs (`/private/tmp/devcroft-next-tmp-<uid>/<8-hex-id>` on macOS, `/tmp/devcroft-next-tmp-<uid>/<8-hex-id>` on Linux; mode `0o700`) exported via `TMPDIR`/`TMP`/`TEMP` and whitelisted in provider writable roots (keeping Codex's `excludeTmpdirEnvVar: true` and `excludeSlashTmp: true`).
3. **Launch Context Materializer.** Composes Profile + Workspace instructions (`AGENTS.md`), routing preferences, and skills into the active provider's native format without dirtying Git checkouts.
4. **Seamless main thread, interactive children, per-repo write locks & snapshot reviews (`docs/threading-model.md`).**
   - Task threads read freely across `<task-root>/repos/` while writes are confined to each attempt's locked repos (using `cwd = <task-root>/repos/<first-locked-repo>` + `DEVCROFT_TASK_ROOT=<task-root>/repos` on Codex for subset locks so Seatbelt blocks sibling-locked writes while preserving sibling reads).
   - Every conversation serializes strictly to one active attempt at a time (`idx_work_requests_one_running_per_conversation`), and `task_main` can work directly or call `delegate_child` / `start_review` via the embedded MCP server (attempt-bound MCP fencing draining/restarting sessions on non-clean stops, `(attempt_id, tool_call_id)` idempotency; `delegate_child` queues children for immediate admission once `task_main` stops—never handing off locks mid-turn).
   - Writes serialize transactionally on `task_repos.write_lock_attempt_id`; parallel threads write different repos concurrently while same-repo write requests queue visibly.
   - Child threads are directly interactive and cross-provider capable, reporting results back to `task_main` with optional bounded automatic wake-up (`wake_depth <= 3`, pausing for user on approvals, blockers, or cleanup).
   - Confirmed stop (`cancelling` + `(process_pid, process_start_ms)`) and attempt-keyed checkpoints (`refs/devcroft/checkpoints/<attempt-id>/{before,after}` with `before` persisted prior to dispatch and finalized/pruned on confirmed stop) govern lock release; `dispatching` (after spawn), `running`, `waiting_for_input`, and `cancelling` attempts that cannot be confirmed dead/reconciled on restart become `uncertain` and retain locks until `ResolveUncertainAttempt`.
   - `task_review` pins every repo in the task (never reading a write-locked working tree; pinning clean manual commits via `HEAD` and dirty idle trees via `refs/devcroft/reviews/<conversation-id>/<repo>`) and always materializes a full-layout disposable writable snapshot under `<task-root>/review-snapshots/<conversation-id>/` with zero implementation history so cross-repo builds/tests run safely in parallel (retaining review refs until task archive/delete and re-materializing the exact manifest on follow-up review turns).
5. **Lock-aware scoped Editor, auto-discovered Diffs & dual-scope Terminals.**
   - Built-in NSH `Editor` instances are scoped per Task (and separately per Workspace), preserving open tabs, cursors, unsaved drafts, and uncommitted files independently across switches. Strict write exclusion is enforced between agents and the built-in Editor: `SaveFile` serializes under per-repo `checkout_io_lock`, checks `cleanup_phase == 'active'`, and rejects when write-locked; clean buffers reload on release while unsaved drafts are preserved with a compare/reload banner. (Task Terminals show a live lock badge and external IDE edits are user-managed.)
   - `DiffView` auto-discovers modified repos in `<task-root>/repos/` and toggles cleanly between **against base**, **uncommitted**, and **per-turn checkpoint** diffs (`refs/devcroft/checkpoints/<attempt-id>/{before,after}`).
   - `TerminalService` supports both **task-scoped terminals** (auto-switching on task navigation while staying alive in the daemon) and unrestricted **workspace-root terminals** rooted at `<workspace>/repos`.
6. **Checkout cleanup on archive or delete.** Marking a task **Done** keeps checkouts intact. Archive/delete records durable `cleanup_op` (`'archive'` | `'delete'`) and transitions `cleanup_phase` to `'confirming'`, pauses queued work, blocks new writes/saves, waits for active attempts and task terminals to close, and reports any uncommitted edits or local-only commits. Only after explicit user confirmation does the host commit `cleanup_phase = 'deleting_files'` before removing files via a resumable marker. On restart, `'confirming'` rolls back to `'active'`, while `'deleting_files'` resumes file removal and finishes cleanly as `'archived'` (preserving conversations, artifact links, and PR links) or deletes the task record.

### Native desktop (NSH) & responsiveness

- **UI composition:** Build views in NSH TSX using built-in `TextView`, `Editor`, `DiffView`, `WebView`, and `ResizablePanelGroup`. Maintain typed per-conversation client projections, page older items, update only changed items, and batch streaming deltas per frame.
- **Custom `libghostty-vt` terminal surface:** Host owns PTYs + host-side `libghostty-vt` snapshots; raw PTY bytes stream via bidirectional `AttachTerminal` to local `libghostty-vt` rendering in an NSH `gpu_surface`.
- **Interactive HTML artifacts:** Render untrusted HTML inside `<iframe sandbox="allow-scripts" srcdoc="...">` (omitting `allow-same-origin`) with a host inspection overlay emitting structured selection anchors over `postMessage`.
- **Responsiveness budgets (macOS reference machine, 60 Hz display):** With a persisted 5,000-item thread, 30 streamed text deltas/sec, and an active echoing terminal, target p95 frame time ≤ 16.6 ms (p99 ≤ 25 ms), p95 key-to-visible-character latency ≤ 50 ms in composer/terminal, and cached task switch ≤ 250 ms p95 while preserving scroll position and selections.

### Delivery sequence

- [x] **0. Bootstrap the independent preview.** Staged macOS app opened beside stable and reported the same `host_id` across quit/reopen. Host integration tests, NSH retry test, and disposable coexistence install/upgrade/uninstall checks passed on macOS; Linux host CI active.

- [x] **1. Upgrade IPC to gRPC and prove boundaries (macOS-first).**
  - Upgraded IPC to **gRPC (`tonic` + `prost` + `protox`)** over private UDS preserving coexistence checks.
  - Proved real turns, permissions/questions, cancellation, MCP injection, and isolation from default user credentials/keychains for **Codex** (`app-server` v2 with `excludeTmpdirEnvVar: true` & `excludeSlashTmp: true`), **Claude** (direct Rust `stream-json` + `--permission-prompt-tool stdio`, zero Node sidecar; per-path macOS Keychain hashing), and **Antigravity** (`agy acp --stdio` with nested permission `outcome`; per-`(HOME, --app-data-dir)` auth + shared-account banner). Recorded fixtures and findings in [docs/milestone-1-findings.md](../docs/milestone-1-findings.md). *(Two simultaneous authenticated profile runs and separate direct-path vs. symlink escape probes remain explicit Milestone 2/3 verification gates.)*
  - Benchmarked linked worktrees vs. APFS CoW copy+clean across a small 3-repo fixture (163 ms vs. 288 ms baseline) and locked self-contained `cow_clone` `.git` layouts. *(Large-ignored-directory and Linux ext4 benchmarks for Milestone 2's clean `.git`-clone materializer remain a Milestone 2 gate.)*
  - Delivered the **macOS NSH vertical spike** (`desktop/`): `GhosttyEmulator` + `GhosttyTerminal` (`AttachTerminal`), `DiffView` line-range annotations, sandboxed HTML artifact selection bridge, global `Cmd+J` modal focus routing, and reconnect/approval restore.

- [ ] **2. Core workspace/task host, seamless execution, child delegation & snapshot reviews with Codex (Slices 1 + 2).**
  - Extract `crates/agent-runtime` (Scripted + Codex) and replace the Milestone 1 preview `state.db` / `GetThread` / `StartRun` host with the unified `crates/host` modular layout, fresh `host.db` + per-workspace `<ws>/workspace.db` schemas, and updated `.proto` contracts (`host.proto`, `workspace.proto`, `thread.proto`, `terminal.proto`, `content.proto`).
  - Wire Profiles (including `GH_CONFIG_DIR` and cross-workspace `DeleteProfile` guard), Workspaces (3–10 repos, provider routing defaults, `AddWorkspaceRepo` with root-writable deferral, `RemoveWorkspaceRepo`, `DeleteWorkspace`), staleness-aware Repository Index, Launch Context Materializer, platform-appropriate short scratch temp dirs, attempt-bound embedded MCP server, custom data-directory chooser, startup Inbox reconciliation, and distinguishable archive/delete cleanup (`cleanup_op` + `cleanup_phase`).
  - **Slice 1 (Exploration + seamless Task execution):** `workspace_chat` (`read_only` at `<workspace>/repos` + `sync_repo`/`checkout_ref` + turn-scoped `workspace_chat_repo_refs` + drift disclosure + strict `base_ref` replacing the Milestone 1 preview fallback in `crates/host/src/checkouts.rs`) → `create_task` (clean isolated `<task-root>/repos/` view, benchmarked on large ignored dirs + Linux ext4) → `task_main` direct execution with per-repo write locks (`task_repos.write_lock_attempt_id`), confirmed-stop cancellation, pre-dispatch `before` checkpoints, and updated crash-recovery test in `crates/host/tests/grpc_integration.rs` asserting `uncertain` writers retain locks through restart until `ResolveUncertainAttempt` → lock-aware task-scoped NSH `Editor` (serialized via `checkout_io_lock`) & auto-discovered grouped `DiffView` (`against base` / `uncommitted` / checkpoint toggles) → task-scoped & workspace-root (`<workspace>/repos`) `libghostty-vt` terminals.
  - **Slice 2 (Child delegation & full-layout disposable snapshot reviews):** `delegate_child` (`task_child` with sibling reads, Codex subset-repo `cwd`/`writableRoots` enforcement, parallel repo write locks, same-repo queueing, full interactive chat, async result/blocker delivery + bounded `wake_parent` up to `wake_depth <= 3`) → `task_review` (fresh context, always-materialized full-layout disposable CoW snapshot pinning latest completed checkpoint, clean manual commits, or dirty manual trees, re-materializable on follow-up turns) → Thread Strip & Right Inspector UI ([docs/threading-ui.md](../docs/threading-ui.md), with pre-M5 fixed provider pill on existing threads).
  - Validate with a 3-repo workspace covering: direct single/multi-repo edits in `task_main`, delayed MCP call rejection across attempts, `AddWorkspaceRepo` deferral during a root-writable turn, parallel `task_child` writers across repos + same-repo serialization, `SaveFile` vs. admission race + per-task Editor state isolation, dirty-start crash checkpoint recovery, interrupted archive vs. delete cleanup recovery, and retry + full-layout (`../shared`) disposable snapshot reviews.

- [ ] **3. Reach macOS daily use (Slice 3: Multi-provider, Artifacts & Inbox).**
  - Complete **Codex**, **Claude**, and **Antigravity** adapters in `crates/agent-runtime` with capability-aware model/effort controls and explicit gates for **two simultaneous authenticated profiles**, separate direct-path vs. symlink escape checks, and Codex/Antigravity subset-write + sibling-read enforcement, enabling cross-provider child delegation within Profile boundaries.
  - Deliver versioned Markdown & sandboxed interactive HTML **Artifacts** (`WorkspaceContentService`) with structured selection anchors into active conversations (plus artifact-initiated chats), rich chat rendering (`TextView`, images, tables, Mermaid, inline links), task PR linking with CI check status, and the unified **Inbox** with OS notifications and startup reconciliation.
  - Measure and verify responsiveness budgets on macOS and complete real multi-repo tasks across Work and Personal profiles using all three providers.

- [ ] **4. Complete the wider product (Wiki, PR Review, General Chats, Tools & Linux desktop).**
  - Deliver the **Git-backed versioned Wiki** (`wiki.proto`, `wiki/entries/` + `wiki/.git` + derived FTS5 `.devcroft-wiki.db`, serialized under `wiki_write_lock` with target-only commits via temp `GIT_INDEX_FILE` / `--only`, `Devcroft-Command-Id` retry deduplication, external-edit snapshotting, and on-disk `expected_content_sha256` UI conflict detection) with built-in Devcroft Wiki editor, organization/backlinks, history/diff/1-click undo, and direct attributed agent read/write MCP tools.
  - Deliver workspace **GitHub PR Review** (`pr_review` threads, filters by author/participating/state, watched PR polling & Inbox notifications, lazy read-only PR head checkouts under `pr-checkouts/<repo>/<pr-number>/`, diff selection anchors, single comments/approvals, batched GitHub pending reviews, and agent-drafted review comments pinned to `head_oid` with durable `'submitting'` reconciliation before retry).
  - Deliver **General Chats** (`host.db` + `general-scratch/<profile-id>/` via `ThreadService`), visible **Tools** screen (JSON formatter, Diff Checker, Base64), and per-instance subscription usage tracking where exposed.
  - Complete Linux desktop packaging and smoke test (GTK4 / WebKitGTK + `libghostty` surface + focus); defer Windows packaging until after Linux stabilizes.

- [ ] **5. Remote hosts, remote Wiki, same-thread provider switching & OpenCode.**
  - Connect `crates/client` to remote `devcroft-next-host serve` instances (SSH forwarding / Tailscale / mTLS, machine-local credentials, one-way portable profile text sync) and support Git-synced or gRPC-backed remote Wiki.
  - Add **same-thread cross-provider switching** (unlocking the provider selector on existing threads via decoupled `conversations` vs. `native_sessions` with bounded, role-attributed history handoffs and returning-provider delta resume where supported).
  - Add **OpenCode** through the shared `agent-runtime` adapter contract.

## Acceptance criteria

- **Coexistence:** Stable `Devcroft` and `Devcroft Next` run simultaneously from distinct bundles, roots, locks, and sockets. Installing, upgrading, restarting, or uninstalling Next leaves stable bundles, CLI, data, and active sessions byte-for-byte intact.
- **Custom data directory:** Selecting a folder in Settings opens after restart; desktop and host CLI resolve the same store; environment override takes precedence; stable-overlap paths are rejected.
- **gRPC & reconnect:** Closing and reopening the desktop during a live attempt reconnects seamlessly, restores active runs, queues, locks, and pending approvals, and streams terminal output without blocking chat. Host restart during an uncertain attempt or checkpoint never replays a write attempt twice and retains repo locks until `ResolveUncertainAttempt`.
- **Responsiveness:** MacOS release preview meets p95 frame time ≤ 16.6 ms (p99 ≤ 25 ms) on a 60 Hz display, p95 typing/echo latency ≤ 50 ms, and cached task switch ≤ 250 ms while preserving scroll and text selection during streaming.
- **Exploration & task isolation:** `workspace_chat` inspects branches via host MCP tools without disturbing active tasks; tasks spawned from chat pin that turn's `discussed_oid` and disclose external live drift; unresolvable explicit `base_ref` fails with `InvalidArgument`.
- **Seamless Task, child delegation & per-repo locks:** Tasks start without upfront repo selection; `task_main` edits directly or delegates interactive cross-provider `task_child` threads; delayed MCP calls from Attempt A during Attempt B are rejected; `AddWorkspaceRepo` defers materialization during root-writable turns; sibling reads always succeed; concurrent writes to different repos run in parallel while writes to the same repo serialize; bounded `wake_parent` runs for `wake_depth <= 3` and pauses on blockers/approvals/cleanup.
- **Lock-aware scoped Editor & Diffs:** Switching tasks swaps independent Editor instances preserving tabs and unsaved edits; `SaveFile` serializes with agent admission under `checkout_io_lock`, rejects writes while a repo is locked, reloads clean buffers on release, and preserves unsaved drafts with a compare/reload banner; `DiffView` auto-discovers modified repos and toggles cleanly between `against base`, `uncommitted`, and per-turn checkpoints.
- **Confirmed stop, dirty-start crash checkpoints, retry & snapshot reviews:** Cancelling or crashing a writer retains its write lock as `uncertain` across restart until confirmed dead/reconciled or resolved via `ResolveUncertainAttempt`; crashing from a dirty checkout preserves the pre-dispatch `before` baseline; retrying creates a fresh `attempt_id` and checkpoint ref; `task_review` pins the latest canonical checkpoint (never reading a write-locked working tree), clean manual commits, or dirty manual edits, runs cross-repo builds/tests (including unchanged `../shared` dependencies) inside a full-layout disposable CoW snapshot without touching `<task-root>/repos/`, and re-materializes the exact manifest on follow-up review turns.
- **Archive & delete cleanup:** Marking a task Done preserves files; Archive and Delete persist distinct `cleanup_op` + `cleanup_phase` (`confirming` → `deleting_files`), warn on local-only work, resume accurately after an interruption to either `archived` (keeping conversations, artifact links, and PR links readable) or deleted.
- **Providers, Artifacts, PR Review & Wiki:** Codex, Claude, and Antigravity pass two-authenticated-profile isolation and complete real tasks under Work and Personal profiles; Artifact & PR diff selections attach clickable anchors; agent-drafted PR comments pin `head_oid`, require user approval before posting, and reconcile `'submitting'` across crashes; Wiki writes serialize under `wiki_write_lock` with target-only Git commits (preserving external staged files), `expected_content_sha256` UI conflict checks, and 1-click undo.

## Verification commands

### Milestone 0–1 preview checks (passing today)

| Command | What a passing result demonstrates today |
| --- | --- |
| `cargo fmt --all -- --check` and `cargo test --workspace --locked` | Preview path resolution, coexistence guards, gRPC round-trips, streaming, preview checkout fixtures, and Milestone 1 host tests pass using temp directories. |
| `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` | TSX type-checks against `devcroft-next/native` and verifies connection, mismatch, and retry flows. |
| `mise run dev` + `cargo run --locked -p devcroft-next-host -- status --json` | Launches desktop + matching debug host; second shell probes the same `host_id` without spawning a second daemon. |
| `mise run package-preview` | Stages self-contained `Devcroft Next.app` with bundled host and ad-hoc signature. |
| `mise run test-coexistence` | Verifies install, upgrade, restart, uninstall, stable sentinel digests, overlap rejection, and concurrent launch. |

### Milestone 2+ target verification suites (added per slice)

- **Milestone 2 — Slice 1 (`grpc_integration` + `checkouts`):** Replaces the preview crash test in `crates/host/tests/grpc_integration.rs` so an `uncertain` writer retains its repo lock across restart until `ResolveUncertainAttempt`; verifies turn-scoped `workspace_chat_repo_refs` drift + strict `InvalidArgument` on missing `base_ref`, dirty-start crash `before/after` checkpoints, `SaveFile` vs. admission `checkout_io_lock` serialization, `AddWorkspaceRepo` deferral + remove/re-add isolation, interrupted archive vs. delete cleanup recovery, Unix-socket bind inside platform scratch dirs on macOS + Linux, and large-ignored-directory + Linux ext4 checkout benchmarks.
- **Milestone 2 — Slice 2 (`grpc_integration` + `checkouts`):** Verifies delayed MCP call rejection across attempts, parallel `task_child` writers across repos + same-repo lock serialization, Codex subset-repo `cwd`/`writableRoots` sibling-read + write-isolation checks, `wake_depth` 1/2/3/4 boundary, and full-layout disposable `task_review` snapshots (covering `../shared` path dependencies, clean manual commits, dirty manual trees, and follow-up re-materialization).
- **Milestone 3 (Live providers & Artifacts):** Authenticated macOS smoke runs with **two simultaneous authenticated profiles** (Codex, Claude, Antigravity), separate direct-path vs. symlink escape probes, Antigravity subset-write/sibling-read checks, sandboxed HTML artifact selection anchors, and startup Inbox reconciliation.
- **Milestone 4 (Wiki, PR Review & Linux):** Wiki target-only commit preserving already-staged external files + `expected_content_sha256` conflict + `Devcroft-Command-Id` retry deduplication + 1-click revert; GitHub PR read/comment/pending-review/approval + `'submitting'` crash reconciliation against a dedicated test PR; Linux desktop smoke test.

## Risks / open questions

- **External scratch temp dirs & subset-repo lock enforcement (Milestone 2 / 3):** Verify `/private/tmp/devcroft-next-tmp-<uid>/<8-hex-id>` (macOS) and `/tmp/devcroft-next-tmp-<uid>/<8-hex-id>` (Linux) bind Unix sockets and run `cargo test` across Codex, Claude, and Antigravity, and verify that running a subset-repo `task_child` on Codex with `cwd = <task-root>/repos/<first-locked-repo>` (plus remaining locked repos in `writableRoots`) permits reading sibling repos (`../web`) under Seatbelt while blocking writes outside the locked repos (and verify equivalent behavior on Antigravity `--sandbox`).
- **Clean checkout performance on large repos & Linux ext4 (Milestone 2 gate):** Benchmark clean `.git` clone + checkout materialization (and full-layout disposable review snapshots) on a repo with a large ignored directory (`node_modules/`, `target/`) on both macOS APFS and Linux ext4; add opt-in CoW cache cloning strictly where reflinks are supported.
- **Build-cache speed in disposable review snapshots:** Running `cargo test` or `npm test` in a clean disposable snapshot without warm caches can be slow; evaluate safe read-only or CoW-cloned cache sharing (`CARGO_TARGET_DIR` / APFS reflink `node_modules`) during Milestone 2 Slice 2 / Milestone 3.
- **Provider session continuity:** Measure launch/resume latency under attempt-bound MCP fencing; fall back cleanly to fresh native sessions seeded with bounded conversation context when a provider cannot resume.
