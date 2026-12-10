"""Verify ELF64 GLIBC symbol version requirements for Linux release binaries."""

from __future__ import annotations

import argparse
import re
import struct
from pathlib import Path

ELF_MAGIC = b"\x7fELF"
ELFCLASS64 = 2
ELFDATA2LSB = 1
ELFDATA2MSB = 2
SHT_GNU_VERNEED = 0x6FFFFFFE
VER_FLG_WEAK = 0x2
VERSION_RE = re.compile(r"^(\d+)\.(\d+)(?:\.(\d+))?$")


def parse_glibc_version(text: str) -> tuple[int, int, int]:
    """Parse a numeric glibc version such as '2.28' or '2.2.5'."""
    match = VERSION_RE.match(text)
    if match is None:
        raise ValueError(f"Invalid glibc version: {text!r}")
    major, minor, patch = match.groups()
    return (int(major), int(minor), int(patch or 0))


def _read_cstr(table: bytes, offset: int) -> str:
    if offset < 0 or offset >= len(table):
        raise ValueError(f"ELF string table offset out of range: {offset}")
    end = table.find(b"\x00", offset)
    if end < 0:
        raise ValueError("Unterminated string in ELF string table")
    return table[offset:end].decode("utf-8", errors="replace")


def read_elf64_glibc_versions(data: bytes) -> list[tuple[str, bool, str]]:
    """Return all (version_name, is_weak, library) GLIBC_* entries in an ELF64."""
    if len(data) < 64 or data[:4] != ELF_MAGIC:
        raise ValueError("Not an ELF binary")
    if data[4] != ELFCLASS64:
        raise ValueError(f"Unsupported ELF class {data[4]} (expected ELF64)")
    if data[5] == ELFDATA2LSB:
        endian = "<"
    elif data[5] == ELFDATA2MSB:
        endian = ">"
    else:
        raise ValueError(f"Unsupported ELF data encoding: {data[5]}")

    (
        _e_type,
        _e_machine,
        _e_version,
        _e_entry,
        _e_phoff,
        e_shoff,
        _e_flags,
        _e_ehsize,
        _e_phentsize,
        _e_phnum,
        e_shentsize,
        e_shnum,
        _e_shstrndx,
    ) = struct.unpack_from(f"{endian}HHIQQQIHHHHHH", data, 16)

    if e_shoff == 0:
        return []
    if e_shentsize < 64:
        raise ValueError(f"Invalid ELF64 section header entry size: {e_shentsize}")

    shdr_fmt = f"{endian}IIQQQQIIQQ"
    if e_shnum == 0:
        if e_shoff + e_shentsize > len(data):
            raise ValueError("ELF64 section 0 header extends past end of file")
        sh0 = struct.unpack_from(shdr_fmt, data, e_shoff)
        e_shnum = sh0[5]

    if e_shoff + e_shnum * e_shentsize > len(data):
        raise ValueError("ELF64 section header table extends past end of file")

    sections: list[tuple[int, int, int, int, int]] = []
    for index in range(e_shnum):
        offset = e_shoff + index * e_shentsize
        (
            _sh_name,
            sh_type,
            _sh_flags,
            _sh_addr,
            sh_offset,
            sh_size,
            sh_link,
            sh_info,
            _sh_addralign,
            _sh_entsize,
        ) = struct.unpack_from(shdr_fmt, data, offset)
        sections.append((sh_type, sh_offset, sh_size, sh_link, sh_info))

    results: list[tuple[str, bool, str]] = []
    for sh_type, sh_offset, sh_size, sh_link, sh_info in sections:
        if sh_type != SHT_GNU_VERNEED:
            continue
        if sh_offset + sh_size > len(data):
            raise ValueError("SHT_GNU_VERNEED section extends past end of file")
        if sh_link >= len(sections):
            raise ValueError(
                f"SHT_GNU_VERNEED sh_link out of range: {sh_link}"
            )
        _dt, dyn_off, dyn_size, _dl, _di = sections[sh_link]
        if dyn_off + dyn_size > len(data):
            raise ValueError("Linked ELF string table extends past end of file")
        dynstr = data[dyn_off : dyn_off + dyn_size]
        verneed = data[sh_offset : sh_offset + sh_size]

        vn_pos = 0
        for entry_idx in range(sh_info):
            if vn_pos + 16 > len(verneed):
                raise ValueError("Truncated Elf64_Verneed entry")
            vn_version, vn_cnt, vn_file, vn_aux, vn_next = struct.unpack_from(
                f"{endian}HHIII", verneed, vn_pos
            )
            if vn_version != 1:
                raise ValueError(
                    f"Unsupported Elf64_Verneed version: {vn_version}"
                )
            library = _read_cstr(dynstr, vn_file)

            aux_pos = vn_pos + vn_aux
            for aux_idx in range(vn_cnt):
                if aux_pos < vn_pos or aux_pos + 16 > len(verneed):
                    raise ValueError("Truncated Elf64_Vernaux entry")
                (
                    _vna_hash,
                    vna_flags,
                    _vna_other,
                    vna_name,
                    vna_next,
                ) = struct.unpack_from(f"{endian}IHHII", verneed, aux_pos)
                name = _read_cstr(dynstr, vna_name)
                if name.startswith("GLIBC_"):
                    results.append(
                        (name, bool(vna_flags & VER_FLG_WEAK), library)
                    )
                if aux_idx + 1 < vn_cnt:
                    if vna_next == 0 or aux_pos + vna_next + 16 > len(verneed):
                        raise ValueError("Corrupt Elf64_Vernaux chain")
                    aux_pos += vna_next

            if entry_idx + 1 < sh_info:
                if vn_next == 0 or vn_pos + vn_next + 16 > len(verneed):
                    raise ValueError("Corrupt Elf64_Verneed chain")
                vn_pos += vn_next

    return results


