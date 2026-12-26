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
  echo "Devcroft expects NSH 0.11.0, found $version" >&2
  exit 1
fi

case "$(uname -s)" in
  Darwin) platform=macos ;;
  Linux) platform=linux ;;
  *) echo "Builds are supported on macOS and Linux." >&2; exit 1 ;;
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
  "$CARGO" build --locked -p devcroft-host "$@"
}

stage_bundle() {
  build_host --release
  mkdir -p "$root/dist"
  if [[ "$platform" == macos ]]; then
    # Launch Services can select any visible copy with the same bundle ID.
    staged_out=$(mktemp -d "$root/dist/.package.XXXXXX")
    trap 'rm -rf "$staged_out"' EXIT
  else
    staged_out=$(mktemp -d "$root/dist/package.XXXXXX")
  fi
  # On macOS, NSH 0.10+ leaves the bundle unsigned when --sign is omitted;
  # we sign both devcroft-host and the final .app once the helper is installed.
  (cd desktop && "$nsh" package --target "$platform" --out "$staged_out")
  local helper="$target_dir/release/devcroft-host"
  if [[ "$platform" == macos ]]; then
    staged_bundle="$staged_out/Devcroft.app"
    local sign_id="${DEVCROFT_CODESIGN_IDENTITY:--}"
    install -m 755 "$helper" "$staged_bundle/Contents/MacOS/devcroft-host"
    local icon
    icon=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIconFile' "$staged_bundle/Contents/Info.plist")
    if [[ ! -s "$staged_bundle/Contents/Resources/${icon%.icns}.icns" ]]; then
      echo "Missing macOS app icon: $icon" >&2
      exit 1
    fi
    codesign --force --sign "$sign_id" "$staged_bundle/Contents/MacOS/devcroft-host"
    codesign --force --sign "$sign_id" "$staged_bundle"
    codesign --verify --deep --strict "$staged_bundle"
    [[ "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$staged_bundle/Contents/Info.plist")" \
      == "com.croftkind.devcroft" ]]
  else
    staged_bundle="$staged_out/devcroft"
    mv "$staged_out/Devcroft" "$staged_bundle"
    install -m 755 "$helper" "$staged_bundle/devcroft-host"
    ln -s "Devcroft" "$staged_bundle/devcroft"
    if [[ -f "$staged_bundle/com.croftkind.devcroft.desktop" ]]; then
      mv "$staged_bundle/com.croftkind.devcroft.desktop" "$staged_bundle/devcroft.desktop"
    fi
    # NSH writes its archive before we add the helper.
    tar -czf "$staged_out/Devcroft.tar.gz" -C "$staged_out" devcroft
  fi
}

default_install_dir() {
  if [[ -n "${DEVCROFT_INSTALL_DIR:-}" ]]; then
    printf '%s\n' "$DEVCROFT_INSTALL_DIR"
  elif [[ "$platform" == macos ]]; then
    printf '/Applications\n'
  else
    printf '%s/.local/opt\n' "$HOME"
  fi
}

cmd="${1:-}"
shift || true

case "$cmd" in
  dev|seed-dev)
    sandbox="${DEVCROFT_DEV_DATA_DIR:-$dev_data_dir}"
    unset DEVCROFT_DEV_DATA_DIR
    if [[ "$cmd" == dev ]]; then
      case "${1:-}" in
        --fresh)
          mkdir -p "$root/.dev-data"
          sandbox=$(mktemp -d "$root/.dev-data/fixtures.XXXXXX")
          ;;
        "") ;;
        *) echo "usage: mise run dev [-- --fresh]" >&2; exit 2 ;;
      esac
    fi
    build_host --features dev-seed
    export DEVCROFT_HOST="$target_dir/debug/devcroft-host"
    # Check the original settings before switching to the sandbox or restarting a host.
    "$DEVCROFT_HOST" check-dev-dir "$sandbox"
    export DEVCROFT_DATA_DIR="$sandbox"
    export DEVCROFT_CONFIG_DIR="$root/.dev-data/config"
    if [[ "$cmd" == seed-dev ]]; then
      exec "$DEVCROFT_HOST" seed "$@"
    fi
    export DEVCROFT_DEV="1"
    printf 'Dev data dir: %s\nHost log: %s/logs/host.log\n' "$DEVCROFT_DATA_DIR" "$DEVCROFT_DATA_DIR"
    cd desktop
    "$DEVCROFT_HOST" restart
    if [[ "${DEVCROFT_SEED:-1}" != "0" ]]; then
      "$DEVCROFT_HOST" seed
    fi
    exec "$nsh" run --target "$platform"
    ;;
  package)
    stage_bundle
    if [[ "$platform" == macos ]]; then
      ditto -c -k --keepParent "$staged_bundle" "$staged_out/Devcroft.zip"
      staged_bundle="$root/dist/Devcroft.zip"
      mv "$staged_out/Devcroft.zip" "$staged_bundle"
    fi
    printf 'Package staged at %s\n' "$staged_bundle"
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
            echo "usage: scripts/build.sh install [--restart] [install-dir]" >&2
            exit 2
          fi
          prefix="$arg"
          ;;
      esac
    done
    prefix="${prefix:-$(default_install_dir)}"
    trap 'if [[ -n "$staged_out" && -d "$staged_out" ]]; then rm -rf "$staged_out"; fi' EXIT
    stage_bundle
    python3 "$root/scripts/install.py" install "$prefix" "$staged_bundle"
    if [[ "$platform" == macos ]]; then
      installed_app="$prefix/Devcroft.app"
      installed_host="$installed_app/Contents/MacOS/devcroft-host"
      /System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$installed_app"
    else
      installed_app="$prefix/devcroft"
      installed_host="$installed_app/devcroft-host"
    fi
    printf 'Installed %s\n' "$installed_app"
    status_json=$(env -u DEVCROFT_DATA_DIR -u DEVCROFT_HOST -u DEVCROFT_DEV \
      "$installed_host" status --json 2>/dev/null || true)
    if [[ "$restart" -eq 1 ]]; then
      env -u DEVCROFT_DATA_DIR -u DEVCROFT_HOST -u DEVCROFT_DEV \
        "$installed_host" stop || true
      if [[ "$platform" == macos ]]; then
        open -a "$installed_app"
      fi
    elif [[ "$status_json" == *'"connected":true'* ]]; then
      printf 'A daily-driver host is currently running; click "Restart Host" in Devcroft when ready, or run with --restart from an external terminal.\n'
    elif [[ "$platform" == macos ]]; then
      printf 'Launch it from Applications or run: open "%s"\n' "$installed_app"
    fi
    ;;
  uninstall)
    prefix="${1:-$(default_install_dir)}"
    python3 "$root/scripts/install.py" uninstall "$prefix"
    printf 'Uninstalled Devcroft from %s (data directory preserved)\n' "$prefix"
    ;;
  *)
    echo "usage: scripts/build.sh dev [--fresh] | seed-dev [--reset] | package | install [--restart] [install-dir] | uninstall [install-dir]" >&2
    exit 2
    ;;
esac
