# Devcroft User Experience Specification

This document describes the **desired end-user experience** for Devcroft. It intentionally omits storage, wire protocol, and runtime implementation details. Architecture docs, plans, and implementations should be verified against the behaviors described here.

---

## 1. Core Experience Principles

- **One unified interface for every coding agent.** Switching between providers (Codex, Claude, Antigravity, and future agents) never forces the developer to learn a different CLI, command grammar, or UI. Provider, model, and effort level are selectable in one consistent interface, and unsupported controls are reflected honestly.
- **Rich native GUI, not a constrained terminal.** Conversations support structured Markdown, tables, Mermaid diagrams, image previews, clickable references to files/artifacts/wiki pages, and inline approval/question prompts—going well beyond what a terminal UI can offer.
- **Keyboard-first yet immediately discoverable.** Fast modal keyboard navigation (`Cmd+J` and command palettes) remains a first-class workflow, while common actions and ongoing agent states are visible on screen without needing to memorize hidden shortcuts.
- **One preferred way for each job.** Focus on what matters most: built-in quick editor, grouped diff viewer, integrated terminals, rich artifacts, PR review, and built-in Wiki editor—with an easy "Open in external IDE" action whenever heavy editing is needed.
- **Isolated concurrent work.** Each session has its own checkout of any repository it edits. The built-in Editor respects agent write locks. Terminals show an active lock, and diffs include edits made through external tools.

---

## 2. Information Hierarchy

```text
Profile (Work / Personal subscriptions, GitHub identity, shared rules & skills)
 └── Workspace (Group of related repositories, shared rules/skills, repo overview)
      ├── Sessions (Primary sidebar gateway — instant draft composer, lazy per-repo checkouts)
      │    ├── Main Thread (starts at sessions/<id>/repos; explores <ws>/repos and checks out repos on demand)
      │    ├── Optional Child Threads (parallel work, different provider/model, directly interactive)
      │    └── Optional Review Threads (fresh-context code review in a disposable snapshot)
      ├── Tasks (Dedicated tab — durable issues/tickets with #numbers, subtasks, progress, comments)
      ├── Artifacts (Workspace- and task-discoverable versioned Markdown / interactive HTML)
      └── Pull Requests (Workspace-wide GitHub PR discovery, interactive PR review chats & comments)

Global (Not workspace-scoped)
 ├── General Chats (Lightweight standalone chats scoped to a profile)
 ├── Wiki (Versioned personal knowledge base edited by both human and agents)
 ├── Agents (Cross-workspace agent sessions and attention)
 └── Inbox (Cross-workspace notifications)
```

---

## 3. Profiles & Workspaces

### Profiles
- Settings lists shared preferences under **App Settings**. **Profiles & Providers** includes account and model defaults, instructions, MCP servers, and usage limits. Refreshing limits also updates the Usage popover.
- Developers keep distinct profiles (for example, **Work** and **Personal**) so the same provider can use different subscriptions and credentials without mixing them.
- Each profile owns its provider accounts, GitHub identity, profile-level agent instructions and skills, and visibility into subscription usage where available.

### Workspaces
- The bottom dock spans only the center pane and follows its edges as the sidebar and inspector resize or collapse. Both side panes extend to the bottom of the window. The left side opens the Command Palette in Default mode and shows the current mode and contextual shortcuts in Neovim.
- The right side shows **Remaining** with up to three provider quotas for the active profile. A count indicates additional accounts. In very narrow panes, only the active provider and its quota remain visible. Quotas refresh every minute while the app is active. Click the indicators or press **Cmd+Shift+U** to refresh and see details for all profiles.
- In Settings, choose a workspace in the sidebar to edit its **General**, **Repositories**, **Storage & Cleanup**, or **PR Watch Rules** tab. The highlight follows the workspace being edited. **Active** marks the workspace open in the main window. Switching between workspaces keeps the current tab and preserves separate drafts while Settings stays open.
- Under **Repositories**, add a Git URL or local path, refresh the index, or expand its snapshot. **Remove…** asks for confirmation and explains any active agent or terminal blocking removal. Removal deletes the workspace mirror, PR checkouts, and clean or archived session checkouts. It preserves unarchived session checkouts with local commits or uncommitted changes. The source repository and other workspaces are unaffected.
- A workspace groups related repositories that are often changed together (typically 3–10 repositories) and belongs to exactly one profile.
- Every workspace inherits its profile's instructions and skills and adds workspace-specific instructions, skills, and provider/model routing preferences.
- A workspace maintains a staleness-aware overview/index of its repositories and how they relate so agents do not have to rediscover the codebase from scratch on every conversation.
- Workspaces are the home for discovering sessions, tasks, artifacts, and pull requests across those repositories.
- *(Future)* The same workspace experience extends cleanly to workspaces hosted on remote or cloud machines without changing the core workflow.

