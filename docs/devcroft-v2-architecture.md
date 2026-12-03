# Devcroft Next Backend Architecture

This document defines the backend architecture for **Devcroft Next**. It complements the UX specification ([devcroft-ux.md](devcroft-ux.md)), the workspace threading and execution model ([threading-model.md](threading-model.md)), the desktop UI spec ([threading-ui.md](threading-ui.md)), the Milestone 1 empirical findings ([milestone-1-findings.md](milestone-1-findings.md)), and the [Devcroft delivery plan](devcroft:artifact/art-tjvvrxgr).

---

## 1. Architectural Overview

Devcroft Next uses a **self-contained Host (Environment) architecture**: one local Rust daemon (`devcroft-next-host`) per execution machine, exposing typed **gRPC (`tonic` + `prost` + `protox`)** services over a private Unix domain socket locally—and over SSH/Tailscale/TLS when connecting to future remote hosts—paired with a native **NSH** desktop client (`desktop/`).

- **Local default (one clean daemon, zero distributed ceremony):** `devcroft-next-host serve` runs as a single local daemon behind one private Unix domain socket, organizing domains behind clean internal Rust modules and strictly separated SQLite stores (`host.db`, per-workspace `<ws>/workspace.db`, and a Git-backed plain-Markdown Wiki with derived FTS5 index `.devcroft-wiki.db`).
- **Remote-ready without premature microservices:** Because the desktop client speaks strictly over typed gRPC (never touching workspace files directly via `std::fs`) and every workspace is self-contained on disk, adding remote workspaces later simply means running `devcroft-next-host serve` on a remote Linux machine or container and pointing the desktop's existing `crates/client` at an additional host endpoint—no separate `main-service` control plane, cross-host attention-cursor replication, or distributed workspace cache required today.

```mermaid
flowchart TB
    subgraph Client["NSH Desktop Client (desktop/)"]
        TSX["TSX Screens (TextView, Editor, DiffView, WebView, Wiki)"]
        Bridge["Rust Bridge (desktop/src/: crates/client + local libghostty-vt)"]
        TSX <--> Bridge
    end

    subgraph LocalHost["Local Host Daemon: devcroft-next-host serve (1 process · 1 private UDS)"]
        GRPC["gRPC Server (Host, Profile, Inbox, Workspace, Thread, Terminal, Content, Wiki)"]
        Core["Internal Modules: profiles · workspaces · checkouts · orchestrator · mcp · terminals · artifacts · prs · wiki · inbox"]
        Runtime["crates/agent-runtime (Codex · Claude · Antigravity · Scripted)"]
        HostDB["host.db\n(Profiles, General Chats, Inbox, Settings)"]
        WsDB["<ws>/workspace.db per workspace\n(Tasks, Threads, Locks, Checkpoints, Artifacts, PRs)"]
        WikiStore["wiki/ (.git + entries/*.md)\n+ derived .devcroft-wiki.db (FTS5)"]

        GRPC --> Core
        Core --> Runtime
        Core --> HostDB
        Core --> WsDB
        Core --> WikiStore
        Runtime -. "Embedded local MCP" .-> Core
    end

    RemoteHost["(Future) Remote Host: devcroft-next-host serve\n(Same binary, same gRPC contracts, machine-local credentials)\n<ws>/workspace.db per workspace"]

    Bridge -->|"Typed gRPC + PTY streams (UDS)"| GRPC
    Bridge -. "(Future) Direct gRPC + PTY streams\n(SSH / Tailscale / mTLS)" .-> RemoteHost
```

---

## 2. Key Architectural Decisions

### 2.1 Self-Contained Host (Environment) Over Premature Microservices
Remote workspaces and remote Wiki are future capabilities, not Milestone 2 requirements. Instead of splitting the local daemon into separate networked `main-service`, `workspace-service`, and `wiki-service` control planes with discovery directories, distributed caches, and cross-host attention-cursor replication:
- **Every execution machine runs one self-contained `devcroft-next-host`.** It owns its local workspaces, provider processes, PTYs, credentials, and SQLite databases.
- **The desktop client is the natural multi-host UI aggregator.** Locally it connects to 1 UDS channel; in the future it connects to `1 local + N remote` hosts using the exact same `crates/client` gRPC client and merges workspaces, agent activity, and global notifications in its client projection.
- **No circular cross-service dependencies.** Provider launch config, profiles, workspace orchestration, embedded MCP, and Wiki all live behind clean Rust module traits in-process locally, while every client boundary remains pure protobuf/gRPC.

