use super::*;

#[cfg(target_os = "macos")]
#[test]
fn watcher_open_file_allowance_respects_current_hard_and_automatic_limits() {
    assert_eq!(watcher_nofile_target(256, 20_000, 10), None);
    assert_eq!(watcher_nofile_target(256, 20_000, 20), Some(480));
    assert_eq!(watcher_nofile_target(256, 512, 100), Some(512));
    assert_eq!(
        watcher_nofile_target(256, libc::RLIM_INFINITY, usize::MAX),
        Some(16_384)
    );
    assert_eq!(
        watcher_nofile_target(20_000, libc::RLIM_INFINITY, usize::MAX),
        None
    );
}

#[tokio::test]
async fn failed_batch_path_does_not_drop_valid_watches_on_either_side() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let first = root.join("first");
    let missing = root.join("missing");
    let last = root.join("last");
    std::fs::create_dir(&first).unwrap();
    std::fs::create_dir(&last).unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let config = notify_debouncer_full::Config::default().with_timeout(Duration::from_millis(20));
    let mut debouncer = new_debouncer_opt::<_, RecommendedWatcher, NoCache>(
        config,
        move |events: DebounceEventResult| {
            if let Ok(events) = events {
                for path in events.into_iter().flat_map(|event| event.event.paths) {
                    let _ = tx.send(path);
                }
            }
        },
        NoCache,
    )
    .unwrap();
    let ops = [&first, &missing, &last]
        .into_iter()
        .map(PathOp::watch_non_recursive)
        .collect();
    install_watches(&mut debouncer, ops, &HashSet::new()).unwrap();

    let mut pending = HashSet::from([first.as_path(), last.as_path()]);
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut writes = tokio::time::interval(Duration::from_millis(100));
        let mut generation = 0;
        while !pending.is_empty() {
            tokio::select! {
                _ = writes.tick() => {
                    generation += 1;
                    for dir in &pending {
                        std::fs::write(dir.join("changed"), generation.to_string()).unwrap();
                    }
                }
                Some(path) = rx.recv() => {
                    // Some backends also emit directory-level events.
                    pending.retain(|dir| !path.starts_with(dir));
                }
            }
        }
    })
    .await
    .expect("both valid registrations must emit filesystem changes");
}

#[cfg(windows)]
#[test]
fn ordinary_windows_events_keep_canonical_repository_identity() {
    let owner = PathBuf::from(r"\\?\C:\repos\project");
    let metadata = vec![RepoMetadata {
        owner: owner.clone(),
        git_dir: owner.join(".git"),
        common_dir: owner.join(".git"),
    }];
    assert_eq!(
        metadata_owners(
            Path::new("C:/repos/project/.git/refs/heads/main"),
            &metadata
        ),
        Some(HashSet::from([owner.clone()]))
    );
    assert_eq!(
        classify(
            Path::new("C:/repos/project/source.rs"),
            std::slice::from_ref(&owner),
            &[],
            &HashSet::new()
        ),
        Classification::Repo(owner)
    );
    assert_eq!(
        classify(
            Path::new(r"\\?\C:\repos\new-repo"),
            &[],
            &[PathBuf::from("C:/repos")],
            &HashSet::new()
        ),
        Classification::RootDir
    );
}

fn commit_empty(repo: &git2::Repository, message: &str) -> git2::Oid {
    let sig = git2::Signature::now("Test", "test@example.test").unwrap();
    let tree_id = repo.index().unwrap().write_tree().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let parent = repo.head().ok().and_then(|head| head.peel_to_commit().ok());
    repo.commit(
        Some("HEAD"),
        &sig,
        &sig,
        message,
        &tree,
        &parent.iter().collect::<Vec<_>>(),
    )
    .unwrap()
}

fn linked_repos() -> (tempfile::TempDir, git2::Repository, git2::Repository) {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let main = git2::Repository::init(root.join("main")).unwrap();
    commit_empty(&main, "Initial");
    let linked_path = root.join("linked");
    main.worktree("linked", &linked_path, None).unwrap();
    let linked = git2::Repository::open(linked_path).unwrap();
    (tmp, main, linked)
}

