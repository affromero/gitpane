use crate::config::BranchFilter;
use git2::{BranchType, Oid, Repository};
use std::collections::{HashMap, HashSet};
use std::path::Path;

use super::BranchLabel;

pub(super) fn resolve_refs(
    repo: &Repository,
    filter: &BranchFilter,
    allow_worktree: Option<&dyn Fn(&Path) -> bool>,
    strict: bool,
) -> color_eyre::Result<HashMap<Oid, Vec<BranchLabel>>> {
    if *filter == BranchFilter::None {
        return Ok(HashMap::new());
    }

    let head_ref = repo.head().ok();
    let head_oid = head_ref.as_ref().and_then(|r| r.target());
    let head_name = head_ref
        .as_ref()
        .and_then(|r| r.shorthand().ok().map(String::from));
    let wt_branches = collect_worktree_branches(repo, allow_worktree, strict)?;

    let mut map: HashMap<Oid, Vec<BranchLabel>> = HashMap::new();
    // Map a remote-tracking branch's short name (e.g. `origin/main`) to the
    // local branch that tracks it, so a merged catalog entry can collapse a
    // local↔upstream pair into one. Only `All` collects both sides, so only
    // that mode merges; a remote-only view keeps each remote branch distinct.
    let mut upstream_to_local: HashMap<String, String> = HashMap::new();

    if matches!(filter, BranchFilter::All | BranchFilter::Local) {
        let branches = match repo.branches(Some(BranchType::Local)) {
            Ok(b) => Some(b),
            Err(error) if strict => return Err(error.into()),
            Err(_) => None,
        };
        let collect_tracking = *filter == BranchFilter::All;
        let mut tracking: HashMap<String, Vec<String>> = HashMap::new();
        for branch_result in branches.into_iter().flatten() {
            let (branch, _) = match branch_result {
                Ok(b) => b,
                Err(error) if strict => return Err(error.into()),
                Err(_) => continue,
            };
            let name = match branch.name() {
                Ok(Some(n)) => n.to_string(),
                Ok(None) if strict => {
                    return Err(color_eyre::eyre::eyre!("branch name is not UTF-8"));
                }
                Err(error) if strict => return Err(error.into()),
                _ => continue,
            };
            if collect_tracking {
                match branch.upstream() {
                    Ok(upstream) if upstream.get().is_remote() => {
                        let up_name = match upstream.name() {
                            Ok(Some(up)) => Some(up.to_string()),
                            Ok(None) if strict => {
                                return Err(color_eyre::eyre::eyre!("upstream name is not UTF-8"));
                            }
                            Err(error) if strict => return Err(error.into()),
                            _ => None,
                        };
                        if let Some(up_name) = up_name {
                            tracking.entry(up_name).or_default().push(name.clone());
                        }
                    }
                    Ok(_) => {}
                    Err(error) if error.code() == git2::ErrorCode::NotFound => {}
                    Err(error) if strict => return Err(error.into()),
                    Err(_) => {}
                }
            }
            let Some(target) = branch.get().target() else {
                continue;
            };
            let is_head = head_oid == Some(target) && head_name.as_deref() == Some(name.as_str());
            let is_worktree = wt_branches.contains(&name);
            map.entry(target).or_default().push(BranchLabel {
                catalog_name: name.clone(),
                name,
                is_head,
                is_remote: false,
                is_worktree,
                is_tag: false,
                is_stash: false,
            });
        }
        // Collapse only when exactly one local branch tracks the upstream; if two
        // locals share the same remote, keep the remote distinct instead of guessing.
        for (up_name, locals) in tracking {
            if let [single] = locals.as_slice() {
                upstream_to_local.insert(up_name, single.clone());
            }
        }
    }

    if matches!(filter, BranchFilter::All | BranchFilter::Remote) {
        let branches = match repo.branches(Some(BranchType::Remote)) {
            Ok(b) => Some(b),
            Err(error) if strict => return Err(error.into()),
            Err(_) => None,
        };
        for branch_result in branches.into_iter().flatten() {
            let (branch, _) = match branch_result {
                Ok(b) => b,
                Err(error) if strict => return Err(error.into()),
                Err(_) => continue,
            };
            let Some(target) = branch.get().target() else {
                continue;
            };
            let name = match branch.name() {
                Ok(Some(n)) => n.to_string(),
                Ok(None) if strict => {
                    return Err(color_eyre::eyre::eyre!("branch name is not UTF-8"));
                }
                Err(error) if strict => return Err(error.into()),
                _ => continue,
            };
            let catalog_name = upstream_to_local
                .get(&name)
                .cloned()
                .unwrap_or_else(|| name.clone());
            map.entry(target).or_default().push(BranchLabel {
                name,
                catalog_name,
                is_head: false,
                is_remote: true,
                is_worktree: false,
                is_tag: false,
                is_stash: false,
            });
        }
    }

    // Tags: iterate `refs/tags/*` directly and avoid loading commit/tag objects
    // for lightweight tags via `odb.read_header`.
    let odb = (!strict).then(|| repo.odb().ok()).flatten();
    let tag_refs = match repo.references_glob("refs/tags/*") {
        Ok(refs) => Some(refs),
        Err(error) if strict => return Err(error.into()),
        Err(_) => None,
    };
    if let Some(tag_refs) = tag_refs {
        for reference in tag_refs {
            let reference = match reference {
                Ok(reference) => reference,
                Err(error) if strict => return Err(error.into()),
                Err(_) => continue,
            };
            let refname = match reference.name() {
                Ok(name) => name,
                Err(error) if strict => return Err(error.into()),
                Err(_) => continue,
            };
            let Some(name) = refname.strip_prefix("refs/tags/") else {
                continue;
            };
            let oid = if strict {
                let resolved = reference.resolve()?;
                if let Some(target) = resolved.target() {
                    repo.find_object(target, None)?;
                }
                let peeled = reference.peel(git2::ObjectType::Any)?;
                peeled
                    .as_commit()
                    .map(|c| c.id())
                    .or_else(|| reference.target())
            } else if let Some(target) = reference.target() {
                match odb
                    .as_ref()
                    .and_then(|odb| odb.read_header(target).ok())
                    .map(|(_, kind)| kind)
                {
                    Some(git2::ObjectType::Commit) => Some(target),
                    Some(git2::ObjectType::Tag) => reference
                        .peel_to_commit()
                        .ok()
                        .map(|c| c.id())
                        .or(Some(target)),
                    _ => reference
                        .peel_to_commit()
                        .ok()
                        .map(|c| c.id())
                        .or(Some(target)),
                }
            } else {
                reference
                    .peel_to_commit()
                    .ok()
                    .map(|c| c.id())
                    .or_else(|| reference.target())
            };
            if let Some(oid) = oid {
                map.entry(oid).or_default().push(BranchLabel {
                    name: name.to_string(),
                    catalog_name: name.to_string(),
                    is_head: false,
                    is_remote: false,
                    is_worktree: false,
                    is_tag: true,
                    is_stash: false,
                });
            }
        }
    }

    // Sort: HEAD first, then local, then remote, then tags, then alphabetical
    for labels in map.values_mut() {
        labels.sort_by(|a, b| {
            b.is_head
                .cmp(&a.is_head)
                .then(a.is_tag.cmp(&b.is_tag))
                .then(a.is_remote.cmp(&b.is_remote))
                .then(a.name.cmp(&b.name))
        });
    }

    Ok(map)
}

