# Worktree creation time and disk usage

Use the creation date and size to find linked worktrees worth reviewing.
Both columns start hidden. Showing one leaves the other unchanged.

## Terminal controls

| Key | Action |
| --- | --- |
| `D` | Show or hide creation dates |
| `z` | Show or hide sizes |
| `i` | Open details for the selected worktree |
| `Z` | Measure this worktree again, or all its worktrees if you select a repository |
| Right-click | Open the menu for the current row |

Gitpane saves the two switches as `[ui] show_worktree_created` and
`show_worktree_size`. If saving fails, the previous view stays in place.

Press `i` to check the age, local changes, commits ahead or behind, submodule
warnings, linked task and active sessions when available. The popup lists
[T3 Code threads](activity-and-tasks.md#t3-code-threads) separately from
terminal sessions. A blank status line
does not guarantee that a worktree is safe to remove. Review the checkout
before deleting it.

In VS Code, hover over the date to see the age and source of the timestamp.
See [VS Code settings](vscode.md) for the switches and refresh command.

## Creation time

Git has no dedicated creation date for a worktree. Gitpane compares the
worktree's first remaining `HEAD` reflog entry with the modification time of
`.git/worktrees/<name>/commondir`. Git writes that file when it registers the
worktree. The age of the checked-out commit has no bearing on either date.

| Example | Meaning |
| --- | --- |
| `created 2026-03-04 10:15` | The first reflog entry matches the record from `git worktree add` and agrees with the file time within `[worktree] created_tolerance_secs`. |
| `≈2026-03-04 10:15` | The file time provides an estimate. The creation entry may have expired or Git may have skipped writing it. |
| `created uncertain` | The oldest log entry predates the file by more than the tolerance. The popup lists both times. |
| `created unknown` | The file time is missing or invalid. |

Copying, restoring or touching the file can change the estimate. The clock
on the machine that created the worktree determines the recorded time.
**Folder created** shows the birth time of the working directory if the
filesystem supplies it. Moving or copying a checkout can give it a new folder.

Set `[worktree] date_format` and `date_format_short` with
[strftime directives](https://docs.rs/jiff/latest/jiff/fmt/strtime/index.html).
Narrow lists use the short format. The default `time_zone = "local"` follows
the system and uses UTC if the system zone is unavailable. You can also set
an IANA name such as `"Asia/Taipei"`. The popup includes the UTC offset.
VS Code uses the viewer's locale and time zone.

## Disk usage

The scan counts tracked, untracked and ignored files, including build output,
dependencies, independent clones and submodule checkouts. It reports the
worktree's private Git data under `.git/worktrees/<name>` separately.

The scan skips shared Git data, symlink targets, other volumes and nested
checkouts of the same repository. The popup lists any nested worktrees.
On macOS and Linux the `disk` label reports allocated blocks. Files with hard
links outside the worktree appear separately. On Windows, `files` gives the sum
of file lengths and can count hard links more than once.

**Deleting a worktree can free less space than the size shown.** Copy-on-write
file clones, hard links and snapshots can keep file data in use. Filesystem
compression also affects how much space files occupy.

| Example | Meaning |
| --- | --- |
| `disk 1.2 GiB` | The measurement completed. |
| `disk 1.2 GiB partial` | A file changed, a read failed or a limit was reached. The popup gives the reason. |
| `disk measuring…`, `disk waiting…` | The scan is running or queued. |
| `disk not responding` | A filesystem call outlasted the time budget and grace period. |
| `disk unavailable` | Gitpane could not measure the checkout. |
| `disk not measured` | Automatic measurement is off or removal is in progress. |

With sizes visible, Gitpane measures each listed worktree once in the
background. Results survive a repository rescan. A new registration or a
failed removal triggers a fresh measurement. Press `Z` to refresh after
changing files. Set `auto_measure = false` to measure only on request.

These are the default settings. A zero limit disables scanning and Gitpane
names the setting in the error.

```toml
[disk_usage]
auto_measure = true
time_budget_ms = 300000    # Return a partial result after this interval.
max_entries = 5000000     # Stop after visiting this many entries.
max_concurrent = 1        # Limit simultaneous scans.
response_grace_ms = 5000  # Wait this long before reporting a stalled scan.
```

## Bridge contract

- `initialize` advertises `capabilities.worktree_usage_worker`.
- `status` and the external worktree list include `created` for linked rows.
  Its `state` is `recorded`, `estimated`, `uncertain` or `unknown`. The first
  two include `at`. Uncertain dates include `log_at` and `file_at`. All states
  include `folder_at`. Times are Unix seconds or `null`.
- `ui_config` reports `auto_measure`, `max_concurrent` and `invalid_key` under
  `disk_usage`.

The extension runs `gitpane serve --usage-worker` in a separate process so the
main bridge can keep responding. The worker accepts `initialize` and returns
`limits.time_budget_ms` and `limits.response_grace_ms`. It answers one
`worktree_usage` request with `repo` and `worktree`, then exits. Closing stdin
cancels the worker on Linux and macOS. Windows clients terminate the process.

A successful response contains the following fields.

```json
{"state": "measured", "metric": "allocated", "partial": false,
 "working_bytes": 0, "admin_bytes": 0, "linked_elsewhere_bytes": 0,
 "entries": 0, "issues": {}, "other_volume": 0, "nested_worktrees": [],
 "root_is_link": false, "measured_at": 0}
```

An unavailable result contains a `reason` such as `missing`, `unreadable`,
`not_a_directory`, `failed` or `invalid_config` (with `key`). A path outside
the repository's linked worktrees or a changed registration returns a
`stale_target` error.
