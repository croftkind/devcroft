# Devcroft User Experience Specification

This document describes the **desired end-user experience** for Devcroft. It intentionally omits architecture, storage, protocol, and runtime implementation details. Plans, designs, and implementations should be verified against the behaviors described here.

---

## 1. Core Experience Principles

- **One unified interface for every coding agent.** Switching between providers (Codex, Claude, Antigravity, and future agents) never forces the developer to learn a different CLI, command grammar, or UI. Provider, model, and effort level are selectable in one consistent interface, and unsupported controls are reflected honestly.
- **Rich native GUI, not a constrained terminal.** Conversations support structured Markdown, tables, Mermaid diagrams, image previews, clickable references to files/artifacts/wiki pages, and inline approval/question prompts—going well beyond what a terminal UI can offer.
- **Keyboard-first yet immediately discoverable.** Fast modal keyboard navigation (`Cmd+J` and command palettes) remains a first-class workflow, while common actions and ongoing agent states are visible on screen without needing to memorize hidden shortcuts.
- **One preferred way for each job.** Focus on what matters most: built-in quick editor, grouped diff viewer, integrated terminals, rich artifacts, and PR review—with an easy "Open in external IDE" action whenever heavy editing is needed.
- **Zero interference across concurrent work.** Exploring in a chat, working on multiple parallel tasks, editing a file manually, and running an independent code review must never silently step on each other.

---

## 2. Information Hierarchy

```text
Profile (Work / Personal subscriptions, GitHub identity, shared rules & skills)
 └── Workspace (Group of related repositories, shared rules/skills, repo overview)
      ├── Workspace Chats (Brainstorming, exploration, artifact creation)
      ├── Tasks (Deliverable work across 1 or more repositories)
      │    ├── 1-Repo Task: opens straight into that repository's conversation
      │    └── Multi-Repo Task: Overview + Task Brief + per-repo conversations & reviews
      ├── Artifacts (Workspace- and task-discoverable rich visual/Markdown outputs)
      └── Pull Requests (Workspace-wide GitHub PR discovery & review)

Global (Not workspace-scoped)
 ├── General Chats (Simple standalone chats scoped to a profile)
 ├── Wiki (Personal knowledge base shared by human and agents)
 ├── Tools (Everyday utilities: JSON formatter, diff viewer, Base64, etc.)
 └── Inbox (Unified attention & notification center)
```

---

## 3. Profiles & Workspaces

### Profiles
- Developers keep distinct profiles (for example, **Work** and **Personal**) so the same provider can use different subscriptions and credentials without mixing them.
- Each profile owns its provider accounts, GitHub identity, profile-level agent instructions/skills, and visibility into subscription usage where available.

### Workspaces
- A workspace groups related repositories that are often changed together (typically 3–10 repositories) and belongs to exactly one profile.
- Every workspace inherits its profile's instructions and skills and adds workspace-specific instructions, skills, and provider/model routing preferences.
- A workspace maintains an up-to-date overview of its repositories and how they relate so agents do not have to rediscover the codebase from scratch on every conversation.
- Workspaces are the home for discovering chats, tasks, artifacts, and pull requests across those repositories.
- *(Future)* The same workspace experience should extend cleanly to workspaces hosted on remote or cloud machines.

---

## 4. Workspace Conversations: Chat vs. Task

A workspace has two distinct conversation types: **Workspace Chat** (for exploration and brainstorming) and **Task** (for delivering code changes).

### 4.1 Workspace Chat (Brainstorming & Exploration)
- **Single conversation only:** A Workspace Chat never spawns child threads and never converts/promotes itself into a task.
- **Explore across all repositories:** Starts with visibility across the workspace's repositories and repository overview so the developer can investigate questions, trace cross-repo flows, and think through designs.
- **Prepare repositories before exploring:** The developer can ask the chat to update workspace repositories (such as pulling the latest commits or switching to a branch to inspect) without affecting any in-progress tasks.
- **Produce artifacts and spawn tasks:** A single Workspace Chat can produce artifacts and spin off **0, 1, or multiple tasks** while staying open for continued brainstorming.
- **Clear starting point for spawned tasks:** When a task is created from a chat, it carries a clear brief, linked artifacts, and a link back to the originating chat. It starts from the repository commits being discussed—and explicitly alerts the developer if a repository changed branches or has uncommitted changes in the meantime. If the developer specifies a branch or commit by name and it does not exist, Devcroft surfaces an error instead of silently picking a different branch.