### 2.2 Per-Workspace SQLite (`<ws>/workspace.db`)
Keeping one isolated `workspace.db` per workspace directory delivers real local benefits today *and* clean portability tomorrow:
- Zero cross-workspace SQLite write-lock contention when running parallel tasks across workspaces.
- Clean deletion (`DeleteWorkspace` closes active handles and its DB connection, then removes `<data-root>/workspaces/<workspace-id>/` via a resumable cleanup marker with no shared-table scrubbing).
- A workspace directory is completely self-contained and relocatable (repos, tasks, artifacts, instructions, skills, and DB storing workspace-relative paths).

### 2.3 Git-Backed Plain Markdown Wiki + Derived FTS5 Index
- Wiki entries live as plain Markdown files and assets under `<data-root>/wiki/entries/` inside a local Git repository (`<data-root>/wiki/.git`).
- All Wiki mutations (`UpsertEntry`, `DeleteEntry`, `RevertEntry`) serialize under a host-level `wiki_write_lock` and create a **target-only Git commit** using a temporary `GIT_INDEX_FILE` initialized from `HEAD` (or `git commit --only -- entries/<path>`) so any already-staged external files in the user's Git index are never swept into a Devcroft commit. Each commit carries author attribution (human vs. external vs. agent/provider/task/conversation) plus a `Devcroft-Command-Id: <command_id>` trailer so crash retries deduplicate cleanly against Git history before catching up the derived `.devcroft-wiki.db` index.
- Human UI saves compare the entry's **on-disk content hash (`expected_content_sha256`)** so neither a concurrent agent edit nor an uncommitted external editor save can be silently overwritten. When an agent targets a file that has uncommitted external edits on disk, the host first snapshots the external edit as an attributed `author: external` commit before applying the agent's update.
- A derived local SQLite FTS5 database (`<data-root>/wiki/.devcroft-wiki.db`, gitignored) indexes titles, content, tags, and backlinks for fast full-text search and can be rebuilt from `entries/` at any time.
- External editors (Zed, Obsidian) work seamlessly on the same Markdown files, and future remote machines can either Git-sync the Wiki repository (instant offline-first reads/writes everywhere) or call a reachable `WikiService` gRPC endpoint.

### 2.4 Host-Owned PTYs + Local `libghostty-vt` Rendering
- The host owns OS PTY processes plus a host-side `libghostty-vt` emulator so reconnecting clients immediately receive an accurate screen + scrollback snapshot.
- Raw PTY bytes stream over bidirectional gRPC (`AttachTerminal`), and `desktop/src/` runs `libghostty-vt` locally into an NSH `gpu_surface`—keeping scrollback, selection, cursor blink, and IME latency zero-hop locally and smooth over future remote SSH connections.

### 2.5 Clean-Materialized Isolated Task Workspaces (`cow_clone`)
- Each Task materializes an isolated workspace view at `<task-root>/repos/` containing all workspace repositories at their exact relative paths (`api/`, `web/`, etc.).
- Task threads share full read access across `<task-root>/repos/` while writes are confined to each attempt's locked repo(s) (using `cwd = <task-root>/repos/<first-locked-repo>` + `DEVCROFT_TASK_ROOT=<task-root>/repos` on Codex when writing a strict subset so Seatbelt enforces exact write boundaries; see [threading-model.md](threading-model.md#41-per-conversation-serialization-write-locking-and-provider-enforcement)). Parallel tasks never collide, and Workspace Chat branch switches in `<workspace>/repos/` never disturb active tasks.
- Self-contained `.git` directories inside each task repo satisfy macOS Seatbelt and Antigravity's canonical CWD constraints ([milestone-1-findings.md](milestone-1-findings.md)). While the Milestone 1 APFS baseline (288 ms across 3 small repos) copied the full discovery tree and cleaned it, the Milestone 2 target clones `.git` (APFS `clonefile` / Linux reflink / local object hardlinks) and checks out `base_oid` cleanly to avoid walking large ignored directories (`node_modules/`, `target/`); target latency on large-ignored-dir repos and Linux ext4 fallback remains a pending Milestone 2 benchmark.

