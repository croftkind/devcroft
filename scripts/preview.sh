#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
root="$PWD"
nsh="${NSH_BIN:-nsh}"
if ! command -v "$nsh" >/dev/null 2>&1; then
  echo "NSH 0.7.1 was not found. From the repository root, run mise install and mise run dev, or set NSH_BIN to the NSH executable." >&2
  exit 1
fi
version=$("$nsh" --version)
if [[ "$version" != "nsh 0.7.1" && "$version" != "nsh 0.7.1 "* ]]; then
  echo "Devcroft Next expects NSH 0.7.1, found $version" >&2
  exit 1
fi

case "$(uname -s)" in
  Darwin) platform=macos ;;
  Linux) platform=linux ;;
  *) echo "Preview builds are supported on macOS and Linux." >&2; exit 1 ;;
esac

# Keep the host build next to this checkout even under an inherited Cargo override.
export CARGO_TARGET_DIR="$root/target"
case "${1:-}" in
  dev)
    helper="$root/target/debug/devcroft-next-host"
    cargo build --locked -p devcroft-next-host
    cd desktop
    export DEVCROFT_NEXT_HOST="$helper"
    "$DEVCROFT_NEXT_HOST" restart
    exec "$nsh" run --target "$platform"
    ;;
  package)
    cargo build --release --locked -p devcroft-next-host
    mkdir -p "$root/dist"
    out=$(mktemp -d "$root/dist/preview.XXXXXX")
    (cd desktop && "$nsh" package --target "$platform" --out "$out")
    helper="$root/target/release/devcroft-next-host"
    if [[ "$platform" == macos ]]; then
      bundle="$out/Devcroft Next.app"
      sign_id="${DEVCROFT_NEXT_CODESIGN_IDENTITY:--}"
      install -m 755 "$helper" "$bundle/Contents/MacOS/devcroft-next-host"
      codesign --force --sign "$sign_id" "$bundle/Contents/MacOS/devcroft-next-host"
      codesign --force --sign "$sign_id" "$bundle"
      codesign --verify --deep --strict "$bundle"
      [[ "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$bundle/Contents/Info.plist")"         == "com.devcroft.desktop.next" ]]
    else
      bundle="$out/devcroft-next"
      mv "$out/Devcroft Next" "$bundle"
      install -m 755 "$helper" "$bundle/devcroft-next-host"
      ln -s "Devcroft Next" "$bundle/devcroft-next"
      if [[ -f "$bundle/com.devcroft.desktop.next.desktop" ]]; then
        mv "$bundle/com.devcroft.desktop.next.desktop" "$bundle/devcroft-next.desktop"
      fi
      # NSH writes its archive before we add the helper.
      tar -czf "$out/Devcroft Next.tar.gz" -C "$out" devcroft-next
    fi
    printf 'Preview staged at %s\n' "$bundle"
    ;;
  *) echo "usage: scripts/preview.sh dev | package" >&2; exit 2 ;;
esac
