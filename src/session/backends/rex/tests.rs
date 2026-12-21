use std::path::PathBuf;

use super::parse::*;
use crate::session::backends::types::{AgentBlockedKind, AgentState};

#[test]
fn session_scan_keeps_live_sessions_when_a_listed_session_closes() {
    let sessions = parse_sessions(
        br#"{"sessions":[{"session_id":"session:a"},{"session_id":"session:b"},{"session_id":"session:c"}]}"#,
    )
    .unwrap();
    let scan = |reply: Result<Vec<u8>, String>| {
        super::inspect_listed_sessions(&sessions, |args| match args {
            ["session", "inspect", "session:b", "--json"] => reply.clone(),
            ["session", "inspect", id, "--json"] => {
                Ok(format!(r#"{{"session_id":"{id}"}}"#).into_bytes())
            }
            _ => panic!("unexpected Rex command {args:?}"),
        })
    };
    let live = scan(Err(r#"Error: session target "session:b" not found"#.into())).unwrap();
    assert_eq!(
        live.iter()
            .map(|s| s.session_id.as_str())
            .collect::<Vec<_>>(),
        ["session:a", "session:c"]
    );
    for error in [
        r#"Error: session target "session:z" not found"#,
        "Error: permission denied",
    ] {
        assert!(scan(Err(error.into())).unwrap_err().contains(error));
    }
    assert!(
        scan(Ok(b"{}".to_vec()))
            .unwrap_err()
            .contains("invalid Rex session inspect")
    );
}

#[test]
fn parses_server_status_sessions_and_filters_local_terminal_blocks() {
    let status = parse_server_status(
        br#"{"pid":123,"instance_id":"inst-1","host_id":"host-local","listeners":[]}"#,
    )
    .unwrap();
    assert_eq!(status.instance_id, "inst-1");
    assert_eq!(status.host_id, "host-local");

    let sessions = parse_sessions(
        br#"{"sessions":[{"session_id":"session:1","label":"dev"},{"session_id":"-bad"}]}"#,
    )
    .unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].session_id, "session:1");
    assert_eq!(sessions[0].label.as_deref(), Some("dev"));

    let inspected = parse_session_inspect(
        br#"{
            "session_id": "session:1",
            "label": "dev",
            "active_window_id": "window:1",
            "windows": [{
                "window_id": "window:1",
                "label": "editor",
                "focused_block_id": "block:1",
                "zoomed_block_id": "block:1",
                "layers": [{
                    "kind": "tiled",
                    "blocks": [
                        {
                            "block_id": "block:1",
                            "label": "shell",
                            "creator_name": "com.superlogical.terminal",
                            "host_id": "host-local"
                        },
                        {
                            "block_id": "block:2",
                            "label": "remote",
                            "creator_name": "com.superlogical.terminal",
                            "host_id": "host-remote"
                        },
                        {
                            "block_id": "block:3",
                            "label": "browser",
                            "creator_name": "com.superlogical.webview",
                            "host_id": "host-local"
                        }
                    ]
                }]
            }],
            "clients": [
                {"info": {"kind": "cli", "name": "rex"}, "connection_state": "connected"},
                {"info": {"kind": "gui", "name": "Rex"}, "connection_state": "connected"}
            ]
        }"#,
    )
    .unwrap();
    assert!(inspected.has_interactive_client);
    assert_eq!(inspected.windows.len(), 1);
    let local: Vec<&BlockInfo> = inspected.windows[0]
        .blocks
        .iter()
        .filter(|b| b.is_local_terminal(&status.host_id))
        .collect();
    assert_eq!(local.len(), 1);
    assert_eq!(local[0].block_id, "block:1");
    assert_eq!(local[0].display_label().as_deref(), Some("dev / editor"));
}

#[test]
fn parses_process_cwd_and_program_status_priority() {
    let proc_info = parse_process(
        br#"{
            "last_exit": null,
            "child": {"pid": 25682, "name": "login"},
            "foreground": {"pid": 25706, "name": "zsh", "cwd": "/code/gitpane"}
        }"#,
    )
    .unwrap();
    assert_eq!(proc_info.child_pid, Some(25682));
    assert_eq!(proc_info.cwd, Some(PathBuf::from("/code/gitpane")));

    let fallback = parse_process(
        br#"{"child": {"pid": 99, "cwd": "/code/fallback"}, "foreground": {"pid": 100}}"#,
    )
    .unwrap();
    assert_eq!(fallback.cwd, Some(PathBuf::from("/code/fallback")));

    let status = parse_program_status(
        br#"{"records":[
            {"state":"working","app":"cargo","progress":50},
            {"state":"blocked","kind":"permission","effective_app":"claude-code","msg":"Allow bash?"}
        ]}"#,
    )
    .unwrap()
    .unwrap();
    assert_eq!(status.state, AgentState::Blocked);
    assert_eq!(status.kind, Some(AgentBlockedKind::Permission));
    assert_eq!(status.app.as_deref(), Some("claude-code"));
    assert_eq!(status.message.as_deref(), Some("Allow bash?"));
    assert!(
        parse_program_status(br#"{"records":[]}"#)
            .unwrap()
            .is_none()
    );
}

