//! Per-repo task snapshot cache and stat-gated freshness scheduling.
//!
//! Tracks provider identity, last successful snapshot, trailing-edge dirty
//! state across cooldown windows, and bounded retry backoff on transient
//! provider failures (such as `.beads` lock contention).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::tasks::{self, StoreStamp, TaskFilter, TaskItem, TaskList, TaskReadiness};

/// Minimum interval between automatic provider queries for a repo/filter.
pub(super) const TASKS_COOLDOWN: Duration = Duration::from_secs(15);

/// Periodic reconciliation fallback when no local filesystem stamp changed
/// (covers server/remote Dolt, GitHub Issues, and custom providers).
pub(super) const TASKS_RECONCILE_INTERVAL: Duration = Duration::from_secs(60);

/// Initial retry delay after a transient provider error; doubles up to max.
pub(super) const TASKS_ERROR_BACKOFF_BASE: Duration = Duration::from_secs(15);
pub(super) const TASKS_ERROR_BACKOFF_MAX: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(super) struct TaskSnapshot {
    pub(super) loading: Option<u64>,
    pub(super) fetched_at: Option<Instant>,
    pub(super) succeeded_at: Option<Instant>,
    pub(super) fetched_stamp: Option<StoreStamp>,
    pub(super) in_flight_stamp: Option<StoreStamp>,
    pub(super) dirty: bool,
    pub(super) consecutive_errors: u32,
    pub(super) data: Option<TaskList>,
    pub(super) error: Option<String>,
}

#[derive(Default)]
pub(super) struct RepoTasksState {
    pub(super) provider_known: bool,
    pub(super) provider_name: Option<String>,
    pub(super) missing_binary: bool,
    pub(super) snapshots: HashMap<TaskFilter, TaskSnapshot>,
}

pub(super) fn retry_backoff(consecutive_errors: u32) -> Duration {
    let shift = consecutive_errors.saturating_sub(1).min(4);
    let factor = 1u32 << shift;
    TASKS_ERROR_BACKOFF_BASE
        .saturating_mul(factor)
        .min(TASKS_ERROR_BACKOFF_MAX)
}

impl RepoTasksState {
    /// Update the detected provider identity for this repository.
    /// Returns `true` if the provider changed (which also invalidates
    /// snapshots from the previous provider).
    pub(super) fn sync_provider(&mut self, provider: Option<&str>) -> bool {
        let changed = !self.provider_known || self.provider_name.as_deref() != provider;
        if self.provider_known && self.provider_name.as_deref() != provider {
            self.snapshots.clear();
            self.missing_binary = false;
        }
        self.provider_known = true;
        self.provider_name = provider.map(str::to_owned);
        changed
    }

    /// Decide whether to start a new fetch for `filter` at `now`, recording
    /// `current_stamp` before the subprocess launches so concurrent mutations
    /// during execution trigger a follow-up refresh.
    pub(super) fn begin_request(
        &mut self,
        filter: TaskFilter,
        force: bool,
        now: Instant,
        current_stamp: Option<StoreStamp>,
    ) -> Option<u64> {
        static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);
        let snapshot = self.snapshots.entry(filter).or_default();
        if snapshot.loading.is_some() {
            return None;
        }

        if !force {
            if self.missing_binary {
                return None;
            }
            let stamp_changed = current_stamp.is_some()
                && snapshot.succeeded_at.is_some()
                && snapshot.fetched_stamp != current_stamp;
            if stamp_changed {
                snapshot.dirty = true;
            }

            if snapshot.error.is_some() {
                let backoff = retry_backoff(snapshot.consecutive_errors);
                if snapshot
                    .fetched_at
                    .is_some_and(|at| now.saturating_duration_since(at) < backoff)
                {
                    return None;
                }
            } else {
                if snapshot
                    .fetched_at
                    .is_some_and(|at| now.saturating_duration_since(at) < TASKS_COOLDOWN)
                {
                    return None;
                }
                let reconcile_due = snapshot
                    .succeeded_at
                    .is_none_or(|at| now.saturating_duration_since(at) >= TASKS_RECONCILE_INTERVAL);
                let wanted = snapshot.fetched_at.is_none() || snapshot.dirty || reconcile_due;
                if !wanted {
                    return None;
                }
            }
        }

        let generation = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
        snapshot.dirty = false;
        snapshot.in_flight_stamp = current_stamp;
        snapshot.loading = Some(generation);
        Some(generation)
    }

    /// Record a stamp check without starting a fetch immediately: marks
    /// `dirty` when the local store changed since the last successful fetch.
    pub(super) fn observe_stamp(
        &mut self,
        filter: TaskFilter,
        current_stamp: Option<&StoreStamp>,
    ) -> bool {
        let Some(stamp) = current_stamp else {
            return false;
        };
        let Some(snapshot) = self.snapshots.get_mut(&filter) else {
            return true;
        };
        if snapshot.succeeded_at.is_some() && snapshot.fetched_stamp.as_ref() != Some(stamp) {
            snapshot.dirty = true;
            true
        } else {
            false
        }
    }

    pub(super) fn complete_request(
        &mut self,
        generation: u64,
        result: Result<TaskList, String>,
        now: Instant,
    ) {
        let Some(snapshot) = self
            .snapshots
            .values_mut()
            .find(|s| s.loading == Some(generation))
        else {
            return;
        };
        snapshot.loading = None;
        snapshot.fetched_at = Some(now);
        match result {
            Ok(data) => {
                self.missing_binary = false;
                self.provider_known = true;
                self.provider_name = Some(data.provider.clone());
                snapshot.data = Some(data);
                snapshot.error = None;
                snapshot.consecutive_errors = 0;
                snapshot.succeeded_at = Some(now);
                snapshot.fetched_stamp = snapshot.in_flight_stamp.take();
            }
            Err(error) => {
                if tasks::is_missing_binary_error(&error) {
                    self.missing_binary = true;
                }
                snapshot.error = Some(error);
                snapshot.consecutive_errors = snapshot.consecutive_errors.saturating_add(1);
                snapshot.in_flight_stamp = None;
            }
        }
    }

    pub(super) fn active_count(&self) -> usize {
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
