pub(crate) mod cli_status;
pub(crate) mod commit;
pub(crate) mod commit_files;
pub(crate) mod diff_format;
pub(crate) mod file_ops;
pub(crate) mod github;
pub(crate) mod graph;
pub(crate) mod graph_render;
pub(crate) mod head;
mod oid;
pub(crate) mod process;
mod repo;
pub(crate) mod repo_sort;
pub(crate) mod scanner;
pub(crate) mod stash;
pub(crate) mod status;
#[cfg(test)]
pub(crate) mod test_fixture;
pub(crate) mod worktree_ops;

pub(crate) use oid::ObjectId;
pub(crate) use repo::{
    RepoHandle, open_gix, open_gix_cached, open_gix_for_graph, open_index_or_empty,
    request_shutdown, shutdown_flag, status_thread_limit,
};

pub(crate) use head::INVALID_HEAD_PLACEHOLDER;

use std::io;
use std::sync::OnceLock;

/// Turn a process-spawn error into a user-facing string, special-casing a
/// missing `git` binary. Without this the status bar shows a raw
/// `No such file or directory (os error 2)`, which gives no hint that the
/// real problem is that `git` is not installed.
pub(crate) fn describe_spawn_error(e: &io::Error) -> String {
    if e.kind() == io::ErrorKind::NotFound {
        "git is not installed or not on PATH".to_string()
    } else {
        e.to_string()
    }
}

/// Fast `PATH` check for a `git` executable without spawning a subprocess.
/// Fast, no-subprocess check for whether `name` exists on `PATH`.
pub(crate) fn executable_on_path(name: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    executable_on_path_in(name, &path_var)
}

pub(crate) fn executable_on_path_in(name: &str, path_var: &std::ffi::OsStr) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::env::split_paths(path_var).any(|dir| {
            std::fs::metadata(dir.join(name))
                .is_ok_and(|meta| meta.is_file() && (meta.permissions().mode() & 0o111) != 0)
        })
    }
    #[cfg(windows)]
    {
        let pathext =
            std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string());
        let exts: Vec<&str> = pathext.split(';').filter(|ext| !ext.is_empty()).collect();
        std::env::split_paths(path_var).any(|dir| {
            dir.join(name).is_file()
                || exts
                    .iter()
                    .any(|ext| dir.join(format!("{name}{ext}")).is_file())
        })
    }
    #[cfg(not(any(unix, windows)))]
    {
        std::env::split_paths(path_var).any(|dir| dir.join(name).is_file())
    }
}

/// Fast, no-subprocess check for whether `git` exists on `PATH`.
///
/// Used at TUI startup to warn when `git` is missing without delaying the first
/// frame or spawning a child process on every launch.
pub(crate) fn git_on_path() -> bool {
    executable_on_path("git")
}

#[cfg(test)]
fn git_on_path_in(path_var: &std::ffi::OsStr) -> bool {
    executable_on_path_in("git", path_var)
}

/// Whether the `git` executable is available on PATH. Probed once (via
/// `git --version`) and cached for the process lifetime.
///
/// gitpane reads repo state in-process through gix, so a missing binary does not
/// stop it from running; it only disables the CLI-backed actions (fetch,
/// pull, submodule operations, and diffs).
pub(crate) fn git_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        std::process::Command::new("git")
            .arg("--version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    })
}

/// Skip CLI integration tests only when Git is missing. A broken installation
/// must fail the test instead of silently reducing coverage.
#[cfg(test)]
pub(crate) fn git_test_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    let available = *AVAILABLE.get_or_init(|| {
        match std::process::Command::new("git").arg("--version").output() {
            Ok(output) => {
                assert!(
                    output.status.success(),
                    "git --version failed ({}): {}",
                    output.status,
                    String::from_utf8_lossy(&output.stderr)
                );
                true
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => panic!("cannot execute git --version: {error}"),
        }
    });
    if !available {
        eprintln!(
            "skipping {}: git is not on PATH; install Git to run this integration test",
            std::thread::current()
                .name()
                .unwrap_or("Git integration test")
        );
    }
    available
}

