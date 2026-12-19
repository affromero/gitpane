use super::*;
use std::sync::atomic::AtomicUsize;

fn test_cfg() -> EventLoopConfig {
    EventLoopConfig {
        status_refresh_throttle: Duration::from_millis(80),
        transient_cwd_hold: Duration::from_millis(350),
        view_coalesce: Duration::from_millis(40),
        initial_backoff: Duration::from_millis(15),
        max_backoff: Duration::from_millis(60),
        min_healthy_stream: Duration::from_millis(200),
        max_instant_failures: 3,
        poll_slice: Duration::from_millis(15),
    }
}

#[test]
fn parses_view_process_and_status_events_and_ignores_client_churn() {
    let view = r#"{"type":"session_event","payload":{"session_id":"session:1","event":{"type":"session_view_changed","payload":{"revision":4}}}}"#;
    assert_eq!(
        parse_rex_event_line(view),
        Some(RexEvent::View {
            session_id: "session:1".into(),
        })
    );

    let proc_cd = r#"{"type":"session_event","payload":{"session_id":"session:1","event":{"type":"block_event","payload":{"block_id":"block:2","creator_name":"com.superlogical.terminal","name":"process_changed","payload":{"generation":4,"foreground":{"pid":101,"name":"zsh","cwd":"/tmp/demo-cli"}}}}}}"#;
    assert_eq!(
        parse_rex_event_line(proc_cd),
        Some(RexEvent::Process {
            block_id: "block:2".into(),
            cwd: Some(PathBuf::from("/tmp/demo-cli")),
            foreground_name: Some("zsh".into()),
            cwd_stable: true,
        })
    );

    let transient_git = r#"{"type":"session_event","payload":{"session_id":"session:1","event":{"type":"block_event","payload":{"block_id":"block:2","creator_name":"com.superlogical.terminal","name":"process_changed","payload":{"child":{"pid":100,"name":"zsh","cwd":"/tmp/demo-web"},"foreground":{"pid":102,"name":"git","cwd":"/tmp/demo-cli"}}}}}}"#;
    assert_eq!(
        parse_rex_event_line(transient_git),
        Some(RexEvent::Process {
            block_id: "block:2".into(),
            cwd: Some(PathBuf::from("/tmp/demo-cli")),
            foreground_name: Some("git".into()),
            cwd_stable: false,
        })
    );

    let status = r#"{"type":"session_event","payload":{"session_id":"session:1","event":{"type":"block_event","payload":{"block_id":"block:2","creator_name":"com.superlogical.terminal","name":"program_status_changed","payload":{"records":[]}}}}}"#;
    assert_eq!(
        parse_rex_event_line(status),
        Some(RexEvent::ProgramStatus {
            block_id: "block:2".into(),
        })
    );

    // Client connect/disconnect and non-terminal block events must be ignored to avoid loops.
    let client = r#"{"type":"session_event","payload":{"session_id":"session:1","event":{"type":"client_connected","payload":{"client_id":"client:9"}}}}"#;
    assert_eq!(parse_rex_event_line(client), None);

    let webview = r#"{"type":"session_event","payload":{"session_id":"session:1","event":{"type":"block_event","payload":{"block_id":"block:3","creator_name":"com.superlogical.webview","name":"process_changed","payload":{}}}}}"#;
    assert_eq!(parse_rex_event_line(webview), None);
}

