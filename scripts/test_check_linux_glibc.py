"""Behavioral tests for ELF64 GLIBC version verification."""

from __future__ import annotations

import struct
import unittest

from check_linux_glibc import (
    ELF_MAGIC,
    ELFCLASS64,
    ELFDATA2LSB,
    ELFDATA2MSB,
    SHT_GNU_VERNEED,
    VER_FLG_WEAK,
    parse_glibc_version,
    read_elf64_glibc_versions,
    verify_elf_glibc,
)


def build_elf64(
    verneed_groups: list[tuple[str, list[tuple[str, int]]]],
    *,
    endian: str = "<",
    corrupt_vn_next: bool = False,
) -> bytes:
    """Build a minimal ELF64 binary with optional SHT_GNU_VERNEED + .dynstr."""
    data_encoding = ELFDATA2LSB if endian == "<" else ELFDATA2MSB
    if not verneed_groups:
        e_ident = ELF_MAGIC + bytes([ELFCLASS64, data_encoding, 1]) + b"\x00" * 9
        header = e_ident + struct.pack(
            f"{endian}HHIQQQIHHHHHH",
            2, 62, 1, 0, 0, 0, 0, 64, 56, 0, 64, 0, 0,
        )
        return header

    dynstr = bytearray(b"\x00")
    offsets: dict[str, int] = {}

    def intern(name: str) -> int:
        if name not in offsets:
            offsets[name] = len(dynstr)
            dynstr.extend(name.encode("utf-8") + b"\x00")
        return offsets[name]

    verneed = bytearray()
    for group_idx, (library, aux_entries) in enumerate(verneed_groups):
        lib_off = intern(library)
        aux_blob = bytearray()
        for aux_idx, (ver_name, flags) in enumerate(aux_entries):
            name_off = intern(ver_name)
            vna_next = 16 if aux_idx + 1 < len(aux_entries) else 0
            aux_blob.extend(
                struct.pack(f"{endian}IHHII", 0, flags, aux_idx + 2, name_off, vna_next)
            )
        group_size = 16 + len(aux_blob)
        vn_next = (
            0
            if corrupt_vn_next and group_idx + 1 < len(verneed_groups)
            else (group_size if group_idx + 1 < len(verneed_groups) else 0)
        )
        verneed.extend(
            struct.pack(
                f"{endian}HHIII", 1, len(aux_entries), lib_off, 16, vn_next
            )
        )
        verneed.extend(aux_blob)

    dynstr_off = 64
    verneed_off = dynstr_off + len(dynstr)
    shoff = verneed_off + len(verneed)

    e_ident = ELF_MAGIC + bytes([ELFCLASS64, data_encoding, 1]) + b"\x00" * 9
    header = e_ident + struct.pack(
        f"{endian}HHIQQQIHHHHHH",
        2, 62, 1, 0, 0, shoff, 0, 64, 56, 0, 64, 3, 0,
    )
    shdr_fmt = f"{endian}IIQQQQIIQQ"
    sh0 = struct.pack(shdr_fmt, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0)
    sh_dynstr = struct.pack(
        shdr_fmt, 0, 3, 0, 0, dynstr_off, len(dynstr), 0, 0, 1, 0
    )
    sh_verneed = struct.pack(
        shdr_fmt,
        0,
        SHT_GNU_VERNEED,
        0,
        0,
        verneed_off,
        len(verneed),
        1,
        len(verneed_groups),
        8,
        0,
    )
    return bytes(header + dynstr + verneed + sh0 + sh_dynstr + sh_verneed)


class LinuxGlibcVerificationTests(unittest.TestCase):
    def test_accepts_glibc_versions_at_or_below_ceiling_for_both_endiannesses(
        self,
    ) -> None:
        for endian in ("<", ">"):
            with self.subTest(endian=endian):
                elf = build_elf64(
                    [
                        (
                            "libc.so.6",
                            [
                                ("GLIBC_2.2.5", 0),
                                ("GLIBC_2.17", 0),
                                ("GLIBC_2.28", 0),
                            ],
                        ),
                        ("libgcc_s.so.1", [("GCC_3.3", 0)]),
                    ],
                    endian=endian,
                )
                entries = verify_elf_glibc(elf, max_glibc="2.28")
                self.assertEqual(
                    [name for name, _weak, _lib in entries],
                    ["GLIBC_2.2.5", "GLIBC_2.17", "GLIBC_2.28"],
                )

    def test_rejects_weak_and_strong_glibc_versions_above_ceiling(self) -> None:
        weak_elf = build_elf64(
            [
                (
                    "libc.so.6",
                    [("GLIBC_2.28", 0), ("GLIBC_2.39", VER_FLG_WEAK)],
                )
            ]
        )
        with self.assertRaisesRegex(ValueError, r"GLIBC_2\.39 \(weak\)"):
            verify_elf_glibc(weak_elf, max_glibc="2.28")

        strong_elf = build_elf64(
            [("libc.so.6", [("GLIBC_2.28", 0), ("GLIBC_2.34", 0)])]
        )
        with self.assertRaisesRegex(ValueError, r"GLIBC_2\.34 \(libc\.so\.6\)"):
            verify_elf_glibc(strong_elf, max_glibc="2.28")

    def test_rejects_non_numeric_glibc_version_tags(self) -> None:
        for tag in ("GLIBC_PRIVATE", "GLIBC_ABI_DT_RELR"):
            with self.subTest(tag=tag):
                elf = build_elf64([("libc.so.6", [("GLIBC_2.28", 0), (tag, 0)])])
                with self.assertRaisesRegex(ValueError, tag):
                    verify_elf_glibc(elf, max_glibc="2.28")

    def test_handles_static_musl_and_missing_glibc_requirements(self) -> None:
        static_elf = build_elf64([])
        self.assertEqual(verify_elf_glibc(static_elf, require_no_glibc=True), [])
        with self.assertRaisesRegex(ValueError, "no GLIBC_\\* version"):
            verify_elf_glibc(static_elf, max_glibc="2.28")

        glibc_elf = build_elf64([("libc.so.6", [("GLIBC_2.17", 0)])])
        with self.assertRaisesRegex(ValueError, r"GLIBC_2\.17"):
            verify_elf_glibc(glibc_elf, require_no_glibc=True)

    def test_rejects_non_elf_and_corrupt_verneed_chains(self) -> None:
        with self.assertRaisesRegex(ValueError, "Not an ELF"):
            read_elf64_glibc_versions(b"not-an-elf")
        corrupt = build_elf64(
            [
                ("libc.so.6", [("GLIBC_2.17", 0)]),
                ("libm.so.6", [("GLIBC_2.2.5", 0)]),
            ],
            corrupt_vn_next=True,
        )
        with self.assertRaisesRegex(ValueError, "Corrupt Elf64_Verneed"):
            read_elf64_glibc_versions(corrupt)
        self.assertEqual(parse_glibc_version("2.2.5"), (2, 2, 5))
        self.assertEqual(parse_glibc_version("2.28"), (2, 28, 0))


if __name__ == "__main__":
    unittest.main()
