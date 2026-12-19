# Troubleshooting

Back to [README](../README.md).

## Quick Diagnostics

Print a copyable snapshot of the active config path, scan roots, watcher limits, detected multiplexer, task provider, repository count, and CPU pressure warnings:

```sh
gitpane diagnostic
gitpane --root ~/projects diagnostic
gitpane --cwd diagnostic
```

## Gitpane Shows No Repositories

Work through these checks in order:

### 1. Confirm which config file is loaded

Capture startup info logs on stderr:

```sh
RUST_LOG=gitpane=info gitpane 2>/tmp/gitpane.log
cat /tmp/gitpane.log
```

Look for `loaded config path=...` or `no config file found, using defaults`. Check the resolution order in [Configuration](configuration.md#config-file-resolution). On macOS, both `~/.config/gitpane/config.toml` and `~/Library/Application Support/gitpane/config.toml` are supported.

Force a specific config or bypass config discovery to isolate the issue:

```sh
GITPANE_CONFIG=/path/to/config.toml gitpane
gitpane --root "$HOME/src"
```

If `--root` finds your repositories while the default launch does not, inspect the config path or `root_dirs` entries.

### 2. Verify `scan_depth`

`scan_depth` is the maximum directory depth from each entry in `root_dirs` to a `.git` directory. A layout such as `~/src/github.com/<owner>/<repo>/.git` requires `scan_depth = 4`:

```text
~/src                                       depth 0
~/src/github.com                            depth 1
~/src/github.com/<owner>                    depth 2
~/src/github.com/<owner>/<repo>             depth 3
~/src/github.com/<owner>/<repo>/.git        depth 4
```

### 3. Check for symlinks

The repository scanner does not follow symlinks. If any directory along the path to a repo is a symlink, repos beneath it are skipped:

```sh
find    "$HOME/src" -maxdepth 4 -name .git -type d -print
echo '... with -L (follows symlinks):'
find -L "$HOME/src" -maxdepth 4 -name .git -type d -print
```

If `-L` finds repos that the plain `find` misses, point `root_dirs` at the symlink target directly or add the repos to `pinned_repos`.

### 4. Check whether `.git` is a file (worktree or submodule)

Linked worktrees and many submodules store `.git` as a pointer file (`gitdir: ...`) instead of a directory. The scanner matches `.git` directories:

```sh
test -d "$HOME/src/my-repo/.git" && echo dir \
 || test -f "$HOME/src/my-repo/.git" && echo file
```

If it prints `file`, list the checkout in `pinned_repos` or point `root_dirs` at its parent repository.

### 5. Submodule index errors

A corrupt or unreadable submodule index can block its parent repository's status refresh. Repair the affected submodule checkout and press `r`.

### 6. Verbose debug logs

```sh
RUST_LOG=gitpane=debug gitpane 2>/tmp/gitpane.log
```

Inspect `/tmp/gitpane.log` for config, scanner, watcher, or multiplexer errors.
