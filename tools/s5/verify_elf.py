#!/usr/bin/env python3
"""Independent ELF64/PT_LOAD and instruction audit for Aurora S5 artifacts."""
from __future__ import annotations

import argparse
import hashlib
import json
import re
import struct
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent
DEFAULT_OBJDUMP = Path("D:/Program/AndroidSdk/ndk/26.2.11394342/toolchains/llvm/prebuilt/windows-x86_64/bin/llvm-objdump.exe")
BASE = 0x1_0000_0000
IMAGE_LIMIT = BASE + 0x10_0000
PAGE = 0x1000
PT_LOAD = 1
PT_DYNAMIC = 2
PT_INTERP = 3
PT_GNU_STACK = 0x6474_E551
PF_X = 1
PF_W = 2
PF_R = 4
ET_EXEC = 2
ET_DYN = 3
EM_X86_64 = 62


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def cstr(blob: bytes, offset: int) -> str:
    if offset < 0 or offset >= len(blob):
        return ""
    end = blob.find(b"\0", offset)
    if end < 0:
        end = len(blob)
    return blob[offset:end].decode("utf-8", errors="replace")


def parse_symbols(data: bytes, sections: list[dict]) -> list[dict]:
    symbols: list[dict] = []
    for section in sections:
        if section["type"] != 2:  # SHT_SYMTAB
            continue
        link = section["link"]
        if link >= len(sections):
            continue
        strings = sections[link]
        strdata = data[strings["offset"]:strings["offset"] + strings["size"]]
        entry_size = section["entsize"] or 24
        for at in range(section["offset"], section["offset"] + section["size"], entry_size):
            if at + 24 > len(data):
                break
            name, info, other, shndx, value, size = struct.unpack_from("<IBBHQQ", data, at)
            symbols.append({
                "name": cstr(strdata, name),
                "binding": info >> 4,
                "type": info & 0xF,
                "shndx": shndx,
                "value": value,
                "size": size,
            })
    return symbols


