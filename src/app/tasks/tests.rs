use std::path::PathBuf;

use crate::app::{App, FocusPanel};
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
async fn github_and_tasks_panels_toggle_and_auto_show_independently() {
    let tmp = tempfile::TempDir::new().unwrap();
    let repo_dir = tmp.path().join("repo");
    std::fs::create_dir_all(repo_dir.join(".git")).unwrap();
    std::fs::create_dir_all(repo_dir.join(".beads")).unwrap();

    let mut app = make_app_with_repo(repo_dir);
    let repo_id = RepoId(app.repo_list.repos[0].path.clone());

    assert!(!app.wants_github_panel());
    assert!(!app.wants_tasks_panel());

    // Pressing `T` opens Tasks without affecting GitHub.
    app.toggle_tasks_panel();
    assert!(!app.wants_github_panel());
    assert!(app.wants_tasks_panel());

    // Pressing `=` opens GitHub alongside Tasks (both visible simultaneously).
    app.toggle_github_panel();
    assert!(app.wants_github_panel());
    assert!(app.wants_tasks_panel());

    // Pressing `=` again hides only GitHub and leaves Tasks open.
    app.focus = FocusPanel::GitHub;
    app.toggle_github_panel();
    assert!(!app.wants_github_panel());
    assert!(app.wants_tasks_panel());
    assert_eq!(app.focus, FocusPanel::Graph);

    // Pressing `T` hides Tasks and moves focus off Tasks.
    app.focus = FocusPanel::Tasks;
    app.toggle_tasks_panel();
    assert!(!app.wants_github_panel());
    assert!(!app.wants_tasks_panel());
    assert_eq!(app.focus, FocusPanel::Graph);

    // Receiving active tasks auto-shows Tasks while GitHub can stay open too.
    app.tasks_touch_selection();
    app.tasks.cache.remove(&repo_id);
    let state = app.tasks.cache.entry(repo_id.clone()).or_default();
    let task_gen = state
        .begin_request(TaskFilter::Active, true, std::time::Instant::now(), None)
        .unwrap();
    app.apply_tasks_fetched(repo_id, task_gen, Ok(sample_ready_task()));
    app.toggle_github_panel();

    assert!(app.wants_github_panel());
    assert!(app.wants_tasks_panel());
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
                admin_dir: Default::default(),
                creation: Default::default(),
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
                admin_dir: Default::default(),
                creation: Default::default(),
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
        .begin_request(TaskFilter::All, true, std::time::Instant::now(), None)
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
async fn five_pane_layout_orders_github_tasks_and_graph_in_both_orientations() {
    use crossterm::event::{
        KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    };
    use ratatui::{Terminal, backend::TestBackend};

    let tmp = tempfile::TempDir::new().unwrap();
    let repo_dir = tmp.path().join("repo");
    std::fs::create_dir_all(repo_dir.join(".git")).unwrap();
    std::fs::create_dir_all(repo_dir.join(".beads")).unwrap();

    let mut app = make_app_with_repo(repo_dir);
    app.toggle_github_panel();
    app.toggle_tasks_panel();

    // Horizontal (width >= 100): Repos | Changes | GitHub | Tasks | Git Graph (last).
    let mut wide = Terminal::new(TestBackend::new(150, 28)).unwrap();
    wide.draw(|frame| app.draw(frame).unwrap()).unwrap();
    assert!(app.horizontal_layout);
    assert!(app.github_visible);
    assert!(app.tasks.visible);
    assert_eq!(app.visible_panel_count(), 5);
    assert!(app.repo_area.x < app.changes_area.x);
    assert!(app.changes_area.x < app.github_area.x);
    assert!(app.github_area.x < app.tasks_area.x);
    assert!(
        app.tasks_area.x < app.graph_area.x,
        "expected Tasks ({:?}) before Git Graph ({:?})",
        app.tasks_area,
        app.graph_area
    );

    // Tab cycles forward in visual order across all 5 panels.
    app.focus = FocusPanel::Repos;
    let tab = KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE);
    for expected in [
        FocusPanel::Changes,
        FocusPanel::GitHub,
        FocusPanel::Tasks,
        FocusPanel::Graph,
        FocusPanel::Repos,
    ] {
        app.handle_key_event(tab).unwrap();
        assert_eq!(app.focus, expected);
    }

    // Shift+Tab cycles backward in visual order across all 5 panels.
    let back_tab = KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT);
    for expected in [
        FocusPanel::Graph,
        FocusPanel::Tasks,
        FocusPanel::GitHub,
        FocusPanel::Changes,
        FocusPanel::Repos,
    ] {
        app.handle_key_event(back_tab).unwrap();
        assert_eq!(app.focus, expected);
    }

    // Esc steps backward from Graph -> Tasks -> GitHub -> Changes -> Repos.
    app.focus = FocusPanel::Graph;
    let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
    for expected in [
        FocusPanel::Tasks,
        FocusPanel::GitHub,
        FocusPanel::Changes,
        FocusPanel::Repos,
    ] {
        app.handle_key_event(esc).unwrap();
        assert_eq!(app.focus, expected);
    }

    // Vertical (width < 100): Repos / Changes / GitHub / Tasks / Git Graph (bottommost).
    let mut narrow = Terminal::new(TestBackend::new(80, 40)).unwrap();
    narrow.draw(|frame| app.draw(frame).unwrap()).unwrap();
    assert!(!app.horizontal_layout);
    assert!(app.repo_area.y < app.changes_area.y);
    assert!(app.changes_area.y < app.github_area.y);
    assert!(app.github_area.y < app.tasks_area.y);
    assert!(
        app.tasks_area.y < app.graph_area.y,
        "expected Tasks ({:?}) above Git Graph ({:?})",
        app.tasks_area,
        app.graph_area
    );

    // Left-clicking inside GitHub vs Tasks focuses each pane independently.
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: app.github_area.x + 2,
        row: app.github_area.y + 1,
        modifiers: KeyModifiers::NONE,
    })
    .unwrap();
    assert_eq!(app.focus, FocusPanel::GitHub);

    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: app.tasks_area.x + 2,
        row: app.tasks_area.y + 1,
        modifiers: KeyModifiers::NONE,
    })
    .unwrap();
    assert_eq!(app.focus, FocusPanel::Tasks);

    // Dragging the vertical seam between GitHub and Tasks resizes them via border 2.
    let before_tasks_y = app.tasks_area.y;
    let seam_y = app.github_area.y + app.github_area.height;
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: app.github_area.x,
        row: seam_y,
        modifiers: KeyModifiers::NONE,
    })
    .unwrap();
    assert_eq!(app.dragging_border, Some(2));
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Drag(MouseButton::Left),
        column: app.github_area.x,
        row: seam_y + 2,
        modifiers: KeyModifiers::NONE,
    })
    .unwrap();
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Left),
        column: app.github_area.x,
        row: seam_y + 2,
        modifiers: KeyModifiers::NONE,
    })
    .unwrap();
    narrow.draw(|frame| app.draw(frame).unwrap()).unwrap();
    assert!(
        app.tasks_area.y > before_tasks_y,
        "expected dragging GitHub|Tasks seam down to move Tasks down ({} -> {})",
        before_tasks_y,
        app.tasks_area.y
    );
}

