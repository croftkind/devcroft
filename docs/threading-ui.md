# Devcroft Threading & Workspace UI Specification

This document specifies how workspace conversations (`workspace_chat`, `task_main`, `task_child`, `task_review`, `pr_review`), lock-aware editing, terminals, artifacts, and coordination cards appear in the NSH desktop client. It realizes [devcroft-ux.md](devcroft-ux.md) alongside [threading-model.md](threading-model.md) and builds on the 3-column layout in [WorkspaceLayout.tsx](../desktop/screens/WorkspaceLayout.tsx), [WorkspaceConversation.tsx](../desktop/screens/WorkspaceConversation.tsx), and [WorkspaceInspector.tsx](../desktop/screens/WorkspaceInspector.tsx).

---

## 1. Design Principles

- **Keep the left sidebar flat.** Top-level rows are Tasks and Workspace Chats only—never nested child trees.
- **One seamless Task view.** No separate 1-repo vs. multi-repo modes, no Task Brief editor, and no manual Takeover buttons cluttering the header.
- **Make thread state and repo write locks unmistakable.** Developers always see which threads are running, waiting for approval, or blocked, and when a repository in the Editor is read-only because an agent holds its write lock.
- **Keyboard-first (`Cmd+J`).** Switch instantly across Main thread, Child/Review threads, Diff, Editor, Task Terminal, Workspace Terminal, Artifacts, PRs, and Wiki without touching the mouse.

---

## 2. Left Sidebar — Flat Conversation List

- Render **one row per Task or Workspace Chat** ([WorkspaceLayout.tsx](../desktop/screens/WorkspaceLayout.tsx)).
- Show at most one compact aggregate status badge on a Task row when relevant:
  - **Amber (highest priority):** `1 blocker`, `1 approval`, or `uncertain`
  - **Blue/green:** `2 running` (active main/child/review threads)
- Separate workspace-level navigation entries give direct access to **Artifacts**, **Pull Requests**, and global **Wiki** / **General Chats** / **Tools** / **Inbox**.

---

## 3. Center Pane — Conversations & Adaptive Thread Strip

### Workspace Chat (`workspace_chat`)
- Clean single-conversation header showing workspace name, quick **Create Task** action (carrying prompt/context, artifacts, and turn-start commit pins), and live repo branch/drift indicator if workspace clones moved since the last turn.

### Task (`task_main`, `task_child`, `task_review`)
- **Minimal when single-thread:** When a task only has its `task_main` thread, keep the header clean with task title, status (`To Do` / `In Progress` / `Done`), active repo lock pill(s) (if any), and quick actions: **`+ Child thread`**, **`Review`**, **`Diff`**, **`Editor`**, **`Terminal`**.
- **Thread strip appears naturally when child or review threads exist** (rebuilt from `GetTask` on reopen):

```text
[ ● Main ]   │   [ ● Child: api (Codex) ]  [ ✓ Child: web (Claude) ]  [ ◐ Review · a1b2c3d ]   [ + ]
```

- **Thread pill status dots** (mapped from persisted `attempts.status` in `thread.proto`):
  - Animated blue/green: `dispatching` / `running` / `cancelling` (`"Running"` / `"Stopping"`)
  - Amber: `waiting_for_input` (`"Needs approval"` / `"Waiting for input"`) or open blocker
  - Red: `failed` or `uncertain`
  - Muted check: idle / completed
  - Queue badge: `1 queued` when a write request is waiting on a busy repo lock.
- **Composer controls on every thread:** Model and effort selector (reflecting negotiated provider capabilities honestly) plus inline selection-anchor chips when referencing an Artifact passage/element or Diff block. In Milestones 2–4, the provider is chosen when creating a new conversation and displayed as a fixed pill on existing threads (with a quick **`+ Child with another provider`** shortcut); Milestone 5 unlocks in-place provider switching on existing threads.

### Pull Request Review (`pr_review`)
- Split view pairing the **PR Diff + GitHub comments + CI checks** with the PR's dedicated **`pr_review` conversation**.
- Selecting code lines in the PR diff offers **"Ask agent"** (attaches a structured file/line anchor into the PR chat) or **"Add review comment"** (single comment or batched pending review).
- Agent-drafted review comments appear as clear **Draft Comment Cards** inline in the diff and PR panel with **Edit**, **Include in pending review**, **Post now**, and **Discard** actions—never posted to GitHub without explicit confirmation.

---

## 4. Inline Coordination Cards & Banners