#[test]
fn worktree_private_metadata_refreshes_its_owner() {
    let (_tmp, main, linked) = linked_repos();
    let main_path = main.workdir().unwrap().to_path_buf();
    let linked_path = linked.workdir().unwrap().to_path_buf();
    let metadata = vec![
        RepoMetadata::resolve(&main_path).unwrap(),
        RepoMetadata::resolve(&linked_path).unwrap(),
    ];
    for name in ["HEAD", "index", "MERGE_HEAD", "refs/worktree/private"] {
        assert_eq!(
            metadata_owners(&linked.path().join(name), &metadata),
            Some(HashSet::from([linked_path.clone()])),
            "private {name} must refresh the linked worktree"
        );
    }
    assert_eq!(
        metadata_owners(&main.path().join("HEAD"), &metadata),
        Some(HashSet::from([main_path]))
    );
}

#[test]
fn shared_refs_refresh_every_tracked_worktree() {
    let (_tmp, main, linked) = linked_repos();
    let paths = [main.workdir().unwrap(), linked.workdir().unwrap()];
    let metadata: Vec<_> = paths
        .iter()
        .map(|path| RepoMetadata::resolve(path).unwrap())
        .collect();
    let expected: HashSet<_> = paths.iter().map(|path| path.to_path_buf()).collect();
    for name in ["refs/heads/main", "refs/tags/v1", "packed-refs"] {
        assert_eq!(
            metadata_owners(&main.commondir().join(name), &metadata),
            Some(expected.clone()),
            "shared {name} must refresh all owners"
        );
    }
    for name in ["objects/ab/object", "logs/HEAD", "index.lock"] {
        assert_eq!(
            metadata_owners(&main.commondir().join(name), &metadata),
            Some(HashSet::new()),
            "metadata noise {name} must not become a worktree edit"
        );
    }
    assert_eq!(
        metadata_owners(&paths[0].join("source.rs"), &metadata),
        None
    );
}

#[tokio::test]
async fn pinned_worktree_refreshes_after_private_head_and_shared_ref_changes() {
    let (_tmp, main, linked) = linked_repos();
    let first = main.head().unwrap().target().unwrap();
    let second = commit_empty(&main, "Second");
    let main_path = main.workdir().unwrap().to_path_buf();
    let linked_path = linked.workdir().unwrap().to_path_buf();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let watcher =
        RepoWatcher::new(std::slice::from_ref(&linked_path), &[], 20, tx, &[], false).unwrap();

    // Repeat only metadata writes while awaiting an OS event. This gives
    // the watcher time to become ready without assuming a fixed delay or
    // producing worktree-file events that could mask missing gitdir watches.
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut writes = tokio::time::interval(Duration::from_millis(100));
        let mut target = first;
        loop {
            tokio::select! {
                _ = writes.tick() => {
                    target = if target == first { second } else { first };
                    linked.set_head_detached(target).unwrap();
                }
                event = rx.recv() => {
                    if matches!(event, Some(Event::RepoChanged(path)) if path == linked_path) {
                        break;
                    }
                }
            }
        }
    })
    .await
    .expect("a pinned worktree must refresh after its private HEAD moves");
    drop(watcher);

    let paths = [main_path, linked_path];
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let _watcher = RepoWatcher::new(&paths, &[], 20, tx, &[], false).unwrap();
    let mut remaining: HashSet<_> = paths.into_iter().collect();
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut writes = tokio::time::interval(Duration::from_millis(100));
        let mut target = first;
        while !remaining.is_empty() {
            tokio::select! {
                _ = writes.tick() => {
                    target = if target == first { second } else { first };
                    main.reference("refs/heads/shared", target, true, "update").unwrap();
                }
                event = rx.recv() => {
                    if let Some(Event::RepoChanged(path)) = event {
                        remaining.remove(&path);
                    }
                }
            }
        }
    })
    .await
    .expect("a shared branch update must refresh every tracked worktree");
}

fn s(p: &str) -> PathBuf {
    PathBuf::from(p)
}

fn exclude(set: &[&str]) -> HashSet<String> {
    set.iter().map(|s| s.to_string()).collect()
}

#[test]
fn classify_routes_inside_known_repo() {
    let repos = vec![s("/Code/repo-a")];
    let roots = vec![s("/Code")];
    let r = classify(
        &s("/Code/repo-a/src/main.rs"),
        &repos,
        &roots,
        &exclude(&[]),
    );
    assert_eq!(r, Classification::Repo(s("/Code/repo-a")));
}

