use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use color_eyre::Result;
use color_eyre::eyre::{bail, eyre};
use serde::Deserialize;

use super::{parse_github_owner_repo, process, remote_url, safe_repository_pair};

const MAX_SEARCH_REPOS: usize = 5;
const GLOBAL_SEARCH_LIMIT: usize = 50;
const LOCAL_SEARCH_LIMIT: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PullRequest {
    pub number: u64,
    pub title: String,
    pub is_draft: bool,
    repository: RemoteRepository,
    #[serde(skip)]
    pub local_count: usize,
}

impl PullRequest {
    pub(crate) fn repository(&self) -> &str {
        &self.repository.name
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
struct RemoteRepository {
    #[serde(rename = "nameWithOwner")]
    name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum InboxList {
    NotGithub,
    PullRequests(Vec<PullRequest>),
}

#[derive(Clone, Debug)]
pub(crate) enum ListScope {
    Selected(PathBuf),
    Local,
    Global,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InspectResponse {
    #[serde(default)]
    title: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    head_ref_name: String,
    head_repository: Option<HeadRepository>,
    head_repository_owner: Option<Owner>,
}

#[derive(Deserialize)]
struct HeadRepository {
    name: String,
}

#[derive(Deserialize)]
struct Owner {
    login: String,
}

/// Collect unique GitHub `owner/repo` slugs from a repository's remotes,
/// preferring `origin`, then `upstream`, then remaining remotes sorted by name.
pub(crate) fn remote_slugs(path: &Path) -> Vec<String> {
    let Ok(repo) = crate::git::open_gix(path) else {
        return Vec::new();
    };
    let mut names: Vec<String> = repo
        .remote_names()
        .into_iter()
        .filter_map(|name| std::str::from_utf8(name.as_ref()).ok().map(str::to_owned))
        .collect();
    names.sort_by(|left, right| {
        remote_priority(left)
            .cmp(&remote_priority(right))
            .then_with(|| left.cmp(right))
    });
    let mut seen = HashSet::new();
    let mut slugs = Vec::new();
    for name in names {
        let Some(url) = remote_url(&repo, &name) else {
            continue;
        };
        let Some((owner, repo_name)) = parse_github_owner_repo(&url) else {
            continue;
        };
        if !safe_repository_pair(&owner, &repo_name) {
            continue;
        }
        let slug = format!("{owner}/{repo_name}");
        if seen.insert(slug.to_ascii_lowercase()) {
            slugs.push(slug);
            if slugs.len() == MAX_SEARCH_REPOS {
                break;
            }
        }
    }
    slugs
}

fn remote_priority(name: &str) -> u8 {
    match name {
        "origin" => 0,
        "upstream" => 1,
        _ => 2,
    }
}

fn local_remote_counts(paths: &[PathBuf]) -> HashMap<String, usize> {
    let mut counts = HashMap::new();
    for repo in paths
        .iter()
        .filter_map(|path| crate::git::open_gix(path).ok())
    {
        let unique: HashSet<_> = repo
            .remote_names()
            .into_iter()
            .filter_map(|name| {
                let name = std::str::from_utf8(name.as_ref()).ok()?;
                let url = remote_url(&repo, name)?;
                let (owner, repo) = parse_github_owner_repo(&url)?;
                safe_repository_pair(&owner, &repo)
                    .then(|| format!("{owner}/{repo}").to_ascii_lowercase())
            })
            .collect();
        for slug in unique {
            *counts.entry(slug).or_insert(0) += 1;
        }
    }
    counts
}

fn search_args(slugs: &[String], reviews: bool, limit: usize) -> Vec<String> {
    let filter = if reviews {
        "--review-requested=@me"
    } else {
        "--author=@me"
    };
    let mut args = vec![
        "search".to_owned(),
        "prs".to_owned(),
        filter.to_owned(),
        "--state=open".to_owned(),
        "--sort=updated".to_owned(),
        format!("--limit={limit}"),
        "--json=number,title,isDraft,repository".to_owned(),
    ];
    for slug in slugs {
        args.push(format!("--repo={slug}"));
    }
    args
}

fn apply_local_counts(
    rows: &mut Vec<PullRequest>,
    counts: &HashMap<String, usize>,
    local_only: bool,
) {
    for row in rows.iter_mut() {
        row.local_count = counts
            .get(&row.repository().to_ascii_lowercase())
            .copied()
            .unwrap_or(0);
    }
    if local_only {
        rows.retain(|row| row.local_count > 0);
    }
}

pub(crate) fn list(
    scope: &ListScope,
    paths: &[PathBuf],
    reviews: bool,
) -> Result<InboxList, String> {
    let counts = local_remote_counts(paths);
    let (args, local_only) = match scope {
        ListScope::Selected(selected_path) => {
            let slugs = remote_slugs(selected_path);
            if slugs.is_empty() {
                return Ok(InboxList::NotGithub);
            }
            (search_args(&slugs, reviews, GLOBAL_SEARCH_LIMIT), false)
        }
        ListScope::Local => {
            if counts.is_empty() {
                return Ok(InboxList::NotGithub);
            }
            (search_args(&[], reviews, LOCAL_SEARCH_LIMIT), true)
        }
        ListScope::Global => (search_args(&[], reviews, GLOBAL_SEARCH_LIMIT), false),
    };
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let output = process::run(&arg_refs)?;
    let mut rows: Vec<PullRequest> = serde_json::from_slice(&output).map_err(|e| e.to_string())?;
    if !rows.is_empty() {
        apply_local_counts(&mut rows, &counts, local_only);
    }
    Ok(InboxList::PullRequests(rows))
}

fn has_any_remote(repo: &gix::Repository, targets: &[&str]) -> bool {
    repo.remote_names().into_iter().any(|name| {
        std::str::from_utf8(name.as_ref())
            .ok()
            .and_then(|name| remote_url(repo, name))
            .and_then(|url| parse_github_owner_repo(&url))
            .is_some_and(|(owner, repo_name)| {
                targets
                    .iter()
                    .any(|target| slug_matches(&owner, &repo_name, target))
            })
    })
}

fn remote_matches(repo: &gix::Repository, name: &str, target: &str) -> bool {
    remote_url(repo, name)
        .and_then(|url| parse_github_owner_repo(&url))
        .is_some_and(|(owner, repo_name)| slug_matches(&owner, &repo_name, target))
}

fn slug_matches(owner: &str, repo: &str, target: &str) -> bool {
    target.split_once('/').is_some_and(|(t_owner, t_repo)| {
        owner.eq_ignore_ascii_case(t_owner) && repo.eq_ignore_ascii_case(t_repo)
    })
}

#[derive(Clone, Debug)]
pub(crate) struct Preview {
    pub title: String,
    pub body: String,
    pub targets: Vec<(PathBuf, Vec<String>)>,
}

pub(crate) fn inspect(
    paths: &[PathBuf],
    base: &str,
    number: u64,
    mux: crate::session::env::Multiplexer,
) -> Result<Preview> {
    inspect_scoped(paths, base, number, mux, |_| true, |_| true)
}

pub(crate) fn inspect_scoped(
    paths: &[PathBuf],
    base: &str,
    number: u64,
    mux: crate::session::env::Multiplexer,
    allow_repo: impl Fn(&Path) -> bool,
    allow_worktree: impl Fn(&Path) -> bool,
) -> Result<Preview> {
    let (owner, repo) = base
        .split_once('/')
        .ok_or_else(|| eyre!("Expected OWNER/REPO"))?;
    if !safe_repository_pair(owner, repo) || number == 0 {
        bail!("Expected a GitHub OWNER/REPO and positive PR number");
    }
    let url = format!("https://github.com/{base}/pull/{number}");
    let bytes = process::run(&[
        "pr",
        "view",
        &url,
        "--json=title,body,headRefName,headRepository,headRepositoryOwner",
    ])
    .map_err(|error| eyre!("{error}"))?;
    let inspected: InspectResponse = serde_json::from_slice(&bytes)?;
    let mut preview = Preview {
        title: inspected.title,
        body: inspected.body,
        targets: Vec::new(),
    };
    let (Some(repo), Some(owner)) = (inspected.head_repository, inspected.head_repository_owner)
    else {
        return Ok(preview);
    };
    let remote = format!("{}/{}", owner.login, repo.name);
    let matches = matching_worktrees(
        paths,
        base,
        &remote,
        &inspected.head_ref_name,
        &allow_repo,
        &allow_worktree,
    );
    let panes = mux.probe_live_panes().unwrap_or_default();
    for path in matches {
        let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
        let sessions = crate::session::liveness::live_sessions(&canonical, &panes);
        preview.targets.push((path, sessions));
    }
    Ok(preview)
}

fn matching_worktrees(
    paths: &[PathBuf],
    base: &str,
    remote: &str,
    branch: &str,
    allow_repo: &impl Fn(&Path) -> bool,
    allow_worktree: &impl Fn(&Path) -> bool,
) -> Vec<PathBuf> {
    let expected = format!("refs/heads/{branch}");
    let mut matches = Vec::new();
    for path in paths {
        if !allow_repo(path) {
            continue;
        }
        let Ok(repo) = crate::git::open_gix(path) else {
            continue;
        };
        if !has_any_remote(&repo, &[base, remote]) {
            continue;
        }
        let Ok(worktrees) = repo.worktrees() else {
            continue;
        };
        for worktree in worktrees {
            let candidate = worktree.base().ok().and_then(|wt_path| {
                if !allow_worktree(&wt_path) {
                    return None;
                }
                let checkout = crate::git::open_gix(&wt_path).ok()?;
                let head_name = checkout.head_name().ok()??;
                let short_branch = head_name
                    .as_bstr()
                    .strip_prefix(b"refs/heads/")
                    .and_then(|bytes| std::str::from_utf8(bytes).ok())?;
                let config = checkout.config_snapshot();
                let upstream = config.string_by("branch", Some(short_branch.into()), "remote")?;
                let merge = config.string_by("branch", Some(short_branch.into()), "merge")?;
                let upstream = std::str::from_utf8(upstream.as_ref()).ok()?;
                let merge = std::str::from_utf8(merge.as_ref()).ok()?;
                if merge != expected || !remote_matches(&checkout, upstream, remote) {
                    return None;
                }
                Some(wt_path)
            });
            matches.extend(candidate);
        }
    }
    matches.sort();
    matches.dedup();
    matches
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_fixture::TestRepo;

    fn sample_pr(repo: &str, number: u64) -> PullRequest {
        PullRequest {
            number,
            title: format!("PR {number}"),
            is_draft: false,
            repository: RemoteRepository {
                name: repo.to_owned(),
            },
            local_count: 0,
        }
    }

    #[test]
    fn remote_slugs_prioritize_origin_then_upstream_dedup_and_cap() {
        let dir = tempfile::tempdir().unwrap();
        let fork_path = dir.path().join("fork");
        let repo = TestRepo::init(&fork_path);
        repo.add_remote("zebra", "https://github.com/org/zebra.git");
        repo.add_remote("gitlab", "https://gitlab.com/org/ignored.git");
        repo.add_remote("unsafe", "https://github.com/org/-bad.git");
        repo.add_remote("upstream", "git@github.com:Upstream/Repo.git");
        repo.add_remote("duplicate", "https://github.com/upstream/repo.git");
        repo.add_remote("origin", "https://github.com/me/repo.git");
        repo.add_remote("alpha", "https://github.com/org/alpha.git");
        repo.add_remote("beta", "https://github.com/org/beta.git");
        repo.add_remote("gamma", "https://github.com/org/gamma.git");

        let slugs = remote_slugs(&fork_path);
        assert_eq!(
            slugs,
            vec![
                "me/repo",
                "Upstream/Repo",
                "org/alpha",
                "org/beta",
                "org/gamma",
            ]
        );
    }

    #[test]
    fn search_args_encode_selected_repos_and_tab_filter() {
        let slugs = vec!["me/repo".to_owned(), "org/repo".to_owned()];
        assert_eq!(
            search_args(&slugs, true, GLOBAL_SEARCH_LIMIT),
            vec![
                "search",
                "prs",
                "--review-requested=@me",
                "--state=open",
                "--sort=updated",
                "--limit=50",
                "--json=number,title,isDraft,repository",
                "--repo=me/repo",
                "--repo=org/repo",
            ]
        );
        assert_eq!(
            search_args(&[], false, LOCAL_SEARCH_LIMIT),
            vec![
                "search",
                "prs",
                "--author=@me",
                "--state=open",
                "--sort=updated",
                "--limit=100",
                "--json=number,title,isDraft,repository",
            ]
        );
    }

    #[test]
    fn non_github_selected_and_local_scopes_return_not_github_without_spawning_gh() {
        let dir = tempfile::tempdir().unwrap();
        let local_path = dir.path().join("local");
        let local_only = TestRepo::init(&local_path);
        local_only.add_remote("origin", "https://gitlab.com/org/repo.git");
        let paths = vec![local_path.clone()];

        assert_eq!(
            list(&ListScope::Selected(local_path), &paths, true),
            Ok(InboxList::NotGithub)
        );
        assert_eq!(
            list(&ListScope::Local, &paths, true),
            Ok(InboxList::NotGithub)
        );
    }

    #[test]
    fn apply_local_counts_filters_local_scope_case_insensitively() {
        let counts = HashMap::from([("affromero/gitpane".to_owned(), 2)]);
        let mut rows = vec![
            sample_pr("Affromero/GitPane", 10),
            sample_pr("other/repo", 11),
        ];

        apply_local_counts(&mut rows, &counts, true);

        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].number, 10);
        assert_eq!(rows[0].local_count, 2);
    }
}
