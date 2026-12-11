use std::collections::HashMap;
use std::io::{Cursor, Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use flate2::Compression;
use flate2::write::GzEncoder;
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;

use crate::hash::hex;

use super::archive::extract_binary;
use super::fetch::{
    EndpointConfig, download_and_verify_with_progress, fetch_latest_release, format_bytes,
};
use super::install::{preflight_writable, stage_binary_file, verify_staged_binary};
use super::{
    ArchiveKind, ChecksumSource, Release, ReleaseAsset, UpdateError, classify_package_manager_path,
    detect_package_manager, newer_release_version, parse_semver, parse_sha256_digest,
    parse_sha256sums, plan_prebuilt_update, release_target_for, release_update_version,
};

fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn build_tar_gz(entries: &[(&str, tar::EntryType, &[u8])]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    {
        let mut builder = tar::Builder::new(&mut encoder);
        for (name, entry_type, content) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(*entry_type);
            header.set_mode(0o755);
            if *entry_type == tar::EntryType::Symlink {
                header.set_size(0);
                builder
                    .append_link(&mut header, *name, std::str::from_utf8(content).unwrap())
                    .unwrap();
            } else {
                header.set_size(content.len() as u64);
                builder.append_data(&mut header, *name, *content).unwrap();
            }
        }
        builder.finish().unwrap();
    }
    encoder.finish().unwrap()
}

fn build_zip(entries: &[(&str, zip::CompressionMethod, &[u8])]) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut cursor);
        for (name, method, content) in entries {
            let options = SimpleFileOptions::default().compression_method(*method);
            writer.start_file(*name, options).unwrap();
            writer.write_all(content).unwrap();
        }
        writer.finish().unwrap();
    }
    cursor.into_inner()
}

struct MockResponse {
    status: u16,
    content_type: &'static str,
    body: Vec<u8>,
}

fn spawn_mock_http_server(
    routes: HashMap<String, MockResponse>,
) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let routes = Arc::new(routes);
    let expected_requests = routes.len().max(1);

    let handle = thread::spawn(move || {
        let _ = listener.set_nonblocking(false);
        for _ in 0..expected_requests {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut req_buf = [0u8; 4096];
            let Ok(read) = stream.read(&mut req_buf) else {
                break;
            };
            let req = String::from_utf8_lossy(&req_buf[..read]);
            let path = req
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/");

            let (status, content_type, body) = match routes.get(path) {
                Some(resp) => (resp.status, resp.content_type, resp.body.as_slice()),
                None => (404, "text/plain", b"not found".as_slice()),
            };
            let reason = match status {
                200 => "OK",
                403 => "Forbidden",
                404 => "Not Found",
                429 => "Too Many Requests",
                _ => "Internal Server Error",
            };
            let header = format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(body);
            let _ = stream.flush();
        }
    });

    (format!("http://{addr}"), handle)
}

#[test]
fn semver_parsing_and_release_comparison() {
    for (tag, current, expected) in [
        ("v1.0.0", "0.2.0", Some("1.0.0")),
        ("1.3.0", "1.2.9", Some("1.3.0")),
        ("1.2.10", "1.2.9", Some("1.2.10")),
        ("0.2.0", "0.2.0", None),
        ("0.1.0", "0.2.0", None),
        ("1.9.9", "2.0.0", None),
        ("1.2.99", "1.3.0", None),
        ("invalid", "0.2.0", None),
        ("v1.2.3-rc1", "1.2.0", None),
        ("v1.2.3.4", "1.2.0", None),
        ("1.2.0", "invalid", None),
    ] {
        assert_eq!(
            release_update_version(tag, current).as_deref(),
            expected,
            "{tag} vs {current}"
        );
    }

    assert_eq!(parse_semver("v1.2.3"), Some((1, 2, 3)));
    assert_eq!(parse_semver("1.2.3"), Some((1, 2, 3)));
    assert_eq!(parse_semver("1.2"), None);
    assert_eq!(parse_semver(""), None);
    assert_eq!(parse_semver("v1.2.3/evil"), None);
    assert!(matches!(
        newer_release_version("not-a-version", "0.21.0"),
        Err(UpdateError::InvalidRelease(_))
    ));
}

