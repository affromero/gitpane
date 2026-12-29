use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::activity_tests::{empty_status, make_pane, make_worktree};
use super::{App, T3Refresh};
use crate::action::Action;
use crate::app::FocusPanel;
use crate::config::Config;
use crate::repo_id::RepoId;
use crate::session::t3::{Cache, Placement, T3Error, T3Thread, ThreadStatus};

struct Setup {
    _dir: tempfile::TempDir,
    app: App,
    repo: PathBuf,
    worktree: PathBuf,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let repo = base.join("repo");
    let other = base.join("zz-other");
    let worktree = base.join("feature");
    for path in [&repo, &other, &worktree] {
        std::fs::create_dir_all(path).unwrap();
    }
    let mut config = Config::default();
    config.ui.show_liveness = true;
    config.t3.enabled = true;
    // Never start the real CLI from a test.
    config.t3.command = base.join("no-t3").to_str().unwrap().to_owned();
    let mut app = App::new(config).unwrap();
    app.mux = crate::session::env::Multiplexer::None;
    app.repo_list.sync_paths(vec![repo.clone(), other]);
    app.repo_list.select_repo_row(0);
    app.repo_list.repos[0].status = Some(empty_status(
        "main",
        vec![make_worktree("feature", worktree.clone(), "feature")],
    ));
    Setup {
        _dir: dir,
        app,
        repo,
        worktree,
    }
}

fn thread(id: &str, status: ThreadStatus, placement: Placement) -> T3Thread {
    T3Thread {
        id: id.into(),
        title: Some(format!("name of {id}")),
        project_id: "project-one".into(),
        app: "T3 Code \u{00b7} codex".into(),
        status,
        placement,
    }
}

fn at(path: &Path) -> Placement {
    Placement::Checkout {
        root: path.into(),
        reported: path.into(),
    }
}

fn refresh(app: &mut App, repo: &Path, result: Result<Vec<T3Thread>, T3Error>) {
    app.apply_t3_refresh(T3Refresh::Finished {
        repo_id: RepoId(repo.into()),
        result,
        cache: Cache::default(),
    });
}

fn listed(app: &mut App, repo: &Path, threads: Vec<T3Thread>) {
    app.apply_t3_refresh(T3Refresh::Listed {
        repo_id: RepoId(repo.into()),
        threads,
    });
}

/// The Activity & Tasks panel as drawn on screen.
fn panel_text(app: &mut App) -> String {
    use crate::components::Component;
    app.refresh_live_activity(false);
    crate::components::test_screen(100, 12, |frame| {
        app.tasks.panel.draw(frame, frame.area()).unwrap();
    })
}

const EMPTY: &str = "No live sessions";

/// `(state tag, location, first line)` for each Activity card.
fn cards(app: &App) -> Vec<(String, String, String)> {
    let (_, activities, _) = app.matching_live_activities();
    activities
        .into_iter()
        .map(|card| (card.state_tag, card.location, card.now_lines[0].clone()))
        .collect()
}

#[tokio::test]
async fn threads_show_on_their_own_checkout_only() {
    let mut s = setup();
    let foreign = s.repo.join("vendor/nested");
    let other = s.app.repo_list.repos[1].path.clone();
    refresh(
        &mut s.app,
        &s.repo,
        Ok(vec![
            thread("w", ThreadStatus::Running, at(&s.worktree)),
            thread("i", ThreadStatus::Idle, at(&s.repo)),
            thread("u", ThreadStatus::Unknown, at(&s.repo)),
            thread("f", ThreadStatus::Running, at(&foreign)),
            thread("other", ThreadStatus::WaitingForInput, at(&other)),
        ]),
    );
    let shown: Vec<_> = cards(&s.app)
        .into_iter()
        .map(|(tag, location, _)| (tag, location))
        .collect();
    assert_eq!(
        shown,
        [
            ("working".to_owned(), "feature".to_owned()),
            ("idle".to_owned(), "main".to_owned()),
            ("unknown".to_owned(), "main".to_owned()),
        ]
    );
    // T3 threads are not multiplexer sessions: G and the menu must not see them.
    assert!(s.app.repo_list.live_panes().is_empty());
    assert_eq!(
        s.app.repo_list.t3_marker_count(),
        2,
        "exclude the nested checkout and unknown state"
    );
}

