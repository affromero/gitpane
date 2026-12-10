mod archive;
mod fetch;
mod install;
#[cfg(test)]
mod tests;

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::hash::is_sha256_hex;

pub(crate) const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const SMOKE_CHECK_TIMEOUT: Duration = Duration::from_secs(5);

/// Options controlling `gitpane update` CLI execution.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct UpdateOptions {
    pub(crate) check_only: bool,
    pub(crate) from_source: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum UpdateError {
    Network(String),
    InvalidRelease(String),
    ManagedInstall {
        manager: &'static str,
        path: PathBuf,
        hint: String,
    },
    UnsupportedTarget {
        os: String,
        arch: String,
        env: String,
        latest: String,
    },
    MissingAsset {
        asset: String,
        latest: String,
    },
    UntrustedUrl(String),
    MissingChecksum(String),
    ChecksumMismatch {
        expected: String,
        actual: String,
    },
    DownloadTooLarge {
        max_bytes: u64,
    },
    Archive(String),
    PermissionDenied {
        dir: PathBuf,
        hint: String,
    },
    VerificationFailed(String),
    InstallIo(String),
    SourceInstallFailed(String),
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Network(msg) => write!(f, "{msg}"),
            Self::InvalidRelease(msg) => write!(f, "invalid GitHub release metadata: {msg}"),
            Self::ManagedInstall {
                manager,
                path,
                hint,
            } => write!(
                f,
                "gitpane at {} appears to be managed by {manager}.\n{hint}",
                path.display()
            ),
            Self::UnsupportedTarget {
                os,
                arch,
                env,
                latest,
            } => {
                let target_desc = if env.is_empty() {
                    format!("{os}/{arch}")
                } else {
                    format!("{os}/{arch} ({env})")
                };
                write!(
                    f,
                    "no prebuilt binary is available for {target_desc} (latest: v{latest}).\n\
                     Run `gitpane update --from-source` to build with cargo, or update through your package manager."
                )
            }
            Self::MissingAsset { asset, latest } => write!(
                f,
                "release v{latest} does not include expected asset `{asset}`.\n\
                 If v{latest} was just published, wait a minute and retry, or run `gitpane update --from-source`."
            ),
            Self::UntrustedUrl(url) => {
                write!(f, "refusing unexpected download URL: {url}")
            }
            Self::MissingChecksum(asset) => write!(
                f,
                "release asset `{asset}` has no SHA-256 digest; refusing unverified download"
            ),
            Self::ChecksumMismatch { expected, actual } => write!(
                f,
                "SHA-256 checksum mismatch for downloaded archive\n  expected: {expected}\n  actual:   {actual}"
            ),
            Self::DownloadTooLarge { max_bytes } => write!(
                f,
                "release archive exceeds maximum allowed size ({} MiB)",
                max_bytes / (1024 * 1024)
            ),
            Self::Archive(msg) => write!(f, "failed to extract release archive: {msg}"),
            Self::PermissionDenied { dir, hint } => {
                write!(
                    f,
                    "cannot write to {}: permission denied.\n{hint}",
                    dir.display()
                )
            }
            Self::VerificationFailed(msg) => write!(f, "{msg}"),
            Self::InstallIo(msg) => write!(f, "{msg}"),
            Self::SourceInstallFailed(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for UpdateError {}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Release {
    pub(crate) tag_name: String,
    #[serde(default)]
    pub(crate) assets: Vec<ReleaseAsset>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct ReleaseAsset {
    pub(crate) name: String,
    pub(crate) browser_download_url: String,
    #[serde(default)]
    pub(crate) size: u64,
    #[serde(default)]
    pub(crate) digest: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArchiveKind {
    TarGz,
    Zip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ReleaseTarget {
    pub(crate) triple: &'static str,
    pub(crate) archive: ArchiveKind,
    pub(crate) binary_name: &'static str,
}

impl ReleaseTarget {
    pub(crate) fn asset_name(self) -> String {
        let ext = match self.archive {
            ArchiveKind::TarGz => "tar.gz",
            ArchiveKind::Zip => "zip",
        };
        format!("gitpane-{}.{ext}", self.triple)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PackageManager {
    pub(crate) name: &'static str,
    pub(crate) hint: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ChecksumSource {
    InlineDigest(String),
    Sha256SumsUrl(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PrebuiltPlan {
    pub(crate) version: String,
    pub(crate) target: ReleaseTarget,
    pub(crate) asset_name: String,
    pub(crate) asset_url: String,
    pub(crate) expected_size: Option<u64>,
    pub(crate) checksum: ChecksumSource,
}

/// Check GitHub for a newer release for the TUI startup notification.
///
/// Returns `Some(version)` when a newer release exists, or `None` when already
/// up to date or on any network/parse error (fail silently).
pub(crate) fn check_latest() -> Option<String> {
    let release = fetch::fetch_latest_release_silent()?;
    release_update_version(&release.tag_name, CURRENT_VERSION)
}

/// Execute `gitpane update`.
pub(crate) fn run_cli(options: UpdateOptions) -> Result<(), UpdateError> {
    let endpoints = fetch::EndpointConfig::production();
    let base = CURRENT_VERSION;
    println!("gitpane v{}: checking for updates...", gitpane::VERSION);
    if gitpane::VERSION != base {
        println!(
            "note: this build sets a custom version; update checks compare against base version {base}"
        );
    }

    let release = fetch::fetch_latest_release(&endpoints)?;
    let Some(latest) = newer_release_version(&release.tag_name, base)? else {
        println!("gitpane v{base} is already up to date.");
        return Ok(());
    };

    if options.check_only {
        println!("Update available: v{base} -> v{latest}");
        println!("Run `gitpane update` to install.");
        return Ok(());
    }

    let (raw_exe, canonical_exe) = install::resolve_executable_paths()?;
    if let Some(managed) = detect_package_manager(&raw_exe, &canonical_exe) {
        return Err(UpdateError::ManagedInstall {
            manager: managed.name,
            path: canonical_exe,
            hint: managed.hint,
        });
    }

    if options.from_source {
        return install::install_from_source(&latest, &canonical_exe);
    }

    let plan = plan_prebuilt_update(
        &release,
        &latest,
        std::env::consts::OS,
        std::env::consts::ARCH,
        current_target_env(),
        &endpoints,
    )?;

    install::preflight_writable(&canonical_exe)?;

    let started = Instant::now();
    println!(
        "Updating gitpane v{base} -> v{} ({})",
        plan.version, plan.target.triple
    );

    apply_prebuilt_update(&endpoints, &plan, &canonical_exe, SMOKE_CHECK_TIMEOUT)?;

    println!(
        "Updated gitpane v{base} -> v{} ({}) in {:.1}s.",
        plan.version,
        canonical_exe.display(),
        started.elapsed().as_secs_f64()
    );
    Ok(())
}

fn apply_prebuilt_update(
    endpoints: &fetch::EndpointConfig,
    plan: &PrebuiltPlan,
    canonical_exe: &Path,
    smoke_timeout: Duration,
) -> Result<(), UpdateError> {
    let expected_sha256 = resolve_checksum(endpoints, plan)?;
    let archive_file = fetch::download_and_verify(
        endpoints,
        &plan.asset_url,
        &plan.asset_name,
        plan.expected_size,
        &expected_sha256,
    )?;

    let staged = install::stage_binary_file(
        archive_file,
        plan.target.archive,
        plan.target.binary_name,
        canonical_exe,
    )?;
    install::verify_staged_binary(staged.as_ref(), &plan.version, smoke_timeout)?;
    install::replace_executable(staged, canonical_exe)
}

fn resolve_checksum(
    endpoints: &fetch::EndpointConfig,
    plan: &PrebuiltPlan,
) -> Result<String, UpdateError> {
    match &plan.checksum {
        ChecksumSource::InlineDigest(digest) => Ok(digest.clone()),
        ChecksumSource::Sha256SumsUrl(url) => {
            let body = fetch::fetch_sha256sums(endpoints, url)?;
            parse_sha256sums(&body, &plan.asset_name)
                .ok_or_else(|| UpdateError::MissingChecksum(plan.asset_name.clone()))
        }
    }
}

pub(crate) fn current_target_env() -> &'static str {
    #[cfg(target_env = "musl")]
    {
        "musl"
    }
    #[cfg(target_env = "gnu")]
    {
        "gnu"
    }
    #[cfg(target_env = "msvc")]
    {
        "msvc"
    }
    #[cfg(not(any(target_env = "musl", target_env = "gnu", target_env = "msvc")))]
    {
        ""
    }
}

/// Map `(os, arch, env)` to the prebuilt GitHub Release target published by
/// `.github/workflows/release.yml`.
pub(crate) fn release_target_for(os: &str, arch: &str, env: &str) -> Option<ReleaseTarget> {
    match (os, arch, env) {
        ("macos", "aarch64", _) => Some(ReleaseTarget {
            triple: "aarch64-apple-darwin",
            archive: ArchiveKind::TarGz,
            binary_name: "gitpane",
        }),
        ("macos", "x86_64", _) => Some(ReleaseTarget {
            triple: "x86_64-apple-darwin",
            archive: ArchiveKind::TarGz,
            binary_name: "gitpane",
        }),
        // Prefer the static musl binary on Linux x86_64 so glibc version
        // differences across distributions cannot break the update.
        ("linux", "x86_64", _) => Some(ReleaseTarget {
            triple: "x86_64-unknown-linux-musl",
            archive: ArchiveKind::TarGz,
            binary_name: "gitpane",
        }),
        // Release CI publishes aarch64-unknown-linux-gnu only (no ARM64 musl).
        ("linux", "aarch64", "musl") => None,
        ("linux", "aarch64", _) => Some(ReleaseTarget {
            triple: "aarch64-unknown-linux-gnu",
            archive: ArchiveKind::TarGz,
            binary_name: "gitpane",
        }),
        ("windows", "x86_64", _) => Some(ReleaseTarget {
            triple: "x86_64-pc-windows-msvc",
            archive: ArchiveKind::Zip,
            binary_name: "gitpane.exe",
        }),
        _ => None,
    }
}

pub(crate) fn plan_prebuilt_update(
    release: &Release,
    latest: &str,
    os: &str,
    arch: &str,
    env: &str,
    endpoints: &fetch::EndpointConfig,
) -> Result<PrebuiltPlan, UpdateError> {
    let target =
        release_target_for(os, arch, env).ok_or_else(|| UpdateError::UnsupportedTarget {
            os: os.to_string(),
            arch: arch.to_string(),
            env: env.to_string(),
            latest: latest.to_string(),
        })?;

    let asset_name = target.asset_name();
    let asset = release
        .assets
        .iter()
        .find(|item| item.name == asset_name)
        .ok_or_else(|| UpdateError::MissingAsset {
            asset: asset_name.clone(),
            latest: latest.to_string(),
        })?;

    let expected_url = endpoints.expected_asset_url(&release.tag_name, &asset_name);
    if asset.browser_download_url != expected_url {
        return Err(UpdateError::UntrustedUrl(
            asset.browser_download_url.clone(),
        ));
    }

    let checksum = if let Some(digest) = asset.digest.as_deref() {
        let parsed = parse_sha256_digest(digest).ok_or_else(|| {
            UpdateError::InvalidRelease(format!("malformed digest for `{asset_name}`: `{digest}`"))
        })?;
        ChecksumSource::InlineDigest(parsed)
    } else if let Some(sums_asset) = release.assets.iter().find(|item| item.name == "SHA256SUMS") {
        let expected_sums_url = endpoints.expected_asset_url(&release.tag_name, "SHA256SUMS");
        if sums_asset.browser_download_url != expected_sums_url {
            return Err(UpdateError::UntrustedUrl(
                sums_asset.browser_download_url.clone(),
            ));
        }
        ChecksumSource::Sha256SumsUrl(sums_asset.browser_download_url.clone())
    } else {
        return Err(UpdateError::MissingChecksum(asset_name));
    };

    Ok(PrebuiltPlan {
        version: latest.to_string(),
        target,
        asset_name,
        asset_url: asset.browser_download_url.clone(),
        expected_size: (asset.size > 0).then_some(asset.size),
        checksum,
    })
}

/// Detect whether the running binary lives inside an external package manager
/// or the bundled VS Code extension directory.
pub(crate) fn detect_package_manager(
    raw_exe: &Path,
    canonical_exe: &Path,
) -> Option<PackageManager> {
    if is_vscode_bundled_dir(canonical_exe) || is_vscode_bundled_dir(raw_exe) {
        return Some(PackageManager {
            name: "the Gitpane VS Code extension",
            hint: "Update Gitpane through your editor's Extensions view.".to_string(),
        });
    }

    for path in [canonical_exe, raw_exe] {
        if let Some(manager) = classify_package_manager_path(path) {
            return Some(manager);
        }
    }

    None
}

fn is_vscode_bundled_dir(exe: &Path) -> bool {
    let Some(bin_dir) = exe.parent() else {
        return false;
    };
    let Some(ext_root) = bin_dir.parent() else {
        return false;
    };
    let manifest = ext_root.join("package.json");
    let Ok(text) = std::fs::read_to_string(manifest) else {
        return false;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return false;
    };
    matches!(
        value.get("name").and_then(serde_json::Value::as_str),
        Some("gitpane-vscode" | "gitpane-explorer")
    )
}

pub(crate) fn classify_package_manager_path(path: &Path) -> Option<PackageManager> {
    let raw = path.to_string_lossy();
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    let is_unix_root = stripped.starts_with('/');
    let lower: Vec<String> = stripped
        .split(['/', '\\'])
        .filter(|part| !part.is_empty() && *part != ".")
        .map(str::to_ascii_lowercase)
        .collect();

    if lower.iter().any(|part| {
        part.starts_with("affromero.gitpane-vscode") || part.starts_with("gitpane.gitpane-explorer")
    }) {
        return Some(PackageManager {
            name: "the Gitpane VS Code extension",
            hint: "Update Gitpane through your editor's Extensions view.".to_string(),
        });
    }

    if has_adjacent_pair(&lower, "cellar", "gitpane")
        || has_adjacent_triple(&lower, "homebrew", "opt", "gitpane")
    {
        return Some(PackageManager {
            name: "Homebrew",
            hint: "Run `brew upgrade gitpane` to update.".to_string(),
        });
    }

    if is_unix_root && lower.starts_with(&["nix".to_string(), "store".to_string()]) {
        return Some(PackageManager {
            name: "Nix",
            hint: "Update gitpane through your Nix profile or configuration.".to_string(),
        });
    }

    if is_unix_root
        && (lower.starts_with(&["usr".to_string(), "pkg".to_string()])
            || lower.starts_with(&["opt".to_string(), "pkg".to_string()]))
    {
        return Some(PackageManager {
            name: "pkgsrc",
            hint: "Run `pkgin upgrade gitpane` (or update `devel/gitpane` in pkgsrc) to update."
                .to_string(),
        });
    }

    if is_unix_root
        && lower.starts_with(&["opt".to_string(), "local".to_string(), "bin".to_string()])
    {
        return Some(PackageManager {
            name: "MacPorts",
            hint: "Run `sudo port upgrade gitpane` to update.".to_string(),
        });
    }

    if is_unix_root && lower.first().map(String::as_str) == Some("snap") {
        return Some(PackageManager {
            name: "Snap",
            hint: "Run `sudo snap refresh gitpane` to update.".to_string(),
        });
    }

    if is_unix_root && lower.starts_with(&["app".to_string(), "bin".to_string()]) {
        return Some(PackageManager {
            name: "Flatpak",
            hint: "Update gitpane through Flatpak.".to_string(),
        });
    }

    if has_adjacent_triple(&lower, "scoop", "apps", "gitpane")
        || has_adjacent_pair(&lower, "scoop", "shims")
    {
        return Some(PackageManager {
            name: "Scoop",
            hint: "Run `scoop update gitpane` to update.".to_string(),
        });
    }

    if has_adjacent_pair(&lower, "chocolatey", "bin")
        || has_adjacent_pair(&lower, "chocolatey", "lib")
    {
        return Some(PackageManager {
            name: "Chocolatey",
            hint: "Run `choco upgrade gitpane` to update.".to_string(),
        });
    }

    if has_adjacent_triple(&lower, "microsoft", "winget", "packages")
        || has_adjacent_pair(&lower, "winget", "links")
    {
        return Some(PackageManager {
            name: "WinGet",
            hint: "Run `winget upgrade gitpane` to update.".to_string(),
        });
    }

    if is_unix_root
        && ((lower.len() == 3 && lower[0] == "usr" && lower[1] == "bin")
            || (lower.len() == 2 && lower[0] == "bin"))
    {
        return Some(PackageManager {
            name: "your system package manager",
            hint: "Update gitpane through your system package manager.".to_string(),
        });
    }

    None
}

fn has_adjacent_pair(parts: &[String], first: &str, second: &str) -> bool {
    parts
        .windows(2)
        .any(|window| window[0] == first && window[1] == second)
}

fn has_adjacent_triple(parts: &[String], first: &str, second: &str, third: &str) -> bool {
    parts
        .windows(3)
        .any(|window| window[0] == first && window[1] == second && window[2] == third)
}

/// Parse a GitHub release asset digest of the form `"sha256:<64 hex>"`.
pub(crate) fn parse_sha256_digest(digest: &str) -> Option<String> {
    let hex = digest.trim().strip_prefix("sha256:")?;
    let normalized = hex.to_ascii_lowercase();
    is_sha256_hex(&normalized).then_some(normalized)
}

/// Parse a `SHA256SUMS` manifest (supporting both `"  "` and `" *"` separators)
/// and return the normalized lowercase SHA-256 hex digest for `asset_name`.
pub(crate) fn parse_sha256sums(body: &str, asset_name: &str) -> Option<String> {
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let (digest, rest) = trimmed
            .split_once("  ")
            .or_else(|| trimmed.split_once(" *"))?;
        let filename = rest.trim().strip_prefix("./").unwrap_or(rest.trim());
        if filename == asset_name {
            let normalized = digest.to_ascii_lowercase();
            if is_sha256_hex(&normalized) {
                return Some(normalized);
            }
        }
    }
    None
}

pub(crate) fn release_update_version(tag: &str, current_version: &str) -> Option<String> {
    let remote = parse_semver(tag)?;
    let local = parse_semver(current_version)?;
    if remote > local {
        Some(tag.strip_prefix('v').unwrap_or(tag).to_string())
    } else {
        None
    }
}

pub(crate) fn newer_release_version(
    tag: &str,
    current_version: &str,
) -> Result<Option<String>, UpdateError> {
    let remote = parse_semver(tag)
        .ok_or_else(|| UpdateError::InvalidRelease(format!("unrecognized tag `{tag}`")))?;
    let local = parse_semver(current_version).ok_or_else(|| {
        UpdateError::InvalidRelease(format!("unrecognized local version `{current_version}`"))
    })?;
    if remote > local {
        Ok(Some(tag.strip_prefix('v').unwrap_or(tag).to_string()))
    } else {
        Ok(None)
    }
}

/// Parse a strict version string like `"v0.21.0"` or `"0.21.0"` into
/// `(major, minor, patch)`.
pub(crate) fn parse_semver(s: &str) -> Option<(u32, u32, u32)> {
    let s = s.strip_prefix('v').unwrap_or(s);
    let mut parts = s.split('.');
    let major = parse_numeric_component(parts.next()?)?;
    let minor = parse_numeric_component(parts.next()?)?;
    let patch = parse_numeric_component(parts.next()?)?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

fn parse_numeric_component(part: &str) -> Option<u32> {
    if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    part.parse().ok()
}
