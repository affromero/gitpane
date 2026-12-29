use std::path::PathBuf;

use crate::config::Config;
use crate::git::status::{RefsFingerprint, RepoStatus, WorktreeEntry};
use crate::session::backends::{AgentState, AgentStatus, LivePane};

use super::App;

pub(super) fn make_pane(handle: &str, cwd: PathBuf, focused: bool, app: Option<&str>) -> LivePane {
    LivePane {
        handle: handle.into(),
        cwd,
        label: Some(handle.into()),
        status: app.map(|name| AgentStatus {
            state: AgentState::Working,
            kind: None,
            app: Some(name.into()),
            title: None,
            message: None,
            progress: None,
        }),
        focused,
    }
}

pub(super) fn make_worktree(name: &str, path: PathBuf, branch: &str) -> WorktreeEntry {
    WorktreeEntry {
        name: name.into(),
        admin_dir: Default::default(),
        creation: Default::default(),
        path,
        branch: branch.into(),
        ahead: 0,
        behind: 0,
        default_branch_lag: None,
        base_branch_lag: None,
        bound_task_id: None,
        is_dirty: false,
        file_count: 0,
        has_dirty_submodules: false,
        has_unpushed_submodules: false,
        checkout_submodules: Vec::new(),
    }
}

pub(super) fn empty_status(branch: &str, worktree_info: Vec<WorktreeEntry>) -> RepoStatus {
    RepoStatus {
        branch: branch.into(),
        head_oid: None,
        files: Vec::new(),
        file_count_lower_bound: 0,
        ahead: 0,
        behind: 0,
        default_branch_lag: None,
        base_branch_lag: None,
        is_dirty: false,
        worktree_info,
        has_submodules: false,
        submodules: Vec::new(),
        checkout_submodules: Vec::new(),
        has_dirty_submodules: false,
        has_unpushed_submodules: false,
        fetch_failed: false,
        stashes: Vec::new(),
        refs: RefsFingerprint::default(),
    }
}

#[tokio::test]
async fn stale_liveness_probe_does_not_revert_event_applied_focus_or_cwd() {
    let dir = tempfile::tempdir().unwrap();
    let repo_a = dir.path().join("demo-web");
    let repo_b = dir.path().join("demo-cli");
    std::fs::create_dir_all(&repo_a).unwrap();
    std::fs::create_dir_all(&repo_b).unwrap();
    let repo_a = repo_a.canonicalize().unwrap();
    let repo_b = repo_b.canonicalize().unwrap();

    let mut config = Config::default();
    config.ui.show_liveness = true;
    let mut app = App::new(config).unwrap();
    app.repo_list
        .sync_paths(vec![repo_a.clone(), repo_b.clone()]);
    app.repo_list.select_repo_row(0);

    // Baseline probe: pane A focused in repo_a, pane B unfocused in repo_a.
    app.complete_liveness_probe(Ok(vec![
        make_pane("block:a", repo_a.clone(), true, None),
        make_pane("block:b", repo_a.clone(), false, None),
    ]));
    assert_eq!(app.repo_list.selected_repo().unwrap().path, repo_a);

    // Simulate a probe started at the current event generation.
    app.liveness_probe_in_flight = true;
    app.tasks.liveness_probe_gen = app.tasks.rex_event_gen;

    // While the probe is in flight, real-time events switch focus to B and cd B to repo_b.
    app.apply_rex_focus_changed(Some("block:b".into()));
    app.apply_rex_pane_process_changed("block:b".into(), Some(repo_b.clone()), Some("zsh".into()));
    assert_eq!(app.repo_list.selected_repo().unwrap().path, repo_b);

    // The stale probe now returns with A focused and B still in repo_a.
    // Reconcile must preserve B's focus and repo_b cwd rather than oscillating back to A.
    app.complete_liveness_probe(Ok(vec![
        make_pane("block:a", repo_a.clone(), true, None),
        make_pane("block:b", repo_a.clone(), false, None),
    ]));
    assert_eq!(app.repo_list.selected_repo().unwrap().path, repo_b);
    let pane_b = app
        .repo_list
        .live_panes()
        .iter()
        .find(|p| p.handle == "block:b")
        .unwrap();
    assert!(pane_b.focused);
    assert_eq!(pane_b.cwd, repo_b);
    // Because events arrived while the stale probe ran, a follow-up probe was kicked off.
    assert!(app.liveness_probe_in_flight);
}

