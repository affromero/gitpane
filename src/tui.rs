use color_eyre::Result;
use crossterm::{
    cursor,
    event::{
        DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
        EnableFocusChange, EnableMouseCapture, Event as CrosstermEvent, EventStream, KeyEventKind,
    },
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use futures_util::StreamExt;
use ratatui::backend::CrosstermBackend;
use std::io::{self, Stdout, stdout};
use std::time::Duration;
use tokio::{
    sync::mpsc::{self, UnboundedReceiver, UnboundedSender},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

use crate::event::Event;
use crate::session::visibility::{self, PowerState};

pub(crate) type Terminal = ratatui::Terminal<CrosstermBackend<Stdout>>;

/// How often the tmux visibility probe runs. Short enough that switching to a
/// sleeping pane wakes it within a beat; one probe is a single ~ms tmux
/// socket roundtrip, so this costs nothing next to a status poll.
const VISIBILITY_PROBE_INTERVAL: Duration = Duration::from_secs(3);

/// Tick rate while dozing. The app's run loop only drains finished background
/// work (status results, fetch completions) when an event arrives, so a
/// visible-but-idle pane needs a slow heartbeat or watcher-triggered results
/// would sit unrendered until the next keypress. One wakeup per second is
/// noise power-wise; deep sleep has no tick at all.
const DOZE_TICK_INTERVAL: Duration = Duration::from_secs(1);

pub(crate) struct Tui {
    pub terminal: Terminal,
    pub event_tx: UnboundedSender<Event>,
    pub event_rx: UnboundedReceiver<Event>,
    task: Option<JoinHandle<()>>,
    #[cfg(unix)]
    signal_task: Option<JoinHandle<()>>,
    cancellation_token: CancellationToken,
    tick_rate: Duration,
    poll_local_interval: Duration,
    poll_fetch_interval: Duration,
    /// Gate periodic work on tmux pane visibility/idleness (see
    /// [`visibility`]); outside tmux, on input idleness alone — idle drops
    /// to [`PowerState::DeepSleep`], pausing watcher refreshes too.
    sleep_when_hidden: bool,
    /// Input-idle time before a visible pane stops polling.
    doze_after: Duration,
    mouse: bool,
    mux: crate::session::env::Multiplexer,
    emit_osc7501: bool,
}

impl Tui {
    pub fn new() -> Result<Self> {
        let backend = CrosstermBackend::new(stdout());
        let terminal = ratatui::Terminal::new(backend)?;
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        Ok(Self {
            terminal,
            event_tx,
            event_rx,
            task: None,
            #[cfg(unix)]
            signal_task: None,
            cancellation_token: CancellationToken::new(),
            tick_rate: Duration::from_millis(250),
            poll_local_interval: Duration::from_secs(5),
            poll_fetch_interval: Duration::from_secs(60),
            sleep_when_hidden: true,
            doze_after: Duration::from_secs(120),
            mouse: false,
            mux: crate::session::env::Multiplexer::None,
            emit_osc7501: false,
        })
    }

    pub fn mux(mut self, mux: crate::session::env::Multiplexer) -> Self {
        self.mux = mux;
        self
    }

    pub fn emit_osc7501(mut self, enabled: bool) -> Self {
        self.emit_osc7501 = enabled;
        self
    }

    pub fn mouse(mut self, mouse: bool) -> Self {
        self.mouse = mouse;
        self
    }

    pub fn poll_local_interval(mut self, interval: Duration) -> Self {
        self.poll_local_interval = interval;
        self
    }

    pub fn poll_fetch_interval(mut self, interval: Duration) -> Self {
        self.poll_fetch_interval = interval;
        self
    }

    pub fn sleep_when_hidden(mut self, enabled: bool) -> Self {
        self.sleep_when_hidden = enabled;
        self
    }

    pub fn doze_after(mut self, idle: Duration) -> Self {
        self.doze_after = idle;
        self
    }

    pub fn enter(&mut self) -> Result<()> {
        #[cfg(unix)]
        self.listen_for_termination()?;
        // Fresh token so `enter()` after `exit()` (inline-command suspend)
        // restarts a live event loop rather than one that sees the previous
        // `exit()`'s cancellation and stops immediately.
        self.cancellation_token = CancellationToken::new();
        let mouse = self.mouse;
        enable_raw_mode()?;
        let setup = (|| -> io::Result<()> {
            crossterm::execute!(
                io::stdout(),
                EnterAlternateScreen,
                EnableBracketedPaste,
                EnableFocusChange,
            )?;
            if mouse {
                crossterm::execute!(io::stdout(), EnableMouseCapture)?;
            }
            Ok(())
        })();
        if let Err(e) = setup {
            // A later step failed after raw mode was enabled — roll back so we
            // don't strand the terminal in raw mode / the alternate screen.
            let _ = crossterm::execute!(
                io::stdout(),
                LeaveAlternateScreen,
                DisableBracketedPaste,
                DisableFocusChange,
                cursor::Show,
            );
            let _ = disable_raw_mode();
            return Err(e.into());
        }

        self.install_panic_hook();
        self.start_event_loop();
        Ok(())
    }

    pub fn exit(&mut self) -> Result<()> {
        self.cancellation_token.cancel();
        if let Some(task) = self.task.take() {
            task.abort();
        }
        // Clear any emitted OSC 7501 badge before leaving the terminal.
        crate::session::backends::osc7501::emit(
            self.emit_osc7501,
            crate::session::backends::AgentState::Idle,
            None,
        );
        // Best-effort teardown: attempt every step even if an earlier one fails,
        // so the terminal is restored as fully as possible (important for the
        // inline-suspend path, which re-enters afterward). Return the first error.
        let mut first_err: Option<std::io::Error> = None;
        if crossterm::terminal::is_raw_mode_enabled().unwrap_or(false) {
            if self.mouse
                && let Err(e) = crossterm::execute!(io::stdout(), DisableMouseCapture)
            {
                first_err.get_or_insert(e);
            }
            if let Err(e) = crossterm::execute!(
                io::stdout(),
                LeaveAlternateScreen,
                DisableBracketedPaste,
                DisableFocusChange,
                cursor::Show,
            ) {
                first_err.get_or_insert(e);
            }
            if let Err(e) = disable_raw_mode() {
                first_err.get_or_insert(e);
            }
        }
        match first_err {
            Some(e) => Err(e.into()),
            None => Ok(()),
        }
    }

    /// Forward termination from a Tokio task so the app can restore the terminal.
    /// Keep listening while an inline command has temporarily suspended the TUI.
    #[cfg(unix)]
    fn listen_for_termination(&mut self) -> io::Result<()> {
        use tokio::signal::unix::{SignalKind, signal};

        if self.signal_task.is_some() {
            return Ok(());
        }
        let mut terminate = signal(SignalKind::terminate())?;
        let mut interrupt = signal(SignalKind::interrupt())?;
        let mut hangup = signal(SignalKind::hangup())?;
        let event_tx = self.event_tx.clone();
        self.signal_task = Some(tokio::spawn(async move {
            tokio::select! {
                _ = terminate.recv() => {}
                _ = interrupt.recv() => {}
                _ = hangup.recv() => {}
            }
            let _ = event_tx.send(Event::Terminate);
        }));
        Ok(())
    }

    fn install_panic_hook(&self) {
        // Install exactly once per process: `enter()` runs on every inline
        // suspend/resume, and re-wrapping the hook each time would nest them
        // unboundedly.
        static HOOK: std::sync::Once = std::sync::Once::new();
        HOOK.call_once(|| {
            let original_hook = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |panic_info| {
                let _ = disable_raw_mode();
                let _ = crossterm::execute!(
                    io::stdout(),
                    LeaveAlternateScreen,
                    DisableBracketedPaste,
                    DisableFocusChange,
                    DisableMouseCapture,
                    cursor::Show,
                );
                original_hook(panic_info);
            }));
        });
    }

    /// Render-on-demand event loop: renders after input and background events.
    /// Ticks are kept for lightweight housekeeping only.
    ///
    /// When `sleep_when_hidden` is on, a background probe drives the power
    /// state: under tmux it tracks whether this pane is visible and the
    /// session recently touched; outside tmux an input-idle probe watches key
    /// and mouse events instead, and escalates its idle verdict straight to
    /// [`PowerState::DeepSleep`] (Doze is never emitted without visibility
    /// information).
    /// [`PowerState::Doze`] disables local/fetch polling but keeps a slow
    /// [`DOZE_TICK_INTERVAL`] heartbeat so watcher-triggered results still
    /// render; [`PowerState::DeepSleep`] disables every timer, so a hidden
    /// instance schedules no timer wakeups at all. On wake, `Skip` makes
    /// tick/local fire exactly once immediately (instant refresh); the fetch
    /// timer is instead `reset()` so waking never triggers a surprise fetch
    /// of every repo.
    fn start_event_loop(&mut self) {
        let tick_rate = self.tick_rate;
        let poll_local = self.poll_local_interval;
        let poll_fetch = self.poll_fetch_interval;
        let doze_after = self.doze_after;
        let mux = self.mux;
        let sleep_when_hidden = self.sleep_when_hidden;
        let probe_pane = (sleep_when_hidden && mux == crate::session::env::Multiplexer::Tmux)
            .then(|| std::env::var("TMUX_PANE").ok())
            .flatten();
        // Outside tmux (Rex, Herdr desktop, plain terminals) local input
        // events drive activity / doze clocks. Each key / meaningful mouse
        // event wakes the instance immediately.
        let (input_tx, input_rx) = if probe_pane.is_none() && sleep_when_hidden {
            let (tx, rx) = mpsc::unbounded_channel();
            (Some(tx), Some(rx))
        } else {
            (None, None)
        };
        let event_tx = self.event_tx.clone();
        let token = self.cancellation_token.clone();

        self.task = Some(tokio::spawn(async move {
            let mut reader = EventStream::new();
            let mut tick_interval = tokio::time::interval(tick_rate);
            let mut local_timer = tokio::time::interval(poll_local);
            let mut fetch_timer = tokio::time::interval(poll_fetch);
            // Skip, not the default Burst: a re-enabled timer fires once
            // immediately instead of replaying every tick it slept through.
            tick_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            local_timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            fetch_timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

            let mut power_rx =
                spawn_visibility_probe(mux, probe_pane, input_rx, doze_after, token.clone());
            let mut power = PowerState::Awake;
            let mut reset_fetch = false;
            let mut retune_tick: Option<Duration> = None;

            let _ = event_tx.send(Event::Init);

            loop {
                if reset_fetch {
                    fetch_timer.reset();
                    reset_fetch = false;
                }
                if let Some(rate) = retune_tick.take() {
                    tick_interval = tokio::time::interval(rate);
                    tick_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                }
                let awake = power == PowerState::Awake;
                // Doze keeps a slow tick so background results still render.
                let ticking = power != PowerState::DeepSleep;
                let tick_delay = tick_interval.tick();
                let local_delay = local_timer.tick();
                let fetch_delay = fetch_timer.tick();
                let crossterm_event = reader.next();

                tokio::select! {
                    _ = token.cancelled() => break,
                    Some(state) = power_rx.recv() => {
                        if state == PowerState::Awake && power != PowerState::Awake {
                            reset_fetch = true;
                        }
                        if state != power {
                            retune_tick = Some(if state == PowerState::Awake {
                                tick_rate
                            } else {
                                DOZE_TICK_INTERVAL
                            });
                        }
                        power = state;
                        let _ = event_tx.send(Event::Power(state));
                    }
                    _ = tick_delay, if ticking => {
                        let _ = event_tx.send(Event::Tick);
                    }
                    _ = local_delay, if awake => {
                        let _ = event_tx.send(Event::PollLocal);
                    }
                    _ = fetch_delay, if awake => {
                        let _ = event_tx.send(Event::PollFetch);
                    }
                    Some(Ok(event)) = crossterm_event => {
                        // Any deliberate user event counts as presence for
                        // the non-tmux idle probe (no-op when not wired);
                        // plain cursor moves and losing focus are excluded.
                        if let Some(tx) = &input_tx
                            && !matches!(
                                &event,
                                CrosstermEvent::FocusLost
                                    | CrosstermEvent::Mouse(crossterm::event::MouseEvent {
                                        kind: crossterm::event::MouseEventKind::Moved,
                                        ..
                                    })
                            )
                        {
                            let _ = tx.send(());
                        }
                        match event {
                            CrosstermEvent::Key(key) if key.kind == KeyEventKind::Press => {
                                let _ = event_tx.send(Event::Key(key));
                            }
                            CrosstermEvent::Mouse(mouse)
                                if mouse.kind != crossterm::event::MouseEventKind::Moved =>
                            {
                                let _ = event_tx.send(Event::Mouse(mouse));
                            }
                            CrosstermEvent::Paste(text) => {
                                let _ = event_tx.send(Event::Paste(text));
                            }
                            CrosstermEvent::Resize(w, h) => {
                                let _ = event_tx.send(Event::Resize(w, h));
                            }
                            CrosstermEvent::FocusGained => {
                                let _ = event_tx.send(Event::FocusGained);
                            }
                            CrosstermEvent::FocusLost => {
                                let _ = event_tx.send(Event::FocusLost);
                            }
                            _ => {}
                        }
                    }
                }
            }
        }));
    }
}

