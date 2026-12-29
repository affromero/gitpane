# Configuration and Workflows

Back to [README](../README.md).

## Config File Resolution

Gitpane resolves its TOML config in this order (first existing file wins):

1. `$GITPANE_CONFIG` (treated as the full file path; also the save target)
2. `$XDG_CONFIG_HOME/gitpane/config.toml` (when `$XDG_CONFIG_HOME` is set and absolute)
3. `~/.config/gitpane/config.toml` (XDG default on every platform)
4. Platform native path:

| Platform | Path |
|----------|------|
| Linux | `~/.config/gitpane/config.toml` |
| macOS | `~/Library/Application Support/gitpane/config.toml` |
| Windows | `%APPDATA%\gitpane\config\config.toml` |

If no file exists, Gitpane uses built-in defaults (`root_dirs = ["~/Code"]`, `scan_depth = 2`) and logs the resolved path at startup (`tracing` info level on stderr).

### Cross-pane repository sync

Running instances that share a config file sync repository additions and removals automatically. Visible panes refresh within about a second; sleeping panes catch up on wake. Each instance keeps its own selection and `--root`/`--cwd` override. Disable live sync with `[ui] sync_repos = false` or `gitpane --no-sync-repos` (opted-out panes keep their current view while running, while saves still write to the shared config). Use a separate `GITPANE_CONFIG` file for an independent persistent list.

### macOS open-file limits

On macOS, Gitpane raises its own soft open-file limit when filesystem watches need extra capacity, staying within the inherited hard limit up to 16,384. Repository discovery, repo roots, and Git metadata get watch slots before optional nested worktree directories. Local polling refreshes known repos even when a watch cannot be installed.

## Full `config.toml` Example

See [`examples/config.toml`](../examples/config.toml) for a fully annotated template.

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
refresh_cooldown_ms = 5000    # Min ms between watcher-triggered refreshes per repo
watch_worktree_dirs = false   # Opt in to nested worktree watches; polling catches changes
poll_local_secs = 5           # Local status poll interval
poll_fetch_secs = 30          # Remote fetch poll interval (updates ahead/behind)
discovery_cooldown_secs = 5   # Min seconds between automatic rescans on root dir changes
sleep_when_hidden = true      # Pause polling when hidden (probes visibility under tmux, Rex, herdr-app)
doze_after_secs = 120         # Input-idle seconds before Doze (tmux) or DeepSleep (no visibility probe)

[ui]
sync_repos = true             # Sync repo additions/removals across running panes
frame_rate = 10               # Terminal refresh rate (fps)
check_for_updates = true      # Check GitHub Releases on startup
update_position = "top-right" # "top-right" or "top-left"
expand_worktrees = true       # Show linked worktrees on startup (`w` toggles)
sort = "alphabetical"         # "alphabetical", "reverse", or "dirty" (`s` cycles)
show_liveness = true          # Show live multiplexer/agent indicators and Activity auto-follow
language = "en"               # "en", "zh-TW", or "auto" (terminal locale); `L` switches
show_worktree_created = false # Creation date under worktree rows (`D` toggles)
show_worktree_size = false    # Disk size under worktree rows (`z` toggles)

[graph]
branches = "all"              # "all", "local", "remote", or "none"
label_max_len = 24            # Max length for branch/tag labels
show_stats = true             # Show +N/-M diff stats per commit

[github]
enabled = true                # GitHub issues/PRs panel via `gh`
inbox = "selected"            # PR inbox (`F6`) scope: "selected", "local", "global", or "off"

[tasks]
enabled = true                # Activity & Tasks panel (`.beads/`, `TASKS.md`, GitHub, or custom)
provider = "auto"             # "auto" | "beads" | "markdown" | "github" | "custom" | "none"
# launch_command = 'claude "Work on {task_id}: {task_title}"'
# launch_placement = "new-tab"
# list_command = "my-tasks list --json"
# detail_command = "my-tasks show --json"
# claim_command = "my-tasks claim --json"

