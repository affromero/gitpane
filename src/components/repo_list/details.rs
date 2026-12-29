//! The detail lines under worktree rows and the popup with the full facts.

use std::path::PathBuf;
use std::time::SystemTime;

use ratatui::{
    Frame,
    layout::{Constraint, Flex, Layout, Rect},
    style::Style,
    text::Line,
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};

use super::{DisplayRow, RepoList};
use crate::config::{Config, DiskUsageConfig};
use crate::git::status::WorktreeEntry;
use crate::i18n::{t, t_count};
use crate::worktree_details::board::{Candidate, Listed, UsageBoard};
use crate::worktree_details::created::{Created, epoch_secs};
use crate::worktree_details::format::{
    TimeStyle, created_detail, created_labels, fit_lines, size_detail, size_labels,
};
use crate::worktree_details::usage::Target;

/// Widest the details popup gets; longer lines wrap.
const POPUP_WIDTH: u16 = 60;

pub(crate) struct Details {
    pub show_created: bool,
    pub show_size: bool,
    pub usage: UsageBoard,
    pub disk: DiskUsageConfig,
    /// The worktree whose details popup is open. Its text is built at each
    /// draw, so a finishing measurement shows up.
    pub popup: Option<PathBuf>,
    style: TimeStyle,
    tolerance_secs: u64,
}

impl Default for Details {
    fn default() -> Self {
        Self::new(&Config::default())
    }
}

fn now() -> i64 {
    epoch_secs(SystemTime::now()).unwrap_or_default()
}

impl Details {
    pub(crate) fn new(config: &Config) -> Self {
        let worktree = &config.worktree;
        Self {
            show_created: config.ui.show_worktree_created,
            show_size: config.ui.show_worktree_size,
            usage: UsageBoard::default(),
            disk: config.disk_usage,
            popup: None,
            style: TimeStyle::new(
                &worktree.time_zone,
                &worktree.date_format,
                &worktree.date_format_short,
            ),
            tolerance_secs: worktree.created_tolerance_secs,
        }
    }

    pub(crate) fn enabled(&self) -> bool {
        self.show_created || self.show_size
    }

    pub(crate) fn created(&self, worktree: &WorktreeEntry, now: i64) -> Created {
        worktree.creation.classify(self.tolerance_secs, now)
    }

    fn size_segment(&self, worktree: &WorktreeEntry) -> Vec<String> {
        if let Some(key) = self.disk.invalid_key() {
            return vec![t!("worktree.size_setting", setting = key)];
        }
        let (pending, last) = self.usage.view(&worktree.path);
        size_labels(pending, last)
    }

    /// Lines to show under a worktree row, without indentation.
    pub(super) fn lines(&self, worktree: &WorktreeEntry, width: usize) -> Vec<String> {
        let mut segments = Vec::new();
        if self.show_created {
            segments.push(created_labels(self.created(worktree, now()), &self.style));
        }
        if self.show_size {
            segments.push(self.size_segment(worktree));
        }
        fit_lines(&segments, width)
    }

    /// Glyph and one-line reading of a detail line, for the status bar.
    pub(super) fn hint(&self, worktree: &WorktreeEntry) -> (&'static str, String) {
        let mut facts = Vec::new();
        let mut glyph = "i";
        if self.show_created {
            let created = self.created(worktree, now());
            if matches!(created, Created::Estimated(_)) {
                glyph = "\u{2248}";
            }
            facts.push(created_hint(created));
        }
        if self.show_size {
            facts.push(t!("worktree.size_hint"));
        }
        (
            glyph,
            t!(
                "worktree.hint",
                facts = facts.join(t!("worktree.separator"))
            ),
        )
    }

