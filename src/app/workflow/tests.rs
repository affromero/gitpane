use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;

use super::{INBOX_REFRESH_COOLDOWN, InboxKey, Overlay, Page};
use crate::app::App;
use crate::config::{Config, InboxScope};
use crate::git::github::inbox::{InboxList, Preview, PullRequest};
use crate::git::test_fixture::TestRepo;
use crate::repo_id::RepoId;

fn sample_pr(repo: &str, number: u64, title: &str) -> PullRequest {
    serde_json::from_str(&format!(
        r#"{{"number":{number},"title":"{title}","isDraft":false,"repository":{{"nameWithOwner":"{repo}"}}}}"#
    ))
    .unwrap()
}

fn repo_key(name: &str) -> InboxKey {
    InboxKey::Repo(RepoId(PathBuf::from(format!("/{name}"))))
}

#[test]
fn refresh_burst_reuses_the_pending_search_until_it_completes() {
    let key = repo_key("repo-a");
    let now = Instant::now();
    let mut inbox = Overlay {
        open: true,
        reviews: false,
        key: Some(key.clone()),
        ..Overlay::default()
    };
    assert!(inbox.begin_list(key.clone(), false, true, now));
    assert!((0..8).all(|_| !inbox.begin_list(key.clone(), false, true, now)));
    assert_eq!(
        inbox.finish_list(
            key.clone(),
            false,
            Ok(InboxList::PullRequests(Vec::new())),
            now,
            true
        ),
        None
    );
    assert!(inbox.rows.as_ref().is_some_and(Result::is_ok));
    assert!(inbox.begin_list(key, false, true, now));
}

#[test]
fn a_tab_switch_only_requests_the_current_tab_while_the_inbox_is_open() {
    let key = repo_key("repo-a");
    let now = Instant::now();
    let mut inbox = Overlay {
        open: true,
        reviews: true,
        key: Some(key.clone()),
        ..Overlay::default()
    };
    assert!(inbox.begin_list(key.clone(), false, false, now));
    assert!(!inbox.begin_list(key.clone(), true, false, now));
    assert_eq!(
        inbox.finish_list(
            key.clone(),
            false,
            Err("search failed".to_owned()),
            now,
            true
        ),
        Some((key.clone(), true, false))
    );
    assert!(inbox.rows.is_none());
    assert!(inbox.begin_list(key.clone(), true, false, now));
    assert!(!inbox.begin_list(key.clone(), false, false, now));
    inbox.close();
    assert_eq!(
        inbox.finish_list(
            key.clone(),
            true,
            Ok(InboxList::PullRequests(Vec::new())),
            now,
            true
        ),
        None
    );
    assert!(inbox.review_cache.contains_key(&key));
    assert!(inbox.rows.is_none());
}

#[test]
fn overlay_defaults_to_review_requests_and_isolates_counts_per_repo() {
    let now = Instant::now();
    let repo_a = repo_key("repo-a");
    let repo_b = repo_key("repo-b");
    let mut inbox = Overlay::default();
    assert!(inbox.reviews);

    assert!(inbox.begin_list(repo_a.clone(), true, false, now));
    inbox.finish_list(
        repo_a.clone(),
        true,
        Ok(InboxList::PullRequests(vec![
            sample_pr("org/repo-a", 1, "First"),
            sample_pr("org/repo-a", 2, "Second"),
        ])),
        now,
        true,
    );
    assert!(inbox.begin_list(repo_b.clone(), true, false, now));
    inbox.finish_list(repo_b.clone(), true, Ok(InboxList::NotGithub), now, true);

    assert_eq!(inbox.review_count(Some(&repo_a)), 2);
    assert_eq!(inbox.review_count(Some(&repo_b)), 0);
    assert_eq!(inbox.review_count(None), 0);
    assert_eq!(
        inbox.fresh_cached_reviews(&repo_b, now),
        Some(InboxList::NotGithub)
    );
}

#[test]
fn review_cache_expires_after_cooldown_and_errors_back_off_without_wiping_badge() {
    let key = repo_key("repo-a");
    let start = Instant::now();
    let mut inbox = Overlay::default();

    assert!(inbox.begin_list(key.clone(), true, false, start));
    inbox.finish_list(
        key.clone(),
        true,
        Ok(InboxList::PullRequests(vec![sample_pr(
            "org/repo-a",
            7,
            "Needs review",
        )])),
        start,
        true,
    );
    assert!(!inbox.begin_list(
        key.clone(),
        true,
        false,
        start + INBOX_REFRESH_COOLDOWN - Duration::from_secs(1)
    ));

    let stale = start + INBOX_REFRESH_COOLDOWN;
    assert!(inbox.fresh_cached_reviews(&key, stale).is_none());
    assert!(inbox.begin_list(key.clone(), true, false, stale));
    inbox.finish_list(key.clone(), true, Err("offline".to_owned()), stale, true);

    assert_eq!(inbox.review_count(Some(&key)), 1);
    assert!(!inbox.begin_list(key.clone(), true, false, stale + Duration::from_secs(10)));
    assert!(inbox.begin_list(key, true, true, stale + Duration::from_secs(10)));
}

