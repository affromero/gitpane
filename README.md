<div align="center">
  <img src="vscode-extension/media/gitpane.png" alt="Gitpane logo" width="160" height="160">
  <h1>gitpane</h1>
  <p align="center">
    <strong>Multi repo Git workspace dashboard for the terminal and VS Code</strong>
  </p>
  <p align="center">
    <a href="https://github.com/affromero/gitpane/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/affromero/gitpane/ci.yml?branch=main&label=CI&logo=github&style=flat-square" alt="CI"></a>
    <a href="https://github.com/affromero/gitpane/actions/workflows/security.yml"><img src="https://img.shields.io/github/actions/workflow/status/affromero/gitpane/security.yml?branch=main&label=Security&logo=github&style=flat-square" alt="Security"></a>
    <a href="https://github.com/affromero/gitpane/actions/workflows/coverage.yml"><img src="https://img.shields.io/github/actions/workflow/status/affromero/gitpane/coverage.yml?branch=main&label=Coverage&logo=github&style=flat-square" alt="Coverage"></a>
    <a href="https://github.com/affromero/gitpane/actions/workflows/docs.yml"><img src="https://img.shields.io/github/actions/workflow/status/affromero/gitpane/docs.yml?branch=main&label=Docs&logo=github&style=flat-square" alt="Docs"></a>
    <a href="https://github.com/affromero/gitpane/actions/workflows/gitleaks.yml"><img src="https://img.shields.io/github/actions/workflow/status/affromero/gitpane/gitleaks.yml?branch=main&label=gitleaks&logo=github&style=flat-square" alt="Gitleaks secret scan"></a>
    <br>
    <a href="https://crates.io/crates/gitpane"><img src="https://img.shields.io/crates/v/gitpane.svg?logo=rust&style=flat-square&color=blue" alt="crates.io"></a>
    <a href="https://docs.rs/gitpane"><img src="https://img.shields.io/docsrs/gitpane?logo=rust&style=flat-square" alt="docs.rs"></a>
    <a href="https://deps.rs/repo/github/affromero/gitpane"><img src="https://deps.rs/repo/github/affromero/gitpane/status.svg?style=flat-square" alt="Dependency status"></a>
    <a href="https://github.com/affromero/gitpane/blob/main/Cargo.toml"><img src="https://img.shields.io/badge/MSRV-1.95.0-dea584?style=flat-square&logo=rust" alt="MSRV 1.95.0"></a>
    <a href="https://crates.io/crates/gitpane"><img src="https://img.shields.io/crates/d/gitpane?label=downloads&style=flat-square&color=blue" alt="Downloads"></a>
    <br>
    <a href="https://github.com/affromero/gitpane/releases/latest"><img src="https://img.shields.io/github/v/tag/affromero/gitpane?label=release&style=flat-square&color=blue" alt="GitHub Release"></a>
    <a href="https://github.com/affromero/gitpane/releases"><img src="https://img.shields.io/github/downloads/affromero/gitpane/total?label=release%20downloads&style=flat-square&color=blue" alt="Release downloads"></a>
    <a href="https://github.com/affromero/gitpane/blob/main/LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg?style=flat-square" alt="License: MIT"></a>
    <img src="https://img.shields.io/badge/platform-linux%20%7C%20macos%20%7C%20windows-lightgrey?style=flat-square" alt="Platform">
    <img src="https://img.shields.io/github/languages/top/affromero/gitpane?style=flat-square&color=dea584" alt="Language">
    <a href="https://github.com/affromero/gitpane/blob/main/AGENTS.md"><img src="https://img.shields.io/badge/AGENTS.md-7c3aed?style=flat-square" alt="AGENTS.md"></a>
  </p>
</div>

Monitor **all your repos at a glance**. See branches, local changes, worktrees and commit history in the terminal or VS Code's Explorer.

<p align="center">
  <img src="assets/demo.gif" alt="Gitpane terminal demo showing stashes, worktrees, submodules, changes, history, and responsive layout" width="800">
</p>

Terminal demo recorded with sample repositories.

## Install

```bash
cargo install gitpane
```

That's it. No cloning, no building from source. Runs on **Linux, macOS, and Windows**.

