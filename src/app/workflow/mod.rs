use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

use super::*;
use crate::config::InboxScope;
use crate::git::github::inbox::{self, InboxList, ListScope, Preview};
use crate::i18n::t;
use crate::text_width::pad_end;

#[cfg(test)]
mod tests;

/// How long cached PR inbox review counts stay fresh before background polling
/// or reopening `F6` re-queries GitHub.
const INBOX_REFRESH_COOLDOWN: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum InboxKey {
    Repo(RepoId),
    Local,
    Global,
}

#[derive(Clone, Debug)]
pub(crate) enum Page {
    Inbox {
        key: InboxKey,
        reviews: bool,
        result: Result<InboxList, String>,
    },
    Preview(Result<Preview, String>),
}

#[derive(Clone, Debug)]
struct CachedReviews {
    fetched_at: Instant,
    data: Option<InboxList>,
}

pub(super) struct Overlay {
    open: bool,
    preview_generation: u64,
    reviews: bool,
    key: Option<InboxKey>,
    scope_label: String,
    selected: usize,
    rows: Option<Result<InboxList, String>>,
    review_cache: HashMap<InboxKey, CachedReviews>,
    in_flight: Option<(InboxKey, bool)>,
    pending_refresh: Option<(InboxKey, bool, bool)>,
    detail: bool,
    preview: Option<Result<Preview, String>>,
    target_index: Option<usize>,
    target_highlighted_at: Option<Instant>,
}

impl Default for Overlay {
    fn default() -> Self {
        Self {
            open: false,
            preview_generation: 0,
            reviews: true,
            key: None,
            scope_label: String::new(),
            selected: 0,
            rows: None,
            review_cache: HashMap::new(),
            in_flight: None,
            pending_refresh: None,
            detail: false,
            preview: None,
            target_index: None,
            target_highlighted_at: None,
        }
    }
}

impl Overlay {
    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn review_count(&self, key: Option<&InboxKey>) -> usize {
        let Some(key) = key else {
            return 0;
        };
        match self
            .review_cache
            .get(key)
            .and_then(|entry| entry.data.as_ref())
        {
            Some(InboxList::PullRequests(rows)) => rows.len(),
            Some(InboxList::NotGithub) | None => 0,
        }
    }

    fn is_review_cache_fresh(&self, key: &InboxKey, now: Instant) -> bool {
        self.review_cache.get(key).is_some_and(|entry| {
            now.saturating_duration_since(entry.fetched_at) < INBOX_REFRESH_COOLDOWN
        })
    }

    fn fresh_cached_reviews(&self, key: &InboxKey, now: Instant) -> Option<InboxList> {
        let entry = self.review_cache.get(key)?;
        if now.saturating_duration_since(entry.fetched_at) >= INBOX_REFRESH_COOLDOWN {
            return None;
        }
        entry.data.clone()
    }

    fn begin_list(&mut self, key: InboxKey, reviews: bool, force: bool, now: Instant) -> bool {
        if reviews && !force && self.is_review_cache_fresh(&key, now) {
            return false;
        }
        if let Some(current) = &self.in_flight {
            if current.0 == key && current.1 == reviews {
                return false;
            }
            self.pending_refresh = Some((key, reviews, force));
            return false;
        }
        self.in_flight = Some((key, reviews));
        true
    }

    fn finish_list(
        &mut self,
        key: InboxKey,
        reviews: bool,
        result: Result<InboxList, String>,
        now: Instant,
        retain_cache: bool,
    ) -> Option<(InboxKey, bool, bool)> {
        self.in_flight = None;
        if reviews && retain_cache {
            match &result {
                Ok(list) => {
                    self.review_cache.insert(
                        key.clone(),
                        CachedReviews {
                            fetched_at: now,
                            data: Some(list.clone()),
                        },
                    );
                }
                Err(_) => {
                    let entry = self
                        .review_cache
                        .entry(key.clone())
                        .or_insert(CachedReviews {
                            fetched_at: now,
                            data: None,
                        });
                    entry.fetched_at = now;
                }
            }
        }
        if self.open
            && !self.detail
            && self.key.as_ref() == Some(&key)
            && self.reviews == reviews
            && (result.is_ok() || !matches!(self.rows, Some(Ok(_))))
        {
            self.rows = Some(result);
            if let Some(Ok(InboxList::PullRequests(prs))) = &self.rows {
                self.selected = self.selected.min(prs.len().saturating_sub(1));
            }
        }
        let pending = self
            .pending_refresh
            .take()
            .filter(|(_, next_reviews, _)| *next_reviews || self.open);
        if self.open
            && !self.detail
            && self.rows.is_none()
            && let Some(open_key) = &self.key
            && pending.as_ref().is_none_or(|(next_key, next_reviews, _)| {
                next_key != open_key || *next_reviews != self.reviews
            })
        {
            return Some((open_key.clone(), self.reviews, false));
        }
        pending
    }

