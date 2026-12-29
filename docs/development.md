# Development, Testing, and Benchmarks

Back to [README](../README.md). See also [AGENTS.md](../AGENTS.md) for contributor guardrails and testing policy.

## Common Commands

```bash
just run           # Build and run
just test          # Run full test suite
just fmt           # Format code
just lint          # Run clippy with warnings denied
just audit         # Run cargo-audit security advisory checks
just coverage      # Generate lcov.info with cargo-llvm-cov
just docs          # Build rustdoc with warnings denied
just ci            # fmt + lint + docs + test
```

Optional tooling for the full local suite:

```bash
cargo install cargo-audit cargo-llvm-cov
```

### Pre-commit hooks

```bash
brew install pre-commit        # or: pipx install pre-commit
pre-commit install             # installs pre-commit and pre-push hooks
pre-commit run --all-files     # optional one-time full check
```

The pre-commit hook runs file hygiene, TOML/YAML checks, `cargo fmt`, `cargo clippy`, and repository layout/size checks. The pre-push hook runs tests, audit, docs, and coverage.

## CI and Test Environment

CI runs formatting, clippy, MSRV (1.95.0), docs, tests, VS Code VSIX builds, and release validation across Linux, macOS, and Windows. Security (`cargo-audit`), coverage (`cargo-llvm-cov`), and dead-code checks run in dedicated workflows.

- Install `git` on `PATH` for full integration coverage (`sh` and `sleep` are also required on Unix). Missing Git causes CLI tests to return early with a skip reason visible under `--nocapture`; broken Git fails tests.
- Linux and macOS CI run `python3 scripts/check_test_environment.py`, which executes every test binary with only `sh` and `sleep` on the child `PATH` to catch accidental Git dependencies (for Nix packages with full coverage, add `git` to `nativeCheckInputs`).
- Repository-scoped Git subprocesses clear inherited hook variables (`GIT_DIR`, `GIT_INDEX_FILE`, etc.) so running under a Git hook cannot redirect commands into the calling checkout.

## Dead-Code Checks

The `Dead code` workflow runs on pull requests, `main` pushes, and weekly using the pinned [shared maintenance action](https://github.com/affromero/repo-maintenance) to reject new dead code, stale exceptions, and scanner failures. Keep any dead-code allowances scoped to individual retained contracts.

## Runtime Benchmarks

For changes likely to affect TUI performance, build the base and proposed commits with the same toolchain and Cargo profile, then compare them on macOS or Linux (Python 3.10+ and Git required):

```bash
python3 scripts/benchmark_runtime.py /tmp/gitpane-base /tmp/gitpane-pr
```

The script creates an isolated synthetic workspace and alternates both binaries after one warmup each, reporting first render, watcher setup, file-change visibility, idle CPU/RSS, peak RSS, and total CPU.

Useful flags:
- `--format json` for raw per-run measurements
- `--settle-seconds <n>` for slower startup environments
- `--nested-watches --open-file-limit 16384 --poll-local-secs 60 --refresh-cooldown-ms 0` for watcher stress testing
- `--help` for workspace size and run count options

## Project Structure

```text
src/
├── main.rs                # Entry point, CLI parsing, bridge subcommand
├── lib.rs                 # Crate and module wiring
├── action.rs              # Action enum (message passing)
├── event.rs               # Terminal and watcher event types
├── tui.rs                 # Terminal setup, event loop, visibility/power probes
├── repo_id.rs             # Repo identity (path newtype)
├── diagnostic.rs          # Startup, multiplexer, and task diagnostics
├── i18n/                  # Interface language selection and lookup (text in locales/)
├── text_width.rs          # Terminal cell width, truncation, and padding
├── watcher/               # Filesystem watcher and repo/worktree routing
├── update/                # GitHub release check and SHA-256 prebuilt self-updater
├── theme/                 # Built-in presets and custom TOML theme loader
├── app/                   # Main loop and action dispatch
│   ├── mod.rs             # App state, run() event loop, event handlers
│   ├── actions/           # Action dispatch and liveness probe coordination
│   ├── launch/            # Open, review, goto, Leaf/RexStage, and git op spawning
│   ├── tasks/             # Activity & Tasks coordination, Rex follow, worktree launchpad
│   ├── workflow/          # PR inbox overlay and worktree pulse highlights
│   ├── selection/         # Terminal text drag-selection and clipboard copy
│   ├── fetch_diagnostics/ # F7 fetch diagnostics modal
│   ├── github.rs          # GitHub issues/PRs panel data loading
│   ├── input.rs           # Key and mouse routing (hover hints, help scroll)
│   └── render.rs          # Responsive 3-to-5-pane layout and scrollable ? overlay
├── config/                # TOML config load/save, defaults, cross-pane sync
├── session/               # Multi-backend multiplexer integration
│   ├── backends/          # tmux, Rex (+ live events), Orca, Herdr, cmux, Zellij, WezTerm, Kitty, OSC 7501
│   ├── launcher/          # Backend-neutral placement planning and shell-safe launch
│   ├── t3/                # Opt-in T3 Code thread status via the `t3` CLI
│   ├── liveness.rs        # Live pane and agent status aggregation per repo
│   ├── visibility.rs      # tmux, Rex, and Herdr desktop visibility probes
│   └── env.rs             # Multiplexer auto-detection and nesting disambiguation
├── tasks/                 # Pluggable TaskProvider layer (Beads, Markdown, GitHub, Custom) and bindings
├── bridge/                # Stdio JSON-RPC backend powering the VS Code extension
├── components/            # Ratatui Component widgets
│   ├── repo_list/         # Repos, worktrees, submodules, attention, hover hit-testing
│   ├── file_list/         # Changed files and split diff viewer
│   ├── git_graph/         # Commit graph, search, and commit detail drill-down
│   ├── github_panel/      # Optional GitHub issues and PRs panel
│   ├── tasks_panel/       # Optional Activity & Tasks panel (viewport-only wheel scroll, detail view)
│   ├── scroll_pane/       # Shared scrollable pane with thumb and seen/total counter
│   ├── commit_box/        # Commit summary/body editor modal
│   └── status_bar.rs      # Horizontally scrollable bottom bar and full-width hover hints
└── git/                   # gitoxide (gix) status, graph, diffs, GitHub CLI, hook-isolated subprocesses
```
