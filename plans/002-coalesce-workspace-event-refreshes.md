# Plan 002: Coalesce and filter workspace event refreshes in `WorkspaceLayout.tsx`

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md` — unless a reviewer dispatched you and told you they
> maintain the index.
>
> **Drift check (run first)**: `git diff --stat 366541f..HEAD -- desktop/screens/WorkspaceLayout.tsx desktop/App.test.tsx`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P1
- **Effort**: S
- **Risk**: LOW
- **Depends on**: plans/001-reuse-shared-host-client-channel.md (recommended, not strictly blocking)
- **Category**: perf
- **Planned at**: commit `366541f`, 2026-12-13

## Why this matters

In `WorkspaceLayout.tsx`, `handleWorkspaceEvent` falls through for every workspace event other than `text_delta`, `tool_activity`, `session_deleted`, and `attempt_context_updated`—including ephemeral `command_completed` events emitted on every shell command and events belonging to inactive background sessions—and immediately invokes both `refreshWorkspace(wsId)` and `loadSession(wsId, ...)`. Because `loadSession` fires 3 RPCs (`getSession`, `listConversations`, `getConversation`), a single agent turn executing 10 shell commands triggers 50–60 overlapping full-snapshot RPCs, causing visible UI jank and redundant Git/SQLite work on the host. Coalescing refreshes with a short trailing-edge timer and filtering refreshes by event scope eliminates the storm while preserving live updates.

## Current state

- `desktop/screens/WorkspaceLayout.tsx:943-984` — `loadSession` fires `WorkspaceHost.getSession` + `ThreadHost.listConversations` followed by `loadConversationSnapshot` (`ThreadHost.getConversation`).
- `desktop/screens/WorkspaceLayout.tsx:1061-1184` — `handleWorkspaceEvent` currently falls through unconditionally at lines 1162–1183:
  ```ts
  // Refresh workspace, active session, active conversation, diffs, and lock-aware editor buffers.
  void refreshWorkspace(wsId);
  const currentSession = activeSession();
  if (currentSession) {
    void loadSession(wsId, currentSession.summary.sessionId);
    if (
      env.kind === "session_repo_locks_changed"
      || env.kind === "session_checkout_changed"
      || env.kind === "attempt_settled"
      || env.kind === "attempt_uncertain_resolved"
      || env.kind === "file_saved"
    ) {
      void editorStore.refreshOpenBuffersForSession(wsId, currentSession.summary.sessionId);
      diffRefreshToken.update((n) => n + 1);
    }
  } else if (activeConversationId()) {
    void loadConversationSnapshot(wsId, activeConversationId());
  }

  if (env.kind === "file_saved") {
    void editorStore.refreshOpenBuffersForWorkspace(wsId);
  }
  ```
- Ephemeral host event `command_completed` is emitted by `crates/host/src/orchestrator.rs:3096-3118` on every completed shell command during an attempt and does not mutate workspace/session DB projections; `handleWorkspaceEvent` does not currently early-return for it.
- `desktop/App.test.tsx` tests workspace event handling and live updates using a mock `ThreadHost.subscribeEvents` harness.

**Repo conventions**:
- Use NSH's `cleanup(...)` or the component's existing `disposed` flag + timer clear helper (see `clearReconnectTimer` right above `handleWorkspaceEvent` in `desktop/screens/WorkspaceLayout.tsx`) so timers never fire after unmount or workspace switch.
- Follow `AGENTS.md`: keep the coalescing logic simple and predictable (~40 lines), no complex reactive scheduling libraries.

## Commands you will need

| Purpose | Command | Expected on success |
| --- | --- | --- |
| Desktop TS check | `cd desktop && mise exec -- nsh check App.tsx` | exit 0, no errors |
| Desktop TS tests | `cd desktop && mise exec -- nsh test App.test.tsx` | exit 0, all tests pass |

## Scope

**In scope** (the only files you should modify):
- `desktop/screens/WorkspaceLayout.tsx`
- `desktop/App.test.tsx`

**Out of scope** (do NOT touch, even though they look related):
- `desktop/screens/GeneralChatsView.tsx` and `desktop/screens/PullRequestView.tsx` — unified in `plans/003-unify-conversation-streaming-and-fix-pr-events.md`.
- `crates/host/src/orchestrator.rs` — do not change which events the host emits.
- `listDirtySessions` polling in `WorkspaceLayout.tsx:766-797` — handled in `plans/005-decouple-session-git-stats-and-dirty-polling.md`.

## Git workflow

- Branch: `advisor/002-coalesce-workspace-event-refreshes`
- Commit message style: `Coalesce and filter workspace event refreshes in WorkspaceLayout`
- Do NOT push or open a PR unless instructed.

## Steps

### Step 1: Parse event payload once and ignore non-structural ephemeral events

In `desktop/screens/WorkspaceLayout.tsx`, inside `handleWorkspaceEvent(wsId, env)`:
1. Early-return immediately for `env.kind === "command_completed"` (it is an ephemeral shell-command completion event that does not change persisted session, task, or workspace state).
2. Parse `env.payloadJson` once (safely inside a small helper `parseEventPayload(env.payloadJson)` returning `Record<string, unknown>`) so `session_id` and `conversation_id` can be extracted without repeating `JSON.parse` across branches.

**Verify**: `cd desktop && mise exec -- nsh check App.tsx` → exit 0.

### Step 2: Filter active-session / active-conversation refreshes by event target

In `handleWorkspaceEvent`:
1. Determine `eventSessionId` (string `payload.session_id` if present) and `eventConvId` (string `payload.conversation_id` if present).
2. Determine whether the event actually affects the currently viewed session/conversation:
   - `const currentSession = activeSession();`
   - `const activeConvId = activeConversationId();`
   - `const affectsActiveSession = !!currentSession && (!eventSessionId || eventSessionId === currentSession.summary.sessionId) && (!eventConvId || sessionContainsConversation(currentSession, eventConvId));`
   - Note: if `env.kind` is a workspace-wide repo/session-checkout/file event without `session_id` (e.g. `workspace_repos_changed`), `eventSessionId` is empty so `affectsActiveSession` stays `true`.
   - For task-only events (`task_created`, `task_updated`, `task_archived`, `task_deleted`, `task_comment_added`, `task_comment_updated`, `task_comment_deleted`) that do NOT carry a `session_id` (unlike `session_task_linked` / `session_task_unlinked`), skip `loadSession` unless the active session links that `task_id` (checking `currentSession.linkedTasks.some((t) => t.taskId === eventTaskId)`).
   - For `pull_request_*` events, skip `loadSession` unless `env.kind` involves a linked session or `eventSessionId === currentSession.summary.sessionId`.
3. Only trigger `editorStore.refreshOpenBuffersForSession` and `diffRefreshToken.update(...)` when `affectsActiveSession` is true (keep `editorStore.refreshOpenBuffersForWorkspace(wsId)` on `file_saved`).

**Verify**: `cd desktop && mise exec -- nsh check App.tsx` → exit 0.

### Step 3: Coalesce `refreshWorkspace` and `loadSession`/`loadConversationSnapshot` with a trailing-edge timer

Near `clearReconnectTimer` in `desktop/screens/WorkspaceLayout.tsx`, add a tiny per-workspace refresh coalescer (e.g., `EVENT_REFRESH_COALESCE_MS = 60`):

```ts
const EVENT_REFRESH_COALESCE_MS = 60;
let pendingEventRefreshTimer: ReturnType<typeof setTimeout> | undefined;
let pendingEventRefresh: {
  wsId: string;
  workspace: boolean;
  sessionId: string;
  conversationId: string;
} | null = null;

