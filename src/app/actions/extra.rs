use super::super::*;

/// How long the graph's file highlight must sit still before its diff is read.
/// Walking the file list is a per-row `Repository::open` plus a tree-to-tree
/// diff, so only the row the user lands on is worth paying for.
const COMMIT_DIFF_DEBOUNCE: Duration = Duration::from_millis(200);

impl App {
    pub(in crate::app) fn handle_action_rest(&mut self, action: Action) -> Result<()> {
        if self.file_list.is_stash() && action.is_workspace_file_action() {
            self.action_tx.send(Action::Error(
                "Stash preview is read-only; return to the working tree to change files"
                    .to_string(),
            ))?;
            return Ok(());
        }
        match action {
            Action::RepoStatusUpdated { ref id, ref status } => {
                self.pending_status.remove(id);
                self.last_refresh.insert(id.clone(), Instant::now());
                let is_dirty = self.dirty_repos.remove(id);
                if let Some(idx) = self.repo_list.resolve_index(id) {
                    let graph_changed = graph_status_changed(
                        self.repo_list.repos[idx].status.as_ref(),
                        status,
                        self.git_graph.graph_options.branch_filter,
                    );
                    let selection = self.repo_list.selected_row_id();
                    let had_changes = self.repo_list.repos[idx]
                        .status
                        .as_ref()
                        .is_some_and(|s| s.is_dirty);
                    let status_clone = status.clone();
                    self.repo_list.update_status(idx, status_clone);
                    if matches!(
                        selection,
                        Some(crate::components::repo_list::RowId::Submodule(_, _))
                    ) && selection != self.repo_list.selected_row_id()
                        && let Some(action) = self.repo_list.emit_selection_action()
                    {
                        self.action_tx.send(action)?;
                    }
                    // A stash preview follows its OID: renumbering refreshes
                    // the label, deletion falls back to the working tree.
                    self.reconcile_stash_preview();

                    // A graph-relevant change invalidates the cached snapshot
                    // even when this repo isn't selected, so switching to it
                    // later rebuilds from disk instead of resurrecting stale
                    // rows.
                    if graph_changed {
                        self.git_graph
                            .invalidate_repo(&self.repo_list.repos[idx].path);
                    }

                    // Skip when a worktree
                    // is being viewed — its files come from WorktreeFilesLoaded,
                    // not the parent repo's status.
                    if self.repo_list.selected_index() == Some(idx)
                        && self.active_worktree.is_none()
                        && !self.file_list.is_stash()
                    {
                        let entry = &self.repo_list.repos[idx];
                        let name = entry.name.clone();
                        let repo_id = id.clone();
                        let files = entry
                            .status
                            .as_ref()
                            .map(|s| s.files.clone())
                            .unwrap_or_default();
                        self.file_list.set_files(files, &name, repo_id);
                        if let Some(action) = self.file_list.refresh_diff() {
                            self.action_tx.send(action)?;
                        }

                        if graph_changed {
                            if self.git_graph.has_detail() {
                                self.git_graph.set_needs_reload();
                            } else {
                                let path = entry.path.clone();
                                self.git_graph.load_repo(path, &name);
                            }
                        }
                    }
                    // Last: a re-sort moves rows, so `idx` is stale after it.
                    self.resort_after_status(had_changes, status.is_dirty);
                }
                if is_dirty {
                    self.schedule_refresh(id);
                }
            }
            Action::StashFilesLoaded {
                repo_id,
                oid,
                generation,
                result,
            } => {
                // A late load may only land on the snapshot that is still
                // displayed and on the latest request for it. Switching repo,
                // worktree, or stash drops it; returning to the same stash
                // bumps the generation, so the first visit cannot land here.
                if self
                    .file_list
                    .accepts_stash_files(&repo_id, &oid, generation)
                {
                    match &result {
                        Ok(files) => {
                            self.file_list.set_stash_files(files.clone());
                            if let Some(action) = self.file_list.refresh_diff() {
                                self.action_tx.send(action)?;
                            }
                        }
                        Err(message) => {
                            self.file_list.set_stash_error(message.clone());
                            self.action_tx
                                .send(Action::Error(format!("Stash preview: {message}")))?;
                        }
                    }
                }
            }
            Action::GotoSessionSelected => {
                self.goto_session_selected()?;
            }
            Action::GotoSession(ref session) => {
                self.goto_session(session);
            }
            Action::GotoSessionPicker(ref id) => {
                self.attach_sessions_for(&id.0)?;
            }
            Action::GraphLoaded { generation, rows } => {
                if generation == self.git_graph.current_generation() {
                    self.git_graph.set_rows(rows);
                }
            }
            Action::GraphFilterBranchesLoaded {
                generation,
                branches,
            } => {
                if generation == self.git_graph.current_generation() {
                    self.git_graph.set_filter_branches(branches);
                }
            }
            Action::DiffStatsLoaded { generation, stats } => {
                if generation == self.git_graph.current_generation() {
                    self.git_graph.set_diff_stats(stats);
                }
            }
            Action::GraphError {
                generation,
                ref message,
            } => {
                // Drop stale errors so a failed build from a previous
                // repo/generation can't clobber the current graph.
                if generation == self.git_graph.current_generation() {
                    self.git_graph.set_error(message.clone());
                }
            }
            Action::GraphLoadAborted { generation } => {
                if generation == self.git_graph.current_generation() {
                    self.git_graph.abort_load();
                }
            }
            Action::OpenGraphFilters => {
                self.graph_filter_picker.show(
                    self.git_graph.filters(),
                    self.git_graph.filter_branches(),
                    self.git_graph.filter_authors(),
                    self.git_graph.first_parent(),
                );
            }
            Action::OpenGraphContextMenu => {
                if let Some((full_hash, short_hash, message)) =
                    self.git_graph.selected_commit_menu_data()
                {
                    self.graph_filter_picker.visible = false;
                    self.graph_context_menu.show(
                        full_hash,
                        short_hash,
                        message,
                        self.git_graph.first_parent(),
                        self.git_graph.can_toggle_selected_branch(),
                    );
                } else {
                    // Empty graph (e.g. a `none` branch filter): per-commit
                    // actions are meaningless, so jump straight to the filter
                    // picker — the graph must never become unreachable.
                    self.graph_context_menu.hide();
                    self.graph_filter_picker.show(
                        self.git_graph.filters(),
                        self.git_graph.filter_branches(),
                        self.git_graph.filter_authors(),
                        self.git_graph.first_parent(),
                    );
                }
            }
            Action::OpenGraphCommitFiles => {
                if let Some(action) = self.git_graph.open_selected_commit_files() {
                    self.action_tx.send(action)?;
                }
            }
            Action::OpenGraphSearch => {
                self.git_graph.open_search();
            }
            Action::ToggleGraphCollapse => self.git_graph.toggle_selected_branch(),
            Action::ExpandAllGraphBranches => self.git_graph.expand_all(),
            Action::SetGraphFilters(filters) => {
                self.git_graph.set_filters(filters);
            }
            Action::SetGraphFirstParent(enabled) => {
                self.git_graph.set_first_parent(enabled);
            }
            Action::ResetGraphFilters => {
                self.git_graph
                    .set_filters(crate::git::graph::GraphFilters::default());
                self.git_graph.set_first_parent(false);
            }
            Action::ShowContextMenu {
                ref id,
                row,
                col,
                is_worktree,
            } => {
                let live_sessions =
                    crate::session::liveness::live_sessions(&id.0, self.repo_list.live_panes());
                if let Some(target) = self.repo_list.resolve_target(id) {
                    self.context_menu.show(
                        id.clone(),
                        col,
                        row,
                        crate::components::context_menu::MenuContext {
                            ahead: target.ahead,
                            behind: target.behind,
                            has_submodules: target.has_submodules,
                            is_worktree,
                            live_sessions,
                            goto_command: self.config.goto.command.clone(),
                            mux: self.mux,
                        },
                    );
                }
            }
            Action::HideContextMenu => {
                self.context_menu.hide();
            }
            Action::ShowFileContextMenu {
                ref id,
                ref path,
                row,
                col,
                staged,
                unstaged,
                is_untracked,
                is_submodule,
                conflicted,
            } => {
                // Resolve only for submodule rows: every other right-click
                // skips the canonicalize syscall and the repo-list scan.
                let submodule_repo = is_submodule
                    .then(|| {
                        let abs = self
                            .file_op_dir(id)
                            .unwrap_or_else(|| id.0.clone())
                            .join(path);
                        let abs = abs.canonicalize().unwrap_or(abs);
                        self.repo_list
                            .repos
                            .iter()
                            .find(|r| r.path == abs)
                            .map(|r| RepoId(r.path.clone()))
                    })
                    .flatten();
                self.context_menu.show_file(
                    id.clone(),
                    col,
                    row,
                    crate::components::context_menu::FileMenuContext {
                        path: path.clone(),
                        directory: self.file_op_dir(id).unwrap_or_else(|| id.0.clone()),
                        staged,
                        unstaged,
                        is_untracked,
                        is_submodule,
                        conflicted,
                        submodule_repo,
                    },
                );
            }
            Action::RevealFile(ref id, ref path) => {
                self.reveal_file_external(id, path);
            }
            Action::DiscardFile(ref id, ref path, is_untracked) => {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.to_string_lossy().into_owned());
                let message = if is_untracked {
                    format!("Delete untracked '{name}'? This cannot be undone.")
                } else {
                    format!("Discard changes to '{name}'? This cannot be undone.")
                };
                self.confirm_dialog.show(
                    message,
                    Action::DiscardFileConfirmed(id.clone(), path.clone(), is_untracked),
                );
            }
            Action::StageFile(ref id, ref path)
            | Action::UnstageFile(ref id, ref path)
            | Action::DiscardFileConfirmed(ref id, ref path, _) => {
                if let Some(dir) = self.file_op_dir(id) {
                    use crate::git::file_ops::FileOperation;
                    let operation = match action {
                        Action::StageFile(..) => FileOperation::Stage,
                        Action::UnstageFile(..) => FileOperation::Unstage,
                        Action::DiscardFileConfirmed(_, _, true) => FileOperation::DeleteUntracked,
                        Action::DiscardFileConfirmed(_, _, false) => FileOperation::Discard,
                        _ => unreachable!(),
                    };
                    self.spawn_file_op(dir, id.clone(), path.clone(), operation);
                }
            }
            Action::CopyFilePath(ref id, ref path) => {
                if let Some(abs) = self.file_op_dir(id).map(|d| d.join(path)) {
                    let path_str = abs.to_string_lossy().to_string();
                    use std::io::Write;
                    let encoded = base64_encode(path_str.as_bytes());
                    let _ = write!(std::io::stdout(), "\x1b]52;c;{}\x1b\\", encoded);
                    let _ = std::io::stdout().flush();
                }
            }
            Action::CopyPath(ref id) => {
                if let Some(target) = self.repo_list.resolve_target(id) {
                    let path_str = target.exec_path.to_string_lossy().to_string();
                    use std::io::Write;
                    let encoded = base64_encode(path_str.as_bytes());
                    let _ = write!(std::io::stdout(), "\x1b]52;c;{}\x1b\\", encoded);
                    let _ = std::io::stdout().flush();
                }
            }
            Action::GitPush(ref id)
            | Action::GitPull(ref id)
            | Action::GitPullRebase(ref id)
            | Action::GitPullSubmodules(ref id) => {
                if let Some(target) = self.repo_list.resolve_target(id) {
                    let branch = target.branch.clone();
                    // Subcommand only; the remote and branch are resolved
                    // inside the blocking thread (reading the repo's remotes
                    // is I/O) so the command targets the right remote even
                    // when the workspace has no `origin` (e.g. Gerrit).
                    let git_op: Vec<String> = match action {
                        Action::GitPush(_) => vec!["push".into()],
                        Action::GitPull(_) => vec!["pull".into()],
                        Action::GitPullRebase(_) => {
                            vec!["pull".into(), "--rebase".into()]
                        }
                        Action::GitPullSubmodules(_) => {
                            vec!["pull".into(), "--recurse-submodules".into()]
                        }
                        _ => unreachable!(),
                    };
                    // The op runs in `exec_path` (the worktree's own
                    // directory when a worktree is targeted) but the
                    // parent repo's row shows the spinner and is
                    // refreshed afterward.
                    let parent_id = RepoId(self.repo_list.repos[target.parent_index].path.clone());
                    self.repo_list.repos[target.parent_index].git_op = true;
                    let path = target.exec_path.clone();
                    let is_push = matches!(action, Action::GitPush(_));
                    let tx = self.action_tx.clone();
                    // Created before scheduling: a quit processed between
                    // scheduling and closure start must still see the op in
                    // flight — the counter gates the run loop's exit.
                    let guard = GitOpGuard::new(parent_id.clone(), tx.clone());
                    tokio::task::spawn_blocking(move || {
                        // Resolve the remote here (blocking I/O) and append
                        // `<remote> <branch>` so pull/push work without an
                        // upstream configured. Runs bare when git can resolve
                        // the destination itself (configured upstream / push
                        // remote) or the repo has no remote. `"HEAD"` is the
                        // git2 shorthand for a detached HEAD — no branch to
                        // sync, so run bare and let git report it.
                        let git_args = crate::git::sync_arguments(&path, &branch, is_push, git_op);
                        let output = crate::git::process::run_git_op_capturing(&path, &git_args);
                        match output {
                            Ok(o) if o.status.success() => {
                                guard.complete();
                                let _ = tx.send(Action::GitOpComplete {
                                    id: parent_id,
                                    message: format!("git {} succeeded", git_args.join(" ")),
                                });
                            }
                            Ok(o) => {
                                guard.complete();
                                let stderr = String::from_utf8_lossy(&o.stderr);
                                let first_line = stderr
                                    .lines()
                                    .find(|l| !l.trim().is_empty())
                                    .unwrap_or("unknown error")
                                    .trim();
                                let _ = tx.send(Action::Error(format!(
                                    "git {} failed: {}",
                                    git_args.join(" "),
                                    first_line
                                )));
                                let _ = tx.send(Action::RefreshRepo(parent_id));
                            }
                            Err(e) => {
                                guard.complete();
                                let _ = tx.send(Action::Error(format!(
                                    "git {} failed: {}",
                                    git_args.join(" "),
                                    crate::git::describe_spawn_error(&e)
                                )));
                                let _ = tx.send(Action::RefreshRepo(parent_id));
                            }
                        }
                    });
                }
            }
            Action::GitSubmoduleUpdate(ref id)
            | Action::GitSubmoduleSync(ref id)
            | Action::GitSubmoduleUpdateLatest(ref id) => {
                if let Some(idx) = self.repo_list.resolve_index(id) {
                    let entry = &mut self.repo_list.repos[idx];
                    let git_args: Vec<String> = match action {
                        Action::GitSubmoduleUpdate(_) => {
                            ["submodule", "update", "--init", "--recursive"]
                                .iter()
                                .map(|s| s.to_string())
                                .collect()
                        }
                        Action::GitSubmoduleSync(_) => ["submodule", "sync"]
                            .iter()
                            .map(|s| s.to_string())
                            .collect(),
                        Action::GitSubmoduleUpdateLatest(_) => {
                            // foreach runs the command through sh, so the
                            // subshell picks each submodule's own remote
                            // instead of a hard-coded `origin` (absent in
                            // Gerrit/mirror workspaces): the branch's
                            // configured upstream remote when set, else the
                            // first listed remote (detached HEAD makes the
                            // config lookup fail and take the fallback).
                            [
                                "submodule",
                                "foreach",
                                "git pull \"$(git config --get branch.$(git symbolic-ref -q --short HEAD).remote 2>/dev/null || git remote | head -n1)\" HEAD",
                            ]
                            .iter()
                            .map(|s| s.to_string())
                            .collect()
                        }
                        _ => unreachable!(),
                    };
                    entry.git_op = true;
                    let path = entry.path.clone();
                    let repo_id = id.clone();
                    let tx = self.action_tx.clone();
                    // Pre-scheduling for the same quit-race reason as above.
                    let guard = GitOpGuard::new(repo_id.clone(), tx.clone());
                    tokio::task::spawn_blocking(move || {
                        let output = crate::git::process::run_git_op_capturing(&path, &git_args);
                        match output {
                            Ok(o) if o.status.success() => {
                                guard.complete();
                                let _ = tx.send(Action::GitOpComplete {
                                    id: repo_id,
                                    message: format!("git {} succeeded", git_args.join(" ")),
                                });
                            }
                            Ok(o) => {
                                guard.complete();
                                let stderr = String::from_utf8_lossy(&o.stderr);
                                let first_line = stderr
                                    .lines()
                                    .find(|l| !l.trim().is_empty())
                                    .unwrap_or("unknown error")
                                    .trim();
                                let _ = tx.send(Action::Error(format!(
                                    "git {} failed: {}",
                                    git_args.join(" "),
                                    first_line
                                )));
                                let _ = tx.send(Action::RefreshRepo(repo_id));
                            }
                            Err(e) => {
                                guard.complete();
                                let _ = tx.send(Action::Error(format!(
                                    "git {} failed: {}",
                                    git_args.join(" "),
                                    crate::git::describe_spawn_error(&e)
                                )));
                                let _ = tx.send(Action::RefreshRepo(repo_id));
                            }
                        }
                    });
                }
            }
            Action::GitOpComplete {
                ref id,
                ref message,
            } => {
                self.success_message = Some((message.clone(), Instant::now()));
                self.action_tx.send(Action::RefreshRepo(id.clone()))?;
                // The parent refresh updates the list row's ahead/behind.
                // A worktree's changes panel is fed only by
                // WorktreeFilesLoaded, so if a worktree of this repo is
                // the active selection, refresh it now instead of
                // waiting for the next local poll.
                if self
                    .active_worktree
                    .as_ref()
                    .is_some_and(|aw| aw.repo_id == *id)
                {
                    self.refresh_active_worktree();
                }
            }
            Action::ShowDiff(ref id, ref file_path) => {
                let Some(diff_gen) = self.file_list.start_diff(id, file_path) else {
                    return Ok(());
                };
                if let Some(idx) = self.repo_list.resolve_index(id) {
                    let entry = &self.repo_list.repos[idx];
                    let active = self.active_worktree.as_ref().filter(|aw| aw.repo_id == *id);
                    let submodules = active
                        .map(|aw| aw.submodules.as_slice())
                        .or_else(|| entry.status.as_ref().map(|s| s.submodules.as_slice()));
                    let sub_info = submodules
                        .and_then(|modules| modules.iter().find(|sm| sm.path == *file_path));

                    if let Some(sub) = sub_info {
                        let repo_path = active.map_or(&entry.path, |aw| &aw.path).clone();
                        let sub_path = file_path.clone();
                        let old_oid = sub.head_oid.clone().unwrap_or_default();
                        let new_oid = sub.workdir_oid.clone().unwrap_or_default();
                        let sub_state = sub.state.clone();
                        let tx = self.action_tx.clone();
                        tokio::task::spawn_blocking(move || {
                            let conflict = git2::Repository::open(&repo_path)
                                .map_err(color_eyre::Report::from)
                                .and_then(|repo| {
                                    crate::git::file_ops::conflict_diff(&repo, &sub_path)
                                });
                            if let Some(result) = conflict.transpose() {
                                let content = result
                                    .unwrap_or_else(|error| format!("Failed to get diff: {error}"));
                                let _ = tx.send(Action::DiffLoaded {
                                    generation: diff_gen,
                                    content,
                                });
                                return;
                            }
                            let submodule_abs = repo_path.join(&sub_path);
                            let short_old = if old_oid.len() >= 7 {
                                &old_oid[..7]
                            } else {
                                &old_oid
                            };
                            let short_new = if new_oid.len() >= 7 {
                                &new_oid[..7]
                            } else {
                                &new_oid
                            };

                            // Dirty submodule (local uncommitted changes): show git diff
                            // Modified submodule (pointer changed): show commit log
                            let pointer_changed =
                                !old_oid.is_empty() && !new_oid.is_empty() && old_oid != new_oid;
                            let use_diff = sub_state
                                == Some(crate::git::status::SubmoduleState::Dirty)
                                || !pointer_changed;

                            if use_diff {
                                let label = match sub_state {
                                    Some(crate::git::status::SubmoduleState::Dirty) => {
                                        "uncommitted changes"
                                    }
                                    Some(crate::git::status::SubmoduleState::Uninitialized) => {
                                        "not initialized"
                                    }
                                    Some(crate::git::status::SubmoduleState::Modified) => {
                                        "modified"
                                    }
                                    None => "unpushed",
                                };
                                let header = format!(
                                    "Submodule {} ({})\n{}\n",
                                    sub_path.display(),
                                    label,
                                    "─".repeat(40),
                                );
                                let output = crate::git::process::git_command(&submodule_abs)
                                    .args(["diff", "HEAD"])
                                    .output();
                                let body = match crate::git::process::output_text(output) {
                                    Ok(text) => {
                                        if text.is_empty() {
                                            // Fallback: show status
                                            let status_out = crate::git::process::output_text(
                                                crate::git::process::git_command(&submodule_abs)
                                                    .args(["status", "--short"])
                                                    .output(),
                                            );
                                            let status_out = match status_out {
                                                Ok(text) => text,
                                                Err(error) => {
                                                    let _ =
                                                        tx.send(Action::Error(error.to_string()));
                                                    return;
                                                }
                                            };
                                            if status_out.is_empty() {
                                                "(no changes detected)".to_string()
                                            } else {
                                                status_out
                                            }
                                        } else {
                                            text
                                        }
                                    }
                                    Err(e) => {
                                        let _ = tx.send(Action::Error(format!(
                                            "Failed to get submodule diff: {e}"
                                        )));
                                        return;
                                    }
                                };
                                let _ = tx.send(Action::DiffLoaded {
                                    generation: diff_gen,
                                    content: format!("{}{}", header, body),
                                });
                            } else {
                                // Pointer changed: show commit log between old and new
                                let header = format!(
                                    "Submodule {} → {}\n{}\n",
                                    short_old,
                                    short_new,
                                    "─".repeat(40),
                                );
                                let range = format!("{}..{}", old_oid, new_oid);
                                let output = crate::git::process::git_command(&submodule_abs)
                                    .args(["log", "--oneline", "--graph", &range])
                                    .output();
                                let body = match crate::git::process::output_text(output) {
                                    Ok(text) => {
                                        if text.is_empty() {
                                            "(no commits in range)".to_string()
                                        } else {
                                            text
                                        }
                                    }
                                    Err(e) => {
                                        let _ = tx.send(Action::Error(format!(
                                            "Failed to get submodule log: {e}"
                                        )));
                                        return;
                                    }
                                };
                                let _ = tx.send(Action::DiffLoaded {
                                    generation: diff_gen,
                                    content: format!("{}{}", header, body),
                                });
                            }
                        });
                    } else {
                        // Use worktree path for diffs when a worktree is selected
                        let path = self
                            .active_worktree
                            .as_ref()
                            .filter(|aw| aw.repo_id == *id)
                            .map(|aw| aw.path.clone())
                            .unwrap_or_else(|| entry.path.clone());
                        let fp = file_path.clone();
                        let tx = self.action_tx.clone();
                        tokio::task::spawn_blocking(move || {
                            let content = crate::git::file_ops::diff(&path, &fp)
                                .unwrap_or_else(|error| format!("Failed to get diff: {error}"));
                            let _ = tx.send(Action::DiffLoaded {
                                generation: diff_gen,
                                content,
                            });
                        });
                    }
                }
            }
            Action::DiffLoaded {
                generation,
                ref content,
            } => {
                if generation == self.file_list.diff_generation() {
                    self.file_list.set_diff(content.clone());
                }
            }
            Action::ShowStashDiff {
                repo_id,
                oid,
                source,
                path,
                generation,
            } => {
                // The row click already claimed this generation and path. Any
                // newer selection or diff request makes it stale.
                if self
                    .file_list
                    .start_stash_diff(&repo_id, &oid, &path, generation)
                    .is_none()
                {
                    return Ok(());
                }
                let Some(idx) = self.repo_list.resolve_index(&repo_id) else {
                    return Ok(());
                };
                let repo_path = self.repo_list.repos[idx].path.clone();
                let tx = self.action_tx.clone();
                let file_key = path.to_string_lossy().into_owned();
                tokio::task::spawn_blocking(move || {
                    let result = super::stash::load_stash_diff(&repo_path, &oid, source, &file_key)
                        .map_err(|error| error.to_string());
                    let _ = tx.send(Action::StashDiffLoaded {
                        repo_id,
                        oid,
                        path,
                        generation,
                        result,
                    });
                });
            }
            Action::StashDiffLoaded {
                repo_id,
                oid,
                path,
                generation,
                result,
            } => {
                if !self
                    .file_list
                    .accepts_stash_diff(&repo_id, &oid, &path, generation)
                {
                    return Ok(());
                }
                match &result {
                    Ok(content) => self.file_list.set_diff(content.clone()),
                    Err(message) => self
                        .file_list
                        .set_diff(format!("Failed to load stash diff: {message}")),
                }
            }
            Action::ShowCommitFiles {
                ref repo_path,
                ref oid,
            } => {
                let detail_gen = self.git_graph.current_detail_generation();
                let path = repo_path.clone();
                let oid = oid.clone();
                let tx = self.action_tx.clone();
                tokio::task::spawn_blocking(move || {
                    match crate::git::commit_files::list_commit_files(&path, &oid) {
                        Ok((message, files)) => {
                            let _ = tx.send(Action::CommitFilesLoaded {
                                generation: detail_gen,
                                oid,
                                message,
                                files,
                            });
                        }
                        Err(e) => {
                            let _ = tx
                                .send(Action::Error(format!("Failed to list commit files: {}", e)));
                        }
                    }
                });
            }
            Action::CommitFilesLoaded {
                generation,
                ref oid,
                ref message,
                ref files,
            } => {
                if generation == self.git_graph.current_detail_generation()
                    && let Some(action) =
                        self.git_graph
                            .set_commit_files(oid.clone(), message.clone(), files.clone())
                {
                    self.action_tx.send(action)?;
                }
            }
            Action::ScheduleCommitDiff { generation } => {
                let tx = self.action_tx.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(COMMIT_DIFF_DEBOUNCE).await;
                    let _ = tx.send(Action::CommitDiffSettled { generation });
                });
            }
            Action::CommitDiffSettled { generation } => {
                if let Some(action) = self.git_graph.commit_diff_settled(generation) {
                    self.action_tx.send(action)?;
                }
            }
            Action::ShowCommitDiff {
                ref repo_path,
                ref oid,
                ref file_path,
            } => {
                let detail_gen = self.git_graph.current_detail_generation();
                let path = repo_path.clone();
                let oid = oid.clone();
                let fp = file_path.clone();
                let tx = self.action_tx.clone();
                tokio::task::spawn_blocking(
                    move || match crate::git::commit_files::commit_file_diff(&path, &oid, &fp) {
                        Ok(diff) => {
                            let _ = tx.send(Action::CommitDiffLoaded {
                                generation: detail_gen,
                                content: diff,
                            });
                        }
                        Err(e) => {
                            let _ =
                                tx.send(Action::Error(format!("Failed to get commit diff: {}", e)));
                        }
                    },
                );
            }
            Action::CommitDiffLoaded {
                generation,
                ref content,
            } => {
                if generation == self.git_graph.current_detail_generation() {
                    self.git_graph.set_commit_diff(content.clone());
                }
            }
            Action::OpenAddRepo
            | Action::AddRepo(_)
            | Action::RemoveRepo(_)
            | Action::ConfirmRemoveRepo(_)
            | Action::CycleSortOrder
            | Action::RescanRepos
            | Action::DiscoverNewRepos => self.handle_repo_admin(action)?,
            Action::OpenCommitBox | Action::Commit { .. } | Action::CommitFinished { .. } => {
                self.handle_commit(action)?
            }
            Action::UpdateAvailable(ref version) => {
                self.update_version = Some(version.clone());
            }
            Action::FetchDiagnosticsLoaded(id, outcome) => {
                self.fetch_diagnostics_loaded(id, outcome)?
            }
            Action::GithubSelectionSettled(generation) => {
                self.github_selection_settled(generation);
            }
            Action::WorkflowLoaded(generation, page) => self.workflow_loaded(generation, page),
            Action::GitHubFetched {
                repo_id,
                generation,
                result,
            } => {
                self.github_fetched(repo_id, generation, result);
            }
            Action::OpenUrl(ref url) => {
                #[cfg(windows)]
                self.os_open_windows(std::path::PathBuf::from(url), "github");
                #[cfg(not(windows))]
                {
                    let opener = if cfg!(target_os = "macos") {
                        "open"
                    } else {
                        "xdg-open"
                    };
                    let cwd =
                        std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("/"));
                    self.os_open(vec![opener.to_string(), url.clone()], cwd, "github");
                }
            }
            Action::ShowGithubItem {
                url,
                is_pr,
                generation,
            } => {
                let tx = self.action_tx.clone();
                tokio::task::spawn_blocking(move || {
                    let result = crate::git::github::fetch_detail(&url, is_pr);
                    let _ = tx.send(Action::GithubItemLoaded { generation, result });
                });
            }
            Action::GithubItemLoaded { generation, result } => {
                self.github_panel.set_detail(generation, result);
            }
            Action::CycleGithubStateFilter => {
                self.cycle_github_state_filter();
            }
            Action::Error(ref msg) => {
                tracing::error!("{}", msg);
                // Sanitize: single line, max 120 chars for status bar
                let clean: String = msg
                    .chars()
                    .map(|c| if c == '\n' { ' ' } else { c })
                    .collect();
                let truncated = if clean.chars().count() > 120 {
                    format!("{}...", clean.chars().take(117).collect::<String>())
                } else {
                    clean
                };
                self.error_message = Some((truncated, Instant::now()));
            }
            Action::OpenThemePicker => {
                let env = crate::config::RealEnv;
                let dirs = self.config.theme_dirs(&env);
                let themes = discover_all_theme_names(&dirs);
                let current_name = self.config.effective_theme_name().to_string();
                let current_theme = self.theme.clone();
                self.theme_picker.show(themes, &current_name, current_theme);
            }
            Action::PreviewTheme(name) => {
                let env = crate::config::RealEnv;
                let dirs = self.config.theme_dirs(&env);
                match load_theme(&name, &dirs) {
                    Ok(t) => {
                        self.apply_theme(Arc::new(t));
                        // Preview routes through the session
                        // override so unrelated saves do not pin
                        // the previewed name to disk.
                        self.config.runtime_theme_override = Some(name);
                    }
                    Err(e) => {
                        tracing::warn!("theme preview failed: {e}");
                    }
                }
            }
            Action::CommitTheme(name) => {
                let env = crate::config::RealEnv;
                let dirs = self.config.theme_dirs(&env);
                match load_theme(&name, &dirs) {
                    Ok(t) => {
                        self.apply_theme(Arc::new(t));
                        // Commit is explicit: drop the runtime
                        // override and promote the choice to the
                        // persisted field.
                        self.config.runtime_theme_override = None;
                        self.config.theme_name = name.clone();
                        if let Err(e) = self.config.save() {
                            tracing::warn!("failed to persist theme: {e}");
                            self.error_message =
                                Some((format!("save failed: {e}"), Instant::now()));
                        } else {
                            self.success_message = Some((format!("theme: {name}"), Instant::now()));
                            self.handle_repo_admin(Action::DiscoverNewRepos)?;
                        }
                    }
                    Err(e) => {
                        self.error_message =
                            Some((format!("theme commit failed: {e}"), Instant::now()));
                    }
                }
                self.theme_picker.hide();
            }
            Action::CancelThemePreview => {
                // Restore the captured Arc<Theme> snapshot byte-for-
                // byte so cancel works even if the original theme
                // name no longer loads.
                if let Some(theme_snapshot) = self.theme_picker.original_theme() {
                    self.apply_theme(theme_snapshot);
                }
                // Re-establish the original override state. If the
                // captured "current" matches the persisted name,
                // there was no runtime override before the picker
                // opened; otherwise a `--theme` override was active.
                let original = self.theme_picker.original_name();
                match original {
                    Some(name) if name == self.config.theme_name => {
                        self.config.runtime_theme_override = None;
                    }
                    Some(name) => {
                        self.config.runtime_theme_override = Some(name);
                    }
                    None => {
                        self.config.runtime_theme_override = None;
                    }
                }
                self.theme_picker.hide();
            }
            _ => {
                let _ = self.repo_list.update(action)?;
            }
        }
        Ok(())
    }
}