---

## 4. Sessions and Tasks

Start a Session from the sidebar or from a Task. Starting a task or subtask opens a linked draft with implementation instructions prefilled. Edit the instructions and choose a model and reasoning effort before sending. The first prompt creates the session and gives it an editable title; an attached implementation target moves from Todo to In Progress only once the session is created. Agents can explore workspace repositories immediately and check out repositories as work requires. Tasks keep the issue description, subtasks, comments, progress, and links available across sessions. A session started from a task receives that context.

The model picker shows up to five recently used models across the profile’s provider accounts. Select a model name to reuse its highlighted effort, or select an effort in that row to apply both choices. The composer’s ⇄ button switches back to the previous combination. Use ↑/↓ to move between models, ←/→ to preview effort, Return to apply, and Escape to cancel. Recent updates when the host accepts a submission.

Archive a session to keep its conversations available after its checkouts are removed. The app warns about uncommitted work and local-only commits before cleanup. Linked tasks, their artifacts, and pull requests survive the session.

See the [Session and Task redesign](session-and-task-redesign.md) for the workspace interaction details.

## 5. Desktop Layout and Navigation

- The Sessions sidebar shows a flat list by activity with linked task numbers. The workspace navigation also opens Tasks, Artifacts, Pull Requests, Editor, and Workspace Settings.
- The session header lets the developer switch between Main, Child, and Review threads. Child threads are interactive and can use any provider configured for the workspace. Coordination cards link to the relevant conversation or diff. Approvals and questions also appear under **Agents**.
- A review opens with its own conversation and a snapshot pinned to the code state it reviews. The reviewer can run checks while implementation continues, and findings retain links to the reviewed code.
- In the session inspector, **Threads** lists child and review threads under **Main**. Select a row to open its conversation. Use the disclosure arrow beside Main to hide or show its threads. When collapsed, Main shows counts for running threads and threads that need attention. Hover over a row for the full title, provider, status, and any pinned review revisions.
- **Repositories** groups branches by source repository. Each local branch and each open or merged session PR head counts once. A default branch shown only as a base does not count. Each branch off the root starts with an elbow. A single child continues straight down from its parent. At a fork, the tree indents the children and keeps the parent line visible until the last sibling. Select **Show more** to reveal the middle of a long stack.
- A branch icon marks a checkout, and purple marks a merged PR. Branches linked to a PR show its number. Hover over a numbered branch for **Review**, **Terminal**, and **Editor**. Review opens the PR in Devcroft and leaves your checkout alone.
- Terminal and Editor reuse the branch’s existing checkout or switch a clean checkout in place. Devcroft prefers the local branch, including unpublished commits, and fetches the PR head if the branch is missing. If the session has no checkout for that repository, the first action creates one. Save editor drafts and commit or stash changes before switching. An agent’s write lock blocks a switch.
- A **local** branch can be checked out separately from its local commits. Checkouts without a PR show line counts and offer Change Base, Diff, Editor, and Terminal.
- The session diff compares a stacked checkout with its immediate parent and includes uncommitted changes. If the stack has a missing or ambiguous link to the configured base, the checkout uses that base directly.
- Linked tasks, checked-out repositories, artifacts, and PRs have separate sections in the session inspector. The Tasks sidebar groups tasks by status and supports search and filtering.
- Task details show the description, acceptance criteria, subtasks, and activity. Unfinished subtasks start expanded. Completed subtasks start collapsed. The inspector shows Sessions, Pull Requests, and Artifacts only when the task has links in that section. Use **Task actions → Link…** to add the first link or **New session** to start a linked session.
- On wide monitors, the developer can view Main alongside a child thread, diff, or artifact.

## 6. Supporting Product Surfaces

### Built-in Editor and Diff
- Browse a read-only repository mirror in **Editor** before checkout. **Ask** opens a new session draft with the file path and any selected lines. Review the prompt before sending.

