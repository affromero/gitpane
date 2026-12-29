//! Live multiplexer process/agent activity coordination for the 5th panel.
//!
//! Matches live panes to the selected repository and its worktrees, excludes
//! gitpane's own pane, triggers bounded off-thread screen-tail capture, and
//! feeds structured [`LiveActivity`] entries into `TasksPanel`.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::action::{Action, TasksAction};
use crate::repo_id::RepoId;
use crate::session::activity::{LiveActivity, PaneActivityProbe, build_live_activity};
use crate::session::backends::LivePane;
use crate::session::visibility::PowerState;
use crate::tasks::TaskItem;
use crate::tasks::binding::resolve_worktree_task;

use super::{App, RepoTasksState};

/// Maximum live panes whose screen tail is captured per refresh for the
/// selected repository.
const MAX_TAIL_PROBES: usize = 4;

/// Cooldown before re-probing liveness for an unknown block ID (e.g. a remote
/// host terminal in a shared Rex session that local liveness never returns).
const UNKNOWN_BLOCK_PROBE_COOLDOWN: Duration = Duration::from_secs(10);
const MAX_UNKNOWN_BLOCK_ENTRIES: usize = 128;

pub(super) struct MatchScope {
    pub(super) path: PathBuf,
    pub(super) canonical: PathBuf,
    pub(super) label: Option<String>,
    branch: Option<String>,
    bound_task_id: Option<String>,
    pub(super) is_worktree: bool,
}

enum FocusedRepoMatch {
    Repo {
        repo_idx: usize,
        canonical: PathBuf,
    },
    Worktree {
        repo_idx: usize,
        wt_idx: usize,
        wt_path: PathBuf,
        wt_branch: String,
        canonical: PathBuf,
    },
}

impl FocusedRepoMatch {
    fn canonical(&self) -> &PathBuf {
        match self {
            Self::Repo { canonical, .. } | Self::Worktree { canonical, .. } => canonical,
        }
    }
}

impl App {
    fn match_repo_for_cwd(&self, cwd: &std::path::Path) -> Option<FocusedRepoMatch> {
        let mut best: Option<FocusedRepoMatch> = None;
        for (repo_idx, entry) in self.repo_list.repos.iter().enumerate() {
            let repo_canonical = &entry.canonical_path;
            if cwd.starts_with(repo_canonical) || cwd.starts_with(&entry.path) {
                let len = repo_canonical.as_os_str().len();
                if best
                    .as_ref()
                    .is_none_or(|b| len > b.canonical().as_os_str().len())
                {
                    best = Some(FocusedRepoMatch::Repo {
                        repo_idx,
                        canonical: repo_canonical.clone(),
                    });
                }
            }
            if let Some(status) = &entry.status {
                for (wt_idx, wt) in status.worktree_info.iter().enumerate() {
                    let wt_canonical = entry
                        .canonical_worktree_path(wt_idx)
                        .unwrap_or(wt.path.as_path());
                    if cwd.starts_with(wt_canonical) || cwd.starts_with(&wt.path) {
                        let len = wt_canonical.as_os_str().len();
                        if best
                            .as_ref()
                            .is_none_or(|b| len > b.canonical().as_os_str().len())
                        {
                            best = Some(FocusedRepoMatch::Worktree {
                                repo_idx,
                                wt_idx,
                                wt_path: wt.path.clone(),
                                wt_branch: wt.branch.clone(),
                                canonical: wt_canonical.to_path_buf(),
                            });
                        }
                    }
                }
            }
        }
        best
    }

    /// Follow the focused non-self multiplexer pane into its repository or
    /// worktree when the user switches panes or `cd`s into another repo.
    /// Leaves manual navigation alone while GitPane itself is focused or while
    /// a modal dialog or search input is open.
    pub(in crate::app) fn follow_focused_pane_repo(&mut self) {
        if !self.config.ui.show_liveness || self.text_selection_blocked() {
            return;
        }
        let focused = self
            .repo_list
            .live_panes()
            .iter()
            .find(|pane| pane.focused && !self.is_self_pane(pane))
            .map(|pane| (pane.handle.clone(), pane.cwd.clone()));
        let Some((handle, cwd)) = focused else {
            self.tasks.last_followed_pane = None;
            return;
        };
        let Some(matched) = self.match_repo_for_cwd(&cwd) else {
            return;
        };
        let next_key = (handle, matched.canonical().clone());
        if self.tasks.last_followed_pane.as_ref() == Some(&next_key) {
            return;
        }
        self.tasks.last_followed_pane = Some(next_key);

        match matched {
            FocusedRepoMatch::Worktree {
                repo_idx,
                wt_idx,
                wt_path,
                wt_branch,
                ..
            } => {
                if self
                    .active_worktree
                    .as_ref()
                    .is_some_and(|aw| aw.path == wt_path)
                {
                    return;
                }
                let Some(entry) = self.repo_list.repos.get(repo_idx) else {
                    return;
                };
                let repo_id = RepoId(entry.path.clone());
                let display_name = format!("{}:{}", entry.name, wt_branch);
                self.context_menu.hide();
                if !self.repo_list.select_worktree_row(repo_idx, wt_idx) {
                    self.repo_list.select_repo_row(repo_idx);
                }
                self.activate_path_context(wt_path, repo_id, display_name);
                self.github_touch_selection();
                self.tasks_touch_selection();
            }
            FocusedRepoMatch::Repo { repo_idx, .. } => {
                if self.active_worktree.is_none()
                    && self.repo_list.selected_index() == Some(repo_idx)
                {
                    return;
                }
                let Some(repo_id) = self
                    .repo_list
                    .repos
                    .get(repo_idx)
                    .map(|entry| RepoId(entry.path.clone()))
                else {
                    return;
                };
                self.select_repo_by_id(&repo_id);
            }
        }
    }