/// Attach a `stash@{n}` label to the commit each stash was created on top of
/// (i.e. the stash entry's first parent). The stash commit itself is not
/// pushed into the revwalk, so its index/untracked tree parents don't
/// pollute the graph. Existing labels for that oid are preserved.
pub(super) fn merge_stash_labels(
    repo: &mut Repository,
    map: &mut HashMap<Oid, Vec<BranchLabel>>,
    strict: bool,
) -> color_eyre::Result<()> {
    let mut stash_entries: Vec<(usize, Oid)> = Vec::new();
    let result = repo.stash_foreach(|index, _msg, oid| {
        stash_entries.push((index, *oid));
        true
    });
    if strict {
        result?;
    }

    for (index, oid) in stash_entries {
        let commit = match repo.find_commit(oid) {
            Ok(commit) => commit,
            Err(error) if strict => return Err(error.into()),
            Err(_) => continue,
        };
        let parent_oid = match commit.parent_id(0) {
            Ok(parent_oid) => parent_oid,
            Err(error) if strict => return Err(error.into()),
            Err(_) => continue,
        };
        map.entry(parent_oid).or_default().push(BranchLabel {
            name: format!("stash@{{{index}}}"),
            catalog_name: format!("stash@{{{index}}}"),
            is_head: false,
            is_remote: false,
            is_worktree: false,
            is_tag: false,
            is_stash: true,
        });
    }
    Ok(())
}

fn collect_worktree_branches(
    repo: &Repository,
    allow_worktree: Option<&dyn Fn(&Path) -> bool>,
    strict: bool,
) -> color_eyre::Result<HashSet<String>> {
    let mut branches = HashSet::new();
    let wt_names = match repo.worktrees() {
        Ok(names) => names,
        Err(error) if allow_worktree.is_some() => return Err(error.into()),
        Err(_) => return Ok(branches),
    };
    for i in 0..wt_names.len() {
        let name = match wt_names.get(i) {
            Ok(Some(n)) => n,
            Ok(None) if allow_worktree.is_some() => {
                return Err(color_eyre::eyre::eyre!("worktree name is not valid UTF-8"));
            }
            Err(error) if allow_worktree.is_some() => return Err(error.into()),
            _ => continue,
        };
        let wt = match repo.find_worktree(name) {
            Ok(wt) => wt,
            Err(error) if allow_worktree.is_some() => return Err(error.into()),
            Err(_) => continue,
        };
        if allow_worktree.is_some_and(|allow| !allow(wt.path())) {
            continue;
        }
        let wt_repo = match Repository::open(wt.path()) {
            Ok(r) => r,
            Err(error) if allow_worktree.is_some() => return Err(error.into()),
            Err(_) => continue,
        };
        let head = match wt_repo.head() {
            Ok(head) => head,
            Err(error)
                if matches!(
                    error.code(),
                    git2::ErrorCode::UnbornBranch | git2::ErrorCode::NotFound
                ) =>
            {
                continue;
            }
            Err(error) if strict => return Err(error.into()),
            Err(_) => continue,
        };
        match head.shorthand() {
            Ok(shorthand) => {
                branches.insert(shorthand.to_string());
            }
            Err(error) if strict => return Err(error.into()),
            Err(_) => {}
        }
    }
    Ok(branches)
}
