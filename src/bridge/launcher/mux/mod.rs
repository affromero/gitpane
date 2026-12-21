use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

mod herdr;
mod orca;
mod peers;
mod rex;
mod tmux;

use super::{Action, BridgeError, Scope, selected_with_base};
use crate::bridge::changes::RepositoryIdentity;
use crate::session::env::Multiplexer;
use crate::session::launcher::LaunchPlan;
use crate::session::{launcher, liveness};
use herdr::{core_choices, desktop_choices, herdr_choices, verified_created_tab};
use orca::orca_choices;
use peers::{cmux_choices, kitty_choices, wezterm_choices, zellij_choices};
use rex::rex_choices;
use tmux::tmux_choices;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::bridge) struct ChoicesRequest {
    repo: PathBuf,
    pub(super) id: String,
    fingerprint: String,
    backend: String,
    #[serde(default)]
    expected_base_ref: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::bridge) struct ExecuteRequest {
    repo: PathBuf,
    pub(super) id: String,
    fingerprint: String,
    expected_repo_identity: String,
    backend: String,
    choice: String,
    context_token: String,
    #[serde(default)]
    expected_base_ref: Option<String>,
}

pub(super) struct Choice {
    pub(super) id: String,
    pub(super) label: String,
    pub(super) placement: String,
    pub(super) token: String,
    pub(super) workspace: Option<String>,
    pub(super) existing_terminals: Vec<String>,
}

pub(super) fn error(code: &'static str, message: impl Into<String>) -> BridgeError {
    BridgeError::new(code, message)
}

pub(super) fn stale() -> BridgeError {
    error(
        "stale_target",
        "Repository, launcher or multiplexer target changed; choose it again.",
    )
}

pub(super) fn command(program: &str, args: &[&str]) -> Result<std::process::Output, BridgeError> {
    let mut process = Command::new(program);
    process.args(args);
    let output = liveness::bounded_output(&mut process)
        .map_err(|e| error("session_error", format!("Could not inspect {program}: {e}")))?;
    if !output.status.success() {
        return Err(error(
            "session_error",
            format!(
                "Could not inspect {program}: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        ));
    }
    Ok(output)
}

#[cfg(unix)]
pub(super) fn socket_identity(path: &str) -> Result<String, BridgeError> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let metadata = std::fs::metadata(path).map_err(|e| {
        error(
            "session_error",
            format!("Multiplexer socket is unavailable: {e}"),
        )
    })?;
    if !metadata.file_type().is_socket() {
        return Err(error("session_error", "Multiplexer socket is invalid."));
    }
    Ok(format!("{}:{}:{}", path, metadata.dev(), metadata.ino()))
}

#[cfg(not(unix))]
pub(super) fn socket_identity(_path: &str) -> Result<String, BridgeError> {
    Err(error(
        "unsupported",
        "Multiplexer launchers are not supported on this platform.",
    ))
}

pub(super) fn valid_id(value: &str, prefix: char) -> bool {
    value
        .strip_prefix(prefix)
        .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_digit()))
}

fn token(identity: &str, action: &Action, backend: &str, context: &str, placement: &str) -> String {
    let data = json!([identity, action.fingerprint(), backend, context, placement]);
    crate::hash::hex(
        Sha256::digest(serde_json::to_vec(&data).expect("context is serializable")).as_ref(),
    )
}

pub(super) fn add_choice(
    out: &mut Vec<Choice>,
    identity: &str,
    action: &Action,
    backend: &str,
    context: &str,
    values: (String, String, String),
) {
    let (id, label, placement) = values;
    if out.iter().any(|choice| choice.id == id) {
        return;
    }
    out.push(Choice {
        id,
        label,
        token: token(identity, action, backend, context, &placement),
        placement,
        workspace: None,
        existing_terminals: Vec::new(),
    });
}