def audit(path: Path, profile: str, objdump: Path, link_map: Path | None = None) -> dict:
    data = path.read_bytes()
    result: dict = {
        "profile": profile,
        "path": str(path.resolve()),
        "size_bytes": len(data),
        "sha256": sha256(path),
        "checks": {},
        "errors": [],
        "program_headers": [],
        "load_segments": [],
    }

    def check(name: str, condition: bool, detail: object = "") -> None:
        result["checks"][name] = {"pass": bool(condition), "detail": detail}
        if not condition:
            result["errors"].append(f"{name}: {detail}")

    check("file_nonempty", len(data) >= 64, len(data))
    if len(data) < 64:
        result["status"] = "FAIL"
        return result

    ident = data[:16]
    check("elf_magic", ident[:4] == b"\x7fELF", ident[:4].hex())
    check("elf64", ident[4] == 2, ident[4])
    check("little_endian", ident[5] == 1, ident[5])
    check("ident_version", ident[6] == 1, ident[6])

    (e_type, e_machine, e_version, e_entry, e_phoff, e_shoff, e_flags,
     e_ehsize, e_phentsize, e_phnum, e_shentsize, e_shnum, e_shstrndx) = struct.unpack_from(
        "<HHIQQQIHHHHHH", data, 16
    )
    result["elf_header"] = {
        "type": e_type,
        "machine": e_machine,
        "version": e_version,
        "entry": e_entry,
        "phoff": e_phoff,
        "shoff": e_shoff,
        "flags": e_flags,
        "ehsize": e_ehsize,
        "phentsize": e_phentsize,
        "phnum": e_phnum,
        "shentsize": e_shentsize,
        "shnum": e_shnum,
        "shstrndx": e_shstrndx,
    }
    check("header_version", e_version == 1, e_version)
    check("type_exec_no_pie", e_type == ET_EXEC, f"e_type={e_type}")
    check("machine_x86_64", e_machine == EM_X86_64, e_machine)
    check("phdr_size", e_phentsize >= 56, e_phentsize)
    ph_end = e_phoff + e_phnum * e_phentsize
    check("phdr_bounds", ph_end <= len(data), ph_end)

    type_names = {
        0: "PT_NULL", 1: "PT_LOAD", 2: "PT_DYNAMIC", 3: "PT_INTERP",
        4: "PT_NOTE", 6: "PT_PHDR", 0x6474_E551: "PT_GNU_STACK",
        0x6474_E550: "PT_GNU_EH_FRAME", 0x6474_E552: "PT_GNU_RELRO",
    }
    phdrs: list[dict] = []
    if e_phentsize >= 56 and ph_end <= len(data):
        for index in range(e_phnum):
            at = e_phoff + index * e_phentsize
            p_type, p_flags, p_offset, p_vaddr, p_paddr, p_filesz, p_memsz, p_align = struct.unpack_from(
                "<IIQQQQQQ", data, at
            )
            phdr = {
                "index": index,
                "type": p_type,
                "type_name": type_names.get(p_type, f"0x{p_type:08x}"),
                "flags": p_flags,
                "offset": p_offset,
                "vaddr": p_vaddr,
                "paddr": p_paddr,
                "filesz": p_filesz,
                "memsz": p_memsz,
                "align": p_align,
                "file_offset_in_elf": at,
            }
            phdrs.append(phdr)
            result["program_headers"].append(phdr)

    loads = [ph for ph in phdrs if ph["type"] == PT_LOAD]
    result["load_segments"] = loads
    check("has_load", bool(loads), len(loads))
    check("at_most_8_loads", len(loads) <= 8, len(loads))
    check("no_interp", not any(ph["type"] == PT_INTERP for ph in phdrs), "PT_INTERP count")
    check("static_no_dynamic", not any(ph["type"] == PT_DYNAMIC for ph in phdrs), "PT_DYNAMIC count")

    wx = [ph["index"] for ph in loads if (ph["flags"] & PF_W) and (ph["flags"] & PF_X)]
    check("load_no_wx", not wx, wx)
    for ph in loads:
        index = ph["index"]
        check(f"load_{index}_memsz", ph["memsz"] >= ph["filesz"], ph["memsz"])
        check(f"load_{index}_file_bounds", ph["offset"] + ph["filesz"] <= len(data), ph["offset"] + ph["filesz"])
        check(f"load_{index}_page_congruent", (ph["vaddr"] % PAGE) == (ph["offset"] % PAGE),
              f"vaddr%PAGE={ph['vaddr'] % PAGE}, offset%PAGE={ph['offset'] % PAGE}")
        check(f"load_{index}_alignment", ph["align"] == 0 or (ph["align"] % PAGE == 0 and ph["align"] & (ph["align"] - 1) == 0),
              ph["align"])

    overlaps: list[list[int]] = []
    ordered = sorted(loads, key=lambda item: item["vaddr"])
    for left, right in zip(ordered, ordered[1:]):
        if right["vaddr"] < left["vaddr"] + left["memsz"]:
            overlaps.append([left["index"], right["index"]])
    check("load_no_overlap", not overlaps, overlaps)
    entry_loads = [ph for ph in loads if ph["vaddr"] <= e_entry < ph["vaddr"] + ph["memsz"]]
    check("entry_loaded", bool(entry_loads), e_entry)
    check("entry_executable", any(ph["flags"] & PF_X for ph in entry_loads), [ph["flags"] for ph in entry_loads])

    stack = [ph for ph in phdrs if ph["type"] == PT_GNU_STACK]
    check("gnu_stack_nx", all(not (ph["flags"] & PF_X) for ph in stack), [ph["flags"] for ph in stack])
    if profile in ("aurora", "aurora-probe", "busybox"):
        check("gnu_stack_present", bool(stack), len(stack))
        check("image_at_4gib", all(ph["vaddr"] >= BASE for ph in loads), [hex(ph["vaddr"]) for ph in loads])
        check("image_below_mmap_base", all(ph["vaddr"] + ph["memsz"] <= IMAGE_LIMIT for ph in loads),
              [hex(ph["vaddr"] + ph["memsz"]) for ph in loads])
        check("entry_at_4gib_window", BASE <= e_entry < IMAGE_LIMIT, hex(e_entry))

    sections: list[dict] = []
    if e_shentsize >= 64 and e_shoff + e_shnum * e_shentsize <= len(data):
        for index in range(e_shnum):
            at = e_shoff + index * e_shentsize
            sh_name, sh_type, sh_flags, sh_addr, sh_offset, sh_size, sh_link, sh_info, sh_addralign, sh_entsize = struct.unpack_from(
                "<IIQQQQIIQQ", data, at
            )
            sections.append({
                "index": index, "name_offset": sh_name, "type": sh_type, "flags": sh_flags,
                "addr": sh_addr, "offset": sh_offset, "size": sh_size, "link": sh_link,
                "info": sh_info, "align": sh_addralign, "entsize": sh_entsize,
            })
        if e_shstrndx < len(sections):
            names = sections[e_shstrndx]
            names_blob = data[names["offset"]:names["offset"] + names["size"]]
            for section in sections:
                section["name"] = cstr(names_blob, section["name_offset"])
        else:
            for section in sections:
                section["name"] = ""
    result["sections"] = sections
    check("no_interp_section", not any(section["name"] == ".interp" for section in sections), "section scan")
    check("no_dynamic_section", not any(section["name"] == ".dynamic" for section in sections), "section scan")
    section_wx = [section["name"] for section in sections
                  if (section["flags"] & 0x1) and (section["flags"] & 0x4)]
    check("section_no_wx", not section_wx, section_wx)

    symbols = parse_symbols(data, sections)
    result["symbols"] = symbols
    symbol_names = {symbol["name"] for symbol in symbols}

    executable_ranges = [(ph["offset"], ph["offset"] + ph["filesz"]) for ph in loads if ph["flags"] & PF_X]
    raw_syscall_offsets: list[int] = []
    raw_int80_offsets: list[int] = []
    for start, end in executable_ranges:
        blob = data[start:end]
        cursor = 0
        while True:
            found = blob.find(b"\x0f\x05", cursor)
            if found < 0:
                break
            raw_syscall_offsets.append(start + found)
            cursor = found + 1
        cursor = 0
        while True:
            found = blob.find(b"\xcd\x80", cursor)
            if found < 0:
                break
            raw_int80_offsets.append(start + found)
            cursor = found + 1
    if profile in ("aurora", "aurora-probe", "busybox"):
        check("has_int80_opcode", bool(raw_int80_offsets), raw_int80_offsets)

    command = [str(objdump), "-d", "--no-show-raw-insn", str(path)]
    completed = subprocess.run(command, check=False, text=True, encoding="utf-8", errors="replace", stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    result["objdump"] = {
        "command": command,
        "returncode": completed.returncode,
        "stderr": completed.stderr,
    }
    check("objdump_success", completed.returncode == 0, completed.returncode)
    instruction_re = re.compile(r"^\s*([0-9A-Fa-f]+):\s+([A-Za-z0-9_.]+)(?:\s+(.*))?$")
    instructions: list[dict] = []
    for line in completed.stdout.splitlines():
        match = instruction_re.match(line)
        if match:
            instructions.append({
                "address": int(match.group(1), 16),
                "mnemonic": match.group(2),
                "operands": match.group(3) or "",
                "normalized": re.sub(r"\s+", " ", line.strip()),
            })
    syscalls = [item for item in instructions if item["mnemonic"] == "syscall"]
    int80s = [item for item in instructions if item["mnemonic"] == "int" and item["operands"].replace(" ", "") in ("$0x80", "0x80")]
    result["instruction_evidence"] = {
        "instruction_count": len(instructions),
        "syscall_count": len(syscalls),
        "syscall_sites": syscalls,
        "int80_count": len(int80s),
        "int80_sites": int80s,
        "raw_syscall_offsets": raw_syscall_offsets,
        "raw_int80_offsets": raw_int80_offsets,
        "whole_file_syscall_byte_count": data.count(b"\x0f\x05"),
        "whole_file_int80_byte_count": data.count(b"\xcd\x80"),
    }
    if profile in ("aurora", "aurora-probe", "busybox"):
        check("disassembly_no_syscall", not syscalls, [hex(item["address"]) for item in syscalls])
        check("disassembly_has_int80", bool(int80s), [hex(item["address"]) for item in int80s])

    if profile == "aurora":
        required_symbols = {
            "_start", "_start_c", "__libc_start_main", "__init_libc",
            "__init_tls", "write", "__syscall_ret", "exit", "main",
        }
        missing = sorted(required_symbols - symbol_names)
        check("musl_crt_libc_symbols", not missing, {"required": sorted(required_symbols), "missing": missing})
        normalized = [item["normalized"] for item in instructions]
        check("exit_3_immediate", any("movl $0x3, %eax" in line for line in normalized), "movl $3,%eax")
        check("disassembly_has_int80", bool(int80s), [hex(item["address"]) for item in int80s])
        message = b"hello from real musl 1.2.5 via Aurora int 0x80\n"
        check("message_present", message in data, message.decode())
        if link_map is not None:
            map_text = link_map.read_text(encoding="utf-8", errors="replace")
            required_members = [
                "crt1.o", "crti.o", "libc.a(write.o)",
                "libc.a(__libc_start_main.o)", "libc.a(syscall_ret.o)",
                "libc.a(exit.o)",
            ]
            found = {member: member in map_text for member in required_members}
            result["link_map"] = {"path": str(link_map.resolve()), "required_members": found}
            check("musl_crt_libc_link_map", all(found.values()), found)
        else:
            check("musl_crt_libc_link_map", False, "link map not supplied")
    elif profile == "aurora-probe":
        expected = {
            "read": 76, "write": 77, "close": 74, "open": 22,
            "lseek": 24, "fstat": 25, "mmap": 64, "munmap": 65,
            "mprotect": 66, "exit": 3, "exit_group": 3,
            "clock_gettime": 32, "fd_lookup": 73, "fd_install": 72,
        }
        for name, number in expected.items():
            function_name = f"aurora_probe_{name}"
            function_symbols = [symbol for symbol in symbols if symbol["name"] == function_name]
            sites = [
                item for item in instructions
                if any(symbol["value"] <= item["address"] < symbol["value"] + symbol["size"]
                       for symbol in function_symbols)
            ]
            normalized = [item["normalized"] for item in sites]
            check(f"probe_{name}_{number}_immediate",
                  any(f"movl ${hex(number)}, %eax" in line for line in normalized),
                  {"function": function_name, "expected": number, "instructions": normalized})
            check(f"probe_{name}_int80",
                  any(item["mnemonic"] == "int" and item["operands"].replace(" ", "") in ("$0x80", "0x80")
                      for item in sites),
                  {"function": function_name, "site_count": len(sites)})
        unknown_sites = [
            item for item in instructions
            if any(symbol["value"] <= item["address"] < symbol["value"] + symbol["size"]
                   for symbol in symbols if symbol["name"] == "aurora_probe_unknown")
        ]
        check("probe_unknown_no_int80",
              not any(item["mnemonic"] == "int" for item in unknown_sites),
              [item["normalized"] for item in unknown_sites])
        check("probe_unknown_enosys_immediate",
              any(("movl $0xffffffda, %eax" in item["normalized"] or
                   "movq $-0x26, %rax" in item["normalized"]) for item in unknown_sites),
              [item["normalized"] for item in unknown_sites])
        check("disassembly_has_int80", bool(int80s), [hex(item["address"]) for item in int80s])
    elif profile == "busybox":
        required_symbols = {"_start", "__libc_start_main", "write", "read", "exit", "main"}
        missing = sorted(required_symbols - symbol_names)
        check("busybox_musl_symbols", not missing, {"required": sorted(required_symbols), "missing": missing})
        check("disassembly_has_int80", bool(int80s), [hex(item["address"]) for item in int80s])
        if link_map is not None:
            map_text = link_map.read_text(encoding="utf-8", errors="replace")
            required_members = ["crt1.o", "libc.a(write.o)", "libc.a(read.o)", "libc.a(exit.o)"]
            found = {member: member in map_text for member in required_members}
            result["link_map"] = {"path": str(link_map.resolve()), "required_members": found}
            check("busybox_musl_link_map", all(found.values()), found)
        else:
            check("busybox_musl_link_map", False, "link map not supplied")
        applets = [b"cat", b"echo", b"true", b"false", b"wc"]
        check("busybox_applet_strings", all(name in data for name in applets), [name.decode() for name in applets])
    elif profile == "stock":
        check("stock_negative_control_syscall", len(syscalls) > 0, len(syscalls))
        check("stock_negative_control_no_int80", len(int80s) == 0, len(int80s))

    result["status"] = "PASS" if not result["errors"] else "FAIL"
    return result


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("elf", type=Path)
    parser.add_argument("--profile", choices=("aurora", "aurora-probe", "busybox", "stock"), required=True)
    parser.add_argument("--objdump", type=Path, default=DEFAULT_OBJDUMP)
    parser.add_argument("--link-map", type=Path)
    parser.add_argument("--json", type=Path)
    args = parser.parse_args()
    report = audit(args.elf, args.profile, args.objdump, args.link_map)
    text = json.dumps(report, indent=2, sort_keys=True) + "\n"
    if args.json:
        args.json.write_text(text, encoding="utf-8")
    print(text, end="")
    return 0 if report["status"] == "PASS" else 1


if __name__ == "__main__":
    raise SystemExit(main())