#[test]
fn classify_emits_root_change_for_direct_child_of_root() {
    let repos: Vec<PathBuf> = vec![];
    let roots = vec![s("/Code")];
    let r = classify(&s("/Code/new-repo"), &repos, &roots, &exclude(&[]));
    assert_eq!(r, Classification::RootDir);
}

#[test]
fn classify_ignores_deeply_nested_path_outside_known_repos() {
    // This is the FSEvents-on-macOS case: NonRecursive root watching may
    // still deliver events for deeper paths. We want them dropped.
    let repos: Vec<PathBuf> = vec![];
    let roots = vec![s("/Code")];
    let r = classify(
        &s("/Code/unknown-dir/deep/file.txt"),
        &repos,
        &roots,
        &exclude(&[]),
    );
    assert_eq!(r, Classification::Ignore);
}

#[test]
fn classify_ignores_root_dir_itself() {
    let repos: Vec<PathBuf> = vec![];
    let roots = vec![s("/Code")];
    let r = classify(&s("/Code"), &repos, &roots, &exclude(&[]));
    // /Code has no parent equal to a root → Ignore.
    assert_eq!(r, Classification::Ignore);
}

#[test]
fn classify_ignores_excluded_components() {
    let repos = vec![s("/Code/repo-a")];
    let roots = vec![s("/Code")];
    let r = classify(
        &s("/Code/repo-a/node_modules/foo.js"),
        &repos,
        &roots,
        &exclude(&["node_modules"]),
    );
    assert_eq!(r, Classification::Ignore);
}

#[test]
fn classify_keeps_meaningful_git_files() {
    let repos = vec![s("/Code/repo-a")];
    let roots = vec![s("/Code")];
    let r = classify(&s("/Code/repo-a/.git/HEAD"), &repos, &roots, &exclude(&[]));
    assert_eq!(r, Classification::Repo(s("/Code/repo-a")));
}

#[test]
fn classify_drops_git_internals() {
    let repos = vec![s("/Code/repo-a")];
    let roots = vec![s("/Code")];
    let r = classify(
        &s("/Code/repo-a/.git/objects/ab/cdef"),
        &repos,
        &roots,
        &exclude(&[]),
    );
    assert_eq!(r, Classification::Ignore);
}

#[test]
fn classify_prefers_repo_match_over_root_match() {
    // A path that's both inside a known repo and a direct child of a
    // root should route to the repo, not trigger a rescan.
    let repos = vec![s("/Code/repo-a")];
    let roots = vec![s("/Code")];
    let r = classify(&s("/Code/repo-a"), &repos, &roots, &exclude(&[]));
    assert_eq!(r, Classification::Repo(s("/Code/repo-a")));
}

#[test]
fn walk_keeps_root_even_if_name_is_excluded() {
    // The repo root is user-tracked; never drop it for matching an
    // exclude name like "target".
    let ex = exclude(&["target"]);
    assert!(should_keep_walk_entry(false, 0, Some("target"), &ex));
}

#[test]
fn walk_skips_symlinks() {
    // Wine prefix's `dosdevices/z:` is a symlink to `/`; never descend.
    let ex = exclude(&[]);
    assert!(!should_keep_walk_entry(true, 3, Some("z:"), &ex));
}

#[test]
fn walk_skips_excluded_dir_names_below_root() {
    let ex = exclude(&["node_modules", "target"]);
    assert!(!should_keep_walk_entry(false, 1, Some("node_modules"), &ex));
    assert!(!should_keep_walk_entry(false, 2, Some("target"), &ex));
}

#[test]
fn walk_keeps_ordinary_subdir() {
    let ex = exclude(&["node_modules"]);
    assert!(should_keep_walk_entry(false, 1, Some("src"), &ex));
}

#[test]
fn walk_prunes_dot_git_below_root() {
    // .git is watched selectively by watch_git_metadata, never through the
    // working-tree walk (which would otherwise install watches across all
    // of .git/objects).
    let ex = exclude(&[]);
    assert!(!should_keep_walk_entry(false, 1, Some(".git"), &ex));
}

