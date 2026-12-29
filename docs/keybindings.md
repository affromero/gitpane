# Keybindings and Navigation

Back to [README](../README.md).

## Global

| Key | Action |
|-----|--------|
| `?` | Toggle scrollable Symbols & Keybindings overlay (`j`/`k`, arrows, PageUp/PageDown, wheel; `Esc`/`q`/`?` or click outside to close) |
| `Tab` / `Shift+Tab` | Cycle focus between panels |
| `r` | Refresh all repo statuses |
| `R` | Rescan directories for repos (clears exclusions) |
| `g` | Reload git graph for selected repo |
| `o` | Open selected repo/worktree (new multiplexer split/pane or `[open]` command) |
| `v` | Review selected repo/worktree diff vs its base branch (new multiplexer tab/window) |
| `G` | Open or focus live multiplexer sessions for the selected repo/worktree |
| `A` | Jump to the next repo or worktree needing attention (`▲` blocked, `✕` error, `✓` done, or closed bound task) |
| `p` | Pull the selected repo/worktree |
| `P` | Push the selected repo/worktree |
| `=` | Toggle the GitHub panel (issues/PRs) for the selected repo |
| `T` | Toggle the Activity & Tasks panel for the selected repo |
| `F6` | Open the PR inbox overlay |
| `F7` | Fetch selected repo with diagnostics |
| `a` | Add a repo (opens path input with tab completion) |
| `d` | Remove selected repo, or remove worktree if a worktree row is selected (with confirmation) |
| `s` | Cycle sort order (A-Z / Z-A / Dirty first) |
| `w` | Toggle worktree subtree for the selected repo (shown by default) |
| `m` | Toggle submodules for the selected repository or worktree |
| `S` | Toggle stash subtree for the selected repo |
| `t` | Open the theme picker (live preview, `Enter` to persist) |
| `L` | Choose the interface language (`Enter` to persist) |
| `Menu` | Open the context menu for the selected row (right-click fallback for multiplexers such as herdr) |
| `y` | Copy highlighted text, or the selected item when no text is highlighted |
| `q` | Quit (closes an open diff first; waits for an in-flight pull/push, press again to force) |
| `Esc` | Clear highlighted text first; otherwise step back through panels, then quit |
| `Ctrl+C` | Copy highlighted text; quit when no text is highlighted |

## Repos Panel

| Key | Action |
|-----|--------|
| `j` / `↓` | Next row |
| `k` / `↑` | Previous row |
| `c` | Open commit box for the selected repo or worktree |
| `w` / `m` / `S` | Expand or collapse worktrees, submodules, or stashes |
| `D` / `z` | Show or hide worktree [creation dates or disk sizes](worktree-details.md) |
| `i` | Worktree details popup (any key closes it) |
| `Z` | Measure worktree disk usage again |

## Changes Panel

| Key | Action |
|-----|--------|
| `j` / `↓` | Next file |
| `k` / `↑` | Previous file |
| `Enter` | Open split diff view |
| `Esc` / `h` / `←` | Close diff view |
| `/` | Search file paths; arrows move between matches, `Enter` opens, `Esc` clears |
| `c` | Commit the checkout these changes belong to |

### Viewing a stash

Expand a repo's stash subtree with `S` and select a stash row (`j`/`k` or click). The Changes panel switches to a read-only preview pinned to that stash's OID, including saved untracked files (`[saved untracked]`), rename paths, and file diffs. Later working-tree, index, HEAD, or stash-list changes cannot alter the preview.

- `Enter` opens a file diff.
- `Esc` closes the diff, then exits the stash preview back to the working tree.
- Stage, unstage, discard, and open-file actions are disabled while previewing a stash.

## Graph Panel

| Key | Action |
|-----|--------|
| `j` / `↓` | Next commit or file, or scroll a focused diff down |
| `k` / `↑` | Previous commit or file, or scroll a focused diff up |
| `h` / `l` | Scroll graph left or right |
| `Enter` | Open commit message, files, and diff; press again to focus the diff for scrolling |
| `Esc` | Leave diff, then close files, then return |
| `/` | Search commits, or file paths when commit files are open |
| `n` / `N` | Next or previous search match |
| `f` | Toggle first-parent mode |
| `c` | Collapse or expand branch |
| `H` | Expand all collapsed branches |

Commit detail panes size themselves to fit the commit message and file list while keeping room for the diff. Any scrollable pane displays a scrollbar thumb and `seen/total` counter (`12/340`). Click the scrollbar track to jump or drag the thumb to scrub.

## GitHub Panel (`=`)

