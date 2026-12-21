mod activity;
#[cfg(test)]
mod activity_tests;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use color_eyre::Result;
use tokio::sync::mpsc::UnboundedSender;

use crate::action::{Action, TasksAction};
use crate::components::tasks_panel::TasksPanel;
use crate::repo_id::RepoId;
use crate::tasks::binding::{
    resolve_worktree_task, set_branch_task_id, task_branch_name, worktree_for_task,
};
use crate::tasks::{self, TaskFilter, TaskItem, TaskList, TaskReadiness};
use crate::theme::Theme;
use crate::tui::Tui;

use super::{App, FocusPanel};

/// Freshness cooldown for cached local task queries per repo/filter.
const TASKS_COOLDOWN: Duration = Duration::from_secs(15);

/// Selection debounce before spawning `bd`, matching GitHub's 400ms window so
/// scrolling rapidly through the repo list doesn't spawn processes per row.
const TASKS_SELECT_DEBOUNCE: Duration = Duration::from_millis(400);

#[derive(Default)]
struct TaskSnapshot {
    loading: Option<u64>,
    fetched_at: Option<Instant>,
    data: Option<TaskList>,
    error: Option<String>,
}

#[derive(Default)]
pub(super) struct RepoTasksState {
    has_store: Option<bool>,
    missing_binary: bool,
    snapshots: HashMap<TaskFilter, TaskSnapshot>,
}

impl RepoTasksState {
    fn begin_request(&mut self, filter: TaskFilter, force: bool, now: Instant) -> Option<u64> {
        static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);
        let snapshot = self.snapshots.entry(filter).or_default();
        if snapshot.loading.is_some()
            || (!force
                && snapshot
                    .fetched_at
                    .is_some_and(|at| now.saturating_duration_since(at) < TASKS_COOLDOWN))
        {
            return None;
        }
        let generation = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
        snapshot.loading = Some(generation);
        Some(generation)
    }

    fn complete_request(&mut self, generation: u64, result: Result<TaskList, String>) {
        let Some(snapshot) = self
            .snapshots
            .values_mut()
            .find(|s| s.loading == Some(generation))
        else {
            return;
        };
        snapshot.loading = None;
        snapshot.fetched_at = Some(Instant::now());
        match result {
            Ok(data) => {
                self.missing_binary = false;
                snapshot.data = Some(data);
                snapshot.error = None;
            }
            Err(error) => {
                if tasks::is_missing_binary_error(&error) {
                    self.missing_binary = true;
                }
                snapshot.error = Some(error);
            }
        }
    }

    fn active_count(&self) -> usize {
        self.snapshots
            .get(&TaskFilter::Active)
            .or_else(|| self.snapshots.get(&TaskFilter::All))
            .and_then(|snapshot| snapshot.data.as_ref())
            .map(|data| {
                data.items
                    .iter()
                    .filter(|item| {
                        matches!(
                            item.readiness,
                            TaskReadiness::Ready
                                | TaskReadiness::InProgress
                                | TaskReadiness::Blocked
                        )
                    })
                    .count()
            })
            .unwrap_or(0)
    }

    /// Collect all known tasks across cached filters, preferring `All` so
    /// closed tasks bound to still-open worktrees resolve to `Closed`.
    pub(super) fn all_known_tasks(&self) -> Vec<TaskItem> {
        let mut by_id: HashMap<String, TaskItem> = HashMap::new();
        for filter in [
            TaskFilter::Ready,
            TaskFilter::Closed,
            TaskFilter::Active,
            TaskFilter::All,
        ] {
            if let Some(data) = self
                .snapshots
                .get(&filter)
                .and_then(|snapshot| snapshot.data.as_ref())
            {
                for item in &data.items {
                    by_id.insert(item.id.to_ascii_lowercase(), item.clone());
                }
            }
        }
        by_id.into_values().collect()
    }
}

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
    filter: TaskFilter,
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
            filter: TaskFilter::Active,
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

    /// Selection changed: reset manual overrides and schedule a debounced fetch.
    pub(in crate::app) fn tasks_touch_selection(&mut self) {
        if !self.config.tasks.enabled {
            return;
        }
        self.tasks.forced = None;
        self.tasks.filter = TaskFilter::Active;
        self.retarget_tasks_panel();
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
            if self.focus == FocusPanel::Tasks {
                self.focus = FocusPanel::Graph;
            }
        } else {
            self.tasks.forced = Some(true);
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

    /// Background badge refresh during `PollLocal`: only polls repos that both
    /// have a `.beads/` store and at least one linked worktree, respecting the
    /// cooldown and power state so non-Beads repos pay zero cost.
    pub(in crate::app) fn poll_beads_repos_for_badges(&mut self) {
        if !self.config.tasks.enabled
            || self.power == crate::session::visibility::PowerState::DeepSleep
        {
            return;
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
            self.request_tasks_for(id, path, TaskFilter::All, false);
        }
    }

    pub(super) fn apply_tasks_fetched(
        &mut self,
        repo_id: RepoId,
        generation: u64,
        result: std::result::Result<TaskList, String>,
    ) {
        if let Some(entry) = self.tasks.cache.get_mut(&repo_id) {
            entry.complete_request(generation, result);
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
                        self.request_tasks_for(id, path, TaskFilter::All, false);
                    }
                    self.refresh_tasks_panel();
                    self.refresh_live_activity(true);
                }
            }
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

    fn request_tasks(&mut self, force: bool) {
        if !self.config.tasks.enabled {
            return;
        }
        let Some((id, path, _)) = self.tasks_target() else {
            return;
        };
        let filter = self.tasks.filter;
        self.request_tasks_for(id, path, filter, force);
    }

    fn request_tasks_for(&mut self, id: RepoId, path: PathBuf, filter: TaskFilter, force: bool) {
        let provider = tasks::resolve_provider(&path, &self.config.tasks);
        let entry = self.tasks.cache.entry(id.clone()).or_default();
        let Some(provider) = provider else {
            entry.has_store = Some(false);
            return;
        };
        entry.has_store = Some(true);
        if entry.missing_binary && !force {
            return;
        }
        let now = Instant::now();
        let Some(generation) = entry.begin_request(filter, force, now) else {
            return;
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
        let Some((id, _, name)) = self.tasks_target() else {
            return;
        };
        let label = self.tasks.filter.label();
        match self.tasks.cache.get(&id) {
            None => self.tasks.panel.set_loading(&name),
            Some(state) if state.has_store == Some(false) => self.tasks.panel.set_no_store(&name),
            Some(state) => match state.snapshots.get(&self.tasks.filter) {
                Some(snapshot) if snapshot.error.is_some() => self
                    .tasks
                    .panel
                    .set_error(&name, snapshot.error.clone().unwrap_or_default()),
                Some(TaskSnapshot {
                    data: Some(data), ..
                }) => self
                    .tasks
                    .panel
                    .set_data(&data.provider, data.items.clone(), &name, label),
                _ => self.tasks.panel.set_loading(&name),
            },
        }
    }
}
