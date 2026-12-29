use crate::git::graph::{DiffStat, GraphFilters, GraphRow};
use crate::git::stash::StashSource;
use crate::git::status::RepoStatus;
use crate::repo_id::RepoId;

#[derive(Clone, Debug)]
pub(crate) enum Action {
    WorkflowLoaded(u64, crate::app::workflow::Page),
    FetchDiagnosticsLoaded(RepoId, &'static str),
    Tick,
    Render,
    Quit,
    Resize(u16, u16),
    SelectRepo(RepoId),
    SelectWorktree {
        repo_id: RepoId,
        worktree_path: std::path::PathBuf,
        worktree_branch: String,
    },
    /// Retarget the changes + graph panels onto a changed submodule's own repo.
    /// `sub_path` is the submodule's repo-relative path (the changed-files row).
    SelectSubmodule {
        repo_id: RepoId,
        sub_path: std::path::PathBuf,
    },
    /// Carries the result of a worktree status query back to the UI.
    WorktreeFilesLoaded {
        repo_id: RepoId,
        worktree_path: std::path::PathBuf,
        name: String,
        status: Box<RepoStatus>,
        /// Whether to diff this snapshot against the previous status and reload
        /// the commit graph on changes. False for the initial activation load,
        /// which already started `git_graph.load_repo` in parallel.
        check_graph: bool,
    },
    /// Releases the active-worktree refresh latch on error or task panic.
    WorktreeRefreshDone(std::path::PathBuf),
    RepoStatusUpdated {
        id: RepoId,
        status: RepoStatus,
    },
    RefreshAll,
    RefreshRepo(RepoId),
    /// Deferred watcher refresh fired after the per-repo cooldown expires.
    RefreshRepoAfterCooldown(RepoId),
    /// Fast local status poll (no spinner, no fetch)
    PollLocal,
    /// Remote fetch poll (no spinner)
    PollFetch,
    ShowGitGraph,
    /// Open the highlighted repo (or worktree) in a new tmux pane, or the
    /// configured `[open] command`. Resolves the selection in-app, like
    /// `ShowGitGraph`, so it carries no payload.
    OpenSelected,
    /// Open a specific repo/worktree by id (from the context menu), bound to the
    /// right-clicked row so an async row re-sort can't retarget it.
    OpenAt(RepoId),
    /// Review the highlighted repo/worktree's diff vs its base branch in a new
    /// tmux window, via the `[review] command` (default `git diff {base}...HEAD`).
    /// Resolves the selection in-app, so it carries no payload.
    ReviewSelected,
    /// Review a specific repo/worktree by id (from the context menu), bound to
    /// the right-clicked row.
    ReviewAt(RepoId),
    /// Run the user-defined keybinding at this index in `config.keybindings`
    /// against the selected repo/worktree. Sent by its bound key.
    RunKeybinding(usize),
    /// Open the branch-name input to create a new worktree for the given repo.
    OpenNewWorktree {
        repo_id: RepoId,
        open_after: bool,
    },
    /// Create a worktree for `repo` on a new branch `branch`
    /// (`git worktree add <dir> -b <branch>`).
    CreateWorktree {
        repo: std::path::PathBuf,
        branch: String,
        open_after: bool,
    },
    /// Result of creating a worktree; handled directly in `handle_action` so
    /// `open_after` can invoke `[open]` (including `Inline` and `Ask`) cleanly.
    WorktreeCreated {
        repo_id: RepoId,
        worktree_path: std::path::PathBuf,
        open_after: bool,
        result: Result<String, String>,
    },
    /// Resolve the highlighted worktree and open a confirmation to remove it.
    /// Sent by the `d` key on a worktree row.
    RemoveWorktreeSelected,
    /// Resolve a specific worktree by id (from the context menu) and confirm
    /// removal, bound to the right-clicked row rather than the selection.
    RemoveWorktreeAt(RepoId),
    /// Remove `worktree_path` from `repo` (`git worktree remove <path>`).
    RemoveWorktree {
        repo: std::path::PathBuf,
        worktree_path: std::path::PathBuf,
    },
    /// Live panes from the latest liveness probe; repos/worktrees whose path
    /// contains a pane cwd are marked live with its session/agent state.
    LiveSessionsLoaded(Result<Vec<crate::session::backends::LivePane>, String>),
    /// Result of the background Herdr desktop placement query.
    PlacementChoicesLoaded {
        generation: u64,
        result: Result<Vec<(String, String)>, String>,
    },
    /// The picker chose this value (a placement string, or a session name);
    /// the app routes it by its pending picker purpose.
    PickerChose(String),
    /// The picker was dismissed; drop the pending action.
    PickerCancel,
    /// Attach the tmux session(s) live in the selected repo/worktree via the
    /// `[goto] command` (default `tmux switch-client -t {session}`). One session
    /// goes directly; several open the picker. Triggered by the `G` key.
    GotoSessionSelected,
    /// Attach a named tmux session directly (from a context-menu "Attach
    /// <session>" item) via the `[goto] command`.
    GotoSession(String),
    /// Open the picker for the sessions live in this repo/worktree path
    /// (from the context-menu "Open active sessions…" item). Path-bound so it
    /// targets the clicked row, not the current selection.
    GotoSessionPicker(RepoId),
    /// Jump selection in the repository list to the next repo or worktree
    /// whose live session needs attention (`Blocked`, `Error`, or `Done`).
    JumpNextAttention,
    GraphLoaded {
        generation: u64,
        rows: Vec<GraphRow>,
    },
    GraphFilterBranchesLoaded {
        generation: u64,
        branches: Vec<String>,
    },
    DiffStatsLoaded {
        generation: u64,
        stats: Vec<(crate::git::ObjectId, DiffStat)>,
    },
    /// Open the graph filter overlay from a graph-row context click.
    OpenGraphFilters,
    OpenGraphContextMenu,
    OpenGraphCommitFiles,
    OpenGraphSearch,
    ToggleGraphCollapse,
    ExpandAllGraphBranches,
    CopyText(String),
    /// Replace graph filters and rebuild the graph from the selected refs.
    SetGraphFilters(GraphFilters),
    SetGraphFirstParent(bool),
    ResetGraphFilters,
    ShowContextMenu {
        id: RepoId,
        row: u16,
        col: u16,
        /// True when the right-clicked row is a worktree (vs a top-level repo),
        /// so the menu can offer worktree-specific items.
        is_worktree: bool,
    },
    HideContextMenu,
    CopyPath(RepoId),
    /// Right-click on a changed-file row: open the file context menu. `id` is the
    /// changed-files box's repo id (the parent repo, even for worktree files).
    ShowFileContextMenu {
        id: RepoId,
        path: std::path::PathBuf,
        row: u16,
        col: u16,
        staged: bool,
        unstaged: bool,
        is_untracked: bool,
        is_submodule: bool,
        conflicted: bool,
    },
    /// Review the selected repo/worktree diff in Leaf (`leaf diff --base`).
    ReviewInLeaf(RepoId),
    /// Open a file in the configured `[open]` command, or the OS default app.
    OpenFile(RepoId, std::path::PathBuf),
    /// Preview a changed file in Leaf (`leaf open` / `leaf browser --webkit`).
    PreviewInLeaf(RepoId, std::path::PathBuf),
    /// Diff a tracked modified image against `HEAD` in RexStage.
    DiffImageInRexStage(RepoId, std::path::PathBuf),
    OpenMergeTool(RepoId, std::path::PathBuf),
    /// Reveal a file in the OS file manager (Finder on macOS).
    RevealFile(RepoId, std::path::PathBuf),
    /// Copy a changed file's absolute path to the clipboard.
    CopyFilePath(RepoId, std::path::PathBuf),
    StageFile(RepoId, std::path::PathBuf),
    UnstageFile(RepoId, std::path::PathBuf),
    /// Prompt before discarding. The `bool` is `is_untracked` (delete vs restore).
    DiscardFile(RepoId, std::path::PathBuf, bool),
    /// Run the discard after the confirm dialog accepts.
    DiscardFileConfirmed(RepoId, std::path::PathBuf, bool),
    /// Open the commit box for the working tree the Changes panel shows.
    OpenCommitBox,
    /// Commit `message` in `id`'s checkout, staging every change first when
    /// `stage_all` is set.
    Commit {
        id: RepoId,
        message: String,
        stage_all: bool,
    },
    /// Commit result, including whether the index was empty.
    CommitFinished {
        id: RepoId,
        message: String,
        result: Result<crate::git::commit::CommitOutcome, String>,
    },
    GitPush(RepoId),
    GitPull(RepoId),
    GitPullRebase(RepoId),
    GitPullSubmodules(RepoId),
    GitSubmoduleUpdate(RepoId),
    GitSubmoduleSync(RepoId),
    GitSubmoduleUpdateLatest(RepoId),
    GitOpComplete {
        id: RepoId,
        message: String,
    },
    /// Emitted when a mutating git operation's guard drops (success, error, or panic).
    GitOpFinished(RepoId),
    ShowDiff(RepoId, std::path::PathBuf),
    DiffLoaded {
        generation: u64,
        content: String,
    },
    /// Open a stash's saved file list. The OID is the immutable identity; the
    /// label and summary are display-only.
    SelectStash {
        repo_id: RepoId,
        oid: String,
        label: String,
        summary: String,
    },
    /// Result of reading a stash snapshot. Applies only while the same
    /// `(repo_id, oid)` is still selected and `generation` is the latest list
    /// request, so A → B → A cannot resurrect the first visit's result.
    StashFilesLoaded {
        repo_id: RepoId,
        oid: String,
        generation: u64,
        result: Result<Vec<crate::components::file_list::StashFileEntry>, String>,
    },
    /// Read one file from a stash snapshot. `source` + `file.path` identify the
    /// file within the stash; `generation` rejects superseded requests.
    ShowStashDiff {
        repo_id: RepoId,
        oid: String,
        source: StashSource,
        path: std::path::PathBuf,
        generation: u64,
    },
    StashDiffLoaded {
        repo_id: RepoId,
        oid: String,
        path: std::path::PathBuf,
        generation: u64,
        result: Result<String, String>,
    },
    /// Leave the read-only stash preview and show the selected repo's working
    /// tree again.
    ExitStashView,
    GraphError {
        generation: u64,
        message: String,
    },
    /// A background graph build exited without sending `GraphLoaded`/`GraphError`
    /// (e.g. it panicked). Releases the `load_in_flight` latch for `generation`
    /// so the graph can rebuild on the next change instead of freezing.
    GraphLoadAborted {
        generation: u64,
    },
    ShowCommitFiles {
        repo_path: std::path::PathBuf,
        oid: String,
    },
    CommitFilesLoaded {
        generation: u64,
        oid: String,
        message: String,
        files: Vec<(String, String)>,
    },
    /// The graph's file highlight moved. The app waits out the debounce and
    /// answers with [`Action::CommitDiffSettled`], so walking a file list runs
    /// one diff for where the highlight lands, not one per row it passes.
    ScheduleCommitDiff {
        generation: u64,
    },
    /// The file highlight has been still for the debounce window; diff it unless
    /// `generation` has been superseded by a later move.
    CommitDiffSettled {
        generation: u64,
    },
    ShowCommitDiff {
        repo_path: std::path::PathBuf,
        oid: String,
        file_path: String,
    },
    CommitDiffLoaded {
        generation: u64,
        content: String,
    },
    OpenAddRepo,
    AddRepo(std::path::PathBuf),
    RemoveRepo(RepoId),
    /// Ask before removing: shows the confirm dialog that dispatches
    /// [`Action::RemoveRepo`] on accept.
    ConfirmRemoveRepo(RepoId),
    CycleSortOrder,
    /// Show or hide worktree creation times and remember the choice.
    ToggleWorktreeCreated,
    /// Show or hide worktree disk usage and remember the choice.
    ToggleWorktreeSize,
    /// Open the details of a worktree, or of the selected row.
    ShowWorktreeDetails(Option<std::path::PathBuf>),
    /// Measure a worktree, or all worktrees of a repository, again.
    MeasureWorktrees(std::path::PathBuf),
    /// A measurement thread returned.
    WorktreeMeasured {
        generation: u64,
        result: crate::worktree_details::usage::Measurement,
    },
    /// A measurement outlived its time budget without returning.
    WorktreeMeasurementStalled(u64),
    RescanRepos,
    /// Idempotent rescan triggered by FS events. Compares the discovered set
    /// against the current set and only mutates state on a diff. Unlike
    /// [`Action::RescanRepos`] this preserves `excluded_repos`, in-flight
    /// status queries, dirty-repo tracking, and the user's selection.
    DiscoverNewRepos,
    Error(String),
    UpdateAvailable(String),
    /// Clears the pending_status flag for a repo (sent on error paths)
    StatusQueryDone(RepoId),
    /// Open the in-app theme picker overlay.
    OpenThemePicker,
    /// Open the interface language picker.
    OpenLanguagePicker,
    /// The selection settled after debouncing; fetch GitHub data for it if due.
    /// The `u64` is the selection generation, so a stale fire is ignored.
    GithubSelectionSettled(u64),
    /// Result of a `gh` issue/PR fetch for `repo_id`. Applied only when
    /// `generation` still matches the repo's latest request (staleness latch).
    /// Result of resolving a repo's GitHub remote off the UI thread.
    GitHubRemoteResolved {
        repo_id: RepoId,
        gh_available: bool,
        owner_repo: Option<(String, String)>,
        force: bool,
    },
    GitHubFetched {
        repo_id: RepoId,
        generation: u64,
        result: Result<crate::git::github::GithubData, String>,
    },
    /// Open a URL in the OS browser (an issue/PR web link).
    OpenUrl(String),
    /// Cycle the GitHub panel's state filter (open → all → closed) and refetch.
    CycleGithubStateFilter,
    /// Load the body + comments of a github item into the panel's detail pane.
    /// `generation` latches out results for a superseded selection.
    ShowGithubItem {
        url: String,
        is_pr: bool,
        generation: u64,
    },
    /// Result of a [`Action::ShowGithubItem`] fetch.
    GithubItemLoaded {
        generation: u64,
        result: Result<crate::git::github::ItemDetail, String>,
    },
    /// Tasks panel lifecycle and detail actions.
    Tasks(TasksAction),
    /// Apply a theme transiently (live preview), no persistence.
    PreviewTheme(String),
    /// Apply a theme and write `theme = "<name>"` to the active config file.
    CommitTheme(String),
    /// Re-apply the theme that was active when the picker opened, then close.
    CancelThemePreview,
}

#[derive(Clone, Debug)]
pub(crate) enum TasksAction {
    SelectionSettled(u64),
    Fetched {
        repo_id: RepoId,
        generation: u64,
        result: Result<crate::tasks::TaskList, String>,
    },
    OpenDetail {
        repo_id: RepoId,
        id: String,
        generation: u64,
    },
    DetailLoaded {
        generation: u64,
        result: Result<Box<crate::tasks::TaskDetail>, String>,
    },
    CycleFilter,
    /// Instant launchpad (`w` in Tasks panel): claim task, create bound
    /// worktree, and launch agent (or jump to an existing bound worktree).
    WorkOnSelected {
        repo_id: RepoId,
        id: String,
        title: String,
        readiness: crate::tasks::TaskReadiness,
    },
    /// Completion of the background claim + worktree creation + `gitpaneTask`
    /// config write; handled in `handle_action` so the agent can launch with `&mut Tui`.
    WorkStarted {
        repo_id: RepoId,
        task_id: String,
        task_title: String,
        branch: String,
        worktree_path: std::path::PathBuf,
        result: Result<(), String>,
    },
    /// Bounded live foreground command + screen tail snapshots captured for
    /// active multiplexer panes matching the currently selected repository.
    ActivityTailsLoaded {
        repo_id: RepoId,
        generation: u64,
        probes: Vec<(String, crate::session::activity::PaneActivityProbe)>,
    },
    /// Real-time focused Rex block update pushed by `rex events`.
    RexFocusChanged(Option<String>),
    /// Real-time foreground process / `cwd` update pushed by `rex events`.
    RexPaneProcessChanged {
        block_id: String,
        cwd: Option<std::path::PathBuf>,
        foreground_name: Option<String>,
    },
    /// Real-time request to re-probe Rex live panes (e.g. OSC 7501 status changed).
    RexRefreshRequested,
    /// T3 Code thread snapshot for the repository selected when it started.
    T3Refreshed(Box<crate::app::T3Refresh>),
}

impl Action {
    /// Workspace file actions that mutate or open the on-disk working tree.
    /// A stash preview is a read-only snapshot, so dispatch refuses these even
    /// if a UI path (context menu, stale key, mouse click) emits one.
    pub(crate) fn is_workspace_file_action(&self) -> bool {
        matches!(
            self,
            Self::OpenFile(..)
                | Self::PreviewInLeaf(..)
                | Self::DiffImageInRexStage(..)
                | Self::OpenMergeTool(..)
                | Self::RevealFile(..)
                | Self::StageFile(..)
                | Self::UnstageFile(..)
                | Self::DiscardFile(..)
                | Self::DiscardFileConfirmed(..)
                | Self::ShowFileContextMenu { .. }
                | Self::OpenCommitBox
                | Self::Commit { .. }
        )
    }
}
