# Devcroft User Experience Specification

This document describes the **desired end-user experience** for Devcroft. It intentionally omits storage, wire protocol, and runtime implementation details. Architecture docs, plans, and implementations should be verified against the behaviors described here.

---

## 1. Core Experience Principles

- **One unified interface for every coding agent.** Switching between providers (Codex, Claude, Antigravity, and future agents) never forces the developer to learn a different CLI, command grammar, or UI. Provider, model, and effort level are selectable in one consistent interface, and unsupported controls are reflected honestly.
- **Rich native GUI, not a constrained terminal.** Conversations support structured Markdown, tables, Mermaid diagrams, image previews, clickable references to files/artifacts/wiki pages, and inline approval/question prompts—going well beyond what a terminal UI can offer.
- **Keyboard-first yet immediately discoverable.** Fast modal keyboard navigation (`Cmd+J` and command palettes) remains a first-class workflow, while common actions and ongoing agent states are visible on screen without needing to memorize hidden shortcuts.
- **One preferred way for each job.** Focus on what matters most: built-in quick editor, grouped diff viewer, integrated terminals, rich artifacts, PR review, and built-in Wiki editor—with an easy "Open in external IDE" action whenever heavy editing is needed.
- **Zero interference across concurrent work.** Exploring branches in a chat, running multiple parallel tasks, editing files in the built-in Editor, and running an independent code review never silently clobber each other. Strict write exclusion is enforced across agents and the built-in Editor; Task Terminals display a live lock warning badge, and edits made through an external IDE are user-managed and captured transparently in diffs.

---

## 2. Information Hierarchy

```text
Profile (Work / Personal subscriptions, GitHub identity, shared rules & skills)
 └── Workspace (Group of related repositories, shared rules/skills, repo overview)
      ├── Workspace Chats (Exploration, brainstorming, branch inspection, artifact creation)
      ├── Tasks (Seamless deliverable work across 1 or more repositories)
      │    ├── Main Thread (starts at task workspace root; works directly or spawns children)
      │    ├── Optional Child Threads (parallel work, different provider/model, directly interactive)
      │    └── Optional Review Threads (fresh-context code review in a disposable snapshot)
      ├── Artifacts (Workspace- and task-discoverable versioned Markdown / interactive HTML)
      └── Pull Requests (Workspace-wide GitHub PR discovery, interactive PR review chats & comments)

Global (Not workspace-scoped)
 ├── General Chats (Lightweight standalone chats scoped to a profile)
 ├── Wiki (Versioned personal knowledge base edited by both human and agents)
 ├── Tools (Everyday utilities: JSON formatter, diff viewer, Base64, etc.)
 ├── Agents (Cross-workspace agent sessions and attention)
 └── Inbox (Cross-workspace notifications)
```

---

## 3. Profiles & Workspaces

### Profiles
- Developers keep distinct profiles (for example, **Work** and **Personal**) so the same provider can use different subscriptions and credentials without mixing them.
- Each profile owns its provider accounts, GitHub identity, profile-level agent instructions and skills, and visibility into subscription usage where available.

### Workspaces
- A workspace groups related repositories that are often changed together (typically 3–10 repositories) and belongs to exactly one profile.
- Every workspace inherits its profile's instructions and skills and adds workspace-specific instructions, skills, and provider/model routing preferences.
- A workspace maintains a staleness-aware overview/index of its repositories and how they relate so agents do not have to rediscover the codebase from scratch on every conversation.
- Workspaces are the home for discovering chats, tasks, artifacts, and pull requests across those repositories.
- *(Future)* The same workspace experience extends cleanly to workspaces hosted on remote or cloud machines without changing the core workflow.

---

## 4. Workspace Conversations: Workspace Chat vs. Task

A workspace has two distinct workflow surfaces: **Workspace Chat** (for exploration and brainstorming) and **Task** (for delivering code changes).

