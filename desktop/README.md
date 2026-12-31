# Devcroft desktop

Native macOS desktop client built with NSH 0.12.0.

## Architecture

- **`App.tsx` & `screens/`** — NSH TSX UI for workspaces, sessions, tasks, pull requests, diffs, artifacts, and terminals.
- **`src/`** — Rust native bridge (excluded from the root Cargo workspace) embedding:
  - `devcroft-client` gRPC client connected to the local host daemon
  - Local `libghostty-vt` terminal renderer
  - Mermaid/resvg diagram renderer
  - Native sandboxed `WKWebView` HTML artifact preview

## Desktop interactions

- Mouse wheel scrolling glides between notches in the main window and Settings. Reduce Motion disables the glide.
- Terminal programs that request SGR mouse tracking receive clicks, scrolling, and the movement events they request. Hold Shift while dragging to select text. Reattaching restores the program’s mouse modes.
- NSH adds the window control insets to each `TitleBar` where it overlaps the controls. Use ordinary horizontal padding for the content.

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
