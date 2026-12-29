//! In-app interface language picker.

use super::*;
use crate::i18n::{self, t};

impl App {
    pub(super) fn open_language_picker(&mut self) {
        let mut choices = vec![(t!("language.auto").to_string(), i18n::AUTO.to_string())];
        choices.extend(
            i18n::LOCALES
                .iter()
                .map(|locale| (locale.name.to_string(), locale.tag.to_string())),
        );
        self.pending_pick = Some(PendingPick::Language);
        self.picker.show(t!("language.title"), choices);
        let follows_system = self
            .config
            .effective_language()
            .trim()
            .eq_ignore_ascii_case(i18n::AUTO);
        self.picker.select_value(if follows_system {
            i18n::AUTO
        } else {
            i18n::active_tag()
        });
    }

    /// Switch the interface language now and remember it in config.toml.
    pub(super) fn commit_language(&mut self, language: &str) -> Result<()> {
        let mut config = self.config.clone();
        config.runtime_language_override = None;
        config.ui.language = language.to_string();
        if let Err(error) = config.save() {
            self.success_message = None;
            self.error_message = Some((t!("common.save_failed", error = error), Instant::now()));
            return Ok(());
        }
        let repos_changed = config.pinned_repos != self.config.pinned_repos
            || config.excluded_repos != self.config.excluded_repos;
        self.config = config;
        self.error_message = None;
        i18n::set_language(language);
        // Text built before the switch would otherwise stay in the old language.
        self.hover_hint = None;
        self.tasks.panel.relocalize();
        self.github_panel.relocalize();
        self.apply_t3_markers();
        self.refresh_live_activity(false);
        let name = i18n::LOCALES
            .iter()
            .find(|locale| locale.tag == i18n::active_tag())
            .map_or(language, |locale| locale.name);
        self.success_message = Some((t!("language.changed", name = name), Instant::now()));
        // Saving merges repo changes made by other running instances.
        if repos_changed {
            self.handle_repo_admin(Action::DiscoverNewRepos)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
