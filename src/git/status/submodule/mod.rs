use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::ops::{BitAnd, BitOr, BitOrAssign, ControlFlow, Sub};
use std::path::{Path, PathBuf};

use gix::bstr::ByteSlice;
use gix::diff::index::ChangeRef as IndexChangeRef;
use gix::index::entry::Mode as IndexMode;

use crate::git::head::{GixHead, read_head_gix, repo_ignore_case_gix};
use crate::git::{ObjectId, open_gix, open_index_or_empty};

use super::SubmoduleWarn;

mod observe;
#[cfg(test)]
pub(in crate::git::status) use observe::observe_child;
pub(in crate::git::status) use observe::{
    diff_submodule_ignore, less_restrictive_ignore, mask_submodule_status,
    observe_child_with_canonical, submodule_head_and_warn, working_submodule_modified,
};

/// Error returned by submodule metadata and observation helpers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SubmoduleError(String);

impl SubmoduleError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }

    #[cfg(test)]
    pub(crate) fn message(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for SubmoduleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SubmoduleError {}

impl From<gix::Error> for SubmoduleError {
    fn from(error: gix::Error) -> Self {
        Self(error.to_string())
    }
}

/// Crate-owned submodule ignore policy matching Git's `submodule.<name>.ignore`
/// and `diff.ignoreSubmodules`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum SubmoduleIgnore {
    Unspecified,
    None,
    Untracked,
    Dirty,
    All,
}

/// Crate-owned submodule status bitflags replacing `git2::SubmoduleStatus`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct SubmoduleStatusFlags(u32);

impl SubmoduleStatusFlags {
    pub(crate) const WD_UNINITIALIZED: Self = Self(1 << 0);
    pub(crate) const WD_ADDED: Self = Self(1 << 1);
    pub(crate) const WD_DELETED: Self = Self(1 << 2);
    pub(crate) const WD_MODIFIED: Self = Self(1 << 3);
    pub(crate) const WD_INDEX_MODIFIED: Self = Self(1 << 4);
    pub(crate) const WD_WD_MODIFIED: Self = Self(1 << 5);
    pub(crate) const WD_UNTRACKED: Self = Self(1 << 6);

    pub(crate) const fn empty() -> Self {
        Self(0)
    }

    pub(crate) const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub(crate) const fn intersects(self, other: Self) -> bool {
        (self.0 & other.0) != 0
    }

    pub(crate) const fn is_wd_uninitialized(self) -> bool {
        self.contains(Self::WD_UNINITIALIZED)
    }

    pub(crate) const fn is_wd_modified(self) -> bool {
        self.contains(Self::WD_MODIFIED)
    }

    pub(crate) const fn is_wd_wd_modified(self) -> bool {
        self.contains(Self::WD_WD_MODIFIED)
    }
}

impl BitOr for SubmoduleStatusFlags {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for SubmoduleStatusFlags {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

impl BitAnd for SubmoduleStatusFlags {
    type Output = Self;

    fn bitand(self, rhs: Self) -> Self::Output {
        Self(self.0 & rhs.0)
    }
}

impl Sub for SubmoduleStatusFlags {
    type Output = Self;

    fn sub(self, rhs: Self) -> Self::Output {
        Self(self.0 & !rhs.0)
    }
}

fn candidate_path(bytes: &[u8]) -> Result<PathBuf, SubmoduleError> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Ok(Path::new(std::ffi::OsStr::from_bytes(bytes)).to_path_buf())
    }
    #[cfg(not(unix))]
    {
        std::str::from_utf8(bytes)
            .map(PathBuf::from)
            .map_err(|_| SubmoduleError::new("Invalid submodule path encoding"))
    }
}

fn git_path_key(path: &Path) -> Vec<u8> {
    let bytes = path.as_os_str().as_encoded_bytes().to_vec();
    #[cfg(windows)]
    let bytes = bytes
        .into_iter()
        .map(|byte| if byte == b'\\' { b'/' } else { byte })
        .collect();
    bytes
}

