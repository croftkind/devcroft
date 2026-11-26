# Devcroft Next desktop

`App.tsx` opens the native NSH demo. Task conversations, agent approvals, diffs,
editor buffers, workspace settings, and terminal output use sample data held
in memory. From this directory, run `mise exec -- nsh run`.

The Rust bridge in `src/` still targets the earlier host protocol. The demo
build uses the TSX entry by itself while the host integration is pending.
