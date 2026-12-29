//! Which worktrees are waiting for, being measured for, or hold a disk usage
//! result. Pure state: the caller runs the jobs.
//!
//! Nothing is measured twice unless asked: a result, including a failed or
//! partial one, stays until the worktree disappears or is re-created.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::usage::{Measurement, Target};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pending {
    Queued,
    Running(u64),
    /// Past its time budget and still inside a file system call. It keeps its
    /// slot until the call returns.
    Stalled(u64),
}

#[derive(Clone, Debug)]
pub(crate) struct Finished {
    pub result: Measurement,
    /// Seconds since the Unix epoch.
    pub at: i64,
}

/// A worktree that could be measured.
pub(crate) struct Candidate {
    /// The listed repository it belongs to.
    pub repo: PathBuf,
    pub target: Target,
    /// Tells a re-created worktree at the same path from the one measured.
    pub registration: Option<u128>,
}

/// Each listed repository with its worktrees and their registrations, or
/// `None` while its status is not loaded.
pub(crate) type Listed = HashMap<PathBuf, Option<HashMap<PathBuf, Option<u128>>>>;

struct Entry {
    repo: PathBuf,
    target: Target,
    /// Tells a re-created worktree at the same path from the one measured.
    registration: Option<u128>,
    last: Option<Finished>,
    pending: Option<Pending>,
}

pub(crate) struct Job {
    pub generation: u64,
    pub target: Target,
    pub cancel: Arc<AtomicBool>,
}

#[derive(Default)]
pub(crate) struct UsageBoard {
    entries: HashMap<PathBuf, Entry>,
    /// A removal can start before either view has requested a scan.
    holds: HashMap<PathBuf, HashSet<PathBuf>>,
    queue: VecDeque<PathBuf>,
    /// Threads still running, including cancelled ones.
    running: HashMap<u64, (PathBuf, Arc<AtomicBool>)>,
    generation: u64,
}