#[test]
fn builds_safe_launch_and_focus_argvs_with_autostart_disabled_and_shell_none() {
    let ctx = RexContext {
        instance_id: "inst-1".into(),
        host_id: "host-1".into(),
        session_id: "session:1".into(),
        window_id: "window:1".into(),
        block_id: "block:1".into(),
    };
    let split =
        build_launch_argv("split-right", "/code/app", Some("git diff"), Some(&ctx)).unwrap();
    assert_eq!(
        split,
        vec![
            "rex",
            "--autostart=false",
            "split",
            "--split=right",
            "-b",
            "block:1",
            "-c",
            "/code/app",
            "--focus=false",
            "--shell=none",
            "--",
            "sh",
            "-c",
            "git diff",
        ]
    );

    let split_bare =
        build_launch_argv("split-down -t block:9", "/code/app", None, Some(&ctx)).unwrap();
    assert_eq!(
        split_bare,
        vec![
            "rex",
            "--autostart=false",
            "split",
            "--split=below",
            "-b",
            "block:9",
            "-c",
            "/code/app",
            "--focus=false",
        ]
    );

    let new_tab = build_launch_argv("new-tab", "/code/app", None, Some(&ctx)).unwrap();
    assert_eq!(
        new_tab,
        vec![
            "rex",
            "--autostart=false",
            "window",
            "new",
            "-s",
            "session:1",
            "-c",
            "/code/app",
            "--focus=false",
        ]
    );

    let new_ws = build_launch_argv("new-workspace", "/code/app", Some("nvim"), Some(&ctx)).unwrap();
    assert_eq!(
        new_ws,
        vec![
            "rex",
            "--autostart=false",
            "new",
            "-c",
            "/code/app",
            "--shell=none",
            "--",
            "sh",
            "-c",
            "nvim",
        ]
    );

    assert!(build_launch_argv("split-window -l 40%", "/code/app", None, Some(&ctx)).is_err());
    assert!(build_launch_argv("split-window -t -bad", "/code/app", None, Some(&ctx)).is_err());

    assert_eq!(
        build_focus_argv("block:1").unwrap(),
        vec!["rex", "--autostart=false", "block", "focus", "block:1"]
    );
    assert!(build_focus_argv("--inject").is_err());
}

