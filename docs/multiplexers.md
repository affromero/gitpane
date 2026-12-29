# Multiplexers

Back to [README](../README.md).

Gitpane auto-detects the active terminal or workspace multiplexer from the environment and verifies local CLI or socket reachability before selecting a backend. Pin a specific backend or disable integration with `[session] backend` in `config.toml` (or `gitpane.sessionBackend` in VS Code).

## Support Matrix

| Backend | Detection | Liveness and Agent Status | Open / Review / Focus |
|---------|-----------|---------------------------|-----------------------|
| `tmux` | `$TMUX` | Pane cwds (`◉`) | Splits, windows, `-t` targets, `[goto]` new tab/window, visibility probing |
| `rex` | `$REX_BLOCK` | Local blocks + OSC 7501 (`▲ ✕ ◐ ✓ ◉`) + live `rex events` stream | Splits (`--autostart=false`), new windows, `block focus`, visibility probing |
| `orca` | `$ORCA_TERMINAL_HANDLE` / `$ORCA_WORKTREE_ID` | Local terminals + `worktree ps` OSC 7501 (`▲ ✕ ◐ ✓ ◉`) | Tabs, same-cwd splits, `terminal switch` |
| `herdr-app` | `$HC_TERMINAL_ID` (displayed local) | Local desktop terminals via `hc get` (`◉`) | Right/down splits, tabs, `agent.focus`, visibility probing |
| `herdr-core` | `$HC_TERMINAL_ID` (headless/remote) | `hc ls` foreground cwds (`◉`) | Background runs in space/tab, prints `hc attach` hint |
| `herdr` | `$HERDR_ENV` / `$HERDR_PANE_ID` | `herdr pane list` (`◉`) | Right/down splits, tabs, `tab focus` |
| `cmux` | `$CMUX_SURFACE_ID` / `$CMUX_SOCKET_PATH` | Local surfaces + workspace status (`◉`) | Splits, tabs, `new-workspace`, surface focus |
| `zellij` | `$ZELLIJ` / `$ZELLIJ_SESSION_NAME` | Session/pane layout (`◉`) | Splits, tabs |
| `wezterm` | `$WEZTERM_PANE` | `wezterm cli list` (`◉`) | Splits, tabs, `activate-pane` |
| `kitty` | `$KITTY_LISTEN_ON` / `$KITTY_WINDOW_ID` | `kitten @ ls` (`◉`) | Splits, tabs, `focus-window` |

All local-desktop multiplexers (`rex`, `orca`, `herdr-app`, `cmux`, `zellij`, `wezterm`, `kitty`) filter out remote hosts and operate only on local panes.