Appears automatically when the selected repo's `github.com` remote has open issues or PRs (opt out via `[github] enabled = false`). Requires the `gh` CLI and reuses its authentication. Pull request rows show rolled-up CI status (`✓` passed, `✗` failed, `●` running).

| Key | Action |
|-----|--------|
| `j` / `↓` | Next item or scroll preview |
| `k` / `↑` | Previous item or scroll preview |
| `h` / `l` (`←` / `→`) | Scroll list left / right (`h` / `←` closes preview when open) |
| `Enter` | Toggle preview (body and comments); press again to open in browser |
| `Esc` / `q` | Close preview |
| `c` | Cycle state filter: open, all, closed |
| `p` | Hide the panel |

## Activity and Tasks Panel (`T`)

| Key | Action |
|-----|--------|
| `j` / `↓` | Next entry or scroll detail preview |
| `k` / `↑` | Previous entry or scroll detail preview |
| `Enter` | Toggle detail preview (vertical ASCII progress flow and tail for live activity, or task description and comments) |
| `w` | Claim task, create or reuse bound worktree `<id>-<slug>`, bind `branch.<name>.gitpaneTask`, and launch `[tasks] launch_command` |
| `c` | Cycle task filter: active, ready, all, closed |
| `y` | Copy selected task ID or activity summary |
| `Esc` / `q` | Close detail preview |
| `T` | Hide the panel |

See [Activity, Agents & Tasks](activity-and-tasks.md) for live agent tracking, Rex event streaming, and task provider setup.

## Mouse and Text Selection

| Action | Effect |
|--------|--------|
| Left click | Select item and focus panel |
| Click selected row | Open diff, commit detail, or activity/task detail |
| Hover repo-list symbol | Show full-width symbol explanation (including agent app and OSC 7501 message) in the bottom bar |
| Right click (repo list) | Open context menu (pull, push, review, Leaf/RexStage actions, worktrees, copy path) |
| Scroll wheel (Repos / Activity) | Scroll the viewport independently without moving selection |
| Scroll wheel (diffs / `?` help) | Scroll pane content |
| Click or drag scroll indicator | Jump to position or scrub through long diffs and detail panes |
| Scroll, drag, or click `‹` `›` on status bar | Pan horizontally through symbols and shortcuts on narrow panes |
| Drag panel border | Resize panels |

### Selecting terminal text

Drag inside any list, commit message, or diff pane to highlight visible text, then release to copy to the system clipboard. Selection works in both directions, stays within the starting pane, and preserves wide and combining characters. While highlighted, `y` or `Ctrl+C` copies again and `Esc` clears the selection.

## Path Input (`a`)

| Key | Action |
|-----|--------|
| `Tab` | Autocomplete directory path (cycles matches) |
| `Enter` | Add the repository |
| `Esc` | Cancel |
| `Ctrl+A` / `Home` | Move cursor to start |
| `Ctrl+E` / `End` | Move cursor to end |
| `Ctrl+U` | Clear text before cursor |

## Commit Box (`c`)

| Key | Action |
|-----|--------|
| `Enter` | Commit from the summary; insert newline in the description |
| `Tab` / `Shift+Tab` | Move between summary and description |
| `Ctrl+S` | Commit from either field |
| `Esc` | Close (keeps draft text for that checkout) |

Gitpane runs `git commit -F <message file>` in the active repo, worktree, or submodule so Git hooks and `commit.gpgsign` run normally (signing requires a non-terminal pinentry). If Git rejects the commit, the box stays open with your message intact. When nothing is staged, Gitpane prompts before staging all changes.

## Custom Keybindings

Bind additional single-character keys to commands against the selected repo or worktree with `[[keybindings]]` in `config.toml`:

```toml
[[keybindings]]
key = "b"                        # single character
command = "gh repo view --web"   # {path} expands to the repo/worktree directory
desc = "Open repo on github.com" # shown in the ? help overlay

[[keybindings]]
key = "L"
command = "lazygit"
placement = "inline"             # suspend gitpane and run in the current terminal
```

`command` and `placement` follow the same rules as [`[open]`](configuration.md#opening-a-repo-or-worktree), with `{path}` substitution only. Built-in global keys (`o v G A r R t g p P q y a d s = T`, plus `Tab`, `Esc`, `?`, `Menu`, `F6`, `F7`) always take precedence. Panel keys (`j`, `k`, `Enter`, `w`, `m`, `S`, `D`, `z`, `i`, `Z`) and `L` (language) can be shadowed by a custom binding. Run `gitpane diagnostic` to inspect loaded bindings.
