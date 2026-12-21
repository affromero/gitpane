use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use ratatui::{Terminal, backend::TestBackend};

use crate::action::{Action, TasksAction};
use crate::app::App;
use crate::config::Config;
use crate::repo_id::RepoId;
use crate::session::backends::{AgentStatus, LivePane};
use crate::tasks::{
    StoreStamp, TaskFilter, TaskItem, TaskList, TaskProvider, TaskReadiness, beads::BeadsProvider,
    markdown::MarkdownProvider,
};

use super::freshness::{
    RepoTasksState, TASKS_COOLDOWN, TASKS_ERROR_BACKOFF_BASE, TASKS_ERROR_BACKOFF_MAX,
    TASKS_RECONCILE_INTERVAL, retry_backoff,
};

fn render_app(app: &mut App, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| app.draw(frame).unwrap()).unwrap();
    let buf = terminal.backend().buffer();
    (0..height)
        .map(|y| (0..width).map(|x| buf[(x, y)].symbol()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

fn ready_list(provider: &str, id: &str, title: &str) -> TaskList {
    TaskList {
        provider: provider.into(),
        items: vec![TaskItem {
            id: id.into(),
            title: title.into(),
            status: "open".into(),
            readiness: TaskReadiness::Ready,
            priority: Some(1),
            issue_type: Some("task".into()),
            assignee: None,
            updated_at: "2026-12-21".into(),
            blocked_by: Vec::new(),
            dependency_count: 0,
            dependent_count: 0,
            comment_count: 0,
        }],
    }
}

fn stamp_file(name: &str, secs: u64, len: u64) -> StoreStamp {
    StoreStamp::File {
        path: PathBuf::from(name),
        modified: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(secs)),
        len,
    }
}

#[test]
fn repo_tasks_state_enforces_cooldown_trailing_dirty_stamp_reconcile_and_backoff() {
    let mut state = RepoTasksState::default();
    state.sync_provider(Some("beads"));
    let t0 = Instant::now();
    let s1 = stamp_file(".beads/last-touched", 100, 19);
    let s2 = stamp_file(".beads/last-touched", 105, 19);

    // First fetch starts immediately; duplicate in-flight is rejected.
    let gen1 = state
        .begin_request(TaskFilter::Active, false, t0, Some(s1.clone()))
        .expect("initial request should start");
    assert_eq!(
        state.begin_request(TaskFilter::Active, true, t0, Some(s1.clone())),
        None,
        "in-flight request must deduplicate even when forced"
    );
    state.complete_request(gen1, Ok(ready_list("beads", "t-1", "First")), t0);

    // Unchanged stamp within cooldown and within reconcile interval -> skipped.
    assert_eq!(
        state.begin_request(
            TaskFilter::Active,
            false,
            t0 + Duration::from_secs(5),
            Some(s1.clone()),
        ),
        None
    );

    // Changed stamp inside 15s cooldown -> deferred via trailing dirty flag,
    // then fires as soon as cooldown expires even if checked with same s2.
    assert_eq!(
        state.begin_request(
            TaskFilter::Active,
            false,
            t0 + Duration::from_secs(5),
            Some(s2.clone()),
        ),
        None
    );
    let gen2 = state
        .begin_request(
            TaskFilter::Active,
            false,
            t0 + TASKS_COOLDOWN + Duration::from_secs(1),
            Some(s2.clone()),
        )
        .expect("trailing dirty flag should fire once cooldown expires");
    let t1 = t0 + TASKS_COOLDOWN + Duration::from_secs(2);
    state.complete_request(gen2, Ok(ready_list("beads", "t-2", "Second")), t1);

    // Unchanged stamp after 30s -> skipped; after 60s -> periodic reconciliation fires.
    assert_eq!(
        state.begin_request(
            TaskFilter::Active,
            false,
            t1 + Duration::from_secs(30),
            Some(s2.clone()),
        ),
        None
    );
    let gen3 = state
        .begin_request(
            TaskFilter::Active,
            false,
            t1 + TASKS_RECONCILE_INTERVAL + Duration::from_secs(1),
            Some(s2.clone()),
        )
        .expect("reconciliation TTL should fire even with unchanged stamp");
    let t2 = t1 + TASKS_RECONCILE_INTERVAL + Duration::from_secs(2);

    // Transient error preserves prior data and applies exponential backoff (15s -> 30s -> 60s).
    state.complete_request(gen3, Err("dolt lock busy".into()), t2);
    assert_eq!(state.active_count(), 1);
    assert_eq!(retry_backoff(1), TASKS_ERROR_BACKOFF_BASE);
    assert_eq!(retry_backoff(2), TASKS_ERROR_BACKOFF_BASE * 2);
    assert_eq!(retry_backoff(3), TASKS_ERROR_BACKOFF_MAX);
    assert_eq!(retry_backoff(8), TASKS_ERROR_BACKOFF_MAX);

    assert_eq!(
        state.begin_request(
            TaskFilter::Active,
            false,
            t2 + Duration::from_secs(10),
            Some(s2.clone()),
        ),
        None
    );
    let gen4 = state
        .begin_request(
            TaskFilter::Active,
            false,
            t2 + TASKS_ERROR_BACKOFF_BASE + Duration::from_secs(1),
            Some(s2.clone()),
        )
        .expect("retry should fire after first backoff window");
    let t3 = t2 + TASKS_ERROR_BACKOFF_BASE + Duration::from_secs(2);
    state.complete_request(gen4, Err("still locked".into()), t3);
    assert_eq!(
        state.begin_request(
            TaskFilter::Active,
            false,
            t3 + Duration::from_secs(20),
            Some(s2.clone()),
        ),
        None,
        "second failure must wait 30s backoff"
    );
    let gen5 = state
        .begin_request(
            TaskFilter::Active,
            false,
            t3 + Duration::from_secs(31),
            Some(s2),
        )
        .expect("second retry should fire after 30s");
    state.complete_request(
        gen5,
        Ok(ready_list("beads", "t-3", "Recovered")),
        t3 + Duration::from_secs(32),
    );
    assert_eq!(
        state
            .snapshots
            .get(&TaskFilter::Active)
            .unwrap()
            .consecutive_errors,
        0
    );

    // Switching provider invalidates incompatible cached snapshots.
    assert!(state.sync_provider(Some("markdown")));
    assert!(state.snapshots.is_empty());
}

#[tokio::test]
async fn switching_repos_hydrates_cache_synchronously_and_shows_loading_strip_when_uncached() {
    let tmp = tempfile::TempDir::new().unwrap();
    let repo_a = tmp.path().join("demo-web");
    let repo_b = tmp.path().join("demo-cli");
    let repo_c = tmp.path().join("demo-api");
    std::fs::create_dir_all(repo_a.join(".git")).unwrap();
    std::fs::create_dir_all(repo_a.join(".beads")).unwrap();
    std::fs::create_dir_all(repo_b.join(".git")).unwrap();
    std::fs::create_dir_all(repo_c.join(".git")).unwrap();
    std::fs::create_dir_all(repo_c.join(".beads")).unwrap();
    let repo_a = repo_a.canonicalize().unwrap();
    let repo_b = repo_b.canonicalize().unwrap();
    let repo_c = repo_c.canonicalize().unwrap();

    let mut config = Config {
        root_dirs: Vec::new(),
        ..Default::default()
    };
    config.tasks.enabled = true;
    config.ui.show_liveness = true;
    let mut app = App::new(config).unwrap();
    app.repo_list
        .sync_paths(vec![repo_a.clone(), repo_b.clone(), repo_c.clone()]);
    app.repo_list.select_repo_row(0);

    // Populate live activity on all three repos so the 5th panel stays visible.
    app.complete_liveness_probe(Ok(vec![
        LivePane {
            handle: "block:a".into(),
            cwd: repo_a.clone(),
            label: Some("agent-a".into()),
            status: AgentStatus::from_osc7501(
                "working",
                None,
                Some("codex"),
                None,
                Some("Work A"),
                None,
            ),
            focused: false,
        },
        LivePane {
            handle: "block:b".into(),
            cwd: repo_b.clone(),
            label: Some("agent-b".into()),
            status: AgentStatus::from_osc7501(
                "working",
                None,
                Some("codex"),
                None,
                Some("Work B"),
                None,
            ),
            focused: false,
        },
        LivePane {
            handle: "block:c".into(),
            cwd: repo_c.clone(),
            label: Some("agent-c".into()),
            status: AgentStatus::from_osc7501(
                "working",
                None,
                Some("codex"),
                None,
                Some("Work C"),
                None,
            ),
            focused: false,
        },
    ]));

    // Seed cache for repo_a with 1 active task.
    let id_a = RepoId(repo_a.clone());
    let state = app.tasks.cache.entry(id_a.clone()).or_default();
    state.sync_provider(Some("beads"));
    let req_gen = state
        .begin_request(TaskFilter::Active, true, Instant::now(), None)
        .unwrap();
    app.apply_tasks_fetched(
        id_a.clone(),
        req_gen,
        Ok(ready_list("beads", "web-1", "Ship cache")),
    );

    // Switch to repo_b (no task store) -> Activity-only, no Tasks strip.
    app.select_repo_by_id(&RepoId(repo_b));
    let on_b = render_app(&mut app, 80, 32);
    assert!(on_b.contains("Activity (1 live · demo-cli)"), "{on_b}");
    assert!(!on_b.contains("Tasks ("), "{on_b}");

    // Switch back to repo_a -> cached task renders synchronously BEFORE SelectionSettled fires.
    app.select_repo_by_id(&id_a);
    let back_on_a = render_app(&mut app, 80, 32);
    assert!(back_on_a.contains("web-1 Ship cache"), "{back_on_a}");
    assert!(!back_on_a.contains("loading\u{2026}"), "{back_on_a}");

    // Switch to uncached repo_c (has `.beads/`) -> renders 1-row loading strip immediately.
    app.select_repo_by_id(&RepoId(repo_c));
    let on_c = render_app(&mut app, 80, 32);
    assert!(on_c.contains("Activity (1 live · demo-api)"), "{on_c}");
    assert!(on_c.contains("Tasks (beads · loading\u{2026})"), "{on_c}");
}

#[tokio::test]
async fn transient_error_keeps_cached_tasks_visible_and_marks_stale_until_recovery() {
    let tmp = tempfile::TempDir::new().unwrap();
    let repo = tmp.path().join("demo-web");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::create_dir_all(repo.join(".beads")).unwrap();
    let repo = repo.canonicalize().unwrap();

    let mut app = App::new(Config {
        root_dirs: Vec::new(),
        ..Default::default()
    })
    .unwrap();
    app.repo_list.sync_paths(vec![repo.clone()]);
    app.repo_list.select_repo_row(0);

    let repo_id = RepoId(repo);
    let state = app.tasks.cache.entry(repo_id.clone()).or_default();
    state.sync_provider(Some("beads"));
    let g1 = state
        .begin_request(TaskFilter::Active, true, Instant::now(), None)
        .unwrap();
    app.apply_tasks_fetched(
        repo_id.clone(),
        g1,
        Ok(ready_list("beads", "web-7", "Keep visible")),
    );
    assert!(app.wants_tasks_panel());

    // Simulate a failed background refresh (e.g. `.beads.gate.lock` contention).
    let g2 = app
        .tasks
        .cache
        .get_mut(&repo_id)
        .unwrap()
        .begin_request(TaskFilter::Active, true, Instant::now(), None)
        .unwrap();
    app.apply_tasks_fetched(repo_id.clone(), g2, Err("dolt lock busy".into()));

    assert!(app.wants_tasks_panel());
    let stale_view = render_app(&mut app, 80, 28);
    assert!(stale_view.contains("web-7 Keep visible"), "{stale_view}");
    assert!(stale_view.contains("stale"), "{stale_view}");

    // Subsequent successful refresh clears stale marker.
    let g3 = app
        .tasks
        .cache
        .get_mut(&repo_id)
        .unwrap()
        .begin_request(TaskFilter::Active, true, Instant::now(), None)
        .unwrap();
    app.apply_tasks_fetched(
        repo_id,
        g3,
        Ok(ready_list("beads", "web-7", "Keep visible")),
    );
    let recovered = render_app(&mut app, 80, 28);
    assert!(recovered.contains("web-7 Keep visible"), "{recovered}");
    assert!(!recovered.contains("stale"), "{recovered}");
}

#[tokio::test]
async fn poll_tasks_detects_new_store_and_new_markdown_task_automatically_while_panel_hidden() {
    let tmp = tempfile::TempDir::new().unwrap();
    let repo = tmp.path().join("demo-web");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    let repo = repo.canonicalize().unwrap();

    let mut app = App::new(Config {
        root_dirs: Vec::new(),
        ..Default::default()
    })
    .unwrap();
    app.repo_list.sync_paths(vec![repo.clone()]);
    app.repo_list.select_repo_row(0);

    // Initially no store -> poll_tasks records NoStore and panel stays hidden.
    app.poll_tasks();
    assert!(!app.wants_tasks_panel());

    // Create TASKS.md with only a closed task -> poll_tasks detects the new store
    // and fetches 0 active tasks (panel still hidden).
    let tasks_md = repo.join("TASKS.md");
    std::fs::write(&tasks_md, "- [x] [T-1] Already done\n").unwrap();
    app.poll_tasks();

    let fetched = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(Action::Tasks(TasksAction::Fetched {
                repo_id,
                generation,
                result,
            })) = app.action_rx.recv().await
            {
                break (repo_id, generation, result);
            }
        }
    })
    .await
    .expect("expected initial TASKS.md fetch");
    app.apply_tasks_fetched(fetched.0, fetched.1, fetched.2);
    assert!(!app.wants_tasks_panel());

    // Append a new open task and expire the cooldown window -> next poll_tasks
    // detects the stamp change even while the 5th panel is hidden and auto-opens it.
    std::fs::write(
        &tasks_md,
        "- [x] [T-1] Already done\n- [ ] [T-2] Auto-discovered task\n",
    )
    .unwrap();
    let repo_id = RepoId(repo);
    let snap = app
        .tasks
        .cache
        .get_mut(&repo_id)
        .unwrap()
        .snapshots
        .get_mut(&TaskFilter::Active)
        .unwrap();
    snap.fetched_at = Some(Instant::now() - TASKS_COOLDOWN - Duration::from_secs(1));

    app.poll_tasks();
    let fetched2 = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(Action::Tasks(TasksAction::Fetched {
                repo_id,
                generation,
                result,
            })) = app.action_rx.recv().await
            {
                break (repo_id, generation, result);
            }
        }
    })
    .await
    .expect("expected automatic TASKS.md refresh on stamp change");
    app.apply_tasks_fetched(fetched2.0, fetched2.1, fetched2.2);

    assert!(app.wants_tasks_panel());
    let rendered = render_app(&mut app, 80, 28);
    assert!(rendered.contains("T-2 Auto-discovered task"), "{rendered}");
}

