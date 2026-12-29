mod activity;
#[cfg(test)]
mod activity_tests;
use crate::tasks::freshness;
#[cfg(test)]
mod freshness_tests;
mod t3;
#[cfg(test)]
mod t3_tests;
#[cfg(test)]
mod tests;

pub(crate) use t3::T3Refresh;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use color_eyre::Result;
use tokio::sync::mpsc::UnboundedSender;

use crate::action::{Action, TasksAction};
use crate::components::tasks_panel::{TaskFetchState, TasksPanel};
use crate::repo_id::RepoId;
use crate::tasks::binding::{
    resolve_worktree_task, set_branch_task_id, task_branch_name, worktree_for_task,
};
use crate::tasks::{self, TaskFilter, TaskList, TaskReadiness};
use crate::theme::Theme;
use crate::tui::Tui;

use super::{App, FocusPanel};
use freshness::{RepoTasksState, TaskSnapshot};

/// Selection debounce before spawning `bd`, matching GitHub's 400ms window so
/// scrolling rapidly through the repo list doesn't spawn processes per row.
const TASKS_SELECT_DEBOUNCE: Duration = Duration::from_millis(400);

/// Owns the Tasks panel view, per-repo task cache, live activity probes, and
/// visibility override.
pub(in crate::app) struct TasksController {
    pub panel: TasksPanel,
    cache: HashMap<RepoId, RepoTasksState>,
    activity_probes: HashMap<String, crate::session::activity::PaneActivityProbe>,
    activity_gen: u64,
    pub(super) last_followed_pane: Option<(String, PathBuf)>,
    pub(super) rex_watcher: Option<crate::session::backends::rex::events::RexEventWatcher>,
    pub(in crate::app) rex_event_gen: u64,
    pub(in crate::app) liveness_probe_gen: u64,
    pub(in crate::app) liveness_probe_pending: bool,
    pub(super) rex_focus_override: Option<Option<String>>,
    pub(super) rex_cwd_overrides: HashMap<String, PathBuf>,
    pub(super) unknown_block_probes: HashMap<String, Instant>,
    pub forced: Option<bool>,
    pub visible: bool,
    select_gen: u64,
    selection_settled: bool,
    filter: TaskFilter,
    t3: t3::T3Controller,
}

impl TasksController {
    pub(in crate::app) fn new(theme: Arc<Theme>) -> Self {
        Self {
            panel: TasksPanel::new(theme),
            cache: HashMap::new(),
            activity_probes: HashMap::new(),
            activity_gen: 0,
            last_followed_pane: None,
            rex_watcher: None,
            rex_event_gen: 0,
            liveness_probe_gen: 0,
            liveness_probe_pending: false,
            rex_focus_override: None,
            rex_cwd_overrides: HashMap::new(),
            unknown_block_probes: HashMap::new(),
            forced: None,
            visible: false,
            select_gen: 0,
            selection_settled: true,
            filter: TaskFilter::Active,
            t3: t3::T3Controller::default(),
        }
    }
}

impl App {
    /// Resolve the parent repository targeted by the Tasks panel (worktrees
    /// share the parent repository's `.beads/` store).
    fn tasks_target(&self) -> Option<(RepoId, PathBuf, String)> {
        if let Some(aw) = &self.active_worktree {
            let idx = self.repo_list.resolve_index(&aw.repo_id)?;
            let entry = &self.repo_list.repos[idx];
            return Some((aw.repo_id.clone(), entry.path.clone(), entry.name.clone()));
        }
        let entry = self.repo_list.selected_repo()?;
        Some((
            RepoId(entry.path.clone()),
            entry.path.clone(),
            entry.name.clone(),
        ))
    }

    fn selected_tasks_active_count(&self) -> usize {
        self.tasks_target()
            .and_then(|(id, _, _)| self.tasks.cache.get(&id))
            .map(RepoTasksState::active_count)
            .unwrap_or(0)
    }

    /// True when the Activity & Tasks panel would auto-show (active tasks or
    /// live running processes/agents) or was explicitly forced open.
    pub(in crate::app) fn wants_tasks_panel(&self) -> bool {
        if !self.config.tasks.enabled {
            return false;
        }
        match self.tasks.forced {
            Some(forced) => forced,
            None => {
                self.selected_tasks_active_count() > 0 || self.selected_live_activity_count() > 0
            }
        }
    }