    pub(super) fn prune_review_cache(&mut self, removed: &[PathBuf]) {
        if removed.is_empty() {
            return;
        }
        for path in removed {
            self.review_cache
                .remove(&InboxKey::Repo(RepoId(path.clone())));
        }
        self.review_cache.remove(&InboxKey::Local);
    }

    pub(super) fn invalidate_local_cache(&mut self) {
        self.review_cache.remove(&InboxKey::Local);
    }

    pub(super) fn retain_repo_caches(&mut self, keep: &HashSet<RepoId>) {
        self.review_cache.retain(|key, _| match key {
            InboxKey::Repo(id) => keep.contains(id),
            InboxKey::Local => false,
            InboxKey::Global => true,
        });
    }

    fn close(&mut self) {
        self.open = false;
        self.detail = false;
        self.preview_generation += 1;
        if self
            .pending_refresh
            .as_ref()
            .is_some_and(|(_, reviews, _)| !*reviews)
        {
            self.pending_refresh = None;
        }
    }

    fn complete_preview(&mut self, generation: u64, preview: Result<Preview, String>) {
        if generation != self.preview_generation {
            return;
        }
        self.target_index = preview
            .as_ref()
            .ok()
            .filter(|preview| preview.targets.len() == 1)
            .map(|_| 0);
        self.target_highlighted_at = self.target_index.map(|_| Instant::now());
        self.preview = Some(preview);
    }

    fn target(&self) -> Option<&(PathBuf, Vec<String>)> {
        self.preview
            .as_ref()?
            .as_ref()
            .ok()?
            .targets
            .get(self.target_index?)
    }

    pub(super) fn highlighted_worktree(&self) -> Option<(PathBuf, bool)> {
        if !self.open || !self.detail {
            return None;
        }
        let (path, _) = self.target()?;
        let phase = self.target_highlighted_at?.elapsed().as_millis() / 350;
        Some((path.clone(), phase < 3 && phase.is_multiple_of(2)))
    }

    pub(super) fn worktree_pulse_active(&self) -> bool {
        self.open
            && self.detail
            && self
                .target_highlighted_at
                .is_some_and(|start| start.elapsed() < Duration::from_millis(1500))
    }

    fn choose_target(&mut self, forward: bool) {
        let Some(Ok(preview)) = &self.preview else {
            return;
        };
        let count = preview.targets.len();
        if count < 2 {
            return;
        }
        let index = match self.target_index {
            Some(index) if forward => (index + 1) % count,
            Some(index) => (index + count - 1) % count,
            None if forward => 0,
            None => count - 1,
        };
        self.target_index = Some(index);
        self.target_highlighted_at = Some(Instant::now());
    }
}

impl App {
    pub(super) fn inbox_enabled(&self) -> bool {
        self.config.github.enabled && self.config.github.inbox != InboxScope::Off
    }

    pub(super) fn active_inbox_key(&self) -> Option<InboxKey> {
        if !self.inbox_enabled() {
            return None;
        }
        match self.config.github.inbox {
            InboxScope::Off => None,
            InboxScope::Selected => self.github_target().map(|(id, _, _)| InboxKey::Repo(id)),
            InboxScope::Local => Some(InboxKey::Local),
            InboxScope::Global => Some(InboxKey::Global),
        }
    }

    fn active_inbox_target(&self) -> Option<(InboxKey, String)> {
        if !self.inbox_enabled() {
            return None;
        }
        match self.config.github.inbox {
            InboxScope::Off => None,
            InboxScope::Selected => self
                .github_target()
                .map(|(id, _, name)| (InboxKey::Repo(id), name)),
            InboxScope::Local => Some((InboxKey::Local, t!("inbox.workspace").to_owned())),
            InboxScope::Global => Some((InboxKey::Global, String::new())),
        }
    }

