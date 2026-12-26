# Plan 009 (Wave 3): Configure NSH `nsh.json` theme tokens and replace hardcoded hex colors across `desktop/screens/`

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md` — unless a reviewer dispatched you and told you they
> maintain the index.
>
> **Drift check (run first)**: `git diff --stat b5ba2a7..HEAD -- desktop/nsh.json desktop/screens/`
> Note: if Plan 008 has already split `WorkspaceLayout.tsx` / `PullRequestView.tsx` / `WorkspaceConversation.tsx`, apply token replacements across the new subdirectories under `desktop/screens/` as well.

## Status

- **Priority**: P3
- **Effort**: M
- **Risk**: LOW
- **Depends on**: plans/008-decompose-desktop-god-views.md (recommended — cleaner diffs on decomposed screen files)
- **Category**: tech-debt, dx
- **Planned at**: commit `b5ba2a7`, 2026-12-13

## Why this matters

`desktop/nsh.json` currently sets only `"appearance": "dark"` with **no `"theme"` token block**, while `desktop/screens/` contains **3,693 hardcoded hex color literals** spanning **1,188 unique hex values** across 51 files (`PullRequestView.tsx`: 426, `SettingsView.tsx`: 362, `WorkspaceConversation.tsx`: 347, `WorkspaceLayout.tsx`: 290, etc.). Many of those 1,188 hex values are near-duplicates differing by 1–3 RGB steps (e.g., `#16161c`, `#17171d`, `#18181f`, `#1a1a20`). Defining Devcroft's palette in `desktop/nsh.json` using NSH 0.9.0's 32 semantic design tokens makes NSH native widgets (`TextView`, `Button`, `Tree`, `List`, `Toolbar`, `Command`, Liquid Glass surfaces) automatically match custom screens, dramatically improves visual consistency, and unblocks future light/high-contrast theme support.

## Current state

- `desktop/nsh.json:1-13` — sets `"appearance": "dark"`, `"window"`, `"rust": "."`; no `"theme"` block.
- `desktop/.nsh/types/nsh/tokens.d.ts:1-39` — defines NSH 0.9.0's 32 semantic tokens usable in Tailwind utility classes (`bg-background`, `text-foreground`, `bg-card`, `text-muted-foreground`, `border-border`, `bg-primary`, `bg-secondary`, `bg-accent`, `text-destructive`, `bg-sidebar`, `border-sidebar-border`, `text-chart-1..5`, etc.).
- Hardcoded hex distribution across `desktop/screens/` at `b5ba2a7`:
  - Total: 3,693 occurrences, 1,188 unique hex values across 51/70 files.
  - Top hotspots: `PullRequestView.tsx` (426), `SettingsView.tsx` (362), `WorkspaceConversation.tsx` (347), `WorkspaceLayout.tsx` (290), `OnboardingView.tsx` (193), `TasksView.tsx` (132), `SessionEditor.tsx` (126), `SessionDiff.tsx` (116), `SessionInspector.tsx` (115), `WorkspaceModelPicker.tsx` (111), `WorkspaceTerminal.tsx` (100).
- Intentional exceptions to preserve as explicit semantic palette constants (in a single `desktop/screens/palette.ts` file, NOT scattered hex):
  - Syntax / git diff tint colors (`added` green, `removed` red, `modified` amber) and brand/language file icon colors in `FileIcon.tsx`.

## Commands you will need

| Purpose | Command | Expected on success |
|---|---|---|
| Desktop typecheck | `cd desktop && mise exec -- nsh check App.tsx` | exit 0 |
| Desktop UI tests | `cd desktop && mise exec -- nsh test App.test.tsx` | exit 0, all pass |
| Count remaining raw hex | `grep -rnE '#[0-9a-fA-F]{3,8}' desktop/screens/ \| grep -v 'FileIcon\.tsx\|palette\.ts' \| wc -l` | near 0 (only documented exceptions) |

## Scope

