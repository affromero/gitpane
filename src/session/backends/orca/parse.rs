//! Pure JSON parsers and command/placement builders for Orca (`orca 1.4+`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::session::backends::types::{AgentState, AgentStatus, LivePane, clean_single_line};
use crate::session::launcher;

/// Fixed bare executable candidates. Never reads `$ORCA_CLI_COMMAND` so an
/// untrusted environment cannot hijack subprocess execution.
pub(crate) fn cli_candidates() -> &'static [&'static str] {
    #[cfg(target_os = "linux")]
    {
        &["orca-ide", "orca"]
    }
    #[cfg(not(target_os = "linux"))]
    {
        &["orca"]
    }
}

/// Verified local Orca terminal identity pinned into bridge tokens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OrcaTerminal {
    pub(crate) handle: String,
    pub(crate) worktree_path: PathBuf,
    pub(crate) title: Option<String>,
    pub(crate) pane_title: Option<String>,
    pub(crate) execution_host_id: String,
}

impl OrcaTerminal {
    pub(crate) fn display_label(&self) -> Option<String> {
        clean_single_line(self.pane_title.as_deref().or(self.title.as_deref()), 64)
    }

    pub(crate) fn identity_string(&self) -> String {
        format!(
            "{}\0{}\0{}",
            self.handle,
            self.worktree_path.display(),
            self.execution_host_id
        )
    }
}

/// Readiness result from `orca --environment local status --json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OrcaStatus {
    pub(crate) app_running: bool,
    pub(crate) runtime_reachable: bool,
}

/// Agent telemetry indexed from `orca --environment local worktree ps --json`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct OrcaAgentMap {
    pub(crate) by_handle: HashMap<String, AgentStatus>,
    pub(crate) by_path: HashMap<PathBuf, AgentStatus>,
}

pub(crate) fn valid_handle(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && !value.starts_with('-')
        && !value
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace() || ch == ';')
}

fn is_local_host(host_id: Option<&str>) -> bool {
    host_id.is_none_or(|id| id == "local")
}

pub(crate) fn parse_status(bytes: &[u8]) -> Result<OrcaStatus, String> {
    #[derive(Deserialize)]
    struct App {
        #[serde(default)]
        running: bool,
    }
    #[derive(Deserialize)]
    struct Runtime {
        #[serde(default)]
        reachable: bool,
    }
    #[derive(Deserialize)]
    struct ResultBody {
        #[serde(default)]
        app: Option<App>,
        #[serde(default)]
        runtime: Option<Runtime>,
    }
    #[derive(Deserialize)]
    struct Envelope {
        #[serde(default)]
        ok: bool,
        #[serde(default)]
        result: Option<ResultBody>,
    }
    let env: Envelope =
        serde_json::from_slice(bytes).map_err(|e| format!("invalid Orca status response: {e}"))?;
    if !env.ok {
        return Ok(OrcaStatus {
            app_running: false,
            runtime_reachable: false,
        });
    }
    let Some(res) = env.result else {
        return Err("Orca status response missing result".into());
    };
    Ok(OrcaStatus {
        app_running: res.app.is_some_and(|a| a.running),
        runtime_reachable: res.runtime.is_some_and(|r| r.reachable),
    })
}

pub(crate) fn parse_terminal_list(bytes: &[u8]) -> Result<Vec<OrcaTerminal>, String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct RawTerminal {
        #[serde(default)]
        handle: String,
        #[serde(default)]
        worktree_path: Option<String>,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        pane_title: Option<String>,
        #[serde(default)]
        connected: bool,
        #[serde(default)]
        orphaned: bool,
        #[serde(default)]
        execution_host_id: Option<String>,
        #[serde(default)]
        wsl_distro: Option<String>,
    }
    #[derive(Deserialize)]
    struct ResultBody {
        terminals: Vec<RawTerminal>,
    }
    #[derive(Deserialize)]
    struct Envelope {
        #[serde(default)]
        ok: bool,
        #[serde(default)]
        result: Option<ResultBody>,
        #[serde(default)]
        error: Option<serde_json::Value>,
    }
    let env: Envelope = serde_json::from_slice(bytes)
        .map_err(|e| format!("invalid Orca terminal list response: {e}"))?;
    if !env.ok {
        let detail = env
            .error
            .and_then(|e| e.get("message").and_then(|m| m.as_str()).map(str::to_owned))
            .unwrap_or_else(|| "Orca terminal list returned ok=false".into());
        return Err(detail);
    }
    let body = env
        .result
        .ok_or_else(|| "Orca terminal list missing result".to_string())?;
    let mut out = Vec::new();
    for term in body.terminals {
        if !term.connected || term.orphaned {
            continue;
        }
        if !is_local_host(term.execution_host_id.as_deref()) || term.wsl_distro.is_some() {
            continue;
        }
        if !valid_handle(&term.handle) {
            continue;
        }
        let Some(worktree) = term.worktree_path.filter(|p| !p.is_empty()) else {
            continue;
        };
        out.push(OrcaTerminal {
            handle: term.handle,
            worktree_path: PathBuf::from(worktree),
            title: term.title.filter(|t| !t.trim().is_empty()),
            pane_title: term.pane_title.filter(|t| !t.trim().is_empty()),
            execution_host_id: term.execution_host_id.unwrap_or_else(|| "local".into()),
        });
    }
    Ok(out)
}

