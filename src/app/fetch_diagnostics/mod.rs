use super::*;
use crate::i18n::t;
use ratatui::style::Style;
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};

/// Outcome codes carried by `Action::FetchDiagnosticsLoaded`; the text shown
/// for them is looked up when drawn.
const FETCHED: &str = "fetched";

fn outcome_text(outcome: &str) -> &'static str {
    match outcome {
        FETCHED => t!("fetch.fetched"),
        "busy" => t!("fetch.busy"),
        "auth_failed" => t!("fetch.auth_failed"),
        "unresolved_host" => t!("fetch.unresolved_host"),
        "unavailable" => t!("fetch.unavailable"),
        "failed" => t!("fetch.failed"),
        "timed_out" => t!("fetch.timed_out"),
        "git_missing" => t!("fetch.git_missing"),
        _ => t!("fetch.incomplete"),
    }
}

/// Draw `block` with word-wrapped `lines` inside it. ratatui's wrapper can run
/// one cell past its area when breaking two-cell text, so wide text is wrapped
/// one column short to keep it off the right border.
pub(super) fn render_wrapped(
    frame: &mut ratatui::Frame,
    rect: Rect,
    block: Block,
    lines: Vec<Line>,
) {
    let wide = lines.iter().any(|line| {
        let chars: usize = line.spans.iter().map(|s| s.content.chars().count()).sum();
        line.width() > chars
    });
    let mut inner = block.inner(rect);
    inner.width = inner.width.saturating_sub(u16::from(wide));
    frame.render_widget(block, rect);
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), inner);
}

pub(super) struct Panel {
    id: RepoId,
    outcome: Option<&'static str>,
}

impl Panel {
    pub(super) fn draw(&self, frame: &mut ratatui::Frame, area: Rect, theme: &crate::theme::Theme) {
        let width = area.width.min(86);
        let height = area.height.min(18);
        let rect = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        );
        let overlay = &theme.overlay;
        let color = match self.outcome {
            Some(FETCHED) => theme.status_bar.success_text,
            Some(_) => theme.status_bar.error_text,
            None => overlay.help_key,
        };
        let name: String = self
            .id
            .0
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .chars()
            .filter(|c| !c.is_control())
            .take(280)
            .collect();
        let lines = vec![
            Line::raw(name),
            Line::raw(""),
            Line::styled(
                self.outcome
                    .map_or_else(|| t!("fetch.fetching"), outcome_text),
                Style::default().fg(color),
            ),
        ];
        let block = Block::default()
            .borders(Borders::ALL)
            .title(t!("fetch.title"))
            .title_bottom(t!("fetch.footer"))
            .border_style(Style::default().fg(overlay.help_border))
            .style(Style::default().bg(overlay.help_bg));
        frame.render_widget(Clear, rect);
        render_wrapped(frame, rect, block, lines);
    }
}

impl App {
    pub(super) fn start_fetch_diagnostics(&mut self, id: RepoId) {
        let busy = self.pending_status.contains(&id)
            || self
                .repo_list
                .repos
                .iter()
                .any(|repo| repo.path == id.0 && repo.git_op);
        self.fetch_diagnostics = Some(Panel {
            id: id.clone(),
            outcome: busy.then_some("busy"),
        });
        if busy {
            return;
        }
        self.pending_status.insert(id.clone());
        let tx = self.action_tx.clone();
        let guard = StatusGuard::new(id.clone(), tx.clone());
        tokio::task::spawn_blocking(move || {
            let outcome = fetch_one(&id.0);
            guard.complete();
            let _ = tx.send(Action::FetchDiagnosticsLoaded(id, outcome));
        });
    }

    pub(super) fn fetch_diagnostics_key(&mut self, key: KeyCode) -> Result<()> {
        match key {
            KeyCode::Esc => self.fetch_diagnostics = None,
            KeyCode::Char('r') => {
                if let Some(panel) = &self.fetch_diagnostics
                    && panel.outcome.is_some()
                {
                    self.start_fetch_diagnostics(panel.id.clone());
                }
            }
            _ => return Ok(()),
        }
        self.action_tx.send(Action::Render)?;
        Ok(())
    }

    pub(super) fn fetch_diagnostics_loaded(
        &mut self,
        id: RepoId,
        outcome: &'static str,
    ) -> Result<()> {
        self.pending_status.remove(&id);
        if let Some(panel) = &mut self.fetch_diagnostics
            && panel.id == id
        {
            panel.outcome = Some(outcome);
        }
        let changed_during_fetch = self.dirty_repos.remove(&id);
        if outcome == FETCHED || changed_during_fetch {
            self.action_tx.send(Action::RefreshRepo(id))?;
        }
        Ok(())
    }
}

fn fetch_one(path: &std::path::Path) -> &'static str {
    let args = ["-c", "credential.interactive=never", "fetch", "--quiet"].map(str::to_owned);
    match crate::git::process::run_git_op_noninteractive(path, &args, Duration::from_secs(30)) {
        Ok(output) if output.status.success() => FETCHED,
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr).to_ascii_lowercase();
            if stderr.contains("authentication failed")
                || stderr.contains("terminal prompts disabled")
                || stderr.contains("permission denied (publickey")
            {
                "auth_failed"
            } else if stderr.contains("could not resolve host")
                || stderr.contains("could not resolve hostname")
            {
                "unresolved_host"
            } else if stderr.contains("does not appear to be a git repository")
                || stderr.contains("repository not found")
            {
                "unavailable"
            } else {
                "failed"
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::TimedOut => "timed_out",
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => "git_missing",
        Err(_) => "incomplete",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn zh_tw_outcome_is_looked_up_when_drawn() {
        let panel = Panel {
            id: RepoId("/work/儲存庫".into()),
            outcome: Some("auth_failed"),
        };
        let draw = |width: u16| {
            let mut terminal = Terminal::new(TestBackend::new(width, 10)).unwrap();
            terminal
                .draw(|frame| panel.draw(frame, frame.area(), &crate::theme::Theme::default()))
                .unwrap();
            let buffer = terminal.backend().buffer();
            let mut text = String::new();
            for y in 0..10 {
                assert!(["│", "┌", "└"].contains(&buffer[(0, y)].symbol()));
                assert!(["│", "┐", "┘"].contains(&buffer[(width - 1, y)].symbol()));
                let mut x = 0;
                while x < width {
                    let symbol = buffer[(x, y)].symbol();
                    text.push_str(symbol);
                    x += crate::text_width::width(symbol).max(1) as u16;
                }
                text.push('\n');
            }
            text
        };
        assert!(draw(60).contains("Authentication failed. Check Git credentials"));
        crate::i18n::set_language("zh-TW");
        let wide = draw(60);
        assert!(wide.contains("抓取診斷"), "{wide}");
        assert!(
            wide.contains("驗證失敗。請檢查 Git 認證資訊後重試。"),
            "{wide}"
        );
        assert!(draw(21).contains("驗證失敗"));
    }
}