    /// Everything known about one worktree, whether or not the lines are on.
    fn full(&self, worktree: &WorktreeEntry, context: Vec<String>) -> Vec<String> {
        let now = now();
        let mut lines = vec![worktree.path.display().to_string()];
        lines.extend(context);
        lines.push(String::new());
        let created = self.created(worktree, now);
        if let Created::Recorded(at) | Created::Estimated(at) = created {
            let age = crate::git::graph_render::format_relative_time_at(at, now);
            let estimate = if matches!(created, Created::Estimated(_)) {
                "≈ "
            } else {
                ""
            };
            lines.push(t!("worktree.age", estimate = estimate, age = age));
        }
        lines.extend(created_detail(
            created,
            worktree.creation.folder_time,
            &self.style,
        ));
        lines.push(String::new());
        match self.disk.invalid_key() {
            Some(key) => lines.push(t!("worktree.measure_setting", setting = key)),
            None => {
                let (pending, last) = self.usage.view(&worktree.path);
                lines.extend(size_detail(pending, last, now));
            }
        }
        lines
    }
}

fn created_hint(created: Created) -> &'static str {
    match created {
        Created::Recorded(_) => t!("worktree.recorded_hint"),
        Created::Estimated(_) => t!("worktree.estimated_hint"),
        Created::Uncertain { .. } => t!("worktree.uncertain_hint"),
        Created::Unknown => t!("worktree.unknown_hint"),
    }
}

impl RepoList {
    fn candidate(&self, repo: usize, worktree: usize) -> Option<Candidate> {
        let entry = self.repos.get(repo)?;
        let worktrees = &entry.status.as_ref()?.worktree_info;
        let wt = worktrees.get(worktree)?;
        let common = wt.admin_dir.parent().and_then(std::path::Path::parent);
        let exclude = worktrees
            .iter()
            .map(|other| other.path.clone())
            .chain([entry.path.clone()])
            .chain(common.map(std::path::Path::to_path_buf))
            .filter(|path| *path != wt.path)
            .collect();
        Some(Candidate {
            repo: entry.path.clone(),
            target: Target {
                root: wt.path.clone(),
                admin_dir: wt.admin_dir.clone(),
                exclude,
            },
            registration: wt.creation.registration,
        })
    }

    /// Listed worktrees still waiting for a first measurement, whether or
    /// not scrolled into view.
    pub(crate) fn listed_usage_candidates(&mut self) -> Vec<Candidate> {
        // Runs before the frame is drawn, so the rows may be a step behind.
        self.ensure_display_rows();
        self.display_rows
            .iter()
            .filter_map(|row| match row {
                DisplayRow::Worktree(repo, worktree) => {
                    let wt = self
                        .repos
                        .get(*repo)?
                        .status
                        .as_ref()?
                        .worktree_info
                        .get(*worktree)?;
                    self.details
                        .usage
                        .wants(&wt.path, wt.creation.registration)
                        .then(|| self.candidate(*repo, *worktree))?
                }
                _ => None,
            })
            .collect()
    }

    /// Candidates of one worktree path, or of every worktree of a repository.
    pub(crate) fn usage_candidates_for(&self, path: &std::path::Path) -> Vec<Candidate> {
        self.repos
            .iter()
            .enumerate()
            .flat_map(|(repo, entry)| {
                let whole = entry.path == path;
                entry
                    .status
                    .iter()
                    .flat_map(|status| status.worktree_info.iter().enumerate())
                    .filter(move |(_, wt)| whole || wt.path == path)
                    .filter_map(move |(worktree, _)| self.candidate(repo, worktree))
            })
            .collect()
    }

    /// Every listed repository with what tells each worktree's registration
    /// apart, for forgetting results that no longer apply.
    pub(crate) fn listed_registrations(&self) -> Listed {
        self.repos
            .iter()
            .map(|entry| {
                let worktrees = entry.status.as_ref().map(|status| {
                    status
                        .worktree_info
                        .iter()
                        .map(|wt| (wt.path.clone(), wt.creation.registration))
                        .collect()
                });
                (entry.path.clone(), worktrees)
            })
            .collect()
    }

    /// The checkout path of the selected repository or worktree row.
    pub(crate) fn selected_checkout_path(&self) -> Option<PathBuf> {
        match self.display_rows.get(self.state.selected()?)? {
            DisplayRow::Repo(repo) => Some(self.repos.get(*repo)?.path.clone()),
            DisplayRow::Worktree(repo, worktree) => Some(
                self.repos
                    .get(*repo)?
                    .status
                    .as_ref()?
                    .worktree_info
                    .get(*worktree)?
                    .path
                    .clone(),
            ),
            DisplayRow::Submodule(..) | DisplayRow::Stash(..) => None,
        }
    }