#[test]
fn release_target_mapping_covers_supported_and_unsupported_platforms() {
    let mac_arm = release_target_for("macos", "aarch64", "").unwrap();
    assert_eq!(mac_arm.triple, "aarch64-apple-darwin");
    assert_eq!(mac_arm.asset_name(), "gitpane-aarch64-apple-darwin.tar.gz");
    assert_eq!(mac_arm.binary_name, "gitpane");

    let mac_x64 = release_target_for("macos", "x86_64", "").unwrap();
    assert_eq!(mac_x64.triple, "x86_64-apple-darwin");

    // Both glibc and musl Linux x86_64 use the static musl release asset.
    let linux_gnu = release_target_for("linux", "x86_64", "gnu").unwrap();
    let linux_musl = release_target_for("linux", "x86_64", "musl").unwrap();
    assert_eq!(linux_gnu.triple, "x86_64-unknown-linux-musl");
    assert_eq!(linux_musl.triple, "x86_64-unknown-linux-musl");

    let linux_arm_gnu = release_target_for("linux", "aarch64", "gnu").unwrap();
    assert_eq!(linux_arm_gnu.triple, "aarch64-unknown-linux-gnu");
    assert_eq!(release_target_for("linux", "aarch64", "musl"), None);

    let win_x64 = release_target_for("windows", "x86_64", "msvc").unwrap();
    assert_eq!(win_x64.triple, "x86_64-pc-windows-msvc");
    assert_eq!(win_x64.archive, ArchiveKind::Zip);
    assert_eq!(win_x64.asset_name(), "gitpane-x86_64-pc-windows-msvc.zip");
    assert_eq!(win_x64.binary_name, "gitpane.exe");

    for (os, arch, env) in [
        ("netbsd", "x86_64", ""),
        ("freebsd", "x86_64", ""),
        ("windows", "aarch64", "msvc"),
        ("linux", "riscv64", "gnu"),
    ] {
        assert_eq!(release_target_for(os, arch, env), None, "{os}/{arch}/{env}");
    }
}

#[test]
fn package_manager_detection_blocks_managed_paths_and_allows_user_installs() {
    for (path, expected_manager) in [
        (
            "/opt/homebrew/Cellar/gitpane/0.21.0/bin/gitpane",
            "Homebrew",
        ),
        ("/usr/local/Cellar/gitpane/0.21.0/bin/gitpane", "Homebrew"),
        (
            "/home/linuxbrew/.linuxbrew/Cellar/gitpane/0.21.0/bin/gitpane",
            "Homebrew",
        ),
        ("/opt/homebrew/opt/gitpane/bin/gitpane", "Homebrew"),
        ("/nix/store/0123456789-gitpane-0.21.0/bin/gitpane", "Nix"),
        ("/usr/pkg/bin/gitpane", "pkgsrc"),
        ("/opt/pkg/bin/gitpane", "pkgsrc"),
        ("/opt/local/bin/gitpane", "MacPorts"),
        ("/snap/gitpane/42/bin/gitpane", "Snap"),
        ("/app/bin/gitpane", "Flatpak"),
        ("/usr/bin/gitpane", "your system package manager"),
        ("/bin/gitpane", "your system package manager"),
        (
            r"\\?\C:\Users\alice\scoop\apps\gitpane\0.21.0\gitpane.exe",
            "Scoop",
        ),
        (r"C:\ProgramData\chocolatey\bin\gitpane.exe", "Chocolatey"),
        (
            r"C:\Users\alice\AppData\Local\Microsoft\WinGet\Packages\gitpane\gitpane.exe",
            "WinGet",
        ),
        (
            "/Users/alice/.vscode/extensions/affromero.gitpane-vscode-0.21.0/bin/gitpane",
            "the Gitpane VS Code extension",
        ),
    ] {
        let detected = classify_package_manager_path(Path::new(path))
            .unwrap_or_else(|| panic!("expected manager `{expected_manager}` for `{path}`"));
        assert_eq!(detected.name, expected_manager, "path: {path}");
    }

    for allowed in [
        "/Users/alice/.cargo/bin/gitpane",
        "/usr/local/bin/gitpane",
        "/home/alice/.local/bin/gitpane",
        r"C:\Users\alice\.cargo\bin\gitpane.exe",
        "bin/gitpane",
        "/Users/alice/projects/chocolatey/target/release/gitpane",
    ] {
        assert_eq!(
            classify_package_manager_path(Path::new(allowed)),
            None,
            "path should be self-updatable: {allowed}"
        );
    }
}

