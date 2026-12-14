use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use gix::bstr::{BStr, BString, ByteSlice};
use gix::index::entry::{Flags, Mode, Stat};
use gix::objs::tree::EntryKind;
use gix::prelude::ObjectIdExt;

use crate::git::head::{GixHead, WorktreeScanOptions, collect_worktree_changes_gix, read_head_gix};
use crate::git::{ObjectId, open_index_or_empty};

use super::{
    TestRepo, default_signature, file_mode_from_meta, normalize_rel_path, relative_path_between,
    set_config_file, write_index,
};

impl TestRepo {
    /// Force-checkout `tree_id` into the working tree and rewrite the index to match.
    pub(crate) fn checkout_tree_force(&self, tree_id: ObjectId) {
        let workdir = self.workdir().to_path_buf();
        let existing_index = open_index_or_empty(&self.repo).expect("open_index_or_empty");
        let old_tracked: BTreeSet<Vec<u8>> = existing_index
            .entries()
            .iter()
            .map(|entry| entry.path(&existing_index).to_vec())
            .collect();

        let mut new_entries: Vec<(Vec<u8>, ObjectId, Mode)> = Vec::new();
        collect_tree_entries(&self.repo, tree_id, &[], &mut new_entries);
        let new_paths: BTreeSet<Vec<u8>> = new_entries.iter().map(|(p, _, _)| p.clone()).collect();

        for old_path in &old_tracked {
            if !new_paths.contains(old_path) {
                let rel = std::str::from_utf8(old_path).expect("utf8 tracked path");
                let full = workdir.join(rel);
                if let Ok(meta) = fs::symlink_metadata(&full) {
                    if meta.file_type().is_dir() {
                        let _ = fs::remove_dir_all(&full);
                    } else {
                        let _ = fs::remove_file(&full);
                    }
                }
            }
        }

        let mut index = gix::index::File::from_state(
            gix::index::State::new(self.object_hash()),
            self.repo.index_path(),
        );
        for (rel_bytes, oid, mode) in new_entries {
            let rel = std::str::from_utf8(&rel_bytes).expect("utf8 tree path");
            let full = workdir.join(rel);
            if let Some(parent) = full.parent() {
                fs::create_dir_all(parent).expect("create checkout parent dir");
            }
            if let Ok(meta) = fs::symlink_metadata(&full) {
                if meta.file_type().is_dir() && mode != Mode::COMMIT {
                    fs::remove_dir_all(&full).expect("remove dir replaced by file");
                } else if !meta.file_type().is_dir() {
                    fs::remove_file(&full).expect("remove existing file before checkout");
                }
            }
            match mode {
                Mode::COMMIT => {
                    fs::create_dir_all(&full).expect("create gitlink dir");
                }
                Mode::SYMLINK => {
                    let blob = self
                        .repo
                        .find_blob(oid.to_gix())
                        .expect("find symlink blob");
                    let target = std::str::from_utf8(&blob.data).expect("utf8 symlink target");
                    #[cfg(unix)]
                    std::os::unix::fs::symlink(target, &full).expect("create symlink");
                    #[cfg(not(unix))]
                    fs::write(&full, target).expect("write symlink fallback");
                }
                Mode::FILE | Mode::FILE_EXECUTABLE => {
                    let blob = self.repo.find_blob(oid.to_gix()).expect("find file blob");
                    fs::write(&full, &blob.data).expect("write checked out file");
                    #[cfg(unix)]
                    if mode == Mode::FILE_EXECUTABLE {
                        use std::os::unix::fs::PermissionsExt;
                        fs::set_permissions(&full, fs::Permissions::from_mode(0o755))
                            .expect("chmod +x");
                    }
                }
                other => panic!("unexpected checkout mode {other:?}"),
            }
            let stat = gix::index::fs::Metadata::from_path_no_follow(&full)
                .ok()
                .and_then(|fs_meta| Stat::from_fs(&fs_meta).ok())
                .unwrap_or_default();
            index.dangerously_push_entry(
                stat,
                oid.to_gix(),
                Flags::empty(),
                mode,
                BStr::new(&rel_bytes),
            );
        }
        index.sort_entries();
        write_index(&mut index);
    }

