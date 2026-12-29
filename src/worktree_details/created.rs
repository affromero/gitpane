//! When a linked worktree was created. Git stores no such field, so the answer
//! comes from files in the worktree's admin directory and says how far it can
//! be trusted. Commit times are never used.

use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// Longest reflog line that is parsed. A creation line has no message, so
/// anything longer is not one.
const MAX_LOG_LINE: u64 = 8 * 1024;

/// Raw facts read while collecting worktree status. [`CreationFacts::classify`]
/// turns them into an answer, so the status query needs no configuration.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct CreationFacts {
    /// Modification time of `<admin>/commondir`, which `git worktree add`
    /// writes once and `move`, `repair` and `gc` leave alone.
    pub file_time: Option<i64>,
    /// Preserve subsecond precision to distinguish registrations made in the same second.
    pub registration: Option<u128>,
    /// Time of the oldest remaining entry in `<admin>/logs/HEAD`.
    pub log_time: Option<i64>,
    /// That entry has the shape `git worktree add` writes: zero old id, a
    /// real new id and no message.
    pub log_is_creation: bool,
    /// Birth time of the working directory. This dates the folder, not the
    /// worktree, and is reported separately.
    pub folder_time: Option<i64>,
}

/// Seconds since the Unix epoch throughout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Created {
    /// Git's creation record, matching the time on its worktree files.
    Recorded(i64),
    /// Only the file time is left. A copy or restore that drops file times
    /// makes it later than the real creation.
    Estimated(i64),
    /// Git's oldest log entry is older than the worktree files, so neither
    /// can be presented as the creation time.
    Uncertain {
        log: i64,
        file: i64,
    },
    Unknown,
}

impl CreationFacts {
    pub(crate) fn read(admin_dir: &Path, worktree: &Path) -> Self {
        let file_time = std::fs::symlink_metadata(admin_dir.join("commondir"))
            .ok()
            .filter(std::fs::Metadata::is_file)
            .and_then(|meta| meta.modified().ok());
        let log = first_log_entry(&admin_dir.join("logs").join("HEAD"));
        Self {
            file_time: file_time.and_then(epoch_secs),
            registration: file_time
                .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
                .map(|age| age.as_nanos()),
            log_time: log.map(|(time, _)| time),
            log_is_creation: log.is_some_and(|(_, creation)| creation),
            folder_time: std::fs::metadata(worktree)
                .ok()
                .and_then(|meta| meta.created().ok())
                .and_then(epoch_secs),
        }
    }

    /// `tolerance` is how far apart the log and file times of one creation may
    /// be; `now` rejects times from the future.
    pub(crate) fn classify(&self, tolerance: u64, now: i64) -> Created {
        let tolerance = i64::try_from(tolerance).unwrap_or(i64::MAX);
        let latest = now.saturating_add(tolerance);
        let valid = |time: &i64| *time > 0 && *time <= latest;
        let Some(file) = self.file_time.filter(valid) else {
            return Created::Unknown;
        };
        let Some(log) = self.log_time.filter(valid) else {
            return Created::Estimated(file);
        };
        if self.log_is_creation && log.abs_diff(file) <= tolerance.unsigned_abs() {
            Created::Recorded(log)
        } else if log < file.saturating_sub(tolerance) {
            Created::Uncertain { log, file }
        } else {
            Created::Estimated(file)
        }
    }
}

pub(crate) fn epoch_secs(time: SystemTime) -> Option<i64> {
    let secs = time.duration_since(UNIX_EPOCH).ok()?.as_secs();
    i64::try_from(secs).ok()
}

/// `(epoch, is_creation_shape)` of the first line of a files-backend reflog.
fn first_log_entry(path: &Path) -> Option<(i64, bool)> {
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let mut options = File::options();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.read(true).open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut line = Vec::new();
    BufReader::new(file.take(MAX_LOG_LINE))
        .read_until(b'\n', &mut line)
        .ok()?;
    parse_log_line(&line)
}

/// `<old> <new> <name> <email> <epoch> <zone>[\t<message>]`
fn parse_log_line(line: &[u8]) -> Option<(i64, bool)> {
    let line = line.strip_suffix(b"\n")?;
    let mut parts = line.splitn(2, |byte| *byte == b'\t');
    let header = parts.next()?;
    let message = parts.next().unwrap_or_default();
    let mut fields = header.split(|byte| *byte == b' ');
    let old = fields.next()?;
    let new = fields.next()?;
    let mut tail = header.rsplit(|byte| *byte == b' ');
    let _zone = tail.next()?;
    let time = std::str::from_utf8(tail.next()?).ok()?.parse().ok()?;
    let zero = |id: &[u8]| !id.is_empty() && id.iter().all(|byte| *byte == b'0');
    let creation = zero(old) && !zero(new) && message.trim_ascii().is_empty();
    Some((time, creation))
}

#[cfg(test)]
mod tests;
