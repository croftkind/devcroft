# Workspace threading from a fresh start

## Goal

Let a developer explore several repositories, turn a discussion into a task, and carry it through implementation and review. A one-repo fix should take one conversation and one provider turn. A multi-repo change should give the developer a shared brief, parallel work, and a diff they can trust.

I would keep the local Rust host, SQLite, native desktop, and self-contained task checkouts. I would change the unit of execution. Each task has a set of repositories, and each writable provider attempt works in exactly one of their checkouts. The host (`workspace-service`) owns scheduling. Work starts against fresh per-workspace Devcroft Next schemas. [Backend architecture](../docs/devcroft-v2-architecture.md) · [Existing architecture plan](devcroft-v2.md) · [Checkout and provider findings](../docs/milestone-1-findings.md)

## Non-goals

Cross-repo atomic Git commits, arbitrary agent hierarchies, and data import from earlier development builds. Provider switching and autonomous chains of follow-up work can follow the first working release.

## Approach

### What the developer sees

- **Explore.** A workspace chat records a commit per selected repo. File reads, search, and the index use that commit. If shell exploration is needed, the host materializes a read-only checkout at the same commit. Switching a branch or pulling updates changes the chosen repo's pin for the next turn. Creating a task copies the pins, brief, and selected artifacts. The original chat stays open and can create another task.
- **Work in one repo.** Opening an API-only task takes the developer straight to its API conversation and diff. Their prompt starts a writer in that checkout. A coordinator model never has to read the prompt and repeat it to an implementer.
- **Coordinate across repos.** Adding a web repo exposes an Overview beside API and Web. The original API conversation keeps its ID and history. Overview holds the task brief, cross-repo decisions, and assignment status. Its optional coordinator reads each repo's latest completed checkpoint or pinned base and proposes assignments. Each repo conversation receives its scoped instructions and can be opened directly.
- **Review.** Clicking Review pins a completed attempt's checkpoint and the revision of the instructions that attempt used. A fresh reviewer gets a separate writable copy so tests can run while implementation continues. Findings link back to the reviewed tree. If the brief changes afterward, the UI can show both revisions.

For example, a developer asks API to change a field name, then discovers a web client depends on it. They add Web, record the new contract once, and assign it to API and Web. Both can work immediately. A later change to web copy queues work only for Web. Reviewing API still opens the exact API tree produced for the contract change.

### What the host records

| Record | Responsibility |
| --- | --- |
| Task and task repository | The deliverable, its workspace, and each selected repo's pinned base and canonical checkout. One persistent implementation conversation per task repo. |
| Conversation and message | The user-visible history for exploration, overview, implementation, or review. A provider-native session is an optional resume handle scoped to the conversation, profile, provider, and compatible checkout. |
| Brief revision and assignment | Shared decisions and repo-specific instructions. Each actionable item names its target repos. A plan edit uses an expected revision and advances the desired assignment revision for affected repos. |
| Work request and attempt | The requested work and one execution of it. User prompts and coordinator assignments use the same queue. Retries get a fresh attempt ID, process or isolated channel, and scratch directory. |
| Checkpoint and report | An attempt's before/after Git refs, immutable commit OIDs, checkout identity, instruction revision, outcome, and summary. Key checkpoint rows by attempt and repo and include the attempt ID in the Git refs. |

### Where concurrency lives

1. **Serialize at the checkout.** In one SQLite transaction, claim the next eligible request and reserve its task repo for that attempt. Two repos can run concurrently. A second prompt for a busy repo queues visibly. Adding a repo prepares a separate checkout and marks it ready after publication. A live API writer's sandbox cannot expand when Web appears.
2. **Finish the attempt before handing over the checkout.** A progress report can arrive while tools are still running. On confirmed stop, capture the final tree while holding the reservation. Use the attempt's retained before/after refs to pin the Git objects, then commit the checkpoint, outcome, and release together in SQLite. A Git ref written before a host crash can be reconciled using its attempt ID. If execution or checkpoint capture is uncertain, keep the reservation and surface recovery in the UI. A retry is an explicit new attempt.
3. **Keep decisions and provider output distinct.** The desktop and coordinator submit typed commands through the same host service. Scope, profile, revision, and command ID are validated there. In the first release a coordinator returns proposed assignments in its final structured result. The host validates that result and commits accepted assignments and queue entries once. An adapter that lacks structured results can present editable draft assignments in Overview. Filesystem edits stay within the writer's checkout and temp directory.
4. **Deliver plan changes without starting a conversation loop.** A running attempt finishes against the revision it received. Further edits coalesce to the latest desired revision for that repo. A stale completion stays visible and cannot mark the newer assignment done. Reports update Overview immediately. Blockers go to the developer's inbox. A repo conversation can propose a shared change, and accepting it in Overview records the decision and schedules the affected repos.