---

## 3. Component & Crate Layout

```text
devcroft-next/
  Cargo.toml, Cargo.lock
  crates/
    protocol/             # Versioned .proto contracts + tonic-prost-build / protox generated types
    client/               # Paths, coexistence guards, UDS + future TCP/TLS gRPC client, auto-start
    agent-runtime/        # ProviderAdapter trait (Codex, Claude, Antigravity, Scripted),
                          #   credential scrubbing, Launch Context Materializer
    host/                 # Unified `devcroft-next-host` daemon & CLI:
                          #   serve | status --json | stop (future: --listen for remote)
                          #   Internal modules:
                          #     profiles, workspaces, checkouts, orchestrator, mcp,
                          #     terminals, artifacts, pull_requests, wiki, inbox, general_chats
  desktop/                # NSH desktop client (excluded from root Cargo workspace)
    screens/              # TSX screens (Workspaces, Tasks, Threads, Diff, Editor, Artifacts, PRs, Wiki, Tools, Inbox)
    src/                  # Rust bridge embedding crates/client + local libghostty-vt GPU surface
```

Keep wire types in `crates/protocol` free of NSH, GPUI, SQLite, and provider SDK types. TSX screens never open sockets or touch workspace files directly; all state flows through `desktop/src/` and gRPC.

---

## 4. Startup, Lifecycle & Coexistence

1. **Data directory resolution & coexistence:** Honor `DEVCROFT_NEXT_DATA_DIR` > saved user setting (stored in OS config dir outside the data dir) > default (`$HOME/devcroft-next`, avoiding spaces in repo/checkout paths while staying isolated from stable `Devcroft`). Reject any path overlapping stable `Devcroft` (`~/Library/Application Support/devcroft` on macOS, `${XDG_DATA_HOME:-$HOME/.local/share}/devcroft` on Linux, or `DEVCROFT_DATA_DIR`, including symlinks) before creating files.
2. **Single local daemon & private socket:** `devcroft-next-host serve` acquires `<data-root>/host.lock` and listens on `/tmp/devcroft-next-<uid>/<sha256-of-root>.sock` (directory mode `0o700`).
3. **Connect or auto-start:** Launching the desktop connects to or spawns `devcroft-next-host serve` and validates `channel` and `protocol_major` via `HostService.Hello`.
4. **Survive UI exit:** Quitting the desktop leaves `devcroft-next-host` running so active agent runs, terminals, and inbox monitoring survive reconnects. `devcroft-next-host stop` cleanly shuts down the daemon; `status --json` probes without starting.

---

## 5. On-Disk Layout & Data Ownership (Milestone 2–4 Target)

*(Note: The Milestone 1 preview currently opens a single `<data-root>/state.db` in `crates/host/src/store.rs`. Milestone 2 replaces it cleanly with `host.db` and per-workspace `<ws>/workspace.db` below.)*

```text
<data-root>/
  host-id                                    # persistent random host identity
  host.lock                                  # singleton daemon lock
  host.db                                    # profiles, provider_instances, general chat tables,
                                             #   inbox_items, app_settings, command_receipts, stream_events
  general-scratch/<profile-id>/              # profile-isolated working directory for General Chats
  workspaces/
    <workspace-id>/
      workspace.db                           # per-workspace SQLite truth (see threading-model.md §6)
      AGENTS.md                              # workspace-level agent instructions
      skills/                                # workspace-level skills
      artifacts/                             # versioned Markdown / HTML artifact files & assets
      repos/
        <repo>/                              # workspace exploration clones (CWD for workspace_chat & workspace terminals)
      tasks/
        <task-id>/
          repos/
            <repo>/                          # isolated self-contained task checkouts (CWD = tasks/<task-id>/repos)
          review-snapshots/
            <conversation-id>/<repo>/        # disposable CoW snapshots preserving full task repo layout
      pr-checkouts/
        <repo>/<pr-number>/                  # lazily materialized read-only PR head checkouts (pruned on close/merge)
  wiki/
    .git/                                    # local Git repo versioning every human, external & agent wiki edit
    entries/                                 # plain Markdown files & assets
    .devcroft-wiki.db                        # derived SQLite FTS5 search & backlink index (gitignored)

/tmp/devcroft-next-<uid>/                    # mode 0o700, private per-user UDS socket(s)
<short-tmp-root>/devcroft-next-tmp-<uid>/<hex8>  # mode 0o700, short per-attempt scratch TMPDIRs
                                                 #   (/private/tmp on macOS, /tmp on Linux)
```