    /// Number of panels drawn in the last frame (3, 4, or 5).
    pub(in crate::app) fn visible_panel_count(&self) -> u16 {
        3 + u16::from(self.github_visible) + u16::from(self.tasks.visible)
    }

    /// Selection changed: reset manual overrides, hydrate immediately from
    /// cache and cheap provider detection, then schedule a debounced fetch.
    pub(in crate::app) fn tasks_touch_selection(&mut self) {
        self.t3_selection_changed();
        if !self.config.tasks.enabled {
            return;
        }
        self.tasks.forced = None;
        self.tasks.filter = TaskFilter::Active;
        self.tasks.selection_settled = false;
        self.tasks.panel.set_forced_open(false);
        self.sync_selected_repo_store();
        self.refresh_tasks_panel();
        self.refresh_live_activity(false);
        self.tasks.select_gen = self.tasks.select_gen.wrapping_add(1);
        let generation = self.tasks.select_gen;
        let tx = self.action_tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(TASKS_SELECT_DEBOUNCE).await;
            let _ = tx.send(Action::Tasks(TasksAction::SelectionSettled(generation)));
        });
    }

    /// Manual `T` toggle: show or hide the Tasks panel independently of GitHub.
    pub(in crate::app) fn toggle_tasks_panel(&mut self) {
        if !self.config.tasks.enabled {
            self.error_message = Some((
                "Tasks panel disabled ([tasks] enabled = false)".to_string(),
                Instant::now(),
            ));
            return;
        }
        if self.wants_tasks_panel() {
            self.tasks.forced = Some(false);
            self.tasks.panel.set_forced_open(false);
            if self.focus == FocusPanel::Tasks {
                self.focus = FocusPanel::Graph;
            }
        } else {
            self.tasks.forced = Some(true);
            self.tasks.panel.set_forced_open(true);
            self.request_tasks(true);
            self.refresh_tasks_panel();
            self.refresh_live_activity(true);
        }
    }

    /// Force-refresh the currently selected repo's tasks (e.g. on `r`).
    pub(in crate::app) fn refresh_selected_tasks(&mut self) {
        if !self.config.tasks.enabled {
            return;
        }
        self.request_tasks(true);
        self.refresh_tasks_panel();
        self.refresh_live_activity(true);
    }

    pub(in crate::app) fn prune_tasks_cache(&mut self, removed: &[PathBuf]) {
        for path in removed {
            self.tasks.cache.remove(&RepoId(path.clone()));
        }
        self.sync_worktree_task_badges();
    }

    /// Recompute worktree task badges across all repos and linked-worktree
    /// markers for the currently targeted repo's Tasks panel.
    pub(in crate::app) fn sync_worktree_task_badges(&mut self) {
        let mut badges = HashMap::new();
        for entry in &self.repo_list.repos {
            let Some(status) = &entry.status else {
                continue;
            };
            if status.worktree_info.is_empty() {
                continue;
            }
            let repo_id = RepoId(entry.path.clone());
            let known_tasks = self
                .tasks
                .cache
                .get(&repo_id)
                .map(RepoTasksState::all_known_tasks)
                .unwrap_or_default();
            for wt in &status.worktree_info {
                if let Some(badge) =
                    resolve_worktree_task(&wt.branch, wt.bound_task_id.as_deref(), &known_tasks)
                {
                    badges.insert(wt.path.clone(), badge);
                }
            }
        }
        self.repo_list.worktree_tasks = badges;

        let mut linked_worktrees = HashMap::new();
        if let Some((target_id, _, _)) = self.tasks_target()
            && let Some(idx) = self.repo_list.resolve_index(&target_id)
            && let Some(status) = &self.repo_list.repos[idx].status
        {
            let known_tasks = self
                .tasks
                .cache
                .get(&target_id)
                .map(RepoTasksState::all_known_tasks)
                .unwrap_or_default();
            for task in &known_tasks {
                if let Some(wt) = worktree_for_task(&status.worktree_info, &task.id) {
                    linked_worktrees.insert(task.id.to_ascii_lowercase(), wt.branch.clone());
                }
            }
            for wt in &status.worktree_info {
                if let Some(id) = wt
                    .bound_task_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    linked_worktrees.insert(id.to_ascii_lowercase(), wt.branch.clone());
                }
            }
        }
        self.tasks.panel.set_linked_worktrees(linked_worktrees);
    }

    /// Automatic background freshness during `PollLocal`:
    /// - Rechecks store presence and stamp for the selected repo (even when
    ///   the 5th panel is hidden) so newly created/updated tasks show up
    ///   automatically without manual refresh.
    /// - Stat-gates worktree badge refreshes for repos with linked worktrees
    ///   so idle repos pay only a cheap stat call.
    pub(in crate::app) fn poll_tasks(&mut self) {
        if !self.config.tasks.enabled
            || self.power == crate::session::visibility::PowerState::DeepSleep
        {
            return;
        }
        if self.tasks.selection_settled
            && let Some((id, path, _)) = self.tasks_target()
        {
            let provider_changed = self.sync_repo_store(id.clone(), &path);
            let started = self.request_tasks_for(id, path, self.tasks.filter, false);
            if provider_changed || started {
                self.refresh_tasks_panel();
            }
        }
        let targets: Vec<(RepoId, PathBuf)> = self
            .repo_list
            .repos
            .iter()
            .filter(|entry| {
                entry
                    .status
                    .as_ref()
                    .is_some_and(|status| !status.worktree_info.is_empty())
            })
            .map(|entry| (RepoId(entry.path.clone()), entry.path.clone()))
            .collect();
        for (id, path) in targets {
            let _ = self.request_tasks_for(id, path, TaskFilter::All, false);
        }
    }

    /// Cheaply check whether a watcher-triggered `RefreshRepo` touched a local
    /// task store (such as `TASKS.md`), scheduling a refresh only when the
    /// store stamp actually changed.
    pub(in crate::app) fn check_repo_tasks_on_fs_event(&mut self, repo_id: &RepoId) {
        if !self.config.tasks.enabled
            || self.power == crate::session::visibility::PowerState::DeepSleep
        {
            return;
        }
        let Some(idx) = self.repo_list.resolve_index(repo_id) else {
            return;
        };
        let path = self.repo_list.repos[idx].path.clone();
        let is_selected = self.tasks.selection_settled
            && self.tasks_target().map(|t| t.0) == Some(repo_id.clone());
        let has_worktrees = self.repo_list.repos[idx]
            .status
            .as_ref()
            .is_some_and(|s| !s.worktree_info.is_empty());
        if !is_selected && !has_worktrees {
            return;
        }
        let provider = tasks::resolve_provider(&path, &self.config.tasks);
        let entry = self.tasks.cache.entry(repo_id.clone()).or_default();
        let provider_changed = entry.sync_provider(provider.as_deref().map(|p| p.name()));
        let stamp = provider.as_deref().and_then(|p| p.stamp(&path));
        if is_selected {
            let filter = self.tasks.filter;
            let dirty = entry.observe_stamp(filter, stamp.as_ref());
            if provider_changed || dirty {
                let _ = self.request_tasks_for(repo_id.clone(), path.clone(), filter, false);
                self.refresh_tasks_panel();
            }
        }
        if has_worktrees {
            let dirty = self
                .tasks
                .cache
                .entry(repo_id.clone())
                .or_default()
                .observe_stamp(TaskFilter::All, stamp.as_ref());
            if provider_changed || dirty {
                let _ = self.request_tasks_for(repo_id.clone(), path, TaskFilter::All, false);
            }
        }
    }

    pub(super) fn apply_tasks_fetched(
        &mut self,
        repo_id: RepoId,
        generation: u64,
        result: std::result::Result<TaskList, String>,
    ) {
        if let Some(entry) = self.tasks.cache.get_mut(&repo_id) {
            entry.complete_request(generation, result, Instant::now());
        }
        self.sync_worktree_task_badges();
        if self.tasks_target().map(|t| t.0) == Some(repo_id) {
            self.refresh_tasks_panel();
            self.refresh_live_activity(false);
        }
    }

    pub(in crate::app) fn handle_tasks_action(
        &mut self,
        action: TasksAction,
        tui: &mut Tui,
    ) -> Result<()> {
        match action {
            TasksAction::SelectionSettled(generation) => {
                if generation == self.tasks.select_gen {
                    self.tasks.selection_settled = true;
                    self.request_tasks(false);
                    // Also fetch TaskFilter::All when the selected repo has linked
                    // worktrees so closed-task worktree badges resolve immediately.
                    if self.tasks.filter != TaskFilter::All
                        && let Some((id, path, _)) = self.tasks_target()
                        && let Some(idx) = self.repo_list.resolve_index(&id)
                        && self.repo_list.repos[idx]
                            .status
                            .as_ref()
                            .is_some_and(|s| !s.worktree_info.is_empty())
                    {
                        let _ = self.request_tasks_for(id, path, TaskFilter::All, false);
                    }
                    self.refresh_tasks_panel();
                    self.refresh_live_activity(true);
                    self.poll_t3(false);
                }
            }
            TasksAction::T3Refreshed(refresh) => self.apply_t3_refresh(*refresh),
            TasksAction::Fetched {
                repo_id,
                generation,
                result,
            } => {
                self.apply_tasks_fetched(repo_id, generation, result);
            }
            TasksAction::OpenDetail {
                repo_id,
                id,
                generation,
            } => {
                let Some(provider) = tasks::resolve_provider(&repo_id.0, &self.config.tasks) else {
                    self.tasks.panel.set_detail_loaded(
                        generation,
                        Err("No task provider configured for this repository".to_owned()),
                    );
                    return Ok(());
                };
                let repo_path = repo_id.0.clone();
                let tx = self.action_tx.clone();
                tokio::task::spawn_blocking(move || {
                    let result = provider.detail(&repo_path, &id).map(Box::new);
                    let _ = tx.send(Action::Tasks(TasksAction::DetailLoaded {
                        generation,
                        result,
                    }));
                });
            }
            TasksAction::DetailLoaded { generation, result } => {
                self.tasks
                    .panel
                    .set_detail_loaded(generation, result.map(|detail| *detail));
            }
            TasksAction::CycleFilter => {
                if !self.config.tasks.enabled {
                    return Ok(());
                }
                self.tasks.filter = self.tasks.filter.next();
                self.request_tasks(true);
                self.refresh_tasks_panel();
            }
            TasksAction::WorkOnSelected {
                repo_id,
                id,
                title,
                readiness,
            } => {
                self.start_work_on_task(repo_id, id, title, readiness, tui)?;
            }
            TasksAction::WorkStarted {
                repo_id,
                task_id,
                task_title,
                branch,
                worktree_path,
                result,
            } => match result {
                Ok(()) => {
                    self.repo_list.expand_repo(&repo_id.0);
                    self.action_tx.send(Action::RefreshRepo(repo_id.clone()))?;
                    self.request_tasks_for(
                        repo_id.clone(),
                        repo_id.0.clone(),
                        self.tasks.filter,
                        true,
                    );
                    if self.tasks.filter != TaskFilter::All {
                        self.request_tasks_for(
                            repo_id.clone(),
                            repo_id.0.clone(),
                            TaskFilter::All,
                            true,
                        );
                    }
                    self.launch_task(worktree_path, task_id.clone(), task_title, tui)?;
                    self.success_message = Some((
                        format!("Started {task_id} in worktree '{branch}'"),
                        Instant::now(),
                    ));
                }
                Err(error) => {
                    self.action_tx.send(Action::Error(error))?;
                    self.action_tx.send(Action::RefreshRepo(repo_id))?;
                }
            },
            TasksAction::ActivityTailsLoaded {
                repo_id,
                generation,
                probes,
            } => {
                self.apply_activity_tails(repo_id, generation, probes);
            }
            TasksAction::RexFocusChanged(focused_block_id) => {
                self.apply_rex_focus_changed(focused_block_id);
            }
            TasksAction::RexPaneProcessChanged {
                block_id,
                cwd,
                foreground_name,
            } => {
                self.apply_rex_pane_process_changed(block_id, cwd, foreground_name);
            }
            TasksAction::RexRefreshRequested => {
                if self.power != crate::session::visibility::PowerState::DeepSleep {
                    self.spawn_liveness_probe();
                }
            }
        }
        Ok(())
    }

    fn start_work_on_task(
        &mut self,
        repo_id: RepoId,
        task_id: String,
        task_title: String,
        readiness: TaskReadiness,
        tui: &mut Tui,
    ) -> Result<()> {
        if readiness == TaskReadiness::Closed {
            self.action_tx
                .send(Action::Error(format!("Task {task_id} is already closed")))?;
            return Ok(());
        }
        let repo_path = repo_id.0.clone();
        // Reuse an already-bound worktree instead of duplicating it.
        if let Some(idx) = self.repo_list.resolve_index(&repo_id)
            && let Some(status) = &self.repo_list.repos[idx].status
            && let Some(existing) = worktree_for_task(&status.worktree_info, &task_id)
        {
            let existing_path = existing.path.clone();
            let existing_branch = existing.branch.clone();
            self.repo_list.expand_repo(&repo_path);
            self.action_tx.send(Action::SelectWorktree {
                repo_id,
                worktree_path: existing_path.clone(),
                worktree_branch: existing_branch,
            })?;
            self.launch_task(existing_path, task_id.clone(), task_title, tui)?;
            self.success_message = Some((
                format!("Opened existing worktree for {task_id}"),
                Instant::now(),
            ));
            return Ok(());
        }

        let Some(provider) = tasks::resolve_provider(&repo_path, &self.config.tasks) else {
            self.action_tx.send(Action::Error(
                "No task provider detected for this repository".to_owned(),
            ))?;
            return Ok(());
        };
        let branch = task_branch_name(&task_id, &task_title);
        let worktree_path =
            crate::config::worktree_path(&self.config.worktree, &repo_path, &branch);
        let should_claim = readiness != TaskReadiness::InProgress;
        let tx = self.action_tx.clone();
        let guard = self.begin_git_op(&repo_id);
        let bg_repo_id = repo_id.clone();
        let bg_task_id = task_id.clone();
        let bg_task_title = task_title.clone();
        let bg_branch = branch.clone();
        let bg_wt_path = worktree_path.clone();

        tokio::task::spawn_blocking(move || {
            let result = (|| -> std::result::Result<(), String> {
                if should_claim {
                    provider.claim(&repo_path, &bg_task_id)?;
                }
                let args = crate::git::worktree_ops::create_arguments(&bg_branch, &bg_wt_path);
                let output = crate::git::process::run_git_op_capturing(&repo_path, &args)
                    .map_err(|error| format!("git worktree add failed: {error}"))?;
                if !output.status.success() {
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    let first = stderr
                        .lines()
                        .find(|line| !line.trim().is_empty())
                        .unwrap_or("unknown error")
                        .trim();
                    return Err(format!("git worktree add failed: {first}"));
                }
                set_branch_task_id(&repo_path, &bg_branch, &bg_task_id)?;
                Ok(())
            })();
            guard.complete();
            let _ = tx.send(Action::Tasks(TasksAction::WorkStarted {
                repo_id: bg_repo_id,
                task_id: bg_task_id,
                task_title: bg_task_title,
                branch: bg_branch,
                worktree_path: bg_wt_path,
                result,
            }));
        });
        Ok(())
    }

    fn sync_repo_store(&mut self, id: RepoId, path: &std::path::Path) -> bool {
        let provider_name = tasks::resolve_provider(path, &self.config.tasks).map(|p| p.name());
        let entry = self.tasks.cache.entry(id).or_default();
        entry.sync_provider(provider_name)
    }

    fn sync_selected_repo_store(&mut self) {
        if let Some((id, path, _)) = self.tasks_target() {
            let _ = self.sync_repo_store(id, &path);
        }
    }

    fn request_tasks(&mut self, force: bool) {
        if !self.config.tasks.enabled {
            return;
        }
        let Some((id, path, _)) = self.tasks_target() else {
            return;
        };
        let filter = self.tasks.filter;
        let _ = self.request_tasks_for(id, path, filter, force);
    }

    fn request_tasks_for(
        &mut self,
        id: RepoId,
        path: PathBuf,
        filter: TaskFilter,
        force: bool,
    ) -> bool {
        let provider = tasks::resolve_provider(&path, &self.config.tasks);
        let entry = self.tasks.cache.entry(id.clone()).or_default();
        let Some(provider) = provider else {
            entry.sync_provider(None);
            return false;
        };
        entry.sync_provider(Some(provider.name()));
        let current_stamp = provider.stamp(&path);
        let now = Instant::now();
        let Some(generation) = entry.begin_request(filter, force, now, current_stamp) else {
            return false;
        };

        struct TaskRequestGuard {
            repo_id: RepoId,
            generation: u64,
            tx: UnboundedSender<Action>,
            completed: bool,
        }
        impl TaskRequestGuard {
            fn complete(mut self) {
                self.completed = true;
            }
        }
        impl Drop for TaskRequestGuard {
            fn drop(&mut self) {
                if !self.completed {
                    let _ = self.tx.send(Action::Tasks(TasksAction::Fetched {
                        repo_id: self.repo_id.clone(),
                        generation: self.generation,
                        result: Err("Task fetch aborted".to_owned()),
                    }));
                }
            }
        }

        let tx = self.action_tx.clone();
        let guard = TaskRequestGuard {
            repo_id: id.clone(),
            generation,
            tx: tx.clone(),
            completed: false,
        };
        tokio::task::spawn_blocking(move || {
            let result = provider.list(&path, filter);
            guard.complete();
            let _ = tx.send(Action::Tasks(TasksAction::Fetched {
                repo_id: id,
                generation,
                result,
            }));
        });
        true
    }

    fn retarget_tasks_panel(&mut self) {
        let target = self.tasks_target();
        self.tasks.panel.set_target(
            target.as_ref().map(|(id, _, _)| id.clone()),
            target
                .as_ref()
                .map(|(_, _, name)| name.as_str())
                .unwrap_or(""),
            self.tasks.filter.label(),
        );
        self.sync_worktree_task_badges();
    }

    pub(in crate::app) fn refresh_tasks_panel(&mut self) {
        self.retarget_tasks_panel();
        self.tasks
            .panel
            .set_github_switch_hint(!self.wants_github_panel() && self.has_github_panel_hint());
        self.tasks
            .panel
            .set_forced_open(self.tasks.forced == Some(true));
        let Some((id, path, name)) = self.tasks_target() else {
            return;
        };
        if !self
            .tasks
            .cache
            .get(&id)
            .is_some_and(|state| state.provider_known)
        {
            let _ = self.sync_repo_store(id.clone(), &path);
        }
        let label = self.tasks.filter.label();
        let Some(state) = self.tasks.cache.get(&id) else {
            self.tasks
                .panel
                .apply_snapshot(None, &name, label, None, TaskFetchState::Idle);
            return;
        };
        let provider = state.provider_name.as_deref();
        if provider.is_none() {
            self.tasks
                .panel
                .apply_snapshot(None, &name, label, None, TaskFetchState::Idle);
            return;
        }
        match state.snapshots.get(&self.tasks.filter) {
            Some(TaskSnapshot {
                data: Some(data),
                error: Some(err),
                ..
            }) => self.tasks.panel.apply_snapshot(
                Some(data.provider.as_str()),
                &name,
                label,
                Some(data.items.clone()),
                TaskFetchState::Failed(err.clone()),
            ),
            Some(TaskSnapshot {
                data: Some(data),
                loading: Some(_),
                ..
            }) => self.tasks.panel.apply_snapshot(
                Some(data.provider.as_str()),
                &name,
                label,
                Some(data.items.clone()),
                TaskFetchState::Refreshing,
            ),
            Some(TaskSnapshot {
                data: Some(data), ..
            }) => self.tasks.panel.apply_snapshot(
                Some(data.provider.as_str()),
                &name,
                label,
                Some(data.items.clone()),
                TaskFetchState::Idle,
            ),
            Some(TaskSnapshot {
                error: Some(err), ..
            }) => self.tasks.panel.apply_snapshot(
                provider,
                &name,
                label,
                None,
                TaskFetchState::Failed(err.clone()),
            ),
            _ => self.tasks.panel.apply_snapshot(
                provider,
                &name,
                label,
                None,
                TaskFetchState::Refreshing,
            ),
        }
    }
}
