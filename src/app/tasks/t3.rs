//! T3 Code threads for the selected repository: refresh scheduling, row
//! markers, and Activity cards. Threads whose location or state T3 did not
//! report are summarized as unknown instead of being placed on a row.

use std::collections::VecDeque;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use crate::action::{Action, TasksAction};
use crate::i18n::{t, t_count};
use crate::repo_id::RepoId;
use crate::session::activity::{LiveActivity, ThreadLabel};
use crate::session::backends::AgentState;
use crate::session::t3::{self, Placement, T3Error, T3Thread};
use crate::session::visibility::PowerState;

use super::App;
use super::activity::MatchScope;

/// Floor for `[t3] poll_secs`; one refresh runs several CLI processes.
const MIN_POLL: Duration = Duration::from_secs(10);
const RECENT_REPOS: usize = 8;

#[derive(Clone, Debug)]
pub(crate) enum T3Refresh {
    /// The threads are known, but some locations are still being looked up.
    Listed {
        repo_id: RepoId,
        threads: Vec<T3Thread>,
    },
    /// Outcome of one refresh plus the lookups worth keeping for the next one.
    Finished {
        repo_id: RepoId,
        result: Result<Vec<T3Thread>, T3Error>,
        cache: t3::Cache,
    },
}

#[derive(Default)]
pub(super) struct T3Controller {
    in_flight: Option<Arc<AtomicBool>>,
    last_started: Option<(RepoId, Instant)>,
    latest: Option<(RepoId, Result<Vec<T3Thread>, T3Error>)>,
    caches: VecDeque<(RepoId, t3::Cache)>,
}

