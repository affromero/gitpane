use std::path::{Path, PathBuf};

use super::parse::*;
use crate::session::backends::types::{AgentBlockedKind, AgentState};

#[test]
fn parses_status_and_filters_remote_disconnected_and_orphaned_terminals() {
    let ready = parse_status(
        br#"{"ok":true,"result":{"app":{"running":true},"runtime":{"reachable":true}}}"#,
    )
    .unwrap();
    assert!(ready.app_running && ready.runtime_reachable);

    let stopped = parse_status(
        br#"{"ok":true,"result":{"app":{"running":false},"runtime":{"reachable":false}}}"#,
    )
    .unwrap();
    assert!(!stopped.runtime_reachable);

    let terminals = parse_terminal_list(
        br#"{
            "ok": true,
            "result": {
                "terminals": [
                    {
                        "handle": "term_local",
                        "worktreePath": "/code/app",
                        "title": "Shell",
                        "paneTitle": "claude",
                        "connected": true,
                        "orphaned": false,
                        "executionHostId": "local"
                    },
                    {
                        "handle": "term_ssh",
                        "worktreePath": "/code/app",
                        "connected": true,
                        "orphaned": false,
                        "executionHostId": "ssh:prod"
                    },
                    {
                        "handle": "term_orphaned",
                        "worktreePath": "/code/app",
                        "connected": true,
                        "orphaned": true,
                        "executionHostId": "local"
                    },
                    {
                        "handle": "term_disc",
                        "worktreePath": "/code/app",
                        "connected": false,
                        "orphaned": false,
                        "executionHostId": "local"
                    }
                ]
            }
        }"#,
    )
    .unwrap();
    assert_eq!(terminals.len(), 1);
    assert_eq!(terminals[0].handle, "term_local");
    assert_eq!(terminals[0].display_label().as_deref(), Some("claude"));
}

#[test]
fn joins_worktree_ps_agents_and_program_status_onto_local_terminals() {
    let terminals = vec![
        OrcaTerminal {
            handle: "term_1".into(),
            worktree_path: PathBuf::from("/code/a"),
            title: Some("A".into()),
            pane_title: None,
            execution_host_id: "local".into(),
        },
        OrcaTerminal {
            handle: "term_2".into(),
            worktree_path: PathBuf::from("/code/b"),
            title: Some("B".into()),
            pane_title: None,
            execution_host_id: "local".into(),
        },
    ];
    let agents = parse_worktree_ps(
        br#"{
            "ok": true,
            "result": {
                "worktrees": [
                    {
                        "path": "/code/a",
                        "hostId": "local",
                        "agents": [{
                            "agentType": "claude",
                            "state": "working",
                            "address": "term_1",
                            "programStatus": {
                                "state": "blocked",
                                "kind": "permission",
                                "message": "Approve command"
                            }
                        }]
                    },
                    {
                        "path": "/code/b",
                        "hostId": "local",
                        "agents": [{
                            "agentType": "codex",
                            "state": "waiting",
                            "lastAssistantMessage": "Need confirmation"
                        }]
                    },
                    {
                        "path": "/code/a",
                        "hostId": "ssh:remote",
                        "agents": [{
                            "agentType": "codex",
                            "state": "error",
                            "address": "term_1"
                        }]
                    }
                ]
            }
        }"#,
    )
    .unwrap();
    let panes = merge_live_panes(terminals, &agents);
    assert_eq!(panes.len(), 2);
    let a = panes[0].status.as_ref().unwrap();
    assert_eq!(a.state, AgentState::Blocked);
    assert_eq!(a.kind, Some(AgentBlockedKind::Permission));
    assert_eq!(a.app.as_deref(), Some("claude"));
    assert_eq!(a.message.as_deref(), Some("Approve command"));

    let b = panes[1].status.as_ref().unwrap();
    assert_eq!(b.state, AgentState::Blocked);
    assert_eq!(b.app.as_deref(), Some("codex"));
    assert_eq!(b.message.as_deref(), Some("Need confirmation"));
}

#[test]
fn builds_environment_local_argvs_and_refuses_unsafe_cross_directory_splits() {
    let term = OrcaTerminal {
        handle: "term_abc".into(),
        worktree_path: PathBuf::from("/code/app"),
        title: None,
        pane_title: None,
        execution_host_id: "local".into(),
    };

    let tab = build_launch_argv(
        "orca",
        "new-tab",
        Path::new("/code/other"),
        Some("npm test"),
        None,
    )
    .unwrap();
    assert_eq!(
        tab,
        vec![
            "orca",
            "--environment",
            "local",
            "terminal",
            "create",
            "--worktree",
            "path:/code/other",
            "--keep-open",
            "--command",
            "npm test",
            "--json",
        ]
    );

    let same_dir_split = build_launch_argv(
        "orca",
        "split-right",
        Path::new("/code/app"),
        Some("codex"),
        Some(&term),
    )
    .unwrap();
    assert_eq!(
        same_dir_split,
        vec![
            "orca",
            "--environment",
            "local",
            "terminal",
            "split",
            "--terminal",
            "term_abc",
            "--direction",
            "horizontal",
            "--keep-open",
            "--command",
            "codex",
            "--json",
        ]
    );

    // Cross-directory split refuses instead of injecting POSIX `cd` syntax into unknown shells.
    let err = build_launch_argv(
        "orca",
        "split-right",
        Path::new("/code/different"),
        None,
        Some(&term),
    )
    .unwrap_err();
    assert!(err.contains("new-tab"), "{err}");

    assert!(
        build_launch_argv(
            "orca",
            "new-workspace",
            Path::new("/code/app"),
            None,
            Some(&term)
        )
        .is_err()
    );
    assert_eq!(
        build_focus_argv("orca", "term_abc").unwrap(),
        vec![
            "orca",
            "--environment",
            "local",
            "terminal",
            "switch",
            "--terminal",
            "term_abc",
            "--json",
        ]
    );
    assert!(build_focus_argv("orca", "-bad").is_err());

    // Fixed bare binary names only: never returns a path containing separators.
    for bin in cli_candidates() {
        assert!(!bin.contains('/'));
        assert!(!bin.contains('\\'));
    }
}