You can display [T3 Code threads](activity-and-tasks.md#t3-code-threads) alongside sessions from any multiplexer.

## Rex (`rex`)

Verified with `rex 1.0.1` on macOS. Every CLI invocation passes `--autostart=false` so probing never starts a stopped server.

<p align="center">
  <img src="../assets/demo-rex.gif" alt="Gitpane running horizontally below a Rex 2x2 agent grid with live focus following, instant cd switching, and Activity progress detail" width="840">
</p>

- **Real-time event stream:** When `$REX_BLOCK` is set and liveness is enabled, Gitpane subscribes to `rex --autostart=false events -s <block-id> --json` on a background thread.
  - `session_view_changed` bursts coalesce into a single `rex session inspect` (~50ms) to update focused-pane state, Activity highlighting/dimming, and repo/worktree auto-follow.
  - `process_changed` updates the changed pane's working directory and foreground command in place (interactive shell `cd` applies immediately; short-lived non-shell foreground commands such as `git -C ../other` are held 250ms to prevent repo jumping).
  - `program_status_changed` triggers a leading- and trailing-edge throttled refresh (300ms).
  - `client_connected` / `client_disconnected` events are ignored to prevent feedback loops, and the watcher pauses while Gitpane is in `DeepSleep`.
- **Liveness and agent status:** Inspects local terminal blocks via `rex ls --json` and `rex session inspect`, reads foreground cwd via `block call process`, reads OSC 7501 status via `block call program_status`, and captures bounded terminal tails via `format`/`blob_read`.
- **Open / review / focus:** `o` splits right (`split --split=right`), `v` opens a new window (`window new`), and `G` focuses the chosen block (`block focus`). Shell commands run with `--shell=none -- sh -c` so user shell init files cannot alter arguments.
- **Visibility probing:** With `[watch] sleep_when_hidden = true`, Gitpane checks whether its block is in the active window of an attached Rex client and sleeps when hidden.

## Orca (`orca`)

Verified with `orca 1.4.301` on macOS. Always passes `--environment local` and ignores remote or WSL terminals.

- **Liveness and agent status:** Merges `orca terminal list --json` with `orca worktree ps --json` so both active terminals and OSC 7501 agent status (`working`, `blocked`, `done`) appear per repo and worktree.
- **Open / review / focus:** `o` and `v` open new Orca tabs (`orca terminal create --worktree path:<dir>`), and `G` switches terminals (`orca terminal switch`). Because `orca terminal split` has no `--cwd` flag, splits only run when the target directory matches the current pane; otherwise Gitpane instructs you to use `new-tab`.

## Herdr

Gitpane supports the official desktop client (`herdr-app`), headless Herdr Core (`herdr-core`), and the legacy Herdr CLI (`herdr`).

### Official desktop (`herdr-app` and `hc`)

Verified with `herdr-app 0.1.11` and `hc 0.1.16` on Linux. Requires both `herdr-app` and `hc` on `PATH` inside a displayed local desktop terminal (`$HC_TERMINAL_ID`).

- Hidden core workers and remote terminals fall through to `herdr-core`, `tmux`, or legacy `herdr`. Desktop splits, tabs, liveness, and focus stay local to the desktop machine.
- Once verified, Gitpane pins its calling pane identity and rejects missing or changed source panes instead of guessing a target.
- `o` splits right, `v` opens a new tab in the calling space, `split-window -t <pane-id>` targets a pane, `new-window -t <space|tab|pane>` targets a space, and `ask` picks a new tab or split.
- `G` focuses a terminal with `herdr-app do agent.focus`. Use the `Menu` key when the desktop client intercepts right-click.
- When nested inside `tmux`, detection walks a bounded process-ancestor chain via `ps` so inner tmux sessions keep the `tmux` backend (set `gitpane.sessionBackend = "tmux"` in VS Code if the host blocks `ps`).

### Herdr Core (`hc`)

Verified with `hc 0.1.22` and `herdr-app 0.1.17` on Linux. Selected when `$HC_TERMINAL_ID` belongs to a remote, headless, or non-desktop terminal (needs `hc` on `PATH`).

- Reads `herdr.space` and `herdr.tab` from the calling terminal after confirming via `hc get` that it is still live.
- `o` and `v` launch via `hc run --bg --outlive-parent` in the calling tab. `new-window` opens a tab in the same space; directional or `-t` `split-window` flags return an error rather than approximating geometry. Failed create replies are reported as unknown outcomes to verify with `hc ls` rather than retried.
- `◉` marks live terminals reported by `hc ls`; `G` prints the `hc attach <terminal>` command instead of replacing the current terminal.

### Legacy CLI (`herdr`)

Tested against `herdr 0.8.2` (`$HERDR_ENV` / `$HERDR_PANE_ID`).

- `o` splits right, `v` and `new-window` open a new tab, and `G` calls `herdr tab focus`.
- Enable `[herdr] forward_right_click = true` to route right-click into Gitpane (`herdr pane input --current --right-click pane`; intentionally left enabled on exit because `herdr` cannot query prior state). Otherwise press `Menu`.
- Nested `tmux` + legacy `herdr` disambiguates via tmux pane ancestry on Linux: `herdr` inside `tmux` selects `herdr`; `tmux` inside `herdr` selects `tmux` while still forwarding right-click through the outer `herdr` pane.
