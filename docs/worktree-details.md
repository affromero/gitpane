# Worktree creation time and disk usage

gitpane can show, for every linked worktree, when it was created and how much
disk space it takes. Both are off by default and are switched independently.

## Showing them

| Terminal UI | Effect |
|---|---|
| `D` | Show or hide the creation date |
| `z` | Show or hide the disk size |
| `i` | Details popup for the selected worktree |
| `Z` | Measure again (a repository row measures all its worktrees) |
| Right-click a row | The same switches as checkboxes, plus details and measuring for a worktree row |

The switches are saved as `[ui] show_worktree_created` and
`show_worktree_size`. A switch changes the view only after it has been saved.
Press `i` to check the age, local changes, commits ahead or behind, submodule
warnings, linked task and active sessions when available. A blank status line
does not guarantee that a worktree is safe to remove. Review the checkout
before deleting it.

In VS Code, hover over the creation date to see the age and the source of the
timestamp. See [VS Code settings](vscode.md) for the two switches.

## Creation time

Git stores no creation time for a worktree. gitpane derives one and says how far
it can be trusted:

| Shown | Meaning | Source |
|---|---|---|
| `created 2026-03-04 10:15` | Recorded by Git | The first entry of the worktree's own `HEAD` reflog, when it has the shape `git worktree add` writes and agrees with the file time below |
| `≈2026-03-04 10:15` | Estimate | Modification time of `.git/worktrees/<name>/commondir`, which Git writes once when adding the worktree |
| `created uncertain` | Sources disagree | The oldest log entry is older than that file, so neither is presented as the answer; the popup lists both |
| `created unknown` | No usable source | The time of `commondir` is missing or invalid (for example in the future); the log alone is not enough |

Commit times are never used: a worktree can be added for a commit of any age.

The popup also shows **Folder created**, the birth time of the working
directory. It dates the folder, not the worktree (moving or copying a worktree
can give it a new folder), and is unknown where the platform or file system does
not report it.

Limits to keep in mind:

- Git expires old reflog entries (by default after 30 to 90 days, depending on
  reachability and Git version). Older worktrees then show an estimate.
- There is no reflog with `git worktree add --orphan` or
  `core.logAllRefUpdates=false`.
- Copying or restoring a repository without preserving file times makes the
  estimate later than the real creation. `touch` can change it too.
- A recorded time is what the clock said on the machine that added the worktree.

In the terminal UI, times are written with `[worktree] date_format` and, in
narrow lists, `date_format_short`
([strftime](https://docs.rs/jiff/latest/jiff/fmt/strtime/index.html)
directives), in `time_zone`: `"local"` follows the system (UTC if the system
zone cannot be found), or name an IANA zone such as `"Asia/Taipei"`. The popup
adds the UTC offset. The VS Code extension uses the viewer's locale and time
zone instead.

## Disk usage

What is measured, per worktree:

- Every file in the worktree directory, including untracked and ignored ones
  (build output, dependencies).
- Separately, the worktree's private Git data (`.git/worktrees/<name>`).

What is not:

- Shared Git data (objects, refs, packs) of the repository.
- Targets of symbolic links.
- Other volumes mounted inside the worktree.
- Other checkouts of the same repository inside it, such as a nested worktree.
  They are listed. Independent clones and submodule checkouts are counted.
- Files hard-linked to names outside the worktree. They are reported on their
  own, because removing the worktree does not free them.

The number is what the worktree occupies, **not what removing it will free**.
Copy-on-write clones and compression can make the space actually freed much
smaller.

On Linux and macOS the number is allocated blocks and labelled `disk`. Windows
does not report allocation here, so it is the sum of file lengths and labelled
`files`; hard links are not detected there.

| Shown | Meaning |
|---|---|
| `disk 1.2 GiB` | Complete measurement |
| `disk 1.2 GiB partial` | Something could not be read, changed during the scan, or a limit was reached; the popup says what |
| `disk measuring…`, `disk waiting…` | In progress or queued |
| `disk not responding` | Past the time budget inside a file system call, such as a stalled network mount |
| `disk unavailable` | Missing, unreadable or replaced during the scan |
| `disk not measured` | Automatic measuring is off, or the worktree is being removed |

A finished result is kept, also across a rescan, until the worktree disappears
or is re-created. A removal that fails leaves the worktree to be measured again.

A failure is never shown as `0`.

Measuring runs off the UI thread. Each listed worktree is measured once while
sizes are on; press `Z` to refresh. Settings, with their defaults:

```toml
[disk_usage]
auto_measure = true        # false: only measure on request
time_budget_ms = 300000    # then report what was counted as partial
max_entries = 5000000      # likewise
max_concurrent = 1         # scans running at once
response_grace_ms = 5000   # beyond the budget before "not responding"
```

A zero limit disables measuring and names the setting instead.

## Bridge contract

Used by the VS Code extension (`gitpane serve`).

- `initialize` reports `capabilities.worktree_usage_worker`.
- `status` worktree rows, and linked entries of the external worktree list,
  carry `created`: `{"state": "recorded" | "estimated", "at", "folder_at"}`,
  `{"state": "uncertain", "log_at", "file_at", "folder_at"}` or
  `{"state": "unknown", "folder_at"}`. Times are Unix seconds or `null`.
- `ui_config` returns `disk_usage`: `auto_measure`, `max_concurrent`,
  `invalid_key`.

The main bridge answers one request at a time, so a measurement runs in its own
process: `gitpane serve --usage-worker`. It accepts `initialize` (whose reply
adds `limits.time_budget_ms` and `limits.response_grace_ms`), then exactly one
`worktree_usage` request with `repo` and `worktree`, replies and exits. On Linux
and macOS closing its input cancels it; on Windows the client has to end the
process. The reply is either

```json
{"state": "measured", "metric": "allocated", "partial": false,
 "working_bytes": 0, "admin_bytes": 0, "linked_elsewhere_bytes": 0,
 "entries": 0, "issues": {}, "other_volume": 0, "nested_worktrees": [],
 "root_is_link": false, "measured_at": 0}
```

or `{"state": "unavailable", "reason": ...}` where the reason is `missing`,
`unreadable`, `not_a_directory`, `changed`, `failed` or `invalid_config` (with
`key`). Asking for a path that is not a linked worktree of `repo` is an error.

## Design notes

- **Responsibilities.** `src/worktree_details/` owns the facts, the scan, the
  queue and the wording; the TUI and the bridge only present them.
- **Creation time.** A single file time was rejected because copies reset it,
  and the reflog alone because it expires. Corroborating the two keeps the
  claim no stronger than the evidence.
- **Scanning.** Running `du` was rejected: its flags differ between platforms,
  it cannot exclude nested checkouts by identity, and it cannot separate hard
  links with outside names.
- **Parameters.** Formats, zone, tolerance
  (`[worktree] created_tolerance_secs`) and scan limits are configuration.