    pub(super) fn load_initial_reviews(&mut self) {
        self.refresh_inbox_reviews(false);
    }

    pub(super) fn refresh_inbox_reviews(&mut self, force: bool) {
        let Some(key) = self.active_inbox_key() else {
            return;
        };
        self.start_inbox_list(key, true, force);
    }

    pub(super) fn workflow_loaded(&mut self, generation: u64, page: Page) {
        match page {
            Page::Preview(preview) => self.workflow.complete_preview(generation, preview),
            Page::Inbox {
                key,
                reviews,
                result,
            } => {
                let retain_cache = match &key {
                    InboxKey::Repo(id) => self.repo_list.resolve_index(id).is_some(),
                    InboxKey::Local | InboxKey::Global => true,
                };
                if let Some((next_key, next_reviews, next_force)) =
                    self.workflow
                        .finish_list(key, reviews, result, Instant::now(), retain_cache)
                {
                    let matches_open = self.workflow.open
                        && !self.workflow.detail
                        && self.workflow.key.as_ref() == Some(&next_key)
                        && self.workflow.reviews == next_reviews;
                    let matches_badge =
                        next_reviews && self.active_inbox_key().as_ref() == Some(&next_key);
                    if matches_open && !next_force {
                        self.load_inbox(false);
                    } else if matches_open || matches_badge {
                        self.start_inbox_list(next_key, next_reviews, next_force);
                    }
                }
            }
        }
    }

    pub(super) fn workflow_key(&mut self, key: crossterm::event::KeyEvent) -> Result<bool> {
        if !self.workflow.is_open() {
            match key.code {
                KeyCode::F(6) if self.inbox_enabled() => {
                    self.workflow.open = true;
                    self.workflow.detail = false;
                    self.workflow.reviews = true;
                    self.workflow.selected = 0;
                    if let Some((inbox_key, label)) = self.active_inbox_target() {
                        self.workflow.key = Some(inbox_key);
                        self.workflow.scope_label = label;
                        self.load_inbox(false);
                    } else {
                        self.workflow.key = None;
                        self.workflow.scope_label.clear();
                        self.workflow.rows = Some(Ok(InboxList::NotGithub));
                    }
                }
                _ => return Ok(false),
            }
        } else if self.workflow.detail {
            match key.code {
                KeyCode::Esc => {
                    self.workflow.detail = false;
                    self.workflow.preview_generation += 1;
                }
                KeyCode::Char('o') => {
                    if let Some((path, _)) = self.workflow.target() {
                        self.action_tx.send(Action::OpenAt(RepoId(path.clone())))?;
                    }
                }
                KeyCode::Char('G') => {
                    if let Some((path, sessions)) = self.workflow.target()
                        && !sessions.is_empty()
                    {
                        let target = RepoId(path.clone());
                        self.workflow.close();
                        self.action_tx.send(Action::GotoSessionPicker(target))?;
                    }
                }
                KeyCode::Down | KeyCode::Char('j') => self.workflow.choose_target(true),
                KeyCode::Up | KeyCode::Char('k') => self.workflow.choose_target(false),
                _ => {}
            }
        } else {
            let rows = self
                .workflow
                .rows
                .as_ref()
                .and_then(|rows| rows.as_ref().ok())
                .and_then(|list| match list {
                    InboxList::PullRequests(rows) => Some(rows),
                    InboxList::NotGithub => None,
                });
            match key.code {
                KeyCode::Esc => self.workflow.close(),
                KeyCode::Tab if self.workflow.key.is_some() => {
                    self.workflow.reviews = !self.workflow.reviews;
                    self.workflow.selected = 0;
                    self.load_inbox(false);
                }
                KeyCode::Char('r') if self.workflow.key.is_some() => {
                    self.workflow.selected = 0;
                    self.load_inbox(true);
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if let Some(rows) = rows {
                        self.workflow.selected =
                            (self.workflow.selected + 1).min(rows.len().saturating_sub(1));
                    }
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    self.workflow.selected = self.workflow.selected.saturating_sub(1);
                }
                KeyCode::Enter => {
                    if let Some(row) = rows.and_then(|rows| rows.get(self.workflow.selected)) {
                        let repository = row.repository().to_owned();
                        let number = row.number;
                        let paths = self.workflow_paths();
                        let mux = self.mux;
                        self.workflow.detail = true;
                        self.workflow.preview = None;
                        self.workflow.target_index = None;
                        self.workflow.target_highlighted_at = None;
                        self.request_preview(move || {
                            Page::Preview(
                                inbox::inspect(&paths, &repository, number, mux)
                                    .map_err(|error| error.to_string()),
                            )
                        });
                    }
                }
                _ => {}
            }
        }
        self.action_tx.send(Action::Render)?;
        Ok(true)
    }

