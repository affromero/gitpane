//! # gitpane
//!
//! `gitpane` is a multi repo Git workspace dashboard for the terminal.
//!
//! The package is distributed primarily as a command line application. This
//! small library target gives docs.rs and Rust documentation tooling a stable
//! package page.
//!
//! Install and run:
//!
//! ```text
//! cargo install gitpane
//! gitpane
//! gitpane diagnostic
//! ```
//!
//! The public library surface is intentionally small.

/// The current gitpane version.
///
/// Precedence:
/// 1. `GITPANE_BUILD_OVERWRITE_VERSION` when set to a non-empty value at build time.
/// 2. `GITPANE_BUILD_VERSION` emitted by `build.rs` (appends `+<short-sha>` for
///    local Git builds not pointing at the exact `v<CARGO_PKG_VERSION>` tag).
/// 3. Plain `CARGO_PKG_VERSION` for tagged release builds and crates.io installs.
pub const VERSION: &str = match option_env!("GITPANE_BUILD_OVERWRITE_VERSION") {
    Some(v) if !v.is_empty() => v,
    _ => match option_env!("GITPANE_BUILD_VERSION") {
        Some(v) if !v.is_empty() => v,
        _ => env!("CARGO_PKG_VERSION"),
    },
};

#[cfg(test)]
mod tests {
    use super::VERSION;

    #[test]
    fn version_starts_with_package_version_and_has_valid_optional_commit_suffix() {
        let base = env!("CARGO_PKG_VERSION");
        if let Some(suffix) = VERSION.strip_prefix(base) {
            if !suffix.is_empty() {
                let sha = suffix
                    .strip_prefix('+')
                    .expect("local build metadata must start with '+'");
                assert!(
                    sha.len() >= 7 && sha.bytes().all(|b| b.is_ascii_hexdigit()),
                    "unexpected commit suffix: {suffix}"
                );
            }
        } else {
            // Only possible when GITPANE_BUILD_OVERWRITE_VERSION is explicitly set.
            assert!(
                option_env!("GITPANE_BUILD_OVERWRITE_VERSION").is_some_and(|v| !v.is_empty()),
                "VERSION `{VERSION}` does not start with base `{base}`"
            );
        }
    }
}
