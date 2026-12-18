use super::RepoList;
use directories::ProjectDirs;
use std::path::{Path, PathBuf};

pub(super) struct Pane {
    file: PathBuf,
    last: Option<PathBuf>,
}

impl Pane {
    pub(super) fn restore(list: &mut RepoList) -> Option<Self> {
        let block = std::env::var("REX_BLOCK").ok()?;
        let dirs = ProjectDirs::from("", "", "gitpane")?;
        Self::open(dirs.data_local_dir(), &block, list)
    }

    fn open(root: &Path, block: &str, list: &mut RepoList) -> Option<Self> {
        let id = block.strip_prefix("block:")?;
        if id.len() != 36
            || !id.bytes().enumerate().all(|(i, byte)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    byte == b'-'
                } else {
                    byte.is_ascii_hexdigit()
                }
            })
        {
            return None;
        }
        let file = root.join("rex-selection").join(id);
        // Only select an existing row. A saved path never adds a repository.
        if let Ok(saved) = std::fs::read_to_string(&file)
            && let Some(index) = list
                .repos
                .iter()
                .position(|repo| repo.path == Path::new(&saved))
        {
            list.select_repo_row(index);
        }
        Some(Self {
            file,
            last: list.selected_repo().map(|repo| repo.path.clone()),
        })
    }

    pub(super) fn remember(&mut self, list: &RepoList) {
        let Some(repo) = list.selected_repo() else {
            return;
        };
        if self.last.as_ref() == Some(&repo.path) {
            return;
        }
        self.last = Some(repo.path.clone());
        if let Some(path) = repo.path.to_str()
            && let Err(error) = self.save(path)
        {
            tracing::warn!("Could not save Rex repository selection: {error}");
        }
    }

    fn save(&self, path: &str) -> std::io::Result<()> {
        use std::io::Write;
        let dir = self.file.parent().expect("selection file has a parent");
        std::fs::create_dir_all(dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        tmp.write_all(path.as_bytes())?;
        tmp.persist(&self.file)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const LEFT: &str = "block:00000000-0000-4000-8000-000000000001";
    const RIGHT: &str = "block:00000000-0000-4000-8000-000000000002";

    fn repos(paths: &[&str]) -> RepoList {
        RepoList::new(
            paths.iter().map(PathBuf::from).collect(),
            vec![],
            false,
            std::sync::Arc::new(crate::theme::Theme::default()),
        )
    }

    #[test]
    fn panes_restore_independent_paths_after_reordering() {
        let dir = tempfile::tempdir().unwrap();
        for (block, index) in [(LEFT, 1), (RIGHT, 2)] {
            let mut list = repos(&["first", "one/app", "two/app"]);
            let mut pane = Pane::open(dir.path(), block, &mut list).unwrap();
            list.select_repo_row(index);
            pane.remember(&list);
        }
        for (block, expected) in [(LEFT, "one/app"), (RIGHT, "two/app")] {
            let mut list = repos(&["other", "two/app", "one/app"]);
            Pane::open(dir.path(), block, &mut list).unwrap();
            assert_eq!(list.selected_repo().unwrap().path, Path::new(expected));
        }
    }

    #[test]
    fn missing_repositories_and_invalid_blocks_keep_default_selection() {
        let dir = tempfile::tempdir().unwrap();
        let mut list = repos(&["first", "gone"]);
        assert!(Pane::open(dir.path(), "block:../outside", &mut list).is_none());
        let mut pane = Pane::open(dir.path(), LEFT, &mut list).unwrap();
        list.select_repo_row(1);
        pane.remember(&list);
        let mut next = repos(&["other"]);
        Pane::open(dir.path(), LEFT, &mut next).unwrap();
        assert_eq!(next.selected_repo().unwrap().path, Path::new("other"));
        assert_eq!(next.repos.len(), 1);
    }
}
