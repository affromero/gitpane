mod ops;
mod sha256_tests;

use std::fs;
use std::path::{Path, PathBuf};

use gix::bstr::{BStr, BString, ByteSlice};
use gix::index::entry::{Flags, Mode, Stage, Stat};
use gix::objs::Write as _;
use gix::objs::tree::EntryKind;
use gix::refs::FullName;
use gix::refs::transaction::{Change, LogChange, PreviousValue, RefEdit, RefLog};

use crate::git::head::{GixHead, read_head_gix};
use crate::git::repo::gix_open_options;
use crate::git::{ObjectId, open_gix, open_index_or_empty};

/// Pure-Rust (`gix`) Git repository fixture helper for unit tests.
///
/// Never spawns a `git` subprocess, so tests remain runnable under
/// `scripts/check_test_environment.py` (no `git` on `PATH`) and work identically
/// for both SHA-1 and SHA-256 repositories.
pub(crate) struct TestRepo {
    repo: gix::Repository,
}

impl TestRepo {
    pub(crate) fn init(path: &Path) -> Self {
        Self::init_with(path, gix::create::Kind::WithWorktree, None)
    }

    pub(crate) fn init_bare(path: &Path) -> Self {
        Self::init_with(path, gix::create::Kind::Bare, None)
    }

    pub(crate) fn init_sha256(path: &Path) -> Self {
        Self::init_with(
            path,
            gix::create::Kind::WithWorktree,
            Some(gix::hash::Kind::Sha256),
        )
    }

    fn init_with(
        path: &Path,
        kind: gix::create::Kind,
        object_hash: Option<gix::hash::Kind>,
    ) -> Self {
        fs::create_dir_all(path).expect("create repo directory");
        let create_opts = gix::create::Options {
            destination_must_be_empty: Some(false),
            fs_capabilities: None,
            object_hash,
        };
        let ts = gix::ThreadSafeRepository::init_opts(path, kind, create_opts, gix_open_options())
            .expect("gix::init_opts");
        Self {
            repo: ts.to_thread_local(),
        }
    }

    pub(crate) fn open(path: &Path) -> Self {
        let repo = open_gix(path).expect("open_gix in TestRepo::open");
        Self { repo }
    }

    pub(crate) fn gix(&self) -> &gix::Repository {
        &self.repo
    }

    /// Re-open from disk so newly written config changes take effect in snapshot.
    pub(crate) fn reopen(&self) -> Self {
        let target = self
            .repo
            .workdir()
            .unwrap_or_else(|| self.repo.git_dir())
            .to_path_buf();
        Self::open(&target)
    }

    pub(crate) fn git_dir(&self) -> &Path {
        self.repo.git_dir()
    }

    pub(crate) fn common_dir(&self) -> &Path {
        self.repo.common_dir()
    }

    pub(crate) fn workdir(&self) -> &Path {
        self.repo.workdir().expect("TestRepo has a working tree")
    }

    pub(crate) fn object_hash(&self) -> gix::hash::Kind {
        self.repo.object_hash()
    }

    pub(crate) fn write_blob(&self, data: &[u8]) -> ObjectId {
        let id = self.repo.write_blob(data).expect("write_blob");
        ObjectId::from(id.detach())
    }

    pub(crate) fn write_raw_object(&self, kind: gix::object::Kind, data: &[u8]) -> ObjectId {
        let id = self
            .repo
            .objects
            .write_buf(kind, data)
            .expect("write raw object");
        ObjectId::from(id)
    }

    pub(crate) fn hash_blob(data: &[u8]) -> ObjectId {
        let id = gix::objs::compute_hash(gix::hash::Kind::Sha1, gix::object::Kind::Blob, data)
            .expect("compute blob hash");
        ObjectId::from(id)
    }

