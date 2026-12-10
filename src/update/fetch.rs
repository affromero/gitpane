use std::fs::File;
use std::io::{self, IsTerminal, Read, Seek, SeekFrom, Write};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::hash::hex;

use super::{CURRENT_VERSION, Release, UpdateError};

const GITHUB_API_URL: &str = "https://api.github.com/repos/affromero/gitpane/releases/latest";
const GITHUB_DOWNLOAD_BASE: &str = "https://github.com/affromero/gitpane/releases/download";
const USER_AGENT: &str = concat!("gitpane/", env!("CARGO_PKG_VERSION"));

const MAX_RELEASE_JSON_BYTES: u64 = 1024 * 1024;
const MAX_SHA256SUMS_BYTES: u64 = 64 * 1024;
pub(crate) const MAX_ARCHIVE_BYTES: u64 = 100 * 1024 * 1024;

#[derive(Debug, Clone)]
pub(crate) struct EndpointConfig {
    pub(crate) api_url: String,
    pub(crate) download_base: String,
    pub(crate) https_only: bool,
}

impl EndpointConfig {
    pub(crate) fn production() -> Self {
        Self {
            api_url: GITHUB_API_URL.to_string(),
            download_base: GITHUB_DOWNLOAD_BASE.to_string(),
            https_only: true,
        }
    }

    #[cfg(test)]
    pub(crate) fn for_test(base_url: &str) -> Self {
        let base = base_url.trim_end_matches('/');
        Self {
            api_url: format!("{base}/releases/latest"),
            download_base: format!("{base}/releases/download"),
            https_only: false,
        }
    }

    pub(crate) fn expected_asset_url(&self, tag: &str, asset_name: &str) -> String {
        format!("{}/{tag}/{asset_name}", self.download_base)
    }
}

/// Fail-silent fetch for the TUI startup check (bounded globally at 15s).
pub(crate) fn fetch_latest_release_silent() -> Option<Release> {
    let agent = ureq::Agent::new_with_config(
        ureq::config::Config::builder()
            .https_only(true)
            .timeout_connect(Some(Duration::from_secs(5)))
            .timeout_recv_body(Some(Duration::from_secs(10)))
            .timeout_global(Some(Duration::from_secs(15)))
            .build(),
    );

    let body = agent
        .get(GITHUB_API_URL)
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", USER_AGENT)
        .call()
        .ok()?
        .body_mut()
        .with_config()
        .limit(MAX_RELEASE_JSON_BYTES)
        .read_to_string()
        .ok()?;

    serde_json::from_str(&body).ok()
}

pub(crate) fn fetch_latest_release(endpoints: &EndpointConfig) -> Result<Release, UpdateError> {
    let agent = metadata_agent(endpoints.https_only);
    let mut response = agent
        .get(&endpoints.api_url)
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", USER_AGENT)
        .call()
        .map_err(|err| classify_http_error("checking latest release", err))?;

    let body = response
        .body_mut()
        .with_config()
        .limit(MAX_RELEASE_JSON_BYTES)
        .read_to_string()
        .map_err(|err| UpdateError::Network(format!("failed reading release response: {err}")))?;

    serde_json::from_str(&body)
        .map_err(|err| UpdateError::InvalidRelease(format!("failed parsing release JSON: {err}")))
}

pub(crate) fn fetch_sha256sums(
    endpoints: &EndpointConfig,
    url: &str,
) -> Result<String, UpdateError> {
    let agent = metadata_agent(endpoints.https_only);
    let mut response = agent
        .get(url)
        .header("User-Agent", USER_AGENT)
        .call()
        .map_err(|err| classify_http_error("downloading SHA256SUMS", err))?;

    response
        .body_mut()
        .with_config()
        .limit(MAX_SHA256SUMS_BYTES)
        .read_to_string()
        .map_err(|err| UpdateError::Network(format!("failed reading SHA256SUMS: {err}")))
}

pub(crate) fn download_and_verify(
    endpoints: &EndpointConfig,
    url: &str,
    asset_name: &str,
    expected_size: Option<u64>,
    expected_sha256: &str,
) -> Result<File, UpdateError> {
    let mut stderr = io::stderr();
    let is_tty = stderr.is_terminal();
    download_and_verify_with_progress(
        endpoints,
        url,
        asset_name,
        expected_size,
        expected_sha256,
        &mut stderr,
        is_tty,
    )
}