pub(super) fn requested_target(placement: &str) -> Result<Option<&str>, BridgeError> {
    let words = placement.split_whitespace().collect::<Vec<_>>();
    let mut target = None;
    for (index, word) in words.iter().enumerate() {
        if *word == "-t" {
            if target.is_some() {
                return Err(error(
                    "unsupported_placement",
                    "Multiple multiplexer targets are not supported.",
                ));
            }
            target = Some(
                *words
                    .get(index + 1)
                    .ok_or_else(|| error("invalid_request", "Launcher target is missing."))?,
            );
        } else if word.starts_with("-t") {
            return Err(error(
                "unsupported_placement",
                "Use a separate -t argument for the launcher target.",
            ));
        }
    }
    Ok(target)
}

fn collect(
    action: &Action,
    identity: &str,
    backend: &str,
    repo: &Path,
) -> Result<Vec<Choice>, BridgeError> {
    if action.kind != "review"
        && action
            .command
            .as_deref()
            .is_some_and(|value| value.contains("{base}"))
    {
        return Err(error(
            "invalid_request",
            "A review base is not available for this launcher.",
        ));
    }
    if action.placement.trim() != "ask" && !launcher::is_multiplexer_placement(&action.placement) {
        return Err(error(
            "unsupported_placement",
            "This launcher does not use a multiplexer placement.",
        ));
    }
    match backend {
        "tmux" => tmux_choices(action, identity),
        "herdr" => herdr_choices(action, identity),
        "herdr-core" => core_choices(action, identity),
        "herdr-app" => desktop_choices(action, identity),
        "rex" => rex_choices(action, identity),
        "orca" => orca_choices(action, identity, repo),
        "cmux" => cmux_choices(action, identity),
        "zellij" => zellij_choices(action, identity),
        "wezterm" => wezterm_choices(action, identity),
        "kitty" => kitty_choices(action, identity),
        _ => Err(error("invalid_request", "Unknown multiplexer backend.")),
    }
}

pub(in crate::bridge) fn choices(
    scope: &Scope,
    input: ChoicesRequest,
) -> Result<Value, BridgeError> {
    let repo = scope.repository(&input.repo)?;
    let identity = RepositoryIdentity::read(&repo)?;
    let fingerprint = identity.fingerprint()?;
    let action = selected_with_base(
        &repo,
        &input.id,
        &input.fingerprint,
        input.expected_base_ref.as_deref(),
    )?;
    let choices = collect(&action, &fingerprint, &input.backend, &repo)?;
    selected_with_base(
        &repo,
        &input.id,
        &input.fingerprint,
        input.expected_base_ref.as_deref(),
    )?;
    if scope.repository(&input.repo)? != repo || RepositoryIdentity::read(&repo)? != identity {
        return Err(stale());
    }
    Ok(
        json!({"repo_identity":fingerprint,"choices":choices.into_iter().map(|choice| json!({"id":choice.id,"label":choice.label,"context_token":choice.token})).collect::<Vec<_>>(), "notice": null }),
    )
}

fn launch(
    argv: &[String],
    repo: &Path,
    partial: bool,
) -> Result<std::process::Output, BridgeError> {
    let Some(program) = argv.first() else {
        return Err(error("invalid_request", "Empty launcher command."));
    };
    let mut process = Command::new(program);
    if program == "rex" && argv.iter().any(|arg| arg == "-b" || arg == "-s") {
        process.env_remove("REX_BLOCK");
    }
    process.args(&argv[1..]).current_dir(repo);
    let output = liveness::bounded_output(&mut process).map_err(|e| {
        let code = if partial {
            "partial_completion"
        } else if matches!(
            e.kind(),
            std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
        ) {
            "session_error"
        } else {
            "outcome_unknown"
        };
        error(
            code,
            format!(
                "{}Launcher did not complete: {e}",
                if partial {
                    "Herdr pane was created. "
                } else {
                    ""
                }
            ),
        )
    })?;
    if !output.status.success() {
        return Err(error(
            if partial {
                "partial_completion"
            } else {
                "session_error"
            },
            format!(
                "{}Launcher failed: {}",
                if partial {
                    "Herdr pane was created. "
                } else {
                    ""
                },
                if program == "herdr-app" {
                    crate::session::herdr_app::error_detail(&output)
                } else {
                    String::from_utf8_lossy(&output.stderr).trim().to_owned()
                }
            ),
        ));
    }
    Ok(output)
}

