# Devcroft Next Backend Architecture

This document defines the service-oriented backend architecture for **Devcroft Next**. It complements the UX specification ([devcroft-ux.md](devcroft-ux.md)), the workspace threading and execution model ([threading-model.md](threading-model.md)), the UI spec ([threading-ui.md](threading-ui.md)), the Milestone 1 empirical findings ([milestone-1-findings.md](milestone-1-findings.md)), and the delivery plan ([plans/devcroft-v2.md](../plans/devcroft-v2.md)).

---

## 1. Architectural Overview

Devcroft Next uses a **service-oriented backend architecture** built around three strictly separated service crates—**`main-service`**, **`workspace-service`**, and **`wiki-service`**—communicating over **gRPC (`tonic` + `prost` + `protox`)** and packaged as a **single multi-role Rust binary (`devcroft-next-host`)**.

- **Local default (simple single-daemon deployment):** `devcroft-next-host serve` composes `MainService`, local `WorkspaceService`, and (in Milestone 4) local `WikiService` onto **one local process and one private Unix domain socket**, while keeping separate crates, separate gRPC contracts, and separate SQLite databases (`main.db`, `<ws>/workspace.db`, `wiki.db`).
- **Remote / standalone deployment (same binary, same contracts):** Running `devcroft-next-host workspace` on a second machine or inside a container—or `devcroft-next-host wiki` on a reachable host—exposes the exact same gRPC APIs.
- **Discovery + direct channels:** The desktop client (`desktop/src/`) connects to `main-service` for endpoint discovery, Profiles, General Chats, and the unified Inbox, and opens **direct gRPC channels** to each reachable `workspace-service` and `wiki-service` (locally reusing the single UDS; remotely dialing each host directly).

```mermaid
flowchart TB
    subgraph Client["NSH Desktop Client (desktop/)"]
        TSX["TSX Screens (TextView, Editor, DiffView, WebView)"]
        Bridge["Rust Bridge (desktop/src/: crates/client + local libghostty-vt)"]
        TSX <--> Bridge
    end

    subgraph LocalHost["Local Daemon: devcroft-next-host serve (1 process · 1 private UDS)"]
        Main["main-service crate\nmain.db\n(Discovery, Profiles, General Chats, Inbox)"]
        LocalWS["workspace-service crate\n<ws>/workspace.db per workspace\n(Tasks, Conversations, CoW Checkouts, MCP, PTY)"]
        LocalWiki["wiki-service crate (M4)\nwiki.db (FTS5) + Markdown"]
        LocalWS -->|"SubscribeAttention\n(per-workspace cursors)"| Main
        LocalWS -->|"Embedded MCP → WikiServiceClient"| LocalWiki
    end

    RemoteWS["Remote: devcroft-next-host workspace\n(Multi-ws host OR --single-workspace container)\n<ws>/workspace.db per workspace"]
    RemoteWiki["Optional Hosted: devcroft-next-host wiki\n(Reachable from desktop & remote hosts)\nwiki.db (FTS5) + Markdown"]

    Bridge -->|"1. Discovery, Profiles, General Chats, Inbox\n2. Direct local Workspace & Wiki RPCs (same UDS)"| LocalHost
    Bridge -->|"Direct Workspace RPCs & PTY streams\n(SSH forward / Tailscale / mTLS)"| RemoteWS
    Bridge -. "Direct Wiki RPCs (if hosted remotely)" .-> RemoteWiki

    RemoteWS -->|"SubscribeAttention\n(per-workspace cursors + dedup)"| Main
    RemoteWS -. "Embedded MCP → per-host workspace_wiki_endpoint\n(returns wiki_unavailable if unreachable)" .-> RemoteWiki
```

---

## 2. Why We Chose This Architecture

This design balances **future extensibility** (remote workspaces, remote wiki, additional providers and adopters) with the repository's core rule of **simplicity for a local-first tool** ([AGENTS.md](../AGENTS.md)):