    pub(crate) fn checkout_head_force(&self) {
        if let Some(tree_id) = self.head_tree_id() {
            self.checkout_tree_force(tree_id);
        }
    }

    pub(crate) fn reset_hard(&self, commit_oid: ObjectId) {
        match read_head_gix(&self.repo).expect("read_head_gix") {
            GixHead::Attached { ref_name, .. } | GixHead::Unborn { ref_name } => {
                let ref_str = std::str::from_utf8(&ref_name).expect("utf8 head ref");
                self.set_ref(ref_str, commit_oid);
            }
            GixHead::Detached { .. } => {
                self.set_head_detached(commit_oid);
            }
        }
        let commit = self
            .repo
            .find_object(commit_oid.to_gix())
            .expect("find reset commit")
            .peel_to_commit()
            .expect("peel commit");
        let tree_id = ObjectId::from(commit.tree_id().expect("commit tree_id").detach());
        self.checkout_tree_force(tree_id);
    }

    /// Create a linked worktree purely in Rust (no `git` subprocess).
    ///
    /// - If `branch_ref` is `Some("refs/heads/foo")`, checks out that existing branch (or creates it at HEAD).
    /// - If `branch_ref` is `None`, creates branch `refs/heads/<name>` at parent HEAD (matching `git worktree add <dst>`).
    pub(crate) fn add_worktree(
        &self,
        name: &str,
        dst: &Path,
        branch_ref: Option<&str>,
    ) -> TestRepo {
        let admin_dir = self.common_dir().join("worktrees").join(name);
        fs::create_dir_all(&admin_dir).expect("create worktree admin dir");
        fs::create_dir_all(dst).expect("create worktree dst dir");

        let dst_gitfile = dst.join(".git");
        let admin_canonical = admin_dir
            .canonicalize()
            .unwrap_or_else(|_| admin_dir.clone());
        let dst_canonical = dst.canonicalize().unwrap_or_else(|_| dst.to_path_buf());
        fs::write(
            admin_dir.join("gitdir"),
            format!("{}\n", dst_canonical.join(".git").display()),
        )
        .expect("write worktree gitdir");
        fs::write(admin_dir.join("commondir"), "../..\n").expect("write worktree commondir");
        fs::write(
            &dst_gitfile,
            format!("gitdir: {}\n", admin_canonical.display()),
        )
        .expect("write worktree .git pointer");

        let head_ref = match branch_ref {
            Some(r) => {
                if self.ref_oid(r).is_none()
                    && let Some(oid) = self.head_oid()
                {
                    self.set_ref(r, oid);
                }
                r.to_owned()
            }
            None => {
                let r = format!("refs/heads/{name}");
                if self.ref_oid(&r).is_none()
                    && let Some(oid) = self.head_oid()
                {
                    self.set_ref(&r, oid);
                }
                r
            }
        };
        fs::write(admin_dir.join("HEAD"), format!("ref: {head_ref}\n"))
            .expect("write worktree HEAD");

        let wt = TestRepo::open(dst);
        wt.checkout_head_force();
        wt
    }

    /// Clone a local repository into `dst` purely in Rust (no `git` subprocess).
    pub(crate) fn clone_local(source: &Path, dst: &Path) -> TestRepo {
        let src = TestRepo::open(source);
        let dst_repo = Self::init_with(
            dst,
            gix::create::Kind::WithWorktree,
            Some(src.object_hash()),
        );
        copy_dir_recursive(
            &src.common_dir().join("objects"),
            &dst_repo.common_dir().join("objects"),
        );
        populate_cloned_refs_and_config(&src, &dst_repo, source);
        let reopened = dst_repo.reopen();
        reopened.checkout_head_force();
        reopened
    }