- Opening a repository from a session selects its checkout in the workspace Editor. The branch menu above the file tree switches between the default branch and ready session checkouts. The **Session** button in the header returns to the session that owns the selected checkout.
- Each checkout keeps its own tabs and drafts. When an agent holds the write lock, the editor shows a read-only notice and links to the owning thread when available.
- After a repo lock clears, clean buffers reload from disk. Unsaved buffers offer a comparison and let the developer keep their draft.
- The session diff groups changes by repo and offers changes against the checkout base, uncommitted changes, and per-turn checkpoint diffs. A diff selection can be attached to a prompt as a link back to the selected lines.

### Links in session chat
- Use `[Limiter](api/src/limiter.rs)` for a file in the `api` repository. Encode spaces as `%20`. The Editor opens the session checkout when ready, otherwise the workspace mirror. Absolute paths and local `file://` links must point inside a ready checkout for this session or a workspace repository.
- To share a screenshot, add it as a PNG, JPEG, GIF or WebP asset using `create_artifact` and paste the asset’s returned `chat_markdown` into the reply. Keep the leading `!` for an inline image or remove it for a text link that opens the preview.

### Artifacts
- Open the origin thread when available or choose **Discuss in new session**. Switching between them preserves the draft and its selection.
- The Artifacts sidebar groups the workspace by topic, with **Uncategorized** last. Each group lists its most recently updated artifacts first. Search matches titles, formats and topic names. Filters reveal matching artifacts inside collapsed groups without changing your expansion choices.
- Use the folder button next to an artifact to move it. Choose an existing topic, enter a new name or pick **Uncategorized**. Check more rows to move several together. A topic’s menu lets you select its visible artifacts, rename it, merge it into another topic or delete the topic. Deleting a topic leaves all of its artifacts in **Uncategorized**. Organizing artifacts preserves their timestamps and revisions.
- Before publishing, agents use `list_artifact_topics` to discover workspace topic names and active counts. Artifact access remains scoped to the session. Pass `topic` to `create_artifact` to reuse a name or create one with the first publication. Names are case-insensitive, collapse whitespace and allow up to 80 characters. Omit `topic` on `update_artifact` to keep the current assignment or send an empty string to clear it.
- The sidebar shows each artifact’s last update. Choose a revision from the title, switch between Preview and Source, or jump to a Markdown section from On this page. The assistant can summarize the selected revision, explain decisions, and identify open questions and risks.
- HTML opens in **Interact** so you can use the prototype immediately. Choose **Annotate** to select text or click an element to reference it in chat. Press ⌘⌥A to switch modes without losing the prototype’s state. Both modes run offline.
- Markdown renders Mermaid diagrams and images from the selected revision. Use a relative manifest path or an exact `devcroft:artifact/<id>/<rev>/<path>` link. External images stay blocked. Standalone PNG, JPEG, GIF, WebP and SVG previews support **Reference in chat**.
- **Diff** compares the selected revision with another revision, including asset changes. To bring back an earlier revision, select it and choose **Artifact actions → Restore this revision**. Confirmation creates a new revision and preserves the original history.
- Session agents can pass `file_path` instead of `content` or `content_base64` for the body and each asset in `create_artifact` and `update_artifact`. Relative paths start at the session repos directory. Absolute paths must be inside that directory or the workspace repos directory. The body and individual files are limited to 2 MiB each, with up to 64 assets totaling 24 MiB. The `restore_artifact_revision` tool requires the artifact ID, the older `rev` and the current `expected_rev`.
- Artifacts are workspace-owned and versioned. They are discoverable from the workspace gallery, the producing session, and linked tasks.
- **Targeted selection feedback:** Selecting a passage of text or a visual HTML element attaches a structured anchor reference directly into the active conversation (clickable back to that exact artifact revision and selection). The developer can also start a new session anchored to the artifact.

