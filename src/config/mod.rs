use color_eyre::{Result, eyre::eyre};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::theme::{LoadThemeError, Theme, load_theme};

mod defaults;
mod load;
mod sync;
mod terminal;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests_fields;
#[cfg(test)]
mod tests_paths;
#[cfg(test)]
mod tests_theme;

use defaults::*;
use load::{LoadResolution, candidate_search_paths, default_write_path, resolve_load};
use terminal::default_goto_command;

pub(crate) use load::{ConfigEnv, RealEnv, candidate_theme_dirs, worktree_path};

const APP_NAME: &str = "gitpane";
const CONFIG_FILE: &str = "config.toml";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Config {
    #[serde(default = "default_root_dirs")]
    pub root_dirs: Vec<PathBuf>,
    /// Run-local override of `root_dirs` from the CLI (`--root`/`--cwd`).
    /// Never serialized, so a session's scan-root override can't leak into
    /// config.toml when an unrelated action saves the config (pin a repo,
    /// remove/exclude a repo, rescan, commit a theme).
    #[serde(skip)]
    pub runtime_root_override: Option<PathBuf>,
    #[serde(skip)]
    pub runtime_no_sync_repos: bool,
    #[serde(default)]
    pub excluded_repos: Vec<String>,
    #[serde(default)]
    pub pinned_repos: Vec<PathBuf>,
    #[serde(default = "default_scan_depth")]
    pub scan_depth: usize,
    #[serde(default)]
    pub watch: WatchConfig,
    #[serde(default)]
    pub ui: UiConfig,
    #[serde(default)]
    pub graph: GraphConfig,
    #[serde(default)]
    pub submodules: SubmoduleConfig,
    #[serde(default)]
    pub github: GithubConfig,
    #[serde(default)]
    pub tasks: TasksConfig,
    #[serde(default)]
    pub open: OpenConfig,
    #[serde(default)]
    pub review: ReviewConfig,
    #[serde(default)]
    pub worktree: WorktreeConfig,
    #[serde(default)]
    pub disk_usage: DiskUsageConfig,
    #[serde(default)]
    pub herdr: HerdrConfig,
    #[serde(default)]
    pub session: SessionConfig,
    #[serde(default)]
    pub t3: T3Config,
    #[serde(default)]
    pub goto: GotoConfig,
    /// User-defined keybindings. Each binds a single key to a templated shell
    /// command run against the selected repo/worktree. See [`Keybinding`].
    #[serde(default)]
    pub keybindings: Vec<Keybinding>,
    /// Name of the active theme. Built-in: "default" or "muted". Any other
    /// value loads `<config_dir>/gitpane/themes/<name>.toml`.
    #[serde(default = "default_theme_name", rename = "theme")]
    pub theme_name: String,
    #[serde(skip, default)]
    pub theme: Theme,
    /// Session-only theme override (set by `--theme`). Not serialized; the
    /// `theme_name` field on disk is preserved across saves while this is
    /// active. The picker reads this via `effective_theme_name()`.
    #[serde(skip, default)]
    pub runtime_theme_override: Option<String>,
    /// A one-run --lang choice must survive unrelated saves without replacing
    /// the configured language on disk.
    #[serde(skip)]
    pub(crate) runtime_language_override: Option<String>,
    #[serde(skip, default)]
    pub(crate) loaded_path: Option<PathBuf>,
    #[serde(skip, default)]
    pub(crate) write_target_override: Option<PathBuf>,
    /// Last accepted local values, used to merge only this instance's edits.
    #[serde(skip)]
    pub(crate) saved_snapshot: Option<toml::Value>,
    /// True when loaded from the environment (not a test `Config::default()`).
    #[serde(skip)]
    pub(crate) loaded_from_env: bool,
    /// Metadata stamp of the config file last observed on disk so 1 Hz sync
    /// ticks avoid re-reading and re-parsing an unchanged file.
    #[serde(skip)]
    pub(crate) last_disk_stamp: Option<(PathBuf, sync::FileStamp)>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct WatchConfig {
    #[serde(default = "default_debounce_ms")]
    pub debounce_ms: u64,
    /// Minimum milliseconds between watcher-triggered local status refreshes
    /// for the same repo.
    #[serde(default = "default_refresh_cooldown_ms")]
    pub refresh_cooldown_ms: u64,
    /// Install watches inside each repo worktree. Disabled by default because
    /// busy generated or training files can saturate Linux inotify even when
    /// status refreshes are throttled. Local polling still catches changes.
    #[serde(default = "default_watch_worktree_dirs")]
    pub watch_worktree_dirs: bool,
    /// Local status poll interval in seconds (fast, catches missed watcher events)
    #[serde(default = "default_poll_local_secs")]
    pub poll_local_secs: u64,
    /// Remote fetch poll interval in seconds (updates ahead/behind from origin)
    #[serde(default = "default_poll_fetch_secs")]
    pub poll_fetch_secs: u64,
    /// Max concurrent poll tasks (limits CPU usage with many repos)
    #[serde(default = "default_max_concurrent_polls")]
    pub max_concurrent_polls: usize,
    /// Directory names to ignore in watcher events (reduces noise)
    #[serde(default = "default_watch_exclude_dirs")]
    pub watch_exclude_dirs: Vec<String>,
    /// Minimum seconds between two auto-rescans triggered by root-dir
    /// filesystem changes. Higher values reduce wasted scans during long
    /// operations like `git clone`; lower values shorten the delay before
    /// a newly-cloned repo appears.
    #[serde(default = "default_discovery_cooldown_secs")]
    pub discovery_cooldown_secs: u64,
    /// Stop periodic polls/fetches when this pane is hidden (detached session,
    /// background window/tab, or zoomed sibling under tmux, Rex, or official
    /// Herdr desktop) or, when client-wide activity is available (tmux), after
    /// the session goes input-idle. Without a visibility probe, local input
    /// idleness alone drives deep sleep.
    #[serde(default = "default_sleep_when_hidden")]
    pub sleep_when_hidden: bool,
    /// Seconds without input before periodic work stops. Under tmux a
    /// visible pane dozes after client-wide inactivity (watcher refreshes
    /// still land); under Rex and official Herdr desktop a visible pane stays
    /// awake and sleeps only when hidden; without visibility probing the
    /// instance deep-sleeps and watcher refreshes pause until the next input.
    #[serde(default = "default_doze_after_secs")]
    pub doze_after_secs: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum UpdatePosition {
    #[default]
    TopRight,
    TopLeft,
}

/// Repo list order on startup. Same values as the VS Code `gitpane.sortOrder`
/// setting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum RepoSort {
    #[default]
    Alphabetical,
    Reverse,
    Dirty,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct UiConfig {
    #[serde(default = "default_frame_rate")]
    pub frame_rate: u16,
    #[serde(default = "default_check_for_updates")]
    pub check_for_updates: bool,
    #[serde(default)]
    pub update_position: UpdatePosition,
    /// Mark repos/worktrees that have a live tmux pane cwd'd inside them.
    #[serde(default = "default_show_liveness")]
    pub show_liveness: bool,
    /// Show each repo's worktrees on startup. Set false if many repos with
    /// many worktrees make the list too tall; `w` still toggles either way.
    #[serde(default = "default_expand_worktrees")]
    pub expand_worktrees: bool,
    #[serde(default)]
    pub collapsed_submodules: std::collections::BTreeMap<PathBuf, PathBuf>,
    /// Refresh additions and removals made by other running instances.
    #[serde(default = "default_sync_repos")]
    pub sync_repos: bool,
    /// Repo list order on startup; `s` still cycles it.
    #[serde(default)]
    pub sort: RepoSort,
    /// Interface language: a bundled tag such as `"en"` (default) or
    /// `"zh-TW"`, or `"auto"` to follow the terminal's locale. Unsupported
    /// values fall back to English rather than failing to load.
    #[serde(default = "default_language")]
    pub language: String,
    /// Show when each linked worktree was created; `D` toggles and saves it.
    #[serde(default)]
    pub show_worktree_created: bool,
    /// Show each linked worktree's estimated disk usage; `z` toggles and saves it.
    #[serde(default)]
    pub show_worktree_size: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum BranchFilter {
    #[default]
    All,
    Local,
    Remote,
    None,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct GraphConfig {
    #[serde(default)]
    pub branches: BranchFilter,
    #[serde(default = "default_label_max_len")]
    pub label_max_len: usize,
    #[serde(default = "default_show_stats")]
    pub show_stats: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct SubmoduleConfig {
    #[serde(default)]
    pub ignore_dirty: bool,
    #[serde(default = "default_warn_unpushed")]
    pub warn_unpushed: bool,
}

/// Scope of the terminal PR inbox (`F6`) and its status-bar review bell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum InboxScope {
    /// Disable the PR inbox (`F6` shortcut, status-bar bell, and background polling).
    Off,
    /// Show PRs for the currently selected repository only.
    #[default]
    Selected,
    /// Show PRs across all local repositories in the workspace.
    Local,
    /// Show PRs across all of GitHub.
    Global,
}

impl InboxScope {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Selected => "selected",
            Self::Local => "local",
            Self::Global => "global",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct GithubConfig {
    /// Show the GitHub panel (open issues/PRs for the selected repo, fetched via
    /// the `gh` CLI). Opt-out: enabled by default. The panel only appears for a
    /// selected repo whose `origin` is a github.com remote and only when it has
    /// open issues or PRs (press `p` to force it open otherwise). Requires `gh`
    /// on PATH; absent, gitpane keeps the usual three panels with no error.
    #[serde(default = "default_github_enabled")]
    pub enabled: bool,
    /// Scope of the PR inbox (`F6`) and status-bar review notification badge:
    /// `"selected"` (default, currently selected repo), `"local"` (all repos in
    /// the workspace), `"global"` (all of GitHub), or `"off"` (disabled).
    /// Setting `enabled = false` disables both the GitHub panel and the inbox.
    #[serde(default)]
    pub inbox: InboxScope,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct TasksConfig {
    /// Enable the local Tasks panel and worktree task integration. Opt-out:
    /// enabled by default, with zero overhead on repos without a task store
    /// (such as `.beads/` or `TASKS.md`).
    #[serde(default = "default_tasks_enabled")]
    pub enabled: bool,
    /// Task backend selection: `"auto"` (default) detects local stores per
    /// repo (`.beads/` first, then `TASKS.md` / `.tasks/TASKS.md`), `"beads"`
    /// pins Beads, `"markdown"` pins Markdown task lists, `"github"` uses
    /// GitHub Issues via `gh`, `"custom"` runs the configured JSON commands,
    /// and `"none"` disables task integration.
    #[serde(default = "default_tasks_provider")]
    pub provider: String,
    /// Optional command template launched when starting work on a task (`w`).
    /// Supports `{path}`, `{task_id}`, and `{task_title}` placeholders. Falls
    /// back to `[open] command` (or a new multiplexer split) when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_command: Option<String>,
    /// Optional placement for `launch_command` (same vocabulary as `[open]
    /// placement`). Falls back to `[open] placement` when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_placement: Option<String>,
    /// Command run by `provider = "custom"` to list tasks as JSON. Receives
    /// `GITPANE_TASK_FILTER` (`active` | `ready` | `all` | `closed`) and
    /// `GITPANE_REPO_PATH` in the environment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_command: Option<String>,
    /// Optional command run by `provider = "custom"` to load one task's detail
    /// JSON. Receives `GITPANE_TASK_ID` and `GITPANE_REPO_PATH`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail_command: Option<String>,
    /// Optional command run by `provider = "custom"` to claim a task (`w`).
    /// Receives `GITPANE_TASK_ID` and `GITPANE_REPO_PATH`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim_command: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct OpenConfig {
    /// Command run by `o` to open the selected repo/worktree. `{path}` is the
    /// target directory. How it runs depends on `placement` (below). Unset opens
    /// a tmux pane (a shell) when `placement` is the default `command`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Where/how to launch `command`. `command` (default): the command IS the
    /// launcher, run directly (e.g. `cursor {path}`); empty opens a tmux pane.
    /// `split-window`/`new-window` (+ tmux flags like `-h`/`-t <name>`): gitpane
    /// runs it in a tmux pane/window. `inline`: suspend gitpane and run it here.
    /// `ask`: pick placement interactively. Outside tmux, a tmux placement runs
    /// inline.
    #[serde(default = "default_open_placement")]
    pub placement: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct ReviewConfig {
    /// Command run by `v` to review the selected repo/worktree's changes.
    /// `{base}` is the resolved base ref, `{path}` the directory. When unset,
    /// defaults to `git diff {base}...HEAD`; pipe through a viewer for nicer
    /// output, e.g. `git diff {base}...HEAD | delta --side-by-side`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Base ref to diff against, e.g. `origin/main`. When unset, gitpane
    /// resolves the repository's default branch (`origin/HEAD` → main → master).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// Where/how to launch the review command. Same vocabulary as `[open]
    /// placement`; defaults to `new-window` (a new tmux window).
    #[serde(default = "default_review_placement")]
    pub placement: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct GotoConfig {
    /// Command run by `G` to open a repo's live tmux session, `{session}` being
    /// the session name. By default it is auto-detected from your terminal (see
    /// the `TERMINAL_GOTOS` table) to open a new tab/window. Override here for an
    /// unsupported terminal or a different behavior, e.g.
    /// `wezterm cli spawn -- tmux attach -t {session}`. Run as argv (no shell),
    /// `{session}` substituted per token.
    #[serde(default = "default_goto_command")]
    pub command: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct SessionConfig {
    /// Multiplexer backend selection: `"auto"` (default) detects the running
    /// host from the environment, `"none"` disables multiplexer integration,
    /// or name a specific backend (`"tmux"`, `"herdr"`, `"herdr-core"`,
    /// `"herdr-app"`, etc.) to pin it in nested setups.
    #[serde(default = "default_session_backend")]
    pub backend: String,
    /// Emit OSC 7501 program status escape sequences while explicit git
    /// operations (`push`, `pull`, `rebase`, `commit`, worktree ops) run or an
    /// unfocused error occurs. Enabled by default (opt out with `false`).
    #[serde(default = "default_emit_osc7501")]
    pub emit_osc7501: bool,
}

/// Read-only T3 Code thread activity for the selected repository.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct T3Config {
    /// Opt-in: each refresh starts the `t3` CLI, which signs in to the running
    /// T3 Code server for the length of the command.
    #[serde(default)]
    pub enabled: bool,
    /// Executable to run, by name or path. Run directly, without a shell.
    #[serde(default = "default_t3_command")]
    pub command: String,
    /// Minimum seconds between refreshes of the selected repository.
    #[serde(default = "default_t3_poll_secs")]
    pub poll_secs: u64,
    /// Seconds before one `t3` command is stopped and reported as unknown.
    #[serde(default = "default_t3_timeout_secs")]
    pub timeout_secs: u64,
    /// Max threads whose folder is looked up per refresh. The rest show as
    /// "location unknown" until a later refresh.
    #[serde(default = "default_t3_max_lookups")]
    pub max_lookups: usize,
    /// Folders added to T3 Code as projects. T3 does not report the folder of
    /// a thread that runs outside a worktree, so gitpane places those threads
    /// only on folders listed here.
    #[serde(default)]
    pub project_roots: Vec<PathBuf>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct HerdrConfig {
    /// Ask herdr to forward right-click gestures to gitpane's pane at
    /// startup (`herdr pane input --current --right-click pane`), so the
    /// context menu works despite herdr's own right-click menu. herdr's CLI
    /// cannot read the current routing back, so gitpane never restores it on
    /// exit — the forwarding stays in place after gitpane quits. Defaults to
    /// false; the `Menu` key always works as the context-menu fallback.
    #[serde(default = "default_forward_right_click")]
    pub forward_right_click: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct WorktreeConfig {
    /// Directory new worktrees are created under, each as `<repo>-<branch>`.
    /// When unset, a worktree is created as a sibling of its repo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<PathBuf>,
    /// Automatically invoke `[open]` after creating a worktree.
    #[serde(default)]
    pub open_on_create: bool,
    /// `strftime` format of worktree creation times.
    #[serde(default = "default_date_format")]
    pub date_format: String,
    /// Used when the list is too narrow for `date_format`.
    #[serde(default = "default_date_format_short")]
    pub date_format_short: String,
    /// `local` follows the system; otherwise an IANA name such as `UTC`.
    #[serde(default = "default_time_zone")]
    pub time_zone: String,
    /// How far apart, in seconds, Git's creation record and the worktree files
    /// may be while still counting as the same event.
    #[serde(default = "default_created_tolerance_secs")]
    pub created_tolerance_secs: u64,
}

/// Limits of worktree disk usage measurement.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub(crate) struct DiskUsageConfig {
    /// Measure each shown worktree once while sizes are on. When false, only
    /// on request.
    #[serde(default = "default_auto_measure")]
    pub auto_measure: bool,
    /// A scan stops with a partial result after this long.
    #[serde(default = "default_time_budget_ms")]
    pub time_budget_ms: u64,
    /// A scan stops with a partial result after this many files and folders.
    #[serde(default = "default_max_entries")]
    pub max_entries: u64,
    /// Scans running at once in one process.
    #[serde(default = "default_max_concurrent_scans")]
    pub max_concurrent: usize,
    /// How long past its time budget a scan may take before it is reported as
    /// not responding.
    #[serde(default = "default_response_grace_ms")]
    pub response_grace_ms: u64,
}

impl DiskUsageConfig {
    /// The key of the first setting that makes measuring impossible.
    pub(crate) fn invalid_key(&self) -> Option<&'static str> {
        [
            (self.time_budget_ms == 0, "disk_usage.time_budget_ms"),
            (self.max_entries == 0, "disk_usage.max_entries"),
            (self.max_concurrent == 0, "disk_usage.max_concurrent"),
            (self.response_grace_ms == 0, "disk_usage.response_grace_ms"),
        ]
        .into_iter()
        .find_map(|(invalid, key)| invalid.then_some(key))
    }
}

/// One user-defined keybinding: press `key` to run `command` against the
/// selected repo/worktree. Configured as a `[[keybindings]]` array in
/// `config.toml`, e.g.
///
/// ```toml
/// [[keybindings]]
/// key = "b"
/// command = "gh repo view --web"
/// placement = "command"
/// desc = "Open repo on github.com"
/// ```
///
/// `key` is a single character. Keys already bound to built-in actions
/// (`o v G A r R t g p P q y a d s =`, `Tab`, `Esc`, `?`, `Menu`) are consumed
/// by the built-in handler first, so a binding on one of them never fires; a
/// panel-local key (`j`/`k`/`Enter`/…) can be shadowed but then no
/// longer navigates that panel. `command` uses the same `{path}` substitution
/// and `placement` vocabulary as `[open]` (`command`/`inline`/`ask`/
/// `split-window`/`new-window`).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Keybinding {
    /// The single character that triggers the command.
    pub key: String,
    /// Command template. `{path}` expands to the target directory.
    pub command: String,
    /// Where/how to launch, like `[open] placement`. Defaults to `command`
    /// (run the command directly as its own launcher).
    #[serde(default = "default_open_placement")]
    pub placement: String,
    /// Optional label shown in the help overlay; falls back to the command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desc: Option<String>,
}

/// True when a keybinding's `key` is exactly the single character `c`. A
/// multi-char `key` (e.g. `"ctrl+b"`) never matches, so it is inert rather
/// than firing on `c`.
pub(crate) fn key_matches(key: &str, c: char) -> bool {
    key.chars().eq(std::iter::once(c))
}

impl Config {
    pub fn load() -> Result<Self> {
        Self::load_with_env(&RealEnv)
    }

    /// Load configuration for read-only callers (bridge workers, launchers,
    /// session probes) without resolving themes or building a merge snapshot.
    pub(crate) fn load_read_only() -> Result<Self> {
        Self::load_raw(&RealEnv)
    }

    pub fn save(&mut self) -> Result<()> {
        // A test that saves without an explicit target would silently
        // overwrite the developer's real config (this happened: app tests
        // exercising AddRepo/RemoveRepo clobbered ~/.config/gitpane). Fail
        // loudly instead; fixtures set `write_target_override` to a tempdir.
        // Mock-env tests go through `save_with_env` directly and are exempt.
        #[cfg(test)]
        assert!(
            self.write_target_override.is_some() || self.loaded_path.is_some(),
            "test Config would save to the real config path; set write_target_override"
        );
        self.save_with_env(&RealEnv)
    }

    pub(crate) fn load_with_env(env: &dyn ConfigEnv) -> Result<Self> {
        let mut config = Self::load_without_theme(env)?;
        config.resolve_theme(env);
        Ok(config)
    }

    pub(crate) fn load_without_theme(env: &dyn ConfigEnv) -> Result<Self> {
        let mut config = Self::load_raw(env)?;
        config.saved_snapshot = Some(toml::Value::try_from(&config)?);
        Ok(config)
    }

    fn load_raw(env: &dyn ConfigEnv) -> Result<Self> {
        let mut config = match resolve_load(env) {
            LoadResolution::EnvOverride(path) => {
                let exists = env.file_exists(&path);
                let mut config = if exists {
                    let contents = std::fs::read_to_string(&path)?;
                    let mut config: Config = toml::from_str(&contents)?;
                    config.expand_tildes();
                    tracing::info!(path = %path.display(), "loaded config (GITPANE_CONFIG)");
                    config
                } else {
                    tracing::info!(
                        path = %path.display(),
                        "GITPANE_CONFIG points to missing file, using defaults"
                    );
                    Config::default()
                };

                config.loaded_path = exists.then(|| path.clone());
                config.last_disk_stamp = exists
                    .then(|| std::fs::metadata(&path).ok())
                    .flatten()
                    .map(|meta| (path.clone(), sync::FileStamp::from_metadata(&meta)));
                config.write_target_override = Some(path);
                config
            }
            LoadResolution::SearchOrder(paths) => {
                let mut loaded = None;
                for path in &paths {
                    if env.file_exists(path) {
                        let stamp = std::fs::metadata(path)
                            .ok()
                            .map(|meta| (path.clone(), sync::FileStamp::from_metadata(&meta)));
                        let contents = std::fs::read_to_string(path)?;
                        let mut config: Config = toml::from_str(&contents)?;
                        config.expand_tildes();
                        config.loaded_path = Some(path.clone());
                        config.last_disk_stamp = stamp;
                        tracing::info!(path = %path.display(), "loaded config");
                        loaded = Some(config);
                        break;
                    }
                }
                loaded.unwrap_or_else(|| {
                    tracing::info!(candidates = ?paths, "no config file found, using defaults");
                    Config::default()
                })
            }
        };

        config.loaded_from_env = true;
        Ok(config)
    }

    pub(crate) fn resolve_theme_with_env(&mut self, env: &dyn ConfigEnv) {
        self.resolve_theme(env);
    }

    /// The theme name actually in effect right now: a CLI `--theme` override
    /// takes precedence over the value persisted in `theme_name`.
    pub fn effective_theme_name(&self) -> &str {
        self.runtime_theme_override
            .as_deref()
            .unwrap_or(&self.theme_name)
    }

    pub(crate) fn effective_language(&self) -> &str {
        self.runtime_language_override
            .as_deref()
            .unwrap_or(&self.ui.language)
    }

    /// Full theme-search list including any dir beside the active config
    /// (`loaded_path` / `write_target_override`). Use this for the in-app
    /// picker and any other code that needs to mirror `resolve_theme`'s
    /// lookup semantics.
    pub(crate) fn theme_dirs(&self, env: &dyn ConfigEnv) -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        for source in [
            self.loaded_path.as_deref(),
            self.write_target_override.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            if let Some(parent) = source.parent()
                && !parent.as_os_str().is_empty()
            {
                let parent = parent.to_path_buf();
                if !dirs.contains(&parent) {
                    dirs.push(parent);
                }
            }
        }
        for dir in candidate_theme_dirs(env) {
            if !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
        dirs
    }

    fn resolve_theme(&mut self, env: &dyn ConfigEnv) {
        let name = self.effective_theme_name().to_string();
        let dirs = if matches!(name.as_str(), "default" | "muted") {
            Vec::new()
        } else {
            self.theme_dirs(env)
        };

        match load_theme(&name, &dirs) {
            Ok(theme) => self.theme = theme,
            Err(e @ LoadThemeError::Unknown { .. }) => {
                tracing::warn!("{e}; falling back to default theme");
                self.theme = Theme::default();
            }
            Err(e @ LoadThemeError::InvalidFile { .. }) => {
                tracing::warn!("{e}; falling back to default theme");
                self.theme = Theme::default();
            }
        }
    }

    pub(crate) fn save_with_env(&mut self, env: &dyn ConfigEnv) -> Result<()> {
        let config_path = self
            .write_target_override
            .clone()
            .or_else(|| self.loaded_path.clone())
            .or_else(|| default_write_path(env))
            .ok_or_else(|| eyre!("no writable config path available"))?;

        self.save_to_path(&config_path)
    }

    pub(crate) fn save_theme_if_current(&mut self, expected: &str) -> Result<bool> {
        #[cfg(test)]
        assert!(
            self.write_target_override.is_some() || self.loaded_path.is_some(),
            "test Config needs an explicit save target"
        );
        let config_path = self
            .write_target_override
            .clone()
            .or_else(|| self.loaded_path.clone())
            .or_else(|| default_write_path(&RealEnv))
            .ok_or_else(|| eyre!("no writable config path available"))?;
        self.save_to_path_checked(&config_path, Some(expected))
    }

    /// Config files that exist on disk but are ignored because another file
    /// won the first-match search (or a `GITPANE_CONFIG` override). Loading
    /// never merges, so settings in these files silently do nothing — surface
    /// them in diagnostics instead of letting pinned repos "vanish".
    pub(crate) fn shadowed_config_paths(&self, env: &dyn ConfigEnv) -> Vec<PathBuf> {
        candidate_search_paths(env)
            .into_iter()
            .filter(|p| env.file_exists(p) && Some(p.as_path()) != self.loaded_path.as_deref())
            .collect()
    }

    pub fn add_pinned_repo(&mut self, path: PathBuf) {
        if !self.pinned_repos.contains(&path) {
            self.pinned_repos.push(path);
        }
    }

    /// Apply a run-local scan-root override (`--root`/`--cwd`). Stored
    /// separately from `root_dirs` so `save()` never persists it.
    pub fn override_root(&mut self, root: PathBuf) {
        self.runtime_root_override = Some(expand_home(&root));
    }

    /// The scan roots in effect for this run: the runtime override when set,
    /// otherwise the configured `root_dirs`.
    pub fn effective_root_dirs(&self) -> std::borrow::Cow<'_, [PathBuf]> {
        match &self.runtime_root_override {
            Some(root) => std::borrow::Cow::Owned(vec![root.clone()]),
            None => std::borrow::Cow::Borrowed(&self.root_dirs),
        }
    }

    /// Configured root dirs that do not exist on disk. Discovery silently
    /// skips them (`discover_repos` just `continue`s), so without this the
    /// workspace can shrink — or disappear — with no explanation.
    pub(crate) fn missing_roots(&self) -> Vec<PathBuf> {
        self.effective_root_dirs()
            .iter()
            .filter(|root| !root.exists())
            .cloned()
            .collect()
    }

    fn expand_tildes(&mut self) {
        for dir in &mut self.root_dirs {
            *dir = expand_home(dir);
        }
        for dir in &mut self.pinned_repos {
            *dir = expand_home(dir);
        }
        for dir in &mut self.t3.project_roots {
            *dir = expand_home(dir);
        }
        if let Some(dir) = &mut self.worktree.dir {
            *dir = expand_home(dir);
        }
    }
}

/// Resolve the user's home directory via `directories`.
pub(crate) fn home_dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|dirs| dirs.home_dir().to_path_buf())
}

/// Expand a leading `~` to the home directory; other paths pass through.
fn expand_home(dir: &std::path::Path) -> PathBuf {
    if dir.starts_with("~")
        && let Some(home) = home_dir()
    {
        return home.join(dir.strip_prefix("~").unwrap());
    }
    dir.to_path_buf()
}