    /// Add a submodule from local `source` at `rel_path` purely in Rust
    /// (equivalent to `git submodule add <source> <rel_path>` without `git` CLI).
    /// Stages `.gitmodules` and the `160000` gitlink in the parent's index.
    pub(crate) fn add_submodule(&self, source: &Path, rel_path: &str) -> TestRepo {
        let src = TestRepo::open(source);
        let workdir = self.workdir().to_path_buf();
        let child_dir = workdir.join(rel_path);
        fs::create_dir_all(&child_dir).expect("create submodule workdir");

        let module_gitdir = self.git_dir().join("modules").join(rel_path);
        fs::create_dir_all(&module_gitdir).expect("create module gitdir");
        let _bare = Self::init_with(
            &module_gitdir,
            gix::create::Kind::Bare,
            Some(src.object_hash()),
        );
        copy_dir_recursive(
            &src.common_dir().join("objects"),
            &module_gitdir.join("objects"),
        );

        let rel_gitdir = relative_path_between(&child_dir, &module_gitdir);
        let rel_worktree = relative_path_between(&module_gitdir, &child_dir);
        fs::write(
            child_dir.join(".git"),
            format!("gitdir: {}\n", to_slash(&rel_gitdir)),
        )
        .expect("write submodule .git pointer");
        set_config_file(&module_gitdir.join("config"), "core", None, "bare", "false");
        set_config_file(
            &module_gitdir.join("config"),
            "core",
            None,
            "worktree",
            &to_slash(&rel_worktree),
        );

        let child = TestRepo::open(&child_dir);
        populate_cloned_refs_and_config(&src, &child, source);
        let child = child.reopen();
        child.checkout_head_force();

        let source_str = source.to_str().expect("utf8 submodule source path");
        let gitmodules = workdir.join(".gitmodules");
        set_config_file(&gitmodules, "submodule", Some(rel_path), "path", rel_path);
        set_config_file(&gitmodules, "submodule", Some(rel_path), "url", source_str);

        self.set_config("submodule", Some(rel_path), "url", source_str);
        self.set_config("submodule", Some(rel_path), "active", "true");

        self.stage_path(Path::new(".gitmodules"));
        let child_head = child.head_oid().expect("cloned submodule has HEAD");
        self.stage_entry(rel_path, Mode::COMMIT, child_head, 0);
        child
    }

    /// Stage the current HEAD of the submodule at `rel_path` in the parent index.
    pub(crate) fn stage_submodule_pointer(&self, rel_path: &str) -> ObjectId {
        let child = TestRepo::open(&self.workdir().join(rel_path));
        let oid = child.head_oid().expect("submodule has HEAD");
        self.stage_entry(rel_path, Mode::COMMIT, oid, 0);
        oid
    }

    /// Save a Git-compatible stash commit + reflog entry purely in Rust.
    pub(crate) fn save_stash(&self, message: &str, include_untracked: bool) -> ObjectId {
        let head_oid = self.head_oid().expect("stash requires HEAD commit");
        let branch = self
            .head_branch()
            .unwrap_or_else(|| "(no branch)".to_owned());
        let index_tree = self.write_tree_from_index();

        let index = open_index_or_empty(&self.repo).expect("open_index_or_empty");
        let workdir = self.workdir().to_path_buf();

        // Build worktree tree from current index paths read from disk
        let mut wt_entries: Vec<(Vec<u8>, EntryKind, ObjectId)> = Vec::new();
        for entry in index.entries() {
            if entry.stage_raw() != 0 {
                continue;
            }
            let rel_bytes = entry.path(&index).to_vec();
            let rel = std::str::from_utf8(&rel_bytes).expect("utf8 path");
            let full = workdir.join(rel);
            let Ok(meta) = fs::symlink_metadata(&full) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                let target = fs::read_link(&full).expect("read_link");
                let oid = self.write_blob(target.as_os_str().as_encoded_bytes());
                wt_entries.push((rel_bytes, EntryKind::Link, oid));
            } else if meta.file_type().is_dir() && entry.mode == Mode::COMMIT {
                wt_entries.push((rel_bytes, EntryKind::Commit, ObjectId::from(entry.id)));
            } else if meta.file_type().is_file() {
                let data = fs::read(&full).expect("read worktree file");
                let oid = self.write_blob(&data);
                let kind = if file_mode_from_meta(&meta) == Mode::FILE_EXECUTABLE {
                    EntryKind::BlobExecutable
                } else {
                    EntryKind::Blob
                };
                wt_entries.push((rel_bytes, kind, oid));
            }
        }
        let wt_tree = write_tree_bytes(&self.repo, &wt_entries);

