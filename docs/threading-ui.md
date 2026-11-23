# Devcroft Threading UI Specification

This document specifies how workspace conversations (`workspace_chat` and `task`), the Task Brief, checkout takeover, and Overview ↔ Repo interactions appear in the NSH desktop client. It realizes the UX goals in [docs/devcroft-ux.md](devcroft-ux.md) alongside [docs/threading-model.md](threading-model.md) and builds on the 3-column layout in [WorkspaceLayout.tsx](../desktop/screens/WorkspaceLayout.tsx), [WorkspaceConversation.tsx](../desktop/screens/WorkspaceConversation.tsx), and [WorkspaceInspector.tsx](../desktop/screens/WorkspaceInspector.tsx).

---

## 1. Design Principles

- **Keep the left sidebar flat.** Top-level rows are Tasks and Workspace Chats only—never nested child trees.
- **Zero clutter for 1-repo tasks.** A single-repo task opens directly into that repo's conversation and diff; Overview and the repo switcher strip appear naturally when a 2nd repo is added.
- **Make checkout ownership and queues unmistakable.** Users always know whether a repo checkout is free, owned by an active agent attempt, or taken over by the developer for manual Editor/Terminal edits.
- **Keyboard-first (`Cmd+J`).** Switch between Overview, Brief, repo conversations, reviews, Diff, Editor, and Terminal without touching the mouse.

---

## 2. Left Sidebar — Flat Conversation List

- Render **one row per Task or Workspace Chat** ([WorkspaceLayout.tsx](../desktop/screens/WorkspaceLayout.tsx#L29-L55)).
- Show at most one compact aggregate status badge on a Task row when relevant:
  - **Amber (highest priority):** `1 blocker`, `1 proposal`, `1 approval`, or `uncertain`
  - **Blue/indigo:** `Takeover` (developer currently holds a repo checkout)
  - **Green/blue:** `2 running`

---

## 3. Center Pane — Task Strip & Adaptive 1-Repo vs. Multi-Repo View

### 1-Repo Task
- Opens straight into the repo's `task_repo_impl` conversation with a slim header showing:
  - `Repo: api` · checkout reservation pill (`Free` / `Agent running` / `You hold checkout`) · **`Take over checkout`** (or **`Return to agent`**) button · **`Review`** button · **`+ Add repo`** action.
- No Overview tab or Brief machinery clutters the header until a 2nd repo is added.

### Multi-Repo Task (≥ 2 Repos)
Directly below the task header, show a single horizontal Task Context Strip (rebuilt from `GetTask` on desktop reopen):

```text
[ Overview ]  [ Brief · rev 3 ]   │   [ ● api ]  [ ✓ web ]  [ ◐ api · review ]
```

- **`Overview`:** The task-level main conversation (`task_overview`), showing cross-repo coordination, inline assignment cards, repo completion summaries, and open shared-change proposals / blockers.
- **`Brief · rev N`:** Opens the **Task Brief View**:
  - Shared Overview & Cross-Repo Decisions (with affected-repo chips), plus one card per repo showing live status (`rev 3 · running`, `rev 2 → 3 queued`, `Takeover`, `Reviewed @ a1b2c3d`).
  - `rev N-1 → rev N` diff toggle and direct editing (`expected_rev` CAS; surfaces a reload/rebase banner on revision conflict).
- **Repo & Review pills:**
  - Status dot mapped from persisted `attempts.status` (`RunStatus` in [thread.proto](../crates/protocol/proto/devcroft/v1/thread.proto#L19)) and `task_repos.holder_kind`:
    - Animated blue/green: `running` / `dispatching` / `cancelling` (`"Running"` / `"Stopping"`)
    - Amber: `waiting_for_input` (`"Needs approval"` / `"Waiting for input"`) or open blocker/proposal
    - Indigo: `holder_kind = 'user'` (`"You hold checkout"`)
    - Red: `failed` or `uncertain`
    - Muted check: `holder_kind = 'free'` and `completed_brief_rev == desired_brief_rev`
    - Queue badge: `1 queued` when a coalesced brief update or follow-up prompt is waiting.

---

## 4. Inline Coordination Cards & Controls

### 4.1 Inside `task_overview` (Multi-Repo Main Conversation)
1. **Brief Updated & Auto-Queued Card:** `Brief updated → rev 3`, 1-line summary, routing chips (`Queued: web` · `Unchanged: api`), and `View diff`. (If an adapter could not produce structured output, shows an editable draft assignment card with a 1-click **Queue assignments** button.)
2. **Repo Completion / Progress Card:** Compact summary linked to the repo conversation, attempt checkpoint diff (`+142 -18`), and brief revision it ran against (flagging stale completions when `attempt.brief_rev < desired_brief_rev`).
3. **Blocker / Shared-Change Proposal Card (Amber Accent):**
   - Header: `Blocker in api` or `Shared change proposed by api`.
   - Body: summary + impacted repos.
   - Actions: `Accept & update brief` (records new brief rev and auto-queues affected repos), `Dismiss`, or `Jump to api`.

### 4.2 Inside `task_repo_impl` (Repo Implementation Conversation)
1. **Pinned Repo Header Bar:** `Repo: api · Brief rev 3` · reservation status · **`Take over checkout`** / **`Return to agent`** · **`Review`** · `← Overview` (when multi-repo).
2. **Checkout Takeover Banner (when `takeover_requested = 1` or `holder_kind = 'user'`):**
   - While stopping: *"Takeover requested — waiting for active run to finish and checkpoint…"*
   - Active takeover: *"You hold the `api` checkout (2 queued requests paused). Edit freely in Editor or Terminal."* with **`Return to agent`** button.
3. **Brief Delta Card (when a `brief_update` request starts):** Collapsible diff (`Brief rev 2 → rev 3 · api updated`) showing why the follow-up ran.
4. **Queue Pill (above composer when `work_requests` are queued):** Shows queued user prompts and coalesced brief updates with option to cancel queued items.

### 4.3 Inside `task_repo_review` (Disposable Snapshot Review)
- **Pinned Review Header:** `Independent Review · Repo: api · Snapshot @ a1b2c3d · Brief rev 3 (no impl history)` — if the brief later advances to `rev 4`, shows both (`Reviewed rev 3 · Current rev 4`) so findings stay contextualized.

---

## 5. Right Task Inspector ([WorkspaceInspector.tsx](../desktop/screens/WorkspaceInspector.tsx))

- **Top `Brief` row (multi-repo tasks):** `Brief · rev 3 · 2/2 repos synced` — opens Brief View.
- **`Modified Repositories` section:** Each repo row displays diff stats (`+142 -18`), reservation badge (`Running`, `You hold checkout`, `1 queued`, `Free`), and quick actions for **Diff**, **Conversation**, **Take over**, and **Review**.
- **`Conversations & Reviews` section:** Lists Overview, repo conversations, and review passes; clicking opens the conversation directly in the **center pane**.
- **Wide-screen split (optional polish, ≥ 1400px):** Allow pinning Brief or a repo conversation beside Overview using NSH's `ResizablePanelGroup`.
