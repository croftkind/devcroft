# Devcroft Next desktop

Native macOS desktop client built with NSH 0.11.0.

## Architecture

- **`App.tsx` & `screens/`** — TypeScript/React UI for workspaces, sessions, tasks, pull requests, diffs, artifacts, and terminals.
- **`src/`** — Rust native bridge (excluded from the root Cargo workspace) embedding:
  - `devcroft-next-client` gRPC client connected to the local host daemon
  - Local `libghostty-vt` terminal renderer
  - Mermaid/resvg diagram renderer
  - Native sandboxed `WKWebView` HTML artifact preview

## Running in development

From the repository root, launch the desktop app and local host in an isolated dev sandbox:

```sh
mise run dev
# Or start with a clean dev data directory:
mise run dev -- --fresh
```

## Verification

From this directory (`desktop/`):

```sh
mise exec -- nsh check App.tsx
mise exec -- nsh test App.test.tsx
cargo test --manifest-path Cargo.toml --locked
```
