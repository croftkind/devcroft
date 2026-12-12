# Plan 007: Prune dead desktop code, obsolete milestone probes, and stale docs

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md` — unless a reviewer dispatched you and told you they
> maintain the index.
>
> **Drift check (run first)**: `git diff --stat 366541f..HEAD -- desktop/screens/AgentModelSelector.tsx desktop/screens/artifactSandbox.ts desktop/screens/hostUtils.ts desktop/screens/fontScale.tsx desktop/screens/navigation/hintRegistry.ts desktop/App.test.tsx desktop/README.md desktop/probes/ crates/host/examples/ docs/milestone-1-findings.md docs/milestone-3-feasibility.md crates/agent-runtime/src/codex.rs crates/agent-runtime/src/context.rs`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P2
- **Effort**: S
- **Risk**: LOW
- **Depends on**: none
- **Category**: tech-debt
- **Planned at**: commit `366541f`, 2026-12-13

## Why this matters

Per `AGENTS.md` ("Keep the codebase lean. When replacing an implementation or retiring a prototype/spike, delete the obsolete code instead of leaving dead branches or fallback paths behind"), ~3,200+ lines of obsolete prototype/spike files remain in the repository after the Session & Task and Liquid Glass redesigns:
- `desktop/screens/AgentModelSelector.tsx` has zero callers and does not even typecheck (imports deleted symbols from `workspaceModels.ts`).
- `desktop/screens/artifactSandbox.ts` is an obsolete iframe sandbox replaced by native `WKWebView` (`desktop/src/artifact_webview.rs`), kept alive only by a dead probe and one stale test.
- Three Rust milestone probe examples (~2,772 LOC) and `desktop/probes/milestone3/` (~113 LOC) are unmaintained spikes that still compile under `--all-targets`.
- `desktop/README.md` falsely states that `App.tsx` is an in-memory demo with pending host integration, and two doc-comments in `crates/agent-runtime` still describe removed Seatbelt sandboxing and `task_main`.

Removing this dead weight shrinks the codebase, eliminates misleading docs/tests, and speeds up Rust `--all-targets` builds.

## Current state

- **Dead desktop files**:
  - `desktop/screens/AgentModelSelector.tsx:4` — imports deleted symbols (`modelIds`, `models`, `providerIds`, `selectModel`, `ModelId`, `ModelSelection`, `ProviderId`) from `./workspaceModels`; 0 importers anywhere in repo.
  - `desktop/screens/artifactSandbox.ts` — 0 production importers; only imported by `desktop/probes/milestone3/App.tsx:4` and `desktop/App.test.tsx:53-57` (tested at `App.test.tsx:3148-3165`).
- **Unused desktop exports**:
  - `desktop/screens/hostUtils.ts:76-85` — `export function labelToTaskState` (0 callers).
  - `desktop/screens/fontScale.tsx:104-106` — `export function setAppFontScale` (0 callers; `setAppFontPreset` and `stepAppFontScale` are used instead).
  - `desktop/screens/navigation/hintRegistry.ts:126-143` — `export function registerHintTarget` and `export function useHintTarget` (0 callers; `hintRef` is used everywhere).
- **Obsolete milestone probes** (all verified unreferenced by CI, `mise.toml`, or `scripts/`):
  - `crates/host/examples/milestone1_probes.rs` (2,052 lines)
  - `crates/host/examples/codex_m2_4_probe.rs` (390 lines)
  - `crates/host/examples/milestone3_fixture.rs` (330 lines)
  - `desktop/probes/` (entire directory: `milestone3/App.tsx`, `nsh.json`, `tsconfig.json`, `assets/check.png`)
  - **KEEP** `crates/host/examples/checkout_bench.rs` — it IS executed by `.github/workflows/ci.yml:19`!
- **Stale docs & comments**:
  - `desktop/README.md:1-8`:
    ```markdown
    # Devcroft Next desktop

    `App.tsx` opens the native NSH demo. Task conversations, agent approvals, diffs,
    editor buffers, workspace settings, and terminal output use sample data held
    in memory. From this directory, run `mise exec -- nsh run`.

    The Rust bridge in `src/` still targets the earlier host protocol. The demo
    build uses the TSX entry by itself while the host integration is pending.
    ```
  - `docs/milestone-1-findings.md` and `docs/milestone-3-feasibility.md` — historical feasibility logs referencing the deleted probe binaries and removed OS sandboxing.
  - `crates/agent-runtime/src/codex.rs:1323-1328` — stale doc-comment referencing `GranularAskForApproval` and "host-admitted Seatbelt writable roots" (stranded above `build_codex_turn_input`).
  - `crates/agent-runtime/src/context.rs:202` — doc-comment referring to removed `task_main`.

## Commands you will need

| Purpose | Command | Expected on success |
| --- | --- | --- |
| Root format check | `cargo fmt --all -- --check` | exit 0 |
| Rust workspace tests + examples | `cargo test --workspace --locked` | exit 0, all tests pass |
| Checkout bench compile/run check | `cargo check --locked -p devcroft-next-host --example checkout_bench` | exit 0 |
| Coexistence checks | `mise run test-coexistence` | exit 0 |
| Desktop TS check | `cd desktop && mise exec -- nsh check App.tsx` | exit 0, no errors |
| Desktop TS tests | `cd desktop && mise exec -- nsh test App.test.tsx` | exit 0, all tests pass |

## Scope

**In scope** (the only files you should modify or delete):
- Delete:
  - `desktop/screens/AgentModelSelector.tsx`
  - `desktop/screens/artifactSandbox.ts`
  - `desktop/probes/` (entire directory)
  - `crates/host/examples/milestone1_probes.rs`
  - `crates/host/examples/codex_m2_4_probe.rs`
  - `crates/host/examples/milestone3_fixture.rs`
  - `docs/milestone-1-findings.md`
  - `docs/milestone-3-feasibility.md`
- Modify:
  - `desktop/App.test.tsx` (remove `artifactSandbox` import and obsolete test at lines 53–57, 3148–3166)
  - `desktop/screens/hostUtils.ts` (remove unused `labelToTaskState`)
  - `desktop/screens/fontScale.tsx` (remove unused `setAppFontScale`)
  - `desktop/screens/navigation/hintRegistry.ts` (remove unused `registerHintTarget` and `useHintTarget`)
  - `desktop/README.md` (rewrite to match actual architecture & commands)
  - `crates/agent-runtime/src/codex.rs` (clean stale Seatbelt comment at lines 1323–1328)
  - `crates/agent-runtime/src/context.rs` (update stale `task_main` doc-comment at line 202)

**Out of scope** (do NOT touch):
- `crates/host/examples/checkout_bench.rs` — actively run in `.github/workflows/ci.yml:19`.
- `desktop/src/artifact_webview.rs` and `desktop/screens/ArtifactHtmlPreview.tsx` — the live production HTML artifact renderer.
- `crates/host/migrations/**` and `crates/protocol/**` — schema/RPC pruning belongs to its own focused plan.

## Git workflow

- Branch: `advisor/007-prune-dead-desktop-code-and-obsolete-probes`
- Commit message style: `Remove dead desktop modules, obsolete milestone probes, and stale docs`
- Do NOT push or open a PR unless instructed.

## Steps

### Step 1: Verify zero remaining callers before deleting dead desktop code

Run quick sanity greps to confirm nothing new started calling these symbols since `366541f`:
- `grep -rn 'AgentModelSelector\|artifactSandbox\|labelToTaskState\|setAppFontScale\|registerHintTarget\|useHintTarget' desktop/ crates/ scripts/ docs/`
Confirm the only matches are the definitions themselves plus `desktop/probes/milestone3/App.tsx` and `desktop/App.test.tsx:53-57, 3148-3165`. (If any other caller exists, STOP!)

Delete:
- `desktop/screens/AgentModelSelector.tsx`
- `desktop/screens/artifactSandbox.ts`
- `desktop/probes/`

Remove:
- `artifactSandbox` import (`desktop/App.test.tsx:53-57`) and the `"sandboxed artifact bridge builds hardened srcdoc and parses selection messages"` test (`desktop/App.test.tsx:3148-3166`).
- `labelToTaskState` from `desktop/screens/hostUtils.ts:76-85`.
- `setAppFontScale` from `desktop/screens/fontScale.tsx:104-106` (also remove `nearestPresetIndexByFactor` ONLY if `setAppFontScale` was its sole caller — verify with grep first!).
- `registerHintTarget` and `useHintTarget` from `desktop/screens/navigation/hintRegistry.ts:126-143` (verify `hintRef` does not call them; `hintRef` writes directly to `targets`).

**Verify**: `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` → exit 0, all tests pass.

### Step 2: Delete obsolete Rust milestone probe examples and stale milestone docs

Run a sanity grep first:
- `grep -rn 'milestone1_probes\|codex_m2_4_probe\|milestone3_fixture\|milestone-1-findings\|milestone-3-feasibility' .github/ mise.toml scripts/ README.md docs/ crates/`
Confirm no CI workflow, `mise.toml` task, or script references them. (If any active link in `README.md` or `docs/` points to `milestone-1-findings.md` or `milestone-3-feasibility.md`, remove that stale link or STOP if it's in an out-of-scope file.)

Delete:
- `crates/host/examples/milestone1_probes.rs`
- `crates/host/examples/codex_m2_4_probe.rs`
- `crates/host/examples/milestone3_fixture.rs`
- `docs/milestone-1-findings.md`
- `docs/milestone-3-feasibility.md`

**Verify**: `cargo test --workspace --locked && cargo check --locked -p devcroft-next-host --example checkout_bench` → exit 0.

### Step 3: Rewrite `desktop/README.md` and clean stale doc-comments in `crates/agent-runtime`

1. Rewrite `desktop/README.md` cleanly (~25 lines) to document:
   - What `desktop/` actually is: the NSH 0.9.0 native desktop client (`App.tsx` + `screens/`) and its Rust bridge (`src/`, embedding `devcroft-next-client` gRPC client, local `libghostty-vt` terminal renderer, Mermaid/resvg renderer, and native sandboxed `WKWebView` HTML artifact preview).
   - How to run it in the isolated dev sandbox (`mise run dev` from repo root, or `mise run dev -- --fresh`).
   - Exact verification commands from `AGENTS.md`:
     ```sh
     mise exec -- nsh check App.tsx
     mise exec -- nsh test App.test.tsx
     cargo test --manifest-path Cargo.toml --locked
     ```
2. In `crates/agent-runtime/src/codex.rs:1323-1328`: inspect the doc-comment above `build_codex_turn_input` and remove the stale `GranularAskForApproval` / "host-admitted Seatbelt writable roots" text (replacing with a concise 1-line comment describing what `build_codex_turn_input` actually builds, or deleting the stranded comment).
3. In `crates/agent-runtime/src/context.rs:202`: update the stale `task_main` doc-comment to say `session_main`.

**Verify**:
- `cargo fmt --all -- --check` → exit 0
- `cargo test --workspace --locked` → exit 0
- `mise run test-coexistence` → exit 0
- `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` → exit 0

## Test plan

- No new runtime behavior is introduced; verification relies on proving all existing Rust workspace, coexistence, and desktop checks/tests remain green after deletion and cleanup:
  - `cargo test --workspace --locked`
  - `cargo check --locked -p devcroft-next-host --example checkout_bench`
  - `mise run test-coexistence`
  - `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx`

## Done criteria

- [ ] `AgentModelSelector.tsx`, `artifactSandbox.ts`, `desktop/probes/`, `milestone1_probes.rs`, `codex_m2_4_probe.rs`, `milestone3_fixture.rs`, `docs/milestone-1-findings.md`, and `docs/milestone-3-feasibility.md` are deleted
- [ ] `crates/host/examples/checkout_bench.rs` is still present and compiles
- [ ] `grep -rn 'AgentModelSelector\|artifactSandbox\|labelToTaskState\|setAppFontScale\|registerHintTarget\|useHintTarget' desktop/` returns no matches
- [ ] `desktop/README.md` accurately describes the NSH + gRPC host client and verification commands
- [ ] `cargo fmt --all -- --check` exits 0
- [ ] `cargo test --workspace --locked` exits 0
- [ ] `mise run test-coexistence` exits 0
- [ ] `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` exits 0
- [ ] `plans/README.md` status row updated

## STOP conditions

Stop and report back (do not improvise) if:
- Any grep in Step 1 or Step 2 discovers an active production caller, CI job, or script referencing any file/symbol slated for deletion.
- Deleting `docs/milestone-*.md` leaves a broken link in an out-of-scope doc (`README.md`, `docs/devcroft-v2-architecture.md`, `docs/devcroft-ux.md`) — report the exact link before editing out-of-scope docs.
- `crates/host/examples/checkout_bench.rs` fails to compile.

## Maintenance notes

- Follow-up test coverage for the live HTML artifact preview (`desktop/screens/ArtifactHtmlPreview.tsx` and `desktop/src/artifact_webview.rs`) is tracked separately in the audit (finding #24) now that the misleading obsolete `artifactSandbox.ts` test is gone.
- Also note from the audit that `.github/workflows/ci.yml` does not yet run `nsh check` / `nsh test` or compile `desktop/Cargo.toml`; adding desktop checks to CI will catch future dead/untypechecked files like `AgentModelSelector.tsx` automatically.
