//! Terminal lines taken by list rows. Worktree rows grow by their detail
//! lines, so every mapping between screen lines and rows goes through here.

use ratatui::{layout::Rect, widgets::ListState};

use super::hierarchy::checkout_indent_nested;
use super::{DisplayRow, RepoList};

impl RepoList {
    /// Columns available inside the list border.
    fn list_width(&self) -> u16 {
        self.render_area.width.saturating_sub(2)
    }

    /// Indented detail lines of a worktree row; empty for every other row.
    pub(super) fn detail_lines(&self, row: DisplayRow, width: u16) -> Vec<String> {
        let DisplayRow::Worktree(repo, worktree) = row else {
            return Vec::new();
        };
        if !self.details.enabled() {
            return Vec::new();
        }
        let Some(wt) = self.repos[repo]
            .status
            .as_ref()
            .and_then(|status| status.worktree_info.get(worktree))
        else {
            return Vec::new();
        };
        // Align under the branch name, past the worktree and dirty markers.
        let indent = format!("{}    ", checkout_indent_nested(self.is_repo_nested(repo)));
        let room = usize::from(width).saturating_sub(indent.len());
        self.details
            .lines(wt, room)
            .into_iter()
            .map(|line| format!("{indent}{line}"))
            .collect()
    }

    pub(super) fn row_height(&self, index: usize, width: u16) -> usize {
        self.display_rows
            .get(index)
            .map_or(1, |row| 1 + self.detail_lines(*row, width).len())
    }

    /// Lines available for rows: inside the border, below the warning about
    /// missing roots.
    fn list_height(&self) -> usize {
        let taken = 2 + u16::from(!self.missing_roots.is_empty());
        usize::from(self.render_area.height.saturating_sub(taken))
    }

    /// The row shown `line` lines below the first visible one, and the line
    /// within that row. A row that does not fit whole is not drawn, so the
    /// blank lines left at the bottom belong to none.
    pub(super) fn row_at_line(&self, line: usize) -> Option<(usize, usize)> {
        let mut remaining = line;
        let mut room = self.list_height();
        for index in self.state.offset()..self.display_rows.len() {
            let height = self.row_height(index, self.list_width());
            room = room.checked_sub(height)?;
            if remaining < height {
                return Some((index, remaining));
            }
            remaining -= height;
        }
        None
    }

    /// Lines between the first visible row and `index`.
    pub(super) fn line_of_row(&self, index: usize) -> usize {
        (self.state.offset()..index)
            .map(|row| self.row_height(row, self.list_width()))
            .sum()
    }

    /// The furthest scroll position that still fills `height` lines.
    pub(super) fn last_offset(&self, height: usize) -> usize {
        if height == 0 {
            return self.display_rows.len();
        }
        let mut used = 0;
        let mut offset = self.display_rows.len();
        while offset > 0 {
            used += self.row_height(offset - 1, self.list_width());
            if used > height {
                break;
            }
            offset -= 1;
        }
        // A last row taller than the area must still be reachable.
        offset.min(self.display_rows.len().saturating_sub(1))
    }

    pub(super) fn window(
        &self,
        area: Rect,
        width: u16,
        state: &mut ListState,
    ) -> (std::ops::Range<usize>, ListState) {
        crate::components::list_viewport_window_by(
            self.display_rows.len(),
            |index| self.row_height(index, width),
            area,
            state,
        )
    }
}
