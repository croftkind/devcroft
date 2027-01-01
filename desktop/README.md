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

On macOS, run the component gallery without starting a workspace. The test opens
a real window in both appearances, checks the confirmation button layout, and
dismisses the dialog.

```sh
mise exec -- nsh test MaterialPreview.test.tsx --target macos
```

For a visual check, open **Settings → Appearance → UI Component Gallery**.
Compare the toolbar, popover, composer and dialog over light and dark content.
In a workspace, scroll a long conversation behind the toolbar and composer,
then resize the window down to 540 points. Check that the section tabs remain
reachable and the suggestions in a chat drawer have no second glass layer.
With the app open, switch on **Reduce transparency** or **Increase contrast**
in macOS Accessibility → Display. The chrome should become opaque and stay
opaque while either setting or the app's own Reduce transparency switch is on.