    /// Build a tree from `(rel_path, EntryKind, ObjectId)` entries (supports nested paths).
    pub(crate) fn write_tree(&self, entries: &[(&str, EntryKind, ObjectId)]) -> ObjectId {
        let empty = self.repo.empty_tree();
        if entries.is_empty() {
            let id = self
                .repo
                .write_object(gix::objs::Tree::empty())
                .expect("write empty tree");
            return ObjectId::from(id.detach());
        }
        let mut editor = empty.edit().expect("tree editor");
        for (path, kind, oid) in entries {
            editor
                .upsert(*path, *kind, oid.to_gix())
                .expect("upsert tree entry");
        }
        let id = editor.write().expect("write edited tree");
        ObjectId::from(id.detach())
    }

    /// Build a tree from all stage-0 entries currently in the repository's index.
    pub(crate) fn write_tree_from_index(&self) -> ObjectId {
        let index = open_index_or_empty(&self.repo).expect("open_index_or_empty");
        let empty = self.repo.empty_tree();
        let mut editor = empty.edit().expect("tree editor");
        let mut count = 0usize;
        for entry in index.entries() {
            if entry.stage_raw() != 0 {
                continue;
            }
            if entry.flags.contains(Flags::INTENT_TO_ADD) {
                continue;
            }
            let path = entry.path(&index);
            let kind = match entry.mode {
                Mode::FILE => EntryKind::Blob,
                Mode::FILE_EXECUTABLE => EntryKind::BlobExecutable,
                Mode::SYMLINK => EntryKind::Link,
                Mode::COMMIT => EntryKind::Commit,
                Mode::DIR => EntryKind::Tree,
                other => panic!("unexpected index mode {other:?} for {path:?}"),
            };
            editor
                .upsert(path.to_owned(), kind, entry.id)
                .expect("upsert index entry into tree");
            count += 1;
        }
        if count == 0 {
            let id = self
                .repo
                .write_object(gix::objs::Tree::empty())
                .expect("write empty tree");
            return ObjectId::from(id.detach());
        }
        let id = editor.write().expect("write tree from index");
        ObjectId::from(id.detach())
    }

    pub(crate) fn head_oid(&self) -> Option<ObjectId> {
        read_head_gix(&self.repo)
            .ok()
            .and_then(|head| head.target_oid())
    }

    pub(crate) fn head_branch(&self) -> Option<String> {
        read_head_gix(&self.repo)
            .ok()
            .and_then(|head| head.branch_name().map(str::to_owned))
    }

    pub(crate) fn head_tree_id(&self) -> Option<ObjectId> {
        let oid = self.head_oid()?;
        let commit = self
            .repo
            .find_object(oid.to_gix())
            .ok()?
            .peel_to_commit()
            .ok()?;
        Some(ObjectId::from(commit.tree_id().ok()?.detach()))
    }

    pub(crate) fn set_head_symbolic(&self, ref_name: &str) {
        fs::write(self.git_dir().join("HEAD"), format!("ref: {ref_name}\n"))
            .expect("write symbolic HEAD");
    }

    pub(crate) fn set_head_detached(&self, oid: ObjectId) {
        fs::write(self.git_dir().join("HEAD"), format!("{oid}\n")).expect("write detached HEAD");
    }

    pub(crate) fn set_ref(&self, ref_name: &str, oid: ObjectId) {
        let name: FullName = ref_name.try_into().expect("valid full ref name");
        let edit = RefEdit {
            change: Change::Update {
                log: LogChange {
                    mode: RefLog::AndReference,
                    force_create_reflog: false,
                    message: BString::from("test ref update"),
                },
                expected: PreviousValue::Any,
                new: gix::refs::Target::Object(oid.to_gix()),
            },
            name,
            deref: false,
        };
        let sig = default_signature(1_700_000_000, 0);
        self.repo
            .edit_references_as([edit], Some(sig.to_ref(&mut Default::default())))
            .expect("set_ref");
    }

