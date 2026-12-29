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

## T3 Code Threads

Gitpane can show [T3 Code](https://github.com/pingdotgg/t3code) threads in
terminal Activity with or without a multiplexer. Install the `t3` CLI, start
T3 Code and enable the integration in `config.toml`.

```toml
[t3]
enabled = true
# Set this only when the T3 project folder is your main Git checkout.
project_roots = ["~/Code/demo-web"]
```

Keep `show_liveness = true` under `[ui]` for T3 polling, row markers and
Activity cards. The panel also needs `enabled = true` under `[tasks]`. Both
settings default to true. Press `T` to open the panel if it is closed.

Gitpane checks for threads when you select a repository, when you press
`r` and every 30 seconds by default. Automatic refresh pauses while Gitpane
is hidden or dozing.

| T3 Code reports | Gitpane shows |
|-----------------|---------------|
| A question or approval waiting for you | `▲` blocked |
| `running`, `preparing`, `starting`, `queued`, or `waiting` on background work | `◐` working |
| `failed` | `✕` error |
| `idle`, `completed`, `interrupted`, `cancelled`, `rolled_back` | `◉` idle with the last result on the card |
| Any other status | Card tagged `unknown`, no row glyph |

### Identifying a thread

Each card shows the provider, state, branch, thread title and project ID.

```text
◐ T3 Code · codex [working] · feature/search
  Thread: Improve search results · project #5e6f7a8b (name unknown)
  Now:  running
```

- A rename appears at the next refresh. Threads with identical titles or
  missing names show a short ID. For IDs with a shared project prefix,
  Gitpane uses the thread-specific part.
- Scroll right for more text. Press `Enter` to see the title (up to 200
  characters), full IDs and folder. Press `y` to copy the title. A grouped
  card lists the individual threads in its details.
- The CLI provides a project ID. Gitpane shows `name unknown` for the project
  because a folder can have a different name.
- Gitpane omits settled threads, snoozed idle threads and stale copies of
  threads moved to another machine.

### Matching threads to checkouts

For a thread in a linked worktree, Gitpane finds the Git checkout containing
the folder T3 reports. Only the selected repository and its known worktrees
can receive markers. If T3 lists a second repository in the same project,
its threads stay off the current cards and rows.

For a thread in the project folder, T3 omits the path. Gitpane groups these
threads on a card and leaves rows unmarked until it can verify a folder.
If you opened the main checkout as a T3 project, list its exact path in
`project_roots`. Gitpane checks that T3 associates that folder with the
project and its parent with a different project or none. If the project
spans several repositories, a checkout inside it cannot pass this check.
Those threads stay on the project card.

Gitpane looks up at most eight new or changed thread locations per refresh
by default. It prioritizes waiting approvals and rotates through outstanding
lookups. Deleted folders, failed lookups and locations beyond this limit
appear on an unknown-location card. Selecting a different repository cancels
pending lookups and clears the previous markers. Gitpane keeps lookup results
for up to eight repositories in memory.

### Loading and errors

The first answer can take several seconds. `Loading threads…` means the list
is pending. A `loading` card shows counts while Gitpane checks locations.
Later refreshes keep the previous answer visible. A successful query with
no active threads leaves no T3 card. An `unknown` card explains a failed
query and does not open the panel automatically.

| Message | What to do |
|---------|------------|
| `t3 command not found. Set [t3] command` | Install the T3 command-line tool or set its full path |
| `T3 Code is not running` | Start T3 Code |
| `t3 did not answer in time` | Raise `timeout_secs` |
| `t3 thread command failed` | Run `t3 thread list --project <repo> --json` to see the error |
| `t3 listed more thread data than gitpane reads (1 MiB)` | The response is too large. T3 lists settled threads too. |
| `t3 returned output gitpane does not understand` | The installed T3 version uses a different format |

### Privacy and limits

Gitpane runs `t3 thread list` and `t3 thread show --messages 0`. It requests
metadata only. Thread titles can contain words from the first message.
Gitpane keeps them in memory for display and excludes them from logs. The CLI
handles authentication. An interrupted CLI request may leave a session until
the server expires it.

A T3 card has no terminal pane to focus with `G` or to show live output.
This integration is available in the terminal. See
[configuration](configuration.md) for the command path, polling period,
timeout and lookup limit.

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
