use super::{
    TimeStyle, bytes, created_detail, created_labels, fit_lines, size_detail, size_labels,
};
use crate::worktree_details::board::{Finished, Pending};
use crate::worktree_details::created::Created;
use crate::worktree_details::usage::{Issues, Measurement, Unavailable, Usage};

/// 2026-12-31 20:30:00 UTC, which is already next year east of Greenwich.
const NEW_YEAR_EVE: i64 = 1_798_749_000;

fn style(zone: &str) -> TimeStyle {
    TimeStyle::new(zone, "%Y-%m-%d %H:%M", "%y-%m-%d %H:%M")
}

#[test]
fn times_follow_the_configured_zone_and_name_a_broken_setting() {
    let row = |style: &TimeStyle| created_labels(Created::Recorded(NEW_YEAR_EVE), style);
    assert_eq!(row(&style("UTC"))[0], "created 2026-12-31 20:30");
    assert_eq!(row(&style("Asia/Taipei"))[0], "created 2027-01-01 04:30");
    assert_eq!(
        row(&style("Not/AZone"))[0],
        "created (bad worktree.time_zone)"
    );
    let broken = TimeStyle::new("UTC", "%!", "%!");
    assert_eq!(row(&broken)[0], "created (bad worktree.date_format)");
    let broken = TimeStyle::new("UTC", "%Y", "%!");
    assert_eq!(row(&broken)[2], "(bad worktree.date_format_short)");

    let detail = created_detail(Created::Recorded(NEW_YEAR_EVE), None, &style("Asia/Taipei"));
    assert_eq!(detail[0], "Created: 2027-01-01 04:30 +08:00");
    assert_eq!(detail.last().unwrap(), "Folder created: unknown");
}

#[test]
fn an_estimate_is_marked_and_no_value_is_invented() {
    let style = style("UTC");
    let first = |created| created_labels(created, &style)[0].clone();
    assert_eq!(
        first(Created::Estimated(NEW_YEAR_EVE)),
        "created ≈2026-12-31 20:30"
    );
    assert_eq!(
        first(Created::Uncertain { log: 1, file: 100 }),
        "created uncertain"
    );
    assert_eq!(first(Created::Unknown), "created unknown");
}

#[test]
fn sizes_use_binary_units() {
    let cases = [
        (0, "0 B"),
        (1023, "1023 B"),
        (1024, "1.0 KiB"),
        (10 * 1024, "10 KiB"),
        (1024 * 1024 - 1, "1.0 MiB"),
        (1_932_735_283, "1.8 GiB"),
    ];
    for (count, expected) in cases {
        assert_eq!(bytes(count), expected, "{count}");
    }
}

fn finished(result: Measurement) -> Finished {
    Finished { result, at: 100 }
}

#[test]
fn size_states_are_told_apart_in_words_and_never_shown_as_zero() {
    let complete = finished(Measurement::Measured(Usage {
        working_bytes: 2048,
        ..Usage::default()
    }));
    let partial = finished(Measurement::Measured(Usage {
        working_bytes: 2048,
        issues: Issues {
            unreadable: 1,
            ..Issues::default()
        },
        ..Usage::default()
    }));
    let failed = finished(Measurement::Unavailable(Unavailable::Missing));
    // Unix reports allocated blocks; elsewhere only file lengths exist.
    let noun = if cfg!(unix) { "disk" } else { "files" };
    let cases = [
        (None, Some(&complete), "2.0 KiB"),
        (None, Some(&partial), "2.0 KiB partial"),
        (None, Some(&failed), "unavailable"),
        (None, None, "not measured"),
        (Some(Pending::Queued), Some(&complete), "waiting…"),
        (Some(Pending::Running(1)), None, "measuring…"),
        (Some(Pending::Stalled(1)), None, "not responding"),
    ];
    for (pending, last, expected) in cases {
        assert_eq!(size_labels(pending, last), [format!("{noun} {expected}")]);
    }

    let detail = size_detail(None, Some(&partial), 160).join("\n");
    assert!(detail.contains("Partial: 1 unreadable"), "{detail}");
    assert!(detail.contains("may free much less"), "{detail}");
    assert!(detail.contains("Measured 1m ago"), "{detail}");
    let detail = size_detail(None, Some(&failed), 100).join("\n");
    assert!(detail.contains("the directory is missing"), "{detail}");
}

#[test]
fn narrow_rows_split_segments_and_shorten_the_date() {
    let segments = [
        created_labels(Created::Estimated(NEW_YEAR_EVE), &style("UTC")),
        vec!["disk 1.8 GiB".to_owned()],
    ];
    assert_eq!(
        fit_lines(&segments, 80),
        ["created ≈2026-12-31 20:30 · disk 1.8 GiB"]
    );
    assert_eq!(
        fit_lines(&segments, 30),
        ["created ≈2026-12-31 20:30", "disk 1.8 GiB"]
    );
    assert_eq!(
        fit_lines(&segments, 18),
        ["≈2026-12-31 20:30", "disk 1.8 GiB"]
    );
    assert_eq!(fit_lines(&segments, 4), ["≈26-12-31 20:30", "disk 1.8 GiB"]);
    assert!(fit_lines(&[], 80).is_empty());
}