impl Drop for Tui {
    fn drop(&mut self) {
        let _ = self.exit();
        #[cfg(unix)]
        if let Some(task) = self.signal_task.take() {
            task.abort();
        }
    }
}

/// Send `state` when it differs from `*last`, updating `*last`. `false` when
/// the receiver is gone — the probe loop should break.
fn emit_if_changed(
    tx: &UnboundedSender<PowerState>,
    last: &mut Option<PowerState>,
    state: PowerState,
) -> bool {
    if *last == Some(state) {
        return true;
    }
    *last = Some(state);
    tx.send(state).is_ok()
}

/// Periodically probes tmux for this pane's visibility/idleness and emits
/// [`PowerState`] transitions. With no pane and no input channel (outside
/// tmux with the feature disabled) the sender is dropped immediately, so the
/// receiver never yields and the event loop stays permanently awake. The
/// probe subprocess runs on a blocking thread so a stalled tmux never delays
/// input handling.
///
/// Outside tmux, when `sleep_when_hidden` is enabled, `input_rx` is wired to
/// the event loop's input stream and [`spawn_input_idle_probe`] takes over:
/// every input resets the idle clock and wakes the instance immediately, and
/// after `doze_after` without input it drops straight to
/// [`PowerState::DeepSleep`] — without visibility information, idle is
/// treated as the user having left (see that fn's docs for why not `Doze`).
fn spawn_visibility_probe(
    mux: crate::session::env::Multiplexer,
    pane: Option<String>,
    input_rx: Option<UnboundedReceiver<()>>,
    doze_after: Duration,
    token: CancellationToken,
) -> UnboundedReceiver<PowerState> {
    let (tx, rx) = mpsc::unbounded_channel();
    let Some(pane) = pane else {
        let Some(input_rx) = input_rx else {
            return rx;
        };
        match mux {
            crate::session::env::Multiplexer::Rex => {
                if let Ok(block_id) = std::env::var("REX_BLOCK")
                    && !block_id.trim().is_empty()
                {
                    let cached_session = std::sync::Mutex::new(None);
                    spawn_backend_visibility_probe(
                        move || visibility::probe_rex_block(&cached_session, &block_id),
                        input_rx,
                        doze_after,
                        token,
                        tx,
                    );
                    return rx;
                }
            }
            crate::session::env::Multiplexer::HerdrApp => {
                if let Ok(terminal_id) = std::env::var("HC_TERMINAL_ID")
                    && !terminal_id.trim().is_empty()
                {
                    spawn_backend_visibility_probe(
                        move || visibility::probe_herdr_app(&terminal_id),
                        input_rx,
                        doze_after,
                        token,
                        tx,
                    );
                    return rx;
                }
            }
            _ => {}
        }
        spawn_input_idle_probe(input_rx, doze_after, token, tx);
        return rx;
    };
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(VISIBILITY_PROBE_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // `None` so the first probe always delivers: after an inline-suspend
        // re-entry the consumers' state may be stale, and only an
        // unconditional first report is guaranteed to resync them.
        let mut last: Option<PowerState> = None;
        loop {
            tokio::select! {
                _ = token.cancelled() => break,
                _ = interval.tick() => {}
            }
            let pane_arg = pane.clone();
            let output = tokio::task::spawn_blocking(move || visibility::probe(&pane_arg))
                .await
                .ok()
                .flatten();
            let now_epoch = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            // Fail open: any probe or parse hiccup keeps full behavior.
            let state = output
                .and_then(|o| visibility::parse_power_state(&o, now_epoch, doze_after))
                .unwrap_or(PowerState::Awake);
            if !emit_if_changed(&tx, &mut last, state) {
                break;
            }
        }
    });
    rx
}