impl Drop for T3Controller {
    fn drop(&mut self) {
        if let Some(cancelled) = &self.in_flight {
            cancelled.store(true, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
impl T3Controller {
    pub(super) fn in_flight(&self) -> bool {
        self.in_flight.is_some()
    }

    pub(super) fn elapse_poll_interval(&mut self, interval: Duration) {
        let (_, started) = self.last_started.as_mut().expect("a poll was started");
        *started -= interval;
    }

    pub(super) fn last_started_for(&self) -> Option<&RepoId> {
        self.last_started.as_ref().map(|(id, _)| id)
    }
}

impl App {
    pub(super) fn t3_selection_changed(&mut self) {
        if !self.config.t3.enabled {
            return;
        }
        let selected = self.tasks_target().map(|target| target.0);
        let controller = &mut self.tasks.t3;
        if controller
            .last_started
            .as_ref()
            .is_some_and(|(id, _)| Some(id) != selected.as_ref())
        {
            if let Some(cancelled) = &controller.in_flight {
                cancelled.store(true, Ordering::Relaxed);
            }
            controller.last_started = None;
        }
        if controller
            .latest
            .as_ref()
            .is_some_and(|(id, _)| Some(id) != selected.as_ref())
        {
            controller.latest = None;
            self.repo_list.set_t3_panes(Vec::new());
        }
    }

    /// Refresh the selected repository when it changed or its data is due.
    /// `force` skips the interval (manual refresh) but never overlaps a run.
    pub(in crate::app) fn poll_t3(&mut self, force: bool) {
        if !self.t3_visible()
            || self.power == PowerState::DeepSleep
            || !self.tasks.selection_settled
            || self.tasks.t3.in_flight.is_some()
        {
            return;
        }
        let Some((repo_id, _, _)) = self.tasks_target() else {
            return;
        };
        let interval = Duration::from_secs(self.config.t3.poll_secs).max(MIN_POLL);
        let due = match &self.tasks.t3.last_started {
            Some((id, at)) => *id != repo_id || at.elapsed() >= interval,
            None => true,
        };
        if !due && !force {
            return;
        }
        let Some(idx) = self.repo_list.resolve_index(&repo_id) else {
            return;
        };
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let config = &self.config.t3;
        let cancelled = Arc::<AtomicBool>::default();
        let request = t3::Request {
            cancelled: cancelled.clone(),
            command: config.command.clone(),
            timeout: Duration::from_secs(config.timeout_secs.clamp(1, 120)),
            max_lookups: config.max_lookups.clamp(1, 64),
            repo: self.repo_list.repos[idx].canonical_path.clone(),
            checkouts: self
                .selected_repo_activity_scopes(&repo_id)
                .into_iter()
                .map(|scope| scope.canonical)
                .collect(),
            project_roots: config.project_roots.clone(),
        };
        self.tasks.t3.in_flight = Some(cancelled);
        self.tasks.t3.last_started = Some((repo_id.clone(), Instant::now()));
        let caches = &mut self.tasks.t3.caches;
        let mut cache = caches
            .iter()
            .position(|(id, _)| *id == repo_id)
            .and_then(|pos| caches.remove(pos))
            .map(|(_, cache)| cache)
            .unwrap_or_default();
        let tx = self.action_tx.clone();
        rt.spawn_blocking(move || {
            let send = |refresh| {
                let _ = tx.send(Action::Tasks(TasksAction::T3Refreshed(Box::new(refresh))));
            };
            let result = t3::probe(&request, &mut cache, |threads| {
                send(T3Refresh::Listed {
                    repo_id: repo_id.clone(),
                    threads,
                });
            });
            send(T3Refresh::Finished {
                repo_id,
                result,
                cache,
            });
        });
    }

    pub(super) fn apply_t3_refresh(&mut self, refresh: T3Refresh) {
        let selected = self.tasks_target().map(|target| target.0);
        let (repo_id, result, cache) = match refresh {
            T3Refresh::Listed { repo_id, threads } => {
                // Only fills the wait for a first answer. A complete earlier
                // answer stays up, so cards do not flicker on every refresh.
                if selected.as_ref() == Some(&repo_id)
                    && !self
                        .tasks
                        .t3
                        .in_flight
                        .as_ref()
                        .is_some_and(|flag| flag.load(Ordering::Relaxed))
                    && !self.has_t3_answer(&repo_id)
                {
                    self.show_t3_answer(repo_id, Ok(threads));
                }
                return;
            }
            T3Refresh::Finished {
                repo_id,
                result,
                cache,
            } => (repo_id, result, cache),
        };
        let cancelled = self
            .tasks
            .t3
            .in_flight
            .take()
            .is_some_and(|flag| flag.load(Ordering::Relaxed));
        self.tasks.t3.caches.push_front((repo_id.clone(), cache));
        self.tasks.t3.caches.truncate(RECENT_REPOS);
        if !cancelled && selected.as_ref() == Some(&repo_id) {
            self.show_t3_answer(repo_id, result);
        } else {
            // The user moved on while this ran; its repository is no longer
            // refreshed, so nothing would ever correct a marker left there.
            // An answer for the repository selected now is still good.
            if !selected.is_some_and(|id| self.has_t3_answer(&id)) {
                self.tasks.t3.latest = None;
                self.apply_t3_markers();
                self.refresh_live_activity(false);
            }
            // The answer was thrown away, so returning there must ask again.
            self.tasks.t3.last_started = None;
            // A new selection may have settled while the old probe finished.
            // Normal completions wait for the next timer, even if the probe
            // outlasted its interval. Doze suspends that timer.
            self.poll_t3(false);
        }
    }

    fn show_t3_answer(&mut self, repo_id: RepoId, result: Result<Vec<T3Thread>, T3Error>) {
        self.tasks.t3.latest = Some((repo_id, result));
        self.apply_t3_markers();
        self.refresh_live_activity(false);
    }

    /// The repository's worktrees may have changed, and with them which
    /// threads belong on its cards.
    pub(in crate::app) fn repo_status_changed_for_t3(&mut self, id: &RepoId) {
        if self.t3_visible() && self.tasks_target().is_some_and(|target| target.0 == *id) {
            self.apply_t3_markers();
            self.refresh_live_activity(false);
        }
    }

    fn has_t3_answer(&self, repo_id: &RepoId) -> bool {
        matches!(&self.tasks.t3.latest, Some((id, _)) if id == repo_id)
    }

    /// Put the latest answer on the repo rows, also after the list is rebuilt.
    pub(in crate::app) fn apply_t3_markers(&mut self) {
        let markers = match &self.tasks.t3.latest {
            Some((id, Ok(threads)))
                if self.t3_visible()
                    && self.tasks_target().is_some_and(|target| target.0 == *id) =>
            {
                let scopes = self.selected_repo_activity_scopes(id);
                threads
                    .iter()
                    .filter_map(|thread| {
                        let mut marker = thread.marker()?;
                        // A T3 project can span several repositories. Use the
                        // same checkouts and path spelling as Activity cards.
                        let scope = checkout_scope(&scopes, &marker.pane.cwd)?;
                        marker.pane.cwd.clone_from(&scope.path);
                        Some(marker)
                    })
                    .collect()
            }
            _ => Vec::new(),
        };
        self.repo_list.set_t3_panes(markers);
    }

    fn t3_visible(&self) -> bool {
        self.config.t3.enabled && self.config.ui.show_liveness
    }

    pub(super) fn t3_activities(
        &self,
        repo_id: &RepoId,
        scopes: &[MatchScope],
    ) -> Vec<LiveActivity> {
        if !self.t3_visible() {
            return Vec::new();
        }
        match &self.tasks.t3.latest {
            Some((id, Ok(threads))) if id == repo_id => {
                let worktrees_known = self
                    .repo_list
                    .resolve_index(repo_id)
                    .is_some_and(|idx| self.repo_list.repos[idx].status.is_some());
                thread_cards(threads, scopes, worktrees_known)
            }
            Some((id, Err(error))) if id == repo_id => {
                vec![card(
                    "t3:unknown",
                    None,
                    t!("t3.unknown"),
                    error.reason(),
                    scopes,
                )]
            }
            // Without an answer the panel must not claim there are no threads.
            _ => vec![LiveActivity {
                location: t!("t3.asking").to_owned(),
                ..card(
                    "t3:loading",
                    None,
                    t!("t3.loading"),
                    t!("t3.loading_threads"),
                    scopes,
                )
            }],
        }
    }
}

fn checkout_scope<'a>(scopes: &'a [MatchScope], root: &std::path::Path) -> Option<&'a MatchScope> {
    scopes.iter().find(|scope| scope.canonical == root)
}

fn state_caption(state: Option<AgentState>) -> &'static str {
    state.map_or_else(|| t!("t3.unknown"), AgentState::caption)
}

fn card(
    handle: &str,
    state: Option<AgentState>,
    tag: &str,
    line: &str,
    scopes: &[MatchScope],
) -> LiveActivity {
    LiveActivity {
        handle: handle.to_owned(),
        location: t!("t3.unknown_location").to_owned(),
        app: t3::APP_NAME.to_owned(),
        thread: None,
        state,
        state_tag: tag.to_owned(),
        goal: None,
        now_lines: vec![line.to_owned()],
        steps: Vec::new(),
        recent_tail: Vec::new(),
        cwd: scopes
            .iter()
            .find(|scope| !scope.is_worktree)
            .map(|scope| scope.path.clone())
            .unwrap_or_default(),
        can_focus: false,
    }
}

/// `worktrees_known` is false until the repository's first status arrives.
fn thread_cards(
    threads: &[T3Thread],
    scopes: &[MatchScope],
    worktrees_known: bool,
) -> Vec<LiveActivity> {
    let mut titles = std::collections::HashMap::new();
    for thread in threads {
        *titles.entry(thread.title.as_deref()).or_insert(0usize) += 1;
    }
    let label = |thread: &T3Thread| ThreadLabel {
        title: thread.title.clone(),
        id: thread.id.clone(),
        project_id: thread.project_id.clone(),
        ambiguous: titles[&thread.title.as_deref()] > 1,
    };
    // A card about several threads names each of them in its detail view.
    let name_threads = |card: LiveActivity, group: &[&T3Thread]| {
        if let [only] = group {
            return LiveActivity {
                app: only.app.clone(),
                thread: Some(label(only)),
                ..card
            };
        }
        let names = group.iter().map(|thread| {
            let label = label(thread);
            let state = state_caption(thread.status.state());
            format!("{}{} [{state}]", label.name(), label.id_tag())
        });
        LiveActivity {
            recent_tail: card
                .now_lines
                .iter()
                .cloned()
                .chain(names)
                // One T3 answer covers a single project.
                .chain(group.first().map(|first| label(first).full_project()))
                .collect(),
            ..card
        }
    };
    let mut cards = Vec::new();
    let mut in_project_folder = Vec::new();
    let mut unresolved = Vec::new();
    let mut pending = Vec::new();
    for thread in threads {
        match &thread.placement {
            // Exact checkout match only. A thread in some other repository of
            // a multi-repository project does not belong on this panel.
            Placement::Checkout { root, .. } => {
                if let Some(scope) = checkout_scope(scopes, root) {
                    let tag = state_caption(thread.status.state());
                    // Not `build_live_activity`: without a pane title it shows
                    // the status text as the goal.
                    cards.push(LiveActivity {
                        app: thread.app.clone(),
                        thread: Some(label(thread)),
                        location: scope
                            .label
                            .clone()
                            .unwrap_or_else(|| t!("t3.unknown_branch").to_owned()),
                        cwd: scope.path.clone(),
                        ..card(
                            &thread.handle(),
                            thread.status.state(),
                            tag,
                            thread.status.label(),
                            scopes,
                        )
                    });
                } else if !worktrees_known {
                    pending.push(thread);
                }
            }
            Placement::ProjectFolder => in_project_folder.push(thread),
            Placement::Unresolved => unresolved.push(thread),
            Placement::Pending => pending.push(thread),
        }
    }
    if !pending.is_empty() {
        // No state, so it neither counts as live nor opens the panel: these
        // threads may turn out to run in another repository of the project.
        let line = t!("t3.locating", summary = count_states(&pending));
        let card = LiveActivity {
            location: t!("t3.loading_location").to_owned(),
            ..card("t3:pending", None, t!("t3.loading"), &line, scopes)
        };
        cards.push(name_threads(card, &pending));
    }
    for (handle, group, reason) in [
        (
            "t3:project-folder",
            in_project_folder,
            t!("t3.project_folder"),
        ),
        ("t3:unresolved", unresolved, t!("t3.unresolved")),
    ] {
        if group.is_empty() {
            continue;
        }
        let top = group
            .iter()
            .filter_map(|thread| thread.status.state())
            .max_by_key(|state| state.priority());
        let line = t!("t3.group", summary = count_states(&group), reason = reason);
        let tag = state_caption(top);
        cards.push(name_threads(card(handle, top, tag, &line, scopes), &group));
    }
    cards
}

/// `3 threads (1 working, 2 idle)`.
fn count_states(threads: &[&T3Thread]) -> String {
    let mut counts: Vec<(Option<AgentState>, usize)> = Vec::new();
    for thread in threads {
        let state = thread.status.state();
        match counts.iter_mut().find(|(known, _)| *known == state) {
            Some((_, count)) => *count += 1,
            None => counts.push((state, 1)),
        }
    }
    let parts = counts
        .into_iter()
        .map(|(state, count)| {
            t!(
                "t3.count_state",
                count = count,
                state = state_caption(state)
            )
        })
        .collect::<Vec<_>>();
    t_count!(
        "t3.summary",
        threads.len(),
        states = parts.join(t!("graph.summary_separator"))
    )
}
