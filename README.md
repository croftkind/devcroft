# Devcroft Next

The first preview is an NSH desktop that starts or reconnects to a local Rust
host. The desktop shows the host identity and protocol version. Quitting the
desktop leaves the host available for the next launch.

## Run the preview

The [mise configuration](mise.toml) pins Rust 1.98.0 and
[NSH 0.6.1](https://github.com/longbridge/nsh/releases/tag/v0.6.1). On first
launch, mise downloads the toolchain for your platform. You can run
`mise install` separately to set it up ahead of time.

```sh
mise run dev
cargo run --locked -p devcroft-next-host -- status --json
```

The `status` command only probes. To stop the preview host, run
`cargo run --locked -p devcroft-next-host -- stop`. Both commands take their
data directory from the environment. If you launch the preview with
`DEVCROFT_NEXT_DATA_DIR`, pass the same absolute path to these commands.

The default data directory is `~/Library/Application Support/devcroft-next`
on macOS and `${XDG_DATA_HOME:-$HOME/.local/share}/devcroft-next` on Linux.
Next uses a private socket and a persistent random host ID per data directory.
Choose a fresh absolute directory for each isolated preview you want to run.

## Stage or install

Run `mise run package-preview` to stage the desktop and its matching host in a
new directory under `dist/`. On macOS, open the staged **Devcroft Next.app**
alongside **Devcroft.app**. The preview bundle ID is
`com.devcroft.desktop.next`. On Linux, run `devcroft-next` inside the staged
directory. The scripts also work without mise as `./scripts/preview.sh dev`
and `./scripts/preview.sh package`. For direct script use, put `nsh` 0.6.1 on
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

See [the backend architecture](docs/devcroft-v2-architecture.md) for the service
topology (`main-service`, `workspace-service`, and `wiki-service`) and
[the architecture plan](plans/devcroft-v2.md) for the delivery sequence and
coexistence checks. Devcroft tracks the plan as artifact `art-tjvvrxgr`.
The design notes and T3Code study were copied from the stable checkout at
`224effb2228b585a3b0d2253a3943eccc8e155f2`. Links to stable code in the study
refer to that checkout.
