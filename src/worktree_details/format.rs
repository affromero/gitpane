//! Wording for creation times and disk usage. Pure: the list, the hover hint
//! and the details popup all read from here.

use jiff::tz::TimeZone;
use ratatui::text::Span;

use super::board::{Finished, Pending};
use super::created::Created;
use super::usage::{ALLOCATED_BLOCKS, Issues, Measurement, Unavailable, Usage};
use crate::git::graph_render::format_relative_time_at;

/// `worktree.time_zone` value that follows the system.
pub(crate) const LOCAL_ZONE: &str = "local";
const SEPARATOR: &str = " · ";

/// How times are written, from `[worktree]`.
#[derive(Clone)]
pub(crate) struct TimeStyle {
    zone: Option<TimeZone>,
    format: String,
    short_format: String,
}

impl TimeStyle {
    pub(crate) fn new(zone: &str, format: &str, short_format: &str) -> Self {
        let zone = if zone == LOCAL_ZONE {
            // Falls back to UTC where the system zone cannot be found.
            Some(TimeZone::system())
        } else {
            TimeZone::get(zone).ok()
        };
        Self {
            zone,
            format: format.to_owned(),
            short_format: short_format.to_owned(),
        }
    }

    /// A broken setting is named instead of being silently replaced.
    fn write(&self, secs: i64, format: &str, key: &str) -> String {
        let Some(zone) = &self.zone else {
            return "(bad worktree.time_zone)".to_owned();
        };
        jiff::Timestamp::from_second(secs)
            .ok()
            .and_then(|time| {
                jiff::fmt::strtime::format(format, &time.to_zoned_datetime(zone.clone())).ok()
            })
            .unwrap_or_else(|| format!("(bad {key})"))
    }

    fn long(&self, secs: i64) -> String {
        self.write(secs, &self.format, "worktree.date_format")
    }

    fn short(&self, secs: i64) -> String {
        self.write(secs, &self.short_format, "worktree.date_format_short")
    }

    /// With the offset, for places that have room to be unambiguous.
    fn exact(&self, secs: i64) -> String {
        let offset = self.write(secs, "%:z", "worktree.date_format");
        format!("{} {offset}", self.long(secs))
    }
}

pub(crate) fn bytes(count: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = count as f64;
    let mut unit = 0;
    // Half a unit below the next step would otherwise print as "1024".
    while value >= 1023.5 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit > 0 && value < 9.95 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

/// Row wording, longest first. `≈` marks an estimate.
pub(crate) fn created_labels(created: Created, style: &TimeStyle) -> Vec<String> {
    let (mark, time) = match created {
        Created::Recorded(time) => ("", time),
        Created::Estimated(time) => ("≈", time),
        Created::Uncertain { .. } => return vec!["created uncertain".to_owned()],
        Created::Unknown => return vec!["created unknown".to_owned()],
    };
    let long = style.long(time);
    vec![
        format!("created {mark}{long}"),
        format!("{mark}{long}"),
        format!("{mark}{}", style.short(time)),
    ]
}

fn size_noun() -> &'static str {
    if ALLOCATED_BLOCKS { "disk" } else { "files" }
}

fn total(usage: &Usage) -> u64 {
    usage.working_bytes
}

/// Row wording, longest first. An incomplete total always says so in words.
pub(crate) fn size_labels(pending: Option<Pending>, last: Option<&Finished>) -> Vec<String> {
    let noun = size_noun();
    let text = match (pending, last.map(|finished| &finished.result)) {
        (Some(Pending::Queued), _) => "waiting…".to_owned(),
        (Some(Pending::Running(_)), _) => "measuring…".to_owned(),
        (Some(Pending::Stalled(_)), _) => "not responding".to_owned(),
        (None, Some(Measurement::Measured(usage))) if usage.issues.any() => {
            format!("{} partial", bytes(total(usage)))
        }
        (None, Some(Measurement::Measured(usage))) => bytes(total(usage)),
        (None, Some(Measurement::Unavailable(_))) => "unavailable".to_owned(),
        (None, Some(Measurement::Cancelled) | None) => "not measured".to_owned(),
    };
    vec![format!("{noun} {text}")]
}

/// Join the segments on one line when their longest forms fit, otherwise give
/// each its own line with the longest form that fits.
pub(crate) fn fit_lines(segments: &[Vec<String>], width: usize) -> Vec<String> {
    let fits = |text: &str| Span::raw(text).width() <= width;
    let joined = segments
        .iter()
        .filter_map(|forms| forms.first().map(String::as_str))
        .collect::<Vec<_>>()
        .join(SEPARATOR);
    if segments.len() > 1 && fits(&joined) {
        return vec![joined];
    }
    segments
        .iter()
        .filter_map(|forms| forms.iter().find(|form| fits(form)).or(forms.last()))
        .cloned()
        .collect()
}

