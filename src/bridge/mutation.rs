use std::io::Read;
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::git::{file_ops, process, worktree_ops};

use super::{
    BridgeError,
    changes::{DirectoryIdentity, RepositoryIdentity},
    file_identity,
    scope::Scope,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FileAction {
    repo: PathBuf,
    path: PathBuf,
    operation: String,
    #[serde(default)]
    expected_token: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RepoSync {
    repo: PathBuf,
    operation: String,
    expected_branch: Option<String>,
    expected_head: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CreateWorktree {
    repo: PathBuf,
    branch: String,
    path: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RemoveWorktree {
    repo: PathBuf,
    path: PathBuf,
    #[serde(default)]
    expected_repo_identity: Option<String>,
    #[serde(default)]
    expected_worktree_identity: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PreviewWorktree {
    repo: PathBuf,
    path: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PruneWorktree {
    repo: PathBuf,
    path: PathBuf,
    expected_repo_identity: String,
}

fn repo_error(error: impl std::fmt::Display) -> BridgeError {
    BridgeError::new("repository_error", error.to_string())
}

fn run(repo: &Path, args: &[String]) -> Result<Value, BridgeError> {
    let output = process::run_git_op_capturing(repo, args).map_err(|error| {
        let code = if error.kind() == std::io::ErrorKind::NotFound {
            "git_error"
        } else {
            "outcome_unknown"
        };
        BridgeError::new(
            code,
            format!("Git operation could not be completed: {error}"),
        )
    })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail: String = stderr.trim().chars().take(2048).collect();
        return Err(BridgeError::new(
            "git_error",
            format!("Git operation failed ({}): {detail}", output.status),
        ));
    }
    Ok(json!({}))
}

fn relative_path(path: &Path) -> Result<(), BridgeError> {
    let bytes = path.as_os_str().as_encoded_bytes();
    let ends_in_separator = bytes
        .last()
        .is_some_and(|byte| *byte == b'/' || (cfg!(windows) && *byte == b'\\'));
    if bytes.is_empty()
        || ends_in_separator
        || path
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err(BridgeError::new(
            "invalid_request",
            "file path must be a nonempty relative path without traversal",
        ));
    }
    Ok(())
}

pub(super) fn verify_sync_head(
    repo_path: &Path,
    expected_branch: Option<&str>,
    expected_head: &str,
) -> Result<String, BridgeError> {
    let repo = crate::git::open_gix(repo_path).map_err(repo_error)?;
    let head = crate::git::head::read_head_gix(&repo).map_err(repo_error)?;
    let (branch, oid) = match head {
        crate::git::head::GixHead::Unborn { .. } => {
            return Err(BridgeError::new(
                "stale_target",
                "Cannot sync a repository without a HEAD commit",
            ));
        }
        crate::git::head::GixHead::Detached { oid } => (None, oid),
        crate::git::head::GixHead::Attached { ref_name, oid } => {
            let short = ref_name.strip_prefix(b"refs/heads/").unwrap_or(&ref_name);
            let name = std::str::from_utf8(short)
                .map_err(|_| repo_error("HEAD branch name is not valid UTF-8"))?
                .to_owned();
            (Some(name), oid)
        }
    };
    if branch.as_deref() != expected_branch || oid.to_string() != expected_head {
        return Err(BridgeError::new(
            "stale_target",
            "Branch or HEAD changed; refresh before syncing",
        ));
    }
    Ok(branch.unwrap_or_else(|| "HEAD".to_owned()))
}

pub(super) fn repo_sync(scope: &Scope, input: RepoSync) -> Result<Value, BridgeError> {
    let repo_path = scope.repository(&input.repo)?;
    let branch = verify_sync_head(
        &repo_path,
        input.expected_branch.as_deref(),
        &input.expected_head,
    )?;
    let (push, action): (bool, &[&str]) = match input.operation.as_str() {
        "push" => (true, &["push"]),
        "pull" => (false, &["pull", "--no-recurse-submodules"]),
        "pull_rebase" => (false, &["pull", "--rebase", "--no-recurse-submodules"]),
        _ => {
            return Err(BridgeError::new(
                "invalid_request",
                "unknown repository sync action",
            ));
        }
    };
    let mut args: Vec<String> = [
        "-c",
        "submodule.recurse=false",
        "-c",
        "fetch.recurseSubmodules=false",
        "-c",
        "push.recurseSubmodules=no",
    ]
    .into_iter()
    .chain(action.iter().copied())
    .map(str::to_owned)
    .collect();
    args = crate::git::sync_arguments(&repo_path, &branch, push, args);
    scope.repository(&repo_path)?;
    verify_sync_head(
        &repo_path,
        input.expected_branch.as_deref(),
        &input.expected_head,
    )?;
    run(&repo_path, &args)
}

pub(super) fn validate_file_path(
    scope: &Scope,
    repo: &Path,
    path: &Path,
) -> Result<(), BridgeError> {
    relative_path(path)?;
    let full = repo.join(path);
    let parent = full
        .parent()
        .ok_or_else(|| BridgeError::new("invalid_request", "file path has no parent"))?;
    if !scope.allows_missing(parent)? {
        return Err(BridgeError::new(
            "outside_workspace",
            "file path is outside the workspace",
        ));
    }
    // Git operates on the leaf entry itself, including symlinks. Only the
    // directory chain may be resolved: following the leaf would reject valid
    // links to external or missing targets.
    let mut current = parent;
    loop {
        match current.canonicalize() {
            Ok(canonical) if canonical.starts_with(repo) => return Ok(()),
            Ok(_) => {
                return Err(BridgeError::new(
                    "outside_workspace",
                    "file path resolves outside the repository",
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                current = current.parent().ok_or_else(|| repo_error(error))?;
            }
            Err(error) => return Err(repo_error(error)),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WorkingSymlink {
    repo: PathBuf,
    path: PathBuf,
}

pub(super) fn working_symlink(scope: &Scope, input: WorkingSymlink) -> Result<Value, BridgeError> {
    use crate::git::head::FileStatusFlags;
    let repo_path = scope.repository(&input.repo)?;
    validate_file_path(scope, &repo_path, &input.path)?;
    let repo = crate::git::open_gix(&repo_path).map_err(repo_error)?;
    let status = crate::git::head::status_file_gix(&repo, &input.path).map_err(repo_error)?;
    let working = FileStatusFlags::WT_NEW
        | FileStatusFlags::WT_MODIFIED
        | FileStatusFlags::WT_TYPECHANGE
        | FileStatusFlags::WT_RENAMED;
    if (status & working) == FileStatusFlags::CURRENT {
        return Err(BridgeError::new(
            "stale_target",
            "The symlink change is no longer available.",
        ));
    }
    let target = file_identity::link_target(&repo_path.join(&input.path))?;
    if scope.repository(&input.repo)? != repo_path
        || crate::git::head::status_file_gix(&repo, &input.path).map_err(repo_error)? != status
    {
        return Err(BridgeError::new(
            "stale_target",
            "The symlink change is no longer available.",
        ));
    }
    validate_file_path(scope, &repo_path, &input.path)?;
    Ok(json!({ "target": target }))
}

fn prepare_file_action(
    scope: &Scope,
    input: &FileAction,
) -> Result<(PathBuf, file_ops::FileOperation), BridgeError> {
    use crate::git::head::FileStatusFlags;
    let repo_path = scope.repository(&input.repo)?;
    validate_file_path(scope, &repo_path, &input.path)?;
    scope.validate_submodules(&repo_path)?;
    let repo = crate::git::open_gix(&repo_path).map_err(repo_error)?;
    for submodule in crate::git::status::submodule_registrations(&repo).map_err(repo_error)? {
        let sub = submodule.path.as_path();
        if input.path.starts_with(sub) || sub.starts_with(&input.path) {
            return Err(BridgeError::new(
                "invalid_request",
                "file actions are unavailable for submodules",
            ));
        }
    }
    let status = crate::git::head::status_file_gix(&repo, &input.path).map_err(repo_error)?;
    let staged_mask = FileStatusFlags::INDEX_NEW
        | FileStatusFlags::INDEX_MODIFIED
        | FileStatusFlags::INDEX_DELETED
        | FileStatusFlags::INDEX_RENAMED
        | FileStatusFlags::INDEX_TYPECHANGE;
    let unstaged_mask = FileStatusFlags::WT_NEW
        | FileStatusFlags::WT_MODIFIED
        | FileStatusFlags::WT_DELETED
        | FileStatusFlags::WT_TYPECHANGE
        | FileStatusFlags::WT_RENAMED
        | FileStatusFlags::CONFLICTED;
    let staged = (status & staged_mask) != FileStatusFlags::CURRENT;
    let unstaged = (status & unstaged_mask) != FileStatusFlags::CURRENT;
    let operation = match input.operation.as_str() {
        "stage" if unstaged => file_ops::FileOperation::Stage,
        "unstage" if staged => file_ops::FileOperation::Unstage,
        "discard" if staged || (unstaged && !status.is_wt_new()) => {
            file_ops::FileOperation::Discard
        }
        "delete_untracked" if status.is_wt_new() && !staged => {
            file_ops::FileOperation::DeleteUntracked
        }
        "stage" | "unstage" | "discard" | "delete_untracked" => {
            return Err(BridgeError::new(
                "invalid_request",
                "file status changed; refresh before applying this action",
            ));
        }
        _ => return Err(BridgeError::new("invalid_request", "unknown file action")),
    };
    Ok((repo_path, operation))
}

pub(super) fn file_action_preview(scope: &Scope, input: FileAction) -> Result<Value, BridgeError> {
    if input.expected_token.is_some() {
        return Err(BridgeError::new(
            "invalid_request",
            "preview does not accept an identity token",
        ));
    }
    let (repo_path, operation) = prepare_file_action(scope, &input)?;
    if !matches!(
        operation,
        file_ops::FileOperation::Discard | file_ops::FileOperation::DeleteUntracked
    ) {
        return Err(BridgeError::new(
            "invalid_request",
            "only destructive file actions require confirmation",
        ));
    }
    let token = file_identity::token(&repo_path, &input.path, operation, |path| {
        validate_file_path(scope, &repo_path, path)
    })?;
    scope.repository(&repo_path)?;
    Ok(json!({ "token": token }))
}

pub(super) fn file_action(scope: &Scope, input: FileAction) -> Result<Value, BridgeError> {
    let (repo_path, operation) = prepare_file_action(scope, &input)?;
    scope.repository(&repo_path)?;
    let args = if matches!(
        operation,
        file_ops::FileOperation::Discard | file_ops::FileOperation::DeleteUntracked
    ) {
        let expected = input
            .expected_token
            .as_deref()
            .filter(|token| token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .ok_or_else(|| {
                BridgeError::new(
                    "invalid_request",
                    "destructive file action requires confirmation",
                )
            })?;
        let (actual, args) = file_identity::plan(&repo_path, &input.path, operation, |path| {
            validate_file_path(scope, &repo_path, path)
        })?;
        if actual != expected {
            return Err(BridgeError::new(
                "file_changed",
                "File or index changed; review the change before discarding",
            ));
        }
        args
    } else {
        if input.expected_token.is_some() {
            return Err(BridgeError::new(
                "invalid_request",
                "identity token is only valid for destructive actions",
            ));
        }
        let args = file_ops::arguments(&repo_path, &input.path, operation).map_err(repo_error)?;
        for path in args.iter().skip_while(|arg| *arg != "--").skip(1) {
            validate_file_path(scope, &repo_path, Path::new(path))?;
        }
        args
    };
    run(&repo_path, &args)
}

fn absolute_path(path: &Path) -> Result<(), BridgeError> {
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir | Component::CurDir))
    {
        return Err(BridgeError::new(
            "invalid_request",
            "worktree path must be absolute without traversal",
        ));
    }
    Ok(())
}

pub(super) fn validate_worktree_branch(branch: &str) -> Result<(), BridgeError> {
    let full = format!("refs/heads/{branch}");
    if branch.is_empty()
        || branch == "HEAD"
        || branch.starts_with('-')
        || gix::validate::reference::name(full.as_bytes().into()).is_err()
    {
        return Err(BridgeError::new("invalid_request", "invalid branch name"));
    }
    Ok(())
}

pub(super) fn validate_worktree_destination(
    scope: &Scope,
    path: &Path,
) -> Result<PathBuf, BridgeError> {
    absolute_path(path)?;
    match path.symlink_metadata() {
        Ok(_) => {
            return Err(BridgeError::new(
                "invalid_request",
                "worktree destination already exists",
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(repo_error(error)),
    }
    let parent = path
        .parent()
        .ok_or_else(|| BridgeError::new("invalid_request", "worktree destination has no parent"))?;
    let canonical_parent = parent.canonicalize().map_err(repo_error)?;
    if !canonical_parent.is_dir() || !scope.allows(&canonical_parent) {
        return Err(BridgeError::new(
            "outside_workspace",
            "worktree destination is outside the workspace",
        ));
    }
    let name = path
        .file_name()
        .ok_or_else(|| BridgeError::new("invalid_request", "worktree destination has no name"))?;
    Ok(canonical_parent.join(name))
}

pub(super) fn worktree_create(scope: &Scope, input: CreateWorktree) -> Result<Value, BridgeError> {
    let repo = scope.repository(&input.repo)?;
    absolute_path(&input.path)?;
    validate_worktree_branch(&input.branch)?;
    let target = validate_worktree_destination(scope, &input.path)?;
    scope.repository(&repo)?;
    let mut args = vec!["-c".to_owned(), "submodule.recurse=false".to_owned()];
    args.extend(worktree_ops::create_arguments(&input.branch, &target));
    run(&repo, &args)
}

#[derive(PartialEq, Eq)]
struct WorktreeSelection {
    repo: PathBuf,
    target: PathBuf,
    common_dir: PathBuf,
    repo_identity: RepositoryIdentity,
    worktree_identity: RepositoryIdentity,
}

fn registered_worktree(repo: &gix::Repository, target: &Path) -> Result<bool, BridgeError> {
    let worktrees = repo.worktrees().map_err(repo_error)?;
    for worktree in worktrees {
        let raw_id = worktree.id().map_err(repo_error)?;
        if std::str::from_utf8(raw_id.as_ref()).is_err() {
            return Err(repo_error("worktree name is not valid UTF-8"));
        }
        let wt_path = worktree.base().map_err(repo_error)?;
        if wt_path.canonicalize().is_ok_and(|path| path == target) {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn is_registered_linked_worktree(
    repo: &gix::Repository,
    path: &Path,
) -> Result<bool, BridgeError> {
    if repo.git_dir() == repo.common_dir() {
        return Ok(false);
    }
    if !registered_worktree(repo, path)? {
        return Err(stale_worktree());
    }
    Ok(true)
}

fn stale_worktree() -> BridgeError {
    BridgeError::new(
        "stale_target",
        "Worktree changed; refresh before removing it.",
    )
}

fn worktree_selection(
    scope: &Scope,
    repo: &Path,
    path: &Path,
    expected: Option<(&str, &str)>,
) -> Result<WorktreeSelection, BridgeError> {
    let repo_path = scope.repository(repo)?;
    absolute_path(path)?;
    let target = scope.repository(path)?;
    scope.validate_worktree_removal(&target)?;
    let repo_identity = RepositoryIdentity::read(&repo_path)?;
    let worktree_identity = RepositoryIdentity::read(&target)?;
    if let Some((expected_repo, expected_worktree)) = expected
        && (repo_identity.fingerprint()? != expected_repo
            || worktree_identity.fingerprint()? != expected_worktree)
    {
        return Err(stale_worktree());
    }
    if !repo_identity.same_common(&worktree_identity) {
        return Err(if expected.is_some() {
            stale_worktree()
        } else {
            BridgeError::new(
                "invalid_request",
                "Worktree does not share this repository's Git directory.",
            )
        });
    }
    let repo = crate::git::open_gix(&repo_path).map_err(repo_error)?;
    let common_dir = repo.common_dir().canonicalize().map_err(repo_error)?;
    let is_linked = repo.git_dir() != repo.common_dir();
    if target == repo_path && (!is_linked || common_dir.starts_with(&target)) {
        return Err(BridgeError::new(
            "invalid_request",
            "cannot remove this repository as a linked worktree",
        ));
    }
    if !registered_worktree(&repo, &target)? {
        return Err(if expected.is_some() {
            stale_worktree()
        } else {
            BridgeError::new(
                "invalid_request",
                "worktree is not registered with this repository",
            )
        });
    }
    Ok(WorktreeSelection {
        repo: repo_path,
        target,
        common_dir,
        repo_identity,
        worktree_identity,
    })
}

fn valid_identity(value: &str) -> bool {
    crate::hash::is_sha256_hex(value)
}

pub(super) fn worktree_remove_preview(
    scope: &Scope,
    input: PreviewWorktree,
) -> Result<Value, BridgeError> {
    let initial = worktree_selection(scope, &input.repo, &input.path, None)?;
    let current = worktree_selection(scope, &input.repo, &input.path, None)?;
    if initial != current {
        return Err(stale_worktree());
    }
    Ok(json!({
        "repo_identity": initial.repo_identity.fingerprint()?,
        "worktree_identity": initial.worktree_identity.fingerprint()?,
        "self_removal": initial.repo == initial.target,
    }))
}

pub(super) fn worktree_remove(scope: &Scope, input: RemoveWorktree) -> Result<Value, BridgeError> {
    let expected = match (
        &input.expected_repo_identity,
        &input.expected_worktree_identity,
    ) {
        (None, None) => None,
        (Some(repo), Some(worktree)) if valid_identity(repo) && valid_identity(worktree) => {
            Some((repo.as_str(), worktree.as_str()))
        }
        _ => {
            return Err(BridgeError::new(
                "invalid_request",
                "Both valid worktree identity tokens are required.",
            ));
        }
    };
    let initial = worktree_selection(scope, &input.repo, &input.path, expected)?;
    if initial.repo == initial.target && expected.is_none() {
        return Err(BridgeError::new(
            "invalid_request",
            "Worktree identity tokens are required for self-removal.",
        ));
    }
    let current = worktree_selection(scope, &input.repo, &input.path, expected)?;
    if initial != current {
        return Err(stale_worktree());
    }
    if current.repo == current.target {
        let common_path = crate::repo_id::boundary_path(&current.common_dir);
        let common = common_path
            .to_str()
            .ok_or_else(|| repo_error("Git common directory path is not valid UTF-8"))?;
        let mut args = vec![format!("--git-dir={common}")];
        args.extend(worktree_ops::remove_arguments(&current.target));
        run(&current.common_dir, &args)
    } else {
        run(
            &current.repo,
            &worktree_ops::remove_arguments(&current.target),
        )
    }
}

fn verified_prunable_worktree(
    repository: &gix::Repository,
    target: &Path,
) -> Result<String, BridgeError> {
    let target_normalized: PathBuf = crate::repo_id::boundary_path(target).components().collect();
    match target_normalized.symlink_metadata() {
        Ok(_) => {
            return Err(BridgeError::new(
                "stale_target",
                "Worktree path still exists and cannot be pruned.",
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(repo_error(error)),
    }
    let expected_common = DirectoryIdentity::read(repository.common_dir())?;
    let worktrees_dir = repository.common_dir().join("worktrees");
    let worktrees_meta = std::fs::symlink_metadata(&worktrees_dir).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            BridgeError::new(
                "stale_target",
                "Worktree registration is no longer present. Refresh and try again.",
            )
        } else {
            repo_error(error)
        }
    })?;
    if !worktrees_meta.file_type().is_dir() {
        return Err(BridgeError::new(
            "invalid_request",
            "Worktree metadata directory must not be a symlink.",
        ));
    }
    let worktrees = repository.worktrees().map_err(repo_error)?;
    let mut matched_non_prunable = false;
    for worktree in worktrees {
        let raw_id = worktree.id().map_err(repo_error)?;
        let name = std::str::from_utf8(raw_id.as_ref())
            .map_err(|_| repo_error("worktree name is not valid UTF-8"))?;
        if !matches!(
            Path::new(name).components().collect::<Vec<_>>().as_slice(),
            [Component::Normal(_)]
        ) {
            continue;
        }
        let wt_base = worktree.base().map_err(repo_error)?;
        let registered: PathBuf = crate::repo_id::boundary_path(&wt_base)
            .components()
            .collect();
        if registered != target_normalized {
            continue;
        }
        if !worktree.is_prunable() {
            matched_non_prunable = true;
            continue;
        }
        let entry_dir = worktrees_dir.join(name);
        let entry_meta = std::fs::symlink_metadata(&entry_dir).map_err(repo_error)?;
        if !entry_meta.file_type().is_dir() {
            return Err(BridgeError::new(
                "invalid_request",
                "Worktree registration directory must not be a symlink.",
            ));
        }
        let commondir_file = entry_dir.join("commondir");
        let commondir_meta = std::fs::symlink_metadata(&commondir_file).map_err(repo_error)?;
        if !commondir_meta.file_type().is_file() {
            return Err(BridgeError::new(
                "invalid_request",
                "Worktree commondir metadata must be a regular file.",
            ));
        }
        let mut raw = String::new();
        std::fs::File::open(&commondir_file)
            .map_err(repo_error)?
            .take(4097)
            .read_to_string(&mut raw)
            .map_err(repo_error)?;
        if raw.len() > 4096 {
            return Err(BridgeError::new(
                "invalid_request",
                "Worktree commondir metadata exceeds the supported size.",
            ));
        }
        let trimmed = raw.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() || trimmed.contains('\0') {
            return Err(BridgeError::new(
                "invalid_request",
                "Worktree commondir metadata is invalid.",
            ));
        }
        let resolved_common = DirectoryIdentity::read(&entry_dir.join(trimmed))?;
        if resolved_common != expected_common {
            return Err(BridgeError::new(
                "outside_workspace",
                "Worktree registration points outside this repository's Git directory.",
            ));
        }
        return Ok(name.to_owned());
    }
    if matched_non_prunable {
        return Err(BridgeError::new(
            "invalid_request",
            "Worktree is locked or still valid and cannot be pruned.",
        ));
    }
    Err(BridgeError::new(
        "stale_target",
        "Worktree registration is no longer present. Refresh and try again.",
    ))
}

pub(super) fn worktree_prune(scope: &Scope, input: PruneWorktree) -> Result<Value, BridgeError> {
    if !valid_identity(&input.expected_repo_identity) {
        return Err(BridgeError::new(
            "invalid_request",
            "A valid repository identity token is required.",
        ));
    }
    absolute_path(&input.path)?;
    let (repo_path, repo) = scope.repository_open(&input.repo)?;
    let identity = RepositoryIdentity::read_opened(&repo_path, &repo)?;
    if identity.fingerprint()? != input.expected_repo_identity {
        return Err(stale_worktree());
    }
    let first_name = verified_prunable_worktree(repo.gix(), &input.path)?;
    let (rechecked_path, rechecked_repo) = scope.repository_open(&input.repo)?;
    if rechecked_path != repo_path
        || RepositoryIdentity::read_opened(&rechecked_path, &rechecked_repo)? != identity
    {
        return Err(stale_worktree());
    }
    let second_name = verified_prunable_worktree(rechecked_repo.gix(), &input.path)?;
    if second_name != first_name {
        return Err(stale_worktree());
    }
    let prunable = rechecked_repo
        .gix()
        .worktrees()
        .map_err(repo_error)?
        .into_iter()
        .find(|wt| wt.id().ok().is_some_and(|id| id == second_name.as_bytes()))
        .is_some_and(|wt| wt.is_prunable());
    if !prunable {
        return Err(stale_worktree());
    }
    crate::git::worktree_ops::prune_admin_dir(rechecked_repo.common_dir(), &second_name)
        .map_err(repo_error)?;
    Ok(json!({}))
}