#[test]
fn package_manager_detection_identifies_vscode_extension_by_manifest() {
    let tmp = tempfile::tempdir().unwrap();
    let bin_dir = tmp.path().join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let exe = bin_dir.join("gitpane");
    std::fs::write(&exe, b"binary").unwrap();
    std::fs::write(
        tmp.path().join("package.json"),
        r#"{"name":"gitpane-vscode","version":"0.21.0"}"#,
    )
    .unwrap();

    let detected = detect_package_manager(&exe, &exe).unwrap();
    assert_eq!(detected.name, "the Gitpane VS Code extension");
}

#[test]
fn digest_and_sha256sums_parsing() {
    let lower_hex = "a".repeat(64);
    let upper_hex = "A".repeat(64);
    assert_eq!(
        parse_sha256_digest(&format!("sha256:{lower_hex}")),
        Some(lower_hex.clone())
    );
    assert_eq!(
        parse_sha256_digest(&format!("sha256:{upper_hex}")),
        Some(lower_hex.clone())
    );
    assert_eq!(parse_sha256_digest("md5:1234"), None);
    assert_eq!(parse_sha256_digest("sha256:tooshort"), None);
    assert_eq!(
        parse_sha256_digest(&format!("sha256:{}z", "a".repeat(63))),
        None
    );

    let b_hex = "b".repeat(64);
    let manifest = format!(
        "# comment\n{lower_hex}  gitpane-aarch64-apple-darwin.tar.gz\n{upper_hex} *./gitpane-x86_64-pc-windows-msvc.zip\n{b_hex}  other.tar.gz\n"
    );
    assert_eq!(
        parse_sha256sums(&manifest, "gitpane-aarch64-apple-darwin.tar.gz"),
        Some(lower_hex.clone())
    );
    assert_eq!(
        parse_sha256sums(&manifest, "gitpane-x86_64-pc-windows-msvc.zip"),
        Some(lower_hex)
    );
    assert_eq!(parse_sha256sums(&manifest, "missing.tar.gz"), None);
}

