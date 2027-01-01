# Devcroft

Devcroft pairs a native NSH desktop client with a local Rust host (`devcroft-host`) for agent sessions, repository workspaces, tasks and code review.

## Run an isolated dev sandbox (safe for self-hosting)

The [mise configuration](mise.toml) pins Rust 1.98.0, Zig 0.17.0,
[mr-boxington 2.5.1](https://mr-boxington.jdx.dev/) (mbx), and
[NSH 0.12.0](https://github.com/longbridge/nsh/releases/tag/v0.12.0). On first
launch, mise downloads the toolchain for your platform. You can run
`mise install` separately to set it up ahead of time.

```sh
mise run dev
```

`mise run dev` starts in `cluster-platform` on the first launch and stores its
sample data in `.dev-data/fixtures-v1/`. Later launches reuse that sandbox.
The window displays `[DEV]`, and the script prints the data and host log paths.
Previous dev data at the top level of `.dev-data/` stays on disk.

Use `mise run dev -- --fresh` for a new set of examples, including unanswered
approvals and questions. Each fresh run uses a separate `.dev-data/fixtures.*`
directory. Use `DEVCROFT_SEED=0 mise run dev -- --fresh` to check onboarding.
Set `DEVCROFT_DEV_DATA_DIR=/abs/path` to reuse a specific sandbox. Both dev
commands use `.dev-data/config` for settings. Before restarting or seeding,
they check that the sandbox cannot replace the daily data directory.

For the installed app, `DEVCROFT_DATA_DIR` overrides the saved storage folder.
Without either setting, the host uses `~/devcroft`. Set `DEVCROFT_CONFIG_DIR`
to override the location of `settings.json`.

### Sample data by feature

| Feature | Sample to open |
| --- | --- |
| Workspaces and repo switching | Switch between `cluster-platform` (three repos) and `personal-tools` (one repo). |
| Sessions, chat, and review | Open **Architecture exploration** or **Add per-account rate limiting**. The latter includes a main thread, a delegated web thread, and a review. |
| General Chats | Open **Daily scratchpad & release checklist** under Work or **Weekend reading & dotfiles notes** under Personal. |
| Inbox and error handling | Open **Approve a proposed edit**, **Answer an agent question**, or **Retry a failed turn**. The Inbox also has an update for PR #42. |
| Tasks | **Add per-account rate limiting** has a completed subtask, a comment, and links to a session, artifacts, and a PR. **Migrate health checks to structured JSON** is a todo. |
| Editor, search, diffs, and terminal | Use **Add per-account rate limiting** to search for `TokenBucket`, inspect checkpoint and uncommitted changes, or open a shell in a checkout. |
| Pull requests | Open **Keep health checks out of the rate limiter** (#42) for an offline checkout and diff, check statuses, a review comment, and an editable draft. Workspace settings include a watch rule. |
| Artifacts | **Rate Limiter Rollout Plan** has two revisions. **Token Bucket Visual Explainer** opens in HTML preview. Select artifact text to try attaching it to a chat. |
| Wiki | **Architecture Overview**, **Rate Limiting**, and **Local Dev Workflow** link to one another. **Rate Limiting** has revision history. |
| Profiles, models, and usage | Switch between Work and Personal. The Scripted providers expose local responses and sample token, rate limit, and context data. |
| Navigation | Use the populated lists and editor to try the command palette and Neovim keys. Toggle the terminal drawer with Cmd+/. |

GitHub sign-in, remote PR writes, and live provider authentication use a real
test account. The bundled PR and Scripted providers are local fixtures.

## Install or upgrade on macOS

```sh
# Build, package, and install /Applications/Devcroft.app
mise run install

# Same, and immediately restart the background host and reopen the app
# (run from an external terminal if you have active runs in Devcroft)
mise run install -- --restart

# Uninstall /Applications/Devcroft.app (preserves data)
mise run uninstall
```

On macOS, **Devcroft.app** (`com.croftkind.devcroft`) uses `~/devcroft` by default.
If a different app occupies `/Applications/Devcroft.app`, move it aside before installing.
The installer only replaces an existing bundle with the expected ID and host.
Host logs are stored in `~/devcroft/logs/host.log`. When you
upgrade while a background host is already running, the app shows a **Restart
Host** banner when you're ready to switch to the updated daemon.

`mise run package` stages the application in `dist/`. On macOS it produces
`Devcroft.zip` so Notification Center won't open a staged copy. Move older
extracted builds out of `dist/` to the Trash if macOS opens the wrong app.
To install to a custom absolute directory, run
`./scripts/build.sh install /abs/path`. For stable macOS notification
permissions across reinstalls, set `DEVCROFT_CODESIGN_IDENTITY` to a local
code-signing certificate.

## Share Rust builds across checkouts

Run `mise install` and use Cargo through mise in each trusted checkout.
The project wrapper routes both Rust workspaces and the dev and packaging
scripts through mbx. No global `mbx setup` is needed. On Intel Macs, where
the pinned release has no binary, the wrapper uses a system mbx if available
and falls back to Cargo otherwise.

```sh
mise exec -- mbx doctor
mise exec -- cargo build --workspace --locked
(cd desktop && mise exec -- cargo test --locked --no-run)
mise exec -- mbx stats
```

Keep the cache and checkouts on the same APFS volume for copy-on-write
clones. Each checkout gets its own managed `target` link. Leave
`CARGO_TARGET_DIR` unset for automatic cleanup. An explicit target still
uses the compilation cache, but you manage that directory yourself.
`mbx doctor` may report that the global Cargo shim is absent. Check the
`mbx[cache]` summary from a build through mise to confirm the wrapper ran.

Managed providers use the host's mbx cache and link only the `mbx` directory
into their private XDG configuration. Terminals inherit the host environment.
To relocate the cache, run `mise exec -- mbx edit` and set `cache_dir` to
an absolute path, or set `MBX_CACHE_DIR` in the host environment. The environment takes
precedence. Existing provider-local config directories are left intact.
Zig's global cache and the fallback `SCCACHE_DIR` are also shared.

Automatic collection is enabled by default. On a laptop, try a 30 GiB
combined budget and expire idle targets after 14 days. These settings
apply to all projects using your mbx config. Preview GC before running it.

```sh
mise exec -- mbx settings set gc.max_total_size 30GiB
mise exec -- mbx settings set target.max_age 14d
mise exec -- mbx gc --dry-run
mise exec -- mbx gc
```

Run `mise exec -- mbx explain --last` in the relevant workspace to investigate
misses. For bypass details, run `mise exec -- mbx explain build --workspace --locked`
in a fresh checkout. Zig can still rebuild native libraries in each Cargo
output directory. Mise downloads the Ghostty source once to avoid a separate
download per build. When updating `libghostty-vt-sys`, match the archive in
`mise.toml` to its `GHOSTTY_VERSION` and `GHOSTTY_TARBALL_SHA256`. An explicit
`GHOSTTY_SOURCE_DIR` takes precedence.

On an Apple Silicon Mac, the commands above took 208 s for the workspace
and 173 s for desktop on the first pass, including per-target Ghostty
fetches. With the Rust cache warm and the shared source installed, two
fresh copies built in parallel took 43–44 s each for the workspace and
45 s each for desktop. APFS reported matching clone IDs and zero private
bytes for 519 MiB of workspace files and 2.2 GiB of desktop files between
the two copies. Actual free-space savings depend on the filesystem.

## Share an assignment with a child thread

By default the child gets your assignment and its own execution scope.
Use **Choose parent context** in the new child dialog or child draft to preview
and remove excerpts from the last 40 delivered messages. Select up to four
messages or individual references. The preview includes any shortening.
The host checks access again at dispatch and omits an unavailable brief.
The 6 KiB limit excludes the assignment.

For `delegate_child`, pass `share_context: true` and `brief_source_ids`.
Use a timeline item ID for text and append `#0` for its first attachment
reference. Selecting text alone does not share attached files. Independent
reviews receive none of this context. Child cards keep their short preview.
Completion metadata and automatic wakes include up to 1.5 KiB of status,
checks, recorded changes and reported remaining work per child. Use
`read_child_result` for the full answer and checkpoint diffs.

## Roll over a long conversation

In an idle main or child thread, enter `/rollover` or choose **Session → Roll Over
Thread Context**. The next message starts a fresh provider session. A divider
marks the handoff, and you can still scroll through earlier messages. Checkouts,
branches, uncommitted changes and linked work stay in the same Devcroft session.

When a thread has at least 50,000 tokens in context, the composer warns you
when the provider cache has likely expired. Choose **Continue Fresh with Handoff**
to roll over while keeping your draft, or **Resume Full Context** to dismiss the
warning for this period of inactivity.

Set **Cache lifetime** for each account in **Profiles & Providers**. **Auto**
uses the last cache lifetime reported for the current provider session. Claude
can report five minutes or one hour. Without a reading, Devcroft assumes five
minutes for Claude and one hour for other providers. You can choose a preset
or enter a custom number of minutes. This estimate also determines when
Devcroft can suggest or automatically run warm compaction. It does not change
the provider’s cache retention or billing.

In **Workspace Settings**, turn on **Automatic context rollover** to roll over
on send once the cache has likely expired and the thread has been idle for
more than an hour, at the same token threshold. It starts off disabled.
**Resume Full Context** overrides this setting for the current wake. Setting
**Cache lifetime** to **Off** disables cache warnings, automatic rollover and
warm compaction for that account. Manual rollover and compaction remain available.

By default the host builds the handoff locally without a model call. Each
rollover saves up to 32 KiB of source evidence. A fresh provider receives up to
24 KiB of historical text before the current request. Inspect the divider for
the original goal, ordered corrections, reported checks, open problems, exact
references and any cuts. Long answers retain both ends. A reported tool success
alone does not establish a process exit code. Earlier messages remain available.

Switching providers leaves the saved rollover boundary unchanged. A compatible
resume skips history. If a provider rejects a resume, the divider warns that
Git was not refreshed. Inspect the checkout before relying on historical changes.
Independent reviews keep their pinned snapshot.

### Optional rollover summaries

Open **Profiles & Providers → Instructions → Handoff Summarizer** to choose
**Local Ollama** and enter an installed model. Devcroft sends bounded text
excerpts to the loopback server at `127.0.0.1:11434` only on rollover. Use
an offline server and a local model. The server may see private material in
messages. No proxy, redirects, file bodies, Git snapshot or tool traces are used.
The old `rollover-model` file is imported once during upgrade. Choose
**Deterministic** to turn model calls off.

The model selects up to six source IDs. Devcroft shows the original excerpts
as an interpretation alongside the factual record. It rejects unknown IDs,
extra fields and incomplete output. The divider shows the model or fallback
reason. The timeout is 25 seconds. There is no remote fallback. Configured
providers and outgoing sessions remain unavailable until an adapter can
disable tools, MCP and filesystem access without starting a work turn.

### Recover earlier messages

In a main or child thread, the agent can call `search_conversation_history`
with `{"item_ids":["<source item ID>"]}` to recover both ends of a clipped
message, or `{"query":"use the second branch"}` to find text in the middle.
The search covers only delivered messages in that thread. It skips the
current request, queued turns, tool traces, private reasoning and generated
handoffs. Independent reviews cannot use it.

Supply one case-sensitive literal (1–256 UTF-8 bytes) or 1–8 distinct IDs
(up to 128 bytes each). Empty or blank inputs are rejected. Each call searches
up to 128 timeline rows, reading at most the first 64 KiB of each message.
Results are historical data, newest first, with up to eight 900-byte excerpts
and 8 KiB of compact JSON plus the standard MCP text copy. Repeat the same
lookup with the returned `before_seq` while it is present, even for empty
pages. `clipped` marks shortened excerpts. `message_scan_clipped` means
some text exceeded the per-message limit and remains outside the search.

## Verify

```sh
mise exec -- cargo fmt --all -- --check
mise exec -- cargo test --workspace --locked
mise run test-isolation
cd desktop
mise exec -- cargo test --locked
mise exec -- nsh check App.tsx
mise exec -- nsh test App.test.tsx
```

See the [backend architecture](docs/devcroft-v2-architecture.md) for host and
storage details, the [UX specification](docs/devcroft-ux.md) for product
behavior, and the [Session and Task redesign](docs/session-and-task-redesign.md)
for the current cutover plan.
