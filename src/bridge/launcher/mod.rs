use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{BridgeError, Scope};
use crate::config::Config;
use crate::session::env::Multiplexer;
use crate::session::launcher::{self, LaunchPlan};

pub(super) mod mux;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ListRequest {
    repo: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ActionRequest {
    repo: PathBuf,
    id: String,
    fingerprint: String,
    #[serde(default)]
    expected_base_ref: Option<String>,
}

#[derive(Serialize)]
struct Action {
    id: String,
    label: String,
    kind: &'static str,
    key: Option<String>,
    command: Option<String>,
    placement: String,
    review_base: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    task: Option<(String, String)>,
}

impl Action {
    fn task_fields(&self) -> Option<(&str, &str)> {
        self.task
            .as_ref()
            .map(|(id, title)| (id.as_str(), title.as_str()))
    }

    fn fingerprint(&self) -> String {
        let data = serde_json::to_vec(self).expect("launcher action is serializable");
        crate::hash::hex(Sha256::digest(data).as_ref())
    }

    fn summary(&self) -> Value {
        json!({ "id": self.id, "label": self.label, "kind": self.kind, "key": self.key, "fingerprint": self.fingerprint() })
    }
}

fn actions(config: &Config) -> Vec<Action> {
    let mut result = vec![Action {
        id: "open".into(),
        label: "Gitpane Open".into(),
        kind: "open",
        key: None,
        command: config.open.command.clone(),
        placement: config.open.placement.clone(),
        review_base: None,
        task: None,
    }];
    if config
        .review
        .command
        .as_deref()
        .is_some_and(|command| !command.trim().is_empty())
    {
        result.push(Action {
            id: "review".into(),
            label: "Gitpane Review".into(),
            kind: "review",
            key: None,
            command: config.review.command.clone(),
            placement: config.review.placement.clone(),
            review_base: config.review.base.clone(),
            task: None,
        });
    }
    result.extend(
        config
            .keybindings
            .iter()
            .enumerate()
            .map(|(index, binding)| Action {
                id: format!("key:{index}"),
                label: binding
                    .desc
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| format!("{}: {}", binding.key, binding.command)),
                kind: "keybinding",
                key: Some(binding.key.clone()),
                command: Some(binding.command.clone()),
                placement: binding.placement.clone(),
                review_base: None,
                task: None,
            }),
    );
    result
}

fn load() -> Result<Config, BridgeError> {
    Config::load_read_only().map_err(|error| BridgeError::new("config_error", error.to_string()))
}

// Launch planning runs in separate short-lived processes. Bind the configured
// action to the verified checkout identity and the exact provider metadata.
fn task_action(config: &Config, repo: &Path, task: (&str, &str)) -> Result<Action, BridgeError> {
    let identity = super::changes::RepositoryIdentity::read(repo)?.fingerprint()?;
    Ok(Action {
        id: format!("task:{}", json!([task.0, task.1, identity])),
        label: format!("Task {}", task.0),
        kind: "task",
        key: None,
        review_base: None,
        command: config
            .tasks
            .launch_command
            .clone()
            .or_else(|| config.open.command.clone()),
        placement: config
            .tasks
            .launch_placement
            .clone()
            .unwrap_or_else(|| config.open.placement.clone()),
        task: Some((task.0.to_owned(), task.1.to_owned())),
    })
}

pub(super) fn task_summary(
    config: &Config,
    repo: &Path,
    task: (&str, &str),
) -> Result<Value, BridgeError> {
    Ok(task_action(config, repo, task)?.summary())
}

fn selected(
    config: &Config,
    repo: &Path,
    id: &str,
    fingerprint: &str,
) -> Result<Action, BridgeError> {
    let action = if let Some(raw) = id.strip_prefix("task:") {
        let (key, title, _): (String, String, String) = serde_json::from_str(raw)
            .map_err(|_| BridgeError::new("invalid_request", "Invalid task launcher"))?;
        let action = task_action(config, repo, (&key, &title))?;
        (config.tasks.enabled && action.id == id).then_some(action)
    } else {
        actions(config).into_iter().find(|action| action.id == id)
    }
    .ok_or_else(|| {
        BridgeError::new(
            "stale_launcher",
            "The configured launcher no longer exists.",
        )
    })?;
    if fingerprint != action.fingerprint() {
        return Err(BridgeError::new(
            "stale_launcher",
            "The configured launcher changed. Select it again.",
        ));
    }
    Ok(action)
}

