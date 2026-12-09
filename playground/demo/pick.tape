# The picker across this machine and a devbox: projects, a merge request
# by number, a pasted link, and a clone of a project no machine has.
# Record with `nix run .#record -- playground/demo/pick.tape`.

Output pick.gif
Output pick.webm

Require git-yard
Set Shell bash
Set FontSize 15
Set Width 1400
Set Height 640
Set Padding 16
Set TypingSpeed 40ms
Set Theme "Catppuccin Mocha"

Hide
Type "export PS1='$ '; cd ~/work; clear"
Enter
Show

# Projects from both machines, most recent first.
Type "git-yard pick"
Enter
Sleep 2.5s

# A merge request by number: exact, with its details below.
Type "!581"
Sleep 2.5s
Escape
Sleep 500ms

# A link: the project's merge request, even if typed as a URL.
Type "https://gitlab.com/acme/api/-/merge_requests/42/diffs"
Sleep 2.5s
Escape
Sleep 500ms

# A project no machine has: Enter clones it on the devbox, next to the
# other acme projects, and its merge request shows.
Type "https://gitlab.com/acme/docs/-/merge_requests/7"
Sleep 1.5s
Enter
Sleep 3s

# Open it: the worktree is made on the devbox.
Enter
Sleep 2s
