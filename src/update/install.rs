use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use tempfile::{Builder, TempPath};
use wait_timeout::ChildExt;

use super::archive::extract_binary;
use super::{ArchiveKind, UpdateError};

const MAX_SMOKE_OUTPUT_BYTES: u64 = 8 * 1024;
const ETXTBSY_MAX_ATTEMPTS: usize = 20;

/// Retry `Command::spawn` on transient Linux `ETXTBSY` (`ExecutableFileBusy`),
/// which can occur in multi-threaded processes when a concurrent `fork()`
/// briefly duplicates an `O_CLOEXEC` write descriptor before `execve()`.
pub(crate) fn spawn_retrying_executable_busy<T, F>(spawn: F) -> io::Result<T>
where
    F: FnMut() -> io::Result<T>,
{
    spawn_retrying_executable_busy_with_sleep(spawn, thread::sleep)
}

pub(crate) fn spawn_retrying_executable_busy_with_sleep<T, F, S>(
    mut spawn: F,
    mut sleep: S,
) -> io::Result<T>
where
    F: FnMut() -> io::Result<T>,
    S: FnMut(Duration),
{
    let mut attempt = 0usize;
    loop {
        match spawn() {
            Ok(value) => return Ok(value),
            Err(err)
                if err.kind() == io::ErrorKind::ExecutableFileBusy
                    && attempt + 1 < ETXTBSY_MAX_ATTEMPTS =>
            {
                let delay_ms = (1u64 << attempt.min(5)).min(25);
                sleep(Duration::from_millis(delay_ms));
                attempt += 1;
            }
            Err(err) => return Err(err),
        }
    }
}

pub(crate) fn resolve_executable_paths() -> Result<(PathBuf, PathBuf), UpdateError> {
    let raw = std::env::current_exe().map_err(|err| {
        UpdateError::InstallIo(format!(
            "failed to locate current gitpane executable: {err}"
        ))
    })?;
    let canonical = std::fs::canonicalize(&raw).unwrap_or_else(|_| raw.clone());
    Ok((raw, canonical))
}

/// Probe write permission in the executable's directory before downloading so
/// unwritable paths (such as root-owned `/usr/local/bin`) fail immediately.
pub(crate) fn preflight_writable(target_exe: &Path) -> Result<(), UpdateError> {
    let parent = target_parent_dir(target_exe)?;
    match Builder::new()
        .prefix(".gitpane-update-probe-")
        .tempfile_in(parent)
    {
        Ok(_probe) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
            Err(permission_denied_error(parent))
        }
        Err(err) => Err(UpdateError::InstallIo(format!(
            "cannot stage update in {}: {err}",
            parent.display()
        ))),
    }
}

pub(crate) fn stage_binary_file(
    archive: File,
    kind: ArchiveKind,
    binary_name: &str,
    target_exe: &Path,
) -> Result<TempPath, UpdateError> {
    let parent = target_parent_dir(target_exe)?;
    let suffix = if binary_name.ends_with(".exe") {
        ".exe"
    } else {
        ""
    };
    let mut staged = Builder::new()
        .prefix(".gitpane-update-")
        .suffix(suffix)
        .tempfile_in(parent)
        .map_err(|err| {
            if err.kind() == io::ErrorKind::PermissionDenied {
                permission_denied_error(parent)
            } else {
                UpdateError::InstallIo(format!(
                    "failed creating staging file in {}: {err}",
                    parent.display()
                ))
            }
        })?;

    extract_binary(archive, kind, binary_name, staged.as_file_mut())?;
    staged
        .as_file_mut()
        .flush()
        .map_err(|err| UpdateError::InstallIo(format!("failed flushing staged binary: {err}")))?;
    staged.as_file().sync_all().map_err(|err| {
        UpdateError::InstallIo(format!("failed syncing staged binary to disk: {err}"))
    })?;

    #[cfg(unix)]
    set_unix_executable_mode(staged.path(), target_exe)?;

    // Close the write handle before executing (`ETXTBSY` on Linux, sharing
    // violation on Windows) or replacing the target binary.
    Ok(staged.into_temp_path())
}

/// Execute `<staged> --version` with a timeout before replacing the live
/// binary so incompatible architectures, missing shared libraries, or wrong
/// versions never overwrite a working installation.
pub(crate) fn verify_staged_binary(
    staged: &Path,
    expected_version: &str,
    timeout: Duration,
) -> Result<(), UpdateError> {
    let mut child = spawn_retrying_executable_busy(|| {
        Command::new(staged)
            .arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
    })
    .map_err(|err| {
        UpdateError::VerificationFailed(format!(
            "downloaded binary failed to execute ({err}).\n\
             Your system may not be compatible with this prebuilt binary; run `gitpane update --from-source` to build locally."
        ))
    })?;

    let stdout_handle = child.stdout.take().map(spawn_bounded_reader);
    let stderr_handle = child.stderr.take().map(spawn_bounded_reader);

    let status = match child.wait_timeout(timeout) {
        Ok(Some(status)) => status,
        Ok(None) => {
            let _ = child.kill();
            let _ = child.wait();
            drop(stdout_handle);
            drop(stderr_handle);
            return Err(UpdateError::VerificationFailed(format!(
                "downloaded binary timed out after {}s during `--version` verification.\n\
                 Leaving existing gitpane untouched.",
                timeout.as_secs()
            )));
        }
        Err(err) => {
            let _ = child.kill();
            let _ = child.wait();
            drop(stdout_handle);
            drop(stderr_handle);
            return Err(UpdateError::VerificationFailed(format!(
                "failed waiting for staged binary verification: {err}"
            )));
        }
    };

    let stdout = join_reader(stdout_handle);
    let stderr = join_reader(stderr_handle);

    if !status.success() {
        let stderr_detail = if stderr.trim().is_empty() {
            String::new()
        } else {
            format!("\n  stderr: {}", stderr.trim())
        };
        return Err(UpdateError::VerificationFailed(format!(
            "downloaded binary exited with {status} during `--version` verification.{stderr_detail}\n\
             Leaving existing gitpane untouched. Run `gitpane update --from-source` to build for this system."
        )));
    }

    let expected = format!("gitpane {expected_version}");
    let actual = stdout.trim();
    if actual != expected {
        return Err(UpdateError::VerificationFailed(format!(
            "downloaded binary reported unexpected version `{actual}` (expected `{expected}`).\n\
             Leaving existing gitpane untouched."
        )));
    }

    Ok(())
}

