use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Output};

use serde_json::{Value, json};

use super::*;

/// The final answer only, for tests that do not care about the first step.
fn probe_with(
    request: &Request,
    cache: &mut Cache,
    run: impl Fn(&[&str]) -> std::io::Result<Output>,
) -> Result<Vec<T3Thread>, T3Error> {
    super::probe_with(request, cache, run, |_| {})
}

fn exit(code: u8) -> ExitStatus {
    #[cfg(unix)]
    {
        std::os::unix::process::ExitStatusExt::from_raw(i32::from(code) << 8)
    }
    #[cfg(windows)]
    {
        std::os::windows::process::ExitStatusExt::from_raw(u32::from(code))
    }
}

fn ok(value: Value) -> std::io::Result<Output> {
    Ok(Output {
        status: exit(0),
        stdout: value.to_string().into_bytes(),
        stderr: Vec::new(),
    })
}

fn fail(stderr: &str) -> std::io::Result<Output> {
    Ok(Output {
        status: exit(1),
        stdout: Vec::new(),
        stderr: stderr.as_bytes().to_vec(),
    })
}

/// A list row shaped like `t3 0.1.18` output, including private fields.
fn row(id: &str, status: &str) -> Value {
    json!({
        "threadId": id, "projectId": "P", "title": format!("name of {id}"),
        "link": "SECRET-LINK", "status": status,
        "providerInstanceId": "codex", "settled": false, "snoozed": false,
        "waitingForInput": false, "updatedAt": "u1",
    })
}

fn with(mut value: Value, key: &str, to: Value) -> Value {
    value[key] = to;
    value
}

fn detail(id: &str, folder: Value) -> Value {
    json!({
        "thread": {"threadId": id, "projectId": "P", "title": "SECRET-TITLE", "worktreePath": folder},
        "messages": [], "error": "SECRET-ERROR",
    })
}

struct Checkouts {
    _dir: tempfile::TempDir,
    repo: PathBuf,
    worktree: PathBuf,
}

/// A repository with a linked worktree nested inside it.
fn checkouts() -> Checkouts {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().canonicalize().unwrap().join("group/repo");
    let worktree = repo.join(".worktrees/feature");
    std::fs::create_dir_all(&repo).unwrap();
    crate::git::test_fixture::TestRepo::init(&repo);
    std::fs::create_dir_all(worktree.join("src")).unwrap();
    // What `git worktree add` leaves behind, without needing Git to run.
    let admin = repo.join(".git/worktrees/feature");
    std::fs::create_dir_all(&admin).unwrap();
    std::fs::write(admin.join("HEAD"), "ref: refs/heads/feature\n").unwrap();
    std::fs::write(admin.join("commondir"), "../..\n").unwrap();
    let link = worktree.join(".git");
    std::fs::write(admin.join("gitdir"), format!("{}\n", link.display())).unwrap();
    std::fs::write(link, format!("gitdir: {}\n", admin.display())).unwrap();
    Checkouts {
        _dir: dir,
        repo,
        worktree,
    }
}

fn request(paths: &Checkouts) -> Request {
    Request {
        cancelled: Arc::default(),
        command: "t3".into(),
        timeout: Duration::from_secs(5),
        max_lookups: 8,
        repo: paths.repo.clone(),
        checkouts: vec![paths.repo.clone(), paths.worktree.clone()],
        project_roots: Vec::new(),
    }
}

fn root_of(thread: &T3Thread) -> Option<&Path> {
    match &thread.placement {
        Placement::Checkout { root, .. } => Some(root),
        _ => None,
    }
}

