# AGENTS.md

Guidelines for coding agents working on **Devcroft** (`croftkind/devcroft`, `com.croftkind.devcroft`).

Devcroft is an **Agentic Development Environment (ADE)** built with the **NSH** framework (`desktop/`) and a local Rust host daemon (`devcroft-host`). The goal is to build the most native, fast, quiet, and precise ADE for macOS.

## Core Engineering Rules

1. **Simplicity and clean architecture first.**
   Choose the simplest, cleanest design that solves the actual problem. Avoid speculative abstractions, unnecessary layers of indirection, and premature generalization.

2. **Local, single-user macOS app.**
   Devcroft runs locally for a single developer. Do not overengineer for multi-user concurrency, distributed consensus, lock-free machinery, or speculative scale. Prefer simple, predictable, easy-to-debug flows.

3. **Keep the codebase lean.**
   When replacing an implementation or retiring a prototype, delete obsolete code instead of leaving dead branches, compatibility shims, or fallback paths behind.

4. **Fix root causes with layer-owned tests.**
   Fix bugs at their source rather than adding defensive workarounds or silent retries. Add a regression test at the layer that owns the behavior (Rust host/runtime crate, desktop Rust bridge, or `desktop/App.test.tsx`).

5. **Respect architecture boundaries.**
   - `crates/protocol` stays free of NSH, SQLite, and provider SDK types.
   - `desktop/screens/` and `desktop/ui/` never open sockets or access workspace files directly; all host state, Git, PTY, and persistence go through `desktop/src/` and typed gRPC (`crates/client` → `devcroft-host`).
   - Never block the main UI thread on JavaScript work or synchronous I/O; keep heavy work (gRPC streaming, `libghostty-vt`, Mermaid/resvg, Git, SQLite) in Rust async tasks or background threads.

## Native macOS ADE & NSH Design Guidelines