pub(in crate::bridge) fn execute(
    scope: &Scope,
    input: ExecuteRequest,
) -> Result<Value, BridgeError> {
    let repo = scope.repository(&input.repo)?;
    let identity = RepositoryIdentity::read(&repo)?;
    let fingerprint = identity.fingerprint()?;
    if fingerprint != input.expected_repo_identity {
        return Err(stale());
    }
    let action = selected_with_base(
        &repo,
        &input.id,
        &input.fingerprint,
        input.expected_base_ref.as_deref(),
    )?;
    let choices = collect(&action, &fingerprint, &input.backend, &repo)?;
    let choice = choices
        .iter()
        .find(|choice| choice.id == input.choice && choice.token == input.context_token)
        .ok_or_else(stale)?;
    let mux = Multiplexer::from_name(&input.backend)
        .filter(|m| *m != Multiplexer::None)
        .ok_or_else(|| error("invalid_request", "Unknown multiplexer backend."))?;
    let path = repo
        .to_str()
        .ok_or_else(|| error("invalid_request", "Repository path is not valid UTF-8."))?;
    let plan = if let Some(workspace) = &choice.workspace {
        launcher::plan_with_herdr_workspace(
            action.command.as_deref(),
            &choice.placement,
            path,
            action.review_base.as_deref(),
            workspace,
            action.task_fields(),
        )
    } else if let Some(task) = action.task_fields() {
        launcher::plan_for_task(
            action.command.as_deref(),
            &choice.placement,
            path,
            path,
            Some(task),
            mux,
        )
    } else {
        launcher::plan(
            action.command.as_deref(),
            &choice.placement,
            path,
            action.review_base.as_deref(),
            mux,
        )
    };
    if scope.repository(&input.repo)? != repo || RepositoryIdentity::read(&repo)? != identity {
        return Err(stale());
    }
    selected_with_base(
        &repo,
        &input.id,
        &input.fingerprint,
        input.expected_base_ref.as_deref(),
    )?;
    match plan {
        LaunchPlan::Spawn(argv) => {
            launch(&argv, &repo, false)?;
        }
        LaunchPlan::HerdrApp { placement, argv } => {
            let context = crate::session::herdr_app::current_context()
                .map_err(|message| error("session_error", message))?;
            let create =
                crate::session::herdr_app::prepare_launch(&placement, &argv, &repo, context)
                    .map_err(|message| error("session_error", message))?;
            let output = launch(&create, &repo, false)?;
            crate::session::herdr_app::validate_launch_response(&output.stdout)
                .map_err(|message| error("outcome_unknown", message))?;
        }
        LaunchPlan::Backend {
            mux,
            placement,
            command,
        } => {
            let create = match mux {
                Multiplexer::Rex => {
                    let context = crate::session::backends::rex::current_context().ok();
                    crate::session::backends::rex::prepare_launch(
                        &placement,
                        &repo,
                        command.as_deref(),
                        context.as_ref(),
                    )
                }
                Multiplexer::Orca => crate::session::backends::orca::prepare_launch(
                    &placement,
                    &repo,
                    command.as_deref(),
                ),
                Multiplexer::Cmux => crate::session::backends::cmux::prepare_launch(
                    &placement,
                    &repo,
                    command.as_deref(),
                ),
                Multiplexer::Zellij => crate::session::backends::zellij::prepare_launch(
                    &placement,
                    &repo,
                    command.as_deref(),
                ),
                Multiplexer::WezTerm => crate::session::backends::wezterm::prepare_launch(
                    &placement,
                    &repo,
                    command.as_deref(),
                ),
                Multiplexer::Kitty => crate::session::backends::kitty::prepare_launch(
                    &placement,
                    &repo,
                    command.as_deref(),
                ),
                _ => Err("Unsupported multiplexer backend.".into()),
            }
            .map_err(|message| error("session_error", message))?;
            launch(&create, &repo, false)?;
        }
        // A core launch is one `hc run`, and its reply names the terminal it
        // created. Read the space again here: the token above proves it has not
        // moved since the choice was made, so this is the value to use.
        LaunchPlan::HerdrCore { dir, command, tab } => {
            let mut source = crate::session::herdr_core::source()
                .map_err(|message| error("session_error", message))?;
            if !tab {
                source.tab = None;
            }
            let argv = crate::session::herdr_core::run_argv(&dir, command.as_deref(), &source);
            match crate::session::herdr_core::launch(&argv, &repo) {
                crate::session::herdr_core::Created::Terminal(_) => {}
                crate::session::herdr_core::Created::Refused(message) => {
                    return Err(error("session_error", message));
                }
                // The create request was sent but its result is unreadable.
                // Reporting this as unknown keeps a caller from retrying into
                // a second terminal.
                crate::session::herdr_core::Created::Unknown(message) => {
                    return Err(error("outcome_unknown", message));
                }
            }
        }
        LaunchPlan::Herdr { create, command } => {
            let context_unchanged = || {
                selected_with_base(
                    &repo,
                    &input.id,
                    &input.fingerprint,
                    input.expected_base_ref.as_deref(),
                )
                .is_ok()
                    && collect(&action, &fingerprint, &input.backend, &repo).is_ok_and(|values| {
                        values.iter().any(|value| {
                            value.id == input.choice && value.token == input.context_token
                        })
                    })
            };
            let output = launch(&create, &repo, false)?;
            let tab_pane = if let Some(workspace) = &choice.workspace {
                if !scope
                    .repository(&input.repo)
                    .is_ok_and(|current| current == repo)
                    || !RepositoryIdentity::read(&repo).is_ok_and(|current| current == identity)
                {
                    return Err(error(
                        "partial_completion",
                        "Herdr created a tab but the repository changed.",
                    ));
                }
                if !context_unchanged() {
                    return Err(error(
                        "partial_completion",
                        "Herdr created a tab but the launcher context changed.",
                    ));
                }
                let pane =
                    verified_created_tab(&output.stdout, workspace, &choice.existing_terminals)?;
                // When a command will follow, the recheck right before `herdr pane run`
                // verifies both repository and launcher context without a back-to-back pass.
                if command.is_none() && !context_unchanged() {
                    return Err(error(
                        "partial_completion",
                        "Herdr created a tab but the launcher context changed.",
                    ));
                }
                Some(pane)
            } else {
                None
            };
            if let Some(command) = command {
                let output = std::str::from_utf8(&output.stdout).map_err(|_| {
                    error(
                        "partial_completion",
                        "Herdr pane was created but its response was invalid.",
                    )
                })?;
                let pane = tab_pane
                    .or_else(|| launcher::parse_herdr_pane_id(output))
                    .ok_or_else(|| {
                        error(
                            "partial_completion",
                            "Herdr pane was created but its identity was unavailable.",
                        )
                    })?;
                if pane.is_empty() || pane.starts_with('-') || pane.chars().any(char::is_whitespace)
                {
                    return Err(error(
                        "partial_completion",
                        "Herdr pane was created but its identity was invalid.",
                    ));
                }
                if !scope
                    .repository(&input.repo)
                    .is_ok_and(|current| current == repo)
                    || !RepositoryIdentity::read(&repo).is_ok_and(|current| current == identity)
                {
                    return Err(error(
                        "partial_completion",
                        "Herdr pane was created but the repository changed before the command ran.",
                    ));
                }
                if !context_unchanged() {
                    return Err(error(
                        "partial_completion",
                        "Herdr pane was created but the launcher context changed before the command ran.",
                    ));
                }
                launch(
                    &["herdr".into(), "pane".into(), "run".into(), pane, command],
                    &repo,
                    true,
                )?;
            }
        }
        LaunchPlan::Error(message) => return Err(error("invalid_request", message)),
        _ => {
            return Err(error(
                "unsupported_placement",
                "Launcher placement is not supported.",
            ));
        }
    }
    Ok(json!({"launched":true}))
}

#[cfg(all(test, unix))]
mod tests;
