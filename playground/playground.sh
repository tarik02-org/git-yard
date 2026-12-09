#!/usr/bin/env bash
# A throwaway world to try git-yard in: a fake forge with GitLab and GitHub
# projects and their requests, this machine's clones, and a second machine
# ("devbox") served over a pipe instead of SSH. Nothing outside DIR is
# read or written; the network is never used.
#
#   playground [DIR]          set up DIR (a new temporary one by default)
#                             and start a shell in it
#   playground --env DIR      set up DIR and print the exports for it,
#                             for `eval` in scripts and recordings
#
# git-yard is $GIT_YARD_BIN, else the one on PATH.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
print_env=false
if [[ "${1:-}" == "--env" ]]; then
  print_env=true
  shift
fi
dir="${1:-$(mktemp -d "${TMPDIR:-/tmp}/git-yard-playground.XXXXXX")}"
mkdir -p "$dir"
dir="$(cd "$dir" && pwd -P)"
gy="${GIT_YARD_BIN:-$(command -v git-yard)}"

export PLAYGROUND="$dir"
export HOME="$dir/home"
export XDG_CONFIG_HOME="$HOME/.config" XDG_CACHE_HOME="$HOME/.cache" XDG_STATE_HOME="$HOME/.local/state"
export GIT_CONFIG_GLOBAL="$dir/gitconfig" GIT_CONFIG_NOSYSTEM=1
export GIT_TERMINAL_PROMPT=0
# The same words in every take.
export LC_ALL=C.UTF-8 LANG=C.UTF-8 LANGUAGE=C
# Remotes keep their real git@ URLs; this answers for the forges.
export GIT_SSH_COMMAND="$here/fake-ssh.sh"
export PATH="$dir/bin:$PATH"

now="$(date +%s)"
# `ago 3d` → a Git date that many days (h: hours) before now.
ago() {
  local amount="${1%[dh]}" unit="${1: -1}" seconds=86400
  [[ "$unit" == h ]] && seconds=3600
  echo "@$((now - amount * seconds)) +0000"
}
iso() {
  local stamp="${1#@}"
  stamp="${stamp% *}"
  date -u -r "$stamp" +%Y-%m-%dT%H:%M:%SZ 2>/dev/null || date -u -d "@$stamp" +%Y-%m-%dT%H:%M:%SZ
}
commit() { # dir file message age
  local repo="$1" file="$2" message="$3" when
  when="$(ago "$4")"
  mkdir -p "$(dirname "$repo/$file")"
  echo "$message" >>"$repo/$file"
  git -C "$repo" add -- "$file"
  GIT_AUTHOR_DATE="$when" GIT_COMMITTER_DATE="$when" git -C "$repo" commit -qm "$message"
}