    pub(super) fn selected_repo_activity_scopes(&self, repo_id: &RepoId) -> Vec<MatchScope> {
        let mut scopes = Vec::new();
        let Some(idx) = self.repo_list.resolve_index(repo_id) else {
            return scopes;
        };
        let entry = &self.repo_list.repos[idx];
        if let Some(status) = &entry.status {
            for (wt_idx, wt) in status.worktree_info.iter().enumerate() {
                let canonical = entry
                    .canonical_worktree_path(wt_idx)
                    .unwrap_or(wt.path.as_path())
                    .to_path_buf();
                scopes.push(MatchScope {
                    path: wt.path.clone(),
                    canonical,
                    label: Some(wt.branch.clone()),
                    branch: Some(wt.branch.clone()),
                    bound_task_id: wt.bound_task_id.clone(),
                    is_worktree: true,
                });
            }
        }
        let repo_canonical = entry.canonical_path.clone();
        let branch = entry.status.as_ref().map(|s| s.branch.clone());
        scopes.push(MatchScope {
            path: entry.path.clone(),
            canonical: repo_canonical,
            label: branch.clone(),
            branch,
            bound_task_id: None,
            is_worktree: false,
        });
        // Match longest paths first so a worktree wins over a parent repo.
        scopes.sort_by_key(|s| std::cmp::Reverse(s.canonical.as_os_str().len()));
        scopes
    }

    fn is_self_pane(&self, pane: &LivePane) -> bool {
        if self
            .mux
            .current_pane_handle()
            .as_deref()
            .is_some_and(|own| own == pane.handle)
        {
            return true;
        }
        if pane
            .status
            .as_ref()
            .and_then(|s| s.app.as_deref())
            .is_some_and(|app| app.eq_ignore_ascii_case("gitpane"))
        {
            return true;
        }
        self.tasks
            .activity_probes
            .get(&pane.handle)
            .and_then(|p| p.foreground_command.as_deref())
            .is_some_and(|cmd| cmd.eq_ignore_ascii_case("gitpane"))
    }

    pub(super) fn matching_live_activities(
        &self,
    ) -> (Option<RepoId>, Vec<LiveActivity>, Option<String>) {
        if !self.config.ui.show_liveness {
            return (None, Vec::new(), None);
        }
        let Some((repo_id, _, _)) = self.tasks_target() else {
            return (None, Vec::new(), None);
        };
        let scopes = self.selected_repo_activity_scopes(&repo_id);
        if scopes.is_empty() {
            return (Some(repo_id), Vec::new(), None);
        }
        let known_tasks: Vec<TaskItem> = self
            .tasks
            .cache
            .get(&repo_id)
            .map(RepoTasksState::all_known_tasks)
            .unwrap_or_default();

        let mut activities: Vec<LiveActivity> = Vec::new();
        let mut focused_handle: Option<String> = None;
        for pane in self.repo_list.live_panes() {
            if self.is_self_pane(pane) {
                continue;
            }
            let Some(scope) = scopes
                .iter()
                .find(|s| pane.cwd.starts_with(&s.canonical) || pane.cwd.starts_with(&s.path))
            else {
                continue;
            };
            if pane.focused && focused_handle.is_none() {
                focused_handle = Some(pane.handle.clone());
            }
            let bound_task = if scope.is_worktree {
                scope.branch.as_deref().and_then(|branch| {
                    let badge = resolve_worktree_task(
                        branch,
                        scope.bound_task_id.as_deref(),
                        &known_tasks,
                    )?;
                    known_tasks
                        .iter()
                        .find(|t| t.id.eq_ignore_ascii_case(&badge.id))
                })
            } else {
                None
            };
            let probe = self.tasks.activity_probes.get(&pane.handle);
            activities.push(build_live_activity(
                pane,
                probe,
                scope.label.as_deref(),
                bound_task,
                &known_tasks,
            ));
        }

        activities.extend(self.t3_activities(&repo_id, &scopes));

        // Highest-urgency agent states first (Blocked > Error > Working > Done > Idle > plain).
        activities.sort_by(|a, b| {
            let pa = a.state.map_or(0, |s| s.priority());
            let pb = b.state.map_or(0, |s| s.priority());
            pb.cmp(&pa).then_with(|| a.handle.cmp(&b.handle))
        });

        (Some(repo_id), activities, focused_handle)
    }