#[test]
fn reported_statuses_map_to_known_states_or_unknown() {
    let paths = checkouts();
    let cases = [
        ("running", json!(false), Some(AgentState::Working)),
        ("queued", json!(false), Some(AgentState::Working)),
        ("waiting", json!(false), Some(AgentState::Working)),
        ("running", json!(true), Some(AgentState::Blocked)),
        ("waiting", json!(true), Some(AgentState::Blocked)),
        // An older server does not say whether a question is open.
        ("waiting", Value::Null, None),
        ("idle", json!(false), Some(AgentState::Idle)),
        ("completed", json!(false), Some(AgentState::Idle)),
        ("interrupted", json!(false), Some(AgentState::Idle)),
        ("failed", json!(false), Some(AgentState::Error)),
        ("some-future-status", json!(false), None),
    ];
    for (status, waiting, expected) in cases {
        let listed = json!([with(row("a", status), "waitingForInput", waiting.clone())]);
        let folder = json!(paths.worktree);
        let threads = probe_with(&request(&paths), &mut Cache::default(), |args| {
            ok(if args[1] == "list" {
                listed.clone()
            } else {
                detail("a", folder.clone())
            })
        })
        .unwrap();
        assert_eq!(threads[0].status.state(), expected, "{status} / {waiting}");
        // An unknown state never becomes a row marker.
        assert_eq!(threads[0].marker().is_some(), expected.is_some());
    }
}

