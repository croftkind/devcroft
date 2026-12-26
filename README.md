# Devcroft

Devcroft pairs a native NSH desktop client with a local Rust host (`devcroft-host`) for agent sessions, repository workspaces, tasks and code review.

## Run an isolated dev sandbox (safe for self-hosting)

The [mise configuration](mise.toml) pins Rust 1.98.0, Zig 0.17.0, and
[NSH 0.11.0](https://github.com/longbridge/nsh/releases/tag/v0.11.0). On first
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

## Verify

```sh
cargo fmt --all -- --check
cargo test --workspace --locked
mise run test-isolation
cd desktop
mise exec -- nsh check App.tsx
mise exec -- nsh test App.test.tsx
```

See the [backend architecture](docs/devcroft-v2-architecture.md) for host and
storage details, the [UX specification](docs/devcroft-ux.md) for product
behavior, and the [Session and Task redesign](docs/session-and-task-redesign.md)
for the current cutover plan.
