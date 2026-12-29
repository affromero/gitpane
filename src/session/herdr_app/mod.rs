//! Official Herdr desktop layout and herdr-core terminals. Terminal addresses
//! are resolved through the displayed layout; an HC terminal alone is not a pane.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde::Deserialize;
use serde_json::{Value, json};

use super::backends::{AgentStatus, LivePane};
use super::herdr_core::{parse_hc_status, valid_address as local_terminal};
use super::liveness::bounded_output;
use crate::i18n::t;

const MAX_PANES: usize = 128;
const MAX_PROBE_CONCURRENCY: usize = 8;

static CONTEXT: OnceLock<Context> = OnceLock::new();

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Context {
    pub(crate) terminal: String,
    pub(crate) pane: String,
    pub(crate) tab: String,
    pub(crate) space: String,
}

#[derive(Deserialize)]
struct Layout {
    spaces: Vec<Space>,
}

#[derive(Deserialize)]
struct Space {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    machine: Option<String>,
    tabs: Vec<Tab>,
}

#[derive(Deserialize)]
struct Tab {
    id: String,
    #[serde(default)]
    name: Option<String>,
    terminals: Vec<Pane>,
}

#[derive(Deserialize)]
struct Pane {
    terminal: String,
    pane: String,
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && !value.starts_with('-')
        && !value
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
}

fn parse_layout(output: &[u8]) -> Result<Layout, String> {
    let layout: Layout = serde_json::from_slice(output)
        .map_err(|error| format!("invalid herdr-app layout: {error}"))?;
    let mut ids = std::collections::HashSet::new();
    let mut terminals = std::collections::HashSet::new();
    let mut count = 0;
    for space in &layout.spaces {
        if !valid_id(&space.id) || !ids.insert(space.id.as_str()) {
            return Err("invalid or duplicate Herdr space identity".into());
        }
        for tab in &space.tabs {
            if !valid_id(&tab.id) || !ids.insert(tab.id.as_str()) {
                return Err("invalid or duplicate Herdr tab identity".into());
            }
            for pane in &tab.terminals {
                count += 1;
                if count > MAX_PANES {
                    return Err("too many Herdr panes to inspect safely".into());
                }
                if !valid_id(&pane.pane)
                    || !valid_id(&pane.terminal)
                    || !ids.insert(pane.pane.as_str())
                    || !terminals.insert(pane.terminal.as_str())
                {
                    return Err("invalid or duplicate Herdr pane identity".into());
                }
            }
        }
    }
    Ok(layout)
}

fn output_json(program: &str, args: &[&str]) -> Result<Value, String> {
    let mut command = Command::new(program);
    command.args(args);
    let output = bounded_output(&mut command)
        .map_err(|error| format!("could not run {program}: {error}"))?;
    if !output.status.success() {
        return Err(command_failure(program, &output));
    }
    parse_response(program, &output.stdout)
}

fn parse_response(program: &str, output: &[u8]) -> Result<Value, String> {
    let value: Value = serde_json::from_slice(output)
        .map_err(|error| format!("invalid {program} response: {error}"))?;
    if !value.is_object() {
        return Err(format!(
            "invalid {program} response: expected a JSON object"
        ));
    }
    if let Some(error) = value.get("error") {
        return Err(format!("{program} failed: {error}"));
    }
    Ok(value)
}

fn command_failure(program: &str, output: &std::process::Output) -> String {
    format!(
        "{program} failed ({}): {}",
        output.status,
        error_detail(output)
    )
}

pub(crate) fn error_detail(output: &std::process::Output) -> String {
    serde_json::from_slice::<Value>(&output.stdout)
        .as_ref()
        .ok()
        .and_then(|value| value.get("error"))
        .map(Value::to_string)
        .unwrap_or_else(|| String::from_utf8_lossy(&output.stderr).trim().to_string())
}

enum LayoutProbe {
    Available(Layout),
    Unavailable(String),
}

// The CLI reports desktop socket connection failures as exit 2 and plain text.
// Permission errors share the prefix, so also check the underlying OS reason.
fn no_desktop(output: &std::process::Output) -> bool {
    if output.status.code() != Some(2) || !output.stdout.is_empty() {
        return false;
    }
    let Ok(message) = std::str::from_utf8(&output.stderr) else {
        return false;
    };
    let Some(detail) = message
        .trim()
        .strip_prefix("herdr-app: no Herdr window at ")
    else {
        return false;
    };
    let Some((path, cause)) = detail.rsplit_once(": ") else {
        return false;
    };
    let code = cause
        .rsplit_once(" (os error ")
        .and_then(|(_, code)| code.strip_suffix(')'))
        .and_then(|code| code.parse::<i32>().ok());
    code.is_some_and(|code| {
        let error = std::io::Error::from_raw_os_error(code);
        !path.is_empty()
            && !detail.contains(['\r', '\n'])
            && matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
            )
            && cause == error.to_string()
    })
}