The desktop offers **Take over checkout** for a person who wants a writable editor or terminal. The host records the request, blocks further dispatch, and transfers the checkout to the developer once the active writer has stopped and its checkpoint is recorded. That reservation survives reopening the desktop. **Return to agent** releases it and lets queued work continue from the edited tree. External shell changes remain possible and should be visible in the diff.

### First release

Build one vertical slice with the scripted adapter and Codex: pinned exploration → create task → edit one repo → inspect diff → reopen after restart. Then add a second repo, explicit assignments, parallel execution, and checkpoint review. That delivers the core workflow with a queue per repo and a revisioned brief. Automatic coordinator wake-ups, dependency graphs, and routing across more providers can be added when actual tasks show where they save work.

## Files that own this behavior

| Area | Existing starting points |
| --- | --- |
| Durable state, commands, and work admission | [Initial schema](../crates/host/migrations/0001_initial.sql), [store](../crates/host/src/store.rs), [run service](../crates/host/src/runs.rs) |
| Pinning, materialization, checkpoints, and provider scope | [Workspaces](../crates/host/src/workspaces.rs), [checkouts](../crates/host/src/checkouts.rs), [provider adapters](../crates/host/src/providers/mod.rs) |
| Desktop snapshots and navigation | [Workspace protocol](../crates/protocol/proto/devcroft/v1/workspace.proto), [thread protocol](../crates/protocol/proto/devcroft/v1/thread.proto), [workspace layout](../desktop/screens/WorkspaceLayout.tsx), [conversation](../desktop/screens/WorkspaceConversation.tsx) |

## Acceptance criteria

- Take over a checkout with work queued, reopen the desktop, and edit a file. The queue starts only after the developer returns control.
- A branch can move after exploration. A task created from that discussion still starts from the commits the chat read.
- A single-repo prompt executes once. Expanding the task to two repos preserves the first conversation. Both repos can run concurrently, and two writers targeting the same checkout serialize.
- Change only Web's assignment twice while it is running. Web gets one follow-up at the latest revision. API stays idle.
- Cancel a writer, delay its terminal event, and restart the host. Its successor waits until ownership is resolved. Reopening the desktop reconstructs the task, queue, and diff from the host.
- Fail an attempt, retry it successfully with different content, and review the retry. The reviewer sees the second tree, can run tests, and cannot change the canonical checkout through its review sandbox.

## Verification commands

During implementation, put queue and restart cases in the existing gRPC suite and the pinning and retry cases in the checkout suite. Run the desktop tests from `desktop/`.

```sh
cargo test --locked -p devcroft-next-host --test grpc_integration
cargo test --locked -p devcroft-next-host --test checkouts
cargo test --workspace --locked
(cd desktop && mise exec -- nsh test App.test.tsx)
```

## Risks / open questions

- **Cross-repo convenience.** A task-wide agent could edit two repos in one shell session. This design requires two assignments for that change. The payoff is fixed write scope and independent cancellation and review. Linked API and Web assignments should be creatable in one Overview action.
- **Exploration cost.** Pinned shell views need disk space and preparation time. Measure first-turn latency on a large repo. Git-object reads cover file browsing without preparing a working tree. Retain pins while a chat or task references them so branch movement and garbage collection cannot invalidate them.
- **Provider continuity.** Measure launch and resume cost with an attempt-scoped channel. If a provider cannot resume under the required profile and scope, start it from the host's brief, repo conversation summary, and accepted assignment revision.