#[test]
fn plan_prebuilt_update_validates_urls_and_checksum_sources() {
    let endpoints = EndpointConfig::production();
    let good_digest = "c".repeat(64);
    let good_url = "https://github.com/affromero/gitpane/releases/download/v0.22.0/gitpane-aarch64-apple-darwin.tar.gz";

    let release = Release {
        tag_name: "v0.22.0".into(),
        assets: vec![ReleaseAsset {
            name: "gitpane-aarch64-apple-darwin.tar.gz".into(),
            browser_download_url: good_url.into(),
            size: 1234,
            digest: Some(format!("sha256:{good_digest}")),
        }],
    };
    let plan =
        plan_prebuilt_update(&release, "0.22.0", "macos", "aarch64", "", &endpoints).unwrap();
    assert_eq!(plan.checksum, ChecksumSource::InlineDigest(good_digest));
    assert_eq!(plan.expected_size, Some(1234));

    // Reject untrusted download URL.
    let bad_url_release = Release {
        tag_name: "v0.22.0".into(),
        assets: vec![ReleaseAsset {
            name: "gitpane-aarch64-apple-darwin.tar.gz".into(),
            browser_download_url: "https://evil.example/gitpane.tar.gz".into(),
            size: 1234,
            digest: Some(format!("sha256:{}", "d".repeat(64))),
        }],
    };
    assert!(matches!(
        plan_prebuilt_update(
            &bad_url_release,
            "0.22.0",
            "macos",
            "aarch64",
            "",
            &endpoints
        ),
        Err(UpdateError::UntrustedUrl(_))
    ));

    // Fall back to SHA256SUMS when inline digest is absent.
    let sums_url = "https://github.com/affromero/gitpane/releases/download/v0.22.0/SHA256SUMS";
    let sums_release = Release {
        tag_name: "v0.22.0".into(),
        assets: vec![
            ReleaseAsset {
                name: "gitpane-aarch64-apple-darwin.tar.gz".into(),
                browser_download_url: good_url.into(),
                size: 1234,
                digest: None,
            },
            ReleaseAsset {
                name: "SHA256SUMS".into(),
                browser_download_url: sums_url.into(),
                size: 200,
                digest: None,
            },
        ],
    };
    let plan =
        plan_prebuilt_update(&sums_release, "0.22.0", "macos", "aarch64", "", &endpoints).unwrap();
    assert_eq!(
        plan.checksum,
        ChecksumSource::Sha256SumsUrl(sums_url.to_string())
    );

    // Refuse when neither inline digest nor SHA256SUMS exists.
    let unverified = Release {
        tag_name: "v0.22.0".into(),
        assets: vec![ReleaseAsset {
            name: "gitpane-aarch64-apple-darwin.tar.gz".into(),
            browser_download_url: good_url.into(),
            size: 1234,
            digest: None,
        }],
    };
    assert!(matches!(
        plan_prebuilt_update(&unverified, "0.22.0", "macos", "aarch64", "", &endpoints),
        Err(UpdateError::MissingChecksum(_))
    ));
}

#[test]
fn archive_extraction_handles_valid_and_rejects_malicious_tar_gz() {
    let payload = b"fake-binary-contents";

    for name in ["gitpane", "./gitpane"] {
        let archive = build_tar_gz(&[(name, tar::EntryType::Regular, payload)]);
        let mut out = tempfile::tempfile().unwrap();
        let written = extract_binary(
            Cursor::new(archive),
            ArchiveKind::TarGz,
            "gitpane",
            &mut out,
        )
        .unwrap();
        assert_eq!(written, payload.len() as u64);
    }

    // Missing target binary.
    let wrong_name = build_tar_gz(&[("other", tar::EntryType::Regular, payload)]);
    let mut out = tempfile::tempfile().unwrap();
    assert!(matches!(
        extract_binary(
            Cursor::new(wrong_name),
            ArchiveKind::TarGz,
            "gitpane",
            &mut out
        ),
        Err(UpdateError::Archive(_))
    ));

    // Nested path rejected.
    let nested = build_tar_gz(&[("sub/gitpane", tar::EntryType::Regular, payload)]);
    let mut out = tempfile::tempfile().unwrap();
    assert!(matches!(
        extract_binary(Cursor::new(nested), ArchiveKind::TarGz, "gitpane", &mut out),
        Err(UpdateError::Archive(_))
    ));

    // Symlink entry rejected.
    let symlink = build_tar_gz(&[("gitpane", tar::EntryType::Symlink, b"/etc/passwd")]);
    let mut out = tempfile::tempfile().unwrap();
    assert!(matches!(
        extract_binary(
            Cursor::new(symlink),
            ArchiveKind::TarGz,
            "gitpane",
            &mut out
        ),
        Err(UpdateError::Archive(_))
    ));

    // Duplicate entry rejected.
    let dup = build_tar_gz(&[
        ("gitpane", tar::EntryType::Regular, payload),
        ("gitpane", tar::EntryType::Regular, payload),
    ]);
    let mut out = tempfile::tempfile().unwrap();
    assert!(matches!(
        extract_binary(Cursor::new(dup), ArchiveKind::TarGz, "gitpane", &mut out),
        Err(UpdateError::Archive(_))
    ));

    // Empty binary rejected.
    let empty = build_tar_gz(&[("gitpane", tar::EntryType::Regular, b"")]);
    let mut out = tempfile::tempfile().unwrap();
    assert!(matches!(
        extract_binary(Cursor::new(empty), ArchiveKind::TarGz, "gitpane", &mut out),
        Err(UpdateError::Archive(_))
    ));
}

