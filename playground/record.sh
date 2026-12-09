#!/usr/bin/env bash
# Records a VHS tape in a fresh playground, so every take starts from the
# same world. The outputs the tape names land in OUTDIR (default: the
# current directory).
#
#   record TAPE [OUTDIR]
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
tape="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
out="${2:-$PWD}"
mkdir -p "$out"
out="$(cd "$out" && pwd)"

# Short, so paths in the picture stay readable.
world="$(mktemp -d /tmp/yard.XXXX)"
trap 'rm -rf "$world"' EXIT
eval "$("$here/playground.sh" --env "$world" 2>/dev/null)"
cd "$out"
vhs "$tape"
