use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::super::super::App;
use crate::action::Action;
use crate::config::Config;
use crate::worktree_details::board::Pending;
use crate::worktree_details::usage::Measurement;

fn config(dir: &Path) -> Config {
    let mut config = Config {
        root_dirs: vec![],
        write_target_override: Some(dir.join("config.toml")),
        ..Config::default()
    };
    config.ui.expand_worktrees = true;
    config
}

fn saved(dir: &Path) -> Config {
    toml::from_str(&std::fs::read_to_string(dir.join("config.toml")).unwrap()).unwrap()
}

fn git(dir: &Path, args: &[&str]) {
    let output = crate::git::process::git_command(dir)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// An app listing one repository with one linked worktree holding a file.
fn app_with_worktree(dir: &Path) -> (App, PathBuf) {
    let repo = dir.join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "init"]);
    git(&repo, &["worktree", "add", "-q", "-b", "side", "../linked"]);
    let linked = dir.join("linked");
    std::fs::write(linked.join("payload"), vec![7_u8; 64 * 1024]).unwrap();

    let mut app = App::new(config(dir)).unwrap();
    app.handle_repo_admin(Action::AddRepo(repo.canonicalize().unwrap()))
        .unwrap();
    let status =
        crate::git::status::query_status(&app.repo_list.repos[0].path, &app.config.submodules)
            .unwrap();
    // The UI uses Git's path as the row key. Windows canonical paths can have
    // an extended-length prefix that is absent from the registration.
    assert_eq!(status.worktree_info.len(), 1);
    let row = status.worktree_info[0].path.clone();
    assert_eq!(row.canonicalize().unwrap(), linked.canonicalize().unwrap());
    app.repo_list.repos[0].status = Some(status);
    (app, row)
}

/// Feed back actions until the running measurement has reported.
async fn finish_measurement(app: &mut App, linked: &Path) {
    let wait = async {
        while app.repo_list.details.usage.view(linked).0.is_some() {
            let action = app.action_rx.recv().await.unwrap();
            if matches!(
                action,
                Action::WorktreeMeasured { .. } | Action::WorktreeMeasurementStalled(_)
            ) {
                app.handle_worktree_details(action);
            }
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(30), wait)
        .await
        .expect("measurement never reported");
}

#[tokio::test]
async fn switches_persist_and_survive_a_rescan() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::new(config(dir.path())).unwrap();
    assert!(!app.repo_list.details.show_created);
    assert!(!app.repo_list.details.show_size);

    app.handle_worktree_details(Action::ToggleWorktreeCreated);
    assert!(app.repo_list.details.show_created);
    assert!(saved(dir.path()).ui.show_worktree_created);
    assert!(!saved(dir.path()).ui.show_worktree_size);

    app.handle_repo_admin(Action::RescanRepos).unwrap();
    assert!(app.repo_list.details.show_created);

    app.handle_worktree_details(Action::ToggleWorktreeCreated);
    assert!(!app.repo_list.details.show_created);
    assert!(!saved(dir.path()).ui.show_worktree_created);
}

#[tokio::test]
async fn a_switch_that_cannot_be_saved_leaves_the_view_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::new(config(dir.path())).unwrap();
    // A directory where the config file belongs makes every save fail.
    std::fs::create_dir(dir.path().join("config.toml")).unwrap();

    app.handle_worktree_details(Action::ToggleWorktreeSize);

    assert!(!app.repo_list.details.show_size);
    assert!(!app.config.ui.show_worktree_size);
    assert!(app.error_message.is_some());
}

