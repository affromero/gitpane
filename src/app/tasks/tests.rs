use std::path::PathBuf;

use crate::app::{App, AuxPanel, FocusPanel};
use crate::config::Config;
use crate::repo_id::RepoId;
use crate::tasks::{TaskFilter, TaskItem, TaskList, TaskReadiness};

fn make_app_with_repo(path: PathBuf) -> App {
    let config = Config {
        root_dirs: Vec::new(),
        ..Default::default()
    };
    let mut app = App::new(config).unwrap();
    app.repo_list.sync_paths(vec![path]);
    app.repo_list.select_repo_row(0);
    app
}

fn sample_ready_task() -> TaskList {
    TaskList {
        provider: "beads".into(),
        items: vec![TaskItem {
            id: "demo-1".into(),
            title: "Build task panel".into(),
            status: "open".into(),
            readiness: TaskReadiness::Ready,
            priority: Some(1),
            issue_type: Some("feature".into()),
            assignee: None,
            updated_at: "2026-12-17".into(),
            blocked_by: Vec::new(),
            dependency_count: 0,
            dependent_count: 0,
            comment_count: 0,
        }],
    }
}

#[tokio::test]
async fn aux_panel_switches_cleanly_between_tasks_and_github() {
    let tmp = tempfile::TempDir::new().unwrap();
    let repo_dir = tmp.path().join("repo");
    std::fs::create_dir_all(repo_dir.join(".git")).unwrap();
    std::fs::create_dir_all(repo_dir.join(".beads")).unwrap();

    let mut app = make_app_with_repo(repo_dir);
    let repo_id = RepoId(app.repo_list.repos[0].path.clone());

    assert_eq!(app.active_aux_panel(), None);

    // Pressing `T` forces the Tasks panel open.
    app.toggle_tasks_panel();
    assert_eq!(app.active_aux_panel(), Some(AuxPanel::Tasks));

    // Pressing `=` while Tasks is open switches the 4th slot to GitHub.
    app.toggle_github_panel();
    assert_eq!(app.active_aux_panel(), Some(AuxPanel::GitHub));

    // Pressing `=` again hides the 4th panel rather than snapping back to Tasks.
    app.toggle_github_panel();
    assert_eq!(app.active_aux_panel(), None);

    // Pressing `T` opens Tasks, and pressing `T` again hides it and moves focus off Tasks.
    app.toggle_tasks_panel();
    app.focus = FocusPanel::Tasks;
    assert_eq!(app.active_aux_panel(), Some(AuxPanel::Tasks));
    app.toggle_tasks_panel();
    assert_eq!(app.active_aux_panel(), None);
    assert_eq!(app.focus, FocusPanel::Graph);

    // Receiving active tasks auto-shows the Tasks panel when not manually overridden.
    app.tasks_touch_selection();
    app.tasks.cache.remove(&repo_id);
    let state = app.tasks.cache.entry(repo_id.clone()).or_default();
    let generation = state
        .begin_request(TaskFilter::Active, true, std::time::Instant::now())
        .unwrap();
    app.apply_tasks_fetched(repo_id, generation, Ok(sample_ready_task()));
    assert_eq!(app.active_aux_panel(), Some(AuxPanel::Tasks));
}

