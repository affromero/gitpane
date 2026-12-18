//! Populate `GITPANE_BUILD_VERSION` with a short commit suffix (`+abcdef0`)
//! when building locally from a Git checkout that is not at the exact release
//! tag `v<CARGO_PKG_VERSION>`.
//!
//! Tagged release builds, crates.io source tarballs (no `.git`), and hosts
//! without `git` on `PATH` fall back cleanly to plain `CARGO_PKG_VERSION`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const GIT_ENV_OVERRIDES: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_PREFIX",
    "GIT_SUPER_PREFIX",
];

fn main() {
    println!("cargo:rerun-if-env-changed=GITPANE_BUILD_OVERWRITE_VERSION");
    println!("cargo:rerun-if-env-changed=GITHUB_REF_TYPE");
    println!("cargo:rerun-if-env-changed=GITHUB_REF_NAME");

    let pkg_version = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    if let Ok(override_ver) = std::env::var("GITPANE_BUILD_OVERWRITE_VERSION")
        && !override_ver.is_empty()
    {
        println!("cargo:rustc-env=GITPANE_BUILD_VERSION={override_ver}");
        return;
    }

    if is_release_tag_env(&pkg_version) {
        println!("cargo:rustc-env=GITPANE_BUILD_VERSION={pkg_version}");
        return;
    }

    let manifest_dir = std::env::var_os("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));

    let Some(git_dir) = resolve_git_dir(&manifest_dir) else {
        println!("cargo:rustc-env=GITPANE_BUILD_VERSION={pkg_version}");
        return;
    };

    emit_rerun_for_head(&git_dir);

    let version = resolve_local_version(&manifest_dir, &pkg_version).unwrap_or(pkg_version);
    println!("cargo:rustc-env=GITPANE_BUILD_VERSION={version}");
}

/// Resolve `<manifest_dir>/.git` for both standard clones and linked worktrees.
fn resolve_git_dir(manifest_dir: &Path) -> Option<PathBuf> {
    let dot_git = manifest_dir.join(".git");
    if dot_git.is_dir() {
        return Some(dot_git);
    }
    if dot_git.is_file() {
        let content = fs::read_to_string(&dot_git).ok()?;
        let raw = content.trim().strip_prefix("gitdir:")?.trim();
        let path = PathBuf::from(raw);
        let resolved = if path.is_absolute() {
            path
        } else {
            manifest_dir.join(path)
        };
        if resolved.is_dir() {
            return Some(resolved);
        }
    }
    None
}

/// Tell Cargo to rerun `build.rs` when `HEAD` or its target ref changes.
fn emit_rerun_for_head(git_dir: &Path) {
    let head_path = git_dir.join("HEAD");
    if head_path.exists() {
        println!("cargo:rerun-if-changed={}", head_path.display());
    }
    let common_dir = resolve_common_dir(git_dir);
    let packed_refs = common_dir.join("packed-refs");
    if packed_refs.exists() {
        println!("cargo:rerun-if-changed={}", packed_refs.display());
    }
    if let Ok(head) = fs::read_to_string(&head_path)
        && let Some(ref_name) = head.trim().strip_prefix("ref:")
    {
        let ref_rel = ref_name.trim();
        let candidate_in_git = git_dir.join(ref_rel);
        let candidate_in_common = common_dir.join(ref_rel);
        if candidate_in_git.exists() {
            println!("cargo:rerun-if-changed={}", candidate_in_git.display());
        } else if candidate_in_common.exists() {
            println!("cargo:rerun-if-changed={}", candidate_in_common.display());
        }
    }
}

fn resolve_common_dir(git_dir: &Path) -> PathBuf {
    let commondir_file = git_dir.join("commondir");
    if let Ok(raw) = fs::read_to_string(&commondir_file) {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            return if p.is_absolute() { p } else { git_dir.join(p) };
        }
    }
    git_dir.to_path_buf()
}

fn is_release_tag_env(pkg_version: &str) -> bool {
    let expected_tag = format!("v{pkg_version}");
    std::env::var("GITHUB_REF_TYPE").ok().as_deref() == Some("tag")
        && std::env::var("GITHUB_REF_NAME").ok().as_deref() == Some(expected_tag.as_str())
}

fn git_stdout(manifest_dir: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new("git");
    for var in GIT_ENV_OVERRIDES {
        cmd.env_remove(var);
    }
    let output = cmd.args(args).current_dir(manifest_dir).output().ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

fn resolve_local_version(manifest_dir: &Path, pkg_version: &str) -> Option<String> {
    let expected_tag = format!("v{pkg_version}");
    if let Some(tags) = git_stdout(manifest_dir, &["tag", "--points-at", "HEAD"])
        && tags.lines().any(|line| line.trim() == expected_tag)
    {
        return Some(pkg_version.to_string());
    }

    let raw_sha = git_stdout(manifest_dir, &["rev-parse", "--short=7", "HEAD"])?;
    let sha = raw_sha.trim();
    if sha.len() >= 7 && sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(format!("{pkg_version}+{sha}"))
    } else {
        None
    }
}
