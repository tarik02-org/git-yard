# git-yard

Pick and clean up Git worktrees across projects.

- `git-yard pick` finds every project under your project roots, here and on other machines over SSH, with its worktrees, branches, remote branches and open pull/merge requests, and opens one: prints its path, runs a command in it, switches tmux to it, or hands it to an opener such as an editor.
- `git-yard gc` ranks linked worktrees by how worthwhile removing them is and removes the ones you choose, revalidating each one first.

## Installation

Prebuilt archives for Linux x86_64/ARM64 (static) and macOS Apple Silicon are attached to [GitHub releases](https://github.com/tarik02-org/git-yard/releases). Every push to `master` also publishes a nightly prerelease, versioned ahead of the last release (`v0.1.1-nightly.<time>`; the newest ten are kept), and every pull request from this repository a `pr-N` prerelease, replaced on each push and removed when it closes. With mise:

```toml
[tools."github:tarik02-org/git-yard"]
version = "latest"
prerelease = true     # nightlies
version_prefix = "v"  # never a pr-N build
``` Until the first release is published, install with Nix or Cargo:

```sh
nix profile add github:tarik02-org/git-yard
cargo install git-yard --git https://github.com/tarik02-org/git-yard --locked
```

git-yard needs `git` 2.17 or newer on `PATH`. `gh` and `glab` add pull/merge requests to the picker; Worktrunk (`wt`) is used to create worktrees when installed.

Home Manager, with `inputs.git-yard.url = "github:tarik02-org/git-yard"`:

```nix
imports = [ inputs.git-yard.homeManagerModules.default ];
programs.git-yard = {
  enable = true;
  settings.roots = [ "~/work" ];
};
```

The module installs completions and adds a `gyp` function to Bash, Zsh and Fish that picks and changes directory, unless the pick was opened another way. Turn helpers off with `enableBashIntegration`, `enableZshIntegration` or `enableFishIntegration`.

## Usage

```sh
git-yard pick                   # pick and print the path
cd "$(git-yard pick)"           # …and go there
git-yard pick --tmux            # session per project, window per worktree
git-yard pick -- nvim {path}    # run a command; {path}, {project}, {branch}
git-yard pick --open code       # open with an opener from the config
git-yard pick --json            # print the selection without switching
git-yard pick -1 --open code https://gitlab.com/g/app/-/merge_requests/581
                                # open that request's worktree, cloning if needed
git-yard gc ~/work              # cleanup UI
git-yard list --json ~/work     # every candidate with its facts and rating
git-yard remove ../app.old-fix  # revalidate and remove by path
git-yard completions zsh        # also bash, fish, elvish, powershell
```

Without paths, commands scan the configured roots, else the repository around the current directory, else the directory itself. Global flags: `--config <file>` and `--no-cache` (neither read nor write cached observations).

`list` takes `--json`, `--no-measure` (skip sizes) and `--timings`. `remove` takes one or more worktree paths (a deleted directory can still be named), `--allow-dirty` to remove worktrees with changes, and `--json`.

Exit codes: 0 success, 1 error, 3 partial (some repositories could not be read, or some removals were not done), 64 usage error, 130 picker dismissed. Killed by SIGTERM or SIGHUP, git-yard cleans up and exits with the usual 143/129.

### Picker keys

| Key | Action |
| --- | --- |
| typing, Left/Right | edit the search |
| Up/Down, Ctrl-P/Ctrl-N, Ctrl-K/Ctrl-J, PgUp/PgDn, wheel | move |
| Enter, double click | enter the project; open the worktree, branch or request |
| Alt-Enter | open and print the path, whatever the handoff |
| Ctrl-X | open with one of the configured openers |
| Tab | limit to the selected project; again to leave |
| Shift-Tab, Backspace on an empty search | leave the project |
| Ctrl-O | create a new branch from the selection |
| Ctrl-T | move the project to its next host |
| Esc | clear the search, leave the project, quit |
| Ctrl-C | quit |

Without a search the picker shows the projects, most recently used first within each namespace. Enter on a project shows everything in it, worktrees first. A search covers the projects and every worktree, branch, remote branch and request. The pane at the bottom shows a project's open requests, or a request's state, review, checks and description, once the cursor rests on it. Projects among the top results are fetched in the background (at most every `fetch_minutes`) and their requests refreshed. Background commands never prompt and are stopped before anything is switched.

`!581` and `#12` in a search select the GitLab merge request or GitHub pull request with that number, exactly; alone, they ask every project of that forge for its requests (the answers are cached, so the next search finds them at once). A pasted link selects its project, or the request it shows: a page (`…/-/merge_requests/581/diffs`, `…/pull/12/files`, `…/tree/main`) or a clone URL. A project the link names that no machine has is offered for cloning: Enter clones it on the primary host (see below), next to a project of the same owner and in the same layout (`owner/name` or `owner/name/name`), else where `pick.clone_path` says. Then its requests load, and the one the link names can be opened.

`-1` (`--select-1`) opens the only row as soon as it is the only one, and starts the clone a link offers, so a link opens with no key pressed.

### Cleanup keys

| Key | Action |
| --- | --- |
| j/k, Up/Down, Ctrl-D/Ctrl-U, PgUp/PgDn, g/G, Home/End, wheel | move |
| J/K | move the line down/up |
| = | put the line below the focused row |
| Space, click the box | check or uncheck a row |
| D | delete every checked row |
| x x | delete the focused row now |
| c | cancel a queued removal |
| / | filter; Esc clears |
| r / R | rerank / reset the line and choices |
| a | also show main worktrees and blocked rows |
| Enter, Tab | details |
| f | fetch the focused row's repository and re-read it |
| C | hide removed rows |
| p | pause size measurement |
| ? | all keys |
| q, Ctrl-C | quit; with removals running, wait for them (press again to force) |
| drag the line | move the line |

Recommended rows (merged or squashed, clean, not protected, stale) above the line start checked; the line first sits below the top `batch_size` of them so a batch stays reviewable however long the list is, and moves with the ranking until you act on the list. Any removable row can be checked on either side. Merges are judged against the base branches as last fetched; `gc` itself never fetches unless you press `f`. Main worktrees and blocked rows are hidden until `a`. A choice you make about a row lapses when its facts change (a new commit, edited files), so nothing is removed on stale evidence.

### Other machines

List SSH destinations in `pick.hosts` and install git-yard on each. The picker starts `git-yard serve` there, and their projects join the list as that machine finds them. A host that cannot be reached, or runs a git-yard that speaks another protocol version, is marked in the header and only costs its own rows.

```toml
[pick]
hosts = ["devbox"]
primary_host = "devbox"   # optional, see below
```

Clones of one upstream are one project: they are matched by the URL of `origin`, whatever its style. Its worktrees show from every host. Its branches and requests show once, for the host the project is on at the moment: this machine when it has a clone, and the next host with Ctrl-T. A new worktree is made there, by that machine's git-yard with that machine's config.

Requests and their details are asked from the machine the project is on, with its `gh` and `glab`; with `pick.primary_host` set, from that host for every project, so only it has to be signed in to the forges. A host that cannot be asked leaves it to this machine. New clones go to the primary host too, or to this machine without one.

Opening a worktree on another host runs `pick.remote_shell`, an SSH login shell in the worktree by default. `--tmux` and a command after `--` only apply to worktrees on this machine.

### Openers

Openers are other ways to open what you pick, chosen with Ctrl-X or `--open`:

```toml
[pick.openers.code]
local = ["code", "{path}"]
remote = ["code", "--folder-uri", "vscode-remote://ssh-remote+{host}{path}"]
```

`local` runs for a worktree on this machine, in it; `remote` runs on this machine for a worktree on a host. An opener is offered only where it has a command. `{path}`, `{path:q}` (quoted as one word for a shell, for commands passed through SSH), `{project}`, `{branch}` and `{host}` are replaced.

## What removal does

Main worktrees and bare repositories are never removed, and branches are always kept. A linked worktree is blocked while it is locked, has an operation in progress, has a detached HEAD with commits nothing else reaches, shares its directory with another registration, or its path is a symlink, a file, or sits on a missing (unmounted) parent. Dirty worktrees are removable but never pre-checked.

Each removal is checked again against what you saw (HEAD, the bases, and every changed or untracked file, including inside submodules) and refused if anything moved or if a filesystem is mounted inside the worktree. Then `git worktree remove --force` deletes it.

**Files ignored by `.gitignore` (build output, `node_modules`, local `.env` files, ignored nested repositories) are deleted with the worktree, as `git clean -X` would.** They are counted in the details pane but not otherwise protected.

## Configuration

`~/.config/git-yard/config.toml` (`~/Library/Application Support/git-yard/config.toml` on macOS), or the file given with `--config`. Files inside scanned projects are never read.

```toml
roots = ["~/work"]          # relative to this file
max_depth = 4               # directory levels searched below a root
stale_days = 14             # younger use or commits keep a row unchecked
batch_size = 20             # recommended rows the line starts below
protected_branches = ["main", "master", "develop", "dev", "trunk", "staging", "production"]

[weights]                   # rating, finite and ≥ 0, not all zero
inactivity = 0.45
commit_age = 0.2
size = 0.2
integration = 0.15
protected_factor = 0.25     # multiplier for protected branches

[pick]
switcher = "auto"                 # auto (wt if installed), wt, git
worktree_path = "{main}.{branch}" # git switcher; branch slashes become dashes
# post_create = 'direnv allow'    # git switcher; runs in the new worktree
fetch_minutes = 10
request_minutes = 5
jobs = 4
hosts = []                        # SSH destinations to pick from as well
# primary_host = "devbox"        # answers for requests and gets clones
clone_path = "{root}/{owner}/{name}" # clones with no project of their owner yet
connect = ["ssh", "-T", "-o", "BatchMode=yes", "{host}", "git-yard", "serve"]
remote_shell = ["ssh", "-t", "{host}", 'cd -- {path:q} && exec "${SHELL:-sh}" -l']
```

`post_create` receives `GIT_YARD_PATH` and `GIT_YARD_BRANCH` in its environment. Caches and lock files live in the platform's cache and state directories under `git-yard`.

## License

[MIT](LICENSE).