fn issue_text(issues: &Issues) -> String {
    let counted = [
        (issues.unreadable, "unreadable"),
        (issues.vanished, "vanished"),
        (issues.changed, "changed during scan"),
        (issues.path_too_long, "path too long"),
        (issues.other, "other errors"),
    ];
    let limits = [
        (issues.time_limit, "time limit reached"),
        (issues.entry_limit, "entry limit reached"),
    ];
    counted
        .iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, what)| format!("{count} {what}"))
        .chain(
            limits
                .iter()
                .filter(|(hit, _)| *hit)
                .map(|(_, what)| (*what).to_owned()),
        )
        .collect::<Vec<_>>()
        .join(", ")
}

fn unavailable_text(reason: Unavailable) -> &'static str {
    match reason {
        Unavailable::Missing => "the directory is missing",
        Unavailable::Unreadable => "the directory cannot be read",
        Unavailable::NotADirectory => "the path is not a directory",
        Unavailable::Changed => "the directory was replaced during the scan",
        Unavailable::Failed => "the scan failed",
    }
}

/// Full creation facts for the details popup and hover.
pub(crate) fn created_detail(
    created: Created,
    folder: Option<i64>,
    style: &TimeStyle,
) -> Vec<String> {
    let mut lines = match created {
        Created::Recorded(time) => vec![
            format!("Created: {}", style.exact(time)),
            "  Git's record of adding the worktree".to_owned(),
        ],
        Created::Estimated(time) => vec![
            format!("Created: ≈ {}", style.exact(time)),
            "  Estimate from Git's worktree files;".to_owned(),
            "  a copy or restore can make it later".to_owned(),
        ],
        Created::Uncertain { log, file } => vec![
            "Created: uncertain".to_owned(),
            format!("  Git log starts {}", style.exact(log)),
            format!("  Worktree files {}", style.exact(file)),
        ],
        Created::Unknown => vec!["Created: unknown".to_owned()],
    };
    lines.push(match folder {
        Some(time) => format!("Folder created: {}", style.exact(time)),
        None => "Folder created: unknown".to_owned(),
    });
    lines
}

/// Full disk usage facts, including what is left out and why it is no promise
/// about removal.
pub(crate) fn size_detail(
    pending: Option<Pending>,
    last: Option<&Finished>,
    now: i64,
) -> Vec<String> {
    let mut lines = Vec::new();
    match pending {
        Some(Pending::Queued) => lines.push("Disk: waiting to be measured".to_owned()),
        Some(Pending::Running(_)) => lines.push("Disk: measuring…".to_owned()),
        Some(Pending::Stalled(_)) => {
            lines.push("Disk: the file system is not responding".to_owned());
        }
        None if last.is_none() => lines.push("Disk: not measured".to_owned()),
        None => {}
    }
    let Some(finished) = last else {
        return lines;
    };
    let heading = if ALLOCATED_BLOCKS {
        "Disk usage (estimate)"
    } else {
        "File sizes (not disk usage)"
    };
    match &finished.result {
        Measurement::Measured(usage) => {
            lines.push(format!("{heading}: {}", bytes(total(usage))));
            lines.push("  Files in this worktree, ignored ones too".to_owned());
            lines.push(match usage.admin_bytes {
                Some(admin) => format!("  Plus {} private Git data", bytes(admin)),
                None => "  Private Git data: unavailable".to_owned(),
            });
            if usage.linked_elsewhere_bytes > 0 {
                let what = if usage.issues.any() {
                    "hard-linked, other names not found"
                } else {
                    "hard-linked from outside"
                };
                lines.push(format!(
                    "  Not in total: {} {what}",
                    bytes(usage.linked_elsewhere_bytes)
                ));
            }
            if usage.issues.any() {
                lines.push(format!("Partial: {}", issue_text(&usage.issues)));
            }
            if usage.other_volume > 0 {
                lines.push(format!("Skipped: {} on other volumes", usage.other_volume));
            }
            for nested in &usage.nested_worktrees {
                lines.push(format!(
                    "Warning: contains another checkout, {}",
                    nested.display()
                ));
            }
            if usage.root_is_link {
                lines.push("This path is a link; its target was measured".to_owned());
            }
            lines.push("Not counted: shared Git data, link targets".to_owned());
            lines.push("Removing the worktree may free much less".to_owned());
        }
        Measurement::Unavailable(reason) => {
            lines.push(format!("Disk: unavailable, {}", unavailable_text(*reason)));
        }
        Measurement::Cancelled => {}
    }
    lines.push(format!(
        "Measured {}",
        format_relative_time_at(finished.at, now)
    ));
    lines
}

#[cfg(test)]
mod tests;
