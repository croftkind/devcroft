# Plan 004: Adopt NSH `<ErrorBoundary>`, native app menu, `<Button>`, `<Toolbar>`, and `<List>` virtualization

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md` — unless a reviewer dispatched you and told you they
> maintain the index.
>
> **Drift check (run first)**: `git diff --stat b5ba2a7..HEAD -- desktop/App.tsx desktop/screens/WorkspaceLayout.tsx desktop/screens/WorkspaceConversation.tsx desktop/screens/TasksView.tsx desktop/screens/PullRequestView.tsx desktop/screens/SessionDiff.tsx desktop/screens/SessionInspector.tsx desktop/screens/WorkspaceTerminal.tsx desktop/screens/WorkspaceModelPicker.tsx desktop/screens/SessionEditor.tsx desktop/screens/WorkspaceSwitcher.tsx desktop/screens/FileTree.tsx desktop/screens/SessionPullRequests.tsx`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P1
- **Effort**: M
- **Risk**: MED
- **Depends on**: plans/001-fix-artifact-restore-regression-and-add-desktop-ci.md (soft — green `App.test.tsx` baseline)
- **Category**: perf, dx, tech-debt
- **Planned at**: commit `b5ba2a7`, 2026-12-13

## Why this matters

The desktop app currently underuses five core NSH 0.9.0 native primitives:
1. **Zero `<ErrorBoundary>` wrappers**: any unexpected render or reactive error in a single pane (e.g. malformed artifact/PR/diff data) blanks the entire window with no recovery button.
2. **Zero `Menu.setApplicationMenu` registration**: macOS menu bar items (View/Navigation/Font Scale/Window/Edit standard roles) aren't wired to NSH's native app menu.
3. **17 `<View role="button">` instances across 9 files**: bypass native `<Button>` press states, disabled/busy/selected semantics, keyboard activation, and `Toolbar` roving focus.
4. **10 raw `<View role="toolbar">` instances**: miss `<Toolbar>` roving-arrow keyboard navigation.
5. **Zero `<List>` virtualized lists**: long agent chat transcripts (`WorkspaceConversation.tsx`), task lists (`TasksView.tsx`), and PR lists (`PullRequestView.tsx`) mount every item in a `<Scroll>` container, degrading scroll/layout performance on long sessions.

## Current state

- **NSH 0.9.0 APIs verified in `desktop/.nsh/types/nsh/`**:
  - `ErrorBoundary` (`nsh` / `index.d.ts:674`): `ErrorBoundary(props: { fallback: JSX.Element | ((error: unknown, reset: () => void) => JSX.Element); children?: JSX.Element }): JSX.Element`.
  - `Menu.setApplicationMenu` (`nsh/desktop` / `desktop.d.ts:144-248, 658`): `Menu.setApplicationMenu(items: readonly (MenuItem | null | undefined | false)[] | null): void` with standard `MenuRole`s (`"about"`, `"quit"`, `"cut"`, `"copy"`, `"paste"`, `"selectAll"`, `"undo"`, `"redo"`, `"minimize"`, `"zoom"`, etc.) plus custom items (`label`, `shortcut`, `onSelect`).
  - `Button` (`nsh/base` / `base.d.ts:2899-2931`): native press target with `disabled`, `selected`, `busy`, `expanded`, `hasPopup`, `role`, `hitSlop`, `onPress`.
  - `Toolbar` / `ToolbarGroup` / `ToolbarSeparator` (`nsh/base` / `base.d.ts:5670-5700`): single Tab-stop roving-focus container for `Button` / `Toggle` / `Menu` triggers.
  - `List` (`nsh` / `index.d.ts:793-848`): virtualized recycling list (`each`, `keyExtractor`, `initialScrollAtEnd`, `header`, `footer`, `empty`, `separator`, `children: (item: () => T, index: () => number) => JSX.Element`). **Important**: `List` recycles cells, so any per-item state must live in a parent map/signal keyed by item id rather than component-local `signal(...)` inside cells.
- **Exact `<View role="button">` locations (17 total across 9 files)**:
  - `desktop/screens/SessionDiff.tsx`: lines `83`, `541`, `609`, `669`
  - `desktop/screens/SessionInspector.tsx`: lines `804`, `857`, `911`
  - `desktop/screens/WorkspaceLayout.tsx`: lines `4176`, `4239`, `4739`
  - `desktop/screens/WorkspaceTerminal.tsx`: lines `178`, `595`
  - `desktop/screens/WorkspaceModelPicker.tsx`: line `234`
  - `desktop/screens/SessionEditor.tsx`: line `407`
  - `desktop/screens/WorkspaceSwitcher.tsx`: line `46`
  - `desktop/screens/FileTree.tsx`: line `98`
  - `desktop/screens/SessionPullRequests.tsx`: line `367`
- **Exact `<View role="toolbar">` locations (10 total across 5 files)**:
  - `desktop/screens/WorkspaceLayout.tsx`: lines `4006`, `4072`, `4129`, `4379`
  - `desktop/screens/TasksView.tsx`: lines `698`, `710`
  - `desktop/screens/SessionInspector.tsx`: lines `615`, `636`
  - `desktop/screens/WorkspaceTerminal.tsx`: line `160`
  - `desktop/screens/ArtifactView.tsx`: line `203`
- **Long `<Scroll>` list targets**:
  - `desktop/screens/WorkspaceConversation.tsx:1857-1930` (`<Scroll accessibilityLabel="Conversation messages">` + `<Each of={transcript()}>`)
  - `desktop/screens/TasksView.tsx:334-366` (`<Scroll>` + `taskGroups().map(... rows.map(...))`)
  - `desktop/screens/PullRequestView.tsx:2184-2225` (`<Scroll accessibilityLabel="Pull request list">` + `groupedPrs().map(... group.items.map(...))`)

## Commands you will need

| Purpose | Command | Expected on success |
|---|---|---|
| Desktop typecheck | `cd desktop && mise exec -- nsh check App.tsx` | exit 0 |
| Desktop UI tests | `cd desktop && mise exec -- nsh test App.test.tsx` | exit 0, all pass |
| Check remaining fake buttons | `grep -rn 'role="button"' desktop/screens/ desktop/App.tsx` | 0 matches |

## Scope

**In scope** (the only files you should modify):
- `desktop/App.tsx`
- `desktop/screens/WorkspaceLayout.tsx`
- `desktop/screens/WorkspaceConversation.tsx`
- `desktop/screens/TasksView.tsx`
- `desktop/screens/PullRequestView.tsx`
- `desktop/screens/SessionDiff.tsx`
- `desktop/screens/SessionInspector.tsx`
- `desktop/screens/WorkspaceTerminal.tsx`
- `desktop/screens/WorkspaceModelPicker.tsx`
- `desktop/screens/SessionEditor.tsx`
- `desktop/screens/WorkspaceSwitcher.tsx`
- `desktop/screens/FileTree.tsx`
- `desktop/screens/SessionPullRequests.tsx`
- `desktop/screens/ArtifactView.tsx`
- `desktop/screens/workspaceUI.tsx` (optional shared `<PaneErrorBoundary>` helper)
- `desktop/App.test.tsx`

**Out of scope** (do NOT touch):
- Replacing `FileTree.tsx` with `<Tree>` or `CommandPalette.tsx` with `<Command>` — deferred to Plan 008 (Wave 3) alongside view decomposition.
- Replacing `GhosttyTerminal` (`desktop/src/terminal.rs`) or `ArtifactHtmlPreview` (`desktop/src/artifact_webview.rs`) — intentionally native Rust views.
- Hardcoded hex colors — deferred to Plan 009 (Wave 3).

## Git workflow

- Branch: `advisor/004-adopt-nsh-error-boundary-menus-buttons-and-list`
- Commit per step (1. `<ErrorBoundary>`, 2. `Menu.setApplicationMenu`, 3. `<Button>` & `<Toolbar>`, 4. `<List>` virtualization).
- Do NOT push or open a PR unless instructed.

## Steps

### Step 1: Add `<ErrorBoundary>` isolation at root and per-pane boundaries

1. Add a small reusable `PaneErrorBoundary` wrapper in `desktop/screens/workspaceUI.tsx` using `ErrorBoundary` from `"nsh"`:
   - Fallback displays a compact card with the pane title, sanitized error message (`error instanceof Error ? error.message : String(error)`), and a `<Button onPress={reset}>Retry</Button>`.
2. Wrap the root workspace tree in `desktop/App.tsx` AND the main content pane / inspector pane slots in `desktop/screens/WorkspaceLayout.tsx` (around the active page switch and inspector panel) so a throw in one screen (e.g. Artifacts, Diff, PRs, Wiki, Tasks, Terminal) never blanks the sidebar or whole window.

**Verify**: `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` → exit 0.

### Step 2: Register native macOS application menu via `Menu.setApplicationMenu`

In `desktop/App.tsx` (or a small helper invoked inside an `effect` / mount in `WorkspaceLayout.tsx` with `cleanup(() => Menu.setApplicationMenu(null))`):
- Import `Menu` from `"nsh/desktop"` (check `desktop/.nsh/types/nsh/desktop.d.ts:144-248` for exact `MenuItem` shape and make sure it gracefully no-ops or guards if `Menu?.setApplicationMenu` is mocked/absent in headless `nsh test`).
- Register standard macOS menus:
  - App menu (`about`, separator, `hide`, `hideOthers`, `showAll`, separator, `quit`)
  - Edit menu (`undo`, `redo`, separator, `cut`, `copy`, `paste`, `selectAll`)
  - View menu (Font Size: Zoom In `increaseAppFontScale`, Zoom Out `decreaseAppFontScale`, Reset `resetAppFontScale`; Toggle Sidebar; Toggle Inspector)
  - Window menu (`minimize`, `zoom`, separator, `close`)

**Verify**: `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` → exit 0.

### Step 3: Replace all 17 `<View role="button">` with `<Button>` and adopt `<Toolbar>`

1. Replace all 17 `<View role="button">` occurrences across the 9 files listed in "Current state" with `<Button>` from `"nsh/base"`:
   - Preserve exact `accessibilityLabel`, `ref={hintRef(...)}`, `class`, `style`, `onPress`, `disabled`, and `selected` props so keyboard Flash hints and `App.test.tsx` selectors remain 100% identical.
   - Note: check for nested `<Button>` inside `<Button>` before replacing (if a row `<View role="button">` contains an inner action `<Button>`, keep the row layout cleanly separated so nested buttons aren't created).
2. Replace the 10 `<View role="toolbar">` occurrences across the 5 files with `<Toolbar>` from `"nsh/base"`, preserving `accessibilityLabel` and `class`.

**Verify**: `grep -rn 'role="button"\|role="toolbar"' desktop/screens/ desktop/App.tsx` returns 0 matches (except any documented non-nestable row exception, if any). Run `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` → exit 0.

### Step 4: Virtualize `WorkspaceConversation` transcript (and `TasksView` / `PullRequestView` lists) with `<List>`

1. **Start with `desktop/screens/WorkspaceConversation.tsx:1857-1930`**:
   - Audit every child rendered inside `<Each of={transcript()}>` for component-local `signal(...)` state (e.g., expanded tool groups, collapsed thinking blocks, copied states). Lift any per-item expand/collapse state into a `Map` / `Set` signal keyed by item `id` in `WorkspaceConversation` so NSH `<List>` cell recycling never leaks UI state between rows.
   - Replace `<Scroll accessibilityLabel="Conversation messages">...<Each of={transcript()}>...</Scroll>` with `<List>` from `"nsh"`, passing `accessibilityLabel="Conversation messages"`, `each={transcript()}`, `keyExtractor={(item) => item.id}`, `initialScrollAtEnd`, and preserving header/footer/empty content via `header` / `footer` / `empty` props.
   - Preserve auto-scroll-to-bottom behavior on new messages and streaming updates (`ListRef` scroll helpers in `desktop/.nsh/types/nsh/index.d.ts:793-848`).
2. **Next, flatten & virtualize `TasksView.tsx:334-366` and `PullRequestView.tsx:2184-2225`**:
   - Convert grouped arrays (`taskGroups()` / `groupedPrs()`) into a flat discriminated-union row array (`{ kind: "header", key, title, count } | { kind: "item", key, item }`) and render with `<List each={rows()} keyExtractor={(r) => r.key}>`.
   - Preserve every `accessibilityLabel` and `hintRef` registration.

**Verify**: `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` → exit 0, all tests pass.

## Test plan

- Add tests in `desktop/App.test.tsx`:
  - `PaneErrorBoundary` catches a throwing child component, renders the fallback error message, and recovers when clicking `"Retry"`.
  - Existing conversation streaming, Flash hint, task list, and PR list tests in `App.test.tsx` all pass unchanged against `<List>`, `<Button>`, and `<Toolbar>`.
- Verification: `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` → exit 0.

## Done criteria

- [ ] `<ErrorBoundary>` wraps root app and main content/inspector panes with working recovery fallback
- [ ] `Menu.setApplicationMenu` registers standard macOS App/Edit/View/Window menus
- [ ] All `<View role="button">` (17) and `<View role="toolbar">` (10) replaced with NSH `<Button>` and `<Toolbar>`
- [ ] `WorkspaceConversation` transcript, `TasksView` list, and `PullRequestView` list use virtualized `<List>` with no cell-recycling state leaks
- [ ] `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` exits 0
- [ ] No files outside the in-scope list are modified (`git status`)
- [ ] `plans/README.md` status row updated (unless reviewer manages index)

## STOP conditions

Stop and report back (do not improvise) if:
- Replacing a `<View role="button">` row with `<Button>` would create a nested `<Button>` inside `<Button>` that breaks click routing in NSH — restructure the row into sibling interactive targets or stop and report.
- NSH `<List>` in `nsh test` lacks full support for `accessibilityLabel`, `scrollToEnd`, or variable-height `RichMessage` cells causing test failures or broken auto-scroll — verify `<List>` behavior on `WorkspaceConversation` first; if NSH `<List>` does not support variable-height streaming chat cells cleanly, keep `TasksView` + `PullRequestView` on `<List>` and report the `<List>` limitation on `WorkspaceConversation`.
- `Menu.setApplicationMenu` throws in headless `nsh test` without a mock guard.

## Maintenance notes

- Because `<List>` recycles cells, any future collapsible/stateful card added inside `WorkspaceConversation`, `TasksView`, or `PullRequestView` must store per-item state in a parent `Set`/`Map` keyed by item ID, never in cell-local `signal(...)`.
- `FileTree.tsx` → `<Tree>` and `CommandPalette.tsx` → `<Command>` are intentionally tracked in Plan 008 (Wave 3) so they can be done alongside view decomposition.