pub(crate) fn download_and_verify_with_progress<W: Write>(
    endpoints: &EndpointConfig,
    url: &str,
    asset_name: &str,
    expected_size: Option<u64>,
    expected_sha256: &str,
    progress_out: &mut W,
    is_tty: bool,
) -> Result<File, UpdateError> {
    if let Some(size) = expected_size
        && size > MAX_ARCHIVE_BYTES
    {
        return Err(UpdateError::DownloadTooLarge {
            max_bytes: MAX_ARCHIVE_BYTES,
        });
    }

    let agent = download_agent(endpoints.https_only);
    let mut response = agent
        .get(url)
        .header("User-Agent", USER_AGENT)
        .call()
        .map_err(|err| classify_http_error(&format!("downloading {asset_name}"), err))?;

    let content_length = response
        .headers()
        .get("content-length")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|&size| size > 0);

    if let Some(size) = content_length
        && size > MAX_ARCHIVE_BYTES
    {
        return Err(UpdateError::DownloadTooLarge {
            max_bytes: MAX_ARCHIVE_BYTES,
        });
    }

    let total_bytes = content_length.or(expected_size);
    let mut progress = ProgressReporter::new(progress_out, asset_name, total_bytes, is_tty);
    progress.start();

    let mut archive_file = tempfile::tempfile().map_err(|err| {
        UpdateError::InstallIo(format!("failed creating temporary download file: {err}"))
    })?;

    let mut reader = response.body_mut().as_reader();
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 32 * 1024];
    let mut downloaded: u64 = 0;

    loop {
        let count = reader.read(&mut buf).map_err(|err| {
            progress.abort();
            UpdateError::Network(format!("interrupted while downloading {asset_name}: {err}"))
        })?;
        if count == 0 {
            break;
        }
        downloaded = downloaded.saturating_add(count as u64);
        if downloaded > MAX_ARCHIVE_BYTES {
            progress.abort();
            return Err(UpdateError::DownloadTooLarge {
                max_bytes: MAX_ARCHIVE_BYTES,
            });
        }
        let chunk = &buf[..count];
        hasher.update(chunk);
        archive_file.write_all(chunk).map_err(|err| {
            progress.abort();
            UpdateError::InstallIo(format!("failed writing temporary archive: {err}"))
        })?;
        progress.update(downloaded);
    }

    progress.finish(downloaded);

    let actual_sha256 = hex(&hasher.finalize());
    if actual_sha256 != expected_sha256 {
        return Err(UpdateError::ChecksumMismatch {
            expected: expected_sha256.to_string(),
            actual: actual_sha256,
        });
    }

    archive_file.seek(SeekFrom::Start(0)).map_err(|err| {
        UpdateError::InstallIo(format!("failed rewinding temporary archive: {err}"))
    })?;

    Ok(archive_file)
}

fn metadata_agent(https_only: bool) -> ureq::Agent {
    ureq::Agent::new_with_config(
        ureq::config::Config::builder()
            .https_only(https_only)
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_recv_body(Some(Duration::from_secs(15)))
            .timeout_global(Some(Duration::from_secs(20)))
            .build(),
    )
}

fn download_agent(https_only: bool) -> ureq::Agent {
    ureq::Agent::new_with_config(
        ureq::config::Config::builder()
            .https_only(https_only)
            // Never negotiate Content-Encoding decompression on release archives:
            // we must hash and pass the exact archive bytes to GzDecoder/ZipArchive.
            .accept_encoding(ureq::config::AutoHeaderValue::None)
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_per_read(Some(Duration::from_secs(30)))
            .build(),
    )
}

fn classify_http_error(context: &str, err: ureq::Error) -> UpdateError {
    match err {
        ureq::Error::StatusCode(403 | 429) => UpdateError::Network(format!(
            "GitHub rate limit reached while {context} (HTTP 403/429). Wait a few minutes and retry, or run `gitpane update --from-source`."
        )),
        ureq::Error::StatusCode(code) => UpdateError::Network(format!(
            "HTTP {code} while {context} (current version: v{CURRENT_VERSION})"
        )),
        other => UpdateError::Network(format!("network error while {context}: {other}")),
    }
}

struct ProgressReporter<'a, W: Write> {
    out: &'a mut W,
    asset_name: &'a str,
    total_bytes: Option<u64>,
    is_tty: bool,
    last_draw: Option<Instant>,
    started_line: bool,
}

impl<'a, W: Write> ProgressReporter<'a, W> {
    fn new(out: &'a mut W, asset_name: &'a str, total_bytes: Option<u64>, is_tty: bool) -> Self {
        Self {
            out,
            asset_name,
            total_bytes,
            is_tty,
            last_draw: None,
            started_line: false,
        }
    }

    fn start(&mut self) {
        if self.is_tty {
            self.draw_tty(0, false);
        } else if let Some(total) = self.total_bytes {
            let _ = writeln!(
                self.out,
                "Downloading {} ({})...",
                self.asset_name,
                format_bytes(total)
            );
        } else {
            let _ = writeln!(self.out, "Downloading {}...", self.asset_name);
        }
    }

    fn update(&mut self, downloaded: u64) {
        if !self.is_tty {
            return;
        }
        if let Some(last) = self.last_draw
            && last.elapsed() < Duration::from_millis(50)
        {
            return;
        }
        self.draw_tty(downloaded, false);
    }

    fn finish(&mut self, downloaded: u64) {
        if self.is_tty {
            self.draw_tty(downloaded, true);
        }
    }

    fn abort(&mut self) {
        if self.is_tty && self.started_line {
            let _ = writeln!(self.out);
            let _ = self.out.flush();
            self.started_line = false;
        }
    }

    fn draw_tty(&mut self, downloaded: u64, done: bool) {
        self.last_draw = Some(Instant::now());
        self.started_line = !done;
        let line = match self.total_bytes {
            Some(total) if total > 0 => {
                let pct = (downloaded.saturating_mul(100) / total).min(100);
                format!(
                    "\rDownloading {} ({} / {}, {pct}%)\x1b[K",
                    self.asset_name,
                    format_bytes(downloaded),
                    format_bytes(total),
                )
            }
            _ => format!(
                "\rDownloading {} ({})\x1b[K",
                self.asset_name,
                format_bytes(downloaded),
            ),
        };
        if done {
            let _ = writeln!(self.out, "{line}");
        } else {
            let _ = write!(self.out, "{line}");
        }
        let _ = self.out.flush();
    }
}

pub(crate) fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    let value = bytes as f64;
    if value >= MIB {
        format!("{:.1} MiB", value / MIB)
    } else if value >= KIB {
        format!("{:.0} KiB", value / KIB)
    } else {
        format!("{bytes} B")
    }
}