### 2.1 Explicit Service Boundaries (`main-service`, `workspace-service`, `wiki-service`)
- **True location transparency:** Neither the desktop UI nor workspace orchestration cares whether a `workspace-service` or `wiki-service` runs on `localhost` over a Unix domain socket or on a remote Linux workstation / cloud container over SSH or TLS. Both speak the exact same protobuf contracts.
- **Clean remote Wiki model:** Making `wiki-service` an independent gRPC service avoids baking wiki state into the workspace database or inventing ad-hoc desktop-proxy hacks. Any `workspace-service` with a reachable `workspace_wiki_endpoint` queries `wiki-service` via `WikiServiceClient`; if the Wiki is local-only and the laptop is offline, the Wiki MCP tool degrades cleanly (`wiki_unavailable`) without disrupting workspace execution.
- **Independent storage ownership:** Each service crate owns its own SQLite database(s). No service can reach into another service's tables.

### 2.2 One `workspace-service` per Execution Host + Per-Workspace `workspace.db`
We evaluated **1 OS process per workspace** vs. **1 `workspace-service` per execution host** (serving `1..N` workspaces, each with its own `<workspace-dir>/workspace.db`) and chose **1 per execution host with per-workspace SQLite**:

- **Simpler multi-workspace remote machines:** A remote Linux dev box or Mac Mini hosting 5 workspaces needs only **one endpoint / one SSH route**. Listing, creating, and deleting workspaces on that machine are standard gRPC calls (`ListWorkspaces`, `CreateWorkspace`, `DeleteWorkspace`) rather than ad-hoc SSH bootstrap scripts managing N ports/tunnels.
- **Single-workspace containers work natively:** An ephemeral Docker container, devcontainer, or cloud sandbox is simply an execution host with `N = 1` workspace (`devcroft-next-host workspace --single-workspace /work`) speaking the exact same gRPC API.
- **Per-workspace isolation without N daemons:** Because every workspace owns its own `<workspace-dir>/workspace.db` (and agent CLIs, `git`, and PTY shells already run in separate OS child processes), workspaces have zero cross-workspace SQLite write-lock contention, can be moved cleanly on disk, and **deleting/removing a workspace** simply closes its DB handle, stops active runs/terminals, and deletes its directory with no shared-DB cleanup.

### 2.3 Direct UI Communication + `main-service` Discovery
Instead of proxying every request through `main-service`:
- **`main-service` acts as the discovery directory & local control plane**, returning reachable `workspace-service` endpoints and `client_wiki_endpoint` (and streaming topology updates).
- **`desktop/src/` opens direct gRPC channels** to each active `workspace-service` and to `wiki-service` (sharing one UDS channel for co-hosted local services, and opening dedicated channels for remote hosts).
- **Why:** Eliminates proxy boilerplate across dozens of RPCs and avoids an extra hop on latency-sensitive bidirectional streams (`AttachTerminal` raw PTY bytes, streaming text deltas, large diffs). Meanwhile, `main-service` maintains **one lightweight attention stream per workspace host** so the unified Inbox and OS notifications keep working even when the UI is closed.

### 2.4 Single Multi-Role Binary, Co-Hosted Locally by Default
We separate the services into distinct Rust crates (`main-service`, `workspace-service`, `wiki-service`, plus shared `protocol`, `client`, `agent-runtime`) and compile them into a **single multi-role executable (`devcroft-next-host`)**:
- **Simplest default local installation:** `devcroft-next-host serve` mounts `MainService`, local `WorkspaceService`, and (in Milestone 4) local `WikiService` on **one tonic `Server` and one private UDS** (extending how [crates/host/src/server.rs](../crates/host/src/server.rs) already composes multiple gRPC services). That eliminates local child-process supervision, multi-lock/multi-socket races, and orphaned local daemons on `stop` or crash.
- **Compile-time microservice boundaries preserved:** Because each service lives in its own crate with its own DB and `.proto` contract, `main-service` literally cannot touch `workspace.db`.
- **Zero-rewrite remote & split-process deployment:** Running `devcroft-next-host workspace` or `devcroft-next-host wiki` standalone on a remote Linux machine/container—or even splitting local processes later if independent restart of `main-service` without dropping local terminals becomes a real requirement—requires **zero** protocol or storage changes.
- **Single-user / independent-installation scope:** This architecture scales cleanly to many independent single-user installations and personal remote machines. If a shared multi-tenant hosted service is ever desired later, workspace ownership, identity, and multi-user authorization boundaries should be revisited explicitly before exposing shared infrastructure.

---

## 3. Service Responsibilities