fn review_base(action: &Action, repo: &Path) -> Result<Option<String>, BridgeError> {
    if action.kind != "review" {
        if !action
            .command
            .as_deref()
            .is_some_and(|command| command.contains("{base}"))
        {
            return Ok(None);
        }
        return Err(BridgeError::new(
            "invalid_request",
            "A review base is not available for this launcher.",
        ));
    }
    crate::git::commit_files::resolve_review_base_at_path(repo, action.review_base.as_deref())
        .map_err(|error| BridgeError::new("git_error", error.to_string()))?
        .map(Some)
        .ok_or_else(|| {
            BridgeError::new(
                "invalid_request",
                "No review base resolved; set [review] base in config",
            )
        })
}

fn selected_with_base(
    repo: &Path,
    id: &str,
    fingerprint: &str,
    expected: Option<&str>,
) -> Result<Action, BridgeError> {
    let mut action = selected(&load()?, repo, id, fingerprint)?;
    let base = review_base(&action, repo)?;
    if base.as_deref() != expected {
        return Err(BridgeError::new(
            "stale_launcher",
            "The review base changed. Select the launcher again.",
        ));
    }
    action.review_base = base;
    Ok(action)
}

fn make_plan(action: &Action, repo: &Path) -> Result<Value, BridgeError> {
    let base = review_base(action, repo)?;
    let mut plan = make_plan_with_base(action, repo, base.as_deref())?;
    if action.kind == "review" {
        plan["base_ref"] = json!(base);
    }
    Ok(plan)
}

fn make_plan_with_base(
    action: &Action,
    repo: &Path,
    base: Option<&str>,
) -> Result<Value, BridgeError> {
    let path = repo.to_str().ok_or_else(|| {
        BridgeError::new("invalid_request", "Repository path is not valid UTF-8.")
    })?;
    let command = action
        .command
        .as_deref()
        .filter(|value| !value.trim().is_empty());
    let fingerprint = action.fingerprint();
    if let Some(task) = action.task_fields()
        && let Some(template) = command
        && action.placement.trim() != "ask"
    {
        let placement = action.placement.trim();
        if placement == "command"
            && template
                .split_whitespace()
                .next()
                .is_some_and(|exe| exe.contains("{task_"))
        {
            return Err(BridgeError::new(
                "invalid_request",
                "Task fields cannot choose the launcher executable",
            ));
        }
        return match launcher::plan_for_task(
            Some(template),
            placement,
            path,
            path,
            Some(task),
            Multiplexer::Tmux,
        ) {
            LaunchPlan::Spawn(argv) if placement == "command" => {
                Ok(json!({"kind":"argv","argv":argv,"fingerprint":fingerprint}))
            }
            LaunchPlan::Spawn(_) => Ok(json!({"kind":"multiplexer","fingerprint":fingerprint})),
            LaunchPlan::Inline(script) if cfg!(unix) => Ok(json!({"kind":"shell","script":script,
                "env":{"GITPANE_LAUNCH_PATH":path,"GITPANE_LAUNCH_BASE":""},"fingerprint":fingerprint})),
            LaunchPlan::Error(message) => Err(BridgeError::new("invalid_request", message)),
            _ => Err(BridgeError::new(
                "unsupported_placement",
                "Unsupported task placement",
            )),
        };
    }
    match action.placement.trim() {
        "command" if command.is_none() => {
            Ok(json!({ "kind": "terminal", "fingerprint": fingerprint }))
        }
        "command" => {
            let command = command.expect("command was checked");
            match launcher::plan(Some(command), "command", path, base, Multiplexer::None) {
                LaunchPlan::Spawn(argv) if !argv.is_empty() => {
                    Ok(json!({ "kind": "argv", "argv": argv, "fingerprint": fingerprint }))
                }
                LaunchPlan::Error(message) => Err(BridgeError::new("invalid_request", message)),
                _ => Err(BridgeError::new(
                    "invalid_request",
                    "The configured launcher cannot be opened in VS Code.",
                )),
            }
        }
        "inline" if command.is_some() => {
            if !cfg!(unix) {
                return Err(BridgeError::new(
                    "unsupported_placement",
                    "Inline shell launchers are not supported on this platform.",
                ));
            }
            let script =
                launcher::integrated_shell_script(command.expect("command was checked"), base)
                    .map_err(|message| BridgeError::new("invalid_request", message))?;
            Ok(
                json!({ "kind": "shell", "script": script, "env": { "GITPANE_LAUNCH_PATH": path, "GITPANE_LAUNCH_BASE": base.unwrap_or("") }, "fingerprint": fingerprint }),
            )
        }
        "ask" => Ok(json!({ "kind": "ask", "fingerprint": fingerprint })),
        placement if launcher::is_multiplexer_placement(placement) => {
            match launcher::plan(command, placement, path, base, Multiplexer::Tmux) {
                LaunchPlan::Spawn(_) => {
                    Ok(json!({ "kind": "multiplexer", "fingerprint": fingerprint }))
                }
                LaunchPlan::Error(message) => Err(BridgeError::new("invalid_request", message)),
                _ => Err(BridgeError::new(
                    "unsupported_placement",
                    "The configured launcher placement is not supported.",
                )),
            }
        }
        placement => Err(BridgeError::new(
            "unsupported_placement",
            format!("Launcher placement '{placement}' is not supported in VS Code."),
        )),
    }
}