    pub(crate) fn set_symbolic_ref(&self, ref_name: &str, target: &str) {
        let name: FullName = ref_name.try_into().expect("valid full ref name");
        let target_name: FullName = target.try_into().expect("valid target ref name");
        let edit = RefEdit {
            change: Change::Update {
                log: LogChange {
                    mode: RefLog::AndReference,
                    force_create_reflog: false,
                    message: BString::from("test symref update"),
                },
                expected: PreviousValue::Any,
                new: gix::refs::Target::Symbolic(target_name),
            },
            name,
            deref: false,
        };
        let sig = default_signature(1_700_000_000, 0);
        self.repo
            .edit_references_as([edit], Some(sig.to_ref(&mut Default::default())))
            .expect("set_symbolic_ref");
    }

    pub(crate) fn delete_ref(&self, ref_name: &str) {
        let name: FullName = ref_name.try_into().expect("valid full ref name");
        let edit = RefEdit {
            change: Change::Delete {
                expected: PreviousValue::Any,
                log: RefLog::AndReference,
            },
            name,
            deref: false,
        };
        let sig = default_signature(1_700_000_000, 0);
        self.repo
            .edit_references_as([edit], Some(sig.to_ref(&mut Default::default())))
            .expect("delete_ref");
    }

    pub(crate) fn ref_oid(&self, ref_name: &str) -> Option<ObjectId> {
        let mut r = self.repo.try_find_reference(ref_name).ok()??;
        let id = r.peel_to_id().ok()?;
        Some(ObjectId::from(id.detach()))
    }

    pub(crate) fn create_branch(&self, name: &str, target: ObjectId) {
        self.set_ref(&format!("refs/heads/{name}"), target);
    }

    pub(crate) fn commit_with_time(
        &self,
        update_ref: Option<&str>,
        author: (&str, &str, i64, i32),
        committer: (&str, &str, i64, i32),
        message: &str,
        tree_id: ObjectId,
        parents: &[ObjectId],
    ) -> ObjectId {
        let author_sig = make_signature(author.0, author.1, author.2, author.3);
        let committer_sig = make_signature(committer.0, committer.1, committer.2, committer.3);
        let commit = gix::objs::Commit {
            tree: tree_id.to_gix(),
            parents: parents.iter().map(|id| id.to_gix()).collect(),
            author: author_sig,
            committer: committer_sig,
            encoding: None,
            message: BString::from(message),
            extra_headers: Vec::new(),
        };
        let commit_id = ObjectId::from(
            self.repo
                .write_object(&commit)
                .expect("write commit")
                .detach(),
        );
        if let Some(target_ref) = update_ref {
            if target_ref == "HEAD" {
                match read_head_gix(&self.repo).expect("read_head_gix") {
                    GixHead::Attached { ref_name, .. } | GixHead::Unborn { ref_name } => {
                        let ref_str = std::str::from_utf8(&ref_name).expect("utf8 head ref");
                        self.set_ref(ref_str, commit_id);
                    }
                    GixHead::Detached { .. } => {
                        self.set_head_detached(commit_id);
                    }
                }
            } else {
                self.set_ref(target_ref, commit_id);
            }
        }
        commit_id
    }

    pub(crate) fn commit_tree(
        &self,
        update_ref: Option<&str>,
        message: &str,
        tree_id: ObjectId,
        parents: &[ObjectId],
    ) -> ObjectId {
        let sig = ("Test", "test@example.invalid", 1_700_000_000, 0);
        self.commit_with_time(update_ref, sig, sig, message, tree_id, parents)
    }

    pub(crate) fn commit_index(&self, message: &str) -> ObjectId {
        let tree_id = self.write_tree_from_index();
        let parents: Vec<ObjectId> = self.head_oid().into_iter().collect();
        self.commit_tree(Some("HEAD"), message, tree_id, &parents)
    }

    pub(crate) fn commit_index_at(&self, message: &str, seconds: i64) -> ObjectId {
        let tree_id = self.write_tree_from_index();
        let parents: Vec<ObjectId> = self.head_oid().into_iter().collect();
        let sig = ("Test", "test@example.invalid", seconds, 0);
        self.commit_with_time(Some("HEAD"), sig, sig, message, tree_id, &parents)
    }

