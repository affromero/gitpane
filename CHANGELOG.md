# Changelog

All notable changes to gitpane are documented here.

## [Unreleased]

## [0.25.0] - 2026-12-29

### Added
- See [worktree creation dates and disk usage](https://github.com/affromero/gitpane/blob/v0.25.0/docs/worktree-details.md) in the terminal and VS Code. Both columns start hidden. In the terminal, press `D` for dates, `z` for sizes and `i` to inspect a worktree. In VS Code, run `Gitpane: Worktree Details…`. ([#409](https://github.com/affromero/gitpane/pull/409), closes [#405](https://github.com/affromero/gitpane/issues/405))
- Follow [T3 Code threads](https://github.com/affromero/gitpane/blob/v0.25.0/docs/activity-and-tasks.md#t3-code-threads) in terminal Activity and see which ones need input. To turn this on, set `enabled = true` under `[t3]` in `config.toml`. ([#410](https://github.com/affromero/gitpane/pull/410), closes [#406](https://github.com/affromero/gitpane/issues/406))
- Choose [Traditional Chinese](https://github.com/affromero/gitpane/blob/v0.25.0/docs/translations.md) (`zh-TW`) or use `auto` to follow your system language. Press `L` in the terminal or set `gitpane.language` in VS Code. English remains the default. ([#411](https://github.com/affromero/gitpane/pull/411), closes [#407](https://github.com/affromero/gitpane/issues/407))

### Fixed
- Keep wide characters and the cursor visible when searching in Changes. Menu labels, branch filters and repository controls now line up with their mouse targets. Shortening a name keeps accented characters and joined emoji intact. ([#408](https://github.com/affromero/gitpane/pull/408), closes [#404](https://github.com/affromero/gitpane/issues/404))

### Maintenance
- Update Rust dependencies and GitHub Actions. ([#401](https://github.com/affromero/gitpane/pull/401), [#402](https://github.com/affromero/gitpane/pull/402))
- Move worktree tests to the end of their module to fix a Clippy failure. ([#403](https://github.com/affromero/gitpane/pull/403))

Thanks to [@kevintw-arch](https://github.com/kevintw-arch) for prototyping worktree details, T3 Code activity, Traditional Chinese support and Unicode width fixes in [wethink-weforge-labs/gitpane](https://github.com/wethink-weforge-labs/gitpane).

## [0.24.0] - 2026-12-21

### Added
- Bring live Activity and Tasks to the VS Code Explorer (`activity_snapshot`, `activity_goto`, live agent progress/tail expansion, task filtering, and `Start`/`Resume` worktree actions). ([#397](https://github.com/affromero/gitpane/pull/397), closes [#394](https://github.com/affromero/gitpane/issues/394))
- Split the TUI `Activity & Tasks` panel into independently scrollable stacked Activity and Tasks panes with horizontal card delimiters and enriched task detail (wrapped full title, authorship, timestamps, linked worktree, and empty-description fallback). ([#378](https://github.com/affromero/gitpane/pull/378), [#373](https://github.com/affromero/gitpane/pull/373), [#385](https://github.com/affromero/gitpane/pull/385), closes [#377](https://github.com/affromero/gitpane/issues/377), [#371](https://github.com/affromero/gitpane/issues/371), [#383](https://github.com/affromero/gitpane/issues/383))
- Add horizontal scrolling across TUI Changes, Activity, Tasks, and GitHub issues/PRs panels (`h`/`l`, `Left`/`Right`, trackpad `ScrollLeft`/`ScrollRight`, `Shift+Scroll`, and clickable bottom-border `‹`/`›` arrows), and across all VS Code Explorer panels (Changes, Repositories, Activity, Tasks, Commit Graph, and Commit Files) without outer webview overflow. ([#385](https://github.com/affromero/gitpane/pull/385), [#396](https://github.com/affromero/gitpane/pull/396), [#399](https://github.com/affromero/gitpane/pull/399), closes [#383](https://github.com/affromero/gitpane/issues/383), [#395](https://github.com/affromero/gitpane/issues/395), [#398](https://github.com/affromero/gitpane/issues/398))
- Stream live Rex focus and directory events (`rex events`) for instant focus/cd updates, auto-follow the focused Rex pane's repository, worktree, and live activity, and scroll Activity strictly within its viewport. ([#368](https://github.com/affromero/gitpane/pull/368), [#366](https://github.com/affromero/gitpane/pull/366), closes [#367](https://github.com/affromero/gitpane/issues/367), [#365](https://github.com/affromero/gitpane/issues/365))
- Enable opt-out OSC 7501 emission by default and add Leaf/RexStage preview and stage right-click actions for changed files. ([#362](https://github.com/affromero/gitpane/pull/362), closes [#361](https://github.com/affromero/gitpane/issues/361))
- Append the short Git commit hash to local development build versions (`0.24.0+<sha>`) and accept local commit metadata suffixes in the VS Code backend version check. ([#364](https://github.com/affromero/gitpane/pull/364), closes [#363](https://github.com/affromero/gitpane/issues/363))

### Fixed
- Stabilize the TUI Activity & Tasks split layout on cache hits and empty task stores, and auto-refresh local Beads/Markdown tasks when `.beads/last-touched` or `TASKS.md` changes. ([#389](https://github.com/affromero/gitpane/pull/389), closes [#388](https://github.com/affromero/gitpane/issues/388))
- Keep live Rex panes visible when a sibling session closes and preserve thin panel borders during horizontal dashboard refreshes. ([#384](https://github.com/affromero/gitpane/pull/384), closes [#381](https://github.com/affromero/gitpane/issues/381), [#382](https://github.com/affromero/gitpane/issues/382))
- Ignore collapsed untracked directories containing only ignored files and empty subdirectories instead of reporting false dirty entries. ([#387](https://github.com/affromero/gitpane/pull/387), closes [#386](https://github.com/affromero/gitpane/issues/386))
- Remove the redundant `[sub]` badge from purple submodule rows in the repository list (reclaiming 6 columns and showing `Git submodule` on tree-connector hover), deduplicate dirty-submodule glyphs on worktree rows, and use blue for stash badges. ([#393](https://github.com/affromero/gitpane/pull/393), [#374](https://github.com/affromero/gitpane/pull/374), closes [#391](https://github.com/affromero/gitpane/issues/391), [#372](https://github.com/affromero/gitpane/issues/372))

### Documentation
- Break `README.md` into focused guides under `docs/`, refresh standalone, Rex, and split Activity/Tasks demo GIFs, and clarify optional PR review preferences. ([#370](https://github.com/affromero/gitpane/pull/370), [#376](https://github.com/affromero/gitpane/pull/376), [#379](https://github.com/affromero/gitpane/pull/379), [#380](https://github.com/affromero/gitpane/pull/380), [#392](https://github.com/affromero/gitpane/pull/392), closes [#369](https://github.com/affromero/gitpane/issues/369), [#375](https://github.com/affromero/gitpane/issues/375), [#390](https://github.com/affromero/gitpane/issues/390))

## [0.23.0] - 2026-12-18

### Added
- Split `GitHub` (`=`) and `Activity & Tasks` (`T`) into independent auto-showing panels for up to 5 panes (`Repos | Changes | [GitHub] | [Activity & Tasks] | Git Graph`) in both vertical and horizontal layouts with 4 draggable seams, and surface live multiplexer agent/process activity (final goal, 1 to 2 live output lines from Rex or tmux, compact `✓ done ─▶ ◐ current ─▶ ○ next` ASCII progress flow, full vertical ASCII diagram on `Enter`, and direct pane jump with `G`) right above the Tasks list. ([#359](https://github.com/affromero/gitpane/pull/359), closes [#358](https://github.com/affromero/gitpane/issues/358))
- Add a pluggable `TaskProvider` layer with four built-in backends (**Beads** `.beads/` via `bd`, zero-dependency **Markdown** `TASKS.md` / `.tasks/TASKS.md`, **GitHub Issues** via `gh`, and a **Custom JSON** command adapter via `[tasks]`), a TUI Tasks panel (`T`), provider-neutral local Git config worktree bindings (`branch.<name>.gitpaneTask`, with fallback to `gitpaneBead` and branch names), compact worktree task badges, closed-task `A` attention triage, an instant `w` claim-to-worktree-to-agent launchpad with injection-safe `{task_id}`/`{task_title}` env placeholders, `gitpane diagnostic` task reporting, and VS Code bridge/extension parity (`tasks_list`, `tasks_detail`, `task_work_start`, **Tasks** menu, and worktree badges). ([#354](https://github.com/affromero/gitpane/pull/354), closes [#347](https://github.com/affromero/gitpane/issues/347))
- Add mouse hover symbol explanations in the bottom status bar (including OSC 7501 agent app and message details), a themed vertically scrollable `?` Symbols and Keybindings overlay, and horizontal scrolling on the bottom status bar via wheel, clickable overflow arrows, and drag. ([#353](https://github.com/affromero/gitpane/pull/353), closes [#350](https://github.com/affromero/gitpane/issues/350))
- Add configurable PR inbox scoping, live review badge counts, and bridge RPCs (`pr_inbox`, `pr_inbox_count`) with VS Code Explorer parity. ([#352](https://github.com/affromero/gitpane/pull/352), closes [#351](https://github.com/affromero/gitpane/issues/351))

### Fixed
- Keep visible unfocused gitpane panes awake in Rex and official Herdr desktop so live agent indicators, linked worktrees, and status polling stay current while working in sibling panes, and schedule a resync `PollLocal` when waking directly from `DeepSleep` into `Doze`. ([#349](https://github.com/affromero/gitpane/pull/349), closes [#348](https://github.com/affromero/gitpane/issues/348))
- Display checked-out branch names (`main`, feature branches, `(no branch)`, or `HEAD`), upstream sync counts (`↑N`/`↓N`), and live session indicators on unpinned submodule rows in the TUI, matching the VS Code extension. ([#344](https://github.com/affromero/gitpane/pull/344), closes [#343](https://github.com/affromero/gitpane/issues/343))
- Keep the TUI PR inbox review count fresh and scoped to configured repositories rather than tracking stale or unselected repos. ([#352](https://github.com/affromero/gitpane/pull/352), closes [#351](https://github.com/affromero/gitpane/issues/351))
- Restore the last selected repository per Rex pane across TUI restarts. ([#355](https://github.com/affromero/gitpane/pull/355))
- Eliminate VS Code `BackendManager` reconfiguration and worker-abort lifecycle races that could mark an aborted backend ready or mask transport failures as `not_initialized`. ([#357](https://github.com/affromero/gitpane/pull/357), closes [#356](https://github.com/affromero/gitpane/issues/356))

### Changed
- Update `walkdir` to 3.1.0, `ureq` to 3.6.0, `flate2` to 1.1.11, and `getrandom` to 0.4.4. ([#345](https://github.com/affromero/gitpane/pull/345))

## [0.22.0] - 2026-12-14

### Added
- Support SHA-256 Git repositories across the TUI, bridge, and VS Code extension, validating repository paths and objects across both SHA-1 and SHA-256 object formats. ([#335](https://github.com/affromero/gitpane/pull/335), closes [#333](https://github.com/affromero/gitpane/issues/333))
- Add focus-mode dimming for unselected sibling repositories in the VS Code Explorer, preserve semantic colors and bold SHAs on selected Git Graph commit rows in dark and light themes, align worktree markers with the worktree name column, and preserve muted hierarchy for secondary theme slots. ([#341](https://github.com/affromero/gitpane/pull/341), closes [#340](https://github.com/affromero/gitpane/issues/340))

### Fixed
- Eliminate VS Code commit statistics timeouts on large commits by skipping unchanged subtrees during diff-stat computation and batching stat loads with bounded concurrency. ([#332](https://github.com/affromero/gitpane/pull/332), closes [#331](https://github.com/affromero/gitpane/issues/331))
- Stop reporting excluded `SKIP_WORKTREE` files in non-cone sparse checkouts with a regular index as deleted across TUI and VS Code status paths, and retain regression coverage for clean, edited, and staged states. ([#335](https://github.com/affromero/gitpane/pull/335), [#339](https://github.com/affromero/gitpane/pull/339), closes [#338](https://github.com/affromero/gitpane/issues/338))

### Changed
- Migrate all in-process Git reads from `git2` (`libgit2`) to pure-Rust `gix` (`0.91.0`), removing C Git library dependencies from release builds and bumping MSRV to Rust `1.95.0`. ([#335](https://github.com/affromero/gitpane/pull/335), closes [#333](https://github.com/affromero/gitpane/issues/333))
- Optimize `gix` startup, status scanning, watcher startup, runtime threading, peak memory, and release binary size, improving first-frame latency, watcher startup, total CPU time, peak RSS, and binary size over the previous `libgit2` backend. ([#337](https://github.com/affromero/gitpane/pull/337), closes [#336](https://github.com/affromero/gitpane/issues/336))

## [0.21.1] - 2026-12-10

### Added
- Replace `gitpane update`'s source rebuild with a SHA-256-verified, atomic prebuilt GitHub Release downloader, adding `--check` and `--from-source` flags, package-manager guards, release `SHA256SUMS` generation, and `cargo-binstall` metadata. ([#325](https://github.com/affromero/gitpane/pull/325), closes [#324](https://github.com/affromero/gitpane/issues/324))
- Add a verified `Prune Stale Worktree` action (`worktree_prune`) in VS Code and the bridge to remove missing linked worktree registrations safely without affecting live or locked worktrees. ([#327](https://github.com/affromero/gitpane/pull/327), closes [#326](https://github.com/affromero/gitpane/issues/326))

### Fixed
- Keep repositories valid in VS Code when a registered external or in-workspace worktree directory has been deleted on disk, show the concrete status error in both Changes and Commit Graph, avoid duplicate warning badges, and report exact validation failures instead of prompting for a backend update. ([#327](https://github.com/affromero/gitpane/pull/327), closes [#326](https://github.com/affromero/gitpane/issues/326))
- Parse the last non-empty stderr line in the VS Code content worker so leading dynamic-linker warnings do not hide structured JSON errors, and forward unstructured failure stderr to the Gitpane output channel. ([#327](https://github.com/affromero/gitpane/pull/327), closes [#326](https://github.com/affromero/gitpane/issues/326))
- Build Linux `gnu` release and VSIX binaries against a verified `GLIBC_2.28` baseline so they run without `GLIBC_2.39` weak-symbol warnings on older Linux hosts such as Amazon Linux 2023, RHEL 9, and Ubuntu 22.04. ([#327](https://github.com/affromero/gitpane/pull/327), closes [#326](https://github.com/affromero/gitpane/issues/326))
- Retry transient Linux `ETXTBSY` (`ExecutableFileBusy`) errors with bounded backoff when `gitpane update` verifies a newly staged binary. ([#330](https://github.com/affromero/gitpane/pull/330), closes [#329](https://github.com/affromero/gitpane/issues/329))

### Changed
- Update `sha2` to 0.11.3, `ratatui-textarea` to 0.9.5, and `windows-sys` to 0.101.0. ([#322](https://github.com/affromero/gitpane/pull/322))

## [0.21.0] - 2026-12-09

### Added
- Support Rex, Orca, cmux, Zellij, WezTerm, and Kitty alongside tmux and Herdr (desktop, core, and legacy) through a unified multiplexer backend registry with reachability-gated `auto` detection, local-only fencing, and `[session]` configuration (`backend` and opt-in `emit_osc7501`). ([#318](https://github.com/affromero/gitpane/pull/318), closes [#317](https://github.com/affromero/gitpane/issues/317))
- Show OSC 7501 agent status indicators (`▲` blocked, `✕` error, `◐` working, `✓` done, `◉` active) and readable session labels across the TUI and VS Code extension, and press `A` in the TUI to jump to the next repository or worktree needing attention. ([#318](https://github.com/affromero/gitpane/pull/318), closes [#317](https://github.com/affromero/gitpane/issues/317))
- Add backend-neutral placements (`split-right`, `split-down`, `new-tab`, `new-workspace`), multi-backend visibility probing for Rex and official Herdr desktop, and one-step `New worktree & open…` (`[worktree] open_on_create`). ([#318](https://github.com/affromero/gitpane/pull/318), closes [#317](https://github.com/affromero/gitpane/issues/317))

### Fixed
- Eliminate submodule validation worker-cap contention (`Too many submodule checks are running. Try again.`) and related cancellation, throttling, and refresh races in the VS Code extension. ([#316](https://github.com/affromero/gitpane/pull/316), closes [#315](https://github.com/affromero/gitpane/issues/315))
- Enable `vendored-libgit2` on `git2` so release and CI binaries statically link pinned `libgit2` instead of dynamically linking a host Homebrew library. ([#321](https://github.com/affromero/gitpane/pull/321), closes [#320](https://github.com/affromero/gitpane/issues/320))

### Changed
- Update `serde`, `serde_core`, and `serde_derive` from yanked 1.0.229 to 1.0.230 in `Cargo.lock`. ([#316](https://github.com/affromero/gitpane/pull/316))

## [0.20.5] - 2026-12-08

### Fixed
- Treat repositories, linked worktrees, and submodules with Git's transient `.invalid` `HEAD` placeholder as unborn branches instead of failing status. ([#311](https://github.com/affromero/gitpane/pull/311), closes [#310](https://github.com/affromero/gitpane/issues/310))
- Keep per-repository status errors scoped to the affected repository in VS Code, and stop labeling backend errors as theme or worktree-display errors. ([#311](https://github.com/affromero/gitpane/pull/311), closes [#310](https://github.com/affromero/gitpane/issues/310))
- Prevent panics when truncating long multibyte UTF-8 branch names in the Git graph, handle missing parent commits in shallow clones during diff-stat batching, and guard concurrent worktree polls in the TUI. ([#313](https://github.com/affromero/gitpane/pull/313), closes [#312](https://github.com/affromero/gitpane/issues/312))
- Fix opening stashed file diffs, submodule symlink revision tracking, and GitHub provider cleanup on disposal in VS Code. ([#313](https://github.com/affromero/gitpane/pull/313), closes [#312](https://github.com/affromero/gitpane/issues/312))

### Changed
- Drop unused vendored OpenSSL and trim Cargo features, cutting release binary size by 25%, and optimize TUI rendering, filesystem watcher routing, Git and bridge operations, and VS Code webview IPC. ([#313](https://github.com/affromero/gitpane/pull/313), closes [#312](https://github.com/affromero/gitpane/issues/312))
- Update Clap to 4.6.10, toml to 1.2.3, walkdir to 2.5.1, ignore to 0.4.35, and serde_json to 1.0.157. ([#309](https://github.com/affromero/gitpane/pull/309), [#311](https://github.com/affromero/gitpane/pull/311))

## [0.20.4] - 2026-12-03

### Added
- Show linked worktree lag against a configured remote-tracking branch in the TUI and VS Code. ([#304](https://github.com/affromero/gitpane/pull/304), closes [#302](https://github.com/affromero/gitpane/issues/302))

### Fixed
- Open the remaining comparison from the VS Code diff toolbar after staging or unstaging a whole file. ([#303](https://github.com/affromero/gitpane/pull/303), closes [#301](https://github.com/affromero/gitpane/issues/301))
- Open untracked JPG and JPEG files in the VS Code image diff editor. ([#306](https://github.com/affromero/gitpane/pull/306), closes [#305](https://github.com/affromero/gitpane/issues/305))

## [0.20.3] - 2026-11-29

### Added
- Read the full commit message above the changed files in the VS Code Git Graph. ([#299](https://github.com/affromero/gitpane/pull/299), closes [#298](https://github.com/affromero/gitpane/issues/298))

### Fixed
- Keep the repository change count stable in VS Code when selecting a submodule or switching checkouts. ([#297](https://github.com/affromero/gitpane/pull/297), closes [#296](https://github.com/affromero/gitpane/issues/296))

## [0.20.2] - 2026-11-27

### Added
- Fetch remote updates in VS Code every 30 seconds by default while Gitpane is visible on macOS or Linux. Set `gitpane.fetchInterval` to change the interval or set it to zero to disable fetching. ([#286](https://github.com/affromero/gitpane/pull/286), closes [#285](https://github.com/affromero/gitpane/issues/285))
- Open repositories and branch reviews beside Gitpane in Herdr Core terminals, including when the desktop app is running on another machine. ([#292](https://github.com/affromero/gitpane/pull/292), closes [#291](https://github.com/affromero/gitpane/issues/291)) Thanks @expoli.

### Fixed
- Restore terminal settings when Gitpane exits after SIGTERM, SIGINT, or SIGHUP. ([#292](https://github.com/affromero/gitpane/pull/292)) Thanks @expoli.

### Changed
- Update Clap to 4.6.8 and ureq to 3.5.2. ([#288](https://github.com/affromero/gitpane/pull/288))

## [0.20.1] - 2026-11-27 (unpublished)

Publication stopped when Intel macOS CI timed out. The changes are included in v0.20.2. ([Release run](https://github.com/affromero/gitpane/actions/runs/46075869054))

## [0.20.0] - 2026-11-24

### Added
- Compare the current and incoming versions of a conflicted file. Resolve it in the native VS Code Merge Editor or open Git's merge tool from the TUI. ([#278](https://github.com/affromero/gitpane/pull/278), closes [#277](https://github.com/affromero/gitpane/issues/277))
- See how far a linked worktree is behind the default branch in the TUI and VS Code. ([#283](https://github.com/affromero/gitpane/pull/283), closes [#281](https://github.com/affromero/gitpane/issues/281))

### Changed
- Batch filesystem watches so the TUI starts monitoring large workspaces sooner. Building from source now requires Rust 1.91. ([#282](https://github.com/affromero/gitpane/pull/282), closes [#280](https://github.com/affromero/gitpane/issues/280))

## [0.19.4] - 2026-11-23

### Fixed
- Start gitpane in remote and standalone Herdr Core terminals when the local desktop CLI or socket is unavailable. ([#274](https://github.com/affromero/gitpane/pull/274), closes [#273](https://github.com/affromero/gitpane/issues/273)) Thanks @expoli for reporting and fixing this.
- Keep the current repository selected while scrolling and remember expanded submodule groups across restarts. ([#272](https://github.com/affromero/gitpane/pull/272), closes [#271](https://github.com/affromero/gitpane/issues/271))

## [0.19.3] - 2026-11-22

### Fixed
- Align linked worktrees with main checkout submodules in the TUI and put the submodule control after the branch on both rows. ([#268](https://github.com/affromero/gitpane/pull/268), closes [#267](https://github.com/affromero/gitpane/issues/267))
- Match worktree names to their branch color in the VS Code sidebar. ([#268](https://github.com/affromero/gitpane/pull/268))

## [0.19.2] - 2026-11-21

### Fixed
- Show worktrees under their owning repository in the VS Code repository tree. ([#260](https://github.com/affromero/gitpane/pull/260), closes [#259](https://github.com/affromero/gitpane/issues/259))
- Open untracked PNG and GIF files as image diffs in VS Code. ([#262](https://github.com/affromero/gitpane/pull/262), closes [#261](https://github.com/affromero/gitpane/issues/261))
- Show VS Code commit graph history before commit statistics finish loading. ([#264](https://github.com/affromero/gitpane/pull/264), closes [#263](https://github.com/affromero/gitpane/issues/263))

### Changed
- Explain gitpane's workspace workflow and related tools in the README. ([`cf64886`](https://github.com/affromero/gitpane/commit/cf64886))

## [0.19.1] - 2026-11-20

### Fixed
- Restore the VS Code commit graph and its diff stats when switching back to a repository whose history and graph options are unchanged. ([#256](https://github.com/affromero/gitpane/pull/256), closes [#255](https://github.com/affromero/gitpane/issues/255))

## [0.19.0] - 2026-11-19

### Added
- Commit from the terminal UI. `c` in the Repos or Changes panel opens a commit box with a summary and an optional description for the checkout the Changes panel shows. Hooks and signing run as on the command line, a rejected commit keeps the message, and with nothing staged gitpane offers to stage everything first. Thanks to @zigahertz. ([#231](https://github.com/affromero/gitpane/pull/231), closes [#230](https://github.com/affromero/gitpane/issues/230))
- Choose the terminal repository list's startup order with `[ui] sort`: `alphabetical`, `reverse`, or `dirty`. Thanks to @zigahertz. ([#229](https://github.com/affromero/gitpane/pull/229), closes [#228](https://github.com/affromero/gitpane/issues/228))
- Inspect fetch diagnostics for the selected repository. ([#237](https://github.com/affromero/gitpane/pull/237), closes [#235](https://github.com/affromero/gitpane/issues/235))
- Review pull requests in the terminal inbox and identify their worktrees. ([#238](https://github.com/affromero/gitpane/pull/238), closes [#234](https://github.com/affromero/gitpane/issues/234))
- See the old and new recorded commits when selecting a staged submodule update in the parent repository. ([#252](https://github.com/affromero/gitpane/pull/252), closes [#251](https://github.com/affromero/gitpane/issues/251))

### Fixed
- Keep dirty repositories at the top of the terminal list in dirty-first order as their status changes, not only when the order is selected. ([#229](https://github.com/affromero/gitpane/pull/229), closes [#228](https://github.com/affromero/gitpane/issues/228))
- Coalesce pull request inbox refreshes. ([#247](https://github.com/affromero/gitpane/pull/247), closes [#245](https://github.com/affromero/gitpane/issues/245))
- Display nested worktrees with the correct indentation. ([#243](https://github.com/affromero/gitpane/pull/243), closes [#241](https://github.com/affromero/gitpane/issues/241))
- Show a lower bound for changed files in outside worktrees until the exact count is available. ([#246](https://github.com/affromero/gitpane/pull/246), closes [#244](https://github.com/affromero/gitpane/issues/244))
- Reduce VS Code dashboard startup, repository switching, diff opening, and manual refresh times. ([#250](https://github.com/affromero/gitpane/pull/250), closes [#249](https://github.com/affromero/gitpane/issues/249))

## [0.18.13] - 2026-11-18

### Added
- Explain repository, worktree, file, and submodule status indicators on hover in VS Code. ([#224](https://github.com/affromero/gitpane/pull/224), closes [#222](https://github.com/affromero/gitpane/issues/222))

### Fixed
- Sort sibling submodules within each checkout in the TUI and VS Code, including worktrees and pinned submodules. ([#221](https://github.com/affromero/gitpane/pull/221), [#225](https://github.com/affromero/gitpane/pull/225), closes [#220](https://github.com/affromero/gitpane/issues/220))
- Check the branch declared in `.gitmodules` before warning that a submodule pin needs a merge. ([#225](https://github.com/affromero/gitpane/pull/225), closes [#223](https://github.com/affromero/gitpane/issues/223))

## [0.18.12] - 2026-11-16

### Fixed
- Keep terminal key hints readable when bold text uses bright ANSI colors. ([#210](https://github.com/affromero/gitpane/pull/210), closes [#208](https://github.com/affromero/gitpane/issues/208); reported by [denis-erp](https://github.com/denis-erp))
- Identify the selected repository or worktree in the combined Changes and Git Graph headings. ([#211](https://github.com/affromero/gitpane/pull/211), closes [#207](https://github.com/affromero/gitpane/issues/207))
- Remove repeated repository and worktree action buttons while keeping their context menus accessible by mouse and keyboard. ([#212](https://github.com/affromero/gitpane/pull/212), closes [#209](https://github.com/affromero/gitpane/issues/209))
- Keep outside-worktree changes accessible while background refreshes run. ([#219](https://github.com/affromero/gitpane/pull/219), closes [#218](https://github.com/affromero/gitpane/issues/218))

## [0.18.11] - 2026-11-15

### Added
- Collapse and expand submodules independently for each repository and worktree in the TUI. ([#204](https://github.com/affromero/gitpane/pull/204), closes [#203](https://github.com/affromero/gitpane/issues/203))

### Fixed
- Show the full file path in VS Code diff breadcrumbs. ([#196](https://github.com/affromero/gitpane/pull/196), closes [#195](https://github.com/affromero/gitpane/issues/195))
- Keep submodule names and status indicators distinguishable in the TUI and VS Code, including when selected. ([#202](https://github.com/affromero/gitpane/pull/202), closes [#201](https://github.com/affromero/gitpane/issues/201), [#194](https://github.com/affromero/gitpane/pull/194), closes [#193](https://github.com/affromero/gitpane/issues/193))

### Changed
- Expand the README demos to show submodules, worktrees, stashes, and layout changes. ([#198](https://github.com/affromero/gitpane/pull/198), [#200](https://github.com/affromero/gitpane/pull/200))

## [0.18.10] - 2026-11-14

### Changed
- Refresh the terminal and VS Code demos with sample repositories. ([#191](https://github.com/affromero/gitpane/issues/191))

### Fixed
- Show relative commit ages alongside dates in the VS Code graph. ([#190](https://github.com/affromero/gitpane/pull/190), closes [#189](https://github.com/affromero/gitpane/issues/189))
- Show submodules under their owning worktrees and use the selected checkout for submodule actions. ([#188](https://github.com/affromero/gitpane/pull/188), closes [#187](https://github.com/affromero/gitpane/issues/187))
- Recover from stalled outside-worktree refreshes without blocking other repositories. ([#186](https://github.com/affromero/gitpane/pull/186), closes [#185](https://github.com/affromero/gitpane/issues/185))
- Make top-level repository names easier to distinguish and align submodule controls and worktree presentation. ([#184](https://github.com/affromero/gitpane/pull/184), closes [#183](https://github.com/affromero/gitpane/issues/183), [#182](https://github.com/affromero/gitpane/pull/182), closes [#177](https://github.com/affromero/gitpane/issues/177))
- Restore staged and working diffs after a VS Code window reload, including Remote SSH. ([#181](https://github.com/affromero/gitpane/pull/181), closes [#173](https://github.com/affromero/gitpane/issues/173))
- Compare files and submodule pointers in either direction. ([#175](https://github.com/affromero/gitpane/pull/175), closes [#174](https://github.com/affromero/gitpane/issues/174))

## [0.18.9] - 2026-11-13

### Added
- Compare commits, branches, and tags from the VS Code graph, with pinned revisions, file search, and native diffs. ([#171](https://github.com/affromero/gitpane/pull/171), closes [#161](https://github.com/affromero/gitpane/issues/161))
- Resize columns in the VS Code Repositories view. ([#166](https://github.com/affromero/gitpane/pull/166), closes [#159](https://github.com/affromero/gitpane/issues/159))
- Align worktree status indicators with the Status column. ([#168](https://github.com/affromero/gitpane/pull/168), closes [#163](https://github.com/affromero/gitpane/issues/163))

### Fixed
- Restore supported Gitpane diff editors after a VS Code reload. ([#169](https://github.com/affromero/gitpane/pull/169), closes [#162](https://github.com/affromero/gitpane/issues/162))
- Open repository, worktree, and commit actions beside their rows. ([#170](https://github.com/affromero/gitpane/pull/170), closes [#164](https://github.com/affromero/gitpane/issues/164))
- Align nested submodule rows and distinguish submodule names. ([#165](https://github.com/affromero/gitpane/pull/165), closes [#158](https://github.com/affromero/gitpane/issues/158))
- Explain when submodules listed in `.gitmodules` lack registrations. ([#167](https://github.com/affromero/gitpane/pull/167), closes [#160](https://github.com/affromero/gitpane/issues/160))

### Notes
- Comparisons support up to 100,000 changed files. Changes between a file and a submodule require inspection in Git. ([#171](https://github.com/affromero/gitpane/pull/171))

## [0.18.8] - 2026-11-11

### Added
- Discover initialized workspace submodules in VS Code and show them beneath their parent repository or worktree. Automatic discovery can be disabled in settings. ([#152](https://github.com/affromero/gitpane/pull/152), closes [#147](https://github.com/affromero/gitpane/issues/147))

### Fixed
- Show full paths in VS Code diff titles so files with the same name are distinguishable. ([#149](https://github.com/affromero/gitpane/pull/149), closes [#148](https://github.com/affromero/gitpane/issues/148))
- Open repository and worktree actions with a right click in Gitpane Explorer. ([#151](https://github.com/affromero/gitpane/pull/151), closes [#150](https://github.com/affromero/gitpane/issues/150))
- Invalidate open diffs when an outside worktree disappears, without reporting a stale refresh error. ([#155](https://github.com/affromero/gitpane/pull/155), closes [#154](https://github.com/affromero/gitpane/issues/154))

## [0.18.7] - 2026-11-11

### Added
- Preview saved stash files and diffs in the terminal and VS Code, including saved untracked and ignored files. ([#145](https://github.com/affromero/gitpane/pull/145), closes [#144](https://github.com/affromero/gitpane/issues/144)) Thanks @expoli for the report and implementation.

### Fixed
- Update rustix to address [RUSTSEC-2026-0486](https://rustsec.org/advisories/RUSTSEC-2026-0486).

## [0.18.6] - 2026-11-09

### Added
- Inspect changes and commit graphs for sibling worktrees in the current VS Code window without adding them to the workspace. ([#142](https://github.com/affromero/gitpane/pull/142), closes [#141](https://github.com/affromero/gitpane/issues/141))
- Resize the unified Repositories, Changes, and Git Graph panes, adjust Gitpane's text size, and open file actions beside the selected row. ([#142](https://github.com/affromero/gitpane/pull/142))

### Notes
- Outside-worktree working-file diffs are read-only and unavailable on Windows. Outside-worktree submodule and symlink diffs are not supported. ([#142](https://github.com/affromero/gitpane/pull/142))

## [0.18.5] - 2026-11-07

### Added
- Optionally show linked worktrees outside the VS Code workspace and open them in a new window. ([#139](https://github.com/affromero/gitpane/pull/139), closes [#136](https://github.com/affromero/gitpane/issues/136))

### Fixed
- Find Git using the VS Code environment's PATH, including Windows PATH casing. ([#138](https://github.com/affromero/gitpane/pull/138), closes [#137](https://github.com/affromero/gitpane/issues/137))

## [0.18.4] - 2026-11-03

### Added
- Select visible terminal text by dragging and release to copy, while retaining clicks, wheel scrolling, scrollbar scrubbing and panel resizing. Highlighted text can be copied again with `y` or `Ctrl+C`; `Esc` clears the selection. ([#131](https://github.com/affromero/gitpane/pull/131), closes [#128](https://github.com/affromero/gitpane/issues/128)) Thanks @expoli.
- Support official Herdr desktop (`herdr-app` and `hc`) for opening repositories, configured review commands, placement choices, live session markers and terminal navigation. The editor bridge and VS Code session controls support the `herdr-app` backend. ([#131](https://github.com/affromero/gitpane/pull/131), closes [#129](https://github.com/affromero/gitpane/issues/129)) Thanks @expoli.

### Fixed
- Keep an open terminal diff visible and refresh its contents when changed files update. ([`e654ce9`](https://github.com/affromero/gitpane/commit/e654ce94f969aa40bd35a34e765e964cd7531a55))
- Keep VS Code changed-file rows stable during refresh so they do not flash or interrupt clicks. ([#133](https://github.com/affromero/gitpane/pull/133), closes [#132](https://github.com/affromero/gitpane/issues/132))
- Isolate test fixtures from inherited Git settings, locale and desktop identity, and use platform-native paths for Herdr fixtures. ([#131](https://github.com/affromero/gitpane/pull/131), closes [#130](https://github.com/affromero/gitpane/issues/130)) Thanks @expoli.

## [0.18.3] - 2026-10-31

### Added
- Stack repositories, changes and the commit graph in the VS Code Explorer, matching terminal Gitpane. Selecting a repository or worktree updates both lower sections. File clicks open native diffs. Each section can be resized or collapsed independently. ([#123](https://github.com/affromero/gitpane/pull/123), closes [#122](https://github.com/affromero/gitpane/issues/122))

### Changed
- Publish **Gitpane for VS Code** under `affromero.gitpane-vscode`. Users of the old `gitpane.gitpane-explorer` extension must install the new identity once; automatic updates do not switch extension IDs. ([#121](https://github.com/affromero/gitpane/pull/121), closes [#120](https://github.com/affromero/gitpane/issues/120))

## [0.18.2] - 2026-10-30

### Added
- Configure repository sorting, default worktree visibility, refresh timing, session indicators and graph defaults in VS Code Settings. Open these controls with **Gitpane: Open Settings** or the view's settings button. ([#115](https://github.com/affromero/gitpane/pull/115), closes [#114](https://github.com/affromero/gitpane/issues/114))
- Add the Gitpane logo to both READMEs and the VS Code extension icon. ([#115](https://github.com/affromero/gitpane/pull/115))

### Fixed
- Deleting and recreating a workspace folder with no detected Git repositories no longer leaves an unrelated workspace-change warning. Repository identity checks still reject replaced roots. ([#115](https://github.com/affromero/gitpane/pull/115), closes [#113](https://github.com/affromero/gitpane/issues/113))
- Changing the refresh interval preserves an immediate graph update already queued after a HEAD change. ([#115](https://github.com/affromero/gitpane/pull/115))

## [0.18.1] - 2026-10-30

### Fixed
- Align repository and worktree branch labels in Gitpane Explorer and keep them closer to their names. Crowded status badges wrap inside narrow panes. ([#110](https://github.com/affromero/gitpane/pull/110), closes [#109](https://github.com/affromero/gitpane/issues/109))
- Preserve SHA-256 hash encoding after upgrading sha2. ([#108](https://github.com/affromero/gitpane/pull/108))

### Changed
- Update tokio, ureq, sha2, libc and arboard. ([#108](https://github.com/affromero/gitpane/pull/108))

## [0.18.0] - 2026-10-29

### Added
- Gitpane Explorer for VS Code shows workspace repositories, linked worktrees and changed files beside the file tree. It updates as workspace repositories change and opens file changes in the editor. The extension includes branch review, the commit graph, repository and worktree actions, submodule inspection, sessions, themes and configured launchers. ([#107](https://github.com/affromero/gitpane/pull/107), closes [#106](https://github.com/affromero/gitpane/issues/106))
- Install Gitpane Explorer from the VS Code Marketplace, or download a VSIX with its bundled backend for Apple Silicon and Intel Macs, Linux ARM64 and x64, and Windows x64. The README includes a rendered preview, installation steps and settings. ([#107](https://github.com/affromero/gitpane/pull/107))

### Fixed
- Git process arguments use ordinary Windows paths while repository identity checks retain canonical paths. This fixes content reads and worktree operations that failed on canonical Windows paths. ([#107](https://github.com/affromero/gitpane/pull/107))
- Parent repository status remains available when a registered submodule is replaced by a file or symlink. ([#107](https://github.com/affromero/gitpane/pull/107))
- Update libz-sys to 1.1.31 for RUSTSEC-2026-0418 and include the latest merged Git and TLS dependency fixes. ([#107](https://github.com/affromero/gitpane/pull/107), [#104](https://github.com/affromero/gitpane/pull/104), [#102](https://github.com/affromero/gitpane/pull/102), [#96](https://github.com/affromero/gitpane/pull/96))

## [0.17.1] - 2026-09-23

### Fixed
- Large diffs stay responsive while scrolling and clicking because text panes render only visible rows. ([#92](https://github.com/affromero/gitpane/pull/92), closes [#91](https://github.com/affromero/gitpane/issues/91)) Thanks @expoli for the report and implementation.
- Virtualized text panes keep wide characters visible at the content edge and fill tall viewports at the maximum scroll position, including after a height-only resize. ([#94](https://github.com/affromero/gitpane/pull/94), closes [#93](https://github.com/affromero/gitpane/issues/93))

## [0.17.0] - 2026-09-19

### Added
- Scrollable commit messages, file lists, and diffs show a thumb and `seen/total` counter when content overflows. Click the track to jump or drag the thumb to scrub. Theme tokens control each indicator's thumb and track. ([#89](https://github.com/affromero/gitpane/pull/89), closes [#86](https://github.com/affromero/gitpane/issues/86)) Thanks @expoli for the report and implementation.

### Fixed
- A long commit message no longer collapses the commit file list to one row. The list keeps one row per file while the diff keeps its share of the available space. ([#88](https://github.com/affromero/gitpane/pull/88), closes [#85](https://github.com/affromero/gitpane/issues/85)) Thanks @expoli for the report and fix.
- Changes-panel diffs stop at the final screenful instead of scrolling into blank rows. ([#89](https://github.com/affromero/gitpane/pull/89)) Thanks @expoli.
- Repositories deleted from disk disappear during the next local poll, including repositories whose `.git` entry was removed. ([`f3ae22f`](https://github.com/affromero/gitpane/commit/f3ae22f))
- Update rustls to 0.23.45 to resolve RUSTSEC-2026-0285. ([`dcb5371`](https://github.com/affromero/gitpane/commit/dcb5371), closes [#87](https://github.com/affromero/gitpane/issues/87)) Reported by @expoli.

### Changed
- Update dirs to 7.0.0 and ureq to 3.4.1. ([#83](https://github.com/affromero/gitpane/pull/83))
- Update actions/setup-python from 6 to 7. ([#84](https://github.com/affromero/gitpane/pull/84))

### Notes
- A pane stops at 65,535 wrapped rows because ratatui `Paragraph` scroll offsets use `u16`. The indicator reports the reachable end as `total/total`. ([#89](https://github.com/affromero/gitpane/pull/89))

## [0.16.1] - 2026-09-10

### Fixed
- Tests that require Git now skip when Git is absent and still fail when it is broken. CI covers restricted test environments. ([#80](https://github.com/affromero/gitpane/pull/80), [#77](https://github.com/affromero/gitpane/issues/77)) Reported by @DoomHammer.
- Repository commands ignore inherited Git hook variables so operations and tests target the intended repository. ([#80](https://github.com/affromero/gitpane/pull/80))
- Push and pull treat remote names as literal operands. Quoted command placeholders preserve filenames and refs without executing shell substitutions. ([#82](https://github.com/affromero/gitpane/pull/82))
- Adding or removing repositories updates filesystem watches, and older watcher builds cannot replace newer repository sets. ([#82](https://github.com/affromero/gitpane/pull/82))
- Untracked directories show nested file diffs. Discard works for selected staged additions before the first commit, and failed submodule queries surface errors. ([#82](https://github.com/affromero/gitpane/pull/82))
- Default file opening, revealing, and GitHub links use native Windows file and URL associations. ([#82](https://github.com/affromero/gitpane/pull/82))

### Changed
- Release publication requires successful CI, documentation, security, coverage, and secret scanning. CI tests extracted source packages, including tests without Git on Unix. ([#82](https://github.com/affromero/gitpane/pull/82))
- Shell templates with placeholders reject nested substitutions, heredocs, extended quoting, and escaped placeholders. Use a wrapper script for complex shell commands. ([#82](https://github.com/affromero/gitpane/pull/82))
- Update toml to 1.1.5 and the GitHub release action to 3.0.3. ([#79](https://github.com/affromero/gitpane/pull/79), [#78](https://github.com/affromero/gitpane/pull/78)) Thanks @dependabot.

## [0.16.0] - 2026-09-08

### Added
- Resize the commit message, changed files, and diff panes by dragging their borders. ([#68](https://github.com/affromero/gitpane/pull/68), closes [#67](https://github.com/affromero/gitpane/issues/67)) Thanks @expoli.
- Search incrementally in graph filters, the Changes pane, and a commit's changed files. Matching rows stay selected as results change, with Unicode-aware highlighting. ([#70](https://github.com/affromero/gitpane/pull/70), closes [#69](https://github.com/affromero/gitpane/issues/69)) Thanks @expoli.

### Fixed
- Bound libgit2 pack windows and object caches to keep large repositories from consuming excessive memory. ([#66](https://github.com/affromero/gitpane/pull/66), closes [#65](https://github.com/affromero/gitpane/issues/65)) Thanks @expoli for the report and fix.
- Repository additions and removals now synchronize across running instances without overwriting concurrent config changes. ([#72](https://github.com/affromero/gitpane/pull/72), closes [#71](https://github.com/affromero/gitpane/issues/71))
- File actions and diff previews treat filenames literally. Rename operations handle both paths, and discard refuses to overwrite a file recreated at the original path. ([#74](https://github.com/affromero/gitpane/pull/74), closes [#73](https://github.com/affromero/gitpane/issues/73))
- Late graph and GitHub responses cannot reopen closed details or show content from another repository or filter. Graph refreshes preserve pending updates and rebuild search matches. ([#74](https://github.com/affromero/gitpane/pull/74))
- Small terminal layouts and long Unicode error messages no longer crash the app. Commit messages remain readable in narrow layouts. ([#74](https://github.com/affromero/gitpane/pull/74))
- Status includes file-type changes and supports bare repositories. Pinned linked worktrees receive Git metadata updates. ([#74](https://github.com/affromero/gitpane/pull/74))
- Configured file openers use a directory as their working directory, review commands expand their base ref, and Windows launcher and watcher paths use compatible spellings. Removing one repository preserves others with the same name. ([#74](https://github.com/affromero/gitpane/pull/74))

### Changed
- Release builds validate the tag, Cargo versions, and matching release notes before building or publishing. ([#74](https://github.com/affromero/gitpane/pull/74))

## [0.15.1] - 2026-09-05

### Fixed
- The Changes pane no longer flickers between an untracked directory and every file it contains. All status refreshes now keep untracked directories compact. ([#64](https://github.com/affromero/gitpane/pull/64), closes [#63](https://github.com/affromero/gitpane/issues/63))

## [0.15.0] - 2026-08-29

### Added
- Submodule rows in the Changes panel can now be pinned to the repo list from the context menu: "Add to repositories" appears for unpinned submodules and swaps to "Remove from repositories" (with the same confirmation as the `d` key) once pinned. The menu is grouped with separators — mutations, inspect, graph, pin management — and adding a repo now jumps focus to the Repositories panel with the new row selected. ([`e0b93a5`](https://github.com/affromero/gitpane/commit/e0b93a5), [`2a4b1ce`](https://github.com/affromero/gitpane/commit/2a4b1ce))
- Pinned submodules nest under their parent repo in the list: they render as a dim `└ name` connector row directly below the parent in every sort order, instead of a long breadcrumb path sorted on its own. ([`2a4b1ce`](https://github.com/affromero/gitpane/commit/2a4b1ce), [`28a0614`](https://github.com/affromero/gitpane/commit/28a0614), [`c44f1d9`](https://github.com/affromero/gitpane/commit/c44f1d9))

### Fixed
- Removing a pinned repo that the root scan can never rediscover (a submodule inside another listed repo, or a repo outside every root) no longer appends its bare directory name to `excluded_repos`, where it substring-matched unrelated paths forever after. ([`2a4b1ce`](https://github.com/affromero/gitpane/commit/2a4b1ce))
- Quitting no longer leaves an in-flight git operation (and its `ssh`) running after exit; fetch, pull/push/submodule and file/worktree ops are killed as a process group on exit, force-quit, or timeout. Follow-up to the v0.14.0 fetch process-group kill, which only covered the fetch timeout path. ([#60](https://github.com/affromero/gitpane/pull/60), [#61](https://github.com/affromero/gitpane/pull/61), closes [#59](https://github.com/affromero/gitpane/issues/59)) Thanks @expoli.

## [0.14.1] - 2026-08-27

### Added
- One-line install without Rust tooling: `curl -fsSL https://raw.githubusercontent.com/affromero/gitpane/main/install.sh | sh` detects the platform, downloads the latest release binary, and installs it to `/usr/local/bin` (override with `GITPANE_INSTALL_DIR`; sudo only when the target dir is not writable). Replaces the four per-platform curl+tar blocks in the README.

### Fixed
- A local branch and the remote-tracking branch it tracks (e.g. `main` tracking `origin/main`) now appear as a single entry in the git graph's branch filter instead of two, and selecting it walks the graph from both the local and upstream tips, so commits fetched from the remote stay visible even when the view is narrowed to that branch. The collapse applies only when it is unambiguous: All-branches mode, remote-tracking upstreams only, and exactly one local tracking the upstream; remote-only views and untracked or shared upstreams keep their own entries. Thanks @expoli.

## [0.14.0] - 2026-08-26

### Added
- Native support for [herdr](https://herdr.dev), a terminal workspace manager for AI coding agents, as a first-class multiplexer alongside tmux. Inside a herdr pane, `o` opens a new herdr pane at the target directory and `v` reviews in a new herdr tab, with tmux-shaped placements (`split-window -h/-v`, `new-window`, `-t <pane-id>`) translated to herdr commands so existing configs keep working; tmux-only flags error instead of silently mis-launching. The `◉` liveness marker probes `herdr pane list` (preferring the foreground process's cwd), and `G` focuses the tab hosting the live pane. Nested setups resolve to the innermost multiplexer: tmux-inside-herdr picks tmux, herdr-inside-tmux picks herdr. herdr's output contract is strict: a response whose JSON shape drifts fails loudly in the logs instead of silently showing nothing live (tested against herdr 0.8.2). Thanks @expoli.
- The `Menu` key opens the context menu for the selected row in every panel, as a keyboard fallback for terminals and multiplexers (like herdr) that intercept right-click. Opt-in `[herdr] forward_right_click = true` additionally asks herdr to forward right-click gestures to gitpane's pane at startup; it defaults to off because herdr cannot report the current routing, so the forwarding persists after gitpane quits. Thanks @expoli.

### Fixed
- A repo fetch that times out is now killed as a process group, so the ssh child it spawned dies with it instead of lingering as an orphan that keeps the connection (and the repo's `.git` locks) alive. When process-group kill fails, gitpane falls back to killing the direct child. Thanks @expoli.

## [0.13.0] - 2026-08-19

### Added
- The git graph is now cached per repo: switching back to a repo that was recently viewed restores its built rows instantly instead of reopening the repository, re-walking up to 200 commits, and diffing trees for stats. The cache is keyed by repo path plus the build-shaping options (branch filter, first-parent, ref/author filters, stats toggle), invalidated when a status refresh shows the repo's rendered refs/HEAD moved (even for repos that aren't selected, so a later switch never resurrects stale rows), evicted least-recently-used with a bounded capacity, and bypassed by the explicit `g` reload and live worktree refreshes. Rendered graph rows are cached too: the stable part of each line (lane prefix, labels, id, message, author) is rebuilt only when the row, theme, label width, or search highlight changes, with the relative-time tail (and one clock read per frame instead of one per row) recomputed fresh every frame. Thanks @expoli.
- New `--cwd` flag scans the directory you are already standing in for repos for that run only, as a run-local override of `root_dirs` that is never written back to `config.toml` — unlike `--root`'s old behaviour, the override is stored separately and `save()` does not serialize it, so pinning/removing/rescanning a repo or committing a theme can't leak the override into the saved config. `--cwd` is a plain boolean (it resolves to an absolute `current_dir()`), so it doesn't swallow a following subcommand: `gitpane --cwd diagnostic` works, and explicit paths stay with `--root`. When both are given, `--cwd` wins. Thanks @expoli.

### Changed
- Repos now list their worktrees from startup instead of hiding them behind `w`. New users could not tell gitpane tracked worktrees at all until they found the key, and there was nothing to gain by hiding them: worktree data is already fetched for every repo on every status poll, so expanding costs no extra work. `w` still toggles, a collapse sticks for the session, and creating a worktree re-expands its repo so the new row is visible when it lands. Set `[ui] expand_worktrees = false` to start every repo collapsed, which is useful when many repos with many worktrees make the list too tall. Reported by @isaacimholt.

### Fixed
- A configured root dir that doesn't exist on disk is no longer silently skipped: the Repositories panel shows a persistent `root does not exist: <path>` hint above the list for the whole session, so a stale or mistyped `root_dirs` entry can't quietly shrink (or empty) the workspace with no explanation. Discovery itself is unchanged; previously only `gitpane diagnostic` surfaced it. Thanks @expoli.

## [0.12.0] - 2026-08-17

### Added
- `p` pulls and `P` pushes the selected repo or worktree from anywhere, lazygit-style, and the GitHub panel toggle moved from `p` to `=`. Modified keys (Ctrl/Alt combinations) never trigger the repo-mutating shortcuts, and the reserved-key documentation covers the new bindings. Thanks @expoli.
- Sleep-when-hidden now also applies outside tmux, superseding the v0.11.0 note that outside-tmux behavior was unchanged. With `watch.sleep_when_hidden = true` (the default), a session with no input for `watch.doze_after_secs` (default 120) drops to deep sleep: periodic polling, fetching, and watcher-driven refreshes all pause until the next input. Any deliberate input counts as presence (keys, mouse clicks and scrolls, paste, resize, focus changes), the idle timer wakes exactly once at the deadline instead of polling every 3 seconds, and the probe reports its state immediately on startup so a resumed session never sits stale. Thanks @expoli.

### Fixed
- Pull and push no longer hard-code `origin`. A branch with a configured upstream or push remote runs bare, so git's own config decides the destination, including renamed upstream branches; otherwise gitpane resolves the repo's real remote (`origin` when present, else the workspace's own remote, as in Gerrit and mirror setups). Submodule update-to-latest, GitHub owner/repo detection, and the review launcher's default-branch base follow the same resolution. Thanks @expoli.
- Quitting no longer hangs for tens of seconds while in-flight status queries drain on a large workspace. Mutating operations (pull, push, submodule updates) still complete before exit, with a status-bar notice and a second `q` as the force-quit escape, and a panic no longer reintroduces the hang or interrupts an in-flight pull mid-write. Thanks @expoli.
- Pasting no longer copies the clipboard content an extra time per paste event.

## [0.11.0] - 2026-08-15

### Added
- gitpane now sleeps when nobody is looking at it. Under tmux, a lightweight probe (one `tmux display-message` every 3 seconds) tracks whether the pane is visible and whether the session has seen input recently, and drives three states: awake (visible and recently touched: full polling), doze (visible but input-idle for `watch.doze_after_secs`, default 120: periodic local polls and fetches stop, while filesystem-watcher refreshes still land and a once-per-second heartbeat renders their results, so the display keeps tracking real changes), and deep sleep (detached session, background window, or zoomed away: everything stops, and watcher events are dropped or deferred). Waking refreshes immediately: the local poll fires at once, a root-directory change that happened while hidden is replayed, and the frame repaints; the fetch timer instead resumes on its normal cadence so switching to a pane never triggers a burst fetch of every repo. With many long-lived gitpane instances only the one on screen does any work, which cuts idle CPU (and battery) from a constant 15-20% per hidden instance to zero. Outside tmux behavior is unchanged; opt out with `watch.sleep_when_hidden = false`.

### Changed
- The tick, local-poll, and fetch timers now skip missed ticks instead of replaying them in a burst after the event loop stalls.

## [0.10.4] - 2026-08-12

### Added
- A repository focus mode, toggled with `f`, dims repositories other than the selected one while keeping the selected repository's worktree and stash rows bright. The help overlay now stays within the terminal when showing the additional command.

### Fixed
- A–Z and Z–A sorting now remains stable when watcher-driven discovery runs. Pinned and nested repositories no longer jump back to scanner basename order several seconds after an explicit sort.
- Repository discovery now preserves the selected repository when the discovered set changes instead of moving the selection to the first row.
- Stash messages remain readable in focus mode instead of using the same hardcoded gray appearance as dimmed rows.
- Updated `lru` to 0.18.2 to address RUSTSEC-2026-0253, a potential use-after-free in `LruCache::pop()` inherited through ratatui.

## [0.10.3] - 2026-08-06

### Changed
- Repo rows were redesigned around one aligned seam. Names and branches now form the only two aligned columns (the branch column sizes to the widest visible branch, capped to a third of the panel), and everything after the branch (stash and worktree toggles, ahead/behind arrows, submodule markers, fetch warning, live-session dot, changed-file count) packs tightly per row. A row's indicators sit right next to its branch instead of floating in reserved columns that most rows leave empty, and clicking the stash/worktree toggles still hits exactly the drawn cells.
- The default branch is dimmed instead of loud. `main` and `master` now render in a new `branch_default` theme color (DarkGray by default, overridable in custom themes), so a clean repo on its default branch reads as a quiet row and only deviating branches carry the branch color.

### Removed
- The `[ui] compact_repo_list` option. The new layout packs rows by default while keeping names and branches aligned, which covers what both of the old modes were for; a leftover key in an existing config is ignored and disappears the next time gitpane saves the config.

## [0.10.2] - 2026-08-06

### Added
- The file context menu gained "Copy path". Right-clicking a changed file now offers copying its absolute path (resolved against the active worktree, like Open folder) to the clipboard via OSC 52, so it works over SSH too.
- Status-bar toasts now pulse. A toast flashes its accent color every 150ms for its whole lifetime, so an `OK` or `ERROR` message no longer appears motionless in the bar and slips by unnoticed.
- A reverse-alphabetical sort mode. `s` now cycles A-Z, Z-A, then dirty-first, and every press shows a "sort: ..." toast in the status bar so the active mode is never a guess (previously the only indicator was a small label buried in the hint line, which truncates on narrow windows).
- Path completion in the add-repo input now shows its candidates. The first Tab extends what you typed to the longest common prefix and opens a menu above the input listing every matching directory; Tab and the arrow keys then move a visible selection through the list, and Esc closes the menu before it closes the input. Previously Tab silently replaced the input with the first match and cycled through the rest blindly.

### Changed
- Sorting now applies to the whole list. Manually added (pinned) repos used to stay grouped at the top in every sort mode, which read as sorting being broken for them, and made uppercase names like `Presentations` look like they were jumping the alphabetical queue. Pinning now only controls persistence (the repo survives rescans and restarts); position comes from the active sort, case-insensitively, like every other row.

### Fixed
- The selected repo no longer jumps when the list changes around it. Sorting with `s` used to reset the selection to the first row, and a background status refresh that added worktree rows to an expanded repo above the selection shifted it onto a different row entirely. The selection is now anchored to the repo itself (and its specific worktree or stash row) across sorts, status refreshes, discovery, and rescans; if the selected worktree disappears the selection lands on its parent repo, not a random neighbor.
- Manually added repositories no longer vanish after a restart or rescan. A sparse config file earlier in the search order (for example a hand-created `~/.config/gitpane/config.toml`) silently shadowed the full config holding `pinned_repos`; loading still picks one file and never merges, but `gitpane diagnostic` now lists any shadowed config and warns about it by name. Separately, a bare repository (`HEAD` at the top level, no `.git`) passed the add validation but was dropped by the next discovery pass; adding and discovery now share one predicate, so anything you can add survives every rescan. A failed config save also only reached the log file while the repo looked pinned; it now shows a "save failed" toast in the status bar.
- Adding a repo gives feedback instead of failing silently. A path that is not a git repository keeps the input open with the error shown inline (previously the input closed and the error went to a log file nobody watches), an empty `.git` directory is rejected up front, adding an already-listed repo selects its row instead of creating a duplicate, and added paths are canonicalized so a symlinked or trailing-slash spelling cannot duplicate the repo on the next rescan.
- `gitpane update` no longer claims success without updating. The version check reads the GitHub release, which appears minutes before the matching crates.io publish lands; in that window a bare `cargo install gitpane` silently kept the old version while the command printed "Updated successfully". The install now pins the announced version, so it either installs exactly that version or fails with a note that the release may still be propagating.

## [0.10.1] - 2026-08-05

### Fixed
- Repo rows no longer render stray gaps. Moving the breadcrumb label to the front of the row in 0.10.0 left the branch field padded to a fixed minimum that no longer aligned anything, so short branches dragged dead space and the status indicators landed at a different column on every row. Rows now pack with single spaces by default; set `[ui] compact_repo_list = false` to pad names and branches to the widest visible entry instead, so branches and indicators form straight vertical columns. Clicking the stash/worktree toggles also hits exactly the drawn cells now (the hit-test ranges were one column left of the glyphs).

## [0.10.0] - 2026-08-05

### Added
- Repositories managed by Google's `repo` tool are now discovered. A configured root containing a `.repo/project.list` contributes every listed project to the repo list, re-read on each scan so the list tracks `repo sync`, with the `.repo` metadata tree itself excluded from the walk. Repo rows are now labeled with their path relative to the configured root that contains them, middle-ellipsized to fit, so identically named projects from different workspaces stay distinguishable, and both sort orders group rows by that path. Thanks @expoli.
- The commit diff now follows the highlighted file in the graph panel. Clicking a commit opens its changed files and shows the first one's diff immediately, and moving through that list with `j`/`k`, a click, or the scroll wheel brings each file's diff along, once the highlight has been still briefly so holding a key does not read a diff for every file it passes. The diff pane takes the keyboard only after you focus it with `Enter` or a click inside it, so `j`/`k` keep moving between files while it is merely on screen; `Esc` then leaves the diff first, and dismisses the file list and the pane after that. Clicking the commit that is already open no longer reloads it, so a double click keeps the file you picked. Thanks @expoli.

### Fixed
- Copying from the graph context menu no longer dies immediately on Wayland or X11. `App` now keeps a long-lived `arboard::Clipboard` alive between copies instead of dropping it after each call, so the platform backend keeps serving the selection until something else replaces it. Thanks @expoli.

## [0.9.1] - 2026-07-14

### Added
- Custom keybindings. Define `[[keybindings]]` blocks in the config to bind a single key to a shell command that runs against the selected repository or worktree. Each binding takes a `key`, a `command` where `{path}` expands to the target directory, an optional `placement` that reuses the `[open]` vocabulary (`command`, `inline`, `ask`, `split-window`, `new-window`), and an optional `desc` shown in the `?` help overlay. Keys already claimed by the built-in global actions stay reserved, a key a panel uses for navigation can be bound but then stops navigating that panel, and `gitpane diagnostic` lists the bindings that were loaded so a key that does not fire is easy to trace.
- CI status on GitHub pull request rows. Each PR in the GitHub panel now shows its rolled-up checks result, fetched through `gh`'s `statusCheckRollup`: a green `✓` when checks passed, a red `✗` when any failed, and a yellow `●` while checks are still running. A PR with no checks shows nothing, and issues are unaffected. Failure takes precedence over a still-running or passing check, matching how GitHub itself summarizes a mixed run.
- Right-click graph commits for quick actions including copying commit hashes, opening changed files, search, branch collapse, and graph filters. Filters can include or exclude branches, authors, refs, and first-parent view settings with visible all/none/invert controls and mouse or keyboard navigation.

## [0.9.0] - 2026-07-09

### Added
- A GitHub panel that shows the selected repository's open issues and pull requests, fetched through the `gh` CLI so it reuses gh's authentication and needs no token of its own. It appears as an optional fourth panel only when the selected repository has a github.com origin with open items, and stays out of the way otherwise; press `p` to force it open on any repository, and turn it off entirely with `[github] enabled = false`. Select an item and press Enter to preview its body and comment thread, and for a pull request its file changes, then Enter again to open it in the browser. `c` cycles the list between open, all, and closed items, and the panel resizes by dragging its border like the others. When `gh` is missing, the origin is not on github.com, or the network is down, gitpane keeps its usual three panels with a clear message.

### Changed
- Darkened the selected-row background across the repository, changes, and GitHub panels so a selected row's title and dimmed metadata stay legible.
- Updated crossbeam-epoch to 0.9.20 to clear RUSTSEC-2026-0204, an invalid pointer dereference advisory pulled in transitively through the directory walker.
- Updated ratatui to 0.30.2 and the ignore crate to 0.4.27.

## [0.8.2] - 2026-06-30

### Added
- Right-click a changed submodule in the Changes panel and choose "Open in graph" to point both the changes and commit graph panels at the submodule's own repository. The graph then shows the submodule's history and the panel shows its own changed files, instead of staying pinned to the parent. An uninitialized submodule reports that it is not initialized rather than opening an empty graph, and selecting any repository row returns to the parent view. Submodule rows still offer only Open, Open folder, and Open in graph, never stage or discard.

### Fixed
- An active worktree or submodule context now stays in control of the detail panels during a sort, rescan, or graph reload. Previously these could reload the selected parent repository over the active context and leave the changes and graph panels showing different repositories.

### Changed
- Updated anyhow to 1.0.103 to clear RUSTSEC-2026-0190, an unsoundness advisory affecting `Error::downcast_mut`.

## [0.8.1] - 2026-06-29

### Added
- Right-click a file in the Changes panel to open a context menu with Stage, Unstage, Discard, Open, and Open folder. Stage and Unstage are gated by what the file actually supports: a worktree change can be staged, a staged change can be unstaged, and a partially staged file offers both. Discard is confirmation gated and restores a tracked file (or deletes an untracked one). Open launches the file through the configured `[open]` command, or the OS default app when none is set, and Open folder reveals the file in the system file manager. File operations run against the active worktree's tree when a worktree is selected, mirroring the diff view, while the parent repository row refreshes afterward. Submodule rows offer only Open and Open folder.

### Fixed
- Releasing no longer fails to reach crates.io silently. The publish step swallowed every error (including an expired token's 403 Forbidden) yet still reported success, so v0.7.15 and v0.8.0 were tagged and built but never published. The step now fails the job on real errors and treats only an already-published version as a skippable no-op.

## [0.8.0] - 2026-06-26

### Added
- Open a repo or worktree with `o`. It opens the selected row in a new tmux pane (a shell in its directory) or runs a configurable `[open]` command such as a GUI editor. Where it runs is configurable through `placement`: a tmux split or new window (with right-of, below, or a named target), inline in the current terminal, or an interactive picker chosen at launch. When gitpane is not running inside tmux, a tmux placement falls back to running the command inline.
- Review the selected repo or worktree's diff with `v`. It runs `[review] command` (default `git diff {base}...HEAD`) in a new tmux window. The base ref comes from `[review] base` or the repository's resolved default branch; when neither resolves, gitpane shows a clear error instead of running a doomed diff.
- Create and remove linked worktrees from gitpane, via both the key bindings and the context menu. Creation makes the worktree on a new branch under `[worktree] dir` (or as a sibling of the repo). Removal is confirmation gated and runs `git worktree remove` without `--force`, so git refuses to delete a dirty or main worktree and no work is lost.
- Mark repositories and worktrees that have a live tmux pane cwd'd inside them with a `◉` indicator, so you can see at a glance where an agent or shell is parked. The marker is tmux only and shows nothing when tmux is unavailable.
- Go to a repo's live tmux session with `G` (or the context menu). gitpane auto-detects your terminal and opens the session in a new tab (WezTerm, kitty, GNOME Terminal, Konsole) or a new window (Ghostty, Alacritty), so the current view is never replaced and there is no in-place switch to get stranded by. The terminal table is data driven and documented, and `[goto] command` overrides it for any other terminal.

### Fixed
- Typing accented or multibyte characters, and pasting, in the path input used by Add repo and New worktree no longer panics. The cursor now advances by whole characters, and bracketed paste is inserted at the cursor.

## [0.7.15] - 2026-06-22

### Fixed
- Right-clicking a linked worktree row now opens the context menu, so a worktree can be pulled, pushed, refreshed, copied, or opened in the git graph directly. Previously the menu appeared only on top-level repository rows, so worktrees had no way to run these actions. Each operation runs in the worktree's own directory against its branch (`git -C <worktree> ... origin <branch>`), while the parent repository row shows the spinner and refreshes afterward so the worktree's ahead/behind counts stay current. Submodule actions stay hidden on worktree menus.
- The changes panel for an active worktree now refreshes immediately after a pull or push, instead of lagging until the next background status poll.

## [0.7.14] - 2026-06-09

### Added
- The submodule tag in the Changes panel now shows which branch the submodule is on (`@<branch>`, or `@detached` for a detached HEAD, which is git's default after `submodule update`), so a dirty or modified submodule tells you where the change lives. It also gains a `↛main` warning when the pinned submodule commit is reachable from a remote but not from the submodule's default branch (`origin/HEAD`, falling back to `origin/main`/`origin/master`), meaning it still needs a merge there. The warning stays silent when no default branch resolves, so it never fires on a false positive. The existing `⚠unreach` (commit on no remote) still takes precedence, while `↑N` (ahead of upstream) and `↛main` compose, e.g. `[sub: +commit @feature ↑3 ↛main]`.

## [0.7.13] - 2026-06-07

### Fixed
- Adding a git submodule or linked worktree with the `A` key no longer removes it from the list almost immediately. A submodule stores its `.git` as a pointer file (`gitdir: <path>`) instead of a directory, so repository discovery did not recognize it as a real repo and pruned the pinned entry on the next filesystem rescan. Discovery now resolves the `gitdir:` pointer (absolute, or relative to the working tree) and looks for `HEAD` at the referenced git directory, so pinned submodules and worktrees persist.

## [0.7.12] - 2026-06-05

### Fixed
- The commit graph now refreshes when a commit or push lands on a branch other than the selected repository's checked-out HEAD, including commits made in linked worktrees whose branches share the repository's refs. Previously the change check only looked at the checked-out branch, so a commit on any other branch (a common case when several worktrees commit locally) left the graph stale until you switched repositories and back. The reload still fires only when a rendered ref actually moves, so it adds no extra graph rebuilds on ordinary file edits.

## [0.7.11] - 2026-06-03

### Fixed
- The commit graph no longer freezes for a repository when a background graph build aborts unexpectedly. A guard now releases the in-flight load latch and replays any coalesced reload, so the graph keeps updating on commit and push instead of going stale until you switch repositories and back. Repeatedly failing builds are capped with bounded auto-retry so they cannot rebuild on every file-watcher event, and a stale build result can no longer overwrite a freshly loaded graph.

## [0.7.10] - 2026-06-01

### Added
- Build-time version override via the optional `GITPANE_BUILD_OVERWRITE_VERSION` environment variable, so packagers can stamp a custom version such as a git commit hash into the reported version. Empty values fall back to the Cargo package version, and `gitpane update` still compares against the base version. The new `--version` / `-V` flags print it. Thanks to @0x61nas.
- Clearer messaging when the `git` binary is not available on the PATH.

### Fixed
- The gitignore watcher test no longer requires the `git` CLI, so the suite passes in pure build environments without git installed (reported by @DoomHammer).
- Change badges now render on worktree rows.

## [0.7.9] - 2026-05-31

### Changed
- Tightened the minimum `tokio` and `tracing-subscriber` versions to patched releases so dependency status tools do not report vulnerable semver ranges.

## [0.7.8] - 2026-05-31

### Added
- Public library target and docs.rs metadata so published package docs build with warnings denied.
- Docs workflow plus a pre-push `cargo doc` hook.

### Changed
- Updated direct dependencies `git2`, `strum`, and `toml`, clearing the outdated direct dependency set reported by deps.rs.
- README badges are grouped into separate check, package health, and project metadata rows with matching Shields styling.

### Fixed
- Adapted graph and status code for the `git2` 0.21 shorthand and summary APIs.

## [0.7.7] - 2026-05-30

### Added
- New `gitpane diagnostic` command prints a copyable report with version, platform, config source, scan roots, watcher settings, graph settings, discovered repo count, missing roots, and warnings for settings that can raise CPU usage. `gitpane diagnostics` is accepted as an alias.

### Changed
- Nested worktree directory watching is now opt in via `[watch] watch_worktree_dirs = true`. The default is `false`, so Linux inotify stays quiet in workspaces with busy generated or training files. Git metadata and repo roots are still watched, and the existing local poll continues to catch nested file changes.
- Watcher triggered status refreshes are capped by `[watch] refresh_cooldown_ms`, default `5000`, so repeated file events cannot start back to back status walks for the same repo.
- Background local status checks no longer recursively expand untracked directories. Explicit refresh with fetch keeps the deeper untracked listing behavior.
- The TUI no longer redraws every 250 ms while idle. Ticks now handle lightweight message expiry, and renders are driven by input, polling, watcher changes, resize, and status updates.

### Fixed
- Busy Linux workspaces no longer peg a full core in `notify-rs inoti` when tracked files are written continuously under large repos. On the repro server, current CPU dropped from roughly one saturated core to about 10 to 16 percent, and in flight watcher refresh markers dropped to single digits over a 90 second sample.
- Repo status updates that only change the file list no longer reload the commit graph. Graph reloads are limited to branch, HEAD, ahead or behind, and stash changes, with an in flight guard to coalesce overlapping graph loads.
- TUI redraws now start from a blank buffer, and tracing is silent by default unless `GITPANE_LOG`, `RUST_LOG`, or `GITPANE_LOG_FILE` is set. This prevents stale panel titles/content and info log lines from appearing inside the alternate-screen UI.

## [0.7.6] - 2026-05-30

### Fixed
- Startup no longer hangs on large checkouts. The filesystem watcher walked every directory under each repo (honoring only the name-based `watch_exclude_dirs`), so it descended gitignored trees like `data/`, `.venv/`, and `__pycache__/`. On an ML workspace that is over a million files and tens of thousands of inotify watches, all installed synchronously before the UI could paint. The watcher now walks with the `ignore` crate, respecting `.gitignore`, `.git/info/exclude`, and the global gitignore, so ignored trees are never walked or watched (changes inside them never affect `git status` anyway). The repo's own `.git` is pruned from the working-tree walk and re-watched selectively (its top-level files plus `refs/`) so commit, checkout, and branch updates still trigger a refresh. On one workspace this cut the walk from roughly 1.14M files to 4.4k, and watches from about 13.7k to 779.
- `Ctrl+C` now quits gitpane. It was bound nowhere, so only `q` exited; combined with the blocking startup walk above, a slow launch looked like a process that ignored `Ctrl+C` (keystrokes were buffered but never processed, and there was no `Ctrl+C` binding even once they were). Raw mode clears the terminal's `ISIG`, so `Ctrl+C` arrives as a key event rather than `SIGINT`; it is now handled globally, ahead of any overlay or panel routing.

### Changed
- The filesystem watcher is now built on a background thread instead of synchronously during launch, so the UI is interactive immediately even while watches are still being installed. The periodic local poll covers the brief window before the watcher comes online. A `filesystem watcher ready: N repos in <elapsed>` line is logged at info level (visible via `GITPANE_LOG` / `GITPANE_LOG_FILE`).

## [0.7.5] - 2026-05-29

### Fixed
- Repo discovery now ignores empty `.git` directories (no `HEAD` file). A bare `mkdir .git` left over from an aborted clone, or any other stray empty `.git/` placeholder, would otherwise get treated as a real repo: every file change anywhere under the parent (commonly the configured `root_dirs` itself, e.g. `~/Code/`) routed to that "repo" via the watcher's classifier, `Repository::open` failed on each status query, and the status bar filled with an infinite stream of red `Failed to query: NotFound` toasts. The phantom is now skipped at discovery time, both for pinned repos and for root-dir scanning.

### Added
- `GITPANE_LOG_FILE=/path/to/log` redirects all `tracing` output to a file instead of stderr. Useful for capturing watcher warnings and `Action::Error` toast text while the TUI is occupying the screen. `GITPANE_LOG=...` is also accepted as a namespaced alias for `RUST_LOG`.
- `just deploy-remote` and `just run-remote` recipes: rsync the source to an ssh host, build there, install over `~/.cargo/bin/gitpane`, and (for `run-remote`) launch in a detached tmux pane with `GITPANE_LOG_FILE` set, then print the captured log. Override `HOST=` / `REMOTE=` / `SECS=` on the command line. Intended for fast iteration against a workstation without going through a release cycle.

## [0.7.4] - 2026-05-28

### Fixed
- Watcher no longer descends into symlinks (e.g. a Wine prefix's `dosdevices/z:` -> `/`), so it stops emitting permission warnings for root-owned paths like `/tmp/systemd-private-*` that happen to live under a tracked repo. The watcher walks each repo itself with walkdir, installing one non-recursive notify watch per real directory while skipping symlinks and `watch_exclude_dirs` entries before they ever hit inotify.
- Deleting a tracked repo (e.g. `rm -rf <repo>` or `rm -rf <repo>/.git`) no longer surfaces a `Failed to query: ...` toast. The watcher-triggered `RefreshRepo` now detects the missing `.git` and fires `DiscoverNewRepos` instead, so the repo simply drops out of the list.

## [0.7.3] - 2026-05-23

### Added
- Repo list auto-rescans when a new git repository appears or vanishes under any configured `root_dirs`, so a fresh `git clone ~/Code/foo` shows up automatically without pressing `R`. Each configured root is watched with a non-recursive notify watch; events that match the direct child of a root (and are not already inside a known repo) fire an idempotent `DiscoverNewRepos` action.
- New `[watch] discovery_cooldown_secs` config key (default `5`) coalesces FS event storms during `git clone` so the rescan does not thrash; a single trailing-edge fire still picks up repos finishing mid-burst.
- Git graph now renders `stash@{n}` labels on the commit each stash was created on, themed via the new `graph.stash_label` color so stashes read consistently across the repo list and the graph. Orphaned stashes (parent commit no longer reachable from any branch) still appear because the parent oid is pushed into the revwalk as its own seed.

### Fixed
- Pressing `R` (manual `RescanRepos`) now also rebuilds the filesystem watcher, so newly discovered repos actually get watched. Previously the watcher was created once at startup and held as a function-local binding, so post-rescan repos went unwatched until restart.
- Clicking the stash chevron toggles the stash subtree even when the repo also has worktrees. The mouse handler now hit-tests `mouse.column` against each indicator's range, routing the click to whichever chevron was clicked. Clicks elsewhere on the row keep the previous worktree-first fallback.
- `rebuild_watcher` keeps the previous watcher alive when constructing a new one fails, instead of silently going unwatched after a transient notify error.

## [0.7.2] - 2026-05-22

### Fixed
- Graph worktree marker (`⌂` prefix on worktree branch labels) now matches the repo-list worktree color: amber (`Color::Indexed(214)`) in the default theme, Orange3 (`Color::Indexed(172)`) in the muted preset. Previously the graph kept the pre-0.7.1 `Magenta` (default) and `Indexed(133)` (muted) values, so the same worktree showed up amber in the repo list and magenta in the graph.

## [0.7.1] - 2026-05-21

### Added
- In-app theme picker: press `t` from any panel to open a modal list of every available theme (built-in + custom), preview live as you cycle, Enter to persist, Esc to revert
- `gitpane --theme <name>` CLI flag to override the active theme for a single run without touching `config.toml`
- `gitpane themes` subcommand prints all available themes with a marker on the currently-resolved one
- Expandable stash subtree on the repo row: press `S` to toggle a `▶/▼ $N` chevron and list each `stash@{n}` underneath, mirroring the existing worktree UX. Click on an already-selected repo with stashes (and no worktrees) also toggles

### Changed
- Default-theme color split: worktree indicators move from `Magenta` to `Color::Indexed(214)` amber/gold; stash moves from `Color::Indexed(67)` steel blue (too close to the Cyan branch) to `Color::Indexed(127)` dark magenta
- `muted` preset tracks the new color split (Orange3 for worktree, Plum4 for stash)
- Release workflow now extracts the per-version `CHANGELOG.md` section and passes it to GitHub Release as the body, so future releases never ship with an empty body

## [0.7.0] - 2026-05-21

### Added
- Stash indicator on the repo row (`$N`) when a repo has stashed work; legend entry next to the existing markers
- Themeable colors: every UI color now reads from a centralized `Theme`. Pick a built-in via `theme = "default"` or `theme = "muted"` in `config.toml`, or set `theme = "<name>"` to load a custom file from `<config_dir>/gitpane/themes/<name>.toml`
- `muted` preset built for dark terminals where the default `Light*` colors feel too bright

### Fixed
- Repo list now counts ahead commits for branches without an upstream (freshly-created local branches with remote refs present), matching `git log HEAD --not --remotes` semantics
- Submodule unpushed-commit counts also benefit from the new no-upstream walk

## [0.6.2] - 2026-05-09

### Fixed
- Submodule status tests no longer depend on the host's git config or default branch name — they now run reliably in pure CI environments

## [0.6.1] - 2026-05-08

### Fixed
- Config files under `$XDG_CONFIG_HOME/gitpane/config.toml` and `~/.config/gitpane/config.toml` are now discovered on every platform before falling back to the platform-native config path
- `GITPANE_CONFIG` now works as an exclusive config-file override and save target
- Config saves now write back to the loaded file, or to the selected override/default path when starting from built-in defaults

### Documentation
- Documented config lookup order, save behavior, and startup config-path logging

## [0.6.0] - 2026-05-07

### Added
- Warn when a submodule pointer or commits are unpushed: surfaces the classic footgun where a parent commit pins a submodule oid no remote can resolve
- File row tag `[sub: +commit ⚠unreach]` / `[sub: ↑N]` composes orthogonally with the existing dirty/modified/uninitialized states
- Red `⇡` glyph on the repo row alongside the existing `◈` dirty-submodule marker
- Status-bar legend entry for `⇡` next to the push/pull symbols
- Config toggle `[submodules] warn_unpushed = false` to silence the warning (default `true`); independent of `ignore_dirty`

### Changed
- Detection is local-only: submodule branch ahead-of-upstream count plus reachability of the parent's recorded oid from any of the submodule's `refs/remotes/*` refs — no extra `git fetch` per submodule
- `SubmoduleInfo.state` is now `Option<SubmoduleState>`; a submodule may appear in the list because of a warn signal even when it has no dirty/modified state
- Dropped the long-unused `_ignore_dirty_subs` argument from `RepoList::new`

## [0.5.3] - 2026-04-18

### Fixed
- Git graph now live-reloads while a worktree row is selected — new commits made inside the worktree appear on the next `PollLocal` tick instead of requiring a manual re-select

## [0.5.2] - 2026-04-14

### Added
- Worktree changes now update in real time — `PollLocal` re-queries the active worktree on each tick so file modifications appear automatically in the Changes panel

## [0.5.1] - 2026-04-13

### Fixed
- Clicking an already-selected repo row now toggles worktree expansion (previously only the `w` key worked)
- Worktree changes no longer flash and disappear — repo status polls no longer overwrite the Changes panel while a worktree is being viewed

## [0.5.0] - 2026-04-13

### Added
- Collapsible worktree entries in the repo list: repos with linked worktrees show a `▶N` / `▼N` toggle icon — press `w` to expand and see each worktree branch listed below the parent repo
- Selecting a worktree entry shows its changed files in the Changes panel with full diff support
- Git graph loads from the selected worktree path for branch-specific history
- `gitpane update` self-update subcommand for easy in-place upgrades

### Changed
- Worktree data now includes full details (name, path, branch) collected via the git2 API, replacing the previous simple count

## [0.4.1] - 2026-04-01

### Added
- Fetch failure indicator: repos show a dim `⚠` when `git fetch` fails (auth, network, timeout), so stale ahead/behind counts are visible

### Fixed
- Repos no longer get stuck with a permanent spinner when a status query fails (`git_op` is now cleared on error via `StatusQueryDone`)
- RAII `StatusGuard` ensures `pending_status` is cleaned up even if a spawned task panics
- RAII `GitOpGuard` ensures push/pull/submodule operations reset `git_op` on panic
- Rapid file/commit navigation no longer shows stale diffs (generation counters on `DiffLoaded`, `CommitFilesLoaded`, `CommitDiffLoaded`)
- Background `git fetch` now has a 30-second timeout — hung remotes no longer block all polls indefinitely
- Startup status queries now go through the shared semaphore, preventing unbounded thread bursts on launch

### Changed
- Repos are now identified by path (`RepoId`) instead of positional index, fixing a class of bugs where add/remove/sort/rescan could apply status to the wrong repo or corrupt tracking state
- Watcher uses path-based routing — no longer needs rebuilding when repos are added or removed
- `RescanRepos` clears `pending_status`/`dirty_repos`; `RemoveRepo` cleans up tracking sets

## [0.4.0] - 2026-03-18

### Added
- Full dirty submodule awareness: detects Modified (pointer changed), Dirty (uncommitted local changes), and Uninitialized states
- `◈` badge in repo list when any submodule has a non-clean state
- `[sub: +commit]`, `[sub: ~dirty]`, `[sub: -uninit]` annotations in the file list with LightMagenta styling
- Submodule-aware diff panel: shows `git diff` for dirty workdirs, commit log for pointer changes
- Context menu actions: "Sub: update --init", "Sub: sync", "Sub: pull latest"
- Config toggle `[submodules] ignore_dirty = true` to suppress submodule noise entirely

## [0.3.11] - 2026-03-16

### Fixed
- Clicking files in the commit detail panel did nothing (click coordinates were offset by the message block height)
- Commit message in detail panel was not scrollable when longer than the visible area
- Commit message block now always shows at least one line, even in small terminals

## [0.3.10] - 2026-03-16

### Added
- "Pull --recurse-submodules" option in context menu, shown only for repos that have submodules

## [0.3.9] - 2026-03-16

### Added
- Full commit message displayed in detail panel when clicking a commit in the git graph (previously only showed OID and file list)

## [0.3.8] - 2026-03-14

### Fixed
- Graph not updating after `git gc` or packed-ref operations (watcher now monitors `.git/packed-refs`)
- Graph not refreshing when switching back to gitpane from another terminal (FocusGained now triggers a refresh)
- Graph staying stale after closing commit details when data arrived while the detail panel was open
- Stale graph results from a previous repo overwriting the current view on fast repo switching (generation counter guards)
- Watcher dedup dropping changes that arrived during an in-flight status query (dirty-repo retry on completion)

## [0.3.7] - 2026-03-13

### Added
- Adaptive split direction for diff/detail panels: inner splits use vertical (top/bottom) layout when the terminal is wide enough for side-by-side panels, preventing unreadably cramped content

## [0.3.6] - 2026-03-12

### Fixed
- Git graph panel was blank after the 0.3.5 performance optimisation: the render loop was still reading from `self.rows` (cleared by the fast path) instead of `display_rows()`, producing zero list items

## [0.3.5] - 2026-03-11

### Fixed
- High CPU usage when monitoring many repos: poll operations now limited to 4 concurrent tasks via semaphore
- Duplicate status queries for the same repo are skipped when one is already in-flight
- Watcher no longer triggers refreshes for events inside node_modules, target, .build, dist, vendor, .venv, __pycache__, .next, or Pods directories
- Git graph no longer clones ~200 rows on every refresh when no branches are collapsed

### Documentation
- Added all keybindings to README
- Documented all configuration parameters

## [0.3.4] - 2026-03-02

### Added
- Confirmation dialog when removing a repo (`d` key) to prevent accidental removal

### Fixed
- Release badge now resolves correctly (switched from github/v/release to github/v/tag)
- Added crates.io downloads badge to README
- Updated README test count (17 → 90)

## [0.3.2] - 2026-02-26

### Added
- Version display in status bar

### Changed
- Improved VHS demo recordings for readability

## [0.3.1] - 2026-02-26

### Changed
- Help overlay (`?`) now shows context-aware keybindings per focused panel (Repos, Changes, Graph) with global keys always visible
- Added missing keybindings to help: `a` (add repo), `d` (remove), `s` (sort), `R` (rescan), `g` (git graph)

## [0.3.0] - 2025-02-25

### Added
- DAG-based branch collapse/expand (`c` key): computes branch segments from parent OIDs instead of visual lane positions, correctly handling lane reuse, interleaved commits, and unlabeled merged branches
- Main trunk protection: pressing `c` on the main branch no longer collapses the entire history
- Horizontal scroll for git graph (`h`/`l` keys + scroll wheel)
- Search/filter commits with `/` key, `n`/`N` to navigate matches
- First-parent mode toggle with `f` key
- Relative timestamps and deterministic author coloring
- Git tag display in graph labels (LightYellow color)
- Horizontal merge/fork lines and lane crossings in git graph
- Diff stats per commit (+N/-M) with async two-stage loading
- Dynamic row truncation to fit panel width
- `?` help overlay with keybinding reference
- Update checker with notification overlay
- Click branch labels to toggle branch visibility

### Fixed
- Diff view in changes panel now clears when files are staged (`git add`) or repo status changes
- Graph reloads no longer interrupt commit detail inspection
- Error/success messages clear after timeout

## [0.2.0] - 2026-02-24

### Added
- Branch labels on commit graph: colored tags on tip commits showing branch names
- Multi-branch graph walking: all branches visible, not just HEAD
- HEAD branch marked with green `*` prefix, worktree branches with magenta `⌂`
- Remote branches shown in red, local in cyan, comma-separated in parentheses
- Long branch names truncated with `…` (configurable `label_max_len`)
- `[graph]` config section: `branches` filter (`all`/`local`/`remote`/`none`) and `label_max_len`
- Merge commits rendered with dimmed message text (VS Code style)

### Fixed
- Clicking first item in Changes or Git Graph panels no longer triggers panel resize

## [0.1.3] - 2026-02-24

### Added
- Separate local (5s) and remote fetch (30s) poll timers, configurable via `watch.poll_local_secs` and `watch.poll_fetch_secs`

### Fixed
- Auto-refresh after commits, pulls, and checkouts (watch key `.git/` files like HEAD, index, refs/)
- Skip polling repos with active git operations to avoid conflicts

## [0.1.2] - 2026-02-24

### Added
- Drag panel borders with mouse to resize in both vertical and horizontal layouts
- Thick visual seam borders to signal draggable panel boundaries
- Linked worktree count per repo (`⎇N` indicator) for agentic AI workflows

### Fixed
- Eliminated idle CPU burn: render-on-demand instead of constant frame timer
- Fixed filesystem watcher feedback loop (`.git/` changes no longer re-trigger queries)
- Removed network fetch from watcher-triggered refreshes (local-only for speed)
- Replaced animated braille spinner with static `~` indicator for git ops
- Panel titles preserved when resizing in vertical layout mode

## [0.1.1] - 2026-02-24

### Added
- Spinner indicator during git push/pull/rebase operations
- Success toast message after git operations complete

### Fixed
- Sanitize git error messages to single line for status bar display
- Vendored OpenSSL for cross-platform builds

## [0.1.0] - 2026-02-24

### Added
- Three-panel TUI: Repositories, Changes, Git Graph
- Lane-based git commit graph visualization
- Mouse support: click to select, right-click context menus, scroll
- Double-click file to open split diff view
- Commit detail: click graph row to see files and diffs
- Add repos via `a` keybinding with path input and tab completion
- Remove repos with `d`, sort cycling with `s`
- Push/pull/rebase from right-click context menu
- Filesystem watching for live status updates
- Ahead/behind indicators with upstream tracking
- Copy to clipboard with `y` (OSC 52)
- Rescan repos with `R` to re-discover and clear exclusions
- CI/CD with GitHub Actions
