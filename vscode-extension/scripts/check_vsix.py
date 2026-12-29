"""Verify the files and runnable backend distributed in a Gitpane VSIX."""

import argparse
import importlib.util
import json
import os
import re
import subprocess
import tempfile
import tomllib
import xml.etree.ElementTree as ET
import zipfile
from pathlib import Path

TARGETS = (
    "darwin-arm64",
    "darwin-x64",
    "linux-arm64",
    "linux-x64",
    "win32-x64",
)


def verify_payload(
    archive: Path, source: Path, backend: Path | None, target: str
) -> bytes:
    """Verify sources and identity; optionally compare a native built backend.

    Release preflight uses None for artifacts already checked on native CI hosts.
    Only that preflight accepts Git checkout CRLF/LF differences in known text.
    """
    executable = "gitpane.exe" if target.startswith("win32-") else "gitpane"
    backend_name = f"extension/bin/{executable}"
    files = {
        "extension/readme.md": source / "README.md",
        "extension/LICENSE.txt": source.parent / "LICENSE",
    }
    if backend is not None:
        files[backend_name] = backend
    translations = [source / "package.nls.json", *source.glob("package.nls.*.json")]
    for file in translations:
        files[f"extension/{file.name}"] = file
    for directory in ["src", "media"]:
        for file in (source / directory).rglob("*"):
            if file.is_file():
                name = file.relative_to(source).as_posix()
                files[f"extension/{name}"] = file
    expected = set(files) | {
        "[Content_Types].xml",
        "extension.vsixmanifest",
        "extension/package.json",
        backend_name,
    }
    with zipfile.ZipFile(archive) as package:
        names = package.namelist()
        if len(names) != len(set(names)) or set(names) != expected:
            raise ValueError(
                "VSIX contains missing, duplicate or unexpected files"
            )
        if package.testzip() is not None:
            raise ValueError("VSIX contains corrupt files")
        manifest = json.loads(
            (source / "package.json").read_text(encoding="utf-8")
        )
        if json.loads(package.read("extension/package.json")) != manifest:
            raise ValueError(
                "Packaged extension manifest does not match source"
            )
        metadata = ET.fromstring(package.read("extension.vsixmanifest"))
        identity = metadata.find(".//{*}Identity")
        if identity is None or identity.get("TargetPlatform") != target:
            raise ValueError(
                "VSIX target platform does not match the requested target"
            )
        for attribute, field in [
            ("Id", "name"),
            ("Publisher", "publisher"),
            ("Version", "version"),
        ]:
            if identity.get(attribute) != manifest[field]:
                raise ValueError(
                    "VSIX identity does not match the extension manifest"
                )
        for name, file in files.items():
            actual, expected = package.read(name), file.read_bytes()
            if backend is None and name.endswith(
                (".js", ".css", ".json", ".md", ".txt")
            ):
                actual = actual.replace(b"\r\n", b"\n")
                expected = expected.replace(b"\r\n", b"\n")
            if actual != expected:
                raise ValueError(
                    f"Packaged file does not match source: {name}"
                )
        icon = manifest.get("icon")
        icon_name = f"extension/{icon}"
        if not isinstance(icon, str) or icon_name not in files:
            raise ValueError(
                "Declared extension icon must be included in the package"
            )
        image = package.read(icon_name)
        if (len(image) < 33 or image[:8] != b"\x89PNG\r\n\x1a\n"
                or image[8:16] != b"\x00\x00\x00\rIHDR"):
            raise ValueError("Extension icon must have a PNG IHDR header")
        width = int.from_bytes(image[16:20], "big")
        height = int.from_bytes(image[20:24], "big")
        if not (128 <= width <= 1024 and 128 <= height <= 1024):
            raise ValueError(
                f"Extension icon dimensions {width}x{height} must be between "
                "128x128 and 1024x1024 pixels"
            )
        if not any(
            asset.get("Type") == (
                "Microsoft.VisualStudio.Services.Icons.Default"
            )
            and asset.get("Path") == icon_name
            for asset in metadata.findall(".//{*}Asset")
        ):
            raise ValueError(
                "VSIX icon asset must match the declared extension icon"
            )
        if (
            not target.startswith("win32-")
            and not (package.getinfo(backend_name).external_attr >> 16) & 0o111
        ):
            raise ValueError("Packaged backend is not executable")
        data = package.read(backend_name)
        if not data:
            raise ValueError("Packaged backend is empty")
        return data


def verify_linux_glibc(data: bytes, max_glibc: str) -> None:
    """Verify a packaged Linux ELF binary does not exceed max_glibc."""
    checker_path = (
        Path(__file__).resolve().parents[2] / "scripts/check_linux_glibc.py"
    )
    spec = importlib.util.spec_from_file_location(
        "gitpane_check_linux_glibc", checker_path
    )
    if spec is None or spec.loader is None:
        raise ValueError(f"Could not load glibc verifier at {checker_path}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    module.verify_elf_glibc(data, max_glibc=max_glibc)


def verify_backend_version(actual: str, expected_version: str) -> str:
    """Accept exact release version or local Git build metadata (`+<7+ hex>`)."""
    stripped = actual.strip()
    expected = f"gitpane {expected_version}"
    if stripped == expected:
        return stripped
    prefix = f"{expected}+"
    if stripped.startswith(prefix):
        suffix = stripped[len(prefix):]
        if re.fullmatch(r"[0-9a-fA-F]{7,}", suffix):
            return stripped
    raise ValueError(
        f"Packaged backend version `{stripped}` differs from `{expected}`"
    )


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--package", type=Path, required=True)
    parser.add_argument("--backend", type=Path, required=True)
    parser.add_argument("--target", choices=TARGETS, required=True)
    parser.add_argument("--max-glibc", type=str)
    parser.add_argument("--run-integration", action="store_true")
    args = parser.parse_args()
    if args.max_glibc is not None and not args.target.startswith("linux-"):
        raise ValueError(
            f"--max-glibc is only valid for Linux targets, not {args.target}"
        )
    source = Path(__file__).resolve().parent.parent
    data = verify_payload(args.package, source, args.backend, args.target)
    if args.max_glibc is not None:
        verify_linux_glibc(data, args.max_glibc)
    metadata = tomllib.loads(
        (source.parent / "Cargo.toml").read_text(encoding="utf-8")
    )
    with tempfile.TemporaryDirectory(
        prefix="gitpane-vsix-check-"
    ) as directory:
        executable = Path(directory) / (
            "gitpane.exe" if args.target.startswith("win32-") else "gitpane"
        )
        executable.write_bytes(data)
        executable.chmod(0o755)
        result = subprocess.run(
            [str(executable), "--version"],
            check=True,
            capture_output=True,
            text=True,
        )
        verified = verify_backend_version(
            result.stdout, metadata["package"]["version"]
        )
        print(
            f"Verified {args.target}: packaged files and {verified}",
            flush=True,
        )
        if args.run_integration:
            env = dict(os.environ, GITPANE_TEST_BINARY=str(executable))
            for name in ["bridge-real.js", "extension-real.js"]:
                subprocess.run(
                    ["node", str(source / "test/integration" / name)],
                    cwd=source.parent,
                    env=env,
                    check=True,
                )


if __name__ == "__main__":
    try:
        main()
    except (
        OSError,
        ValueError,
        KeyError,
        ET.ParseError,
        zipfile.BadZipFile,
    ) as error:
        raise SystemExit(f"VSIX verification failed: {error}") from error