#[cfg(unix)]
#[test]
fn event_loop_coalesces_views_dedupes_processes_and_emits_trailing_status() {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let stop = Arc::new(AtomicBool::new(false));
    let paused = Arc::new(AtomicBool::new(false));
    let child_slot: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
    let probe_calls = Arc::new(AtomicUsize::new(0));
    let probe_calls_bg = Arc::clone(&probe_calls);

    let script = concat!(
        r#"printf '\377\376bad-utf8\n"#,
        r#"{"type":"session_event","payload":{"session_id":"session:1","event":{"type":"session_view_changed","payload":{"revision":1}}}}\n"#,
        r#"{"type":"session_event","payload":{"session_id":"session:1","event":{"type":"session_view_changed","payload":{"revision":2}}}}\n"#,
        r#"{"type":"session_event","payload":{"session_id":"session:1","event":{"type":"session_view_changed","payload":{"revision":3}}}}\n"#,
        r#"{"type":"session_event","payload":{"session_id":"session:1","event":{"type":"block_event","payload":{"block_id":"block:2","creator_name":"com.superlogical.terminal","name":"process_changed","payload":{"foreground":{"name":"zsh","cwd":"/tmp"}}}}}}\n"#,
        r#"{"type":"session_event","payload":{"session_id":"session:1","event":{"type":"block_event","payload":{"block_id":"block:2","creator_name":"com.superlogical.terminal","name":"process_changed","payload":{"foreground":{"name":"zsh","cwd":"/tmp"}}}}}}\n"#,
        r#"{"type":"session_event","payload":{"session_id":"session:1","event":{"type":"block_event","payload":{"block_id":"block:2","creator_name":"com.superlogical.terminal","name":"program_status_changed","payload":{"records":[]}}}}}\n"#,
        r#"{"type":"session_event","payload":{"session_id":"session:1","event":{"type":"block_event","payload":{"block_id":"block:2","creator_name":"com.superlogical.terminal","name":"program_status_changed","payload":{"records":[]}}}}}\n'"#,
        "\nsleep 5\n",
    );

    let spawned_once = AtomicBool::new(false);
    let thread_stop = Arc::clone(&stop);
    let thread_paused = Arc::clone(&paused);
    let thread_child = Arc::clone(&child_slot);
    let handle = std::thread::spawn(move || {
        run_event_loop_with(
            EventLoopHandles {
                own_block_id: "block:self".into(),
                action_tx: tx,
                stop: thread_stop,
                paused: thread_paused,
                child_slot: thread_child,
            },
            test_cfg(),
            move || {
                if spawned_once.swap(true, Ordering::SeqCst) {
                    return SpawnOutcome::Fatal;
                }
                let child = Command::new("sh")
                    .args(["-c", script])
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn()
                    .expect("spawn sh");
                SpawnOutcome::Started {
                    host_id: "host:1".into(),
                    child,
                }
            },
            move |_sid, _host| {
                probe_calls_bg.fetch_add(1, Ordering::SeqCst);
                Some(Some("block:2".into()))
            },
        );
    });

    let deadline = Instant::now() + Duration::from_secs(3);
    let mut actions = Vec::new();
    while Instant::now() < deadline {
        while let Ok(act) = rx.try_recv() {
            actions.push(act);
        }
        let refresh_count = actions
            .iter()
            .filter(|a| matches!(a, Action::Tasks(TasksAction::RexRefreshRequested)))
            .count();
        let focus_count = actions
            .iter()
            .filter(|a| matches!(a, Action::Tasks(TasksAction::RexFocusChanged(_))))
            .count();
        if refresh_count >= 2 && focus_count >= 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }

    // Stopping kills the sleeping sh emitter cleanly.
    stop.store(true, Ordering::SeqCst);
    if let Ok(mut guard) = child_slot.lock()
        && let Some(mut c) = guard.take()
    {
        let _ = c.kill();
        let _ = c.wait();
    }
    handle.join().expect("watcher thread exits cleanly");

    let focus_count = actions
        .iter()
        .filter(|a| matches!(a, Action::Tasks(TasksAction::RexFocusChanged(Some(id))) if id == "block:2"))
        .count();
    assert_eq!(
        focus_count, 1,
        "burst of 3 View events should coalesce to 1 focus emit"
    );
    assert_eq!(probe_calls.load(Ordering::SeqCst), 1);

    let proc_count = actions
        .iter()
        .filter(|a| matches!(a, Action::Tasks(TasksAction::RexPaneProcessChanged { block_id, .. }) if block_id == "block:2"))
        .count();
    assert_eq!(
        proc_count, 1,
        "duplicate Process events should be deduplicated"
    );

    let refresh_count = actions
        .iter()
        .filter(|a| matches!(a, Action::Tasks(TasksAction::RexRefreshRequested)))
        .count();
    assert_eq!(
        refresh_count, 2,
        "leading + trailing ProgramStatus refreshes must both fire"
    );
}

