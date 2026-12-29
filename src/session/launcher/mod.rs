//! Shared launcher for the `o` (open) and `v` (review) verbs. Given a command,
//! a placement, and a target directory, [`plan`] decides *how* to run it — as a
//! detached argv launcher, wrapped in a tmux pane/window, inlined into the
//! current terminal, or via an interactive picker — without touching any I/O,
//! so it is fully unit-testable. The caller executes the returned [`LaunchPlan`].
//!
//! The launch vocabulary is tmux-shaped (`split-window`/`new-window`); under
//! herdr ([`Multiplexer::Herdr`]) the same placements are translated to herdr's
//! `pane split` / `tab create` commands so config stays portable.
//! The official desktop backend uses `herdr-app do` with explicit pane/space
//! targets and program argv; herdr-core terminal IDs are never pane IDs.

use crate::i18n::t;
use crate::session::env::Multiplexer;

mod shell;

/// Compile a configured command with values supplied separately in the environment.
pub(crate) fn integrated_shell_script(
    template: &str,
    base: Option<&str>,
) -> Result<String, String> {
    shell::compile(template, base)
}

/// How a verb places the command it runs.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Placement {
    /// The command itself is the full launcher, run detached as argv (no shell).
    /// An empty command opens a multiplexer pane (a shell) when inside one.
    Command,
    /// Wrap the command in a pane split or new tab (`split-window` / `new-window`
    /// plus optional direction/target flags). Neutral aliases (`split-right`,
    /// `split-down`, `new-tab`) normalize into this canonical shape.
    Tmux(Vec<String>),
    /// Create a new top-level session or workspace (`new-session` / `new-workspace`).
    NewSession,
    /// Suspend gitpane and run the command in the current terminal.
    Inline,
    /// Ask interactively where to place it.
    Ask,
}

/// What the caller must do to launch. Returned by [`plan`]; pure data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LaunchPlan {
    /// Spawn this argv detached (current_dir set by the caller).
    Spawn(Vec<String>),
    /// herdr: run `create` (`herdr pane split` / `herdr tab create`), parse the
    /// new pane's id from its JSON response, then run `command` in that pane
    /// with `herdr pane run`. `command` is `None` for a bare shell pane.
    Herdr {
        create: Vec<String>,
        command: Option<String>,
    },
    /// Herdr core: open a terminal at `dir`, running `command` in it when set.
    /// The argv depends on the calling terminal's labels, which only the
    /// executor can read, so this stays an intent.
    ///
    /// A core has no pane geometry, so this never expresses a direction: `tab`
    /// asks the window to place the terminal in the calling tab (a split beside
    /// gitpane) and a new tab in the space otherwise. Which side, or whether it
    /// is a split at all, is the window's decision.
    HerdrCore {
        dir: String,
        command: Option<String>,
        tab: bool,
    },
    /// Official desktop: run this program in a verified pane or space. The
    /// executor resolves and pins the source terminal independently of focus.
    HerdrApp {
        placement: String,
        argv: Vec<String>,
    },
    /// Unified backend launch (`Rex`, `Orca`, `Cmux`, `Zellij`, `WezTerm`, `Kitty`).
    Backend {
        mux: Multiplexer,
        placement: String,
        command: Option<String>,
    },
    /// Run this `sh -c` string in the current terminal, suspending the TUI.
    Inline(String),
    /// Show the interactive placement picker.
    Ask,
    /// Surface this message via `Action::Error`; nothing was launched.
    Error(String),
}

/// POSIX single-quote a value for safe inclusion in a `sh -c` string: wrap in
/// `'…'` and rewrite each embedded `'` as `'\''`.
pub(crate) fn shell_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Expand placeholders in the original template only. Inserted paths, refs,
/// and task fields may themselves contain placeholder text, which must remain
/// literal data.
fn substitute_placeholders(
    template: &str,
    dir: &str,
    base: Option<&str>,
    task: Option<(&str, &str)>,
) -> String {
    let mut output = String::new();
    let mut cursor = 0;
    for (offset, _) in template.match_indices('{') {
        let replacement = if template[offset..].starts_with("{path}") {
            Some(("{path}", dir))
        } else if template[offset..].starts_with("{base}") {
            base.map(|b| ("{base}", b))
        } else if template[offset..].starts_with("{task_id}") {
            task.map(|(id, _)| ("{task_id}", id))
        } else if template[offset..].starts_with("{task_title}") {
            task.map(|(_, title)| ("{task_title}", title))
        } else {
            None
        };
        if let Some((token, value)) = replacement {
            output.push_str(&template[cursor..offset]);
            output.push_str(value);
            cursor = offset + token.len();
        }
    }
    output.push_str(&template[cursor..]);
    output
}

