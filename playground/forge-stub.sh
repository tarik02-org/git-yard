#!/usr/bin/env bash
# A stand-in for `gh` and `glab` that answers what git-yard asks from the
# playground's fixtures, $PLAYGROUND/forge/api/<host>/<owner>/<name>/.
set -euo pipefail

api="$PLAYGROUND/forge/api"
tool="$(basename "$0")"
kind="$1 $2"
shift 2

number=""
repo=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --repo) repo="$2"; shift 2 ;;
    [0-9]*) number="$1"; shift ;;
    *) shift ;;
  esac
done

case "$tool" in
  # gh takes host/owner/name, glab owner/name with GITLAB_HOST.
  gh) dir="$api/$repo" ;;
  glab) dir="$api/${GITLAB_HOST:-gitlab.com}/$repo" ;;
  *) echo "forge-stub: run as gh or glab" >&2; exit 2 ;;
esac

case "$tool $kind" in
  "gh pr list" | "glab mr list") file="$dir/requests.json" ;;
  "gh pr view" | "glab mr view") file="$dir/$number.json" ;;
  *) echo "forge-stub: $tool $kind is not faked" >&2; exit 2 ;;
esac

if [[ ! -f "$file" ]]; then
  echo "404 Not Found" >&2
  exit 1
fi
# Like the real thing, not instant.
sleep 0.3
cat "$file"