        let sig = ("Test", "test@example.invalid", 1_700_000_000, 0);
        let index_commit = self.commit_with_time(
            None,
            sig,
            sig,
            &format!("index on {branch}: {message}\n"),
            index_tree,
            &[head_oid],
        );

        let mut parents = vec![head_oid, index_commit];
        let mut untracked_files = Vec::new();
        if include_untracked {
            let changes = collect_worktree_changes_gix(
                &self.repo,
                &index,
                &[],
                WorktreeScanOptions {
                    include_untracked: true,
                    recurse_untracked_dirs: true,
                    include_ignored: false,
                    recurse_ignored_dirs: false,
                    emit_tracked: false,
                    exclude_submodules: true,
                    thread_limit: Some(1),
                },
            )
            .expect("collect untracked for stash");
            let mut ut_entries = Vec::new();
            for change in changes {
                if !change.flags.is_wt_new() || change.is_intent_to_add {
                    continue;
                }
                let rel = std::str::from_utf8(&change.path).expect("utf8 untracked path");
                let full = workdir.join(rel);
                let Ok(meta) = fs::symlink_metadata(&full) else {
                    continue;
                };
                if meta.file_type().is_file() {
                    let data = fs::read(&full).expect("read untracked file");
                    let oid = self.write_blob(&data);
                    let kind = if file_mode_from_meta(&meta) == Mode::FILE_EXECUTABLE {
                        EntryKind::BlobExecutable
                    } else {
                        EntryKind::Blob
                    };
                    ut_entries.push((change.path.clone(), kind, oid));
                    untracked_files.push(full);
                } else if meta.file_type().is_symlink() {
                    let target = fs::read_link(&full).expect("read_link");
                    let oid = self.write_blob(target.as_os_str().as_encoded_bytes());
                    ut_entries.push((change.path.clone(), EntryKind::Link, oid));
                    untracked_files.push(full);
                }
            }
            if !ut_entries.is_empty() {
                let ut_tree = write_tree_bytes(&self.repo, &ut_entries);
                let ut_commit = self.commit_with_time(
                    None,
                    sig,
                    sig,
                    &format!("untracked files on {branch}: {message}\n"),
                    ut_tree,
                    &[],
                );
                parents.push(ut_commit);
            }
        }

        let stash_msg = format!("On {branch}: {message}");
        let stash_oid =
            self.commit_with_time(None, sig, sig, &format!("{stash_msg}\n"), wt_tree, &parents);

        let prev_oid = self
            .ref_oid("refs/stash")
            .unwrap_or_else(|| ObjectId::from(gix::ObjectId::null(self.object_hash())));
        // Write refs/stash directly and append reflog entry (ensuring reflog exists even when core.logAllRefUpdates is unset)
        let ref_path = self.common_dir().join("refs/stash");
        if let Some(parent) = ref_path.parent() {
            fs::create_dir_all(parent).expect("create refs dir");
        }
        fs::write(&ref_path, format!("{stash_oid}\n")).expect("write refs/stash");

        let log_path = self.common_dir().join("logs/refs/stash");
        if let Some(parent) = log_path.parent() {
            fs::create_dir_all(parent).expect("create logs/refs dir");
        }
        let mut log_bytes = fs::read(&log_path).unwrap_or_default();
        let line = format!(
            "{prev_oid} {stash_oid} Test <test@example.invalid> 1700000000 +0000\t{stash_msg}\n"
        );
        log_bytes.extend_from_slice(line.as_bytes());
        fs::write(&log_path, log_bytes).expect("append stash reflog");

        self.checkout_head_force();
        for path in untracked_files {
            let _ = fs::remove_file(path);
        }
        stash_oid
    }
}

fn write_tree_bytes(
    repo: &gix::Repository,
    entries: &[(Vec<u8>, EntryKind, ObjectId)],
) -> ObjectId {
    if entries.is_empty() {
        let id = repo
            .write_object(gix::objs::Tree::empty())
            .expect("write empty tree");
        return ObjectId::from(id.detach());
    }
    let empty = repo.empty_tree();
    let mut editor = empty.edit().expect("tree editor");
    for (path, kind, oid) in entries {
        editor
            .upsert(BString::from(path.as_slice()), *kind, oid.to_gix())
            .expect("upsert tree bytes");
    }
    ObjectId::from(editor.write().expect("write tree").detach())
}