pub(crate) struct SubmoduleRegistration {
    pub(crate) name: Vec<u8>,
    pub(crate) path: PathBuf,
    pub(crate) ignore: SubmoduleIgnore,
    pub(in crate::git::status) branch: Option<Vec<u8>>,
    pub(crate) head_oid: Option<ObjectId>,
    pub(crate) index_oid: Option<ObjectId>,
    pub(crate) configured_path: bool,
    pub(crate) configured_index_oid: Option<ObjectId>,
}

fn walk_tree_for_gitlinks(
    repo: &gix::Repository,
    prefix: PathBuf,
    tree_id: gix::ObjectId,
    paths: &mut BTreeSet<PathBuf>,
) -> Result<(), SubmoduleError> {
    let mut pending = vec![(prefix, tree_id)];
    while let Some((root, current_id)) = pending.pop() {
        let tree = repo.find_tree(current_id)?;
        for entry in tree.iter() {
            let entry = entry?;
            let mode = entry.mode();
            if mode.is_commit() {
                paths.insert(root.join(candidate_path(entry.filename().as_ref())?));
            } else if mode.is_tree() {
                let next = root.join(candidate_path(entry.filename().as_ref())?);
                pending.push((next, entry.oid().to_owned()));
            }
        }
    }
    Ok(())
}

fn recorded_gitlink_paths_with(
    repo: &gix::Repository,
    index: &gix::index::State,
    head_tree_id: Option<gix::ObjectId>,
    include_conflicts: bool,
) -> Result<BTreeSet<PathBuf>, SubmoduleError> {
    let mut paths = BTreeSet::new();
    for entry in index.entries() {
        if entry.mode == IndexMode::COMMIT && (include_conflicts || entry.stage_raw() == 0) {
            paths.insert(candidate_path(entry.path(index).as_ref())?);
        }
    }
    if let Some(tree_id) = head_tree_id {
        if index.is_sparse() {
            walk_tree_for_gitlinks(repo, PathBuf::new(), tree_id, &mut paths)?;
        } else {
            let mut found = Vec::new();
            repo.tree_index_status(
                &tree_id,
                index,
                None,
                gix::status::tree_index::TrackRenames::Disabled,
                |change, _, _| {
                    match change {
                        IndexChangeRef::Deletion {
                            location,
                            entry_mode,
                            ..
                        } if entry_mode == IndexMode::COMMIT => {
                            found.push(location.as_ref().to_vec());
                        }
                        IndexChangeRef::Modification {
                            location,
                            previous_entry_mode,
                            ..
                        } if previous_entry_mode == IndexMode::COMMIT => {
                            found.push(location.as_ref().to_vec());
                        }
                        _ => {}
                    }
                    Ok(ControlFlow::Continue(()))
                },
            )?;
            for raw in found {
                paths.insert(candidate_path(&raw)?);
            }
        }
    }
    Ok(paths)
}

fn head_tree_id_optional(repo: &gix::Repository) -> Result<Option<gix::ObjectId>, SubmoduleError> {
    match read_head_gix(repo)? {
        GixHead::Unborn { .. } => Ok(None),
        GixHead::Attached { oid, .. } | GixHead::Detached { oid } => {
            let commit = repo.find_object(oid.to_gix())?.peel_to_commit()?;
            Ok(Some(commit.tree_id()?.detach()))
        }
    }
}