| Component | Deployment | State Owned | Core Responsibilities |
| --- | --- | --- | --- |
| **NSH Desktop (`desktop/`)** | Local user GUI | Transient UI projections, local `libghostty-vt` render state, window prefs | TSX views (`TextView`, `Editor`, `DiffView`, `WebView`, `GhosttyTerminal`). `desktop/src/` embeds `crates/client`, discovers endpoints from `main-service`, and holds direct gRPC channels to local and remote endpoints. |
| **`main-service`** (co-hosted in `devcroft-next-host serve`; optional standalone `main`) | Always local to the UI host | `<data-root>/main.db` | Service discovery directory (local + remote `workspace-service` endpoints, `client_wiki_endpoint`, and per-host `workspace_wiki_endpoint` config); **Profiles** (names, instructions, skills, local account refs, routing rules); **General Chats** (profile-scoped scratch dir); unified **Inbox** & OS notifications (aggregating `SubscribeAttention` across hosts with per-workspace cursors & deduplication); global settings & data-root selection. |
| **`workspace-service`** (co-hosted locally in `serve`; standalone `devcroft-next-host workspace` on remote hosts/containers) | 1 per execution host (local Mac, remote SSH/TLS machine, or `--single-workspace` container) | `<ws-dir>/workspace.db` per workspace + clones, checkouts, checkpoints, artifacts | Workspace lifecycle (`List`/`Create`/`Get`/`Delete`), Repository Index, Task & `TaskRepo` orchestration, revisioned Task Brief (CAS), per-checkout queues/reservations & human takeover, `cow_clone` CoW checkouts & disposable review snapshots, attempt-keyed Git checkpoints, provider execution (`agent-runtime`), embedded conversation/attempt-scoped MCP server, PTY + host-side `libghostty-vt` terminal sessions, workspace Artifacts, GitHub PR discovery/review, and `SubscribeAttention`. |
| **`wiki-service`** (co-hosted locally in `serve` in M4; standalone `devcroft-next-host wiki` when hosted independently) | Local or remote instance | `<wiki-dir>/wiki.db` (FTS5) + plain Markdown files & assets | Global personal knowledge base: Markdown CRUD, full-text search (FTS5), link/backlink indexing, change notifications. Consumed directly by the UI and by any `workspace-service` with a reachable `workspace_wiki_endpoint`. |
| **`agent-runtime`** (shared library crate) | Linked into `main-service` & `workspace-service` | None (stateless library) | Unified `ProviderAdapter` trait and implementations (**Codex** `app-server` v2, **Claude** direct CLI `stream-json`, **Antigravity** `agy acp --stdio`, **ScriptedProvider**, future **OpenCode**), credential scrubbing, and the **Launch Context Materializer** (composing Profile + Workspace `AGENTS.md` and skills without dirtying Git checkouts). |

---

## 4. Service Discovery, Lifecycle & Transport