**In scope** (the only files you should modify/create):
- `desktop/nsh.json`
- `desktop/screens/palette.ts` (create — small semantic status/diff/canvas color table for `<Canvas>` draws & status badges that aren't Tailwind classes)
- `desktop/screens/**/*.ts` and `desktop/screens/**/*.tsx`

**Out of scope** (do NOT touch):
- `desktop/screens/FileIcon.tsx` — brand/language icon colors (Rust orange, TS blue, Python yellow, etc.) are intentionally language-specific.
- Adding a full light-mode theme toggle UI (keep `"appearance": "dark"`; this plan establishes the token foundation so light mode becomes a small `nsh.json` addition later).
- Any Rust files under `crates/` or `desktop/src/`.

## Git workflow

- Branch: `advisor/009-adopt-nsh-theme-tokens-and-eliminate-hardcoded-hex`
- Commit in clear batches: (1) `desktop/nsh.json` theme block + `palette.ts`, (2) shared UI primitives (`workspaceUI.tsx`, `RichMessage.tsx`, `WorkspaceLayout` / shell), (3) feature views (`PullRequestView`, `WorkspaceConversation`, `TasksView`, `SessionDiff`, `SessionInspector`, `SessionEditor`, `WorkspaceTerminal`, `SettingsView`, `OnboardingView`, remaining views).
- Do NOT push or open a PR unless instructed.

## Steps

### Step 1: Audit `desktop/.nsh/types/nsh/tokens.d.ts` and define the dark `"theme"` block in `desktop/nsh.json`

1. Read `desktop/.nsh/types/nsh/tokens.d.ts` and NSH's `nsh.json` schema/docs in `desktop/.nsh/` to confirm the exact JSON key format for `"theme"` tokens in `desktop/nsh.json`.
2. Map Devcroft's dominant dark surfaces and ink values (from `WorkspaceLayout.tsx`, `RichMessage.tsx`, `workspaceUI.tsx`) to NSH's semantic tokens:
   - Surfaces: `background`, `card`, `popover`, `sidebar`, `muted`, `secondary`, `accent`
   - Text: `foreground`, `card-foreground`, `muted-foreground`, `sidebar-foreground`, `primary-foreground`
   - Borders & inputs: `border`, `input`, `ring`, `sidebar-border`
   - Semantic accents: `primary` (Devcroft blue accent), `destructive` (error red), `chart-1..5` (status colors)
3. Create `desktop/screens/palette.ts` for the small set of non-Tailwind colors needed by `<Canvas>` draws (`Spinner`, `ContextRing`, `TaskProgress`, `Icon`) and git diff line highlights (reading/mirroring the same token palette rather than ad-hoc hex strings).

**Verify**: `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` → exit 0.

### Step 2: Migrate shared shell & primitive components first

Replace raw `bg-[#...]`, `text-[#...]`, `border-[#...]`, `hover:bg-[#...]` classes with semantic token classes (`bg-card`, `bg-muted`, `text-foreground`, `text-muted-foreground`, `border-border`, `bg-primary`, `text-destructive`, `bg-sidebar`, etc.) in:
- `desktop/screens/workspaceUI.tsx`
- `desktop/screens/RichMessage.tsx`
- `desktop/screens/WorkspaceLayout.tsx` (and `desktop/screens/workspace/*` if Plan 008 landed)
- `desktop/screens/WorkspaceSwitcher.tsx`, `WorkspaceModelPicker.tsx`, `WorkspaceInbox.tsx`, `ComposerStatus.tsx`

**Verify**: `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` → exit 0.

### Step 3: Migrate feature screens in batches

Migrate the remaining screens under `desktop/screens/` in small verifiable batches:
1. `PullRequestView.tsx` (+ `pullRequests/*`), `SessionPullRequests.tsx`
2. `WorkspaceConversation.tsx` (+ `conversation/*`), `GeneralChatsView.tsx`
3. `TasksView.tsx`, `SessionDiff.tsx`, `SessionInspector.tsx`, `SessionEditor.tsx`, `WorkspaceTerminal.tsx`, `ArtifactView.tsx`, `WikiView.tsx`, `ToolsView.tsx`
4. `SettingsView.tsx`, `OnboardingView.tsx`, and remaining small files under `desktop/screens/`

Preserve translucent Liquid Glass styling (`bg-card/80`, `border-border/60`, etc.) wherever opacity modifiers were used with 8-digit hex (`#rrggbbaa`).

**Verify**: After each batch, run `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` → exit 0.

### Step 4: Audit remaining hex literals

Run `grep -rnE '#[0-9a-fA-F]{3,8}' desktop/screens/ | grep -v 'FileIcon\.tsx\|palette\.ts'` and verify remaining raw hex count is minimized (ideally 0 outside `FileIcon.tsx` and `palette.ts`, or document any intentional exception like user-avatar/provider brand colors in `palette.ts`).

**Verify**: `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` → exit 0.

## Test plan

- All existing `desktop/App.test.tsx` tests must pass with zero regressions.
- Manual visual spot-check (recommended when opening the PR): launch `mise run preview` and inspect Chat, Artifacts, Diff, PRs, Tasks, Wiki, Terminal, and Settings to confirm Liquid Glass contrast and readability match or improve upon the pre-token palette.

## Done criteria

- [ ] `desktop/nsh.json` defines Devcroft's semantic `"theme"` token palette
- [ ] `desktop/screens/palette.ts` centralizes `<Canvas>` and diff/status palette constants
- [ ] Hardcoded hex count outside `FileIcon.tsx` and `palette.ts` reduced from 3,693 to ~0 (≥ 95% reduction)
- [ ] `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` exits 0
- [ ] No files outside the in-scope list are modified (`git status`)
- [ ] `plans/README.md` status row updated (unless reviewer manages index)

## STOP conditions

Stop and report back (do not improvise) if:
- `nsh check App.tsx` rejects the `"theme"` block format in `desktop/nsh.json` (verify exact supported key names in `desktop/.nsh/` before migrating screens).
- Opacity modifiers on token classes (e.g., `bg-card/80`) are not supported by NSH 0.9.0's Tailwind compiler — verify with `nsh check` in Step 1 before mass-replacing `#rrggbbaa` classes.

## Maintenance notes

- Once all screens use semantic tokens, adding a Light appearance or High Contrast theme only requires defining a second token map in `desktop/nsh.json` (and checking `palette.ts` for dark/light variants).
- Avoid re-introducing arbitrary `bg-[#...]` classes in new screens; prefer semantic tokens or add a named entry to `palette.ts`.