### 4.1 Workspace Chat (Brainstorming & Exploration)
- **Distinct from Tasks:** A Workspace Chat never edits code directly and never converts/promotes itself into a Task.
- **Explore across all repositories:** Starts at the workspace's repositories root with visibility across every repository and the Repository Index so the developer can investigate questions, trace cross-repo flows, and think through designs.
- **Inspect branches safely:** The developer can ask the chat to update workspace repositories (such as pulling the latest commits or switching to a branch to explore changes) without affecting any in-progress tasks.
- **Produce artifacts and spawn tasks:** A single Workspace Chat can produce artifacts and spin off **0, 1, or multiple tasks** while staying open for continued exploration.
- **Clear starting point for spawned tasks:** When a task is created from a chat, it carries the initial prompt/context, linked artifacts, and a link back to the originating chat. It starts from the repository commits being discussed—and explicitly alerts the developer if a repository changed branches or has uncommitted edits in the meantime. If the developer specifies a branch or commit by name and it does not exist, Devcroft surfaces an error instead of silently picking a different branch.

### 4.2 Tasks (Seamless Deliverable Work)
A **Task** is a first-class deliverable scoped to one workspace:
- **No 1-repo vs. multi-repo mode split:** Every task provides one seamless experience whether it ends up modifying 1 repository or 5 repositories. There is no upfront repository picker required and no separate "Task Brief" document to maintain—a task's context starts directly from the first prompt in its main thread.
- **Clear lifecycle:** Tracks status (`To Do`, `In Progress`, `Done`) plus archive/delete cleanup.
- **Parallel tasks without interference:** Supports running **multiple tasks in parallel**, even when two in-progress tasks modify the same repositories, without conflicting files, branches, editor state, or terminal directories.
- **Unified discovery:** Makes all threads, modified repositories, diffs, artifacts, and pull requests belonging to the task easy to discover from one place.

#### Main Thread & Optional Child Threads
- **Starts at the task workspace root:** Every thread inside a task (main or child) sees all workspace repositories at their familiar relative paths in an isolated task workspace view. An agent working on one repository can freely read and explore sibling repositories (including changes made in the same task).
- **Direct execution by default:** The main thread can explore and implement changes directly with zero coordination overhead—ideal for straightforward single-repo or quick cross-repo work.
- **On-demand child threads:** When parallel work, specialization, or a different provider/model is helpful (for example, delegating backend work to Codex while Claude works on frontend), either the developer or the main thread can spawn **child threads** with a focused instruction.
- **Directly interactive & cross-provider capable:** Every child thread is a full conversation—the developer can open it at any time, chat or steer it directly, answer its approvals/questions, and pick any provider, model, or effort level within the workspace's Profile when creating it (model and effort remain adjustable per turn; switching providers in-place on an existing thread follows as a later enhancement).
- **Async reporting with optional wake-up:** Child threads run asynchronously and post completion summaries or blockers back into the main thread. When the main thread delegates child work for a shared goal, it can automatically wake up once its children finish to verify or continue (bounded so runaway loops never occur), while approvals and blockers always pause for the developer in the conversation and appear under **Agents**.

#### Per-Repo Write Locking
- **Parallel across repos, serialized within a repo:** Within a task, only one active thread holds the write lock on a given repository at a time. Different repositories can be edited concurrently; a second write request targeting a busy repository queues visibly and starts once the lock is released.
- **Open reads everywhere:** Holding a write lock on a repository never blocks sibling threads from reading that repository or exploring other repositories in the task.

#### Independent Code Reviews
- The developer (or main thread) can start a fresh **Review** thread at any time.
- Every review starts with **clean, independent context**: it sees the task goal/review instructions and the repository changes, never the implementation thread's history or reasoning.
- Every review materializes a lightweight **disposable snapshot** preserving the task's repository layout and pinned to the latest code state (latest completed checkpoint, clean manual commits, or uncommitted manual working-tree edits)—allowing the reviewer to inspect code and run cross-repo builds, tests, and linters freely even while implementation continues in parallel, without ever modifying the task's working files.
- Review findings remain linked to the exact code state reviewed and can be sent back to the main/child thread to address.