### Pull Request Review
- PR Watch Rules loads saved rules immediately. Choose **Discover open PRs** to preview matches on GitHub.
- The PR home page groups pull requests by repository. Selecting a row previews the PR and shows available checks, open threads, changed files, and linked work. Linked Work opens tasks, directly linked sessions, and sessions associated with those tasks.
- Open Review puts the file tree, unresolved threads, and viewing progress on the left, the description and diffs in the center, and the review assistant on the right. All PRs returns to the selected row.
- Workspace-scoped GitHub PR discovery (covering both task-linked and external PRs) with filters (`created by`, `participating`, `state`), CI check status, and GitHub comments.
- Developers can mark PRs as **watched** to receive Inbox notifications on approvals, comments, or merges.
- **First-class interactive PR Review chat:** Each reviewed PR opens alongside its diff, GitHub comments, CI checks, and a dedicated PR review agent thread. Selecting code blocks in the PR diff attaches file/line anchors directly into the chat, and Devcroft lazily materializes a read-only checkout at the PR head commit whenever deeper repository inspection is needed.
- **Direct & batched GitHub actions:** Developers can post single comments or approve directly, batch inline comments into a GitHub pending review (`Approve` / `Request Changes` / `Comment`), and ask the PR agent to **draft** suggested review comments that the developer explicitly reviews before anything is posted to GitHub.

### General

Choose **General** at the top of the workspace switcher to use Chat or Wiki. Only the current destination is checked. Switching back restores the last section used in that destination. The settings gear remains available in either destination. General opens a global shell and omits workspace branch information.

### General Chats
- Dedicated space for lightweight, standalone chats not tied to any workspace (scoped to a Profile, starting in a dedicated scratch directory) with Rename and Delete in each row’s actions menu. Choose a profile above search. New Chat opens a local draft and the first message creates the conversation.
- Runs **without filesystem sandboxing** (`Host access (unsandboxed)` notice beside the composer) so agents can inspect and fix issues anywhere on the machine while keeping profile credential isolation, interactive approval prompts (`on-request` by default), and Wiki MCP access.
- Uses the same rich chat UI (Markdown, tables, Mermaid, Wiki references, local file/image attachments, approvals) without workspace artifacts, task, git, or child-thread machinery.

### Wiki (Versioned Personal Knowledge Base)
- New entries suggest a slug from the title and optional folder. Edit the slug to override it. Edits autosave after a pause. A conflicting disk change opens a comparison before overwrite.
- Global knowledge base (not tied to a workspace or profile) stored as plain Markdown files with a built-in NSH `RichEditor` UI (formatting bubble menu, `[[wiki-link]]` autocomplete, structured title/tags frontmatter header, optional Raw Markdown view toggle, page inspector with tags, outline and backlinks, and a History dialog).
- **Shared by human and agents with effortless undo:** Both the developer and agents can search, read, and write to the Wiki directly (agents update Wiki entries directly without blocking on approval prompts). Every edit—human, external editor, or agent—is **versioned** with clean attribution (never bundling unrelated external edits into an agent's change), making it easy to inspect history/diffs and undo any change in one click.
- Developers can reference Wiki entries in conversations, and agents can search the Wiki automatically when relevant.
- *(Future)* The Wiki extends cleanly to remote workspaces via Git sync or a reachable Wiki endpoint.

### Terminal drawer
- **Cmd+/** toggles the resizable drawer. In Neovim Normal mode, **t** opens it where the current pane offers Terminal. **Ctrl+\ Ctrl+n** or the configured escape shortcut returns focus to navigation.
- The drawer opens in the current checkout when available. Use the repository and branch menus to choose a different checkout, the workspace root, or a global shell. Switching contexts or hiding the drawer leaves shell tabs running.

### Header activity
- **Inbox** brings together agent activity and notifications from across workspaces. The toolbar shows the running count separately from the notification count.
- **Needs attention** lists approvals, questions, and blockers. **Running now** shows live elapsed times and the repositories in use. A repository name is omitted when it repeats the workspace name.
- The remaining updates are grouped by date. A blue dot marks unread updates, and **Mark all read** appears while there are unread updates.

<img src="images/inbox.png" width="440" alt="Inbox with two running sessions and updates grouped by date" />

---

## 7. Reliability Expectations (What the User Must Be Able to Trust)

- **Closing and reopening the app loses nothing:** Reopening Devcroft reconnects seamlessly and restores live progress, running/queued threads, pending approvals/questions, open blockers, terminals, and diffs.
- **No duplicate or ghost edits:** Cancelling an agent or restarting after an unexpected crash never causes two agents to edit the same repository at once or silently re-run an uncertain write attempt twice.
- **Responsive under load:** Typing, scrolling long conversations, streaming agent responses, echoing fast terminal output, and switching sessions remain smooth and preserve scroll position and text selections.