fn probe_layout() -> Result<LayoutProbe, String> {
    let mut command = Command::new("herdr-app");
    command.arg("ls");
    classify_layout(bounded_output(&mut command))
}

fn classify_layout(output: std::io::Result<std::process::Output>) -> Result<LayoutProbe, String> {
    let output = match output {
        Ok(output) => output,
        Err(error) => {
            let message = format!("could not inspect herdr-app: {error}");
            return if error.kind() == std::io::ErrorKind::NotFound {
                Ok(LayoutProbe::Unavailable(message))
            } else {
                Err(message)
            };
        }
    };
    if !output.status.success() {
        let message = format!("herdr-app ls failed: {}", error_detail(&output));
        return if no_desktop(&output) {
            Ok(LayoutProbe::Unavailable(message))
        } else {
            Err(message)
        };
    }
    parse_layout(&output.stdout).map(LayoutProbe::Available)
}

fn layout() -> Result<Layout, String> {
    match probe_layout()? {
        LayoutProbe::Available(layout) => Ok(layout),
        LayoutProbe::Unavailable(message) => Err(message),
    }
}

type DisplayedPane<'a> = (&'a Space, &'a Tab, &'a Pane);

impl Layout {
    fn contexts(&self) -> impl Iterator<Item = DisplayedPane<'_>> {
        self.spaces
            .iter()
            .filter(|space| space.machine.is_none() && !space.id.contains('/'))
            .flat_map(|space| {
                space.tabs.iter().flat_map(move |tab| {
                    tab.terminals.iter().filter_map(move |pane| {
                        (local_terminal(&pane.terminal) && !pane.pane.contains('/'))
                            .then_some((space, tab, pane))
                    })
                })
            })
    }

    fn context(&self, terminal: &str) -> Result<Context, String> {
        let (space, tab, pane) = self
            .contexts()
            .find(|(_, _, pane)| pane.terminal == terminal)
            .ok_or_else(|| "terminal is not displayed in the local Herdr app".to_string())?;
        Ok(Context {
            terminal: terminal.into(),
            pane: pane.pane.clone(),
            tab: tab.id.clone(),
            space: space.id.clone(),
        })
    }

    fn verify(&self, context: &Context) -> Result<(), String> {
        if !self.contexts().any(|(space, tab, pane)| {
            pane.terminal == context.terminal
                && pane.pane == context.pane
                && tab.id == context.tab
                && space.id == context.space
        }) {
            return Err("Herdr source pane changed; restart gitpane in its current pane".into());
        }
        Ok(())
    }
}

/// Pin the containing pane when detection first succeeds, independently of focus.
pub(crate) fn current_context() -> Result<&'static Context, String> {
    detected_context()?.ok_or_else(|| "terminal is not displayed in the local Herdr app".into())
}

/// Before pinning a source pane, skip missing CLIs, unavailable desktops, and
/// hidden workers. Preserve other probe errors and any already pinned source.
pub(crate) fn detected_context() -> Result<Option<&'static Context>, String> {
    let terminal = std::env::var("HC_TERMINAL_ID").unwrap_or_default();
    pin_context(&CONTEXT, &terminal, probe_layout)
}

/// Pin or reuse the current terminal context using an already-fetched layout,
/// avoiding a redundant `herdr-app ls` spawn on cold processes.
fn current_context_in(current_layout: &Layout) -> Result<&'static Context, String> {
    if let Some(context) = CONTEXT.get() {
        return Ok(context);
    }
    let terminal = std::env::var("HC_TERMINAL_ID").unwrap_or_default();
    if !local_terminal(&terminal) {
        return Err("terminal is not displayed in the local Herdr app".into());
    }
    let context = current_layout.context(&terminal)?;
    let _ = CONTEXT.set(context);
    CONTEXT
        .get()
        .ok_or_else(|| "terminal is not displayed in the local Herdr app".into())
}