### 4.2 Tasks (Delivering Changes)
A **Task** is a first-class deliverable scoped to one workspace:
- Has clear status (`To Do`, `In Progress`, `Done`) plus archive/delete lifecycle.
- Can touch one or multiple repositories within the workspace (and never modifies repositories outside the workspace).
- Supports running **multiple tasks in parallel**, even when two in-progress tasks modify the same repositories, without conflicting files, branches, or terminal directories.
- Makes all artifacts, code diffs, and pull requests belonging to the task easy to discover from one place.

#### Starting Small: Single-Repository Task
- Opening a 1-repository task takes the developer **straight to that repository's conversation and diff**.
- Sending a prompt executes directly on that repository with zero coordinator overhead or unnecessary tabs.

#### Scaling Up: Multi-Repository Task
- Adding a second repository to an existing task (or creating a multi-repo task directly) reveals **Overview** and the **Task Brief** alongside each repository's conversation.
- When expanding a 1-repo task to multi-repo, the original repository's conversation keeps its full history and identity intact.

#### Overview (Main Task Conversation) & Task Brief
- **Overview** is the full task-level conversation between the developer and the agent about goals, requirements, cross-repo contracts, and progress.
- **Task Brief (Implementation Plan):** Overview maintains a living, revisioned implementation plan showing shared cross-repo decisions alongside each repository's responsibilities and live status.
  - The developer can view the brief, inspect what changed between revisions, and edit it directly in the UI.
- **Automatic scoped assignments:** When Overview updates the plan or decides what needs to be implemented across repositories, Devcroft automatically queues focused assignments for the relevant repositories, picking the appropriate provider/model according to workspace rules or explicit user instruction.
- **Selective updates—no noise for untouched repos:** When the developer gives feedback in Overview (or edits the brief) and only one repository's requirements change, **only that repository** receives follow-up work; unaffected repositories stay idle.
- **Smart coalescing:** If the brief is edited multiple times while a repository is still working, the repository finishes its current step and then receives a single follow-up reflecting the latest brief revision.

#### Repository Conversations (Child Threads)
- **Focused on one repository:** Each repository in a task has its own persistent implementation conversation (reused across plan iterations to keep history clean) with only the instructions and brief context relevant to that repository—not the entire task conversation history.
- **Parallel across repos, ordered within a repo:** Different repositories work in parallel. Multiple prompts or assignments targeting the same repository queue visibly and run one at a time.
- **Independent direct interaction:** The developer can open any repository conversation directly, chat with it, steer its implementation, answer its questions/approvals, and (in future) change its provider, model, or effort level.
- **No sibling chatter:** Repository conversations do not message each other directly; cross-repository alignment always goes through Overview and the shared Task Brief.
- **Clear escalation for blockers and shared changes:** Progress and completion summaries update Overview immediately. If a repository hits a blocker or discovers a needed cross-repo contract change, it surfaces prominently in Overview and the Inbox so the developer can review and accept the change—automatically scheduling any other affected repositories.

#### Taking Over a Checkout (Manual Editing)
- At any time, the developer can click **Take over checkout** on a task repository to pause queued agent work and edit files directly in the built-in Editor or Terminal.
- Devcroft waits for any active agent step to finish cleanly, then hands exclusive control to the developer (remembering this state even if the app is closed and reopened).
- Clicking **Return to agent** releases control so queued agent work resumes from the developer's edited files, with manual edits clearly visible in the task diff.

#### Independent Code Reviews
- The developer (or Overview) can start a fresh **Review** on a repository at any time.
- Every review starts with **clean, independent context**: it sees the relevant Task Brief revision and the repository's code changes, but never the implementation conversation's history or reasoning.
- Reviews inspect a stable snapshot of the code and can run tests, builds, and linters freely—even while implementation continues in parallel—without ever modifying the task's working files.
- Review findings remain linked to the exact code state and brief revision reviewed (clearly showing if the brief has moved to a newer revision since).

