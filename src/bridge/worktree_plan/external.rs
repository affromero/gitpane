use std::io::Read;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::super::{
    BridgeError,
    changes::{DirectoryIdentity, RepositoryIdentity},
    scope::Scope,
    status::created_value,
};
use crate::worktree_details::created::CreationFacts;

fn head_label(path: &Path) -> Option<String> {
    if !std::fs::symlink_metadata(path).ok()?.file_type().is_file() {
        return None;
    }
    let mut contents = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(4097)
        .read_to_string(&mut contents)
        .ok()?;
    if contents.len() > 4096 {
        return None;
    }
    let head = contents.trim_end_matches(['\r', '\n']);
    if let Some(branch) = head.strip_prefix("ref: refs/heads/") {
        let full = format!("refs/heads/{branch}");
        return gix::validate::reference::name(full.as_bytes().into())
            .is_ok()
            .then(|| branch.to_owned());
    }
    if (head.len() == 40 || head.len() == 64) && head.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Some(head[..8].to_owned());
    }
    None
}

struct Registration {
    path: PathBuf,
    /// Set for linked worktrees. The main checkout was never "added".
    admin_dir: Option<PathBuf>,
    branch: Option<String>,
    prunable: bool,
}

fn registrations(
    repo: &gix::Repository,
    include_head: bool,
) -> Result<Vec<Registration>, BridgeError> {
    let error = |error: gix::Error| BridgeError::new("repository_error", error.to_string());
    let mut paths = Vec::new();
    let worktrees = repo.worktrees().map_err(error)?;
    for worktree in worktrees {
        let raw_id = worktree.id().map_err(error)?;
        let name = std::str::from_utf8(raw_id.as_ref()).map_err(|_| {
            BridgeError::new("repository_error", "Worktree name is not valid UTF-8")
        })?;
        let branch = if include_head {
            let name_path = Path::new(name);
            if matches!(
                name_path.components().collect::<Vec<_>>().as_slice(),
                [Component::Normal(_)]
            ) {
                head_label(&repo.common_dir().join("worktrees").join(name).join("HEAD"))
            } else {
                None
            }
        } else {
            None
        };
        let prunable = worktree.is_prunable();
        let wt_base = worktree.base().map_err(error)?;
        paths.push(Registration {
            path: wt_base.components().collect(),
            admin_dir: Some(worktree.git_dir().to_path_buf()),
            branch,
            prunable,
        });
    }
    // A linked worktree can be the workspace anchor. Git's worktree list
    // excludes the main checkout, whose path is recorded by the common repo.
    let common = crate::git::open_gix(repo.common_dir()).map_err(error)?;
    if let Some(path) = common.workdir() {
        paths.push(Registration {
            path: path.components().collect(),
            admin_dir: None,
            branch: if include_head {
                head_label(&repo.common_dir().join("HEAD"))
            } else {
                None
            },
            prunable: false,
        });
    }
    Ok(paths)
}