fn pin_context<'a>(
    cache: &'a OnceLock<Context>,
    terminal: &str,
    inspect: impl FnOnce() -> Result<LayoutProbe, String>,
) -> Result<Option<&'a Context>, String> {
    if let Some(context) = cache.get() {
        return Ok(Some(context));
    }
    if !local_terminal(terminal) {
        return Ok(None);
    }
    let LayoutProbe::Available(current_layout) = inspect()? else {
        return Ok(None);
    };
    let Ok(context) = current_layout.context(terminal) else {
        return Ok(None);
    };
    let _ = cache.set(context);
    Ok(cache.get())
}

/// The terminal's root process bounds nested-owner ancestry checks.
pub(crate) fn current_terminal_pid() -> Option<u32> {
    let context = current_context().ok()?;
    let value = output_json("hc", &["get", &context.terminal, "--json"]).ok()?;
    if value.get("address")?.as_str()? != context.terminal {
        return None;
    }
    value
        .get("pid")?
        .as_u64()?
        .try_into()
        .ok()
        .filter(|pid| *pid != 0)
}

#[derive(Debug, PartialEq, Eq)]
enum Placement {
    Space,
    Tab(Option<String>),
    Split {
        direction: &'static str,
        target: Option<String>,
    },
}

fn placement(value: &str) -> Result<Placement, String> {
    let normalized = crate::session::launcher::normalize_placement_str(value);
    let mut words = normalized.split_whitespace();
    let head = words.next().ok_or("empty herdr-app placement")?;
    if matches!(head, "new-session" | "new-workspace") {
        if let Some(extra) = words.next() {
            return Err(format!("unsupported herdr-app placement flag: {extra}"));
        }
        return Ok(Placement::Space);
    }
    let mut direction = "right";
    let mut target = None;
    while let Some(word) = words.next() {
        match word {
            "-h" if head == "split-window" => direction = "right",
            "-v" if head == "split-window" => direction = "down",
            "-t" if target.is_none() => {
                let id = words
                    .next()
                    .filter(|id| valid_id(id))
                    .ok_or("placement -t needs a valid Herdr target")?;
                target = Some(id.to_owned());
            }
            _ => return Err(format!("unsupported herdr-app placement flag: {word}")),
        }
    }
    match head {
        "new-window" => Ok(Placement::Tab(target)),
        "split-window" => Ok(Placement::Split { direction, target }),
        _ => Err(format!("unsupported herdr-app placement: {head}")),
    }
}

fn resolve_target<'a>(
    layout: &'a Layout,
    source: &Context,
    value: &Placement,
) -> Result<DisplayedPane<'a>, String> {
    let selected = match value {
        Placement::Space | Placement::Tab(None) | Placement::Split { target: None, .. } => layout
            .contexts()
            .find(|(_, _, pane)| pane.terminal == source.terminal),
        Placement::Tab(Some(target)) => layout.contexts().find(|(space, tab, pane)| {
            space.id == *target || tab.id == *target || pane.pane == *target
        }),
        Placement::Split {
            target: Some(target),
            ..
        } => layout.contexts().find(|(_, _, pane)| pane.pane == *target),
    };
    selected.ok_or_else(|| "Herdr target is no longer displayed locally".into())
}

pub(crate) fn validate_placement(value: &str) -> Result<(), String> {
    placement(value).map(|_| ())
}

/// The split API has no folder argument. Put cwd in argv as literal data and
/// use the same wrapper for tabs, preserving shell-template substitution rules.
pub(crate) fn program_argv(command: Option<&str>, dir: &str) -> Vec<String> {
    let script = match command {
        Some(command) => format!("cd \"$1\" && shift && {command}"),
        None => "cd \"$1\" && exec \"${SHELL:-/bin/sh}\" -l".into(),
    };
    vec![
        "sh".into(),
        "-c".into(),
        script,
        "gitpane".into(),
        dir.into(),
    ]
}

fn create_argv(
    layout: &Layout,
    context: &Context,
    value: &str,
    argv: &[String],
    dir: &Path,
) -> Result<Vec<String>, String> {
    layout.verify(context)?;
    if argv.is_empty() {
        return Err("empty Herdr terminal program".into());
    }
    let placement = placement(value)?;
    let (space, _, pane) = resolve_target(layout, context, &placement)?;
    let (command, args) = match placement {
        Placement::Space => {
            let name = dir
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|n| !n.is_empty())
                .unwrap_or("workspace");
            (
                "space.new",
                json!({ "name": name, "folder": dir, "argv": argv, "focus": false }),
            )
        }
        Placement::Tab(_) => (
            "tab.new",
            json!({ "space": space.id, "folder": dir, "argv": argv }),
        ),
        Placement::Split { direction, .. } => (
            "pane.split",
            json!({ "direction": direction, "pane": pane.pane, "argv": argv }),
        ),
    };
    Ok(vec![
        "herdr-app".into(),
        "do".into(),
        command.into(),
        args.to_string(),
    ])
}

