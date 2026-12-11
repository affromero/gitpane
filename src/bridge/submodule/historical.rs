use std::path::PathBuf;
use std::str::FromStr;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::bridge::{BridgeError, changes::RepositoryIdentity, scope::Scope};
use crate::git::ObjectId;

use super::valid_submodule_path;

#[cfg(test)]
mod tests;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::bridge) struct ContentRequest {
    repo: PathBuf,
    expected_repo_identity: String,
    commit_oid: String,
    path: PathBuf,
    expected_oid: String,
    expected_mode: i32,
}

fn invalid(message: &str) -> BridgeError {
    BridgeError::new("invalid_request", message)
}

fn stale() -> BridgeError {
    BridgeError::new(
        "stale_target",
        "Historical submodule content changed; refresh and try again.",
    )
}

fn full_oid(value: &str) -> Result<ObjectId, BridgeError> {
    if !crate::hash::is_lower_oid_hex(value) {
        return Err(invalid("A full Git object ID is required."));
    }
    ObjectId::from_str(value).map_err(|_| invalid("Invalid Git object ID."))
}

pub(in crate::bridge) fn content(
    scope: &Scope,
    request: ContentRequest,
) -> Result<Value, BridgeError> {
    if !crate::hash::is_sha256_hex(&request.expected_repo_identity)
        || !valid_submodule_path(&request.path)
        || !matches!(
            request.expected_mode,
            0o100644 | 0o100664 | 0o100755 | 0o120000
        )
    {
        return Err(invalid("Invalid historical submodule content request."));
    }
    let commit_oid = full_oid(&request.commit_oid)?;
    let expected_oid = full_oid(&request.expected_oid)?;
    let repo_path = scope.repository(&request.repo)?;
    scope.validate_submodules(&repo_path)?;
    let identity = RepositoryIdentity::read(&repo_path)?;
    if identity.fingerprint()? != request.expected_repo_identity {
        return Err(stale());
    }
    let repo = crate::git::open_gix(&repo_path)
        .map_err(|error| BridgeError::new("repository_error", error.to_string()))?;
    let commit = repo.find_commit(commit_oid.to_gix()).map_err(|_| stale())?;
    let tree = commit
        .tree()
        .map_err(|error| BridgeError::new("repository_error", error.to_string()))?;
    let entry = tree
        .lookup_entry_by_path(&request.path)
        .map_err(|_| stale())?
        .ok_or_else(stale)?;
    if ObjectId::from(entry.oid().to_owned()) != expected_oid
        || i32::from(entry.mode().value()) != request.expected_mode
    {
        return Err(stale());
    }
    let error = |error: gix::Error| BridgeError::new("repository_error", error.to_string());
    let header = repo.find_header(expected_oid.to_gix()).map_err(error)?;
    if header.kind() != gix::object::Kind::Blob {
        return Err(BridgeError::new(
            "repository_error",
            "Historical content is not a blob.",
        ));
    }
    scope.validate_submodules(&repo_path)?;
    if scope.repository(&request.repo)? != repo_path
        || RepositoryIdentity::read(&repo_path)? != identity
    {
        return Err(stale());
    }
    Ok(json!({"size": header.size()}))
}
