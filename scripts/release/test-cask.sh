#!/bin/bash
# Install under a unique token so Homebrew never manages the daily cask.
set -euo pipefail
cd "$(dirname "$0")/../.."
version=$(awk -F'"' '/^  version / {print $2}' dist/devcroft.rb)
archive="$PWD/dist/v$version/devcroft-v$version-aarch64-apple-darwin.zip"
test -f "$archive"
tmp=$(mktemp -d /tmp/devcroft-cask.XXXXXX)
export XDG_CONFIG_HOME="$tmp/config" HOMEBREW_CACHE="$tmp/cache"
token="devcroft-rehearsal-$$"
tap="local/$token"
export HOMEBREW_NO_AUTOREMOVE=1 HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_INSTALL_CLEANUP=1 HOMEBREW_NO_ANALYTICS=1
cleanup() {
  if [[ -d "$(brew --caskroom)/$token" ]]; then
    brew uninstall --cask "$tap/$token"
  fi
  if brew tap | grep -qx "$tap"; then brew untap "$tap"; fi
  rm -rf "$tmp"
}
trap cleanup EXIT
mkdir -p "$tmp/apps" "$tmp/tap/Casks"
cp "$archive" "$tmp/package.zip"
sed -e "s/^cask \"devcroft\"/cask \"$token\"/" \
    -e "s|^  url .*|  url \"file://$tmp/package.zip\"|" dist/devcroft.rb > "$tmp/tap/Casks/$token.rb"
git -C "$tmp/tap" init -q
git -C "$tmp/tap" add Casks
git -C "$tmp/tap" -c user.name=Rehearsal -c user.email=test@example.invalid commit -qm Rehearsal
brew tap "$tap" "$tmp/tap"
brew install --cask --appdir="$tmp/apps" "$tap/$token"
app="$tmp/apps/Devcroft.app"
codesign --verify --deep --strict "$app"
[[ $("$app/Contents/MacOS/devcroft-host" --version) == "devcroft-host $version" ]]
brew uninstall --cask "$tap/$token"
[[ ! -e "$app" ]]