    pub(crate) fn commit_index_as(
        &self,
        name: &str,
        email: &str,
        seconds: i64,
        message: &str,
    ) -> ObjectId {
        let tree_id = self.write_tree_from_index();
        let parents: Vec<ObjectId> = self.head_oid().into_iter().collect();
        let sig = (name, email, seconds, 0);
        self.commit_with_time(Some("HEAD"), sig, sig, message, tree_id, &parents)
    }

    pub(crate) fn commit_file(
        &self,
        rel_path: &str,
        content: impl AsRef<[u8]>,
        message: &str,
    ) -> ObjectId {
        let full = self.workdir().join(rel_path);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::write(&full, content.as_ref()).expect("write file");
        self.stage_path(Path::new(rel_path));
        self.commit_index(message)
    }

    pub(crate) fn create_annotated_tag(
        &self,
        name: &str,
        target: ObjectId,
        target_kind: gix::object::Kind,
        message: &str,
    ) -> ObjectId {
        let tag = gix::objs::Tag {
            target: target.to_gix(),
            target_kind,
            name: BString::from(name),
            tagger: Some(default_signature(1_700_000_000, 0)),
            message: BString::from(message),
            signature: None,
        };
        let tag_id = ObjectId::from(self.repo.write_object(&tag).expect("write tag").detach());
        self.set_ref(&format!("refs/tags/{name}"), tag_id);
        tag_id
    }

    pub(crate) fn stage_path(&self, rel_path: &Path) {
        let workdir = self.workdir();
        let full = workdir.join(rel_path);
        let rel_bytes = normalize_rel_path(rel_path);
        let meta = fs::symlink_metadata(&full).expect("symlink_metadata for stage_path");
        let (mode, oid) = if meta.file_type().is_symlink() {
            let target = fs::read_link(&full).expect("read_link");
            let bytes = target.as_os_str().as_encoded_bytes();
            (Mode::SYMLINK, self.write_blob(bytes))
        } else if meta.file_type().is_dir() {
            // Submodule directory: stage its HEAD commit as gitlink
            let child = Self::open(&full);
            let oid = child.head_oid().expect("submodule has HEAD commit");
            (Mode::COMMIT, oid)
        } else {
            let bytes = fs::read(&full).expect("read file for stage_path");
            let mode = file_mode_from_meta(&meta);
            (mode, self.write_blob(&bytes))
        };
        let stat = gix::index::fs::Metadata::from_path_no_follow(&full)
            .ok()
            .and_then(|fs_meta| Stat::from_fs(&fs_meta).ok())
            .unwrap_or_default();
        self.upsert_index_entry(&rel_bytes, stat, oid, mode, Flags::empty());
    }

    pub(crate) fn stage_paths(&self, paths: &[&str]) {
        for path in paths {
            self.stage_path(Path::new(path));
        }
    }

    pub(crate) fn stage_entry(&self, rel_path: &str, mode: Mode, oid: ObjectId, stage: u8) {
        let flags = stage_to_flags(stage);
        let rel_bytes = normalize_rel_path(Path::new(rel_path));
        self.upsert_index_entry(&rel_bytes, Stat::default(), oid, mode, flags);
    }

    pub(crate) fn remove_from_index(&self, rel_path: &str) {
        let rel_bytes = normalize_rel_path(Path::new(rel_path));
        let mut index = open_index_or_empty(&self.repo).expect("open_index_or_empty");
        index.remove_entries(|_, path, _| path.as_bytes() == rel_bytes.as_slice());
        write_index(&mut index);
    }

    pub(crate) fn clear_index(&self) {
        let mut index = gix::index::File::from_state(
            gix::index::State::new(self.object_hash()),
            self.repo.index_path(),
        );
        write_index(&mut index);
    }

    pub(crate) fn index_entry_oid(&self, rel_path: &str, stage: u8) -> Option<ObjectId> {
        let index = open_index_or_empty(&self.repo).ok()?;
        let rel_bytes = normalize_rel_path(Path::new(rel_path));
        let stage_enum = match stage {
            0 => Stage::Unconflicted,
            1 => Stage::Base,
            2 => Stage::Ours,
            3 => Stage::Theirs,
            _ => return None,
        };
        let entry = index.entry_by_path_and_stage(BStr::new(&rel_bytes), stage_enum)?;
        Some(ObjectId::from(entry.id))
    }

