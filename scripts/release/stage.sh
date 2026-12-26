#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/../.."
tag=${1:?usage: scripts/release/stage.sh vX.Y.Z}
[[ "$tag" =~ ^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]] || exit 2
[[ $(uname -sm) == "Darwin arm64" ]] || exit 2
version=${tag#v}
for manifest in Cargo.toml desktop/Cargo.toml; do
  [[ $(awk '/^version = / {print $3; exit}' "$manifest") == "\"$version\"" ]] || {
    echo "Version mismatch in $manifest" >&2
    exit 1
  }
done
[[ $(plutil -extract version raw desktop/nsh.json) == "$version" ]]
[[ -z $(git status --porcelain) ]] || { echo "Release checkout is dirty" >&2; exit 1; }
cargo metadata --manifest-path desktop/Cargo.toml --locked --no-deps --format-version 1 >/dev/null
./scripts/build.sh package
[[ -z $(git status --porcelain) ]] || { echo "Release checkout is dirty" >&2; exit 1; }
archive="devcroft-$tag-aarch64-apple-darwin.zip"
out="$PWD/dist/$tag"
mkdir -p "$out"
cp dist/Devcroft.zip "$out/$archive"
sed "s/@TAG@/$tag/g" scripts/release/install.sh > "$out/install.sh"
chmod +x "$out/install.sh"
(cd "$out" && shasum -a 256 "$archive" install.sh > SHA256SUMS && shasum -a 256 -c SHA256SUMS)
sha=$(awk 'NR == 1 {print $1}' "$out/SHA256SUMS")
sed -e "s/@VERSION@/$version/g" -e "s/@SHA256@/$sha/g" scripts/release/devcroft.rb > dist/devcroft.rb
bash scripts/release/smoke.sh "$out"