#[test]
fn archive_extraction_handles_valid_and_rejects_malicious_zip() {
    let payload = b"fake-windows-exe-payload-repeated-repeated-repeated";

    for method in [
        zip::CompressionMethod::Stored,
        zip::CompressionMethod::Deflated,
    ] {
        let archive = build_zip(&[("gitpane.exe", method, payload)]);
        let mut out = tempfile::tempfile().unwrap();
        let written = extract_binary(
            Cursor::new(archive),
            ArchiveKind::Zip,
            "gitpane.exe",
            &mut out,
        )
        .unwrap();
        assert_eq!(written, payload.len() as u64);
    }

    // Traversal path rejected.
    let traversal = build_zip(&[("../gitpane.exe", zip::CompressionMethod::Stored, payload)]);
    let mut out = tempfile::tempfile().unwrap();
    assert!(matches!(
        extract_binary(
            Cursor::new(traversal),
            ArchiveKind::Zip,
            "gitpane.exe",
            &mut out
        ),
        Err(UpdateError::Archive(_))
    ));

    // Nested path rejected.
    let nested = build_zip(&[("dir/gitpane.exe", zip::CompressionMethod::Stored, payload)]);
    let mut out = tempfile::tempfile().unwrap();
    assert!(matches!(
        extract_binary(
            Cursor::new(nested),
            ArchiveKind::Zip,
            "gitpane.exe",
            &mut out
        ),
        Err(UpdateError::Archive(_))
    ));

    // Empty binary rejected.
    let empty = build_zip(&[("gitpane.exe", zip::CompressionMethod::Stored, b"")]);
    let mut out = tempfile::tempfile().unwrap();
    assert!(matches!(
        extract_binary(
            Cursor::new(empty),
            ArchiveKind::Zip,
            "gitpane.exe",
            &mut out
        ),
        Err(UpdateError::Archive(_))
    ));
}

#[test]
fn fetch_surfaces_rate_limit_and_http_errors() {
    let mut routes = HashMap::new();
    routes.insert(
        "/releases/latest".into(),
        MockResponse {
            status: 403,
            content_type: "application/json",
            body: br#"{"message":"API rate limit exceeded"}"#.to_vec(),
        },
    );
    let (base, server) = spawn_mock_http_server(routes);
    let endpoints = EndpointConfig::for_test(&base);

    let err = fetch_latest_release(&endpoints).unwrap_err();
    server.join().unwrap();
    match err {
        UpdateError::Network(msg) => assert!(msg.contains("rate limit"), "unexpected: {msg}"),
        other => panic!("expected Network rate-limit error, got {other:?}"),
    }
}

#[test]
fn download_rejects_checksum_mismatch_and_writes_non_tty_progress() {
    let body = b"archive-bytes".to_vec();
    let mut routes = HashMap::new();
    routes.insert(
        "/releases/download/v9.9.9/gitpane-test.tar.gz".into(),
        MockResponse {
            status: 200,
            content_type: "application/octet-stream",
            body: body.clone(),
        },
    );
    let (base, server) = spawn_mock_http_server(routes);
    let endpoints = EndpointConfig::for_test(&base);
    let url = endpoints.expected_asset_url("v9.9.9", "gitpane-test.tar.gz");

    let mut progress = Vec::new();
    let err = download_and_verify_with_progress(
        &endpoints,
        &url,
        "gitpane-test.tar.gz",
        Some(body.len() as u64),
        &"0".repeat(64),
        &mut progress,
        false,
    )
    .unwrap_err();
    server.join().unwrap();

    assert!(matches!(err, UpdateError::ChecksumMismatch { .. }));
    let progress_text = String::from_utf8(progress).unwrap();
    assert!(progress_text.contains("Downloading gitpane-test.tar.gz"));
    assert!(!progress_text.contains('\r'));
    assert_eq!(format_bytes(512), "512 B");
    assert_eq!(format_bytes(2048), "2 KiB");
    assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MiB");
}