    fn upsert_index_entry(
        &self,
        rel_bytes: &[u8],
        stat: Stat,
        oid: ObjectId,
        mode: Mode,
        flags: Flags,
    ) {
        let mut index = open_index_or_empty(&self.repo).expect("open_index_or_empty");
        let target_stage = flags.stage_raw();
        index.remove_entries(|_, path, entry| {
            path.as_bytes() == rel_bytes
                && (target_stage == 0
                    || entry.stage_raw() == target_stage
                    || entry.stage_raw() == 0)
        });
        index.dangerously_push_entry(stat, oid.to_gix(), flags, mode, BStr::new(rel_bytes));
        index.sort_entries();
        write_index(&mut index);
    }

    pub(crate) fn set_config(
        &self,
        section: &str,
        subsection: Option<&str>,
        key: &str,
        value: &str,
    ) {
        set_config_file(
            &self.common_dir().join("config"),
            section,
            subsection,
            key,
            value,
        );
    }

    pub(crate) fn set_config_bool(
        &self,
        section: &str,
        subsection: Option<&str>,
        key: &str,
        value: bool,
    ) {
        self.set_config(
            section,
            subsection,
            key,
            if value { "true" } else { "false" },
        );
    }

    pub(crate) fn remove_config(&self, section: &str, subsection: Option<&str>, key: &str) {
        remove_config_file(&self.common_dir().join("config"), section, subsection, key);
    }

    pub(crate) fn add_remote(&self, name: &str, url: &str) {
        self.set_config("remote", Some(name), "url", url);
        self.set_config(
            "remote",
            Some(name),
            "fetch",
            &format!("+refs/heads/*:refs/remotes/{name}/*"),
        );
    }

    pub(crate) fn set_remote_url(&self, name: &str, url: &str) {
        self.set_config("remote", Some(name), "url", url);
    }

    pub(crate) fn rename_remote(&self, old: &str, new: &str) {
        let cfg_path = self.common_dir().join("config");
        let mut cfg = load_config_file(&cfg_path);
        let url = cfg
            .string_by("remote", Some(old.into()), "url")
            .map(|v| v.to_string());
        let fetch = cfg
            .string_by("remote", Some(old.into()), "fetch")
            .map(|v| v.to_string());
        cfg.remove_section("remote", Some(old.into()));
        if let Some(url) = url {
            cfg.set_raw_value_by("remote", Some(new.into()), "url", url.as_str())
                .expect("set renamed remote url");
        }
        let new_fetch = fetch
            .map(|f| {
                f.replace(
                    &format!("refs/remotes/{old}/"),
                    &format!("refs/remotes/{new}/"),
                )
            })
            .unwrap_or_else(|| format!("+refs/heads/*:refs/remotes/{new}/*"));
        cfg.set_raw_value_by("remote", Some(new.into()), "fetch", new_fetch.as_str())
            .expect("set renamed remote fetch");
        fs::write(&cfg_path, cfg.to_bstring()).expect("write config after remote rename");

        // Move loose refs under refs/remotes/<old>/ to refs/remotes/<new>/
        let old_dir = self.common_dir().join("refs/remotes").join(old);
        if old_dir.exists() {
            let new_dir = self.common_dir().join("refs/remotes").join(new);
            if let Some(parent) = new_dir.parent() {
                fs::create_dir_all(parent).expect("create refs/remotes parent");
            }
            fs::rename(&old_dir, &new_dir).expect("rename remote refs dir");
            // Update refs/remotes/<new>/HEAD if it was symbolic to refs/remotes/<old>/...
            let head_file = new_dir.join("HEAD");
            if let Ok(text) = fs::read_to_string(&head_file)
                && text.contains(&format!("refs/remotes/{old}/"))
            {
                let updated = text.replace(
                    &format!("refs/remotes/{old}/"),
                    &format!("refs/remotes/{new}/"),
                );
                fs::write(&head_file, updated).expect("update remote HEAD");
            }
        }
    }