#[tokio::test]
async fn unplaced_threads_and_failures_are_reported_as_unknown() {
    let mut s = setup();
    refresh(
        &mut s.app,
        &s.repo,
        Ok(vec![
            thread("a", ThreadStatus::Running, Placement::ProjectFolder),
            thread("b", ThreadStatus::Idle, Placement::ProjectFolder),
            thread("c", ThreadStatus::Idle, Placement::Unresolved),
        ]),
    );
    let shown = cards(&s.app);
    assert_eq!(shown.len(), 2);
    assert!(shown.iter().all(|card| card.1 == "location unknown"));
    assert!(shown[0].2.starts_with("2 threads (1 working, 1 idle)"));
    assert!(shown[0].2.contains("project_roots"));
    assert!(shown[1].2.starts_with("1 thread (1 idle)"));
    assert_eq!(s.app.selected_live_activity_count(), 2);

    refresh(&mut s.app, &s.repo, Err(T3Error::NotRunning));
    let shown = cards(&s.app);
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].0, "unknown");
    assert_eq!(shown[0].2, "T3 Code is not running");
    // A notice alone does not open the panel or count as live.
    assert_eq!(s.app.selected_live_activity_count(), 0);

    refresh(&mut s.app, &s.repo, Ok(Vec::new()));
    assert!(cards(&s.app).is_empty());
}

#[tokio::test]
async fn language_switch_relabels_cached_threads_without_changing_titles_or_paths() {
    use crate::components::Component;
    let mut s = setup();
    s.app.config.write_target_override = Some(s.repo.join("config.toml"));
    let answer = vec![thread(
        "demo",
        ThreadStatus::WaitingForInput,
        at(&s.worktree),
    )];
    refresh(&mut s.app, &s.repo, Ok(answer));
    assert!(panel_text(&mut s.app).contains("waiting for your input"));

    s.app.commit_language("zh-TW").unwrap();
    let translated = crate::components::test_screen(100, 12, |frame| {
        s.app.tasks.panel.draw(frame, frame.area()).unwrap();
    });
    for phrase in [
        "活動（1 項",
        "[受阻]",
        "feature",
        "對話串：name of demo",
        "等待你輸入",
    ] {
        assert!(translated.contains(phrase), "{translated}");
    }
    assert!(!translated.contains("waiting for your input"));

    s.app.commit_language("en").unwrap();
    assert_eq!(cards(&s.app)[0].2, "waiting for your input");
}

#[tokio::test]
async fn a_late_answer_for_another_repository_is_dropped() {
    let mut s = setup();
    let answer = vec![thread("w", ThreadStatus::Running, at(&s.repo))];
    refresh(&mut s.app, &s.repo, Ok(answer.clone()));
    assert_eq!(cards(&s.app).len(), 1);

    s.app.repo_list.select_repo_row(1);
    s.app.tasks_touch_selection();
    assert_eq!(
        s.app.repo_list.t3_marker_count(),
        0,
        "clear the old marker immediately"
    );
    assert_eq!(cards(&s.app)[0].0, "loading");
    listed(&mut s.app, &s.repo, answer.clone());
    assert_eq!(cards(&s.app)[0].0, "loading");
    refresh(&mut s.app, &s.repo, Ok(answer));
    assert_eq!(cards(&s.app)[0].0, "loading");
    assert_eq!(s.app.repo_list.t3_marker_count(), 0);
    s.app.repo_list.select_repo_row(0);
    assert_eq!(
        cards(&s.app)[0].0,
        "loading",
        "a dropped answer is not reused"
    );
}

#[tokio::test]
async fn returning_after_a_dropped_answer_asks_again() {
    let mut s = setup();
    s.app.poll_t3(false);
    s.app.repo_list.select_repo_row(1);
    // The other repository was only passed through, so it is not polled.
    s.app.tasks.selection_settled = false;
    refresh(&mut s.app, &s.repo, Ok(Vec::new()));
    assert!(!s.app.tasks.t3.in_flight());

    s.app.repo_list.select_repo_row(0);
    s.app.tasks.selection_settled = true;
    s.app.poll_t3(false);
    assert!(s.app.tasks.t3.in_flight());
}