#[tokio::test]
async fn worktree_badges_and_closed_task_attention_triage() {
    use crate::action::Action;
    use crate::components::Component;
    use crate::git::status::{RefsFingerprint, RepoStatus, WorktreeEntry};
    use ratatui::{Terminal, backend::TestBackend};

    let tmp = tempfile::TempDir::new().unwrap();
    let repo_dir = tmp.path().join("repo");
    std::fs::create_dir_all(repo_dir.join(".git")).unwrap();
    std::fs::create_dir_all(repo_dir.join(".beads")).unwrap();

    let wt_active_path = tmp.path().join("repo-wt-active");
    let wt_closed_path = tmp.path().join("repo-wt-closed");

    let mut app = make_app_with_repo(repo_dir);
    let repo_id = RepoId(app.repo_list.repos[0].path.clone());

    let status = RepoStatus {
        branch: "main".into(),
        head_oid: None,
        files: Vec::new(),
        file_count_lower_bound: 0,
        ahead: 0,
        behind: 0,
        default_branch_lag: None,
        base_branch_lag: None,
        is_dirty: false,
        worktree_info: vec![
            WorktreeEntry {
                name: "wt-active".into(),
                path: wt_active_path.clone(),
                branch: "custom-active-branch".into(),
                ahead: 1,
                behind: 0,
                default_branch_lag: None,
                base_branch_lag: None,
                bound_task_id: Some("bd-111".into()),
                is_dirty: false,
                file_count: 0,
                has_dirty_submodules: false,
                has_unpushed_submodules: false,
                checkout_submodules: Vec::new(),
            },
            WorktreeEntry {
                name: "wt-closed".into(),
                path: wt_closed_path.clone(),
                branch: "bd-222-finished".into(),
                ahead: 2,
                behind: 0,
                default_branch_lag: None,
                base_branch_lag: None,
                bound_task_id: None,
                is_dirty: false,
                file_count: 0,
                has_dirty_submodules: false,
                has_unpushed_submodules: false,
                checkout_submodules: Vec::new(),
            },
        ],
        has_submodules: false,
        submodules: Vec::new(),
        checkout_submodules: Vec::new(),
        has_dirty_submodules: false,
        has_unpushed_submodules: false,
        fetch_failed: false,
        stashes: Vec::new(),
        refs: RefsFingerprint::default(),
    };
    app.repo_list.update_status(0, status);

    let state = app.tasks.cache.entry(repo_id.clone()).or_default();
    let generation = state
        .begin_request(TaskFilter::All, true, std::time::Instant::now())
        .unwrap();
    app.apply_tasks_fetched(
        repo_id,
        generation,
        Ok(TaskList {
            provider: "beads".into(),
            items: vec![
                TaskItem {
                    id: "bd-111".into(),
                    title: "Active work".into(),
                    status: "in_progress".into(),
                    readiness: TaskReadiness::InProgress,
                    priority: Some(1),
                    issue_type: None,
                    assignee: None,
                    updated_at: String::new(),
                    blocked_by: Vec::new(),
                    dependency_count: 0,
                    dependent_count: 0,
                    comment_count: 0,
                },
                TaskItem {
                    id: "bd-222".into(),
                    title: "Done work".into(),
                    status: "closed".into(),
                    readiness: TaskReadiness::Closed,
                    priority: Some(1),
                    issue_type: None,
                    assignee: None,
                    updated_at: String::new(),
                    blocked_by: Vec::new(),
                    dependency_count: 0,
                    dependent_count: 0,
                    comment_count: 0,
                },
            ],
        }),
    );

    // Both worktree rows show their compact task badge.
    let mut terminal = Terminal::new(TestBackend::new(72, 10)).unwrap();
    terminal
        .draw(|frame| app.repo_list.draw(frame, frame.area()).unwrap())
        .unwrap();
    let buf = terminal.backend().buffer();
    let mut rendered = String::new();
    for y in 0..10 {
        for x in 0..72 {
            rendered.push_str(buf[(x, y)].symbol());
        }
        rendered.push('\n');
    }
    assert!(rendered.contains("◐ bd-111"), "{rendered}");
    assert!(rendered.contains("✓ bd-222"), "{rendered}");

    // Attention jump (`A`) lands specifically on the closed-bead worktree
    // (ready to review/merge/prune), skipping the in-progress worktree.
    let action = app.repo_list.jump_next_attention();
    assert!(
        matches!(
            action,
            Some(Action::SelectWorktree {
                ref worktree_path,
                ..
            }) if *worktree_path == wt_closed_path
        ),
        "expected jump to closed-bead worktree, got {action:?}"
    );
}

#[test]
fn query_status_reads_gitpane_task_with_legacy_bead_fallback() {
    if !crate::git::git_test_available() {
        return;
    }
    let tmp = tempfile::TempDir::new().unwrap();
    let repo_dir = tmp.path().join("repo");
    let wt_legacy = tmp.path().join("repo-wt-legacy");
    let wt_primary = tmp.path().join("repo-wt-primary");
    std::fs::create_dir_all(&repo_dir).unwrap();

    let run_git = |dir: &std::path::Path, args: &[&str]| {
        let out = crate::git::process::git_command(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };

    run_git(&repo_dir, &["init", "-q", "-b", "main"]);
    run_git(&repo_dir, &["config", "user.name", "Test"]);
    run_git(&repo_dir, &["config", "user.email", "test@example.com"]);
    std::fs::write(repo_dir.join("README.md"), "hello\n").unwrap();
    run_git(&repo_dir, &["add", "README.md"]);
    run_git(&repo_dir, &["commit", "-q", "-m", "init"]);
    run_git(
        &repo_dir,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat/legacy-name",
            wt_legacy.to_str().unwrap(),
        ],
    );
    run_git(
        &repo_dir,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat/primary-name",
            wt_primary.to_str().unwrap(),
        ],
    );
    // Legacy gitpaneBead still resolves when gitpaneTask is absent.
    run_git(
        &repo_dir,
        &[
            "config",
            "--local",
            "branch.feat/legacy-name.gitpaneBead",
            "bd-9z8y",
        ],
    );
    // Primary gitpaneTask takes precedence when both keys exist.
    run_git(
        &repo_dir,
        &[
            "config",
            "--local",
            "branch.feat/primary-name.gitpaneBead",
            "bd-old",
        ],
    );
    crate::tasks::binding::set_branch_task_id(&repo_dir, "feat/primary-name", "T-42").unwrap();

    let status =
        crate::git::status::query_status(&repo_dir, &crate::config::SubmoduleConfig::default())
            .unwrap();
    assert_eq!(status.worktree_info.len(), 2);
    let legacy_entry = status
        .worktree_info
        .iter()
        .find(|wt| wt.branch == "feat/legacy-name")
        .unwrap();
    let primary_entry = status
        .worktree_info
        .iter()
        .find(|wt| wt.branch == "feat/primary-name")
        .unwrap();
    assert_eq!(legacy_entry.bound_task_id.as_deref(), Some("bd-9z8y"));
    assert_eq!(primary_entry.bound_task_id.as_deref(), Some("T-42"));
}