#[test]
fn beads_and_markdown_stamps_change_on_store_mutations() {
    let tmp = tempfile::TempDir::new().unwrap();
    let beads_repo = tmp.path().join("beads-repo");
    std::fs::create_dir_all(beads_repo.join(".beads")).unwrap();
    let beads = BeadsProvider::default();

    let dir_stamp = beads.stamp(&beads_repo).expect("beads dir stamp");
    assert!(matches!(dir_stamp, StoreStamp::Dir { .. }));

    let touched = beads_repo.join(".beads/last-touched");
    std::fs::write(&touched, "2026-12-21T00:00:00Z").unwrap();
    let file_stamp_1 = beads.stamp(&beads_repo).expect("last-touched file stamp");
    assert!(matches!(file_stamp_1, StoreStamp::File { .. }));
    assert_ne!(dir_stamp, file_stamp_1);

    std::fs::write(&touched, "2026-12-21T00:00:05Z\n").unwrap();
    let file_stamp_2 = beads.stamp(&beads_repo).expect("updated file stamp");
    assert_ne!(file_stamp_1, file_stamp_2);

    let md_repo = tmp.path().join("md-repo");
    std::fs::create_dir_all(&md_repo).unwrap();
    let md = MarkdownProvider;
    assert_eq!(md.stamp(&md_repo), None);
    std::fs::write(md_repo.join("TASKS.md"), "- [ ] [T-1] A\n").unwrap();
    let md_stamp_1 = md.stamp(&md_repo).expect("markdown stamp");
    std::fs::write(md_repo.join("TASKS.md"), "- [ ] [T-1] A\n- [ ] [T-2] B\n").unwrap();
    let md_stamp_2 = md.stamp(&md_repo).expect("updated markdown stamp");
    assert_ne!(md_stamp_1, md_stamp_2);
}
