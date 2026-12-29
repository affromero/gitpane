//! Pure decoding of `t3 thread` JSON into the few facts gitpane shows.
//!
//! Only identifiers, thread titles, status words, timestamps, and the checkout
//! path are declared here, so serde drops everything else (messages, links, run
//! errors) while parsing and it never reaches gitpane's state, UI, or logs.

use std::path::PathBuf;

use serde::de::IgnoredAny;
use serde::{Deserialize, Deserializer};

use crate::session::backends::AgentState;

/// What T3 Code reported about a thread, in gitpane's vocabulary. `state` is
/// `None` when T3 used a status this version of gitpane does not know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ThreadStatus {
    pub(crate) state: Option<AgentState>,
    pub(crate) label: &'static str,
}

/// One row of `t3 thread list --json`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ThreadRow {
    pub(super) thread_id: String,
    pub(super) project_id: String,
    /// The name T3's sidebar shows. The user can change it at any time.
    #[serde(default)]
    pub(super) title: Option<String>,
    status: String,
    #[serde(default)]
    pub(super) provider_instance_id: Option<String>,
    settled: bool,
    #[serde(default)]
    snoozed: bool,
    /// Absent from older servers, so absence is not the same as `false`.
    #[serde(default)]
    waiting_for_input: Option<bool>,
    /// Set on the stale copy left behind when a thread moved to another machine.
    #[serde(default)]
    moved_to: Option<IgnoredAny>,
    pub(super) updated_at: String,
}

impl ThreadRow {
    pub(super) fn status(&self) -> ThreadStatus {
        classify(&self.status, self.waiting_for_input)
    }

    /// Whether the thread is on T3's active list on this machine. Settled
    /// threads were put away, and a moved copy's status is out of date.
    pub(super) fn is_current(&self) -> bool {
        !self.settled
            && self.moved_to.is_none()
            && !(self.snoozed && self.status().state == Some(AgentState::Idle))
    }
}

/// The `thread` object of `t3 thread show --json`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ThreadDetail {
    pub(super) thread_id: String,
    pub(super) project_id: String,
    /// `null` means "runs in the project folder". A missing key must fail to
    /// parse instead of being mistaken for that.
    #[serde(deserialize_with = "present_or_null")]
    pub(super) worktree_path: Option<PathBuf>,
}

fn present_or_null<'de, D: Deserializer<'de>>(raw: D) -> Result<Option<PathBuf>, D::Error> {
    Option::deserialize(raw)
}

fn classify(status: &str, waiting_for_input: Option<bool>) -> ThreadStatus {
    let known = |state, label| ThreadStatus {
        state: Some(state),
        label,
    };
    if waiting_for_input == Some(true) {
        return known(AgentState::Blocked, "waiting for your input");
    }
    match status {
        "running" => known(AgentState::Working, "running"),
        "preparing" => known(AgentState::Working, "preparing"),
        "starting" => known(AgentState::Working, "starting"),
        "queued" => known(AgentState::Working, "queued"),
        // T3 also uses `waiting` for background work. Only trust it as "busy"
        // when the server said no question is open.
        "waiting" if waiting_for_input == Some(false) => {
            known(AgentState::Working, "waiting on background work")
        }
        "idle" => known(AgentState::Idle, "idle"),
        "completed" => known(AgentState::Idle, "idle, last run completed"),
        "interrupted" => known(AgentState::Idle, "idle, last run interrupted"),
        "cancelled" => known(AgentState::Idle, "idle, last run cancelled"),
        "rolled_back" => known(AgentState::Idle, "idle, last run rolled back"),
        "failed" => known(AgentState::Error, "last run failed"),
        _ => ThreadStatus {
            state: None,
            label: "status not recognized",
        },
    }
}

pub(super) fn thread_rows(stdout: &[u8]) -> Option<Vec<ThreadRow>> {
    serde_json::from_slice(stdout).ok()
}

pub(super) fn thread_detail(stdout: &[u8]) -> Option<ThreadDetail> {
    #[derive(Deserialize)]
    struct Envelope {
        thread: ThreadDetail,
    }
    serde_json::from_slice::<Envelope>(stdout)
        .ok()
        .map(|envelope| envelope.thread)
}