#[cfg(unix)]
#[test]
fn task_launch_placeholders_prevent_shell_injection() {
    use crate::session::env::Multiplexer;
    use crate::session::launcher::{LaunchPlan, plan_for_task};

    let malicious_title = "Fix $(touch /tmp/should-not-run) 'single' \"double\" `id`";
    let plan = plan_for_task(
        Some("printf '%s|%s|%s' {path} {task_id} {task_title}"),
        "inline",
        "/tmp/worktree dir",
        "/tmp/worktree dir",
        Some(("bd-a1b2", malicious_title)),
        Multiplexer::None,
    );
    let LaunchPlan::Inline(script) = plan else {
        panic!("expected Inline launch plan, got {plan:?}");
    };
    let output = std::process::Command::new("sh")
        .args(["-c", &script])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("/tmp/worktree dir|bd-a1b2|{malicious_title}")
    );
}

#[test]
fn task_launch_argv_mode_expands_task_placeholders_without_shell() {
    use crate::session::env::Multiplexer;
    use crate::session::launcher::{LaunchPlan, plan_for_task};

    let plan = plan_for_task(
        Some("my-agent --cwd {path} --task {task_id} --title {task_title}"),
        "command",
        "/tmp/my wt",
        "/tmp/my wt",
        Some(("bd-42", "Ship launchpad")),
        Multiplexer::None,
    );
    assert_eq!(
        plan,
        LaunchPlan::Spawn(vec![
            "my-agent".into(),
            "--cwd".into(),
            "/tmp/my wt".into(),
            "--task".into(),
            "bd-42".into(),
            "--title".into(),
            "Ship launchpad".into(),
        ])
    );
}

#[tokio::test]
async fn git_graph_is_always_last_in_horizontal_and_vertical_layouts() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::{Terminal, backend::TestBackend};

    let tmp = tempfile::TempDir::new().unwrap();
    let repo_dir = tmp.path().join("repo");
    std::fs::create_dir_all(repo_dir.join(".git")).unwrap();
    std::fs::create_dir_all(repo_dir.join(".beads")).unwrap();

    let mut app = make_app_with_repo(repo_dir);
    app.toggle_tasks_panel();

    // Horizontal (width >= 100): Repos | Changes | Tasks | Git Graph (last).
    let mut wide = Terminal::new(TestBackend::new(140, 28)).unwrap();
    wide.draw(|frame| app.draw(frame).unwrap()).unwrap();
    assert!(app.horizontal_layout);
    assert!(app.tasks.visible);
    assert!(app.repo_area.x < app.changes_area.x);
    assert!(app.changes_area.x < app.github_area.x);
    assert!(
        app.github_area.x < app.graph_area.x,
        "expected Tasks ({:?}) before Git Graph ({:?})",
        app.github_area,
        app.graph_area
    );

    // Tab cycles left-to-right matching visual order: Repos -> Changes -> Tasks -> Graph -> Repos.
    app.focus = FocusPanel::Repos;
    let tab = KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE);
    app.handle_key_event(tab).unwrap();
    assert_eq!(app.focus, FocusPanel::Changes);
    app.handle_key_event(tab).unwrap();
    assert_eq!(app.focus, FocusPanel::Tasks);
    app.handle_key_event(tab).unwrap();
    assert_eq!(app.focus, FocusPanel::Graph);
    app.handle_key_event(tab).unwrap();
    assert_eq!(app.focus, FocusPanel::Repos);

    // Vertical (width < 100): Repos / Changes / Tasks / Git Graph (bottommost).
    let mut narrow = Terminal::new(TestBackend::new(80, 28)).unwrap();
    narrow.draw(|frame| app.draw(frame).unwrap()).unwrap();
    assert!(!app.horizontal_layout);
    assert!(app.repo_area.y < app.changes_area.y);
    assert!(app.changes_area.y < app.github_area.y);
    assert!(
        app.github_area.y < app.graph_area.y,
        "expected Tasks ({:?}) above Git Graph ({:?})",
        app.github_area,
        app.graph_area
    );
}
