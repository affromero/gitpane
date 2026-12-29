//! Worktree creation time and disk usage: toggles, and measuring off the UI
//! thread.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant, SystemTime};

use super::super::App;
use crate::action::Action;
use crate::config::UiConfig;
use crate::i18n::t;
use crate::worktree_details::board::{Candidate, Job};
use crate::worktree_details::created::epoch_secs;
use crate::worktree_details::usage::{Limits, Measurement, Unavailable, measure};

/// Reports the result even if the measuring thread panics, so its slot is
/// never lost.
struct Completion {
    tx: tokio::sync::mpsc::UnboundedSender<Action>,
    generation: u64,
    result: Measurement,
    watchdog: tokio::task::AbortHandle,
}

impl Drop for Completion {
    fn drop(&mut self) {
        self.watchdog.abort();
        let result = std::mem::replace(&mut self.result, Measurement::Cancelled);
        let _ = self.tx.send(Action::WorktreeMeasured {
            generation: self.generation,
            result,
        });
    }
}

impl App {
    pub(in crate::app) fn handle_worktree_details(&mut self, action: Action) {
        match action {
            Action::ToggleWorktreeCreated => {
                self.toggle_worktree_detail(|ui| &mut ui.show_worktree_created);
            }
            Action::ToggleWorktreeSize => {
                self.toggle_worktree_detail(|ui| &mut ui.show_worktree_size);
                if !self.repo_list.details.show_size {
                    self.repo_list.details.usage.cancel_all();
                }
            }
            Action::ShowWorktreeDetails(path) => {
                self.repo_list.show_details(path.as_deref());
            }
            Action::MeasureWorktrees(path) => {
                let candidates = self.repo_list.usage_candidates_for(&path);
                self.request_usage(candidates, true);
                self.start_usage_jobs();
            }
            Action::WorktreeMeasured { generation, result } => {
                let at = epoch_secs(SystemTime::now()).unwrap_or_default();
                self.repo_list
                    .details
                    .usage
                    .complete(generation, result, at);
                self.start_usage_jobs();
            }
            Action::WorktreeMeasurementStalled(generation) => {
                self.repo_list.details.usage.stall(generation);
            }
            _ => {}
        }
    }

    /// Flip one persisted view switch. The view only changes once it is saved.
    fn toggle_worktree_detail(&mut self, field: fn(&mut UiConfig) -> &mut bool) {
        let mut config = self.config.clone();
        let value = field(&mut config.ui);
        *value = !*value;
        match config.save() {
            Ok(()) => {
                self.repo_list.details.show_created = config.ui.show_worktree_created;
                self.repo_list.details.show_size = config.ui.show_worktree_size;
                self.config = config;
            }
            Err(err) => {
                self.error_message = Some((t!("common.save_failed", error = err), Instant::now()));
            }
        }
    }

    /// Bring disk usage in line with the list: forget removed worktrees and,
    /// while sizes are on, measure each listed one once. Cheap when nothing
    /// changed, so the run loop calls it before every frame.
    pub(in crate::app) fn sync_worktree_usage(&mut self) {
        let show_size = self.repo_list.details.show_size;
        // Results asked for with sizes off are forgotten the same way.
        if !show_size && self.repo_list.details.usage.is_empty() {
            return;
        }
        let listed = self.repo_list.listed_registrations();
        self.repo_list.details.usage.retain(&listed);
        if show_size && self.repo_list.details.disk.auto_measure {
            let candidates = self.repo_list.listed_usage_candidates();
            self.request_usage(candidates, false);
        }
        self.start_usage_jobs();
    }

    fn request_usage(&mut self, candidates: Vec<Candidate>, again: bool) {
        let details = &mut self.repo_list.details;
        if details.disk.invalid_key().is_some() {
            return;
        }
        for candidate in candidates {
            details.usage.request(candidate, again);
        }
    }

    fn start_usage_jobs(&mut self) {
        let disk = self.repo_list.details.disk;
        if disk.invalid_key().is_some() {
            return;
        }
        for job in self.repo_list.details.usage.start(disk.max_concurrent) {
            self.spawn_usage_job(job);
        }
    }

    fn spawn_usage_job(&self, job: Job) {
        let disk = self.repo_list.details.disk;
        let limits = Limits {
            time_budget: Duration::from_millis(disk.time_budget_ms),
            max_entries: disk.max_entries,
        };
        let deadline = limits
            .time_budget
            .saturating_add(Duration::from_millis(disk.response_grace_ms));
        let generation = job.generation;
        let tx = self.action_tx.clone();
        let watchdog = tokio::spawn(async move {
            tokio::time::sleep(deadline).await;
            let _ = tx.send(Action::WorktreeMeasurementStalled(generation));
        });
        let completion = Completion {
            tx: self.action_tx.clone(),
            generation,
            result: Measurement::Unavailable(Unavailable::Failed),
            watchdog: watchdog.abort_handle(),
        };
        // Not tracked as a git operation: quitting must not wait for a walk.
        tokio::task::spawn_blocking(move || {
            // Rebinding moves the whole guard here; assigning a field of the
            // captured `Drop` value alone trips `unused_assignments`.
            let mut completion = completion;
            completion.result = measure(&job.target, limits, &mut |_| {
                job.cancel.load(Ordering::Relaxed)
                    || crate::git::shutdown_flag().load(Ordering::Relaxed)
            });
        });
    }
}

#[cfg(test)]
mod tests;