pub(crate) fn prepare_launch(
    value: &str,
    argv: &[String],
    dir: &Path,
    context: &Context,
) -> Result<Vec<String>, String> {
    create_argv(&layout()?, context, value, argv, dir)
}

pub(crate) fn validate_launch_response(output: &[u8]) -> Result<(), String> {
    parse_response("herdr-app", output).map(|_| ())
}

pub(crate) fn launch(
    value: &str,
    argv: &[String],
    dir: &Path,
    context: &Context,
) -> Result<(), String> {
    let create = prepare_launch(value, argv, dir, context)?;
    let mut command = Command::new(&create[0]);
    command.args(&create[1..]).current_dir(dir);
    let output = bounded_output(&mut command)
        .map_err(|error| format!("Herdr launch outcome unknown: {error}"))?;
    if !output.status.success() {
        return Err(command_failure("herdr-app", &output));
    }
    validate_launch_response(&output.stdout)
}

fn choices(layout: &Layout, context: &Context) -> Result<Vec<(String, String)>, String> {
    layout.verify(context)?;
    let mut result = vec![(
        t!("placement.new_tab_in_space").into(),
        format!("new-window -t {}", context.space),
    )];
    for (space, tab, pane) in layout
        .contexts()
        .filter(|(space, _, _)| space.id == context.space)
    {
        let label = format!(
            "{} / {} ({})",
            space.name.as_deref().unwrap_or(&space.id),
            tab.name.as_deref().unwrap_or(&tab.id),
            pane.pane
        );
        for (flag, text) in [
            ("-h", t!("placement.right_of", target = label)),
            ("-v", t!("placement.below", target = label)),
        ] {
            result.push((text, format!("split-window {flag} -t {}", pane.pane)));
        }
    }
    Ok(result)
}

pub(crate) fn placement_choices() -> Result<Vec<(String, String)>, String> {
    let layout = layout()?;
    let source = current_context_in(&layout)?;
    choices(&layout, source)
}

pub(crate) struct LauncherChoice {
    pub(crate) label: String,
    pub(crate) placement: String,
    pub(crate) identity: String,
}

pub(crate) fn launcher_choices(value: &str) -> Result<Vec<LauncherChoice>, String> {
    let layout = layout()?;
    let source = current_context_in(&layout)?;
    layout.verify(source)?;
    let values = if value.trim() == "ask" {
        choices(&layout, source)?
    } else {
        vec![("Configured Herdr target".into(), value.into())]
    };
    values
        .into_iter()
        .map(|(label, value)| {
            let placement = placement(&value)?;
            let (space, tab, pane) = resolve_target(&layout, source, &placement)?;
            Ok(LauncherChoice {
                label,
                placement: value,
                identity: format!(
                    "{}\0{}\0{}\0{}\0{}\0{}\0{}\0{}",
                    source.terminal,
                    source.pane,
                    source.tab,
                    source.space,
                    pane.terminal,
                    pane.pane,
                    tab.id,
                    space.id
                ),
            })
        })
        .collect()
}

#[derive(Deserialize)]
struct Terminal {
    address: String,
    state: String,
    cwd: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    foreground: Option<Foreground>,
}

#[derive(Deserialize)]
struct Foreground {
    cwd: String,
}

struct TerminalInfo {
    cwd: PathBuf,
    name: Option<String>,
    status: Option<AgentStatus>,
}

fn terminal_info(value: Value, address: &str) -> Result<Option<TerminalInfo>, String> {
    let status = parse_hc_status(&value);
    let terminal: Terminal = serde_json::from_value(value)
        .map_err(|error| format!("invalid hc terminal response: {error}"))?;
    if terminal.address != address || !matches!(terminal.state.as_str(), "live" | "finished") {
        return Err("hc returned an unexpected terminal identity or state".into());
    }
    if terminal.state != "live" {
        return Ok(None);
    }
    let cwd = terminal
        .foreground
        .map(|foreground| foreground.cwd)
        .filter(|cwd| !cwd.is_empty())
        .unwrap_or(terminal.cwd);
    let path = PathBuf::from(cwd);
    if !path.is_absolute() {
        return Err("hc returned a non-absolute terminal directory".into());
    }
    let name = terminal.name.filter(|value| !value.is_empty());
    Ok(Some(TerminalInfo {
        cwd: path,
        name,
        status,
    }))
}