#[test]
fn background_refresh_updates_open_modal_clamps_selection_and_preserves_preview_generation() {
    let key = repo_key("repo-a");
    let now = Instant::now();
    let mut inbox = Overlay {
        open: true,
        reviews: true,
        key: Some(key.clone()),
        selected: 2,
        rows: Some(Ok(InboxList::PullRequests(vec![
            sample_pr("org/repo-a", 1, "One"),
            sample_pr("org/repo-a", 2, "Two"),
            sample_pr("org/repo-a", 3, "Three"),
        ]))),
        ..Overlay::default()
    };

    assert!(inbox.begin_list(key.clone(), true, true, now));
    inbox.finish_list(
        key.clone(),
        true,
        Ok(InboxList::PullRequests(vec![sample_pr(
            "org/repo-a",
            3,
            "Three",
        )])),
        now,
        true,
    );
    assert_eq!(inbox.selected, 0);
    assert_eq!(inbox.review_count(Some(&key)), 1);

    // Background error must not replace already-visible rows.
    assert!(inbox.begin_list(key.clone(), true, true, now));
    inbox.finish_list(key.clone(), true, Err("rate limited".to_owned()), now, true);
    assert!(matches!(
        inbox.rows,
        Some(Ok(InboxList::PullRequests(ref prs))) if prs.len() == 1
    ));

    // Background inbox completion must not invalidate an in-flight preview.
    inbox.detail = true;
    inbox.preview_generation = 4;
    assert!(inbox.begin_list(key.clone(), true, true, now));
    inbox.finish_list(
        key,
        true,
        Ok(InboxList::PullRequests(Vec::new())),
        now,
        true,
    );
    inbox.complete_preview(
        4,
        Ok(Preview {
            title: "Preview title".to_owned(),
            body: String::new(),
            targets: Vec::new(),
        }),
    );
    assert!(matches!(
        inbox.preview,
        Some(Ok(ref preview)) if preview.title == "Preview title"
    ));
}

#[test]
fn removed_repo_response_does_not_resurrect_cache_and_pruning_clears_local() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("alpha");
    TestRepo::init(&path);
    let alpha_path = path.canonicalize().unwrap();
    let mut app = App::new(Config {
        root_dirs: vec![dir.path().to_path_buf()],
        ..Config::default()
    })
    .unwrap();
    let vanished = RepoId(dir.path().join("vanished"));
    app.workflow_loaded(
        0,
        Page::Inbox {
            key: InboxKey::Repo(vanished.clone()),
            reviews: true,
            result: Ok(InboxList::PullRequests(vec![sample_pr(
                "org/vanished",
                9,
                "Old",
            )])),
        },
    );
    assert_eq!(
        app.workflow.review_count(Some(&InboxKey::Repo(vanished))),
        0
    );

    let alpha_id = RepoId(alpha_path.clone());
    app.workflow_loaded(
        0,
        Page::Inbox {
            key: InboxKey::Repo(alpha_id.clone()),
            reviews: true,
            result: Ok(InboxList::PullRequests(vec![sample_pr(
                "org/alpha",
                1,
                "Alpha PR",
            )])),
        },
    );
    app.workflow_loaded(
        0,
        Page::Inbox {
            key: InboxKey::Local,
            reviews: true,
            result: Ok(InboxList::PullRequests(vec![sample_pr(
                "org/alpha",
                1,
                "Alpha PR",
            )])),
        },
    );
    assert_eq!(
        app.workflow
            .review_count(Some(&InboxKey::Repo(alpha_id.clone()))),
        1
    );
    assert_eq!(app.workflow.review_count(Some(&InboxKey::Local)), 1);

    app.workflow
        .retain_repo_caches(&HashSet::from([alpha_id.clone()]));
    assert_eq!(
        app.workflow
            .review_count(Some(&InboxKey::Repo(alpha_id.clone()))),
        1
    );
    assert_eq!(app.workflow.review_count(Some(&InboxKey::Local)), 0);

    app.workflow.prune_review_cache(&[alpha_path]);
    assert_eq!(
        app.workflow.review_count(Some(&InboxKey::Repo(alpha_id))),
        0
    );
}

