use std::path::PathBuf;

use crate::action::TasksAction;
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
    app.handle_tasks_action(TasksAction::Fetched {
        repo_id,
        generation,
        result: Ok(sample_ready_task()),
    });
    assert_eq!(app.active_aux_panel(), Some(AuxPanel::Tasks));
}
