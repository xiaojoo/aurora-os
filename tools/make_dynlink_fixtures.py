#!/usr/bin/env python3
"""ADR-893（S2.5a）：合成动态链接夹具（INTERP.STUB + MAIN.DYN）。

INTERP.STUB：freestanding C 经 NDK clang 编成 ET_DYN（-shared -nostdlib），
入口 _start 从 rsp 走 argc/argv/envp 到 auxv，校验四值后 exit(0)：
  AT_BASE==0x200000000（INTERP_BASE）、AT_ENTRY==0x100000100（MAIN_DYN_BASE+0x100）、
  AT_PHDR==0x100000040（MAIN_DYN_BASE+64）、AT_PAGESZ==4096。
任一不符 exit(100+i)——变异 M1（AT_BASE 错）咬 101。
MAIN.DYN：Python 手造 ET_DYN + PT_INTERP="/INTERP.STUB" + PT_LOAD（entry=0x100 相对）。

用法：python3 tools/make_dynlink_fixtures.py <输出目录>
NDK：AURORA_NDK 覆盖；默认试 /root/android-ndk-r26b（WSL）与 tools/s5 的 Windows 路径。
"""
import os
import struct
import subprocess
import sys
from pathlib import Path

STUB_C = r"""
typedef unsigned long u64;
static void sys_exit(u64 code) {
    __asm__ volatile("int $0x80" : : "a"(3), "D"(code));
    for (;;) {}
}
/* 全 RIP-relative（PIC）：合成 stub 无重定位处理，须能在任意基址运行。
 * auxv 校验内联在 _start，避免函数拆分引入绝对调用。 */
void _start(void) {
    u64 *rsp;
    __asm__ volatile("mov %%rsp, %0" : "=r"(rsp));
    u64 argc = rsp[0];
    u64 *p = rsp + 1 + argc + 1;
    while (*p) p++;
    p++;
    u64 base = 0, entry = 0, phdr = 0, pagesz = 0;
    int seen = 0;
    for (; p[0]; p += 2) {
        switch (p[0]) {
        case 7: base = p[1]; seen |= 1; break;
        case 9: entry = p[1]; seen |= 2; break;
        case 3: phdr = p[1]; seen |= 4; break;
        case 6: pagesz = p[1]; seen |= 8; break;
        }
    }
    if (seen != 15) sys_exit(100);
    if (base != 0x200000000UL) sys_exit(101);
    if (entry != 0x100000100UL) sys_exit(102);
    if (phdr != 0x100000040UL) sys_exit(103);
    if (pagesz != 4096) sys_exit(104);
    sys_exit(0);
}
"""


def find_clang() -> str:
    ndk = os.environ.get("AURORA_NDK")
    cands = []
    if ndk:
        cands.append(Path(ndk) / "toolchains/llvm/prebuilt/linux-x86_64/bin/clang")
        cands.append(Path(ndk) / "toolchains/llvm/prebuilt/windows-x86_64/bin/clang.exe")
    cands.append(Path("/root/android-ndk-r26b/toolchains/llvm/prebuilt/linux-x86_64/bin/clang"))
    cands.append(Path("/mnt/d/Program/AndroidSdk/ndk/26.2.11394342/toolchains/llvm/prebuilt/windows-x86_64/bin/clang.exe"))
    for c in cands:
        if c.exists():
            return str(c)
    sys.exit("找不到 NDK clang（设 AURORA_NDK）")


def make_main_dyn(interp: bytes = b"/INTERP.STUB\0") -> bytes:
    """ET_DYN + PT_INTERP + PT_LOAD；entry=0x100（相对），代码 exit(0)。"""
    path = interp
    phoff = 64
    phnum = 2
    path_off = phoff + phnum * 56
    code_off = 4096
    code = bytes([0xB8, 3, 0, 0, 0, 0x31, 0xFF, 0xCD, 0x80])  # mov eax,3; xor edi,edi; int 0x80
    total = code_off + 4096
    b = bytearray(total)
    b[0:4] = b"\x7fELF"
    b[4] = 2; b[5] = 1; b[6] = 1
    struct.pack_into("<H", b, 16, 3)          # ET_DYN
    struct.pack_into("<H", b, 18, 0x3E)
    struct.pack_into("<I", b, 20, 1)
    struct.pack_into("<Q", b, 24, 0x100)      # entry（相对）
    struct.pack_into("<Q", b, 32, phoff)
    struct.pack_into("<H", b, 54, 56)
    struct.pack_into("<H", b, 56, phnum)
    # PT_INTERP
    o = phoff
    struct.pack_into("<I", b, o, 3)
    struct.pack_into("<Q", b, o + 8, path_off)
    struct.pack_into("<Q", b, o + 32, len(path))
    struct.pack_into("<Q", b, o + 40, len(path))
    b[path_off:path_off + len(path)] = path
    # PT_LOAD R+X，offset 0 / vaddr 0（相对），覆盖全文件
    o = phoff + 56
    struct.pack_into("<I", b, o, 1)
    struct.pack_into("<I", b, o + 4, 5)
    struct.pack_into("<Q", b, o + 8, 0)
    struct.pack_into("<Q", b, o + 16, 0)
    struct.pack_into("<Q", b, o + 32, total)
    struct.pack_into("<Q", b, o + 40, total)
    struct.pack_into("<Q", b, o + 48, 4096)
    b[code_off:code_off + len(code)] = code
    return bytes(b)


def main() -> int:
    if len(sys.argv) != 2:
        sys.exit("用法：make_dynlink_fixtures.py <输出目录>")
    out = Path(sys.argv[1])
    out.mkdir(parents=True, exist_ok=True)
    clang = find_clang()
    src = out / "interp_stub.c"
    src.write_text(STUB_C, encoding="utf-8")
    # ADR-893 S2.5b：自然布局（不加 -z separate-code），段 va 非页对齐——证明 rt 页圆整 lead>0。
    # stub 全 PIC，任意基址可运行（合成 stub 无重定位处理）。
    stub = out / "INTERP.STUB"
    r = subprocess.run(
        [clang, "--target=x86_64-linux-musl", "-shared", "-nostdlib", "-fPIC", "-O2",
         "-fno-stack-protector", "-Wl,-e,_start", "-o", str(stub), str(src)],
        capture_output=True, text=True, encoding="utf-8", errors="replace",
    )
    if r.returncode != 0:
        sys.exit("stub 编译失败：" + r.stderr[-2000:])
    stub2 = out / "INTERP2.STUB"
    r2 = subprocess.run(
        [clang, "--target=x86_64-linux-musl", "-shared", "-nostdlib", "-fPIC", "-O2",
         "-fno-stack-protector", "-Wl,-e,_start", "-o", str(stub2), str(src)],
        capture_output=True, text=True, encoding="utf-8", errors="replace",
    )
    if r2.returncode != 0:
        sys.exit("stub2 编译失败：" + r2.stderr[-2000:])
    data = stub.read_bytes()
    etype = struct.unpack_from("<H", data, 16)[0]
    if etype != 3:
        sys.exit(f"stub 不是 ET_DYN（type={etype}）")
    main_elf = out / "MAIN.DYN"
    main_elf.write_bytes(make_main_dyn())
    main2 = out / "MAIN2.DYN"
    main2.write_bytes(make_main_dyn(interp=b"/INTERP2.STUB\0"))
    print(f"fixtures: INTERP.STUB={len(data)}B INTERP2.STUB={stub2.stat().st_size}B MAIN.DYN={main_elf.stat().st_size}B MAIN2.DYN={main2.stat().st_size}B")
    return 0


if __name__ == "__main__":
    sys.exit(main())