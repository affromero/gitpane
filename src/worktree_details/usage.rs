//! Estimated disk usage of one linked worktree.
//!
//! The number is what the files under the worktree occupy now. It is not the
//! space removing the worktree would free: copy-on-write clones, hard links and
//! snapshots share blocks. Shared Git data is never counted.
//!
//! The walk reads metadata only, never follows links, never leaves the volume
//! and re-checks each directory's identity around listing it, so a directory
//! swapped for a link mid-walk is discarded instead of followed.

use std::collections::{HashMap, HashSet};
use std::fs::Metadata;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Limits {
    pub time_budget: Duration,
    pub max_entries: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct Target {
    /// Registered worktree root.
    pub root: PathBuf,
    /// `<common>/worktrees/<id>` as enumerated by Git. Never taken from the
    /// worktree's own `.git` file, which can point anywhere.
    pub admin_dir: PathBuf,
    /// Directories that belong to someone else: other checkouts of the
    /// repository and its common Git directory. Skipped if met inside `root`.
    pub exclude: Vec<PathBuf>,
}

/// Why a total is incomplete.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Issues {
    pub unreadable: u64,
    pub vanished: u64,
    pub changed: u64,
    pub path_too_long: u64,
    pub other: u64,
    pub time_limit: bool,
    pub entry_limit: bool,
}

impl Issues {
    pub(crate) fn any(&self) -> bool {
        *self != Self::default()
    }

