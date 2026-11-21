# Devcroft v2 architecture plan

## Goal

Make a workspace the place to discover related work across 3–10 repositories and a task the place to deliver it. A developer can investigate a change across several repositories, promote that conversation into a task with isolated checkouts for the affected repositories, steer implementation across parent and anchored reply threads, and review the resulting multi-repo diffs and pull requests from the same task page.

Build and test **Devcroft Next** alongside the installed Devcroft. The developer must be able to run either app, or both at once, throughout development. Run a local Rust host (`devcroft-next-host`) behind a **gRPC (`tonic` + `prost` + `protox`)** boundary and a native **NSH** desktop client (`nsh/base` + `nsh-core` with TSX screens and a mixed-template Rust module). Reuse NSH's built-in `Editor`, `DiffView`, `TextView`, `WebView`, and `ResizablePanelGroup` components, and build a single custom native surface for the `libghostty-vt` terminal. Keep GPUI only as a fallback if the Milestone 1 NSH spike exposes an unfixable blocker.

**Platform priority:** macOS first through daily use, then Linux desktop (keeping Linux host/protocol CI active from Milestone 0), then Windows.

The first daily-use milestone supports Codex, Claude, and Antigravity in one native desktop interface with provider choice, model, effort where available, permission requests, and questions visible in context. Preserve fast keyboard navigation (`Cmd+J` modal navigation and palettes) while making common actions discoverable on screen.

The product scope comes from `docs/devcroft-v2.md`, the T3 Code study in `docs/t3code/`, and the subsequent design decisions recorded here. In particular, a Devcroft task is the user's deliverable; a provider run, a delegated assignment, and a repository checkout each have a different lifetime.

