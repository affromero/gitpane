use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::git::github::{
    self, CheckState, GhItem,
    inbox::{self, InboxList, ListScope, PullRequest},
};

use super::{BridgeError, scope::Scope};

const MAX_NUMBER: u64 = 9_007_199_254_740_991;
const MAX_RESPONSE: usize = 900 * 1024;
const MAX_INBOX_REPOS: usize = 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ListRequest {
    repo: PathBuf,
    state: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DetailRequest {
    repo: PathBuf,
    kind: String,
    number: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct InboxListRequest {
    scope: String,
    #[serde(default)]
    repo: Option<PathBuf>,
    #[serde(default)]
    repos: Vec<PathBuf>,
    reviews: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct InboxInspectRequest {
    repository: String,
    number: u64,
    #[serde(default)]
    repos: Vec<PathBuf>,
}

fn target(scope: &Scope, repo: &Path) -> Result<(PathBuf, String, String), BridgeError> {
    let repo = scope.repository(repo)?;
    let (owner, name) = github::github_owner_repo(&repo).ok_or_else(|| {
        BridgeError::new(
            "not_github",
            "repository has no supported github.com remote",
        )
    })?;
    if !github::safe_repository_pair(&owner, &name) {
        return Err(BridgeError::new(
            "invalid_request",
            "GitHub remote has an invalid owner or repository name",
        ));
    }
    Ok((repo, owner, name))
}

fn revalidate(scope: &Scope, repo: &Path, owner: &str, name: &str) -> Result<(), BridgeError> {
    let current = scope.repository(repo)?;
    if current != repo
        || github::github_owner_repo(repo).as_ref() != Some(&(owner.to_owned(), name.to_owned()))
    {
        return Err(BridgeError::new(
            "repository_changed",
            "repository or GitHub remote changed; refresh and try again",
        ));
    }
    Ok(())
}

fn bounded(value: Value) -> Result<Value, BridgeError> {
    let size = serde_json::to_vec(&value)
        .map_err(|err| BridgeError::new("github_error", err.to_string()))?
        .len();
    if size > MAX_RESPONSE {
        return Err(BridgeError::new(
            "response_too_large",
            "GitHub response exceeds the size limit",
        ));
    }
    Ok(value)
}

fn item(item: GhItem) -> Result<Value, BridgeError> {
    if item.number == 0 || item.number > MAX_NUMBER {
        return Err(BridgeError::new(
            "github_error",
            "GitHub returned an invalid item number",
        ));
    }
    let checks = match item.checks {
        Some(CheckState::Success) => Some("success"),
        Some(CheckState::Failure) => Some("failure"),
        Some(CheckState::Pending) => Some("pending"),
        None => None,
    };
    Ok(
        json!({"number": item.number, "title": item.title, "state": item.state,
        "draft": item.is_draft, "author": item.author, "updated_at": item.updated_at, "checks": checks}),
    )
}

pub(super) fn list(scope: &Scope, input: ListRequest) -> Result<Value, BridgeError> {
    if !matches!(input.state.as_str(), "open" | "closed" | "all") {
        return Err(BridgeError::new(
            "invalid_request",
            "invalid GitHub state filter",
        ));
    }
    let (repo, owner, name) = target(scope, &input.repo)?;
    let (issues, prs) = github::fetch_partial(&owner, &name, &input.state);
    revalidate(scope, &repo, &owner, &name)?;
    let (issues, issues_error) = match issues {
        Ok(items) => (
            items.into_iter().map(item).collect::<Result<Vec<_>, _>>()?,
            None,
        ),
        Err(error) => (Vec::new(), Some(error)),
    };
    let (prs, prs_error) = match prs {
        Ok(items) => (
            items.into_iter().map(item).collect::<Result<Vec<_>, _>>()?,
            None,
        ),
        Err(error) => (Vec::new(), Some(error)),
    };
    bounded(
        json!({"owner": owner, "repo": name, "issues": issues, "prs": prs,
        "issues_error": issues_error, "prs_error": prs_error, "limit": 50}),
    )
}

pub(super) fn detail(scope: &Scope, input: DetailRequest) -> Result<Value, BridgeError> {
    if !matches!(input.kind.as_str(), "issue" | "pr")
        || input.number == 0
        || input.number > MAX_NUMBER
    {
        return Err(BridgeError::new("invalid_request", "invalid GitHub item"));
    }
    let (repo, owner, name) = target(scope, &input.repo)?;
    let kind = if input.kind == "pr" { "pull" } else { "issues" };
    let url = format!("https://github.com/{owner}/{name}/{kind}/{}", input.number);
    let result = github::fetch_detail_partial(&url, input.kind == "pr")
        .map_err(|error| BridgeError::new("github_error", error));
    revalidate(scope, &repo, &owner, &name)?;
    let (detail, diff_error) = result?;
    if detail.number != input.number {
        return Err(BridgeError::new(
            "github_error",
            "GitHub returned a different item",
        ));
    }
    bounded(
        json!({"owner": owner, "repo": name, "kind": input.kind, "number": detail.number,
        "title": detail.title, "author": detail.author, "body": detail.body,
        "comments": detail.comments.into_iter().map(|comment| json!({"author": comment.author,
            "body": comment.body, "created_at": comment.created_at})).collect::<Vec<_>>(),
        "diff": detail.diff, "diff_error": diff_error}),
    )
}

fn validated_repos(scope: &Scope, repos: &[PathBuf]) -> Result<Vec<PathBuf>, BridgeError> {
    if repos.len() > MAX_INBOX_REPOS {
        return Err(BridgeError::new(
            "invalid_request",
            "too many repositories for PR inbox request",
        ));
    }
    let mut seen = HashSet::new();
    let mut validated = Vec::with_capacity(repos.len());
    for repo in repos {
        let canonical = scope.repository(repo)?;
        if seen.insert(canonical.clone()) {
            validated.push(canonical);
        }
    }
    Ok(validated)
}

fn inbox_item(row: PullRequest) -> Result<Value, BridgeError> {
    let repository = row.repository().to_owned();
    let (owner, name) = repository.split_once('/').ok_or_else(|| {
        BridgeError::new("github_error", "GitHub returned an invalid repository name")
    })?;
    if !github::safe_repository_pair(owner, name) || row.number == 0 || row.number > MAX_NUMBER {
        return Err(BridgeError::new(
            "github_error",
            "GitHub returned an invalid pull request",
        ));
    }
    Ok(json!({
        "number": row.number,
        "title": row.title,
        "draft": row.is_draft,
        "repository": repository,
        "local_count": row.local_count,
    }))
}

pub(super) fn inbox_list(scope: &Scope, input: InboxListRequest) -> Result<Value, BridgeError> {
    let repos = validated_repos(scope, &input.repos)?;
    let (list_scope, selected_check) = match input.scope.as_str() {
        "selected" => {
            let repo_path = input.repo.as_deref().ok_or_else(|| {
                BridgeError::new(
                    "invalid_request",
                    "selected inbox scope requires a repository path",
                )
            })?;
            let canonical = scope.repository(repo_path)?;
            let slugs = inbox::remote_slugs(&canonical);
            (
                ListScope::Selected(canonical.clone()),
                Some((repo_path.to_path_buf(), canonical, slugs)),
            )
        }
        "local" => (ListScope::Local, None),
        "global" => (ListScope::Global, None),
        _ => {
            return Err(BridgeError::new(
                "invalid_request",
                "invalid PR inbox scope",
            ));
        }
    };
    let listed = inbox::list(&list_scope, &repos, input.reviews)
        .map_err(|error| BridgeError::new("github_error", error))?;
    if let Some((original, canonical, before_slugs)) = selected_check {
        let current = scope.repository(&original)?;
        if current != canonical || inbox::remote_slugs(&canonical) != before_slugs {
            return Err(BridgeError::new(
                "repository_changed",
                "repository or GitHub remote changed; refresh and try again",
            ));
        }
    }
    match listed {
        InboxList::NotGithub => bounded(json!({"not_github": true, "prs": []})),
        InboxList::PullRequests(rows) => {
            let prs = rows
                .into_iter()
                .map(inbox_item)
                .collect::<Result<Vec<_>, _>>()?;
            bounded(json!({"not_github": false, "prs": prs}))
        }
    }
}

pub(super) fn inbox_inspect(
    scope: &Scope,
    input: InboxInspectRequest,
) -> Result<Value, BridgeError> {
    let (owner, name) = input
        .repository
        .split_once('/')
        .ok_or_else(|| BridgeError::new("invalid_request", "invalid GitHub repository"))?;
    if !github::safe_repository_pair(owner, name) || input.number == 0 || input.number > MAX_NUMBER
    {
        return Err(BridgeError::new("invalid_request", "invalid pull request"));
    }
    let repos = validated_repos(scope, &input.repos)?;
    let preview = inbox::inspect_scoped(
        &repos,
        &input.repository,
        input.number,
        crate::session::env::Multiplexer::None,
        |repo| scope.repository(repo).is_ok_and(|current| current == repo),
        |wt| scope.repository(wt).is_ok(),
    )
    .map_err(|error| BridgeError::new("github_error", error.to_string()))?;
    let mut targets = Vec::new();
    for (path, _) in preview.targets {
        if let Ok(canonical) = scope.repository(&path) {
            targets.push(canonical.to_string_lossy().into_owned());
        }
    }
    bounded(json!({
        "repository": input.repository,
        "number": input.number,
        "title": preview.title,
        "body": preview.body,
        "targets": targets,
    }))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn scoped_fake_gh_reports_partial_errors_and_uses_derived_item_url() {
        if let Some(root) = std::env::var_os("GITPANE_TEST_GITHUB_ROOT") {
            let root = PathBuf::from(root);
            let repo = root.join("workspace/repo");
            let scope = Scope::new(vec![root.join("workspace")]).unwrap();
            let listing = list(
                &scope,
                ListRequest {
                    repo: repo.clone(),
                    state: "open".into(),
                },
            )
            .unwrap();
            assert_eq!(
                listing["issues_error"],
                "gh request failed; check GitHub CLI access and network connection"
            );
            assert_eq!(listing["prs"][0]["number"], 7);
            assert_eq!(listing["prs"][0]["checks"], "failure");
            assert!(listing["prs"][0].get("url").is_none());
            let details = detail(
                &scope,
                DetailRequest {
                    repo: repo.clone(),
                    kind: "pr".into(),
                    number: 7,
                },
            )
            .unwrap();
            assert_eq!(details["title"], "Example");
            assert!(details["diff_error"].is_string());
            assert!(details["diff"].is_null());
            let outside = list(
                &scope,
                ListRequest {
                    repo: root.join("outside"),
                    state: "open".into(),
                },
            )
            .unwrap_err();
            assert_eq!(outside.code, "outside_workspace");
            let invalid = detail(
                &scope,
                DetailRequest {
                    repo,
                    kind: "https://evil.test".into(),
                    number: 7,
                },
            )
            .unwrap_err();
            assert_eq!(invalid.code, "invalid_request");
            let log = std::fs::read_to_string(root.join("gh.log")).unwrap();
            assert!(log.contains("https://github.com/owner/repo/pull/7"));
            assert!(!log.contains("evil.test"));
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let workspace = temp.path().join("workspace/repo");
        std::fs::create_dir_all(&workspace).unwrap();
        let repo = crate::git::test_fixture::TestRepo::init(&workspace);
        repo.add_remote("origin", "https://github.com/owner/repo.git");
        let outside = temp.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        crate::git::test_fixture::TestRepo::init(&outside);
        let bin = temp.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let gh = bin.join("gh");
        std::fs::write(&gh, r##"#!/bin/sh
printf '%s\n' "$@" >> "$GITPANE_TEST_GITHUB_LOG"
if [ "$1" = issue ] && [ "$2" = list ]; then exit 1; fi
if [ "$1" = pr ] && [ "$2" = list ]; then
  printf '%s' '[{"number":7,"title":"Example","state":"OPEN","statusCheckRollup":[{"state":"FAILURE"}],"url":"https://evil.test/"}]'
  exit 0
fi
if [ "$1" = pr ] && [ "$2" = view ]; then
  printf '%s' '{"number":7,"title":"Example","body":"text","comments":[]}'
  exit 0
fi
exit 1
"##).unwrap();
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        )))
        .unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "bridge::github::tests::scoped_fake_gh_reports_partial_errors_and_uses_derived_item_url", "--nocapture"])
            .env("PATH", path)
            .env("GITPANE_TEST_GITHUB_ROOT", temp.path())
            .env("GITPANE_TEST_GITHUB_LOG", temp.path().join("gh.log"))
            .output().unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn inbox_list_and_inspect_enforce_workspace_scope_and_deduplicate_repos() {
        if let Some(root) = std::env::var_os("GITPANE_TEST_INBOX_ROOT") {
            let root = PathBuf::from(root);
            let repo = root.join("workspace/repo");
            let local_only = root.join("workspace/local");
            let scope = Scope::new(vec![root.join("workspace")]).unwrap();

            let not_github = inbox_list(
                &scope,
                InboxListRequest {
                    scope: "selected".into(),
                    repo: Some(local_only.clone()),
                    repos: vec![local_only.clone()],
                    reviews: true,
                },
            )
            .unwrap();
            assert_eq!(not_github["not_github"], true);
            assert_eq!(not_github["prs"], json!([]));

            let selected = inbox_list(
                &scope,
                InboxListRequest {
                    scope: "selected".into(),
                    repo: Some(repo.clone()),
                    repos: vec![repo.clone(), repo.clone()],
                    reviews: true,
                },
            )
            .unwrap();
            assert_eq!(selected["not_github"], false);
            assert_eq!(selected["prs"].as_array().unwrap().len(), 1);
            assert_eq!(selected["prs"][0]["number"], 14);
            assert_eq!(selected["prs"][0]["local_count"], 1);

            let local = inbox_list(
                &scope,
                InboxListRequest {
                    scope: "local".into(),
                    repo: None,
                    repos: vec![repo.clone()],
                    reviews: true,
                },
            )
            .unwrap();
            assert_eq!(local["prs"].as_array().unwrap().len(), 1);
            assert_eq!(local["prs"][0]["repository"], "owner/repo");

            let preview = inbox_inspect(
                &scope,
                InboxInspectRequest {
                    repository: "owner/repo".into(),
                    number: 14,
                    repos: vec![repo.clone()],
                },
            )
            .unwrap();
            assert_eq!(preview["title"], "Scoped PR");
            assert_eq!(preview["targets"], json!([]));

            let outside = inbox_list(
                &scope,
                InboxListRequest {
                    scope: "selected".into(),
                    repo: Some(root.join("outside")),
                    repos: Vec::new(),
                    reviews: true,
                },
            )
            .unwrap_err();
            assert_eq!(outside.code, "outside_workspace");

            let invalid_scope = inbox_list(
                &scope,
                InboxListRequest {
                    scope: "off".into(),
                    repo: None,
                    repos: Vec::new(),
                    reviews: true,
                },
            )
            .unwrap_err();
            assert_eq!(invalid_scope.code, "invalid_request");

            let invalid_pr = inbox_inspect(
                &scope,
                InboxInspectRequest {
                    repository: "../evil".into(),
                    number: 14,
                    repos: Vec::new(),
                },
            )
            .unwrap_err();
            assert_eq!(invalid_pr.code, "invalid_request");
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let workspace = temp.path().join("workspace/repo");
        let local_only = temp.path().join("workspace/local");
        let outside = temp.path().join("outside");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(&local_only).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let repo = crate::git::test_fixture::TestRepo::init(&workspace);
        repo.add_remote("origin", "https://github.com/owner/repo.git");
        crate::git::test_fixture::TestRepo::init(&local_only);
        crate::git::test_fixture::TestRepo::init(&outside);
        let bin = temp.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let gh = bin.join("gh");
        std::fs::write(
            &gh,
            r##"#!/bin/sh
if [ "$1" = search ] && [ "$2" = prs ]; then
  case "$*" in
    *--repo=owner/repo*)
      printf '%s' '[{"number":14,"title":"Scoped PR","isDraft":false,"repository":{"nameWithOwner":"owner/repo"}}]'
      exit 0
      ;;
    *)
      printf '%s' '[{"number":14,"title":"Scoped PR","isDraft":false,"repository":{"nameWithOwner":"owner/repo"}},{"number":99,"title":"External PR","isDraft":false,"repository":{"nameWithOwner":"other/ext"}}]'
      exit 0
      ;;
  esac
fi
if [ "$1" = pr ] && [ "$2" = view ]; then
  printf '%s' '{"title":"Scoped PR","body":"Details","headRefName":"feat","headRepository":{"name":"repo"},"headRepositoryOwner":{"login":"owner"}}'
  exit 0
fi
exit 1
"##,
        )
        .unwrap();
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        )))
        .unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "bridge::github::tests::inbox_list_and_inspect_enforce_workspace_scope_and_deduplicate_repos",
                "--nocapture",
            ])
            .env("PATH", path)
            .env("GITPANE_TEST_INBOX_ROOT", temp.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