pub(crate) fn parse_worktree_ps(bytes: &[u8]) -> Result<OrcaAgentMap, String> {
    #[derive(Deserialize)]
    struct RawProgramStatus {
        #[serde(default)]
        state: Option<String>,
        #[serde(default)]
        kind: Option<String>,
        #[serde(default)]
        app: Option<String>,
        #[serde(default)]
        title: Option<String>,
        #[serde(default, alias = "msg")]
        message: Option<String>,
        #[serde(default)]
        progress: Option<u8>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct RawAgent {
        #[serde(default)]
        agent_type: Option<String>,
        #[serde(default)]
        state: Option<String>,
        #[serde(default)]
        address: Option<String>,
        #[serde(default)]
        program_status: Option<RawProgramStatus>,
        #[serde(default)]
        last_assistant_message: Option<String>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct RawWorktree {
        #[serde(default)]
        path: Option<String>,
        #[serde(default)]
        host_id: Option<String>,
        #[serde(default)]
        agents: Vec<RawAgent>,
    }
    #[derive(Deserialize)]
    struct ResultBody {
        worktrees: Vec<RawWorktree>,
    }
    #[derive(Deserialize)]
    struct Envelope {
        #[serde(default)]
        ok: bool,
        #[serde(default)]
        result: Option<ResultBody>,
    }

    let env: Envelope = serde_json::from_slice(bytes)
        .map_err(|e| format!("invalid Orca worktree ps response: {e}"))?;
    if !env.ok {
        return Ok(OrcaAgentMap::default());
    }
    let Some(body) = env.result else {
        return Ok(OrcaAgentMap::default());
    };
    let mut map = OrcaAgentMap::default();
    for row in body.worktrees {
        if !is_local_host(row.host_id.as_deref()) {
            continue;
        }
        let path = row
            .path
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .map(|p| p.canonicalize().unwrap_or(p));
        for agent in row.agents {
            let status = build_agent_status(
                agent.state.as_deref(),
                agent.agent_type.as_deref(),
                agent.last_assistant_message.as_deref(),
                agent.program_status.as_ref().map(|ps| {
                    (
                        ps.state.as_deref(),
                        ps.kind.as_deref(),
                        ps.app.as_deref(),
                        ps.title.as_deref(),
                        ps.message.as_deref(),
                        ps.progress,
                    )
                }),
            );
            let Some(status) = status else {
                continue;
            };
            if let Some(addr) = agent.address.as_deref().filter(|a| valid_handle(a)) {
                insert_higher_priority(&mut map.by_handle, addr.to_owned(), status.clone());
            }
            if let Some(ref p) = path {
                insert_higher_priority(&mut map.by_path, p.clone(), status);
            }
        }
    }
    Ok(map)
}

#[allow(clippy::type_complexity)]
fn build_agent_status(
    row_state: Option<&str>,
    agent_type: Option<&str>,
    last_message: Option<&str>,
    program_status: Option<(
        Option<&str>,
        Option<&str>,
        Option<&str>,
        Option<&str>,
        Option<&str>,
        Option<u8>,
    )>,
) -> Option<AgentStatus> {
    let base_state = row_state.and_then(AgentState::parse);
    if let Some((ps_state, ps_kind, ps_app, ps_title, ps_msg, ps_progress)) = program_status
        && let Some(ps_state_str) = ps_state
        && let Some(parsed_ps) = AgentStatus::from_osc7501(
            ps_state_str,
            ps_kind,
            ps_app.or(agent_type),
            ps_title,
            ps_msg.or(last_message),
            ps_progress,
        )
    {
        // Program status can elevate a live row to blocked or error; avoid
        // letting a stale working facet paint an already-finished row.
        let use_ps = match (base_state, parsed_ps.state) {
            (Some(AgentState::Done), AgentState::Working) => false,
            (Some(base), ps) if ps.priority() >= base.priority() => true,
            (None, _) => true,
            _ => false,
        };
        if use_ps {
            return Some(parsed_ps);
        }
    }
    let state = base_state?;
    AgentStatus::from_osc7501(state.as_str(), None, agent_type, None, last_message, None)
}

fn insert_higher_priority<K: Eq + std::hash::Hash>(
    map: &mut HashMap<K, AgentStatus>,
    key: K,
    candidate: AgentStatus,
) {
    let replace = match map.get(&key) {
        None => true,
        Some(existing) => candidate.state.priority() > existing.state.priority(),
    };
    if replace {
        map.insert(key, candidate);
    }
}

pub(crate) fn merge_live_panes(
    terminals: Vec<OrcaTerminal>,
    agents: &OrcaAgentMap,
) -> Vec<LivePane> {
    terminals
        .into_iter()
        .map(|term| {
            let canonical = term
                .worktree_path
                .canonicalize()
                .unwrap_or_else(|_| term.worktree_path.clone());
            let status = agents
                .by_handle
                .get(&term.handle)
                .or_else(|| agents.by_path.get(&canonical))
                .cloned();
            LivePane {
                label: term.display_label(),
                handle: term.handle,
                cwd: term.worktree_path,
                status,
            }
        })
        .collect()
}

pub(crate) fn paths_match(a: &Path, b: &Path) -> bool {
    let ca = a.canonicalize().unwrap_or_else(|_| a.to_path_buf());
    let cb = b.canonicalize().unwrap_or_else(|_| b.to_path_buf());
    ca == cb
}

/// Build an Orca launch argv. Always passes `--environment local`.
///
/// `orca terminal split` has no `--cwd` flag and inherits the target
/// terminal's `worktreePath`, so cross-directory splits are refused cleanly
/// instead of injecting shell-specific `cd` syntax into unknown user shells.
pub(crate) fn build_launch_argv(
    program: &str,
    placement: &str,
    dir: &Path,
    command: Option<&str>,
    target_terminal: Option<&OrcaTerminal>,
) -> Result<Vec<String>, String> {
    let dir_str = dir
        .to_str()
        .ok_or_else(|| "target directory is not valid UTF-8".to_string())?;
    let normalized = launcher::normalize_placement_str(placement);
    let tokens: Vec<&str> = normalized.split_whitespace().collect();
    let Some(&head) = tokens.first() else {
        return Err("empty Orca placement".into());
    };
    let mut argv = vec![
        program.to_string(),
        "--environment".into(),
        "local".into(),
        "terminal".into(),
    ];
    match head {
        "new-window" => {
            if tokens.len() > 1 {
                return Err("placement 'new-window' takes no flags under Orca".into());
            }
            argv.push("create".into());
            argv.push("--worktree".into());
            argv.push(format!("path:{dir_str}"));
            argv.push("--keep-open".into());
            if let Some(cmd) = command.filter(|c| !c.trim().is_empty()) {
                argv.push("--command".into());
                argv.push(cmd.into());
            }
            argv.push("--json".into());
        }
        "split-window" => {
            let mut direction = "horizontal";
            let mut target: Option<&str> = None;
            let mut extra = Vec::new();
            let mut i = 1;
            while i < tokens.len() {
                match tokens[i] {
                    "-h" => direction = "horizontal",
                    "-v" => direction = "vertical",
                    "-t" => {
                        let Some(val) = tokens.get(i + 1).copied() else {
                            return Err("placement '-t' needs an Orca terminal handle".into());
                        };
                        if !valid_handle(val) {
                            return Err(format!("invalid Orca terminal handle '{val}'"));
                        }
                        target = Some(val);
                        i += 1;
                    }
                    other => extra.push(other),
                }
                i += 1;
            }
            if !extra.is_empty() {
                return Err(format!(
                    "placement flags {extra:?} are not supported under Orca (use -h, -v, -t <handle>)"
                ));
            }
            if let Some(term) = target_terminal
                && !paths_match(&term.worktree_path, dir)
            {
                return Err(format!(
                    "Orca terminal split cannot change directory from '{}' to '{}'; use new-tab placement instead",
                    term.worktree_path.display(),
                    dir.display()
                ));
            }
            let handle = target
                .or_else(|| target_terminal.map(|t| t.handle.as_str()))
                .ok_or_else(|| {
                    "Orca split requires a verified local terminal handle; use new-tab placement"
                        .to_string()
                })?;
            argv.push("split".into());
            argv.push("--terminal".into());
            argv.push(handle.into());
            argv.push("--direction".into());
            argv.push(direction.into());
            argv.push("--keep-open".into());
            if let Some(cmd) = command.filter(|c| !c.trim().is_empty()) {
                argv.push("--command".into());
                argv.push(cmd.into());
            }
            argv.push("--json".into());
        }
        "new-session" => {
            return Err(
                "Orca does not support new-workspace placement; use new-tab or split-right".into(),
            );
        }
        other => return Err(format!("invalid placement '{other}' under Orca")),
    }
    Ok(argv)
}

pub(crate) fn build_focus_argv(program: &str, handle: &str) -> Result<Vec<String>, String> {
    if !valid_handle(handle) {
        return Err(format!("invalid Orca terminal handle '{handle}'"));
    }
    Ok(vec![
        program.to_string(),
        "--environment".into(),
        "local".into(),
        "terminal".into(),
        "switch".into(),
        "--terminal".into(),
        handle.into(),
        "--json".into(),
    ])
}

pub(crate) fn build_placement_choices(terminals: &[OrcaTerminal]) -> Vec<(String, String)> {
    let mut out = vec![("New tab in worktree".into(), "new-window".into())];
    for term in terminals {
        let label = term.display_label().unwrap_or_else(|| term.handle.clone());
        out.push((
            format!("Right of {label}"),
            format!("split-window -h -t {}", term.handle),
        ));
        out.push((
            format!("Below {label}"),
            format!("split-window -v -t {}", term.handle),
        ));
    }
    out
}