#[tokio::test]
async fn live_agent_auto_shows_fifth_pane_with_tail_and_jumps_on_g() {
    use crate::action::Action;
    use crate::session::activity::PaneActivityProbe;
    use crate::session::backends::{AgentStatus, LivePane};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::{Terminal, backend::TestBackend};

    let tmp = tempfile::TempDir::new().unwrap();
    let repo_dir = tmp.path().join("repo");
    std::fs::create_dir_all(repo_dir.join(".git")).unwrap();
    let canonical_repo = repo_dir.canonicalize().unwrap();

    // No `.beads/` or `TASKS.md` store at all: live activity alone auto-shows the 5th pane.
    let mut app = make_app_with_repo(canonical_repo.clone());
    let repo_id = RepoId(app.repo_list.repos[0].path.clone());
    assert!(!app.wants_tasks_panel());

    app.complete_liveness_probe(Ok(vec![LivePane {
        handle: "block:agent-42".into(),
        cwd: canonical_repo,
        label: Some("desk / agent".into()),
        status: AgentStatus::from_osc7501(
            "working",
            None,
            Some("antigravity"),
            None,
            Some("Fix CI and ship 5-pane activity"),
            None,
        ),
        focused: false,
    }]));

    assert!(app.wants_tasks_panel());
    let generation = app.tasks.activity_gen;
    app.apply_activity_tails(
        repo_id,
        generation,
        vec![(
            "block:agent-42".into(),
            PaneActivityProbe {
                foreground_command: Some("antigravity".into()),
                screen_tail: Some(
                    "✓ Merge PR 357\n◐ Wire live activity pane\n○ Record GIF\nRunning cargo test\n"
                        .into(),
                ),
            },
        )],
    );

    let mut terminal = Terminal::new(TestBackend::new(76, 36)).unwrap();
    terminal.draw(|frame| app.draw(frame).unwrap()).unwrap();
    assert!(app.tasks.visible);
    let rendered: String = (0..36)
        .map(|y| {
            (0..76)
                .map(|x| terminal.backend().buffer()[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(rendered.contains("Activity (1 live"), "{rendered}");
    assert!(
        rendered.contains("Goal: Fix CI and ship 5-pane activity"),
        "{rendered}"
    );
    assert!(rendered.contains("Now:  Running cargo test"), "{rendered}");
    assert!(rendered.contains("✓ Merge PR 357"), "{rendered}");

    // Pressing `G` while focused on a live activity row jumps directly to that pane.
    app.focus = FocusPanel::Tasks;
    app.handle_key_event(KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT))
        .unwrap();
    let mut jumped = false;
    while let Ok(action) = app.action_rx.try_recv() {
        if matches!(action, Action::GotoSession(ref h) if h == "block:agent-42") {
            jumped = true;
        }
    }
    assert!(
        jumped,
        "expected G on live activity row to emit GotoSession"
    );
}

#[tokio::test]
async fn focused_pane_switches_selected_repo_worktree_and_activity_on_cd_and_pane_focus() {
    use crate::git::status::{RefsFingerprint, RepoStatus, WorktreeEntry};
    use crate::session::backends::{AgentStatus, LivePane};

    let tmp = tempfile::TempDir::new().unwrap();
    let repo_a = tmp.path().join("alpha");
    let repo_b = tmp.path().join("beta");
    let wt_b = tmp.path().join("beta-wt");
    std::fs::create_dir_all(repo_a.join(".git")).unwrap();
    std::fs::create_dir_all(repo_b.join(".git")).unwrap();
    std::fs::create_dir_all(&wt_b).unwrap();
    let repo_a = repo_a.canonicalize().unwrap();
    let repo_b = repo_b.canonicalize().unwrap();
    let wt_b = wt_b.canonicalize().unwrap();

    let mut config = Config {
        root_dirs: Vec::new(),
        ..Default::default()
    };
    config.tasks.enabled = true;
    config.ui.show_liveness = true;
    let mut app = App::new(config).unwrap();
    app.repo_list
        .sync_paths(vec![repo_a.clone(), repo_b.clone()]);
    app.repo_list.select_repo_row(0);
    app.repo_list.update_status(
        1,
        RepoStatus {
            branch: "main".into(),
            head_oid: None,
            files: Vec::new(),
            file_count_lower_bound: 0,
            ahead: 0,
            behind: 0,
            default_branch_lag: None,
            base_branch_lag: None,
            is_dirty: false,
            worktree_info: vec![WorktreeEntry {
                name: "beta-wt".into(),
                admin_dir: Default::default(),
                creation: Default::default(),
                path: wt_b.clone(),
                branch: "feat/grid".into(),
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
            }],
            has_submodules: false,
            submodules: Vec::new(),
            checkout_submodules: Vec::new(),
            has_dirty_submodules: false,
            has_unpushed_submodules: false,
            fetch_failed: false,
            stashes: Vec::new(),
            refs: RefsFingerprint::default(),
        },
    );
    assert_eq!(app.repo_list.selected_repo().unwrap().path, repo_a);

    // 1. Two panes in beta (2x2 grid): focusing pane 2 switches repo to beta and selects pane 2.
    let working = |msg: &str| {
        AgentStatus::from_osc7501("working", None, Some("antigravity"), None, Some(msg), None)
    };
    app.complete_liveness_probe(Ok(vec![
        LivePane {
            handle: "block:b1".into(),
            cwd: repo_b.clone(),
            label: Some("Agent 1".into()),
            status: working("First"),
            focused: false,
        },
        LivePane {
            handle: "block:b2".into(),
            cwd: repo_b.clone(),
            label: Some("Agent 2".into()),
            status: working("Second"),
            focused: true,
        },
    ]));
    assert_eq!(app.repo_list.selected_repo().unwrap().path, repo_b);
    assert_eq!(app.tasks.panel.selected_activity_handle(), Some("block:b2"));

    // 2. Focusing pane 1 in the same repo switches the selected activity to pane 1.
    app.complete_liveness_probe(Ok(vec![
        LivePane {
            handle: "block:b1".into(),
            cwd: repo_b.clone(),
            label: Some("Agent 1".into()),
            status: working("First"),
            focused: true,
        },
        LivePane {
            handle: "block:b2".into(),
            cwd: repo_b.clone(),
            label: Some("Agent 2".into()),
            status: working("Second"),
            focused: false,
        },
    ]));
    assert_eq!(app.repo_list.selected_repo().unwrap().path, repo_b);
    assert_eq!(app.tasks.panel.selected_activity_handle(), Some("block:b1"));

    // 3. `cd` inside focused pane 1 into a linked worktree activates that worktree.
    app.complete_liveness_probe(Ok(vec![LivePane {
        handle: "block:b1".into(),
        cwd: wt_b.clone(),
        label: Some("Agent 1".into()),
        status: working("Worktree"),
        focused: true,
    }]));
    assert_eq!(
        app.active_worktree.as_ref().map(|w| w.path.as_path()),
        Some(wt_b.as_path())
    );
    assert_eq!(app.tasks.panel.selected_activity_handle(), Some("block:b1"));

    // 4. `cd` inside focused pane 1 into repo_a switches back to repo_a and clears active_worktree.
    app.complete_liveness_probe(Ok(vec![LivePane {
        handle: "block:b1".into(),
        cwd: repo_a.clone(),
        label: Some("Agent 1".into()),
        status: working("Back to alpha"),
        focused: true,
    }]));
    assert!(app.active_worktree.is_none());
    assert_eq!(app.repo_list.selected_repo().unwrap().path, repo_a);
    assert_eq!(app.tasks.panel.selected_activity_handle(), Some("block:b1"));

    // 5. Clicking into GitPane itself (no non-self focused pane) preserves manual repo selection.
    app.repo_list.select_repo_row(1);
    app.complete_liveness_probe(Ok(vec![LivePane {
        handle: "block:b1".into(),
        cwd: repo_a.clone(),
        label: Some("Agent 1".into()),
        status: working("Unfocused"),
        focused: false,
    }]));
    assert_eq!(app.repo_list.selected_repo().unwrap().path, repo_b);
}

#[tokio::test]
async fn realtime_rex_focus_and_process_events_switch_activity_and_repo_in_place() {
    use crate::session::backends::{AgentStatus, LivePane};
    use crate::session::visibility::PowerState;

    let tmp = tempfile::TempDir::new().unwrap();
    let repo_a = tmp.path().join("demo-web");
    let repo_b = tmp.path().join("demo-cli");
    std::fs::create_dir_all(repo_a.join(".git")).unwrap();
    std::fs::create_dir_all(repo_b.join(".git")).unwrap();
    let repo_a = repo_a.canonicalize().unwrap();
    let repo_b = repo_b.canonicalize().unwrap();

    let mut config = Config {
        root_dirs: Vec::new(),
        ..Default::default()
    };
    config.tasks.enabled = true;
    config.ui.show_liveness = true;
    let mut app = App::new(config).unwrap();
    app.repo_list
        .sync_paths(vec![repo_a.clone(), repo_b.clone()]);
    app.repo_list.select_repo_row(0);

    let working = |msg: &str| {
        AgentStatus::from_osc7501("working", None, Some("antigravity"), None, Some(msg), None)
    };
    app.complete_liveness_probe(Ok(vec![
        LivePane {
            handle: "block:p1".into(),
            cwd: repo_a.clone(),
            label: Some("Agent 1".into()),
            status: working("First"),
            focused: true,
        },
        LivePane {
            handle: "block:p2".into(),
            cwd: repo_a.clone(),
            label: Some("Agent 2".into()),
            status: working("Second"),
            focused: false,
        },
    ]));
    assert_eq!(app.tasks.panel.selected_activity_handle(), Some("block:p1"));

    // Real-time focus event updates Activity immediately without a full probe.
    app.apply_rex_focus_changed(Some("block:p2".into()));
    assert_eq!(app.tasks.panel.selected_activity_handle(), Some("block:p2"));

    // Real-time process_changed (`cd ../demo-cli`) switches repo immediately.
    app.apply_rex_pane_process_changed("block:p2".into(), Some(repo_b.clone()), Some("zsh".into()));
    assert_eq!(app.repo_list.selected_repo().unwrap().path, repo_b);
    assert_eq!(app.tasks.panel.selected_activity_handle(), Some("block:p2"));

    // DeepSleep ignores incoming events to avoid waking hidden tabs.
    app.power = PowerState::DeepSleep;
    app.apply_rex_focus_changed(Some("block:p1".into()));
    assert_eq!(app.repo_list.selected_repo().unwrap().path, repo_b);
}
