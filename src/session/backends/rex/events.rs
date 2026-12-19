//! Real-time Rex session event stream (`rex --autostart=false events -s <block> --json`).
//!
//! Subscribes to the current Rex session's server events on a single background
//! thread so pane focus changes (`session_view_changed`), `cd` / foreground
//! process transitions (`process_changed`), and OSC 7501 status updates
//! (`program_status_changed`) update GitPane in milliseconds instead of waiting
//! for the periodic `PollLocal` timer.

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;
use tokio::sync::mpsc::UnboundedSender;

use crate::action::{Action, TasksAction};
use crate::session::backends::types::clean_single_line;

use super::parse::valid_id;
use super::{probe_focused_block_for_session_with_host, server_status};

const STATUS_REFRESH_THROTTLE: Duration = Duration::from_millis(300);

/// Parsed trigger from one NDJSON line emitted by `rex events --json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RexEvent {
    /// Session layout, active window, or focused block changed.
    View { session_id: String },
    /// A local terminal block changed foreground process or working directory.
    Process {
        block_id: String,
        cwd: Option<PathBuf>,
        foreground_name: Option<String>,
    },
    /// A terminal block reported an updated OSC 7501 program status.
    ProgramStatus { block_id: String },
}

/// Parse one newline-delimited JSON event from `rex events --json`.
///
/// Ignores unrelated/noisy events (`client_connected`, `client_disconnected`,
/// `title_changed`, `bell`, `ports_changed`, etc.) so internal CLI probes never
/// create a feedback loop.
pub(crate) fn parse_rex_event_line(line: &str) -> Option<RexEvent> {
    #[derive(Deserialize)]
    struct ProcPayload {
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        name: Option<String>,
    }
    #[derive(Deserialize)]
    struct ProcessChangedPayload {
        #[serde(default)]
        foreground: Option<ProcPayload>,
        #[serde(default)]
        child: Option<ProcPayload>,
    }
    #[derive(Deserialize)]
    struct BlockEventPayload {
        #[serde(default)]
        block_id: Option<String>,
        #[serde(default)]
        creator_name: Option<String>,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        payload: Option<serde_json::Value>,
    }
    #[derive(Deserialize)]
    struct InnerEvent {
        #[serde(rename = "type", default)]
        kind: String,
        #[serde(default)]
        payload: Option<serde_json::Value>,
    }
    #[derive(Deserialize)]
    struct SessionPayload {
        #[serde(default)]
        session_id: Option<String>,
        #[serde(default)]
        event: Option<InnerEvent>,
    }
    #[derive(Deserialize)]
    struct OuterEvent {
        #[serde(rename = "type", default)]
        kind: String,
        #[serde(default)]
        payload: Option<SessionPayload>,
    }

    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let outer: OuterEvent = serde_json::from_str(trimmed).ok()?;
    if outer.kind != "session_event" {
        return None;
    }
    let session = outer.payload?;
    let session_id = session.session_id.filter(|id| valid_id(id))?;
    let inner = session.event?;

    match inner.kind.as_str() {
        "session_view_changed" => Some(RexEvent::View { session_id }),
        "block_event" => {
            let block: BlockEventPayload = serde_json::from_value(inner.payload?).ok()?;
            if block.creator_name.as_deref() != Some("com.superlogical.terminal") {
                return None;
            }
            let block_id = block.block_id.filter(|id| valid_id(id))?;
            match block.name.as_deref()? {
                "process_changed" => {
                    let proc_ev: ProcessChangedPayload = block
                        .payload
                        .and_then(|v| serde_json::from_value(v).ok())
                        .unwrap_or(ProcessChangedPayload {
                            foreground: None,
                            child: None,
                        });
                    let cwd = proc_ev
                        .foreground
                        .as_ref()
                        .and_then(|p| p.cwd.as_deref())
                        .filter(|s| !s.is_empty())
                        .or_else(|| {
                            proc_ev
                                .child
                                .as_ref()
                                .and_then(|p| p.cwd.as_deref())
                                .filter(|s| !s.is_empty())
                        })
                        .map(PathBuf::from);
                    let foreground_name = proc_ev
                        .foreground
                        .as_ref()
                        .and_then(|p| clean_single_line(p.name.as_deref(), 48))
                        .or_else(|| {
                            proc_ev
                                .child
                                .as_ref()
                                .and_then(|p| clean_single_line(p.name.as_deref(), 48))
                        });
                    Some(RexEvent::Process {
                        block_id,
                        cwd,
                        foreground_name,
                    })
                }
                "program_status_changed" => Some(RexEvent::ProgramStatus { block_id }),
                _ => None,
            }
        }
        _ => None,
    }
}

/// RAII handle for the background `rex events` listener thread. Dropping the
/// handle signals shutdown and terminates the child `rex events` process.
pub(crate) struct RexEventWatcher {
    stop: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
}

