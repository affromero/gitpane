//! Trust-gated `git` CLI read route for repository formats that `gix` does not
//! natively handle end-to-end (`extensions.refStorage=reftable`, sparse-index
//! `sdir` trees, and live `core.fsmonitor=true` daemons).

use std::path::Path;
use std::time::Duration;

use crate::git::head::FileStatusFlags;
use crate::git::process::run_git_op_bounded;

const CLI_STATUS_TIMEOUT: Duration = Duration::from_secs(30);

/// Why a repository routes status queries through the `git` CLI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CliFallbackReason {
    Reftable,
    SparseIndex,
    FsMonitor,
}

/// Detect whether `repo` should route status reads through the `git` CLI.
///
/// Only activates when the repository passes `gix`'s ownership/safe-directory
/// trust check (`Trust::Full`) and `git` is installed on `PATH`. Untrusted
/// repositories never spawn `git`.
pub(crate) fn fallback_reason(
    repo: &gix::Repository,
    index: Option<&gix::index::State>,
) -> Option<CliFallbackReason> {
    let reason = if crate::git::head::is_reftable_repo(repo) {
        CliFallbackReason::Reftable
    } else if index.is_some_and(gix::index::State::is_sparse) {
        CliFallbackReason::SparseIndex
    } else if repo.config_snapshot().boolean("core.fsmonitor") == Some(true) {
        CliFallbackReason::FsMonitor
    } else {
        return None;
    };
    if repo.git_dir_trust() != gix::sec::Trust::Full || !crate::git::git_available() {
        return None;
    }
    Some(reason)
}

/// Parsed branch header and file entries from `git status --porcelain=v2 -z --branch`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CliStatusReport {
    pub branch: String,
    pub head_oid: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub entries: Vec<CliStatusEntry>,
}

/// One parsed entry from `git status --porcelain=v2 -z`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CliStatusEntry {
    pub path: String,
    pub original_path: Option<String>,
    pub flags: FileStatusFlags,
    pub is_submodule: bool,
    pub is_untracked_dir: bool,
    pub is_intent_to_add: bool,
    pub is_copied: bool,
    pub conflict_stages: Option<(bool, bool, bool)>,
}

/// Query status for `repo_path` via `git --no-optional-locks --no-pager -c log.showSignature=false status --porcelain=v2 -z`.
pub(crate) fn query_cli_status(
    repo_path: &Path,
    recurse_untracked: bool,
    ignore_submodules: bool,
    include_ignored: bool,
    literal_paths: &[&Path],
) -> color_eyre::Result<CliStatusReport> {
    let mut args = vec![
        "--no-optional-locks".to_owned(),
        "--no-pager".to_owned(),
        "-c".to_owned(),
        "log.showSignature=false".to_owned(),
        "--literal-pathspecs".to_owned(),
        "status".to_owned(),
        "--porcelain=v2".to_owned(),
        "-z".to_owned(),
        "--branch".to_owned(),
        if recurse_untracked {
            "--untracked-files=all".to_owned()
        } else {
            "--untracked-files=normal".to_owned()
        },
    ];
    if ignore_submodules {
        args.push("--ignore-submodules=all".to_owned());
    }
    if include_ignored {
        args.push("--ignored=matching".to_owned());
    }
    if !literal_paths.is_empty() {
        args.push("--".to_owned());
        for path in literal_paths {
            let text = path
                .to_str()
                .ok_or_else(|| color_eyre::eyre::eyre!("path is not valid UTF-8"))?;
            args.push(text.to_owned());
        }
    }

    let output = run_git_op_bounded(repo_path, &args, CLI_STATUS_TIMEOUT)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(color_eyre::eyre::eyre!("git status failed: {stderr}"));
    }
    Ok(parse_porcelain_v2_z(&output.stdout))
}