#[tokio::test]
async fn row_markers_survive_a_rebuilt_list_and_respect_the_settings() {
    let mut s = setup();
    let answer = vec![thread("w", ThreadStatus::Running, at(&s.repo))];
    refresh(&mut s.app, &s.repo, Ok(answer));
    s.app.repo_list.set_t3_panes(Vec::new());
    s.app.apply_t3_markers();
    assert_eq!(s.app.repo_list.t3_marker_count(), 1);

    s.app.config.ui.show_liveness = false;
    s.app.apply_t3_markers();
    assert_eq!(s.app.repo_list.t3_marker_count(), 0);
    assert!(cards(&s.app).is_empty());
}

#[tokio::test]
async fn g_on_a_t3_card_explains_instead_of_jumping() {
    let mut s = setup();
    let answer = vec![thread("w", ThreadStatus::Running, at(&s.repo))];
    refresh(&mut s.app, &s.repo, Ok(answer));
    s.app.focus = FocusPanel::Tasks;
    while s.app.action_rx.try_recv().is_ok() {}
    s.app
        .handle_key_event(KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT))
        .unwrap();
    let mut explained = false;
    while let Ok(action) = s.app.action_rx.try_recv() {
        assert!(!matches!(action, Action::GotoSession(_)));
        explained |= matches!(action, Action::Error(ref text) if text.contains("T3 Code"));
    }
    assert!(explained);
}

#[tokio::test]
async fn disabled_t3_never_probes_and_multiplexer_cards_are_unchanged() {
    let mut s = setup();
    s.app.config.t3.enabled = false;
    s.app.poll_t3(true);
    assert!(!s.app.tasks.t3.in_flight());

    s.app.complete_liveness_probe(Ok(vec![make_pane(
        "p",
        s.repo.clone(),
        false,
        Some("claude"),
    )]));
    let (_, activities, _) = s.app.matching_live_activities();
    assert_eq!(activities.len(), 1);
    assert!(activities[0].can_focus);
    assert_eq!(activities[0].handle, "p");
}

#[tokio::test]
async fn refreshes_do_not_overlap_and_wait_for_the_interval() {
    let mut s = setup();
    s.app.poll_t3(false);
    assert!(s.app.tasks.t3.in_flight());
    // Neither a new selection nor a manual refresh may start a second run.
    s.app.repo_list.select_repo_row(1);
    s.app.poll_t3(true);
    let running = s.app.tasks.t3.last_started_for();
    assert_eq!(running, Some(&RepoId(s.repo.clone())));
    s.app.repo_list.select_repo_row(0);

    refresh(&mut s.app, &s.repo, Ok(Vec::new()));
    assert!(!s.app.tasks.t3.in_flight(), "same repo is not due yet");
    s.app.repo_list.select_repo_row(1);
    s.app.poll_t3(false);
    assert!(s.app.tasks.t3.in_flight(), "a newly selected repo is due");
}

#[tokio::test]
async fn a_slow_refresh_cannot_restart_periodic_polling_in_doze() {
    let mut s = setup();
    s.app.power = crate::session::visibility::PowerState::Doze;
    // Waking into Doze schedules a single local refresh.
    s.app.poll_t3(false);
    assert!(s.app.tasks.t3.in_flight());
    s.app
        .tasks
        .t3
        .elapse_poll_interval(std::time::Duration::from_secs(s.app.config.t3.poll_secs));
    refresh(&mut s.app, &s.repo, Ok(Vec::new()));
    assert!(!s.app.tasks.t3.in_flight(), "completion restarted polling");

    s.app.power = crate::session::visibility::PowerState::Awake;
    s.app.poll_t3(false);
    assert!(s.app.tasks.t3.in_flight(), "the next timer can poll again");
}

#[tokio::test]
async fn the_empty_message_waits_for_a_finished_empty_answer() {
    let mut s = setup();
    let text = panel_text(&mut s.app);
    assert!(text.contains("Loading threads"), "{text}");
    assert!(!text.contains(EMPTY), "{text}");
    assert_eq!(s.app.selected_live_activity_count(), 0);

    refresh(&mut s.app, &s.repo, Ok(Vec::new()));
    let text = panel_text(&mut s.app);
    assert!(text.contains(EMPTY), "{text}");
    assert!(!text.contains("oading"), "{text}");

    // Another repository has not been asked about yet, then its query fails.
    s.app.repo_list.select_repo_row(1);
    let other = s.app.repo_list.repos[1].path.clone();
    let text = panel_text(&mut s.app);
    assert!(text.contains("Loading threads") && !text.contains(EMPTY));
    refresh(&mut s.app, &other, Err(T3Error::TimedOut));
    let text = panel_text(&mut s.app);
    assert!(text.contains("did not answer in time"), "{text}");
    assert!(!text.contains("oading") && !text.contains(EMPTY), "{text}");

    s.app.config.t3.enabled = false;
    assert!(panel_text(&mut s.app).contains(EMPTY));
}

