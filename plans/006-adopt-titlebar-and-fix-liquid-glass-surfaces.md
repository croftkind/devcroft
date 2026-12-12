# Plan 006: Adopt `<TitleBar>` across top-edge headers and fix Liquid Glass surface misuse

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md` — unless a reviewer dispatched you and told you they
> maintain the index.
>
> **Drift check (run first)**: `git diff --stat 366541f..HEAD -- desktop/screens/WorkspaceLayout.tsx desktop/screens/TasksView.tsx desktop/screens/PullRequestView.tsx desktop/screens/ArtifactView.tsx desktop/screens/SessionInspector.tsx desktop/screens/WorkspaceInbox.tsx desktop/screens/WorkspaceSwitcher.tsx desktop/screens/UsageLimitsPopover.tsx desktop/screens/ComposerStatus.tsx desktop/screens/WorkspaceModelPicker.tsx desktop/screens/workspaceUI.tsx desktop/App.test.tsx`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P1
- **Effort**: M
- **Risk**: LOW
- **Depends on**: none
- **Category**: tech-debt
- **Planned at**: commit `366541f`, 2026-12-13

## Why this matters

Two NSH 0.9.0 / Liquid Glass issues degrade the daily-driver macOS feel:
1. Eleven top-edge headers hand-roll `<View desktop={{ windowDrag: true }}>` instead of using NSH's `<TitleBar>` component. When the sidebar is collapsed in Tasks, Pull Requests, or Artifacts, the sidebar-toggle button collides directly with macOS traffic lights, and none of these bars get native double-click-to-zoom or animated full-screen inset transitions. Meanwhile, the one `<TitleBar>` in `WorkspaceLayout.tsx:4496` manually adds `paddingLeft: titleBar().left + 8`, doubling `<TitleBar>`'s built-in inset.
2. Several Liquid Glass elements misuse `glassControlStyle` (`glassEffect: "regular interactive"`, which swells on press and clips content regardless of `overflow`) on non-interactive badges or opaque-background containers (occluding the glass), while floating popups/menus in `WorkspaceInbox`, `WorkspaceSwitcher`, `UsageLimitsPopover`, `ComposerStatus`, `WorkspaceModelPicker`, and `PullRequestView` still use flat opaque chrome instead of `glassPopupClass` + `glassStyle`.

## Current state

- **NSH 0.9.0 `<TitleBar>` contract** (`desktop/.nsh/types/nsh/base.d.ts:5584-5590`):
  > The row of a window's own title bar (with `titleBar: { style: "hidden" }`). Pressing and dragging it moves the window, double clicking it does what the system's title bar does; the controls inside it still take their presses. It is as tall as the window's title bar area (`titleBar().height`) at least and lays its children out in a row; it adds padding at the left and right edges only where it overlaps the system's window controls, in the current window (`<Window>`), including after entering or leaving full screen.
- **NSH 0.9.0 Liquid Glass contract** (`desktop/.nsh/types/nsh/types.d.ts:365-368`):
  > `glassEffect?: "none" | "regular" | "clear" | "regular interactive" | "clear interactive"` — `interactive` after the material lets the glass react to presses on macOS 27+ (it swells and highlights under the pointer, and clips its content to the glass shape regardless of `overflow`); elsewhere it is the plain material.
  > `glassTintColor?: ColorValue` — A tint of the glass material (`glassEffect`); has no effect without glass.
- **Shared Liquid Glass primitives** (`desktop/screens/workspaceUI.tsx:5-15`):
  ```ts
  export const toolbarButtonClass = "h-7 shrink-0 flex-row items-center justify-center gap-1.5 rounded-full border border-transparent px-2.5 hover:bg-[#ffffff14] selected:bg-[#ffffff1f] focus-visible:border-[#819bf6]";
  export const glassControlClass = `${toolbarButtonClass} border-[#ffffff20] bg-[#25252766]`;
  export const glassPopupClass = "overflow-hidden rounded-2xl border border-[#ffffff26] bg-[#222224b3] shadow-xl";
  export const glassStyle = { glassEffect: "regular", backdropFilter: "blur(20px)", borderCurve: "continuous" } satisfies ViewStyle;
  export const glassControlStyle = { ...glassStyle, glassEffect: "regular interactive" } satisfies ViewStyle;
  ```
- **Manual `windowDrag` headers & doubled `<TitleBar>` inset**:
  - `desktop/screens/TasksView.tsx:520` (`<View desktop={{ windowDrag: true }} class="h-[52px] shrink-0 flex-row items-center gap-1.5 px-3">`) & `696` (task inspector header).
  - `desktop/screens/PullRequestView.tsx:1940` (PR list top bar), `2762` (PR review chat header), `2920` (PR review detail top bar).
  - `desktop/screens/ArtifactView.tsx:170` (Artifact viewer top bar).
  - `desktop/screens/SessionInspector.tsx:614-616` (manual `windowDrag`, `minHeight: titleBar().height`, `paddingRight: titleBar().right + 10`).
  - `desktop/screens/WorkspaceLayout.tsx:3769` (Artifact chat header), `3882-3885` (`WorkspaceSidebarHeader`), `4406-4411` (`SessionColumnToolbar`), `4472-4479` (top split header), and `4496-4499` (`<TitleBar ... style={{ paddingLeft: titleBar().left + 8, paddingRight: titleBar().right + 8, ... }}>`).
- **Liquid Glass misuse & unmigrated floating popups**:
  - `desktop/screens/PullRequestView.tsx:1943` — non-interactive `<View class={`${glassControlClass} h-8 gap-2`} style={glassControlStyle}>` ("Pull Requests" badge) uses `"regular interactive"`.
  - `desktop/screens/PullRequestView.tsx:2926-2940` — composite `<View class="... bg-[#19191f] ..." style={glassControlStyle}>` paints an opaque background over glass AND uses `"regular interactive"` while wrapping a nested `<Button>` ("All PRs").
  - `desktop/screens/WorkspaceInbox.tsx:259-277` — popover uses flat dark gradient (`bg-[linear-gradient(to_bottom,#222228,#14141b)]` without `glassStyle`), and trigger overrides `glassControlStyle` with opaque `bg-[#2c2110]` / `bg-[#12261e]` instead of `glassTintColor`.
  - `desktop/screens/WorkspaceSwitcher.tsx:42-43` — sets `backdropFilter: "blur(20px)"` without `glassEffect: "regular"` and opaque gradient background.
  - Other flat popovers: `PullRequestView.tsx:2949`, `UsageLimitsPopover.tsx:119`, `ComposerStatus.tsx:89`, `WorkspaceModelPicker.tsx:18`.

## Commands you will need

| Purpose | Command | Expected on success |
| --- | --- | --- |
| Desktop TS check | `cd desktop && mise exec -- nsh check App.tsx` | exit 0, no errors |
| Desktop TS tests | `cd desktop && mise exec -- nsh test App.test.tsx` | exit 0, all tests pass |

## Scope

**In scope** (the only files you should modify):
- `desktop/screens/workspaceUI.tsx`
- `desktop/screens/WorkspaceLayout.tsx`
- `desktop/screens/TasksView.tsx`
- `desktop/screens/PullRequestView.tsx`
- `desktop/screens/ArtifactView.tsx`
- `desktop/screens/SessionInspector.tsx`
- `desktop/screens/WorkspaceInbox.tsx`
- `desktop/screens/WorkspaceSwitcher.tsx`
- `desktop/screens/UsageLimitsPopover.tsx`
- `desktop/screens/ComposerStatus.tsx`
- `desktop/screens/WorkspaceModelPicker.tsx`
- `desktop/App.test.tsx`

**Out of scope** (do NOT touch, even though they look related):
- Replacing `<Button>` / `<View role="button">` or migrating tabs to `<Tabs>` — tracked separately.
- Converting hardcoded hex colors to `nsh.json` theme tokens — tracked separately.
- Changing modal `<Dialog>` layouts (`CommandPalette`, `CodeSearchDialog`, `CreateWorkspaceDialog`) — keep this plan scoped to top-edge `<TitleBar>`s and floating glass controls/popups.

## Git workflow

- Branch: `advisor/006-adopt-titlebar-and-fix-liquid-glass-surfaces`
- Commit message style: `Adopt NSH TitleBar across top headers and fix Liquid Glass surfaces`
- Do NOT push or open a PR unless instructed.

## Steps

### Step 1: Add a non-interactive `glassSurfaceClass` helper in `desktop/screens/workspaceUI.tsx`

In `desktop/screens/workspaceUI.tsx:5-16`:
- Keep `glassControlClass`, `glassPopupClass`, `glassStyle`, and `glassControlStyle`.
- Export a non-interactive pill surface class (no `hover:`/`selected:` button affordances) for read-only header badges and composite pills that contain buttons inside them:
  ```ts
  export const glassPillClass = "h-8 shrink-0 flex-row items-center gap-1.5 rounded-full border border-[#ffffff20] bg-[#25252766] px-2.5";
  ```
  (Pair `glassPillClass` with `glassStyle` — `"regular"`, NOT `"regular interactive"`.)

**Verify**: `cd desktop && mise exec -- nsh check App.tsx` → exit 0.

### Step 2: Replace manual `windowDrag` top-edge headers with `<TitleBar>` and remove doubled inset padding

Import `TitleBar` from `"nsh/base"` in each file below and replace the manual top-edge `windowDrag` bars:

1. **`desktop/screens/TasksView.tsx`**:
   - Line 520: Replace `<View desktop={{ windowDrag: true }} class="h-[52px] shrink-0 flex-row items-center gap-1.5 px-3">` with `<TitleBar class="h-[52px] shrink-0 items-center gap-1.5 px-3">`. (When the sidebar collapses, `<TitleBar>` automatically adds left inset padding for macOS traffic lights!)
   - Line 696: When `inspectorDocked()` is true, render `<TitleBar class="h-[52px] shrink-0 items-center justify-center">`; when floating (`!inspectorDocked()`), keep a plain `<View class="h-[52px] shrink-0 flex-row items-center justify-center">` (no window drag on an overlay drawer).
2. **`desktop/screens/PullRequestView.tsx`**:
   - Line 1940: Replace `<View desktop={{ windowDrag: true }} class="h-[52px] shrink-0 flex-row items-center gap-1.5 px-3">` with `<TitleBar class="h-[52px] shrink-0 items-center gap-1.5 px-3">`.
   - Line 2920: Replace `<View desktop={{ windowDrag: true }} class="min-h-[52px] min-w-0 flex-row flex-wrap items-center gap-1.5 py-2">` with `<TitleBar class="min-h-[52px] min-w-0 flex-wrap items-center gap-1.5 py-2">`.
   - Line 2762: When `chatDocked()` is true, use `<TitleBar class="h-[52px] shrink-0 items-center gap-1.5 border-b border-[#24242a] px-3">`; when overlay (`!chatDocked()`), use `<View ...>` without `windowDrag`.
3. **`desktop/screens/ArtifactView.tsx`**:
   - Line 170: Replace `<View desktop={{ windowDrag: true }} class="h-[52px] shrink-0 flex-row items-center gap-2 bg-[#09090b] px-2.5">` with `<TitleBar class="h-[52px] shrink-0 items-center gap-2 bg-[#09090b] px-2.5">`.
4. **`desktop/screens/SessionInspector.tsx`**:
   - Lines 614–616: When `props.columnHeader && !props.overlay`, render `<TitleBar class="h-[52px] shrink-0 items-center justify-center gap-1 px-2.5">` (dropping the manual `minHeight: titleBar().height, paddingRight: titleBar().right + 10` style override and unused `titleBar` import if no longer referenced); otherwise render `<View class="h-[52px] shrink-0 flex-row items-center justify-center gap-1 px-2.5">`.
5. **`desktop/screens/WorkspaceLayout.tsx`**:
   - Line 4496–4499: On the existing `<TitleBar>`, remove `paddingLeft: titleBar().left + 8` and `paddingRight: titleBar().right + 8` (replace with `px-2` in `class` so `<TitleBar>` adds the traffic-light inset itself without doubling it!).
   - Line 3769 (`ArtifactChat`): use `<TitleBar>` when `inspectorDocked()` is true, plain `<View>` when floating overlay.
   - Line 3882 (`WorkspaceSidebarHeader`): when `columnTitleBar()` is true, use `<TitleBar class="h-[52px] shrink-0 items-center pr-2">` (removing manual `minHeight`/`paddingLeft: titleBar().left`); otherwise keep `<View class="h-9 shrink-0 flex-row items-center px-2">`.
   - Line 4406 (`SessionColumnToolbar`): replace `<View desktop={{ windowDrag: true }} ...>` with `<TitleBar class="h-[52px] shrink-0 items-center gap-2 px-2.5">` (removing manual `minHeight`/`paddingLeft`/`paddingRight` geometry math!).
   - Line 4472–4479 (top split header when `sessionSurfaceOpen() && sidebarDocked()`): remove `desktop={{ windowDrag: true }}` from the outer wrapper and use `<TitleBar class="h-[52px] items-center pr-2">` inside the sidebar column header (line 4476), since `SessionColumnToolbar` already renders `<TitleBar>` on the right side!

**Verify**: `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` → exit 0.

### Step 3: Fix Liquid Glass misuse and unify floating popups onto `glassPopupClass` + `glassStyle`

1. **`desktop/screens/PullRequestView.tsx`**:
   - Line 1943 ("Pull Requests" static badge): switch from `class={`${glassControlClass} h-8 gap-2`} style={glassControlStyle}` to `class={`${glassPillClass} gap-2`} style={glassStyle}` (non-interactive glass).
   - Line 2926 (composite PR title pill wrapping the "All PRs" `<Button>`): remove opaque `bg-[#19191f]` and switch from `style={glassControlStyle}` to `class={`${glassPillClass} min-w-[150px] flex-1`}` + `style={glassStyle}` (translucent, non-interactive container glass so only the inner `<Button>` reacts to clicks).
   - Line 2949 (CI checks `<Popover>`): replace flat `popupClass="overflow-hidden rounded-[10px] border border-[#404047] bg-[#15151b] shadow-xl"` with `popupClass={glassPopupClass}` and merge `glassStyle` into `popupStyle`.
2. **`desktop/screens/WorkspaceInbox.tsx`**:
   - Lines 259–264 (Inbox `<Popover>`): replace flat gradient `popupClass` with `popupClass={glassPopupClass}` and merge `glassStyle` into `popupStyle`.
   - Lines 270–277 (Inbox trigger `<Button>`): when `!props.aboveTrigger`, remove opaque `bg-[#2c2110]` and `bg-[#12261e]` overrides and instead pass `glassTintColor` on `style`:
     ```ts
     style={props.aboveTrigger ? undefined : {
       ...glassControlStyle,
       ...(otherBlockedCount() > 0
         ? { glassTintColor: "#77521866" }
         : otherFinishedCount() > 0
           ? { glassTintColor: "#1f564166" }
           : {}),
     }}
     ```
     (Keep the subtle border color classes `border-[#775218]` / `border-[#1f5641]` as fallback cues.)
3. **`desktop/screens/WorkspaceSwitcher.tsx:42-43`**:
   - Replace flat gradient `popupClass` and bare `backdropFilter` with `popupClass={`${glassPopupClass} w-[276px] p-[5px]`}` and `popupStyle={glassStyle}`.
4. **`desktop/screens/UsageLimitsPopover.tsx:119`**, **`desktop/screens/ComposerStatus.tsx:89`**, and **`desktop/screens/WorkspaceModelPicker.tsx:18`**:
   - Inspect each popup's `popupClass` / `popupStyle` and align them onto `glassPopupClass` + `glassStyle` (keeping their existing `width` / `maxHeight` overrides merged into `popupStyle`).

**Verify**:
- `cd desktop && mise exec -- nsh check App.tsx` → exit 0
- `cd desktop && mise exec -- nsh test App.test.tsx` → exit 0
- `grep -rn 'windowDrag' desktop/screens/` → 0 matches across the 5 migrated top-bar screens!

### Step 4: Verify no regressions in desktop tests and add targeted assertions

In `desktop/App.test.tsx`, verify all existing layout, Tasks, Pull Requests, Artifacts, and Inbox tests pass. Add a concise test checking that the Inbox trigger button, PR header, and Tasks header still render their accessible labels cleanly when the sidebar is toggled closed and open.

**Verify**: `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` → exit 0, all tests pass.

## Test plan

- Existing suite in `desktop/App.test.tsx` covering WorkspaceLayout, TasksView, PullRequestView, ArtifactView, SessionInspector, WorkspaceInbox, and WorkspaceSwitcher.
- Add a focused test toggling sidebar collapsed/expanded across Sessions, Tasks, Pull Requests, and Artifacts to confirm headers/controls remain accessible and interactive under `<TitleBar>`.
- Manual visual smoke check (recommended when running `mise run dev` locally): collapse sidebar on Tasks, PRs, and Artifacts and verify the sidebar toggle sits clear of macOS traffic lights, double-clicking the top bar zooms the window, and popups show translucent Liquid Glass.

## Done criteria

- [ ] `cd desktop && mise exec -- nsh check App.tsx` exits 0
- [ ] `cd desktop && mise exec -- nsh test App.test.tsx` exits 0
- [ ] `grep -rn 'windowDrag' desktop/screens/TasksView.tsx desktop/screens/PullRequestView.tsx desktop/screens/ArtifactView.tsx desktop/screens/SessionInspector.tsx desktop/screens/WorkspaceLayout.tsx` returns no matches
- [ ] `PullRequestView.tsx:1943` and `2926` use `glassStyle` (`"regular"`) rather than `glassControlStyle` (`"regular interactive"`), and line 2926 has no opaque `bg-[#19191f]`
- [ ] `WorkspaceInbox.tsx`, `WorkspaceSwitcher.tsx`, `UsageLimitsPopover.tsx`, `ComposerStatus.tsx`, `WorkspaceModelPicker.tsx`, and `PullRequestView.tsx:2949` popups use `glassPopupClass` + `glassStyle`
- [ ] No files outside the in-scope list are modified (`git status`)
- [ ] `plans/README.md` status row updated

## STOP conditions

Stop and report back (do not improvise) if:
- `TitleBar` fails `nsh check` with a prop mismatch (e.g. `flex-wrap` or `style` restriction) — check `desktop/.nsh/types/nsh/base.d.ts:5584-5590` and report.
- Replacing `<View desktop={{ windowDrag: true }}>` with `<TitleBar>` breaks a test selector or accessibility query in `desktop/App.test.tsx` that expects a specific parent role/structure.
- Any cited line in "Current state" has drifted significantly since `366541f`.

## Maintenance notes

- Rule of thumb for Liquid Glass in NSH 0.9.0:
  - Interactive single buttons/controls → `glassControlClass` + `glassControlStyle` (`"regular interactive"`).
  - Non-interactive pills or containers holding child buttons → `glassPillClass` + `glassStyle` (`"regular"`).
  - Floating popovers/menus → `glassPopupClass` + `glassStyle` (`"regular"`).
  - Status coloring on glass → `glassTintColor` (never an opaque `bg-[#...]` fill).
- All top-edge window headers should use `<TitleBar>` so macOS traffic-light insets, full-screen animation, and double-click-to-zoom stay consistent automatically.