### 4.1 Local Startup & Coexistence
1. All local paths honor the coexistence contract from [plans/devcroft-v2.md](../plans/devcroft-v2.md#coexistence-contract-running-both-versions): `DEVCROFT_NEXT_DATA_DIR` > saved user setting > platform default (`~/Library/Application Support/devcroft-next` on macOS, `${XDG_DATA_HOME:-$HOME/.local/share}/devcroft-next` on Linux), rejecting any root overlapping stable `Devcroft`.
2. In default local mode (`devcroft-next-host serve`), **one** singleton lock (`<data-root>/host.lock`) and **one** private per-user Unix domain socket (`/tmp/devcroft-next-<uid>/<sha256-of-root>.sock`, directory mode `0o700`) serve `HostService`, `MainService`, local `WorkspaceService`/`ThreadService`/`TerminalService`/`WorkspaceContentService`, and (in Milestone 4) local `WikiService`.
3. Launching the desktop connects to or auto-starts `devcroft-next-host serve` and validates `channel` and `protocol_major` via `HostService.Hello`.
4. Quitting the desktop leaves the daemon running so active agent runs, terminals, and checkout takeovers survive reconnects. Running `devcroft-next-host stop` cleanly shuts down the local daemon.
5. Standalone remote (or optional split-process) deployments run `devcroft-next-host workspace` or `devcroft-next-host wiki` with their own data root, lock file, and listen address (UDS or TCP/TLS).

### 4.2 Discovery Flow & Separate Client vs. Workspace Wiki Endpoints
1. On startup, `desktop/src/` connects to local `main-service` over UDS and calls `GetServiceDirectory` (and subscribes via `SubscribeServiceDirectory`).
2. `main-service` returns:
   - `workspace_hosts[]`: `{ host_id, label, transport (uds | tcp_tls | ssh_tunnel), address, status, is_local }` (always includes the local host pointing to the local UDS, plus any registered remote `workspace-service` hosts)
   - `client_wiki_endpoint`: `{ endpoint_id, transport, address, status, is_local }` — the address usable **from the desktop UI** (locally the same UDS, or a remote/forwarded endpoint).
3. `desktop/src/` opens and caches direct gRPC `Channel`s by transport address (reusing one HTTP/2 UDS channel for co-hosted local services, and opening independent channels per remote host/service).
4. **Execution-host Wiki reachability (`workspace_wiki_endpoint`):** Because an endpoint reachable from the desktop (such as a local UDS or the near end of an SSH forward) is **not** automatically reachable from a remote machine, each `workspace-service` host is configured with its own optional **`workspace_wiki_endpoint`** (address + credentials usable *from* that execution machine—e.g., local UDS for the local host, a reachable hosted `wiki-service` URL/mTLS endpoint for remote hosts, or unset if Wiki is local-only).

### 4.3 Remote Transport & Early Boundary Validation
- **Milestone 2 Slice 1 boundary probe:** Immediately after the local single-repo Codex slice works, validate `devcroft-next-host workspace` running on a second machine with machine-local credentials over a single manually configured `ssh -L` tunnel—disconnecting the desktop mid-attempt and verifying clean reconnect, direct channel routing (no accidental local `std::fs` leaks), single deduplicated Inbox item, and deleted-workspace reconciliation before building Milestones 3–4 on top of the contracts.
- **Milestone 5 full remote support:** Add polished remote-host registration, SSH/Tailscale/mTLS transport management, and remote `wiki-service` configuration in `main-service` using the already-proven contracts.

---

## 5. Data Ownership & On-Disk Layout

Each service crate owns isolated state on disk—never sharing a SQLite file across services or across workspaces:

```text
<data-root>/
  host-id                                    # persistent random local host identity
  host.lock                                  # singleton lock for local daemon (standalone roles use role-specific locks)
  main.db                                    # owned exclusively by main-service
  workspaces/
    <workspace-id>/
      workspace.db                           # owned exclusively by workspace-service
      AGENTS.md                              # workspace-level agent instructions
      skills/                                # workspace-level skills
      artifacts/                             # versioned Markdown / HTML artifact assets
      repos/
        <repo>/                              # workspace exploration clones (CWD for workspace_chat)
      tasks/
        <task-id>/
          repos/
            <repo>/                          # self-contained APFS/reflink CoW task checkouts
          review-snapshots/
            <conversation-id>/<repo>/        # disposable CoW snapshots for independent reviews
  wiki/                                      # owned exclusively by wiki-service (Milestone 4)
    wiki.db                                  # SQLite FTS5 index & metadata
    entries/                                 # plain Markdown files & assets (human + agent editable)

/tmp/devcroft-next-<uid>/                    # mode 0o700, private per-user UDS socket(s)
/private/tmp/devcroft-next-tmp-<uid>/<hex8>  # mode 0o700, short per-attempt scratch TMPDIRs
```

### Database Scope Breakdown
- **`main.db` (`main-service`):** `profiles`, `provider_instances`, `service_endpoints`, `workspace_registry_cache` (lightweight cached summaries for offline/fast sidebar rendering), `general_chats` + `general_timeline_items`, `inbox_items` (deduplicated by `(host_id, workspace_id, event_id)`), `attention_cursors` (per `(host_id, workspace_id)` last processed attention sequence, updated atomically with `inbox_items`), `command_receipts`, `stream_events`.
- **`<workspace-id>/workspace.db` (`workspace-service`):** Fresh schema from [threading-model.md](threading-model.md#62-fresh-schema-workspacedb) — `workspace_meta`, `workspace_repos`, `workspace_chat_repo_refs`, `tasks`, `task_repos`, `conversations`, `timeline_items`, `task_brief_revisions`, `work_requests`, `attempts`, `attempt_checkpoints`, `native_sessions`, `runtime_requests`, `shared_change_proposals`, `artifacts`, `artifact_revisions`, `task_artifacts`, `pull_requests`, `task_prs`, `command_receipts`, `stream_events`, `pending_effects`.
- **`wiki.db` (`wiki-service`, Milestone 4):** `wiki_entries`, `wiki_fts` (FTS5 virtual table), `wiki_links`, syncing cleanly with plain Markdown files on disk.

### Clean Workspace Removal
Deleting a workspace from a `workspace-service` host:
1. Checks active runs, terminals, and uncommitted/unpushed task work across its checkouts.
2. Cancels/closes active handles and closes the `workspace.db` SQLite connection for that workspace.
3. Removes `<data-root>/workspaces/<workspace-id>/` atomically via a cleanup marker (resumable on crash).
4. Emits a workspace-removed signal (and drops the workspace from the host's live workspace set) so `main-service` clears its cached registry entry, removes its attention cursor, and reconciles stale Inbox items—even if `main-service` was offline at deletion time.

---

## 6. gRPC Service Contracts (`crates/protocol`)

All wire contracts live in `crates/protocol/proto/devcroft/v1/` with zero UI, SQLite, or provider SDK dependencies:

| Proto file | Service(s) | Owner crate | Core RPCs & Semantics |
| --- | --- | --- | --- |
| `host.proto` | `HostService` | Shared across all modes | `Hello(ProtocolVersion) -> HostInfo` (advertised roles, `host_id`, protocol major/channel, checkout strategy), `Health`, `Stop`. |
| `main.proto` | `MainService` | `main-service` | `GetServiceDirectory`, `SubscribeServiceDirectory`, `RegisterRemoteEndpoint`, `RemoveRemoteEndpoint`; Profile & provider-instance CRUD (`ListProfiles`, `UpsertProfile`, `ResolveProfileLaunchConfig`); `GeneralChat` RPCs (Milestone 4); `ListInbox`, `MarkInboxRead`, `SubscribeInbox`. |
| `workspace.proto` | `WorkspaceService` | `workspace-service` | Workspace CRUD (`ListWorkspaces`, `GetWorkspace`, `CreateWorkspace`, `DeleteWorkspace`), `RefreshRepoIndex`, `CreateTask`, `GetTask`, `AddTaskRepo`, `TakeOverCheckout`, `ReturnCheckout`, `ArchiveTask`, `DeleteTask`, `GetTaskDiff`, `SubscribeAttention(map<string, int64> workspace_after_seq) -> stream AttentionMessage` (initial workspace-list reconciliation + per-workspace sequenced `AttentionEvent`s with stable `(host_id, workspace_id, event_id)` + `WorkspaceRemoved`). |
| `thread.proto` | `ThreadService` | `workspace-service` | `GetConversation` (paginated items, queues/attempts, pending requests, `seq`), `GetBrief`, `UpdateBrief` (`expected_rev` CAS), `EnqueueWork`, `CancelAttempt`, `RetryAttempt`, `StartReview`, `ResolveProposal`, `AnswerRequest`, `SubscribeEvents(scope, after_seq) -> stream EventEnvelope` (resnapshot on gap). |
| `terminal.proto` | `TerminalService` | `workspace-service` | `OpenTerminal`, `ListTerminals`, `CloseTerminal`, bidirectional `AttachTerminal(stream TerminalInput) -> stream TerminalOutput` (initial host `libghostty-vt` snapshot + raw PTY bytes + resize/input). |
| `content.proto` | `WorkspaceContentService` | `workspace-service` | Typed workspace/task file refs: `ReadFile`, `SaveFile` (optimistic revision check), chunked `ReadArtifactAsset` / `WriteArtifact`, GitHub PR discovery, comments, checks, and approvals (Milestones 3–4). |
| `wiki.proto` | `WikiService` | `wiki-service` (M4) | `SearchWiki`, `GetEntry`, `UpsertEntry` (CAS revision), `DeleteEntry`, `ListEntries`, `SubscribeWikiEvents`. |

Every durable mutation carries a client-generated `command_id` stored in the owning service's `command_receipts` table inside the same SQLite transaction as the state change and its `stream_events` entry. Transient streaming text deltas and raw PTY output never hit SQLite.

---

## 7. Cross-Service Patterns

### 7.1 Profiles & Credentials (Local vs. Remote)
- **`main-service` owns Profile definitions** (display name, provider routing preferences, profile-level instructions and skills, and local account references such as `CODEX_HOME`, `CLAUDE_CONFIG_DIR`, `GH_CONFIG_DIR`).
- **Local `workspace-service`:** Queries `main-service` (`ResolveProfileLaunchConfig`) to obtain account environment variables, credential unset lists, instructions, and skills before launching an attempt.
- **Remote `workspace-service`:** OS keychain secrets (such as macOS Keychain items for Claude or `gh`) stay on their respective machines and are **never** sent over the network. A remote workspace binds to remote-local provider/Git credentials configured on that host, while `main-service` syncs portable text config (profile instructions, skills, routing defaults) over gRPC.

### 7.2 Embedded Local MCP Server (`workspace-service`) & Offline Wiki Degradation
Each `workspace-service` embeds a lightweight MCP server scoped per conversation and attempt (detailed in [threading-model.md](threading-model.md#61-provider--mcp-scope)):
- `workspace_chat`: `query_repo_index`, `refresh_repo_index`, `sync_repo`, `checkout_ref`, `git_status`, artifacts, `create_task`.
- `task_overview`: `list_available_targets`, `get_brief`, `read_repo_reports`, read-only untouched repo files, artifacts (brief updates and repo assignments return in Overview's final structured result, validated and committed once by `workspace-service`).
- `task_repo_impl` / `task_repo_review`: scoped `read_brief` (pinned for reviews), `report_progress` / `propose_shared_change` (`impl` only), artifacts.
- **Wiki tools (Milestone 4):** `search_wiki`, `read_wiki_entry`, `upsert_wiki_entry` — handled inside `workspace-service`'s MCP server using that host's configured `workspace_wiki_endpoint` (and credentials usable from that execution machine):
  - If `workspace_wiki_endpoint` is unset or unreachable (for example, when the developer closes their laptop and Wiki is hosted only on the laptop), the MCP tool returns a clear structured `wiki_unavailable` response and **all unrelated workspace operations continue normally**.
  - When `wiki-service` is hosted on a server/tailnet reachable by the remote workspace host, remote tasks continue reading and updating the Wiki seamlessly even while the desktop laptop is offline.

### 7.3 Unified Inbox Replay, Deduplication & Reconnect Reconciliation
Because each workspace maintains its own sequence space inside `<ws>/workspace.db`, a single host-wide scalar sequence cursor is insufficient:
- Each `workspace-service` emits `AttentionEvent`s stamped with `(host_id, workspace_id, event_id, workspace_seq)` when an attempt finishes/fails/becomes `uncertain`, requests an approval/question, raises a blocker or `shared_change_proposal`, or when a watched PR changes state.
- `main-service` subscribes per workspace host via `SubscribeAttention(workspace_after_seq)`—sending its persisted per-workspace cursor map for that host.
- On connect/reconnect, `workspace-service` first sends a **reconciliation message** containing the host's current `workspace_ids` before replaying unseen events per workspace:
  - For any `workspace_id` present in `main.db`'s cursors for that host that is **no longer in `workspace_ids`** (deleted while `main-service` was offline), `main-service` removes its cursor and clears/archives its stale Inbox entries.
  - Each received `AttentionEvent` is committed in **one `main.db` transaction** updating both `inbox_items` (deduplicated by `UNIQUE(host_id, workspace_id, event_id)`) and `attention_cursors(host_id, workspace_id)`.
- `main-service` streams unified Inbox updates to the desktop (`SubscribeInbox`) and triggers OS notifications even when the desktop window is closed.

### 7.4 Execution, Checkouts, Sandboxing & Recovery
All workspace execution semantics live inside `workspace-service` and follow [threading-model.md](threading-model.md) and [milestone-1-findings.md](milestone-1-findings.md):
- **One writable attempt per repo checkout:** Serialized transactionally in `workspace.db` via `task_repos.holder_kind` (`free` | `attempt` | `user`) and a single `work_requests` queue per repo.
- **APFS / reflink CoW clones (`cow_clone`):** Self-contained `.git` inside `<task-root>/repos/<repo>`, plus disposable CoW snapshots for independent reviews.
- **Confirmed stop & attempt-keyed checkpoints:** Durable `cancelling` with `(process_pid, process_start_ms)`; `refs/devcroft/checkpoints/<attempt-id>/{before,after}` captured before releasing the checkout reservation; uncertain attempts retain reservations on restart instead of replaying writes.
- **Short external scratch temp dirs:** `/private/tmp/devcroft-next-tmp-<uid>/<8-hex-id>` (`0o700`) exported via `TMPDIR`/`TMP`/`TEMP` and whitelisted in provider sandbox writable roots (keeping Codex's `excludeTmpdirEnvVar: true` and `excludeSlashTmp: true`).
- **Provider adapters (`crates/agent-runtime`):** Codex (`codex app-server` v2), Claude (direct Rust CLI `stream-json` + `--permission-prompt-tool stdio`, no Node.js sidecar), Antigravity (`agy acp --stdio` with nested permission `outcome` and explicit single-account fallback banner when sharing default `~/.gemini/antigravity-cli`), and `ScriptedProvider` for deterministic integration tests.

---

## 8. Cargo Workspace & Binary Layout

```text
devcroft-next/
  Cargo.toml, Cargo.lock
  crates/
    protocol/             # .proto files + tonic-prost-build / protox generated types
    client/               # Paths, coexistence guards, UDS + TCP/TLS gRPC channels
    agent-runtime/        # ProviderAdapter trait, Codex/Claude/Antigravity/Scripted, Launch Context Materializer
    main-service/         # main.db, service discovery, profiles, general chats, unified inbox + attention cursors
    workspace-service/    # per-workspace workspace.db, repos/index, tasks/CoW checkouts, orchestrator,
                          #   embedded MCP, PTY/libghostty, artifacts, GitHub PRs
    wiki-service/         # (Milestone 4) wiki.db (FTS5) + Markdown files
    host/                 # Thin multi-role CLI binary (`devcroft-next-host`):
                          #   devcroft-next-host serve                                        (default local co-hosted daemon)
                          #   devcroft-next-host workspace [--data-dir <dir> | --single-workspace <dir>] [--listen ...]
                          #   devcroft-next-host wiki [--data-dir <dir>] [--listen ...]
                          #   devcroft-next-host main                                         (optional standalone control plane)
                          #   devcroft-next-host status --json
                          #   devcroft-next-host stop
  desktop/                # NSH desktop (excluded from root Cargo workspace)
    screens/              # TSX screens
    src/                  # Rust bridge embedding crates/client + local libghostty-vt GPU surface
```

---

## 9. Phased Rollout

1. **Milestone 2 (Core split + Codex + early 2-machine boundary probe):**
   - Extract `crates/agent-runtime`, `crates/main-service`, and `crates/workspace-service` behind `devcroft-next-host serve` (default local single-UDS daemon) plus standalone `devcroft-next-host workspace`.
   - Move workspace state into `<ws>/workspace.db`; wire `main-service` discovery, direct UI gRPC channels, and per-workspace `SubscribeAttention` cursors + dedup + deleted-workspace reconciliation.
   - **Slice 1 + early 2-machine probe:** Deliver the local single-repo Codex slice (approval, reopen, kill/restart recovery), then immediately validate `devcroft-next-host workspace` on a second machine with machine-local credentials over a manual `ssh -L` route (disconnect desktop mid-attempt → verify reconnect result, single deduplicated Inbox item, and deleted-workspace reconciliation).
   - **Slice 2:** Deliver multi-repo coordination (`AddTaskRepo`, Overview + revisioned Task Brief, coalescing, `shared_change_proposals`, disposable CoW snapshot reviews).
2. **Milestone 3 (Multi-provider & rich workspace surfaces):** Add Claude and Antigravity adapters in `crates/agent-runtime`, `WorkspaceContentService` artifacts, task PR checks, and the unified Inbox UI on `main-service`. Measure simultaneous runs, replay time, and terminal responsiveness on real workloads.
3. **Milestone 4 (`wiki-service`, PR review, General Chats, Linux):** Add `crates/wiki-service` + `wiki.proto` (co-hosted in `serve` locally, runnable standalone via `devcroft-next-host wiki`), wired into `workspace-service`'s embedded MCP server via per-host `workspace_wiki_endpoint` with graceful `wiki_unavailable` degradation; add General Chats on `main-service`, workspace GitHub PR review, Tools, and Linux desktop packaging.
4. **Milestone 5 (Remote UX & extended orchestration):** Build full remote-host registration, SSH/Tailscale/mTLS tunnel management, and remote `wiki-service` UX on top of the execution boundary already proven in Milestone 2; add same-thread provider switching and OpenCode.
