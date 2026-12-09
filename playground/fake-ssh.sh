#!/usr/bin/env bash
# GIT_SSH_COMMAND for the playground: `git@gitlab.com:acme/api.git` runs
# git-upload-pack (or receive-pack) on $PLAYGROUND/forge/gitlab.com/acme/api.git,
# so remotes keep their real URLs and nothing touches the network.
set -euo pipefail
host=""
for arg in "$@"; do
  case "$arg" in
    *@*) host="${arg#*@}" ;;
  esac
done
command="${*: -1}"
cd "$PLAYGROUND/forge/$host"
exec sh -c "$command"
