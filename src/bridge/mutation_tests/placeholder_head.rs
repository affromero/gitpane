use std::path::Path;

use serde_json::json;
use tempfile::TempDir;

use super::super::{mutation, scope::Scope};
use crate::git::test_fixture::TestRepo;

#[test]
fn placeholder_head_rejects_sync_as_stale_and_supports_file_preview() {
    let temp = TempDir::new().unwrap();
    let repo_dir = temp.path().join("repo");
    std::fs::create_dir(&repo_dir).unwrap();
    let repo = TestRepo::init(&repo_dir);
    std::fs::write(repo_dir.join("added.txt"), "staged\n").unwrap();
    repo.stage_path(Path::new("added.txt"));
    repo.set_head_symbolic("refs/heads/.invalid");

    let canonical = repo_dir.canonicalize().unwrap();
    let err = mutation::verify_sync_head(&canonical, Some("main"), &"0".repeat(40)).unwrap_err();
    assert_eq!(err.code, "stale_target");

    let scope = Scope::new(vec![canonical.clone()]).unwrap();
    let preview = mutation::file_action_preview(
        &scope,
        serde_json::from_value(json!({
            "repo": canonical,
            "path": "added.txt",
            "operation": "discard",
        }))
        .unwrap(),
    )
    .unwrap();
    assert!(preview["token"].as_str().is_some_and(|t| !t.is_empty()));

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("added.txt", repo_dir.join("link")).unwrap();
        let link = mutation::working_symlink(
            &scope,
            serde_json::from_value(json!({
                "repo": canonical,
                "path": "link",
            }))
            .unwrap(),
        )
        .unwrap();
        assert_eq!(link["target"], "added.txt");
    }
}
