use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};

use super::{head_filemode, registered_link, valid_submodule_path};
use crate::bridge::{BridgeError, scope::Scope};

#[cfg(test)]
mod tests;

const MAX_LINKS: usize = 32;

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::bridge) struct Request {
    root: PathBuf,
    chain: Vec<Link>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Link {
    path: PathBuf,
    parent_identity: String,
    child_identity: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::bridge) struct DiscoverRequest {
    repo: PathBuf,
    path: PathBuf,
    expected_parent_identity: String,
}

fn valid_identity(value: &str) -> bool {
    crate::hash::is_sha256_hex(value)
}

fn stale() -> BridgeError {
    BridgeError::new(
        "stale_target",
        "Pinned submodule registration or repository changed; pin it again.",
    )
}

fn has_gitlink(parent: &Path, path: &Path) -> Result<bool, BridgeError> {
    let repo = crate::git::open_gix(parent)
        .map_err(|error| BridgeError::new("repository_error", error.to_string()))?;
    if head_filemode(&repo, path)?.is_some_and(|mode| mode & 0o170000 == 0o160000) {
        return Ok(true);
    }
    let index = crate::git::open_index_or_empty(&repo)
        .map_err(|error| BridgeError::new("repository_error", error.to_string()))?;
    let key = super::path_bytes(path);
    Ok([
        gix::index::entry::Stage::Unconflicted,
        gix::index::entry::Stage::Base,
        gix::index::entry::Stage::Ours,
        gix::index::entry::Stage::Theirs,
    ]
    .into_iter()
    .any(|stage| {
        index
            .entry_by_path_and_stage(key.as_slice().into(), stage)
            .is_some_and(|entry| entry.mode == gix::index::entry::Mode::COMMIT)
    }))
}

/// List initialized, registered children with identities suitable for a pin chain.
pub(in crate::bridge) fn list(scope: &Scope, repo: &Path) -> Result<Value, BridgeError> {
    let root = scope.repository(repo)?;
    scope.validate_modules_file(&root)?;
    let parent = crate::git::open_gix(&root)
        .map_err(|error| BridgeError::new("repository_error", error.to_string()))?;
    let modules = crate::git::status::submodule_registrations(&parent)
        .map_err(|error| BridgeError::new("repository_error", error.to_string()))?;
    let mut children = Vec::new();
    for module in &modules {
        let path = module.path.as_path();
        if !valid_submodule_path(path) || !has_gitlink(&root, path)? {
            continue;
        }
        super::require_pin_path(&root, path)?;
        match root.join(path).join(".git").symlink_metadata() {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(BridgeError::new("repository_error", error.to_string())),
        }
        let link = registered_link(scope, &root, path, true)?;
        children.push(json!({
            "path": path,
            "repo": link.child,
            "parent_identity": link.parent_identity.fingerprint()?,
            "child_identity": link.child_identity.fingerprint()?,
        }));
    }
    Ok(json!({ "submodules": children }))
}

pub(in crate::bridge) fn discover(
    scope: &Scope,
    input: DiscoverRequest,
) -> Result<Value, BridgeError> {
    if !input.repo.is_absolute()
        || !valid_submodule_path(&input.path)
        || !valid_identity(&input.expected_parent_identity)
    {
        return Err(BridgeError::new(
            "invalid_request",
            "Invalid submodule discovery request.",
        ));
    }
    let read = || {
        let link = registered_link(scope, &input.repo, &input.path, true)?;
        if link.parent_identity.fingerprint()? != input.expected_parent_identity
            || !has_gitlink(&link.parent_path, &input.path)?
        {
            return Err(stale());
        }
        Ok((link.child, link.child_identity.fingerprint()?))
    };
    let initial = read()?;
    if read()? != initial {
        return Err(stale());
    }
    Ok(
        json!({"repo": initial.0, "parent_identity": input.expected_parent_identity,
        "child_identity": initial.1}),
    )
}

fn walk(scope: &Scope, root: &Path, chain: &[Link]) -> Result<Vec<PathBuf>, BridgeError> {
    let root = scope.repository(root)?;
    let mut seen = HashSet::from([root.clone()]);
    let mut repos = vec![root];
    for link in chain {
        let parent = repos.last().expect("root is present");
        let current = registered_link(scope, parent, &link.path, true).map_err(|error| {
            if error.code == "invalid_request" {
                stale()
            } else {
                error
            }
        })?;
        if !has_gitlink(parent, &link.path)? {
            return Err(stale());
        }
        if current.parent_path != *parent
            || current.parent_identity.fingerprint()? != link.parent_identity
            || current.child_identity.fingerprint()? != link.child_identity
        {
            return Err(stale());
        }
        if !seen.insert(current.child.clone()) {
            return Err(BridgeError::new(
                "invalid_request",
                "Pinned submodule chain contains a cycle.",
            ));
        }
        repos.push(current.child);
    }
    Ok(repos)
}

pub(in crate::bridge) fn validate(scope: &Scope, input: Request) -> Result<Value, BridgeError> {
    if !input.root.is_absolute() || input.chain.is_empty() {
        return Err(BridgeError::new(
            "invalid_request",
            "A workspace repository and nonempty submodule chain are required.",
        ));
    }
    if input.chain.len() > MAX_LINKS {
        return Err(BridgeError::new(
            "chain_too_large",
            "Submodule chain exceeds 32 links.",
        ));
    }
    if input.chain.iter().any(|link| {
        !valid_submodule_path(&link.path)
            || !valid_identity(&link.parent_identity)
            || !valid_identity(&link.child_identity)
    }) {
        return Err(BridgeError::new(
            "invalid_request",
            "Invalid pinned submodule chain link.",
        ));
    }
    let initial = walk(scope, &input.root, &input.chain)?;
    let current = walk(scope, &input.root, &input.chain)?;
    if initial != current {
        return Err(stale());
    }
    Ok(json!({"repos": current}))
}