/// Parse the NUL-delimited output of `git status --porcelain=v2 -z --branch`.
pub(crate) fn parse_porcelain_v2_z(bytes: &[u8]) -> CliStatusReport {
    let mut report = CliStatusReport {
        branch: "(no branch)".to_owned(),
        ..CliStatusReport::default()
    };
    let mut parts = bytes.split(|&b| b == 0);
    while let Some(raw) = parts.next() {
        if raw.is_empty() {
            continue;
        }
        let record = String::from_utf8_lossy(raw);
        if let Some(rest) = record.strip_prefix("# ") {
            parse_branch_header(rest, &mut report);
        } else if let Some(rest) = record.strip_prefix("1 ") {
            if let Some(entry) = parse_ordinary_entry(rest) {
                report.entries.push(entry);
            }
        } else if let Some(rest) = record.strip_prefix("2 ") {
            let orig = parts
                .next()
                .map(|b| String::from_utf8_lossy(b).into_owned());
            if let Some(entry) = parse_rename_entry(rest, orig) {
                report.entries.push(entry);
            }
        } else if let Some(rest) = record.strip_prefix("u ") {
            if let Some(entry) = parse_unmerged_entry(rest) {
                report.entries.push(entry);
            }
        } else if let Some(path) = record.strip_prefix("? ") {
            let is_dir = path.ends_with('/');
            report.entries.push(CliStatusEntry {
                path: path.to_owned(),
                original_path: None,
                flags: FileStatusFlags::WT_NEW,
                is_submodule: false,
                is_untracked_dir: is_dir,
                is_intent_to_add: false,
                is_copied: false,
                conflict_stages: None,
            });
        } else if let Some(path) = record.strip_prefix("! ") {
            report.entries.push(CliStatusEntry {
                path: path.to_owned(),
                original_path: None,
                flags: FileStatusFlags::IGNORED,
                is_submodule: false,
                is_untracked_dir: path.ends_with('/'),
                is_intent_to_add: false,
                is_copied: false,
                conflict_stages: None,
            });
        }
    }
    report
}

fn parse_branch_header(header: &str, report: &mut CliStatusReport) {
    if let Some(oid) = header.strip_prefix("branch.oid ") {
        if oid != "(initial)" {
            report.head_oid = Some(oid.to_owned());
        }
    } else if let Some(head) = header.strip_prefix("branch.head ") {
        report.branch = if head == "(detached)" {
            "HEAD".to_owned()
        } else {
            head.to_owned()
        };
    } else if let Some(ab) = header.strip_prefix("branch.ab ") {
        let mut tokens = ab.split_whitespace();
        if let (Some(ahead), Some(behind)) = (tokens.next(), tokens.next()) {
            report.ahead = ahead.trim_start_matches('+').parse().unwrap_or(0);
            report.behind = behind.trim_start_matches('-').parse().unwrap_or(0);
        }
    }
}

fn xy_to_flags(xy: &str) -> (FileStatusFlags, bool, bool) {
    let mut bytes = xy.bytes();
    let x = bytes.next().unwrap_or(b'.');
    let y = bytes.next().unwrap_or(b'.');
    let mut flags = FileStatusFlags::CURRENT;
    let mut copied = false;
    match x {
        b'A' => flags |= FileStatusFlags::INDEX_NEW,
        b'M' => flags |= FileStatusFlags::INDEX_MODIFIED,
        b'D' => flags |= FileStatusFlags::INDEX_DELETED,
        b'R' => flags |= FileStatusFlags::INDEX_RENAMED,
        b'C' => {
            flags |= FileStatusFlags::INDEX_NEW;
            copied = true;
        }
        b'T' => flags |= FileStatusFlags::INDEX_TYPECHANGE,
        _ => {}
    }
    match y {
        b'A' => flags |= FileStatusFlags::WT_NEW,
        b'M' => flags |= FileStatusFlags::WT_MODIFIED,
        b'D' => flags |= FileStatusFlags::WT_DELETED,
        b'R' => flags |= FileStatusFlags::WT_RENAMED,
        b'T' => flags |= FileStatusFlags::WT_TYPECHANGE,
        _ => {}
    }
    let intent_to_add = x == b'.' && y == b'A';
    (flags, intent_to_add, copied)
}

