# Playground

A throwaway world to try git-yard in, and to record it.

```sh
nix run .#playground                 # a shell in a new world under $TMPDIR
nix run .#playground -- /tmp/yard    # …or in a directory you keep
nix run .#record -- playground/demo/pick.tape out/
```

What is in it:

- **A fake forge.** `gitlab.com/acme/{api,web,docs}` and `github.com/tarik/cli` are bare repositories under `forge/`, with branches and the refs forges publish requests under (`refs/merge-requests/N/head`, `refs/pull/N/head`). Remotes keep their real `git@…` URLs: `GIT_SSH_COMMAND` (`fake-ssh.sh`) answers for the forges from `forge/`. `gh` and `glab` are `forge-stub.sh`, answering from the JSON under `forge/api/`.
- **This machine:** `~/work` with `acme/api` and `tarik/cli`.
- **A devbox:** a second `git-yard serve` with its own home and roots (`acme/api` and `acme/web`, with worktrees), reached over a pipe instead of SSH. It is the primary host, so requests are asked there and clones go there.
- **Openers that print** instead of starting an editor or SSH.
- **`acme/docs` is on no machine:** paste `https://gitlab.com/acme/docs/-/merge_requests/7` to clone it.

`HOME`, the XDG directories, the Git config and the locale all point into the world, so nothing outside it is read or written and every take looks the same. `GIT_YARD_BIN` picks the git-yard to run (by default the flake's build). To try a change without rebuilding the flake, point it at `target/debug/git-yard`.

## Recordings

Tapes are [VHS](https://github.com/charmbracelet/vhs) scripts in `demo/`. `record` runs one in a fresh world and writes the outputs it names (GIF, WebM) to the directory given. To show a change in a pull request, write or edit a tape next to it, record it, and attach what it records:

```sh
nix run .#record -- playground/demo/pick.tape out/
nix run .#attach -- pr-6 out/pick.gif out/pick.webm
```

`attach` pushes the files to the `recordings` branch, which holds only recordings and is never merged, and prints Markdown for the pull request: an inline GIF and a link to the video.
