# Devcroft Next

Native NSH desktop client and local Rust host (`devcroft-next-host`) that runs
side-by-side with stable **Devcroft.app** without replacing it.

## Run an isolated dev sandbox (safe for self-hosting)

The [mise configuration](mise.toml) pins Rust 1.98.0, Zig 0.17.0, and
[NSH 0.7.1](https://github.com/longbridge/nsh/releases/tag/v0.7.1). On first
launch, mise downloads the toolchain for your platform. You can run
`mise install` separately to set it up ahead of time.

```sh
mise run dev
```

`mise run dev` defaults to an isolated checkout-local data directory
(`.dev-data/`), automatically seeds it with sample profiles, workspaces,
tasks, diffs, artifacts, wiki pages, and general chats on first launch, and
shows a `DEV` badge in the title bar. You can build and test changes to
`devcroft-next` from inside your installed daily-driver **Devcroft Next.app**
without stopping or mutating your live host.

- Run `mise run seed-dev -- --reset` to wipe and reseed `.dev-data/`.
- Run `DEVCROFT_NEXT_SEED=0 mise run dev` against an empty directory to test onboarding.
- Override the sandbox directory with `DEVCROFT_NEXT_DATA_DIR=/abs/path`.

## Install or upgrade on macOS

```sh
# Build, package, and install /Applications/Devcroft Next.app
mise run install

# Same, and immediately restart the background host and reopen the app
# (run from an external terminal if you have active runs in Devcroft Next)
mise run install -- --restart

# Uninstall /Applications/Devcroft Next.app (preserves data & stable Devcroft.app)
mise run uninstall
```

On macOS, **Devcroft Next.app** (`com.devcroft.desktop.next`) installs alongside
**Devcroft.app** (`com.devcroft.desktop`) and defaults its storage to
`~/devcroft-next` with host logs at `~/devcroft-next/logs/host.log`. When you
upgrade while a background host is already running, the app shows a **Restart
Host** banner when you're ready to switch to the updated daemon.

You can also stage a bundle in `dist/` without installing via
`mise run package-preview`, or install to a custom absolute directory via
`./scripts/preview.sh install /abs/path`. For stable macOS notification
permissions across reinstalls, set `DEVCROFT_NEXT_CODESIGN_IDENTITY` to a local
code-signing certificate.

## Verify

```sh
cargo fmt --all -- --check
cargo test --workspace --locked
mise run test-coexistence
cd desktop
mise exec -- nsh check App.tsx
mise exec -- nsh test App.test.tsx
```

See [the backend architecture](docs/devcroft-v2-architecture.md) for the host
architecture (self-contained `devcroft-next-host`, per-workspace `workspace.db`,
and versioned Markdown Wiki), [the UX spec](docs/devcroft-ux.md) and
[threading model](docs/threading-model.md) for workspace & task behavior, and
[the Devcroft architecture plan](devcroft:artifact/art-tjvvrxgr) for the delivery
sequence and coexistence checks.
