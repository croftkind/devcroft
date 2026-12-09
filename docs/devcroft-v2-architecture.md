# Devcroft Next Backend Architecture

This document covers the host, persistence, and execution invariants. The [Session and Task redesign](session-and-task-redesign.md) specifies their domain model, checkouts, and RPCs. See the [UX specification](devcroft-ux.md) for product behavior.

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
        GRPC["gRPC Server (Host, Profile, Inbox, Workspace, Task, Thread, Terminal, Content, Wiki)"]
        Core["Internal Modules: profiles · workspaces · tasks · checkouts · orchestrator · mcp · terminals · artifacts · prs · wiki · inbox"]
        Runtime["crates/agent-runtime (Codex · Claude · Antigravity · Scripted)"]
        HostDB["host.db\n(Profiles, General Chats, Inbox, Settings)"]
        WsDB["<ws>/workspace.db per workspace\n(Sessions, Tasks, Threads, Locks, Checkpoints, Artifacts, PRs)"]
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
- Zero cross-workspace SQLite write-lock contention when running sessions across workspaces.
- Clean deletion (`DeleteWorkspace` closes active handles and its DB connection, then removes `<data-root>/workspaces/<workspace-id>/` via a resumable cleanup marker with no shared-table scrubbing).
- A workspace directory is completely self-contained and relocatable (repos, sessions, artifacts, instructions, skills, and a database storing workspace-relative paths).

### 2.3 Git-Backed Plain Markdown Wiki + Derived FTS5 Index
- Wiki entries live as plain Markdown files and assets under `<data-root>/wiki/entries/` inside a local Git repository (`<data-root>/wiki/.git`).
- All Wiki mutations (`UpsertEntry`, `DeleteEntry`, `RevertEntry`) serialize under a host-level `wiki_write_lock` and create a **target-only Git commit** using a temporary `GIT_INDEX_FILE` initialized from `HEAD` (or `git commit --only -- entries/<path>`) so any already-staged external files in the user's Git index are never swept into a Devcroft commit. Each commit carries author attribution for human, external, and agent edits plus a `Devcroft-Command-Id: <command_id>` trailer so crash retries deduplicate cleanly against Git history before catching up the derived `.devcroft-wiki.db` index.
- Human UI saves compare the entry's **on-disk content hash (`expected_content_sha256`)** so neither a concurrent agent edit nor an uncommitted external editor save can be silently overwritten. When an agent targets a file that has uncommitted external edits on disk, the host first snapshots the external edit as an attributed `author: external` commit before applying the agent's update.
- A derived local SQLite FTS5 database (`<data-root>/wiki/.devcroft-wiki.db`, gitignored) indexes titles, content, tags, and backlinks for fast full-text search and can be rebuilt from `entries/` at any time.
- External editors (Zed, Obsidian) work seamlessly on the same Markdown files, and future remote machines can either Git-sync the Wiki repository (instant offline-first reads/writes everywhere) or call a reachable `WikiService` gRPC endpoint.

### 2.4 Host-Owned PTYs + Local `libghostty-vt` Rendering
- The host owns OS PTY processes plus a host-side `libghostty-vt` emulator so reconnecting clients immediately receive an accurate screen + scrollback snapshot.
- Raw PTY bytes stream over bidirectional gRPC (`AttachTerminal`), and `desktop/src/` runs `libghostty-vt` locally into an NSH `gpu_surface`—keeping scrollback, selection, cursor blink, and IME latency zero-hop locally and smooth over future remote SSH connections.

### 2.5 Session checkouts

The workspace keeps a clean mirror of each repository. A session materializes its own checkout on demand and keeps a stable working directory for native session reuse. The host coordinates writes between sibling threads in the same session and captures Git checkpoints for turn diffs. Provider approval policies and profile credential isolation govern agent launches. Host-coordinated write locks are advisory for agent processes and external editors.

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
                          #     profiles, workspaces, tasks, checkouts, orchestrator, mcp,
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

## 5. Storage and recovery