/// Atomically replace the running executable.
///
/// On Unix, renames the freshly created staged file over `target_exe` (a new
/// inode on the same filesystem, preserving Apple Silicon code signing and
/// keeping any symlink pointing to `target_exe` intact).
/// On Windows, delegates to `self_replace::self_replace` to handle the locked
/// running `.exe`, and drops `staged` to clean up the temporary file.
#[cfg(unix)]
pub(crate) fn replace_executable(staged: TempPath, target_exe: &Path) -> Result<(), UpdateError> {
    replace_executable_unix(staged, target_exe)
}

#[cfg(windows)]
pub(crate) fn replace_executable(staged: TempPath, _target_exe: &Path) -> Result<(), UpdateError> {
    self_replace::self_replace(&staged).map_err(|err| {
        UpdateError::InstallIo(format!(
            "failed replacing running gitpane executable: {err}"
        ))
    })?;
    drop(staged);
    Ok(())
}

#[cfg(unix)]
pub(crate) fn replace_executable_unix(
    staged: TempPath,
    target_exe: &Path,
) -> Result<(), UpdateError> {
    let parent = target_parent_dir(target_exe)?;
    staged.persist(target_exe).map_err(|err| {
        if err.error.kind() == io::ErrorKind::PermissionDenied {
            permission_denied_error(parent)
        } else {
            UpdateError::InstallIo(format!(
                "failed replacing {}: {}",
                target_exe.display(),
                err.error
            ))
        }
    })?;
    Ok(())
}

pub(crate) fn install_from_source(latest: &str, canonical_exe: &Path) -> Result<(), UpdateError> {
    if let Some(cargo_bin) = cargo_bin_dir()
        && canonical_exe.parent() != Some(cargo_bin.as_path())
    {
        println!(
            "note: `cargo install` writes to {}, which differs from the running binary at {}",
            cargo_bin.display(),
            canonical_exe.display()
        );
    }

    println!("Running: cargo install gitpane --version {latest} --locked");
    let status = Command::new("cargo")
        .args(["install", "gitpane", "--version", latest, "--locked"])
        .status();

    match status {
        Ok(s) if s.success() => {
            println!("Updated to v{latest}.");
            Ok(())
        }
        Ok(s) => Err(UpdateError::SourceInstallFailed(format!(
            "cargo install exited with {s}.\n\
             If v{latest} was tagged in the last few minutes it may still be propagating to crates.io; try again shortly."
        ))),
        Err(err) => Err(UpdateError::SourceInstallFailed(format!(
            "failed to run cargo: {err}\nMake sure cargo is installed (https://rustup.rs)."
        ))),
    }
}

fn target_parent_dir(target_exe: &Path) -> Result<&Path, UpdateError> {
    target_exe.parent().ok_or_else(|| {
        UpdateError::InstallIo(format!(
            "executable path {} has no parent directory",
            target_exe.display()
        ))
    })
}

fn permission_denied_error(dir: &Path) -> UpdateError {
    #[cfg(unix)]
    let hint = "Re-run with elevated permissions: `sudo gitpane update`.".to_string();
    #[cfg(not(unix))]
    let hint = "Re-run from an elevated terminal, or update the binary manually.".to_string();

    UpdateError::PermissionDenied {
        dir: dir.to_path_buf(),
        hint,
    }
}

#[cfg(unix)]
fn set_unix_executable_mode(staged_path: &Path, target_exe: &Path) -> Result<(), UpdateError> {
    use std::os::unix::fs::PermissionsExt;

    let mode = std::fs::metadata(target_exe)
        .map(|meta| (meta.permissions().mode() & 0o777) | 0o700)
        .unwrap_or(0o755);
    std::fs::set_permissions(staged_path, std::fs::Permissions::from_mode(mode)).map_err(|err| {
        UpdateError::InstallIo(format!("failed setting executable permissions: {err}"))
    })
}

fn cargo_bin_dir() -> Option<PathBuf> {
    if let Some(cargo_home) = std::env::var_os("CARGO_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(cargo_home).join("bin"));
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|v| !v.is_empty())?;
    Some(PathBuf::from(home).join(".cargo").join("bin"))
}

fn spawn_bounded_reader<R: Read + Send + 'static>(reader: R) -> thread::JoinHandle<String> {
    thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = reader.take(MAX_SMOKE_OUTPUT_BYTES).read_to_end(&mut buf);
        String::from_utf8_lossy(&buf).into_owned()
    })
}

fn join_reader(handle: Option<thread::JoinHandle<String>>) -> String {
    handle.and_then(|h| h.join().ok()).unwrap_or_default()
}