impl Drop for RexEventWatcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Ok(mut guard) = self.child.lock()
            && let Some(mut child) = guard.take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl RexEventWatcher {
    /// Start listening to the current Rex session's events when `$REX_BLOCK`
    /// is set to a valid Rex block ID. Returns `None` outside Rex.
    pub(crate) fn spawn(action_tx: UnboundedSender<Action>) -> Option<Self> {
        let own_block_id = std::env::var("REX_BLOCK").ok().filter(|id| valid_id(id))?;
        let stop = Arc::new(AtomicBool::new(false));
        let child: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));

        let thread_stop = Arc::clone(&stop);
        let thread_child = Arc::clone(&child);
        std::thread::Builder::new()
            .name("rex-events".into())
            .spawn(move || run_event_loop(own_block_id, action_tx, thread_stop, thread_child))
            .ok()?;

        Some(Self { stop, child })
    }
}

fn sleep_interruptible(
    duration: Duration,
    stop: &AtomicBool,
    tx: &UnboundedSender<Action>,
) -> bool {
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline {
        if stop.load(Ordering::SeqCst) || tx.is_closed() {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    !stop.load(Ordering::SeqCst) && !tx.is_closed()
}

fn run_event_loop(
    own_block_id: String,
    action_tx: UnboundedSender<Action>,
    stop: Arc<AtomicBool>,
    child_slot: Arc<Mutex<Option<Child>>>,
) {
    let mut backoff = Duration::from_secs(2);
    let mut last_sent_focus: Option<Option<String>> = None;
    let mut last_status_refresh: Option<Instant> = None;

    while !stop.load(Ordering::SeqCst) && !action_tx.is_closed() {
        let Ok(status) = server_status() else {
            if !sleep_interruptible(backoff, &stop, &action_tx) {
                break;
            }
            backoff = (backoff * 2).min(Duration::from_secs(15));
            continue;
        };

        let mut cmd = Command::new("rex");
        cmd.env_remove("REX_BLOCK")
            .args(["--autostart=false", "events", "-s", &own_block_id, "--json"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        let mut spawned = match cmd.spawn() {
            Ok(child) => child,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => break,
            Err(_) => {
                if !sleep_interruptible(backoff, &stop, &action_tx) {
                    break;
                }
                backoff = (backoff * 2).min(Duration::from_secs(15));
                continue;
            }
        };

        let Some(stdout) = spawned.stdout.take() else {
            let _ = spawned.kill();
            let _ = spawned.wait();
            break;
        };

        {
            let Ok(mut guard) = child_slot.lock() else {
                let _ = spawned.kill();
                let _ = spawned.wait();
                break;
            };
            if stop.load(Ordering::SeqCst) {
                let _ = spawned.kill();
                let _ = spawned.wait();
                break;
            }
            *guard = Some(spawned);
        }

        // Reset backoff once connected and streaming.
        backoff = Duration::from_secs(2);

        let reader = BufReader::new(stdout);
        for line in reader.lines() {
            if stop.load(Ordering::SeqCst) || action_tx.is_closed() {
                break;
            }
            let Ok(line) = line else {
                break;
            };
            let Some(event) = parse_rex_event_line(&line) else {
                continue;
            };
            match event {
                RexEvent::View { session_id } => {
                    if let Some(focused) = probe_focused_block_for_session_with_host(
                        &session_id,
                        &status.host_id,
                        Some(&own_block_id),
                    ) && last_sent_focus.as_ref() != Some(&focused)
                    {
                        last_sent_focus = Some(focused.clone());
                        if action_tx
                            .send(Action::Tasks(TasksAction::RexFocusChanged(focused)))
                            .is_err()
                        {
                            break;
                        }
                    }
                }
                RexEvent::Process {
                    block_id,
                    cwd,
                    foreground_name,
                } => {
                    if block_id == own_block_id {
                        continue;
                    }
                    let cwd = cwd.map(|p| p.canonicalize().unwrap_or(p));
                    if action_tx
                        .send(Action::Tasks(TasksAction::RexPaneProcessChanged {
                            block_id,
                            cwd,
                            foreground_name,
                        }))
                        .is_err()
                    {
                        break;
                    }
                }
                RexEvent::ProgramStatus { block_id } => {
                    if block_id == own_block_id {
                        continue;
                    }
                    let now = Instant::now();
                    if last_status_refresh.is_some_and(|prev| {
                        now.saturating_duration_since(prev) < STATUS_REFRESH_THROTTLE
                    }) {
                        continue;
                    }
                    last_status_refresh = Some(now);
                    if action_tx
                        .send(Action::Tasks(TasksAction::RexRefreshRequested))
                        .is_err()
                    {
                        break;
                    }
                }
            }
        }

        if let Ok(mut guard) = child_slot.lock()
            && let Some(mut child) = guard.take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }

        if !sleep_interruptible(backoff, &stop, &action_tx) {
            break;
        }
        backoff = (backoff * 2).min(Duration::from_secs(15));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
