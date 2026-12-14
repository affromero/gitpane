use crate::bridge::BridgeError;
use crate::git::ObjectId;

pub(super) const MAX_CONTENT: usize = 1024 * 1024;

/// Read an object from this repository without selecting a repository by path.
pub(super) fn read_text(repo: &gix::Repository, oid: ObjectId) -> Result<String, BridgeError> {
    let error = |error: gix::Error| BridgeError::new("repository_error", error.to_string());
    let invalid = |message| BridgeError::new("invalid_request", message);
    let gix_oid = oid.to_gix();
    let header = repo.find_header(gix_oid).map_err(error)?;
    if header.kind() != gix::object::Kind::Blob {
        return Err(BridgeError::new(
            "repository_error",
            "Pointer side is not a blob.",
        ));
    }
    if header.size() > MAX_CONTENT as u64 {
        return Err(invalid("Pointer side exceeds the 1 MiB text limit."));
    }
    let blob = repo.find_blob(gix_oid).map_err(error)?;
    if blob.data.len() > MAX_CONTENT {
        return Err(invalid("Pointer side exceeds the 1 MiB text limit."));
    }
    let bytes = blob.data.as_slice();
    if bytes.contains(&0) {
        return Err(invalid("Binary pointer sides cannot be opened as text."));
    }
    std::str::from_utf8(bytes)
        .map_err(|_| invalid("Pointer side is not UTF-8 text."))
        .map(str::to_owned)
}