### Database Breakdown & Cross-DB Recovery
- **`host.db`:** `profiles`, `provider_instances`, `general_conversations`, `general_timeline_items`, `general_work_requests`, `general_attempts`, `general_native_sessions`, `general_runtime_requests`, `inbox_items`, `app_settings`, `command_receipts`, `stream_events`. Never stores raw secrets or OAuth tokens (stores account home references like `CODEX_HOME`, `CLAUDE_CONFIG_DIR`, `GH_CONFIG_DIR`).
- **`<workspace-id>/workspace.db`:** Fresh relational schema defined in [threading-model.md](threading-model.md#62-fresh-schema-workspacedb) — `workspace_meta`, `workspace_repos`, `workspace_chat_repo_refs`, `tasks`, `task_repos`, `conversations`, `delegations`, `timeline_items`, `work_requests`, `attempts`, `attempt_checkpoints`, `native_sessions`, `runtime_requests`, `artifacts`, `artifact_revisions`, `task_artifacts`, `pull_requests`, `pr_draft_comments`, `command_receipts`, `stream_events`. `ListWorkspaces` discovers workspaces directly by scanning `<data-root>/workspaces/*/workspace.db` (caching open handles in memory, avoiding registry drift with `host.db`).
- **Startup Inbox reconciliation:** Because `inbox_items` lives in `host.db` while approvals/blockers/uncertain attempts live in `<ws>/workspace.db`, host startup scans active workspaces for pending `runtime_requests`, unresolved `delegations(status = 'blocked')`, and `attempts(status = 'uncertain')`, idempotently upserting them into `host.db.inbox_items` keyed by `(workspace_id, source_kind, source_id)` so a crash between the two databases never drops a signal. Agent activity and global notifications use separate snapshots and stream scopes.
- **`wiki/.devcroft-wiki.db`:** Derived `wiki_entries`, `wiki_fts` (FTS5 virtual table), and `wiki_links` rebuilt/caught up incrementally from `wiki/.git` `HEAD` and `wiki/entries/`.

---

## 6. gRPC Service Contracts (`crates/protocol` — Milestone 2–4 Target)

Target wire contracts live in `crates/protocol/proto/devcroft/v1/` (replacing the Milestone 1 preview `GetThread`/`StartRun` contract in `thread.proto` starting in Milestone 2):

| Proto file | Service(s) | Core RPCs & Semantics |
| --- | --- | --- |
| `host.proto` | `HostService`, `ProfileService`, `InboxService` | `Hello(ProtocolVersion) -> HostInfo` (`host_id`, protocol major/channel, checkout strategy), `Health`, `Stop`; Profile & provider-instance CRUD (`ListProfiles`, `UpsertProfile`, `DeleteProfile` — verifies no workspace or general chat still references the profile, rejecting with `FailedPrecondition` otherwise, `GetUsageSummary`); `ListInboxFeed`, `MarkInboxRead`, `SubscribeInboxFeed`, `ListAgentSessions`. |
| `workspace.proto` | `WorkspaceService` | Workspace CRUD (`ListWorkspaces`, `GetWorkspace`, `CreateWorkspace`, `DeleteWorkspace`, `AddWorkspaceRepo`, `RemoveWorkspaceRepo`), `RefreshRepoIndex`, `CreateTask`, `GetTask`, `RetryTaskCheckouts`, `UpdateTaskState`, `ArchiveTask`, `DeleteTask`, `GetTaskDiff` (modes: `against_base` \| `uncommitted` \| `attempt_checkpoint`). |
| `thread.proto` | `ThreadService` | Serves both workspace conversations (`workspace_id` set → `workspace.db`) and `general` chats (`workspace_id` empty + `profile_id` set → `host.db`): `ListConversations`, `GetConversation` (paginated items with anchors, queues/attempts, pending `runtime_requests`, `high_water_seq`), `CreateConversation`, `RenameConversation`, `DeleteGeneralChat`, `EnqueueWork` (`provider_instance_id`, `model`, `effort`, `options_json`, `prompt`, `target_repos`, `anchors`), `CancelAttempt`, `RetryAttempt`, `ResolveUncertainAttempt` (inspect & release retained repo write locks), `StartReview`, `AnswerRequest`, `SubscribeEvents(scope, after_seq) -> stream EventEnvelope` (resnapshot on gap). |
| `terminal.proto` | `TerminalService` | `OpenTerminal` (explicit `scope`: `task_scoped` \| `workspace_root` at `<workspace>/repos`, `workspace_id`, optional `task_id`, optional `repo_name`), `ListTerminals(workspace_id, optional task_id)`, `CloseTerminal`, bidirectional `AttachTerminal(stream TerminalInput) -> stream TerminalOutput` (initial host `libghostty-vt` snapshot + raw PTY bytes + resize/input). |
| `content.proto` | `WorkspaceContentService` | Typed workspace/task file refs: `ReadFile`, `SaveFile` (optimistic revision check; for task-scoped files, serialized under per-repo `checkout_io_lock`, checking `tasks.cleanup_phase == 'active'` and rejecting with `FailedPrecondition` if write-locked by an active attempt); Artifacts CRUD, revisions, links & chunked asset read/write; GitHub PR discovery, comments, pending reviews, agent-drafted comments (using durable `'submitting'` state + GitHub reconciliation before retry), CI checks, and approvals. |
| `wiki.proto` | `WikiService` | `ListEntries`, `GetEntry`, `UpsertEntry` (serialized under `wiki_write_lock` with target-only Git commit via temp index / `--only`, `Devcroft-Command-Id` trailer, and `expected_content_sha256` conflict check for UI edits), `DeleteEntry`, `SearchWiki` (FTS5), `ListEntryHistory`, `DiffEntryVersion`, `RevertEntry`, `SubscribeWikiEvents`. |

Every durable local mutation carries a client-generated `command_id` stored in the owning database's `command_receipts` table inside the same SQLite transaction as the state change and its `stream_events` entry. Mutations with external side effects (GitHub PR submissions, Wiki Git commits) persist recoverable in-flight state or commit trailers and reconcile against external state before retrying. Transient streaming text deltas and raw PTY output never hit SQLite.

---

## 7. Cross-Cutting Execution Patterns

### 7.1 Profiles, Accounts & Launch Context Materializer
- The host provisions a private home for each enabled provider under `<data-root>/profiles/<profile-folder>/<provider-instance-id>/<provider>/`. The folder name comes from the profile name when the folder is first assigned, for example `personal` or `foo-bar`. Renaming a profile keeps its existing folder and account state. Sign-in, model discovery, and agent runs resolve the same managed home. Codex uses file-backed credentials in `.codex`, Claude uses `.claude`, and Antigravity uses `.gemini/antigravity-cli`. GitHub account paths are configured separately.
- Devcroft answers Antigravity ACP permission requests for the tools on the Devcroft MCP bridge registered for that attempt. The host still checks each MCP call against the active attempt and conversation scope. Other Antigravity tools follow the normal approval policy.
- **Sign in** in Profiles & Providers and `/login` in the thread composer open the provider’s native login command in a dedicated PTY. The workspace command selects the thread’s provider and keeps auth interaction out of the conversation.
- Before launching any attempt, the **Launch Context Materializer** in `crates/agent-runtime` scrubs ambient provider credentials and composes Profile + Workspace instructions (`AGENTS.md`), workspace provider-routing defaults, and skills into the active provider's native format without dirtying any Git checkout.

### 7.2 Embedded Local MCP Server (`crates/host/src/mcp.rs`)
The host embeds a local MCP server enforcing attempt-bound fencing (detailed in [threading-model.md](threading-model.md#61-attempt-bound-mcp-fencing)): adapters supporting per-attempt MCP config bind requests directly to `attempt_id` (`caller_attempt_id == active_attempt_id`); for reused long-lived provider sessions, the host drains all in-flight MCP handlers after clean turn settlement before starting the next turn and tears down/recreates the provider process/session on any non-clean termination so a delayed call from Attempt A can never execute during Attempt B.
- **`workspace_chat`:** `query_repo_index`, `refresh_repo_index`, `sync_repo`, `checkout_ref`, `git_status`, `create_artifact`, `update_artifact`, `create_task`, plus Wiki tools.
- **`task_main`:** `query_repo_index`, `acquire_repo_write_lock`, `delegate_child`, `start_review`, `list_child_threads`, `read_child_result`, `create_artifact`, `update_artifact`, plus Wiki tools.
- **`task_child`:** `query_repo_index`, `acquire_repo_write_lock`, `report_progress`, `report_blocker`, `create_artifact`, `update_artifact`, plus Wiki tools.
- **`task_review`:** `read_task_diff`, `create_artifact`, plus Wiki tools.
- **`pr_review`:** `read_pr_diff`, `read_pr_comments`, `draft_pr_comment` (saved locally for user review—never posts to GitHub autonomously), `materialize_pr_checkout`, `create_artifact`, plus Wiki tools.
- **Wiki tools (available to all agents, including `general` chats):** `search_wiki`, `read_wiki_entry`, `upsert_wiki_entry`, `delete_wiki_entry` — writes execute directly without approval prompts and record an attributed target-only Git commit for instant history/undo.

### 7.3 Execution Safety, Sandboxing & Recovery
All workspace execution semantics follow [threading-model.md](threading-model.md) and [milestone-1-findings.md](milestone-1-findings.md):
- **Task-root read access + per-repo write locks + per-conversation serialization:** Task threads read freely across `<task-root>/repos/`, while at most one active attempt runs per conversation and writes are serialized transactionally via `task_repos.write_lock_attempt_id` (enforced by provider `cwd`/`writableRoots` and tool-permission guards, plus `checkout_io_lock` for built-in Editor saves).
- **Unsandboxed General Chats (`SandboxMode::FullHostAccess`):** Exclusively gated to `ConversationKind::General` (workspace, task, review, and `pr_review` threads can never request it) so standalone General Chats can inspect and fix machine-wide issues while keeping profile credential isolation, `ScrubbedEnv`, interactive approvals (`on-request`), attempt-fenced Wiki MCP tools, and `host.db` crash recovery.
- **Confirmed stop & pre-dispatch `before` checkpoints:** Durable `cancelling` with `(process_pid, process_start_ms)`; baseline `refs/devcroft/checkpoints/<attempt-id>/before` + `attempt_checkpoints` row persisted **before** dispatch (or dynamic lock grant) and finalized with `after` (or deleted if no-op) only after confirmed stop; uncertain attempts retain their write lock(s) on restart instead of replaying writes.
- **Short external scratch temp dirs:** Platform-appropriate short private temp directory (`/private/tmp/devcroft-next-tmp-<uid>/<8-hex-id>` on macOS, `/tmp/devcroft-next-tmp-<uid>/<8-hex-id>` on Linux; mode `0o700`) exported via `TMPDIR`/`TMP`/`TEMP` and whitelisted in provider sandbox writable roots (keeping Codex's `excludeTmpdirEnvVar: true` and `excludeSlashTmp: true`).
- **Provider adapters (`crates/agent-runtime`):** Codex (`codex app-server` v2), Claude (direct Rust CLI `stream-json` + `--permission-prompt-tool stdio`, no Node.js sidecar), Antigravity (`agy acp --stdio` with nested permission `outcome`), and `ScriptedProvider` for deterministic integration tests.

### 7.4 Future Remote Workspaces & Remote Wiki (Milestone 5)
When remote execution is prioritized later, the existing architecture extends without core rewrites:
1. Run `devcroft-next-host serve --listen ...` on a remote Linux devbox or container (using machine-local provider and Git credentials—OS keychain secrets never cross the network).
2. Register the remote endpoint in the desktop client (`crates/client` connects over SSH forwarding, Tailscale, or mTLS using the exact same gRPC contracts) and push portable text profile config (`AGENTS.md`, skills, routing defaults) on connect.
3. Sync the Git-backed `wiki/` directory across hosts (offline-first reads/writes everywhere) or point remote hosts at a reachable `WikiService` gRPC endpoint.