    fn workflow_paths(&self) -> Vec<PathBuf> {
        self.repo_list
            .repos
            .iter()
            .map(|repo| repo.path.clone())
            .collect()
    }

    fn load_inbox(&mut self, refresh: bool) {
        let Some(key) = self.workflow.key.clone() else {
            return;
        };
        let reviews = self.workflow.reviews;
        if reviews
            && !refresh
            && let Some(list) = self.workflow.fresh_cached_reviews(&key, Instant::now())
        {
            self.workflow.rows = Some(Ok(list));
            return;
        }
        self.workflow.rows = None;
        self.start_inbox_list(key, reviews, refresh);
    }

    fn start_inbox_list(&mut self, key: InboxKey, reviews: bool, force: bool) {
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let scope = match &key {
            InboxKey::Repo(id) => {
                let Some(idx) = self.repo_list.resolve_index(id) else {
                    return;
                };
                ListScope::Selected(self.repo_list.repos[idx].path.clone())
            }
            InboxKey::Local => ListScope::Local,
            InboxKey::Global => ListScope::Global,
        };
        if !self
            .workflow
            .begin_list(key.clone(), reviews, force, Instant::now())
        {
            return;
        }
        struct InboxRequestGuard {
            key: InboxKey,
            reviews: bool,
            tx: UnboundedSender<Action>,
            completed: bool,
        }
        impl InboxRequestGuard {
            fn complete(mut self) {
                self.completed = true;
            }
        }
        impl Drop for InboxRequestGuard {
            fn drop(&mut self) {
                if !self.completed {
                    let _ = self.tx.send(Action::WorkflowLoaded(
                        0,
                        Page::Inbox {
                            key: self.key.clone(),
                            reviews: self.reviews,
                            result: Err(t!("inbox.aborted").to_owned()),
                        },
                    ));
                }
            }
        }
        let paths = self.workflow_paths();
        let tx = self.action_tx.clone();
        let guard = InboxRequestGuard {
            key: key.clone(),
            reviews,
            tx: tx.clone(),
            completed: false,
        };
        tokio::task::spawn_blocking(move || {
            let result = inbox::list(&scope, &paths, reviews);
            guard.complete();
            let _ = tx.send(Action::WorkflowLoaded(
                0,
                Page::Inbox {
                    key,
                    reviews,
                    result,
                },
            ));
        });
    }

    fn request_preview(&mut self, load: impl FnOnce() -> Page + Send + 'static) {
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        self.workflow.preview_generation += 1;
        let generation = self.workflow.preview_generation;
        let tx = self.action_tx.clone();
        tokio::task::spawn_blocking(move || {
            let _ = tx.send(Action::WorkflowLoaded(generation, load()));
        });
    }