/// Build argv with path/base/task substitution after whitespace splitting,
/// keeping each expanded value within its argument. No shell quoting is needed.
fn substitute_argv(
    template: &str,
    dir: &str,
    base: Option<&str>,
    task: Option<(&str, &str)>,
) -> Vec<String> {
    template
        .split_whitespace()
        .map(|tok| substitute_placeholders(tok, dir, base, task))
        .collect()
}

/// Translate neutral placement aliases into canonical placement strings so
/// config, TUI planning, and VS Code bridge validation all accept the same
/// backend-agnostic vocabulary alongside existing tmux-shaped placements.
///
/// - `split-right [flags...]` -> `split-window -h [flags...]`
/// - `split-down [flags...]` -> `split-window -v [flags...]`
/// - `new-tab [flags...]` -> `new-window [flags...]`
/// - `new-workspace` -> `new-session`
pub(crate) fn normalize_placement_str(s: &str) -> String {
    let trimmed = s.trim();
    let mut parts = trimmed.split_whitespace();
    let Some(head) = parts.next() else {
        return String::new();
    };
    let rest: Vec<&str> = parts.collect();
    let mapped = match head {
        "split-right" => Some("split-window -h"),
        "split-down" => Some("split-window -v"),
        "new-tab" => Some("new-window"),
        "new-workspace" => Some("new-session"),
        _ => None,
    };
    match mapped {
        Some(prefix) if rest.is_empty() => prefix.to_string(),
        Some(prefix) => format!("{prefix} {}", rest.join(" ")),
        None => trimmed.to_string(),
    }
}

/// Whether `s` names a multiplexer placement (split, tab/window, or session/workspace).
pub(crate) fn is_multiplexer_placement(s: &str) -> bool {
    let normalized = normalize_placement_str(s);
    matches!(
        normalized.split_whitespace().next(),
        Some("split-window" | "new-window" | "new-session")
    )
}

/// Parse a placement string. `command`/`inline`/`ask` are keywords; neutral
/// aliases (`split-right`/`split-down`/`new-tab`/`new-workspace`) normalize to
/// canonical placements; anything else must start with `split-window`,
/// `new-window`, or `new-session`. Returns the error message for an unrecognized
/// placement.
fn parse_placement(s: &str) -> Result<Placement, String> {
    let normalized = normalize_placement_str(s);
    let s = normalized.as_str();
    match s {
        "command" => Ok(Placement::Command),
        "inline" => Ok(Placement::Inline),
        "ask" => Ok(Placement::Ask),
        _ => {
            let tokens: Vec<String> = s.split_whitespace().map(String::from).collect();
            match tokens.first().map(String::as_str) {
                Some("new-session") => {
                    if tokens.len() > 1 {
                        Err(format!(
                            "placement '{s}' takes no flags; use bare new-session or new-workspace"
                        ))
                    } else {
                        Ok(Placement::NewSession)
                    }
                }
                Some("split-window") | Some("new-window") => {
                    // tmux parses `;` as a command separator, so a placement like
                    // "split-window ; kill-server" would chain extra tmux
                    // commands. Allow only split/new-window plus their flags.
                    if tokens.iter().any(|t| t.contains(';')) {
                        Err(format!(
                            "placement '{s}' may not contain ';' (a tmux command separator)"
                        ))
                    } else {
                        Ok(Placement::Tmux(tokens))
                    }
                }
                _ => Err(format!(
                    "invalid placement '{s}'; use command, inline, ask, split-right, split-down, new-tab, new-workspace, or split-window/new-window with flags"
                )),
            }
        }
    }
}