#[cfg(test)]
fn terminal_cwd(value: Value, address: &str) -> Result<Option<PathBuf>, String> {
    terminal_info(value, address).map(|info| info.map(|info| info.cwd))
}

/// Only displayed local terminals count; hidden workers and remote paths do not.
/// `hc ls` reports launch cwd, so get the foreground cwd and OSC 7501 status
/// for each displayed pane.
pub(crate) fn pane_sessions() -> Result<Vec<LivePane>, String> {
    pane_sessions_with(
        layout()?,
        |terminal| output_json("hc", &["get", terminal, "--json"]),
        layout,
    )
}

fn format_layout_label(space: &Space, tab: &Tab, terminal_name: Option<String>) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(space_name) = space.name.as_deref().filter(|s| !s.is_empty()) {
        parts.push(space_name.to_owned());
    }
    if let Some(tab_name) = tab.name.as_deref().filter(|t| !t.is_empty()) {
        parts.push(tab_name.to_owned());
    }
    if parts.is_empty() {
        terminal_name
    } else {
        Some(parts.join(" / "))
    }
}

fn pane_sessions_with(
    initial_layout: Layout,
    get_terminal: impl Fn(&str) -> Result<Value, String> + Sync,
    mut refresh_layout: impl FnMut() -> Result<Layout, String>,
) -> Result<Vec<LivePane>, String> {
    let entries: Vec<(&Space, &Tab, &str)> = initial_layout
        .contexts()
        .map(|(space, tab, pane)| (space, tab, pane.terminal.as_str()))
        .collect();
    if entries.is_empty() {
        return Ok(Vec::new());
    }
    let raw_results: Vec<Result<Value, String>> = if entries.len() == 1 {
        vec![get_terminal(entries[0].2)]
    } else {
        let worker_count = entries.len().min(MAX_PROBE_CONCURRENCY);
        let next = AtomicUsize::new(0);
        let mut ordered: Vec<Option<Result<Value, String>>> =
            (0..entries.len()).map(|_| None).collect();
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..worker_count)
                .map(|_| {
                    let entries = &entries;
                    let next = &next;
                    let get_terminal = &get_terminal;
                    scope.spawn(move || {
                        let mut local = Vec::new();
                        loop {
                            let idx = next.fetch_add(1, Ordering::Relaxed);
                            if idx >= entries.len() {
                                break;
                            }
                            local.push((idx, get_terminal(entries[idx].2)));
                        }
                        local
                    })
                })
                .collect();
            for handle in handles {
                if let Ok(chunk) = handle.join() {
                    for (idx, result) in chunk {
                        ordered[idx] = Some(result);
                    }
                }
            }
        });
        ordered
            .into_iter()
            .map(|entry| entry.unwrap_or_else(|| Err("Herdr terminal probe panicked".into())))
            .collect()
    };

    let mut panes = Vec::with_capacity(entries.len());
    let mut refreshed_layout: Option<Layout> = None;
    for ((space, tab, address), result) in entries.into_iter().zip(raw_results) {
        let terminal = match result {
            Ok(terminal) => terminal,
            Err(error) => {
                // A terminal may close between the layout snapshot and hc get.
                // Ignore only a confirmed removal; preserve real backend errors.
                let current_layout = match &refreshed_layout {
                    Some(layout) => layout,
                    None => {
                        let layout = refresh_layout().map_err(|refresh_error| {
                            format!("{error}; could not refresh Herdr layout: {refresh_error}")
                        })?;
                        refreshed_layout.insert(layout)
                    }
                };
                if current_layout.context(address).is_err() {
                    continue;
                }
                return Err(error);
            }
        };
        if let Some(info) = terminal_info(terminal, address)? {
            panes.push(LivePane {
                handle: address.to_owned(),
                cwd: info.cwd,
                label: format_layout_label(space, tab, info.name),
                status: info.status,
                focused: false,
            });
        }
    }
    Ok(panes)
}

pub(crate) fn focus(terminal: &str) -> Result<(), String> {
    let layout = layout()?;
    if !layout
        .contexts()
        .any(|(_, _, pane)| pane.terminal == terminal)
    {
        return Err("terminal is not displayed in the local Herdr app".into());
    }
    output_json(
        "herdr-app",
        &[
            "do",
            "agent.focus",
            &json!({"terminal": terminal}).to_string(),
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests;