#### Diffs, Completion & Cleanup
- **Auto-discovered grouped diffs:** Devcroft automatically discovers every modified repository in the task and displays a grouped multi-repo diff.
- **Diff modes:** Developers can switch cleanly between **Diff against base** (all commits + working changes since task creation), **Uncommitted changes** (working tree only), and **per-turn checkpoint diffs** from individual agent runs.
- **Git writes stay simple:** Agents or integrated terminals handle commits, pushes, and PR creation; Devcroft focuses on inspection, diffs, and PR review—plus an easy **"Open in external IDE"** action.
- **Done / Archive / Delete:** Marking a task **Done** keeps its files intact for inspection or follow-up. **Archiving** or **deleting** a task checks for uncommitted changes or local-only commits and warns the developer before discarding any local work. Archiving keeps all conversations, artifact links, and PR links readable even after local working copies are removed.

---

## 5. Desktop Layout & Navigation

- **Flat left sidebar:** Lists **Tasks** and **Workspace Chats** as a clean flat list—never nested child trees. Task rows display at most one concise live badge when attention is needed (e.g., blocker, needs approval, uncertain state, or active thread count).
- **Center conversation pane:**
  - *Workspace Chat:* Clean conversation header with quick action to create a task.
  - *Task:* Compact thread strip showing **Main** alongside any active/completed **Child** and **Review** threads (with clear status dots: running, needs approval, queued, done, failed/uncertain) plus quick actions to start a **Child Thread**, **Review**, or open **Diff** / **Editor** / **Terminal**, all reachable via `Cmd+J`.
- **Readable inline coordination cards:** Child delegations, completion summaries, blockers, and review findings appear as concise inline cards inside the main conversation with one-click jump links to the child thread or diff.
- **Right Task Inspector:** Shows modified repositories (diff stats, active write-lock badge, quick links to Diff / Editor / Review), linked artifacts, linked pull requests, and all task conversations/reviews.
- **Optional wide-screen split:** On wide monitors, allow viewing the main thread side-by-side with a child thread, diff, artifact, or editor.

---

## 6. Supporting Product Surfaces

### Built-in Editor
- **Scoped per Task / Workspace checkout:** Switching between Tasks (or back to Workspace exploration) swaps to an independent Editor instance for that checkout/branch—preserving its own open tabs, cursor positions, scroll state, unsaved drafts, and uncommitted changes on disk without interfering with other Tasks.
- **Lock-aware without extra takeover chrome:** No manual takeover step is needed. Strict write exclusion is enforced between agents and the built-in Editor: when no agent holds a repository's write lock, the developer edits and saves freely; while an agent actively holds a repository's write lock, files in that repository open **read-only** with a clear status indicator until the agent finishes and releases the lock. (Task Terminals show a live lock badge, and external IDE edits are user-managed.)

### Terminal Sessions
Devcroft provides two clear terminal scopes, both backed by persistent host PTYs so shells survive UI restarts and task switches:
1. **Task-scoped terminals:** Automatically swap into view when switching tasks while preserving live shells in the background. New tabs start at the task workspace root (or a selected repository inside the task) and display a subtle badge if an agent currently holds a write lock on that repository.
2. **Workspace-root terminals:** Unrestricted shells rooted at the workspace's repositories directory (`<workspace>/repos`) for general developer workflows (user's own responsibility, no restrictions imposed).

### Artifacts
- Rich **Markdown** and **sandboxed interactive HTML** outputs (including visual UI prototypes) rendered safely inside the app.
- Workspace-owned and versioned, with explicit links to producing and consuming Tasks and Workspace Chats—discoverable from both the Workspace Artifacts gallery and inside each Task, and referenceable in prompts.
- **Targeted selection feedback:** Selecting a passage of text or a visual HTML element attaches a structured anchor reference directly into the active conversation (clickable back to that exact artifact revision and selection). When browsing an artifact outside a task, the developer can also start a fresh chat anchored to that artifact.