    /// Number of non-self live panes currently matching the selected repo (and
    /// its worktrees). Drives auto-show of the 5th pane alongside active tasks.
    pub(super) fn selected_live_activity_count(&self) -> usize {
        self.matching_live_activities()
            .1
            .iter()
            .filter(|activity| activity.is_live())
            .count()
    }

    /// Push live process/agent activities for the selected repo into the 5th
    /// panel and optionally capture bounded screen tails off-thread.
    pub(in crate::app) fn refresh_live_activity(&mut self, capture_tails: bool) {
        if !self.config.tasks.enabled {
            return;
        }
        self.retarget_tasks_panel();
        let (target_id, activities, focused_handle) = self.matching_live_activities();
        let mut handles: Vec<String> = Vec::with_capacity(MAX_TAIL_PROBES);
        if let Some(fh) = focused_handle.as_ref() {
            handles.push(fh.clone());
        }
        for act in activities.iter().filter(|act| act.can_focus) {
            if handles.len() >= MAX_TAIL_PROBES {
                break;
            }
            if !handles.iter().any(|h| h == &act.handle) {
                handles.push(act.handle.clone());
            }
        }
        self.tasks
            .panel
            .set_live_activities(activities, focused_handle.as_deref());

        if !capture_tails
            || handles.is_empty()
            || self.power == PowerState::DeepSleep
            || !self.config.ui.show_liveness
        {
            return;
        }
        let Some(repo_id) = target_id else {
            return;
        };
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            return;
        };