/// The remote gitpane should treat as canonical for `repo` when nothing more
/// specific is configured: `origin` if present, else the lexicographically
/// first remote (stable even when config order is not).
pub(crate) fn preferred_remote_gix(repo: &gix::Repository) -> Option<String> {
    let config = repo.config_snapshot();
    let mut remotes: Vec<String> = repo
        .remote_names()
        .into_iter()
        .filter(|name| {
            let sub = Some(name.as_ref());
            config.string_by("remote", sub, "url").is_some()
                || config.string_by("remote", sub, "pushurl").is_some()
                || config.string_by("remote", sub, "fetch").is_some()
        })
        .filter_map(|r| std::str::from_utf8(r.as_ref()).ok().map(str::to_owned))
        .collect();
    if remotes.iter().any(|r| r == "origin") {
        return Some("origin".into());
    }
    remotes.sort();
    remotes.into_iter().next()
}

/// The explicit `<remote>` to append to a `git pull` / `git push` of `branch`
/// at `path`, or `None` when the command should run bare.
///
/// `None` covers two cases the caller treats identically (append nothing):
/// git can already resolve the destination itself: a configured upstream
/// (`branch.<name>.remote` + `.merge`), or for pushes `branch.<name>.pushRemote`
/// / `remote.pushDefault` (in which case a bare command also honors renamed
/// upstream branches that an explicit `<remote> <branch>` would break), or the
/// repo has no remotes at all and git gets to report that.
///
/// Explicit fallback order: the branch's own `branch.<name>.remote` when it
/// names a real remote (the user's intent even without a `.merge` ref), else
/// [`preferred_remote_gix`].
///
/// Blocking (opens the repo): call from `spawn_blocking`.
pub(crate) fn resolve_sync_remote(
    path: &std::path::Path,
    branch: &str,
    push: bool,
) -> Option<String> {
    let repo = open_gix(path).ok()?;
    let config = repo.config_snapshot();
    let branch_sub = Some(branch.into());
    let get_branch = |key: &str| {
        config
            .string_by("branch", branch_sub, key)
            .and_then(|value| std::str::from_utf8(value.as_ref()).ok().map(str::to_owned))
    };

    let upstream = get_branch("remote");
    let has_merge = get_branch("merge").is_some();
    let has_push_dest = push
        && (get_branch("pushRemote").is_some()
            || config.string_by("remote", None, "pushDefault").is_some());
    if (upstream.is_some() && has_merge) || has_push_dest {
        return None;
    }
    if let Some(remote) = upstream
        && repo
            .remote_names()
            .iter()
            .any(|name| **name == *remote.as_bytes())
    {
        return Some(remote);
    }
    preferred_remote_gix(&repo)
}

