//! Live multiplexer process/agent activity coordination for the 5th panel.
//!
//! Matches live panes to the selected repository and its worktrees, excludes
//! gitpane's own pane, triggers bounded off-thread screen-tail capture, and
//! feeds structured [`LiveActivity`] entries into `TasksPanel`.

use std::path::PathBuf;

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

struct MatchScope {
    path: PathBuf,
    canonical: PathBuf,
    label: Option<String>,
    branch: Option<String>,
    bound_task_id: Option<String>,
    is_worktree: bool,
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
            let repo_canonical = entry
                .path
                .canonicalize()
                .unwrap_or_else(|_| entry.path.clone());
            if cwd.starts_with(&repo_canonical) || cwd.starts_with(&entry.path) {
                let len = repo_canonical.as_os_str().len();
                if best
                    .as_ref()
                    .is_none_or(|b| len > b.canonical().as_os_str().len())
                {
                    best = Some(FocusedRepoMatch::Repo {
                        repo_idx,
                        canonical: repo_canonical,
                    });
                }
            }
            if let Some(status) = &entry.status {
                for (wt_idx, wt) in status.worktree_info.iter().enumerate() {
                    let wt_canonical = wt.path.canonicalize().unwrap_or_else(|_| wt.path.clone());
                    if cwd.starts_with(&wt_canonical) || cwd.starts_with(&wt.path) {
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
                                canonical: wt_canonical,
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
    /// Leaves manual navigation alone while GitPane itself is focused.
    pub(in crate::app) fn follow_focused_pane_repo(&mut self) {
        if !self.config.ui.show_liveness {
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
                let Some(entry) = self.repo_list.repos.get(repo_idx) else {
                    return;
                };
                let name = entry.name.clone();
                let path = entry.path.clone();
                let repo_id = RepoId(path.clone());
                let files = entry
                    .status
                    .as_ref()
                    .map(|s| s.files.clone())
                    .unwrap_or_default();
                self.context_menu.hide();
                self.active_worktree = None;
                self.file_list.set_files(files, &name, repo_id);
                self.git_graph.load_repo(path, &name);
                self.repo_list.select_repo_row(repo_idx);
                self.github_touch_selection();
                self.tasks_touch_selection();
            }
        }
    }

    fn selected_repo_activity_scopes(&self, repo_id: &RepoId) -> Vec<MatchScope> {
        let mut scopes = Vec::new();
        let Some(idx) = self.repo_list.resolve_index(repo_id) else {
            return scopes;
        };
        let entry = &self.repo_list.repos[idx];
        if let Some(status) = &entry.status {
            for wt in &status.worktree_info {
                let canonical = wt.path.canonicalize().unwrap_or_else(|_| wt.path.clone());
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
        let repo_canonical = entry
            .path
            .canonicalize()
            .unwrap_or_else(|_| entry.path.clone());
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

    fn matching_live_activities(&self) -> (Option<RepoId>, Vec<LiveActivity>, Option<String>) {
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
        self.matching_live_activities().1.len()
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
        for act in &activities {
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

    pub(super) fn apply_rex_focus_changed(&mut self, focused_block_id: Option<String>) {
        if !self.config.ui.show_liveness || self.power == PowerState::DeepSleep {
            return;
        }
        let mut matched_known = false;
        for pane in self.repo_list.live_panes_mut() {
            let is_focused = focused_block_id.as_deref() == Some(pane.handle.as_str());
            pane.focused = is_focused;
            if is_focused {
                matched_known = true;
            }
        }
        let is_own = focused_block_id.as_deref().is_some_and(|id| {
            self.mux
                .current_pane_handle()
                .as_deref()
                .is_some_and(|own| own == id)
        });
        if focused_block_id.is_some() && !matched_known && !is_own {
            self.spawn_liveness_probe();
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
        for pane in self.repo_list.live_panes_mut() {
            if pane.handle == block_id {
                if let Some(new_cwd) = cwd.as_ref() {
                    pane.cwd = new_cwd.clone();
                }
                found = true;
                break;
            }
        }
        if let Some(fg) = foreground_name {
            self.tasks
                .activity_probes
                .entry(block_id)
                .or_default()
                .foreground_command = Some(fg);
        }
        if !found {
            self.spawn_liveness_probe();
            return;
        }
        self.follow_focused_pane_repo();
        self.refresh_live_activity(false);
    }
}