/// `tmux new-session -d -c <dir> [sh -c <cmd>]` as separate argv.
fn build_tmux_new_session_argv(dir: &str, cmd: Option<&str>) -> Vec<String> {
    let mut argv = vec![
        "tmux".to_string(),
        "new-session".to_string(),
        "-d".to_string(),
        "-c".to_string(),
        dir.to_string(),
    ];
    if let Some(c) = cmd {
        argv.push("sh".to_string());
        argv.push("-c".to_string());
        argv.push(c.to_string());
    }
    argv
}

/// `tmux <flags> -c <dir> [sh -c <cmd>]` as separate argv (no double parsing).
fn build_tmux_argv(flags: &[String], dir: &str, cmd: Option<&str>) -> Vec<String> {
    let mut argv = vec!["tmux".to_string()];
    argv.extend(flags.iter().cloned());
    argv.push("-c".to_string());
    argv.push(dir.to_string());
    if let Some(c) = cmd {
        argv.push("sh".to_string());
        argv.push("-c".to_string());
        argv.push(c.to_string());
    }
    argv
}

/// Decide how to launch `command` at `dir` under `placement`. `base` is the
/// review base ref (None for open). `mux` is the multiplexer this instance
/// runs under (see [`Multiplexer::detect`]). A tmux placement (or `ask`) with
/// no multiplexer falls back to running the command inline.
pub(crate) fn plan(
    command: Option<&str>,
    placement: &str,
    dir: &str,
    base: Option<&str>,
    mux: Multiplexer,
) -> LaunchPlan {
    plan_with_target(command, placement, dir, dir, base, mux)
}

struct PlanArgs<'a> {
    command: Option<&'a str>,
    placement: &'a str,
    dir: &'a str,
    target: &'a str,
    base: Option<&'a str>,
    task: Option<(&'a str, &'a str)>,
    mux: Multiplexer,
    herdr_workspace: Option<&'a str>,
}

/// Launch at `dir` while expanding `{path}` to `target`. Opening a file uses
/// its parent as the placement's working directory and the file as the target.
pub(crate) fn plan_with_target(
    command: Option<&str>,
    placement: &str,
    dir: &str,
    target: &str,
    base: Option<&str>,
    mux: Multiplexer,
) -> LaunchPlan {
    plan_with_target_inner(PlanArgs {
        command,
        placement,
        dir,
        target,
        base,
        task: None,
        mux,
        herdr_workspace: None,
    })
}

/// Launch a task worktree with optional `{task_id}` and `{task_title}` context.
pub(crate) fn plan_for_task(
    command: Option<&str>,
    placement: &str,
    dir: &str,
    target: &str,
    task: Option<(&str, &str)>,
    mux: Multiplexer,
) -> LaunchPlan {
    plan_with_target_inner(PlanArgs {
        command,
        placement,
        dir,
        target,
        base: None,
        task,
        mux,
        herdr_workspace: None,
    })
}

/// Plan a Herdr launch with a verified workspace for new-tab placement.
pub(crate) fn plan_with_herdr_workspace(
    command: Option<&str>,
    placement: &str,
    dir: &str,
    base: Option<&str>,
    workspace: &str,
    task: Option<(&str, &str)>,
) -> LaunchPlan {
    if workspace.is_empty()
        || workspace.len() > 128
        || workspace.starts_with('-')
        || workspace
            .chars()
            .any(|value| value.is_control() || value.is_whitespace())
    {
        return LaunchPlan::Error("invalid Herdr workspace target".into());
    }
    plan_with_target_inner(PlanArgs {
        command,
        placement,
        dir,
        target: dir,
        base,
        task,
        mux: Multiplexer::Herdr,
        herdr_workspace: Some(workspace),
    })
}

