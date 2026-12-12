use std::path::Path;

use tempfile::TempDir;

use crate::git::ObjectId;
use crate::git::test_fixture::TestRepo;

pub(in crate::git::status) fn commit_index(repo: &TestRepo, message: &str) -> ObjectId {
    repo.commit_index(message)
}

pub(in crate::git::status) fn init_temp_repo() -> (TempDir, TestRepo) {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::init(tmp.path());

    // Create initial commit so HEAD exists
    commit_index(&repo, "Initial commit");

    (tmp, repo)
}

/// Helper: creates a temp repo with a submodule, returns (parent_tmp, sub_source_tmp, sub_repo)
pub(in crate::git::status) fn init_repo_with_submodule() -> (TempDir, TempDir, TestRepo) {
    let (tmp, repo) = init_temp_repo();

    let sub_source = TempDir::new().unwrap();
    let sub_repo = TestRepo::init(sub_source.path());
    sub_repo.commit_file("lib.rs", "fn hello() {}", "init sub");

    repo.add_submodule(sub_source.path(), "my-sub");
    commit_index(&repo, "add submodule");

    (tmp, sub_source, sub_repo)
}

pub(in crate::git::status) fn stage_submodule_pointer(parent_path: &Path, sub_dirname: &str) {
    let repo = TestRepo::open(parent_path);
    repo.stage_submodule_pointer(sub_dirname);
}

/// Adds a new commit on top of the submodule's current HEAD without pushing.
/// Updates HEAD (works whether HEAD is detached or on a branch).
/// Returns the new commit oid.
pub(in crate::git::status) fn add_unpushed_commit_in_sub(
    parent_path: &Path,
    sub_dirname: &str,
) -> ObjectId {
    let sub_repo = TestRepo::open(&parent_path.join(sub_dirname));
    sub_repo.commit_file("extra.rs", "fn extra() {}", "unpushed work")
}

pub(in crate::git::status) fn add_commit_on_head(
    repo: &TestRepo,
    file: &str,
    contents: &str,
) -> ObjectId {
    repo.commit_file(file, contents, &format!("Add {file}"))
}