const clearPendingEventRefresh = () => {
  if (pendingEventRefreshTimer !== undefined) {
    clearTimeout(pendingEventRefreshTimer);
    pendingEventRefreshTimer = undefined;
  }
  pendingEventRefresh = null;
};

const scheduleEventRefresh = (
  wsId: string,
  opts: { workspace?: boolean; sessionId?: string; conversationId?: string },
) => {
  if (disposed || activeWorkspaceIdRef !== wsId) return;
  if (!pendingEventRefresh || pendingEventRefresh.wsId !== wsId) {
    pendingEventRefresh = { wsId, workspace: false, sessionId: "", conversationId: "" };
  }
  if (opts.workspace) pendingEventRefresh.workspace = true;
  if (opts.sessionId) pendingEventRefresh.sessionId = opts.sessionId;
  if (opts.conversationId) pendingEventRefresh.conversationId = opts.conversationId;
  if (pendingEventRefreshTimer !== undefined) return;
  pendingEventRefreshTimer = setTimeout(() => {
    pendingEventRefreshTimer = undefined;
    const req = pendingEventRefresh;
    pendingEventRefresh = null;
    if (!req || disposed || activeWorkspaceIdRef !== req.wsId) return;
    if (req.workspace) void refreshWorkspace(req.wsId);
    const current = activeSession();
    if (req.sessionId && current?.summary.sessionId === req.sessionId) {
      void loadSession(req.wsId, req.sessionId);
    } else if (req.conversationId && activeConversationId() === req.conversationId) {
      void loadConversationSnapshot(req.wsId, req.conversationId);
    }
  }, EVENT_REFRESH_COALESCE_MS);
};
```

Make sure `clearPendingEventRefresh()` is called:
- in the unmount `cleanup(...)` handler (alongside `clearReconnectTimer()`),
- when switching workspaces (`selectWorkspace` / `subscribeWorkspaceEvents`),
- when `env.resnapshotRequired` triggers `resnapshotWorkspace(wsId)`.

In `handleWorkspaceEvent`, replace the direct `void refreshWorkspace(wsId)` / `void loadSession(...)` / `void loadConversationSnapshot(...)` calls at lines 1163–1179 with `scheduleEventRefresh(...)`.
- For events that only affect the active conversation timeline (`timeline_item_added`, `work_request_enqueued`, `attempt_acknowledged` for a known conversation) where sidebar summary doesn't need to change, still include `workspace: true` if sidebar running/attention badges depend on it (e.g. `attempt_started`, `attempt_settled`, `attempt_uncertain`, `runtime_request_*`, `session_*`), and skip `workspace: true` for pure `timeline_item_added`.

**Verify**: `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx` → exit 0, all existing tests pass.

### Step 4: Add regression tests in `desktop/App.test.tsx`

Add tests in `desktop/App.test.tsx` (following the existing `ThreadHost.subscribeEvents` mock tests) verifying:
1. Emitting a burst of 5 `command_completed` events triggers **0** `WorkspaceHost.get` and **0** `WorkspaceHost.getSession` calls.
2. Emitting a burst of 5 rapid lifecycle events (`attempt_started`, `timeline_item_added`, `attempt_settled`) within the same tick coalesces into **1** `WorkspaceHost.get` and **1** `WorkspaceHost.getSession` call (and still delivers the final settled state).
3. Emitting an `attempt_settled` event for a **different** (background) session refreshes the workspace sidebar (`WorkspaceHost.get`) and marks the ready badge, but does **not** call `WorkspaceHost.getSession` for the currently open session.

**Verify**: `cd desktop && mise exec -- nsh test App.test.tsx` → exit 0, all tests pass including the 3 new tests.

## Test plan

- New tests in `desktop/App.test.tsx`:
  - `command_completed` ignored without triggering workspace/session reloads.
  - Burst of rapid workspace events coalesces into a single trailing-edge refresh.
  - Background session event refreshes sidebar without reloading the active session.
- Model after the existing live-event / streaming tests in `desktop/App.test.tsx`.
- Verification: `cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx`.

## Done criteria

- [ ] `cd desktop && mise exec -- nsh check App.tsx` exits 0
- [ ] `cd desktop && mise exec -- nsh test App.test.tsx` exits 0 with all 3 new event-coalescing tests passing
- [ ] `handleWorkspaceEvent` early-returns on `command_completed`
- [ ] `clearPendingEventRefresh()` is wired into unmount cleanup and workspace switches
- [ ] No files outside `desktop/screens/WorkspaceLayout.tsx` and `desktop/App.test.tsx` are modified (`git status`)
- [ ] `plans/README.md` status row updated

## STOP conditions

Stop and report back (do not improvise) if:
- `desktop/screens/WorkspaceLayout.tsx:1061-1184` no longer matches the excerpts above.
- Any existing `App.test.tsx` test assumes synchronous (0ms) `WorkspaceHost.getSession` calls immediately after emitting a mock event and cannot pass with `waitFor` / fake timer advancement — report which test(s) rely on 0ms timing before lowering or changing the debounce window.
- Fixing event handling appears to require changes in `crates/host/`.

## Maintenance notes

- `EVENT_REFRESH_COALESCE_MS` (60ms) is deliberately short so UI transitions feel instantaneous while collapsing bursty multi-event sequences (e.g. `timeline_item_added` + `attempt_settled` + `session_repo_locks_changed` emitted back-to-back in one host transaction).
- When `plans/003-unify-conversation-streaming-and-fix-pr-events.md` runs next, keep `scheduleEventRefresh` cleanly callable from the shared event controller.
