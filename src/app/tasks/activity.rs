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

impl App {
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

    fn matching_live_activities(&self) -> (Option<RepoId>, Vec<LiveActivity>) {
        if !self.config.ui.show_liveness {
            return (None, Vec::new());
        }
        let Some((repo_id, _, _)) = self.tasks_target() else {
            return (None, Vec::new());
        };
        let scopes = self.selected_repo_activity_scopes(&repo_id);
        if scopes.is_empty() {
            return (Some(repo_id), Vec::new());
        }
        let known_tasks: Vec<TaskItem> = self
            .tasks
            .cache
            .get(&repo_id)
            .map(RepoTasksState::all_known_tasks)
            .unwrap_or_default();

        let mut activities: Vec<LiveActivity> = Vec::new();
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

        (Some(repo_id), activities)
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
        let (target_id, activities) = self.matching_live_activities();
        let handles: Vec<String> = activities
            .iter()
            .take(MAX_TAIL_PROBES)
            .map(|a| a.handle.clone())
            .collect();
        self.tasks.panel.set_live_activities(activities);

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
}