#### Diffs, Completion & Cleanup
- Developers can inspect grouped diffs across all repositories in a task as well as step-by-step diffs from individual agent turns.
- Marking a task **Done** keeps its files intact for inspection or follow-up.
- **Archiving** or **deleting** a task checks for uncommitted changes or local-only commits and warns the developer before discarding any local work. Archiving keeps the task's conversations, artifact links, and PR links readable even after its local working copies are removed.

---

## 5. Desktop Layout & Main ↔ Repo Interaction

- **Flat left sidebar:** Lists **Tasks** and **Workspace Chats** as a clean flat list—never nested child trees. Task rows display at most one concise live badge when attention is needed (e.g., blocker/proposal, needs approval, takeover active, or active repo count).
- **Adaptive center header:**
  - *Workspace Chat:* Simple conversation header with quick action to create a task.
  - *1-Repo Task:* Direct repo header showing repository name, checkout status (`Free` / `Running` / `You hold checkout`), **Take over checkout**, **Review**, and **+ Add repo**.
  - *Multi-Repo Task:* Compact horizontal strip (`Overview` · `Brief · rev N` | `repo` & `review` pills) with clear status dots (running, needs approval, takeover, queued, synced, failed) and instant `Cmd+J` jumping.
- **Readable inline coordination cards:** Plan updates, auto-queued assignments, repo completions, blockers, shared-change proposals, takeover banners, and brief diffs appear as concise inline cards inside conversations rather than raw tool output—with one-click links to jump between Overview, Brief, repo conversations, and diffs.
- **Right Task Inspector:** Gives at-a-glance access to the Brief, modified repositories (with diff stats, checkout ownership, and quick links to Diff / Conversation / Take over / Review), artifacts, pull requests, and all task conversations/reviews (clicking opens them in the center pane).
- **Optional wide-screen split:** On wide monitors, allow viewing Overview side-by-side with the Brief or a repository conversation.

---

## 6. Supporting Product Surfaces

### Artifacts
- Rich Markdown and interactive HTML outputs (including visual UI prototypes) rendered safely inside the app.
- Discoverable at both the workspace level and the producing/consuming task level.
- Developers can select a passage of text or a visual element in an artifact to ask questions or provide targeted feedback to an agent.

### Terminal Sessions
- Integrated terminal tabs scoped to the workspace or active task, organized per repository.
- Switching between tasks automatically switches terminal scope to the active task's repository directories while preserving open shells.

### Pull Request Review
- Workspace-scoped GitHub PR discovery with filters (`created by`, `participating`, `state`), CI check status, and GitHub comments.
- Developers can mark PRs as **watched** to receive Inbox notifications on approvals, comments, or merges.
- Interactive agent discussions on PRs, including selecting code blocks in a PR diff to ask questions, posting comments back to GitHub, and approving PRs directly from the review UI.

### General Chats
- Dedicated space for quick, standalone chats not tied to any workspace (scoped to a profile), with a simpler single-conversation experience.

### Wiki (Personal Knowledge Base)
- Global knowledge base (not tied to a workspace or profile) readable and editable by both the developer and agents for style guides, architectural guidelines, patterns, and tips.
- Developers can reference wiki entries in conversations, and agents can search the wiki automatically when relevant.

### Tools
- Dedicated, easy-to-discover area for everyday developer utilities (JSON formatter, diff viewer, Base64 encoder/decoder, etc.).

### Inbox
- Centralized notification feed alerting the developer when agent work finishes, an approval or question is waiting, a repo reports a blocker or proposes a shared contract change, or a watched PR changes state.

---

## 7. Reliability Expectations (What the User Must Be Able to Trust)

- **Closing and reopening the app loses nothing:** Reopening Devcroft reconnects seamlessly and restores live progress, queued work, pending approvals/questions, active checkout takeovers, open blockers/proposals, and diffs.
- **No duplicate or ghost edits:** Cancelling an agent or restarting after an unexpected crash never causes two agents to edit the same repository at once or silently re-run an uncertain edit twice.
- **Responsive under load:** Typing, scrolling long conversations, streaming agent responses, echoing fast terminal output, and switching tasks remain smooth and preserve scroll position and text selections.