#[tokio::test]
async fn unknown_block_process_event_does_not_leak_activity_probes_and_rate_limits_probes() {
    let dir = tempfile::tempdir().unwrap();
    let repo_a = dir.path().join("demo-web");
    std::fs::create_dir_all(&repo_a).unwrap();
    let repo_a = repo_a.canonicalize().unwrap();

    let mut config = Config::default();
    config.ui.show_liveness = true;
    let mut app = App::new(config).unwrap();
    app.repo_list.sync_paths(vec![repo_a.clone()]);
    app.complete_liveness_probe(Ok(vec![make_pane(
        "block:local",
        repo_a.clone(),
        true,
        None,
    )]));

    // Unknown (e.g. remote-host) block arrives while a probe is already in flight.
    app.liveness_probe_in_flight = true;
    app.tasks.liveness_probe_pending = false;
    app.apply_rex_pane_process_changed(
        "block:remote".into(),
        Some(PathBuf::from("/remote/repo")),
        Some("cargo".into()),
    );
    assert!(
        !app.tasks.activity_probes.contains_key("block:remote"),
        "unknown blocks must not insert into activity_probes"
    );
    assert!(
        app.tasks.liveness_probe_pending,
        "first unseen block should schedule one liveness probe"
    );

    // A second immediate event for the same unknown block is rate-limited.
    app.tasks.liveness_probe_pending = false;
    app.apply_rex_pane_process_changed(
        "block:remote".into(),
        Some(PathBuf::from("/remote/repo2")),
        Some("rustc".into()),
    );
    assert!(
        !app.tasks.liveness_probe_pending,
        "repeated unknown block events inside cooldown must not storm probes"
    );
    assert!(!app.tasks.activity_probes.contains_key("block:remote"));

    // Known block with cwd: None updates foreground command without losing its cwd.
    app.apply_rex_pane_process_changed("block:local".into(), None, Some("cargo".into()));
    assert_eq!(
        app.tasks
            .activity_probes
            .get("block:local")
            .and_then(|p| p.foreground_command.as_deref()),
        Some("cargo")
    );
    assert_eq!(app.repo_list.live_panes()[0].cwd, repo_a);

    // When a later probe drops block:local, its activity_probes entry is pruned.
    app.complete_liveness_probe(Ok(Vec::new()));
    assert!(!app.tasks.activity_probes.contains_key("block:local"));
}

#[tokio::test]
async fn unknown_focus_block_preserves_follow_state_and_queues_pending_probe() {
    let dir = tempfile::tempdir().unwrap();
    let repo_a = dir.path().join("demo-web");
    std::fs::create_dir_all(&repo_a).unwrap();
    let repo_a = repo_a.canonicalize().unwrap();

    let mut config = Config::default();
    config.ui.show_liveness = true;
    let mut app = App::new(config).unwrap();
    app.repo_list.sync_paths(vec![repo_a.clone()]);
    app.complete_liveness_probe(Ok(vec![make_pane("block:a", repo_a.clone(), true, None)]));
    assert!(app.tasks.last_followed_pane.is_some());

    app.liveness_probe_in_flight = true;
    app.tasks.liveness_probe_pending = false;
    app.apply_rex_focus_changed(Some("block:brand-new".into()));

    assert!(
        app.tasks.last_followed_pane.is_some(),
        "focusing an unknown new pane must not wipe follow state before the probe returns"
    );
    assert!(app.tasks.liveness_probe_pending);
    assert!(app.repo_list.live_panes()[0].focused);
}

#[tokio::test]
async fn repo_follow_respects_modals_unmatched_cwd_nested_worktree_and_self_pane() {
    let dir = tempfile::tempdir().unwrap();
    let repo_a = dir.path().join("demo-web");
    let nested_wt = repo_a.join(".worktrees").join("feat-nested");
    let repo_b = dir.path().join("demo-cli");
    let unrelated = dir.path().join("scratch");
    std::fs::create_dir_all(&nested_wt).unwrap();
    std::fs::create_dir_all(&repo_b).unwrap();
    std::fs::create_dir_all(&unrelated).unwrap();
    let repo_a = repo_a.canonicalize().unwrap();
    let nested_wt = nested_wt.canonicalize().unwrap();
    let repo_b = repo_b.canonicalize().unwrap();
    let unrelated = unrelated.canonicalize().unwrap();

    let mut config = Config::default();
    config.ui.show_liveness = true;
    let mut app = App::new(config).unwrap();
    app.repo_list
        .sync_paths(vec![repo_a.clone(), repo_b.clone()]);
    app.repo_list.update_status(
        0,
        empty_status(
            "main",
            vec![make_worktree(
                "feat-nested",
                nested_wt.clone(),
                "feat-nested",
            )],
        ),
    );
    app.repo_list.select_repo_row(0);

    // 1. Open modal dialog blocks repo auto-follow until dismissed.
    app.confirm_dialog.visible = true;
    app.complete_liveness_probe(Ok(vec![make_pane("block:b", repo_b.clone(), true, None)]));
    assert_eq!(app.repo_list.selected_repo().unwrap().path, repo_a);

    app.confirm_dialog.visible = false;
    app.follow_focused_pane_repo();
    assert_eq!(app.repo_list.selected_repo().unwrap().path, repo_b);

    // 2. Focused pane in an unrelated directory leaves current selection intact.
    app.complete_liveness_probe(Ok(vec![make_pane("block:u", unrelated, true, None)]));
    assert_eq!(app.repo_list.selected_repo().unwrap().path, repo_b);

    // 3. Worktree nested inside its parent repo wins via longest prefix.
    app.complete_liveness_probe(Ok(vec![make_pane(
        "block:wt",
        nested_wt.clone(),
        true,
        None,
    )]));
    assert_eq!(
        app.active_worktree.as_ref().map(|aw| aw.path.as_path()),
        Some(nested_wt.as_path())
    );

    // 4. Focused self pane (app == "gitpane") does not hijack selection.
    app.complete_liveness_probe(Ok(vec![make_pane(
        "block:self",
        repo_b.clone(),
        true,
        Some("gitpane"),
    )]));
    assert_eq!(
        app.active_worktree.as_ref().map(|aw| aw.path.as_path()),
        Some(nested_wt.as_path())
    );
}