pub(in crate::git::status) fn validate_relative_submodule_path(
    path: &Path,
) -> Result<(), SubmoduleError> {
    if !path
        .components()
        .any(|part| matches!(part, std::path::Component::Normal(_)))
        || path.components().any(|part| {
            !matches!(
                part,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        })
    {
        return Err(SubmoduleError::new(
            "Submodule path must remain inside its parent",
        ));
    }
    Ok(())
}

pub(in crate::git::status) fn open_verified_submodule_repo(
    child_path: &Path,
) -> color_eyre::Result<(gix::Repository, PathBuf)> {
    child_path.join(".git").symlink_metadata()?;
    let inner = open_gix(child_path)?;
    let workdir = inner
        .workdir()
        .ok_or_else(|| color_eyre::eyre::eyre!("Submodule has no working tree"))?;
    let actual = workdir.canonicalize()?;
    let expected = child_path.canonicalize()?;
    if actual != expected {
        return Err(color_eyre::eyre::eyre!(
            "Submodule path does not identify its own repository"
        ));
    }
    Ok((inner, actual))
}

fn valid_registration_name(name: &[u8]) -> bool {
    !name.is_empty()
        && !name.contains(&0)
        && !name.starts_with(b"/")
        && name
            .split(|byte| matches!(byte, b'/' | b'\\'))
            .all(|part| !matches!(part, b"" | b"." | b".." | b".git"))
}

fn parse_git_bool(value: &[u8]) -> Option<bool> {
    gix::config::Boolean::try_from(value.as_bstr())
        .ok()
        .map(gix::config::Boolean::is_true)
}

pub(super) fn registration_setting(
    property: &[u8],
    value: Option<&[u8]>,
) -> Result<SubmoduleIgnore, SubmoduleError> {
    let original = value;
    let value = value.map(|value| value.to_ascii_lowercase());
    let value = value.as_deref();
    let boolean = match value {
        None => Some(false),
        Some(value) => parse_git_bool(value),
    };
    match (property, value) {
        (b"ignore", Some(b"none")) => Ok(SubmoduleIgnore::None),
        (b"ignore", Some(b"untracked")) => Ok(SubmoduleIgnore::Untracked),
        (b"ignore", Some(b"dirty")) => Ok(SubmoduleIgnore::Dirty),
        (b"ignore", Some(b"all")) => Ok(SubmoduleIgnore::All),
        (b"update", Some(b"checkout" | b"merge" | b"rebase" | b"none"))
        | (b"fetchrecursesubmodules", Some(b"on-demand")) => Ok(SubmoduleIgnore::None),
        (b"ignore", _) if boolean.is_some() => Ok(if boolean == Some(true) {
            SubmoduleIgnore::All
        } else {
            SubmoduleIgnore::None
        }),
        (b"update" | b"fetchrecursesubmodules", _) if boolean.is_some() => {
            Ok(SubmoduleIgnore::None)
        }
        _ => {
            let decoded_property = String::from_utf8_lossy(property);
            let property = if property == b"fetchrecursesubmodules" {
                "fetchRecurseSubmodules"
            } else {
                decoded_property.as_ref()
            };
            Err(SubmoduleError::new(format!(
                "invalid value for submodule '{property}' property: '{}'",
                String::from_utf8_lossy(original.unwrap_or_default())
            )))
        }
    }
}

pub(crate) fn load_gitmodules_config(
    modules_path: &Path,
) -> Result<Option<gix::config::File>, SubmoduleError> {
    let meta = gix::config::file::Metadata::from(gix::config::Source::Local)
        .at(modules_path.to_path_buf());
    let options = gix::config::file::init::Options {
        includes: gix::config::file::includes::Options::follow_without_conditional(None),
        ..Default::default()
    };
    match gix::config::File::from_paths_metadata([meta], options) {
        Ok(file) => Ok(file),
        Err(error) => Err(SubmoduleError::new(error.to_string())),
    }
}

type SectionEntry = (Vec<u8>, Option<Vec<u8>>);

/// Extract ordered `(lowercase_key, Option<normalized_value>)` entries from a
/// config section, preserving the distinction between valueless keys (`key\n` -> `None`)
/// and explicit values (`key = v` -> `Some(v)`).
fn section_entries(
    section: &gix::config::file::SectionRef<'_>,
) -> Result<Vec<SectionEntry>, SubmoduleError> {
    use gix::config::parse::{EventRef, Events};
    let bytes = section.to_bstring();
    let parsed = Events::from_bytes(bytes.as_ref(), None)
        .map_err(|error| SubmoduleError::new(error.to_string()))?;
    let mut entries = Vec::new();
    let mut current_key: Option<Vec<u8>> = None;
    let mut has_sep = false;
    let mut partial = Vec::new();
    for event in parsed.iter() {
        match event {
            EventRef::SectionValueName(name) => {
                if let Some(prev_key) = current_key.take() {
                    entries.push((prev_key, None));
                }
                current_key = Some(name.as_bytes().to_ascii_lowercase());
                has_sep = false;
                partial.clear();
            }
            EventRef::KeyValueSeparator => {
                has_sep = true;
            }
            EventRef::Value(val) => {
                if let Some(key) = current_key.take() {
                    let value =
                        has_sep.then(|| gix::config::value::normalize(val).into_owned().into());
                    entries.push((key, value));
                }
                has_sep = false;
            }
            EventRef::ValueNotDone(val) => {
                partial.extend_from_slice(val.as_ref());
            }
            EventRef::ValueDone(val) => {
                partial.extend_from_slice(val.as_ref());
                if let Some(key) = current_key.take() {
                    let value = has_sep.then(|| {
                        gix::config::value::normalize(partial.as_bstr())
                            .into_owned()
                            .into()
                    });
                    entries.push((key, value));
                }
                partial.clear();
                has_sep = false;
            }
            _ => {}
        }
    }
    if let Some(prev_key) = current_key.take() {
        entries.push((prev_key, None));
    }
    Ok(entries)
}

fn lookup_stage0_gitlink(
    index: &gix::index::State,
    icase: Option<&gix::index::AccelerateLookup<'_>>,
    path: &Path,
) -> Option<ObjectId> {
    let key = git_path_key(path);
    let entry = match icase {
        Some(accel) => index.entry_by_path_icase(key.as_bstr(), true, accel),
        None => {
            index.entry_by_path_and_stage(key.as_bstr(), gix::index::entry::Stage::Unconflicted)
        }
    }?;
    (entry.stage_raw() == 0 && entry.mode == IndexMode::COMMIT).then(|| ObjectId::from(entry.id))
}

fn lookup_tree_gitlink(tree: &gix::Tree<'_>, path: &Path) -> Option<ObjectId> {
    let key = git_path_key(path);
    if key.is_empty() {
        return None;
    }
    let entry = tree.lookup_entry(key.split(|&byte| byte == b'/')).ok()??;
    entry
        .mode()
        .is_commit()
        .then(|| ObjectId::from(entry.oid().to_owned()))
}

/// Read registration and recorded pointer metadata without inspecting checkouts.
pub(crate) fn submodule_registrations(
    repo: &gix::Repository,
) -> Result<Vec<SubmoduleRegistration>, SubmoduleError> {
    let index = open_index_or_empty(repo)?;
    submodule_registrations_with_index(repo, &index)
}

pub(in crate::git::status) fn submodule_registrations_with_index(
    repo: &gix::Repository,
    index: &gix::index::State,
) -> Result<Vec<SubmoduleRegistration>, SubmoduleError> {
    let Some(workdir) = repo.workdir() else {
        return Ok(Vec::new());
    };
    let modules = workdir.join(".gitmodules");
    let has_gitmodules = match modules.symlink_metadata() {
        Ok(_) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(SubmoduleError::new(error.to_string())),
    };
    let mut registrations = BTreeMap::<Vec<u8>, SubmoduleRegistration>::new();
    let mut aliases = BTreeMap::<Vec<u8>, Vec<u8>>::new();
    let mut configured = BTreeSet::new();
    if has_gitmodules
        && let Some(config) = load_gitmodules_config(&modules)?
        && let Some(sections) = config.sections_by_name("submodule")
    {
        type Settings = BTreeMap<Vec<u8>, Option<Vec<u8>>>;
        let mut settings = BTreeMap::<Vec<u8>, Settings>::new();
        for section in sections {
            let Some(raw_name) = section.header().subsection_name() else {
                continue;
            };
            let name: &[u8] = raw_name.as_ref();
            if !valid_registration_name(name) {
                continue;
            }
            for (property, value) in section_entries(&section)? {
                let module = registrations
                    .entry(name.to_vec())
                    .or_insert(SubmoduleRegistration {
                        name: name.to_vec(),
                        path: candidate_path(name)?,
                        ignore: SubmoduleIgnore::None,
                        branch: None,
                        head_oid: None,
                        index_oid: None,
                        configured_path: false,
                        configured_index_oid: None,
                    });
                match property.as_slice() {
                    b"path" => {
                        let Some(value) = value else {
                            return Err(SubmoduleError::new("Submodule path has no value"));
                        };
                        let path = candidate_path(&value)?;
                        if aliases.insert(value.clone(), name.to_vec()).is_some() {
                            return Err(SubmoduleError::new("Duplicated submodule path"));
                        }
                        module.path = if value.starts_with(b"-") {
                            candidate_path(name)?
                        } else {
                            path
                        };
                        module.configured_path = !value.starts_with(b"-");
                        configured.insert(name.to_vec());
                    }
                    b"ignore" | b"update" | b"fetchrecursesubmodules" | b"url" | b"branch" => {
                        settings
                            .entry(name.to_vec())
                            .or_default()
                            .insert(property, value);
                    }
                    _ => {}
                }
            }
        }
        for module in registrations.values_mut() {
            if let Some(settings) = settings.get(&module.name) {
                for (property, value) in settings {
                    if property == b"url" {
                        if !value
                            .as_deref()
                            .is_some_and(|value| value.starts_with(b"-"))
                        {
                            configured.insert(module.name.clone());
                        }
                    } else if property == b"branch" {
                        module.branch = Some(value.clone().unwrap_or_default());
                        configured.insert(module.name.clone());
                    } else {
                        let setting = registration_setting(property, value.as_deref())?;
                        if property == b"ignore" {
                            module.ignore = setting;
                        }
                        configured.insert(module.name.clone());
                    }
                }
            }
        }
    }
    let head_tree_id = head_tree_id_optional(repo)?;
    let paths = recorded_gitlink_paths_with(repo, index, head_tree_id, false)?;
    for path in &paths {
        let path_name = git_path_key(path);
        let name = if registrations.contains_key(&path_name) {
            path_name
        } else {
            aliases.get(&path_name).cloned().unwrap_or(path_name)
        };
        registrations
            .entry(name.clone())
            .or_insert(SubmoduleRegistration {
                name,
                path: path.clone(),
                ignore: SubmoduleIgnore::None,
                branch: None,
                head_oid: None,
                index_oid: None,
                configured_path: false,
                configured_index_oid: None,
            });
    }
    if registrations.is_empty() {
        return Ok(Vec::new());
    }
    let ignore_case = repo_ignore_case_gix(repo);
    let icase = ignore_case.then(|| index.prepare_icase_backing());
    let head_tree = head_tree_id.map(|id| repo.find_tree(id)).transpose()?;
    for module in registrations.values_mut() {
        let index_path_valid = matches!(
            module.path.components().next(),
            Some(std::path::Component::Normal(_))
        ) && !module.path.as_os_str().as_encoded_bytes().contains(&0);
        module.index_oid = if index_path_valid {
            lookup_stage0_gitlink(index, icase.as_ref(), &module.path)
        } else {
            None
        };
        let configured_path = module.path.strip_prefix(".").unwrap_or(&module.path);
        module.configured_index_oid = if module.configured_path
            && configured_path.to_str().is_some()
            && !configured_path.as_os_str().as_encoded_bytes().contains(&0)
            && matches!(
                configured_path.components().next(),
                Some(std::path::Component::Normal(_))
            ) {
            lookup_stage0_gitlink(index, icase.as_ref(), configured_path)
        } else {
            None
        };
        module.head_oid = head_tree
            .as_ref()
            .and_then(|tree| lookup_tree_gitlink(tree, &module.path));
        if !configured.contains(&module.name)
            && module.head_oid.is_none()
            && module.index_oid.is_none()
        {
            return Err(SubmoduleError::new(
                "Submodule is not registered in config, HEAD or index",
            ));
        }
    }
    Ok(registrations.into_values().collect())
}

/// Enumerate possible submodule locations without probing their working trees.
/// This conservative preflight includes conflict-stage locations. Use actual
/// registrations, rather than this superset, when collecting child status.
pub(crate) fn submodule_candidate_paths(
    repo: &gix::Repository,
) -> Result<Vec<PathBuf>, SubmoduleError> {
    let Some(workdir) = repo.workdir() else {
        return Ok(Vec::new());
    };
    let modules_path = workdir.join(".gitmodules");
    let has_gitmodules = match modules_path.symlink_metadata() {
        Ok(_) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(SubmoduleError::new(error.to_string())),
    };
    let mut paths = BTreeSet::new();
    if has_gitmodules
        && let Some(config) = load_gitmodules_config(&modules_path)?
        && let Some(sections) = config.sections_by_name("submodule")
    {
        let mut names = BTreeMap::<Vec<u8>, Vec<u8>>::new();
        for section in sections {
            let Some(raw_name) = section.header().subsection_name() else {
                continue;
            };
            let name: &[u8] = raw_name.as_ref();
            if name.is_empty()
                || !candidate_path(name)?
                    .components()
                    .all(|part| matches!(part, std::path::Component::Normal(_)))
            {
                continue;
            }
            for (property, value) in section_entries(&section)? {
                let path = names.entry(name.to_vec()).or_insert_with(|| name.to_vec());
                if property == b"path" {
                    let Some(value) = value else {
                        return Err(SubmoduleError::new("Submodule path has no value"));
                    };
                    *path = if value.starts_with(b"-") {
                        name.to_vec()
                    } else {
                        value
                    };
                }
            }
        }
        for path in names.values() {
            paths.insert(candidate_path(path)?);
        }
    }
    let index = open_index_or_empty(repo)?;
    let head_tree_id = head_tree_id_optional(repo)?;
    paths.extend(recorded_gitlink_paths_with(
        repo,
        &index,
        head_tree_id,
        true,
    )?);
    Ok(paths.into_iter().collect())
}

/// Identify a regular file blocking a submodule checkout without following
/// the blocking leaf. Workspace authorization remains the caller's job.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RegularSubmoduleBlocker {
    pub(crate) path: PathBuf,
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
}