#[cfg(unix)]
#[test]
fn end_to_end_prebuilt_update_verifies_and_replaces_symlinked_target() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir().unwrap();
    let real_bin = tmp.path().join("gitpane-real");
    let link_bin = tmp.path().join("gitpane");
    std::fs::write(&real_bin, b"#!/bin/sh\necho 'gitpane 0.21.0'\n").unwrap();
    std::fs::set_permissions(&real_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink(&real_bin, &link_bin).unwrap();

    // Use `/bin/sh` directly (never `env`, which is absent under check_test_environment.py).
    let new_script = b"#!/bin/sh\necho 'gitpane 9.9.9'\n";
    let archive_bytes = build_tar_gz(&[("gitpane", tar::EntryType::Regular, new_script)]);
    let digest = sha256_hex(&archive_bytes);

    let asset_name = "gitpane-aarch64-apple-darwin.tar.gz";
    let asset_path = format!("/releases/download/v9.9.9/{asset_name}");

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://{addr}");
    let endpoints = EndpointConfig::for_test(&base_url);

    let release_json = serde_json::json!({
        "tag_name": "v9.9.9",
        "assets": [{
            "name": asset_name,
            "browser_download_url": endpoints.expected_asset_url("v9.9.9", asset_name),
            "size": archive_bytes.len(),
            "digest": format!("sha256:{digest}")
        }]
    })
    .to_string()
    .into_bytes();

    let mut routes = HashMap::new();
    routes.insert(
        "/releases/latest".to_string(),
        MockResponse {
            status: 200,
            content_type: "application/json",
            body: release_json,
        },
    );
    routes.insert(
        asset_path,
        MockResponse {
            status: 200,
            content_type: "application/gzip",
            body: archive_bytes,
        },
    );

    let server = thread::spawn(move || {
        for _ in 0..2 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut req_buf = [0u8; 4096];
            let Ok(read) = stream.read(&mut req_buf) else {
                break;
            };
            let req = String::from_utf8_lossy(&req_buf[..read]);
            let path = req
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/");
            let resp = routes.get(path).unwrap();
            let header = format!(
                "HTTP/1.1 {} OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                resp.status,
                resp.content_type,
                resp.body.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(&resp.body);
            let _ = stream.flush();
        }
    });

    let release = fetch_latest_release(&endpoints).unwrap();
    let latest = newer_release_version(&release.tag_name, "0.21.0")
        .unwrap()
        .unwrap();
    let plan = plan_prebuilt_update(&release, &latest, "macos", "aarch64", "", &endpoints).unwrap();

    let canonical = std::fs::canonicalize(&link_bin).unwrap();
    preflight_writable(&canonical).unwrap();
    super::apply_prebuilt_update(&endpoints, &plan, &canonical, Duration::from_secs(5)).unwrap();
    server.join().unwrap();

    // Symlink must still be a symlink and now execute the updated binary.
    assert!(
        std::fs::symlink_metadata(&link_bin)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    let output = super::install::spawn_retrying_executable_busy(|| {
        std::process::Command::new(&link_bin)
            .arg("--version")
            .output()
    })
    .unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "gitpane 9.9.9"
    );
}