        self.tasks.activity_gen = self.tasks.activity_gen.wrapping_add(1);
        let generation = self.tasks.activity_gen;
        let mux = self.mux;
        let tx = self.action_tx.clone();
        rt.spawn_blocking(move || {
            let mut probes: Vec<(String, PaneActivityProbe)> = Vec::with_capacity(handles.len());
            for handle in handles {
                if let Some(probe) = mux.capture_pane_activity(&handle) {
                    probes.push((handle, probe));
                }
            }
            let _ = tx.send(Action::Tasks(TasksAction::ActivityTailsLoaded {
                repo_id,
                generation,
                probes,
            }));
        });
    }

    pub(super) fn apply_activity_tails(
        &mut self,
        repo_id: RepoId,
        generation: u64,
        probes: Vec<(String, PaneActivityProbe)>,
    ) {
        if generation != self.tasks.activity_gen {
            return;
        }
        for (handle, probe) in probes {
            self.tasks.activity_probes.insert(handle, probe);
        }
        if self.tasks_target().map(|t| t.0) == Some(repo_id) {
            self.refresh_live_activity(false);
        }
    }

    /// Start the real-time `rex events` listener when running inside Rex with
    /// liveness enabled so pane focus and `cd` changes apply in milliseconds.
    pub(in crate::app) fn start_rex_event_watcher(&mut self) {
        if self.mux == crate::session::env::Multiplexer::Rex
            && self.config.ui.show_liveness
            && self.tasks.rex_watcher.is_none()
        {
            self.tasks.rex_watcher = crate::session::backends::rex::events::RexEventWatcher::spawn(
                self.action_tx.clone(),
            );
        }
    }

    pub(in crate::app) fn set_rex_watcher_paused(&self, paused: bool) {
        if let Some(watcher) = &self.tasks.rex_watcher {
            watcher.set_paused(paused);
        }
    }

    /// Reconcile an incoming liveness probe snapshot against any real-time Rex
    /// events that arrived while the probe was in flight, preventing stale
    /// snapshots from reverting instant focus or `cd` updates.
    pub(in crate::app) fn reconcile_liveness_probe_panes(&mut self, panes: &mut [LivePane]) {
        let live_handles: HashSet<&str> = panes.iter().map(|p| p.handle.as_str()).collect();
        self.tasks
            .activity_probes
            .retain(|handle, _| live_handles.contains(handle.as_str()));
        self.tasks
            .unknown_block_probes
            .retain(|handle, _| !live_handles.contains(handle.as_str()));

        if self.tasks.rex_event_gen != self.tasks.liveness_probe_gen {
            for pane in panes.iter_mut() {
                if let Some(cwd) = self.tasks.rex_cwd_overrides.get(&pane.handle) {
                    pane.cwd = cwd.clone();
                }
            }
            if let Some(ref focused_override) = self.tasks.rex_focus_override {
                let target_is_own = focused_override.as_deref().is_some_and(|id| {
                    self.mux
                        .current_pane_handle()
                        .as_deref()
                        .is_some_and(|own| own == id)
                });
                let target_known = focused_override.is_none()
                    || target_is_own
                    || focused_override
                        .as_deref()
                        .is_some_and(|id| panes.iter().any(|p| p.handle == id));
                if target_known {
                    for pane in panes.iter_mut() {
                        pane.focused = focused_override.as_deref() == Some(pane.handle.as_str());
                    }
                }
            }
            // Schedule one fresh follow-up probe so any newly created pane or
            // status update catches up cleanly once the current probe completes.
            self.tasks.liveness_probe_pending = true;
        } else {
            self.tasks.rex_focus_override = None;
            self.tasks.rex_cwd_overrides.clear();
        }
    }

    pub(super) fn apply_rex_focus_changed(&mut self, focused_block_id: Option<String>) {
        if !self.config.ui.show_liveness || self.power == PowerState::DeepSleep {
            return;
        }
        let is_own = focused_block_id.as_deref().is_some_and(|id| {
            self.mux
                .current_pane_handle()
                .as_deref()
                .is_some_and(|own| own == id)
        });
        let known_target = focused_block_id
            .as_deref()
            .is_some_and(|id| self.repo_list.live_panes().iter().any(|p| p.handle == id));

        // Dedupe against actual app state so missed events (e.g. during DeepSleep)
        // or overwritten probe snapshots are never suppressed by stale thread cache.
        let current_focused = self
            .repo_list
            .live_panes()
            .iter()
            .find(|p| p.focused)
            .map(|p| p.handle.as_str());
        let expected_focused = if is_own {
            None
        } else {
            focused_block_id.as_deref()
        };
        if (known_target || is_own || focused_block_id.is_none())
            && current_focused == expected_focused
            && self.tasks.rex_focus_override.as_ref() == Some(&focused_block_id)
        {
            return;
        }

        self.tasks.rex_event_gen = self.tasks.rex_event_gen.wrapping_add(1);
        self.tasks.rex_focus_override = Some(focused_block_id.clone());

        if focused_block_id.is_some() && !known_target && !is_own {
            // Preserve current follow state until the probe discovers the new pane
            // instead of flashing unfocused.
            self.spawn_liveness_probe();
            return;
        }

        for pane in self.repo_list.live_panes_mut() {
            pane.focused = expected_focused == Some(pane.handle.as_str());
        }
        self.follow_focused_pane_repo();
        self.refresh_live_activity(true);
    }

    pub(super) fn apply_rex_pane_process_changed(
        &mut self,
        block_id: String,
        cwd: Option<PathBuf>,
        foreground_name: Option<String>,
    ) {
        if !self.config.ui.show_liveness || self.power == PowerState::DeepSleep {
            return;
        }
        let mut found = false;
        let mut cwd_changed = false;
        for pane in self.repo_list.live_panes_mut() {
            if pane.handle == block_id {
                if let Some(new_cwd) = cwd.as_ref()
                    && &pane.cwd != new_cwd
                {
                    pane.cwd = new_cwd.clone();
                    cwd_changed = true;
                }
                found = true;
                break;
            }
        }
        if !found {
            let now = Instant::now();
            let recently_probed =
                self.tasks
                    .unknown_block_probes
                    .get(&block_id)
                    .is_some_and(|prev| {
                        now.saturating_duration_since(*prev) < UNKNOWN_BLOCK_PROBE_COOLDOWN
                    });
            if !recently_probed {
                if self.tasks.unknown_block_probes.len() >= MAX_UNKNOWN_BLOCK_ENTRIES {
                    self.tasks.unknown_block_probes.clear();
                }
                self.tasks.unknown_block_probes.insert(block_id, now);
                self.spawn_liveness_probe();
            }
            return;
        }

        let mut fg_changed = false;
        if let Some(fg) = foreground_name {
            let probe = self
                .tasks
                .activity_probes
                .entry(block_id.clone())
                .or_default();
            if probe.foreground_command.as_deref() != Some(fg.as_str()) {
                probe.foreground_command = Some(fg);
                fg_changed = true;
            }
        }
        if cwd_changed && let Some(new_cwd) = cwd {
            self.tasks.rex_event_gen = self.tasks.rex_event_gen.wrapping_add(1);
            self.tasks.rex_cwd_overrides.insert(block_id, new_cwd);
        }
        if !cwd_changed && !fg_changed {
            return;
        }
        self.follow_focused_pane_repo();
        self.refresh_live_activity(false);
    }
}