- `host.db` owns profiles, provider accounts, general chats, settings, and Inbox entries. It stores references to credential directories. The provider stores own the credentials.
- Each workspace directory owns its `workspace.db`, repositories, session checkouts, artifacts, agent instructions, and skills. The host discovers workspaces by scanning directories for that database. The [workspace SQL schema](../crates/host/migrations/workspace_0001.sql) defines the database and the [session storage layout](session-and-task-redesign.md#on-disk-layout) defines the checkout paths. The redesign starts with fresh workspace databases. The host rejects databases from the previous workspace schema.
- Inbox sources live in workspace databases. On startup the host reconciles pending agent questions and approvals, blocked delegations, and uncertain attempts into `host.db`, keyed by workspace and source so retrying reconciliation cannot create duplicate Inbox items.
- The Wiki owns its Git repository, Markdown entries, and a rebuildable FTS5 index under `<data-root>/wiki/`.

## 6. Client contracts and durable events

The [protobuf files](../crates/protocol/proto/devcroft/v1) define the gRPC boundary. The host owns storage, Git operations, and PTYs. The desktop uses the shared Rust client through its bridge. WorkspaceService manages workspaces and session checkouts. TaskService manages the issue tracker and its links. ThreadService manages conversations and attempts, including profile-scoped General Chats in `host.db`. Content, Terminal, and Wiki each have their own service.

Durable commands with a `command_id` record a receipt and emit a stream event in the same transaction as the state change. GitHub review submission and Wiki mutations reconcile external side effects before retry. The desktop reconnects with a stream cursor and fetches a fresh snapshot if replay has a gap. Transient text deltas and PTY bytes stream separately from durable events.

## 7. Cross-Cutting Execution Patterns

### 7.1 Profiles, Accounts & Launch Context Materializer
- The host provisions a private home for each enabled provider under `<data-root>/profiles/<profile-folder>/<provider-instance-id>/<provider>/`. The folder name comes from the profile name when the folder is first assigned, for example `personal` or `foo-bar`. Renaming a profile keeps its existing folder and account state. Sign-in, model discovery, and agent runs resolve the same managed home. Codex uses file-backed credentials in `.codex`, Claude uses `.claude`, and Antigravity uses `.gemini/antigravity-cli`. GitHub account paths are configured separately.
- Devcroft answers Antigravity ACP permission requests for the tools on the Devcroft MCP bridge registered for that attempt. The host still checks each MCP call against the active attempt and conversation scope. Other Antigravity tools follow the normal approval policy.
- **Sign in** in Profiles & Providers and `/login` in the thread composer open the provider’s native login command in a dedicated PTY. The workspace command selects the thread’s provider and keeps auth interaction out of the conversation.
- Before launching any attempt, the **Launch Context Materializer** in `crates/agent-runtime` scrubs ambient provider credentials and composes Profile + Workspace instructions (`AGENTS.md`), workspace provider-routing defaults, and skills into the active provider's native format without dirtying any Git checkout.

### 7.2 Attempt-bound MCP calls

The host validates both the conversation scope and the calling attempt before executing a tool. For providers that reuse a process and MCP configuration across turns, the host drains in-flight handlers before advancing to the next attempt and recreates the provider process after an uncertain or unclean stop. This prevents delayed calls from a previous turn from running under a new attempt. The [redesign lists tools by thread kind](session-and-task-redesign.md#embedded-mcp-tools-crateshostsrcmcprs).

### 7.3 Execution and recovery

#### Repository writes and checkpoints

- Each conversation runs at most one turn at a time. Within a session, attempts for different repositories can run concurrently. An attempt targeting a busy repository queues, and a mid-turn MCP request to acquire a busy repo lock returns immediately with the holder. A running attempt retains its locks until settlement.
- Repo write admission and built-in Editor saves share the per-checkout mutex. The Editor rejects a save while the repo is write-locked or the session is being cleaned up. The mutex also protects capture of the pre-turn baseline.
- The host records a `before` Git checkpoint and matching database row before dispatch or before granting a mid-turn write lock. It captures staged, unstaged, and untracked changes using a temporary Git index. Once the attempt stops, it records the `after` checkpoint or prunes the baseline if both the tree and HEAD are unchanged. The host settles the attempt and releases its locks in the same database transaction as the checkpoint update.
- Cancellation persists the cancelling state and process identity before sending the native interrupt. Startup reconciles interrupted attempts whose processes are proven stopped. When stop or checkpoint reconciliation cannot be confirmed, the attempt becomes uncertain and retains its locks until explicitly resolved. A retry uses a fresh attempt ID.

#### Child threads and reviews

- A delegation is tied to its exact child work request. User follow-up turns in a child are independent of the delegation. Completion and blockers surface in the parent, and an automatic parent continuation only runs for a successful batch with wake-up enabled and an active session. The wake depth is capped at three.
- A session review uses the full layout of the session's checked-out repositories in a disposable snapshot. For a locked repository it uses the latest completed checkpoint or the base. For an idle repository it pins the current working tree, including manual commits and dirty changes. Follow-up review turns reconstruct the same manifest. Pin refs survive snapshot cleanup until the session is archived or deleted.
- A PR review belongs to the PR and can materialize a separate checkout pinned to the PR head. Agent comments remain local drafts until submission. The host reconciles a draft left in the submitting state against GitHub before retrying and flags drafts pinned to an outdated head.

### 7.4 Future Remote Workspaces & Remote Wiki (Milestone 5)
When remote execution is prioritized later, the existing architecture extends without core rewrites:
1. Run `devcroft-next-host serve --listen ...` on a remote Linux devbox or container (using machine-local provider and Git credentials—OS keychain secrets never cross the network).
2. Register the remote endpoint in the desktop client (`crates/client` connects over SSH forwarding, Tailscale, or mTLS using the exact same gRPC contracts) and push portable text profile config (`AGENTS.md`, skills, routing defaults) on connect.
3. Sync the Git-backed `wiki/` directory across hosts (offline-first reads/writes everywhere) or point remote hosts at a reachable `WikiService` gRPC endpoint.