#[tokio::test]
async fn sizes_are_measured_only_while_switched_on() {
    if !crate::git::git_test_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let (mut app, linked) = app_with_worktree(dir.path());

    app.sync_worktree_usage();
    assert!(app.repo_list.details.usage.view(&linked).0.is_none());
    assert!(app.repo_list.details.usage.view(&linked).1.is_none());

    app.handle_worktree_details(Action::ToggleWorktreeSize);
    app.sync_worktree_usage();
    assert!(matches!(
        app.repo_list.details.usage.view(&linked).0,
        Some(Pending::Running(_))
    ));
    finish_measurement(&mut app, &linked).await;

    let (_, last) = app.repo_list.details.usage.view(&linked);
    let Some(Measurement::Measured(usage)) = last.map(|finished| &finished.result) else {
        panic!("expected a measurement, got {last:?}");
    };
    assert!(usage.working_bytes >= 64 * 1024, "{usage:?}");
    assert!(usage.admin_bytes.is_some_and(|bytes| bytes > 0));

    // A finished measurement is kept, not repeated every frame.
    app.sync_worktree_usage();
    assert!(app.repo_list.details.usage.view(&linked).0.is_none());

    app.handle_worktree_details(Action::MeasureWorktrees(linked.clone()));
    assert!(app.repo_list.details.usage.view(&linked).0.is_some());
    app.handle_worktree_details(Action::ToggleWorktreeSize);
    assert!(app.repo_list.details.usage.view(&linked).0.is_none());
}

#[tokio::test]
async fn a_held_worktree_is_not_measured_again_on_its_own() {
    if !crate::git::git_test_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let (mut app, linked) = app_with_worktree(dir.path());
    app.handle_worktree_details(Action::ToggleWorktreeSize);
    app.sync_worktree_usage();

    // What removal does before it touches the directory.
    let repo = app.repo_list.repos[0].path.clone();
    app.repo_list.details.usage.hold(&repo, &linked);
    app.sync_worktree_usage();
    assert!(app.repo_list.details.usage.view(&linked).0.is_none());

    app.handle_worktree_details(Action::MeasureWorktrees(linked.clone()));
    assert!(app.repo_list.details.usage.view(&linked).0.is_none());
    let status = app.repo_list.repos[0].status.clone().unwrap();
    app.handle_action_rest(Action::RepoStatusUpdated {
        id: crate::repo_id::RepoId(repo),
        status,
    })
    .unwrap();
    app.handle_worktree_details(Action::MeasureWorktrees(linked.clone()));
    assert!(app.repo_list.details.usage.view(&linked).0.is_some());
}

#[tokio::test]
async fn measurements_survive_a_rescan() {
    if !crate::git::git_test_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let (mut app, linked) = app_with_worktree(dir.path());
    app.handle_worktree_details(Action::ToggleWorktreeSize);
    app.sync_worktree_usage();
    finish_measurement(&mut app, &linked).await;

    app.handle_repo_admin(Action::RescanRepos).unwrap();
    // The first frame after a rescan has no statuses yet.
    assert!(app.repo_list.repos[0].status.is_none());
    app.sync_worktree_usage();

    assert!(app.repo_list.details.usage.view(&linked).1.is_some());
}

#[tokio::test]
async fn a_removed_worktree_is_forgotten_even_with_sizes_off() {
    if !crate::git::git_test_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let (mut app, linked) = app_with_worktree(dir.path());
    app.handle_worktree_details(Action::MeasureWorktrees(linked.clone()));
    finish_measurement(&mut app, &linked).await;
    assert!(app.repo_list.details.usage.view(&linked).1.is_some());

    let repo = app.repo_list.repos[0].path.clone();
    git(&repo, &["worktree", "remove", "--force", "../linked"]);
    let status = crate::git::status::query_status(&repo, &app.config.submodules).unwrap();
    app.repo_list.repos[0].status = Some(status);
    app.sync_worktree_usage();

    assert!(app.repo_list.details.usage.view(&linked).1.is_none());
}

#[tokio::test]
async fn the_details_popup_swallows_the_key_that_closes_it() {
    if !crate::git::git_test_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let (mut app, linked) = app_with_worktree(dir.path());

    app.handle_worktree_details(Action::ShowWorktreeDetails(Some(linked.clone())));
    let (title, lines) = app.repo_list.popup_content().expect("popup open");
    assert_eq!(title, "side");
    assert!(lines.iter().any(|line| line.contains("linked")));

    while app.action_rx.try_recv().is_ok() {}
    app.handle_key_event(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE))
        .unwrap();

    assert!(app.repo_list.details.popup.is_none());
    assert!(app.action_rx.try_recv().is_err(), "q must not also quit");
}
