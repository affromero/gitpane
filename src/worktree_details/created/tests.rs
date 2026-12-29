use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use super::{Created, CreationFacts, parse_log_line};
use crate::git::process::git_command;

const NOW: i64 = 2_000_000_000;
const TOLERANCE: u64 = 60;

fn facts(file: Option<i64>, log: Option<i64>, creation: bool) -> CreationFacts {
    CreationFacts {
        file_time: file,
        registration: None,
        log_time: log,
        log_is_creation: creation,
        folder_time: None,
    }
}

#[test]
fn classification_trusts_the_log_only_when_the_worktree_files_agree() {
    let cases = [
        (
            "matching record",
            facts(Some(1000), Some(1001), true),
            Created::Recorded(1001),
        ),
        (
            "log expired or disabled",
            facts(Some(1000), None, false),
            Created::Estimated(1000),
        ),
        (
            "later entry after expiry",
            facts(Some(1000), Some(9000), false),
            Created::Estimated(1000),
        ),
        (
            "later entry shaped like a creation",
            facts(Some(1000), Some(9000), true),
            Created::Estimated(1000),
        ),
        (
            "record older than the files: copy or clock override",
            facts(Some(9000), Some(1000), true),
            Created::Uncertain {
                log: 1000,
                file: 9000,
            },
        ),
        (
            "activity older than the files",
            facts(Some(9000), Some(1000), false),
            Created::Uncertain {
                log: 1000,
                file: 9000,
            },
        ),
        (
            "no worktree file time",
            facts(None, Some(1000), true),
            Created::Unknown,
        ),
        (
            "file time in the future",
            facts(Some(NOW + 3600), None, false),
            Created::Unknown,
        ),
        (
            "future log is ignored",
            facts(Some(1000), Some(NOW + 3600), true),
            Created::Estimated(1000),
        ),
    ];
    for (name, input, expected) in cases {
        assert_eq!(input.classify(TOLERANCE, NOW), expected, "{name}");
    }
}

#[test]
fn only_a_zero_to_commit_entry_without_a_message_is_a_creation_record() {
    let zero = "0".repeat(40);
    let oid = "a".repeat(40);
    let line = |old: &str, new: &str, message: &str| {
        format!("{old} {new} A U Thor <a@example.com> 1700000000 +0800{message}\n")
    };
    let cases = [
        (line(&zero, &oid, ""), true),
        (line(&zero, &oid, "\t"), true),
        (line(&zero, &oid, "\tcommit (initial): first"), false),
        (line(&zero, &oid, "\treset: moving to HEAD"), false),
        (line(&oid, &oid, ""), false),
        (line(&zero, &zero, ""), false),
    ];
    for (input, creation) in cases {
        assert_eq!(
            parse_log_line(input.as_bytes()),
            Some((1_700_000_000, creation)),
            "{input:?}"
        );
    }
    // A truncated line has no terminator and must not be parsed.
    assert_eq!(
        parse_log_line(line(&zero, &oid, "").trim_end().as_bytes()),
        None
    );
    assert_eq!(parse_log_line(b"garbage\n"), None);
}

fn git(path: &Path, args: &[&str]) {
    let output = git_command(path)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(["-c", "core.logAllRefUpdates=true"])
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "commit.gpgsign=false",
        ])
        .env_remove("GIT_COMMITTER_DATE")
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A repository with one linked worktree, plus its admin directory.
fn linked_worktree(temp: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let repo = temp.join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("file"), "x").unwrap();
    git(&repo, &["add", "file"]);
    // An old commit date proves the answer is not the commit's time.
    let output = git_command(&repo)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "commit.gpgsign=false",
        ])
        .env("GIT_COMMITTER_DATE", "2001-01-01T00:00:00Z")
        .args(["commit", "-q", "-m", "old"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let linked = temp.join("linked");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "topic",
            linked.to_str().unwrap(),
        ],
    );
    let admin = repo.join(".git").join("worktrees").join("linked");
    (repo, linked, admin)
}

fn now() -> i64 {
    super::epoch_secs(std::time::SystemTime::now()).unwrap()
}

#[test]
fn a_real_worktree_reports_its_add_time_and_keeps_it_after_a_move() {
    if !crate::git::git_test_available() {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let before = now();
    let (repo, linked, admin) = linked_worktree(temp.path());
    let after = now();

    let read = CreationFacts::read(&admin, &linked);
    let Created::Recorded(created) = read.classify(TOLERANCE, after) else {
        panic!("expected a Git record, got {read:?}");
    };
    // Git truncates to seconds and may use a coarser clock than the test.
    assert!((before - 1..=after + 1).contains(&created), "{created}");

    let moved = temp.path().join("moved");
    git(
        &repo,
        &[
            "worktree",
            "move",
            linked.to_str().unwrap(),
            moved.to_str().unwrap(),
        ],
    );
    assert_eq!(
        CreationFacts::read(&admin, &moved).classify(TOLERANCE, now()),
        Created::Recorded(created)
    );
}

#[test]
#[cfg(unix)]
fn a_symlink_in_place_of_the_reflog_is_ignored() {
    let temp = tempfile::tempdir().unwrap();
    let admin = temp.path();
    std::fs::create_dir(admin.join("logs")).unwrap();
    let file = admin.join("other");
    let line = format!(
        "{} {} Demo <demo@example.com> 1500000000 +0000\n",
        "0".repeat(40),
        "a".repeat(40)
    );
    std::fs::write(&file, line).unwrap();
    std::os::unix::fs::symlink(file, admin.join("logs/HEAD")).unwrap();
    assert_eq!(CreationFacts::read(admin, admin).log_time, None);
}

#[test]
fn without_the_log_the_file_time_is_only_an_estimate() {
    if !crate::git::git_test_available() {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let (_, linked, admin) = linked_worktree(temp.path());
    std::fs::remove_dir_all(admin.join("logs")).unwrap();
    let stamp = UNIX_EPOCH + Duration::from_secs(1_500_000_000);
    std::fs::File::options()
        .write(true)
        .open(admin.join("commondir"))
        .unwrap()
        .set_modified(stamp)
        .unwrap();

    assert_eq!(
        CreationFacts::read(&admin, &linked).classify(TOLERANCE, now()),
        Created::Estimated(1_500_000_000)
    );
    std::fs::remove_file(admin.join("commondir")).unwrap();
    assert_eq!(
        CreationFacts::read(&admin, &linked).classify(TOLERANCE, now()),
        Created::Unknown
    );
}
