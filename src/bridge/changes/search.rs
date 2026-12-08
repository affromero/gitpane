use std::borrow::Cow;
use std::path::PathBuf;
use std::time::Instant;

use serde::Deserialize;
use serde_json::{Value, json};

use super::{Scope, Snapshots, repository_error};
use crate::bridge::BridgeError;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::bridge) struct SearchRequest {
    repo: PathBuf,
    snapshot: String,
    query: String,
    direction: Direction,
    position: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Direction {
    First,
    Next,
    Previous,
}

#[derive(Deserialize)]
struct PathOnly<'a> {
    #[serde(borrow)]
    path: Cow<'a, str>,
}

#[derive(Deserialize)]
struct PathAndGroup<'a> {
    #[serde(borrow)]
    path: Cow<'a, str>,
    #[serde(borrow)]
    group: Cow<'a, str>,
}

fn contains_ascii_case_insensitive(haystack: &str, needle_lower: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle_lower.as_bytes();
    if n.len() > h.len() {
        return false;
    }
    h.windows(n.len()).any(|window| {
        window
            .iter()
            .zip(n.iter())
            .all(|(&a, &b)| a.to_ascii_lowercase() == b)
    })
}

impl Snapshots {
    pub(in crate::bridge) fn search(
        &mut self,
        scope: &Scope,
        input: SearchRequest,
    ) -> Result<Value, BridgeError> {
        if input.query.is_empty() || input.query.len() > 512 || input.query.contains('\0') {
            return Err(BridgeError::new("invalid_request", "invalid search query"));
        }
        self.expire();
        let (repo, opened) = scope.repository_open(&input.repo)?;
        scope.validate_status_submodules_opened(&repo, &opened, |_, _| Ok(()))?;
        let snapshot = self.current(&repo, &input.snapshot)?;

        let query = input.query.to_lowercase();
        let query_ascii = query.is_ascii();
        let mut matches = Vec::new();
        for (index, encoded) in snapshot.records.iter().enumerate() {
            let record: PathOnly<'_> = serde_json::from_slice(encoded).map_err(repository_error)?;
            let matched = if query_ascii && record.path.is_ascii() {
                contains_ascii_case_insensitive(&record.path, &query)
            } else {
                record.path.to_lowercase().contains(&query)
            };
            if matched {
                matches.push(index);
            }
        }
        let count = matches.len();
        if input.position.is_some_and(|position| position >= count) {
            return Err(BridgeError::new(
                "invalid_request",
                "invalid search position",
            ));
        }
        let position = if count == 0 {
            None
        } else {
            Some(match (input.direction, input.position) {
                (Direction::First, _) | (Direction::Next, None) => 0,
                (Direction::Previous, None) => count - 1,
                (Direction::Next, Some(position)) => (position + 1) % count,
                (Direction::Previous, Some(0)) => count - 1,
                (Direction::Previous, Some(position)) => position - 1,
            })
        };
        let (cursor, page, path, group) = if let Some(position) = position {
            let index = matches[position];
            let page = snapshot
                .page_starts
                .partition_point(|start| *start <= index)
                - 1;
            let record: PathAndGroup<'_> =
                serde_json::from_slice(&snapshot.records[index]).map_err(repository_error)?;
            (
                Some(snapshot.page_starts[page]),
                Some(page),
                Some(record.path.into_owned()),
                Some(record.group.into_owned()),
            )
        } else {
            (None, None, None, None)
        };
        snapshot.touched = Instant::now();
        Ok(json!({
            "snapshot": input.snapshot,
            "revision": snapshot.revision,
            "count": count,
            "position": position,
            "cursor": cursor,
            "page": page,
            "path": path,
            "group": group,
        }))
    }
}

#[cfg(test)]
mod tests;
