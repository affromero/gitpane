# VS Code Extension

Back to [README](../README.md).

Gitpane for VS Code brings the terminal dashboard to the Explorer sidebar: repositories at the top, changes in the middle, and the commit graph below. Selecting a repository or worktree updates both lower sections, and clicking a file opens its native VS Code diff editor.

<p align="center">
  <img src="../assets/demo-vscode.gif" alt="Gitpane for VS Code demo showing stashes, worktrees, submodules, changes, and commit history" width="520">
</p>

Each section resizes and collapses independently. Hide **Changes** to show changed files inline under repositories. The `●` action opens a full commit graph in an editor tab while keeping repository selection in the sidebar.

The view follows VS Code's Git repository discovery across single- and multi-root workspaces, refreshes local status while visible, shows linked worktrees with task badges, and fetches remotes every 30 seconds on macOS and Linux (or on demand via **Gitpane: Fetch Workspace**).

Use **Gitpane: Worktree Details…** to show creation dates or estimated sizes for linked worktrees. Both start hidden. Run **Gitpane: Recalculate Worktree Disk Usage** to refresh sizes. [Worktree creation time and disk usage](worktree-details.md) explains what the estimate covers and how shared storage affects it.

## Install

Install from the [Visual Studio Marketplace](https://marketplace.visualstudio.com/items?itemName=affromero.gitpane-vscode) or via CLI:

```sh
code --install-extension affromero.gitpane-vscode
```

Requires VS Code 1.111+, Git, the built-in Git extension, and a trusted non-virtual workspace. For SSH, WSL, or dev containers, install a package matching the remote workspace host.

### Migrating from `gitpane.gitpane-explorer`

If you installed the earlier **Gitpane Explorer** (`gitpane.gitpane-explorer`, VSIX releases up to v0.18.2), uninstall it before installing `affromero.gitpane-vscode` (v0.18.3+ or Marketplace). Publisher changes do not auto-migrate. Existing `gitpane.*` settings and `config.toml` still apply; hidden repos, submodule pins, manually added repos, and remembered view choices must be re-selected once.

## Settings

Run **Gitpane: Open Settings**, click the cog icon in the Gitpane view, or search VS Code Settings for **Gitpane**:

| Setting | Default | Purpose |
|---------|---------|---------|
| `gitpane.language` | `en` | Choose English (`en`), Traditional Chinese (`zh-TW`) or `auto` to follow VS Code’s display language. [Language settings](translations.md) |
| `gitpane.sortOrder` | `remember` | Remember toolbar sort per workspace, or pin workspace, alphabetical, reverse, or dirty order |
| `gitpane.worktrees.defaultVisibility` | `native` | Inherit `expand_worktrees`, or start expanded or collapsed (per-repo choices take precedence) |
| `gitpane.worktrees.showCreationTime` | `false` | Show when each linked worktree was created |
| `gitpane.worktrees.showDiskUsage` | `false` | Show the estimated disk usage of each listed linked worktree |
| `gitpane.refreshInterval` | `5` | Seconds between visible status, file, and graph refreshes (1 to 300) |
| `gitpane.fetchInterval` | `30` | Seconds between automatic workspace fetches while visible on macOS/Linux (`0` disables) |
| `gitpane.showSessionLiveness` | `true` | Show live multiplexer/agent indicators while visible |
| `gitpane.githubInbox` | `native` | PR inbox (`F6` / toolbar) scope: `native`, `selected`, `local`, `global`, or `off` |
| `gitpane.graph.firstParent` | `false` | Start newly opened commit graphs in first-parent mode |
| `gitpane.graph.labelMaxLength` | `-1` | Inherit native label length, or set 0 to 120 characters (`0` shows an ellipsis) |
| `gitpane.backendPath` | empty | Use bundled backend, or set an absolute path to a compatible `gitpane` executable on the workspace host |
| `gitpane.sessionBackend` | `auto` | Auto-detect multiplexer, or pin `tmux`, `rex`, `orca`, `herdr-app`, `herdr-core`, `herdr`, `cmux`, `zellij`, `wezterm`, or `kitty` |
| `gitpane.rexFollowBlock` | Empty | Follow the focused terminal in this local Rex block's window while VS Code is unfocused |

View settings apply immediately; graph first-parent applies to the next opened graph. `backendPath` belongs in User or Remote settings, and `sessionBackend` is excluded from Settings Sync. Use **Gitpane: Choose Theme** to preview and save a theme; native `config.toml` theme, graph, worktree, and session settings also apply.

## Building a VSIX From Source

Requires Node.js 22+, npm, and Rust 1.95.0+:

```sh
node vscode-extension/scripts/package-vsix.js --target darwin-arm64 --out "$HOME/Downloads/gitpane-explorer.vsix"
code --install-extension "$HOME/Downloads/gitpane-explorer.vsix"
```

See [vscode-extension/README.md](../vscode-extension/README.md) for all packaging targets, feature notes, and limitations.