fn plan_with_target_inner(args: PlanArgs<'_>) -> LaunchPlan {
    let PlanArgs {
        command,
        placement,
        dir,
        target,
        base,
        task,
        mux,
        herdr_workspace,
    } = args;
    let dir = crate::repo_id::boundary_path(std::path::Path::new(dir));
    let target = crate::repo_id::boundary_path(std::path::Path::new(target));
    let dir = dir.to_string_lossy();
    let target = target.to_string_lossy();
    let (dir, target) = (dir.as_ref(), target.as_ref());
    let placement = match parse_placement(placement) {
        Ok(p) => p,
        Err(e) => return LaunchPlan::Error(e),
    };
    let cmd = command.filter(|c| !c.trim().is_empty());
    let shell = if matches!(placement, Placement::Command) {
        None
    } else {
        match cmd
            .map(|c| shell::substitute_with_task(c, target, base, task))
            .transpose()
        {
            Ok(command) => command,
            Err(error) => return LaunchPlan::Error(error),
        }
    };
    match placement {
        Placement::Command => match cmd {
            Some(c) => LaunchPlan::Spawn(substitute_argv(c, target, base, task)),
            None => match mux {
                Multiplexer::Tmux => LaunchPlan::Spawn(vec![
                    "tmux".to_string(),
                    "split-window".to_string(),
                    "-c".to_string(),
                    dir.to_string(),
                ]),
                Multiplexer::Herdr => LaunchPlan::Herdr {
                    create: herdr_split_argv("right", dir, None),
                    command: None,
                },
                // The bare `o`: a terminal beside gitpane, like a tmux pane.
                Multiplexer::HerdrCore => LaunchPlan::HerdrCore {
                    dir: dir.to_string(),
                    command: None,
                    tab: true,
                },
                Multiplexer::HerdrApp => desktop_plan("split-window -h", dir, None),
                Multiplexer::Rex => backend_plan(Multiplexer::Rex, "split-window -h", None),
                Multiplexer::Orca => backend_plan(Multiplexer::Orca, "new-window", None),
                Multiplexer::Cmux => backend_plan(Multiplexer::Cmux, "split-window -h", None),
                Multiplexer::Zellij => backend_plan(Multiplexer::Zellij, "split-window -h", None),
                Multiplexer::WezTerm => backend_plan(Multiplexer::WezTerm, "split-window -h", None),
                Multiplexer::Kitty => backend_plan(Multiplexer::Kitty, "split-window -h", None),
                Multiplexer::None => LaunchPlan::Error(
                    "set a command or run gitpane inside a supported multiplexer".into(),
                ),
            },
        },
        Placement::Tmux(flags) => match mux {
            Multiplexer::Tmux => LaunchPlan::Spawn(build_tmux_argv(&flags, dir, shell.as_deref())),
            Multiplexer::Herdr => match herdr_create_argv(&flags, dir, herdr_workspace) {
                Ok(create) => LaunchPlan::Herdr {
                    create,
                    command: shell,
                },
                Err(e) => LaunchPlan::Error(e),
            },
            // A core has no pane geometry: a new tab is the only thing it can
            // do. An explicit split would silently lose the direction and the
            // target the person asked for, so refuse it and name the working
            // placement instead.
            Multiplexer::HerdrCore => core_placement_plan(&flags, dir, shell.as_deref()),
            Multiplexer::HerdrApp => desktop_plan(&flags.join(" "), dir, shell.as_deref()),
            Multiplexer::Rex
            | Multiplexer::Orca
            | Multiplexer::Cmux
            | Multiplexer::Zellij
            | Multiplexer::WezTerm
            | Multiplexer::Kitty => backend_plan(mux, &flags.join(" "), shell),
            Multiplexer::None => {
                if let Some(s) = shell {
                    LaunchPlan::Inline(s)
                } else {
                    LaunchPlan::Error(
                        "run gitpane inside a supported multiplexer for this placement".into(),
                    )
                }
            }
        },
        Placement::NewSession => match mux {
            Multiplexer::Tmux => {
                LaunchPlan::Spawn(build_tmux_new_session_argv(dir, shell.as_deref()))
            }
            Multiplexer::HerdrApp => desktop_plan("new-session", dir, shell.as_deref()),
            Multiplexer::Rex
            | Multiplexer::Orca
            | Multiplexer::Cmux
            | Multiplexer::Zellij
            | Multiplexer::WezTerm
            | Multiplexer::Kitty => backend_plan(mux, "new-session", shell),
            Multiplexer::Herdr => LaunchPlan::Error(
                "legacy herdr does not support new-workspace placement; use new-tab or split-right"
                    .into(),
            ),
            Multiplexer::HerdrCore => LaunchPlan::Error(
                "Herdr Core does not create spaces; use new-tab to open a tab in this space".into(),
            ),
            Multiplexer::None => {
                if let Some(s) = shell {
                    LaunchPlan::Inline(s)
                } else {
                    LaunchPlan::Error(
                        "run gitpane inside a supported multiplexer for new-workspace placement"
                            .into(),
                    )
                }
            }
        },
        Placement::Inline => match shell {
            Some(command) => LaunchPlan::Inline(command),
            None => LaunchPlan::Error("inline placement needs a command".to_string()),
        },
        Placement::Ask => match mux {
            // The only placement a core offers is a new tab in the calling
            // space, so the picker has nothing to choose between.
            Multiplexer::HerdrCore => LaunchPlan::HerdrCore {
                dir: dir.to_string(),
                command: shell,
                tab: true,
            },
            Multiplexer::Tmux
            | Multiplexer::Herdr
            | Multiplexer::HerdrApp
            | Multiplexer::Rex
            | Multiplexer::Orca
            | Multiplexer::Cmux
            | Multiplexer::Zellij
            | Multiplexer::WezTerm
            | Multiplexer::Kitty => LaunchPlan::Ask,
            Multiplexer::None => {
                if let Some(command) = shell {
                    LaunchPlan::Inline(command)
                } else {
                    LaunchPlan::Error(
                        "run gitpane inside a supported multiplexer for this placement".into(),
                    )
                }
            }
        },
    }
}

