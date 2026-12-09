#!/usr/bin/env bash
# Puts recordings on the `recordings` branch of origin, under PREFIX, and
# prints Markdown that shows them, for a pull request or a chat. The branch
# holds nothing else and is never merged.
#
#   attach PREFIX FILE...       e.g. attach pr-6 out/pick.gif
set -euo pipefail

prefix="$1"
shift
repo="$(git rev-parse --show-toplevel)"
url="$(git -C "$repo" remote get-url origin)"
slug="$(sed -E 's#^(git@|https://)github\.com[:/]##; s#\.git$##' <<<"$url")"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

git -C "$work" init -q
git -C "$work" remote add origin "$url"
if git -C "$work" fetch -q --depth 1 origin recordings 2>/dev/null; then
  git -C "$work" checkout -q -b recordings FETCH_HEAD
else
  git -C "$work" checkout -q --orphan recordings
fi
mkdir -p "$work/$prefix"
for file in "$@"; do
  cp "$file" "$work/$prefix/"
done
git -C "$work" add -- "$prefix"
git -C "$work" -c user.name="${GIT_AUTHOR_NAME:-git-yard recordings}" \
  -c user.email="${GIT_AUTHOR_EMAIL:-recordings@localhost}" \
  commit -qm "recordings: $prefix"
git -C "$work" push -q origin recordings

for file in "$@"; do
  name="$(basename "$file")"
  link="https://github.com/$slug/raw/recordings/$prefix/$name"
  case "$name" in
    *.gif | *.png) echo "![$name]($link)" ;;
    *) echo "[$name]($link)" ;;
  esac
done