setup() {
  mkdir -p "$dir/bin" "$HOME/work" "$dir/devbox/work" "$dir/forge/api"
  ln -sf "$here/forge-stub.sh" "$dir/bin/gh"
  ln -sf "$here/forge-stub.sh" "$dir/bin/glab"
  cat >"$dir/bin/git-yard" <<EOF
#!/bin/sh
exec "$gy" --config "$HOME/config.toml" "\$@"
EOF
  chmod +x "$dir/bin/git-yard"

  cat >"$GIT_CONFIG_GLOBAL" <<EOF
[user]
  name = Playground
  email = playground@example.com
[init]
  defaultBranch = main
[advice]
  detachedHead = false
EOF

  # Forge projects: branches, and the refs forges publish requests under.
  local scratch="$dir/.scratch"
  project() { # host/owner/name
    local bare="$dir/forge/$1.git" work="$scratch/$1"
    git init -q --bare "$bare"
    git init -q "$work"
    git -C "$work" remote add origin "$bare"
    commit "$work" README.md "# ${1##*/}" 30d
    commit "$work" src/main.txt "initial layout" 20d
    git -C "$work" push -q origin main
  }
  branch() { # host/owner/name branch age message [request-ref]
    local work="$scratch/$1"
    git -C "$work" switch -q -c "$2" main
    commit "$work" "src/${2//\//-}.txt" "$4" "$3"
    git -C "$work" push -q origin "$2"
    [[ -n "${5:-}" ]] && git -C "$work" push -q origin "$2:$5"
    git -C "$work" switch -q main
  }
  project gitlab.com/acme/api
  branch gitlab.com/acme/api feat/rate-limit 2d "Rate-limit the public API" refs/merge-requests/42/head
  branch gitlab.com/acme/api fix/timeout 5h "Raise the upstream timeout" refs/merge-requests/43/head
  branch gitlab.com/acme/api chore/deps 12d "Bump dependencies"
  project gitlab.com/acme/web
  branch gitlab.com/acme/web feat/dark-mode 1d "Dark mode" refs/merge-requests/581/head
  branch gitlab.com/acme/web fix/login-redirect 3d "Keep the page after login" refs/merge-requests/577/head
  project gitlab.com/acme/docs
  branch gitlab.com/acme/docs guide/getting-started 4d "Getting started guide" refs/merge-requests/7/head
  project github.com/tarik/cli
  branch github.com/tarik/cli feat/completions 6h "Shell completions" refs/pull/12/head

  # What gh and glab answer.
  mr() { # number title author branch age
    printf '{"iid":%s,"title":"%s","author":{"username":"%s"},"source_branch":"%s","source_project_id":1,"target_project_id":1,"updated_at":"%s"}' \
      "$1" "$2" "$3" "$4" "$(iso "$(ago "$5")")"
  }
  mr_view() { # file state pipeline description
    printf '{"state":"opened","target_branch":"main","detailed_merge_status":"%s","head_pipeline":{"status":"%s"},"changes_count":"3","user_notes_count":2,"labels":["backend"],"description":"%s"}' \
      "$1" "$2" "$3"
  }
  local api="$dir/forge/api"
  mkdir -p "$api/gitlab.com/acme/api" "$api/gitlab.com/acme/web" "$api/gitlab.com/acme/docs" "$api/github.com/tarik/cli"
  echo "[$(mr 42 'Rate-limit the public API' ana feat/rate-limit 2d),$(mr 43 'Raise the upstream timeout' me fix/timeout 5h)]" >"$api/gitlab.com/acme/api/requests.json"
  mr_view mergeable success 'Adds a token bucket in front of every public route.' >"$api/gitlab.com/acme/api/42.json"
  mr_view ci_still_running running 'The upstream needs 40s on cold starts.' >"$api/gitlab.com/acme/api/43.json"
  echo "[$(mr 581 'Dark mode' me feat/dark-mode 1d),$(mr 577 'Keep the page after login' ana fix/login-redirect 3d)]" >"$api/gitlab.com/acme/web/requests.json"
  mr_view mergeable success 'Follows the system theme; a toggle in settings overrides it.' >"$api/gitlab.com/acme/web/581.json"
  mr_view not_approved failed 'Redirects back to where the login started.' >"$api/gitlab.com/acme/web/577.json"
  echo "[$(mr 7 'Getting started guide' ana guide/getting-started 4d)]" >"$api/gitlab.com/acme/docs/requests.json"
  mr_view mergeable success 'From install to the first pick.' >"$api/gitlab.com/acme/docs/7.json"
  printf '[{"number":12,"title":"Shell completions","author":{"login":"me"},"headRefName":"feat/completions","headRepositoryOwner":{"login":"tarik"},"isCrossRepository":false,"updatedAt":"%s"}]\n' \
    "$(iso "$(ago 6h)")" >"$api/github.com/tarik/cli/requests.json"
  printf '{"state":"OPEN","isDraft":false,"baseRefName":"main","reviewDecision":"REVIEW_REQUIRED","statusCheckRollup":[{"status":"COMPLETED","conclusion":"SUCCESS"}],"additions":120,"deletions":4,"changedFiles":5,"labels":[],"body":"Completions for bash, zsh and fish."}\n' \
    >"$api/github.com/tarik/cli/12.json"

  # This machine: two projects. The devbox: api again and web, with
  # worktrees, the way a build server holds the work in progress.
  clone() { # url dest
    git clone -q "$1" "$2"
  }
  clone git@gitlab.com:acme/api.git "$HOME/work/acme/api/api"
  clone git@github.com:tarik/cli.git "$HOME/work/tarik/cli/cli"
  clone git@gitlab.com:acme/api.git "$dir/devbox/work/acme/api/api"
  git -C "$dir/devbox/work/acme/api/api" worktree add -q ../api.fix-timeout fix/timeout
  clone git@gitlab.com:acme/web.git "$dir/devbox/work/acme/web/web"
  git -C "$dir/devbox/work/acme/web/web" worktree add -q ../web.feat-dark-mode feat/dark-mode
  rm -rf "$scratch"

  cat >"$dir/devbox/config.toml" <<EOF
roots = ["$dir/devbox/work"]
[pick]
switcher = "git"
worktree_path = "{main}.{branch}"
EOF
  cat >"$HOME/config.toml" <<EOF
roots = ["$HOME/work"]

[pick]
switcher = "git"
hosts = ["devbox"]
primary_host = "devbox"
# The devbox is a git-yard serve with its own home, over a pipe.
connect = ["env", "HOME=$dir/devbox", "$gy", "--config", "$dir/devbox/config.toml", "serve"]
# Shells and editors on the devbox would go over SSH; here they print.
remote_shell = ["sh", "-c", "echo 'ssh {host}: cd {path}'"]

[pick.openers.code]
local = ["sh", "-c", "echo 'VS Code: {path}'"]
remote = ["sh", "-c", "echo 'VS Code on {host}: {path}'"]
EOF
}

if [[ ! -f "$HOME/config.toml" ]]; then
  setup >&2
fi

if $print_env; then
  for name in PLAYGROUND HOME XDG_CONFIG_HOME XDG_CACHE_HOME XDG_STATE_HOME GIT_CONFIG_GLOBAL GIT_CONFIG_NOSYSTEM GIT_TERMINAL_PROMPT GIT_SSH_COMMAND LC_ALL LANG LANGUAGE PATH; do
    printf 'export %s=%q\n' "$name" "${!name}"
  done
  exit 0
fi

cat >&2 <<EOF
git-yard playground in $dir
  git-yard pick                      this machine and "devbox"
  git-yard pick '!581'               a merge request by number
  git-yard pick https://gitlab.com/acme/docs/-/merge_requests/7
                                     a project no machine has yet
  git-yard gc                        cleanup
exit leaves it; rm -rf $dir removes it.
EOF
cd "$HOME/work"
export PS1='playground \W \$ '
exec bash --norc -i