[session]
# backend = "auto"            # "tmux", "rex", "orca", "herdr-app", "herdr-core", "herdr",
                              # "cmux", "zellij", "wezterm", "kitty", or "none"
# emit_osc7501 = true         # Emit OSC 7501 status for git ops and unfocused errors

[t3]
enabled = false               # Show T3 Code threads for the selected repo (runs the `t3` command)
command = "t3"                # Command name or full path
poll_secs = 30                # Refresh interval (minimum 10)
timeout_secs = 20             # Limit per t3 call, 1 to 120 seconds
max_lookups = 8               # New or changed threads to locate per refresh, 1 to 64
project_roots = []            # T3 project folders, for threads that run outside a worktree

[open]
# Command run by `o` on the selected repo or worktree (`{path}` expands to its directory).
# Unset: opens a new split in the active multiplexer.
command = "cursor {path}"
```

## Opening a Repo or Worktree

Press `o` (or choose `Open` from the context menu) to open the selected repository or worktree in its directory.

- **Default (unset):** inside any supported multiplexer, `o` opens a new split or pane at the target directory. Outside a multiplexer, Gitpane prompts you to configure `[open] command`.
- **Custom command:** use `{path}` for the target directory:

```toml
[open]
command = "tmux new-window -c {path}"
# command = "cursor {path}"   # or code, zed, nvim wrapper
```

With the default `placement = "command"`, Gitpane splits the template on whitespace and runs it directly so `{path}` stays a single argument even with spaces (other template tokens cannot contain spaces). For shell quoting or pipes, use `placement = "inline"` (for example `command = 'code "{path}"'`) or a multiplexer placement.

| Goal | `[open] command` |
|------|------------------|
| Shell in the worktree (default in multiplexer) | *(unset)* |
| Start an AI agent in a new tmux window | `tmux new-window -c {path} claude` |
| Side-by-side tmux pane | `tmux split-window -h -c {path}` |
| Open in editor | `cursor {path}`, `code {path}`, `zed {path}` |

### Placement options

Set `[open] placement` (or `[review] placement`) to control where a plain command runs:

```toml
[open]
command = "lazygit"
placement = "split-right"                 # backend-neutral alias
# placement = "split-down"
# placement = "new-tab"
# placement = "new-workspace"
# placement = "ask"                       # interactive picker per launch
# placement = "inline"                    # suspend gitpane and run in current terminal
# placement = "split-window -h -t agents" # tmux-style target flags also work
```

Backend-neutral placements (`split-right`, `split-down`, `new-tab`, `new-workspace`) translate to each multiplexer's native split, tab, or workspace command and accept `-t <target>` where supported.

## Reviewing Changes (`v`) and External Viewers

Press `v` (or `Review changes` in the context menu) to diff the selected repository or worktree against its base branch in a new multiplexer tab/window (or inline outside a multiplexer).

By default it runs `git diff {base}...HEAD`, where `{base}` resolves to the preferred remote's `HEAD` (`origin` when present, else the repo's remote), falling back to `main`/`master`. Override with `[review]`:

```toml
[review]
command = "git diff {base}...HEAD | delta --side-by-side"
# base = "origin/develop"
# placement = "split-window -h"
```

The command runs via `sh -c` in the target directory so pipes work. `{base}` and `{path}` preserve literal argument values whether unquoted, single-quoted, or double-quoted; templates with placeholders reject nested shell substitutions, heredocs, and escaped placeholders. For complex shell logic, call a wrapper script (`review-script "{path}" "{base}"`) instead of passing placeholders to `eval` or `sh -c`.

Popular diff viewers:

| Tool | Notes |
|------|-------|
| [delta](https://github.com/dandavison/delta) | Side-by-side syntax-highlighted diffs with line numbers |
| [difftastic](https://github.com/Wilfred/difftastic) (`difft`) | Structural AST diff ignoring whitespace noise |
| [diffnav](https://github.com/dlvhdr/diffnav) | `delta` with a GitHub-style file tree |
| [hunk](https://github.com/modem-dev/hunk) | Review-first viewer for agentic workflows |
| [Leaf](https://github.com/DeepanshuMishraa/leaf) | Terminal diff/file viewer for images, SVGs, CSVs, PDFs, Markdown, and 3D meshes |

### Leaf and RexStage right-click actions

When `leaf` or `rexstage` is on `PATH`, Gitpane adds optional context-menu actions without replacing the built-in diff viewer:

- **Review in Leaf** on repos and worktrees (`leaf diff --base {base}`)
- **Preview in Leaf** on changed files (`leaf open`, or `leaf browser --webkit` for local HTML on macOS)
- **Diff image (RexStage)** on tracked modified image files (extracts `HEAD:<file>` and launches `rexstage diff`)

## Worktree Lifecycle and Base Comparisons

- **Create:** right-click a repo row and choose `New worktree…` (or `New worktree & open…`), enter a branch name, and press `Enter`. Gitpane runs `git worktree add <dir> -b <branch>` as a sibling `<repo>-<branch>` by default.
- **Remove:** select a worktree row and press `d` (or right-click `Remove worktree`). Git refuses removal if uncommitted changes exist.

```toml
[worktree]
dir = "~/worktrees"   # create new worktrees at <dir>/<repo>-<branch>
open_on_create = true # automatically launch [open] on creation
date_format = "%Y-%m-%d %H:%M"       # creation dates
date_format_short = "%y-%m-%d %H:%M" # creation dates in narrow lists
time_zone = "local"                  # or an IANA name such as "Asia/Taipei"
created_tolerance_secs = 60          # how far log and file times may differ
```

- **Created date and disk size:** off by default, switched with `D` and `z`. Sources, limits and the `[disk_usage]` settings are in [worktree-details.md](worktree-details.md).

### Worktree lag against default or custom base branch

On a linked worktree, `↓6 main` shows six commits missing from the remote default branch `main` (an arrow without a branch name tracks the branch's upstream). To compare a worktree branch against a different remote-tracking base, set local Git config:

```sh
git config --local branch.topic.gitpaneBase refs/remotes/origin/development
# remove:
git config --local --unset branch.topic.gitpaneBase
```

## Going to a Live Session (`G`)

Press `G` to focus a live multiplexer pane inside the selected repo or worktree (multiple panes open a picker). Multiplexers with native focus commands (`rex`, `orca`, `herdr-app`, `herdr`, `cmux`, `wezterm`, `kitty`) switch focus directly.

Under `tmux`, Gitpane detects your terminal and opens a new tab or window instead of running an in-place `tmux switch-client`:

| Terminal | Opens |
|----------|-------|
| WezTerm, kitty, GNOME Terminal, Konsole | New tab |
| Ghostty, Alacritty | New window |

For other terminals (such as Windows Terminal under WSL), set `[goto] command` (`{session}` expands to the tmux session name):

```toml
[goto]
command = "wezterm cli spawn -- tmux attach -t {session}"
```

## Theming

Gitpane ships two built-in themes: `default` and `muted` (softer 256-color palette for dark terminals).

```toml
theme = "muted"
```

Create a custom theme at `<config_dir>/gitpane/themes/<name>.toml` (omitted slots inherit from `default`):

```toml
# ~/.config/gitpane/themes/mine.toml
[repo_list]
stash = "Magenta"

[graph]
tag_label = "143"
lane_palette = ["Red", "#5fafd7", "Cyan", "67", "Magenta", "Yellow"]
```

Colors accept ratatui names (`"Yellow"`, `"LightMagenta"`), 8-bit indices (`"67"`), or 24-bit hex (`"#5fafd7"`). `file_list.submodule_path` also styles submodule names in the repository list.

- Inside Gitpane: press `t` to preview and save a theme.
- CLI override: `gitpane --theme muted` (run-local).
- List themes: `gitpane themes`.
