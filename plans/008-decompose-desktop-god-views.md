# Plan 008 (Wave 3): Decompose desktop god views and adopt NSH `<Tree>` & `<Command>`

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md` — unless a reviewer dispatched you and told you they
> maintain the index.
>
> **Drift check (run first)**: `git diff --stat b5ba2a7..HEAD -- desktop/screens/WorkspaceLayout.tsx desktop/screens/PullRequestView.tsx desktop/screens/WorkspaceConversation.tsx desktop/screens/FileTree.tsx desktop/screens/EditorFileList.tsx desktop/screens/SessionDiff.tsx desktop/screens/navigation/CommandPalette.tsx`
> If any in-scope file changed since this plan was written (especially after Plans 001/004), review current line ranges before proceeding.

## Status

- **Priority**: P2
- **Effort**: L
- **Risk**: MED
- **Depends on**: plans/004-adopt-nsh-error-boundary-menus-buttons-and-list.md (recommended — avoids merge churn on `WorkspaceLayout.tsx`, `PullRequestView.tsx`, `WorkspaceConversation.tsx`)
- **Category**: tech-debt, dx
- **Planned at**: commit `b5ba2a7`, 2026-12-13

## Why this matters

Three desktop screen files have grown into multi-thousand-line monoliths that mix host event subscriptions, jumplist navigation, sidebar/header rendering, dialogs, and domain sub-views:
- `desktop/screens/WorkspaceLayout.tsx` (**5,647 lines**)
- `desktop/screens/PullRequestView.tsx` (**3,346 lines**)
- `desktop/screens/WorkspaceConversation.tsx` (**2,297 lines**)

Meanwhile, two custom UI widgets duplicate built-in NSH 0.9.0 virtualized primitives already used elsewhere in the app:
- `desktop/screens/FileTree.tsx` recursively mounts `<View>` trees inside `<Scroll>` instead of using NSH `<Tree>` (already adopted in `ToolsView.tsx:197` and `WikiView.tsx:540`).
- `desktop/screens/navigation/CommandPalette.tsx` (~400 lines) reimplements a custom filtered list inside `<Scroll>` instead of NSH `<Command>`.

Splitting the god views into cohesive modules and adopting `<Tree>` + `<Command>` makes UI iteration fast and eliminates custom keyboard/scroll maintenance.

## Current state

- **Desktop god views (`wc -l` at `b5ba2a7`)**:
  - `desktop/screens/WorkspaceLayout.tsx` — 5,647 lines (owns workspace/session state, gRPC event stream + coalescing, jumplist history, keyboard shortcuts, sidebar overlay + docked sidebar, header/TitleBar + dialogs, Artifact welcome/thread sub-views, and main page router).
  - `desktop/screens/PullRequestView.tsx` — 3,346 lines (owns PR list/grouping, PR detail/diff viewer, review thread/draft comments, watch rules modal, and merge/check status panels).
  - `desktop/screens/WorkspaceConversation.tsx` — 2,297 lines (owns transcript grouping, tool/thinking/delegation cards, approval/runtime request prompts, and composer integration).
- **Custom widgets duplicating NSH 0.9.0 primitives**:
  - `desktop/screens/FileTree.tsx:82-133` — recursive `<View>` tree used by `EditorFileList.tsx:38` and `SessionDiff.tsx:661`. Compare with NSH `<Tree>` (`desktop/.nsh/types/nsh/base.d.ts:5741-5795`) already used cleanly in `desktop/screens/ToolsView.tsx:197` and `desktop/screens/WikiView.tsx:540`.
  - `desktop/screens/navigation/CommandPalette.tsx:353` — custom `<Scroll>`-based command palette. Compare with NSH `<Command>` (`desktop/.nsh/types/nsh/base.d.ts:3395-3458`: `items`, `query`, `filterable`, `loading`, `renderItem`, `renderGroup`, `onSelect`, `onHighlightChange`, `onQueryChange`, `onCancel`).

## Commands you will need

| Purpose | Command | Expected on success |
|---|---|---|
| Desktop typecheck | `cd desktop && mise exec -- nsh check App.tsx` | exit 0 |
| Desktop UI tests | `cd desktop && mise exec -- nsh test App.test.tsx` | exit 0, all pass |

## Scope

**In scope** (the only files you should modify/create):
- `desktop/screens/WorkspaceLayout.tsx` + extracted siblings under `desktop/screens/workspace/` (e.g., `WorkspaceSidebar.tsx`, `WorkspaceHeader.tsx`, `WorkspaceDialogs.tsx`, `useWorkspaceEvents.ts`, `useWorkspaceJumplist.ts`, `ArtifactSidebarPanes.tsx`)
- `desktop/screens/PullRequestView.tsx` + extracted siblings under `desktop/screens/pullRequests/` (e.g., `PrListPane.tsx`, `PrDetailPane.tsx`, `PrDiffAndComments.tsx`, `PrWatchRulesDialog.tsx`)
- `desktop/screens/WorkspaceConversation.tsx` + extracted siblings under `desktop/screens/conversation/` (e.g., `TranscriptCards.tsx`, `RuntimeRequestCard.tsx`, `DelegationCard.tsx`)
- `desktop/screens/FileTree.tsx`, `desktop/screens/EditorFileList.tsx`, `desktop/screens/SessionDiff.tsx`
- `desktop/screens/navigation/CommandPalette.tsx`
- `desktop/App.test.tsx` (only if internal imports changed — all accessibility labels & behaviors must remain 100% compatible!)

**Out of scope** (do NOT touch):
- Rust files under `crates/` or `desktop/src/`.
- Hardcoded hex color cleanup — deferred to Plan 009.
- `SettingsView.tsx` (2,284 lines) and `OnboardingView.tsx` (1,141 lines) — infrequently edited; split only if needed later.

## Git workflow

- Branch: `advisor/008-decompose-desktop-god-views`
- Commit per logical extraction (1. `FileTree` → `<Tree>`, 2. `CommandPalette` → `<Command>`, 3. `WorkspaceConversation` split, 4. `PullRequestView` split, 5. `WorkspaceLayout` split).
- Do NOT push or open a PR unless instructed.

## Steps

### Step 1: Migrate `desktop/screens/FileTree.tsx` to NSH `<Tree>`

Follow the existing `<Tree>` pattern in `desktop/screens/ToolsView.tsx:197` and `desktop/screens/WikiView.tsx:540`:
- Convert `FileTreeNode` to NSH `TreeItem` (`id`, `label`, `children`, metadata).
- Render `<Tree>` with `renderItem` showing `<FileLanguageIcon>`, filename, and diff status badges (`M`/`A`/`D`/`R`), preserving `accessibilityLabel`, `hintRef`, and selection/action callbacks in `EditorFileList.tsx` and `SessionDiff.tsx`.

**Verify**: `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` → exit 0.

### Step 2: Migrate `desktop/screens/navigation/CommandPalette.tsx` to NSH `<Command>`

Check `desktop/.nsh/types/nsh/base.d.ts:3395-3458` for `<Command>` props:
- Replace the custom `<Scroll>` + manual keyboard Up/Down/Enter/Escape state machine with `<Command>` (`filterable={false}` if Devcroft's prefix routing like `@`, `/`, `>` handles custom async/scoped filtering, letting `<Command>` handle virtualized list rendering, group headers, highlight navigation, and selection!).
- Preserve `"label:Search Command Palette"` and all prefix-search behaviors tested heavily in `desktop/App.test.tsx`.

**Verify**: `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` → exit 0.

### Step 3: Decompose `WorkspaceConversation.tsx` into `desktop/screens/conversation/`

Extract pure/cohesive subcomponents while keeping `WorkspaceConversation.tsx` as the orchestrating container (< 900 lines):
- `conversation/RuntimeRequestCard.tsx` (approval / question / escalation cards)
- `conversation/DelegationCard.tsx` (child thread / subagent cards)
- `conversation/TranscriptCards.tsx` (tool call groups, thinking blocks, message bubble chrome)

**Verify**: `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` → exit 0.

### Step 4: Decompose `PullRequestView.tsx` into `desktop/screens/pullRequests/`

Extract cohesive subcomponents while keeping `PullRequestView.tsx` < 900 lines:
- `pullRequests/PrWatchRulesDialog.tsx`
- `pullRequests/PrListPane.tsx`
- `pullRequests/PrDiffAndComments.tsx`
- `pullRequests/PrDetailPane.tsx`

**Verify**: `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` → exit 0.

### Step 5: Decompose `WorkspaceLayout.tsx` into `desktop/screens/workspace/`

Extract cohesive hooks and presentational panes while keeping `WorkspaceLayout.tsx` < 1,500 lines:
- `workspace/WorkspaceDialogs.tsx` (header dialogs, repo/session creation modals)
- `workspace/WorkspaceSidebar.tsx` (docked + overlay sidebar lists for sessions, artifacts, repos)
- `workspace/WorkspaceHeader.tsx` (top `<TitleBar>` controls and navigation tabs)
- `workspace/ArtifactSidebarPanes.tsx` (`ArtifactThread`, `ArtifactWelcome`, `ArtifactOriginControls`)
- `workspace/useWorkspaceEvents.ts` (workspace/inbox gRPC subscriptions + event coalescing)
- `workspace/useWorkspaceJumplist.ts` (`currentJumpLocation`, `pushJumpLocation`, `restoreJumpLocation`)

**Verify**: `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` → exit 0.

## Test plan

- Every test in `desktop/App.test.tsx` (including all Navigation Phase 1/2/3, Command Palette `@`/`/`/`>` prefix, Flash hints, EditorFileList, SessionDiff, PR review, and Conversation streaming tests) must pass with zero regressions.
- Verification: `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` → exit 0.

## Done criteria

- [ ] `FileTree.tsx` uses NSH `<Tree>` (virtualized)
- [ ] `CommandPalette.tsx` uses NSH `<Command>` with all prefix searches and tests passing
- [ ] `WorkspaceConversation.tsx` < 900 lines, `PullRequestView.tsx` < 900 lines, `WorkspaceLayout.tsx` < 1,500 lines
- [ ] `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` exits 0
- [ ] No files outside the in-scope list are modified (`git status`)
- [ ] `plans/README.md` status row updated (unless reviewer manages index)

## STOP conditions

Stop and report back (do not improvise) if:
- NSH `<Command>` does not support `accessibilityLabel="Search Command Palette"` on its input or breaks `app.type("label:Search Command Palette", ...)` in `App.test.tsx` — check `desktop/.nsh/types/nsh/base.d.ts:3395-3458` first, and stop/report if test harness semantics differ.
- NSH `<Tree>` cannot express a required `FileTree` interaction (e.g., per-row diff badge + Flash `hintRef`) without breaking `SessionDiff` or `EditorFileList` tests.
- Reactive signal ownership breaks when lifting hooks out of `WorkspaceLayout.tsx` (remember NSH reactive scopes: `effect` / `cleanup` inside extracted `use*` helpers must run synchronously inside the component setup scope, never inside an async callback).

## Maintenance notes

- NSH reactive primitives (`effect`, `computed`, `cleanup`) bind to the currently active owner scope — keep extracted `useWorkspaceEvents` / `useWorkspaceJumplist` functions synchronous setup calls inside `WorkspaceLayout`.
- Run Plan 009 (theme tokens) *after* this plan so color migrations happen against clean, small files instead of 5,600-line monoliths.