fn parse_ordinary_entry(rest: &str) -> Option<CliStatusEntry> {
    // Format: <XY> <sub> <mH> <mI> <mW> <hH> <hI> <path>
    let mut parts = rest.splitn(8, ' ');
    let xy = parts.next()?;
    let sub = parts.next()?;
    let m_h = parts.next()?;
    let m_i = parts.next()?;
    let _m_w = parts.next()?;
    let _h_h = parts.next()?;
    let _h_i = parts.next()?;
    let path = parts.next()?;
    let (flags, is_intent_to_add, is_copied) = xy_to_flags(xy);
    let is_submodule = sub.starts_with('S') || m_h == "160000" || m_i == "160000";
    Some(CliStatusEntry {
        path: path.to_owned(),
        original_path: None,
        flags,
        is_submodule,
        is_untracked_dir: false,
        is_intent_to_add,
        is_copied,
        conflict_stages: None,
    })
}

fn parse_rename_entry(rest: &str, original_path: Option<String>) -> Option<CliStatusEntry> {
    // Format: <XY> <sub> <mH> <mI> <mW> <hH> <hI> <Xscore> <path>
    let mut parts = rest.splitn(9, ' ');
    let xy = parts.next()?;
    let sub = parts.next()?;
    let m_h = parts.next()?;
    let m_i = parts.next()?;
    let _m_w = parts.next()?;
    let _h_h = parts.next()?;
    let _h_i = parts.next()?;
    let _score = parts.next()?;
    let path = parts.next()?;
    let (flags, is_intent_to_add, is_copied) = xy_to_flags(xy);
    let is_submodule = sub.starts_with('S') || m_h == "160000" || m_i == "160000";
    Some(CliStatusEntry {
        path: path.to_owned(),
        original_path,
        flags,
        is_submodule,
        is_untracked_dir: false,
        is_intent_to_add,
        is_copied,
        conflict_stages: None,
    })
}