/// Backend visibility + local input-idle probe (Rex and Herdr desktop):
/// combines periodic visibility queries (`Visible` / `Hidden`, failing open to
/// `Visible`) with local input activity so a visible side-by-side pane enters
/// `Doze` (watcher updates keep landing) while a hidden pane drops cleanly to
/// `DeepSleep`.
fn spawn_backend_visibility_probe<F>(
    probe_fn: F,
    mut input_rx: UnboundedReceiver<()>,
    doze_after: Duration,
    token: CancellationToken,
    tx: UnboundedSender<PowerState>,
) where
    F: Fn() -> Option<visibility::BackendVisibility> + Send + Sync + 'static,
{
    let probe_fn = std::sync::Arc::new(probe_fn);
    tokio::spawn(async move {
        let mut interval = tokio::time::interval_at(
            tokio::time::Instant::now() + VISIBILITY_PROBE_INTERVAL,
            VISIBILITY_PROBE_INTERVAL,
        );
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut last: Option<PowerState> = None;
        let mut visible = true;
        let mut idle_deadline = tokio::time::Instant::now() + doze_after;
        let mut idle = false;
        if !emit_if_changed(&tx, &mut last, PowerState::Awake) {
            return;
        }
        loop {
            tokio::select! {
                _ = token.cancelled() => break,
                maybe = input_rx.recv() => {
                    let Some(()) = maybe else { break };
                    // User interaction proves the pane is active right now;
                    // wake immediately instead of waiting for the next tick.
                    visible = true;
                    idle = false;
                    idle_deadline = tokio::time::Instant::now() + doze_after;
                    if !emit_if_changed(&tx, &mut last, PowerState::Awake) {
                        break;
                    }
                }
                _ = tokio::time::sleep_until(idle_deadline), if !idle => {
                    idle = true;
                    let next = if visible { PowerState::Doze } else { PowerState::DeepSleep };
                    if !emit_if_changed(&tx, &mut last, next) {
                        break;
                    }
                }
                _ = interval.tick() => {
                    let f = probe_fn.clone();
                    let probed = tokio::task::spawn_blocking(move || f()).await.ok().flatten();
                    visible = probed != Some(visibility::BackendVisibility::Hidden);
                    let next = if !visible {
                        PowerState::DeepSleep
                    } else if idle {
                        PowerState::Doze
                    } else {
                        PowerState::Awake
                    };
                    if !emit_if_changed(&tx, &mut last, next) {
                        break;
                    }
                }
            }
        }
    });
}

