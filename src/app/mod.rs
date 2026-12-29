use color_eyre::Result;
use crossterm::event::{KeyCode, KeyModifiers};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};

pub(crate) use tasks::T3Refresh;

use crate::action::Action;
use crate::components::Component;
use crate::components::commit_box::CommitBox;
use crate::components::confirm_dialog::ConfirmDialog;
use crate::components::context_menu::ContextMenu;
use crate::components::file_list::FileList;
use crate::components::git_graph::GitGraph;
use crate::components::github_panel::GithubPanel;
use crate::components::graph_menu::context_menu::GraphContextMenu;
use crate::components::graph_menu::filter_picker::GraphFilterPicker;
use crate::components::path_input::PathInput;
use crate::components::picker::Picker;
use crate::components::repo_list::{Details, RepoList};
use crate::components::status_bar::StatusBar;
use crate::components::theme_picker::ThemePicker;
use crate::config::BranchFilter;
use crate::config::Config;
use crate::config::UpdatePosition;
use crate::event::Event;
use crate::git::graph::GraphOptions;
use crate::git::scanner;
use crate::git::status::RepoStatus;
use crate::i18n::t;
use crate::repo_id::RepoId;
use crate::session::visibility::PowerState;
use crate::theme::{Theme, discover_all_theme_names, load_theme};
use crate::tui::Tui;
use crate::watcher::RepoWatcher;

mod actions;
mod commit;
mod config_sync;
mod fetch_diagnostics;
mod github;
mod guards;
mod input;
mod language;
pub(crate) mod launch;
mod render;
mod repo_admin;
mod rex_selection;
mod selection;
mod stash;
mod tasks;
#[cfg(test)]
mod tests;
pub(crate) mod workflow;