/// A core can place a terminal in the calling tab or in a new one, but it
/// cannot honour a direction or a target pane. Losing `-h`/`-v` or a `-t`
/// would hand the person a window somewhere other than where they asked for it,
/// so an explicit split is refused rather than approximated.
fn core_placement_plan(flags: &[String], dir: &str, command: Option<&str>) -> LaunchPlan {
    match flags.first().map(String::as_str) {
        // `new-window` asks for its own tab, so the space label alone.
        Some("new-window") if flags.len() == 1 => LaunchPlan::HerdrCore {
            dir: dir.to_string(),
            command: command.map(str::to_string),
            tab: false,
        },
        _ => LaunchPlan::Error(
            "Herdr core has no panes to split; use new-window to open a tab in this space".into(),
        ),
    }
}

fn desktop_plan(placement: &str, dir: &str, command: Option<&str>) -> LaunchPlan {
    match crate::session::herdr_app::validate_placement(placement) {
        Ok(()) => LaunchPlan::HerdrApp {
            placement: placement.into(),
            argv: crate::session::herdr_app::program_argv(command, dir),
        },
        Err(error) => LaunchPlan::Error(error),
    }
}

fn backend_plan(mux: Multiplexer, placement: &str, command: Option<String>) -> LaunchPlan {
    let valid = match mux {
        Multiplexer::Rex => crate::session::backends::rex::validate_placement(placement),
        Multiplexer::Orca => crate::session::backends::orca::validate_placement(placement),
        Multiplexer::Cmux => crate::session::backends::cmux::validate_placement(placement),
        Multiplexer::Zellij => crate::session::backends::zellij::validate_placement(placement),
        Multiplexer::WezTerm => crate::session::backends::wezterm::validate_placement(placement),
        Multiplexer::Kitty => crate::session::backends::kitty::validate_placement(placement),
        _ => Err("unsupported multiplexer backend".into()),
    };
    match valid {
        Ok(()) => LaunchPlan::Backend {
            mux,
            placement: placement.into(),
            command,
        },
        Err(error) => LaunchPlan::Error(error),
    }
}

/// Parse `tmux list-windows` output formatted as `<window_id>\t<label>` into
/// `(label, target)` pairs. The target is tmux's `window_id` (`@N`) — globally
/// unique and space-free, so a session name with spaces can't corrupt the
/// whitespace-split placement string. The label (session:index + name) is shown
/// in the picker. Lines without a tab are skipped.
pub(crate) fn parse_tmux_windows(output: &str) -> Vec<(String, String)> {
    output
        .lines()
        .filter_map(|line| {
            let (target, label) = line.split_once('\t')?;
            let target = target.trim();
            if target.is_empty() {
                return None;
            }
            let label = label.trim();
            let label = if label.is_empty() {
                target.to_string()
            } else {
                label.to_string()
            };
            Some((label, target.to_string()))
        })
        .collect()
}