/// Keep repository and branch operands literal when selecting a sync remote.
pub(crate) fn sync_arguments(
    path: &std::path::Path,
    branch: &str,
    push: bool,
    mut args: Vec<String>,
) -> Vec<String> {
    if !branch.is_empty()
        && branch != "(no branch)"
        && branch != "HEAD"
        && let Some(remote) = resolve_sync_remote(path, branch, push)
    {
        args.extend(["--".into(), remote, branch.into()]);
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn assert_git_dependency_failure(directory: &std::path::Path, message: &str) {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "git::file_ops::tests::tracked_diff_includes_staged_and_unstaged_content_only_for_selected_file",
                "--nocapture",
            ])
            .env("PATH", directory)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(101));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(message), "{stderr}");
    }

    #[cfg(unix)]
    #[test]
    fn git_integration_tests_fail_when_git_exits_unsuccessfully() {
        let directory = tempfile::tempdir().unwrap();
        // The test harness rejects `--version`, providing an executable that
        // exits unsuccessfully without needing a shell or a Git installation.
        std::os::unix::fs::symlink(
            std::env::current_exe().unwrap(),
            directory.path().join("git"),
        )
        .unwrap();
        assert_git_dependency_failure(directory.path(), "git --version failed");
    }

    #[cfg(unix)]
    #[test]
    fn git_integration_tests_fail_when_git_is_not_executable() {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        let git = directory.path().join("git");
        std::fs::write(&git, "").unwrap();
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_git_dependency_failure(directory.path(), "cannot execute git --version");
    }

    #[cfg(unix)]
    #[test]
    fn hook_environment_cannot_redirect_repository_operations() {
        if !git_test_available() {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let repo = crate::git::test_fixture::TestRepo::init(directory.path());
        repo.clear_index();
        std::fs::write(directory.path().join("sentinel"), "preserve this checkout").unwrap();
        let snapshot = || {
            walkdir::WalkDir::new(directory.path())
                .into_iter()
                .map(Result::unwrap)
                .filter(|entry| entry.file_type().is_file())
                .map(|entry| {
                    let path = entry.into_path();
                    let contents = std::fs::read(&path).unwrap();
                    (path, contents)
                })
                .collect::<std::collections::BTreeMap<_, _>>()
        };
        let before = snapshot();
        let tests = [
            "git::file_ops::tests::selected_pattern_filename_does_not_change_other_files_or_index_entries",
            "git::file_ops::tests::deleting_untracked_pattern_filename_preserves_other_files",
            "git::file_ops::tests::rename_actions_update_both_paths_and_preserve_other_staged_changes",
            "git::file_ops::tests::selected_diff_excludes_other_pattern_matches_in_worktree_and_commit",
            "git::file_ops::tests::untracked_diff_reads_from_selected_repository",
            "git::file_ops::tests::tracked_diff_includes_staged_and_unstaged_content_only_for_selected_file",
            "git::file_ops::tests::discarding_staged_addition_before_first_commit_preserves_other_changes",
            "git::tests::pushing_to_a_flag_named_remote_cannot_force_divergent_history",
            "git::file_ops::tests::staging_rename_does_not_stage_a_recreated_source_file",
            "git::file_ops::tests::discarding_rename_refuses_to_overwrite_a_recreated_source",
            "git::file_ops::tests::discarding_rename_preserves_a_recreated_dangling_symlink",
            "app::launch::tests::configured_file_open_passes_file_to_editor_with_directory_cwd",
            "app::launch::tests::placement_picker_preserves_file_target_and_directory_cwd",
            "git::process::tests::run_git_op_capturing_registers_and_unregisters",
            "git::status::tests::refs::query_status_detects_commit_in_linked_worktree",
            "watcher::tests::watch_dirs_respects_gitignore",
        ];
        // Every injected path refers to this sacrificial repository. Even a
        // regression must never direct a test operation at the real checkout.
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .args(tests)
            .current_dir(directory.path())
            .env("GIT_DIR", repo.git_dir())
            .env("GIT_WORK_TREE", directory.path())
            .env("GIT_INDEX_FILE", repo.git_dir().join("index"))
            .env("GIT_COMMON_DIR", repo.git_dir())
            .env("GIT_OBJECT_DIRECTORY", repo.git_dir().join("objects"))
            .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
            .env_remove("GIT_PREFIX")
            .env_remove("GIT_NAMESPACE")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            snapshot() == before,
            "test operations modified the inherited repository\n{stdout}\n{stderr}"
        );
        assert!(output.status.success(), "{stdout}\n{stderr}");
        for name in tests {
            assert!(
                stdout.contains(&format!("test {name} ... ok")),
                "expected integration test did not pass: {name}\n{stdout}\n{stderr}"
            );
        }
    }

    #[test]
    fn describe_spawn_error_flags_missing_git() {
        let err = io::Error::new(io::ErrorKind::NotFound, "No such file or directory");
        assert_eq!(
            describe_spawn_error(&err),
            "git is not installed or not on PATH"
        );
    }

    #[test]
    fn describe_spawn_error_passes_through_other_errors() {
        let err = io::Error::new(io::ErrorKind::PermissionDenied, "permission denied");
        assert_eq!(describe_spawn_error(&err), "permission denied");
    }

    /// A pure-Rust temp repo with the given remotes configured (no `git` binary
    /// involved, so these tests never skip).
    fn repo_with_remotes(remotes: &[&str]) -> (tempfile::TempDir, test_fixture::TestRepo) {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = test_fixture::TestRepo::init(tmp.path());
        for (i, name) in remotes.iter().enumerate() {
            repo.add_remote(name, &format!("https://example.com/repo{i}.git"));
        }
        (tmp, repo)
    }

    #[test]
    fn sync_remote_prefers_origin_without_upstream() {
        let (tmp, _repo) = repo_with_remotes(&["origin", "gerrit"]);
        assert_eq!(
            resolve_sync_remote(tmp.path(), "main", false).as_deref(),
            Some("origin")
        );
    }

    #[test]
    fn pushing_to_a_flag_named_remote_cannot_force_divergent_history() {
        if !git_test_available() {
            return;
        }
        let tmp = tempfile::TempDir::new().unwrap();
        let local_path = tmp.path().join("local");
        let remote_path = tmp.path().join("remote");
        let repo = test_fixture::TestRepo::init(&local_path);
        let remote = test_fixture::TestRepo::init_bare(&remote_path);
        repo.set_head_symbolic("refs/heads/main");
        repo.set_config("push", None, "default", "current");
        for name in ["--force", "main"] {
            repo.add_remote(name, remote_path.to_str().unwrap());
        }
        let first = repo.commit_file("file", "first", "first");
        let remote_tip = repo.commit_file("file", "remote change", "remote change");
        let initial_push = process::git_command(&local_path)
            .args(["push", "--", "--force", "main"])
            .output()
            .unwrap();
        assert!(
            initial_push.status.success(),
            "{}",
            String::from_utf8_lossy(&initial_push.stderr)
        );
        repo.reset_hard(first);
        let local_tip =
            repo.commit_file("file", "divergent local change", "divergent local change");
        let args = sync_arguments(&local_path, "main", true, vec!["push".into()]);
        let output = process::git_command(&local_path)
            .args(args)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("rejected"));
        assert_eq!(remote.ref_oid("refs/heads/main"), Some(remote_tip));
        assert_eq!(repo.head_oid(), Some(local_tip));
    }

    #[test]
    fn sync_remote_uses_sole_remote_when_no_origin() {
        // Gerrit/mirror workspaces: no origin, a single `gerrit` remote.
        let (tmp, _repo) = repo_with_remotes(&["gerrit"]);
        assert_eq!(
            resolve_sync_remote(tmp.path(), "main", false).as_deref(),
            Some("gerrit")
        );
    }

    #[test]
    fn sync_remote_picks_first_lexicographic_without_origin() {
        let (tmp, _repo) = repo_with_remotes(&["zzz", "gerrit"]);
        // No origin → lexicographically first, not config order.
        assert_eq!(
            resolve_sync_remote(tmp.path(), "main", false).as_deref(),
            Some("gerrit")
        );
    }

    #[test]
    fn sync_remote_none_without_remotes() {
        let (tmp, _repo) = repo_with_remotes(&[]);
        assert_eq!(resolve_sync_remote(tmp.path(), "main", false), None);
    }

    #[test]
    fn sync_remote_defers_to_configured_upstream() {
        // Renamed upstream (local main tracking gerrit/master): a bare
        // `git pull` resolves it correctly; an explicit `gerrit main` would
        // fetch a nonexistent ref, so the resolver must return None.
        let (tmp, repo) = repo_with_remotes(&["origin", "gerrit"]);
        repo.set_branch_upstream("main", "gerrit", "refs/heads/master");
        assert_eq!(resolve_sync_remote(tmp.path(), "main", false), None);
        assert_eq!(resolve_sync_remote(tmp.path(), "main", true), None);
    }

    #[test]
    fn sync_remote_prefers_branch_remote_over_origin() {
        // Partial upstream (remote without a merge ref): still the user's
        // configured intent, so it beats the origin default.
        let (tmp, repo) = repo_with_remotes(&["origin", "gerrit"]);
        repo.set_config("branch", Some("main"), "remote", "gerrit");
        assert_eq!(
            resolve_sync_remote(tmp.path(), "main", false).as_deref(),
            Some("gerrit")
        );
    }

    #[test]
    fn sync_remote_defers_to_push_remote_only_for_push() {
        let (tmp, repo) = repo_with_remotes(&["origin", "gerrit"]);
        repo.set_config("branch", Some("main"), "pushremote", "gerrit");
        assert_eq!(resolve_sync_remote(tmp.path(), "main", true), None);
        // Pull ignores push config and still gets an explicit remote.
        assert_eq!(
            resolve_sync_remote(tmp.path(), "main", false).as_deref(),
            Some("origin")
        );
    }

    #[test]
    fn git_on_path_in_detects_executable_and_ignores_missing_or_directory() {
        let tmp = tempfile::TempDir::new().unwrap();
        let empty = tmp.path().join("empty");
        std::fs::create_dir(&empty).unwrap();
        assert!(!git_on_path_in(empty.as_os_str()));

        // A directory named `git` must not count as an executable binary.
        let dir_only = tmp.path().join("dir_only");
        std::fs::create_dir_all(dir_only.join("git")).unwrap();
        assert!(!git_on_path_in(dir_only.as_os_str()));

        let bin = tmp.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let non_exec = bin.join("git");
            std::fs::write(&non_exec, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&non_exec, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(!git_on_path_in(bin.as_os_str()));
            std::fs::set_permissions(&non_exec, std::fs::Permissions::from_mode(0o755)).unwrap();
            let joined = std::env::join_paths([&empty, &bin]).unwrap();
            assert!(git_on_path_in(&joined));
        }
        #[cfg(windows)]
        {
            std::fs::write(bin.join("git.exe"), b"").unwrap();
            let joined = std::env::join_paths([&empty, &bin]).unwrap();
            assert!(git_on_path_in(&joined));
        }
    }
}
