#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
root="$PWD"
# Give each incompatible fixture set its own sandbox so older dev data stays accessible.
dev_data_dir="$root/.dev-data/fixtures-v1"
nsh="${NSH_BIN:-nsh}"
if ! command -v "$nsh" >/dev/null 2>&1; then
  echo "NSH 0.11.0 was not found. From the repository root, run mise install and mise run dev, or set NSH_BIN to the NSH executable." >&2
  exit 1
fi
version=$("$nsh" --version)
if [[ "$version" != "nsh 0.11.0" && "$version" != "nsh 0.11.0 "* ]]; then
  echo "Devcroft Next expects NSH 0.11.0, found $version" >&2
  exit 1
fi

case "$(uname -s)" in
  Darwin) platform=macos ;;
  Linux) platform=linux ;;
  *) echo "Preview builds are supported on macOS and Linux." >&2; exit 1 ;;
esac

# Default to a checkout-local target directory while honoring an explicit CARGO_TARGET_DIR
# (for example, a shared cache across self-hosted task checkouts).
target_dir="${CARGO_TARGET_DIR:-$root/target}"
if [[ "$target_dir" != /* ]]; then
  target_dir="$root/$target_dir"
fi
export CARGO_TARGET_DIR="$target_dir"

staged_out=""
staged_bundle=""

build_host() {
  # NSH uses CARGO for its own builds. Use the pinned toolchain's Cargo for
  # both builds so it writes to the target directory NSH reads from.
  CARGO=$(rustup which cargo)
  export CARGO
  "$CARGO" build --locked -p devcroft-next-host "$@"
}

stage_bundle() {
  build_host --release
  mkdir -p "$root/dist"
  if [[ "$platform" == macos ]]; then
    # Launch Services can select any visible copy with the same bundle ID.
    staged_out=$(mktemp -d "$root/dist/.preview.XXXXXX")
    trap 'rm -rf "$staged_out"' EXIT
  else
    staged_out=$(mktemp -d "$root/dist/preview.XXXXXX")
  fi
  # On macOS, NSH 0.10+ leaves the bundle unsigned when --sign is omitted;
  # we sign both devcroft-next-host and the final .app once the helper is installed.
  (cd desktop && "$nsh" package --target "$platform" --out "$staged_out")
  local helper="$target_dir/release/devcroft-next-host"
  if [[ "$platform" == macos ]]; then
    staged_bundle="$staged_out/Devcroft Next.app"
    local sign_id="${DEVCROFT_NEXT_CODESIGN_IDENTITY:--}"
    install -m 755 "$helper" "$staged_bundle/Contents/MacOS/devcroft-next-host"
    local icon
    icon=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIconFile' "$staged_bundle/Contents/Info.plist")
    if [[ ! -s "$staged_bundle/Contents/Resources/${icon%.icns}.icns" ]]; then
      echo "Missing macOS app icon: $icon" >&2
      exit 1
    fi
    codesign --force --sign "$sign_id" "$staged_bundle/Contents/MacOS/devcroft-next-host"
    codesign --force --sign "$sign_id" "$staged_bundle"
    codesign --verify --deep --strict "$staged_bundle"
    [[ "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$staged_bundle/Contents/Info.plist")" \
      == "com.devcroft.desktop.next" ]]
  else
    staged_bundle="$staged_out/devcroft-next"
    mv "$staged_out/Devcroft Next" "$staged_bundle"
    install -m 755 "$helper" "$staged_bundle/devcroft-next-host"
    ln -s "Devcroft Next" "$staged_bundle/devcroft-next"
    if [[ -f "$staged_bundle/com.devcroft.desktop.next.desktop" ]]; then
      mv "$staged_bundle/com.devcroft.desktop.next.desktop" "$staged_bundle/devcroft-next.desktop"
    fi
    # NSH writes its archive before we add the helper.
    tar -czf "$staged_out/Devcroft Next.tar.gz" -C "$staged_out" devcroft-next
  fi
}

default_install_dir() {
  if [[ -n "${DEVCROFT_NEXT_INSTALL_DIR:-}" ]]; then
    printf '%s\n' "$DEVCROFT_NEXT_INSTALL_DIR"
  elif [[ "$platform" == macos ]]; then
    printf '/Applications\n'
  else
    printf '%s/.local/opt\n' "$HOME"
  fi
}

cmd="${1:-}"
shift || true

case "$cmd" in
  dev)
    # Isolate dev runs from the daily-driver data directory (~/devcroft-next) so
    # testing changes inside Devcroft Next never stops or mutates your live host.
    case "${1:-}" in
      --fresh)
        mkdir -p "$root/.dev-data"
        DEVCROFT_NEXT_DATA_DIR=$(mktemp -d "$root/.dev-data/fixtures.XXXXXX")
        export DEVCROFT_NEXT_DATA_DIR
        ;;
      "") export DEVCROFT_NEXT_DATA_DIR="${DEVCROFT_NEXT_DATA_DIR:-$dev_data_dir}" ;;
      *) echo "usage: mise run dev [-- --fresh]" >&2; exit 2 ;;
    esac
    export DEVCROFT_NEXT_DEV="1"
    helper="$target_dir/debug/devcroft-next-host"
    build_host --features dev-seed
    printf 'Dev data dir: %s\nHost log: %s/logs/host.log\n' "$DEVCROFT_NEXT_DATA_DIR" "$DEVCROFT_NEXT_DATA_DIR"
    cd desktop
    export DEVCROFT_NEXT_HOST="$helper"
    "$DEVCROFT_NEXT_HOST" restart
    if [[ "${DEVCROFT_NEXT_SEED:-1}" != "0" ]]; then
      "$DEVCROFT_NEXT_HOST" seed
    fi
    exec "$nsh" run --target "$platform"
    ;;
  seed-dev)
    export DEVCROFT_NEXT_DATA_DIR="${DEVCROFT_NEXT_DATA_DIR:-$dev_data_dir}"
    helper="$target_dir/debug/devcroft-next-host"
    build_host --features dev-seed
    export DEVCROFT_NEXT_HOST="$helper"
    "$DEVCROFT_NEXT_HOST" seed "$@"
    ;;
  package)
    stage_bundle
    if [[ "$platform" == macos ]]; then
      ditto -c -k --keepParent "$staged_bundle" "$staged_out/Devcroft Next.zip"
      staged_bundle="$root/dist/Devcroft Next.zip"
      mv "$staged_out/Devcroft Next.zip" "$staged_bundle"
    fi
    printf 'Preview staged at %s\n' "$staged_bundle"
    ;;
  install)
    restart=0
    prefix=""
    for arg in "$@"; do
      case "$arg" in
        --restart) restart=1 ;;
        -*) echo "Unknown install option: $arg" >&2; exit 2 ;;
        *)
          if [[ -n "$prefix" ]]; then
            echo "usage: scripts/preview.sh install [--restart] [install-dir]" >&2
            exit 2
          fi
          prefix="$arg"
          ;;
      esac
    done
    prefix="${prefix:-$(default_install_dir)}"
    trap 'if [[ -n "$staged_out" && -d "$staged_out" ]]; then rm -rf "$staged_out"; fi' EXIT
    stage_bundle
    python3 "$root/scripts/preview_install.py" install "$prefix" "$staged_bundle"
    if [[ "$platform" == macos ]]; then
      installed_app="$prefix/Devcroft Next.app"
      installed_host="$installed_app/Contents/MacOS/devcroft-next-host"
      /System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$installed_app"
    else
      installed_app="$prefix/devcroft-next"
      installed_host="$installed_app/devcroft-next-host"
    fi
    printf 'Installed %s\n' "$installed_app"
    status_json=$(env -u DEVCROFT_NEXT_DATA_DIR -u DEVCROFT_NEXT_HOST -u DEVCROFT_NEXT_DEV \
      "$installed_host" status --json 2>/dev/null || true)
    if [[ "$restart" -eq 1 ]]; then
      env -u DEVCROFT_NEXT_DATA_DIR -u DEVCROFT_NEXT_HOST -u DEVCROFT_NEXT_DEV \
        "$installed_host" stop || true
      if [[ "$platform" == macos ]]; then
        open -a "$installed_app"
      fi
    elif [[ "$status_json" == *'"connected":true'* ]]; then
      printf 'A daily-driver host is currently running; click "Restart Host" in Devcroft Next when ready, or run with --restart from an external terminal.\n'
    elif [[ "$platform" == macos ]]; then
      printf 'Launch it from Applications or run: open "%s"\n' "$installed_app"
    fi
    ;;
  uninstall)
    prefix="${1:-$(default_install_dir)}"
    python3 "$root/scripts/preview_install.py" uninstall "$prefix"
    printf 'Uninstalled Devcroft Next from %s (data directory preserved)\n' "$prefix"
    ;;
  *)
    echo "usage: scripts/preview.sh dev [--fresh] | seed-dev [--reset] | package | install [--restart] [install-dir] | uninstall [install-dir]" >&2
    exit 2
    ;;
esac