/// Non-tmux fallback probe: there is no tmux pane to ask about visibility, so
/// the [`PowerState`] is driven purely by input idleness. Every event on
/// `input_rx` (any deliberate key/mouse/paste/resize/focus action) marks the
/// user active and immediately wakes the instance; after `doze_after` without
/// any input the instance drops to [`PowerState::DeepSleep`] — everything
/// pauses, including watcher-driven refreshes, until the next input.
///
/// Outside tmux we cannot tell whether the pane is actually visible, so input
/// idleness is treated as "the user has left". Emitting `DeepSleep` (rather
/// than the tmux-style `Doze`, where the watcher keeps refreshing) is
/// deliberate: on large multi-repo workspaces the Doze semantics keep slow
/// status queries in-flight forever and dirty-replay re-queues them into a
/// self-sustaining refresh loop. DeepSleep gates the watcher too, breaking that
/// loop, and reuses upstream's existing wake-and-refresh semantics.
///
/// A single `sleep_until` deadline (reset on every input) wakes the task
/// exactly once when idleness is reached — no periodic polling and no timer
/// rebuild per input event.
fn spawn_input_idle_probe(
    mut input_rx: UnboundedReceiver<()>,
    doze_after: Duration,
    token: CancellationToken,
    tx: UnboundedSender<PowerState>,
) {
    tokio::spawn(async move {
        // Unconditional first report, mirroring the tmux probe's instant
        // first tick: after an inline-suspend re-entry the consumers' state
        // may be stale, and only an immediate report resyncs it.
        let mut last = None;
        if !emit_if_changed(&tx, &mut last, PowerState::Awake) {
            return;
        }
        // Idle clock starts at launch: a fresh instance polls normally, then
        // DeepSleeps once `doze_after` elapses without any input.
        let mut deadline = tokio::time::Instant::now() + doze_after;
        loop {
            tokio::select! {
                _ = token.cancelled() => break,
                maybe = input_rx.recv() => {
                    let Some(()) = maybe else { break };
                    // Any input marks the user active and wakes immediately.
                    deadline = tokio::time::Instant::now() + doze_after;
                    if !emit_if_changed(&tx, &mut last, PowerState::Awake) {
                        break;
                    }
                }
                // Disabled while asleep so the past deadline can't busy-loop.
                _ = tokio::time::sleep_until(deadline),
                    if last != Some(PowerState::DeepSleep) =>
                {
                    if !emit_if_changed(&tx, &mut last, PowerState::DeepSleep) {
                        break;
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The input-idle probe reports `Awake` immediately on spawn (resyncing
    /// stale consumers after an inline-suspend re-entry), drops to
    /// `DeepSleep` once `doze_after` elapses without input (outside tmux
    /// there is no visibility signal, so idle == user left; `Doze` is never
    /// emitted), and wakes back to `Awake` on the next input. Paused time
    /// makes the timing deterministic — no real waiting, no CI flake.
    #[tokio::test(start_paused = true)]
    async fn input_idle_probe_deep_sleeps_and_wakes_on_input() {
        let (input_tx, input_rx) = mpsc::unbounded_channel();
        let (state_tx, mut state_rx) = mpsc::unbounded_channel();
        let token = CancellationToken::new();

        let started = tokio::time::Instant::now();
        spawn_input_idle_probe(
            input_rx,
            Duration::from_millis(100),
            token.clone(),
            state_tx,
        );

        // Unconditional first report lands before any deadline elapses.
        assert_eq!(state_rx.recv().await, Some(PowerState::Awake));
        assert_eq!(started.elapsed(), Duration::ZERO);
        tokio::time::advance(Duration::from_millis(60)).await;
        assert!(state_rx.try_recv().is_err());
        input_tx.send(()).unwrap();
        tokio::task::yield_now().await;
        // Input while awake resets the deadline without a duplicate report.
        tokio::time::advance(Duration::from_millis(40)).await;
        tokio::task::yield_now().await;
        assert!(
            state_rx.try_recv().is_err(),
            "slept at the original deadline"
        );
        assert_eq!(state_rx.recv().await, Some(PowerState::DeepSleep));
        assert_eq!(started.elapsed(), Duration::from_millis(160));

        // A single input event wakes it back to Awake immediately.
        input_tx.send(()).unwrap();
        assert_eq!(state_rx.recv().await, Some(PowerState::Awake));
        assert_eq!(started.elapsed(), Duration::from_millis(160));

        token.cancel();
        assert_eq!(state_rx.recv().await, None);
    }

    #[tokio::test(start_paused = true)]
    async fn backend_visibility_probe_combines_visibility_and_doze() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        let visible_flag = Arc::new(AtomicBool::new(true));
        let flag = visible_flag.clone();
        let (input_tx, input_rx) = mpsc::unbounded_channel();
        let (state_tx, mut state_rx) = mpsc::unbounded_channel();
        let token = CancellationToken::new();

        spawn_backend_visibility_probe(
            move || {
                Some(if flag.load(Ordering::Relaxed) {
                    visibility::BackendVisibility::Visible
                } else {
                    visibility::BackendVisibility::Hidden
                })
            },
            input_rx,
            Duration::from_millis(100),
            token.clone(),
            state_tx,
        );

        assert_eq!(state_rx.recv().await, Some(PowerState::Awake));
        // Visible but idle -> Doze (not DeepSleep).
        tokio::time::advance(Duration::from_millis(120)).await;
        assert_eq!(state_rx.recv().await, Some(PowerState::Doze));

        // Pane hidden -> DeepSleep on next visibility tick.
        visible_flag.store(false, Ordering::Relaxed);
        tokio::time::advance(VISIBILITY_PROBE_INTERVAL).await;
        assert_eq!(state_rx.recv().await, Some(PowerState::DeepSleep));

        // Direct user input wakes immediately even before the next visibility tick.
        input_tx.send(()).unwrap();
        assert_eq!(state_rx.recv().await, Some(PowerState::Awake));

        // Next idle window enters Doze, then visibility tick returns to DeepSleep if still hidden.
        tokio::time::advance(Duration::from_millis(120)).await;
        assert_eq!(state_rx.recv().await, Some(PowerState::Doze));
        tokio::time::advance(VISIBILITY_PROBE_INTERVAL).await;
        assert_eq!(state_rx.recv().await, Some(PowerState::DeepSleep));

        // Pane visible again while still idle -> Doze; input wakes to Awake.
        visible_flag.store(true, Ordering::Relaxed);
        tokio::time::advance(VISIBILITY_PROBE_INTERVAL).await;
        assert_eq!(state_rx.recv().await, Some(PowerState::Doze));

        input_tx.send(()).unwrap();
        assert_eq!(state_rx.recv().await, Some(PowerState::Awake));

        token.cancel();
    }
}
