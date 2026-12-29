use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{Limits, Measurement, Root, Target, Unavailable, Usage, scan};

const LIMITS: Limits = Limits {
    time_budget: Duration::from_secs(60),
    max_entries: 100_000,
};
/// Larger than any file system block, so counts are distinguishable from
/// directory overhead.
const BIG: usize = 1 << 20;

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    admin: PathBuf,
    outside: PathBuf,
}

fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let [root, admin, outside] = ["root", "admin", "outside"].map(|name| {
        let path = base.join(name);
        fs::create_dir(&path).unwrap();
        path
    });
    Fixture {
        _temp: temp,
        root,
        admin,
        outside,
    }
}

impl Fixture {
    fn target(&self) -> Target {
        Target {
            root: self.root.clone(),
            admin_dir: self.admin.clone(),
            exclude: Vec::new(),
        }
    }

    fn usage(&self) -> Usage {
        measured(&self.target())
    }
}

// Exercise the filesystem walk independently of Git registration checks.
fn measure(target: &Target, limits: Limits, stop: &mut dyn FnMut(&Path) -> bool) -> Measurement {
    match Root::resolve(&target.root) {
        Ok(root) => scan(root, target, limits, stop),
        Err(reason) => Measurement::Unavailable(reason),
    }
}

fn measured(target: &Target) -> Usage {
    match measure(target, LIMITS, &mut |_| false) {
        Measurement::Measured(usage) => usage,
        other => panic!("expected a measurement, got {other:?}"),
    }
}

/// Incompressible enough that the file system allocates it.
fn write(path: &Path, len: usize) {
    let data: Vec<u8> = (0..len).map(|i| (i * 31 % 251) as u8).collect();
    fs::write(path, data).unwrap();
}

/// At least `count` big files, and less than one more.
fn holds(bytes: u64, count: u64) -> bool {
    bytes >= count * BIG as u64 && bytes < (count + 1) * BIG as u64
}

#[test]
fn counts_every_file_and_keeps_private_git_data_separate() {
    let fx = fixture();
    fs::create_dir_all(fx.root.join("target/debug")).unwrap();
    write(&fx.root.join("tracked"), BIG);
    write(&fx.root.join("target/debug/ignored"), BIG);
    write(&fx.admin.join("index"), BIG);

    let usage = fx.usage();

    assert!(holds(usage.working_bytes, 2), "{usage:?}");
    assert!(holds(usage.admin_bytes.unwrap(), 1), "{usage:?}");
    assert!(!usage.issues.any(), "{usage:?}");
}

#[test]
fn an_unusable_admin_directory_does_not_hide_the_working_files() {
    let fx = fixture();
    write(&fx.root.join("file"), BIG);
    let mut target = fx.target();
    target.admin_dir = fx.outside.join("absent");

    let usage = measured(&target);

    assert!(holds(usage.working_bytes, 1));
    assert_eq!(usage.admin_bytes, None);
}

#[cfg(unix)]
#[test]
fn links_are_counted_as_links_and_never_followed() {
    let fx = fixture();
    write(&fx.outside.join("big"), BIG);
    std::os::unix::fs::symlink(&fx.outside, fx.root.join("directory-link")).unwrap();
    std::os::unix::fs::symlink(fx.outside.join("big"), fx.root.join("file-link")).unwrap();
    std::os::unix::fs::symlink(&fx.root, fx.root.join("loop")).unwrap();
    std::os::unix::fs::symlink("nowhere", fx.root.join("dangling")).unwrap();

    let usage = fx.usage();

    assert!(holds(usage.working_bytes, 0), "{usage:?}");
    assert!(!usage.issues.any(), "{usage:?}");
}

#[cfg(unix)]
#[test]
fn a_directory_swapped_for_a_link_mid_walk_is_not_followed() {
    let fx = fixture();
    write(&fx.outside.join("big"), BIG);
    let queued = fx.root.join("queued");
    fs::create_dir(&queued).unwrap();
    let outside = fx.outside.clone();
    let mut swapped = false;

    // The walk announces `queued` after listing its parent and before reading
    // it, which is exactly the window a concurrent replacement would use.
    let result = measure(&fx.target(), LIMITS, &mut |directory| {
        if directory.ends_with("queued") && !swapped {
            swapped = true;
            fs::remove_dir(directory).unwrap();
            std::os::unix::fs::symlink(&outside, directory).unwrap();
        }
        false
    });

    assert!(swapped);
    let Measurement::Measured(usage) = result else {
        panic!("{result:?}");
    };
    assert!(holds(usage.working_bytes, 0), "{usage:?}");
    assert_eq!(usage.issues.changed, 1, "{usage:?}");
}