/// tmux windows across all sessions as `(label, target)`. Empty when tmux is
/// absent or errors.
pub(crate) fn tmux_windows() -> Vec<(String, String)> {
    let mut command = std::process::Command::new("tmux");
    command.args([
        "list-windows",
        "-a",
        "-F",
        "#{window_id}\t#{session_name}:#{window_index} #{window_name}",
    ]);
    let output =
        crate::session::liveness::probe_output(&mut command, std::time::Duration::from_secs(5));
    match output {
        Ok(o) if o.status.success() => parse_tmux_windows(&String::from_utf8_lossy(&o.stdout)),
        _ => Vec::new(),
    }
}

/// Build placement-picker choices from tmux `windows`: "New window" plus
/// "Right of"/"Below" each window. Each entry is `(label, placement-string)`,
/// where the placement string is what `parse_placement`/`plan` consume.
pub(crate) fn placement_choices(windows: &[(String, String)]) -> Vec<(String, String)> {
    let mut out = vec![(
        t!("placement.new_window").to_string(),
        "new-window".to_string(),
    )];
    for (label, target) in windows {
        out.push((
            t!("placement.right_of", target = label),
            format!("split-window -h -t {target}"),
        ));
        out.push((
            t!("placement.below", target = label),
            format!("split-window -v -t {target}"),
        ));
    }
    out
}

/// Build the argv for the `[goto] command`: whitespace-split, with every
/// `{session}` token replaced by `session` (one argv element per token, no
/// shell). Used to attach to a repo's live tmux session.
pub(crate) fn build_goto_argv(template: &str, session: &str) -> Vec<String> {
    template
        .split_whitespace()
        .map(|tok| tok.replace("{session}", session))
        .collect()
}

/// Short placement hint inferred from a `[goto] command`, for menu labels:
/// `Some("new tab")` / `Some("new window")` when the command opens one, else
/// `None` (a plain/unknown command).
pub(crate) fn goto_placement(command: &str) -> Option<&'static str> {
    if command.contains("cli spawn")        // wezterm
        || command.contains("--type=tab")   // kitty
        || command.contains("new-tab")      // wt / konsole --new-tab
        || command.contains("--tab")
    // gnome-terminal
    {
        Some("new tab")
    } else if command.contains("new-window")
        || command.contains("-na ")          // open -na (Ghostty mac)
        || command.starts_with("ghostty ")   // ghostty -e (Ghostty linux)
        || command.contains("create-window")
    // alacritty
    {
        Some("new window")
    } else {
        None
    }
}

/// `herdr pane split --current --direction <right|down> --cwd <dir> --no-focus`,
/// with `--right-click pane` so a mouse TUI running in the new pane keeps its
/// right-click (herdr would otherwise swallow it with its own menu). `target`
/// replaces `--current` with `--pane <target>` when a `-t` placement flag named
/// a herdr pane id (e.g. `w1:p3`).
fn herdr_split_argv(direction: &str, dir: &str, target: Option<&str>) -> Vec<String> {
    let mut argv = vec!["herdr".to_string(), "pane".to_string(), "split".to_string()];
    match target {
        Some(t) => {
            argv.push("--pane".to_string());
            argv.push(t.to_string());
        }
        None => argv.push("--current".to_string()),
    }
    argv.push("--direction".to_string());
    argv.push(direction.to_string());
    argv.push("--cwd".to_string());
    argv.push(dir.to_string());
    argv.push("--no-focus".to_string());
    argv.push("--right-click".to_string());
    argv.push("pane".to_string());
    argv
}

/// `herdr tab create --cwd <dir> --no-focus` (a new tab, like tmux new-window).
fn herdr_tab_argv(dir: &str, workspace: Option<&str>) -> Vec<String> {
    let mut argv = vec!["herdr".to_string(), "tab".to_string(), "create".to_string()];
    if let Some(workspace) = workspace {
        argv.extend(["--workspace".into(), workspace.into()]);
    }
    argv.extend(["--cwd".into(), dir.into(), "--no-focus".into()]);
    argv
}

