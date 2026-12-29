//! Pure decoding of `t3 thread` JSON into the few facts gitpane shows.
//!
//! Only identifiers, thread titles, status words, timestamps, and the checkout
//! path are declared here, so serde drops everything else (messages, links, run
//! errors) while parsing and it never reaches gitpane's state, UI, or logs.

use std::path::PathBuf;

use serde::de::IgnoredAny;
use serde::{Deserialize, Deserializer};

use crate::i18n::t;
use crate::session::backends::AgentState;

/// A cached answer stores the reported status so captions can change language
/// without another CLI request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ThreadStatus {
    WaitingForInput,
    Running,
    Preparing,
    Starting,
    Queued,
    Waiting,
    Idle,
    Completed,
    Interrupted,
    Cancelled,
    RolledBack,
    Failed,
    Unknown,
}

impl ThreadStatus {
    pub(crate) fn state(self) -> Option<AgentState> {
        match self {
            Self::WaitingForInput => Some(AgentState::Blocked),
            Self::Running | Self::Preparing | Self::Starting | Self::Queued | Self::Waiting => {
                Some(AgentState::Working)
            }
            Self::Idle
            | Self::Completed
            | Self::Interrupted
            | Self::Cancelled
            | Self::RolledBack => Some(AgentState::Idle),
            Self::Failed => Some(AgentState::Error),
            Self::Unknown => None,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::WaitingForInput => t!("t3.input"),
            Self::Running => t!("t3.running"),
            Self::Preparing => t!("t3.preparing"),
            Self::Starting => t!("t3.starting"),
            Self::Queued => t!("t3.queued"),
            Self::Waiting => t!("t3.waiting"),
            Self::Idle => t!("session.state_idle"),
            Self::Completed => t!("t3.completed"),
            Self::Interrupted => t!("t3.interrupted"),
            Self::Cancelled => t!("t3.cancelled"),
            Self::RolledBack => t!("t3.rolled_back"),
            Self::Failed => t!("t3.failed"),
            Self::Unknown => t!("t3.unrecognized"),
        }
    }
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
        if self.waiting_for_input == Some(true) {
            return ThreadStatus::WaitingForInput;
        }
        match self.status.as_str() {
            "running" => ThreadStatus::Running,
            "preparing" => ThreadStatus::Preparing,
            "starting" => ThreadStatus::Starting,
            "queued" => ThreadStatus::Queued,
            // Older servers can leave it unclear whether the user needs to act.
            "waiting" if self.waiting_for_input == Some(false) => ThreadStatus::Waiting,
            "idle" => ThreadStatus::Idle,
            "completed" => ThreadStatus::Completed,
            "interrupted" => ThreadStatus::Interrupted,
            "cancelled" => ThreadStatus::Cancelled,
            "rolled_back" => ThreadStatus::RolledBack,
            "failed" => ThreadStatus::Failed,
            _ => ThreadStatus::Unknown,
        }
    }

    /// Whether the thread is on T3's active list on this machine. Settled
    /// threads were put away, and a moved copy's status is out of date.
    pub(super) fn is_current(&self) -> bool {
        !self.settled
            && self.moved_to.is_none()
            && !(self.snoozed && self.status().state() == Some(AgentState::Idle))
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