Follow the [NSH Design Guides](https://nsh.dev/docs/design-guides/) and macOS desktop conventions in every UI change:

### Native macOS Craft
- **Quiet, precise, pointer-and-keyboard-first.** Preserve native AppKit window chrome (`titleBar: hidden` with traffic-light safe areas), native menus, resizable split panes, dense desktop layouts, context menus, and keyboard shortcuts.
- **Clarity before personality.** Prioritize the user's primary task and next action over visual ceremony.
- **Composition before invention.** Build screens from existing primitives in `desktop/ui/` (which wraps `nsh/base`) rather than inventing one-off controls.

### UI Layer (`desktop/ui/` over `nsh/base`)
- Use `desktop/ui/` (`Button`, `IconButton`, `Surface`, `ListItem`, `Badge`, `Menu`, `MenuItem`, `MenuSeparator`, `Popover`, `Dialog`, `Tooltip`, `Toast`, `confirmAlert`, `Input`, `Select`, `Switch`, `Checkbox`, `Tabs`, `Toggle`, `Separator`, `Spinner`, `PaneErrorBoundary`) instead of styling raw `nsh/base` primitives inline in screens.
- Never reimplement primitive behavior (focus management, keyboard navigation, accessibility, popup positioning) already owned by `nsh/base`.
- If a styled control or pattern is reused across screens, promote it into `desktop/ui/` rather than duplicating class strings.

### Theme Tokens, Surfaces & Elevation
- **Tokens only (`desktop/nsh.json`).** All colors, radii, fonts, and syntax colors live in `desktop/nsh.json` for both light and dark themes. Never hardcode raw hex/RGB/HSL literals or arbitrary palette classes in screens or components.
- **Flat base, contrast over shadows.** Primary work surfaces (conversation, editor, diff, terminal) stay opaque and crisp. Separate regions with semantic background contrast and hairline borders (`border-border`, `dev-divider`)—do not put shadows on every card.
- **Elevation explains stacking, not importance.** Reserve shadows and macOS glass/vibrancy materials for floating overlays (`Menu`, `Popover`, `Select`, `Tooltip`, `Dialog`, `Toast`) and structural sidebar chrome, keeping all popups on the unified surface treatment in `desktop/ui/Overlay.tsx`.
- **Scarce accents.** Keep one primary action per surface and use semantic status tones (`primary`, `success`, `warning`, `destructive`) sparingly so they retain signaling value.
- **macOS geometry.** Use continuous corners (`corner-squircle`) and concentric radii for nested surfaces (`inner ≈ max(0, outer - gap)`).

### Spacing, Layout & Typography
- **Use the semantic spacing scale.** Rely on the standard scale (`2, 4, 8, 12, 16, 24, 32` pt via Tailwind utilities) and avoid arbitrary point literals (`p-[13px]`) except audited physical exceptions (1px hairlines, window chrome insets, raster sizes).
- **Ownership of space.** Internal padding belongs to the component; gaps between sibling elements belong to the parent container. Tighter spacing indicates tighter grouping.
- **Stable desktop proportions.** Constrain sidebars and panels with explicit `min-w-*` / `w-*` / `max-w-*` bounds rather than arbitrary percentages so detail panes absorb remaining space cleanly.
- **Keep the bottom dock inside the center pane.** Mount `NavigationStatusBar` below the center content in `WorkspaceLayout` in both Default and Neovim modes. The sidebar and inspector extend to the bottom of the window. Use the measured center pane width for shortcut and usage overflow, and verify alignment when either side pane is resized or collapsed.
- **Scaled typography.** Use `Text` and `Input` from `desktop/screens/fontScale.tsx` so typography respects user font-scale presets and navigation focus tracking. Verify changes across font-scale sizes, not only the default size.

### Motion (`desktop/ui/motion.ts`)
- **Tokenized and purposeful.** Use shared tokens and helpers from `desktop/ui/motion.ts` (`MOTION_DURATION`, `MOTION_EASING`, `buttonPressClass`, `iconButtonPressClass`, `rowPressClass`, `colorTransitionClass`, `popupTransitionClass`, `popupMotionProps`, `dialogAnimation`, `animateLayout`). Avoid inline durations or ambient/decorative animation.
- **Reduced motion is mandatory.** Every CSS transition, `createMotion`, popup animation, and `LayoutAnimation` must honor `reduceMotion()` / `motion-reduce:`.

### Interaction States, Keyboard & Accessibility
- **State completeness.** Every interactive control must handle hover, active/press, `focus-visible` (`focus-visible:outline-2 focus-visible:outline-ring`), selected (where applicable), and disabled states.
- **Keyboard and screen-reader operability.** Provide `accessibilityLabel` on icon-only controls and interactive rows, tooltips on icon-only toolbar buttons, and arrow-key/tab navigation consistent with `desktop/screens/navigation/` (command palette, pane focus rings, and Default/Neovim keybindings).

## NSH Coding & Reactivity Guidelines

- **Components run once.** NSH uses Solid-style fine-grained reactivity, not React re-renders. Component bodies execute once on mount; read signals inside reactive expressions/accessors so only affected node bindings update.
- **Minimal signals, pure computeds.** Store minimal source-of-truth state in `signal(...)` and derive everything else with pure, side-effect-free `computed(...)`.
- **Batch related writes.** Wrap multi-signal state transitions in `batch(() => ...)` to avoid intermediate states and redundant work.
- **Use `effect` sparingly and clean up.** Reserve `effect(...)` for syncing with external/imperative APIs—never to propagate state from one signal to another. Wrap non-tracked reads in `untracked(...)`, and always release timers, listeners, and subscriptions via `cleanup(...)` / effect cleanup.
- **Preserve prop reactivity.** Use `split(props, [...])` when forwarding props to child components instead of destructuring `props`.
- **Consistent component APIs.** Follow NSH controlled-component conventions (`onPress`, `onChange`, `onOpenChange`) and keep one cohesive responsibility per file.

## Repository Layout

- `crates/protocol` — Protobuf definitions and generated gRPC/prost types (`devcroft-protocol`).
- `crates/client` — Shared Rust gRPC client, data-dir/socket path resolution, and host auto-start (`devcroft-client`).
- `crates/agent-runtime` — Provider adapters (Codex, Claude, Antigravity, Scripted), credential scrubbing, usage tracking, and Launch Context Materializer (`devcroft-agent-runtime`).
- `crates/checklist` — Markdown task checklist parser and progress helpers (`devcroft-checklist`).
- `crates/host` — Local Rust host daemon (`devcroft-host`), SQLite store (`host.db`), workspace/session/checkout/orchestrator/MCP/terminal/artifact/PR/Wiki services.
- `desktop/` — Native macOS NSH client (excluded from the root Cargo workspace):
  - `desktop/App.tsx`, `desktop/nsh.json` — App entry point, window chrome, and light/dark theme tokens.
  - `desktop/ui/` — App-owned UI components and motion tokens built on `nsh/base`.
  - `desktop/screens/` — Screens, reactive stores, and keyboard navigation.
  - `desktop/src/` — Rust native bridge (`crates/client`, local `libghostty-vt` terminal, Mermaid/resvg renderer, sandboxed `WKWebView`).
- `scripts/` — Dev sandbox (`build.sh`), packaging, macOS install/uninstall, and release scripts.
- `docs/` — Architecture and UX specifications (`docs/devcroft-v2-architecture.md`, `docs/devcroft-ux.md`, `docs/session-and-task-redesign.md`, `docs/releases.md`).

Devcroft plan artifacts and workspace tasks are the source of truth for delivery plans.

## Development & Verification

Toolchain versions (Rust `1.98.0`, Zig `0.17.0`, NSH `0.12.0`) are pinned in `mise.toml`.

Use `mise run dev` (or `mise run dev -- --fresh`) to launch an isolated `[DEV]` sandbox without affecting `~/devcroft`.

```sh
# Rust workspace (checklist, protocol, client, agent-runtime, host)
cargo fmt --all -- --check
cargo clippy --workspace --locked
cargo test --workspace --locked

# Host & installation isolation checks
mise run test-isolation

# Desktop NSH typecheck, TSX tests, and Rust bridge tests (from desktop/)
cd desktop
mise exec -- nsh check App.tsx
mise exec -- nsh test App.test.tsx
cargo test --manifest-path Cargo.toml --locked
```