#[tokio::test]
async fn listed_threads_show_before_their_location_without_marking_a_row() {
    let mut s = setup();
    let pending = |id: &str, status| thread(id, status, Placement::Pending);
    listed(
        &mut s.app,
        &s.repo,
        vec![
            thread("known", ThreadStatus::Idle, at(&s.worktree)),
            pending("a", ThreadStatus::Running),
            pending("b", ThreadStatus::Idle),
        ],
    );
    let shown = cards(&s.app);
    assert_eq!(shown.len(), 2);
    assert_eq!((&*shown[0].0, &*shown[0].1), ("idle", "feature"));
    assert_eq!(
        (&*shown[1].0, &*shown[1].1),
        ("loading", "location loading")
    );
    assert!(shown[1].2.starts_with("2 threads (1 working, 1 idle)"));
    assert_eq!(s.app.repo_list.t3_marker_count(), 1, "only the known one");

    // Both turn out to run in another repository of the same project.
    let foreign = s.repo.join("vendor/nested");
    let elsewhere = thread("a", ThreadStatus::Running, at(&foreign));
    refresh(&mut s.app, &s.repo, Ok(vec![elsewhere]));
    assert!(cards(&s.app).is_empty());
    assert!(panel_text(&mut s.app).contains(EMPTY));
}

#[tokio::test]
async fn a_later_refresh_keeps_the_complete_answer_on_screen() {
    let mut s = setup();
    let answer = vec![thread("w", ThreadStatus::Running, at(&s.repo))];
    refresh(&mut s.app, &s.repo, Ok(answer));
    let before = cards(&s.app);
    s.app.poll_t3(true);
    let pending = vec![thread("w", ThreadStatus::Idle, Placement::Pending)];
    listed(&mut s.app, &s.repo, pending);
    assert_eq!(cards(&s.app), before);
    assert!(s.app.tasks.t3.in_flight(), "the refresh is still running");
}

#[tokio::test]
async fn a_late_answer_for_another_repository_keeps_the_selected_one() {
    let mut s = setup();
    let answer = vec![thread("w", ThreadStatus::Running, at(&s.repo))];
    refresh(&mut s.app, &s.repo, Ok(answer));
    let before = cards(&s.app);

    // The user looked at the other repository and came back before it answered.
    let other = s.app.repo_list.repos[1].path.clone();
    s.app.repo_list.select_repo_row(1);
    s.app.poll_t3(false);
    s.app.repo_list.select_repo_row(0);
    listed(&mut s.app, &other, Vec::new());
    refresh(&mut s.app, &other, Ok(Vec::new()));
    assert!(s.app.tasks.t3.in_flight(), "poll the new selection");
    assert_eq!(s.app.tasks.t3.last_started_for(), Some(&RepoId(s.repo)));
    assert_eq!(cards(&s.app), before);
    assert_eq!(s.app.repo_list.t3_marker_count(), 1);
}

#[tokio::test]
async fn threads_wait_for_the_worktree_list_instead_of_disappearing() {
    let mut s = setup();
    let status = s.app.repo_list.repos[0].status.take().unwrap();
    let answer = vec![thread("w", ThreadStatus::Running, at(&s.worktree))];
    refresh(&mut s.app, &s.repo, Ok(answer));
    assert_eq!(cards(&s.app)[0].0, "loading");
    assert_eq!(s.app.repo_list.t3_marker_count(), 0);
    assert!(!panel_text(&mut s.app).contains(EMPTY));

    let id = RepoId(s.repo.clone());
    s.app
        .handle_action_rest(Action::RepoStatusUpdated { id, status })
        .unwrap();
    let shown = cards(&s.app);
    assert_eq!((&*shown[0].0, &*shown[0].1), ("working", "feature"));
    assert_eq!(s.app.repo_list.t3_marker_count(), 1);
    assert_eq!(
        s.app.tasks.panel.selected_activity().unwrap().handle,
        "t3:w"
    );
    s.app
        .handle_action_rest(Action::RepoStatusUpdated {
            id: RepoId(s.repo.clone()),
            status: empty_status("main", Vec::new()),
        })
        .unwrap();
    assert!(cards(&s.app).is_empty());
    assert_eq!(s.app.repo_list.t3_marker_count(), 0);
}