#[cfg(unix)]
#[test]
fn end_to_end_update_falls_back_to_sha256sums_asset_when_inline_digest_is_absent() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir().unwrap();
    let target = tmp.path().join("gitpane");
    std::fs::write(&target, b"#!/bin/sh\necho 'gitpane 0.21.0'\n").unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();

    let new_script = b"#!/bin/sh\necho 'gitpane 9.9.10'\n";
    let archive_bytes = build_tar_gz(&[("gitpane", tar::EntryType::Regular, new_script)]);
    let digest = sha256_hex(&archive_bytes);
    let asset_name = "gitpane-aarch64-apple-darwin.tar.gz";
    let sums_body = format!("{digest}  {asset_name}\n").into_bytes();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://{addr}");
    let endpoints = EndpointConfig::for_test(&base_url);

    let release_json = serde_json::json!({
        "tag_name": "v9.9.10",
        "assets": [
            {
                "name": asset_name,
                "browser_download_url": endpoints.expected_asset_url("v9.9.10", asset_name),
                "size": archive_bytes.len()
            },
            {
                "name": "SHA256SUMS",
                "browser_download_url": endpoints.expected_asset_url("v9.9.10", "SHA256SUMS"),
                "size": sums_body.len()
            }
        ]
    })
    .to_string()
    .into_bytes();

    let mut routes = HashMap::new();
    routes.insert(
        "/releases/latest".to_string(),
        MockResponse {
            status: 200,
            content_type: "application/json",
            body: release_json,
        },
    );
    routes.insert(
        "/releases/download/v9.9.10/SHA256SUMS".to_string(),
        MockResponse {
            status: 200,
            content_type: "text/plain",
            body: sums_body,
        },
    );
    routes.insert(
        format!("/releases/download/v9.9.10/{asset_name}"),
        MockResponse {
            status: 200,
            content_type: "application/gzip",
            body: archive_bytes,
        },
    );

    let server = thread::spawn(move || {
        for _ in 0..3 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut req_buf = [0u8; 4096];
            let Ok(read) = stream.read(&mut req_buf) else {
                break;
            };
            let req = String::from_utf8_lossy(&req_buf[..read]);
            let path = req
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/");
            let resp = routes.get(path).unwrap();
            let header = format!(
                "HTTP/1.1 {} OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                resp.status,
                resp.content_type,
                resp.body.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(&resp.body);
            let _ = stream.flush();
        }
    });

    let release = fetch_latest_release(&endpoints).unwrap();
    let latest = newer_release_version(&release.tag_name, "0.21.0")
        .unwrap()
        .unwrap();
    let plan = plan_prebuilt_update(&release, &latest, "macos", "aarch64", "", &endpoints).unwrap();
    super::apply_prebuilt_update(&endpoints, &plan, &target, Duration::from_secs(5)).unwrap();
    server.join().unwrap();

    let output = super::install::spawn_retrying_executable_busy(|| {
        std::process::Command::new(&target)
            .arg("--version")
            .output()
    })
    .unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "gitpane 9.9.10"
    );
}

#[cfg(unix)]
#[test]
fn staged_verification_rejects_wrong_version_nonzero_and_timeout_without_swapping() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir().unwrap();
    let target = tmp.path().join("gitpane");
    let original = b"#!/bin/sh\necho 'gitpane 0.21.0'\n";
    std::fs::write(&target, original).unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();

    for (script, timeout, expected_substr) in [
        (
            b"#!/bin/sh\necho 'gitpane 0.1.0'\n".as_slice(),
            Duration::from_secs(5),
            "unexpected version",
        ),
        (
            b"#!/bin/sh\necho 'missing lib' >&2\nexit 127\n".as_slice(),
            Duration::from_secs(5),
            "missing lib",
        ),
        (
            b"#!/bin/sh\nexec sleep 5\n".as_slice(),
            Duration::from_millis(200),
            "timed out",
        ),
    ] {
        let archive = build_tar_gz(&[("gitpane", tar::EntryType::Regular, script)]);
        let mut archive_file = tempfile::tempfile().unwrap();
        archive_file.write_all(&archive).unwrap();

        let staged =
            stage_binary_file(archive_file, ArchiveKind::TarGz, "gitpane", &target).unwrap();
        let err = verify_staged_binary(staged.as_ref(), "9.9.9", timeout).unwrap_err();
        match err {
            UpdateError::VerificationFailed(msg) => {
                assert!(msg.contains(expected_substr), "unexpected message: {msg}");
            }
            other => panic!("expected VerificationFailed, got {other:?}"),
        }
        drop(staged);
        assert_eq!(std::fs::read(&target).unwrap(), original);
    }
}