    /// Open the details popup for a worktree path, or for the selected row.
    /// Does nothing when that is not a linked worktree.
    pub(crate) fn show_details(&mut self, path: Option<&std::path::Path>) {
        let Some(path) = path
            .map(std::path::Path::to_path_buf)
            .or_else(|| self.selected_checkout_path())
        else {
            return;
        };
        if self.listed_worktree(&path).is_some() {
            self.details.popup = Some(path);
        }
    }

    fn listed_worktree(&self, path: &std::path::Path) -> Option<&WorktreeEntry> {
        self.repos
            .iter()
            .filter_map(|entry| entry.status.as_ref())
            .flat_map(|status| &status.worktree_info)
            .find(|wt| wt.path == path)
    }

    fn checkout_context(&self, wt: &WorktreeEntry) -> Vec<String> {
        let mut status = Vec::new();
        match wt.file_count {
            0 if wt.is_dirty => status.push(t!("worktree.changes").to_owned()),
            0 => {}
            n => status.push(t_count!("worktree.changed_files", n)),
        }
        if wt.ahead > 0 {
            status.push(t!("worktree.ahead", count = wt.ahead));
        }
        if wt.behind > 0 {
            status.push(t!("worktree.behind", count = wt.behind));
        }
        if wt.has_dirty_submodules {
            status.push(t!("worktree.submodules").to_owned());
        }
        if wt.has_unpushed_submodules {
            status.push(t!("worktree.unpushed").to_owned());
        }
        let mut lines = Vec::new();
        if !status.is_empty() {
            lines.push(status.join(" · "));
        }
        if let Some(badge) = self.worktree_tasks.get(&wt.path) {
            lines.push(t!(
                "worktree.badge",
                id = badge.id,
                status = crate::components::tasks_panel::readiness_caption(badge.readiness)
            ));
        } else if let Some(task) = &wt.bound_task_id {
            lines.push(t!("worktree.task", id = task));
        }
        if let Some(summary) = crate::session::liveness::live_summary(&wt.path, &self.live_panes) {
            lines.push(t!("worktree.sessions", count = summary.count));
        }
        let threads = self
            .t3_panes
            .iter()
            .filter(|thread| thread.is_at(&wt.path))
            .count();
        if threads > 0 {
            lines.push(t!("worktree.threads", count = threads));
        }
        lines
    }

    /// Title and body of the open popup, as of now.
    pub(crate) fn popup_content(&self) -> Option<(String, Vec<String>)> {
        let path = self.details.popup.as_ref()?;
        Some(match self.listed_worktree(path) {
            Some(wt) => (
                wt.branch.clone(),
                self.details.full(wt, self.checkout_context(wt)),
            ),
            // Removed, or reloading after a rescan: stay visible so the next
            // key still closes something the user can see.
            None => (
                t!("worktree.name").to_owned(),
                vec![
                    path.display().to_string(),
                    String::new(),
                    t!("worktree.unlisted").to_owned(),
                ],
            ),
        })
    }

    /// Draw the popup over everything else, if it is open.
    pub(crate) fn draw_popup(&self, frame: &mut Frame, area: Rect) {
        let Some((title, lines)) = self.popup_content() else {
            return;
        };
        let width = POPUP_WIDTH.min(area.width.saturating_sub(2));
        let text: Vec<Line> = lines.iter().map(|line| Line::from(line.as_str())).collect();
        let paragraph = Paragraph::new(text).wrap(Wrap { trim: false });
        let inner = width.saturating_sub(2);
        let height = u16::try_from(paragraph.line_count(inner))
            .unwrap_or(u16::MAX)
            .saturating_add(2)
            .min(area.height);
        let [vertical] = Layout::vertical([Constraint::Length(height)])
            .flex(Flex::Center)
            .areas(area);
        let [rect] = Layout::horizontal([Constraint::Length(width)])
            .flex(Flex::Center)
            .areas(vertical);
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(self.theme.overlay.confirm_border))
            .title(format!(" {title} "))
            .title_bottom(t!("worktree.close"));
        frame.render_widget(Clear, rect);
        frame.render_widget(paragraph.block(block), rect);
    }
}
