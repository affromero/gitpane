use super::*;

#[test]
fn pointer_comparison_expires_when_submodule_diagnostics_change() {
    if !crate::git::git_test_available() {
        return;
    }
    let (_temp, path, repo, scope) = setup();
    let (_source_temp, source, _source_repo, _) = setup();
    let result = crate::git::process::git_command(&path)
        .args(["-c", "protocol.file.allow=always", "submodule", "add", "--"])
        .arg(&source)
        .arg("child")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    commit(&repo);

    let child_path = path.join("child");
    let child = TestRepo::open(&child_path);
    std::fs::write(child_path.join("seed"), "child change").unwrap();
    child.stage_path(Path::new("seed"));
    commit(&child);
    repo.stage_submodule_pointer("child");

    let selected = request(&path, "child", "index");
    let before = selected.record["submodule"]["head"].clone();
    let snapshot = compare(
        &scope,
        CompareRequest {
            repo: selected.repo.clone(),
            record: selected.record.clone(),
            expected_repo_identity: selected.expected_repo_identity.clone(),
        },
        &SubmoduleConfig::default(),
    )
    .unwrap();
    let oid = child.head_oid().unwrap();
    child.create_branch("different-name", oid);
    child.set_head_symbolic("refs/heads/different-name");
    assert_eq!(child.head_oid(), Some(oid));
    let after = changes::current_record(
        &crate::git::open_gix(&path).unwrap(),
        &SubmoduleConfig::default(),
        "child",
        "index",
    )
    .unwrap()
    .unwrap();
    assert_ne!(after["submodule"]["head"], before);
    assert_eq!(
        read(&scope, &selected, &snapshot, "index")
            .unwrap_err()
            .code,
        "stale_target"
    );
}