#[cfg(unix)]
#[test]
fn event_loop_cancels_transient_non_shell_cwd_and_stops_on_repeated_instant_failures() {
    // 1. Transient non-shell `git -C` cancelled by shell return never emits the other cwd.
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let path_a = dir_a.path().canonicalize().unwrap();
    let path_b = dir_b.path().canonicalize().unwrap();

    let script = format!(
        "printf '{{\"type\":\"session_event\",\"payload\":{{\"session_id\":\"session:1\",\"event\":{{\"type\":\"block_event\",\"payload\":{{\"block_id\":\"block:2\",\"creator_name\":\"com.superlogical.terminal\",\"name\":\"process_changed\",\"payload\":{{\"foreground\":{{\"name\":\"zsh\",\"cwd\":\"{}\"}}}}}}}}}}}}\\n\
         {{\"type\":\"session_event\",\"payload\":{{\"session_id\":\"session:1\",\"event\":{{\"type\":\"block_event\",\"payload\":{{\"block_id\":\"block:2\",\"creator_name\":\"com.superlogical.terminal\",\"name\":\"process_changed\",\"payload\":{{\"child\":{{\"name\":\"zsh\",\"cwd\":\"{}\"}},\"foreground\":{{\"name\":\"git\",\"cwd\":\"{}\"}}}}}}}}}}}}\\n\
         {{\"type\":\"session_event\",\"payload\":{{\"session_id\":\"session:1\",\"event\":{{\"type\":\"block_event\",\"payload\":{{\"block_id\":\"block:2\",\"creator_name\":\"com.superlogical.terminal\",\"name\":\"process_changed\",\"payload\":{{\"foreground\":{{\"name\":\"zsh\",\"cwd\":\"{}\"}}}}}}}}}}}}\\n'\n\
         sleep 0.45\n",
        path_a.display(),
        path_a.display(),
        path_b.display(),
        path_a.display(),
    );
    let spawned_once = AtomicBool::new(false);
    run_event_loop_with(
        EventLoopHandles {
            own_block_id: "block:self".into(),
            action_tx: tx,
            stop: Arc::new(AtomicBool::new(false)),
            paused: Arc::new(AtomicBool::new(false)),
            child_slot: Arc::new(Mutex::new(None)),
        },
        test_cfg(),
        move || {
            if spawned_once.swap(true, Ordering::SeqCst) {
                return SpawnOutcome::Fatal;
            }
            let child = Command::new("sh")
                .args(["-c", &script])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn sh");
            SpawnOutcome::Started {
                host_id: "host:1".into(),
                child,
            }
        },
        |_sid, _host| None,
    );

    let mut emitted_cwds = Vec::new();
    while let Ok(act) = rx.try_recv() {
        if let Action::Tasks(TasksAction::RexPaneProcessChanged { cwd: Some(c), .. }) = act {
            emitted_cwds.push(c);
        }
    }
    assert!(emitted_cwds.contains(&path_a));
    assert!(
        !emitted_cwds.contains(&path_b),
        "short-lived git -C cwd must not emit: {emitted_cwds:?}"
    );

    // 2. Repeated instant non-zero exits stop the loop after max_instant_failures.
    let (tx2, _rx2) = tokio::sync::mpsc::unbounded_channel();
    let spawns = Arc::new(AtomicUsize::new(0));
    let spawns_bg = Arc::clone(&spawns);
    run_event_loop_with(
        EventLoopHandles {
            own_block_id: "block:self".into(),
            action_tx: tx2,
            stop: Arc::new(AtomicBool::new(false)),
            paused: Arc::new(AtomicBool::new(false)),
            child_slot: Arc::new(Mutex::new(None)),
        },
        test_cfg(),
        move || {
            spawns_bg.fetch_add(1, Ordering::SeqCst);
            let child = Command::new("sh")
                .args(["-c", "exit 1"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn failing sh");
            SpawnOutcome::Started {
                host_id: "host:1".into(),
                child,
            }
        },
        |_sid, _host| None,
    );
    assert_eq!(spawns.load(Ordering::SeqCst), 3);
}

#[cfg(unix)]
#[test]
fn event_loop_skips_probes_and_actions_while_paused() {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let probe_calls = Arc::new(AtomicUsize::new(0));
    let probe_calls_bg = Arc::clone(&probe_calls);

    let script = r#"
printf '{"type":"session_event","payload":{"session_id":"session:1","event":{"type":"session_view_changed","payload":{"revision":1}}}}\n'
printf '{"type":"session_event","payload":{"session_id":"session:1","event":{"type":"block_event","payload":{"block_id":"block:2","creator_name":"com.superlogical.terminal","name":"program_status_changed","payload":{"records":[]}}}}}\n'
sleep 0.1
"#;
    let spawned_once = AtomicBool::new(false);
    run_event_loop_with(
        EventLoopHandles {
            own_block_id: "block:self".into(),
            action_tx: tx,
            stop: Arc::new(AtomicBool::new(false)),
            paused: Arc::new(AtomicBool::new(true)),
            child_slot: Arc::new(Mutex::new(None)),
        },
        test_cfg(),
        move || {
            if spawned_once.swap(true, Ordering::SeqCst) {
                return SpawnOutcome::Fatal;
            }
            let child = Command::new("sh")
                .args(["-c", script])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn sh");
            SpawnOutcome::Started {
                host_id: "host:1".into(),
                child,
            }
        },
        move |_sid, _host| {
            probe_calls_bg.fetch_add(1, Ordering::SeqCst);
            Some(Some("block:2".into()))
        },
    );
    assert_eq!(probe_calls.load(Ordering::SeqCst), 0);
    assert!(rx.try_recv().is_err());
}
