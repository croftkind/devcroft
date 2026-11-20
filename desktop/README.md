# Devcroft Next desktop

`App.tsx` renders the connection state. The Rust module in `src/lib.rs`
exposes the host handshake to TSX and runs the IPC client on a blocking worker.
Use the launch and package tasks from the [repository root](../README.md) to
build the matching host alongside the desktop.
