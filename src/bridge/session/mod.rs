use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::session::backends::{FocusError, LivePane};
use crate::session::env::Multiplexer;
use crate::session::liveness;

use super::{BridgeError, changes::RepositoryIdentity, scope::Scope};

#[cfg(test)]
mod tests;

const MAX_LIVENESS_REPOSITORIES: usize = 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LivenessRequest {
    repos: Vec<PathBuf>,
    #[serde(default)]
    backend: LivenessBackend,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum LivenessBackend {
    #[default]
    Auto,
    Tmux,
    Herdr,
    #[serde(rename = "herdr-core")]
    HerdrCore,
    #[serde(rename = "herdr-app")]
    HerdrApp,
    Rex,
    Orca,
    Cmux,
    Zellij,
    WezTerm,
    Kitty,
}

pub(super) fn liveness(
    scope: &Scope,
    input: LivenessRequest,
    config: &crate::config::Config,
) -> Result<Value, BridgeError> {
    if liveness::worker_cancelled() {
        return Err(BridgeError::new(
            "session_error",
            "Session liveness check cancelled",
        ));
    }
    liveness_with(
        scope,
        input,
        config.ui.show_liveness,
        Multiplexer::detect,
        |kind| {
            liveness::checked_pane_sessions(kind).map_err(|error| {
                BridgeError::new(
                    "session_error",
                    format!("Could not check {kind} sessions: {error}"),
                )
            })
        },
    )
}

fn liveness_with(
    scope: &Scope,
    input: LivenessRequest,
    enabled: bool,
    detect: impl FnOnce() -> Result<Multiplexer, String>,
    probe: impl FnOnce(&str) -> Result<Vec<LivePane>, BridgeError>,
) -> Result<Value, BridgeError> {
    if input.repos.len() > MAX_LIVENESS_REPOSITORIES {
        return Err(BridgeError::new(
            "invalid_request",
            "Too many repositories for session liveness",
        ));
    }
    let mut repos = Vec::with_capacity(input.repos.len());
    for path in &input.repos {
        let canonical = scope.repository(path)?;
        let identity = RepositoryIdentity::read(&canonical)?;
        repos.push((canonical, identity));
    }
    if liveness::worker_cancelled() {
        return Err(BridgeError::new(
            "session_error",
            "Session liveness check cancelled",
        ));
    }
    let backend = if enabled {
        match input.backend {
            LivenessBackend::Tmux => Some(Multiplexer::Tmux),
            LivenessBackend::Herdr => Some(Multiplexer::Herdr),
            LivenessBackend::HerdrCore => Some(Multiplexer::HerdrCore),
            LivenessBackend::HerdrApp => Some(Multiplexer::HerdrApp),
            LivenessBackend::Rex => Some(Multiplexer::Rex),
            LivenessBackend::Orca => Some(Multiplexer::Orca),
            LivenessBackend::Cmux => Some(Multiplexer::Cmux),
            LivenessBackend::Zellij => Some(Multiplexer::Zellij),
            LivenessBackend::WezTerm => Some(Multiplexer::WezTerm),
            LivenessBackend::Kitty => Some(Multiplexer::Kitty),
            LivenessBackend::Auto => match detect().map_err(|error| {
                BridgeError::new(
                    "session_error",
                    format!("Could not detect session backend: {error}"),
                )
            })? {
                Multiplexer::None => None,
                mux => Some(mux),
            },
        }
        .map(Multiplexer::name)
    } else {
        None
    };
    let panes = match backend {
        Some(kind) => Some(probe(kind)?),
        None => None,
    };
    let mut result = Vec::with_capacity(repos.len());
    for (path, (canonical, identity)) in input.repos.iter().zip(repos) {
        if scope.repository(path)? != canonical || RepositoryIdentity::read(&canonical)? != identity
        {
            return Err(BridgeError::new(
                "stale_target",
                "Repository changed while checking sessions",
            ));
        }
        if let Some(panes) = &panes {
            let summary = liveness::live_summary(&canonical, panes);
            let mut entry = json!({"repo": path, "live": summary.is_some()});
            if let Some(summary) = summary
                && let Some(state) = summary.state
                && let Some(obj) = entry.as_object_mut()
            {
                obj.insert("agent_state".into(), json!(state.as_str()));
                if let Some(app) = summary.app {
                    obj.insert("agent_app".into(), json!(app));
                }
                if let Some(message) = summary.message {
                    obj.insert("agent_message".into(), json!(message));
                }
            }
            result.push(entry);
        }
    }
    Ok(json!({
        "enabled": panes.is_some(),
        "reason": if panes.is_some() { None } else if enabled { Some("unsupported") } else { Some("disabled") },
        "repos": result,
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ListRequest {
    repo: PathBuf,
    backend: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct GotoRequest {
    repo: PathBuf,
    backend: String,
    session: String,
}

fn matching_panes(repo: &Path, kind: &str) -> Result<Vec<LivePane>, BridgeError> {
    let panes = liveness::checked_pane_sessions(kind)
        .map_err(|error| BridgeError::new("session_error", error.to_string()))?;
    Ok(liveness::live_panes_for(repo, &panes)
        .into_iter()
        .cloned()
        .collect())
}

fn sessions(repo: &Path, kind: &str) -> Result<Vec<String>, BridgeError> {
    Ok(matching_panes(repo, kind)?
        .into_iter()
        .map(|pane| pane.handle)
        .collect())
}

pub(super) fn list(scope: &Scope, input: ListRequest) -> Result<Value, BridgeError> {
    let repo = scope.repository(&input.repo)?;
    let found = matching_panes(&repo, &input.backend)?;
    if scope.repository(&input.repo)? != repo {
        return Err(BridgeError::new(
            "stale_target",
            "Repository changed while finding sessions",
        ));
    }
    let handles: Vec<&str> = found.iter().map(|pane| pane.handle.as_str()).collect();
    let has_rich_metadata = found
        .iter()
        .any(|pane| pane.label.is_some() || pane.status.is_some());
    if has_rich_metadata {
        let items: Vec<Value> = found
            .iter()
            .map(|pane| {
                let mut item = json!({
                    "id": pane.handle,
                    "label": pane.format_picker_label(),
                });
                if let Some(status) = &pane.status
                    && let Some(obj) = item.as_object_mut()
                {
                    obj.insert("state".into(), json!(status.state.as_str()));
                    if let Some(app) = &status.app {
                        obj.insert("app".into(), json!(app));
                    }
                    if let Some(message) = status.message.as_deref().or(status.title.as_deref()) {
                        obj.insert("message".into(), json!(message));
                    }
                }
                item
            })
            .collect();
        Ok(json!({ "sessions": handles, "items": items }))
    } else {
        Ok(json!({ "sessions": handles }))
    }
}

pub(super) fn goto(scope: &Scope, input: GotoRequest) -> Result<Value, BridgeError> {
    let mux = Multiplexer::from_name(&input.backend)
        .filter(|m| *m != Multiplexer::None)
        .ok_or_else(|| BridgeError::new("invalid_request", "unknown session backend"))?;
    let repo = scope.repository(&input.repo)?;
    if !sessions(&repo, &input.backend)?.contains(&input.session) {
        return Err(BridgeError::new(
            "stale_target",
            "Session no longer belongs to this repository",
        ));
    }
    let goto_command = if mux == Multiplexer::Tmux {
        let config = crate::config::Config::load_read_only()
            .map_err(|error| BridgeError::new("session_error", error.to_string()))?;
        if config.goto.command.trim().is_empty() {
            return Err(BridgeError::new(
                "session_error",
                "Set [goto] command for your terminal before opening a session",
            ));
        }
        config.goto.command
    } else {
        String::new()
    };
    if scope.repository(&input.repo)? != repo
        || !sessions(&repo, &input.backend)?.contains(&input.session)
    {
        return Err(BridgeError::new(
            "stale_target",
            "Session or repository changed before opening",
        ));
    }
    mux.focus_session(&input.session, Some(&repo), &goto_command)
        .map_err(|error| match error {
            FocusError::Unsupported(message) => BridgeError::new("unsupported_placement", message),
            FocusError::Failed(message) => BridgeError::new("session_error", message),
            FocusError::Unknown(message) => BridgeError::new("outcome_unknown", message),
        })?;
    Ok(json!({}))
}