#[test]
#[cfg(unix)]
fn walk_excludes_symlink_subtree_on_real_fs() {
    // End-to-end: build a tree with a symlink whose target is a dir we
    // can't list (simulated with a regular dir we then mark unreadable
    // is unreliable, so we just check the symlink itself is skipped).
    use std::os::unix::fs::symlink;
    let tmp = tempfile::TempDir::new().unwrap();
    let root = tmp.path();
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::create_dir(root.join("dosdevices")).unwrap();
    // Point at the tempdir itself — a real-world wine prefix points to
    // `/`. We just need walkdir to encounter a symlinked dir.
    symlink(root, root.join("dosdevices").join("z:")).unwrap();

    let ex: Arc<HashSet<String>> = Arc::new(HashSet::new());
    let visited = watch_dirs(root, &ex);
    assert!(visited.contains(&root.to_path_buf()));
    assert!(visited.contains(&root.join("src")));
    assert!(visited.contains(&root.join("dosdevices")));

    let symlink_path = root.join("dosdevices").join("z:");
    assert!(
        !visited.iter().any(|p| p == &symlink_path),
        "symlink should be skipped, got {visited:?}"
    );
    // And we definitely didn't recurse through it back into ourselves.
    assert!(
        !visited
            .iter()
            .any(|p| p.starts_with(&symlink_path) && p != &symlink_path),
        "no descendant of symlink should be visited, got {visited:?}"
    );
}

#[test]
fn watch_dirs_respects_gitignore() {
    if !crate::git::git_test_available() {
        return;
    }
    // `ignore` only applies .gitignore inside a real git repo (require_git
    // defaults to true), so we actually `git init` rather than fake `.git`.
    let tmp = tempfile::TempDir::new().unwrap();
    let root = tmp.path();
    let initialized = crate::git::process::git_command(root)
        .args(["init", "-q"])
        .status()
        .expect("run git init");
    assert!(initialized.success(), "git init failed: {initialized}");

    std::fs::write(root.join(".gitignore"), "data/\n").unwrap();
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::create_dir_all(root.join("data").join("huge")).unwrap();

    let dirs = watch_dirs(root, &Arc::new(HashSet::new()));
    let has_component = |needle: &str| {
        dirs.iter()
            .any(|d| d.components().any(|c| c.as_os_str() == needle))
    };

    assert!(
        dirs.iter().any(|d| d.as_path() == root),
        "repo root must be watched: {dirs:?}"
    );
    assert!(
        has_component("src"),
        "tracked dir src must be watched: {dirs:?}"
    );
    assert!(
        !has_component("data"),
        "gitignored data/ must NOT be watched: {dirs:?}"
    );
    assert!(
        !has_component(".git"),
        ".git must be excluded from the working-tree walk: {dirs:?}"
    );
}

#[test]
fn router_routes_nested_pinned_repo_and_worktree_metadata_regardless_of_order() {
    let parent = s("/Code/parent");
    let nested = s("/Code/parent/libs/child");
    let repos = vec![parent.clone(), nested.clone()];
    let roots = vec![s("/Code")];

    assert_eq!(
        classify(
            &s("/Code/parent/libs/child/src/lib.rs"),
            &repos,
            &roots,
            &exclude(&[]),
        ),
        Classification::Repo(nested.clone())
    );

    let (_tmp, main, linked) = linked_repos();
    let main_path = main.workdir().unwrap().to_path_buf();
    let linked_path = linked.workdir().unwrap().to_path_buf();
    let metadata = vec![
        RepoMetadata::resolve(&main_path).unwrap(),
        RepoMetadata::resolve(&linked_path).unwrap(),
    ];
    let router = WatchRouter::new(
        &metadata,
        &[
            parent.clone(),
            nested.clone(),
            main_path.clone(),
            linked_path.clone(),
        ],
        &roots,
        Arc::new(exclude(&["target"])),
    );

    let mut affected = HashSet::new();
    let mut roots_changed = false;
    router.route(
        &s("/Code/parent/libs/child/src/lib.rs"),
        &mut affected,
        &mut roots_changed,
    );
    assert_eq!(affected, HashSet::from([nested]));
    assert!(!roots_changed);

    affected.clear();
    router.route(
        &linked.path().join("HEAD"),
        &mut affected,
        &mut roots_changed,
    );
    assert_eq!(affected, HashSet::from([linked_path.clone()]));

    affected.clear();
    router.route(
        &main.commondir().join("refs/heads/main"),
        &mut affected,
        &mut roots_changed,
    );
    assert_eq!(affected, HashSet::from([main_path, linked_path]));

    affected.clear();
    router.route(
        &main.commondir().join("objects/ab/cd"),
        &mut affected,
        &mut roots_changed,
    );
    assert!(affected.is_empty());

    router.route(&s("/Code/brand-new"), &mut affected, &mut roots_changed);
    assert!(roots_changed);
}