/// Live end-to-end smoke test against a real installed `rex` binary on an
/// isolated ephemeral unix socket. Run with:
/// `cargo test --bin gitpane live_rex_ephemeral_server_roundtrip -- --ignored --nocapture`
#[cfg(unix)]
#[test]
#[ignore]
fn live_rex_ephemeral_server_roundtrip() {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let temp = tempfile::tempdir().unwrap();
    let sock = temp.path().join("rex.sock");
    let work_dir = temp.path().join("work-repo");
    std::fs::create_dir(&work_dir).unwrap();
    let work_dir = work_dir.canonicalize().unwrap();
    let endpoint = format!("unix://{}", sock.display());

    let server = Command::new("rex")
        .args(["server", "run", "--listen", &endpoint])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("rex binary must be installed to run this ignored live test");
    struct Guard(std::process::Child);
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let _guard = Guard(server);

    let deadline = Instant::now() + Duration::from_secs(5);
    while !sock.exists() {
        assert!(
            Instant::now() < deadline,
            "rex server socket did not appear"
        );
        std::thread::sleep(Duration::from_millis(50));
    }

    // Create a session running a command that emits an OSC 7501 blocked status
    // and sleeps so liveness can observe both cwd and agent status.
    let create = Command::new("rex")
        .env("REX_SERVER", &endpoint)
        .args([
            "--autostart=false",
            "new",
            "gitpane-smoke",
            "-c",
            work_dir.to_str().unwrap(),
            "--shell=none",
            "--",
            "sh",
            "-c",
            "printf '\\033]7501;state=blocked:kind=permission:app=claude-code:msg=QWxsb3cgdGVzdA==\\033\\\\'; sleep 10",
        ])
        .output()
        .unwrap();
    assert!(
        create.status.success(),
        "rex new failed: {}",
        String::from_utf8_lossy(&create.stderr)
    );

    // Create a second session to simulate gitpane running in its own Rex block
    // (`REX_BLOCK` set to session A while querying and focusing session B).
    let host_create = Command::new("rex")
        .env("REX_SERVER", &endpoint)
        .args([
            "--autostart=false",
            "new",
            "gitpane-host",
            "-c",
            work_dir.to_str().unwrap(),
            "--shell=none",
            "--",
            "sh",
            "-c",
            "sleep 10",
        ])
        .output()
        .unwrap();
    assert!(
        host_create.status.success(),
        "rex new host session failed: {}",
        String::from_utf8_lossy(&host_create.stderr)
    );

    // Query liveness against our ephemeral server using direct rex commands;
    // verify our parser reads the real live server output across sessions.
    let status_out = Command::new("rex")
        .env("REX_SERVER", &endpoint)
        .args(["--autostart=false", "api", "call", "server.status"])
        .output()
        .unwrap();
    let status = parse_server_status(&status_out.stdout).unwrap();
    let ls_out = Command::new("rex")
        .env("REX_SERVER", &endpoint)
        .args(["--autostart=false", "ls", "--json"])
        .output()
        .unwrap();
    let sessions = parse_sessions(&ls_out.stdout).unwrap();
    assert_eq!(sessions.len(), 2);
    let smoke_session = sessions
        .iter()
        .find(|s| s.label.as_deref() == Some("gitpane-smoke"))
        .expect("gitpane-smoke session");
    let host_session = sessions
        .iter()
        .find(|s| s.label.as_deref() == Some("gitpane-host"))
        .expect("gitpane-host session");
    let inspect_out = Command::new("rex")
        .env("REX_SERVER", &endpoint)
        .args([
            "--autostart=false",
            "session",
            "inspect",
            &smoke_session.session_id,
            "--json",
        ])
        .output()
        .unwrap();
    let inspected = parse_session_inspect(&inspect_out.stdout).unwrap();
    let block = &inspected.windows[0].blocks[0];
    assert!(block.is_local_terminal(&status.host_id));
    let host_inspect_out = Command::new("rex")
        .env("REX_SERVER", &endpoint)
        .args([
            "--autostart=false",
            "session",
            "inspect",
            &host_session.session_id,
            "--json",
        ])
        .output()
        .unwrap();
    let host_inspected = parse_session_inspect(&host_inspect_out.stdout).unwrap();
    let host_block = &host_inspected.windows[0].blocks[0];

    // Wait briefly for the OSC 7501 sequence to register in Rex. Pass REX_BLOCK
    // pointing to the other session while scoping with -s/-w to prove
    // cross-session queries do not fail with "block target not found".
    let status_deadline = Instant::now() + Duration::from_secs(3);
    let mut observed = None;
    while Instant::now() < status_deadline {
        let out = Command::new("rex")
            .env("REX_SERVER", &endpoint)
            .env("REX_BLOCK", &host_block.block_id)
            .args([
                "--autostart=false",
                "block",
                "call",
                "-s",
                &block.session_id,
                "-w",
                &block.window_id,
                "-b",
                &block.block_id,
                "program_status",
            ])
            .output()
            .unwrap();
        if let Ok(Some(parsed)) = parse_program_status(&out.stdout) {
            observed = Some(parsed);
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let observed = observed.expect("Rex should report the emitted OSC 7501 status");
    assert_eq!(observed.state, AgentState::Blocked);
    assert_eq!(observed.kind, Some(AgentBlockedKind::Permission));
    assert_eq!(observed.app.as_deref(), Some("claude-code"));
    assert_eq!(observed.message.as_deref(), Some("Allow test"));

    let proc_out = Command::new("rex")
        .env("REX_SERVER", &endpoint)
        .env("REX_BLOCK", &host_block.block_id)
        .args([
            "--autostart=false",
            "block",
            "call",
            "-s",
            &block.session_id,
            "-w",
            &block.window_id,
            "-b",
            &block.block_id,
            "process",
        ])
        .output()
        .unwrap();
    let proc_info = parse_process(&proc_out.stdout).unwrap();
    assert_eq!(
        proc_info.cwd.as_deref().and_then(|p| p.canonicalize().ok()),
        Some(work_dir.clone())
    );

    // Exercise split launch argv produced by build_launch_argv directly against real rex.
    let ctx = RexContext {
        instance_id: status.instance_id,
        host_id: status.host_id,
        session_id: smoke_session.session_id.clone(),
        window_id: inspected.windows[0].window_id.clone(),
        block_id: block.block_id.clone(),
    };
    let split_argv = build_launch_argv(
        "split-right",
        work_dir.to_str().unwrap(),
        Some("true"),
        Some(&ctx),
    )
    .unwrap();
    let split_out = Command::new(&split_argv[0])
        .env("REX_SERVER", &endpoint)
        .env_remove("REX_BLOCK")
        .args(&split_argv[1..])
        .output()
        .unwrap();
    assert!(
        split_out.status.success(),
        "real rex split failed: {}",
        String::from_utf8_lossy(&split_out.stderr)
    );

    // Exercise cross-session block focus argv against real rex (REX_BLOCK stripped).
    let focus_argv = build_focus_argv(&block.block_id).unwrap();
    let focus_out = Command::new(&focus_argv[0])
        .env("REX_SERVER", &endpoint)
        .env_remove("REX_BLOCK")
        .args(&focus_argv[1..])
        .output()
        .unwrap();
    assert!(
        focus_out.status.success(),
        "real rex block focus failed: {}",
        String::from_utf8_lossy(&focus_out.stderr)
    );
}

#[test]
fn parses_rex_process_foreground_name_format_and_blob_read() {
    let proc_json = br#"{"child":{"pid":100,"name":"zsh","cwd":"/tmp"},"foreground":{"pid":200,"name":"antigravity","cwd":"/repo"}}"#;
    let info = parse_process(proc_json).unwrap();
    assert_eq!(info.child_pid, Some(100));
    assert_eq!(info.cwd, Some(PathBuf::from("/repo")));
    assert_eq!(info.foreground_name.as_deref(), Some("antigravity"));

    let fmt_json = br#"{"content":"first chunk","id":7,"total":24000}"#;
    let fmt = parse_format_reply(fmt_json).unwrap();
    assert_eq!(fmt.content, "first chunk");
    assert_eq!(fmt.id, Some(7));
    assert_eq!(fmt.total, Some(24000));

    let blob_json = br#"{"id":7,"data":"tail output\n","total":24000,"eof":true}"#;
    assert_eq!(parse_blob_read_reply(blob_json).unwrap(), "tail output\n");
}

#[test]
fn resolve_focused_block_tracks_peer_window_and_falls_back_for_standalone_tab() {
    let make_block = |session: &str, window: &str, block: &str, label: &str| BlockInfo {
        session_id: session.into(),
        session_label: Some("desk".into()),
        window_id: window.into(),
        window_label: None,
        block_id: block.into(),
        block_label: Some(label.into()),
        creator_name: "com.superlogical.terminal".into(),
        host_id: "host-local".into(),
    };

    let session = SessionInspect {
        session_id: "session:1".into(),
        label: Some("desk".into()),
        active_window_id: Some("window:2".into()),
        has_interactive_client: true,
        windows: vec![
            // Window 1: GitPane + 2x2 agents grid in one tab.
            WindowInspect {
                window_id: "window:1".into(),
                label: Some("Grid".into()),
                focused_block_id: Some("block:agent-3".into()),
                zoomed_block_id: None,
                blocks: vec![
                    make_block("session:1", "window:1", "block:gp-1", "gitpane"),
                    make_block("session:1", "window:1", "block:agent-1", "Agent 1"),
                    make_block("session:1", "window:1", "block:agent-2", "Agent 2"),
                    make_block("session:1", "window:1", "block:agent-3", "Agent 3"),
                    make_block("session:1", "window:1", "block:agent-4", "Shell"),
                ],
            },
            // Window 2: separate tab with its own GitPane and agent.
            WindowInspect {
                window_id: "window:2".into(),
                label: Some("Other".into()),
                focused_block_id: Some("block:other-agent".into()),
                zoomed_block_id: None,
                blocks: vec![
                    make_block("session:1", "window:2", "block:gp-2", "gitpane"),
                    make_block("session:1", "window:2", "block:other-agent", "shell"),
                ],
            },
            // Window 3: standalone GitPane tab with no peer terminal blocks.
            WindowInspect {
                window_id: "window:3".into(),
                label: Some("Dashboard".into()),
                focused_block_id: Some("block:gp-solo".into()),
                zoomed_block_id: None,
                blocks: vec![make_block(
                    "session:1",
                    "window:3",
                    "block:gp-solo",
                    "gitpane",
                )],
            },
        ],
    };

    let sessions = [session];
    // GitPane inside Window 1 follows Window 1's focused block even while Window 2 is active.
    assert_eq!(
        resolve_focused_block_id(&sessions, "host-local", Some("block:gp-1")).as_deref(),
        Some("block:agent-3")
    );
    // GitPane inside Window 2 follows Window 2's focused block independently.
    assert_eq!(
        resolve_focused_block_id(&sessions, "host-local", Some("block:gp-2")).as_deref(),
        Some("block:other-agent")
    );
    // Standalone GitPane tab (no peers) falls back to the session's active window focus.
    assert_eq!(
        resolve_focused_block_id(&sessions, "host-local", Some("block:gp-solo")).as_deref(),
        Some("block:other-agent")
    );
    // Outside Rex (no REX_BLOCK) follows the active window of the interactive session.
    assert_eq!(
        resolve_focused_block_id(&sessions, "host-local", None).as_deref(),
        Some("block:other-agent")
    );
    // When REX_BLOCK is set but absent from inspected sessions, do not latch onto
    // an unrelated session.
    assert_eq!(
        resolve_focused_block_id(&sessions, "host-local", Some("block:missing")),
        None
    );

    // With multiple sessions and no REX_BLOCK, prefer the one with an interactive client.
    let detached = SessionInspect {
        session_id: "session:detached".into(),
        label: Some("bg".into()),
        active_window_id: Some("window:bg".into()),
        has_interactive_client: false,
        windows: vec![WindowInspect {
            window_id: "window:bg".into(),
            label: None,
            focused_block_id: Some("block:bg-1".into()),
            zoomed_block_id: None,
            blocks: vec![make_block(
                "session:detached",
                "window:bg",
                "block:bg-1",
                "bg",
            )],
        }],
    };
    let multi = [detached, sessions[0].clone()];
    assert_eq!(
        resolve_focused_block_id(&multi, "host-local", None).as_deref(),
        Some("block:other-agent")
    );
    assert_eq!(
        resolve_focused_block_id(&multi, "host-local", Some("block:missing")),
        None
    );
}
