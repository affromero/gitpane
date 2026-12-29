//! Auto-detected Leaf and RexStage preview / diff launchers.
//!
//! Menu items only surface when the corresponding binary is found on `PATH`,
//! keeping zero hard dependencies on Linux, Windows, or hosts without them.

use color_eyre::Result;
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::action::Action;
use crate::i18n::t;
use crate::repo_id::RepoId;
use crate::session::env::Multiplexer;
use crate::tui::Tui;

use super::{App, PendingLaunch, spawn_detached};

const IMAGE_EXTENSIONS: &[&str] = &[
    "avif", "bmp", "gif", "heic", "jpeg", "jpg", "png", "svg", "tif", "tiff", "webp",
];

const HTML_EXTENSIONS: &[&str] = &["htm", "html"];

/// Cached availability of optional rich viewers on `PATH`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct AvailableViewers {
    pub leaf: bool,
    pub rexstage: bool,
}

impl AvailableViewers {
    /// Probe `leaf` and `rexstage` against an explicit `PATH` value.
    pub(crate) fn detect_in(path_var: &OsStr) -> Self {
        Self {
            leaf: crate::git::executable_on_path_in("leaf", path_var),
            rexstage: crate::git::executable_on_path_in("rexstage", path_var),
        }
    }
}

/// Process-lifetime probe for optional rich viewers (`leaf`, `rexstage`).
pub(crate) fn available_viewers() -> AvailableViewers {
    static VIEWERS: OnceLock<AvailableViewers> = OnceLock::new();
    *VIEWERS.get_or_init(|| {
        let Some(path_var) = std::env::var_os("PATH") else {
            return AvailableViewers::default();
        };
        AvailableViewers::detect_in(&path_var)
    })
}

/// Whether `path` has a recognized image extension (case-insensitive).
pub(crate) fn is_image_path(path: &Path) -> bool {
    has_extension_in(path, IMAGE_EXTENSIONS)
}

/// Whether `path` has an HTML extension (case-insensitive).
pub(crate) fn is_html_path(path: &Path) -> bool {
    has_extension_in(path, HTML_EXTENSIONS)
}

fn has_extension_in(path: &Path, allowed: &[&str]) -> bool {
    path.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|ext| allowed.iter().any(|cand| ext.eq_ignore_ascii_case(cand)))
}

/// Encode a local absolute path as an RFC 8089 `file://` URI for `leaf browser`.
pub(crate) fn path_to_file_uri(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let mut encoded = String::with_capacity(raw.len() + 16);
    encoded.push_str("file://");
    if !raw.starts_with('/') {
        encoded.push('/');
    }
    for byte in raw.as_bytes() {
        let b = *byte;
        let is_unreserved =
            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'/' | b':');
        if is_unreserved {
            encoded.push(b as char);
        } else {
            encoded.push_str(&format!("%{b:02X}"));
        }
    }
    encoded
}

/// Select the Leaf launcher template (`{path}`) and target string for `target`.
///
/// On macOS, local `.html`/`.htm` files open with `leaf browser --webkit` using
/// a `file://` URI so interactive charts and HTML reports render with WebKit;
/// all other files (images, SVGs, CSVs, PDFs, Markdown, 3D meshes, code) open
/// with `leaf open`.
pub(crate) fn leaf_preview_template_and_target(
    target: &Path,
    is_macos: bool,
) -> (&'static str, String) {
    if is_macos && is_html_path(target) {
        ("leaf browser --webkit {path}", path_to_file_uri(target))
    } else {
        ("leaf open {path}", target.to_string_lossy().into_owned())
    }
}

/// Convert a repo-relative path into a forward-slash Git tree spec path.
/// Rejects absolute paths or parent-directory traversal components.
pub(crate) fn git_tree_spec_path(rel: &Path) -> std::result::Result<String, String> {
    let mut parts = Vec::new();
    for component in rel.components() {
        match component {
            Component::Normal(seg) => {
                let s = seg
                    .to_str()
                    .ok_or_else(|| t!("launch.path_not_utf8").to_string())?;
                parts.push(s);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(t!("launch.path_not_relative", path = rel.display()));
            }
        }
    }
    if parts.is_empty() {
        return Err(t!("launch.path_empty").to_string());
    }
    Ok(parts.join("/"))
}

