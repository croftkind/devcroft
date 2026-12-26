#!/bin/bash
set -euo pipefail

tag='@TAG@'
archive="devcroft-$tag-aarch64-apple-darwin.zip"
base="${DEVCROFT_RELEASE_URL:-https://github.com/croftkind/devcroft/releases/download/$tag}"
prefix="${DEVCROFT_INSTALL_DIR:-/Applications}"
target="$prefix/Devcroft.app"

fail() { echo "Devcroft: $*" >&2; exit 1; }
[[ $# == 0 ]] || fail "This installer takes no arguments."
[[ $(uname -s) == Darwin && $(sysctl -n hw.optional.arm64) == 1 ]] || fail "Apple Silicon required."
[[ $(sw_vers -productVersion | cut -d. -f1) -ge 14 ]] || fail "macOS 14 or newer required."
[[ "$prefix" == /* ]] || fail "Use an absolute install directory."
case "$base" in https://*|file://*) ;; *) fail "Expected an HTTPS or local file URL." ;; esac

plist() { /usr/libexec/PlistBuddy -c "Print :$2" "$1/Contents/Info.plist"; }
check_app() {
  [[ ! -L "$1" && -d "$1" && $(plist "$1" CFBundleIdentifier) == com.croftkind.devcroft &&
     -x "$1/Contents/MacOS/devcroft-host" && ! -L "$1/Contents/MacOS/devcroft-host" ]] ||
    fail "Unexpected bundle at $1"
}
mkdir -p "$prefix"
stage=$(mktemp -d "$prefix/.devcroft.XXXXXX")
cleanup() {
  if [[ -d "$stage/previous" ]]; then
    if [[ -e "$target" || -L "$target" ]] || ! mv "$stage/previous" "$target"; then
      echo "Previous app retained at $stage/previous" >&2
      return
    fi
  fi
  rm -rf "$stage"
}
trap cleanup EXIT
fetch() { curl -fsSL --proto '=https,file' --proto-redir '=https' "$base/$1" -o "$stage/$1"; }
fetch SHA256SUMS
fetch "$archive"
expected=$(awk -v name="$archive" 'NF == 2 && $2 == name {print $1}' "$stage/SHA256SUMS")
actual=$(shasum -a 256 "$stage/$archive" | cut -d' ' -f1)
[[ "$actual" == "$expected" ]] || fail "Archive checksum mismatch."
ditto -x -k "$stage/$archive" "$stage/unpacked"
app="$stage/unpacked/Devcroft.app"
check_app "$app"
codesign --verify --deep --strict "$app"
[[ $(plist "$app" CFBundleShortVersionString) == "${tag#v}" &&
   $(plist "$app" CFBundleExecutable) == Devcroft && -x "$app/Contents/MacOS/Devcroft" &&
   $("$app/Contents/MacOS/devcroft-host" --version) == "devcroft-host ${tag#v}" ]] ||
  fail "Unexpected app or host version."
if [[ -e "$target" || -L "$target" ]]; then
  check_app "$target"
  for cellar in "${HOMEBREW_CASKROOM:-/opt/homebrew/Caskroom}" /usr/local/Caskroom; do
    for link in "$cellar"/devcroft/*/Devcroft.app; do
      if [[ "$link" -ef "$target" ]]; then fail "Use brew upgrade --cask devcroft."; fi
    done
  done
  mv "$target" "$stage/previous"
fi
mv "$app" "$target"
trap - EXIT
rm -rf "$stage"
echo "Installed Devcroft $tag at $target. Reopen the app and restart its host to update."
