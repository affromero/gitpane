mod action;
mod app;
mod bridge;
mod components;
mod config;
mod diagnostic;
mod event;
mod git;
mod hash;
mod i18n;
mod repo_id;
mod session;
mod tasks;
mod text_width;
mod theme;
mod tui;
mod update;
mod watcher;
mod worktree_details;

use clap::{Parser, Subcommand};
use color_eyre::Result;
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(name = "gitpane", about = "Multi-repo Git workspace dashboard", version = gitpane::VERSION)]
struct Cli {
    /// Root directory to scan for repos
    #[arg(long)]
    root: Option<PathBuf>,

    /// Scan the current directory for repos for this run, without touching
    /// the configured root_dirs. Prefer it to `--root` when you are already
    /// standing where you want to scan; explicit paths stay with `--root`.
    #[arg(long)]
    cwd: bool,

    /// Override the active theme for this run (does not modify config.toml)
    #[arg(long)]
    theme: Option<String>,

    /// Override the interface language for this run, such as `en`, `zh-TW`, or
    /// `auto` (does not modify config.toml). Unsupported languages use English
    #[arg(long, value_name = "LANGUAGE")]
    lang: Option<String>,

    /// UI frame rate (deprecated — rendering is now on-demand)
    #[arg(long, default_value_t = 10, hide = true)]
    frame_rate: u16,

    #[command(subcommand)]
    command: Option<Command>,
    /// Keep this instance's repo view independent of other running instances
    #[arg(long)]
    no_sync_repos: bool,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Update gitpane to the latest release
    Update {
        /// Check whether a newer version is available without installing
        #[arg(long, conflicts_with = "from_source")]
        check: bool,
        /// Build and install from crates.io via `cargo install --locked` instead of downloading a prebuilt binary
        #[arg(long)]
        from_source: bool,
    },
    /// List available themes (built-in + custom)
    Themes,
    /// Print configuration and workspace diagnostics
    #[command(alias = "diagnostics")]
    Diagnostic,
    /// Run the workspace-scoped editor bridge over standard input and output
    Serve {
        /// Handle one authorized mutation after initialization and exit.
        #[arg(long)]
        mutation_once: bool,
        /// Run a cancellable worker dedicated to editor session liveness.
        #[arg(long, conflicts_with = "mutation_once")]
        liveness_worker: bool,
        #[arg(long, hide = true, conflicts_with_all = ["mutation_once", "liveness_worker", "content_exec", "content_guard"])]
        content_worker: bool,
        #[arg(long, hide = true, conflicts_with_all = ["mutation_once", "liveness_worker", "content_worker", "content_guard"])]
        content_exec: bool,
        #[arg(long, hide = true, conflicts_with_all = ["mutation_once", "liveness_worker", "content_worker", "content_exec"])]
        content_guard: bool,
        /// Measure the disk usage of one linked worktree and exit.
        #[arg(long, conflicts_with_all = ["mutation_once", "liveness_worker", "content_worker", "content_exec", "content_guard"])]
        usage_worker: bool,
    },
}