use guards::{
    GitOpGuard, MUTATING_GIT_OPS, StatusGuard, WatcherSlot, WorktreeRefreshGuard, emit_osc52_copy,
    first_stderr_line,
};
pub(crate) use guards::{base64_encode, mutating_git_ops};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FocusPanel {
    Repos,
    Changes,
    Graph,
    GitHub,
    Tasks,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SortOrder {
    Alphabetical,
    ReverseAlphabetical,
    DirtyFirst,
}

impl SortOrder {
    fn next(self) -> Self {
        match self {
            Self::Alphabetical => Self::ReverseAlphabetical,
            Self::ReverseAlphabetical => Self::DirtyFirst,
            Self::DirtyFirst => Self::Alphabetical,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Alphabetical => "A-Z",
            Self::ReverseAlphabetical => "Z-A",
            Self::DirtyFirst => crate::i18n::t!("status.sort_dirty"),
        }
    }
}

impl From<crate::config::RepoSort> for SortOrder {
    fn from(sort: crate::config::RepoSort) -> Self {
        match sort {
            crate::config::RepoSort::Alphabetical => Self::Alphabetical,
            crate::config::RepoSort::Reverse => Self::ReverseAlphabetical,
            crate::config::RepoSort::Dirty => Self::DirtyFirst,
        }
    }
}

pub(crate) struct App {
    config: Config,
    last_config_check: Option<Instant>,
    should_quit: bool,
    /// Second quit request: exit without waiting for in-flight git ops.
    force_quit: bool,
    repo_list: RepoList,
    file_list: FileList,
    git_graph: GitGraph,
    graph_context_menu: GraphContextMenu,
    graph_filter_picker: GraphFilterPicker,
    github_panel: GithubPanel,
    tasks: tasks::TasksController,
    confirm_dialog: ConfirmDialog,
    context_menu: ContextMenu,
    path_input: PathInput,
    commit_box: CommitBox,
    status_bar: StatusBar,
    theme_picker: ThemePicker,
    picker: Picker,
    /// What the picker is currently choosing for, parked until it resolves.
    pending_pick: Option<PendingPick>,
    placement_generation: u64,
    focus: FocusPanel,
    sort_order: SortOrder,
    /// The terminal multiplexer this instance runs under, resolved once at
    /// startup (the first detect shells out to tmux, so it must not happen
    /// mid-interaction in the main loop).
    mux: crate::session::env::Multiplexer,
    action_tx: UnboundedSender<Action>,
    action_rx: UnboundedReceiver<Action>,
    repo_area: Rect,
    changes_area: Rect,
    graph_area: Rect,
    /// Area of the optional GitHub panel; `Rect::default()` when hidden.
    github_area: Rect,
    /// Area of the optional Tasks panel; `Rect::default()` when hidden.
    tasks_area: Rect,
    /// Bottom status bar rect from the last frame (for horizontal scroll / drag).
    status_area: Rect,
    /// Active symbol hover explanation for the bottom status bar.
    hover_hint: Option<crate::components::repo_list::HoverHint>,
    /// Cached issue/PR data per repo (see [`github::GithubState`]).
    github_cache: HashMap<RepoId, github::GithubState>,
    /// Manual override for the GitHub panel: `None` auto (show when the repo has
    /// open items), `Some(true)`/`Some(false)` force open/closed. Reset on nav.
    github_forced: Option<bool>,
    /// Whether the GitHub panel was drawn last frame; gates focus cycling and
    /// mouse focus so they never land on a hidden panel.
    github_visible: bool,
    /// Monotonic selection counter used to debounce GitHub fetches.
    github_select_gen: u64,
    /// Which issues/PRs the panel lists (open/all/closed); reset on nav.
    github_state_filter: github::GithubStateFilter,
    error_message: Option<(String, Instant)>,
    success_message: Option<(String, Instant)>,
    /// Long-lived system clipboard. Kept alive so the platform backend's
    /// selection-serving thread survives past a single copy. Creating and
    /// dropping a `Clipboard` per copy kills that thread immediately, which on
    /// Wayland (X11 fallback) or X11 without a clipboard manager leaves the
    /// clipboard empty right after "Copied to clipboard". Lazily created on
    /// first use; reset on error so a stale connection is retried fresh.
    clipboard: Option<arboard::Clipboard>,
    /// Which border is being dragged: 0..visible_panels-1 in visual order.
    dragging_border: Option<u8>,
    text_selection: selection::TextSelection,
    /// Fraction of the layout axis for each border (0.0..1.0) in visual order
    /// (Repos, Changes, optional GitHub, optional Tasks, Graph). Applies to
    /// width in horizontal mode, height in vertical mode.
    border_frac: [f64; 4],
    /// True when the layout is horizontal (side-by-side panels)
    horizontal_layout: bool,
    /// Newer version available (set by background update check)
    update_version: Option<String>,
    /// Where to render the update notification
    update_position: UpdatePosition,
    /// Show the keybindings and symbols help overlay
    show_help: bool,
    help_scroll: u16,
    help_max_scroll: u16,
    help_area: Rect,
    workflow: workflow::Overlay,
    fetch_diagnostics: Option<fetch_diagnostics::Panel>,
    /// Limits concurrent poll/refresh tasks to avoid CPU spikes
    poll_semaphore: Arc<tokio::sync::Semaphore>,
    /// Repos with an in-flight status query (prevents duplicate spawns)
    pending_status: HashSet<RepoId>,
    /// In-flight mutating git operations per repo (pull, push, commit, worktree, file ops)
    active_git_ops: HashMap<RepoId, usize>,
    /// Repos that changed while a status query or mutating op was in-flight (re-queued on completion)
    dirty_repos: HashSet<RepoId>,
    /// Last time a status query finished per repo.
    last_refresh: HashMap<RepoId, Instant>,
    /// Repos with a trailing watcher refresh already scheduled.
    refresh_scheduled: HashSet<RepoId>,
    /// When a worktree row is selected, stores context for diff/status routing
    /// and live-polling the worktree's changes.
    active_worktree: Option<ActiveWorktree>,
    /// True while a tmux liveness probe is running, so polls don't pile up
    /// blocking tasks (and results stay in order) if tmux stalls.
    liveness_probe_in_flight: bool,
    /// Most recent liveness failure, until the next successful probe.
    liveness_error: Option<String>,
    theme: Arc<crate::theme::Theme>,
    /// Filesystem watcher owning the notify debouncer. Held so its `Drop`
    /// (which stops the underlying watches) only fires when we deliberately
    /// replace it via `rebuild_watcher`. Shared so the watcher can be built on
    /// a blocking thread and dropped into this slot once ready.
    watcher: Arc<Mutex<WatcherSlot>>,
    /// Clone of `Tui::event_tx` so `rebuild_watcher` can run outside `run()`.
    tui_event_tx: Option<UnboundedSender<Event>>,
    /// Wall-clock of the last `DiscoverNewRepos` dispatch driven by a
    /// `ReposRootChanged` event. Drives the leading-edge cooldown that
    /// coalesces FS-event storms (e.g., the file deluge during `git clone`).
    last_discovery: Option<Instant>,
    /// True between a cooldown-suppressed `ReposRootChanged` and the
    /// trailing-edge `DiscoverNewRepos` that fires once cooldown expires.
    /// Prevents spawning a second deferred fire while one is already pending.
    discovery_pending: bool,
    /// Current power state from the tmux visibility probe (`Awake` when not
    /// under tmux). The Tui already gates its own timers; the app uses this
    /// to gate watcher-driven work while deep asleep.
    power: PowerState,
    /// A `ReposRootChanged` arrived while deep asleep; replay it on wake.
    discovery_deferred: bool,
    /// Tracks terminal window focus (`FocusGained` / `FocusLost`) for
    /// OSC 7501 error badges.
    window_focused: bool,
    /// True after emitting an unfocused OSC 7501 `error` badge until cleared.
    osc7501_error_active: bool,
}

#[derive(Clone)]
struct ActiveWorktree {
    path: std::path::PathBuf,
    repo_id: RepoId,
    display_name: String,
    submodules: Vec<crate::git::status::SubmoduleInfo>,
    last_status: Option<RepoStatus>,
    refresh_in_flight: bool,
}

/// A launch (`open`/`review`) parked while the placement picker is open, so it
/// can be resumed with the chosen placement.
struct PendingLaunch {
    dir: std::path::PathBuf,
    target: std::path::PathBuf,
    command: Option<String>,
    base: Option<String>,
    task: Option<(String, String)>,
    label: &'static str,
}

/// What the shared [`Picker`] is choosing for, so `PickerChose` can route the
/// selected value.
enum PendingPick {
    /// `placement = "ask"`: the value is the chosen tmux placement; resume this launch.
    Launch(PendingLaunch),
    /// "Attach session": the value is the chosen tmux session name.
    GotoSession,
    /// The value is the chosen `[ui] language`.
    Language,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RefreshDecision {
    Now,
    Later(Duration),
}

fn refresh_decision(last: Option<Instant>, now: Instant, cooldown: Duration) -> RefreshDecision {
    if let Some(last) = last {
        let elapsed = now.saturating_duration_since(last);
        if elapsed < cooldown {
            return RefreshDecision::Later(cooldown - elapsed);
        }
    }

    RefreshDecision::Now
}

fn graph_status_changed(
    previous: Option<&RepoStatus>,
    next: &RepoStatus,
    filter: BranchFilter,
) -> bool {
    let Some(previous) = previous else {
        return true;
    };

    // Reload when a ref the graph actually renders moves. Scope the comparison
    // to the active filter so, e.g., a fetch that advances a remote-tracking ref
    // does not reload a local-only graph. `None` draws only commits reachable
    // from HEAD (covered by `head_oid`), so no ref bucket applies.
    let prev_refs = &previous.refs;
    let next_refs = &next.refs;
    let refs_changed = match filter {
        BranchFilter::All => prev_refs != next_refs,
        BranchFilter::Local => {
            prev_refs.local != next_refs.local || prev_refs.tags != next_refs.tags
        }
        BranchFilter::Remote => {
            prev_refs.remote != next_refs.remote || prev_refs.tags != next_refs.tags
        }
        BranchFilter::None => false,
    };

    refs_changed
        || previous.branch != next.branch
        || previous.head_oid != next.head_oid
        || previous.ahead != next.ahead
        || previous.behind != next.behind
        || previous.stashes.len() != next.stashes.len()
        || previous
            .stashes
            .iter()
            .zip(next.stashes.iter())
            .any(|(previous, next)| previous.oid != next.oid)
}

impl App {
    pub fn new(config: Config) -> color_eyre::Result<Self> {
        let mux = crate::session::env::Multiplexer::resolve(&config.session.backend).map_err(
            |error| color_eyre::eyre::eyre!(t!("app.session_backend_failed", error = error)),
        )?;
        let repo_paths = scanner::discover_repos(&config);
        let (action_tx, action_rx) = mpsc::unbounded_channel();
        let theme = Arc::new(config.theme.clone());

        let mut git_graph = GitGraph::new(theme.clone());
        git_graph.graph_options = GraphOptions {
            branch_filter: config.graph.branches,
            label_max_len: config.graph.label_max_len,
            first_parent: false,
            show_stats: config.graph.show_stats,
            filters: crate::git::graph::GraphFilters::default(),
        };

        let update_position = config.ui.update_position;
        let sort_order = SortOrder::from(config.ui.sort);
        let poll_semaphore = Arc::new(tokio::sync::Semaphore::new(
            config.watch.max_concurrent_polls,
        ));
        // Roots are cloned before `config` moves into `Self` below; the repo
        // list needs them to render each repo's relative display path.
        let roots = config.effective_root_dirs().into_owned();
        let expand_worktrees = config.ui.expand_worktrees;

        let mut app = Self {
            config,
            last_config_check: None,
            should_quit: false,
            force_quit: false,
            repo_list: RepoList::new(repo_paths, roots, expand_worktrees, theme.clone()),
            file_list: FileList::new(theme.clone()),
            git_graph,
            graph_context_menu: GraphContextMenu::new(theme.clone()),
            graph_filter_picker: GraphFilterPicker::new(theme.clone()),
            github_panel: GithubPanel::new(theme.clone()),
            tasks: tasks::TasksController::new(theme.clone()),
            confirm_dialog: ConfirmDialog::new(theme.clone()),
            context_menu: ContextMenu::new(theme.clone()),
            path_input: PathInput::new(theme.clone()),
            commit_box: CommitBox::new(theme.clone()),
            status_bar: StatusBar::new(theme.clone()),
            theme_picker: ThemePicker::new(theme.clone()),
            picker: Picker::new(theme.clone()),
            pending_pick: None,
            placement_generation: 0,
            focus: FocusPanel::Repos,
            sort_order,
            mux,
            action_tx,
            action_rx,
            repo_area: Rect::default(),
            changes_area: Rect::default(),
            graph_area: Rect::default(),
            github_area: Rect::default(),
            tasks_area: Rect::default(),
            status_area: Rect::default(),
            hover_hint: None,
            github_cache: HashMap::new(),
            github_forced: None,
            github_visible: false,
            github_select_gen: 0,
            github_state_filter: github::GithubStateFilter::default(),
            error_message: None,
            success_message: None,
            clipboard: None,
            dragging_border: None,
            text_selection: selection::TextSelection::default(),
            border_frac: [0.22, 0.44, 0.63, 0.82],
            horizontal_layout: false,
            update_version: None,
            update_position,
            show_help: false,
            help_scroll: 0,
            help_max_scroll: 0,
            help_area: Rect::default(),
            workflow: workflow::Overlay::default(),
            fetch_diagnostics: None,
            poll_semaphore,
            pending_status: HashSet::new(),
            active_git_ops: HashMap::new(),
            dirty_repos: HashSet::new(),
            last_refresh: HashMap::new(),
            refresh_scheduled: HashSet::new(),
            active_worktree: None,
            liveness_probe_in_flight: false,
            liveness_error: None,
            theme,
            watcher: Arc::new(Mutex::new(WatcherSlot::default())),
            tui_event_tx: None,
            last_discovery: None,
            discovery_pending: false,
            power: PowerState::Awake,
            discovery_deferred: false,
            window_focused: true,
            osc7501_error_active: false,
        };
        // `discover_repos` orders by basename, but rows are labelled and
        // re-sorted by breadcrumb path. Sorting here means the list the user
        // first sees already matches what the next rescan will produce.
        // `sort_repos` preserves the selection `RepoList::new` put on the
        // pre-sort first repo; at startup the user has selected nothing yet,
        // so land on the first *sorted* row instead.
        app.repo_list.collapsed_submodules = app.config.ui.collapsed_submodules.clone();
        app.repo_list.details = Details::new(&app.config);
        app.sort_repos();
        app.repo_list.select_repo_row(0);
        Ok(app)
    }

    /// Order the repo list by the current `sort_order`. The sort is flat and
    /// case-insensitive: pinned repos take their alphabetical (or dirty)
    /// place like every other row — pinning controls persistence, not
    /// position. `App::new` calls this too, so the order at startup is the
    /// order every later rescan reproduces. The selected row is captured
    /// before the reorder and restored after — a sort changes where rows
    /// live, never which row the user is on.
    fn sort_repos(&mut self) {
        let keep = self.repo_list.selected_row_id();
        // Pinned submodules anchor to their (topmost) parent so they stay
        // adjacent under it in every order: groups sort by the anchor's key,
        // the anchor itself leads its group (`nested` ascending), and nested
        // siblings order among themselves. DirtyFirst deliberately groups by
        // the anchor's dirtiness — a submodule follows its parent instead of
        // floating away on its own dirty bit.
        let repos = &self.repo_list.repos;
        let mut keys: std::collections::HashMap<std::path::PathBuf, crate::git::repo_sort::Key> =
            std::collections::HashMap::with_capacity(repos.len());
        for entry in repos {
            let mut anchor = entry;
            while let Some(p) = crate::components::repo_list::submodule_parent(repos, anchor) {
                anchor = p;
            }
            let anchor_clean = !anchor.status.as_ref().is_some_and(|s| s.is_dirty);
            keys.insert(
                entry.path.clone(),
                crate::git::repo_sort::Key {
                    anchor_clean,
                    anchor: anchor.display.to_lowercase(),
                    nested: entry.path != anchor.path,
                    own: entry.display.to_lowercase(),
                },
            );
        }
        let order = match self.sort_order {
            SortOrder::Alphabetical => crate::git::repo_sort::Order::Alphabetical,
            SortOrder::ReverseAlphabetical => crate::git::repo_sort::Order::ReverseAlphabetical,
            SortOrder::DirtyFirst => crate::git::repo_sort::Order::DirtyFirst,
        };
        self.repo_list
            .repos
            .sort_by(|a, b| crate::git::repo_sort::compare(&keys[&a.path], &keys[&b.path], order));
        self.repo_list.reverse_submodules =
            matches!(order, crate::git::repo_sort::Order::ReverseAlphabetical);
        self.repo_list.resync_rows(keep);
    }

    /// Dirty-first order follows status: a repo moves when it turns dirty or
    /// clean. Statuses land after `App::new` sorts, when every repo still
    /// counts as clean, so without this a dirty-first startup stays
    /// alphabetical. The other orders ignore status.
    fn resort_after_status(&mut self, was_dirty: bool, is_dirty: bool) {
        if self.sort_order == SortOrder::DirtyFirst && was_dirty != is_dirty {
            self.sort_repos();
        }
    }
    /// Rebuild the filesystem watcher to match the current `repo_list.repos`
    /// and `config.root_dirs`. The new watcher is constructed before the old
    /// one is dropped, so a transient construction failure leaves the
    /// previous watches intact rather than silently going unwatched.
    ///
    /// On success, the old watcher is dropped by the `Some(w)` assignment.
    /// Events already buffered in the old watcher's routing channel may
    /// still surface briefly after the swap, routed against the stale
    /// repo set. Those late events are absorbed downstream:
    /// `Action::RefreshRepo` no-ops when `resolve_index` misses, and
    /// `Action::DiscoverNewRepos` is idempotent. We rely on those
    /// invariants rather than trying to drain the old channel here.
    /// Rebuild the filesystem watcher off the main loop. Walking each repo to
    /// install per-directory watches can take noticeable wall-clock time on
    /// large checkouts, so we build on a blocking thread and drop the finished
    /// watcher into the shared slot. The UI stays responsive meanwhile, and the
    /// periodic `PollLocal` timer covers the brief window before watches come
    /// online. Storing the new watcher drops the previous one, tearing down its
    /// watches; on error the previous watcher is left in place.
    fn rebuild_watcher(&mut self) {
        let Some(tx) = self.tui_event_tx.clone() else {
            return;
        };
        let repo_paths: Vec<_> = self
            .repo_list
            .repos
            .iter()
            .map(|r| r.path.clone())
            .collect();
        let root_dirs = self.config.effective_root_dirs().into_owned();
        let debounce_ms = self.config.watch.debounce_ms;
        let exclude_dirs = self.config.watch.watch_exclude_dirs.clone();
        let watch_worktree_dirs = self.config.watch.watch_worktree_dirs;
        let slot = Arc::clone(&self.watcher);
        // Request and installation use the same lock, so an older build can
        // never replace watches requested for a newer membership snapshot.
        let (generation, build) = {
            let mut slot = slot.lock().unwrap_or_else(|e| e.into_inner());
            (slot.request(), Arc::clone(&slot.build))
        };
        let repo_count = repo_paths.len();
        tokio::task::spawn_blocking(move || {
            // Keep at most one replacement alive alongside the current watcher.
            let _build = build.lock().unwrap_or_else(|e| e.into_inner());
            if slot.lock().unwrap_or_else(|e| e.into_inner()).requested != generation {
                return;
            }
            let started = std::time::Instant::now();
            match RepoWatcher::new(
                &repo_paths,
                &root_dirs,
                debounce_ms,
                tx,
                &exclude_dirs,
                watch_worktree_dirs,
            ) {
                Ok(w) => {
                    if !slot
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .install(generation, w)
                    {
                        return;
                    }
                    tracing::info!(
                        "filesystem watcher ready: {} repos in {:?}",
                        repo_count,
                        started.elapsed()
                    );
                }
                Err(e) => tracing::warn!(
                    "Failed to rebuild filesystem watcher; keeping previous watches: {}",
                    e
                ),
            }
        });
    }
    /// Auto-load graph + file list for the selected repo.
    fn sync_selection(&mut self) {
        // Retarget the GitHub and Tasks panels onto the (new) selection, debounced.
        self.github_touch_selection();
        self.tasks_touch_selection();
        // A stash preview is pinned to an immutable OID. A sort, rescan, or
        // status refresh must not replace it with the current working tree
        // while that snapshot still exists. A deleted stash (or its repo)
        // falls back to the working tree instead.
        self.reconcile_stash_preview();
        if let Some(stash) = self.file_list.stash_view()
            && self.repo_list.resolve_index(&stash.repo_id).is_some()
        {
            return;
        }
        // An active worktree/submodule context owns the detail panels. A sort,
        // rescan, or discovery must refresh *that* path, not reload the selected
        // parent row over it (a submodule is opened with the parent row still
        // selected, so the selected row is not the active target).
        if self.active_worktree.is_some() {
            self.refresh_active_worktree(false);
            return;
        }
        if let Some(idx) = self.repo_list.selected_index()
            && let Some(entry) = self.repo_list.repos.get(idx)
        {
            let name = entry.name.clone();
            let repo_id = RepoId(entry.path.clone());
            let files = entry
                .status
                .as_ref()
                .map(|s| s.files.clone())
                .unwrap_or_default();
            self.file_list.set_files(files, &name, repo_id);

            let path = entry.path.clone();
            self.git_graph.load_repo(path, &name);
        } else {
            self.file_list
                .set_files(Vec::new(), "", RepoId(std::path::PathBuf::new()));
            let options = self.git_graph.graph_options.clone();
            self.git_graph = GitGraph::new(self.theme.clone());
            self.git_graph.graph_options = options;
            let _ = self
                .git_graph
                .register_action_handler(self.action_tx.clone());
        }
    }
    /// Replace the live theme on App and every component.
    fn apply_theme(&mut self, theme: Arc<Theme>) {
        self.theme = theme.clone();
        self.repo_list.set_theme(theme.clone());
        self.file_list.set_theme(theme.clone());
        self.git_graph.set_theme(theme.clone());
        self.graph_context_menu.set_theme(theme.clone());
        self.graph_filter_picker.set_theme(theme.clone());
        self.github_panel.set_theme(theme.clone());
        self.tasks.panel.set_theme(theme.clone());
        self.confirm_dialog.set_theme(theme.clone());
        self.context_menu.set_theme(theme.clone());
        self.path_input.set_theme(theme.clone());
        self.commit_box.set_theme(theme.clone());
        self.status_bar.set_theme(theme.clone());
        self.theme_picker.set_theme(theme.clone());
        self.picker.set_theme(theme);
    }
    fn has_active_git_op(&self, id: &RepoId) -> bool {
        self.active_git_ops.get(id).copied().unwrap_or(0) > 0
    }

    fn begin_git_op(&mut self, id: &RepoId) -> GitOpGuard {
        *self.active_git_ops.entry(id.clone()).or_insert(0) += 1;
        let repo_name = self.repo_list.resolve_index(id).map(|idx| {
            self.repo_list.repos[idx].git_op = true;
            self.repo_list.repos[idx].name.clone()
        });
        self.osc7501_error_active = false;
        crate::session::backends::osc7501::emit(
            self.config.session.emit_osc7501,
            crate::session::backends::AgentState::Working,
            repo_name.as_deref(),
        );
        GitOpGuard::new(id.clone(), self.action_tx.clone())
    }

    fn finish_git_op(&mut self, id: &RepoId) {
        let still_active = match self.active_git_ops.get_mut(id) {
            Some(count) if *count > 1 => {
                *count -= 1;
                true
            }
            Some(_) => {
                self.active_git_ops.remove(id);
                false
            }
            None => false,
        };
        if !still_active {
            if let Some(idx) = self.repo_list.resolve_index(id) {
                self.repo_list.repos[idx].git_op = false;
            }
            if self.dirty_repos.remove(id) {
                self.schedule_refresh(id);
            }
        }
        if self.active_git_ops.is_empty() && !self.osc7501_error_active {
            crate::session::backends::osc7501::emit(
                self.config.session.emit_osc7501,
                crate::session::backends::AgentState::Idle,
                None,
            );
        }
    }

    fn schedule_refresh(&mut self, id: &RepoId) {
        if self.has_active_git_op(id) || self.pending_status.contains(id) {
            self.dirty_repos.insert(id.clone());
            tracing::debug!("skipping repo {}: already in-flight (marked dirty)", id);
            return;
        }

        let cooldown = Duration::from_millis(self.config.watch.refresh_cooldown_ms);
        let now = Instant::now();
        match refresh_decision(self.last_refresh.get(id).copied(), now, cooldown) {
            RefreshDecision::Now => {
                self.refresh_scheduled.remove(id);
                self.spawn_refresh_query(id.clone());
            }
            RefreshDecision::Later(wait) => {
                if self.refresh_scheduled.insert(id.clone()) {
                    let repo_id = id.clone();
                    let tx = self.action_tx.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(wait).await;
                        let _ = tx.send(Action::RefreshRepoAfterCooldown(repo_id));
                    });
                }
            }
        }
    }
    pub async fn run(&mut self) -> Result<()> {
        let mut tui = Tui::new()?
            .mouse(true)
            .mux(self.mux)
            .emit_osc7501(self.config.session.emit_osc7501)
            .poll_local_interval(std::time::Duration::from_secs(
                self.config.watch.poll_local_secs,
            ))
            .poll_fetch_interval(std::time::Duration::from_secs(
                self.config.watch.poll_fetch_secs,
            ))
            .sleep_when_hidden(self.config.watch.sleep_when_hidden)
            .doze_after(std::time::Duration::from_secs(
                self.config.watch.doze_after_secs,
            ));
        tui.enter()?;

        // Register action handlers
        self.repo_list
            .register_action_handler(self.action_tx.clone())?;
        self.file_list
            .register_action_handler(self.action_tx.clone())?;
        self.git_graph
            .register_action_handler(self.action_tx.clone())?;
        self.context_menu
            .register_action_handler(self.action_tx.clone())?;
        self.theme_picker
            .register_action_handler(self.action_tx.clone());

        // Init components
        self.repo_list.init()?;

        // Trigger immediate status poll so repos don't show "..." until the
        // first PollLocal timer fires. Goes through the semaphore-controlled path.
        self.action_tx.send(Action::PollLocal)?;

        // Start filesystem watcher. Stored on `self` so `Action::RescanRepos`
        // and `Action::DiscoverNewRepos` can rebuild it when the repo set
        // changes (otherwise newly-discovered repos would go unwatched).
        self.tui_event_tx = Some(tui.event_tx.clone());
        self.rebuild_watcher();
        self.start_rex_event_watcher();

        // Check for updates in the background
        if self.config.ui.check_for_updates {
            let tx = self.action_tx.clone();
            tokio::task::spawn_blocking(move || {
                if let Some(version) = crate::update::check_latest() {
                    let _ = tx.send(Action::UpdateAvailable(version));
                }
            });
        }

        // Warn once if the `git` binary is missing on PATH without spawning a
        // child process during TUI startup.
        if !crate::git::git_on_path() {
            self.action_tx
                .send(Action::Error(t!("app.git_not_found").to_string()))?;
        }

        let mut pane = rex_selection::Pane::restore(&mut self.repo_list);
        self.sync_selection();
        self.load_initial_reviews();

        loop {
            let mut dirty = false;
            tokio::select! {
                maybe_event = tui.event_rx.recv() => {
                    let Some(event) = maybe_event else { break };
                    dirty |= Self::event_marks_dirty(&event);
                    self.handle_event(event)?;
                }
                maybe_action = self.action_rx.recv() => {
                    let Some(action) = maybe_action else { break };
                    dirty |= self.dispatch_batched_action(action, &mut tui)?;
                }
            }

            // Drain any additional ready events and actions so bursts coalesce
            // into a single render pass instead of drawing per item.
            loop {
                let mut progressed = false;
                while let Ok(event) = tui.event_rx.try_recv() {
                    progressed = true;
                    dirty |= Self::event_marks_dirty(&event);
                    self.handle_event(event)?;
                }
                while let Ok(action) = self.action_rx.try_recv() {
                    progressed = true;
                    dirty |= self.dispatch_batched_action(action, &mut tui)?;
                }
                if !progressed {
                    break;
                }
            }

            if let Some(pane) = &mut pane {
                pane.remember(&self.repo_list);
            }
            if dirty {
                self.sync_worktree_usage();
                self.handle_action(Action::Render, &mut tui)?;
            }

            if self.ready_to_exit() {
                tui.exit()?;
                break;
            }
        }
        Ok(())
    }

    fn event_marks_dirty(event: &Event) -> bool {
        match event {
            Event::Init | Event::Key(_) | Event::Paste(_) | Event::Resize(_, _) => true,
            Event::Mouse(mouse) => mouse.kind != crossterm::event::MouseEventKind::Moved,
            _ => false,
        }
    }

    fn dispatch_batched_action(&mut self, action: Action, tui: &mut Tui) -> Result<bool> {
        if matches!(action, Action::Render) {
            return Ok(true);
        }
        let dirty = !matches!(action, Action::Tick | Action::PollLocal | Action::PollFetch);
        self.handle_action(action, tui)?;
        Ok(dirty)
    }

    /// Whether the run loop may exit now. Quitting waits for in-flight
    /// mutating git operations (their piped stdio dies with the process,
    /// SIGPIPE-ing the child mid-write) unless the user pressed quit a
    /// second time. The loop re-checks on every tick, so completion of the
    /// last operation exits within one tick.
    fn ready_to_exit(&self) -> bool {
        self.should_quit && (self.force_quit || MUTATING_GIT_OPS.load(Ordering::SeqCst) == 0)
    }

    /// Translate one TUI event into actions. Kept free of `Tui` so tests can
    /// feed events directly and assert on the resulting action stream.
    fn handle_event(&mut self, event: Event) -> Result<()> {
        match event {
            // A terminal signal quits at once rather than through
            // `Action::Quit`, which waits for in-flight git operations and
            // invites a second press. Nobody is going to press it: the process
            // is being shut down, and leaving the terminal in raw mode with
            // mouse reporting on is worse than a truncated child write.
            Event::Terminate => {
                self.should_quit = true;
                self.force_quit = true;
            }
            Event::Tick => {
                if self
                    .last_config_check
                    .is_none_or(|last| last.elapsed() >= Duration::from_secs(1))
                {
                    self.sync_shared_config();
                }
                // Housekeeping only; the run loop renders after the drain
                // whenever this tick flushed substantive background work.
                self.action_tx.send(Action::Tick)?;
            }
            Event::Key(key) => {
                self.handle_key_event(key)?;
            }
            Event::Mouse(mouse) => {
                self.handle_mouse_event(mouse)?;
            }
            Event::Paste(ref text) => {
                // Bracketed paste only targets the text input overlays.
                if self.commit_box.visible {
                    self.commit_box.paste(text);
                    self.action_tx.send(Action::Render)?;
                } else if self.path_input.visible {
                    self.path_input.paste(text);
                    self.action_tx.send(Action::Render)?;
                }
            }
            Event::Resize(w, h) => {
                self.hover_hint = None;
                self.action_tx.send(Action::Resize(w, h))?;
            }
            Event::RepoChanged(ref path) => {
                // Deep asleep: nobody can see the pane, and the wake-time
                // PollLocal rescans every repo anyway. (Doze still refreshes:
                // a visible dashboard must track real changes.)
                if self.power != PowerState::DeepSleep {
                    self.action_tx
                        .send(Action::RefreshRepo(RepoId(path.clone())))?;
                }
            }
            Event::ReposRootChanged => {
                // Deep asleep: remember that the root changed and replay on
                // wake, instead of walking the root dirs for nobody.
                if self.power == PowerState::DeepSleep {
                    self.discovery_deferred = true;
                    return Ok(());
                }
                // Leading-edge: fire immediately if outside cooldown.
                // Trailing-edge: if events arrive during cooldown,
                // schedule one deferred fire so we still pick up
                // repos that finished cloning mid-burst.
                let cooldown =
                    std::time::Duration::from_secs(self.config.watch.discovery_cooldown_secs);
                let now = Instant::now();
                let elapsed = self.last_discovery.map(|t| now.duration_since(t));
                let in_cooldown = elapsed.is_some_and(|d| d < cooldown);
                if !in_cooldown {
                    self.last_discovery = Some(now);
                    self.discovery_pending = false;
                    self.action_tx.send(Action::DiscoverNewRepos)?;
                } else if !self.discovery_pending {
                    self.discovery_pending = true;
                    let wait = cooldown.saturating_sub(elapsed.unwrap_or_default());
                    let tx = self.action_tx.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(wait).await;
                        let _ = tx.send(Action::DiscoverNewRepos);
                    });
                }
            }
            Event::PollLocal => {
                self.action_tx.send(Action::PollLocal)?;
            }
            Event::PollFetch => {
                self.action_tx.send(Action::PollFetch)?;
            }
            Event::FocusGained => {
                self.window_focused = true;
                if self.osc7501_error_active {
                    self.osc7501_error_active = false;
                    if self.active_git_ops.is_empty() {
                        crate::session::backends::osc7501::emit(
                            self.config.session.emit_osc7501,
                            crate::session::backends::AgentState::Idle,
                            None,
                        );
                    }
                }
                self.sync_shared_config();
                self.refresh_inbox_reviews(false);
                if let Some(entry) = self.repo_list.selected_repo() {
                    self.action_tx
                        .send(Action::RefreshRepo(RepoId(entry.path.clone())))?;
                }
            }
            Event::FocusLost => {
                self.window_focused = false;
                if self.hover_hint.take().is_some() {
                    self.action_tx.send(Action::Render)?;
                }
            }
            Event::Power(state) => {
                let previous = self.power;
                self.power = state;
                self.set_rex_watcher_paused(state == PowerState::DeepSleep);
                if state == PowerState::Awake && previous != PowerState::Awake {
                    self.refresh_inbox_reviews(false);
                }
                if previous == PowerState::DeepSleep && state != PowerState::DeepSleep {
                    self.sync_shared_config();
                    // Waking from deep sleep: when waking to Awake, the Tui's
                    // re-enabled local timer already fires an immediate
                    // PollLocal. If waking directly into Doze, schedule one
                    // local poll here so changes missed while hidden resync.
                    if state == PowerState::Doze {
                        self.action_tx.send(Action::PollLocal)?;
                    }
                    if self.discovery_deferred {
                        self.discovery_deferred = false;
                        self.handle_event(Event::ReposRootChanged)?;
                    }
                    self.action_tx.send(Action::Render)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}
