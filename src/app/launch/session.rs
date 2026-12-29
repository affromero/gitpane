//! Session placement picker and live-session focus/goto actions for `App`.

use super::*;
use crate::i18n::t;

impl App {
    /// Park a launch and open the placement picker (`placement = "ask"`),
    /// listing multiplexer windows/panes as right-of/below targets.
    pub(super) fn start_placement_picker(&mut self, request: PendingLaunch) {
        match self.mux {
            crate::session::env::Multiplexer::HerdrApp => {
                self.start_async_placement_picker(
                    request,
                    crate::session::herdr_app::placement_choices,
                );
            }
            crate::session::env::Multiplexer::Herdr => {
                let choices = crate::session::launcher::herdr_placement_choices();
                self.pending_pick = Some(PendingPick::Launch(request));
                self.picker.show(t!("launch.open_where"), choices);
            }
            crate::session::env::Multiplexer::Rex => {
                self.start_async_placement_picker(
                    request,
                    crate::session::backends::rex::placement_choices,
                );
            }
            crate::session::env::Multiplexer::Orca => {
                self.start_async_placement_picker(
                    request,
                    crate::session::backends::orca::placement_choices,
                );
            }
            crate::session::env::Multiplexer::Cmux => {
                self.start_async_placement_picker(
                    request,
                    crate::session::backends::cmux::placement_choices,
                );
            }
            crate::session::env::Multiplexer::Zellij => {
                let choices = crate::session::backends::zellij::placement_choices();
                self.pending_pick = Some(PendingPick::Launch(request));
                self.picker.show(t!("launch.open_where"), choices);
            }
            crate::session::env::Multiplexer::WezTerm => {
                self.start_async_placement_picker(
                    request,
                    crate::session::backends::wezterm::placement_choices,
                );
            }
            crate::session::env::Multiplexer::Kitty => {
                self.start_async_placement_picker(
                    request,
                    crate::session::backends::kitty::placement_choices,
                );
            }
            _ => {
                self.start_async_placement_picker(request, || {
                    Ok(crate::session::launcher::placement_choices(
                        &crate::session::launcher::tmux_windows(),
                    ))
                });
            }
        }
    }

    pub(super) fn start_async_placement_picker(
        &mut self,
        request: PendingLaunch,
        query: impl FnOnce() -> Result<Vec<(String, String)>, String> + Send + 'static,
    ) {
        self.placement_generation = self.placement_generation.wrapping_add(1);
        let generation = self.placement_generation;
        self.pending_pick = Some(PendingPick::Launch(request));
        self.picker
            .show(t!("launch.loading_placements"), Vec::new());
        let tx = self.action_tx.clone();
        tokio::task::spawn_blocking(move || {
            let _ = tx.send(Action::PlacementChoicesLoaded {
                generation,
                result: query(),
            });
        });
    }

    pub(in crate::app) fn finish_placement_picker(
        &mut self,
        generation: u64,
        result: Result<Vec<(String, String)>, String>,
    ) {
        if generation != self.placement_generation
            || !self.picker.visible
            || !matches!(self.pending_pick, Some(PendingPick::Launch(_)))
        {
            return;
        }
        match result {
            Ok(choices) => self.picker.show(t!("launch.open_where"), choices),
            Err(error) => {
                self.picker.hide();
                self.pending_pick = None;
                let _ = self.action_tx.send(Action::Error(error));
            }
        }
    }

    /// Attach or focus the live session(s) for the currently selected row (the
    /// `G` key path).
    pub(in crate::app) fn goto_session_selected(&mut self) -> Result<()> {
        let path = self.selected_launch_path();
        if let Some(path) = path {
            self.attach_sessions_for(&path)?;
        }
        Ok(())
    }

    /// Jump to the next repository or worktree whose live session needs
    /// attention (`Blocked`, `Error`, or `Done`), focusing the Repos panel.
    pub(in crate::app) fn jump_next_attention(&mut self) -> Result<()> {
        if let Some(error) = &self.liveness_error {
            self.action_tx.send(Action::Error(t!(
                "app.liveness_failed",
                backend = self.mux.display_name(),
                error = error
            )))?;
            return Ok(());
        }
        if let Some(action) = self.repo_list.jump_next_attention() {
            self.focus = FocusPanel::Repos;
            self.action_tx.send(action)?;
        } else {
            self.success_message = Some((t!("app.no_attention").to_string(), Instant::now()));
        }
        Ok(())
    }

    /// Attach or focus the live session(s) at `path`: none -> a hint, one ->
    /// focus directly, several -> the picker with readable labels.
    pub(in crate::app) fn attach_sessions_for(&mut self, path: &std::path::Path) -> Result<()> {
        if let Some(error) = &self.liveness_error {
            self.action_tx.send(Action::Error(t!(
                "app.liveness_failed",
                backend = self.mux.display_name(),
                error = error
            )))?;
            return Ok(());
        }
        let mux = self.mux;
        let panes = crate::session::liveness::live_panes_for(path, self.repo_list.live_panes());
        match panes.as_slice() {
            [] => {
                self.action_tx
                    .send(Action::Error(mux.no_live_session_message().into()))?;
            }
            [one] => {
                let handle = one.handle.clone();
                self.goto_session(&handle);
            }
            many => {
                let choices = many
                    .iter()
                    .map(|pane| (pane.format_picker_label(), pane.handle.clone()))
                    .collect();
                let title = mux.picker_title(&self.config.goto.command);
                self.pending_pick = Some(PendingPick::GotoSession);
                self.picker.show(&title, choices);
            }
        }
        Ok(())
    }

    /// Focus or attach `session` via the active backend. Failures are surfaced
    /// through `Action::Error`.
    pub(in crate::app) fn goto_session(&mut self, session: &str) {
        let mux = self.mux;
        let goto_command = self.config.goto.command.clone();
        let handle = session.to_string();
        if mux == crate::session::env::Multiplexer::HerdrCore {
            let _ = self.action_tx.send(Action::Error(t!(
                "launch.goto_failed",
                error = crate::session::herdr_core::focus_error(&handle)
            )));
            return;
        }
        if matches!(
            mux,
            crate::session::env::Multiplexer::Tmux | crate::session::env::Multiplexer::None
        ) && crate::session::launcher::build_goto_argv(&goto_command, &handle).is_empty()
        {
            let _ = self
                .action_tx
                .send(Action::Error(t!("launch.goto_unset").into()));
            return;
        }
        let tx = self.action_tx.clone();
        tokio::task::spawn_blocking(move || {
            if let Err(error) = mux.focus_session(&handle, None, &goto_command) {
                let _ = tx.send(Action::Error(t!("launch.goto_failed", error = error)));
            }
        });
    }
}