/// Run the app on an explicitly-owned multi-thread runtime, then drop it
/// with `shutdown_background` so quitting never waits for in-flight
/// `spawn_blocking` status queries to finish.
///
/// On a large workspace a poll can leave several in-process status queries
/// queued in the blocking pool; tokio's `Runtime` Drop waits forever for
/// `spawn_blocking` tasks to return, which made pressing `q` hang for tens
/// of seconds while the last poll drained. `shutdown_background` unblocks
/// shutdown immediately. That is safe for everything that can still be in
/// flight here: in-process status queries only read `.git`, and the status
/// poll's `git fetch` child is spawned with null stdio, so we kill it as a
/// process group on shutdown (see `kill_in_flight_git_ops`) rather than
/// letting its ssh connection persist. Mutating operations (pull, push,
/// submodule updates) hold piped stdio that would SIGPIPE the child mid-write,
/// so the app instead gates quitting on their completion (see `GitOpGuard` in
/// `app`); they only reach this line still running when the user force-quits
/// with a second `q`, and `kill_in_flight_git_ops` then takes them down as a
/// group too.
///
/// `block_on` runs under `catch_unwind` so a panic inside the app also
/// takes the `shutdown_background` path — unwinding through the runtime's
/// normal Drop would block on the same spawn_blocking tasks and delay the
/// panic report by up to the fetch timeout.
fn main() -> Result<()> {
    color_eyre::install()?;

    let cli = Cli::parse();
    // Synchronous subcommands never use Tokio; dispatch them directly so short-lived
    // bridge workers and CLI utilities skip spawning a multi-threaded runtime.
    match cli.command {
        Some(Command::Serve {
            content_guard: true,
            ..
        }) => bridge::run_content_guard(),
        Some(Command::Serve {
            content_worker,
            content_exec,
            ..
        }) if content_worker || content_exec => bridge::run_content_worker(content_exec),
        Some(Command::Serve {
            usage_worker: true, ..
        }) => return bridge::run_usage_worker(&config::Config::load_read_only()?),
        Some(Command::Serve {
            mutation_once,
            liveness_worker,
            ..
        }) => {
            if liveness_worker {
                session::liveness::install_worker_cancellation()?;
            }
            let mut config = config::Config::load_read_only()?;
            config.runtime_theme_override = cli.theme;
            return bridge::run(&config, mutation_once, liveness_worker);
        }
        Some(Command::Update { check, from_source }) => {
            return self_update(update::UpdateOptions {
                check_only: check,
                from_source,
            });
        }
        Some(Command::Themes) => return list_themes(cli.theme.as_deref()),
        Some(Command::Diagnostic) => {
            return run_diagnostic(cli.root, cli.cwd, cli.theme.as_deref());
        }
        None => {}
    }

    // Async tasks only drive terminal events, timers, and semaphore waits;
    // all Git and filesystem work runs on Tokio's blocking thread pool.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_keep_alive(std::time::Duration::from_secs(2))
        .enable_all()
        .build()?;

    let result =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| runtime.block_on(run(cli))));

    // A panic skipped the app's quit gating, so a mutating git child may
    // still be running with piped stdio; give it a bounded window before
    // shutdown closes the pipes. Normal exits reach here with the counter at
    // zero (the run loop gates on it), and force-quit is the user's explicit
    // choice to skip waiting.
    if result.is_err() {
        let waited = std::time::Instant::now();
        while app::mutating_git_ops() > 0 && waited.elapsed() < std::time::Duration::from_secs(10) {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    // Kill any in-flight killable git process (status `git fetch` plus any
    // mutating op, e.g. a pull/push/submodule, still running after a force-quit)
    // as a process group (git + its ssh child) so quitting does not leave the
    // ssh connection open until the remote gives up. Runs before shutdown so
    // the blocking-pool threads reap the dead children and return promptly
    // instead of waiting out their timeouts.
    crate::git::request_shutdown();
    crate::git::process::kill_in_flight_git_ops();

    // Do not wait for in-flight blocking-pool tasks (see doc above).
    runtime.shutdown_background();

    match result {
        Ok(result) => result,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

/// Activate the `--lang` language, or the configured one without it. A language
/// Gitpane does not bundle starts the interface in English.
fn activate_language(config: &mut config::Config, cli: Option<String>) {
    config.runtime_language_override = cli;
    let requested = config.effective_language();
    if !i18n::set_language(requested) {
        tracing::warn!(language = %requested, "unsupported interface language, using English");
    }
}

async fn run(cli: Cli) -> Result<()> {
    install_tracing()?;

    let mut config = config::Config::load()?;
    config.runtime_no_sync_repos = cli.no_sync_repos;
    activate_language(&mut config, cli.lang);

    if let Some(root) = cli.root {
        config.override_root(root);
    }
    // `--cwd` wins over `--root`: it is the more specific "I am here"
    // intent. Resolving to `current_dir()` keeps the override absolute, so
    // even if it ever leaked into a saved config it would not silently
    // follow wherever the next run happens to start. Both overrides are
    // run-local and never written back to config.toml.
    if cli.cwd {
        config.override_root(std::env::current_dir()?);
    }
    if let Some(theme_name) = cli.theme {
        // Apply as a session-only override so `config.save()` (triggered by
        // unrelated TUI actions: add repo, rescan, ...) does not persist
        // the CLI choice.
        config.runtime_theme_override = Some(theme_name);
        config.resolve_theme_with_env(&config::RealEnv);
    }
    config.ui.frame_rate = cli.frame_rate;

    // Under herdr, optionally forward right-click gestures to this pane so
    // gitpane's context menu works (herdr's own right-click menu would
    // swallow them). Opt-in via `[herdr] forward_right_click`: herdr's CLI
    // cannot read the current routing back, so gitpane never restores it on
    // exit. Fire-and-forget on the blocking pool so a wedged herdr never
    // stalls startup; the helper itself no-ops outside herdr.
    if config.herdr.forward_right_click {
        tokio::task::spawn_blocking(crate::session::launcher::forward_right_click_in_herdr);
    }

    let mut app = app::App::new(config)?;
    app.run().await?;

    Ok(())
}

/// Set up tracing. By default, tracing is disabled so log lines cannot corrupt
/// the alternate-screen TUI. Set `GITPANE_LOG_FILE=...` to capture logs in a
/// file, and set `GITPANE_LOG=...` or `RUST_LOG=...` to opt into stderr logging
/// for foreground debugging.
fn install_tracing() -> Result<()> {
    let env_filter = std::env::var("GITPANE_LOG")
        .or_else(|_| std::env::var("RUST_LOG"))
        .ok();
    let log_file = std::env::var("GITPANE_LOG_FILE").ok();

    if env_filter.is_none() && log_file.is_none() {
        return Ok(());
    }

    let filter = match env_filter {
        Some(v) => tracing_subscriber::EnvFilter::new(v),
        None => tracing_subscriber::EnvFilter::new("gitpane=info"),
    };
    if let Some(path) = log_file {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)?;
        tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_writer(std::sync::Mutex::new(file))
            .with_ansi(false)
            .init();
    } else {
        tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_writer(std::io::stderr)
            .init();
    }
    Ok(())
}

fn list_themes(cli_override: Option<&str>) -> Result<()> {
    let env = config::RealEnv;
    let mut config = config::Config::load()?;
    if let Some(name) = cli_override {
        config.runtime_theme_override = Some(name.to_string());
    }
    // Use the loaded config's full search list so $GITPANE_CONFIG-adjacent
    // custom themes show up even though they live outside XDG.
    let dirs = config.theme_dirs(&env);
    let current = config.effective_theme_name();
    for name in theme::discover_all_theme_names(&dirs) {
        let marker = if name == current { "*" } else { " " };
        println!("{marker} {name}");
    }
    Ok(())
}

fn run_diagnostic(root: Option<PathBuf>, cwd: bool, theme_override: Option<&str>) -> Result<()> {
    let env = config::RealEnv;
    let mut config = config::Config::load()?;
    if let Some(root) = root {
        config.override_root(root);
    }
    if cwd {
        config.override_root(std::env::current_dir()?);
    }
    if let Some(name) = theme_override {
        config.runtime_theme_override = Some(name.to_string());
        config.resolve_theme_with_env(&env);
    }
    let repos = git::scanner::discover_repos(&config);
    let shadowed = config.shadowed_config_paths(&env);
    let report = diagnostic::render(
        &config,
        &repos,
        &shadowed,
        diagnostic::RuntimeInfo::current(gitpane::VERSION),
    );
    print!("{report}");
    Ok(())
}

fn self_update(options: update::UpdateOptions) -> Result<()> {
    if let Err(err) = update::run_cli(options) {
        eprintln!("error: {err}");
        std::process::exit(1);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn an_unsupported_language_option_starts_in_english() {
        for (option, configured, expected) in [
            (Some("fr"), "en", "en"),
            // The option still decides, so the configured language is not used.
            (Some("fr"), "zh-TW", "en"),
            (Some(""), "zh-TW", "en"),
            (Some("zh-TW"), "en", "zh-TW"),
            (Some("en"), "zh-TW", "en"),
            (None, "zh-TW", "zh-TW"),
            (None, "fr", "en"),
        ] {
            let mut config = config::Config::default();
            config.ui.language = configured.into();
            activate_language(&mut config, option.map(str::to_owned));
            assert_eq!(i18n::active_tag(), expected, "{option:?} {configured}");
        }
    }

    #[test]
    fn cwd_is_optional() {
        let cli = Cli::try_parse_from(["gitpane"]).unwrap();
        assert!(!cli.cwd);
    }

    #[test]
    fn repo_sync_can_be_disabled_for_one_pane() {
        assert!(!Cli::try_parse_from(["gitpane"]).unwrap().no_sync_repos);
        let cli = Cli::try_parse_from(["gitpane", "--no-sync-repos", "--cwd"]).unwrap();
        assert!(cli.no_sync_repos);
        assert!(cli.cwd);
    }

    #[test]
    fn cwd_flag_scans_the_current_directory() {
        let cli = Cli::try_parse_from(["gitpane", "--cwd"]).unwrap();
        assert!(cli.cwd);
    }

    #[test]
    fn cwd_does_not_consume_a_subcommand() {
        // `--cwd` is a plain boolean, so a following subcommand is not
        // swallowed as a path value.
        let cli = Cli::try_parse_from(["gitpane", "--cwd", "diagnostic"]).unwrap();
        assert!(cli.cwd);
        assert!(matches!(cli.command, Some(Command::Diagnostic)));
    }

    #[test]
    fn cwd_coexists_with_root() {
        let cli = Cli::try_parse_from(["gitpane", "--root", "~/Code", "--cwd"]).unwrap();
        assert_eq!(cli.root, Some(PathBuf::from("~/Code")));
        assert!(cli.cwd);
    }

    #[test]
    fn update_subcommand_parses_flags_and_rejects_conflicting_modes() {
        let bare = Cli::try_parse_from(["gitpane", "update"]).unwrap();
        assert!(matches!(
            bare.command,
            Some(Command::Update {
                check: false,
                from_source: false
            })
        ));

        let check = Cli::try_parse_from(["gitpane", "update", "--check"]).unwrap();
        assert!(matches!(
            check.command,
            Some(Command::Update {
                check: true,
                from_source: false
            })
        ));

        let from_source = Cli::try_parse_from(["gitpane", "update", "--from-source"]).unwrap();
        assert!(matches!(
            from_source.command,
            Some(Command::Update {
                check: false,
                from_source: true
            })
        ));

        assert!(Cli::try_parse_from(["gitpane", "update", "--check", "--from-source"]).is_err());
    }
}
