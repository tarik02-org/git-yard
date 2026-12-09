#!/usr/bin/env bash
# Publishes the binaries in artifacts/ as the prerelease `pr-NUMBER`,
# replacing the previous one, and links it from the pull request. A build
# of a commit the pull request has moved past is not published.
set -euo pipefail
number="$1"
sha="$2"
tag="pr-$number"

head="$(gh pr view "$number" --json state,headRefOid --jq 'select(.state == "OPEN") | .headRefOid')"
if [[ "$head" != "$sha" ]]; then
  echo "#$number is closed or at another commit; not publishing $sha"
  exit 0
fi

if gh release view "$tag" >/dev/null 2>&1; then
  gh release delete "$tag" --cleanup-tag --yes
fi
gh release create "$tag" artifacts/* \
  --target "$sha" --prerelease --latest=false \
  --title "git-yard #$number" \
  --notes "Build of #$number at $sha. Removed when the pull request closes."

gh pr comment "$number" --edit-last --create-if-none --body \
  "Binaries of ${sha:0:7}: https://github.com/$GH_REPO/releases/tag/$tag"
