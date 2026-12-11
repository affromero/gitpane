use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::config::GraphConfig;
use crate::git::commit_files::{batch_diff_stats_with_repo, list_revision_files_with_repo};
use crate::git::graph::{
    GraphBuilder, GraphFilters, GraphOptions, GraphRefFilters, LaneSegment, MAX_COMMITS,
    compute_branch_segments, project_branch_collapses,
};

use super::{BridgeError, changes::RepositoryIdentity, commit_file_json, scope::Scope};

#[cfg(test)]
mod comparison_tests;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ResolveRevision {
    repo: PathBuf,
    revision: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CompareRevisions {
    repo: PathBuf,
    from: String,
    to: String,
    common_ancestor: bool,
    #[serde(default)]
    offset: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RevisionRefs {
    repo: PathBuf,
    #[serde(default)]
    offset: usize,
}

pub(super) fn revision_refs(scope: &Scope, input: RevisionRefs) -> Result<Value, BridgeError> {
    let path = scope.repository(&input.repo)?;
    let identity = RepositoryIdentity::read(&path)?;
    let repo = crate::git::open_gix(&path)
        .map_err(|error| BridgeError::new("repository_error", error.to_string()))?;
    let mut refs = Vec::new();
    let platform = repo
        .references()
        .map_err(|error| BridgeError::new("repository_error", error.to_string()))?;
    for reference in platform
        .all()
        .map_err(|error| BridgeError::new("repository_error", error.to_string()))?
    {
        let mut reference =
            reference.map_err(|error| BridgeError::new("repository_error", error.to_string()))?;
        let name = std::str::from_utf8(reference.name().as_bstr().as_ref())
            .map_err(|_| BridgeError::new("repository_error", "A ref name is not valid UTF-8."))?
            .to_owned();
        if !["refs/heads/", "refs/remotes/", "refs/tags/"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
        {
            continue;
        }
        let target = match reference.target() {
            gix::refs::TargetRef::Object(oid) => oid.to_string(),
            gix::refs::TargetRef::Symbolic(sym) => std::str::from_utf8(sym.as_bstr().as_ref())
                .map_err(|_| {
                    BridgeError::new(
                        "repository_error",
                        "A symbolic ref target is not valid UTF-8.",
                    )
                })?
                .to_owned(),
        };
        let commit = reference
            .peel_to_id()
            .ok()
            .and_then(|id| id.object().ok())
            .and_then(|obj| obj.peel_to_commit().ok())
            .map(|value| value.id.to_string());
        refs.push((name, target, commit));
        if refs.len() > 100_000 {
            return Err(BridgeError::new(
                "response_too_large",
                "The repository has more than 100,000 refs.",
            ));
        }
    }
    refs.sort_unstable();
    let mut hash = Sha256::new();
    for (name, target, commit) in &refs {
        hash.update(name.as_bytes());
        hash.update([0]);
        hash.update(target.as_bytes());
        hash.update([0]);
        if let Some(commit) = commit {
            hash.update(commit.as_bytes());
        }
        hash.update([0]);
    }
    if scope.repository(&input.repo)? != path || RepositoryIdentity::read(&path)? != identity {
        return Err(BridgeError::new(
            "stale_target",
            "Repository changed while listing refs.",
        ));
    }
    let total = refs.len();
    if input.offset > total || !input.offset.is_multiple_of(256) {
        return Err(BridgeError::new("invalid_request", "Invalid ref page."));
    }
    let next = (input.offset.saturating_add(256) < total).then_some(input.offset + 256);
    Ok(
        json!({ "repo_identity": identity.fingerprint()?, "revision": crate::hash::hex(hash.finalize().as_ref()),
        "total": total, "next": next, "refs": refs.into_iter().skip(input.offset).take(256).map(|(name, _, oid)| json!({"name": name, "oid": oid})).collect::<Vec<_>>() }),
    )
}

pub(super) fn resolve_revision(
    scope: &Scope,
    input: ResolveRevision,
) -> Result<Value, BridgeError> {
    let path = scope.repository(&input.repo)?;
    let identity = RepositoryIdentity::read(&path)?;
    if input.revision.is_empty() || input.revision.len() > 1024 || input.revision.contains('\0') {
        return Err(BridgeError::new("invalid_request", "Invalid revision."));
    }
    let repo = crate::git::open_gix(&path)
        .map_err(|error| BridgeError::new("repository_error", error.to_string()))?;
    let commit = repo
        .rev_parse_single(input.revision.as_bytes())
        .map_err(|error| BridgeError::new("repository_error", error.to_string()))?
        .object()
        .map_err(|error| BridgeError::new("repository_error", error.to_string()))?
        .peel_to_commit()
        .map_err(|error| BridgeError::new("repository_error", error.to_string()))?;
    if scope.repository(&input.repo)? != path || RepositoryIdentity::read(&path)? != identity {
        return Err(BridgeError::new(
            "stale_target",
            "Repository changed while resolving the revision.",
        ));
    }
    Ok(json!({ "oid": commit.id.to_string(), "repo_identity": identity.fingerprint()? }))
}

pub(super) fn compare_revisions(
    scope: &Scope,
    input: CompareRevisions,
) -> Result<Value, BridgeError> {
    let path = scope.repository(&input.repo)?;
    let identity = RepositoryIdentity::read(&path)?;
    let parse = |value: &str| {
        if value.len() != 40 {
            return Err(BridgeError::new(
                "invalid_request",
                "Expected a full commit ID.",
            ));
        }
        value
            .parse::<crate::git::ObjectId>()
            .map_err(|error| BridgeError::new("invalid_request", error.to_string()))
    };
    let from = parse(&input.from)?;
    let to = parse(&input.to)?;
    let gix_repo = crate::git::open_gix_for_graph(&path)
        .map_err(|error| BridgeError::new("repository_error", error.to_string()))?;
    let base = if input.common_ancestor {
        let base_id = gix_repo
            .merge_base(from.to_gix(), to.to_gix())
            .map_err(|error| {
                BridgeError::new(
                    "repository_error",
                    format!("Could not determine a common ancestor: {error}"),
                )
            })?
            .ok_or_else(|| {
                BridgeError::new(
                    "repository_error",
                    "Could not determine a common ancestor: no merge base found",
                )
            })?
            .detach();
        crate::git::ObjectId::from(base_id)
    } else {
        from
    };
    let repo = crate::git::RepoHandle::from_gix(gix_repo);
    let files = list_revision_files_with_repo(&repo, Some(base), Some(to))
        .map_err(|error| BridgeError::new("repository_error", error.to_string()))?;
    if scope.repository(&input.repo)? != path || RepositoryIdentity::read(&path)? != identity {
        return Err(BridgeError::new(
            "stale_target",
            "Repository changed while comparing revisions.",
        ));
    }
    let total = files.len();
    if input.offset > total || !input.offset.is_multiple_of(256) {
        return Err(BridgeError::new(
            "invalid_request",
            "Invalid comparison page.",
        ));
    }
    let next = (input.offset.saturating_add(256) < total).then_some(input.offset + 256);
    Ok(
        json!({ "base_oid": base.to_string(), "to_oid": to.to_string(),
        "repo_identity": identity.fingerprint()?, "total": total, "next": next,
        "files": files.into_iter().skip(input.offset).take(256).map(commit_file_json).collect::<Vec<_>>() }),
    )
}

fn lane_name(lane: &LaneSegment) -> &'static str {
    match lane {
        LaneSegment::Empty => "empty",
        LaneSegment::Straight => "straight",
        LaneSegment::Commit => "commit",
        LaneSegment::MergeLeft => "merge_left",
        LaneSegment::MergeRight => "merge_right",
        LaneSegment::ForkLeft => "fork_left",
        LaneSegment::ForkRight => "fork_right",
        LaneSegment::Horizontal => "horizontal",
        LaneSegment::CrossHorizontal => "cross_horizontal",
        LaneSegment::RightTee => "right_tee",
        LaneSegment::LeftTee => "left_tee",
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct FilterRequest {
    branches: Option<BTreeSet<String>>,
    authors: Option<BTreeSet<String>>,
    refs: RefFilterRequest,
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RefFilterRequest {
    local: bool,
    remote: bool,
    tags: bool,
    stashes: bool,
}

impl Default for RefFilterRequest {
    fn default() -> Self {
        Self {
            local: true,
            remote: true,
            tags: true,
            stashes: true,
        }
    }
}

fn allow_worktree(scope: &Scope, failure: &RefCell<Option<BridgeError>>, path: &Path) -> bool {
    match scope.allows_missing(path) {
        Ok(false) => false,
        Ok(true) => {
            if matches!(
                path.symlink_metadata(),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound
            ) {
                return false;
            }
            match scope.repository(path) {
                Ok(_) => true,
                Err(error) => {
                    *failure.borrow_mut() = Some(error);
                    false
                }
            }
        }
        Err(error) => {
            *failure.borrow_mut() = Some(error);
            false
        }
    }
}

pub(super) fn revision(
    repo: &Path,
    scope: &Scope,
    config: &GraphConfig,
) -> Result<Value, BridgeError> {
    let failure = RefCell::new(None);
    let allow = |path: &Path| allow_worktree(scope, &failure, path);
    let revision = GraphBuilder::revision_scoped(repo, &config.branches, &allow);
    if let Some(error) = failure.into_inner() {
        return Err(error);
    }
    let revision =
        revision.map_err(|error| BridgeError::new("repository_error", error.to_string()))?;
    Ok(json!({ "revision": revision }))
}

pub(super) fn query(
    repo: &Path,
    scope: &Scope,
    config: &GraphConfig,
    first_parent: bool,
    filters: FilterRequest,
    collapsed_segments: BTreeSet<String>,
    defer_stats: bool,
) -> Result<Value, BridgeError> {
    let options = GraphOptions {
        branch_filter: config.branches,
        label_max_len: config.label_max_len,
        show_stats: config.show_stats,
        first_parent,
        filters: GraphFilters {
            branches: filters.branches,
            authors: filters.authors,
            refs: GraphRefFilters {
                local: filters.refs.local,
                remote: filters.refs.remote,
                tags: filters.refs.tags,
                stashes: filters.refs.stashes,
            },
        },
    };
    let failure = RefCell::new(None);
    let allow_worktree = |path: &Path| allow_worktree(scope, &failure, path);
    let built =
        GraphBuilder::new().build_scoped_with_repo_and_branches(repo, &options, &allow_worktree);
    if let Some(error) = failure.into_inner() {
        return Err(error);
    }
    let (git_repo, branches, rows) =
        built.map_err(|error| BridgeError::new("repository_error", error.to_string()))?;
    let oids: Vec<_> = rows.iter().map(|row| row.oid).collect();
    let stats: HashMap<_, _> = if options.show_stats && !defer_stats {
        batch_diff_stats_with_repo(&git_repo, &oids, || false)
            .map_err(|error| BridgeError::new("repository_error", error.to_string()))?
            .into_iter()
            .collect()
    } else {
        HashMap::new()
    };
    let segments = compute_branch_segments(&rows);
    let mut segment_by_oid = HashMap::new();
    for segment in &segments {
        for &index in &segment.row_indices {
            segment_by_oid.insert(rows[index].oid, segment.id.clone());
        }
    }
    let collapsed: HashSet<String> = collapsed_segments.into_iter().collect();
    let rows = project_branch_collapses(&rows, &segments, &collapsed);
    let rows: Vec<_> = rows
        .iter()
        .map(|row| {
            let labels: Vec<_> = row
                .labels
                .iter()
                .map(|label| {
                    json!({
                        "name": label.name,
                        "catalog_name": label.catalog_name,
                        "is_head": label.is_head,
                        "is_remote": label.is_remote,
                        "is_worktree": label.is_worktree,
                        "is_tag": label.is_tag,
                        "is_stash": label.is_stash,
                    })
                })
                .collect();
            let diff_stat = if row.collapsed.is_some() {
                None
            } else {
                stats
                    .get(&row.oid)
                    .map(|stat| json!({ "additions": stat.additions, "deletions": stat.deletions }))
            };
            let collapsed = row
                .collapsed
                .as_ref()
                .map(|(id, count)| json!({"id": id, "count": count}));
            json!({
                "oid": row.oid.to_string(),
                "short_id": row.short_id,
                "message": row.message,
                "author": row.author,
                "time": row.time,
                "is_merge": row.is_merge,
                "commit_col": row.commit_col,
                "lanes": row.lanes.iter().map(lane_name).collect::<Vec<_>>(),
                "parent_oids": row.parent_oids.iter().map(ToString::to_string).collect::<Vec<_>>(),
                "horizontal_spans": row.horizontal_spans,
                "labels": labels,
                "diff_stat": diff_stat,
                "segment_id": segment_by_oid.get(&row.oid),
                "collapsed": collapsed,
            })
        })
        .collect();
    // Larger values cannot truncate a JavaScript string and are not exactly
    // representable by the extension host's number type.
    let max_safe = usize::try_from(9_007_199_254_740_991_u64).unwrap_or(usize::MAX);
    let mut result = json!({ "rows": rows, "limit": MAX_COMMITS, "branches": branches,
        "label_max_len": config.label_max_len.min(max_safe) });
    if defer_stats && options.show_stats {
        result["stats_repo_identity"] = RepositoryIdentity::read(repo)?.fingerprint()?.into();
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::{FilterRequest, query, revision};
    use crate::bridge::scope::Scope;
    use crate::config::GraphConfig;
    use git2::{Repository, Signature, WorktreeAddOptions};
    use std::collections::BTreeSet;
    use tempfile::TempDir;

    #[test]
    fn graph_and_revision_skip_deleted_but_registered_in_workspace_worktree() {
        let temp = TempDir::new().unwrap();
        let workspace = temp.path().canonicalize().unwrap();
        let repo_path = workspace.join("repo");
        std::fs::create_dir(&repo_path).unwrap();
        let repo = Repository::init(&repo_path).unwrap();
        let tree_id = repo.index().unwrap().write_tree().unwrap();
        let tree = repo.find_tree(tree_id).unwrap();
        let signature = Signature::now("Test", "test@example.invalid").unwrap();
        let oid = repo
            .commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
            .unwrap();
        let commit = repo.find_commit(oid).unwrap();
        repo.branch("stale-wt", &commit, false).unwrap();

        let linked = workspace.join("stale-wt");
        let mut opts = WorktreeAddOptions::new();
        let wt_ref = repo.find_reference("refs/heads/stale-wt").unwrap();
        opts.reference(Some(&wt_ref));
        repo.worktree("stale-wt", &linked, Some(&opts)).unwrap();
        std::fs::remove_dir_all(&linked).unwrap();

        let scope = Scope::new(vec![workspace]).unwrap();
        let config = GraphConfig::default();
        let rev = revision(&repo_path, &scope, &config).unwrap();
        assert_eq!(rev["revision"].as_str().unwrap().len(), 64);
        let graph = query(
            &repo_path,
            &scope,
            &config,
            false,
            FilterRequest::default(),
            BTreeSet::new(),
            true,
        )
        .unwrap();
        assert_eq!(graph["rows"].as_array().unwrap().len(), 1);
    }
}