#[test]
fn inbox_scope_controls_shortcut_badge_title_and_help_entry() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("alpha");
    TestRepo::init(&path);
    let alpha_path = path.canonicalize().unwrap();
    let alpha_id = RepoId(alpha_path);

    // Scope = Off disables F6, status bar hint, and help entry.
    let mut off_config = Config {
        root_dirs: vec![dir.path().to_path_buf()],
        ..Config::default()
    };
    off_config.github.inbox = InboxScope::Off;
    let mut off_app = App::new(off_config).unwrap();
    off_app.show_help = true;
    assert!(
        !off_app
            .workflow_key(KeyEvent::new(KeyCode::F(6), KeyModifiers::NONE))
            .unwrap()
    );
    assert!(!off_app.workflow.is_open());

    let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
    terminal.draw(|frame| off_app.draw(frame).unwrap()).unwrap();
    assert!(off_app.status_bar.inbox_hint.is_none());
    let screen: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    assert!(!screen.contains("Open PR inbox"));

    // Default Scope = Selected opens on Review requests with the repo name in the title.
    let mut app = App::new(Config {
        root_dirs: vec![dir.path().to_path_buf()],
        ..Config::default()
    })
    .unwrap();
    app.workflow_loaded(
        0,
        Page::Inbox {
            key: InboxKey::Repo(alpha_id.clone()),
            reviews: true,
            result: Ok(InboxList::PullRequests(vec![sample_pr(
                "org/alpha",
                42,
                "Review me",
            )])),
        },
    );
    assert_eq!(app.active_inbox_key(), Some(InboxKey::Repo(alpha_id)));
    assert!(
        app.workflow_key(KeyEvent::new(KeyCode::F(6), KeyModifiers::NONE))
            .unwrap()
    );
    assert!(app.workflow.is_open());
    assert!(app.workflow.reviews);

    terminal.draw(|frame| app.draw(frame).unwrap()).unwrap();
    assert_eq!(app.status_bar.inbox_hint, Some(1));
    let modal_screen: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    assert!(modal_screen.contains("PR inbox · alpha · Review requests"));
    assert!(modal_screen.contains("org/alpha #42"));
}

/// Renders the overlay and returns its text, checking that both side borders
/// of the popup survive wide characters on every row.
fn zh_overlay(app: &App, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|frame| app.draw_workflow(frame, frame.area()))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let popup = width.min(86);
    let left = (width - popup) / 2;
    let top = (height - height.min(18)) / 2;
    for y in top + 1..top + height.min(18) - 1 {
        for x in [left, left + popup - 1] {
            assert_eq!(buffer[(x, y)].symbol(), "│", "row {y} column {x}");
        }
    }
    let mut text = String::new();
    for y in 0..height {
        let mut x = 0;
        while x < width {
            let symbol = buffer[(x, y)].symbol();
            text.push_str(symbol);
            x += crate::text_width::width(symbol).max(1) as u16;
        }
        text.push('\n');
    }
    text
}

#[test]
fn zh_tw_inbox_list_and_preview_keep_borders_and_columns() {
    crate::i18n::set_language("zh-TW");
    let mut app = App::new(Config {
        root_dirs: vec![],
        ..Config::default()
    })
    .unwrap();
    app.workflow.open = true;
    app.workflow.key = Some(InboxKey::Local);
    app.workflow.rows = Some(Ok(InboxList::PullRequests(vec![sample_pr(
        "owner/repo",
        7,
        &"修正中文標題".repeat(10),
    )])));
    for (width, height) in [(100, 24), (41, 10)] {
        let text = zh_overlay(&app, width, height);
        assert!(text.contains("PR 收件匣 · 審查請求"), "{text}");
        assert!(text.contains("owner/repo #7"), "{text}");
    }

    app.mux = crate::session::env::Multiplexer::None;
    app.workflow.detail = true;
    app.workflow.complete_preview(
        0,
        Ok(Preview {
            title: "中文預覽".into(),
            body: String::new(),
            targets: vec![(PathBuf::from("/work/功能"), vec!["agent".into()])],
        }),
    );
    for (width, height) in [(100, 24), (41, 12)] {
        let text = zh_overlay(&app, width, height);
        assert!(text.contains("工作樹    功能"), "{text}");
        // The session row starts in the same column as the worktree name.
        assert!(text.contains("工作階段  agent"), "{text}");
    }
}
