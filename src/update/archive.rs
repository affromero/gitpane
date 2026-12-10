use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Component, Path};

use flate2::read::GzDecoder;
use tar::{Archive, EntryType};
use zip::ZipArchive;

use super::{ArchiveKind, UpdateError};

pub(crate) const MAX_BINARY_BYTES: u64 = 200 * 1024 * 1024;
const MAX_DECOMPRESSED_TAR_BYTES: u64 = MAX_BINARY_BYTES + 1024 * 1024;
const MAX_ARCHIVE_ENTRIES: usize = 64;

/// Extract the exact top-level `binary_name` file from a `.tar.gz` or `.zip`
/// release archive into `dest`.
pub(crate) fn extract_binary<R: Read + Seek>(
    mut archive: R,
    kind: ArchiveKind,
    binary_name: &str,
    dest: &mut File,
) -> Result<u64, UpdateError> {
    archive
        .seek(SeekFrom::Start(0))
        .map_err(|err| UpdateError::Archive(format!("failed rewinding archive: {err}")))?;

    match kind {
        ArchiveKind::TarGz => extract_tar_gz(archive, binary_name, dest),
        ArchiveKind::Zip => extract_zip(archive, binary_name, dest),
    }
}

fn extract_tar_gz<R: Read>(
    archive: R,
    binary_name: &str,
    dest: &mut File,
) -> Result<u64, UpdateError> {
    let decoder = GzDecoder::new(archive);
    let bounded = decoder.take(MAX_DECOMPRESSED_TAR_BYTES + 1);
    let mut tar = Archive::new(bounded);
    let entries = tar
        .entries()
        .map_err(|err| UpdateError::Archive(format!("invalid tar.gz header: {err}")))?;

    let mut extracted_size: Option<u64> = None;
    let mut entry_count = 0usize;

    for entry_result in entries {
        entry_count += 1;
        if entry_count > MAX_ARCHIVE_ENTRIES {
            return Err(UpdateError::Archive(format!(
                "archive contains more than {MAX_ARCHIVE_ENTRIES} entries"
            )));
        }

        let entry = entry_result
            .map_err(|err| UpdateError::Archive(format!("corrupt tar entry: {err}")))?;
        let entry_path = entry
            .path()
            .map_err(|err| UpdateError::Archive(format!("invalid entry path: {err}")))?;

        let Some(single_name) = single_normal_entry_name(&entry_path) else {
            return Err(UpdateError::Archive(format!(
                "refusing unsafe archive entry path `{}`",
                entry_path.display()
            )));
        };

        if single_name != binary_name {
            continue;
        }

        if entry.header().entry_type() != EntryType::Regular {
            return Err(UpdateError::Archive(format!(
                "archive entry `{binary_name}` is not a regular file"
            )));
        }

        if extracted_size.is_some() {
            return Err(UpdateError::Archive(format!(
                "archive contains duplicate `{binary_name}` entries"
            )));
        }

        let written = copy_bounded(entry, dest, binary_name)?;
        extracted_size = Some(written);
    }

    extracted_size
        .ok_or_else(|| UpdateError::Archive(format!("archive does not contain `{binary_name}`")))
}

fn extract_zip<R: Read + Seek>(
    archive: R,
    binary_name: &str,
    dest: &mut File,
) -> Result<u64, UpdateError> {
    let mut zip = ZipArchive::new(archive)
        .map_err(|err| UpdateError::Archive(format!("invalid zip archive: {err}")))?;
    zip.validate_header_consistency().map_err(|err| {
        UpdateError::Archive(format!("zip archive failed header validation: {err}"))
    })?;

    if zip.len() > MAX_ARCHIVE_ENTRIES {
        return Err(UpdateError::Archive(format!(
            "archive contains more than {MAX_ARCHIVE_ENTRIES} entries"
        )));
    }

    let mut matched_index: Option<usize> = None;

    for index in 0..zip.len() {
        let file = zip
            .by_index(index)
            .map_err(|err| UpdateError::Archive(format!("corrupt zip entry: {err}")))?;
        let entry_name = file
            .name()
            .map_err(|err| UpdateError::Archive(format!("invalid zip entry name: {err}")))?;
        let Some(enclosed) = file.enclosed_name() else {
            return Err(UpdateError::Archive(format!(
                "refusing unsafe zip entry path `{entry_name}`"
            )));
        };
        let Some(single_name) = single_normal_entry_name(&enclosed) else {
            return Err(UpdateError::Archive(format!(
                "refusing nested zip entry path `{entry_name}`"
            )));
        };

        if single_name != binary_name {
            continue;
        }

        if !file.is_file() || file.is_symlink() {
            return Err(UpdateError::Archive(format!(
                "zip entry `{binary_name}` is not a regular file"
            )));
        }

        if matched_index.is_some() {
            return Err(UpdateError::Archive(format!(
                "archive contains duplicate `{binary_name}` entries"
            )));
        }
        matched_index = Some(index);
    }

    let Some(index) = matched_index else {
        return Err(UpdateError::Archive(format!(
            "archive does not contain `{binary_name}`"
        )));
    };

    let file = zip
        .by_index(index)
        .map_err(|err| UpdateError::Archive(format!("failed opening `{binary_name}`: {err}")))?;
    copy_bounded(file, dest, binary_name)
}

fn copy_bounded<R: Read>(
    reader: R,
    dest: &mut File,
    binary_name: &str,
) -> Result<u64, UpdateError> {
    let mut limited = reader.take(MAX_BINARY_BYTES + 1);
    let written = io::copy(&mut limited, dest)
        .map_err(|err| UpdateError::Archive(format!("failed extracting `{binary_name}`: {err}")))?;
    if written > MAX_BINARY_BYTES {
        return Err(UpdateError::Archive(format!(
            "extracted `{binary_name}` exceeds maximum allowed size ({} MiB)",
            MAX_BINARY_BYTES / (1024 * 1024)
        )));
    }
    if written == 0 {
        return Err(UpdateError::Archive(format!(
            "extracted `{binary_name}` is empty"
        )));
    }
    Ok(written)
}

/// Accept only a top-level filename (`gitpane` or `./gitpane`), rejecting
/// subdirectories, parent traversals (`..`), and absolute/prefixed paths.
fn single_normal_entry_name(path: &Path) -> Option<&str> {
    let mut name: Option<&str> = None;
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => {
                if name.is_some() {
                    return None;
                }
                name = part.to_str();
                name?;
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    name
}