#[cfg(unix)]
#[test]
fn preflight_writable_reports_permission_denied_with_sudo_hint() {
    use std::os::unix::fs::PermissionsExt;

    // Root bypasses directory write permission bits on Unix.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }

    let tmp = tempfile::tempdir().unwrap();
    let ro_dir = tmp.path().join("ro");
    std::fs::create_dir(&ro_dir).unwrap();
    let exe = ro_dir.join("gitpane");
    std::fs::write(&exe, b"bin").unwrap();
    std::fs::set_permissions(&ro_dir, std::fs::Permissions::from_mode(0o555)).unwrap();

    let result = preflight_writable(&exe);
    // Restore permissions before asserting so TempDir cleanup always succeeds.
    let _ = std::fs::set_permissions(&ro_dir, std::fs::Permissions::from_mode(0o755));

    match result {
        Err(UpdateError::PermissionDenied { hint, .. }) => {
            assert!(hint.contains("sudo gitpane update"), "hint: {hint}");
        }
        other => panic!("expected PermissionDenied, got {other:?}"),
    }
}

#[test]
fn spawn_retry_handles_transient_executable_file_busy_and_preserves_other_errors() {
    let mut attempts = 0usize;
    let mut delays = Vec::new();
    let value = super::install::spawn_retrying_executable_busy_with_sleep(
        || {
            attempts += 1;
            if attempts < 4 {
                Err(std::io::Error::from(std::io::ErrorKind::ExecutableFileBusy))
            } else {
                Ok("started")
            }
        },
        |delay| delays.push(delay),
    )
    .unwrap();
    assert_eq!(value, "started");
    assert_eq!(attempts, 4);
    assert_eq!(
        delays,
        vec![
            Duration::from_millis(1),
            Duration::from_millis(2),
            Duration::from_millis(4),
        ]
    );

    let mut non_busy_attempts = 0usize;
    let mut non_busy_sleeps = 0usize;
    let err = super::install::spawn_retrying_executable_busy_with_sleep(
        || -> std::io::Result<()> {
            non_busy_attempts += 1;
            Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
        },
        |_| non_busy_sleeps += 1,
    )
    .unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
    assert_eq!(non_busy_attempts, 1);
    assert_eq!(non_busy_sleeps, 0);

    let mut exhausted_attempts = 0usize;
    let err = super::install::spawn_retrying_executable_busy_with_sleep(
        || -> std::io::Result<()> {
            exhausted_attempts += 1;
            Err(std::io::Error::from(std::io::ErrorKind::ExecutableFileBusy))
        },
        |_| {},
    )
    .unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::ExecutableFileBusy);
    assert_eq!(exhausted_attempts, 20);
}

#[cfg(target_os = "linux")]
#[test]
fn verify_staged_binary_retries_real_linux_etxtbsy_until_writer_closes() {
    use std::fs::OpenOptions;
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir().unwrap();
    let staged = tmp.path().join("staged-gitpane");
    std::fs::write(&staged, b"#!/bin/sh\necho 'gitpane 9.9.11'\n").unwrap();
    std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755)).unwrap();

    // Hold a writable descriptor open across the initial execve so the Linux
    // kernel returns ETXTBSY until the writer drops it.
    let writer = OpenOptions::new().write(true).open(&staged).unwrap();
    let releaser = thread::spawn(move || {
        thread::sleep(Duration::from_millis(25));
        drop(writer);
    });

    verify_staged_binary(&staged, "9.9.11", Duration::from_secs(5)).unwrap();
    releaser.join().unwrap();
}
