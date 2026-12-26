# Plan 002: Adopt native streaming in `RichMessage`, cache Mermaid renders, and optimize `fontScale` / `Path2D` icons

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md` — unless a reviewer dispatched you and told you they
> maintain the index.
>
> **Drift check (run first)**: `git diff --stat b5ba2a7..HEAD -- desktop/screens/RichMessage.tsx desktop/src/mermaid.rs desktop/screens/fontScale.tsx desktop/screens/workspaceUI.tsx desktop/screens/FileIcon.tsx desktop/App.test.tsx`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P1
- **Effort**: M
- **Risk**: MED
- **Depends on**: plans/001-fix-artifact-restore-regression-and-add-desktop-ci.md (soft — green `App.test.tsx` baseline)
- **Category**: perf
- **Planned at**: commit `b5ba2a7`, 2026-12-13

## Why this matters

During active agent streaming, four unnecessary per-frame costs stack up in the desktop renderer:
1. `RichMessage.tsx` calls `TextView.parse(...)` and deep-clones the entire AST in `instrumentRichDocument` on every streamed token, passing `document={parsedDoc()}` (which defeats NSH 0.9.0's incremental streaming block diffing) and replacing code blocks with plain monochrome `<Text>` (losing NSH's built-in syntax highlighting).
2. `MermaidDiagram` / `desktop/src/mermaid.rs` re-parses, lays out, rasterizes (`usvg`+`resvg`), and PNG-encodes Mermaid diagrams on every render/remount with zero caching.
3. `fontScale.tsx` parses Tailwind class strings with regexes and allocates style override objects on every `<Text>`, `<Input>`, and `<TextView>` render even at the default `1.0` scale.
4. `Icon` (`workspaceUI.tsx`) and `FileLanguageIcon` (`FileIcon.tsx`) allocate fresh `new Path2D(...)` objects inside `<Canvas draw={...}>` on every paint.

Fixing all four delivers the biggest perceived smoothness win during daily agent conversations while keeping keyboard Flash hints (`f` / `yf`) and Mermaid tests 100% intact.

## Current state

- `desktop/screens/RichMessage.tsx:276-374`:
  - `parsedDoc` (`276-284`) calls `TextView.parse(source, { html: false, math: false, streaming: props.streaming }, mermaidExtension)` then `instrumentRichDocument(raw, richId)` on every reactive update, even while `props.streaming === true`.
  - `renderCodeBlock` (`317-358`) renders `<Scroll horizontal><View selectable><Text>{block.code}</Text></View></Scroll>` + manual `Copy` `<Button>`, losing NSH syntax highlighting.
  - `MermaidDiagram` (`219-248`) calls `DiagramRenderer.renderMermaid(source)` with no cache.
- `desktop/.nsh/types/nsh/base.d.ts:5480-5536`:
  - `TextView` accepts `markdown?: string | null` + `options={{ html: false, math: false, streaming: true }}` for incremental block-level streaming diffing.
  - Default code block rendering provides built-in syntax highlighting + `codeBlockActions={[{ id: "copy" }]}` (built-in copy button with transient check icon) + `codeBlockLanguageLabel?: boolean` + `onCodeBlockAction`.
- `desktop/App.test.tsx:7624-7738` — **Critical test contract**: asserts that on settled (non-streaming) messages, keyboard Flash hints (`yf` / `f`) find separate hint targets for fenced code blocks (`label === "code (rust)"`, yank copies `block.code`) and links (`label === "Rate Limit Docs"`, yank copies URL, activate opens URL). Also `desktop/App.test.tsx:1952-1985` mocks `DiagramRenderer.renderMermaid` and checks `"label:Mermaid diagram"`.
- `desktop/src/mermaid.rs:28-56` — `DiagramRenderer::render_mermaid` parses, layouts, rasterizes, and base64-encodes PNG on every call with no cache.
- `desktop/screens/fontScale.tsx:189-219, 282-319`:
  - `scaledTextStyle` (`189-219`) runs `parseClassMetrics` and `extractStyleMetrics` *before* checking `factor === 1`, and rounds fractional sizes like `text-[10.5px]` even at `factor === 1`.
  - `scaledTextViewStyles` (`282-319`) has no `factor === 1` fast path at all — allocates `Set` + override objects on every `<TextView>` render.
- `desktop/screens/workspaceUI.tsx:44-120` — `Icon` calls `new Path2D(iconPaths[props.name])` inside `draw` at line `116`.
- `desktop/screens/FileIcon.tsx:124-343` — `FileLanguageIcon` has 39 inline `new Path2D(...)` allocations and calls `classifyFileIcon(props.name)` inside `draw` (`line 131`).

## Commands you will need

| Purpose | Command | Expected on success |
|---|---|---|
| Desktop Rust format | `cargo fmt --manifest-path desktop/Cargo.toml -- --check` | exit 0 |
| Desktop Rust tests | `cargo test --manifest-path desktop/Cargo.toml --locked` | exit 0 |
| Desktop typecheck | `cd desktop && mise exec -- nsh check App.tsx` | exit 0 |
| Desktop UI tests | `cd desktop && mise exec -- nsh test App.test.tsx` | exit 0, all pass |

## Scope

**In scope** (the only files you should modify):
- `desktop/screens/RichMessage.tsx`
- `desktop/src/mermaid.rs`
- `desktop/screens/fontScale.tsx`
- `desktop/screens/workspaceUI.tsx`
- `desktop/screens/FileIcon.tsx`
- `desktop/App.test.tsx` (add regression tests for Mermaid caching & streaming `RichMessage`)

**Out of scope** (do NOT touch):
- `desktop/screens/WorkspaceConversation.tsx` — list virtualization is covered in Plan 004.
- `desktop/screens/navigation/hintRegistry.ts` — keep Flash hint contract unchanged.
- `desktop/screens/TasksView.tsx`, `ComposerStatus.tsx` — procedural canvas arcs without `Path2D`.

## Git workflow

- Branch: `advisor/002-native-streaming-richmessage-and-render-caching`
- Commit per logical step (1. `RichMessage` streaming + syntax highlighting, 2. Mermaid cache, 3. `fontScale` fast path, 4. `Path2D` caches).
- Do NOT push or open a PR unless instructed.

## Steps

### Step 1: Switch streaming `RichMessage` to native `markdown` prop and restore syntax highlighting for settled code blocks

In `desktop/screens/RichMessage.tsx`:
1. Compute `markdownSource = computed(() => props.onOpenWiki ? renderWikiLinks(props.markdown) : props.markdown)`.
2. **When `props.streaming` is true**:
   - Do **not** run `TextView.parse` or `instrumentRichDocument`!
   - Render `<TextView>` directly with `markdown={markdownSource()}`, `options={{ html: false, math: false, streaming: true }}`, `extensions={mermaidExtension}`, `renderCustom` (Mermaid only), `renderImage={renderImage}`, `codeBlockActions={[{ id: "copy" }]}`, `links="report"`, `onLinkPress={({ url }) => activateLink(url)}`.
   - This enables NSH 0.9.0's native incremental streaming block diffing + built-in syntax highlighting with zero per-token AST cloning.
3. **When `props.streaming` is false (settled message)**:
   - Keep `instrumentRichDocument` so Flash hints (`flashLink` and code block `hintRef`) continue passing `App.test.tsx:7624-7738`.
   - Replace the monochrome `<Scroll><View selectable><Text>{block.code}</Text></View></Scroll>` inside `renderCodeBlock` (`317-358`) with a `<View ref={hintRef(...)}>` wrapping an inner `<TextView selectable codeBlockActions={[{ id: "copy" }]} onCodeBlockAction={(e) => { if (e.id === "copy") showFlashToast(\`Copied ${label}\`, "success", 1600); }} document={{ blocks: [{ type: "codeBlock", language: block.language, code: block.code }] }} />` (without passing `renderCodeBlock` to the inner `<TextView>`). This gives native NSH syntax highlighting + built-in copy button with checkmark while preserving `hintRef` (`label`, `onActivate: copyCode`, `getYankText: () => block.code`).

**Verify**: `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` → exit 0, all tests pass (especially the Phase 3 Flash hints test at line 7624).

### Step 2: Add bounded caching for Mermaid renders (JS + Rust)

1. In `desktop/screens/RichMessage.tsx`: add a small module-level bounded `Map<string, string>` (e.g., max 64 entries, simple oldest-entry eviction via `keys().next().value`) keyed by `source` in `MermaidDiagram`:
   - Initialize `rendered` synchronously from cache if present (avoids flash back to raw code block on remount/scroll).
   - Skip `DiagramRenderer.renderMermaid(source)` on cache hit; populate cache on successful render.
   - Note: check `desktop/App.test.tsx:1952-1985` to ensure tests using different/repeated Mermaid sources still behave deterministically (if a test asserts `renderMermaid` call count across separate app instances, provide a small exported `clearMermaidCacheForTest()` or verify tests don't break).
2. In `desktop/src/mermaid.rs`: add a bounded cache (e.g., `Mutex<VecDeque<(String, String)>>` or `HashMap` + `VecDeque` capped at 64 entries, keyed by `source`) inside `render_mermaid` so repeated renders across view mounts don't re-run `usvg`/`resvg`/PNG encoding. Add a Rust unit test in `desktop/src/mermaid.rs` verifying cache hit returns the identical data URL without re-rasterizing.

**Verify**: `cargo test --manifest-path desktop/Cargo.toml --locked` and `cd desktop && mise exec -- nsh test App.test.tsx` → both exit 0.

### Step 3: Short-circuit `factor === 1` in `desktop/screens/fontScale.tsx`

In `desktop/screens/fontScale.tsx`:
1. In `scaledTextStyle` (`lines 189-219`): immediately return `style` when `factor === 1` (before calling `parseClassMetrics` or `extractStyleMetrics`):
   ```ts
   const factor = appFontScale();
   if (factor === 1) return style;
   ```
   Verify whether any caller relies on `scaledTextStyle` applying `defaultSize` when `factor === 1` — read `lines 189-255` carefully; if `defaultSize` was only needed to compute a scaled value when `factor !== 1`, returning `style` directly at `factor === 1` eliminates all regex parsing and object allocations at the default preset. (If a caller genuinely needs `defaultSize` injected at `factor === 1`, only guard the scaling path and skip regex when `!className`.)
2. In `scaledTextViewStyles` (`lines 282-319`): immediately return `styles` when `factor === 1`:
   ```ts
   const factor = appFontScale();
   if (factor === 1) return styles;
   ```

**Verify**: `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` → exit 0, all tests pass.

### Step 4: Cache `Path2D` instances in `workspaceUI.tsx` and `FileIcon.tsx`

1. In `desktop/screens/workspaceUI.tsx`: create a lazy `Map<IconName, Path2D>` (`getIconPath(name: IconName): Path2D`) so `Icon`'s `draw` callback reuses cached `Path2D` objects instead of calling `new Path2D(iconPaths[props.name])` on every paint.
2. In `desktop/screens/FileIcon.tsx`:
   - Hoist `classifyFileIcon(props.name)` outside the `draw` closure (or compute via `computed` / before `<Canvas>`) so filename classification doesn't rerun on every canvas paint.
   - Replace the 39 inline `new Path2D("...")` literals inside `FileLanguageIcon`'s `switch (kind)` with a lazy helper `cachedPath(d: string): Path2D` backed by a module-level `Map<string, Path2D>`.

**Verify**: `grep -rn "new Path2D" desktop/screens/workspaceUI.tsx desktop/screens/FileIcon.tsx` returns only the cache helper lines (at most 1 per file). Run `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` → exit 0.

## Test plan

- Rust unit test in `desktop/src/mermaid.rs`: verifies `render_mermaid` cache hit and eviction boundary.
- Desktop tests in `desktop/App.test.tsx`:
  - Verify existing Mermaid test (`line 1952`) and Flash hint test (`line 7624`) remain green.
  - Add a test confirming a `streaming={true}` `RichMessage` renders markdown incrementally without error and transitions cleanly to settled Flash-hintable links/code blocks when `streaming` becomes `false`.
- Verification: `cargo test --manifest-path desktop/Cargo.toml --locked` and `cd desktop && mise exec -- nsh test App.test.tsx` → all pass.

## Done criteria

- [ ] `RichMessage` passes `markdown={...}` directly to `<TextView>` when `streaming` is true and uses NSH native syntax highlighting for code blocks
- [ ] Both JS (`RichMessage.tsx`) and Rust (`desktop/src/mermaid.rs`) have bounded Mermaid render caches
- [ ] `fontScale.tsx` short-circuits `factor === 1` without regex parsing or object allocations
- [ ] `workspaceUI.tsx` and `FileIcon.tsx` reuse cached `Path2D` instances instead of allocating in `<Canvas draw>`
- [ ] `cargo fmt --manifest-path desktop/Cargo.toml -- --check` and `cargo test --manifest-path desktop/Cargo.toml --locked` exit 0
- [ ] `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` exits 0
- [ ] No files outside the in-scope list are modified (`git status`)
- [ ] `plans/README.md` status row updated (unless reviewer manages index)

## STOP conditions

Stop and report back (do not improvise) if:
- Nested `<TextView>` inside `renderCodeBlock` does not support `selectable` or breaks `App.test.tsx:7624-7738` (Flash yank of `code (rust)`).
- Short-circuiting `factor === 1` in `fontScale.tsx` changes font rendering or breaks any `App.test.tsx` assertion because a component relied on `defaultSize` injection.
- `nsh`'s runtime environment does not allow module-level `Path2D` instances to be reused across `<Canvas>` paints (e.g. if `Path2D` is tied to a canvas context).

## Maintenance notes

- If NSH later adds a built-in `renderLink` or `onLinkMount` hook on `<TextView>`, `instrumentRichDocument` can be deleted completely so settled messages also use `markdown={...}` directly.
- Mermaid cache eviction is FIFO/LRU capped at 64 entries (~a few MB of PNG base64 strings max); avoid unbounded growth.