pub(super) fn list(scope: &Scope, input: ListRequest) -> Result<Value, BridgeError> {
    let repo = scope.repository(&input.repo)?;
    let config = load()?;
    scope.repository(&repo)?;
    Ok(json!({ "actions": actions(&config).iter().map(Action::summary).collect::<Vec<_>>() }))
}

pub(super) fn plan(scope: &Scope, input: ActionRequest) -> Result<Value, BridgeError> {
    let repo = scope.repository(&input.repo)?;
    let identity = super::changes::RepositoryIdentity::read(&repo)?;
    let action = selected(&load()?, &repo, &input.id, &input.fingerprint)?;
    let mut plan = make_plan(&action, &repo)?;
    if scope.repository(&repo)? != repo
        || super::changes::RepositoryIdentity::read(&repo)? != identity
    {
        return Err(BridgeError::new(
            "stale_target",
            "Repository changed; choose the launcher again.",
        ));
    }
    plan["repo_identity"] = json!(identity.fingerprint()?);
    Ok(plan)
}

pub(super) fn validate(scope: &Scope, input: ActionRequest) -> Result<Value, BridgeError> {
    let repo = scope.repository(&input.repo)?;
    let action = selected_with_base(
        &repo,
        &input.id,
        &input.fingerprint,
        input.expected_base_ref.as_deref(),
    )?;
    scope.repository(&repo)?;
    Ok(json!({ "valid": true, "base_ref": action.review_base }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_launch_preserves_fields_and_rejects_retargeted_actions() {
        let dir = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        for path in [dir.path(), other.path()] {
            crate::git::test_fixture::TestRepo::init(path);
        }
        let mut config = Config::default();
        config.open.command = Some("editor {task_id} {task_title}".into());
        config.open.placement = "command".into();
        let title = "Don't expand $(printf bad) or {path}";
        let action = task_action(&config, dir.path(), ("T-1", title)).unwrap();
        let plan = make_plan(&action, dir.path()).unwrap();
        assert_eq!(plan["argv"], json!(["editor", "T-1", title]));
        assert_eq!(
            selected(&config, other.path(), &action.id, &action.fingerprint())
                .err()
                .unwrap()
                .code,
            "stale_launcher"
        );
        config.tasks.launch_command = Some("printf '%s' {task_title}".into());
        config.tasks.launch_placement = Some("inline".into());
        assert_eq!(
            selected(&config, dir.path(), &action.id, &action.fingerprint())
                .err()
                .unwrap()
                .code,
            "stale_launcher"
        );
        #[cfg(unix)]
        {
            let action = task_action(&config, dir.path(), ("T-1", title)).unwrap();
            let plan = make_plan(&action, dir.path()).unwrap();
            let output = std::process::Command::new("sh")
                .arg("-c")
                .arg(plan["script"].as_str().unwrap())
                .current_dir(dir.path())
                .output()
                .unwrap();
            assert!(output.status.success());
            assert_eq!(output.stdout, title.as_bytes());
        }
    }

    #[test]
    fn review_launchers_preserve_raw_configured_bases_and_quote_shell_data() {
        let directory = tempfile::tempdir().unwrap();
        crate::git::test_fixture::TestRepo::init(directory.path());
        let mut config = Config::default();
        config.review.command = Some("reviewer {base} {path}".into());
        config.review.placement = "command".into();
        for base in ["", "missing-ref", "topic $(touch unsafe); 'quoted'"] {
            config.review.base = Some(base.into());
            let action = actions(&config).remove(1);
            let plan = make_plan(&action, directory.path()).unwrap();
            assert_eq!(plan["base_ref"], base);
            assert_eq!(
                plan["argv"],
                json!(["reviewer", base, directory.path().to_str().unwrap()])
            );
        }
        config.review.base = None;
        assert_eq!(
            make_plan(&actions(&config).remove(1), directory.path())
                .unwrap_err()
                .code,
            "invalid_request"
        );
        config.review.command = Some("reviewer {path}".into());
        assert_eq!(
            make_plan(&actions(&config).remove(1), directory.path())
                .unwrap_err()
                .code,
            "invalid_request"
        );
        let non_repo = tempfile::tempdir().unwrap();
        config.review.base = Some("origin/main".into());
        assert_eq!(
            make_plan(&actions(&config).remove(1), non_repo.path())
                .unwrap_err()
                .code,
            "git_error"
        );
        #[cfg(unix)]
        {
            config.review.base = Some("topic $(touch unsafe); 'quoted'".into());
            config.review.command = Some("printf '%s\\n' {base} {path}".into());
            config.review.placement = "inline".into();
            let plan = make_plan(&actions(&config).remove(1), directory.path()).unwrap();
            let output = std::process::Command::new("sh")
                .args(["-c", plan["script"].as_str().unwrap()])
                .env(
                    "GITPANE_LAUNCH_BASE",
                    plan["env"]["GITPANE_LAUNCH_BASE"].as_str().unwrap(),
                )
                .env(
                    "GITPANE_LAUNCH_PATH",
                    plan["env"]["GITPANE_LAUNCH_PATH"].as_str().unwrap(),
                )
                .current_dir(directory.path())
                .output()
                .unwrap();
            assert!(output.status.success());
            assert_eq!(
                String::from_utf8(output.stdout).unwrap(),
                format!(
                    "{}\n{}\n",
                    config.review.base.unwrap(),
                    directory.path().display()
                )
            );
            assert!(!directory.path().join("unsafe").exists());
        }
    }

    #[test]
    fn configured_launchers_keep_paths_as_data_and_reject_changes() {
        let mut config = Config::default();
        config.open.command = Some("editor {path}".into());
        let action = actions(&config).remove(0);
        let fingerprint = action.fingerprint();
        let repo = Path::new("/workspace/name $(touch bad)");
        let plan = make_plan(&action, repo).unwrap();
        assert_eq!(
            plan["argv"],
            json!(["editor", "/workspace/name $(touch bad)"])
        );
        config.open.command = Some("other {path}".into());
        assert_eq!(
            selected(&config, Path::new("."), "open", &fingerprint)
                .err()
                .unwrap()
                .code,
            "stale_launcher"
        );
        config.open.command = Some("printf '%s' {path}".into());
        config.open.placement = "inline".into();
        let action = actions(&config).remove(0);
        if cfg!(unix) {
            let plan = make_plan(&action, repo).unwrap();
            assert!(!plan["script"].as_str().unwrap().contains("$(touch bad)"));
            assert_eq!(plan["env"]["GITPANE_LAUNCH_PATH"], repo.to_str().unwrap());
        }
        config.open.placement = "new-window".into();
        assert_eq!(
            make_plan(&actions(&config).remove(0), repo).unwrap()["kind"],
            "multiplexer"
        );
    }
}