**Current status:** Milestone 0 (coexisting preview app + bootstrap host) and Milestone 1 (gRPC IPC over UDS, provider/checkout boundary proofs in `docs/milestone-1-findings.md`, and macOS NSH vertical spike) are complete. **Start next work at [Milestone 2](#delivery-sequence)**: deliver the first end-to-end multi-repo task workflow with Codex.

## Non-goals

- Existing v1 data import, CLI compatibility, or **portable Git sync / multi-device sync**. Sync is dropped permanently; remote workspaces (connecting the desktop to a remote `devcroft-next-host`) is the preferred multi-machine architecture.
- **Built-in Git commit, push, PR creation, conflict resolution, and Git history UI** in the daily-use milestone. Agents or the built-in terminal handle commits, pushes, and PR creation; Devcroft focuses on multi-repo grouped diffs, per-turn checkpoint diffs, PR discovery, and GitHub PR review. Lightweight Git write controls can be added later if needed.
- Rebuilding v1's custom LSP/editor stack. Use NSH's built-in `Editor` for quick edits (improving it incrementally over time) and keep "Open in external IDE" (Zed / VS Code) for heavy editing.
- **OpenCode**, remote host transport/auth, same-thread provider switching, cross-provider delegation, and Windows packaging in the first daily-use milestone. Keep each as a distinct follow-up.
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

**Repository layout (`devcroft-next`):**

```text
devcroft-next/
  Cargo.toml, Cargo.lock                 independent workspace and dependency pins
  mise.toml                              pinned Rust (1.98.0) and NSH (0.6.1) toolchains
  crates/protocol/
    proto/                               versioned .proto contracts (host, workspace, thread, terminal, files)
    build.rs                             tonic-build + protox (pure Rust, no system protoc required)
    src/lib.rs                           generated gRPC types, service traits, version constants
  crates/client/src/
    paths.rs                             data-directory selection, socket/lock paths, stable-overlap rejection
    lib.rs                               gRPC client over UDS, auto-start, probe/stop, reconnect, streams
  crates/host/
    migrations/                          numbered SQLite migrations
    src/main.rs                          devcroft-next-host CLI (serve, status --json, stop)
    src/{server,store,mcp}.rs            gRPC server, SQLite relational store, embedded local MCP server
    src/{profiles,workspaces,tasks}.rs   profile/workspace/task orchestration and repo index
    src/{threads,runs,providers}.rs      anchored threads, run lifecycle, provider adapters
    src/{checkouts,terminal,github}.rs   CheckoutStrategy + checkpoints, PTY manager, gh/GitHub client
    src/{artifacts,wiki}.rs              versioned artifacts, offline assets, Markdown+FTS5 wiki
  desktop/
    nsh.json, App.tsx, App.test.tsx      NSH preview package identity (com.devcroft.desktop.next) & TSX entry
    Cargo.toml, src/lib.rs               mixed-template Rust module (embeds client + libghostty surface)
    screens/                             workspace, task, anchored-thread, artifact, PR review, wiki, tools
  scripts/                               dev launcher, preview packager, coexistence installer tests
```

Keep wire types in `crates/protocol` free of NSH, GPUI, SQLite, and provider SDK types. TSX screens never open sockets or speak gRPC directly; `desktop/src/lib.rs` embeds `crates/client`, manages subscriptions and local `libghostty-vt` terminal rendering, and exposes narrow typed methods and signals to TSX.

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

- Let users choose the local data directory at setup or in Settings, including a folder such as `~/Documents/Devcroft`. Save the selected absolute path in per-user settings outside the data directory so the desktop and host CLI can both find it on startup. Check `DEVCROFT_NEXT_DATA_DIR` first, then the saved selection, then the platform default. Show the effective path in Settings.
- Resolve and validate the selected path using the same ownership and stable-store overlap checks as the environment override. Apply a folder change on restart by opening or initializing the selected store. Keep the previous store available for switching back. The selected store holds the host database, workspace files and repository clones, task checkouts, artifacts, and Wiki. IPC stays in the per-user runtime directory.
- Store workspace clones at `<data-root>/workspaces/<workspace-id>/repos/<repo>` and task clones at `<data-root>/workspaces/<workspace-id>/tasks/<task-id>/repos/<repo>`. For example, the workspace clone of `api` in workspace `product` would live at `~/Documents/Devcroft/workspaces/product/repos/api`.

### Ownership and domain model

| Record | Ownership and behavior |
| --- | --- |
| **Profile** | Owns configured provider instances (credentials/homes), **GitHub auth (`GH_CONFIG_DIR` or `gh` account/host binding)**, optional Git author/SSH config, profile-level skills, and profile-level instructions. Tracks provider usage per instance when exposed. Resolved on the execution host. |
| **Workspace** | Belongs to one profile and one execution host (`host_id`, initially `local`). Dedicated directory holding 3–10 cloned repositories, workspace `AGENTS.md` and skills, and a **staleness-aware Repository Index** (structured repo/relationship graph + concise Markdown summary + per-repo `indexed_commit_sha` for incremental refresh). |
| **Task** | Belongs to one workspace. Has title, description, user state (`todo` / `in_progress` / `done`), separate archival status, independent preparation phase (`preparing` / `ready` / `failed`), one durable parent thread, **selected repository checkouts** (expandable on demand), per-turn checkpoint refs, and explicit links to artifacts and PRs. |
| **Thread (Unified `AnchoredThread`)** | One primitive covering `discovery`, `task_parent`, `anchored_reply`, and `general`. An `anchored_reply` carries a typed `anchor`: `MessageAnchor` (task message reply), `ArtifactSelectionAnchor` (artifact passage/element feedback), or `PrDiffAnchor` (PR diff code-block question). Reply threads default to **read-only / ask mode** so quick questions do not contend for the task writer slot, with explicit 1-click elevation to write-capable. |
| **Run, Attempt, NativeConversation** | A run records one execution intent with captured provider instance, model/effort, write mode, and checkout binding. An attempt tracks a specific dispatch. A `NativeConversation` binds a provider instance + app thread + compatible checkout root so resumes validate identity before continuing. Pending questions/approvals retain run, attempt, and native request IDs. |
| **Artifact & PR** | Discoverable at workspace level with explicit task producer/consumer links. Artifacts store versioned payloads and binary assets on the host (Markdown or self-contained interactive HTML). Workspace PR discovery works both for task-linked PRs and external PRs in workspace repos. |
| **Wiki & General Chats** | Owned by the user's primary local host (not workspace-scoped). Wiki entries live as plain Markdown files + assets on disk with a SQLite FTS5 search index so humans and agents can read/edit cleanly. General chats are profile-scoped and launch in a dedicated scratch directory. When remote hosts are added later, remote agent runs access the primary Wiki over the client/MCP bridge rather than duplicating it per remote machine. |

### From exploration to delivery

1. **Workspace discovery chat.** Starts at `<workspace-root>` with visibility across all workspace repositories and the Repository Index. Runs under a read-only discovery policy (enforced via adapter sandbox/permission policy and host MCP `write_mode`) so source edits stay in tasks.
2. **Create or promote task.** **Create task from chat** preserves the discovery transcript and references as the task's parent thread, or a task starts directly from a title and description. Because workspaces hold **3–10 repositories**, promotion/creation pre-selects the repositories discussed in discovery (defaulting to all only when a workspace has ≤ 3 repos) and supports **1-click "Add repository to task"** at any time later.
3. **Fresh base refs and sandbox-safe task checkouts.** Before materializing checkouts, perform a fast, offline-tolerant `git fetch` and resolve each selected repository's base ref (defaulting to `origin/<default-branch>`, with an optional picker for stacked/feature base branches and fallback to local default branch if offline). Persist every resolved base OID and generated branch name (`devcroft-next/<task-id>`) in SQLite before touching Git. Disclose any uncommitted discovery-clone changes in the UI and leave them untouched in the discovery clones.
   - **Checkout strategy behind a host trait (`CheckoutStrategy`):** Linked Git worktrees place a `.git` file pointing back to `<workspace>/repos/<repo>/.git/worktrees/...` *outside* `<task-root>`, which can break strict CWD sandboxes (such as `agy acp`'s canonical `realpath()` check or tight Codex Seatbelt rules) and share ref namespaces across tasks. Milestone 1 benchmarks **linked worktrees** against **APFS copy-on-write (`clonefile`) / Linux reflink / local reference clones** (where `.git` is 100% self-contained inside `<task-root>/repos/<name>`) under real provider runs before locking the default for Milestone 2.
   - **No symlinks for untouched repos:** Never symlink unselected workspace repos into `<task-root>` (agents could write through symlinks into discovery clones, and `agy acp` rejects paths outside `cwd`). Expose untouched workspace repos read-only via the Repository Index and Devcroft's MCP read tool.
   - **Retryable setup:** Track per-repository checkout phase (`pending` / `ready` / `failed`). Retrying a partial failure validates existing checkouts against the persisted base OID and branch, reuses matching ones, and retries only failed repos. Atomically bind the parent thread once all selected checkouts are ready.
4. **Launch Context Materializer.** On every agent launch (discovery, task parent, reply, or general chat), the host composes Profile + Workspace instructions (`AGENTS.md`) and skills and projects them into the active provider's native format (system/developer prompt append and/or generated launch-root files outside `repos/`) without dirtying any Git checkout.
5. **Single-writer coordination & anchored replies.** Allow **one write-capable agent run at a time per task**. Read-only `anchored_reply` discussions can run concurrently when the adapter enforces read-only execution. If a write-capable child holds the slot (including while awaiting approval), a new write request queues visibly in the parent and runs once the slot is released (reconciled on host restart). On **Resolve thread**, the child agent (or last assistant turn) **pre-fills an editable concise outcome**, which is committed with a source link and delivered once to the parent's next turn (surviving restarts, closed replies, and model changes).
6. **Per-turn checkpoints, grouped diff, editor, and terminals.** Capture a lightweight hidden Git ref (`refs/devcroft/checkpoints/<run-id>`) per touched repo before and after each write run. Compare each task checkout against its recorded base commit (and per-turn checkpoint) including staged, unstaged, and untracked files. File links, NSH `Editor`, per-repo terminal tabs, and NSH `DiffView` grouped diffs resolve to the active task; workspace-root terminals remain available, and switching tasks switches terminal scope while preserving live shell working directories. Agents or terminals perform Git commit/push/PR creation; Devcroft tracks resulting diffs and PRs.
7. **Checkout cleanup on archive or delete.** Marking a task **Done** keeps its checkouts. Reserve the task transactionally for cleanup, pause queued runs, block new checkout activity (including editor saves and repository additions), and wait for active runs and terminals to close. Once the task is idle, show any uncommitted changes, local-only commits, or checkout-only checkpoints that removal would discard. If the user cancels, release the reservation and resume queued work. Recheck the checkout state before removal and ask again if the loss assessment has changed.

   Persist confirmed cleanup and cancel queued runs before removing any files. Validate each removal path against the task root and retain checkout paths and progress until every removal succeeds. This lets cleanup resume after an interruption and preserves other tasks, workspace clones, workspace-owned artifacts, and upstream repositories. Archive keeps the task, conversation, artifact links, and PR links readable and marks checkout-dependent views as unavailable. Delete removes the task record after cleanup succeeds.

### Native desktop (NSH) and local host

- **UI composition:** Build workspace, task, thread, artifact, PR review, wiki, and tools views in NSH TSX using built-in `TextView`, `Editor`, `DiffView`, `WebView`, and `ResizablePanelGroup`. Maintain a typed client-side projection per open thread, page older items, update only changed items, and batch streaming deltas per frame. Keep parsing, Git queries, and file reads off the UI thread.
- **Custom `libghostty-vt` terminal surface:** The host owns PTY processes plus a host-side `libghostty-vt` instance (so reconnecting clients immediately receive an accurate screen + scrollback snapshot). Raw PTY output streams to the desktop over a dedicated gRPC bidirectional stream; the desktop's Rust module runs `libghostty-vt` locally to paint into an NSH `gpu_surface` component. Keeping local VT state avoids IPC round-trips for scrollback, selection, cursor blink, and IME, and stays responsive over future remote SSH hosts.
- **Interactive HTML artifacts:** Render untrusted HTML inside a `sandbox="allow-scripts"` iframe (without `allow-same-origin`) inside NSH `WebView` with zero ambient access to `devcroft-next/native`. Wrap it with a thin host-owned inspection overlay communicating over a strict `postMessage` schema for text quotes and DOM element selection anchors. Consider bundling offline local assets (Tailwind, Mermaid, Lucide) on a restricted local scheme so agent-generated prototypes render cleanly with zero external network access.
- **Responsiveness budgets (macOS reference machine):** On a release preview with a persisted 5,000-item thread, 30 streamed text deltas/sec into the last item, and an active echoing terminal, target p95 frame time ≤ 20 ms (60 Hz), p95 key-to-visible-character latency ≤ 50 ms in the composer and terminal, and cached task switch to first readable screen ≤ 250 ms p95 over 30 switches. Preserve scrollback position and active text/code selections during streaming. Diagnose missed budgets across host, gRPC, TSX, and native presentation before considering the GPUI fallback.

### Host contract (gRPC), embedded MCP, and recovery

#### gRPC transport (`tonic` + `prost` + `protox`)

Upgrade Milestone 0's bootstrap length-prefixed JSON framing to **gRPC over the existing private Unix domain socket** (macOS/Linux; named pipe or loopback TCP on Windows; SSH socket/port forwarding or TLS for remote hosts). Use `protox` in `crates/protocol/build.rs` so builds remain self-contained without a system `protoc` binary.

HTTP/2 multiplexing gives unary RPCs, server-streaming subscriptions, bidirectional raw-byte PTY streaming, cancellation, and per-stream backpressure on one connection (preventing noisy terminal builds from head-of-line blocking chat or approval prompts).

| Proto service | Core RPCs and semantics |
| --- | --- |
| `HostService` | `Hello(ProtocolVersion) -> HostInfo` (validates `channel` and `protocol_major`; `status --json` probes without starting host), `Stop() -> HostInfo`. |
| `WorkspaceService` | Profile/workspace CRUD, `GetWorkspace` (tasks, repo index metadata & staleness, pending attention counts), `RefreshRepoIndex`, `CreateTask`, `PromoteTask`, `AddTaskRepo`, `ArchiveTask`, `DeleteTask`, `GetTaskDiff` (task base or per-turn checkpoint). |
| `ThreadService` | `GetThread` (bounded timeline page, active runs, pending requests, high-water `seq`), `ReplyThread`, `ResolveThread`, `StartRun`, `CancelRun`, `AnswerRequest`, `SubscribeEvents(scope, after_seq) -> stream Event` (resnapshot on gap/expired cursor). |
| `TerminalService` | `OpenTerminal`, `ListTerminals`, `CloseTerminal`, `AttachTerminal(stream TerminalInput) -> stream TerminalOutput` (initial `libghostty` snapshot + raw PTY `bytes` + resize/input frames). |
| `ContentService` | Typed host file refs (`host_id`, workspace/task checkout, relative path): `ReadFile`, `SaveFile` (optimistic revision check; conflict retains draft), chunked `ReadArtifactAsset` / `WriteArtifact`, GitHub PR queries/comments/approvals, Wiki search/edit, `SubscribeInbox`. |

#### Embedded local MCP server (`crates/host/src/mcp.rs`)

Embed a local MCP server inside `devcroft-next-host` (loopback HTTP/SSE or thin stdio bridge) and auto-inject it into every Codex, Claude, and Antigravity run with a short-lived, per-run scoped capability token encoding `(workspace_id, task_id, thread_id, run_id, write_mode)`:
- **Thread tools:** Fetch parent/sibling timeline items by ID (needed by anchored reply threads) and read current resolved decisions.
- **Workspace tools:** Read-only file inspection across untouched workspace repos, query and update the Repository Index.
- **Artifact tools:** Create/revise Markdown and HTML artifacts (automatically linked to the producing task/thread) and read user selection feedback.
- **Wiki tools (Milestone 4):** Search, read, create, and update global Wiki entries.
- **Delegation tools (Milestone 5):** Discover targets, launch cross-provider child threads, inspect status, and receive durable completion results (matching T3 Code's delegation contract).

#### Persistence and crash recovery (Relational truth + bounded change log)

Keep **SQLite relational tables as the authoritative source of truth** (avoiding full event sourcing, projection rebuilds, and eternal event-schema migration debt). Enable foreign keys and use opaque host-generated IDs:

| Tables | Keys and invariants |
| --- | --- |
| `profiles`, `provider_instances`, `workspaces`, `workspace_repos` | Instances and workspaces reference a profile. Store driver, account ref, GitHub auth ref, checkout root, clone URL, unique relative repo name, and `indexed_commit_sha`. Verify a run's provider instance belongs to its workspace profile. Never store secrets in transcripts or SQLite. |
| `tasks`, `task_checkouts`, `turn_checkpoints` | User state (`todo`/`in_progress`/`done`) separate from archival and preparation (`preparing`/`ready`/`failed`). Unique checkout per `(task_id, workspace_repo_id)` recording strategy, canonical path, branch, pinned base OID, and phase. Checkpoint table links `(run_id, workspace_repo_id)` to before/after hidden Git refs. Track whether each checkout is still available after archive cleanup. |
| `threads`, `timeline_items`, `thread_outcomes` | `kind` (`discovery`/`task_parent`/`anchored_reply`/`general`), optional typed anchor (`message`/`artifact_selection`/`pr_diff`), write mode, unique parent per task, ordered sequence per thread. Outcomes carry revision, source thread/item, destination parent thread, and delivery watermark; updates append a superseding revision. |
| `runs`, `attempts`, `native_conversations`, `runtime_requests` | Durable run lifecycle (`queued` → `dispatching` → `running` → `waiting_for_input` → `completed`/`failed`/`cancelled`/`interrupted`). Persist selection, checkout root, and native turn ID per attempt. Enforce one active write-capable run per task transactionally. Deduplicate native event/request IDs within scope. |
| `command_receipts`, `stream_events`, `pending_effects` | Every durable mutation carries a client-generated `command_id`. In one SQLite transaction: validate scope & expected revision, insert receipt (same ID + payload returns prior result; different payload fails), mutate relational tables, queue side effects, and append a compact row to the pruned `stream_events(seq, scope, kind, payload)` ring buffer for live client catch-up. |
| `artifacts`, `artifact_revisions`, `task_artifacts`, `pull_requests`, `task_prs`, `wiki_entries`, `wiki_fts` | Artifacts stay workspace-scoped with producer/consumer links and revisioned selection anchors. PRs identify repo + number + head/base diff anchors + watched state. Wiki entries index host Markdown files via SQLite FTS5. |

**Crash & restart rules:** Record the run and attempt *before* provider dispatch. On host restart: restart work proven undispatched, reconcile runs with a recorded native conversation/turn ID, and surface uncertain delivery (`dispatching` without ack) for user inspection instead of blind replay. Mark live questions/approvals expired if their provider process died. Keep raw terminal I/O and transient streaming deltas out of SQLite; periodically checkpoint streaming text and persist final timeline items.

### Provider implementation strategy

Use a deterministic scripted adapter for host integration tests, then implement Codex end-to-end while exercising Claude and Antigravity in Milestone 1 so contract differences surface early. Each adapter supplies discovery/health, account binding, capability & model/effort catalog, start/resume, send, cancel, answer-request, MCP injection, and normalized events. Sanitize sensitive fields from diagnostic logs and save protocol replay fixtures for tricky orderings.

| Adapter | First evidence to collect in Milestone 1 |
| --- | --- |
| **Codex** | Profile-owned `codex app-server` (JSON-RPC over stdio) under isolated `CODEX_HOME`. Verify `thread/start`, `thread/resume`, `turn/start`, `turn/interrupt`, tool activity, approvals, MCP injection, late completion, and `git` commands inside linked worktrees vs. CoW clones under Seatbelt/sandbox. |
| **Claude** | Probe **direct Rust subprocess control of `claude --input-format stream-json --output-format stream-json --permission-prompt-tool stdio`** first (zero Node.js sidecar bundling). Only introduce a narrow version-pinned Agent SDK helper if a required capability is missing from CLI `stream-json`. Verify streaming, resume, cancellation, permissions/questions, MCP injection, and **two simultaneous `CLAUDE_CONFIG_DIR` subscriptions on macOS Keychain** under current subscription auth rules. |
| **Antigravity** | Probe `agy acp --help` and initialize ACP over stdio. Verify prompt, streamed updates, permission responses, cancel, MCP server injection in `session/new`, session continuity, and `git` inside worktrees vs. CoW clones under `agy acp`'s canonical `realpath()` CWD lock. Verify whether clean per-profile auth/config isolation exists without overriding `HOME`; if not, define explicit single-account fallback UX rather than silently leaking accounts. |
| **OpenCode** | Deferred to Milestone 5 (not needed for daily use). |

### Delivery sequence

- [x] **0. Bootstrap the independent preview.** The staged macOS app opened beside stable and reported the same host ID after quitting and reopening. Host integration tests, the NSH retry test, and disposable install, upgrade, and removal checks passed on macOS. Linux host CI is configured. Linux desktop packaging still needs a smoke test.

- [x] **1. Upgrade IPC to gRPC and prove boundaries (macOS-first).**
  - Upgraded Milestone 0's bootstrap IPC to **gRPC (`tonic` + `prost` + `protox`)** over the existing private UDS while preserving `Paths`, singleton lock, `status --json`, `stop`, `connect_or_start`, and all coexistence tests.
  - Proved real turns, permissions/questions, cancellation, MCP injection, and two-profile account separation for **Codex** (`codex app-server` v2; requires `excludeTmpdirEnvVar: true` & `excludeSlashTmp: true` in `WorkspaceWriteSandboxPolicy`), **Claude** (direct Rust `stream-json` + `--permission-prompt-tool stdio` without a Node.js sidecar; macOS Keychain hashes per `CLAUDE_CONFIG_DIR`), and **Antigravity** (`agy acp --stdio` with nested `session/request_permission` `outcome`; auth binds per `(HOME, --app-data-dir)`, requiring explicit single-account fallback UX when sharing default `~/.gemini/antigravity-cli`). Saved sanitized fixtures under `crates/host/tests/fixtures/providers/` and findings in `docs/milestone-1-findings.md`.
  - Benchmarked linked Git worktrees vs. APFS CoW clones across a 3-repo fixture (163 ms vs. 288 ms median) under all three providers' sandboxes and locked **`CopyOnWriteCloneStrategy` (`cow_clone`)** as `DEFAULT_CHECKOUT_STRATEGY_ID` in `crates/host/src/checkouts.rs`.
  - Delivered the **macOS NSH vertical spike** (`desktop/`): custom `GhosttyEmulator` + `GhosttyTerminal` (`libghostty-vt` driven by gRPC bidirectional `AttachTerminal`), `DiffView` line-range selection annotations, sandboxed `<iframe sandbox="allow-scripts">` HTML selection bridge (without `allow-same-origin`), global `Cmd+J` modal focus routing across all 5 panes, and reconnect/approval restore.

- [ ] **2. Deliver one end-to-end multi-repo task with Codex.**
  - Wire Profiles (with `GH_CONFIG_DIR` / GitHub identity), Workspaces (3–10 repos), staleness-aware Repository Index, Launch Context Materializer, and the **embedded local MCP server**.
  - Add the data directory chooser and archive/delete checkout cleanup.
  - Implement discovery chat, promotion with selected repos + fresh base refs + retryable checkout setup, per-turn hidden-ref checkpoints, parent + read-only-by-default anchored reply threads with auto-drafted editable outcomes, single-writer queueing, NSH `Editor` & `DiffView` grouped diffs, and task-aware `libghostty-vt` terminals.
  - Validate with a 3-repo workspace where Task A modifies 2 repos (plus adds a 3rd repo lazily) and Task B concurrently modifies an overlapping repo.

- [ ] **3. Reach macOS daily use.**
  - Complete **Codex**, **Claude**, and **Antigravity** adapters with capability-aware model/effort/permission controls.
  - Add workspace task & artifact discovery, Markdown and sandboxed HTML artifacts with text/element selection anchored threads (and optional offline local asset bundle), rich chat (`TextView`, images, tables, Mermaid, inline workspace/artifact/file links), task PR linking with GitHub check status, and the **Inbox** (run completion, pending approvals/questions, desktop notifications).
  - Measure and verify responsiveness budgets on macOS and complete real multi-repo tasks under both work and personal subscriptions across all three providers.

- [ ] **4. Complete the wider product and Linux desktop.**
  - Deliver workspace **GitHub PR Review** (filters by author/participating/state, watched PR polling & inbox notifications, GitHub comments, posting comments, approving PRs, and `DiffView` code-block anchored agent threads using the profile's GitHub identity).
  - Deliver dedicated **General Chats** (profile-scoped, scratch directory), **Global Wiki** (host Markdown files + SQLite FTS5 + MCP read/write + chat references), visible **Tools** destination (JSON formatter, Diff Checker, Base64), and per-instance subscription usage tracking where exposed.
  - Complete Linux desktop packaging and smoke test (GTK4 / WebKitGTK + `libghostty` surface + focus); defer Windows packaging until after Linux stabilizes.

- [ ] **5. Extend orchestration and remote workspaces.**
  - Add same-thread provider switching with bounded, role-attributed history handoffs (and returning-provider resume/delta where supported), preserving transcript attribution.
  - Add **OpenCode** through the shared adapter contract.
  - Expose explicit cross-provider delegation over the existing local MCP server (scoped assignment, child lineage, durable completion wake).
  - Add **remote `devcroft-next-host`** support over SSH forwarding / TLS with authentication, disconnect/reconnect recovery, and client-bridged access to the primary local Wiki.

## Acceptance criteria

- **Coexistence:** Stable `Devcroft` and `Devcroft Next` run simultaneously from distinct bundles, roots, locks, and sockets. Installing, upgrading, restarting, or uninstalling Next leaves stable bundles, CLI, data, and active sessions byte-for-byte intact.
- A **custom data directory** chosen in Settings opens after restart. The desktop and host CLI resolve the same store, and new workspace and task clones land below it. An environment override takes precedence. Path validation rejects directories overlapping the stable store.
- **gRPC & reconnect:** Closing the desktop during a live turn and reopening reconnects to the same host, restores the completed result or identical pending approval, and streams terminal output without blocking chat or approvals. Restarting the host during an uncertain provider start never auto-replays a write turn twice.
- **NSH spike & responsiveness:** The macOS preview hits the scrolling, typing, terminal echo, and cached-task budgets on a recorded reference machine, keeps keyboard focus reliable across `TextView`, `Editor`, `DiffView`, `libghostty` terminal, and sandboxed `WebView`, and preserves scroll/selection during streaming.
- **Multi-repo workflow (3–10 repos):** Discovery reads across all workspace repos without mutating them. Promotion preserves the conversation once, checks out only selected repos against fresh base refs, supports adding another repo later, and recovers cleanly from partial setup failure.
- **Isolation & parallel tasks:** Two concurrent tasks touching an overlapping repository keep separate checkouts, terminals, grouped diffs, and per-turn checkpoint diffs. Discovery clones and untouched workspace repos stay clean; agent attempts to write outside the task checkout (including symlinks) fail.
- The **checkout lifecycle** keeps clones when a task is marked done. Archive and delete remove only that task's clones after showing any local-only work that would be discarded. After archive, the conversation and links to artifacts and PRs remain accessible. Cleanup resumes safely after an interrupted removal.
- **Anchored threads & writer slot:** Read-only reply threads run while the parent writes. Elevating a reply thread to write-capable acquires/queues on the task writer slot cleanly across reconnects. Resolving a reply pre-fills an editable outcome that delivers once to the parent's next turn with a source link.
- **Providers & profiles:** Codex, Claude, and Antigravity complete real tasks through the same UI under distinct Work and Personal profiles (including separate GitHub identities for PRs). Unsupported controls reflect negotiated capabilities honestly.
- **Artifacts & PR review:** Find an artifact from its producing task, consuming task, and workspace; anchor a discussion to a passage or interactive HTML element and jump back to it. View linked PR checks across multiple repos; in Milestone 4, filter PRs, comment, approve on GitHub, discuss selected diff lines with an agent, and receive watched-PR inbox updates.

## Verification commands

**Milestone 0 commands (already wired in `devcroft-next` — must remain green across the Milestone 1 gRPC upgrade):**

| Command | What a passing result demonstrates |
| --- | --- |
| `cargo fmt --all -- --check` and `cargo test --workspace --locked` | Preview path resolution, gRPC round-trip, streaming, and host identity tests pass using temporary directories. |
| `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` | TSX type-checks against `devcroft-next/native` and handles connection success, version mismatch, and retry. |
| `mise run dev` + `cargo run --locked -p devcroft-next-host -- status --json` | Launches the NSH desktop and matching debug host; second shell probes the same `host_id` without spawning a second host. |
| `mise run package-preview` | Stages a self-contained `Devcroft Next.app` with bundled `devcroft-next-host`, valid bundle ID (`com.devcroft.desktop.next`), and ad-hoc signature; runs with build tools off PATH. |
| `mise run test-coexistence` | Verifies install, upgrade, restart, uninstall, sentinel stable digests, overlapping root rejection, long socket paths, and concurrent launch. |

**Added from Milestone 1 onward:**

- **gRPC & scripted provider integration suite:** Exercise unary RPCs, `SubscribeEvents` cursor replay + resnapshot, bidirectional `TerminalAttach` raw-byte streaming, command-ID idempotency, out-of-order replies, cancellation, version mismatch, and killing the scripted provider between dispatch and acknowledgment (verifying one user message, expected attempt status, and single writer).
- **Checkout & sandbox fixture:** Seed a disposable 3-repo workspace (`api`, `client`, `shared`). Start Task A selecting `api` + `client` (inject a failure on `client`, retry, then lazily add `shared`) and Task B selecting `api`. Verify `git status --porcelain=v1 --untracked-files=all`, base commits, hidden checkpoint refs, and that provider write attempts into `shared` (before adding) or discovery clones fail.
- For the **checkout cleanup and custom data directory fixture**, use a temporary selected data root, restart, and verify that both clients see the same paths and host identity. Test environment override precedence and stable-root rejection. Mark a task done, then archive it and verify that only its clones are removed and the task record remains readable. Test cancellation with local-only work, a concurrent launch during cleanup, interrupted cleanup and retry, and deletion of a second task.
- **Live provider & GitHub smoke runs:** Run authenticated macOS smoke tests for Codex, Claude (two `CLAUDE_CONFIG_DIR` profiles), Antigravity (`agy acp`), and GitHub PR read/comment/approval against a dedicated test PR.

## Risks / open questions

- **NSH custom terminal & WebView focus:** NSH's built-in `Editor`/`DiffView`/`TextView` eliminate most component risk, leaving `libghostty-vt` inside `gpu_surface`, sandboxed `WebView` selection bridging, and `Cmd+J` global focus routing as the primary UI unknowns. Validate all three in Milestone 1 before building full screens.
- **Checkout strategy under provider sandboxes:** Linked worktrees share `.git` outside `<task-root>`, which can conflict with `agy acp`'s canonical CWD lock and tight OS sandboxes. Milestone 1 will measure linked worktrees vs. APFS CoW / reference clones under real provider `git` operations and lock the winner.
- **Claude & Antigravity account isolation:** Verify macOS Keychain behavior and current subscription auth policy for two simultaneous `CLAUDE_CONFIG_DIR` profiles under `claude --output-format stream-json`, and confirm whether `agy acp` exposes a supported per-profile auth override without altering `HOME`.
- **Host lifetime & background polling:** Start with explicit `devcroft-next-host stop` and keep the host running after desktop quit. Tune idle behavior and watched-PR polling intervals once daily usage gives signal.
- **Remote Wiki bridging (Milestone 5):** Local host owns the personal Wiki and General Chats; when remote hosts land, design a clean MCP/client bridge so remote agents can query/update the user's primary Wiki without syncing copies onto every remote machine.