pub(crate) fn regular_submodule_blocker(
    path: &Path,
) -> io::Result<Option<RegularSubmoduleBlocker>> {
    let mut candidate = path;
    let mut blocked = false;
    loop {
        match candidate.symlink_metadata() {
            Ok(metadata) if metadata.file_type().is_file() => {
                #[cfg(not(unix))]
                {
                    let _ = metadata;
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "Submodule paths blocked by files are unavailable on this platform.",
                    ));
                }
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    let canonical = candidate.canonicalize()?;
                    let current = candidate.symlink_metadata()?;
                    if !current.file_type().is_file()
                        || current.dev() != metadata.dev()
                        || current.ino() != metadata.ino()
                        || candidate.canonicalize()? != canonical
                    {
                        return Err(io::Error::other(
                            "Submodule blocker changed while validating.",
                        ));
                    }
                    return Ok(Some(RegularSubmoduleBlocker {
                        path: canonical,
                        device: metadata.dev(),
                        inode: metadata.ino(),
                    }));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotADirectory => {
                blocked = true;
                candidate = candidate
                    .parent()
                    .ok_or_else(|| io::Error::other("Submodule path has no ancestor."))?;
            }
            Ok(_) if blocked => {
                return Err(io::Error::other(
                    "Submodule blocker changed while validating.",
                ));
            }
            Err(error) if blocked || error.kind() != io::ErrorKind::NotFound => return Err(error),
            Ok(_) | Err(_) => return Ok(None),
        }
    }
}

impl SubmoduleWarn {
    pub fn is_clean(&self) -> bool {
        self.unpushed_commits == 0 && !self.pointer_unreachable && !self.needs_merge_to_default
    }
}