/// Translate tmux-style `split-window`/`new-window` flags into a herdr create
/// argv. `split-window` honors `-h`/`-v` (direction) and `-t <pane-id>`;
/// `new-window` takes no flags. Any other flag is an error so a tmux-specific
/// placement can't silently mis-launch under herdr.
fn herdr_create_argv(
    flags: &[String],
    dir: &str,
    workspace: Option<&str>,
) -> Result<Vec<String>, String> {
    let mut rest = flags.iter();
    let Some(head) = rest.next() else {
        return Err("empty herdr placement".to_string());
    };
    match head.as_str() {
        "split-window" => {
            let mut direction = "right";
            let mut target = None;
            let mut extra = Vec::new();
            while let Some(tok) = rest.next() {
                match tok.as_str() {
                    "-h" => direction = "right",
                    "-v" => direction = "down",
                    "-t" => {
                        let t = rest.next().ok_or_else(|| {
                            "placement '-t' needs a target under herdr".to_string()
                        })?;
                        target = Some(t.clone());
                    }
                    other => extra.push(other.to_string()),
                }
            }
            if !extra.is_empty() {
                return Err(format!(
                    "placement flags {extra:?} are not supported under herdr (use -h, -v, -t <pane-id>)"
                ));
            }
            Ok(herdr_split_argv(direction, dir, target.as_deref()))
        }
        "new-window" if flags.len() == 1 => Ok(herdr_tab_argv(dir, workspace)),
        "new-window" => Err("placement 'new-window' takes no flags under herdr".to_string()),
        other => Err(format!("invalid placement '{other}' under herdr")),
    }
}

/// Placement-picker choices under herdr: a new tab, or split the current pane.
/// Each value is a tmux-shaped placement string that [`plan`] translates for
/// herdr, so the picker resume path stays multiplexer-agnostic.
pub(crate) fn herdr_placement_choices() -> Vec<(String, String)> {
    vec![
        (
            t!("placement.new_tab").to_string(),
            "new-window".to_string(),
        ),
        (
            t!("placement.right_of_current").to_string(),
            "split-window -h".to_string(),
        ),
        (
            t!("placement.below_current").to_string(),
            "split-window -v".to_string(),
        ),
    ]
}

/// Extract the new pane id from a `herdr pane split` / `herdr tab create`
/// response: `.result.pane.pane_id` (split) or `.result.root_pane.pane_id`
/// (tab create). `None` when the output is not parseable herdr JSON.
pub(crate) fn parse_herdr_pane_id(output: &str) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct PaneId {
        #[serde(default)]
        pane_id: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct Payload {
        #[serde(default)]
        pane: Option<PaneId>,
        #[serde(default)]
        root_pane: Option<PaneId>,
    }
    #[derive(serde::Deserialize)]
    struct Envelope {
        #[serde(default)]
        result: Option<Payload>,
    }
    let Ok(env) = serde_json::from_str::<Envelope>(output) else {
        return None;
    };
    let result = env.result?;
    if let Some(id) = result.pane.and_then(|p| p.pane_id) {
        return Some(id);
    }
    result.root_pane?.pane_id
}

/// Under herdr, forward right-click gestures to this pane so gitpane's context
/// menu works (herdr's own right-click menu would otherwise swallow them).
/// Best-effort and fire-and-forget: a missing herdr or server only logs at
/// debug. Right-clicking the pane frame still opens herdr's menu.
///
/// Opt-in only (`[herdr] forward_right_click`): herdr's CLI cannot read the
/// current routing back, so gitpane never restores it on exit — enabling this
/// intentionally leaves the pane forwarding right-click after gitpane quits.
pub(crate) fn forward_right_click_in_herdr() {
    // Run whenever a herdr pane is reachable, not just when the pane we are in
    // is herdr's: in a tmux pane nested inside herdr, forwarding the ancestor
    // herdr pane lets the right-click reach tmux, which then passes it to us.
    let reachable = std::env::var_os("HERDR_ENV").is_some()
        || std::env::var_os("HERDR_PANE_ID").is_some()
        || std::env::var_os("HERDR_TAB_ID").is_some()
        || std::env::var_os("HERDR_WORKSPACE_ID").is_some();
    if !reachable {
        return;
    }
    let mut command = std::process::Command::new("herdr");
    command.args(["pane", "input", "--current", "--right-click", "pane"]);
    if let Err(e) =
        crate::session::liveness::probe_output(&mut command, std::time::Duration::from_secs(3))
    {
        tracing::debug!("could not forward right-click to herdr: {e}");
    }
}

#[cfg(test)]
mod tests;

#[cfg(all(test, unix))]
mod tests_shell;