### 4.1 Inside `task_main`
1. **Delegated Child Card:** Shows child title/prompt summary, target repo lock(s) (if any), provider/model badge, live status dot, and 1-click **Open thread**.
2. **Child Completion Card:** Compact summary returned by a finished `task_child`, linked to the child conversation and its checkpoint diff (`+142 -18`).
3. **Blocker / Approval Card (Amber Accent):** Surfaces child blockers or pending approvals inline with **Jump to child thread** (and mirrors to the header’s **Agents** menu).
4. **Review Summary Card:** Links to a `task_review` thread with pinned commit short SHA (`@ a1b2c3d`) and a 1-click **Address findings in Main** action.

### 4.2 Inside `task_child`
- **Pinned Child Header:** `← Main` · provider pill (fixed before M5) + model/effort selector · active repo write-lock pill(s) (e.g., `Write lock: api` or `Queued for api`) · **`Review`**.
- Full interactive composer so the developer can steer or answer approvals directly at any time.

### 4.3 Inside `task_review`
- **Pinned Review Header:** `Independent Review (no impl history)` with per-repo pinned pills (for example, `api @ a1b2c3d` or `api @ a1b2c3d · web @ 9f8e7d6`) — if any canonical repo later advances to a newer checkpoint, shows `Reviewed @ a1b2c3d · Latest @ d4e5f6a` on that pill so findings remain clearly contextualized. Sending a follow-up prompt in `task_review` seamlessly re-materializes the same pinned snapshot if its working copy was cleaned up.

---

## 5. Built-in Editor, Diff & Terminal UX

### Built-in Editor (Task / Workspace Scoped)
- Each Task (and the Workspace root) owns its own independent Editor instance (tabs, cursors, scroll state, unsaved drafts). Switching Tasks swaps Editor instances instantaneously without closing or losing work on the previous Task.
- **Lock-aware read-only banner & safe reload:** Strict write exclusion is enforced between agents and the built-in Editor. If an open file belongs to a task repository whose `task_repos.write_lock_attempt_id` is currently held by a running agent, the Editor switches that file to **read-only** with a slim top banner: *"Read-only — `<thread>` is currently editing `api`."* When the agent finishes and releases the lock, clean buffers auto-reload from disk while buffers with unsaved local drafts are preserved with a non-destructive **Compare / Reload from disk / Keep draft** banner (workspace-level files are never blocked by task locks; Task Terminals show a live lock badge and external IDE edits are user-managed).

### Diff View (`DiffView`)
- Automatically lists every modified repository in `<task-root>/repos/` in one grouped view (hiding untouched repos).
- Top segmented toggle switches smoothly between:
  - **Against base** (all commits + working changes vs. `base_oid`)
  - **Uncommitted** (working tree vs. current `HEAD`)
  - **Turn checkpoint** (pick any attempt's `before_oid..after_oid`)
- Selecting lines in `DiffView` attaches a file/line anchor into the active conversation.

### Integrated Terminals (`GhosttyTerminal`)
- Clearly separated switcher between:
  - **Task Terminals:** Auto-scoped to the active Task (`<task-root>/repos/` or a chosen repo inside the task); background shells remain alive across task switches; displays a subtle lock badge if an agent is actively writing to that tab's repo.
  - **Workspace Terminals:** Unrestricted shells rooted at `<workspace>/repos`, always accessible regardless of active Task.

---

## 6. Right Task Inspector ([WorkspaceInspector.tsx](../desktop/screens/WorkspaceInspector.tsx))

- **`Modified Repositories` section:** Auto-populated from modified/locked repos in `<task-root>/repos/`, showing diff stats (`+142 -18`), active write-lock badge (if any), and quick actions for **Diff**, **Editor**, and **Review** (plus **"Open in external IDE"**).
- **`Threads & Reviews` section:** Lists `Main`, all `Child` threads (with provider/model and status), and `Review` passes; clicking opens the thread in the center pane.
- **`Artifacts` & `Pull Requests` sections:** Quick links to linked workspace artifacts and PRs (with CI check badges).
- **Wide-screen split (optional polish, ≥ 1400px):** Allow viewing `Main` side-by-side with a `Child` thread, `DiffView`, `Editor`, or `Artifact` using NSH's `ResizablePanelGroup`.

---

## 7. Built-in Wiki UI
- Dedicated **Wiki** destination with folder/tag tree, instant FTS5 search, Markdown editor + live preview (with optimistic `expected_content_sha256` on-disk conflict banner if an agent or external editor updated the same page concurrently), backlinks panel, and a **History** drawer showing attributed commits (human vs. external vs. agent/task/conversation) with **Diff** and 1-click **Undo / Revert**.
