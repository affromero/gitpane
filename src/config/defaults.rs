use super::terminal::default_goto_command;
use super::*;

impl Default for SubmoduleConfig {
    fn default() -> Self {
        Self {
            ignore_dirty: false,
            warn_unpushed: default_warn_unpushed(),
        }
    }
}

impl Default for GithubConfig {
    fn default() -> Self {
        Self {
            enabled: default_github_enabled(),
            inbox: InboxScope::default(),
        }
    }
}

pub(super) fn default_github_enabled() -> bool {
    true
}

impl Default for TasksConfig {
    fn default() -> Self {
        Self {
            enabled: default_tasks_enabled(),
            provider: default_tasks_provider(),
            launch_command: None,
            launch_placement: None,
            list_command: None,
            detail_command: None,
            claim_command: None,
        }
    }
}

pub(super) fn default_tasks_enabled() -> bool {
    true
}

pub(super) fn default_tasks_provider() -> String {
    "auto".to_string()
}

impl Default for OpenConfig {
    fn default() -> Self {
        Self {
            command: None,
            placement: default_open_placement(),
        }
    }
}

impl Default for ReviewConfig {
    fn default() -> Self {
        Self {
            command: None,
            base: None,
            placement: default_review_placement(),
        }
    }
}

pub(super) fn default_open_placement() -> String {
    "command".to_string()
}

pub(super) fn default_review_placement() -> String {
    "new-window".to_string()
}

impl Default for GotoConfig {
    fn default() -> Self {
        Self {
            command: default_goto_command(),
        }
    }
}

pub(super) fn default_warn_unpushed() -> bool {
    true
}

pub(super) fn default_show_stats() -> bool {
    true
}

pub(super) fn default_label_max_len() -> usize {
    24
}

impl Default for GraphConfig {
    fn default() -> Self {
        Self {
            branches: BranchFilter::default(),
            label_max_len: default_label_max_len(),
            show_stats: default_show_stats(),
        }
    }
}

pub(super) fn default_root_dirs() -> Vec<PathBuf> {
    super::home_dir()
        .map(|h| vec![h.join("Code")])
        .unwrap_or_default()
}

pub(super) fn default_scan_depth() -> usize {
    2
}

pub(super) fn default_theme_name() -> String {
    "default".into()
}

pub(super) fn default_debounce_ms() -> u64 {
    500
}

pub(super) fn default_refresh_cooldown_ms() -> u64 {
    5000
}

pub(super) fn default_watch_worktree_dirs() -> bool {
    false
}

pub(super) fn default_discovery_cooldown_secs() -> u64 {
    5
}

pub(super) fn default_poll_local_secs() -> u64 {
    5
}

pub(super) fn default_poll_fetch_secs() -> u64 {
    30
}

pub(super) fn default_max_concurrent_polls() -> usize {
    4
}

