# Releasing Devcroft

The v1.0.0 candidate targets macOS 14 or later on Apple Silicon. The NSH
desktop and its private host ship together. No command is installed on PATH.
The old GPUI CLI and data are separate. Leave that data intact. An existing
GPUI shell installation must be moved aside manually before installing.
The default signature is ad hoc. Gatekeeper may require Open Anyway.
Never remove quarantine or disable Gatekeeper as part of installation.

## Rehearse locally

Start from a clean clone of croftkind/devcroft at the reviewed commit. Set
the same version in Cargo.toml, desktop/Cargo.toml and desktop/nsh.json,
refresh both lockfiles and commit before staging. Use a fresh clone for each
candidate. With Xcode, mise, Homebrew and Python 3 installed, run

```sh
mise trust
mise install
mise exec -- cargo fmt --all -- --check
mise exec -- cargo clippy --workspace --locked
mise exec -- cargo test --workspace --locked -- --test-threads=3
python3 scripts/test_install.py
(cd desktop && mise exec -- cargo test --locked && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx)
mise exec -- scripts/release/stage.sh v1.0.0
scripts/release/test-cask.sh
git status --short
git rev-parse HEAD
```

Staging checks the tag, versions, signature, architecture, bundled host,
install, corrupted download rejection and host identity across replacement.
The cask test substitutes a temporary token and local archive URL, installs
under /tmp and removes the test tap. Also launch a copy in a temporary
directory with isolated HOME, DEVCROFT_CONFIG_DIR and DEVCROFT_DATA_DIR.
Confirm the desktop connects to its own bundled host and stop it afterward.

The manual **Stage release** workflow performs the same packaging and shell
smoke test with read-only permissions. Routine CI stays build and lint only.
If using its artifact, verify its commit and repeat the smoke and cask tests
on the downloaded files. Keep the cask paired with those exact bytes.
Rebuilding can change the ZIP hash.

Linux x86-64 is excluded. Before adding it, build on a native x86-64 Linux
desktop, inspect the archive for both executables and runtime dependencies,
launch it, verify terminal and host restart, and exercise clean install,
upgrade and uninstall with preserved data. Add a tested installer path and
checksums before publishing any Linux asset or support claim.

## Phase 7 only

Review CI, release notes and website preview first. In the clean candidate
checkout, compare HEAD to the approved SHA and ensure no v1.0.0 tag or
release already exists. Preserve prior releases and the previous tap commit.
Use a reviewed notes file outside the checkout describing the GPUI change,
data expectations, platform, signing and lack of a public CLI.

```sh
set -eu
tag=v1.0.0
sha=$(git rev-parse HEAD)
test "$sha" = "${APPROVED_SHA:?set the reviewed commit}"
test -z "$(git status --porcelain)"
git fetch origin main --tags
git merge-base --is-ancestor "$sha" origin/main
test -z "$(git tag -l "$tag")"
(cd "dist/$tag" && shasum -a 256 -c SHA256SUMS)
gh release create "$tag" --draft --target "$sha" --title "Devcroft $tag" \
  --notes-file "${NOTES:?set the notes file}" "dist/$tag/"{*.zip,install.sh,SHA256SUMS}
verify=$(mktemp -d)
gh release download "$tag" -D "$verify/$tag"
cmp "dist/$tag/SHA256SUMS" "$verify/$tag/SHA256SUMS"
bash scripts/release/smoke.sh "$verify/$tag"
gh release view "$tag"
```

After checking the draft and exact target, publish and verify the public URLs.

```sh
gh release edit "$tag" --draft=false --latest
git fetch origin "refs/tags/$tag:refs/tags/$tag"
test "$(git rev-parse "$tag^{commit}")" = "$sha"
public=$(mktemp -d)
mkdir "$public/$tag"
for asset in SHA256SUMS install.sh "devcroft-$tag-aarch64-apple-darwin.zip"; do
  curl -fsSL "https://github.com/croftkind/devcroft/releases/download/$tag/$asset" -o "$public/$tag/$asset"
  cmp "dist/$tag/$asset" "$public/$tag/$asset"
done
bash scripts/release/smoke.sh "$public/$tag"
```

In a fresh clone of croftkind/homebrew-tap, branch from main, replace
Casks/devcroft.rb with the matching dist/devcroft.rb and review the diff.
On disposable Macs test a fresh install and an upgrade from the previous
cask using the public URL. Confirm the old CLI link is removed, the app
launches, the signature verifies and data survives uninstall. Merge the tap
change only after those checks. Verify `brew install --cask croftkind/tap/devcroft`
and `brew upgrade --cask croftkind/tap/devcroft` on separate test installs
before updating the website. Never run these tests on the daily installation.

## Rollback

Discard a failed draft before publication. After publication, stop rollout,
revert any website and tap changes, and restore the previous stable release
as latest with `gh release edit v0.5.0 --latest` after confirming that was
the prior release. Flag the affected version in its notes and ship a new
patch version. Never reuse a public tag or replace published bytes. For local
recovery, quit the app and stop the bundled host from an external terminal.
Restore the saved matching app and data snapshot together. GPUI cannot open
NSH data. Do not delete or downgrade the active data directory.
