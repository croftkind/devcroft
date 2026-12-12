# Plan 001: Reuse a shared gRPC `HostClient` channel in the desktop bridge

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md` — unless a reviewer dispatched you and told you they
> maintain the index.
>
> **Drift check (run first)**: `git diff --stat 366541f..HEAD -- desktop/src/bridge.rs desktop/src/terminal.rs`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P1
- **Effort**: S
- **Risk**: LOW
- **Depends on**: none
- **Category**: perf
- **Planned at**: commit `366541f`, 2026-12-13

## Why this matters

Every single gRPC call from the NSH desktop client (`HostBridge`, `WorkspaceHost`, `TaskHost`, `ThreadHost`, `ContentHost`, `InboxHost`, `WikiHost`, and `GhosttyTerminal`) currently opens a brand-new Unix domain socket, completes a fresh Tonic HTTP/2 handshake, executes a full `hello()` compatibility RPC, and drops the connection immediately after one request. Because `tonic::transport::Channel` is cheaply cloneable and multiplexes HTTP/2 streams natively, caching a single shared `HostClient` eliminates an extra round-trip and socket handshake on every UI interaction, file read, search query, and background refresh.

## Current state

- `crates/client/src/lib.rs:43-51` — `HostClient` already derives `Clone` and wraps a cloneable `tonic::transport::Channel`:
  ```rust
  #[derive(Clone)]
  pub struct HostClient {
      channel: Channel,
  }
  ```
- `desktop/src/bridge.rs:51-87` — every call to `call_host`, `HostBridge::connect`, and `ThreadHost::subscribe_events` creates a fresh client and drops it:
  ```rust
  pub async fn connect_client_async() -> Result<(HostClient, HostInfo), String> {
      let paths = Paths::from_environment().map_err(|error| format!("{error:#}"))?;
      devcroft_next_client::connect_or_start_async(&paths)
          .await
          .map_err(|error| format!("{error:#}"))
  }

  pub async fn connect_existing_async() -> Result<Option<HostClient>, String> {
      let paths = Paths::from_environment().map_err(|error| format!("{error:#}"))?;
      let client = HostClient::connect_existing(&paths)
          .await
          .map_err(|error| format!("{error:#}"))?;
      if let Some(client) = &client {
          client.hello().await.map_err(|error| format!("{error:#}"))?;
      }
      Ok(client)
  }

  pub async fn client_async() -> Result<HostClient, String> {
      let (client, _) = connect_client_async().await?;
      Ok(client)
  }

  pub async fn call_host<T, F>(
      request: impl FnOnce(HostClient) -> F + Send + 'static,
  ) -> Result<T, String>
  where
      T: Send + 'static,
      F: Future<Output = Result<T, String>> + Send + 'static,
  {
      background(async move {
          let client = client_async().await?;
          request(client).await
      })
      .await
      .map_err(|error| format!("host worker: {error}"))?
  }
  ```
- `desktop/src/bridge.rs:1063-1070` — `HostBridge::connect()` calls `connect_client_async()` and discards `_client`.
- `desktop/src/bridge.rs:1133-1143` — `HostBridge::stop_host()` stops the daemon via `devcroft_next_client::stop_async(&paths)` (used before restarting the host or changing the data directory).
- `desktop/src/bridge.rs:2152-2165` — `ThreadHost::subscribe_events` calls `client_async().await?`.
- `desktop/src/terminal.rs:598-609` — `GhosttyTerminal` calls `crate::bridge::connect_existing_async().await?` on every terminal attach.

**Repo conventions & constraints (`AGENTS.md`)**:
- Single-user local app; simplicity and predictability are highest priority. Do not introduce complex connection pools, sharding, or lock-free machinery.
- `desktop/` is excluded from the root Cargo workspace (`Cargo.toml:3`); verify it with `cargo test --manifest-path desktop/Cargo.toml --locked` and `mise exec -- nsh check App.tsx`.
- Note on `Paths::from_environment()`: a user can change the data directory (via `set_data_directory` + `stop_host` + `connect`) or restart the host daemon. Keying the cached client by `paths.socket: PathBuf` and clearing the cache on `stop_host()`, explicit `connect()`, and transport errors prevents stale channels.

## Commands you will need

| Purpose | Command | Expected on success |
| --- | --- | --- |
| Format check (root) | `cargo fmt --all -- --check` | exit 0 |
| Format check (desktop) | `cargo fmt --manifest-path desktop/Cargo.toml -- --check` | exit 0 |
| Desktop Rust unit tests | `cargo test --manifest-path desktop/Cargo.toml --locked` | exit 0, all tests pass |
| Desktop TS check | `cd desktop && mise exec -- nsh check App.tsx` | exit 0, no errors |
| Desktop TS tests | `cd desktop && mise exec -- nsh test App.test.tsx` | exit 0, all tests pass |

## Scope

**In scope** (the only files you should modify):
- `desktop/src/bridge.rs`
- `desktop/src/terminal.rs`

**Out of scope** (do NOT touch, even though they look related):
- `crates/client/src/lib.rs` — `HostClient` already implements `Clone` and exposes `connect_or_start_async` / `connect_existing` / `hello`; no client crate changes are needed.
- `desktop/src/workspaces.rs` and `desktop/src/wiki.rs` — both already route all RPCs through `crate::bridge::call_host`, so they benefit automatically.
- `desktop/screens/**` — no TSX changes are required.

## Git workflow

- Branch: `advisor/001-reuse-shared-host-client-channel`
- Commit message style (from `git log`): short imperative sentence, e.g. `Reuse shared gRPC HostClient channel in desktop bridge`
- Do NOT push or open a PR unless instructed.

## Steps

### Step 1: Add a cached `HostClient` slot in `desktop/src/bridge.rs`

In `desktop/src/bridge.rs`, add a small module-private client cache backed by `std::sync::OnceLock<tokio::sync::Mutex<Option<CachedHostClient>>>` (or `RwLock`, keeping it simple with `tokio::sync::Mutex` so concurrent first callers don't race to spawn two hosts):

```rust
struct CachedHostClient {
    socket: PathBuf,
    client: HostClient,
}

static SHARED_HOST_CLIENT: OnceLock<tokio::sync::Mutex<Option<CachedHostClient>>> =
    OnceLock::new();

fn shared_client_slot() -> &'static tokio::sync::Mutex<Option<CachedHostClient>> {
    SHARED_HOST_CLIENT.get_or_init(|| tokio::sync::Mutex::new(None))
}

pub async fn invalidate_cached_client() {
    *shared_client_slot().lock().await = None;
}
```

Update the connection helpers in `desktop/src/bridge.rs`:
1. `connect_client_async()`:
   - Resolve `paths = Paths::from_environment()`.
   - Always perform `devcroft_next_client::connect_or_start_async(&paths).await` (since `HostBridge::connect()` needs fresh `HostInfo` for `host_update_available` / `data_dir` checks and may be called after a host restart).
   - Store `CachedHostClient { socket: paths.socket, client: client.clone() }` into `shared_client_slot()` before returning `(client, info)`.
2. `client_async()`:
   - Resolve `paths = Paths::from_environment()`.
   - Lock `shared_client_slot()`. If `Some(cached)` and `cached.socket == paths.socket`, return `Ok(cached.client.clone())` immediately (dropping the lock).
   - Otherwise, while holding the lock (preventing thundering-herd reconnects on startup), call `devcroft_next_client::connect_or_start_async(&paths).await`, cache `CachedHostClient { socket: paths.socket, client: client.clone() }`, and return `Ok(client)`.
3. `connect_existing_async()` (used by `desktop/src/terminal.rs:599`):
   - Resolve `paths = Paths::from_environment()`.
   - Lock `shared_client_slot()`. If `Some(cached)` and `cached.socket == paths.socket`, return `Ok(Some(cached.client.clone()))`.
   - Otherwise call `HostClient::connect_existing(&paths).await`; if `Some(client)`, validate `client.hello().await`, store `CachedHostClient { socket: paths.socket, client: client.clone() }` in the slot, and return `Ok(Some(client))`.
4. `HostBridge::stop_host()`:
   - Call `invalidate_cached_client().await` inside the `background(async { ... })` block right before (or unconditionally around) `devcroft_next_client::stop_async(&paths)`.

**Verify**: `cargo check --manifest-path desktop/Cargo.toml --locked` → exit 0, no warnings/errors.

### Step 2: Evict stale cached channels on transport failure in `call_host`, `subscribe_events`, and `GhosttyTerminal`

A cached Tonic `Channel` becomes stale if the host daemon restarts externally (e.g. `devcroft-next-host stop` or `mise run install -- --restart`). Ensure stale channels recover automatically without leaving the UI stuck:

1. Add a helper `fn is_transport_error(message: &str) -> bool` (or check a small helper inside `call_host` / `subscribe_events`) — better yet, add `pub async fn invalidate_cached_client_if_same(socket_or_client)` or keep it simple:
   - Track a monotonic `u64` generation (`generation: u64`) inside `CachedHostClient` (incremented whenever a new client is stored).
   - Add a helper `client_with_generation_async() -> Result<(HostClient, u64), String>` and `invalidate_cached_client_if_generation(gen: u64)` so an older failed request cannot accidentally evict a freshly reconnected client.
   - In `call_host`:
     - Obtain `(client, gen)` from `client_with_generation_async().await?`.
     - Run `request(client).await`.
     - If `Err(ref err)` looks like a connection/transport error (e.g. `err.contains("transport error")` || `err.contains("broken pipe")` || `err.contains("connection reset")` || `err.contains("h2 protocol error")` || `err.contains("channel closed")` || `err.contains("Unavailable")`), call `invalidate_cached_client_if_generation(gen).await`.
     - Note: do NOT silently retry non-idempotent RPCs inside `call_host`; simply evict the broken channel so the next call or UI retry reconnects cleanly.
   - In `ThreadHost::subscribe_events` (`desktop/src/bridge.rs:2152-2165`): capture `(client, gen)` and call `invalidate_cached_client_if_generation(gen).await` if `subscribe_events` fails (and when the returned stream yields an error if desired, or simply on `subscribe_events` open error so the existing UI reconnect loop gets a fresh channel).
   - In `desktop/src/terminal.rs:598-609`: if `attach_terminal` fails with a transport/unavailable error (specifically `status.code() == tonic::Code::Unavailable`), call `crate::bridge::invalidate_cached_client().await` before returning the error.

**Verify**: `cargo check --manifest-path desktop/Cargo.toml --locked` → exit 0.

### Step 3: Add unit tests for cache reuse, socket-path invalidation, and generation-guarded eviction

In `desktop/src/bridge.rs` (under `#[cfg(test)] mod tests`), add focused tests covering:
- Storing a cached client returns the same generation on cache hit and invalidates when `socket` changes.
- `invalidate_cached_client_if_generation(old_gen)` does not evict a newer `new_gen` entry.
- `invalidate_cached_client()` clears the slot.
(Keep these tests pure/in-memory using `Endpoint::from_static("http://[::]:50051").connect_lazy()` wrapped or testing the cache struct directly without spawning a host daemon.)

**Verify**: `cargo test --manifest-path desktop/Cargo.toml --locked` → exit 0, all tests pass including the new cache tests.

### Step 4: Final formatting and desktop verification

Run all verification commands from the table above.

**Verify**:
- `cargo fmt --manifest-path desktop/Cargo.toml -- --check` → exit 0
- `cargo test --manifest-path desktop/Cargo.toml --locked` → exit 0
- `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` → exit 0

## Test plan

- Unit tests in `desktop/src/bridge.rs` (`#[cfg(test)] mod tests`) covering:
  1. Cache hit for matching socket path returns cached entry without reconnect.
  2. Socket path change misses/replaces the cache.
  3. Generation-guarded invalidation ignores stale generations and clears matching generations.
  4. Unconditional invalidation (`stop_host` path) clears the cache.
- Follow existing Rust test style in `desktop/src/workspaces.rs` / `desktop/src/terminal.rs`.
- Verification: `cargo test --manifest-path desktop/Cargo.toml --locked` → all tests pass.

## Done criteria

- [ ] `cargo fmt --manifest-path desktop/Cargo.toml -- --check` exits 0
- [ ] `cargo test --manifest-path desktop/Cargo.toml --locked` exits 0 with new cache unit tests passing
- [ ] `cd desktop && mise exec -- nsh check App.tsx` exits 0
- [ ] `cd desktop && mise exec -- nsh test App.test.tsx` exits 0
- [ ] `HostBridge::connect()` populates the shared cache and `HostBridge::stop_host()` clears it
- [ ] `client_async()` and `connect_existing_async()` reuse the cached `HostClient` when the socket path matches
- [ ] No files outside `desktop/src/bridge.rs` and `desktop/src/terminal.rs` are modified (`git status`)
- [ ] `plans/README.md` status row updated

## STOP conditions

Stop and report back (do not improvise) if:
- `desktop/src/bridge.rs:51-87` or `desktop/src/terminal.rs:598-609` no longer matches the excerpts above.
- `HostClient` in `crates/client/src/lib.rs` is not `Clone` or `Send + Sync` (check compile error before attempting to change `crates/client`).
- `cargo test --manifest-path desktop/Cargo.toml --locked` fails twice on unrelated NSH runtime linkage issues.
- Any fix appears to require modifying `crates/client/` or `desktop/screens/`.

## Maintenance notes

- Tonic `Channel` multiplexes concurrent unary and streaming RPCs over one HTTP/2 UDS connection. If remote multi-host support is added later (Milestone 5), change `Option<CachedHostClient>` to a small `HashMap<EndpointKey, CachedHostClient>` keyed by host endpoint.
- Reviewers should verify that `call_host` does **not** automatically retry mutating RPCs on error—only evict the stale channel—so non-idempotent commands cannot be double-sent.
- Also verify `HostBridge::connect()` still runs `hello()` unconditionally so `host_update_available` and host version checks stay fresh after daemon upgrades.
