//! Wording for creation times and disk usage. Pure: the list, the hover hint
//! and the details popup all read from here.

use jiff::tz::TimeZone;
use ratatui::text::Span;

use super::board::{Finished, Pending};
use super::created::Created;
use super::usage::{ALLOCATED_BLOCKS, Issues, Measurement, Unavailable, Usage};
use crate::git::graph_render::format_relative_time_at;
use crate::i18n::t;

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
            return t!("worktree.bad_setting", setting = "worktree.time_zone");
        };
        jiff::Timestamp::from_second(secs)
            .ok()
            .and_then(|time| {
                jiff::fmt::strtime::format(format, &time.to_zoned_datetime(zone.clone())).ok()
            })
            .unwrap_or_else(|| t!("worktree.bad_setting", setting = key))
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
        Created::Uncertain { .. } => return vec![t!("worktree.created_uncertain").to_owned()],
        Created::Unknown => return vec![t!("worktree.created_unknown").to_owned()],
    };
    let long = style.long(time);
    vec![
        t!("worktree.created_label", mark = mark, time = long),
        format!("{mark}{long}"),
        format!("{mark}{}", style.short(time)),
    ]
}

fn size_noun() -> &'static str {
    if ALLOCATED_BLOCKS {
        t!("worktree.disk")
    } else {
        t!("worktree.files")
    }
}

fn total(usage: &Usage) -> u64 {
    usage.working_bytes
}

/// Row wording, longest first. An incomplete total always says so in words.
pub(crate) fn size_labels(pending: Option<Pending>, last: Option<&Finished>) -> Vec<String> {
    let noun = size_noun();
    let text = match (pending, last.map(|finished| &finished.result)) {
        (Some(Pending::Queued), _) => t!("worktree.waiting").to_owned(),
        (Some(Pending::Running(_)), _) => t!("worktree.measuring").to_owned(),
        (Some(Pending::Stalled(_)), _) => t!("worktree.stalled").to_owned(),
        (None, Some(Measurement::Measured(usage))) if usage.issues.any() => {
            t!("worktree.incomplete", size = bytes(total(usage)))
        }
        (None, Some(Measurement::Measured(usage))) => bytes(total(usage)),
        (None, Some(Measurement::Unavailable(_))) => t!("worktree.unavailable").to_owned(),
        (None, Some(Measurement::Cancelled) | None) => t!("worktree.unmeasured").to_owned(),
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
        (issues.unreadable, t!("worktree.unreadable")),
        (issues.vanished, t!("worktree.vanished")),
        (issues.changed, t!("worktree.changed")),
        (issues.path_too_long, t!("worktree.long_path")),
        (issues.other, t!("worktree.other_errors")),
    ];
    let limits = [
        (issues.time_limit, t!("worktree.time_limit")),
        (issues.entry_limit, t!("worktree.entry_limit")),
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
        .join(t!("graph.summary_separator"))
}

fn unavailable_text(reason: Unavailable) -> &'static str {
    match reason {
        Unavailable::Missing => t!("worktree.missing_dir"),
        Unavailable::Unreadable => t!("worktree.unreadable_dir"),
        Unavailable::NotADirectory => t!("worktree.not_dir"),
        Unavailable::Changed => t!("worktree.replaced_dir"),
        Unavailable::Failed => t!("worktree.failed"),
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
            t!("worktree.recorded_time", time = style.exact(time)),
            t!("worktree.record_source").to_owned(),
        ],
        Created::Estimated(time) => vec![
            t!("worktree.estimated_time", time = style.exact(time)),
            t!("worktree.estimate_source").to_owned(),
            t!("worktree.estimate_caveat").to_owned(),
        ],
        Created::Uncertain { log, file } => vec![
            t!("worktree.uncertain_time").to_owned(),
            t!("worktree.log_time", time = style.exact(log)),
            t!("worktree.file_time", time = style.exact(file)),
        ],
        Created::Unknown => vec![t!("worktree.unknown_time").to_owned()],
    };
    lines.push(match folder {
        Some(time) => t!("worktree.folder_time", time = style.exact(time)),
        None => t!("worktree.unknown_folder_time").to_owned(),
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
        Some(Pending::Queued) => lines.push(t!("worktree.disk_queued").to_owned()),
        Some(Pending::Running(_)) => lines.push(t!("worktree.disk_measuring").to_owned()),
        Some(Pending::Stalled(_)) => {
            lines.push(t!("worktree.disk_stalled").to_owned());
        }
        None if last.is_none() => lines.push(t!("worktree.disk_unmeasured").to_owned()),
        None => {}
    }
    let Some(finished) = last else {
        return lines;
    };
    let heading = if ALLOCATED_BLOCKS {
        t!("worktree.allocated")
    } else {
        t!("worktree.file_sizes")
    };
    match &finished.result {
        Measurement::Measured(usage) => {
            lines.push(t!(
                "worktree.total",
                heading = heading,
                size = bytes(total(usage))
            ));
            lines.push(t!("worktree.included").to_owned());
            lines.push(match usage.admin_bytes {
                Some(admin) => t!("worktree.admin", size = bytes(admin)),
                None => t!("worktree.unknown_admin").to_owned(),
            });
            if usage.linked_elsewhere_bytes > 0 {
                let what = if usage.issues.any() {
                    t!("worktree.link_missing")
                } else {
                    t!("worktree.link_external")
                };
                lines.push(t!(
                    "worktree.excluded",
                    size = bytes(usage.linked_elsewhere_bytes),
                    reason = what
                ));
            }
            if usage.issues.any() {
                lines.push(t!("worktree.partial", reasons = issue_text(&usage.issues)));
            }
            if usage.other_volume > 0 {
                lines.push(t!("worktree.skipped", count = usage.other_volume));
            }
            for nested in &usage.nested_worktrees {
                lines.push(t!("worktree.nested", path = nested.display()));
            }
            if usage.root_is_link {
                lines.push(t!("worktree.root_link").to_owned());
            }
            lines.push(t!("worktree.shared").to_owned());
            lines.push(t!("worktree.free_space").to_owned());
        }
        Measurement::Unavailable(reason) => {
            lines.push(t!(
                "worktree.disk_unavailable",
                reason = unavailable_text(*reason)
            ));
        }
        Measurement::Cancelled => {}
    }
    lines.push(t!(
        "worktree.measured",
        when = format_relative_time_at(finished.at, now)
    ));
    lines
}

#[cfg(test)]
mod tests;