    pub(super) fn draw_workflow(&self, frame: &mut ratatui::Frame, area: Rect) {
        let modal = &self.workflow;
        let theme = &self.theme.overlay;
        let width = area.width.min(86);
        let height = area.height.min(18);
        let rect = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        );
        let mut lines = Vec::new();
        let title: String;
        let footer;
        if modal.detail {
            title = t!("inbox.title_detail").to_owned();
            footer = match &modal.preview {
                Some(Ok(preview)) if preview.targets.len() == 1 => {
                    t!("inbox.footer_single")
                }
                Some(Ok(preview)) if preview.targets.len() > 1 => {
                    t!("inbox.footer_multi")
                }
                _ => t!("inbox.footer_back"),
            };
            match &modal.preview {
                None => lines.push(Line::raw(t!("inbox.loading_preview"))),
                Some(Err(error)) => lines.push(Line::raw(safe_text(error))),
                Some(Ok(preview)) => {
                    lines.push(Line::styled(
                        safe_text(&preview.title),
                        Style::default().add_modifier(Modifier::BOLD),
                    ));
                    lines.extend(
                        preview
                            .body
                            .lines()
                            .take(3)
                            .map(|line| Line::raw(safe_text(line))),
                    );
                    lines.push(Line::raw(""));
                    if preview.targets.is_empty() {
                        lines.push(Line::raw(t!("inbox.no_linked_worktree")));
                    }
                    let visible = height.saturating_sub(lines.len() as u16 + 2).max(1) as usize;
                    let start = (modal.target_index.unwrap_or(0) + 1).saturating_sub(visible);
                    for (index, (path, sessions)) in
                        preview.targets.iter().enumerate().skip(start).take(visible)
                    {
                        let selected = modal.target_index == Some(index);
                        let marker = if selected { "› " } else { "  " };
                        let name = if preview.targets.len() == 1 {
                            path.file_name().unwrap_or_default().to_string_lossy()
                        } else {
                            path.to_string_lossy()
                        };
                        let style = if selected {
                            Style::default()
                                .fg(theme.help_key)
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default()
                        };
                        let row = t!("inbox.worktree_row", name = safe_text(&name));
                        lines.push(Line::styled(format!("{marker}{row}"), style));
                        if preview.targets.len() > 1 {
                            continue;
                        }
                        let backend_label = match self.mux {
                            crate::session::env::Multiplexer::None => t!("inbox.session"),
                            mux => mux.name(),
                        };
                        for session in sessions {
                            lines.push(Line::raw(format!(
                                "{} {}",
                                pad_end(backend_label, 9),
                                safe_text(session)
                            )));
                        }
                    }
                }
            }
        } else {
            let tab_label = if modal.reviews {
                t!("inbox.tab_reviews")
            } else {
                t!("inbox.tab_mine")
            };
            let scope_label = safe_text(&modal.scope_label);
            title = if scope_label.is_empty() {
                t!("inbox.title", tab = tab_label)
            } else {
                t!("inbox.title_scoped", scope = scope_label, tab = tab_label)
            };
            footer = t!("inbox.footer_list");
            match &modal.rows {
                None => lines.push(Line::raw(t!("inbox.loading_list"))),
                Some(Err(error)) => lines.push(Line::raw(safe_text(error))),
                Some(Ok(InboxList::NotGithub)) => {
                    let message = match &modal.key {
                        None => t!("inbox.no_repo_selected"),
                        Some(InboxKey::Local) => t!("inbox.no_workspace_remote"),
                        Some(InboxKey::Repo(_)) | Some(InboxKey::Global) => {
                            t!("inbox.no_remote")
                        }
                    };
                    lines.push(Line::raw(message));
                }
                Some(Ok(InboxList::PullRequests(rows))) if rows.is_empty() => {
                    lines.push(Line::raw(t!("inbox.no_prs")))
                }
                Some(Ok(InboxList::PullRequests(rows))) => {
                    let visible = height.saturating_sub(3).max(1) as usize;
                    let start = (modal.selected + 1).saturating_sub(visible);
                    for (index, row) in rows.iter().enumerate().skip(start).take(visible) {
                        let selected = index == modal.selected;
                        let marker = if selected { "›" } else { " " };
                        let draft = if row.is_draft { t!("inbox.draft") } else { "" };
                        let local = if row.local_count > 0 {
                            t!("inbox.local")
                        } else {
                            ""
                        };
                        let style = if selected {
                            Style::default()
                                .fg(theme.help_key)
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default()
                        };
                        lines.push(Line::styled(
                            format!(
                                "{marker} {} #{}{draft}  {}{local}",
                                safe_text(row.repository()),
                                row.number,
                                safe_text(&row.title)
                            ),
                            style,
                        ));
                    }
                }
            }
        }
        frame.render_widget(Clear, rect);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .title_bottom(footer)
            .border_style(Style::default().fg(theme.help_border))
            .style(Style::default().bg(theme.help_bg));
        if modal.detail {
            fetch_diagnostics::render_wrapped(frame, rect, block, lines);
        } else {
            frame.render_widget(Paragraph::new(lines).block(block), rect);
        }
    }
}

fn safe_text(value: &str) -> String {
    value
        .chars()
        .filter(|character| !character.is_control())
        .take(280)
        .collect()
}
