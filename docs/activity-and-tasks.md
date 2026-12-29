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

Gitpane can show [T3 Code](https://github.com/pingdotgg/t3code) threads next to your terminal sessions. This works with any multiplexer or without one. To enable it, install the `t3` CLI, start T3 Code and add the following to your config.

```toml
[t3]
enabled = true
# Needed only for threads that run in the project folder instead of a worktree:
project_roots = ["~/Code/demo-web"]
```

Gitpane refreshes the **selected** repository only: when you select it, every `poll_secs`, and when you press `r`. Automatic refresh pauses while Gitpane is hidden or dozing, like all local polling, so the last state stays on screen until you return. It also needs `[ui] show_liveness` and, for the cards, `[tasks] enabled` (both on by default). Each thread gets an Activity card, and its repository or worktree row gets the usual status glyph.

| T3 Code reports | Gitpane shows |
|-----------------|---------------|
| A question or approval waiting for you | `▲` blocked |
| `running`, `preparing`, `starting`, `queued`, or `waiting` on background work | `◐` working |
| `failed` | `✕` error |
| `idle`, `completed`, `interrupted`, `cancelled`, `rolled_back` | `◉` idle with the last result on the card |
| Any other status | Card tagged `unknown`, no row glyph |

### Which thread a card is about

The first line of a card keeps the source (`T3 Code` and the agent), the state, and the branch, like the cards of other sources. The second line shows the thread's name from the T3 sidebar and its project:

```text
◐ T3 Code · claudeAgent [working] · fix/login-tests
  Thread: 修正登入測試 · project #5e6f7a8b (name unknown)
  Now:  running
```

- The name, state, and ids come from the same T3 record. The folder decides only which checkout a card belongs to, so several threads in one worktree keep their own names.
- A renamed thread shows its new name after the next refresh.
- Threads with the same name also show the start of their id, such as `Fix tests #1a2b3c4d`. A thread without a name shows `(name unknown)` and its id.
- A name wider than the panel is shortened with `…`. Scroll right to see a project that does not fit. Press `Enter` for the whole name (up to 200 characters), the full thread and project ids, and the folder. `y` copies the name.
- A card that covers several threads lists their names in the detail view.
- **Project names are not available.** T3's read-only commands report a project's id but not its name, so Gitpane shows `name unknown` with the id. It does not guess from the folder: T3 projects can be renamed, and several can have the same name.

Settled threads, snoozed idle threads, and threads that moved to another machine are left out.

### How a thread is matched to a checkout

- **Worktree threads:** T3 reports the folder. Gitpane marks the Git checkout that contains it, and only that one.
- **Project-folder threads:** T3 reports that the thread uses the project folder, but not where that folder is. Gitpane shows one card with the thread counts and leaves the rows unmarked. To place these threads, list the folder in `project_roots`. It must be the main checkout of the selected repository, not a linked worktree, and Gitpane checks with T3 that it belongs to the project while its parent folder does not. List only the project's own folder: T3 also matches folders that a project merely tracks, and Gitpane cannot tell those apart.
- **Everything else:** a deleted folder, a failed lookup, or a thread beyond `max_lookups` is counted on a card with an unknown location. The next refresh starts with the threads that have waited longest.

### No threads or unknown

The first answer for a repository takes several seconds, and longer on a busy machine, because Gitpane runs one `t3` command per thread. The Activity section shows the progress when the panel is open (`T`):

1. `Loading threads…` until T3 has listed the threads. This also covers waiting for the refresh of the previously selected repository.
2. A `loading` card with the thread counts while Gitpane finds out where they run. They are not on any row yet. Threads whose location is already known show normally.
3. The final cards. No T3 card now means T3 answered and has no current thread for this repository.

Later refreshes keep the last answer on screen until the new one is complete. When Gitpane cannot tell, a T3 card tagged `unknown` gives the reason. An unknown result does not open the panel by itself, so press `T` if it is closed:

| Message | What to do |
|---------|------------|
| `t3 command not found. Set [t3] command` | Install the T3 command-line tool or set its full path |
| `T3 Code is not running` | Start T3 Code |
| `t3 did not answer in time` | Raise `timeout_secs` |
| `t3 thread command failed` | Run `t3 thread list --project <repo> --json` to see the error |
| `t3 listed more thread data than gitpane reads (1 MiB)` | The response is too large. T3 lists settled threads too. |
| `t3 returned output gitpane does not understand` | The installed T3 version uses a different format |

### Privacy and limits

- Gitpane runs only `t3 thread list` and `t3 thread show --messages 0`. It does not request messages, open T3's database or credentials, or keep error text. Thread names are kept in memory for display only, never saved or logged. T3 may derive a name from your first message, so a name can reveal what a thread is about.
- The `t3` command signs in to the local T3 server for each call and removes that session afterwards. A call stopped by `timeout_secs` may leave its session until T3 expires it.
- T3 threads have no pane, so `G` cannot jump to them and there is no live output.
- Subagent threads and threads on other machines are not listed.
- Selecting another repository stops pending lookups and clears the previous markers. Gitpane remembers lookup results for up to eight repositories during the session.
- This integration is available in the terminal. The VS Code extension does not show T3 threads.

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
