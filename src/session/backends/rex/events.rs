//! Real-time Rex session event stream (`rex --autostart=false events -s <block> --json`).
//!
//! Subscribes to the current Rex session's server events on a background
//! thread so pane focus changes (`session_view_changed`), `cd` / foreground
//! process transitions (`process_changed`), and OSC 7501 status updates
//! (`program_status_changed`) update GitPane in milliseconds instead of waiting
//! for the periodic `PollLocal` timer.

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use serde::Deserialize;
use tokio::sync::mpsc::UnboundedSender;

use crate::action::{Action, TasksAction};

use super::parse::{RawProcessEntry, extract_process_fields, valid_id};
use super::{probe_focused_block_for_session_with_host, server_status};

const STATUS_REFRESH_THROTTLE: Duration = Duration::from_millis(300);
const TRANSIENT_CWD_HOLD: Duration = Duration::from_millis(250);
const VIEW_COALESCE: Duration = Duration::from_millis(15);
const INITIAL_BACKOFF: Duration = Duration::from_secs(2);
const MAX_BACKOFF: Duration = Duration::from_secs(15);
const MIN_HEALTHY_STREAM: Duration = Duration::from_secs(5);
const MAX_INSTANT_FAILURES: usize = 5;
const MAX_TRACKED_PROCS: usize = 256;
const POLL_SLICE: Duration = Duration::from_millis(100);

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
        /// True when the cwd comes from an interactive shell or matches the
        /// root child process; false for transient foreground commands such as
        /// `git -C ../other status`.
        cwd_stable: bool,
    },
    /// A terminal block reported an updated OSC 7501 program status.
    ProgramStatus { block_id: String },
}

fn is_shell_process_name(name: &str) -> bool {
    let base = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(name)
        .trim_start_matches('-');
    matches!(
        base.to_ascii_lowercase().as_str(),
        "sh" | "bash"
            | "zsh"
            | "fish"
            | "nu"
            | "nushell"
            | "dash"
            | "ksh"
            | "tcsh"
            | "csh"
            | "ash"
            | "pwsh"
            | "powershell"
    )
}

/// Parse one newline-delimited JSON event from `rex events --json`.
///
/// Ignores unrelated/noisy events (`client_connected`, `client_disconnected`,
/// `title_changed`, `bell`, `ports_changed`, etc.) so internal CLI probes never
/// create a feedback loop.
pub(crate) fn parse_rex_event_line(line: &str) -> Option<RexEvent> {
    #[derive(Deserialize)]
    struct ProcessChangedPayload {
        #[serde(default)]
        foreground: Option<RawProcessEntry>,
        #[serde(default)]
        child: Option<RawProcessEntry>,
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
                    let (cwd, foreground_name) =
                        extract_process_fields(proc_ev.foreground.as_ref(), proc_ev.child.as_ref());
                    let fg_cwd = proc_ev
                        .foreground
                        .as_ref()
                        .and_then(|p| p.cwd.as_deref())
                        .filter(|s| !s.is_empty());
                    let child_cwd = proc_ev
                        .child
                        .as_ref()
                        .and_then(|p| p.cwd.as_deref())
                        .filter(|s| !s.is_empty());
                    let fg_is_shell = proc_ev
                        .foreground
                        .as_ref()
                        .and_then(|p| p.name.as_deref())
                        .is_some_and(is_shell_process_name);
                    let cwd_stable =
                        cwd.is_none() || fg_cwd.is_none() || fg_is_shell || fg_cwd == child_cwd;
                    Some(RexEvent::Process {
                        block_id,
                        cwd,
                        foreground_name,
                        cwd_stable,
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
    paused: Arc<AtomicBool>,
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
    pub(crate) fn connected(&self) -> bool {
        self.child.lock().is_ok_and(|child| child.is_some())
    }

    /// Start listening to the current Rex session's events when `$REX_BLOCK`
    /// is set to a valid Rex block ID. Returns `None` outside Rex.
    pub(crate) fn spawn(action_tx: UnboundedSender<Action>) -> Option<Self> {
        let own_block_id = std::env::var("REX_BLOCK").ok().filter(|id| valid_id(id))?;
        Self::start(action_tx, own_block_id, true)
    }

    pub(crate) fn for_editor(action_tx: UnboundedSender<Action>, block: &str) -> Option<Self> {
        valid_id(block).then(|| Self::start(action_tx, block.to_owned(), false))?
    }

    fn start(action_tx: UnboundedSender<Action>, target: String, inside: bool) -> Option<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let paused = Arc::new(AtomicBool::new(false));
        let child: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));

        let thread_stop = Arc::clone(&stop);
        let thread_paused = Arc::clone(&paused);
        let thread_child = Arc::clone(&child);
        std::thread::Builder::new()
            .name("rex-events".into())
            .spawn(move || {
                run_event_loop(
                    target.clone(),
                    EventLoopHandles {
                        own_block_id: if inside { target } else { String::new() },
                        action_tx,
                        stop: thread_stop,
                        paused: thread_paused,
                        child_slot: thread_child,
                    },
                );
            })
            .ok()?;

        Some(Self {
            stop,
            paused,
            child,
        })
    }

    /// Pause or resume probing and action emission (used during `DeepSleep`).
    pub(crate) fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::SeqCst);
    }
}