    fn record(&mut self, error: &io::Error) {
        match error.kind() {
            io::ErrorKind::PermissionDenied => self.unreadable += 1,
            io::ErrorKind::NotFound => self.vanished += 1,
            io::ErrorKind::InvalidFilename => self.path_too_long += 1,
            _ => self.other += 1,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Usage {
    /// Everything under the worktree root, including untracked and ignored
    /// files.
    pub working_bytes: u64,
    /// This worktree's private Git data. `None` if its directory is unusable.
    pub admin_bytes: Option<u64>,
    /// Files with hard links that were not all found in this worktree. Kept
    /// out of the totals above.
    pub linked_elsewhere_bytes: u64,
    pub entries: u64,
    pub issues: Issues,
    /// Entries on other volumes, not counted.
    pub other_volume: u64,
    /// Other checkouts found inside this one, not counted.
    pub nested_worktrees: Vec<PathBuf>,
    /// The registered path is itself a link; its target was measured.
    pub root_is_link: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unavailable {
    Missing,
    Unreadable,
    NotADirectory,
    /// The root was replaced while it was being measured.
    Changed,
    /// The measuring thread failed.
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Measurement {
    Measured(Usage),
    Unavailable(Unavailable),
    Cancelled,
}

/// Whether the numbers are allocated blocks or, where the platform does not
/// report them, plain file lengths.
pub(crate) const ALLOCATED_BLOCKS: bool = cfg!(unix);

#[cfg(unix)]
mod platform {
    use std::fs::Metadata;
    use std::os::unix::fs::MetadataExt;
    use std::path::Path;

    pub(super) type Id = (u64, u64);

    pub(super) fn id(meta: &Metadata, _: &Path) -> Id {
        (meta.dev(), meta.ino())
    }

    pub(super) fn volume(meta: &Metadata) -> u64 {
        meta.dev()
    }

    pub(super) fn bytes(meta: &Metadata) -> u64 {
        // POSIX counts `st_blocks` in 512-byte units on every file system.
        meta.blocks().saturating_mul(512)
    }

    pub(super) fn hard_links(meta: &Metadata) -> u64 {
        meta.nlink()
    }
}

#[cfg(not(unix))]
mod platform {
    use std::fs::Metadata;
    use std::path::{Path, PathBuf};

    pub(super) type Id = PathBuf;

    pub(super) fn id(_: &Metadata, path: &Path) -> Id {
        path.to_path_buf()
    }

    /// Junctions and mount points are not directories to std, so the walk
    /// never descends into another volume.
    pub(super) fn volume(_: &Metadata) -> u64 {
        0
    }

    pub(super) fn bytes(meta: &Metadata) -> u64 {
        if meta.is_dir() { 0 } else { meta.len() }
    }

    pub(super) fn hard_links(_: &Metadata) -> u64 {
        1
    }
}

#[derive(Clone, Copy)]
enum Area {
    Working,
    Admin,
}

struct Link {
    area: Area,
    bytes: u64,
    links: u64,
    seen: u64,
}

struct Walk<'a> {
    stop: &'a mut dyn FnMut(&Path) -> bool,
    deadline: Option<Instant>,
    max_entries: u64,
    exclude: HashMap<platform::Id, PathBuf>,
    visited: HashSet<platform::Id>,
    linked: HashMap<platform::Id, Link>,
    usage: Usage,
}

/// What one directory listing contributed, applied only if the directory is
/// still the same one afterwards.
#[derive(Default)]
struct Listing {
    bytes: u64,
    links: Vec<(platform::Id, u64, u64)>,
    directories: Vec<(PathBuf, platform::Id, u64)>,
    other_volume: u64,
    nested: Vec<PathBuf>,
}

struct Stopped;

struct Root {
    path: PathBuf,
    meta: Metadata,
    link: bool,
}

impl Root {
    fn resolve(path: &Path) -> Result<Self, Unavailable> {
        let link = path
            .symlink_metadata()
            .map_err(|e| unavailable(&e))?
            .is_symlink();
        let path = path.canonicalize().map_err(|e| unavailable(&e))?;
        let meta = path.symlink_metadata().map_err(|e| unavailable(&e))?;
        if !meta.is_dir() {
            return Err(Unavailable::NotADirectory);
        }
        Ok(Self { path, meta, link })
    }
}

/// Verify both ends of a registration just before scanning. A queued target
/// may now be an unrelated directory, even if the registration still exists.
pub(crate) fn measure(
    target: &Target,
    limits: Limits,
    stop: &mut dyn FnMut(&Path) -> bool,
) -> Measurement {
    if stop(&target.root) {
        return Measurement::Cancelled;
    }
    let root = match Root::resolve(&target.root) {
        Ok(root) => root,
        Err(reason) => return Measurement::Unavailable(reason),
    };
    let Ok(checkout) = crate::git::open_gix(&root.path) else {
        return Measurement::Unavailable(Unavailable::Changed);
    };
    let Ok(expected) = target.admin_dir.canonicalize() else {
        return Measurement::Unavailable(Unavailable::Changed);
    };
    if !checkout
        .git_dir()
        .canonicalize()
        .is_ok_and(|dir| dir == expected)
    {
        return Measurement::Unavailable(Unavailable::Changed);
    }
    let mut target = target.clone();
    if let Ok(main) = crate::git::open_gix(checkout.common_dir())
        && let Some(path) = main.workdir()
    {
        target.exclude.push(path.to_path_buf());
    }
    scan(root, &target, limits, stop)
}

/// Ask `stop` before each directory and entry. Keep the identity of the
/// directory we validated even when the original path was a symlink.
fn scan(
    resolved: Root,
    target: &Target,
    limits: Limits,
    stop: &mut dyn FnMut(&Path) -> bool,
) -> Measurement {
    let Root {
        path: root,
        meta,
        link,
    } = resolved;
    if let Err(error) = std::fs::read_dir(&root) {
        return Measurement::Unavailable(unavailable(&error));
    }
    let root_id = platform::id(&meta, &root);
    let exclude = target
        .exclude
        .iter()
        .filter_map(|path| {
            let real = std::fs::canonicalize(path).ok()?;
            let meta = std::fs::metadata(&real).ok()?;
            Some((platform::id(&meta, &real), path.clone()))
        })
        .filter(|(id, _)| *id != root_id)
        .collect();
    let mut walk = Walk {
        stop,
        deadline: Instant::now().checked_add(limits.time_budget),
        max_entries: limits.max_entries,
        exclude,
        visited: HashSet::new(),
        linked: HashMap::new(),
        usage: Usage {
            root_is_link: link,
            ..Usage::default()
        },
    };
    if walk.tree(&root, &meta, Area::Working).is_err() {
        return Measurement::Cancelled;
    }
    let admin = std::fs::symlink_metadata(&target.admin_dir)
        .ok()
        .filter(Metadata::is_dir);
    // Reported only when actually read: a limit used up by the working tree,
    // or an unlistable directory, means unknown rather than zero.
    if let Some(admin) = admin
        && !walk.out_of_budget()
        && std::fs::read_dir(&target.admin_dir).is_ok()
    {
        walk.usage.admin_bytes = Some(0);
        if walk.tree(&target.admin_dir, &admin, Area::Admin).is_err() {
            return Measurement::Cancelled;
        }
        if walk.out_of_budget() {
            walk.usage.admin_bytes = None;
        }
    }
    let unchanged = std::fs::symlink_metadata(&root)
        .is_ok_and(|now| now.is_dir() && platform::id(&now, &root) == root_id);
    if !unchanged {
        return Measurement::Unavailable(Unavailable::Changed);
    }
    Measurement::Measured(walk.finish())
}

fn unavailable(error: &io::Error) -> Unavailable {
    match error.kind() {
        io::ErrorKind::NotFound => Unavailable::Missing,
        _ => Unavailable::Unreadable,
    }
}

impl Walk<'_> {
    fn add(&mut self, area: Area, bytes: u64) {
        let total = match area {
            Area::Working => &mut self.usage.working_bytes,
            // Absent means unknown; late hard link sums must not revive it.
            Area::Admin => match &mut self.usage.admin_bytes {
                Some(total) => total,
                None => return,
            },
        };
        *total = total.saturating_add(bytes);
    }

    fn out_of_budget(&mut self) -> bool {
        if self.deadline.is_some_and(|at| Instant::now() >= at) {
            self.usage.issues.time_limit = true;
        }
        self.usage.issues.time_limit || self.usage.issues.entry_limit
    }

    fn tree(&mut self, root: &Path, meta: &Metadata, area: Area) -> Result<(), Stopped> {
        let id = platform::id(meta, root);
        let volume = platform::volume(meta);
        let mut stack = vec![(root.to_path_buf(), id, platform::bytes(meta))];
        while let Some((directory, id, bytes)) = stack.pop() {
            if (self.stop)(&directory) {
                return Err(Stopped);
            }
            if self.out_of_budget() {
                break;
            }
            let same = |walk: &mut Self| match std::fs::symlink_metadata(&directory) {
                Ok(now) if now.is_dir() && platform::id(&now, &directory) == id => true,
                Ok(_) => {
                    walk.usage.issues.changed += 1;
                    false
                }
                Err(error) => {
                    walk.usage.issues.record(&error);
                    false
                }
            };
            if self.visited.contains(&id) || !same(self) {
                continue;
            }
            let listing = self.list(&directory, volume)?;
            if !same(self) {
                continue;
            }
            self.visited.insert(id);
            self.add(area, bytes);
            self.add(area, listing.bytes);
            self.usage.other_volume += listing.other_volume;
            self.usage.nested_worktrees.extend(listing.nested);
            for (id, bytes, links) in listing.links {
                let link = self.linked.entry(id).or_insert(Link {
                    area,
                    bytes,
                    links,
                    seen: 0,
                });
                link.seen += 1;
            }
            stack.extend(listing.directories);
        }
        Ok(())
    }

    fn list(&mut self, directory: &Path, volume: u64) -> Result<Listing, Stopped> {
        let mut listing = Listing::default();
        let entries = match std::fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) => {
                self.usage.issues.record(&error);
                return Ok(listing);
            }
        };
        for entry in entries {
            if (self.stop)(directory) {
                return Err(Stopped);
            }
            // Hitting the limit is fine if the last entry finished the scan.
            if self.usage.entries >= self.max_entries {
                self.usage.issues.entry_limit = true;
                break;
            }
            if self.out_of_budget() {
                break;
            }
            self.usage.entries += 1;
            let (path, meta) = match entry.and_then(|entry| {
                // `DirEntry::metadata` describes a link, not its target.
                entry.metadata().map(|meta| (entry.path(), meta))
            }) {
                Ok(found) => found,
                Err(error) => {
                    self.usage.issues.record(&error);
                    continue;
                }
            };
            if platform::volume(&meta) != volume && cfg!(unix) {
                listing.other_volume += 1;
                continue;
            }
            let id = platform::id(&meta, &path);
            if meta.is_dir() {
                if self.exclude.contains_key(&id) {
                    listing.nested.push(path);
                } else if !self.visited.contains(&id) {
                    listing.directories.push((path, id, platform::bytes(&meta)));
                }
            } else if platform::hard_links(&meta) > 1 {
                listing
                    .links
                    .push((id, platform::bytes(&meta), platform::hard_links(&meta)));
            } else {
                listing.bytes = listing.bytes.saturating_add(platform::bytes(&meta));
            }
        }
        Ok(listing)
    }

    fn finish(mut self) -> Usage {
        for link in std::mem::take(&mut self.linked).into_values() {
            if link.seen >= link.links {
                self.add(link.area, link.bytes);
            } else {
                self.usage.linked_elsewhere_bytes =
                    self.usage.linked_elsewhere_bytes.saturating_add(link.bytes);
            }
        }
        self.usage.nested_worktrees.sort();
        self.usage
    }
}

#[cfg(test)]
mod tests;