#[test]
fn threads_map_to_the_innermost_checkout_of_the_reported_path() {
    let paths = checkouts();
    let gone = paths.repo.join(".worktrees/deleted");
    let outside = paths.repo.parent().unwrap().to_path_buf();
    let threads = probe_with(&request(&paths), &mut Cache::default(), |args| {
        ok(match (args[1], args[2]) {
            ("list", _) => json!([
                row("worktree", "running"),
                row("subfolder", "running"),
                row("repo", "running"),
                row("gone", "running"),
                row("relative", "running"),
                row("no-checkout", "running"),
            ]),
            (_, "worktree") => detail("worktree", json!(paths.worktree)),
            (_, "subfolder") => detail("subfolder", json!(paths.worktree.join("src"))),
            (_, "repo") => detail("repo", json!(paths.repo)),
            (_, "gone") => detail("gone", json!(gone)),
            (_, "relative") => detail("relative", json!("group/repo")),
            (_, id) => detail(id, json!(outside)),
        })
    })
    .unwrap();
    let roots: Vec<_> = threads.iter().map(root_of).collect();
    assert_eq!(
        roots,
        [
            Some(paths.worktree.as_path()),
            Some(paths.worktree.as_path()),
            Some(paths.repo.as_path()),
            None,
            None,
            None,
        ]
    );
    // The nested worktree's thread must not mark the outer repository.
    let marker = threads[0].marker().unwrap();
    assert!(marker.is_at(&paths.worktree));
    #[cfg(windows)]
    {
        let ordinary = paths
            .worktree
            .to_str()
            .unwrap()
            .strip_prefix(r"\\?\")
            .unwrap();
        assert!(marker.is_at(Path::new(ordinary)));
    }
    assert!(!marker.is_at(&paths.repo));
}

#[cfg(unix)]
#[test]
fn a_symlinked_path_matches_both_spellings() {
    let paths = checkouts();
    let link = paths.repo.parent().unwrap().join("alias");
    std::os::unix::fs::symlink(&paths.worktree, &link).unwrap();
    let threads = probe_with(&request(&paths), &mut Cache::default(), |args| {
        ok(if args[1] == "list" {
            json!([row("a", "running")])
        } else {
            detail("a", json!(link))
        })
    })
    .unwrap();
    let marker = threads[0].marker().unwrap();
    assert!(marker.is_at(&paths.worktree) && marker.is_at(&link));

    // A symlink from an unrelated checkout into a worktree subdirectory
    // must never make the unrelated checkout look busy.
    let nested = paths.repo.join("elsewhere");
    std::os::unix::fs::symlink(paths.worktree.join("src"), &nested).unwrap();
    let threads = probe_with(&request(&paths), &mut Cache::default(), |args| {
        ok(if args[1] == "list" {
            json!([row("a", "running")])
        } else {
            detail("a", json!(nested))
        })
    })
    .unwrap();
    let marker = threads[0].marker().unwrap();
    assert!(marker.is_at(&paths.worktree));
    assert!(!marker.is_at(&paths.repo));
}

/// Answers `list` by folder: `owners` are folders resolving to project P.
fn project_folder_run(
    owners: Vec<PathBuf>,
    parent_project: Option<&'static str>,
) -> impl Fn(&[&str]) -> std::io::Result<Output> {
    move |args| {
        if args[1] == "show" {
            return ok(detail(args[2], Value::Null));
        }
        if owners.contains(&Path::new(args[3]).canonicalize().unwrap()) {
            return ok(json!([row("a", "completed")]));
        }
        match parent_project {
            Some(project) => ok(json!([with(row("z", "idle"), "projectId", json!(project))])),
            None => fail("No T3 Code project matches 'x'. Pass a project id."),
        }
    }
}

#[test]
fn project_folder_threads_need_a_declared_and_confirmed_folder() {
    let paths = checkouts();
    let parent = paths.repo.parent().unwrap().to_path_buf();
    let own = vec![paths.repo.clone()];
    let inherited = vec![paths.repo.clone(), parent];
    let declared = vec![paths.repo.clone()];
    let cases = [
        ("not declared", own.clone(), None, vec![], false),
        ("declared", own.clone(), None, declared.clone(), true),
        // The repo sits in a larger project; its threads run in the parent.
        ("inherited", inherited, None, declared.clone(), false),
        ("parent is another project", own, Some("Q"), declared, true),
    ];
    for (name, owners, parent_project, project_roots, placed) in cases {
        let request = Request {
            project_roots,
            ..request(&paths)
        };
        let run = project_folder_run(owners, parent_project);
        let threads = probe_with(&request, &mut Cache::default(), run).unwrap();
        let expected = placed.then_some(paths.repo.as_path());
        assert_eq!(root_of(&threads[0]), expected, "{name}");
        if !placed {
            assert_eq!(threads[0].placement, Placement::ProjectFolder, "{name}");
        }
    }
}

#[test]
fn a_linked_worktree_is_never_accepted_as_the_project_folder() {
    // T3 maps a linked worktree to the project owning the main checkout, so it
    // resolves to the project and its parent does not, just like a real root.
    let paths = checkouts();
    assert!(gix::open(&paths.worktree).is_ok(), "fixture is a worktree");
    let declared = |project_roots| Request {
        project_roots,
        ..request(&paths)
    };
    let owners = vec![paths.repo.clone(), paths.worktree.clone()];
    let place = |request: &Request| {
        let run = project_folder_run(owners.clone(), None);
        let threads = probe_with(request, &mut Cache::default(), run).unwrap();
        root_of(&threads[0]).map(Path::to_path_buf)
    };
    assert_eq!(place(&declared(vec![paths.worktree.clone()])), None);
    let both = vec![paths.worktree.clone(), paths.repo.clone()];
    assert_eq!(place(&declared(both)), Some(paths.repo.clone()));
}

#[test]
fn busy_or_failing_threads_cannot_starve_the_lookup_of_others() {
    let paths = checkouts();
    // Every refresh changes the busy threads; "stuck" never answers in time.
    for blockers in [["busy-1", "busy-2"], ["stuck", "busy"]] {
        let tick = RefCell::new(0);
        let run = |args: &[&str]| {
            if args[2] == "stuck" {
                return Err(std::io::Error::from(ErrorKind::TimedOut));
            }
            ok(if args[1] == "list" {
                *tick.borrow_mut() += 1;
                let changed = json!(format!("u{}", tick.borrow()));
                json!([
                    with(row(blockers[0], "running"), "updatedAt", changed.clone()),
                    with(row(blockers[1], "running"), "updatedAt", changed),
                    row("idle", "idle"),
                ])
            } else {
                detail(args[2], json!(paths.repo))
            })
        };
        let request = Request {
            max_lookups: 1,
            ..request(&paths)
        };
        let mut cache = Cache::default();
        for _ in 0..2 {
            probe_with(&request, &mut cache, run).unwrap();
        }
        let third = probe_with(&request, &mut cache, run).unwrap();
        assert_eq!(third[2].id, "idle");
        assert_eq!(root_of(&third[2]), Some(paths.repo.as_path()));
    }
}

#[test]
fn only_current_threads_are_listed_and_none_is_an_answer() {
    let paths = checkouts();
    let folder = json!(paths.repo);
    let threads = probe_with(&request(&paths), &mut Cache::default(), |args| {
        ok(if args[1] == "list" {
            json!([
                with(row("settled", "completed"), "settled", json!(true)),
                with(row("moved", "running"), "movedTo", json!({"threadId": "x"})),
                with(row("snoozed-idle", "idle"), "snoozed", json!(true)),
                with(row("snoozed-busy", "running"), "snoozed", json!(true)),
            ])
        } else {
            detail(args[2], folder.clone())
        })
    })
    .unwrap();
    let ids: Vec<_> = threads.iter().map(|thread| thread.id.as_str()).collect();
    assert_eq!(ids, ["snoozed-busy"]);

    for empty in [
        ok(json!([])),
        fail("No T3 Code project matches '/repo'. Pass a project id or a path inside a project."),
    ] {
        let answer = RefCell::new(Some(empty));
        let run = |_: &[&str]| answer.borrow_mut().take().unwrap();
        assert_eq!(
            probe_with(&request(&paths), &mut Cache::default(), run),
            Ok(Vec::new())
        );
    }
}

#[test]
fn failures_are_unknown_and_never_an_empty_list() {
    let paths = checkouts();
    let io = |kind: ErrorKind| Err(std::io::Error::from(kind));
    let cases = [
        (io(ErrorKind::NotFound), T3Error::NotInstalled),
        (io(ErrorKind::TimedOut), T3Error::TimedOut),
        (io(ErrorKind::InvalidData), T3Error::TooMuchOutput),
        (
            fail("No running T3 Code server uses /demo/.t3. Start T3 Code, then retry."),
            T3Error::NotRunning,
        ),
        (fail("SECRET-DETAIL"), T3Error::CommandFailed),
        (ok(json!({"threads": []})), T3Error::UnexpectedOutput),
        (
            ok(json!([row("a", "running"), row("a", "idle")])),
            T3Error::UnexpectedOutput,
        ),
        (ok(json!([row("\n", "idle")])), T3Error::UnexpectedOutput),
        (
            ok(json!([
                row("a", "running"),
                with(row("b", "idle"), "projectId", json!("Q"))
            ])),
            T3Error::UnexpectedOutput,
        ),
        (ok(json!([{"threadId": "a"}])), T3Error::UnexpectedOutput),
    ];
    for (answer, expected) in cases {
        let answer = RefCell::new(Some(answer));
        let run = |_: &[&str]| answer.borrow_mut().take().unwrap();
        let error = probe_with(&request(&paths), &mut Cache::default(), run).unwrap_err();
        assert_eq!(error, expected);
        assert!(!error.reason().contains("SECRET"));
    }
}

#[test]
fn cancellation_after_listing_skips_all_detail_commands() {
    let paths = checkouts();
    let request = request(&paths);
    let result = super::probe_with(
        &request,
        &mut Cache::default(),
        |args| {
            assert_eq!(args[1], "list");
            ok(json!([row("a", "running")]))
        },
        |_| request.cancelled.store(true, Ordering::Relaxed),
    );
    assert!(result.is_err());
}

#[test]
fn cancelling_the_last_lookup_preserves_completed_locations_for_the_next_visit() {
    let paths = checkouts();
    let request = request(&paths);
    let mut cache = Cache::default();
    let rows = json!([row("a", "running"), row("b", "idle")]);
    let first = probe_with(&request, &mut cache, |args| match (args[1], args[2]) {
        ("list", _) => ok(rows.clone()),
        ("show", "a") => ok(detail("a", json!(paths.repo))),
        _ => {
            request.cancelled.store(true, Ordering::Relaxed);
            Err(std::io::Error::from(ErrorKind::Interrupted))
        }
    });
    assert!(first.is_err());
    request.cancelled.store(false, Ordering::Relaxed);
    let next = probe_with(&request, &mut cache, |args| match (args[1], args[2]) {
        ("list", _) => ok(rows.clone()),
        ("show", "b") => ok(detail("b", json!(paths.worktree))),
        _ => panic!("unexpected lookup {args:?}"),
    })
    .unwrap();
    assert_eq!(root_of(&next[0]), Some(paths.repo.as_path()));
    assert_eq!(root_of(&next[1]), Some(paths.worktree.as_path()));
}

#[test]
fn the_same_thread_id_in_a_different_project_is_located_again() {
    let paths = checkouts();
    let mut cache = Cache::default();
    for (project, dir) in [("P", &paths.repo), ("Q", &paths.worktree)] {
        let threads = probe_with(&request(&paths), &mut cache, |args| {
            if args[1] == "list" {
                return ok(json!([with(
                    row("a", "running"),
                    "projectId",
                    json!(project)
                )]));
            }
            let mut reply = detail("a", json!(dir));
            reply["thread"]["projectId"] = json!(project);
            ok(reply)
        })
        .unwrap();
        assert_eq!(root_of(&threads[0]), Some(dir.as_path()));
    }
}

#[test]
fn names_come_from_the_row_with_the_same_id_and_follow_a_rename() {
    let paths = checkouts();
    let list = RefCell::new(json!([]));
    let mut cache = Cache::default();
    let mut names = |rows: Value| {
        *list.borrow_mut() = rows;
        let threads = probe_with(&request(&paths), &mut cache, |args| {
            ok(if args[1] == "list" {
                list.borrow().clone()
            } else {
                // Every thread works in the same folder.
                detail(args[2], json!(paths.worktree))
            })
        })
        .unwrap();
        threads
            .into_iter()
            .map(|thread| (thread.id, thread.title))
            .collect::<Vec<_>>()
    };
    let titled = |id: &str, title: Value| with(row(id, "idle"), "title", title);
    let mut unnamed = row("d", "idle");
    unnamed.as_object_mut().unwrap().remove("title");
    let named = |id: &str, title: &str| (id.to_owned(), Some(title.to_owned()));
    assert_eq!(
        names(json!([
            titled("a", json!("修正登入測試")),
            titled("b", json!(" two\n\u{1b}lines\u{202e} ")),
            titled("c", json!("  ")),
            unnamed,
            titled("e", Value::Null),
        ])),
        [
            named("a", "修正登入測試"),
            named("b", "two lines"),
            ("c".to_owned(), None),
            ("d".to_owned(), None),
            ("e".to_owned(), None),
        ]
    );
    // Same `updatedAt`, so the folder is cached. The name must not be.
    let renamed = json!([titled("b", json!("B")), titled("a", json!("A"))]);
    assert_eq!(names(renamed), [named("b", "B"), named("a", "A")]);
}

#[test]
fn a_failed_folder_lookup_keeps_the_state_but_not_a_location() {
    let paths = checkouts();
    let other_thread = detail("other", json!(paths.repo));
    let no_path_key = json!({"thread": {"threadId": "a", "projectId": "P"}});
    for answer in [other_thread, no_path_key] {
        let threads = probe_with(&request(&paths), &mut Cache::default(), |args| {
            ok(if args[1] == "list" {
                json!([row("a", "running")])
            } else {
                answer.clone()
            })
        })
        .unwrap();
        assert_eq!(threads[0].status.state(), Some(AgentState::Working));
        assert_eq!(threads[0].placement, Placement::Unresolved);
    }
}

#[test]
fn lookups_are_metadata_only_bounded_and_reused_until_a_thread_changes() {
    let paths = checkouts();
    let folder = json!(paths.repo);
    let calls = RefCell::new(Vec::<Vec<String>>::new());
    let updated = RefCell::new("u1");
    let run = |args: &[&str]| {
        calls
            .borrow_mut()
            .push(args.iter().map(|arg| (*arg).to_owned()).collect());
        ok(if args[1] == "list" {
            json!([
                row("idle", "idle"),
                with(
                    row("busy", "running"),
                    "updatedAt",
                    json!(*updated.borrow())
                ),
            ])
        } else {
            detail(args[2], folder.clone())
        })
    };
    let shown = || -> Vec<String> {
        let calls = calls.borrow();
        let shown = calls.iter().filter(|call| call[1] == "show");
        shown.map(|call| call[2].clone()).collect()
    };
    let request = Request {
        max_lookups: 1,
        ..request(&paths)
    };
    let mut cache = Cache::default();

    let first = probe_with(&request, &mut cache, run).unwrap();
    assert_eq!(shown(), ["busy"], "active threads are looked up first");
    assert_eq!(first[1].placement, Placement::Unresolved);

    let second = probe_with(&request, &mut cache, run).unwrap();
    assert_eq!(shown(), ["busy", "idle"]);
    assert!(second.iter().all(|thread| root_of(thread).is_some()));

    *updated.borrow_mut() = "u2";
    probe_with(&request, &mut cache, run).unwrap();
    assert_eq!(shown(), ["busy", "idle", "busy"]);

    for call in calls.borrow().iter().filter(|call| call[1] == "show") {
        let position = call.iter().position(|arg| arg == "--messages").unwrap();
        assert_eq!(call[position + 1], "0", "no conversation is requested");
    }
}

#[test]
fn messages_links_and_run_errors_never_enter_gitpane_state() {
    let paths = checkouts();
    let mut cache = Cache::default();
    let threads = probe_with(&request(&paths), &mut cache, |args| {
        ok(if args[1] == "list" {
            json!([row("a", "failed")])
        } else {
            detail("a", json!(paths.repo))
        })
    })
    .unwrap();
    assert!(!format!("{threads:?}{cache:?}").contains("SECRET"));
}

#[cfg(unix)]
#[test]
fn probe_runs_the_configured_command_and_enforces_the_timeout() {
    use std::os::unix::fs::PermissionsExt;
    let paths = checkouts();
    let script = paths.repo.join("fake t3");
    let write = |body: &str| {
        std::fs::write(&script, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    let list = json!([row("a", "running")]);
    let show = detail("a", json!(paths.worktree));
    write(&format!(
        "if [ \"$2\" = list ]; then printf '%s' '{list}'; else printf '%s' '{show}'; fi"
    ));
    let mut request = Request {
        command: script.to_str().unwrap().to_owned(),
        ..request(&paths)
    };
    let threads = probe(&request, &mut Cache::default(), |_| {}).unwrap();
    assert_eq!(root_of(&threads[0]), Some(paths.worktree.as_path()));

    write("sleep 30");
    let cancelled = request.cancelled.clone();
    let stop = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        cancelled.store(true, Ordering::Relaxed);
    });
    let started = std::time::Instant::now();
    assert_eq!(
        probe(&request, &mut Cache::default(), |_| {}),
        Err(T3Error::CommandFailed)
    );
    stop.join().unwrap();
    assert!(started.elapsed() < request.timeout);
    request.cancelled.store(false, Ordering::Relaxed);
    request.timeout = Duration::from_millis(200);
    assert_eq!(
        probe(&request, &mut Cache::default(), |_| {}),
        Err(T3Error::TimedOut)
    );
    request.command = paths.repo.join("missing").to_str().unwrap().to_owned();
    assert_eq!(
        probe(&request, &mut Cache::default(), |_| {}),
        Err(T3Error::NotInstalled)
    );
}

#[cfg(windows)]
#[test]
fn windows_project_lookup_sends_ordinary_drive_and_network_paths_to_t3() {
    for (root, expected) in [
        (r"\\?\C:\demo web", r"C:\demo web"),
        (r"\\?\UNC\host\share\demo", r"\\host\share\demo"),
    ] {
        let run = |args: &[&str]| {
            assert_eq!(args, ["thread", "list", "--project", expected, "--json"]);
            ok(json!([]))
        };
        assert!(list(&run, Path::new(root)).unwrap().is_empty());
    }
}

#[cfg(windows)]
#[test]
fn windows_probe_captures_both_streams_and_stops_on_timeout() {
    let cmd = |body: &str, timeout| {
        liveness::cancellable_probe(
            Command::new("cmd.exe").args(["/d", "/c", body]),
            timeout,
            &AtomicBool::new(false),
        )
    };
    let output = cmd("echo hello & echo warning 1>&2", Duration::from_secs(5)).unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), "hello");
    assert_eq!(String::from_utf8(output.stderr).unwrap().trim(), "warning");
    let flood = format!("for /l %i in (1,1,2048) do @echo {}", "x".repeat(1024));
    assert_eq!(
        cmd(&flood, Duration::from_secs(15)).unwrap_err().kind(),
        ErrorKind::InvalidData
    );
    assert_eq!(
        cmd(
            "for /l %i in (1,1,2147483647) do @rem wait",
            Duration::from_millis(100)
        )
        .unwrap_err()
        .kind(),
        ErrorKind::TimedOut
    );
}