fn collect_tree_entries(
    repo: &gix::Repository,
    tree_id: ObjectId,
    prefix: &[u8],
    out: &mut Vec<(Vec<u8>, ObjectId, Mode)>,
) {
    let tree = tree_id
        .to_gix()
        .attach(repo)
        .object()
        .expect("find tree object")
        .into_tree();
    for entry in tree.iter() {
        let entry = entry.expect("decode tree entry");
        let mut path = Vec::with_capacity(prefix.len() + 1 + entry.filename().len());
        if !prefix.is_empty() {
            path.extend_from_slice(prefix);
            path.push(b'/');
        }
        path.extend_from_slice(entry.filename());
        match entry.mode().kind() {
            EntryKind::Tree => {
                collect_tree_entries(repo, ObjectId::from(entry.oid().to_owned()), &path, out);
            }
            EntryKind::Blob => {
                out.push((path, ObjectId::from(entry.oid().to_owned()), Mode::FILE));
            }
            EntryKind::BlobExecutable => {
                out.push((
                    path,
                    ObjectId::from(entry.oid().to_owned()),
                    Mode::FILE_EXECUTABLE,
                ));
            }
            EntryKind::Link => {
                out.push((path, ObjectId::from(entry.oid().to_owned()), Mode::SYMLINK));
            }
            EntryKind::Commit => {
                out.push((path, ObjectId::from(entry.oid().to_owned()), Mode::COMMIT));
            }
        }
    }
}

fn populate_cloned_refs_and_config(src: &TestRepo, dst: &TestRepo, source_path: &Path) {
    let source_str = source_path.to_str().expect("utf8 source path");
    dst.add_remote("origin", source_str);

    // Copy all refs/heads/* from source into refs/remotes/origin/*
    if let Ok(platform) = src.gix().references()
        && let Ok(iter) = platform.prefixed("refs/heads/")
    {
        for reference in iter.flatten() {
            let full = reference.name().as_bstr().to_str_lossy().into_owned();
            if let Some(branch) = full.strip_prefix("refs/heads/")
                && let Some(id) = reference.try_id()
            {
                dst.set_ref(
                    &format!("refs/remotes/origin/{branch}"),
                    ObjectId::from(id.detach()),
                );
            }
        }
    }

    match read_head_gix(src.gix()).expect("read source HEAD") {
        GixHead::Attached { ref_name, oid } => {
            if let Some(branch) = ref_name
                .strip_prefix(b"refs/heads/")
                .and_then(|b| std::str::from_utf8(b).ok())
            {
                dst.set_ref(&format!("refs/remotes/origin/{branch}"), oid);
                dst.set_symbolic_ref(
                    "refs/remotes/origin/HEAD",
                    &format!("refs/remotes/origin/{branch}"),
                );
                dst.set_ref(&format!("refs/heads/{branch}"), oid);
                dst.set_head_symbolic(&format!("refs/heads/{branch}"));
                dst.set_branch_upstream(branch, "origin", &format!("refs/heads/{branch}"));
            } else {
                dst.set_head_detached(oid);
            }
        }
        GixHead::Detached { oid } => {
            dst.set_head_detached(oid);
        }
        GixHead::Unborn { ref_name } => {
            let ref_str = std::str::from_utf8(&ref_name).expect("utf8 unborn ref");
            dst.set_head_symbolic(ref_str);
        }
    }
    let _ = default_signature(0, 0);
    let _ = normalize_rel_path(Path::new(""));
}

fn copy_dir_recursive(src: &Path, dst: &Path) {
    if !src.exists() {
        return;
    }
    fs::create_dir_all(dst).expect("create dst dir");
    for entry in fs::read_dir(src).expect("read_dir") {
        let entry = entry.expect("dir entry");
        let ty = entry.file_type().expect("file_type");
        let dst_path = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &dst_path);
        } else if ty.is_file() {
            fs::copy(entry.path(), &dst_path).expect("copy file");
        }
    }
}

fn to_slash(path: &Path) -> String {
    path.to_str().expect("utf8 path").replace('\\', "/")
}
