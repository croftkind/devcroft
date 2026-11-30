# Devcroft Next

Devcroft Next opens the native NSH recreation of the workspace prototype. The
demo state lives in memory and resets when the desktop relaunches.

## Run the preview

The [mise configuration](mise.toml) pins Rust 1.98.0 and
[NSH 0.7.1](https://github.com/longbridge/nsh/releases/tag/v0.7.1). On first
launch, mise downloads the toolchain for your platform. You can run
`mise install` separately to set it up ahead of time.

```sh
mise run dev
```

Each launch builds the preview host, stops the host for the configured preview
data directory, and starts the rebuilt helper before opening the desktop.
Restarting the host interrupts any agent runs and terminals it owns.

## Stage or install

Run `mise run package-preview` to stage the desktop and its matching host in a
new directory under `dist/`. On macOS, open the staged **Devcroft Next.app**
alongside **Devcroft.app**. The preview bundle ID is
`com.devcroft.desktop.next`. On Linux, run `devcroft-next` inside the staged
directory. The scripts also work without mise as `./scripts/preview.sh dev`
and `./scripts/preview.sh package`. For direct script use, put `nsh` 0.7.1 on
PATH or set `NSH_BIN` to its absolute path.

To install a staged preview, run
`python3 scripts/preview_install.py install <absolute-app-directory> <staged-bundle>`.
To remove the installed preview, run
`python3 scripts/preview_install.py uninstall <absolute-app-directory>`.
The data directory remains available for reinstall.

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
