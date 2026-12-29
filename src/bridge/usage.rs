//! `serve --usage-worker`: measure one linked worktree and exit.
//!
//! The main bridge handles requests one at a time, so a directory walk runs in
//! its own process. Killing that process cancels it; on Unix closing its input
//! does too.

use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::config::Config;
use crate::worktree_details::created::epoch_secs;
use crate::worktree_details::usage::{
    ALLOCATED_BLOCKS, Limits, Measurement, Target, Unavailable, Usage, measure,
};

use super::{
    BridgeError, BridgeOptions, MAX_REQUEST_BYTES, Request, changes, monitor_worker_input, params,
    process, scope::Scope, write_reply,
};

const METHOD: &str = "worktree_usage";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UsageRequest {
    /// The repository the worktree is registered with, inside the workspace.
    repo: PathBuf,
    /// A linked worktree of it, which may lie outside the workspace.
    worktree: PathBuf,
}

pub(crate) fn run_usage_worker(config: &Config) -> color_eyre::Result<()> {
    serve(
        &mut io::stdin().lock(),
        &mut io::stdout().lock(),
        config,
        true,
    )?;
    Ok(())
}

fn serve(
    reader: &mut impl BufRead,
    writer: &mut impl Write,
    config: &Config,
    monitor_stdio: bool,
) -> io::Result<()> {
    let options = BridgeOptions {
        submodules: &config.submodules,
        graph: &config.graph,
        worktree: &config.worktree,
        review_base: config.review.base.as_deref(),
        theme: config,
        monitor_stdio,
    };
    let mut scope = None;
    let mut snapshots = changes::Snapshots::default();
    loop {
        let mut line = Vec::new();
        let count = (&mut *reader)
            .take(MAX_REQUEST_BYTES + 1)
            .read_until(b'\n', &mut line)?;
        if count == 0 || line.len() as u64 > MAX_REQUEST_BYTES {
            return Ok(());
        }
        let request: Request = match serde_json::from_slice(&line) {
            Ok(request) => request,
            Err(error) => {
                let error = BridgeError::new("invalid_request", error.to_string());
                return write_reply(writer, None, Err(error));
            }
        };
        let id = request.id;
        match (request.method.as_str(), scope.as_ref()) {
            ("initialize", _) => {
                let result = process(&mut scope, &mut snapshots, request, &options).map(|mut v| {
                    // The client derives its timeout from the worker's own
                    // limits, which may differ from an older cached value.
                    v["limits"] = json!({
                        "time_budget_ms": config.disk_usage.time_budget_ms,
                        "response_grace_ms": config.disk_usage.response_grace_ms,
                    });
                    v
                });
                write_reply(writer, Some(id), result)?;
            }
            (METHOD, Some(scope)) => {
                if monitor_stdio && let Err(error) = monitor_worker_input() {
                    let message = format!("Cannot monitor usage worker: {error}");
                    let error = BridgeError::new("usage_error", message);
                    return write_reply(writer, Some(id), Err(error));
                }
                let result = params(request.params).and_then(|input| usage(scope, input, config));
                return write_reply(writer, Some(id), result);
            }
            _ => {
                let error = BridgeError::new(
                    "invalid_request",
                    "usage worker only accepts initialize and then one worktree_usage request",
                );
                return write_reply(writer, Some(id), Err(error));
            }
        }
    }
}

/// The measurement target of a registered linked worktree, or an error.
fn target(scope: &Scope, input: &UsageRequest) -> Result<Target, BridgeError> {
    let error = |error: gix::Error| BridgeError::new("repository_error", error.to_string());
    let (_, repository) = scope.repository_open(&input.repo)?;
    let repo = repository.gix();
    let stale = || BridgeError::new("stale_target", "Not a linked worktree of this repository");
    if !input.worktree.is_absolute() {
        return Err(stale());
    }
    let wanted = input.worktree.canonicalize().ok();
    let mut registration = None;
    let mut exclude = vec![repo.common_dir().to_path_buf()];
    for worktree in repo.worktrees().map_err(error)? {
        let base: PathBuf = worktree.base().map_err(error)?.components().collect();
        if base.is_absolute()
            && (base == input.worktree
                || wanted.as_ref().is_some_and(|path| {
                    base.canonicalize()
                        .is_ok_and(|registered| registered == *path)
                }))
        {
            registration = Some((base, worktree.git_dir().to_path_buf()));
        } else {
            exclude.push(base);
        }
    }
    let (root, admin_dir) = registration.ok_or_else(stale)?;
    Ok(Target {
        root,
        admin_dir,
        exclude,
    })
}

fn usage(scope: &Scope, input: UsageRequest, config: &Config) -> Result<Value, BridgeError> {
    let target = target(scope, &input)?;
    if let Some(key) = config.disk_usage.invalid_key() {
        return Ok(json!({"state": "unavailable", "reason": "invalid_config", "key": key}));
    }
    let limits = Limits {
        time_budget: Duration::from_millis(config.disk_usage.time_budget_ms),
        max_entries: config.disk_usage.max_entries,
    };
    let result = measure(&target, limits, &mut |_: &Path| false);
    if result == Measurement::Unavailable(Unavailable::Changed) {
        return Err(BridgeError::new(
            "stale_target",
            "The worktree changed before the measurement finished",
        ));
    }
    let mut value = result_value(&result);
    value["measured_at"] = json!(epoch_secs(SystemTime::now()));
    Ok(value)
}

fn result_value(result: &Measurement) -> Value {
    match result {
        Measurement::Measured(usage) => measured_value(usage),
        Measurement::Unavailable(reason) => {
            let reason = match reason {
                Unavailable::Missing => "missing",
                Unavailable::Unreadable => "unreadable",
                Unavailable::NotADirectory => "not_a_directory",
                Unavailable::Changed => "changed",
                Unavailable::Failed => "failed",
            };
            json!({"state": "unavailable", "reason": reason})
        }
        Measurement::Cancelled => json!({"state": "unavailable", "reason": "cancelled"}),
    }
}

fn measured_value(usage: &Usage) -> Value {
    json!({
        "state": "measured",
        "metric": if ALLOCATED_BLOCKS { "allocated" } else { "file_length" },
        "partial": usage.issues.any(),
        "working_bytes": usage.working_bytes,
        "admin_bytes": usage.admin_bytes,
        "linked_elsewhere_bytes": usage.linked_elsewhere_bytes,
        "entries": usage.entries,
        "issues": usage.issues,
        "other_volume": usage.other_volume,
        "nested_worktrees": usage.nested_worktrees.iter()
            .map(|path| path.to_string_lossy())
            .collect::<Vec<_>>(),
        "root_is_link": usage.root_is_link,
    })
}

#[cfg(test)]
mod tests;