fn parse_unmerged_entry(rest: &str) -> Option<CliStatusEntry> {
    // Format: <XY> <sub> <m1> <m2> <m3> <mW> <h1> <h2> <h3> <path>
    let mut parts = rest.splitn(10, ' ');
    let _xy = parts.next()?;
    let sub = parts.next()?;
    let m1 = parts.next()?;
    let m2 = parts.next()?;
    let m3 = parts.next()?;
    let _mw = parts.next()?;
    let _h1 = parts.next()?;
    let _h2 = parts.next()?;
    let _h3 = parts.next()?;
    let path = parts.next()?;
    let is_submodule = sub.starts_with('S') || m1 == "160000" || m2 == "160000" || m3 == "160000";
    Some(CliStatusEntry {
        path: path.to_owned(),
        original_path: None,
        flags: FileStatusFlags::CONFLICTED,
        is_submodule,
        is_untracked_dir: false,
        is_intent_to_add: false,
        is_copied: false,
        conflict_stages: Some((m1 != "000000", m2 != "000000", m3 != "000000")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_porcelain_v2_z_branch_ordinary_rename_conflict_and_untracked() {
        let payload = concat!(
            "# branch.oid 0123456789abcdef0123456789abcdef01234567\0",
            "# branch.head main\0",
            "# branch.upstream origin/main\0",
            "# branch.ab +3 -1\0",
            "1 M. N... 100644 100644 100644 aaaa bbbb src/lib.rs\0",
            "2 R. N... 100644 100644 100644 aaaa bbbb R100 new name.txt\0old name.txt\0",
            "u UU N... 100644 100644 100644 100644 h1 h2 h3 conflict.txt\0",
            "? dir/\0",
            "! ignored.log\0",
        );
        let parsed = parse_porcelain_v2_z(payload.as_bytes());
        assert_eq!(parsed.branch, "main");
        assert_eq!(
            parsed.head_oid.as_deref(),
            Some("0123456789abcdef0123456789abcdef01234567")
        );
        assert_eq!((parsed.ahead, parsed.behind), (3, 1));
        assert_eq!(parsed.entries.len(), 5);
        assert_eq!(parsed.entries[0].path, "src/lib.rs");
        assert!(parsed.entries[0].flags.is_index_modified());
        assert_eq!(parsed.entries[1].path, "new name.txt");
        assert_eq!(
            parsed.entries[1].original_path.as_deref(),
            Some("old name.txt")
        );
        assert!(parsed.entries[1].flags.is_index_renamed());
        assert_eq!(parsed.entries[2].path, "conflict.txt");
        assert!(parsed.entries[2].flags.is_conflicted());
        assert_eq!(parsed.entries[2].conflict_stages, Some((true, true, true)));
        assert_eq!(parsed.entries[3].path, "dir/");
        assert!(parsed.entries[3].is_untracked_dir);
        assert_eq!(parsed.entries[4].path, "ignored.log");
        assert!(parsed.entries[4].flags.contains(FileStatusFlags::IGNORED));
    }

    #[test]
    fn sparse_index_repository_triggers_cli_fallback_and_reads_status() {
        if !crate::git::git_test_available() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let git = |args: &[&str]| {
            let output = crate::git::process::git_command(root)
                .args([
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=test@example.invalid",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init", "-b", "main"]);
        std::fs::create_dir_all(root.join("a")).unwrap();
        std::fs::create_dir_all(root.join("b")).unwrap();
        std::fs::write(root.join("a/keep.txt"), "keep\n").unwrap();
        std::fs::write(root.join("b/sparse.txt"), "sparse\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-m", "initial"]);
        git(&["sparse-checkout", "init", "--cone", "--sparse-index"]);
        git(&["sparse-checkout", "set", "a"]);

        let repo = crate::git::open_gix(root).unwrap();
        let index = crate::git::open_index_or_empty(&repo).unwrap();
        assert_eq!(
            fallback_reason(&repo, Some(&index)),
            Some(CliFallbackReason::SparseIndex)
        );
        std::fs::write(root.join("a/keep.txt"), "changed\n").unwrap();
        let report = query_cli_status(root, false, false, false, &[]).unwrap();
        assert_eq!(report.branch, "main");
        assert_eq!(report.entries.len(), 1);
        assert_eq!(report.entries[0].path, "a/keep.txt");
        assert!(report.entries[0].flags.is_wt_modified());

        let status =
            crate::git::status::query_status(root, &crate::config::SubmoduleConfig::default())
                .unwrap();
        assert_eq!(status.branch, "main");
        assert!(status.is_dirty);
        assert!(
            status
                .files
                .iter()
                .any(|f| f.path == std::path::Path::new("a/keep.txt"))
        );
    }

    #[test]
    fn reftable_repository_routes_status_through_cli_fallback_when_git_supports_reftable() {
        if !crate::git::git_test_available() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let init = crate::git::process::git_command(root)
            .args(["init", "--ref-format=reftable", "-b", "main"])
            .output()
            .unwrap();
        if !init.status.success() {
            eprintln!(
                "skipping reftable test: installed git does not support --ref-format=reftable"
            );
            return;
        }
        std::fs::write(root.join("note.txt"), "hello\n").unwrap();
        for args in [
            ["add", "note.txt"].as_slice(),
            [
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-m",
                "initial",
            ]
            .as_slice(),
        ] {
            let output = crate::git::process::git_command(root)
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        std::fs::write(root.join("note.txt"), "modified\n").unwrap();
        let repo = crate::git::open_gix(root).unwrap();
        assert_eq!(
            fallback_reason(&repo, None),
            Some(CliFallbackReason::Reftable)
        );
        let status =
            crate::git::status::query_status(root, &crate::config::SubmoduleConfig::default())
                .unwrap();
        assert_eq!(status.branch, "main");
        assert!(status.head_oid.is_some());
        assert!(status.is_dirty);
        assert!(
            status
                .files
                .iter()
                .any(|f| f.path == std::path::Path::new("note.txt"))
        );
    }
}