def verify_elf_glibc(
    data: bytes,
    *,
    max_glibc: str | None = None,
    require_no_glibc: bool = False,
) -> list[tuple[str, bool, str]]:
    """Verify an ELF64 binary meets its glibc requirement policy."""
    if (max_glibc is not None) == require_no_glibc:
        raise ValueError(
            "Specify exactly one of max_glibc or require_no_glibc"
        )
    entries = read_elf64_glibc_versions(data)
    if require_no_glibc:
        if entries:
            found = sorted(
                {
                    f"{name}{' (weak)' if weak else ''} ({lib})"
                    for name, weak, lib in entries
                }
            )
            raise ValueError(
                "Expected no GLIBC symbol versions, found: "
                + ", ".join(found)
            )
        return entries

    assert max_glibc is not None
    ceiling = parse_glibc_version(max_glibc)
    if not entries:
        raise ValueError(
            "ELF binary has no GLIBC_* version requirements "
            "(expected a dynamically linked glibc binary)"
        )
    offending: set[str] = set()
    for name, weak, library in entries:
        suffix = name.removeprefix("GLIBC_")
        label = f"{name}{' (weak)' if weak else ''} ({library})"
        try:
            version = parse_glibc_version(suffix)
        except ValueError:
            offending.add(label)
            continue
        if version > ceiling:
            offending.add(label)
    if offending:
        raise ValueError(
            f"ELF binary requires glibc symbols above GLIBC_{max_glibc}: "
            + ", ".join(sorted(offending))
        )
    return entries


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--max-glibc", type=str)
    group.add_argument("--require-no-glibc", action="store_true")
    args = parser.parse_args()
    entries = verify_elf_glibc(
        args.binary.read_bytes(),
        max_glibc=args.max_glibc,
        require_no_glibc=args.require_no_glibc,
    )
    if args.require_no_glibc:
        print(f"Verified {args.binary}: no GLIBC symbol versions", flush=True)
        return
    highest = max(
        (parse_glibc_version(name.removeprefix("GLIBC_")), name)
        for name, _weak, _lib in entries
    )[1]
    print(
        f"Verified {args.binary}: max required {highest} "
        f"(limit GLIBC_{args.max_glibc})",
        flush=True,
    )


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError) as error:
        raise SystemExit(f"GLIBC verification failed: {error}") from error
