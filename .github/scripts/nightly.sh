#!/usr/bin/env bash
# Publishes the binaries in artifacts/ as a nightly prerelease of SHA and
# keeps the newest ten. Nightlies are versioned ahead of the last release
# (0.1.0 → v0.1.1-nightly.<UTC time>), so version-sorting installers such as
# mise pick them over it.
set -euo pipefail
sha="$1"

version="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)"
IFS=. read -r major minor patch <<<"$version"
tag="v$major.$minor.$((patch + 1))-nightly.$(date -u +%Y%m%d%H%M%S)"

gh release create "$tag" artifacts/* \
  --target "$sha" --prerelease --latest=false \
  --title "git-yard $tag" --notes "Nightly build of $sha."

gh release list --limit 100 --json tagName --jq '.[].tagName | select(contains("-nightly."))' |
  tail -n +11 |
  xargs -r -n 1 gh release delete --cleanup-tag --yes