/// Extract `HEAD:<rel>` from `repo_dir` into a uniquely named temp file
/// preserving the original extension so RexStage recognizes the image format.
pub(crate) fn stage_before_image_from_head(
    repo_dir: &Path,
    rel: &Path,
) -> std::result::Result<PathBuf, String> {
    let spec_rel = git_tree_spec_path(rel)?;
    let spec = format!("HEAD:{spec_rel}");
    let output = crate::git::process::git_command(repo_dir)
        .args(["show", &spec])
        .output()
        .map_err(|e| {
            t!(
                "launch.git_show_failed",
                error = crate::git::describe_spawn_error(&e)
            )
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let first = stderr
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or(t!("launch.not_in_head"));
        return Err(t!("launch.head_read_failed", error = first.trim()));
    }

    let temp_dir = std::env::temp_dir().join("gitpane-image-diff");
    std::fs::create_dir_all(&temp_dir).map_err(|e| t!("launch.temp_dir_failed", error = e))?;

    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let stem = rel
        .file_stem()
        .and_then(OsStr::to_str)
        .unwrap_or("before")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .take(40)
        .collect::<String>();
    let ext = rel
        .extension()
        .and_then(OsStr::to_str)
        .filter(|e| e.chars().all(|c| c.is_ascii_alphanumeric()))
        .unwrap_or("bin");
    let before_path = temp_dir.join(format!("{stem}-head-{pid}-{seq}.{ext}"));
    std::fs::write(&before_path, &output.stdout)
        .map_err(|e| t!("launch.temp_write_failed", error = e))?;
    Ok(before_path)
}

impl App {
    /// Open a changed file in Leaf in a sibling multiplexer split (or inline
    /// when outside a supported multiplexer).
    pub(in crate::app) fn preview_file_in_leaf(
        &mut self,
        id: &RepoId,
        rel: &Path,
        tui: &mut Tui,
    ) -> Result<()> {
        let Some(repo_dir) = self.file_op_dir(id) else {
            return Ok(());
        };
        let target = repo_dir.join(rel);
        if !target.exists() {
            self.action_tx.send(Action::Error(t!(
                "launch.file_missing",
                path = rel.display()
            )))?;
            return Ok(());
        }
        let dir = target.parent().map(Path::to_path_buf).unwrap_or(repo_dir);
        let (template, target_str) =
            leaf_preview_template_and_target(&target, cfg!(target_os = "macos"));
        let placement = if self.mux == Multiplexer::None {
            "inline"
        } else {
            "split-right"
        };
        let plan = crate::session::launcher::plan_with_target(
            Some(template),
            placement,
            &dir.to_string_lossy(),
            &target_str,
            None,
            self.mux,
        );
        self.run_launch_plan(plan, dir, "leaf preview", tui)
    }

    /// Review a repo or worktree diff against its base branch using `leaf diff`.
    pub(in crate::app) fn review_in_leaf(&mut self, id: &RepoId, tui: &mut Tui) -> Result<()> {
        let Some(path) = self.repo_list.resolve_target(id).map(|t| t.exec_path) else {
            return Ok(());
        };
        let base = self
            .config
            .review
            .base
            .clone()
            .or_else(|| crate::git::status::default_branch_name_at_path(&path));
        let Some(base) = base else {
            self.action_tx
                .send(Action::Error(t!("launch.no_base").into()))?;
            return Ok(());
        };
        let command = "leaf diff --base {base}".to_string();
        let placement = if self.mux == Multiplexer::None {
            "inline"
        } else {
            self.config.review.placement.as_str()
        };
        let plan = crate::session::launcher::plan(
            Some(&command),
            placement,
            &path.to_string_lossy(),
            Some(&base),
            self.mux,
        );
        if matches!(plan, crate::session::launcher::LaunchPlan::Ask) {
            self.start_placement_picker(PendingLaunch {
                dir: path.clone(),
                target: path,
                command: Some(command),
                base: Some(base),
                task: None,
                label: "leaf review",
            });
        } else {
            self.run_launch_plan(plan, path, "leaf review", tui)?;
        }
        Ok(())
    }

    /// Stage the `HEAD` version of a modified image to a temp file and open a
    /// before/after visual diff in RexStage (`rexstage diff <before> <after>`).
    pub(in crate::app) fn diff_image_in_rexstage(&mut self, id: &RepoId, rel: &Path) {
        let Some(repo_dir) = self.file_op_dir(id) else {
            return;
        };
        let after_path = repo_dir.join(rel);
        if !after_path.is_file() {
            let _ = self.action_tx.send(Action::Error(t!(
                "launch.image_missing",
                path = rel.display()
            )));
            return;
        }
        let rel_owned = rel.to_path_buf();
        let tx = self.action_tx.clone();
        tokio::task::spawn_blocking(move || {
            match stage_before_image_from_head(&repo_dir, &rel_owned) {
                Ok(before_path) => {
                    let argv = vec![
                        "rexstage".to_string(),
                        "diff".to_string(),
                        before_path.to_string_lossy().into_owned(),
                        after_path.to_string_lossy().into_owned(),
                    ];
                    spawn_detached(argv, repo_dir, tx, "rexstage diff");
                }
                Err(error) => {
                    let _ = tx.send(Action::Error(t!("launch.image_diff_failed", error = error)));
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::launcher::LaunchPlan;

    #[test]
    fn available_viewers_detects_executables_in_isolated_path() {
        let dir = tempfile::TempDir::new().unwrap();
        let path_var = dir.path().as_os_str();
        assert_eq!(
            AvailableViewers::detect_in(path_var),
            AvailableViewers {
                leaf: false,
                rexstage: false
            }
        );

        // A directory named `leaf` must not count as an executable.
        std::fs::create_dir(dir.path().join("leaf")).unwrap();
        assert!(!AvailableViewers::detect_in(path_var).leaf);
        std::fs::remove_dir(dir.path().join("leaf")).unwrap();

        let leaf_bin = dir.path().join("leaf");
        std::fs::write(&leaf_bin, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // Non-executable file must be ignored on Unix.
            std::fs::set_permissions(&leaf_bin, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(!AvailableViewers::detect_in(path_var).leaf);
            std::fs::set_permissions(&leaf_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert_eq!(
            AvailableViewers::detect_in(path_var),
            AvailableViewers {
                leaf: true,
                rexstage: false
            }
        );

        let stage_bin = dir.path().join("rexstage");
        std::fs::write(&stage_bin, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&stage_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert_eq!(
            AvailableViewers::detect_in(path_var),
            AvailableViewers {
                leaf: true,
                rexstage: true
            }
        );
    }

    #[test]
    fn image_and_html_extension_checks_are_case_insensitive() {
        assert!(is_image_path(Path::new("plots/loss.PNG")));
        assert!(is_image_path(Path::new("diagram.svg")));
        assert!(is_image_path(Path::new("frame.webp")));
        assert!(!is_image_path(Path::new("notes.md")));
        assert!(!is_image_path(Path::new("Makefile")));

        assert!(is_html_path(Path::new("chart.HTML")));
        assert!(is_html_path(Path::new("index.htm")));
        assert!(!is_html_path(Path::new("chart.svg")));
    }

    #[test]
    fn leaf_preview_uses_webkit_file_uri_for_macos_html_and_open_otherwise() {
        let html = Path::new("/tmp/my plots/chart #1.html");
        let (tpl, target) = leaf_preview_template_and_target(html, true);
        assert_eq!(tpl, "leaf browser --webkit {path}");
        assert_eq!(target, "file:///tmp/my%20plots/chart%20%231.html");

        let (tpl_linux, target_linux) = leaf_preview_template_and_target(html, false);
        assert_eq!(tpl_linux, "leaf open {path}");
        assert_eq!(target_linux, "/tmp/my plots/chart #1.html");

        let png = Path::new("/tmp/a b/plot.png");
        let (tpl_png, target_png) = leaf_preview_template_and_target(png, true);
        assert_eq!(tpl_png, "leaf open {path}");
        assert_eq!(target_png, "/tmp/a b/plot.png");
    }

    #[test]
    fn git_tree_spec_path_normalizes_and_rejects_traversal() {
        assert_eq!(
            git_tree_spec_path(Path::new("assets/img/render.png")).unwrap(),
            "assets/img/render.png"
        );
        assert!(git_tree_spec_path(Path::new("../secret.png")).is_err());
        assert!(git_tree_spec_path(Path::new("/abs/file.png")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn leaf_preview_plan_quotes_malicious_filenames_safely() {
        let dir = tempfile::TempDir::new().unwrap();
        let marker = dir.path().join("pwned");
        let nasty = dir.path().join(format!(
            "a'b $(touch {}) `echo hi` $HOME.png",
            marker.display()
        ));
        let (tpl, target) = leaf_preview_template_and_target(&nasty, true);
        let plan = crate::session::launcher::plan_with_target(
            Some(tpl),
            "split-right",
            &dir.path().to_string_lossy(),
            &target,
            None,
            Multiplexer::Rex,
        );
        let LaunchPlan::Backend {
            mux: Multiplexer::Rex,
            command: Some(shell_cmd),
            ..
        } = plan
        else {
            panic!("expected Rex backend launch plan");
        };

        // Put a stub `leaf` executable in an isolated PATH dir so `exec leaf`
        // runs it even if the generated shell command uses `exec` or subshells.
        let bin_dir = tempfile::TempDir::new().unwrap();
        let stub = bin_dir.path().join("leaf");
        std::fs::write(&stub, "#!/bin/sh\nprintf '%s' \"$2\"\n").unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path_env = match std::env::var_os("PATH") {
            Some(existing) => {
                let mut joined = std::ffi::OsString::from(bin_dir.path().as_os_str());
                joined.push(":");
                joined.push(existing);
                joined
            }
            None => std::ffi::OsString::from(bin_dir.path().as_os_str()),
        };
        let out = std::process::Command::new("sh")
            .args(["-c", &shell_cmd])
            .env("PATH", path_env)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout), target);
        assert!(!marker.exists(), "command substitution must not execute");
    }

    #[test]
    fn stage_before_image_extracts_exact_head_bytes_and_rejects_missing_head_file() {
        if !crate::git::git_test_available() {
            return;
        }
        let dir = tempfile::TempDir::new().unwrap();
        let repo = crate::git::test_fixture::TestRepo::init(dir.path());
        let head_bytes: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR-head";
        let work_bytes: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR-modified";
        std::fs::create_dir_all(dir.path().join("renders")).unwrap();
        std::fs::write(dir.path().join("renders/frame.png"), head_bytes).unwrap();
        repo.stage_paths(&["renders/frame.png"]);
        repo.commit_index("add frame");

        std::fs::write(dir.path().join("renders/frame.png"), work_bytes).unwrap();
        let before =
            stage_before_image_from_head(dir.path(), Path::new("renders/frame.png")).unwrap();
        assert_eq!(before.extension().and_then(OsStr::to_str), Some("png"));
        assert_eq!(std::fs::read(&before).unwrap(), head_bytes);
        let _ = std::fs::remove_file(&before);

        // Newly added file not yet committed in HEAD returns a clear error.
        std::fs::write(dir.path().join("renders/new.png"), work_bytes).unwrap();
        let err =
            stage_before_image_from_head(dir.path(), Path::new("renders/new.png")).unwrap_err();
        assert!(err.contains("HEAD"), "unexpected error: {err}");
    }
}