### Pull Request Review
- Workspace-scoped GitHub PR discovery (covering both task-linked and external PRs) with filters (`created by`, `participating`, `state`), CI check status, and GitHub comments.
- Developers can mark PRs as **watched** to receive Inbox notifications on approvals, comments, or merges.
- **First-class interactive PR Review chat:** Each reviewed PR opens alongside its diff, GitHub comments, CI checks, and a dedicated PR review agent thread. Selecting code blocks in the PR diff attaches file/line anchors directly into the chat, and Devcroft lazily materializes a read-only checkout at the PR head commit whenever deeper repository inspection is needed.
- **Direct & batched GitHub actions:** Developers can post single comments or approve directly, batch inline comments into a GitHub pending review (`Approve` / `Request Changes` / `Comment`), and ask the PR agent to **draft** suggested review comments that the developer explicitly reviews before anything is posted to GitHub.

### General Chats
- Dedicated space for lightweight, standalone chats not tied to any workspace (scoped to a Profile, starting in a dedicated scratch directory) with inline rename and delete support.
- Runs **without filesystem sandboxing** (`Host access (unsandboxed)` badge in the header) so agents can inspect and fix issues anywhere on the machine while keeping profile credential isolation, interactive approval prompts (`on-request` by default), and Wiki MCP access.
- Uses the same rich chat UI (Markdown, tables, Mermaid, Wiki references, local file/image attachments, approvals) without workspace artifacts, task, git, or child-thread machinery.

### Wiki (Versioned Personal Knowledge Base)
- Global knowledge base (not tied to a workspace or profile) stored as plain Markdown files with a built-in NSH `RichEditor` UI (formatting bubble menu, `[[wiki-link]]` autocomplete, structured title/tags frontmatter header, optional Raw Markdown view toggle, backlinks panel, and history drawer).
- **Shared by human and agents with effortless undo:** Both the developer and agents can search, read, and write to the Wiki directly (agents update Wiki entries directly without blocking on approval prompts). Every edit—human, external editor, or agent—is **versioned** with clean attribution (never bundling unrelated external edits into an agent's change), making it easy to inspect history/diffs and undo any change in one click.
- Developers can reference Wiki entries in conversations, and agents can search the Wiki automatically when relevant.
- *(Future)* The Wiki extends cleanly to remote workspaces via Git sync or a reachable Wiki endpoint.

### Tools
- Dedicated, easy-to-discover destination for everyday developer utilities: **JSON Formatter & Inspector**, **Diff Checker** (side-by-side or unified `<DiffView>`), and **Base64** (UTF-8 & URL-safe encode/decode with file encoding).

### Header activity
- The right side of the header shows **Terminal**, **Quick Switcher**, **Agents**, and **Inbox** in that order.
- **Agents** shows running and completed sessions across workspaces, with blocked and live counts in the header. It surfaces approvals, questions, and blockers and links directly to the conversation that needs attention.
- **Global Inbox** shows non-agent notifications across workspaces, such as activity on watched PRs. Its unread count covers those notifications.

---

## 7. Reliability Expectations (What the User Must Be Able to Trust)

- **Closing and reopening the app loses nothing:** Reopening Devcroft reconnects seamlessly and restores live progress, running/queued threads, pending approvals/questions, open blockers, terminals, and diffs.
- **No duplicate or ghost edits:** Cancelling an agent or restarting after an unexpected crash never causes two agents to edit the same repository at once or silently re-run an uncertain write attempt twice.
- **Responsive under load:** Typing, scrolling long conversations, streaming agent responses, echoing fast terminal output, and switching tasks remain smooth and preserve scroll position and text selections.
