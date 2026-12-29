use std::io::{self, BufRead, Read, Write};
use std::path::PathBuf;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::config::{Config, GraphConfig, SubmoduleConfig, WorktreeConfig};

mod activity;
mod changes;
mod content_worker;
mod fetch;
mod file_identity;
mod github;
mod graph;
mod launcher;
mod mutation;
#[cfg(test)]
mod mutation_tests;
mod repo_sort;
mod scope;
mod session;
mod stash;
mod status;
mod submodule;
mod tasks;
#[cfg(test)]
mod tests;
mod theme;
mod usage;
mod worktree_plan;

pub(crate) use usage::run_usage_worker;

use scope::Scope;

const PROTOCOL_VERSION: u64 = 1;
const MAX_REQUEST_BYTES: u64 = 1024 * 1024;
// Leave room below the extension host's 16 MiB line limit for framing.
const MAX_RESPONSE_BYTES: usize = 15 * 1024 * 1024;

pub(crate) fn run_content_worker(exec: bool) -> ! {
    content_worker::main(exec)
}

pub(crate) fn run_content_guard() -> ! {
    content_worker::guard()
}

#[derive(Debug)]
struct BridgeError {
    code: &'static str,
    message: String,
}

impl BridgeError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    id: u64,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Initialize {
    version: u64,
    workspace_roots: Vec<PathBuf>,
    #[serde(default)]
    workspace_root_identities: Option<Vec<String>>,
    #[serde(default)]
    workspace_root_sources: Option<Vec<PathBuf>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RepositoryRequest {
    repo: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RepositoryIdentityRequest {
    repo: PathBuf,
    expected_repo_identity: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StatusRequest {
    repo: PathBuf,
    #[serde(default = "include_worktrees_by_default")]
    include_worktrees: bool,
    #[serde(default)]
    include_external_worktrees: bool,
    #[serde(default)]
    summary_only: bool,
    #[serde(default)]
    watched_paths: Vec<PathBuf>,
}

fn include_worktrees_by_default() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CommitFilesRequest {
    repo: PathBuf,
    oid: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GraphRequest {
    repo: PathBuf,
    #[serde(default)]
    defer_stats: bool,
    #[serde(default)]
    first_parent: bool,
    #[serde(default)]
    filters: graph::FilterRequest,
    #[serde(default)]
    collapsed_segments: std::collections::BTreeSet<String>,
}

fn params<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, BridgeError> {
    serde_json::from_value(value)
        .map_err(|error| BridgeError::new("invalid_request", error.to_string()))
}

fn commit_file_json(file: crate::git::commit_files::CommitFile) -> Value {
    let mut result =
        json!({"status": file.status, "path": file.path, "is_submodule": file.is_submodule});
    if let Some(old_path) = file.old_path {
        result["old_path"] = json!(old_path);
    }
    if let Some(delta) = file.gitlink {
        let side = |value: Option<crate::git::commit_files::GitlinkSide>| {
            value.map(
                |value| json!({"kind":value.kind,"oid":value.oid.to_string(),"mode":value.mode}),
            )
        };
        result["gitlink"] = json!({"old":side(delta.old),"new":side(delta.new)});
    }
    result
}

struct BridgeOptions<'a> {
    submodules: &'a SubmoduleConfig,
    graph: &'a GraphConfig,
    worktree: &'a WorktreeConfig,
    review_base: Option<&'a str>,
    theme: &'a Config,
    monitor_stdio: bool,
}

#[cfg(unix)]
fn monitor_worker_input() -> io::Result<()> {
    use std::os::fd::{FromRawFd, OwnedFd};
    let fd = unsafe { libc::dup(libc::STDIN_FILENO) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    use std::os::fd::AsRawFd;
    if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
        return Err(io::Error::last_os_error());
    }
    std::thread::spawn(move || {
        let mut event = libc::pollfd {
            fd: fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        loop {
            let status = unsafe { libc::poll(&mut event, 1, 100) };
            if status < 0 {
                if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                break;
            }
            if event.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
                break;
            }
            if event.revents & libc::POLLIN != 0 {
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
        }
        unsafe {
            libc::kill(libc::getpid(), libc::SIGTERM);
        }
    });
    Ok(())
}

#[cfg(not(unix))]
fn monitor_worker_input() -> io::Result<()> {
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EmptyRequest {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExternalRead {
    selection: worktree_plan::external::Selection,
    method: String,
    params: Value,
}

fn process(
    scope: &mut Option<Scope>,
    snapshots: &mut changes::Snapshots,
    request: Request,
    options: &BridgeOptions<'_>,
) -> Result<Value, BridgeError> {
    if request.method == "initialize" {
        let init: Initialize = params(request.params)?;
        if init.version != PROTOCOL_VERSION {
            return Err(BridgeError::new(
                "unsupported_version",
                "unsupported bridge protocol version",
            ));
        }
        let updated =
            if init.workspace_root_identities.is_none() && init.workspace_root_sources.is_none() {
                Scope::new(init.workspace_roots)?
            } else {
                Scope::new_with_identities(
                    init.workspace_roots,
                    init.workspace_root_identities,
                    init.workspace_root_sources,
                )?
            };
        snapshots.clear();
        *scope = Some(updated);
        return Ok(
            json!({ "version": PROTOCOL_VERSION, "capabilities": { "unique_changes_snapshots": true, "deferred_graph_stats": true, "activity_tasks": true, "worktree_usage_worker": true } }),
        );
    }
    let scope = scope.as_ref().ok_or_else(|| {
        BridgeError::new(
            "not_initialized",
            "initialize the bridge before making requests",
        )
    })?;
    let sub_cfg = options.submodules;
    let graph_cfg = options.graph;
    let worktree_cfg = options.worktree;
    let review_base = options.review_base;
    match request.method.as_str() {
        "external_worktree_read" => {
            let mut input: ExternalRead = params(request.params)?;
            if !matches!(
                input.method.as_str(),
                "status"
                    | "graph"
                    | "graph_revision"
                    | "resolve_revision"
                    | "revision_refs"
                    | "compare_revisions"
                    | "repo_identity_validate"
                    | "commit_files"
                    | "stash_files"
                    | "stash_file_content"
                    | "changes_begin"
                    | "changes_next"
                    | "changes_find"
                    | "changes_search"
                    | "changes_release"
                    | "repo_blob_metadata"
                    | "repo_blob_metadata_batch"
            ) {
                return Err(BridgeError::new(
                    "invalid_request",
                    "Unsupported external worktree operation.",
                ));
            }
            let repo = input
                .params
                .get("repo")
                .and_then(Value::as_str)
                .map(PathBuf::from)
                .ok_or_else(|| {
                    BridgeError::new("invalid_request", "Missing worktree repository.")
                })?;
            let temporary = worktree_plan::external::read_scope(scope, &input.selection, &repo)?;
            if input.method == "status" {
                let object = input.params.as_object_mut().ok_or_else(|| {
                    BridgeError::new("invalid_request", "Invalid status parameters.")
                })?;
                object.insert("include_worktrees".into(), json!(false));
                object.insert("include_external_worktrees".into(), json!(false));
            }
            let include_submodules = input.method == "status";
            let result = process(
                &mut Some(temporary),
                snapshots,
                Request {
                    id: request.id,
                    method: input.method,
                    params: input.params,
                },
                options,
            );
            let mut result = match result {
                Ok(result) => result,
                Err(error) => {
                    worktree_plan::external::read_scope(scope, &input.selection, &repo)?;
                    return Err(error);
                }
            };
            if include_submodules {
                let temporary =
                    worktree_plan::external::read_scope(scope, &input.selection, &repo)?;
                let canonical = temporary.repository(&repo)?;
                match worktree_plan::external_submodules::collect(&temporary, &canonical, sub_cfg) {
                    Ok(children) => result["checkout_submodules"] = json!(children),
                    Err(error) => result["checkout_submodule_error"] = json!(error.message),
                }
            }
            worktree_plan::external::read_scope(scope, &input.selection, &repo)?;
            Ok(result)
        }
        "workspace_root_identities" => {
            let _: EmptyRequest = params(request.params)?;
            scope.identities()
        }
        "repo_identity_validate" => {
            let input: RepositoryIdentityRequest = params(request.params)?;
            let expected = &input.expected_repo_identity;
            if !crate::hash::is_sha256_hex(expected) {
                return Err(BridgeError::new(
                    "invalid_request",
                    "Invalid repository identity.",
                ));
            }
            let (repo, opened) = scope.repository_open(&input.repo)?;
            let first = changes::RepositoryIdentity::read_opened(&repo, &opened)?;
            let (current_path, current_opened) = scope.repository_open(&input.repo)?;
            let current = changes::RepositoryIdentity::read_opened(&current_path, &current_opened)?;
            Ok(
                json!({"valid": current_path == repo && first == current && current.fingerprint()? == *expected}),
            )
        }
        "theme" => {
            let _: EmptyRequest = params(request.params)?;
            theme::query(options.theme)
        }
        "ui_config" => {
            let _: EmptyRequest = params(request.params)?;
            let launcher_keys = options
                .theme
                .keybindings
                .iter()
                .filter_map(|binding| {
                    let mut chars = binding.key.chars();
                    let key = chars.next()?;
                    (chars.next().is_none() && !key.is_control()).then_some(&binding.key)
                })
                .collect::<Vec<_>>();
            Ok(
                json!({"expand_worktrees": options.theme.ui.expand_worktrees,
                "launcher_keys": launcher_keys,
                "review_configured": options.theme.review.command.as_deref().is_some_and(|command| !command.trim().is_empty()),
                "disk_usage": {
                    "auto_measure": options.theme.disk_usage.auto_measure,
                    "max_concurrent": options.theme.disk_usage.max_concurrent,
                    "invalid_key": options.theme.disk_usage.invalid_key(),
                },
                "github_enabled": options.theme.github.enabled,
                "github_inbox": options.theme.github.inbox}),
            )
        }
        "themes_list" => {
            let _: EmptyRequest = params(request.params)?;
            theme::list(options.theme)
        }
        "theme_preview" => theme::preview(options.theme, params(request.params)?),
        "changes_begin" => snapshots.begin(scope, params(request.params)?, sub_cfg),
        "changes_next" => snapshots.page(scope, params(request.params)?),
        "changes_find" => snapshots.find(scope, params(request.params)?),
        "changes_search" => snapshots.search(scope, params(request.params)?),
        "changes_release" => snapshots.release(scope, params(request.params)?),
        "repo_blob_metadata" => changes::blob::metadata(scope, params(request.params)?),
        "repo_blob_metadata_batch" => changes::blob::metadata_batch(scope, params(request.params)?),
        "file_action_preview" => {
            let input = params(request.params)?;
            mutation::file_action_preview(scope, input)
        }
        "repo_fetch_preview" => fetch::preview(scope, params(request.params)?),
        "working_symlink" => mutation::working_symlink(scope, params(request.params)?),
        "worktree_remove_preview" => {
            mutation::worktree_remove_preview(scope, params(request.params)?)
        }
        "status" => {
            let input: StatusRequest = params(request.params)?;
            let (repo, repository) = scope.repository_open(&input.repo)?;
            let mut result = status::query_opened(
                &repo,
                &repository,
                scope,
                sub_cfg,
                input
                    .include_worktrees
                    .then_some(worktree_cfg.created_tolerance_secs),
                input.summary_only,
                &input.watched_paths,
            )?;
            let external = if input.include_worktrees && input.include_external_worktrees {
                let identity = changes::RepositoryIdentity::read_opened(&repo, &repository)?;
                let anchor_identity = identity.fingerprint()?;
                if result["repo_identity"].as_str() != Some(anchor_identity.as_str()) {
                    return Err(BridgeError::new(
                        "stale_target",
                        "Repository changed while collecting worktrees",
                    ));
                }
                let mut paths = worktree_plan::external::list(
                    scope,
                    repository.gix(),
                    worktree_cfg.created_tolerance_secs,
                )?;
                // Keep a large worktree list from monopolizing the bridge on every poll.
                // Entries beyond this limit can still be inspected explicitly.
                const MAX_EXTERNAL_SUMMARIES: usize = 8;
                let mut summarized = 0usize;
                for item in &mut paths {
                    if !item["status_error"].is_null() {
                        continue;
                    }
                    if summarized >= MAX_EXTERNAL_SUMMARIES {
                        item["status_error"] = json!("Select this worktree to load its status.");
                        continue;
                    }
                    summarized += 1;
                    let summary = (|| {
                        let path = PathBuf::from(item["path"].as_str().ok_or_else(|| {
                            BridgeError::new("repository_error", "Invalid worktree path")
                        })?);
                        let worktree_identity = item["identity"]
                            .as_str()
                            .ok_or_else(|| {
                                BridgeError::new("repository_error", "Invalid worktree identity")
                            })?
                            .to_owned();
                        let selection = worktree_plan::external::Selection::new(
                            repo.clone(),
                            path.clone(),
                            anchor_identity.clone(),
                            worktree_identity,
                        );
                        let temporary =
                            worktree_plan::external::read_scope(scope, &selection, &path)?;
                        let (canonical, wt_repo) = temporary.repository_open(&path)?;
                        let mut summary = status::query_opened(
                            &canonical,
                            &wt_repo,
                            &temporary,
                            sub_cfg,
                            None,
                            true,
                            &[],
                        )?;
                        match worktree_plan::external_submodules::collect(
                            &temporary, &canonical, sub_cfg,
                        ) {
                            Ok(children) => summary["checkout_submodules"] = json!(children),
                            Err(error) => {
                                summary["checkout_submodule_error"] = json!(error.message)
                            }
                        }
                        worktree_plan::external::read_scope(scope, &selection, &path)?;
                        Ok::<_, BridgeError>(summary)
                    })();
                    match summary {
                        Ok(summary) => item["status"] = summary,
                        Err(error) => item["status_error"] = json!(error.message),
                    }
                }
                let (rechecked_path, rechecked_repo) = scope.repository_open(&repo)?;
                if rechecked_path != repo
                    || changes::RepositoryIdentity::read_opened(&repo, &rechecked_repo)? != identity
                {
                    return Err(BridgeError::new(
                        "stale_target",
                        "Repository changed while collecting worktrees",
                    ));
                }
                paths
            } else {
                Vec::new()
            };
            result["external_worktrees"] = json!(external);
            Ok(result)
        }
        "submodule_inspect" => submodule::inspect(scope, params(request.params)?, sub_cfg),
        "submodule_pointer_compare" => {
            submodule::pointer::compare(scope, params(request.params)?, sub_cfg)
        }
        "submodule_pointer_content" => {
            submodule::pointer::content(scope, params(request.params)?, sub_cfg)
        }
        "submodule_historical_content" => {
            submodule::historical::content(scope, params(request.params)?)
        }
        "submodule_pointer_validate_batch" => {
            submodule::pointer::validate_batch(scope, params(request.params)?, sub_cfg)
        }
        "submodule_chain_validate" => {
            submodule::chain::validate(scope, params(request.params)?, sub_cfg)
        }
        "submodule_pin_validate" => submodule::pin::validate(scope, params(request.params)?),
        "submodule_pin_discover" => submodule::pin::discover(scope, params(request.params)?),
        "sessions_list" => session::list(scope, params(request.params)?),
        "session_liveness" => session::liveness(scope, params(request.params)?, options.theme),
        "launchers_list" => launcher::list(scope, params(request.params)?),
        "launcher_plan" => launcher::plan(scope, params(request.params)?),
        "launcher_validate" => launcher::validate(scope, params(request.params)?),
        "launcher_choices" => launcher::mux::choices(scope, params(request.params)?),
        "worktree_plan" => worktree_plan::plan(scope, params(request.params)?, worktree_cfg),
        "external_worktree_validate" => {
            worktree_plan::external::validate(scope, params(request.params)?)
        }
        "stash_files" => stash::files(scope, params(request.params)?),
        "stash_file_content" => stash::content(scope, params(request.params)?),
        "commit_files" => {
            let input: CommitFilesRequest = params(request.params)?;
            let repo = scope.repository(&input.repo)?;
            let identity = changes::RepositoryIdentity::read(&repo)?;
            let (message, parent_oid, files) =
                crate::git::commit_files::list_commit_files_detailed(&repo, &input.oid)
                    .map_err(|error| BridgeError::new("repository_error", error.to_string()))?;
            if scope.repository(&input.repo)? != repo
                || changes::RepositoryIdentity::read(&repo)? != identity
            {
                return Err(BridgeError::new(
                    "stale_target",
                    "Repository changed while collecting commit files.",
                ));
            }
            Ok(json!({
                "message": message,
                "parent_oid": parent_oid.map(|oid| oid.to_string()),
                "repo_identity": identity.fingerprint()?,
                "files": files.into_iter().map(commit_file_json).collect::<Vec<_>>(),
            }))
        }
        "branch_review" => {
            let input: RepositoryRequest = params(request.params)?;
            let repo = scope.repository(&input.repo)?;
            let identity = changes::RepositoryIdentity::read(&repo)?;
            let (base_ref, base_oid, head_oid, files) =
                crate::git::commit_files::list_review_files(&repo, review_base)
                    .map_err(|error| BridgeError::new("repository_error", error.to_string()))?;
            if scope.repository(&input.repo)? != repo
                || changes::RepositoryIdentity::read(&repo)? != identity
            {
                return Err(BridgeError::new(
                    "stale_target",
                    "Repository changed while collecting branch review files.",
                ));
            }
            Ok(json!({
                "base_ref": base_ref, "base_oid": base_oid.to_string(), "head_oid": head_oid.to_string(),
                "repo_identity": identity.fingerprint()?,
                "files": files.into_iter().map(commit_file_json).collect::<Vec<_>>(),
            }))
        }
        "graph" => {
            let input: GraphRequest = params(request.params)?;
            let repo = scope.repository(&input.repo)?;
            let result = graph::query(
                &repo,
                scope,
                graph_cfg,
                input.first_parent,
                input.filters,
                input.collapsed_segments,
                input.defer_stats,
            )?;
            scope.repository(&repo)?;
            Ok(result)
        }
        "graph_revision" => {
            let input: RepositoryRequest = params(request.params)?;
            let repo = scope.repository(&input.repo)?;
            let result = graph::revision(&repo, scope, graph_cfg)?;
            scope.repository(&repo)?;
            Ok(result)
        }
        "resolve_revision" => graph::resolve_revision(scope, params(request.params)?),
        "revision_refs" => graph::revision_refs(scope, params(request.params)?),
        "compare_revisions" => graph::compare_revisions(scope, params(request.params)?),
        "github_list" => github::list(scope, params(request.params)?),
        "github_detail" => github::detail(scope, params(request.params)?),
        "github_inbox_list" => github::inbox_list(scope, params(request.params)?),
        "github_inbox_inspect" => github::inbox_inspect(scope, params(request.params)?),
        "tasks_list" => tasks::list(scope, params(request.params)?),
        "tasks_detail" => tasks::detail(scope, params(request.params)?),
        "sort_repositories" => repo_sort::sort(scope, params(request.params)?),
        _ => Err(BridgeError::new("invalid_request", "unknown bridge method")),
    }
}

fn process_mutation(scope: &Scope, request: Request) -> Result<Value, BridgeError> {
    match request.method.as_str() {
        "file_action" => mutation::file_action(scope, params(request.params)?),
        "repo_sync" => mutation::repo_sync(scope, params(request.params)?),
        "repo_fetch" => fetch::execute(scope, params(request.params)?),
        "session_goto" => session::goto(scope, params(request.params)?),
        "launcher_execute" => launcher::mux::execute(scope, params(request.params)?),
        "submodule_action" => submodule::actions::execute(scope, params(request.params)?),
        "worktree_create" => mutation::worktree_create(scope, params(request.params)?),
        "worktree_remove" => mutation::worktree_remove(scope, params(request.params)?),
        "worktree_prune" => mutation::worktree_prune(scope, params(request.params)?),
        "task_work_start" => tasks::work_start(scope, params(request.params)?),
        _ => Err(BridgeError::new(
            "invalid_request",
            "expected a mutation request",
        )),
    }
}

fn write_reply(
    writer: &mut impl Write,
    id: Option<u64>,
    result: Result<Value, BridgeError>,
) -> io::Result<()> {
    let reply = match result {
        Ok(value) => json!({ "id": id, "result": value }),
        Err(error) => {
            json!({ "id": id, "error": { "code": error.code, "message": error.message } })
        }
    };
    let encoded = serde_json::to_vec(&reply).map_err(io::Error::other)?;
    if encoded.len() > MAX_RESPONSE_BYTES {
        let error = json!({ "id": id, "error": {
            "code": "response_too_large",
            "message": "Gitpane response exceeds the supported size limit"
        }});
        serde_json::to_writer(&mut *writer, &error).map_err(io::Error::other)?;
    } else {
        writer.write_all(&encoded)?;
    }
    writer.write_all(b"\n")?;
    writer.flush()
}

fn serve_inner(
    reader: &mut impl BufRead,
    writer: &mut impl Write,
    options: &BridgeOptions<'_>,
    mutation_once: bool,
    liveness_worker: bool,
) -> io::Result<()> {
    let mut scope = None;
    let mut snapshots = changes::Snapshots::default();
    let mut dashboard = activity::Dashboard::default();
    loop {
        if liveness_worker && crate::session::liveness::worker_cancelled() {
            return Ok(());
        }
        let mut line = Vec::new();
        let count = (&mut *reader)
            .take(MAX_REQUEST_BYTES + 1)
            .read_until(b'\n', &mut line)?;
        if count == 0 {
            return Ok(());
        }
        if line.len() as u64 > MAX_REQUEST_BYTES {
            write_reply(
                writer,
                None,
                Err(BridgeError::new(
                    "request_too_large",
                    "request exceeds the size limit",
                )),
            )?;
            return Ok(());
        }
        match serde_json::from_slice::<Request>(&line) {
            Ok(request) => {
                let id = request.id;
                let liveness_request = liveness_worker
                    && matches!(
                        request.method.as_str(),
                        "session_liveness" | "launcher_choices"
                    );
                let liveness_initialization = liveness_worker && request.method == "initialize";
                if liveness_worker
                    && !matches!(
                        request.method.as_str(),
                        "initialize" | "session_liveness" | "launcher_choices"
                    )
                {
                    write_reply(
                        writer,
                        Some(id),
                        Err(BridgeError::new(
                            "invalid_request",
                            "liveness worker only accepts session liveness or launcher choice requests",
                        )),
                    )?;
                    continue;
                }
                if mutation_once && let Some(scope) = scope.as_ref() {
                    let result = if request.method == "theme_save" {
                        params(request.params).and_then(|input| theme::save(options.theme, input))
                    } else {
                        process_mutation(scope, request)
                    };
                    write_reply(writer, Some(id), result)?;
                    return Ok(());
                }
                if mutation_once && request.method != "initialize" {
                    write_reply(
                        writer,
                        Some(id),
                        Err(BridgeError::new(
                            "not_initialized",
                            "initialize the bridge before making requests",
                        )),
                    )?;
                    return Ok(());
                }
                if liveness_worker
                    && request.method == "launcher_choices"
                    && options.monitor_stdio
                    && let Err(error) = monitor_worker_input()
                {
                    write_reply(
                        writer,
                        Some(id),
                        Err(BridgeError::new(
                            "session_error",
                            format!("Cannot monitor launcher worker: {error}"),
                        )),
                    )?;
                    return Ok(());
                }
                let mut result = match (scope.as_ref(), request.method.as_str()) {
                    (Some(roots), "tasks_poll") => {
                        params(request.params).and_then(|input| dashboard.poll(roots, input))
                    }
                    (Some(roots), "activity_snapshot") => {
                        params(request.params).and_then(|input| dashboard.snapshot(roots, input))
                    }
                    (Some(roots), "activity_wait") => {
                        params(request.params).and_then(|input| dashboard.wait(roots, input))
                    }
                    _ => {
                        if request.method == "initialize" {
                            dashboard = activity::Dashboard::default();
                        }
                        process(&mut scope, &mut snapshots, request, options)
                    }
                };
                if liveness_initialization && let Ok(value) = &mut result {
                    value["capabilities"] =
                        json!({"liveness_worker": true, "launcher_choices_worker": true});
                }
                let failed = result.is_err();
                write_reply(writer, Some(id), result)?;
                if liveness_request {
                    return Ok(());
                }
                if mutation_once && failed {
                    return Ok(());
                }
            }
            Err(error) => {
                write_reply(
                    writer,
                    None,
                    Err(BridgeError::new("invalid_request", error.to_string())),
                )?;
                if mutation_once {
                    return Ok(());
                }
            }
        }
    }
}

#[cfg(test)]
fn serve(
    reader: &mut impl BufRead,
    writer: &mut impl Write,
    sub_cfg: &SubmoduleConfig,
    graph_cfg: &GraphConfig,
    worktree_cfg: &WorktreeConfig,
    review_base: Option<&str>,
    mutation_once: bool,
) -> io::Result<()> {
    serve_inner(
        reader,
        writer,
        &BridgeOptions {
            submodules: sub_cfg,
            graph: graph_cfg,
            worktree: worktree_cfg,
            review_base,
            theme: &Config::default(),
            monitor_stdio: false,
        },
        mutation_once,
        false,
    )
}

pub(crate) fn run(
    config: &Config,
    mutation_once: bool,
    liveness_worker: bool,
) -> color_eyre::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    serve_inner(
        &mut stdin.lock(),
        &mut stdout.lock(),
        &BridgeOptions {
            submodules: &config.submodules,
            graph: &config.graph,
            worktree: &config.worktree,
            review_base: config.review.base.as_deref(),
            theme: config,
            monitor_stdio: true,
        },
        mutation_once,
        liveness_worker,
    )?;
    Ok(())
}