#[cfg(unix)]
#[test]
fn hard_links_count_once_inside_and_apart_when_shared_with_outside() {
    let fx = fixture();
    write(&fx.root.join("inside"), BIG);
    fs::hard_link(fx.root.join("inside"), fx.root.join("inside-again")).unwrap();
    // One name in each area is still wholly inside this worktree.
    write(&fx.root.join("split"), BIG);
    fs::hard_link(fx.root.join("split"), fx.admin.join("split")).unwrap();
    write(&fx.outside.join("shared"), BIG);
    fs::hard_link(fx.outside.join("shared"), fx.root.join("shared")).unwrap();

    let usage = fx.usage();

    let inside = usage.working_bytes + usage.admin_bytes.unwrap();
    assert!(holds(inside, 2), "{usage:?}");
    assert!(holds(usage.linked_elsewhere_bytes, 1), "{usage:?}");
}

#[test]
fn another_checkout_inside_this_one_is_excluded_and_named() {
    let fx = fixture();
    let nested = fx.root.join("nested");
    fs::create_dir(&nested).unwrap();
    write(&nested.join("big"), BIG);
    let mut target = fx.target();
    target.exclude = vec![nested.clone(), fx.root.clone()];

    let usage = measured(&target);

    assert!(holds(usage.working_bytes, 0), "{usage:?}");
    assert_eq!(usage.nested_worktrees, vec![nested]);
}

#[cfg(unix)]
#[test]
fn unreadable_directories_make_the_total_partial_not_zero() {
    use std::os::unix::fs::PermissionsExt;

    let fx = fixture();
    write(&fx.root.join("visible"), BIG);
    let hidden = fx.root.join("hidden");
    fs::create_dir(&hidden).unwrap();
    write(&hidden.join("big"), BIG);
    let set = |mode| fs::set_permissions(&hidden, fs::Permissions::from_mode(mode)).unwrap();
    set(0o000);
    // Permission bits do not bind a privileged user.
    let enforced = fs::read_dir(&hidden).is_err();
    let usage = fx.usage();
    set(0o700);
    if !enforced {
        return;
    }

    assert!(holds(usage.working_bytes, 1), "{usage:?}");
    assert_eq!(usage.issues.unreadable, 1, "{usage:?}");
}

#[test]
fn a_missing_or_non_directory_root_is_unavailable() {
    let fx = fixture();
    write(&fx.outside.join("file"), 1);
    let cases = [
        (fx.outside.join("absent"), Unavailable::Missing),
        (fx.outside.join("file"), Unavailable::NotADirectory),
    ];
    for (root, expected) in cases {
        let mut target = fx.target();
        target.root = root;
        assert_eq!(
            measure(&target, LIMITS, &mut |_| false),
            Measurement::Unavailable(expected)
        );
    }
}

#[cfg(unix)]
#[test]
fn a_linked_root_is_measured_at_its_target_and_flagged() {
    let fx = fixture();
    write(&fx.outside.join("big"), BIG);
    let mut target = fx.target();
    target.root = fx.root.join("alias");
    std::os::unix::fs::symlink(&fx.outside, &target.root).unwrap();

    let usage = measured(&target);

    assert!(usage.root_is_link);
    assert!(holds(usage.working_bytes, 1), "{usage:?}");
}

#[test]
fn limits_and_cancellation_stop_inside_one_flat_directory() {
    let fx = fixture();
    for index in 0..50 {
        write(&fx.root.join(index.to_string()), 1);
    }
    let limited = |limits| match measure(&fx.target(), limits, &mut |_| false) {
        Measurement::Measured(usage) => usage,
        other => panic!("{other:?}"),
    };

    let capped = limited(Limits {
        max_entries: 5,
        ..LIMITS
    });
    assert_eq!(capped.entries, 5);
    assert!(capped.issues.entry_limit);
    // The limit ran out before the private Git data was read: unknown, not 0.
    assert_eq!(capped.admin_bytes, None);

    let exact = limited(Limits {
        max_entries: 50,
        ..LIMITS
    });
    assert_eq!(exact.entries, 50);
    assert!(!exact.issues.entry_limit);
    assert!(
        exact.admin_bytes.is_some(),
        "the empty admin directory fits"
    );

    write(&fx.admin.join("index"), 12);
    let with_admin = limited(Limits {
        max_entries: 51,
        ..LIMITS
    });
    assert!(!with_admin.issues.entry_limit);
    assert!(with_admin.admin_bytes.is_some());

    let timed_out = limited(Limits {
        time_budget: Duration::ZERO,
        ..LIMITS
    });
    assert_eq!(timed_out.entries, 0);
    assert!(timed_out.issues.time_limit);

    let mut asked = 0;
    let cancelled = measure(&fx.target(), LIMITS, &mut |_| {
        asked += 1;
        asked > 5
    });
    assert_eq!(cancelled, Measurement::Cancelled);
    assert_eq!(asked, 6);
}