#[derive(Clone, Copy)]
struct EventLoopConfig {
    status_refresh_throttle: Duration,
    transient_cwd_hold: Duration,
    view_coalesce: Duration,
    initial_backoff: Duration,
    max_backoff: Duration,
    min_healthy_stream: Duration,
    max_instant_failures: usize,
    poll_slice: Duration,
}

impl Default for EventLoopConfig {
    fn default() -> Self {
        Self {
            status_refresh_throttle: STATUS_REFRESH_THROTTLE,
            transient_cwd_hold: TRANSIENT_CWD_HOLD,
            view_coalesce: VIEW_COALESCE,
            initial_backoff: INITIAL_BACKOFF,
            max_backoff: MAX_BACKOFF,
            min_healthy_stream: MIN_HEALTHY_STREAM,
            max_instant_failures: MAX_INSTANT_FAILURES,
            poll_slice: POLL_SLICE,
        }
    }
}

enum SpawnOutcome {
    Started { host_id: String, child: Child },
    Retry,
    Fatal,
}

struct PendingTransientCwd {
    deadline: Instant,
    cwd: PathBuf,
    foreground_name: Option<String>,
}

struct CoordinatorState {
    last_proc: HashMap<String, (Option<PathBuf>, Option<String>)>,
    pending_cwds: HashMap<String, PendingTransientCwd>,
    last_status_refresh: Option<Instant>,
    pending_status_refresh: bool,
    was_paused: bool,
}

impl CoordinatorState {
    fn new() -> Self {
        Self {
            last_proc: HashMap::new(),
            pending_cwds: HashMap::new(),
            last_status_refresh: None,
            pending_status_refresh: false,
            was_paused: false,
        }
    }

    fn reset_for_pause(&mut self) {
        self.last_proc.clear();
        self.pending_cwds.clear();
        self.pending_status_refresh = false;
    }

    fn next_timeout(&self, now: Instant, cfg: EventLoopConfig) -> Duration {
        let mut wait = cfg.poll_slice;
        for pending in self.pending_cwds.values() {
            wait = wait.min(pending.deadline.saturating_duration_since(now));
        }
        if self.pending_status_refresh
            && let Some(last) = self.last_status_refresh
        {
            let target = last + cfg.status_refresh_throttle;
            wait = wait.min(target.saturating_duration_since(now));
        }
        wait
    }

    fn flush_timers(
        &mut self,
        now: Instant,
        cfg: EventLoopConfig,
        action_tx: &UnboundedSender<Action>,
    ) -> bool {
        let ready_blocks: Vec<String> = self
            .pending_cwds
            .iter()
            .filter(|(_, p)| now >= p.deadline)
            .map(|(k, _)| k.clone())
            .collect();
        for block_id in ready_blocks {
            if let Some(pending) = self.pending_cwds.remove(&block_id) {
                let entry = (Some(pending.cwd.clone()), pending.foreground_name.clone());
                if self.last_proc.get(&block_id) != Some(&entry) {
                    if self.last_proc.len() >= MAX_TRACKED_PROCS {
                        self.last_proc.clear();
                    }
                    self.last_proc.insert(block_id.clone(), entry);
                    if action_tx
                        .send(Action::Tasks(TasksAction::RexPaneProcessChanged {
                            block_id,
                            cwd: Some(pending.cwd),
                            foreground_name: pending.foreground_name,
                        }))
                        .is_err()
                    {
                        return false;
                    }
                }
            }
        }
        if self.pending_status_refresh
            && self.last_status_refresh.is_none_or(|prev| {
                now.saturating_duration_since(prev) >= cfg.status_refresh_throttle
            })
        {
            self.pending_status_refresh = false;
            self.last_status_refresh = Some(now);
            if action_tx
                .send(Action::Tasks(TasksAction::RexRefreshRequested))
                .is_err()
            {
                return false;
            }
        }
        true
    }
}

