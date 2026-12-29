use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

fn exchange(config: &Path, requests: &[Value], options: &[&str]) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_gitpane"))
        .args(options)
        .arg("serve")
        .env("GITPANE_CONFIG", config)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    for request in requests {
        writeln!(stdin, "{request}").unwrap();
    }
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn terminal_language_choices_leave_bridge_messages_and_settings_unchanged() {
    let temporary = tempfile::tempdir().unwrap();
    let config = temporary.path().join("config.toml");
    let requests = [
        json!({"id":1,"method":"initialize","params":{"version":1,"workspace_roots":[]}}),
        json!({"id":2,"method":"ui_config","params":{}}),
        json!({"id":3,"method":"ui_config","params":{"unexpected":true}}),
    ];
    std::fs::write(&config, "[ui]\nlanguage = 'en'\n").unwrap();
    let baseline = exchange(&config, &requests, &[]);
    assert!(baseline[1]["result"].is_object());
    assert!(baseline[2]["error"]["message"].is_string());
    std::fs::write(&config, "[ui]\nlanguage = 'zh-TW'\n").unwrap();
    for options in [&[][..], &["--lang", "zh-TW"][..]] {
        let translated = exchange(&config, &requests, options);
        assert_eq!(translated[1..], baseline[1..]);
    }
}

#[test]
fn worktree_visibility_uses_the_effective_config_and_requires_initialization() {
    let temporary = tempfile::tempdir().unwrap();
    let config = temporary.path().join("config.toml");
    let requests = [
        json!({"id":1,"method":"ui_config","params":{}}),
        json!({"id":2,"method":"initialize","params":{"version":1,"workspace_roots":[]}}),
        json!({"id":3,"method":"ui_config","params":{}}),
        json!({"id":4,"method":"ui_config","params":{"unexpected":true}}),
    ];
    let default_disk = json!({"auto_measure": true, "max_concurrent": 1, "invalid_key": null});
    for (text, expected, keys, review, github_enabled, github_inbox, disk) in [
        (
            "",
            true,
            json!([]),
            false,
            true,
            "selected",
            default_disk.clone(),
        ),
        (
            "[ui]\nexpand_worktrees = false\n[github]\nenabled = false\ninbox = \"off\"\n[disk_usage]\nauto_measure = false\nmax_concurrent = 0\n",
            false,
            json!([]),
            false,
            false,
            "off",
            json!({"auto_measure": false, "max_concurrent": 0,
                "invalid_key": "disk_usage.max_concurrent"}),
        ),
        (
            "[github]\ninbox = \"local\"\n[review]\ncommand = 'viewer'\n[[keybindings]]\nkey = 'j'\ncommand = 'editor'\n[[keybindings]]\nkey = 'Ctrl+j'\ncommand = 'editor'\n[[keybindings]]\nkey = '🦀'\ncommand = 'editor'\n",
            true,
            json!(["j", "🦀"]),
            true,
            true,
            "local",
            default_disk,
        ),
    ] {
        std::fs::write(&config, text).unwrap();
        let replies = exchange(&config, &requests, &[]);
        assert_eq!(replies[0]["error"]["code"], "not_initialized");
        assert_eq!(replies[1]["result"]["version"], 1);
        assert_eq!(
            replies[2]["result"],
            json!({"expand_worktrees": expected,
            "launcher_keys": keys, "review_configured": review,
            "github_enabled": github_enabled, "github_inbox": github_inbox,
            "disk_usage": disk})
        );
        assert_eq!(replies[3]["error"]["code"], "invalid_request");
    }
}
