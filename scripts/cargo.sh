#!/bin/sh
set -eu

# Use the same Cargo for mise and NSH. A replacement cargo on PATH can ignore
# CARGO_TARGET_DIR, leaving NSH looking for artifacts in the wrong directory.
case "${1:-}" in
  +*) export RUSTUP_TOOLCHAIN="${1#+}"; shift ;;
esac
CARGO=$(rustup which cargo)
export CARGO
if command -v mbx >/dev/null 2>&1; then
  MBX_CARGO_SHIM_MODE=1 exec mbx "$@"
fi
exec "$CARGO" "$@"