fn has_registration(repo: &gix::Repository, target: &Path) -> Result<bool, BridgeError> {
    let error = |error: gix::Error| BridgeError::new("repository_error", error.to_string());
    let worktrees = repo.worktrees().map_err(error)?;
    for worktree in worktrees {
        let raw_id = worktree.id().map_err(error)?;
        if std::str::from_utf8(raw_id.as_ref()).is_err() {
            return Err(BridgeError::new(
                "repository_error",
                "Worktree name is not valid UTF-8",
            ));
        }
        let registered: PathBuf = worktree.base().map_err(error)?.components().collect();
        if registered == target {
            return Ok(true);
        }
    }
    let common = crate::git::open_gix(repo.common_dir()).map_err(error)?;
    if let Some(path) = common.workdir() {
        let registered: PathBuf = path.components().collect();
        if registered == target {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(in crate::bridge) fn list(
    scope: &Scope,
    repo: &gix::Repository,
    created_tolerance_secs: u64,
) -> Result<Vec<Value>, BridgeError> {
    let mut result = Vec::new();
    for Registration {
        path,
        admin_dir,
        branch,
        prunable,
    } in registrations(repo, true)?
    {
        if !path.is_absolute() {
            continue;
        }
        let path_text = path.to_str().ok_or_else(|| {
            BridgeError::new("repository_error", "Worktree path is not valid UTF-8")
        })?;
        // Entry level, so missing and unsummarized worktrees keep it too.
        let created = admin_dir.map(|admin| {
            created_value(&CreationFacts::read(&admin, &path), created_tolerance_secs)
        });
        let push = |result: &mut Vec<Value>, mut entry: Value| {
            if let Some(created) = &created {
                entry["created"] = created.clone();
            }
            result.push(entry);
        };
        let canonical = match path.canonicalize() {
            Ok(canonical) => canonical,
            Err(error) => {
                if scope.allows_missing(&path).unwrap_or(false) {
                    continue;
                }
                let missing = matches!(
                    path.symlink_metadata(),
                    Err(meta_error) if meta_error.kind() == std::io::ErrorKind::NotFound
                );
                let mut entry = json!({
                    "path": path_text,
                    "identity": null,
                    "branch": branch,
                    "status_error": format!("Worktree is unavailable: {error}"),
                });
                if prunable && missing {
                    entry["prunable"] = json!(true);
                }
                push(&mut result, entry);
                continue;
            }
        };
        if scope.allows_canonical(&canonical) {
            continue;
        }
        match DirectoryIdentity::read(&canonical).and_then(|identity| identity.fingerprint()) {
            Ok(identity) => {
                let entry = json!({ "path": path_text, "identity": identity, "branch": branch });
                push(&mut result, entry);
            }
            Err(error) => push(
                &mut result,
                json!({ "path": path_text, "identity": null, "branch": branch,
                "status_error": format!("Worktree is unavailable: {}", error.message) }),
            ),
        }
    }
    Ok(result)
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::bridge) struct Selection {
    repo: PathBuf,
    path: PathBuf,
    expected_repo_identity: String,
    expected_worktree_identity: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    chain: Vec<Value>,
}

impl Selection {
    pub(in crate::bridge) fn new(
        repo: PathBuf,
        path: PathBuf,
        expected_repo_identity: String,
        expected_worktree_identity: String,
    ) -> Self {
        Self {
            repo,
            path,
            expected_repo_identity,
            expected_worktree_identity,
            chain: Vec::new(),
        }
    }
}

pub(in crate::bridge) fn read_scope(
    workspace: &Scope,
    selection: &Selection,
    requested_repo: &Path,
) -> Result<Scope, BridgeError> {
    let value = validate(workspace, selection.clone())?;
    let path = value["path"]
        .as_str()
        .ok_or_else(|| BridgeError::new("repository_error", "Invalid validated worktree path."))?;
    let canonical = Path::new(path).canonicalize().map_err(|_| {
        BridgeError::new("stale_target", "Worktree changed. Refresh and try again.")
    })?;
    let temporary = Scope::new(vec![canonical.clone()])?;
    let target = if selection.chain.is_empty() {
        canonical
    } else {
        let request =
            serde_json::from_value(json!({ "root": canonical, "chain": selection.chain }))
                .map_err(|error| BridgeError::new("invalid_request", error.to_string()))?;
        let proof = super::super::submodule::pin::validate(&temporary, request)?;
        proof["repos"]
            .as_array()
            .and_then(|repos| repos.last())
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .ok_or_else(|| BridgeError::new("repository_error", "Invalid submodule proof."))?
    };
    if requested_repo.canonicalize().ok().as_ref() != Some(&target) {
        return Err(BridgeError::new(
            "outside_workspace",
            "Request does not identify the selected worktree.",
        ));
    }
    Ok(temporary)
}

pub(in crate::bridge) fn validate(scope: &Scope, input: Selection) -> Result<Value, BridgeError> {
    let (repo, repository) = scope.repository_open(&input.repo)?;
    let identity = RepositoryIdentity::read_opened(&repo, &repository)?;
    let stale = || BridgeError::new("stale_target", "Worktree changed. Refresh and try again.");
    if identity.fingerprint()? != input.expected_repo_identity || !input.path.is_absolute() {
        return Err(stale());
    }
    if !has_registration(repository.gix(), &input.path)? {
        return Err(stale());
    }
    let target = input.path.canonicalize().map_err(|_| stale())?;
    if scope.allows_canonical(&target) {
        return Err(stale());
    }
    let worktree_identity = DirectoryIdentity::read(&target)?;
    if worktree_identity.fingerprint()? != input.expected_worktree_identity {
        return Err(stale());
    }
    let target_repo = crate::git::RepoHandle::open(&target).map_err(|_| stale())?;
    if target_repo
        .workdir()
        .and_then(|path: &Path| path.canonicalize().ok())
        .as_ref()
        != Some(&target)
    {
        return Err(stale());
    }
    let target_identity = RepositoryIdentity::read_opened(&target, &target_repo)?;
    let (rechecked_repo_path, rechecked_repo) = scope.repository_open(&input.repo)?;
    if !identity.same_common(&target_identity)
        || rechecked_repo_path != repo
        || RepositoryIdentity::read_opened(&repo, &rechecked_repo)? != identity
        || !has_registration(rechecked_repo.gix(), &input.path)?
        || input.path.canonicalize().ok().as_ref() != Some(&target)
        || DirectoryIdentity::read(&target)? != worktree_identity
        || RepositoryIdentity::read(&target)? != target_identity
    {
        return Err(stale());
    }
    Ok(
        json!({ "path": crate::repo_id::boundary_path(&target).to_str().ok_or_else(|| BridgeError::new("repository_error", "Worktree path is not valid UTF-8"))? }),
    )
}

#[cfg(test)]
mod tests {
    use super::{Selection, head_label, list, validate};
    use crate::bridge::{changes::RepositoryIdentity, scope::Scope};
    use crate::git::test_fixture::TestRepo;
    use std::path::Path;

    #[test]
    fn head_labels_include_branches_and_detached_commits() {
        let temp = tempfile::tempdir().unwrap();
        let head = temp.path().join("HEAD");
        std::fs::write(&head, "ref: refs/heads/wt/model-backends\n").unwrap();
        assert_eq!(head_label(&head).as_deref(), Some("wt/model-backends"));
        std::fs::write(&head, "0123456789abcdef0123456789abcdef01234567\n").unwrap();
        assert_eq!(head_label(&head).as_deref(), Some("01234567"));
        std::fs::write(&head, "ref: refs/heads/invalid branch\n").unwrap();
        assert_eq!(head_label(&head), None);
        std::fs::write(&head, "a".repeat(4097)).unwrap();
        assert_eq!(head_label(&head), None);
    }

    #[test]
    fn external_worktrees_are_listed_and_revalidated_without_widening_scope() {
        if !crate::git::git_test_available() {
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let main = temp.path().join("main");
        std::fs::create_dir(&main).unwrap();
        let main = main.canonicalize().unwrap();
        let repo = TestRepo::init(&main);
        let tree_id = repo.write_tree(&[]);
        repo.commit_tree(Some("HEAD"), "initial", tree_id, &[]);
        let sibling = temp.path().join("sibling");
        let output = crate::git::process::git_command(&main)
            .args(["worktree", "add", "-b", "topic"])
            .arg(crate::repo_id::boundary_path(&sibling).as_ref())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let sibling = sibling.canonicalize().unwrap();
        let scope = Scope::new(vec![main.clone()]).unwrap();
        let gix_repo = crate::git::open_gix(&main).unwrap();
        let listed = list(&scope, &gix_repo, 60).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0]["branch"], "topic");
        let registered = Path::new(listed[0]["path"].as_str().unwrap());
        assert_eq!(registered.canonicalize().unwrap(), sibling);
        let target_identity = listed[0]["identity"].as_str().unwrap().to_owned();
        let identity = RepositoryIdentity::read(&main)
            .unwrap()
            .fingerprint()
            .unwrap();
        let selection = |path: &Path, identity: &str| Selection {
            repo: main.clone(),
            path: path.to_path_buf(),
            expected_repo_identity: identity.into(),
            expected_worktree_identity: target_identity.clone(),
            chain: Vec::new(),
        };
        assert_eq!(
            validate(&scope, selection(registered, &identity)).unwrap()["path"],
            crate::repo_id::boundary_path(&sibling).to_str().unwrap()
        );
        assert_eq!(
            scope.repository(&sibling).unwrap_err().code,
            "outside_workspace"
        );
        assert_eq!(
            validate(&scope, selection(registered, &"0".repeat(64)))
                .unwrap_err()
                .code,
            "stale_target"
        );
        assert_eq!(
            validate(&scope, selection(temp.path(), &identity))
                .unwrap_err()
                .code,
            "stale_target"
        );
        let linked_scope = Scope::new(vec![sibling.clone()]).unwrap();
        let linked = crate::git::open_gix(&sibling).unwrap();
        let listed_main = list(&linked_scope, &linked, 60).unwrap();
        assert_eq!(
            listed_main[0]["branch"],
            repo.head_branch().unwrap().as_str()
        );
        assert_eq!(
            Path::new(listed_main[0]["path"].as_str().unwrap())
                .canonicalize()
                .unwrap(),
            main
        );
        let saved = temp.path().join("saved-sibling");
        std::fs::rename(&sibling, &saved).unwrap();
        let unavailable = list(&scope, &gix_repo, 60).unwrap();
        assert_eq!(unavailable.len(), 1);
        assert!(unavailable[0]["identity"].is_null());
        assert_eq!(unavailable[0]["prunable"], true);
        assert!(
            unavailable[0]["status_error"]
                .as_str()
                .unwrap()
                .contains("unavailable")
        );
        // Locked missing worktrees remain unavailable but must not be marked prunable.
        let lock_file = repo.common_dir().join("worktrees/sibling/locked");
        std::fs::write(&lock_file, "keep\n").unwrap();
        let locked = list(&scope, &gix_repo, 60).unwrap();
        assert_eq!(locked.len(), 1);
        assert!(locked[0]["identity"].is_null());
        assert!(locked[0].get("prunable").is_none());
        std::fs::remove_file(&lock_file).unwrap();
        #[cfg(unix)]
        {
            // A dangling symlink at the worktree path must not be marked prunable.
            std::os::unix::fs::symlink(temp.path().join("missing-target"), &sibling).unwrap();
            let dangling = list(&scope, &gix_repo, 60).unwrap();
            assert_eq!(dangling.len(), 1);
            assert!(dangling[0]["identity"].is_null());
            assert!(dangling[0].get("prunable").is_none());
            std::fs::remove_file(&sibling).unwrap();
        }
        std::fs::create_dir(&sibling).unwrap();
        assert_eq!(
            validate(&scope, selection(registered, &identity))
                .unwrap_err()
                .code,
            "stale_target"
        );
        std::fs::remove_dir(&sibling).unwrap();
        std::fs::rename(&saved, &sibling).unwrap();
        let output = crate::git::process::git_command(&main)
            .args(["worktree", "remove"])
            .arg(crate::repo_id::boundary_path(&sibling).as_ref())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            validate(&scope, selection(registered, &identity))
                .unwrap_err()
                .code,
            "stale_target"
        );
    }
}
