use crate::config::BranchFilter;
use crate::git::{ObjectId, open_gix};
use std::collections::{HashMap, HashSet};
use std::path::Path;

use super::BranchLabel;

pub(super) fn resolve_refs(
    repo: &gix::Repository,
    filter: &BranchFilter,
    allow_worktree: Option<&dyn Fn(&Path) -> bool>,
    strict: bool,
) -> color_eyre::Result<HashMap<ObjectId, Vec<BranchLabel>>> {
    if *filter == BranchFilter::None {
        return Ok(HashMap::new());
    }

    let head = crate::git::head::read_head_gix(repo).ok();
    let head_oid = head
        .as_ref()
        .and_then(crate::git::head::GixHead::target_oid);
    let head_name = head
        .as_ref()
        .and_then(crate::git::head::GixHead::branch_name)
        .map(str::to_owned);
    let wt_branches = collect_worktree_branches(repo, allow_worktree, strict)?;

    let mut map: HashMap<ObjectId, Vec<BranchLabel>> = HashMap::new();
    // Map a remote-tracking branch's short name (e.g. `origin/main`) to the
    // local branch that tracks it, so a merged catalog entry can collapse a
    // local/upstream pair into one. Only `All` collects both sides, so only
    // that mode merges; a remote-only view keeps each remote branch distinct.
    let mut upstream_to_local: HashMap<String, String> = HashMap::new();

    let platform = match repo.references() {
        Ok(platform) => Some(platform),
        Err(error) if strict => return Err(error.into()),
        Err(_) => None,
    };

    if matches!(filter, BranchFilter::All | BranchFilter::Local)
        && let Some(platform) = &platform
    {
        let branches = match platform.local_branches() {
            Ok(b) => Some(b),
            Err(error) if strict => return Err(error.into()),
            Err(_) => None,
        };
        let collect_tracking = *filter == BranchFilter::All;
        let mut tracking: HashMap<String, Vec<String>> = HashMap::new();
        for branch_result in branches.into_iter().flatten() {
            let reference = match branch_result {
                Ok(reference) => reference,
                Err(error) if strict => return Err(color_eyre::eyre::eyre!("{error}")),
                Err(_) => continue,
            };
            let Some(short_bytes) = reference.name().as_bstr().strip_prefix(b"refs/heads/") else {
                continue;
            };
            let name = match std::str::from_utf8(short_bytes) {
                Ok(name) => name.to_string(),
                Err(_) if strict => {
                    return Err(color_eyre::eyre::eyre!("branch name is not UTF-8"));
                }
                Err(_) => continue,
            };
            if collect_tracking {
                match repo.branch_remote_tracking_ref_name(
                    reference.name(),
                    gix::remote::Direction::Fetch,
                ) {
                    Some(Ok(upstream_name)) => {
                        if let Some(up_bytes) =
                            upstream_name.as_bstr().strip_prefix(b"refs/remotes/")
                        {
                            let exists = match repo.try_find_reference(upstream_name.as_ref()) {
                                Ok(found) => found.is_some(),
                                Err(error) if strict => return Err(error.into()),
                                Err(_) => false,
                            };
                            if exists {
                                match std::str::from_utf8(up_bytes) {
                                    Ok(up_name) => {
                                        tracking
                                            .entry(up_name.to_string())
                                            .or_default()
                                            .push(name.clone());
                                    }
                                    Err(_) if strict => {
                                        return Err(color_eyre::eyre::eyre!(
                                            "upstream name is not UTF-8"
                                        ));
                                    }
                                    Err(_) => {}
                                }
                            }
                        }
                    }
                    Some(Err(error)) if strict => return Err(error.into()),
                    Some(Err(_)) | None => {}
                }
            }
            let Some(target) = reference
                .target()
                .try_id()
                .map(|id| ObjectId::from(id.to_owned()))
            else {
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

    if matches!(filter, BranchFilter::All | BranchFilter::Remote)
        && let Some(platform) = &platform
    {
        let branches = match platform.remote_branches() {
            Ok(b) => Some(b),
            Err(error) if strict => return Err(error.into()),
            Err(_) => None,
        };
        for branch_result in branches.into_iter().flatten() {
            let reference = match branch_result {
                Ok(reference) => reference,
                Err(error) if strict => return Err(color_eyre::eyre::eyre!("{error}")),
                Err(_) => continue,
            };
            let Some(target) = reference
                .target()
                .try_id()
                .map(|id| ObjectId::from(id.to_owned()))
            else {
                continue;
            };
            let Some(short_bytes) = reference.name().as_bstr().strip_prefix(b"refs/remotes/")
            else {
                continue;
            };
            let name = match std::str::from_utf8(short_bytes) {
                Ok(name) => name.to_string(),
                Err(_) if strict => {
                    return Err(color_eyre::eyre::eyre!("branch name is not UTF-8"));
                }
                Err(_) => continue,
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

    // Tags: iterate `refs/tags/*` directly and avoid inflating commit objects
    // for lightweight tags via `find_header`.
    if let Some(platform) = &platform {
        let tag_refs = match platform.tags() {
            Ok(refs) => Some(refs),
            Err(error) if strict => return Err(error.into()),
            Err(_) => None,
        };
        for reference in tag_refs.into_iter().flatten() {
            let mut reference = match reference {
                Ok(reference) => reference,
                Err(error) if strict => return Err(color_eyre::eyre::eyre!("{error}")),
                Err(_) => continue,
            };
            let Some(short_bytes) = reference.name().as_bstr().strip_prefix(b"refs/tags/") else {
                continue;
            };
            let name = match std::str::from_utf8(short_bytes) {
                Ok(name) => name.to_string(),
                Err(_) if strict => {
                    return Err(color_eyre::eyre::eyre!("tag name is not UTF-8"));
                }
                Err(_) => continue,
            };
            let oid = resolve_tag_oid(repo, &mut reference, strict)?;
            if let Some(oid) = oid {
                map.entry(oid).or_default().push(BranchLabel {
                    name: name.clone(),
                    catalog_name: name,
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

fn resolve_tag_oid(
    repo: &gix::Repository,
    reference: &mut gix::Reference<'_>,
    strict: bool,
) -> color_eyre::Result<Option<ObjectId>> {
    let direct = reference.target().try_id().map(|id| id.to_owned());
    if strict {
        let target_id = reference.follow_to_object()?.detach();
        let header = repo.find_header(target_id)?;
        if header.kind() == gix::object::Kind::Commit {
            return Ok(Some(ObjectId::from(target_id)));
        }
        if header.kind() == gix::object::Kind::Tag {
            let peeled = reference.peel_to_id()?.detach();
            let peeled_header = repo.find_header(peeled)?;
            if peeled_header.kind() == gix::object::Kind::Commit {
                return Ok(Some(ObjectId::from(peeled)));
            }
            return Ok(direct
                .map(ObjectId::from)
                .or(Some(ObjectId::from(target_id))));
        }
        return Ok(direct
            .map(ObjectId::from)
            .or(Some(ObjectId::from(target_id))));
    }

    if let Some(target_id) = direct {
        match repo.find_header(target_id).ok().map(|h| h.kind()) {
            Some(gix::object::Kind::Commit) => Ok(Some(ObjectId::from(target_id))),
            Some(gix::object::Kind::Tag) => {
                if let Ok(peeled) = reference.peel_to_id()
                    && repo
                        .find_header(peeled.detach())
                        .ok()
                        .is_some_and(|h| h.kind() == gix::object::Kind::Commit)
                {
                    Ok(Some(ObjectId::from(peeled.detach())))
                } else {
                    Ok(Some(ObjectId::from(target_id)))
                }
            }
            _ => Ok(Some(ObjectId::from(target_id))),
        }
    } else if let Ok(peeled) = reference.peel_to_id() {
        Ok(Some(ObjectId::from(peeled.detach())))
    } else {
        Ok(None)
    }
}

/// Attach a `stash@{n}` label to the commit each stash was created on top of
/// (i.e. the stash entry's first parent). The stash commit itself is not
/// pushed into the revwalk, so its index/untracked tree parents don't
/// pollute the graph. Existing labels for that oid are preserved.
pub(super) fn merge_stash_labels(
    repo: &gix::Repository,
    map: &mut HashMap<ObjectId, Vec<BranchLabel>>,
    strict: bool,
) -> color_eyre::Result<()> {
    let stash_entries = match crate::git::stash::list_stashes_gix(repo, strict) {
        Ok(entries) => entries,
        Err(error) if strict => return Err(error),
        Err(_) => return Ok(()),
    };

    for (index, _message, oid) in stash_entries {
        let commit = match repo.find_commit(oid.to_gix()) {
            Ok(commit) => commit,
            Err(error) if strict => return Err(error.into()),
            Err(_) => continue,
        };
        let Some(parent_oid) = commit
            .parent_ids()
            .next()
            .map(|id| ObjectId::from(id.detach()))
        else {
            if strict {
                return Err(color_eyre::eyre::eyre!("stash commit has no first parent"));
            }
            continue;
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
    repo: &gix::Repository,
    allow_worktree: Option<&dyn Fn(&Path) -> bool>,
    strict: bool,
) -> color_eyre::Result<HashSet<String>> {
    let mut branches = HashSet::new();
    let worktrees = match repo.worktrees() {
        Ok(worktrees) => worktrees,
        Err(error) if allow_worktree.is_some() => return Err(error.into()),
        Err(_) => return Ok(branches),
    };
    for wt in worktrees {
        let wt_id = match wt.id() {
            Ok(id) => id,
            Err(error) if allow_worktree.is_some() => return Err(error.into()),
            Err(_) => continue,
        };
        if std::str::from_utf8(wt_id.as_ref()).is_err() {
            if allow_worktree.is_some() {
                return Err(color_eyre::eyre::eyre!("worktree name is not valid UTF-8"));
            }
            continue;
        }
        let wt_path = match wt.base() {
            Ok(path) => path,
            Err(error) if allow_worktree.is_some() => return Err(error.into()),
            Err(_) => continue,
        };
        if allow_worktree.is_some_and(|allow| !allow(&wt_path)) {
            continue;
        }
        let wt_repo = match open_gix(&wt_path) {
            Ok(r) => r,
            Err(error) if allow_worktree.is_some() => return Err(error.into()),
            Err(_) => continue,
        };
        let head = match crate::git::head::read_head_gix(&wt_repo) {
            Ok(head) => head,
            Err(error) if strict => return Err(error.into()),
            Err(_) => continue,
        };
        // Skip unborn or placeholder HEADs (no commit target yet), matching `git log --all`.
        let Some(branch_bytes) = head.target_oid().and_then(|_| head.symbolic_target_bytes())
        else {
            continue;
        };
        let short = branch_bytes
            .strip_prefix(b"refs/heads/")
            .unwrap_or(branch_bytes);
        match std::str::from_utf8(short) {
            Ok(shorthand) => {
                branches.insert(shorthand.to_string());
            }
            Err(_) if strict => {
                return Err(color_eyre::eyre::eyre!("worktree branch is not UTF-8"));
            }
            Err(_) => {}
        }
    }
    Ok(branches)
}
