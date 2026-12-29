<div align="center">
  <img src="vscode-extension/media/gitpane.png" alt="Gitpane logo" width="160" height="160">
  <h1>gitpane</h1>
  <p align="center">
    <strong>Multi-repo Git workspace dashboard for the terminal and VS Code</strong>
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

Monitor **all your repositories, worktrees, and live coding agents at a glance**. Inspect branches, diffs, commit history, GitHub PRs, and live agent progress from the terminal or VS Code's Explorer.

<p align="center">
  <img src="assets/demo.gif" alt="Gitpane terminal demo showing multi-repo status, worktrees, submodules, OSC 7501 agent status, live Rex focus and cd tracking, Activity progress detail, split diffs, commit drill-down, and the built-in legend" width="880">
</p>

Terminal demo recorded with sample repositories (`atlas-api`, `meadow-web`, `shared-ui`).

## Install

```bash
cargo install gitpane
```

Runs on **Linux, macOS, and Windows**.

- **Prebuilt binary (no Rust required):**
  ```bash
  curl -fsSL https://raw.githubusercontent.com/affromero/gitpane/main/install.sh | sh
  ```
  Installs to `/usr/local/bin` (override with `GITPANE_INSTALL_DIR`). Also works with `cargo binstall gitpane`, manual downloads from [GitHub Releases](https://github.com/affromero/gitpane/releases/latest), or NetBSD [pkgsrc](https://pkgsrc.se/devel/gitpane) (`pkgin install gitpane`).
- **From source (Rust 1.95.0+, edition 2024):**
  ```bash
  git clone https://github.com/affromero/gitpane.git
  cd gitpane
  cargo build --release --bin gitpane
  install -m 0755 target/release/gitpane ~/.local/bin/gitpane
  ```
  Local Git checkouts append the short commit hash to the version (for example `v0.23.0+42ae9f7`).
- **Self-update:**
  ```bash
  gitpane update                # download, verify SHA-256, and replace binary
  gitpane update --check        # check for a newer release
  gitpane update --from-source  # rebuild with cargo install --locked
  ```

### Run

```bash
gitpane                     # scan ~/Code by default
gitpane --root ~/projects   # scan a specific directory (run-local)
gitpane --cwd               # scan the current directory (run-local)
gitpane diagnostic          # print config, watcher, and workspace diagnostics
```

`--root` and `--cwd` override `root_dirs` for the current run only and never modify `config.toml`.

## Highlights

- **Multi-repo workspace overview:** Dirty state (`*`), branch (dimmed on default branch), ahead/behind arrows (`↑↓`), default/base lag (`↓6 main`), worktrees (`⎇`), submodules (`◈`, `⇡`), stashes (`$`), and file counts across `~/Code` or custom roots.
- **Live agent activity and real-time Rex events:** Tracks live panes across tmux, Rex, Orca, Herdr, cmux, Zellij, WezTerm, and Kitty with semantic OSC 7501 glyphs (`▲` blocked, `✕` error, `◐` working, `✓` done). Under Rex, a real-time `rex events` stream follows pane focus and `cd` changes in milliseconds, highlights the focused agent while dimming other cards, and lets you jump to any repo needing attention with `A`. Opt in to [T3 Code threads](docs/activity-and-tasks.md#t3-code-threads) with `[t3] enabled = true`.
- **5-pane Activity, Tasks, and GitHub layout:** Independently toggle **GitHub** (`=`) and **Activity & Tasks** (`T`) alongside Repos, Changes, and Git Graph. View each agent's goal, live output lines, and ASCII progress diagram (`✓ done ─▶ ◐ current ─▶ ○ next`), scroll the Activity viewport with the mouse wheel without moving selection, and claim tasks from **Beads** (`.beads/`), **Markdown** (`TASKS.md`), **GitHub Issues**, or a **Custom JSON** provider into bound worktrees with `w`.
- **Inline diffs, commit drill-down, and external viewers:** Side-by-side working-tree diffs, read-only stash previews, commit file drill-down with clickable/draggable scrollbars and `seen/total` counters, inline commit box (`c`), and optional right-click actions for **Leaf** and **RexStage** when installed.
- **Full mouse, hover, and clipboard support:** Hover any repo-list symbol for a full-width bottom-bar explanation, press `?` for a scrollable legend, drag visible text to copy to the clipboard, right-click (or press `Menu`) for git operations, and drag panel borders to resize.
- **Launchpad and worktree lifecycle:** Press `o` to open any repo or worktree in a multiplexer split, tab, or editor, `v` to review changes against its base branch, `G` to focus a live session, or add custom `[[keybindings]]`.

## Live Rex Workspace Integration

When running inside [Rex](https://www.superlogical.com/rex), Gitpane can sit horizontally across the full width beneath a 2x2 agent grid (or beside your shells). Switching panes or running `cd` updates Repositories, Changes, Activity & Tasks, and Git Graph in milliseconds via `rex events`, highlighting the active agent while dimming other cards.

<p align="center">
  <img src="assets/demo-rex.gif" alt="Gitpane running horizontally below a Rex 2x2 agent grid with live focus following, instant cd switching, Activity card delimiters, split diffs, attention jump, and the built-in legend" width="880">
</p>

See [docs/multiplexers.md](docs/multiplexers.md#rex-rex) and [docs/activity-and-tasks.md](docs/activity-and-tasks.md) for the event stream and Activity panel details.

## VS Code Extension

Gitpane for VS Code brings the terminal layout (repositories, changes, worktrees, submodules, stashes, PR inbox, and commit graph) into the Explorer sidebar.

<p align="center">
  <img src="assets/demo-vscode.gif" alt="Gitpane for VS Code demo showing stashes, worktrees, submodules, changes, and commit history" width="520">
</p>

```bash
code --install-extension affromero.gitpane-vscode
```

Also available on the [Visual Studio Marketplace](https://marketplace.visualstudio.com/items?itemName=affromero.gitpane-vscode). See [docs/vscode.md](docs/vscode.md) and [vscode-extension/README.md](vscode-extension/README.md) for settings, migration notes, and VSIX builds.

## Documentation

| Guide | Covers |
|-------|--------|
| [Keybindings & Navigation](docs/keybindings.md) | Global keys, per-panel controls, mouse/hover/text selection, stash preview, commit box, and custom `[[keybindings]]` |
| [Activity, Agents & Tasks](docs/activity-and-tasks.md) | 5-pane Activity & Tasks panel, real-time Rex focus/`cd` follow, OSC 7501 status, attention jump (`A`), T3 Code threads, task providers, and worktree launchpad |
| [Worktree Details](docs/worktree-details.md) | Creation dates, disk usage, limits and settings for linked worktrees |
| [Configuration & Workflows](docs/configuration.md) | Config file lookup, `config.toml` reference, `[open]`, `[review]`, Leaf/RexStage actions, worktree creation, `[goto]`, and theming |
| [Interface Languages](docs/translations.md) | Choosing English or Traditional Chinese, what stays in English, and adding a language |
| [Multiplexers](docs/multiplexers.md) | Support matrix (`tmux`, `rex`, `orca`, `herdr-app`, `herdr-core`, `herdr`, `cmux`, `zellij`, `wezterm`, `kitty`), Rex events, visibility probing, and nested sessions |
| [VS Code Extension](docs/vscode.md) | Marketplace install, migration from `gitpane.gitpane-explorer`, settings reference, and building VSIX packages |
| [Troubleshooting](docs/troubleshooting.md) | `gitpane diagnostic`, missing repositories checklist, `scan_depth`, symlinks, worktree `.git` files, and debug logging |
| [Development & Benchmarks](docs/development.md) | `just` commands, CI/no-Git tests, pre-commit hooks, runtime benchmarks, dead-code workflow, and source tree layout |

## Screenshots

<details>
<summary>Three-panel overview, split diff view, and commit detail drill-down</summary>

#### Three-panel overview
<img src="assets/screenshot-main.png" alt="Three panel overview" width="800">

#### Split diff view
<img src="assets/screenshot-diff.png" alt="Split diff view" width="800">

#### Commit detail drill-down
<img src="assets/screenshot-commit.png" alt="Commit detail drill down" width="800">

</details>

## Architecture

```mermaid
flowchart TD
    subgraph rt["tokio runtime"]
        tui["Event loop & power probe (tui.rs)"]
        watcher["notify watcher (watcher/)"]
        app["Action dispatch & workflow (app/)"]
        git["gix via spawn_blocking (git/: status, graph, diffs, github)"]
        tasks["TaskProvider layer (tasks/: Beads, Markdown, GitHub, Custom)"]
        session["Multiplexer registry & Rex event stream (session/)"]
        subgraph comps["Components"]
            repolist["RepoList (+ hover hints)"]
            filelist["FileList (split diff)"]
            gitgraph["GitGraph (drill down)"]
            fourth["GithubPanel & TasksPanel"]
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
    app <-->|events, launch, focus, liveness, visibility| session
    comps -->|draw| ui
    vscode <-->|stdio JSON-RPC| bridge
    bridge <--> git
    bridge <--> tasks
    bridge <--> session
```

- **[ratatui](https://github.com/ratatui/ratatui)** + **[crossterm](https://github.com/crossterm-rs/crossterm)**: TUI rendering with mouse selection, hover hints, scrollbars, and horizontal status-bar panning.
- **[gix](https://github.com/GitoxideLabs/gitoxide)** (gitoxide): Branch, status, ahead/behind, graph, and commit diffs in pure Rust (SHA-1 and SHA-256), falling back to trusted `git` CLI for reftable, sparse index, or `core.fsmonitor`.
- **[notify](https://github.com/notify-rs/notify)** + **[tokio](https://github.com/tokio-rs/tokio)**: Debounced filesystem watching and off-thread `spawn_blocking` queries so input stays responsive.
- **Shared core + bridge**: The VS Code extension reuses `git/`, `tasks/`, and `session/` over stdio JSON-RPC (`bridge/`).

See [docs/development.md](docs/development.md) for the full project layout, test workflow, and runtime benchmark runner.

## Related Projects

| Project | Description |
|---------|-------------|
| [**Splattie**](https://github.com/affromero/splattie) | 3D Gaussian splat avatar pipeline, hosted editor, and portable `.splattie` bundle format |
| [**Flight Finder**](https://github.com/affromero/flight-finder) | Flight price evolution tracker with natural language search |
| [**PriceToken**](https://github.com/affromero/pricetoken) | Live LLM pricing API, npm/PyPI packages, and dashboard |
| [**kin3o**](https://github.com/affromero/kin3o) | AI-powered Lottie animation generator CLI |

## License

[MIT](LICENSE)