fn titled(id: &str, title: Option<&str>, placement: Placement) -> T3Thread {
    T3Thread {
        title: title.map(str::to_owned),
        ..thread(id, ThreadStatus::Idle, placement)
    }
}

/// Wide characters occupy two cells; the second one is blank.
fn squeezed(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

#[tokio::test]
async fn threads_in_one_worktree_keep_their_own_name_and_state() {
    let mut s = setup();
    let place = at(&s.worktree);
    refresh(
        &mut s.app,
        &s.repo,
        Ok(vec![
            thread("11111111-aaaa", ThreadStatus::Running, place.clone()),
            titled(
                "thread:project:demo:22222222-bbbb",
                Some("Same"),
                place.clone(),
            ),
            titled(
                "thread:project:demo:33333333-cccc",
                Some("Same"),
                place.clone(),
            ),
            titled("thread:project:demo:44444444-dddd", None, place),
        ]),
    );
    let (_, activities, _) = s.app.matching_live_activities();
    let shown: Vec<_> = activities
        .iter()
        .map(|card| {
            let label = card.thread.as_ref().unwrap();
            assert_eq!(card.handle, format!("t3:{}", label.id));
            let name = format!("{}{}", label.name(), label.id_tag());
            (name, &*card.state_tag, &*card.location)
        })
        .collect();
    let expected = [
        ("name of 11111111-aaaa", "working"),
        ("Same #22222222", "idle"),
        ("Same #33333333", "idle"),
        ("(name unknown) #44444444", "idle"),
    ];
    assert_eq!(
        shown,
        expected.map(|(name, state)| (name.to_owned(), state, "feature"))
    );
}

#[tokio::test]
async fn an_open_detail_follows_a_rename_and_names_grouped_threads() {
    let mut s = setup();
    let answer = |title| Ok(vec![titled("w", Some(title), Placement::Unresolved)]);
    refresh(&mut s.app, &s.repo, answer("Old name"));
    s.app.tasks.panel.focused = true;
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    use crate::components::Component;
    s.app.tasks.panel.handle_key_event(enter).unwrap();
    // A single thread is named on the card even without a known location.
    assert!(panel_text(&mut s.app).contains("Thread: Old name"));
    refresh(&mut s.app, &s.repo, answer("New name"));
    let text = panel_text(&mut s.app);
    assert!(
        text.contains("New name") && !text.contains("Old name"),
        "{text}"
    );

    let group = vec![
        titled("a", Some("First"), Placement::Unresolved),
        titled("b", Some("Second"), Placement::Unresolved),
    ];
    refresh(&mut s.app, &s.repo, Ok(group));
    let (_, activities, _) = s.app.matching_live_activities();
    assert!(activities[0].thread.is_none(), "no single name fits");
    assert_eq!(
        activities[0].recent_tail[1..3],
        ["First [idle]", "Second [idle]"]
    );
}

#[tokio::test]
async fn projects_are_told_apart_by_id_when_switching_repositories() {
    let mut s = setup();
    let other = s.app.repo_list.repos[1].path.clone();
    let answer = |project: &str, path: &Path| {
        Ok(vec![T3Thread {
            project_id: project.into(),
            ..titled("t", Some("Same"), at(path))
        }])
    };
    refresh(&mut s.app, &s.repo, answer("aaaaaaaa-1", &s.repo));
    let text = panel_text(&mut s.app);
    assert!(text.contains("project #aaaaaaaa (name unknown)"), "{text}");

    s.app.repo_list.select_repo_row(1);
    let text = panel_text(&mut s.app);
    assert!(
        !text.contains("Same") && !text.contains("aaaaaaaa"),
        "{text}"
    );
    refresh(&mut s.app, &other, answer("bbbbbbbb-2", &other));
    let text = panel_text(&mut s.app);
    assert!(text.contains("project #bbbbbbbb (name unknown)"), "{text}");
    assert!(text.contains("T3 Code"), "{text}");
    assert!(!text.contains("aaaaaaaa"), "{text}");
    // The folder name is not offered as a project name.
    assert!(!squeezed(&text).contains("projectzz-other"), "{text}");
}
