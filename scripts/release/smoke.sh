#!/bin/bash
set -euo pipefail
assets=${1:?usage: smoke.sh /absolute/path/to/vX.Y.Z}
tag=$(basename "$assets")
archive="devcroft-$tag-aarch64-apple-darwin.zip"
tmp=$(mktemp -d /tmp/devcroft-smoke.XXXXXX)
export HOME="$tmp/home" DEVCROFT_INSTALL_DIR="$tmp/Test Applications"
export DEVCROFT_DATA_DIR="$tmp/data" DEVCROFT_CONFIG_DIR="$tmp/config"
export DEVCROFT_RELEASE_URL="file://$tmp/assets"
unset DEVCROFT_DEV DEVCROFT_HOST
app="$DEVCROFT_INSTALL_DIR/Devcroft.app"
host="$app/Contents/MacOS/devcroft-host"
cleanup() {
  if [[ -x "$host" ]]; then "$host" stop || true; fi
  rm -rf "$tmp"
}
trap cleanup EXIT
mkdir "$HOME" "$tmp/assets"
cp "$assets"/{SHA256SUMS,install.sh} "$assets/$archive" "$tmp/assets/"
cd "$tmp/assets"
shasum -a 256 -c SHA256SUMS
mkdir -p "$app/Contents/MacOS"
touch "$app/Contents/MacOS/devcroft-host"
chmod +x "$app/Contents/MacOS/devcroft-host"
plutil -create xml1 "$app/Contents/Info.plist"
plutil -insert CFBundleIdentifier -string org.example.other "$app/Contents/Info.plist"
if bash install.sh >failure.log 2>&1; then exit 1; fi
grep -F "Unexpected bundle" failure.log
[[ $(plutil -extract CFBundleIdentifier raw "$app/Contents/Info.plist") == org.example.other ]]
mv "$app" "$tmp/foreign"
bash install.sh
for exe in Devcroft devcroft-host; do
  lipo -verify_arch arm64 "$app/Contents/MacOS/$exe"
done
[[ $(plutil -extract LSMinimumSystemVersion raw "$app/Contents/Info.plist") == 14.0 ]]
host_id() {
  "$host" status --json | python3 -c 'import json, os, sys
s = json.load(sys.stdin)
assert s["connected"] and s["host_id"] and os.path.samefile(s["data_dir"], os.environ["DEVCROFT_DATA_DIR"])
print(s["host_id"])'
}
"$host" restart
id=$(host_id)
"$host" stop
touch "$app/old-build"
echo broken >> "$archive"
if bash install.sh >failure.log 2>&1; then exit 1; fi
grep -F "Archive checksum mismatch" failure.log
[[ -f "$app/old-build" ]]
cp "$assets/$archive" .
bash install.sh
[[ ! -e "$app/old-build" ]]
"$host" restart
[[ $(host_id) == "$id" ]]
echo "Verified $tag Apple Silicon package, integrity failure, replacement and persisted host identity."