impl UsageBoard {
    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.holds.is_empty()
    }

    /// Forget worktrees that are gone or were re-created. A repository whose
    /// status is still loading (after a rescan) says nothing about either.
    pub(crate) fn retain(&mut self, listed: &Listed) {
        self.holds.retain(|_, owners| {
            owners.retain(|repo| listed.contains_key(repo));
            !owners.is_empty()
        });
        let registrations: HashMap<_, _> = listed.values().flatten().flatten().collect();
        let gone: Vec<PathBuf> = self
            .entries
            .iter()
            .filter(|(path, entry)| match registrations.get(*path) {
                Some(registration) => **registration != entry.registration,
                None => !matches!(listed.get(&entry.repo), Some(None)),
            })
            .map(|(path, _)| path.clone())
            .collect();
        for path in gone {
            self.forget(&path);
        }
    }

    fn forget(&mut self, path: &Path) {
        self.cancel(path);
        self.entries.remove(path);
    }

    /// Queue a measurement. A queued or running one is left alone, and a
    /// finished one is only replaced when `again` is set. Anything known about
    /// an earlier worktree at the same path is dropped.
    pub(crate) fn request(&mut self, candidate: Candidate, again: bool) {
        let Candidate {
            repo,
            target,
            registration,
        } = candidate;
        let path = target.root.clone();
        if self.holds.contains_key(&path) {
            return;
        }
        if self
            .entries
            .get(&path)
            .is_some_and(|entry| entry.registration != registration)
        {
            self.forget(&path);
        }
        let entry = self.entries.entry(path.clone()).or_insert_with(|| Entry {
            repo: repo.clone(),
            target: target.clone(),
            registration,
            last: None,
            pending: None,
        });
        entry.repo = repo;
        if entry.pending.is_some() || (!again && entry.last.is_some()) {
            return;
        }
        entry.target = target;
        entry.pending = Some(Pending::Queued);
        self.queue.push_back(path);
    }

    /// Jobs to start now, keeping at most `max_concurrent` threads alive.
    pub(crate) fn start(&mut self, max_concurrent: usize) -> Vec<Job> {
        let mut jobs = Vec::new();
        while self.running.len() < max_concurrent {
            let Some(path) = self.queue.pop_front() else {
                break;
            };
            let Some(entry) = self.entries.get_mut(&path) else {
                continue;
            };
            if entry.pending != Some(Pending::Queued) {
                continue;
            }
            self.generation += 1;
            let cancel = Arc::new(AtomicBool::new(false));
            entry.pending = Some(Pending::Running(self.generation));
            self.running
                .insert(self.generation, (path, Arc::clone(&cancel)));
            jobs.push(Job {
                generation: self.generation,
                target: entry.target.clone(),
                cancel,
            });
        }
        jobs
    }

    /// Record a finished thread. A cancelled or superseded result is dropped
    /// and the previous one stays.
    pub(crate) fn complete(&mut self, generation: u64, result: Measurement, at: i64) {
        let Some((path, _)) = self.running.remove(&generation) else {
            return;
        };
        let Some(entry) = self.entries.get_mut(&path) else {
            return;
        };
        if !matches!(
            entry.pending,
            Some(Pending::Running(current) | Pending::Stalled(current)) if current == generation
        ) {
            return;
        }
        entry.pending = None;
        if result != Measurement::Cancelled {
            entry.last = Some(Finished { result, at });
        }
    }

    /// Mark a job that outlived its time budget. Returns whether it changed.
    pub(crate) fn stall(&mut self, generation: u64) -> bool {
        self.entries.values_mut().any(|entry| {
            let running = entry.pending == Some(Pending::Running(generation));
            if running {
                entry.pending = Some(Pending::Stalled(generation));
            }
            running
        })
    }

    pub(crate) fn cancel(&mut self, path: &Path) {
        let Some(entry) = self.entries.get_mut(path) else {
            return;
        };
        match entry.pending.take() {
            Some(Pending::Queued) => self.queue.retain(|queued| queued != path),
            Some(Pending::Running(generation) | Pending::Stalled(generation)) => {
                if let Some((_, cancel)) = self.running.get(&generation) {
                    cancel.store(true, Ordering::Relaxed);
                }
            }
            None => {}
        }
    }

    /// Whether an unforced request for this worktree would queue it.
    pub(crate) fn wants(&self, path: &Path, registration: Option<u128>) -> bool {
        !self.holds.contains_key(path)
            && self.entries.get(path).is_none_or(|entry| {
                entry.registration != registration
                    || (entry.pending.is_none() && entry.last.is_none())
            })
    }

    /// Cancel and leave alone until released: its removal is under way.
    /// `repo` is the one removing it, which is the one that will release it:
    /// two listed repositories can show the same worktree.
    pub(crate) fn hold(&mut self, repo: &Path, path: &Path) {
        // A failed removal can still delete files. Discard the old size
        // and measure again if a fresh status lists this worktree.
        self.forget(path);
        self.holds
            .entry(path.to_path_buf())
            .or_default()
            .insert(repo.to_path_buf());
    }

    /// A fresh status after the removal tells us which rows still exist.
    pub(crate) fn release(&mut self, repo: &Path) {
        self.holds.retain(|_, owners| {
            owners.remove(repo);
            !owners.is_empty()
        });
    }

    pub(crate) fn cancel_all(&mut self) {
        let paths: Vec<PathBuf> = self.entries.keys().cloned().collect();
        for path in paths {
            self.cancel(&path);
        }
    }

    pub(crate) fn view(&self, path: &Path) -> (Option<Pending>, Option<&Finished>) {
        self.entries
            .get(path)
            .map_or((None, None), |entry| (entry.pending, entry.last.as_ref()))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::Ordering;

    use super::{Candidate, Listed, Pending, UsageBoard};
    use crate::worktree_details::usage::{Measurement, Target, Usage};

    fn target(name: &str) -> Target {
        Target {
            root: PathBuf::from(name),
            admin_dir: PathBuf::from("admin").join(name),
            exclude: Vec::new(),
        }
    }

    fn candidate(name: &str) -> Candidate {
        Candidate {
            repo: PathBuf::from("repo"),
            target: target(name),
            registration: Some(1),
        }
    }

    fn listed(worktrees: &[(&str, u128)]) -> Listed {
        let worktrees = worktrees
            .iter()
            .map(|(name, registration)| (PathBuf::from(name), Some(*registration)))
            .collect();
        HashMap::from([(PathBuf::from("repo"), Some(worktrees))])
    }

    /// Measure `name` to completion.
    fn measured(board: &mut UsageBoard, name: &str) {
        board.request(candidate(name), false);
        let job = board.start(1).remove(0);
        board.complete(job.generation, done(1), 10);
    }

    fn done(bytes: u64) -> Measurement {
        Measurement::Measured(Usage {
            working_bytes: bytes,
            ..Usage::default()
        })
    }

    fn last(board: &UsageBoard, name: &str) -> Option<Measurement> {
        board
            .view(Path::new(name))
            .1
            .map(|finished| finished.result.clone())
    }

    #[test]
    fn jobs_are_deduplicated_limited_and_never_repeated_unasked() {
        let mut board = UsageBoard::default();
        for _ in 0..3 {
            board.request(candidate("a"), false);
            board.request(candidate("b"), false);
        }
        let first = board.start(1);
        assert_eq!(first.len(), 1);
        assert!(board.start(1).is_empty(), "the slot is taken");
        assert_eq!(board.view(Path::new("b")).0, Some(Pending::Queued));

        board.complete(first[0].generation, done(1), 10);
        board.request(candidate("a"), false);
        let second = board.start(1);
        assert_eq!(second[0].target.root, Path::new("b"));
        board.complete(second[0].generation, done(2), 11);
        assert!(board.start(1).is_empty());

        board.request(candidate("a"), true);
        assert_eq!(board.start(1).len(), 1);
        // The previous result stays readable while it is measured again.
        assert_eq!(last(&board, "a"), Some(done(1)));
    }

    #[test]
    fn a_cancelled_thread_holds_its_slot_and_keeps_the_previous_result() {
        let mut board = UsageBoard::default();
        board.request(candidate("a"), false);
        let job = board.start(1).remove(0);
        board.complete(job.generation, done(1), 10);
        board.request(candidate("a"), true);
        let job = board.start(1).remove(0);

        board.cancel(Path::new("a"));
        assert!(job.cancel.load(Ordering::Relaxed));
        board.request(candidate("b"), false);
        assert!(board.start(1).is_empty());

        // Even a result that raced past the flag is not applied.
        board.complete(job.generation, done(9), 12);
        assert_eq!(last(&board, "a"), Some(done(1)));
        assert_eq!(board.start(1).len(), 1);
    }

    #[test]
    fn a_stalled_job_blocks_its_slot_until_it_returns() {
        let mut board = UsageBoard::default();
        board.request(candidate("a"), false);
        board.request(candidate("b"), false);
        let job = board.start(1).remove(0);

        assert!(board.stall(job.generation));
        assert!(!board.stall(job.generation));
        assert_eq!(
            board.view(Path::new("a")).0,
            Some(Pending::Stalled(job.generation))
        );
        assert!(board.start(1).is_empty());

        board.complete(job.generation, done(1), 10);
        assert_eq!(board.start(1).len(), 1);
        assert_eq!(last(&board, "a"), Some(done(1)));
    }

    #[test]
    fn removed_and_recreated_worktrees_lose_their_result() {
        let mut board = UsageBoard::default();
        for name in ["kept", "removed", "recreated"] {
            measured(&mut board, name);
        }

        board.retain(&listed(&[("kept", 1), ("recreated", 2)]));

        assert_eq!(last(&board, "kept"), Some(done(1)));
        assert_eq!(last(&board, "removed"), None);
        assert_eq!(last(&board, "recreated"), None);
    }

    #[test]
    fn results_wait_out_a_loading_repository_and_leave_with_it() {
        let mut board = UsageBoard::default();
        measured(&mut board, "a");

        board.retain(&HashMap::from([(PathBuf::from("repo"), None)]));
        assert_eq!(last(&board, "a"), Some(done(1)));

        board.retain(&Listed::new());
        assert_eq!(last(&board, "a"), None);
    }

    #[test]
    fn a_request_for_a_recreated_worktree_drops_the_old_result() {
        let mut board = UsageBoard::default();
        measured(&mut board, "a");

        let mut recreated = candidate("a");
        recreated.registration = Some(2);
        board.request(recreated, false);

        assert_eq!(board.view(Path::new("a")).0, Some(Pending::Queued));
        assert_eq!(last(&board, "a"), None);
        board.retain(&listed(&[("a", 2)]));
        assert_eq!(board.view(Path::new("a")).0, Some(Pending::Queued));
    }

    #[test]
    fn removal_blocks_new_and_explicit_requests_until_every_owner_releases() {
        let mut board = UsageBoard::default();
        board.hold(Path::new("repo"), Path::new("a"));
        board.hold(Path::new("other"), Path::new("a"));
        board.request(candidate("a"), false);
        board.request(candidate("a"), true);
        assert!(board.start(1).is_empty());
        board.release(Path::new("repo"));
        board.request(candidate("a"), true);
        assert!(board.start(1).is_empty());
        board.release(Path::new("other"));
        board.request(candidate("a"), true);
        assert_eq!(board.start(1).len(), 1);
    }

    #[test]
    fn shared_measurement_survives_removing_one_anchor() {
        let mut board = UsageBoard::default();
        measured(&mut board, "a");
        let mut shared = listed(&[("a", 1)]);
        let other = shared.remove(Path::new("repo")).unwrap();
        shared.insert(PathBuf::from("other"), other);
        board.retain(&shared);
        assert_eq!(last(&board, "a"), Some(done(1)));
    }

    #[test]
    fn a_failed_removal_invalidates_a_completed_measurement() {
        let mut board = UsageBoard::default();
        let path = Path::new("a");
        measured(&mut board, "a");
        board.hold(Path::new("repo"), path);
        board.release(Path::new("repo"));
        board.retain(&listed(&[("a", 1)]));
        assert_eq!(last(&board, "a"), None);
        assert!(board.wants(path, Some(1)));
        board.request(candidate("a"), false);
        let job = board.start(1).remove(0);
        board.complete(job.generation, done(2), 11);
        assert_eq!(last(&board, "a"), Some(done(2)));
    }

    #[test]
    fn a_held_worktree_resumes_only_once_released_and_still_there() {
        let mut board = UsageBoard::default();
        board.request(candidate("a"), false);
        board.hold(Path::new("repo"), Path::new("a"));
        board.request(candidate("a"), false);
        assert!(board.start(1).is_empty());

        board.retain(&HashMap::from([(PathBuf::from("repo"), None)]));
        board.request(candidate("a"), true);
        assert!(board.start(1).is_empty());

        board.release(Path::new("repo"));
        board.request(candidate("a"), false);
        assert_eq!(board.start(1).len(), 1);
    }

    #[test]
    fn the_repository_removing_a_shared_worktree_releases_it() {
        let mut board = UsageBoard::default();
        board.request(candidate("a"), false);
        let mut other = candidate("a");
        other.repo = PathBuf::from("other");
        board.request(other, false);

        board.hold(Path::new("repo"), Path::new("a"));
        board.release(Path::new("repo"));
        board.request(candidate("a"), false);

        assert_eq!(board.start(1).len(), 1);
    }
}