    pub(crate) fn set_branch_upstream(&self, branch: &str, remote: &str, merge_ref: &str) {
        self.set_config("branch", Some(branch), "remote", remote);
        self.set_config("branch", Some(branch), "merge", merge_ref);
    }
}

pub(crate) fn set_config_file(
    path: &Path,
    section: &str,
    subsection: Option<&str>,
    key: &str,
    value: &str,
) {
    let mut cfg = load_config_file(path);
    cfg.set_raw_value_by(section, subsection.map(Into::into), key, value)
        .expect("set_raw_value_by");
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create config parent");
    }
    fs::write(path, cfg.to_bstring()).expect("write config file");
}

pub(crate) fn remove_config_file(path: &Path, section: &str, subsection: Option<&str>, key: &str) {
    if !path.exists() {
        return;
    }
    let mut cfg = load_config_file(path);
    if let Ok(mut sec) = cfg.section_mut(section, subsection.map(Into::into)) {
        sec.remove(key);
    }
    fs::write(path, cfg.to_bstring()).expect("write config file");
}

pub(crate) fn load_config_file(path: &Path) -> gix::config::File {
    if path.exists() {
        gix::config::File::from_path_no_includes(path.to_path_buf(), gix::config::Source::Local)
            .expect("load config file")
    } else {
        gix::config::File::new(gix::config::file::Metadata::from(
            gix::config::Source::Local,
        ))
    }
}

pub(super) fn write_index(index: &mut gix::index::File) {
    index
        .write(gix::index::write::Options::default(), Default::default())
        .expect("write gix index");
}

pub(super) fn make_signature(
    name: &str,
    email: &str,
    seconds: i64,
    offset_seconds: i32,
) -> gix::actor::Signature {
    gix::actor::Signature {
        name: BString::from(name),
        email: BString::from(email),
        time: gix::date::Time {
            seconds,
            offset: offset_seconds,
        },
    }
}

pub(super) fn default_signature(seconds: i64, offset_seconds: i32) -> gix::actor::Signature {
    make_signature("Test", "test@example.invalid", seconds, offset_seconds)
}

pub(super) fn normalize_rel_path(path: &Path) -> Vec<u8> {
    let bytes = path.as_os_str().as_encoded_bytes();
    if cfg!(windows) {
        bytes
            .iter()
            .map(|&b| if b == b'\\' { b'/' } else { b })
            .collect()
    } else {
        bytes.to_vec()
    }
}

pub(super) fn stage_to_flags(stage: u8) -> Flags {
    match stage {
        0 => Flags::empty(),
        1 => Flags::STAGE_MASK & !Flags::from_bits_retain(2 << 12),
        2 => Flags::STAGE_MASK & !Flags::from_bits_retain(1 << 12),
        3 => Flags::STAGE_MASK,
        other => panic!("invalid index stage {other}"),
    }
}

pub(super) fn file_mode_from_meta(meta: &fs::Metadata) -> Mode {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 != 0 {
            return Mode::FILE_EXECUTABLE;
        }
    }
    let _ = meta;
    Mode::FILE
}

pub(super) fn relative_path_between(from_dir: &Path, to: &Path) -> PathBuf {
    let from = from_dir
        .canonicalize()
        .unwrap_or_else(|_| from_dir.to_path_buf());
    let target = to.canonicalize().unwrap_or_else(|_| to.to_path_buf());
    let from_parts: Vec<_> = from.components().collect();
    let to_parts: Vec<_> = target.components().collect();
    let common = from_parts
        .iter()
        .zip(to_parts.iter())
        .take_while(|(a, b)| a == b)
        .count();
    let mut rel = PathBuf::new();
    for _ in common..from_parts.len() {
        rel.push("..");
    }
    for part in &to_parts[common..] {
        rel.push(part.as_os_str());
    }
    if rel.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        rel
    }
}
