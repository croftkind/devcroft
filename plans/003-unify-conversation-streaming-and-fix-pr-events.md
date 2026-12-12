# Plan 003: Unify conversation streaming handlers and fix broken PR review live events

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md` — unless a reviewer dispatched you and told you they
> maintain the index.
>
> **Drift check (run first)**: `git diff --stat 366541f..HEAD -- desktop/screens/WorkspaceLayout.tsx desktop/screens/GeneralChatsView.tsx desktop/screens/PullRequestView.tsx desktop/screens/threadUiHelpers.ts desktop/App.test.tsx`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P1
- **Effort**: M
- **Risk**: MED
- **Depends on**: plans/002-coalesce-workspace-event-refreshes.md
- **Category**: bug
- **Planned at**: commit `366541f`, 2026-12-13

## Why this matters

Conversation live-event handling and attempt mutations (`cancelAttempt`, `retryAttempt`, `resolveUncertainAttempt`, `answerRequest`) are currently copy-pasted across three screens: `WorkspaceLayout.tsx`, `GeneralChatsView.tsx`, and `PullRequestView.tsx`. Because the copies drifted, `PullRequestView.tsx` listens for **non-existent host event names** (`assistant_delta`, `tool_started`, `tool_finished`, `timeline_item_created`, `attempt_status_changed`, `runtime_request_resolved`, `work_request_status_changed`), silently breaking live token streaming, tool-activity indicators, and mid-turn draft/timeline updates in PR review chats. Meanwhile, `GeneralChatsView.tsx` appends streaming tokens synchronously without `requestAnimationFrame` batching. Extracting one shared conversation stream/mutation module fixes PR review streaming immediately and eliminates 3-way drift.

## Current state

- **Canonical host event names** (emitted by `crates/host/src/orchestrator.rs`, `crates/host/src/threads.rs`, `crates/host/src/general_chats.rs`):
  - `"text_delta"` with payload `{ conversation_id: string, text: string }`
  - `"tool_activity"` with payload `{ conversation_id: string, summary: string }`
  - `"attempt_context_updated"` with payload handled by `applyContextUpdate(snapshot, env.payloadJson)`
  - `"timeline_item_added"`, `"attempt_started"`, `"attempt_acknowledged"`, `"attempt_cancelling"`, `"attempt_settled"`, `"attempt_uncertain"`, `"attempt_uncertain_resolved"`, `"runtime_request_created"`, `"runtime_request_answered"`, `"work_request_enqueued"`, `"work_request_retried"`, `"command_completed"`
- `desktop/screens/PullRequestView.tsx:562-608` — broken event names:
  ```ts
  if (event.kind === "assistant_delta") {
    try {
      const payload = JSON.parse(event.payloadJson) as { delta?: string };
      if (payload.delta) convStreamingText.update((prev) => prev + payload.delta);
    } catch {}
    return;
  }
  if (event.kind === "tool_started") { ... }
  if (event.kind === "tool_finished") { ... }
  if (
    event.kind === "timeline_item_created"
    || event.kind === "attempt_status_changed"
    || event.kind === "attempt_started"
    || event.kind === "attempt_acknowledged"
    || event.kind === "attempt_settled"
    || event.kind === "runtime_request_created"
    || event.kind === "runtime_request_resolved"
    || event.kind === "work_request_status_changed"
  ) { ... }
  ```
- `desktop/screens/GeneralChatsView.tsx:221-296` & `499-560` — synchronous `streamingText.set(untracked(streamingText) + delta)` per chunk (no `rAF` batching) plus duplicated `cancelAttempt`, `retryRequest`, `resolveUncertain`, `answerRequest` wrappers.
- `desktop/screens/WorkspaceLayout.tsx:1088-1153` — canonical `requestAnimationFrame`-batched `pendingText` delta accumulator and `toolActivityByConv` map.
- `desktop/screens/PullRequestView.tsx:2825-2836` — inline `ThreadHost.cancelAttempt` / `retryAttempt` / `resolveUncertainAttempt` / `answerRequest` calls.

**Repo conventions**:
- Shared thread/conversation UI utilities live alongside `desktop/screens/threadUiHelpers.ts`.
- Follow `AGENTS.md`: simple, minimal helper module—no over-engineered state machine or framework abstraction.

## Commands you will need

| Purpose | Command | Expected on success |
| --- | --- | --- |
| Desktop TS check | `cd desktop && mise exec -- nsh check App.tsx` | exit 0, no errors |
| Desktop TS tests | `cd desktop && mise exec -- nsh test App.test.tsx` | exit 0, all tests pass |

## Scope

**In scope** (the only files you should modify/create):
- `desktop/screens/conversationStream.ts` (create)
- `desktop/screens/WorkspaceLayout.tsx`
- `desktop/screens/GeneralChatsView.tsx`
- `desktop/screens/PullRequestView.tsx`
- `desktop/App.test.tsx`

**Out of scope** (do NOT touch, even though they look related):
- `crates/host/**` — host event names are the source of truth; do not rename host events.
- `desktop/screens/WorkspaceConversation.tsx` — its props stay unchanged.
- `desktop/screens/RichMessage.tsx` — Markdown rendering optimization is separate.

## Git workflow

- Branch: `advisor/003-unify-conversation-streaming-and-fix-pr-events`
- Commit message style: `Unify conversation stream helpers and fix PR review live events`
- Do NOT push or open a PR unless instructed.

## Steps

### Step 1: Create `desktop/screens/conversationStream.ts`

Create `desktop/screens/conversationStream.ts` containing:

1. **Canonical event-kind constants and parser**:
   ```ts
   export const CONVERSATION_LIFECYCLE_EVENTS = new Set<string>([
     "attempt_started",
     "attempt_acknowledged",
     "attempt_cancelling",
     "attempt_settled",
     "attempt_uncertain",
     "attempt_uncertain_resolved",
     "timeline_item_added",
     "runtime_request_created",
     "runtime_request_answered",
     "work_request_enqueued",
     "work_request_retried",
   ]);

   export const ATTEMPT_TERMINAL_EVENTS = new Set<string>([
     "attempt_settled",
     "attempt_uncertain",
     "attempt_uncertain_resolved",
   ]);
   ```
   Plus a safe `parseEventPayload(raw: string): Record<string, unknown>` helper and typed extractors:
   - `parseTextDelta(payload)`: returns `{ conversationId, text } | null` reading `payload.conversation_id` and `payload.text`.
   - `parseToolActivity(payload)`: returns `{ conversationId, summary } | null` reading `payload.conversation_id` and `payload.summary`.

2. **Shared `rAF`-batched streaming accumulator** `createStreamingBuffers()`:
   - Holds `streamingByConv = signal<Record<string, string>>({})`, `toolActivityByConv = signal<Record<string, string>>({})`, and an internal `pendingText = new Map<string, string>()` + `textFrame` handle.
   - Exposes:
     - `pushTextDelta(conversationId: string, text: string)` — appends to `pendingText` and schedules one `requestAnimationFrame` flush into `streamingByConv` (falls back to immediate flush if `requestAnimationFrame` is unavailable in a test environment).
     - `setToolActivity(conversationId: string, summary: string)` — updates `toolActivityByConv`.
     - `clearConversation(conversationId: string)` — cancels pending delta for that ID and clears both signals in `batch(...)`.
     - `resetAll()` — cancels `textFrame`, clears `pendingText`, resets both signals in `batch(...)`.
     - `textFor(conversationId: string): string` and `toolFor(conversationId: string): string`.
     - `dispose()` — cancels any scheduled `requestAnimationFrame`.

3. **Shared attempt-mutation helper** `createConversationActions(opts)`:
   - Accepts `{ scope: () => { workspaceId: string; profileId: string }, prefix: string, onAfter?: () => Promise<void> | void, onError: (msg: string) => void, setBusy?: (busy: boolean) => void, isCurrent?: () => boolean }`.
   - Exposes `cancelAttempt(attemptId)`, `retryRequest(requestId)`, `resolveUncertain(attemptId, resolution)`, and `answerRequest(runtimeRequestId, decision, answerJson)` calling `ThreadHost.*` with `nextCommandId(...)` and consistent error/busy handling.

**Verify**: `cd desktop && mise exec -- nsh check App.tsx` → exit 0.

### Step 2: Wire `PullRequestView.tsx` to `conversationStream.ts` (fixing broken live PR events)

In `desktop/screens/PullRequestView.tsx`:
1. Replace `convStreamingText` / `convToolActivity` signals with `const convStream = createStreamingBuffers()` (and call `convStream.dispose()` on unmount cleanup and `convStream.resetAll()` inside `resetReview` / `unsubscribe`).
2. Update `subscribeToConversation` (`PullRequestView.tsx:551-620`):
   - Handle `event.kind === "text_delta"` via `parseTextDelta(payload)` → `convStream.pushTextDelta(convId, text)`.
   - Handle `event.kind === "tool_activity"` via `parseToolActivity(payload)` → `convStream.setToolActivity(convId, summary)`. Also coalesce a `refreshDrafts(wsId, prId)` when `summary` indicates a draft/checkout tool or on `ATTEMPT_TERMINAL_EVENTS` / `timeline_item_added` / `pr_draft_*` events so new agent drafts appear live!
   - Replace the broken hardcoded event-kind list (`timeline_item_created`, `attempt_status_changed`, `runtime_request_resolved`, `work_request_status_changed`) with `CONVERSATION_LIFECYCLE_EVENTS.has(event.kind)` (plus `"pr_draft_upserted"` / `"pr_draft_deleted"` if emitted on the workspace scope).
   - Clear streaming/tool state via `convStream.clearConversation(convId)` on `ATTEMPT_TERMINAL_EVENTS.has(event.kind)`, and coalesce `ThreadHost.getConversation(...)` refreshes (e.g. 60ms trailing timer, cancelled on `unsubscribe`/`disposed`) so back-to-back events don't fire duplicate snapshot RPCs.
3. Replace the 4 inline `ThreadHost.*` callbacks at `PullRequestView.tsx:2825-2836` with `createConversationActions(...)`.

**Verify**: `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` → exit 0.

### Step 3: Wire `GeneralChatsView.tsx` and `WorkspaceLayout.tsx` to `conversationStream.ts`

1. In `desktop/screens/GeneralChatsView.tsx`:
   - Replace `streamingText` / `toolActivity` with `createStreamingBuffers()` (disposed in `cleanup`, reset on profile change).
   - Use `parseTextDelta`, `parseToolActivity`, `CONVERSATION_LIFECYCLE_EVENTS`, and `ATTEMPT_TERMINAL_EVENTS` inside `handleHostEvent`.
   - Replace the 4 duplicated attempt mutation functions (`cancelAttempt`, `retryRequest`, `resolveUncertain`, `answerRequest` at lines 499–560) with `createConversationActions(...)`.
2. In `desktop/screens/WorkspaceLayout.tsx`:
   - Replace the local `pendingText` / `textFrame` / `streamingByConv` / `toolActivityByConv` / `resetStreaming` block with `createStreamingBuffers()` (disposed in `cleanup`).
   - Use `parseTextDelta`, `parseToolActivity`, and `ATTEMPT_TERMINAL_EVENTS` in `handleWorkspaceEvent`.
   - If the `WorkspaceLayout` attempt mutation wrappers (`cancelAttempt`, `retryRequest`, `resolveUncertain`, `answerRequest`) match `createConversationActions`, delegate them through it (preserving any workspace-specific `refreshWorkspace`/`loadSession` follow-up via `onAfter`).

**Verify**: `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` → exit 0.

### Step 4: Add regression tests for PR review live streaming and unified streaming buffers

In `desktop/App.test.tsx`, add tests covering:
1. **PR review live streaming**: Opening a PR with an active review conversation and emitting host-canonical `"text_delta"` (`{ conversation_id, text }`), `"tool_activity"` (`{ conversation_id, summary }`), and `"attempt_settled"` (`{ conversation_id, status: "completed" }`) events renders streamed text live, shows tool activity, clears both on settlement, and refreshes the conversation snapshot & drafts.
2. **General Chats batched streaming**: Emitting multiple `"text_delta"` chunks in one tick updates the visible streamed reply cleanly and clears on `"attempt_settled"`.
3. Verify zero occurrences of the dead event names remain:
   `grep -rn 'assistant_delta\|tool_started\|tool_finished\|timeline_item_created\|attempt_status_changed\|runtime_request_resolved\|work_request_status_changed' desktop/screens/` → no matches.

**Verify**: `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` → exit 0, all tests pass including the new tests.

## Test plan

- New tests in `desktop/App.test.tsx`:
  - PR review conversation receives `"text_delta"`, `"tool_activity"`, `"timeline_item_added"`, `"runtime_request_answered"`, and `"attempt_settled"` live.
  - General chat receives batched `"text_delta"` and clears on `"attempt_settled"`.
- Verification: `cd desktop && mise exec -- nsh test App.test.tsx` → all pass.

## Done criteria

- [ ] `desktop/screens/conversationStream.ts` exists and is used by `WorkspaceLayout.tsx`, `GeneralChatsView.tsx`, and `PullRequestView.tsx`
- [ ] `grep -rn 'assistant_delta\|tool_started\|tool_finished\|timeline_item_created\|attempt_status_changed\|runtime_request_resolved\|work_request_status_changed' desktop/screens/` returns no matches
- [ ] `cd desktop && mise exec -- nsh check App.tsx` exits 0
- [ ] `cd desktop && mise exec -- nsh test App.test.tsx` exits 0 with new PR streaming tests passing
- [ ] No files outside the in-scope list are modified (`git status`)
- [ ] `plans/README.md` status row updated

## STOP conditions

Stop and report back (do not improvise) if:
- `PullRequestView.tsx:555-610` or `GeneralChatsView.tsx:221-296` no longer matches the excerpts above.
- `crates/host/src/orchestrator.rs` emits any event name different from `"text_delta"` / `"tool_activity"` / `CONVERSATION_LIFECYCLE_EVENTS` for `pr_review` conversations — verify before removing any branch.
- `requestAnimationFrame` behaves unexpectedly in `nsh test` (e.g. never flushes); check how `WorkspaceLayout.tsx:1098` already works in `App.test.tsx` and match that exact pattern.

## Maintenance notes

- Whenever a new conversation lifecycle event is added in `crates/host/src/orchestrator.rs` or `threads.rs`, add it once to `CONVERSATION_LIFECYCLE_EVENTS` in `desktop/screens/conversationStream.ts` so Sessions, General Chats, and PR Reviews stay in lockstep.
- `PullRequestView.tsx`'s `subscribeToConversation` currently ignores `onError` (`() => {}`); adding reconnect backoff (matching `WorkspaceLayout.tsx`) is a clean optional follow-up if PR chats stay open across host restarts.