/// `t3` is a wrapper that starts further processes, so stopping only the
/// direct child on a timeout would leave the real work running.
#[cfg(unix)]
#[test]
fn a_timeout_also_stops_the_processes_t3_started() {
    use std::os::unix::fs::PermissionsExt;
    use std::time::Instant;

    /// Stops the descendant when an assertion fails, so nothing leaks.
    struct Descendant(i32);
    impl Descendant {
        fn is_gone(&self) -> bool {
            let result = unsafe { libc::kill(self.0, 0) };
            result == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        }
    }
    impl Drop for Descendant {
        fn drop(&mut self) {
            if !self.is_gone() {
                unsafe { libc::kill(self.0, libc::SIGKILL) };
            }
        }
    }

    let paths = checkouts();
    let script = paths.repo.join("fake-t3");
    // `wait` keeps the script running only while `sleep` is alive, so timing
    // out proves the descendant was still there when the deadline passed.
    let body = "#!/bin/sh\nsleep 30 &\necho $! > \"$0.pid\"\nwait\n";
    std::fs::write(&script, body).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let request = Request {
        command: script.to_str().unwrap().to_owned(),
        timeout: Duration::from_secs(1),
        ..request(&paths)
    };

    let result = probe(&request, &mut Cache::default(), |_| {});
    let pid = std::fs::read_to_string(paths.repo.join("fake-t3.pid")).unwrap();
    let descendant = Descendant(pid.trim().parse().unwrap());
    assert_eq!(result, Err(T3Error::TimedOut));

    // The orphan is reaped by init, which may take a moment.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !descendant.is_gone() {
        assert!(
            Instant::now() < deadline,
            "descendant {} outlived the t3 timeout",
            descendant.0
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn threads_are_reported_before_they_are_located_but_never_placed_by_guess() {
    let paths = checkouts();
    let run = |args: &[&str]| {
        ok(if args[1] == "list" {
            json!([row("a", "running"), row("b", "idle")])
        } else if args[2] == "a" {
            detail("a", json!(paths.worktree))
        } else {
            detail("b", Value::Null)
        })
    };
    let mut cache = Cache::default();
    let mut refresh = || {
        let mut early = None;
        let last =
            super::probe_with(&request(&paths), &mut cache, run, |t| early = Some(t)).unwrap();
        (early.expect("locations were still open"), last)
    };

    let (early, last) = refresh();
    assert_eq!(early[0].status.state(), Some(AgentState::Working));
    assert!(early.iter().all(|t| t.placement == Placement::Pending));
    assert!(early.iter().all(|t| t.marker().is_none()));
    assert_eq!(root_of(&last[0]), Some(paths.worktree.as_path()));
    assert_eq!(last[1].placement, Placement::ProjectFolder);

    // A location T3 already confirmed for the unchanged thread is shown at once.
    let (early, _) = refresh();
    assert_eq!(root_of(&early[0]), Some(paths.worktree.as_path()));
    assert_eq!(early[1].placement, Placement::Pending);
}

#[test]
fn no_early_report_without_threads_or_after_a_failure() {
    let paths = checkouts();
    for answer in [ok(json!([])), fail("No running T3 Code server uses x.")] {
        let answer = RefCell::new(Some(answer));
        let run = |_: &[&str]| answer.borrow_mut().take().unwrap();
        let _ = super::probe_with(&request(&paths), &mut Cache::default(), run, |_| {
            panic!("nothing was listed")
        });
    }
}