pub(super) fn default_watch_exclude_dirs() -> Vec<String> {
    [
        "node_modules",
        "target",
        ".build",
        "dist",
        "vendor",
        ".venv",
        "__pycache__",
        ".next",
        "Pods",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

pub(super) fn default_frame_rate() -> u16 {
    10
}

pub(super) fn default_show_liveness() -> bool {
    true
}

pub(super) fn default_expand_worktrees() -> bool {
    true
}

pub(super) fn default_date_format() -> String {
    "%Y-%m-%d %H:%M".to_owned()
}

pub(super) fn default_date_format_short() -> String {
    "%y-%m-%d %H:%M".to_owned()
}

pub(super) fn default_time_zone() -> String {
    crate::worktree_details::format::LOCAL_ZONE.to_owned()
}

pub(super) fn default_created_tolerance_secs() -> u64 {
    60
}

pub(super) fn default_auto_measure() -> bool {
    true
}

// A scan of a checkout with large build output can take minutes on a busy disk.
pub(super) fn default_time_budget_ms() -> u64 {
    300_000
}

pub(super) fn default_max_entries() -> u64 {
    5_000_000
}

// Parallel metadata walks contend in the macOS kernel, so one at a time.
pub(super) fn default_max_concurrent_scans() -> usize {
    1
}

pub(super) fn default_response_grace_ms() -> u64 {
    5_000
}

impl Default for WorktreeConfig {
    fn default() -> Self {
        Self {
            dir: None,
            open_on_create: false,
            date_format: default_date_format(),
            date_format_short: default_date_format_short(),
            time_zone: default_time_zone(),
            created_tolerance_secs: default_created_tolerance_secs(),
        }
    }
}

impl Default for DiskUsageConfig {
    fn default() -> Self {
        Self {
            auto_measure: default_auto_measure(),
            time_budget_ms: default_time_budget_ms(),
            max_entries: default_max_entries(),
            max_concurrent: default_max_concurrent_scans(),
            response_grace_ms: default_response_grace_ms(),
        }
    }
}

pub(super) fn default_check_for_updates() -> bool {
    true
}

impl Default for WatchConfig {
    fn default() -> Self {
        Self {
            debounce_ms: default_debounce_ms(),
            refresh_cooldown_ms: default_refresh_cooldown_ms(),
            watch_worktree_dirs: default_watch_worktree_dirs(),
            poll_local_secs: default_poll_local_secs(),
            poll_fetch_secs: default_poll_fetch_secs(),
            max_concurrent_polls: default_max_concurrent_polls(),
            watch_exclude_dirs: default_watch_exclude_dirs(),
            discovery_cooldown_secs: default_discovery_cooldown_secs(),
            sleep_when_hidden: default_sleep_when_hidden(),
            doze_after_secs: default_doze_after_secs(),
        }
    }
}

pub(super) fn default_sleep_when_hidden() -> bool {
    true
}

pub(super) fn default_doze_after_secs() -> u64 {
    120
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            frame_rate: default_frame_rate(),
            check_for_updates: default_check_for_updates(),
            update_position: UpdatePosition::default(),
            show_liveness: default_show_liveness(),
            expand_worktrees: default_expand_worktrees(),
            collapsed_submodules: Default::default(),
            sync_repos: default_sync_repos(),
            sort: RepoSort::default(),
            language: default_language(),
            show_worktree_created: false,
            show_worktree_size: false,
        }
    }
}

pub(super) fn default_language() -> String {
    "en".to_string()
}

impl Default for Config {
    fn default() -> Self {
        Self {
            root_dirs: default_root_dirs(),
            excluded_repos: vec!["node_modules".into(), ".cargo".into()],
            pinned_repos: Vec::new(),
            scan_depth: default_scan_depth(),
            watch: WatchConfig::default(),
            ui: UiConfig::default(),
            graph: GraphConfig::default(),
            submodules: SubmoduleConfig::default(),
            github: GithubConfig::default(),
            tasks: TasksConfig::default(),
            open: OpenConfig::default(),
            review: ReviewConfig::default(),
            worktree: WorktreeConfig::default(),
            disk_usage: DiskUsageConfig::default(),
            herdr: HerdrConfig::default(),
            session: SessionConfig::default(),
            t3: T3Config::default(),
            goto: GotoConfig::default(),
            keybindings: Vec::new(),
            theme_name: default_theme_name(),
            theme: Theme::default(),
            runtime_theme_override: None,
            runtime_language_override: None,
            runtime_root_override: None,
            runtime_no_sync_repos: false,
            loaded_path: None,
            write_target_override: None,
            saved_snapshot: None,
            loaded_from_env: false,
            last_disk_stamp: None,
        }
    }
}

pub(super) fn default_forward_right_click() -> bool {
    false
}

pub(super) fn default_sync_repos() -> bool {
    true
}

pub(super) fn default_session_backend() -> String {
    "auto".to_string()
}

pub(super) fn default_emit_osc7501() -> bool {
    true
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            backend: default_session_backend(),
            emit_osc7501: default_emit_osc7501(),
        }
    }
}

impl Default for T3Config {
    fn default() -> Self {
        Self {
            enabled: false,
            command: default_t3_command(),
            poll_secs: default_t3_poll_secs(),
            timeout_secs: default_t3_timeout_secs(),
            max_lookups: default_t3_max_lookups(),
            project_roots: Vec::new(),
        }
    }
}

pub(super) fn default_t3_command() -> String {
    "t3".to_string()
}

pub(super) fn default_t3_poll_secs() -> u64 {
    30
}

pub(super) fn default_t3_timeout_secs() -> u64 {
    20
}

pub(super) fn default_t3_max_lookups() -> usize {
    8
}

impl Default for HerdrConfig {
    fn default() -> Self {
        Self {
            forward_right_click: default_forward_right_click(),
        }
    }
}
