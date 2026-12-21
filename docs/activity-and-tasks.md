# Activity, Live Agents, and Tasks

Back to [README](../README.md).

In VS Code, [Activity and Tasks](../vscode-extension/README.md#activity-and-tasks)
appear between Changes and Git Graph. The Explorer uses the same task providers
and progress parser. Set `gitpane.rexFollowBlock` to enable Rex focus following.

Gitpane's **Activity & Tasks** panel (`T`) runs independently alongside the GitHub panel (`=`) for up to 5 panes (`Repos`, `Changes`, `GitHub`, `Activity & Tasks`, `Git Graph`) in both horizontal and vertical layouts. It opens automatically when the selected repository has live multiplexer panes or a local task store (`.beads/` or `TASKS.md`), with zero task-subprocess cost on repos without a store. When both live activities and repository tasks are present, the panel splits vertically into independently scrollable **Activity** (~55%) and **Tasks** (~45%) sub-panes so tasks stay visible alongside stacked agent cards. Opt out with `[tasks] enabled = false`.

## Live Agent Activity

For every live terminal or coding agent running inside the selected repository or its linked worktrees, the Activity section displays:

- **Status header:** OSC 7501 state glyph, app or foreground command, status tag (`working`, `blocked: permission`, `done`, `error`), and branch or worktree label.
- **Goal:** Bound worktree task title or OSC 7501 status message.
- **Now:** 1 to 2 live lines of current output captured from Rex (`format` / `blob_read`) or tmux (`capture-pane`).
- **Progress flow:** Compact inline ASCII progress bar (`✓ done ─▶ ◐ current ─▶ ○ next`) parsed from live terminal checklist steps or repository tasks.

Press `Enter` on an activity card to open the full vertical ASCII progress diagram and recent output tail. Press `G` to jump straight to that pane.

### Focus following, dimming, and viewport scroll

- **Active pane tracking:** When multiple agents run side by side (for example, a 2x2 agent grid in Rex), the focused pane's Activity card highlights automatically while unselected activity cards dim so the active agent stands out immediately.
- **Repo and worktree auto-follow:** Switching focus to another pane or running `cd` into another repository or linked worktree automatically switches Gitpane's Repositories, Changes, Activity, and Git Graph panels to match. Focus following pauses while Gitpane itself is focused or while any modal dialog or search input is open.
- **Real-time Rex events:** Inside Rex, Gitpane subscribes to `rex --autostart=false events -s <block-id> --json` on a background thread. Pane focus switches (`session_view_changed`) run a single `rex session inspect` (~50ms), interactive-shell `cd` transitions (`process_changed`) apply immediately, transient non-shell foreground commands (`git -C ../other status`) are held briefly so they do not bounce repos, and OSC 7501 status updates (`program_status_changed`) trigger throttled refreshes. Event updates reconcile with periodic `PollLocal` snapshots so stale polls cannot revert newer events, and the watcher pauses during `DeepSleep`.
- **Viewport-only mouse scrolling:** Scrolling the mouse wheel inside the Activity list moves only the viewport without changing the selected card. Keyboard navigation (`j`/`k`), clicking a card, or a Rex focus change re-engages auto-scroll to keep the selected card visible.

## Agent Status Indicators and Attention Jump

Multiplexers that expose structured OSC 7501 status (Rex and Orca) upgrade the generic `◉` live marker to a priority-ordered semantic glyph:

| Glyph | State | Meaning |
|-------|-------|---------|
| `▲` | Blocked | Waiting on user approval or input |
| `✕` | Error | Agent or command reported an error |
| `◐` | Working | Actively running |
| `✓` | Done | Finished and ready for review |
| `◉` | Active | Live shell or process without structured status |

When multiple panes point into the same repository or worktree, the highest-priority state wins (`▲` > `✕` > `◐` > `✓` > `◉`).

Press `A` to jump directly to the next repository or worktree needing attention (`▲`, `✕`, `✓`, or a worktree whose bound task is closed), automatically expanding collapsed worktrees when needed.

Gitpane also emits OSC 7501 status sequences by default (`working` during Git operations, `error` on unfocused failures, `idle` once finished or refocused) so Rex or Orca can show Gitpane's own status. Opt out with `[session] emit_osc7501 = false`.

## Pluggable Task Providers

Configure `[tasks] provider` in `config.toml` (default `"auto"`):

| Provider | Store / CLI | Auto-detected | Claim (`w`) |
|----------|-------------|---------------|-------------|
| `beads` | `.beads/` via `bd` | Yes (1st in `auto`) | `bd update <id> --claim` |
| `markdown` | `TASKS.md` or `.tasks/TASKS.md` (zero dependencies) | Yes (2nd in `auto`) | Updates `- [ ]` to `- [~]` atomically |
| `github` | GitHub Issues via `gh` | No (explicit opt-in) | `gh issue edit <n> --add-assignee @me` |
| `custom` | User JSON commands (`list_command`, `detail_command`, `claim_command`) | No (explicit opt-in) | Runs `claim_command` with `GITPANE_TASK_ID` |

Each task row shows readiness (`●` ready, `◐` in progress, `⊘` blocked, `✓` closed, `◌` deferred), priority (`P0` to `P4`), ID, title, active blockers, and a `⎇` marker when a linked worktree is already bound to that task.

### Worktree task bindings

Worktrees bind to tasks via local Git config (`branch.<name>.gitpaneTask`, read in-process via `gix` with automatic read fallback to legacy `branch.<name>.gitpaneBead` and whole-token branch-name matching). Bound worktrees display compact task badges (`◐ bd-a1b2`, `✓ T-1`) in both the TUI and VS Code Explorer. When a bound task closes, `A` surfaces that worktree so you can review (`v`), push (`P`), and remove (`d`) it.

### Task launchpad (`w`) and parallel placement

Pressing `w` on a task claims it, creates worktree `<id>-<slug>` (or jumps to its existing bound worktree without duplicating it), writes `branch.<name>.gitpaneTask`, and launches `[tasks] launch_command` (falling back to `[open]`) with `{path}`, `{task_id}`, and `{task_title}`.

By default, `w` opens a split beside Gitpane (or inherits `[open] placement`). When running 3 or more parallel worktrees in Rex or tmux, set `launch_placement = "new-tab"` so each worktree gets its own tab, or `launch_placement = "ask"` to pick per task:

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

### Markdown (`TASKS.md`) format

Top-level GFM checkboxes (`- [ ]` ready/open, `- [~]` or `- [/]` in progress, `- [-]` deferred, `- [x]` closed) support optional IDs (`[T-1]`, `` `T-1` ``, `**T-1**`, or `T-1:`), priorities (`P0` to `P4`), dependency tags (`(blocked_by: T-1, T-2)`), and indented body lines shown in the detail pane.

### Custom JSON provider

For Linear, Jira, Taskwarrior, Shortcut, Plane, or internal scripts, set `provider = "custom"` with `list_command` (and optional `detail_command` / `claim_command`). Gitpane passes `GITPANE_TASK_FILTER` (`active` | `ready` | `all` | `closed`), `GITPANE_TASK_ID`, and `GITPANE_REPO_PATH` as environment variables rather than interpolating them into shell text, and reads a JSON array (or `{"items": [...]}`) of objects containing `id`, `title`, and optional `status`, `readiness`, `priority`, `blocked_by`, `assignee`, and `updated_at`.