> **Don't have Rust?** Install the latest prebuilt binary (a single static binary with zero dependencies) in one line:
>
> ```bash
> curl -fsSL https://raw.githubusercontent.com/affromero/gitpane/main/install.sh | sh
> ```
>
> It detects your platform (macOS arm64/x86_64, Linux x86_64/aarch64) and installs to `/usr/local/bin` (override with `GITPANE_INSTALL_DIR`). Per-platform tarballs and Windows zips are on [GitHub Releases](https://github.com/affromero/gitpane/releases/latest) if you prefer a manual download.

> **On NetBSD?** gitpane is available as a community-maintained [pkgsrc](https://www.pkgsrc.org/) package in [`devel/gitpane`](https://pkgsrc.se/devel/gitpane), thanks to [@0323pin](https://github.com/0323pin):
>
> ```sh
> pkgin install gitpane                            # prebuilt binary package
> cd /usr/pkgsrc/devel/gitpane && make install     # build from pkgsrc source
> ```

### Install from source

Requires Rust **1.95.0+** (edition 2024):

```bash
git clone https://github.com/affromero/gitpane.git
cd gitpane
cargo install --path . --locked
```

Or build a release binary and install it to `~/.local/bin`:

```bash
cargo build --release --bin gitpane
install -m 0755 target/release/gitpane ~/.local/bin/gitpane
```

Local builds from a Git checkout automatically append the short commit hash to the version (for example `v0.23.0+c5dcf04` in the status bar, `gitpane --version`, and `gitpane diagnostic`), while tagged release builds (`vX.Y.Z`) and crates.io installs display the plain release version.

Then run:

```bash
gitpane                     # Scans ~/Code by default
gitpane --root ~/projects   # Scan a specific directory
gitpane --cwd               # Scan the current directory for this run
gitpane diagnostic          # Print config, watcher, and workspace diagnostics
```

`--root` and `--cwd` are run-local overrides of the configured `root_dirs`: they only affect the current run and are never written back to `config.toml`. `--cwd` scans the directory you are already standing in (an absolute `current_dir()`), so it plays nicely with subcommands — `gitpane --cwd diagnostic` just diagnoses that directory. Explicit paths stay with `--root`; when both are given, `--cwd` wins.

## VS Code extension

Gitpane for VS Code brings the terminal layout to the Explorer: repositories
at the top, changes in the middle and the commit graph below. Select a repository
or worktree to update both lower sections. Select a file to open its native diff
in the editor.

<img src="assets/demo-vscode.gif" alt="Gitpane for VS Code demo showing stashes, worktrees, submodules, changes, and commit history" width="520">

Rendered preview with sample repositories and simulated Explorer section headers.

The sections resize and collapse independently. Hide **Changes** to show changed
files inline under repositories instead. The `●` action opens a larger graph
in an editor tab; selecting a repository keeps the graph in the sidebar.

The view follows VS Code's Git repository discovery within the current workspace,
including multi-root workspaces. It updates when workspace folders or detected
repositories change and refreshes local status while visible. Linked worktrees
inside the workspace have their own rows and actions. On macOS and Linux,
Gitpane fetches remotes every 30 seconds while visible. Use **Gitpane: Fetch
Workspace** to fetch immediately.

Install [Gitpane for VS Code from the Marketplace](https://marketplace.visualstudio.com/items?itemName=affromero.gitpane-vscode),
or run:

```sh
code --install-extension affromero.gitpane-vscode
```

If you have **Gitpane Explorer** (`gitpane.gitpane-explorer`), uninstall it before
installing the new extension. Publisher changes require a one-time installation;
auto-update does not switch extension IDs. Your `gitpane.*` settings and Gitpane
TOML still apply. Hidden repositories, submodule pins, manually added repositories
and remembered view choices must be restored in the new extension.

Published GitHub VSIX packages through v0.18.2 still install the old extension.
Use v0.18.3 or newer from [GitHub Releases](https://github.com/affromero/gitpane/releases),
the Marketplace, or build a package from this checkout for the new identity.

To build a package from this checkout, use Node.js 22 or newer, npm
and Rust:

```sh
node vscode-extension/scripts/package-vsix.js --target darwin-arm64 --out "$HOME/Downloads/gitpane-explorer.vsix"
code --install-extension "$HOME/Downloads/gitpane-explorer.vsix"
```

The extension needs VS Code 1.111 or newer, Git, the built-in Git extension,
and a trusted, non-virtual workspace. For SSH, WSL or a development container,
install a package built for that workspace host. See the
[extension guide](vscode-extension/README.md) for other build targets, features
and current limitations.

Run **Gitpane: Open Settings**, use the cog in the Gitpane view, or search
VS Code Settings for **Gitpane**:

| Setting | Default | Purpose |
|---------|---------|---------|
| `gitpane.sortOrder` | `remember` | Remember the toolbar sort per workspace, or select workspace, alphabetical, reverse or dirty order. |
| `gitpane.worktrees.defaultVisibility` | `native` | Use native `expand_worktrees`, or start expanded or collapsed. Saved choices for individual repositories take precedence. |
| `gitpane.refreshInterval` | `5` | Seconds between visible repository status, expanded-file and graph refreshes, from 1 to 300. |
| `gitpane.fetchInterval` | `30` | Seconds between automatic workspace fetches while Gitpane is visible on macOS or Linux. Set to `0` to turn it off. |
| `gitpane.showSessionLiveness` | `true` | Show live session indicators and monitor sessions while the view is visible. |
| `gitpane.githubInbox` | `native` | PR inbox (`F6` / inbox toolbar button) and review-request badge scope: `native` (inherits `[github] inbox` and `enabled`), `selected`, `local`, `global`, or `off`. |
| `gitpane.graph.firstParent` | `false` | Start newly opened graphs in first-parent mode. |
| `gitpane.graph.labelMaxLength` | `-1` | Inherit native label length, or set 0 to 120 characters. Zero displays an ellipsis. |
| `gitpane.backendPath` | empty | Use the bundled backend, or enter an absolute path to a compatible Gitpane executable on the workspace host. |
| `gitpane.sessionBackend` | `auto` | Detect live sessions automatically, or select `tmux`, `rex`, `orca`, `herdr-app`, `herdr-core`, `herdr`, `cmux`, `zellij`, `wezterm`, or `kitty`. |

View settings apply immediately. Graph first-parent changes apply to the next
graph opened. All preferences support User and Workspace settings except
`backendPath`, which belongs in User or Remote settings. Session backend
preferences are excluded from Settings Sync. With an explicit sort preference,
toolbar choices save a Workspace override, leaving other workspaces alone.

Use **Gitpane: Choose Theme** to preview and save a theme. The extension also
uses Gitpane's theme, graph, worktree and session settings from its
[configuration](#configuration). The extension guide describes which settings
require an extension host restart.

## Update

gitpane can update itself in a few seconds by downloading and verifying the matching prebuilt binary from [GitHub Releases](https://github.com/affromero/gitpane/releases/latest) (works for both `cargo install` and `install.sh` installs on macOS, Linux x86_64/aarch64, and Windows x86_64):

```bash
gitpane update                # download, verify SHA-256, and atomically replace gitpane
gitpane update --check        # check for a newer release without installing
gitpane update --from-source  # compile and install via `cargo install --locked`
```

You can also install or update prebuilt binaries through `cargo-binstall`:

```bash
cargo binstall gitpane
```

For `cargo install` binaries (`~/.cargo/bin/gitpane`), direct prebuilt replacement updates the executable immediately without rewriting Cargo's `.crates2.json` tracking file; use `gitpane update --from-source` or `cargo binstall gitpane` if you want Cargo's install metadata updated too.

Package-managed installs (Homebrew, pkgsrc, Nix, MacPorts, Snap, Flatpak, Scoop, Chocolatey, WinGet, system `/usr/bin`, and the VS Code extension's bundled backend) are detected and left untouched with the matching upgrade instructions.

## Why gitpane?

Gitpane brings your repositories and worktrees into one view, so you can quickly see branches, local changes, and commit history across your workspace. Expand a repository to inspect a worktree, review a diff, or check what needs attention.

Use it in the terminal or VS Code, then open a repository or worktree in your preferred editor or Git client with a configurable [open command](#opening-a-repo-or-worktree).

Gitpane sits among tools with different focuses. [lazygit](https://github.com/jesseduffield/lazygit) and [gitui](https://github.com/extrawurst/gitui) offer interactive Git workflows, [ManyGit](https://github.com/rabeeh-ta/manygit) provides a multi-repository dashboard, and [gwq](https://github.com/d-kuro/gwq) focuses on worktrees. For GitHub issues and pull requests, there are tools such as [gh-dash](https://github.com/dlvhdr/gh-dash). Gitpane combines a workspace overview with repository inspection and works alongside the tools you prefer.

## Screenshots

### Three panel overview
Repos on the left show dirty state (`*`), branch (dimmed on `main`/`master` so only deviations carry color), ahead/behind arrows (`↑↓`), worktree count (`⎇`), dirty submodules (`◈`), unpushed submodule pointer (`⇡`), stash count (`$`), and file count. Names and branches align into columns; the rest packs tight per row. Changes in the middle. Commit graph on the right.

<img src="assets/screenshot-main.png" alt="Three panel overview" width="800">

### Split diff view
Click a changed file (or press Enter) to see its diff side by side. File list stays navigable on the left.

<img src="assets/screenshot-diff.png" alt="Split diff view" width="800">

### Commit detail drill down
Click a commit in the graph to see its files, and the diff follows whichever file is highlighted as you move through the list. Press Enter (or click inside the diff) to focus it for scrolling. Layered Esc dismissal: leave the diff → close files → graph.

Panes also size themselves to what they hold: the message to its lines, the file list to one row per file, so a commit that touches two files always shows both instead of being collapsed by a long message. The diff keeps its own share of the panel. Drag a border to take any of that back by hand.

While a pane has more rows than fit, it shows a scroll indicator: a thumb in the pane's right column and a `seen/total` counter in its title (`12/340`), so reaching the end reads `340/340` and the thumb lands on the last row of its track. The commit message, the file list and the diff all use it, as does the changes panel's diff. A pane that fits keeps its full width and shows neither.

The indicator is also the fastest way through a long pane: click it to jump to that position (the counter follows) or hold and drag the thumb to scrub, in the message, files and diff panes alike.

<img src="assets/screenshot-commit.png" alt="Commit detail drill down" width="800">

## Features

On a linked worktree, `↓6 main` means the checkout is missing six commits from the remote default branch `main`. An arrow without a branch name tracks the current branch's upstream. When the upstream is also the remote default branch, only the usual upstream arrow appears.

For a linked worktree based on another branch, set its comparison target in
the repository's local Git config. For a worktree on `topic`, run:

```sh
git config --local branch.topic.gitpaneBase refs/remotes/origin/development
```

After a fetch, Gitpane shows missing commits as `↓4 origin/development` in
the TUI and VS Code. The target must be a remote-tracking ref. Gitpane
shows each target once when the configured base overlaps the upstream or
remote default. To remove the comparison, run
`git config --local --unset branch.topic.gitpaneBase`.

- **Multi repo overview**: Scans `~/Code` (configurable) for git repos. It shows dirty indicator (`*`), branch (dimmed on the default branch), ahead/behind arrows (`↑↓`), worktree count (`⎇`), dirty submodule (`◈`), unpushed submodule pointer (`⇡`), stash count (`$`), and change count.
- **Worktree awareness**: Shows the number of linked git worktrees per repo (`⎇2`) and lists them under it. In the agentic AI era, tools like Claude Code create worktrees for parallel development. gitpane lets you see which repos have active parallel work. Worktrees show on startup; press `w` to collapse a repo you want quiet, or set `[ui] expand_worktrees = false` to start every repo collapsed.
- **Submodule visibility**: Submodules show under their owning repository or worktree. Press `m` on an owner or click its `▾◈` indicator to collapse them; toggle again to expand them. Each owner keeps its own setting during the session.
- **Open / jump in**: Press `o` (or the `Open` context menu item) to drop into the selected repo or worktree, a new tmux pane at its directory by default, or any `[open]` command you configure (`cursor {path}`, `code {path}`, ...). Turns the overview into a launchpad instead of a dead end.
- **Custom keybindings**: Bind your own keys to shell commands with `[[keybindings]]`, each run against the selected repo/worktree with `{path}` substitution and the same placement options as `[open]`. Extend gitpane with your own verbs without waiting on a feature.
- **Agent liveness & status**: Marks any repo or worktree with a live multiplexer session across tmux, Rex, Orca, Herdr (desktop, core, legacy), cmux, Zellij, WezTerm, and Kitty. Multiplexers that report OSC 7501 agent status (Rex and Orca) display semantic glyphs (`▲` blocked, `✕` error, `◐` working, `✓` done) instead of the generic `◉` active marker. Press `A` to jump to the next repo or worktree needing attention. Toggle with `[ui] show_liveness`.
- **Symbol hover, scrollable `?` legend, and status bar scroll**: Hover any glyph in the Repositories panel to see its explanation (including OSC 7501 agent app and status message) across the full bottom bar. Press `?` for a themed, vertically scrollable Symbols & Keybindings overlay, or scroll, click `‹`/`›`, or drag along the bottom status bar to pan through every symbol and shortcut on narrow panes.
- **Live Activity & Pluggable Tasks (5th pane)**: Auto-shows an independent `T` **Activity & Tasks** panel alongside GitHub (`=`) for up to 5 panes (`Repos`, `Changes`, `GitHub`, `Activity & Tasks`, `Git Graph`). For live multiplexer agents and processes (Rex, tmux, Orca, and others), it surfaces the final goal (bound task or OSC 7501 status), 1 to 2 live lines of current output, and a compact ASCII progress flow (`✓ done ─▶ ◐ current ─▶ ○ next`, plus a full vertical diagram on `Enter` and direct pane jump with `G`). Below live activity, inspect local or remote tasks via **Beads** (`.beads/`), **Markdown** (`TASKS.md`), **GitHub Issues**, or a **Custom JSON** command, see compact task badges on bound worktrees, and press `w` to claim a task, create a bound worktree, and launch an agent in one step (with VS Code Explorer parity).
- **Filesystem awareness**: Watches repo roots and Git metadata for commits, checkouts, and new repos. Local polling catches nested worktree file changes without overwhelming Linux inotify.
- **Commit graph**: Lane based graph with colored box drawing characters, up to 200 commits.
- **Split diff views**: Click a file to see its diff side by side. Click a commit to see its files, with the diff of the highlighted file alongside them. Panes with more rows than fit carry a scrollbar thumb and a `seen/total` counter (`12/340`, ending at `340/340`), so a long diff never hides how much is left.
- **Full mouse support**: Click to select, hover symbols for bottom-bar explanations, drag visible text to copy, right click for context menu, scroll wheel everywhere (including horizontal scroll/drag on the bottom status bar), and click or drag a scroll indicator to jump through a long pane. Panel borders remain draggable.
- **Push / Pull / Rebase**: Right click context menu with git operations that account for ahead and behind state, plus `p`/`P` pull/push shortcuts. A branch with a configured upstream is pulled/pushed bare so git's own config (including renamed upstream branches) decides the destination; without one, gitpane resolves the repo's real remote (`origin` when present, else the workspace's own remote, as in Gerrit/mirror setups) and passes `<remote> <branch>` explicitly.
- **Commit**: Press `c` in the Repos or Changes panel to write a summary and an optional description, then commit what is staged. Hooks and signing run as they do on the command line, and a rejected commit keeps your message. With nothing staged, gitpane offers to stage everything first.
- **Add and remove repos**: Press `a` to add any repo with tab completing path input. Press `d` to remove. Press `R` to rescan.
- **Sort repos**: Cycle alphabetical, reverse, and dirty first with `s`. Dirty first keeps dirty repos on top as their status changes. Pick the startup order with `[ui] sort`.
- **Copy to clipboard**: Drag text and release to copy it to the system clipboard. With a text selection, `y` or `Ctrl+C` copies it again; otherwise `y` copies the selected item.
- **Configurable**: TOML config for root dirs, scan depth, pinned repos, exclusions, frame rate.
- **Responsive layout**: Three horizontal panels on wide terminals, vertical stack on narrow ones.
- **Cross platform**: Linux, macOS, Windows.

## Keybindings

### Global

| Key | Action |
|-----|--------|
| `?` | Toggle scrollable Symbols & Keybindings overlay (`j`/`k`, arrows, PageUp/PageDown, wheel; `Esc`/`q`/`?` or click outside to close) |
| `Tab` / `Shift+Tab` | Cycle focus between panels |
| `r` | Refresh all repo statuses |
| `R` | Rescan directories for repos (clears exclusions) |
| `g` | Reload git graph for selected repo |
| `o` | Open selected repo/worktree (new multiplexer split/pane or `[open]` command) |
| `v` | Review selected repo/worktree's diff vs its base branch (new multiplexer tab/window) |
| `G` | Open or focus live multiplexer sessions for the selected repo/worktree |
| `A` | Jump to the next repo or worktree needing attention (`▲` blocked, `✕` error, `✓` done, or closed bound task) |
| `p` | Pull the selected repo/worktree |
| `P` | Push the selected repo/worktree |
| `=` | Toggle the GitHub panel (issues/PRs) for the selected repo |
| `T` | Toggle the Tasks panel (Beads, Markdown, GitHub, or Custom) for the selected repo |
| `a` | Add a repo (opens path input with tab completion) |
| `d` | Remove selected repo, or worktree if a worktree row is selected (with confirmation) |
| `s` | Cycle sort order (A-Z / Z-A / Dirty first) |
| `w` | Toggle worktree subtree for the selected repo (shown by default) |
| `m` | Toggle submodules for the selected repository or worktree |
| `S` | Toggle stash subtree for the selected repo |
| `t` | Open the theme picker (live preview, Enter to persist) |
| `Menu` | Open the context menu for the selected row (right-click fallback; needed under herdr, which has its own right-click) |
| `y` | Copy highlighted text, or the selected item when no text is highlighted |
| `q` | Quit (closes an open diff first; waits for an in-flight pull/push, press again to force) |
| `Esc` | Clear highlighted text first; otherwise navigate back through panels, then quit |
| `Ctrl+C` | Copy highlighted text; quit when no text is highlighted |

Bind your own keys to shell commands on top of these, see [Custom keybindings](#custom-keybindings).

### Selecting terminal text

Drag inside a list, message, or diff pane to highlight visible text; release to copy it. Selection works in either direction and across visible rows, stays inside the starting pane, and preserves wide and combining characters. The copied text includes rendered prefixes and line breaks, with trailing padding removed. A normal click selects or opens its item when the button is released.

Scrollbars and panel borders keep their drag behavior. A new press, scrolling, other navigation, changed content or layout, or an overlay clears the text selection. With a selection, `y` and `Ctrl+C` copy it again and `Esc` clears it. Copying uses the host's system clipboard and reports clipboard connection errors in the status bar.


### Repos panel

| Key | Action |
|-----|--------|
| `j` / `↓` | Next repo |
| `k` / `↑` | Previous repo |
| `c` | Commit the selected repo or worktree |

### Changes panel

| Key | Action |
|-----|--------|
| `j` / `↓` | Next file |
| `k` / `↑` | Previous file |
| `Enter` | Open split diff view |
| `Esc` / `h` / `←` | Close diff view |
| `/` | Search file paths; use arrow keys to move between matches |
| `c` | Commit the checkout these changes belong to |

While searching files, typed characters update the query, `Enter` opens the
matching file, and `Esc` clears the query. The file list remains visible with
matches highlighted. The same controls work in a commit's file list.

### Viewing a stash

Expand a repo's stash subtree with `S`, then select a stash row (`j`/`k` or
click). The changes panel switches to a read-only preview of that snapshot:
its saved files (including `-u` / `--all` untracked content), rename paths, and
the file's diff. The title shows `stash@{n}` and the stash message, and saved
untracked files carry an `[saved untracked]` tag.

The preview is pinned to the stash's OID, so later worktree, index, or HEAD
changes — or a renumbered stash list — cannot change what it shows. `Enter`
opens a file diff; `Esc` closes the diff, then leaves the stash preview and
returns to the working tree. Selecting a repo or worktree also leaves it.
Stage, unstage, discard, and open-file actions are refused while a stash is
shown.

### Graph panel

| Key | Action |
|-----|--------|
| `j` / `↓` | Next commit / file, or scroll a focused diff down |
| `k` / `↑` | Previous commit / file, or scroll a focused diff up |
| `h` / `l` | Scroll graph left / right |
| `Enter` | Open commit files, then focus the diff to scroll it |
| `Esc` | Leave diff → close files → back |
| `/` | Search commits, or file paths when commit files are open |
| `n` / `N` | Next / previous search match |
| `f` | Toggle first parent mode |
| `c` | Collapse / expand branch |
| `H` | Expand all collapsed branches |

### GitHub panel

Appears automatically when the selected repo's `github.com` remote has open issues or PRs (opt-out via `[github] enabled`); press `=` to force it open on any repo. Requires the `gh` CLI, whose auth it reuses.

Each pull request row shows its rolled-up CI status: a green `✓` when checks passed, a red `✗` when any failed, a yellow `●` while checks are still running, and nothing when a PR has no checks.

| Key | Action |
|-----|--------|
| `j` / `↓` | Next item / scroll preview |
| `k` / `↑` | Previous item / scroll preview |
| `Enter` | Open preview (body + comments); again opens in browser |
| `Esc` / `q` | Close the preview |
| `c` | Cycle state filter: open → all → closed |
| `p` | Hide the panel |

### Activity & Tasks panel

Opens independently alongside the GitHub panel (`Repos`, `Changes`, `GitHub`, `Activity & Tasks`, `Git Graph`, up to 5 panes in both horizontal and vertical layouts). Activates automatically when the selected repo has either live running multiplexer sessions/agents or a local task store (`.beads/` or `TASKS.md` / `.tasks/TASKS.md`, opt-out via `[tasks] enabled = false`), paying zero task-subprocess cost on repos without a store. Press `T` to toggle Activity & Tasks and `=` to toggle GitHub independently.

For each live agent or process in the selected repo and its worktrees, the Activity section displays:
- State glyph, app or foreground command, status tag (`working`, `blocked: permission`, `done`, `error`), and worktree/pane label.
- **Goal**: the bound worktree task title or OSC 7501 title/message.
- **Now**: 1 to 2 live lines of current output captured from Rex (`format`/`blob_read`) or tmux (`capture-pane`).
- **Progress diagram**: a compact ASCII flow (`✓ done ─▶ ◐ current ─▶ ○ next`) parsed from live terminal checklist steps or repo tasks. Press `Enter` on a live activity row for a full vertical ASCII progress diagram and recent output tail, or `G` to jump straight to that pane.

| Provider (`[tasks] provider`) | Store / CLI | Auto-detected | Claim (`w`) |
|-------------------------------|-------------|---------------|-------------|
| `beads` | `.beads/` via `bd` | Yes (1st in `auto`) | `bd update <id> --claim` |
| `markdown` | `TASKS.md` or `.tasks/TASKS.md` (zero dependencies) | Yes (2nd in `auto`) | Updates `- [ ]` to `- [~]` atomically |
| `github` | GitHub Issues via `gh` | No (explicit opt-in) | `gh issue edit <n> --add-assignee @me` |
| `custom` | User JSON commands (`list_command`, `detail_command`, `claim_command`) | No (explicit opt-in) | Runs `claim_command` with `GITPANE_TASK_ID` |

Each task row shows its execution readiness (`●` ready, `◐` in progress, `⊘` blocked, `✓` closed, `◌` deferred), priority (`P0` to `P4`), ID, title, active blockers, and a `⎇` marker when a linked worktree is already bound to that task.

Worktrees bind to tasks via local Git config (`branch.<name>.gitpaneTask`, read in-process via `gix` with zero extra subprocesses, with automatic read fallback to legacy `branch.<name>.gitpaneBead` and whole-token branch-name matching). Bound worktrees display compact task badges (`◐ bd-a1b2`, `✓ T-1`) in the Repositories panel and VS Code Explorer. When a bound task transitions to `closed`, `A` (attention jump) includes that worktree so you can review (`v`), push (`P`), and remove (`d`) it cleanly.

| Key | Action |
|-----|--------|
| `j` / `↓` | Next task / scroll detail preview |
| `k` / `↑` | Previous task / scroll detail preview |
| `Enter` | Toggle detail preview (dependencies, blocks, description, design, notes, comments) |
| `w` | Instant launchpad: claim task, create worktree `<id>-<slug>` (or jump to its existing bound worktree without duplicating it), bind `branch.<name>.gitpaneTask`, and launch `[tasks] launch_command` (or `[open]`) with `{path}`, `{task_id}`, and `{task_title}` |
| `c` | Cycle filter: active → ready → all → closed |
| `y` | Copy selected task ID |
| `Esc` / `q` | Close detail preview |
| `T` | Hide the Tasks panel |

#### Parallel worktree placement and agent recipes

By default, pressing `w` opens one multiplexer pane per task beside GitPane (or inherits `[open] placement`), which works well for 1 to 2 parallel agents. When running 3 or more parallel worktrees in Rex or tmux, set `launch_placement = "new-tab"` so each worktree gets its own window/tab, or `launch_placement = "ask"` to choose split vs new tab per task.

```toml
[tasks]
# Claude Code in a dedicated Rex/tmux tab per worktree:
launch_command = 'claude "Work on {task_id}: {task_title}"'
launch_placement = "new-tab"

# Codex:
# launch_command = 'codex "Work on {task_id}: {task_title}"'

# Antigravity CLI:
# launch_command = 'agy "Work on {task_id}: {task_title}"'
```

For `provider = "markdown"`, top-level GFM checkboxes (`- [ ]` ready/open, `- [~]` or `- [/]` in progress, `- [-]` deferred, `- [x]` closed) support optional IDs (`[T-1]`, `` `T-1` ``, `**T-1**`, or `T-1:`), priorities (`P0` to `P4`), dependency tags (`(blocked_by: T-1, T-2)`), and indented body lines for the detail pane.

For `provider = "custom"` (Linear, Jira, Taskwarrior, Shortcut, Plane, or internal scripts), configure `list_command` (and optional `detail_command` / `claim_command`). GitPane passes `GITPANE_TASK_FILTER` (`active` | `ready` | `all` | `closed`), `GITPANE_TASK_ID`, and `GITPANE_REPO_PATH` as environment variables rather than interpolating them into shell text, and reads a JSON array (or `{"items": [...]}`) of task objects (`id`, `title`, and optional `status`, `readiness`, `priority`, `blocked_by`, `assignee`, `updated_at`).

### Mouse

| Action | Effect |
|--------|--------|
| Left click | Select item, switch panel focus |
| Hover repo-list symbol | Show full-width symbol explanation (including agent app/message) in the bottom status bar |
| Click selected row | Open diff / commit detail |
| Click / drag a scroll indicator | Jump to that position / scrub through the pane |
| Scroll / drag / click `‹` `›` on status bar | Pan horizontally through the symbol legend and key hints on narrow panes |
| Right click (repo list) | Context menu (push, pull, copy path) |
| Scroll wheel | Navigate lists, scroll diffs, or scroll the `?` help overlay |
| `Menu` | Keyboard context menu (same menu as right-click, for terminals and multiplexers such as herdr that intercept right-click) |

### Path input (`a`)

| Key | Action |
|-----|--------|
| `Tab` | Autocomplete directory path (cycles matches) |
| `Enter` | Add the repo |
| `Esc` | Cancel |
| `Ctrl+A` / `Home` | Cursor to start |
| `Ctrl+E` / `End` | Cursor to end |
| `Ctrl+U` | Clear line before cursor |

### Commit box (`c`)

| Key | Action |
|-----|--------|
| `Enter` | Commit from the summary; new line in the description |
| `Tab` / `Shift+Tab` | Move between the summary and the description |
| `Ctrl+S` | Commit from either field |
| `Esc` | Close; the text comes back the next time you open that checkout's box |

The box commits the checkout the Changes panel shows: the repo, a worktree, or a submodule. gitpane runs `git commit -F <message file>` there, so hooks and `commit.gpgsign` behave as on the command line. Signing needs a pinentry that doesn't read from the terminal. If Git fails, the box shows its output and keeps the message. With nothing staged, gitpane asks before staging every change. A stash preview is read-only, so the box doesn't open over one.

## Configuration

gitpane resolves its config file in this order (first existing file wins):

1. `$GITPANE_CONFIG` (if set, treated as the full path; this overrides everything below and is also the save target)
2. `$XDG_CONFIG_HOME/gitpane/config.toml` (if `$XDG_CONFIG_HOME` is set and absolute)
3. `~/.config/gitpane/config.toml` (the XDG default, on every platform)
4. The platform native location:

| Platform | Path |
|----------|------|
| Linux    | `~/.config/gitpane/config.toml` (same as 3) |
| macOS    | `~/Library/Application Support/gitpane/config.toml` |
| Windows  | `%APPDATA%\gitpane\config\config.toml` |

If no file is found at any candidate path, gitpane uses the built in defaults (`root_dirs = ["~/Code"]`, `scan_depth = 2`). When saving after loading a file, gitpane writes back to the loaded path. When saving from defaults, it writes to `$GITPANE_CONFIG`, `$XDG_CONFIG_HOME/gitpane/config.toml`, `~/.config/gitpane/config.toml`, or the platform native location, in that order.

Running instances using the same config share repo additions and removals. Visible panes refresh within about a second; sleeping panes refresh when they wake. Each instance keeps its selection and its `--root` or `--cwd` override. Set `[ui] sync_repos = false` to disable live synchronization, or use `gitpane --no-sync-repos` for one pane. An opted-out pane keeps its own repo view while running, but its changes still save to the shared config. Use a separate `GITPANE_CONFIG` file for a separate persistent repo list.

gitpane logs the resolved path at startup (`tracing` info level on stderr).

```toml
# Directories to scan for git repositories
root_dirs = ["~/Code", "~/work"]

# Maximum directory depth for repo discovery
scan_depth = 2

# Always show these repos at the top
pinned_repos = ["~/Code/important-project"]

# Skip matching path substrings. Use "path:/absolute/repo" for one exact repo.
excluded_repos = ["node_modules", ".cargo", "target"]

[watch]
debounce_ms = 500             # Filesystem change debounce (ms)
refresh_cooldown_ms = 5000    # Min ms between watcher triggered status refreshes per repo
watch_worktree_dirs = false   # Opt in to nested worktree watches; polling still catches changes
poll_local_secs = 5           # Local status poll interval (catches missed watcher events)
poll_fetch_secs = 30          # Remote fetch poll interval (updates ahead/behind from origin)
discovery_cooldown_secs = 5   # Min seconds between automatic rescans on root dir changes (new clones)
sleep_when_hidden = true      # Stop polling when hidden: probes pane visibility under tmux, Rex, and
                              # official Herdr desktop (tmux also dozes on client-wide inactivity);
                              # elsewhere pauses polling, fetching, and watcher refreshes after
                              # input-idle until the next key, click, scroll, paste, resize, or focus change
doze_after_secs = 120         # Input-idle seconds before periodic polling stops under tmux (Doze,
                              # watcher still refreshes) or terminals without visibility probing
                              # (DeepSleep until input wakes it). Visible Rex/Herdr desktop panes stay awake.

[ui]
sync_repos = true            # Refresh additions/removals from other running instances
frame_rate = 10              # Terminal refresh rate (fps)
check_for_updates = true     # Check for new versions on startup
update_position = "top-right" # Update notification position ("top-right" or "top-left")
expand_worktrees = true      # List each repo's worktrees on startup (`w` toggles either way)
sort = "alphabetical"        # Startup repo order: "alphabetical", "reverse", or "dirty" (`s` cycles)

[graph]
branches = "all"         # Branch filter: "all", "local", "remote", or "none"
label_max_len = 24       # Max length for branch/tag labels
show_stats = true        # Show +N/-M diff stats per commit

[github]
enabled = true           # Show the GitHub issues/PRs panel (via `gh`); opt-out, on by default
inbox = "selected"       # PR inbox (`F6`) scope: "selected", "local", "global", or "off"

[tasks]
enabled = true           # Local Tasks panel (`.beads/`, `TASKS.md`, GitHub, or custom); zero cost when absent
provider = "auto"        # "auto" | "beads" | "markdown" | "github" | "custom" | "none"
# launch_command = 'claude "Work on {task_id}: {task_title}"'
# launch_placement = "new-tab"       # "split-right" | "new-tab" | "ask" | ...
# list_command = "my-tasks list --json"    # used when provider = "custom"
# detail_command = "my-tasks show --json"  # reads $GITPANE_TASK_ID
# claim_command = "my-tasks claim --json"  # reads $GITPANE_TASK_ID

[session]
# backend = "auto"         # Override multiplexer detection ("tmux", "rex", "orca", "herdr-app",
                           # "herdr-core", "herdr", "cmux", "zellij", "wezterm", "kitty", "none")
# emit_osc7501 = true      # Emit OSC 7501 status for git operations and unfocused errors (set false to opt out)

[open]
# Command run by `o` to open the selected repo/worktree. `{path}` is replaced
# with its directory. Unset: open a new split in the active multiplexer.
command = "cursor {path}"
```

See [`examples/config.toml`](examples/config.toml) for a fully annotated example.

On macOS, GitPane can raise its own soft open-file limit when its filesystem
watches need more capacity. The increase stays within the inherited hard limit
and tops out at 16,384. Repository discovery, repository roots, and Git metadata
get watch slots before optional nested worktree directories. Local polling
continues to refresh known repositories when a watch cannot be installed.

### Opening a repo or worktree

Press `o` (or pick `Open` from the right click menu) to launch the highlighted repo, or worktree if a worktree row is selected, in its own directory.

- **Default (no config):** when gitpane is running inside a supported multiplexer (tmux, Rex, Orca, Herdr desktop/core/legacy, cmux, Zellij, WezTerm, or Kitty), `o` opens a new split or pane at the target directory. Outside a supported multiplexer it shows a hint to configure `[open] command` (a `command` launches directly).
- **Custom:** set `[open] command` to any launcher, with `{path}` standing in for the directory:

```toml
[open]
command = "tmux new-window -c {path}"   # new tmux window instead of a pane
# command = "cursor {path}"             # or your editor: code, zed, nvim wrapper, ...
```

With `placement = "command"`, the template is split on whitespace and run directly, so `{path}` remains one argument even with spaces. Other template arguments cannot contain spaces. For shell quoting or pipes, use `placement = "inline"` with a command such as `command = 'code "{path}"'`. Use `split-window` or `new-window` to run the shell command in a multiplexer pane or window.

**Example launchers** (set as `[open] command`):

| You want to... | `command` |
|----------------|-----------|
| Drop a shell into the worktree (default inside tmux) | *(unset)* |
| Start an AI agent in the selected worktree | `tmux new-window -c {path} claude` |
| Open a side by side pane next to gitpane | `tmux split-window -h -c {path}` |
| Edit the repo in Cursor / VS Code / Zed | `cursor {path}` (or `code {path}`, `zed {path}`) |
| Open a fresh tmux window to work in | `tmux new-window -c {path}` |

**Placement** (`[open] placement`, default `command`) controls *where* the command runs. With the default `command`, the command above *is* the launcher (run directly), which is why those recipes embed their own `tmux …`. Alternatively, let gitpane place a plain command for you, so you can direct it to a **named** window or pane:

```toml
[open]
command = "lazygit"
placement = "split-right"                 # neutral alias, works across multiplexers
# placement = "split-down"                # split below
# placement = "new-tab"                   # new tab or tmux window
# placement = "new-workspace"             # new workspace (cmux) or session/window
# placement = "split-window -h -t agents" # tmux-style target flags also work
```

Backend-neutral placements (`split-right`, `split-down`, `new-tab`, `new-workspace`) translate to each multiplexer's native split, tab/window, or workspace operation, and accept an optional `-t <target>` suffix where the backend supports explicit targets. Existing tmux-shaped strings (`split-window -h -t <named>`, `split-window -v -t <named>`, `new-window -t <session>:`) continue to work the same way. The path is supplied safely by gitpane, so the placement string only carries placement options.

Prefer to choose per launch? Set `placement = "ask"` and gitpane pops a small picker listing your tmux windows ("Right of …", "Below …", or "New window") each time you press `o`/`v`. The fast path stays a fixed config string; `ask` is there when you want it. (`inline` runs the command in the current terminal by suspending gitpane — handy outside tmux.)

The selection drives the target: highlight a repo row and `o` opens the repo root; highlight one of the worktree rows listed under it, and `o` opens that worktree instead. This is the parallel agents workflow, glance at the dashboard, press `o` on the worktree an agent is using, and you are in it.

### Multiplexers

Gitpane auto-detects the active terminal or workspace multiplexer from the environment and verifies local CLI/socket reachability before choosing a backend. Set `[session] backend` in `config.toml` (or `gitpane.sessionBackend` in VS Code) to pin a specific backend or `"none"` to disable multiplexer integration:

| Backend | Detection | Liveness & Agent Status | Open / Review / Focus |
|---------|-----------|-------------------------|-----------------------|
| `tmux` | `$TMUX` | Pane cwds (`◉`) | Splits, windows, `-t` targets, `[goto]` new tab/window, visibility probing |
| `rex` | `$REX_BLOCK` | Local blocks + OSC 7501 (`▲ ✕ ◐ ✓ ◉`) | Splits (`--autostart=false`), new windows, `block focus`, visibility probing |
| `orca` | `$ORCA_TERMINAL_HANDLE` / `$ORCA_WORKTREE_ID` | Local terminals + `worktree ps` OSC 7501 (`▲ ✕ ◐ ✓ ◉`) | Tabs, same-cwd splits, `terminal switch` |
| `herdr-app` | `$HC_TERMINAL_ID` (displayed local) | Local desktop terminals via `hc get` (`◉`) | Right/down splits, tabs, `agent.focus`, visibility probing |
| `herdr-core` | `$HC_TERMINAL_ID` (headless/remote) | `hc ls` foreground cwds (`◉`) | Background runs in space/tab, prints `hc attach` hint |
| `herdr` | `$HERDR_ENV` / `$HERDR_PANE_ID` | `herdr pane list` (`◉`) | Right/down splits, tabs, `tab focus` |
| `cmux` | `$CMUX_SURFACE_ID` / `$CMUX_SOCKET_PATH` | Local surfaces + workspace status (`◉`) | Splits, tabs, `new-workspace`, surface focus |
| `zellij` | `$ZELLIJ` / `$ZELLIJ_SESSION_NAME` | Session/pane layout (`◉`) | Splits, tabs |
| `wezterm` | `$WEZTERM_PANE` | `wezterm cli list` (`◉`) | Splits, tabs, `activate-pane` |
| `kitty` | `$KITTY_LISTEN_ON` / `$KITTY_WINDOW_ID` | `kitten @ ls` (`◉`) | Splits, tabs, `focus-window` |

All local-desktop multiplexers (`rex`, `orca`, `herdr-app`, `cmux`, `zellij`, `wezterm`, `kitty`) filter out remote hosts and operate only on local panes.

#### Agent status indicators and attention jump

Multiplexers that expose structured OSC 7501 program status (Rex and Orca) upgrade the liveness indicator from the generic `◉` dot to a priority-ordered semantic glyph:

| Glyph | State | Meaning |
|-------|-------|---------|
| `▲` | Blocked | Waiting on user approval or input |
| `✕` | Error | Agent or command reported an error |
| `◐` | Working | Actively running |
| `✓` | Done | Finished and ready for review |
| `◉` | Active | Live shell or process without structured status |

When multiple panes point into the same repository or worktree, the highest-priority state wins (`▲` > `✕` > `◐` > `✓` > `◉`). Press `A` to jump directly to the next repository or worktree whose agent needs attention (`▲`, `✕`, or `✓`), expanding collapsed worktrees automatically when needed.

Gitpane emits OSC 7501 status sequences by default (`working` during Git operations, `error` on unfocused failures, `idle` once finished or refocused) so Rex or Orca can show gitpane's status in their own UI. Set `[session] emit_osc7501 = false` to opt out.

#### Rex (`rex`)

Verified with `rex 1.0.1` on macOS. Gitpane runs `rex --autostart=false` so probing never launches a background server when Rex is stopped.

- **Liveness and agent status:** inspects local terminal blocks via `rex ls --json` and `rex session inspect`, probes foreground cwd via `block call process`, and reads OSC 7501 status via `block call program_status`.
- **Open / review / focus:** `o` splits to the right (`block split-right`), `v` creates a new window, and `G` focuses the chosen block (`block focus`). Commands run with `--shell=none -- sh -c` so user shell aliases and init scripts cannot alter arguments.
- **Visibility probing:** when `[watch] sleep_when_hidden = true`, gitpane checks whether its block is in the active window of an attached Rex client and pauses polling when hidden.

#### Orca (`orca`)

Verified against `orca 1.4.301` on macOS. Always uses `--environment local` and ignores remote or WSL terminals.

- **Liveness and agent status:** merges `orca terminal list --json` with `orca worktree ps --json` so both active terminals and agent state (`working`, `blocked`, `done`, plus OSC 7501 details) appear on each repo and worktree.
- **Open / review / focus:** `o` and `v` create new Orca tabs (`orca terminal create --worktree path:<dir>`), and `G` focuses the chosen terminal (`orca terminal switch`). Because `orca terminal split` has no `--cwd` flag, gitpane only splits when the target directory matches the current pane's directory and tells you to use `new-tab` for cross-directory opens.

### herdr

Gitpane supports the official desktop client, a headless Herdr Core, and the
legacy Herdr CLI.

#### Official desktop (`herdr-app` and `hc`)

For desktop integration, run gitpane inside a local terminal displayed by the official desktop client. Gitpane resolves `$HC_TERMINAL_ID` through `herdr-app ls` to find the calling terminal's pane, tab, and space. Hidden core workers and remote terminals do not select this backend. Both `herdr-app` and `hc` must be on `PATH`.

In a remote terminal opened through **Add Machine**, or a headless herdr-core
worker, run `gitpane --cwd` in the repository as usual; that terminal uses the
[herdr-core backend](#herdr-core-hc). Keep `$HC_TERMINAL_ID` set. If the local
`herdr-app` CLI is missing or its desktop socket is missing or no longer
accepting connections, automatic detection continues with the herdr-core,
tmux, or legacy Herdr backend. Desktop splits, tab creation, liveness markers,
and focus require a displayed local desktop terminal; gitpane does not route
these operations to the desktop on another machine.

Invalid layout JSON, permission errors, timeouts, and other backend failures still report errors. Explicitly choosing `herdr-app` also reports errors when the local desktop is unavailable. Once gitpane has verified its source pane, it keeps that identity; launch and placement operations reject a missing or changed source pane instead of choosing a different target.

- **Open / review:** `o` with no configured command opens a shell to the right at the selected repository or worktree directory. `v` runs the configured review command in a new tab. `split-window -h` / `split-window -v` map to right / down splits, and `new-window` creates a tab in the calling terminal's space.
- **Explicit placement:** `split-window -t <pane-id>` targets that pane; `new-window -t <space-id|tab-id|pane-id>` creates a tab in its containing space. Unsupported tmux flags report an error. The current GUI focus does not determine the target.
- **`ask` placement:** choose a new tab in the source space or a right/below split beside one of its displayed panes.
- **Liveness and `G`:** displayed local terminals are inspected through `hc get`, using the current foreground directory. The `◉` marker identifies repositories with live terminals; `G` focuses a selected terminal through `herdr-app do agent.focus`.
- **VS Code:** select `herdr-app` for `gitpane.sessionBackend`, or choose **Herdr desktop** in the session picker. Desktop launchers require VS Code to inherit a displayed terminal's `HC_TERMINAL_ID`.

Verified with `herdr-app 0.1.11` and `hc 0.1.16` on Linux. The legacy `[herdr] forward_right_click` option applies only to the old CLI. Use the `Menu` key when the desktop client consumes right-clicks.

When nested inside tmux, official desktop detection follows a bounded process-ancestor chain so shell wrappers and VS Code backend workers keep the inner tmux backend. It stops at the HC terminal's root process before considering an inherited outer tmux pane. This probe uses `ps`; unavailable process information falls back to the verified desktop context. Select `tmux` explicitly in VS Code if the host prevents the probe.

#### Herdr Core (`hc`)

When `$HC_TERMINAL_ID` names a terminal that no displayed `herdr-app` claims — a
terminal on another machine, a hidden worker, or a machine with no desktop
client at all — gitpane uses the core backend, which only needs `hc` on `PATH`.

The window shows terminals it was told to arrange, so a terminal `hc` creates
stays hidden until it carries `herdr.space`, and a `herdr.tab` label places it in
a specific tab of that space. Gitpane reads both from the terminal it is running
in, so the new terminal lands beside it. The labels alone are not taken as
proof: the environment outlives its terminal, so `hc get` must confirm the
calling terminal is still live before anything is created.

- **Open / review:** `o` and `v` open a terminal beside gitpane — in the
  calling terminal's own tab, through `hc run --bg --outlive-parent`. Both
  labels (`herdr.space` and `herdr.tab`) are read from the terminal gitpane runs
  in. A core has no pane geometry, so the window picks the side and whether to
  split at all. `new-window` asks for its own tab in the same space instead; an
  explicit `split-window` — with a direction, or with `-t` — is refused rather
  than quietly approximated. `ask` has one answer and launches it. `inline` is
  unaffected and still runs in the current terminal.
- **No usable space:** if the calling terminal is missing, finished, or was
  never displayed, gitpane reports what to do and creates nothing. A create
  request whose reply cannot be read is reported as an unknown outcome to check
  with `hc ls`, never retried, because a retry could open a second terminal.
- **Liveness and `G`:** `hc ls` reports live terminals by foreground directory,
  so the `◉` marker means the terminal exists — a core cannot prove a tab is
  currently on screen. `G` cannot switch windows — attaching would take over the
  terminal you are already in — so it reports the `hc attach <terminal>` command
  instead of moving focus.
- **VS Code:** select `herdr-core` for `gitpane.sessionBackend`.

Verified with `hc 0.1.22` and `herdr-app 0.1.17` on Linux.

#### Legacy CLI (`herdr`)

Legacy panes are detected through `$HERDR_ENV` / `$HERDR_PANE_ID`:

- **Open / review**: with no `[open] command`, `o` splits a new herdr pane to the right of gitpane at the target directory; `v` (and the `new-window` placement) creates a new herdr tab and runs the command there. tmux-shaped placements still work — `split-window -h` / `split-window -v` map to pane directions, `new-window` maps to a new tab, and `-t <pane-id>` pins a specific pane. tmux-only placement flags are rejected with an error instead of silently mis-launching.
- **Right-click**: herdr has its own right-click menu, so the context menu needs herdr to forward right-click gestures to gitpane's pane (`herdr pane input --current --right-click pane`). This is opt-in via `[herdr] forward_right_click = true`, because herdr's CLI cannot read the current routing back — gitpane never restores it on exit, so enabling it intentionally leaves the pane forwarding right-click after gitpane quits. (Right-clicking the pane frame still opens herdr's menu.) On any terminal where right-click still doesn't get through, press the `Menu` key instead.
- **`ask` placement**: the picker offers a new tab, or right/below the current pane.
- **Liveness and `G`**: the `◉` marker comes from `herdr pane list` (a pane whose cwd is inside the repo), and `G` (or the context menu item) focuses the tab hosting the live pane (`herdr tab focus`).
- **Output contract**: herdr has no `--json`/`--format` flag — `pane list` / `pane split` / `tab create` already emit exactly one JSON document on stdout, which gitpane parses. Tested against herdr **0.8.2**; if a future herdr adds a warning line or a non-JSON default to stdout, liveness and launch parsing fail loudly (rate-limited debug log with the parse error) instead of silently showing nothing.

**Nested tmux and herdr** work too. Neither multiplexer strips the other's
environment variables, so a nested pane carries both `$TMUX` and `$HERDR_*`;
gitpane resolves the ambiguity by asking tmux whether the process directly
below it is one of its panes (Linux):

- gitpane inside **herdr inside tmux** → herdr backend (pane split / tab focus,
  right-click forwarding).
- gitpane inside **tmux inside herdr** → tmux backend (`tmux split-window`, tmux
  liveness, `[goto]`), and right-click is still forwarded through the ancestor
  herdr pane so it reaches the tmux pane.
- If tmux can't be asked (non-Linux, or a dead tmux server), the nested case
  falls back to the herdr backend, which keeps right-click working.

### Reviewing changes

Press `v` (or pick `Review changes` from the right click menu) to review the highlighted repo or worktree's diff against its base branch, in a new tmux window. This is the "what did the agent actually do" view: select a worktree, press `v`, read the diff, close the window.

By default it runs `git diff {base}...HEAD`, where `{base}` is the resolved default branch: the preferred remote's `HEAD` (`origin` when present, else the workspace's own remote), falling back to its `main` / `master`. Point it at a nicer viewer with `[review] command`:

```toml
[review]
command = "git diff {base}...HEAD | delta --side-by-side"
# base = "origin/develop"      # optional; default = the repo's resolved default branch
# placement = "split-window -h"  # beside gitpane instead of a new window (default)
```

The command runs via `sh -c` in the target directory, so pipes work. `{base}` and `{path}` preserve their literal argument values whether unquoted, single-quoted, or double-quoted in the template. Templates with placeholders reject nested shell substitutions, heredocs, and escaped placeholders. Put complex shell logic in a wrapper script that receives placeholders as quoted arguments, such as `review-script "{path}" "{base}"`. Do not pass them as code to `eval`, `sh -c`, or another interpreter. `[review] placement` uses the same vocabulary as `[open] placement` (default `new-window`), so the same `split-window -h -t <named>` recipes direct the review window wherever you like. Viewers worth a look:

| Tool | What it gives |
|------|---------------|
| [delta](https://github.com/dandavison/delta) | Side by side, syntax highlighted, line numbers |
| [difftastic](https://github.com/Wilfred/difftastic) (`difft`) | Structural diff, shows logic changes not whitespace noise |
| [diffnav](https://github.com/dlvhdr/diffnav) | delta plus a GitHub style file tree |
| [hunk](https://github.com/modem-dev/hunk) | Review first viewer built for agentic coders |
| [Leaf](https://github.com/DeepanshuMishraa/leaf) | Rich terminal reader/diff viewer (images, SVGs, CSVs, PDFs, Markdown with LaTeX/Mermaid, 3D meshes, inline agent comments) |

When `leaf` or `rexstage` is installed on `PATH`, Gitpane automatically adds optional right-click actions without replacing the built-in inline diff: **Review in Leaf** on repos and worktrees (`leaf diff --base {base}`), **Preview in Leaf** on changed files (`leaf open`, or `leaf browser --webkit` for local HTML on macOS), and **Diff image (RexStage)** on tracked modified image files (extracts `HEAD:<file>` and launches `rexstage diff`).

**Outside tmux** the review runs *inline*: gitpane suspends, runs the viewer in your terminal (e.g. `git diff` through its pager), and restores when you quit it. Force this anywhere with `placement = "inline"`. (Only the no-command tmux-pane case still needs tmux.)

### Creating and removing worktrees

gitpane manages the worktree lifecycle for the parallel-agents workflow, so you can spin up and tear down task worktrees without leaving the dashboard.

- **Create:** right click a repo row and pick `New worktree…` (or `New worktree & open…` to immediately launch `[open]` in the new checkout), type a branch name, and press Enter. gitpane runs `git worktree add <dir> -b <branch>` and the new worktree appears under the repo.
- **Remove:** select a worktree row and press `d`, or right click it and pick `Remove worktree`. After confirming, gitpane runs `git worktree remove`. A worktree with uncommitted changes is refused by git; commit or discard first.

New worktrees are created as a sibling of the repo (`<repo>-<branch>`). Configure `[worktree]` to change the parent directory or auto-open every newly created worktree:

```toml
[worktree]
dir = "~/worktrees"   # each new worktree becomes <dir>/<repo>-<branch>
open_on_create = true # automatically open each newly created worktree
```

### Going to a live session

A liveness marker (`◉`, or an OSC 7501 agent glyph `▲ ✕ ◐ ✓`) on a repo/worktree means a multiplexer pane is cwd'd inside it. Press `G` to jump to it (one session opens or focuses directly; several open a picker showing readable pane titles and any agent status details). Press `A` to step directly to the next repo or worktree with an agent needing attention. Right click a repo or worktree to see the labeled sessions in its context menu.

Inside multiplexers with native focus commands (Rex, Orca, Herdr desktop/legacy, cmux, WezTerm, Kitty), `G` focuses the pane directly. For tmux, gitpane **auto-detects your terminal** and opens the session in a **new tab** (or window) so your current view never gets replaced. It never does an in-place `tmux switch-client`, which would strand you away from gitpane. Detected terminals:

| Terminal | Opens a… |
|----------|----------|
| WezTerm, kitty, GNOME Terminal, Konsole | new **tab** |
| Ghostty, Alacritty | new **window** (their CLI can't run a command in a tab) |

For an unsupported terminal (e.g. Windows Terminal under WSL, which needs a distro-aware `cmd.exe /c wt.exe … wsl.exe -e …` form), set `[goto] command` (it's run as argv, `{session}` = the session name):

```toml
[goto]
command = "wezterm cli spawn -- tmux attach -t {session}"
```

**Adding a terminal:** append a row to the `TERMINAL_GOTOS` table in `src/config.rs` — the env var(s) that identify the terminal plus its new-tab/window command. The doc comment there explains the rules (prefer a tab, pass the tmux command as trailing argv, never `switch-client`).

### Custom keybindings

Beyond the built-in keys, bind any key to a shell command that runs against the selected repo/worktree. Each `[[keybindings]]` block adds one binding:

```toml
[[keybindings]]
key = "b"                        # single character
command = "gh repo view --web"   # {path} expands to the repo/worktree directory
desc = "Open repo on github.com" # optional, shown in the ? help overlay

[[keybindings]]
key = "L"
command = "lazygit"
placement = "inline"             # suspend gitpane and run in the current terminal
```

`command` and `placement` work exactly like [`[open]`](#opening-a-repo-or-worktree): `{path}` is the target directory, the default `command` placement runs the command directly (so embed your own `tmux …` for a pane/window), and `split-window`/`new-window`/`inline`/`ask` place a plain command for you. Only `{path}` is substituted (there is no review base).

Keys already used by the built-in **Global** actions (`o v G A r R t g p P q y a d s =`, plus `Tab`/`Esc`/`?`/`Menu`) are consumed by the built-in handler first, so a binding on one of them never fires. A key that a focused panel handles (`j`/`k`/`Enter`/…, and the repo panel's `w`/`m`/`S` subtree toggles) can be bound, but the custom binding then shadows that panel action. Run `gitpane diagnostic` to see the bindings gitpane loaded.

### Theming

gitpane ships two built in themes:

- `default`, the original palette (used when `theme` is unset).
- `muted`, softer 256 color indices for dark terminals where the default `Light*` colors feel too bright.

```toml
# In config.toml
theme = "muted"
```

To define a custom theme, drop a TOML file at `<config_dir>/gitpane/themes/<name>.toml` and set `theme = "<name>"`. Any field you don't list falls back to the corresponding `default` slot, so a custom theme can be as small as one override:

```toml
# ~/.config/gitpane/themes/mine.toml
[repo_list]
stash = "Magenta"

[graph]
tag_label = "143"        # 256 color index
lane_palette = ["Red", "#5fafd7", "Cyan", "67", "Magenta", "Yellow"]
```

Color values accept ratatui's standard names (`"Yellow"`, `"LightMagenta"`, ...), 8 bit indices as bare integers (`"67"`), or 24 bit hex (`"#5fafd7"`). If `$GITPANE_CONFIG` points to a non XDG location, the `themes/` directory next to that file is searched first.

The `file_list.submodule_path` color also applies to submodule names in the repository list.

**Switching themes:**

- **From inside the app**: press `t` to open the picker. Up/Down (or `j`/`k`) cycles through themes with live preview, `Enter` saves the choice to `config.toml`, `Esc` cancels and restores.
- **From the shell**: `gitpane --theme muted` overrides the active theme for one run without modifying `config.toml`.
- **List available themes**: `gitpane themes` prints every built in and custom theme, with a marker on the currently resolved one.

## Troubleshooting

A corrupt or unreadable submodule index can prevent its parent repository's
status from refreshing. Repair the affected checkout before retrying.

For a copyable snapshot of the active config, scan roots, watcher settings, repo count, and CPU pressure warnings, run:

```sh
gitpane diagnostic
gitpane --root ~/projects diagnostic
```

### gitpane shows no repositories

Run through these in order:

**1. Check that gitpane is reading your config file.**

gitpane prints the resolved config path at startup. Run gitpane with stderr captured:

```sh
RUST_LOG=gitpane=info gitpane 2>/tmp/gitpane.log
cat /tmp/gitpane.log
```

You should see `loaded config path=...` or `no config file found, using defaults`. If gitpane is not loading the file you expected, check the candidate paths in [Configuration](#configuration). On macOS, `~/.config/gitpane/config.toml` works as well as the native `~/Library/Application Support/gitpane/config.toml`.

To force a specific file:

```sh
GITPANE_CONFIG=/path/to/config.toml gitpane
```

You can also bypass the config entirely to confirm repo discovery:

```sh
gitpane --root "$HOME/src"
```

If `--root` finds your repos but the config does not, the file path or config contents are the likely issue.

**2. Check that `scan_depth` is large enough.**

`scan_depth` is the maximum directory depth from each entry in `root_dirs` at which gitpane will look for a `.git` directory. For a layout like `~/src/github.com/<owner>/<repo>/.git`, the `.git` lives at depth 4, so you need `scan_depth = 4` (or higher). Counting from the root:

```
~/src                                       depth 0
~/src/github.com                            depth 1
~/src/github.com/<owner>                    depth 2
~/src/github.com/<owner>/<repo>             depth 3
~/src/github.com/<owner>/<repo>/.git        depth 4
```

**3. Check for symlinks in your tree.**

The scanner does not follow symlinks. If any directory along the path to a repo is a symlink (for example `~/src/github.com` pointing at `/mnt/code/github.com`), repos under it will be skipped.

```sh
find    "$HOME/src" -maxdepth 4 -name .git -type d -print
echo '... with -L (follows symlinks):'
find -L "$HOME/src" -maxdepth 4 -name .git -type d -print
```

If the second command finds repos and the first doesn't, that's the cause. Workarounds: point `root_dirs` at the symlink target directly, or list specific repos in `pinned_repos`.

**4. Check whether `.git` is a directory or a file.**

Linked git worktrees and some submodule layouts store `.git` as a *file* containing a `gitdir:` pointer, not a directory. The scanner only matches `.git` directories. To check one repo:

```sh
test -d "$HOME/src/github.com/affromero/gitpane/.git" && echo dir \
 || test -f "$HOME/src/github.com/affromero/gitpane/.git" && echo file
```

If it prints `file`, add the repo via `pinned_repos` instead, or open it explicitly with `gitpane --root /path/to/parent`.

**5. Verbose logging.**

```sh
RUST_LOG=gitpane=debug gitpane 2>/tmp/gitpane.log
```

Then inspect `/tmp/gitpane.log` for any errors during config load or repo scanning.

## Architecture

```mermaid
flowchart TD
    subgraph rt["tokio runtime"]
        tui["Event loop & power probe (tui.rs)"]
        watcher["notify watcher (watcher/)"]
        app["Action dispatch & workflow (app/)"]
        git["gix via spawn_blocking (git/: status, graph, diffs, github)"]
        tasks["TaskProvider layer (tasks/: Beads, Markdown, GitHub, Custom)"]
        session["Multiplexer registry (session/: tmux, Rex, Orca, Herdr, ...)"]
        subgraph comps["Components"]
            repolist["RepoList (+ hover hints)"]
            filelist["FileList (split diff)"]
            gitgraph["GitGraph (drill down)"]
            fourth["GithubPanel / TasksPanel"]
            overlays["Overlays & Scrollable StatusBar"]
        end
    end

    bridge["JSON-RPC bridge (bridge/)"]
    vscode["VS Code Extension"]
    kbd["Keyboard & mouse"]
    fs[("Filesystem")]
    cfg[("config.toml")]
    ui["Rendered TUI"]

    kbd -->|crossterm events| tui
    fs -->|change events| watcher
    cfg -.->|load & sync| app
    tui -->|Event| app
    watcher -->|Event| app
    app -->|Action| comps
    app <-->|spawn_blocking / results| git
    app <-->|provider queries & bindings| tasks
    app -->|launch, focus, liveness, visibility| session
    comps -->|draw| ui
    vscode <-->|stdio JSON-RPC| bridge
    bridge <--> git
    bridge <--> tasks
    bridge <--> session
```

- **[ratatui](https://github.com/ratatui/ratatui)** + **[crossterm](https://github.com/crossterm-rs/crossterm)**: TUI rendering with full mouse support (selection, hover hints, scrollbars, and horizontal status-bar panning).
- **[gix](https://github.com/GitoxideLabs/gitoxide)** (gitoxide): Branch, status, ahead/behind, graph, and commit diffs in pure Rust, with SHA-1 and SHA-256 repositories. Repositories that use reftable, a sparse index, or `core.fsmonitor` read status through the `git` CLI when it is installed and the repository is trusted.
- **[notify](https://github.com/notify-rs/notify)**: Filesystem watching with configurable debounce.
- **[tokio](https://github.com/tokio-rs/tokio)**: Async runtime. Git, task-provider, and multiplexer queries run off the UI thread (`spawn_blocking`) to keep input responsive.
- **Shared core + bridge**: The VS Code extension reuses the same `git/`, `tasks/`, and `session/` layers through `bridge/` over stdio JSON-RPC.

Message passing architecture: terminal and watcher events become `Event`s, `app/` dispatches `Action`s, and components update and render. Each widget implements a `Component` trait with `draw`, `handle_key_event`, `handle_mouse_event`, and `update`.

## Development

```bash
just run           # Build and run
just test          # Run test suite
just fmt           # Format code
just lint          # Run clippy with warnings denied
just audit         # Run cargo-audit security advisory checks
just coverage      # Generate lcov.info with cargo-llvm-cov
just docs          # Build docs with warnings denied
just ci            # fmt + lint + docs + test
```

CI runs formatting, clippy, MSRV checks, docs, tests, and release builds across
Linux, macOS, and Windows. Security and coverage run as separate workflows so
their README badges map to real checks.

Install Git on PATH for full integration coverage. On Unix, the process tests
also require `sh` and `sleep`. If Git is missing, CLI integration tests return
early and print a skip reason with `cargo test -- --nocapture`. Rust counts
these early returns as passed, so this is partial coverage. A Git executable
that fails or cannot be executed causes the tests to fail.

Linux and macOS CI also run `python3 scripts/check_test_environment.py`, which
builds the tests and runs them with only `sh` and `sleep` on the child PATH.
This catches accidental Git dependencies in environments such as Nix builds.
The normal CI test run requires Git and exercises the CLI integration tests.
For full coverage in a Nix package, include `git` in the package arguments and
set `nativeCheckInputs = [ git ];`.

Repository-scoped Git commands clear inherited hook variables such as
`GIT_DIR` and `GIT_INDEX_FILE`. Tests also verify that running under a Git hook
cannot redirect operations into the calling checkout.

Install the local hooks before contributing:

```bash
brew install pre-commit        # or: pipx install pre-commit
pre-commit install             # installs pre-commit and pre-push hooks
pre-commit run --all-files     # optional one-time full check
```

The pre-commit hook handles file hygiene, TOML/YAML validation, formatting, and
clippy. The pre-push hook runs tests, audit, docs, and coverage.

Optional tooling for the full local suite:

```bash
cargo install cargo-audit cargo-llvm-cov
```

### Runtime benchmarks

For changes likely to affect TUI performance, build the base and proposed
commits with the same toolchain and Cargo profile, then compare the binaries
on the same macOS or Linux machine with Python 3.10+ and Git on PATH.

```bash
python3 scripts/benchmark_runtime.py /tmp/gitpane-base /tmp/gitpane-pr
```

The script uses an isolated workspace and alternates the binaries after one
warmup each. It reports first render, watcher setup, file-change visibility,
idle CPU and resident memory, peak memory, and total CPU. Paste the Markdown
report into the PR. Use `--format json` for individual measurements.
The idle and edit measurements start at fixed offsets from launch. Increase
`--settle-seconds` for workspaces that take longer to start.
For watcher stress tests, use `--nested-watches --open-file-limit 16384`.
To help isolate event-driven refresh from polling and throttling in that test,
add `--poll-local-secs 60 --refresh-cooldown-ms 0`.
Use `--help` to adjust workspace size or the number of runs.

### Project structure

```
src/
├── main.rs              # Entry point, CLI parsing, bridge subcommand
├── lib.rs               # Crate and module wiring
├── action.rs            # Action enum (message passing)
├── event.rs             # Terminal and watcher event types
├── tui.rs               # Terminal setup, event loop, visibility/power probes
├── repo_id.rs           # Repo identity (path newtype)
├── diagnostic.rs        # Startup, multiplexer, and task diagnostics
├── watcher/             # Filesystem watcher and repo/worktree routing
├── update/              # GitHub release check and SHA-256 prebuilt self-updater
├── theme/               # Built-in presets and custom TOML theme loader
├── app/                 # Main loop and action dispatch, split by concern
│   ├── mod.rs           # App state, run() event loop, event handlers
│   ├── actions/         # Action dispatch (handle_action / handle_action_rest)
│   ├── launch/          # Open, review, goto, and git op spawning
│   ├── tasks/           # Tasks panel coordination and claim-to-worktree launchpad
│   ├── workflow/        # PR inbox overlay and worktree pulse highlights
│   ├── selection/       # Terminal text drag-selection and clipboard copy
│   ├── fetch_diagnostics/ # F7 fetch diagnostics modal
│   ├── github.rs        # GitHub issues/PRs panel data loading
│   ├── input.rs         # Key and mouse routing (incl. hover and help scroll)
│   └── render.rs        # Responsive layout, panel drawing, scrollable ? help
├── config/              # TOML config load/save, defaults, cross-pane sync
│   ├── mod.rs           # Config structs, load/save
│   ├── defaults.rs      # serde defaults and Default impls
│   ├── terminal.rs      # Terminal auto-detect table for goto
│   ├── sync.rs          # Shared repo membership sync across panes
│   └── load.rs          # Config path resolution
├── session/             # Multi-backend multiplexer integration
│   ├── backends/        # Registry: tmux, Rex, Orca, Herdr, cmux, Zellij, WezTerm, Kitty + OSC 7501
│   ├── launcher/        # Backend-neutral placement planning and shell-safe launch
│   ├── liveness.rs      # Live pane and agent status aggregation per repo
│   ├── visibility.rs    # tmux, Rex, and Herdr desktop visibility probes
│   └── env.rs           # Multiplexer auto-detection and nesting disambiguation
├── tasks/               # Pluggable TaskProvider layer and worktree bindings
│   ├── beads/           # Beads (.beads/ via bd) provider
│   ├── markdown.rs      # Zero-dependency TASKS.md provider
│   ├── github.rs        # GitHub Issues provider (via gh)
│   ├── custom.rs        # Custom JSON command adapter
│   └── binding.rs       # Local Git config branch.<name>.gitpaneTask bindings
├── bridge/              # Stdio JSON-RPC backend powering the VS Code extension
├── components/
│   ├── mod.rs           # Component trait and viewport helpers
│   ├── repo_list/       # Repos, worktrees, submodules, attention, and hover hit-testing
│   ├── file_list/       # Changed files + split diff viewer
│   ├── git_graph/       # Commit graph, search, and commit detail drill-down
│   ├── github_panel.rs  # Optional 4th panel: GitHub issues and PRs
│   ├── tasks_panel/     # Optional 4th panel: pluggable Tasks list and detail view
│   ├── graph_menu/      # Graph context menu and filter picker
│   ├── scroll_pane/     # Shared scrollable pane with thumb and seen/total counter
│   ├── commit_box/      # Commit summary/body editor modal
│   ├── context_menu.rs  # Right-click / Menu overlay
│   ├── path_input.rs    # Add repo / new worktree input overlay
│   ├── picker.rs        # Generic selection overlay (placement, session)
│   ├── confirm_dialog.rs # Confirmation overlay
│   ├── theme_picker.rs  # Theme selection overlay
│   └── status_bar.rs    # Horizontally scrollable bottom bar + full-width hover hints
└── git/
    ├── mod.rs
    ├── scanner.rs       # Repo discovery via walkdir
    ├── status/          # Branch, files, ahead/behind, submodules, worktrees
    ├── graph/           # Lane-based commit graph builder
    ├── graph_render.rs  # Box-drawing character rendering
    ├── commit_files/    # Commit file list and per-file diffs
    ├── github/          # GitHub CLI queries for issues, PRs, and inbox
    └── process/         # Hook-isolated Git subprocess wrapper with timeouts
```

## Related Projects

| Project | Description |
|---------|-------------|
| [**Splattie**](https://github.com/affromero/splattie) | 3D Gaussian splat avatar pipeline, hosted editor, and portable `.splattie` bundle format |
| [**Flight Finder**](https://github.com/affromero/flight-finder) | Flight price evolution tracker with natural language search |
| [**PriceToken**](https://github.com/affromero/pricetoken) | Live LLM pricing API, npm/PyPI packages, and dashboard |
| [**kin3o**](https://github.com/affromero/kin3o) | AI powered Lottie animation generator CLI |

## License

[MIT](LICENSE)

## Dead-code checks

The `Dead code` workflow runs on pull requests, main-branch pushes, and weekly.
It uses the pinned [shared maintenance action](https://github.com/affromero/repo-maintenance)
to reject new findings, stale reviewed exceptions, and scanner failures. Reports
are attached to each workflow run. Dependabot updates the shared action.

Cargo dependency checks complement the compiler, Clippy, and behavioral tests.
Keep dead-code allowances scoped to individual retained contracts.
