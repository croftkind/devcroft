# Plan 001: Fix artifact jumplist Back-trap regression and add desktop checks + clippy to CI

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md` — unless a reviewer dispatched you and told you they
> maintain the index.
>
> **Drift check (run first)**: `git diff --stat b5ba2a7..HEAD -- desktop/screens/WorkspaceLayout.tsx desktop/App.test.tsx .github/workflows/ci.yml`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P1
- **Effort**: S
- **Risk**: LOW
- **Depends on**: none
- **Category**: bug, dx, tests
- **Planned at**: commit `b5ba2a7`, 2026-12-13

## Why this matters

Currently `.github/workflows/ci.yml` only tests the Rust host workspace (`crates/*`). The desktop app (`desktop/` — excluded from root `Cargo.toml`) has zero CI coverage for TypeScript typechecking (`nsh check`), desktop UI tests (`nsh test`), desktop Rust unit tests (`desktop/Cargo.toml`), or `clippy`. Because of that blind spot, a pre-existing failure in `desktop/App.test.tsx` (`"Navigation Phase 1 review regressions..."`) slipped into `main` when the Liquid Glass redesign replaced the Artifacts gallery with an auto-selecting master-detail view — which also introduced a real UX bug where pressing `mod+[` (Back) from the auto-selected first artifact gets trapped on `"artifacts"` instead of returning to the previous page. Fixing the jumplist replacement, updating the test, and wiring desktop + `clippy` into CI restores a green 93/93 desktop suite and prevents regressions going forward.

## Current state

- `desktop/screens/WorkspaceLayout.tsx:1869-1873` — auto-selects the first artifact whenever `page() === "artifacts"` and `!hasArtifactSelection()`:
  ```ts
  effect(() => {
    if (page() !== "artifacts" || hasArtifactSelection()) return;
    const first = activeArtifacts()[0];
    if (first) untracked(() => openArtifact(artifactWorkspaceId(), first.artifactId, first.latestRev));
  });
  ```
- `desktop/screens/WorkspaceLayout.tsx:2798-2814` — records jumplist history and replaces placeholder `sessions` entries when `conversationId` resolves, but does **not** replace placeholder `artifacts` entries when `artifactId` auto-selects:
  ```ts
  effect(() => {
    const loc = currentJumpLocation();
    if (!loc) return;
    pushJumpLocation(loc, {
      replaceIfSamePrefix: (current) => (
        current.page === "sessions"
        && loc.page === "sessions"
        && current.workspaceId === loc.workspaceId
        && current.entryId === loc.entryId
        && current.tool === loc.tool
        && current.diffMode === loc.diffMode
        && current.diffAttemptId === loc.diffAttemptId
        && !current.conversationId
        && Boolean(loc.conversationId)
      ),
    });
  });
  ```
- `desktop/screens/WorkspaceLayout.tsx:5160-5164` — confirms the Artifacts page no longer has an unselected gallery grid; its unselected fallback literally reads `"No artifacts in this workspace"`.
- `desktop/App.test.tsx:6620-6629` — failing test expects the old pre-Liquid-Glass empty Artifacts gallery (`expect(app.shows("Unique artifact body marker")).toBe(false)` fails at line `6624`):
  ```ts
  // Finding 1: Restore empty Artifacts gallery by clearing selection on Back.
  await app.press("label:Chat");
  await app.press("label:Workspace Artifacts");
  await app.waitFor("label:Rollout Plan");
  expect(app.shows("Unique artifact body marker")).toBe(false);
  await app.press("label:Rollout Plan");
  await app.waitFor("Unique artifact body marker");
  await app.keyboard.press("mod+[");
  await app.waitUntil(() => !app.shows("Unique artifact body marker"));
  ```
- `.github/workflows/ci.yml:1-20` — runs only Rust host `fmt`, `test`, `checkout_bench`, and `scripts/test_preview_install.py` on `[macos-15, ubuntu-24.04]`, with no Cargo cache, no `clippy`, no `desktop/Cargo.toml` checks, and no `nsh` checks.
- `mise.toml:1-15` — pins `rust = "1.98.0"`, `zig = "0.17.0"`, and `github:longbridge/nsh = "0.9.0"`.
- `desktop/Cargo.toml:1-8` — standalone `[workspace]` with 4 Rust test modules (`bridge.rs`, `workspaces.rs`, `terminal.rs`, `mermaid.rs`).

## Commands you will need

| Purpose | Command | Expected on success |
|---|---|---|
| Rust format | `cargo fmt --all -- --check` | exit 0 |
| Desktop Rust format | `cargo fmt --manifest-path desktop/Cargo.toml -- --check` | exit 0 |
| Rust workspace tests | `cargo test --workspace --locked` | exit 0 |
| Desktop Rust tests | `cargo test --manifest-path desktop/Cargo.toml --locked` | exit 0 |
| Clippy (host) | `cargo clippy --workspace --all-targets --locked` | exit 0 (inspect warnings before gating with `-D warnings`) |
| Desktop typecheck | `cd desktop && mise exec -- nsh check App.tsx` | exit 0 |
| Desktop UI tests | `cd desktop && mise exec -- nsh test App.test.tsx` | exit 0, 93/93 pass |
| Coexistence check | `mise run test-coexistence` | exit 0 |

## Scope

**In scope** (the only files you should modify):
- `desktop/screens/WorkspaceLayout.tsx`
- `desktop/App.test.tsx`
- `.github/workflows/ci.yml`

**Out of scope** (do NOT touch):
- `mise.toml` — toolchain pins stay as-is (`rust 1.98.0`, `zig 0.17.0`, `nsh 0.9.0`).
- `desktop/screens/ArtifactView.tsx` — artifact rendering itself is working as intended.
- Fixing unrelated clippy warnings across the repo (if clippy emits existing warnings, add clippy to CI without `-D warnings` or only gate new warnings, and report existing warnings in Maintenance notes).

## Git workflow

- Branch: `advisor/001-fix-artifact-restore-regression-and-add-desktop-ci`
- Commit message style (imperative summary, matching `git log`): e.g. `Fix artifact jumplist Back behavior and add desktop checks to CI`
- Do NOT push or open a PR unless instructed.

## Steps

### Step 1: Fix the Artifacts jumplist Back-trap in `WorkspaceLayout.tsx`

In `desktop/screens/WorkspaceLayout.tsx:2801-2813`, extend `replaceIfSamePrefix` in the `pushJumpLocation` effect so that when `page === "artifacts"` auto-populates `artifactId` on the same workspace, it replaces the transient `{ page: "artifacts", artifactId: undefined }` jumplist entry (mirroring the existing `sessions` rule right above it):

```ts
    pushJumpLocation(loc, {
      replaceIfSamePrefix: (current) => (
        (
          current.page === "sessions"
          && loc.page === "sessions"
          && current.workspaceId === loc.workspaceId
          && current.entryId === loc.entryId
          && current.tool === loc.tool
          && current.diffMode === loc.diffMode
          && current.diffAttemptId === loc.diffAttemptId
          && !current.conversationId
          && Boolean(loc.conversationId)
        )
        || (
          current.page === "artifacts"
          && loc.page === "artifacts"
          && current.workspaceId === loc.workspaceId
          && !current.artifactId
          && Boolean(loc.artifactId)
        )
      ),
    });
```

Also verify lines `2858-2868` (`restoreJumpLocation` for `targetPage === "artifacts"`): keep clearing `selectedArtifact.set(null)` when `!loc.artifactId` (this remains valid when restoring an empty workspace with zero artifacts).

**Verify**: `cd desktop && mise exec -- nsh check App.tsx` → exit 0.

### Step 2: Update the Artifacts Back-restore test in `desktop/App.test.tsx`

Update lines `6620-6629` in `desktop/App.test.tsx` to test the redesigned auto-selecting Artifacts view + jumplist Back behavior:
1. Click `"label:Chat"`, then `"label:Workspace Artifacts"`.
2. Assert `"label:Rollout Plan"` appears and `"Unique artifact body marker"` auto-loads (confirming auto-select).
3. Press `mod+[` once and assert `!app.shows("Unique artifact body marker")` (confirming Back returns cleanly to `"Chat"` without getting trapped on `"artifacts"`).
4. Leave the Wiki empty-destination restore test immediately below (`lines 6630-6638`) completely untouched.

**Verify**: `cd desktop && mise exec -- nsh test App.test.tsx` → exit 0 with **all tests passing (0 failures)**.

### Step 3: Check `desktop/Cargo.toml` fmt, test, and `clippy` locally

Before editing `.github/workflows/ci.yml`, run the exact commands locally to verify what passes cleanly:
1. `cargo fmt --manifest-path desktop/Cargo.toml -- --check`
2. `cargo test --manifest-path desktop/Cargo.toml --locked`
3. `cargo clippy --workspace --all-targets --locked`

If `cargo fmt --manifest-path desktop/Cargo.toml -- --check` or `cargo clippy` fails on pre-existing code, do **not** run mass reformatting across out-of-scope files — note the exact failure and only gate commands that are currently green (or run clippy without `-D warnings` if warnings exist).

**Verify**: `cargo test --manifest-path desktop/Cargo.toml --locked` → exit 0.

### Step 4: Expand `.github/workflows/ci.yml` with Cargo caching, `clippy`, and a `desktop` job

Update `.github/workflows/ci.yml`:
1. In the existing `host` job:
   - Add `Swatinem/rust-cache@v2` (pinned to a major version matching `actions/checkout@v4` style) after installing the Rust toolchain.
   - Add `--component clippy` to `rustup toolchain install 1.98.0 --profile minimal --component rustfmt --component clippy`.
   - Run `cargo +1.98.0 clippy --workspace --all-targets --locked` (with `-- -D warnings` ONLY if Step 3 passed with zero warnings; otherwise without `-D warnings`).
2. Add a `desktop` job running on `macos-15` (since `desktop/Cargo.toml` depends on `nsh-platform-apple` / `nsh-platform-macos`):
   - `actions/checkout@v4`
   - `jdx/mise-action@v2` (or install `zig 0.17.0`, `rust 1.98.0`, and `nsh 0.9.0` matching `mise.toml`)
   - `Swatinem/rust-cache@v2` with `workspaces: desktop -> target`
   - `cargo +1.98.0 fmt --manifest-path desktop/Cargo.toml -- --check` (only if green in Step 3)
   - `cargo +1.98.0 test --manifest-path desktop/Cargo.toml --locked`
   - `cd desktop && nsh check App.tsx` (via `mise exec -- nsh check App.tsx` if using `mise-action`)
   - `cd desktop && nsh test App.test.tsx` (via `mise exec -- nsh test App.test.tsx`)

**Verify**: Validate `.github/workflows/ci.yml` is valid YAML (`python3 -c "import yaml; yaml.safe_load(open('.github/workflows/ci.yml'))"` or `ruby -ryaml -e "YAML.load_file('.github/workflows/ci.yml')"`) → exit 0.

## Test plan

- Existing test updated: `"Navigation Phase 1 review regressions: empty restore, stale wiki query, custom leader collision, async jump ordering, and checkpoint diff history"` in `desktop/App.test.tsx:6620-6629`.
- Full suite verification:
  - `cargo fmt --all -- --check` → exit 0
  - `cargo test --workspace --locked` → exit 0
  - `cargo test --manifest-path desktop/Cargo.toml --locked` → exit 0
  - `mise run test-coexistence` → exit 0
  - `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` → exit 0, 100% pass (0 failures)

## Done criteria

- [ ] `cd desktop && mise exec -- nsh test App.test.tsx` exits 0 with 0 failed tests
- [ ] `cd desktop && mise exec -- nsh check App.tsx` exits 0
- [ ] `cargo test --workspace --locked` and `cargo test --manifest-path desktop/Cargo.toml --locked` both exit 0
- [ ] `.github/workflows/ci.yml` parses as valid YAML and includes `desktop` job (`nsh check`, `nsh test`, desktop Rust tests) + Cargo caching + `clippy`
- [ ] No files outside the in-scope list are modified (`git status`)
- [ ] `plans/README.md` status row updated (unless reviewer manages index)

## STOP conditions

Stop and report back (do not improvise) if:
- `desktop/screens/WorkspaceLayout.tsx:1869-1873` or `2798-2814` no longer matches the excerpts above.
- Updating `replaceIfSamePrefix` still leaves `mod+[` trapped on `"artifacts"` (e.g., `openArtifact` triggers an extra history push on a second microtask).
- `cargo test --manifest-path desktop/Cargo.toml --locked` fails due to a real desktop Rust test regression.
- Fixing CI requires modifying source files outside `.github/workflows/ci.yml` to silence clippy/fmt errors.

## Maintenance notes

- Keep `mise.toml` as the single source of truth for Rust/Zig/NSH versions; if `jdx/mise-action` is used in the `desktop` job, version bumps in `mise.toml` automatically propagate to CI.
- Once any pre-existing clippy warnings are cleaned up, upgrade the CI clippy step to `-- -D warnings`.