fn sleep_interruptible(
    duration: Duration,
    poll_slice: Duration,
    stop: &AtomicBool,
    tx: &UnboundedSender<Action>,
) -> bool {
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline {
        if stop.load(Ordering::SeqCst) || tx.is_closed() {
            return false;
        }
        let step = poll_slice.min(deadline.saturating_duration_since(Instant::now()));
        if !step.is_zero() {
            std::thread::sleep(step);
        }
    }
    !stop.load(Ordering::SeqCst) && !tx.is_closed()
}

struct EventLoopHandles {
    own_block_id: String,
    action_tx: UnboundedSender<Action>,
    stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    child_slot: Arc<Mutex<Option<Child>>>,
}

fn run_event_loop(target: String, handles: EventLoopHandles) {
    let spawn_block_id = target.clone();
    let spawn_stream = move || -> SpawnOutcome {
        let Ok(status) = server_status() else {
            return SpawnOutcome::Retry;
        };
        let mut cmd = Command::new("rex");
        cmd.env_remove("REX_BLOCK")
            .args([
                "--autostart=false",
                "events",
                "-s",
                &spawn_block_id,
                "--json",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        match cmd.spawn() {
            Ok(child) => SpawnOutcome::Started {
                host_id: status.host_id,
                child,
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => SpawnOutcome::Fatal,
            Err(_) => SpawnOutcome::Retry,
        }
    };
    let probe_block_id = target;
    let probe_focus = move |session_id: &str, host_id: &str| {
        probe_focused_block_for_session_with_host(session_id, host_id, Some(&probe_block_id))
    };

    run_event_loop_with(
        handles,
        EventLoopConfig::default(),
        spawn_stream,
        probe_focus,
    );
}

fn run_event_loop_with<FSpawn, FProbe>(
    handles: EventLoopHandles,
    cfg: EventLoopConfig,
    mut spawn_stream: FSpawn,
    mut probe_focus: FProbe,
) where
    FSpawn: FnMut() -> SpawnOutcome,
    FProbe: FnMut(&str, &str) -> Option<Option<String>>,
{
    let EventLoopHandles {
        own_block_id,
        action_tx,
        stop,
        paused,
        child_slot,
    } = handles;
    let mut backoff = cfg.initial_backoff;
    let mut consecutive_instant_failures: usize = 0;
    let mut state = CoordinatorState::new();

    while !stop.load(Ordering::SeqCst) && !action_tx.is_closed() {
        let (host_id, mut spawned) = match spawn_stream() {
            SpawnOutcome::Started { host_id, child } => (host_id, child),
            SpawnOutcome::Fatal => break,
            SpawnOutcome::Retry => {
                if !sleep_interruptible(backoff, cfg.poll_slice, &stop, &action_tx) {
                    break;
                }
                backoff = (backoff * 2).min(cfg.max_backoff);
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

        // Dedicated reader decodes lines lossily so non-UTF-8 bytes never drop
        // the stream and so the coordinator can coalesce bursts via try_recv().
        let (ev_tx, ev_rx) = mpsc::channel::<RexEvent>();
        let reader_stop = Arc::clone(&stop);
        let reader_handle = std::thread::Builder::new()
            .name("rex-events-reader".into())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                let mut buf = Vec::new();
                while !reader_stop.load(Ordering::SeqCst) {
                    buf.clear();
                    match reader.read_until(b'\n', &mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            let line = String::from_utf8_lossy(&buf);
                            if let Some(event) = parse_rex_event_line(&line)
                                && ev_tx.send(event).is_err()
                            {
                                break;
                            }
                        }
                    }
                }
            })
            .ok();

        let stream_started = Instant::now();
        let mut saw_event = false;
        let mut batch: Vec<RexEvent> = Vec::new();

        while !stop.load(Ordering::SeqCst) && !action_tx.is_closed() {
            let is_paused = paused.load(Ordering::SeqCst);
            if is_paused && !state.was_paused {
                state.reset_for_pause();
            }
            state.was_paused = is_paused;

            let now = Instant::now();
            if !is_paused && !state.flush_timers(now, cfg, &action_tx) {
                break;
            }

            let timeout = if is_paused {
                cfg.poll_slice
            } else {
                state.next_timeout(Instant::now(), cfg)
            };

            batch.clear();
            match ev_rx.recv_timeout(timeout) {
                Ok(first) => {
                    batch.push(first);
                    while let Ok(more) = ev_rx.try_recv() {
                        batch.push(more);
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }

            saw_event = true;
            backoff = cfg.initial_backoff;
            consecutive_instant_failures = 0;

            if paused.load(Ordering::SeqCst) {
                continue;
            }

            // Coalesce View bursts in this drained batch into a single focus probe.
            let mut pending_view_session: Option<String> = None;
            let mut channel_closed = false;

            for event in batch.drain(..) {
                match event {
                    RexEvent::View { session_id } => {
                        pending_view_session = Some(session_id);
                    }
                    RexEvent::Process {
                        block_id,
                        cwd,
                        foreground_name,
                        cwd_stable,
                    } => {
                        if !state.handle_process(
                            &own_block_id,
                            ProcessUpdate {
                                block_id,
                                cwd,
                                foreground_name,
                                cwd_stable,
                            },
                            cfg,
                            &action_tx,
                        ) {
                            channel_closed = true;
                            break;
                        }
                    }
                    RexEvent::ProgramStatus { block_id } => {
                        if !state.handle_program_status(&own_block_id, &block_id, cfg, &action_tx) {
                            channel_closed = true;
                            break;
                        }
                    }
                }
            }

            if channel_closed {
                break;
            }

            if let Some(mut session_id) = pending_view_session {
                // Brief coalesce window so bursts of `session_view_changed`
                // (e.g. pane resize drags) collapse into one `session inspect`.
                let coalesce_deadline = Instant::now() + cfg.view_coalesce;
                while let Some(rem) = coalesce_deadline.checked_duration_since(Instant::now()) {
                    if rem.is_zero() {
                        break;
                    }
                    match ev_rx.recv_timeout(rem) {
                        Ok(RexEvent::View { session_id: newer }) => {
                            session_id = newer;
                        }
                        Ok(RexEvent::Process {
                            block_id,
                            cwd,
                            foreground_name,
                            cwd_stable,
                        }) => {
                            if !state.handle_process(
                                &own_block_id,
                                ProcessUpdate {
                                    block_id,
                                    cwd,
                                    foreground_name,
                                    cwd_stable,
                                },
                                cfg,
                                &action_tx,
                            ) {
                                channel_closed = true;
                                break;
                            }
                        }
                        Ok(RexEvent::ProgramStatus { block_id }) => {
                            if !state.handle_program_status(
                                &own_block_id,
                                &block_id,
                                cfg,
                                &action_tx,
                            ) {
                                channel_closed = true;
                                break;
                            }
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => break,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
                if channel_closed || paused.load(Ordering::SeqCst) {
                    if channel_closed {
                        break;
                    }
                    continue;
                }
                if let Some(focused) = probe_focus(&session_id, &host_id)
                    && action_tx
                        .send(Action::Tasks(TasksAction::RexFocusChanged(focused)))
                        .is_err()
                {
                    break;
                }
            }
        }

        let mut exit_success = false;
        if let Ok(mut guard) = child_slot.lock()
            && let Some(mut child) = guard.take()
        {
            if stop.load(Ordering::SeqCst) || action_tx.is_closed() {
                let _ = child.kill();
                let _ = child.wait();
            } else {
                match child.try_wait() {
                    Ok(Some(status)) => exit_success = status.success(),
                    _ => {
                        let _ = child.kill();
                        if let Ok(status) = child.wait() {
                            exit_success = status.success();
                        }
                    }
                }
            }
        }
        if let Some(handle) = reader_handle {
            let _ = handle.join();
        }

        if stop.load(Ordering::SeqCst) || action_tx.is_closed() {
            break;
        }

        let healthy = saw_event || stream_started.elapsed() >= cfg.min_healthy_stream;
        if healthy {
            backoff = cfg.initial_backoff;
            consecutive_instant_failures = 0;
        } else {
            if !exit_success {
                consecutive_instant_failures += 1;
                if consecutive_instant_failures >= cfg.max_instant_failures {
                    break;
                }
            }
            if !sleep_interruptible(backoff, cfg.poll_slice, &stop, &action_tx) {
                break;
            }
            backoff = (backoff * 2).min(cfg.max_backoff);
            continue;
        }

        if !sleep_interruptible(backoff, cfg.poll_slice, &stop, &action_tx) {
            break;
        }
        backoff = (backoff * 2).min(cfg.max_backoff);
    }
}

struct ProcessUpdate {
    block_id: String,
    cwd: Option<PathBuf>,
    foreground_name: Option<String>,
    cwd_stable: bool,
}

impl CoordinatorState {
    fn handle_program_status(
        &mut self,
        own_block_id: &str,
        block_id: &str,
        cfg: EventLoopConfig,
        action_tx: &UnboundedSender<Action>,
    ) -> bool {
        if block_id == own_block_id {
            return true;
        }
        let now = Instant::now();
        if self
            .last_status_refresh
            .is_some_and(|prev| now.saturating_duration_since(prev) < cfg.status_refresh_throttle)
        {
            self.pending_status_refresh = true;
            return true;
        }
        self.pending_status_refresh = false;
        self.last_status_refresh = Some(now);
        action_tx
            .send(Action::Tasks(TasksAction::RexRefreshRequested))
            .is_ok()
    }

    fn handle_process(
        &mut self,
        own_block_id: &str,
        update: ProcessUpdate,
        cfg: EventLoopConfig,
        action_tx: &UnboundedSender<Action>,
    ) -> bool {
        let ProcessUpdate {
            block_id,
            cwd,
            foreground_name,
            cwd_stable,
        } = update;
        if block_id == own_block_id || (cwd.is_none() && foreground_name.is_none()) {
            return true;
        }
        let cwd = cwd.map(|p| p.canonicalize().unwrap_or(p));
        let prev = self.last_proc.get(&block_id).cloned();
        let prev_cwd = prev.as_ref().and_then(|(c, _)| c.as_ref());
        let prev_fg = prev.as_ref().and_then(|(_, f)| f.as_ref());

        if !cwd_stable
            && let Some(new_cwd) = cwd.as_ref()
            && prev_cwd != Some(new_cwd)
        {
            // Hold transient non-shell foreground cwd changes (e.g. `git -C ../other`)
            // briefly so short-lived subprocesses do not make GitPane jump repos.
            self.pending_cwds.insert(
                block_id.clone(),
                PendingTransientCwd {
                    deadline: Instant::now() + cfg.transient_cwd_hold,
                    cwd: new_cwd.clone(),
                    foreground_name: foreground_name.clone(),
                },
            );
            if foreground_name.is_some() && prev_fg != foreground_name.as_ref() {
                let next_entry = (prev_cwd.cloned(), foreground_name.clone());
                if self.last_proc.len() >= MAX_TRACKED_PROCS {
                    self.last_proc.clear();
                }
                self.last_proc.insert(block_id.clone(), next_entry);
                return action_tx
                    .send(Action::Tasks(TasksAction::RexPaneProcessChanged {
                        block_id,
                        cwd: None,
                        foreground_name,
                    }))
                    .is_ok();
            }
            return true;
        }

        self.pending_cwds.remove(&block_id);
        let next_entry = (cwd.clone(), foreground_name.clone());
        if prev.as_ref() == Some(&next_entry) {
            return true;
        }
        if self.last_proc.len() >= MAX_TRACKED_PROCS {
            self.last_proc.clear();
        }
        self.last_proc.insert(block_id.clone(), next_entry);
        action_tx
            .send(Action::Tasks(TasksAction::RexPaneProcessChanged {
                block_id,
                cwd,
                foreground_name,
            }))
            .is_ok()
    }
}

#[cfg(test)]
#[path = "events_tests.rs"]
mod tests;
