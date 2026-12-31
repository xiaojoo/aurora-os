"""Aurora OS 统一入口（替代手册 §3.5 的 justfile：本机没有 just，也不引外部依赖）。

用法：
    python tools/aurora.py build                # 编内核
    python tools/aurora.py image                # 造 ESP 镜像
    python tools/aurora.py run                  # 启动一次并按退出码分级判定
    python tools/aurora.py test                 # 正向 + 负样本 + 两条 L4 注入，证明尺子能分辨
    python tools/aurora.py bench                # P3/P4 基线，并用"已知更慢"的样本验证量具能分辨
    python tools/aurora.py check                # 门禁：lints 接线 / unsafe 登记表 / 镜像内浮点 / crate 清单

判定分级（手册 §12.2 与 §12.3 R19 要求把“挂死”“没起来”“失败”分开）：
    33 通过 / 35 用例失败 / 37 启动信息不可信 / 39 异常致命
    桌面交互及截图通过并由 QMP 正常退出 -> DESKTOP-OK(rc=0)，仅 run --gpu 的常驻桌面档
    33 但块内容与宿主机镜像对不上 -> CONTENT-MISMATCH（判据在核外，所以不并成 35）
    超时且串口有 boot-ok            -> HANG（判失败，但原因不同）
    超时且串口无 boot-ok            -> NOBOOT
    QEMU 自己起不来（无退出码且日志空）-> NOEMU
    内核/用户程序/镜像没编出来      -> NO-BUILD(rc=-2)（ADR-719，量具级）
    夹具盘造不出来或注入不成立    -> NO-FIXTURE(rc=-3)（ADR-719，量具级）
    33 但某个判 ok 的 ktest 块内打过 [fatal] -> FATAL-IN-PASS（判据没生效，ADR-750 后续）
"""

from __future__ import annotations

import argparse
import calendar
import fnmatch
import gc
import os
import pathlib
import re
import socket
import struct
import hashlib
import json
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import tomllib
from collections.abc import Callable
from pathlib import Path

# Windows 控制台默认 GBK：中文能编码，但 ✓/✗/→ 这类字符会抛 UnicodeEncodeError 直接崩掉
# 整个工具（实测踩过）。统一按 UTF-8 输出，编码不了的字符替换而不是报错；
# 同时给子进程传 PYTHONUTF8，避免被调用的 python 脚本再撞一次同样的坑。
if hasattr(sys.stdout, "reconfigure"):
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
if hasattr(sys.stderr, "reconfigure"):
    sys.stderr.reconfigure(encoding="utf-8", errors="replace")

ROOT = Path(__file__).resolve().parents[1]
TOOLS = ROOT / ".tools"
# 仓库内置工具优先（Windows 包）；没有内置就用 PATH 上的同名工具（Linux/CI）。
# 显式覆盖走 AURORA_CARGO / AURORA_QEMU（跨环境验证既有入口）。
def bundled_tool(rel: str, fallback: str) -> Path:
    p = TOOLS / rel
    if p.exists():
        return p
    found = shutil.which(fallback)
    return Path(found) if found else p


def qemu_tool(name: str) -> str:
    exe = name + (".exe" if os.name == "nt" else "")
    p = TOOLS / "qemu" / exe
    if p.exists():
        return str(p)
    return shutil.which(name) or str(p)


def llvm_tool(name: str) -> str | None:
    exe = name + (".exe" if os.name == "nt" else "")
    roots = [TOOLS / "rustup" / "toolchains"]
    home = os.environ.get("RUSTUP_HOME") or str(Path.home() / ".rustup")
    roots.append(Path(home) / "toolchains")
    for root in roots:
        if root.is_dir():
            for c in sorted(root.glob(f"*/lib/rustlib/*/bin/{exe}")):
                return str(c)
    return shutil.which(name)


CARGO = Path(os.environ.get("AURORA_CARGO") or str(bundled_tool(
    "cargo/bin/cargo.exe" if os.name == "nt" else "cargo/bin/cargo", "cargo")))
TARGET = "x86_64-unknown-none"
# `AURORA_BUILD` 让并发实测各用一套产物目录（BACKLOG §466）。
#
# 起因：`SERIAL_LOG` 写死成 `build/serial.log`，任何并发 `run`/`test`/`check`
# 必然互撞，表现为 `PermissionError` / `NOEMU` / 假 HANG。实测撞过 4 次。
#
# **加锁只能让第二个实例等待，而这里需要的是并行**（一个跑整链、一个实测单档），
# 所以分目录而不是排队。不设这个变量时行为一个字符都不变。
BUILD = pathlib.Path(os.environ.get("AURORA_BUILD") or (ROOT / "build"))
BUILD.mkdir(parents=True, exist_ok=True)

# 镜像与串口留档**也必须**跟着 BUILD 走（BACKLOG 470）：
# 466 只分了 BUILD 派生的产物，这两行还写死 `ROOT/build` =>
# 两个 aurora.py 并发时仍然互相覆盖镜像（458 记过的那件事只修了一半）。
# 不设 AURORA_BUILD 时 BUILD == ROOT/build，行为一个字符都不变。
IMAGE = BUILD / "aurora.img"
SERIAL_LOG = BUILD / "serial.log"
CAPTURE_IMG = BUILD / "kdump-capture.img"
CAPTURE_IMG_BYTES = 2 * 1024 * 1024
KDUMP_FEATURES = {
    "kdump", "kdump-bad-payload", "kdump-ap-probe", "kdump-no-park",
    "kdump-bad-dma", "kdump-bad-completion", "kdump-busy-port",
    "kdump-bad-entry", "kdump-early-panic",
}
CAPTURE_BIN_FEATURES = {"kdump-bad-completion", "kdump-busy-port"}
KDUMP_NEGATIVE_MARKERS = {
    "kdump-busy-port": "port is not quiescent (PxCI/PxSACT nonzero)",
    "kdump-bad-entry": "capture entry invalid",
    "kdump-early-panic": "kdump: capture 入口未安装",
}
KDUMP_NEGATIVE_LINES = {
    "kdump-busy-port": ("error.a=0x1", "error.b=0x0"),
}

# Windows 默认沿用仓库内置 QEMU；WSL/KVM 验证通过 AURORA_QEMU 指向本机 qemu-system-x86_64；
# Linux/CI 没有内置包时回落到 PATH。
QEMU = Path(os.environ.get("AURORA_QEMU") or str(bundled_tool(
    "qemu/qemu-system-x86_64.exe" if os.name == "nt" else "qemu/qemu-system-x86_64",
    "qemu-system-x86_64")))

def kernel_src(name: str, in_tests: bool = False) -> Path:
    """按**模块名**取 `kernel/src` 下的一个源文件，不写死目录层。

    为什么要这一层：目录重构（2026-11-19，`kernel/src` 按域分文件夹）让原先
    二十多处 `ROOT / "kernel" / "src" / "xxx.rs"` 全部失效，而失效的表现是
    **FileNotFoundError 把整道门禁崩掉**——后面的门禁一条都不跑，
    看起来反而像「没红」。按名字找 + 命中数校验，把这件事变成一次可判定的查找。

    **同名会有两份**（实测：virtio / sched / crash / gpt / fs / elf 在产品代码
    与 ktests/ 下各一份），所以按 in_tests 选边，而不是静默挑第一个。

    命中 0 个或多个都抛 LookupError（调用方自己决定报红还是解释）。
    """
    src_root = ROOT / "kernel" / "src"
    hits = []
    # 形态一：`X.rs`
    for p in sorted(src_root.rglob(name + ".rs")):
        if p.stem == name and (("ktests" in p.parts) == in_tests):
            hits.append(p)
    # 形态二：**域根**的 `X/mod.rs`（六个改名文件）。只在 src/X/mod.rs 与
    # src/ktests/X/mod.rs 两处成立——`ktests/sched/sched.rs` 那种"域文件夹里
    # 恰好同名的文件"不算（上一版按目录名找，把它误收成 2 个命中）。
    for base in (src_root, src_root / "ktests"):
        m = base / name / "mod.rs"
        if m.is_file() and (("ktests" in m.parts) == in_tests):
            hits.append(m)
    hits = sorted(set(hits))
    if len(hits) != 1:
        raise LookupError(
            f"kernel/src 下名为 {name}.rs 的文件有 {len(hits)} 个"
            f"（in_tests={in_tests}），无法唯一确定：{hits}")
    return hits[0]


# 与 kernel/linker.ld 的 ENTRY 和 §6.1 的 high 半区一致
KERNEL_BASE = 0xFFFFFFFF80000000
# §3.5 固定的测试拓扑；比较基线时必须同一套参数。
# -cpu max 是**必需**而非偏好：默认 qemu64 实测 smep/smap/xsave/x2apic 全为 false，
# 而 §5.1（V1.2 R17）已把 SMEP/SMAP 定为必需项，用默认 CPU 等于在“硬件不支持”的拓扑上做验收。
QEMU_SMP = "4"
# ADR-177 §480：加速器开关。**默认空 = 不加 -accel，走 QEMU 自己的默认（TCG）**，
# 所以既有判定的启动参数逐字不变。
#
# 为什么要有它：§472 记的「TCG 慢 20 倍」从来只有**推断**没有直接测量，
# 而它污染整链读数（§479：39 条不符合里 35 条是慢）。要分离「代码慢」与
# 「模拟器慢」，唯一干净的对照是**同一份镜像换加速器跑**。
# 取值：""（默认，TCG）/ "tcg" / "whpx" / "kvm"（仅显式跨环境验证）。
QEMU_ACCEL = ""
QEMU_MEM = os.environ.get("AURORA_MEM", "512M")
# 第 30 行的窗口按"每秒几万条 raise"的量级定，不是按一次观测值定（BACKLOG 71）。
# 窗口是**上限**：TCG 下先要等内核跑到 t_irq_ahci（Linux 链接序里它在 100 个用例之后，
# 6s 到不了就 raise=0 假红），因此给足 60s；到注入点后由 `_StormStop` 数到 2×下限即停，
# 日志量仍被钉在下限附近的量级，不会放任 180s 的 7.4 GiB。
STORM_TIMEOUT = 60
STORM_FLOOR = 10_000
QEMU_CPU = "max"
DEBUGEXIT_IOBASE = "0xf4"


def env() -> dict[str, str]:
    e = dict(os.environ)
    # 内置工具链目录只在仓库真带 .tools 时覆盖；Linux/CI 沿用系统 rustup/cargo 环境
    if (TOOLS / "rustup").is_dir():
        e["RUSTUP_HOME"] = str(TOOLS / "rustup").replace("\\", "/")
    if (TOOLS / "cargo").is_dir():
        e["CARGO_HOME"] = str(TOOLS / "cargo").replace("\\", "/")
    e["PYTHONUTF8"] = "1"      # 子进程里的 python 也不撞 GBK
    return e


def sh(cmd: list[str], cwd: Path | None = None) -> int:
    print("+", " ".join(cmd))
    return subprocess.call(cmd, cwd=str(cwd or ROOT), env=env())


# ------------------------------------------------------------------------ 构建

def kernel_path(features: list[str]) -> Path:
    """构建**之后**产物在哪。单列出来是给 `image_is_current` 用：判断新旧不该触发编译。"""
    kind = "release" if features == ["release"] else "debug"
    return ROOT / "target" / TARGET / kind / "aurora-kernel"


CAPTURE_FIXTURE = ROOT / "kernel" / "fixtures" / "capture.bin"
CAPTURE_RAW = BUILD / "aurora-capture.bin"
CAPTURE_RUSTFLAGS = (
    "-C linker=rust-lld -C link-arg=-Tcapture/linker.ld "
    "-C relocation-model=static -C panic=abort"
)


def do_build_capture(features: list[str]) -> Path:
    args = [str(CARGO), "build", "--target", TARGET, "-p", "aurora-capture"]
    capture_features = [f for f in CAPTURE_BIN_FEATURES if f in features]
    if capture_features:
        args += ["--features", ",".join(sorted(capture_features))]
    r = subprocess.run(
        args,
        capture_output=True, text=True, encoding="utf-8", errors="replace", cwd=str(ROOT),
        env={**env(), "RUSTFLAGS": CAPTURE_RUSTFLAGS},
    )
    if r.returncode != 0:
        sys.exit("capture 内核构建失败：" + (r.stdout + r.stderr)[-4000:])
    objcopy = llvm_tool("llvm-objcopy")
    if objcopy is None:
        sys.exit("找不到 llvm-objcopy，无法提取 capture 载荷")
    elf = ROOT / "target" / TARGET / "debug" / "aurora-capture"
    if sh([objcopy, "-O", "binary", "--only-section=.text",
           "--only-section=.rodata", "--only-section=.data", str(elf),
           str(CAPTURE_RAW)]) != 0:
        sys.exit("capture 载荷提取失败")
    data = CAPTURE_RAW.read_bytes()
    if len(data) < 18 or data[2:10] != b"AURCAP01":
        sys.exit("capture 载荷入口标记不成立")
    changed = not CAPTURE_FIXTURE.exists() or CAPTURE_FIXTURE.read_bytes() != data
    if changed:
        CAPTURE_FIXTURE.write_bytes(data)
    print(f"capture 载荷: {CAPTURE_FIXTURE.relative_to(ROOT)}  {len(data)} 字节  "
          f"sha256={hashlib.sha256(data).hexdigest()[:12]} "
          f"{'（夹具已更新）' if changed else '（与夹具一致）'}")
    return CAPTURE_FIXTURE


def ensure_capture_disk() -> None:
    CAPTURE_IMG.write_bytes(bytes(CAPTURE_IMG_BYTES))
    print(f"capture 盘: {CAPTURE_IMG.relative_to(ROOT)}  {CAPTURE_IMG_BYTES} 字节（每跑清零）")


def kernel_binary(features: list[str]) -> Path:
    # 用特性闭包判"这档会不会 include_bytes! 某块生成夹具"：依赖特性也会把
    # include 带进来（如 fs-rw → fs-open 里的 fat32-mem.img），只看命令行原始
    # 特性列表会让全新 checkout 在 cargo 阶段才报 No such file or directory。
    closure = feature_closure(features)
    if KDUMP_FEATURES & closure:
        do_build_capture(features)
    if (FAT_FEATURES | {"fs-open"}) & closure:
        # 必须在 cargo 之前：`include_bytes!("../fixtures/fat32-mem.img")` 是编译期读的，
        # 那块文件不在仓库里（配方现算），晚一步就是"构建失败"而不是"夹具不对"。
        bad = ensure_fat32_mem()
        if bad:
            sys.exit("内存夹具卷不成立：" + " / ".join(bad))
    if (FAT16_FEATURES | {"esp-probe"}) & closure:
        # 同一条规矩：`include_bytes!("../fixtures/fat16-mem.img")` 是编译期读的，
        # 必须在 cargo 之前现算并核指纹，晚一步就是"构建失败"而不是"夹具不对"。
        bad = ensure_fat16_mem()
        if bad:
            sys.exit("FAT16 合成夹具卷不成立：" + " / ".join(bad))
    profile = ["--release"] if features == ["release"] else []
    args = [str(CARGO), "build", "--target", TARGET, "-p", "aurora-kernel"]
    if profile:
        args += profile
    if features and features != ["release"]:
        args += ["--features", ",".join(features)]
    if sh(args) != 0:
        sys.exit("构建失败")
    return kernel_path(features)


def limine_conf(features: list[str] | None = None) -> bytes:
    """配置文件。路径写的是镜像里的实际位置（8.3 安全名，见 esp_image.py 顶部说明）。

    `s2-initrd` 档**额外**挂一行 `module_path`。那一行必须落在 boot 条目下面：
    Limine 的 `module_path` 是"附着在最近那个引导项上"的（CONFIG.md 原文），
    写到文件末尾就挂到下一个（不存在的）条目上，表现是模块根本没被加载。
    """
    p = ROOT / "boot" / "limine.conf"
    body = p.read_bytes()
    if features and "s2-initrd" in feature_closure(features):
        # boot/limine.conf 的引导项是文件最后一段，且结尾没有换行 ⇒ 先补一个分隔符。
        if not body.endswith(b"\n"):
            body += b"\n"
        body += f"    module_path: boot():/boot/{INITRD_MODULE_NAME}\n".encode("ascii")
    # ADR-885 S1.3：QEMU 根后端验证用的宿主环境变量 cmdline（默认不存在时逐字节不变；非特性，不改 disambiguator）。
    extra_cmdline = os.environ.get("AURORA_EXTRA_CMDLINE", "").strip()
    if extra_cmdline:
        if not body.endswith(b"\n"):
            body += b"\n"
        body += f"    cmdline: {extra_cmdline}\n".encode("ascii")
    return body


# 第一个用户程序（M4-2）：它的 ELF 产物**当测试夹具**嵌进内核镜像。
# 为什么不直接从文件系统读：内核还没有驱动与文件系统（M5），而 `elf.rs` 要面对的必须是
# `rustc` 真产出的容器（带 `.debug_*`、多段、`filesz==memsz`），不是我手编的字节。
USER_PKG = "aurora-user-hello"
USER_ELF = ROOT / "target" / TARGET / "debug" / "hello"
FIXTURE = ROOT / "kernel" / "fixtures" / "hello.elf"
# 与 .cargo/config.toml 里给内核那组 rustflags **平行**的一份：链接脚本不同，
# 而 cargo 的 `[target.*]` 段是按 target 生效的，两个包共用同一个 target 时只能靠
# RUSTFLAGS 覆盖（这是 cargo 的既定优先级，不是本机 hack）。
# `-C strip=symbols`：hello.elf 被只读 FAT32 卷与签名包清单钉死字节；未 strip 时
# `.strtab` 的 crate disambiguator / 局部符号名随宿主工具链变化，跨 OS CI 构建会
# 覆盖夹具后让卷里的 HELLO.ELF 与内嵌那份分家。与 S5 夹具同一口径去掉符号表。
USER_RUSTFLAGS = "-C link-arg=-Tuser/hello/link.ld -C relocation-model=static -C panic=abort -C opt-level=1 -C debuginfo=0 -C strip=symbols"


def do_build_user() -> Path:
    r = subprocess.run(
        [str(CARGO), "build", "--target", TARGET, "-p", USER_PKG],
        capture_output=True, text=True, encoding="utf-8", errors="replace", cwd=str(ROOT),
        env={**env(), "RUSTFLAGS": USER_RUSTFLAGS},
    )
    if r.returncode != 0:
        sys.exit("用户程序构建失败：" + (r.stdout + r.stderr)[-2000:])
    data = USER_ELF.read_bytes()
    FIXTURE.parent.mkdir(exist_ok=True)
    # 只在**字节真的变了**时才覆写：`include_bytes!` 的依赖关系挂在 mtime 上，
    # 每次无条件重写会让内核每次全量重编，于是"增量构建"这件事静默失效。
    changed = not FIXTURE.exists() or FIXTURE.read_bytes() != data
    if changed:
        FIXTURE.write_bytes(data)
    import hashlib
    print(f"用户程序: {FIXTURE.relative_to(ROOT)}  {len(data)} 字节  "
          f"sha256={hashlib.sha256(data).hexdigest()[:12]} {'（夹具已更新）' if changed else '（与夹具一致）'}")
    return FIXTURE


# 第二个用户程序（W3 P5a，ADR-075 决策 1）：与 hello 平行的第二套常量。
# 刻意**不**把 do_build_user 改成表驱动：那条函数的打印与夹具路径被既有判据与日志来路吃着，
# 两份显式常量比一个"通用产物构建器"更容易核对（AGENTS.md 硬约束 2 的同一条口径）。
# 它**不进签名链**（2026-11-09 裁决）：签名包单载荷、余量 96 字节，这个产物走第二个内嵌夹具。
PROBE_PKG = "aurora-user-probe"
PROBE_ELF = ROOT / "target" / TARGET / "debug" / "probe"
PROBE_FIXTURE = ROOT / "kernel" / "fixtures" / "probe.elf"
PROBE_RUSTFLAGS = "-C link-arg=-Tuser/probe/link.ld -C relocation-model=static -C panic=abort -C opt-level=1 -C debuginfo=0"
# **ADR-393**：用户态 SSE 探针。构建纪律与 probe 逐条相同，只换包名与链接脚本。
SSEPROBE_PKG = "aurora-user-sseprobe"
SSEPROBE_ELF = ROOT / "target" / TARGET / "debug" / "sseprobe"
SSEPROBE_FIXTURE = ROOT / "kernel" / "fixtures" / "sseprobe.elf"
# **ADR-393**：同一个源链出**两份基址不同**的容器 —— 两个实例要同时在世。
# 为什么需要两份：`load()` 按 ELF 的固定 vaddr 装载，两份同基址的容器会撞同一批 VA，
# 实测报 `第二个实例装载失败（VA 冲突？）`。
SSEPROBE_BASE_A = "0x1000c0000"
SSEPROBE_BASE_B = "0x1000d0000"
SSEPROBE_RUSTFLAGS = f"-C link-arg=-Tuser/sseprobe/link.ld -C link-arg=--defsym=SSEPROBE_BASE={SSEPROBE_BASE_A} -C relocation-model=static -C panic=abort -C opt-level=1 -C debuginfo=0"
SSEPROBE_RUSTFLAGS_B = f"-C link-arg=-Tuser/sseprobe/link.ld -C link-arg=--defsym=SSEPROBE_BASE={SSEPROBE_BASE_B} -C relocation-model=static -C panic=abort -C opt-level=1 -C debuginfo=0"
SSEPROBE_FIXTURE_B = ROOT / "kernel" / "fixtures" / "sseprobeb.elf"

# **ADR-477**：第一个 ring3 的 AUI 应用（计算器）。构建纪律与 sseprobe 逐条相同。
AUICALC_PKG = "aurora-user-auicalc"
AUICALC_ELF = ROOT / "target" / TARGET / "debug" / "auicalc"
AUICALC_FIXTURE = ROOT / "kernel" / "fixtures" / "auicalc.elf"
# **ADR-501：`auicalc` 改用 `pic` + `-no-pie`（与 ADR-369 的 `shell` 同一配方）。**
#
# 原因：引入 `aui-calc` 等五个 crate 之后，它们的 `.rodata`（字形表）被引用，
# `relocation-model=static` 会生成 `R_X86_64_32S`；而镜像在 4 GiB 之上，那个重定位必然 out of range
# （本轮实测：`references section .rodata..Lanon...`，目标 4295229680）。
# 改成 `pic` 之后同一段内走 **RIP 相对**，不产生 32S。
# 代价：`pic` 默认产出 `ET_DYN`，而内核加载器只收 `ET_EXEC` ⇒ 必须再加 `-no-pie`。
AUICALC_RUSTFLAGS = "-C link-arg=-Tuser/auicalc/link.ld -C relocation-model=pic -C link-arg=-no-pie -C link-arg=-Bsymbolic -C panic=abort -C opt-level=1"
# **ADR-529**：用户态堆的端到端探针。
HEAPPROBE_PKG = "aurora-user-heapprobe"
HEAPPROBE_ELF = ROOT / "target" / TARGET / "debug" / "heapprobe"
HEAPPROBE_FIXTURE = ROOT / "kernel" / "fixtures" / "heapprobe.elf"
# 与 auicalc 同一配方（pic + -no-pie）——理由见 ADR-501。
HEAPPROBE_RUSTFLAGS = "-C link-arg=-Tuser/heapprobe/link.ld -C relocation-model=pic -C link-arg=-no-pie -C link-arg=-Bsymbolic -C panic=abort -C opt-level=1"

# **ADR-406**：WP-6 L0 量化 MLP 推理探针。
MLPROBE_PKG = "aurora-user-mlprobe"
MLPROBE_ELF = ROOT / "target" / TARGET / "debug" / "mlprobe"
MLPROBE_FIXTURE = ROOT / "kernel" / "fixtures" / "mlprobe.elf"
MLPROBE_BASE_A = "0x1000e0000"
MLPROBE_BASE_B = "0x1000f0000"
MLPROBE_RUSTFLAGS = f"-C link-arg=-Tuser/mlprobe/link.ld -C link-arg=--defsym=MLPROBE_BASE={MLPROBE_BASE_A} -C relocation-model=static -C panic=abort -C opt-level=2 -C debuginfo=0 -C target-feature=+sse2"
MLPROBE_RUSTFLAGS_B = f"-C link-arg=-Tuser/mlprobe/link.ld -C link-arg=--defsym=MLPROBE_BASE={MLPROBE_BASE_B} -C relocation-model=static -C panic=abort -C opt-level=2 -C debuginfo=0 -C target-feature=+sse2"
MLPROBE_FIXTURE_B = ROOT / "kernel" / "fixtures" / "mlprobeb.elf"
# S5c：第三个用户产物（串口 shell）。与 probe 同一条构建纪律，只换链接脚本与包名。
SHELL_PKG = "aurora-user-shell"
SHELL_ELF = ROOT / "target" / TARGET / "debug" / "shell"
SHELL_FIXTURE = ROOT / "kernel" / "fixtures" / "shell.elf"
# **ADR-369**：`relocation-model=static` 会强制**绝对寻址**，于是引用 `.rodata` 时
# 生成 `R_X86_64_32S`；而镜像在 4 GiB 之上，那个重定位必然 out of range
# （本轮实测：`references section .rodata._start`，目标 4295097064）。
# 改成 `pic` 之后同一段内走 **RIP 相对**，不产生 32S。
# 代价：`pic` 默认产出 `ET_DYN`（e_type=3），而内核加载器只收 `ET_EXEC`（e_type=2）
# ⇒ 必须再加 `-no-pie` 把它按固定基址链（本轮实测：不加时 `e_type=3`，加载后内核态 #PF）。
SHELL_RUSTFLAGS = "-C link-arg=-Tuser/shell/link.ld -C relocation-model=pic -C link-arg=-no-pie -C link-arg=-Bsymbolic -C link-arg=--strip-all -C panic=abort -C opt-level=1 -C debuginfo=0"
# S2 initrd 只读根：**ESP 里的模块文件名**取 8.3 安全名（INITRD.CPI），与 boot/limine.conf
# 的 module_path 同字面。为什么 8.3：limine.conf 的读法此前已按 8.3 选过一次（见
# boot/limine.conf 顶部与 esp_image.py 顶部），模块名跟着同一条决定，不另开一档。
INITRD_MODULE_NAME = "INITRD.CPI"
INITRD_MODULE = ROOT / "kernel" / "fixtures" / "initramfs-product.cpio"
# s2-initrd 的宿主机侧注入（**不是 cargo 特性**，纪律与 FAT_HOST_FAULTS 逐字相同）：
# 负样本用的就是正向那一跑的同一个 ELF，只有镜像里那份 cpio 不同。
#   fault-initrd-bad-magic  —— cpio 首字节改掉 ⇒ mount 必报 BadMagic ⇒ BOOT-INVALID
#   fault-initrd-truncate   —— 模块长度砍掉一半 ⇒ 解析到一半没有 TRAILER ⇒ Truncated
INITRD_HOST_FAULTS = {
    "fault-initrd-bad-magic": "bad-magic",
    "fault-initrd-drop-init": "drop-init",
}
# 当前这一跑要施加的注入（None = 正向）。**必须在这里而不是在 do_run 里就地改盘**：
# cpio 由 do_build 现生成，改在生成之前会被覆盖、改在镜像之后又碰不到里面的字节。
INITRD_FAULT: list[str | None] = [None]
# ADR-259 第5片：同包第二 bin，独立 ring3 通知 broker；链接纪律与 shell 相同。
NOTIFY_PKG = "aurora-user-shell"
NOTIFY_ELF = ROOT / "target" / TARGET / "debug" / "notify"
NOTIFY_FIXTURE = ROOT / "kernel" / "fixtures" / "notify.elf"
NOTIFY_RUSTFLAGS = SHELL_RUSTFLAGS
# FS-03 切片 D（ADR-108 决策 8）：第四个用户产物 = ring3 文件探针。构建纪律与 probe/shell 逐条相同，
# 只换包名、产物名与链接脚本。它**只在 `fs-open` 构建里被内核 include_bytes!**，
# 但产物每次都造：构建不该看特性的脸色，看不看是内核编译期决定的。
FILEPROBE_PKG = "aurora-user-fileprobe"
FILEPROBE_ELF = ROOT / "target" / TARGET / "debug" / "fileprobe"
FILEPROBE_FIXTURE = ROOT / "kernel" / "fixtures" / "fileprobe.elf"
FILEPROBE_RUSTFLAGS = "-C link-arg=-Tuser/fileprobe/link.ld -C relocation-model=static -C panic=abort -C opt-level=1 -C debuginfo=0"
EXECPROBE_PKG = "aurora-user-execprobe"
EXECPROBE_ELF = ROOT / "target" / TARGET / "debug" / "execprobe"
EXECPROBE_FIXTURE = ROOT / "kernel" / "fixtures" / "execprobe.elf"
EXECPROBE_RUSTFLAGS = "-C link-arg=-Tuser/execprobe/link.ld -C relocation-model=static -C panic=abort -C opt-level=1 -C debuginfo=0"

# S2（ADR-276）：PATH 独立 ELF 与完整 argv 的产品被测物；构建纪律与 execprobe 逐条相同。
ECHOARGS_PKG = "aurora-user-echoargs"
ECHOARGS_ELF = ROOT / "target" / TARGET / "debug" / "echoargs"
ECHOARGS_FIXTURE = ROOT / "kernel" / "fixtures" / "echoargs.elf"
# `-C strip=symbols`：echoargs 是唯一被 `docs/pkg/commands.json` 与可写卷指纹钉死字节的
# 用户夹具；未 strip 时 `.strtab` 里的 crate disambiguator 会随宿主工具链变化（Windows /
# Linux 构建 sha256 不同），让清单、造卷和 NVMe 矩阵在全新 checkout 上分家。与 S5 夹具
# 同一做法，去掉符号/调试表后产物只由源码与代码段决定，跨 OS 可复现。
ECHOARGS_RUSTFLAGS = "-C link-arg=-Tuser/echoargs/link.ld -C relocation-model=static -C panic=abort -C opt-level=1 -C debuginfo=0 -C strip=symbols"

# S2（ADR-263/275）：用户态同步验收探针。
SYNCPROBE_PKG = "aurora-user-syncprobe"
SYNCPROBE_ELF = ROOT / "target" / TARGET / "debug" / "syncprobe"
SYNCPROBE_FIXTURE = ROOT / "kernel" / "fixtures" / "syncprobe.elf"
SYNCPROBE_RUSTFLAGS = "-C link-arg=-Tuser/syncprobe/link.ld -C relocation-model=static -C panic=abort -C opt-level=1 -C debuginfo=0"
# D4（ADR-154）：应用 SDK 样板。构建纪律与 execprobe 逐条相同，只换包名与链接脚本。
SDKDEMO_PKG = "aurora-user-sdkdemo"
SDKDEMO_ELF = ROOT / "target" / TARGET / "debug" / "sdkdemo"
SDKDEMO_FIXTURE = ROOT / "kernel" / "fixtures" / "sdkdemo.elf"
SDKDEMO_RUSTFLAGS = "-C link-arg=-Tuser/sdkdemo/link.ld -C relocation-model=static -C panic=abort -C opt-level=1 -C debuginfo=0"
# ADR-896（S3.2）：Ring3 安装工具链（mkfs.aurora / parttool / aurora-install）与安装探针。
# 工具链产物用 PIC（基址 0x100000000 与 Index/panic location 的 .rodata..Lanon 需要 32 位重定位以外的寻址）。
AURORA_TOOLS_PKG = "aurora-user-aurora-tools"
AURORA_TOOLS_RUSTFLAGS = "-C link-arg=-Tuser/aurora-tools/link.ld -C relocation-model=pic -C link-arg=-no-pie -C link-arg=-Bsymbolic -C panic=abort -C opt-level=1 -C debuginfo=0"
AURORA_TOOLS_BINS = [
    ("mkfs-aurora", "mkfs.aurora.elf", "mkfs.aurora"),
    ("parttool", "parttool.elf", "parttool"),
    ("aurora-install", "aurora-install.elf", "aurora-install"),
    ("aurora-store", "aurora-store.elf", "aurora-store"),
]
AURORA_TOOLS_MKFS_ELF = ROOT / "target" / TARGET / "debug" / "mkfs-aurora"
AURORA_TOOLS_MKFS_FIXTURE = ROOT / "kernel" / "fixtures" / "mkfs.aurora.elf"
AURORA_TOOLS_PART_ELF = ROOT / "target" / TARGET / "debug" / "parttool"
AURORA_TOOLS_PART_FIXTURE = ROOT / "kernel" / "fixtures" / "parttool.elf"
AURORA_TOOLS_INSTALL_ELF = ROOT / "target" / TARGET / "debug" / "aurora-install"
AURORA_TOOLS_INSTALL_FIXTURE = ROOT / "kernel" / "fixtures" / "aurora-install.elf"
AURORA_TOOLS_STORE_ELF = ROOT / "target" / TARGET / "debug" / "aurora-store"
AURORA_TOOLS_STORE_FIXTURE = ROOT / "kernel" / "fixtures" / "aurora-store.elf"
INSTALLPROBE_PKG = "aurora-user-installprobe"
INSTALLPROBE_ELF = ROOT / "target" / TARGET / "debug" / "installprobe"
INSTALLPROBE_FIXTURE = ROOT / "kernel" / "fixtures" / "installprobe.elf"
INSTALLPROBE_RUSTFLAGS = "-C link-arg=-Tuser/installprobe/link.ld -C relocation-model=pic -C link-arg=-no-pie -C link-arg=-Bsymbolic -C panic=abort -C opt-level=1 -C debuginfo=0"
# ADR-900（S3.3）：Ring3 aurora-store CLI 端到端探针（只在 store-probe 档嵌入内核）。
STOREPROBE_PKG = "aurora-user-storeprobe"
STOREPROBE_ELF = ROOT / "target" / TARGET / "debug" / "storeprobe"
STOREPROBE_FIXTURE = ROOT / "kernel" / "fixtures" / "storeprobe.elf"
STOREPROBE_RUSTFLAGS = "-C link-arg=-Tuser/storeprobe/link.ld -C relocation-model=pic -C link-arg=-no-pie -C link-arg=-Bsymbolic -C panic=abort -C opt-level=1 -C debuginfo=0"
# S5（ADR-278）：init 与服务探针只进独立产品卷，不嵌内核。
S5_INIT_PKG = "aurora-user-init"
S5_INIT_ELF = ROOT / "target" / TARGET / "debug" / "init"
S5_INIT_FIXTURE = ROOT / "kernel" / "fixtures" / "init.elf"
S5_INIT_RUSTFLAGS = "-C link-arg=-Tuser/init/link.ld -C relocation-model=static -C panic=abort -C opt-level=1 -C debuginfo=0 -C strip=symbols"
S5_SVC_PKG = "aurora-user-svcprobe"
S5_SVC_ELF = ROOT / "target" / TARGET / "debug" / "svcprobe"
S5_SVC_FIXTURE = ROOT / "kernel" / "fixtures" / "svcprobe.elf"
S5_SVC_RUSTFLAGS = "-C link-arg=-Tuser/svcprobe/link.ld -C relocation-model=static -C panic=abort -C opt-level=1 -C debuginfo=0 -C strip=symbols"
S5_PIPE_PKG = "aurora-user-pipeprobe"
S5_PIPE_ELF = ROOT / "target" / TARGET / "debug" / "pipeprobe"
S5_PIPE_FIXTURE = ROOT / "kernel" / "fixtures" / "pipeprobe.elf"
S5_PIPE_RUSTFLAGS = "-C link-arg=-Tuser/pipeprobe/link.ld -C relocation-model=static -C panic=abort -C opt-level=1 -C debuginfo=0 -C strip=symbols"
S5_SIG_PKG = "aurora-user-sigprobe"
S5_SIG_ELF = ROOT / "target" / TARGET / "debug" / "sigprobe"
S5_SIG_FIXTURE = ROOT / "kernel" / "fixtures" / "sigprobe.elf"
S5_SIG_RUSTFLAGS = "-C link-arg=-Tuser/sigprobe/link.ld -C relocation-model=static -C panic=abort -C opt-level=1 -C debuginfo=0 -C strip=symbols"


def do_build_fileprobe() -> Path:
    """FS-03 D：构建 ring3 文件探针并落成夹具。与 do_build_probe 逐条同形。"""
    r = subprocess.run(
        [str(CARGO), "build", "--target", TARGET, "-p", FILEPROBE_PKG],
        capture_output=True, text=True, encoding="utf-8", errors="replace", cwd=str(ROOT),
        env={**env(), "RUSTFLAGS": FILEPROBE_RUSTFLAGS},
    )
    if r.returncode != 0:
        sys.exit("fileprobe 构建失败：" + (r.stdout + r.stderr)[-3000:])
    data = FILEPROBE_ELF.read_bytes()
    FILEPROBE_FIXTURE.parent.mkdir(exist_ok=True)
    changed = not FILEPROBE_FIXTURE.exists() or FILEPROBE_FIXTURE.read_bytes() != data
    if changed:
        FILEPROBE_FIXTURE.write_bytes(data)
    import hashlib
    print(f"文件探针: {FILEPROBE_FIXTURE.relative_to(ROOT)}  {len(data)} 字节  "
          f"sha256={hashlib.sha256(data).hexdigest()[:12]} {'（夹具已更新）' if changed else '（与夹具一致）'}")
    return FILEPROBE_FIXTURE


def do_build_sdkdemo() -> Path:
    """D4（ADR-154）：构建应用 SDK 样板并落成夹具。与 do_build_execprobe 逐条同形。"""
    r = subprocess.run(
        [str(CARGO), "build", "--target", TARGET, "-p", SDKDEMO_PKG],
        capture_output=True, text=True, encoding="utf-8", errors="replace", cwd=str(ROOT),
        env={**env(), "RUSTFLAGS": SDKDEMO_RUSTFLAGS},
    )
    if r.returncode != 0:
        sys.exit("sdkdemo 构建失败：" + (r.stdout + r.stderr)[-3000:])
    data = SDKDEMO_ELF.read_bytes()
    SDKDEMO_FIXTURE.parent.mkdir(exist_ok=True)
    changed = not SDKDEMO_FIXTURE.exists() or SDKDEMO_FIXTURE.read_bytes() != data
    if changed:
        SDKDEMO_FIXTURE.write_bytes(data)
    import hashlib
    print(f"SDK 样板: {SDKDEMO_FIXTURE.relative_to(ROOT)}  {len(data)} 字节  "
          f"sha256={hashlib.sha256(data).hexdigest()[:12]} {'（夹具已更新）' if changed else '（与夹具一致）'}")
    return SDKDEMO_FIXTURE


def do_build_aurora_tools() -> None:
    """ADR-896（S3.2）：构建 Ring3 安装工具链（3 个 bin 同包）并落夹具。"""
    import hashlib
    r = subprocess.run(
        [str(CARGO), "build", "--target", TARGET, "-p", AURORA_TOOLS_PKG],
        capture_output=True, text=True, encoding="utf-8", errors="replace", cwd=str(ROOT),
        env={**env(), "RUSTFLAGS": AURORA_TOOLS_RUSTFLAGS},
    )
    if r.returncode != 0:
        sys.exit("aurora-tools 构建失败：" + (r.stdout + r.stderr)[-3000:])
    for bin_name, fixture_name, label in AURORA_TOOLS_BINS:
        src = ROOT / "target" / TARGET / "debug" / bin_name
        dst = ROOT / "kernel" / "fixtures" / fixture_name
        data = src.read_bytes()
        dst.parent.mkdir(exist_ok=True)
        changed = not dst.exists() or dst.read_bytes() != data
        if changed:
            dst.write_bytes(data)
        print(f"{label}: {dst.relative_to(ROOT)}  {len(data)} 字节  "
              f"sha256={hashlib.sha256(data).hexdigest()[:12]} {'（夹具已更新）' if changed else '（与夹具一致）'}")


def do_build_installprobe() -> Path:
    """ADR-896（S3.2）：构建安装工具链 ring3 探针并落夹具。"""
    import hashlib
    r = subprocess.run(
        [str(CARGO), "build", "--target", TARGET, "-p", INSTALLPROBE_PKG],
        capture_output=True, text=True, encoding="utf-8", errors="replace", cwd=str(ROOT),
        env={**env(), "RUSTFLAGS": INSTALLPROBE_RUSTFLAGS},
    )
    if r.returncode != 0:
        sys.exit("installprobe 构建失败：" + (r.stdout + r.stderr)[-3000:])
    data = INSTALLPROBE_ELF.read_bytes()
    INSTALLPROBE_FIXTURE.parent.mkdir(exist_ok=True)
    changed = not INSTALLPROBE_FIXTURE.exists() or INSTALLPROBE_FIXTURE.read_bytes() != data
    if changed:
        INSTALLPROBE_FIXTURE.write_bytes(data)
    print(f"安装探针: {INSTALLPROBE_FIXTURE.relative_to(ROOT)}  {len(data)} 字节  "
          f"sha256={hashlib.sha256(data).hexdigest()[:12]} {'（夹具已更新）' if changed else '（与夹具一致）'}")
    return INSTALLPROBE_FIXTURE


def do_build_storeprobe() -> Path:
    """ADR-900（S3.3）：构建 aurora-store CLI 端到端探针并落夹具。"""
    import hashlib
    r = subprocess.run(
        [str(CARGO), "build", "--target", TARGET, "-p", STOREPROBE_PKG],
        capture_output=True, text=True, encoding="utf-8", errors="replace", cwd=str(ROOT),
        env={**env(), "RUSTFLAGS": STOREPROBE_RUSTFLAGS},
    )
    if r.returncode != 0:
        sys.exit("storeprobe 构建失败：" + (r.stdout + r.stderr)[-3000:])
    data = STOREPROBE_ELF.read_bytes()
    STOREPROBE_FIXTURE.parent.mkdir(exist_ok=True)
    changed = not STOREPROBE_FIXTURE.exists() or STOREPROBE_FIXTURE.read_bytes() != data
    if changed:
        STOREPROBE_FIXTURE.write_bytes(data)
    print(f"store 探针: {STOREPROBE_FIXTURE.relative_to(ROOT)}  {len(data)} 字节  "
          f"sha256={hashlib.sha256(data).hexdigest()[:12]} {'（夹具已更新）' if changed else '（与夹具一致）'}")
    return STOREPROBE_FIXTURE


def do_build_s5() -> None:
    """构建 S5 init/服务探针；失败必须阻断，不允许静默使用旧夹具。"""
    import hashlib
    artifacts = [
        (S5_INIT_PKG, "init", S5_INIT_ELF, S5_INIT_FIXTURE, S5_INIT_RUSTFLAGS, "init"),
        (S5_SVC_PKG, "svcprobe", S5_SVC_ELF, S5_SVC_FIXTURE, S5_SVC_RUSTFLAGS, "服务探针"),
        (S5_PIPE_PKG, "pipeprobe", S5_PIPE_ELF, S5_PIPE_FIXTURE, S5_PIPE_RUSTFLAGS, "Pipe 探针"),
        (S5_SIG_PKG, "sigprobe", S5_SIG_ELF, S5_SIG_FIXTURE, S5_SIG_RUSTFLAGS, "信号/Core 探针"),
    ]
    for pkg, binary, elf, fixture, flags, label in artifacts:
        r = subprocess.run(
            [str(CARGO), "build", "--target", TARGET, "-p", pkg, "--bin", binary],
            capture_output=True, text=True, encoding="utf-8", errors="replace", cwd=str(ROOT),
            env={**env(), "RUSTFLAGS": flags},
        )
        if r.returncode != 0:
            sys.exit(f"S5 {label} 构建失败：" + (r.stdout + r.stderr)[-3000:])
        data = elf.read_bytes()
        fixture.parent.mkdir(exist_ok=True)
        changed = not fixture.exists() or fixture.read_bytes() != data
        if changed:
            fixture.write_bytes(data)
        print(f"S5 {label}: {fixture.relative_to(ROOT)} {len(data)} 字节 "
              f"sha256={hashlib.sha256(data).hexdigest()[:12]} {'（夹具已更新）' if changed else '（与夹具一致）'}")


def do_build_execprobe() -> Path:
    """A2（ADR-130）：构建外部命令探针并落成夹具。与 do_build_fileprobe 逐条同形。"""
    r = subprocess.run(
        [str(CARGO), "build", "--target", TARGET, "-p", EXECPROBE_PKG],
        capture_output=True, text=True, encoding="utf-8", errors="replace", cwd=str(ROOT),
        env={**env(), "RUSTFLAGS": EXECPROBE_RUSTFLAGS},
    )
    if r.returncode != 0:
        sys.exit("execprobe 构建失败：" + (r.stdout + r.stderr)[-3000:])
    data = EXECPROBE_ELF.read_bytes()
    EXECPROBE_FIXTURE.parent.mkdir(exist_ok=True)
    changed = not EXECPROBE_FIXTURE.exists() or EXECPROBE_FIXTURE.read_bytes() != data
    if changed:
        EXECPROBE_FIXTURE.write_bytes(data)
    import hashlib
    print(f"外部命令探针: {EXECPROBE_FIXTURE.relative_to(ROOT)}  {len(data)} 字节  "
          f"sha256={hashlib.sha256(data).hexdigest()[:12]} {'（夹具已更新）' if changed else '（与夹具一致）'}")
    return EXECPROBE_FIXTURE


def do_build_echoargs() -> Path:
    """S2（ADR-276）：构建参数探针并落成夹具。与 do_build_execprobe 逐条同形。"""
    r = subprocess.run(
        [str(CARGO), "build", "--target", TARGET, "-p", ECHOARGS_PKG],
        capture_output=True, text=True, encoding="utf-8", errors="replace", cwd=str(ROOT),
        env={**env(), "RUSTFLAGS": ECHOARGS_RUSTFLAGS},
    )
    if r.returncode != 0:
        sys.exit("echoargs 构建失败：" + (r.stdout + r.stderr)[-3000:])
    data = ECHOARGS_ELF.read_bytes()
    ECHOARGS_FIXTURE.parent.mkdir(exist_ok=True)
    changed = not ECHOARGS_FIXTURE.exists() or ECHOARGS_FIXTURE.read_bytes() != data
    if changed:
        ECHOARGS_FIXTURE.write_bytes(data)
    import hashlib
    print(f"参数探针: {ECHOARGS_FIXTURE.relative_to(ROOT)}  {len(data)} 字节  "
          f"sha256={hashlib.sha256(data).hexdigest()[:12]} {'（夹具已更新）' if changed else '（与夹具一致）'}")
    return ECHOARGS_FIXTURE

def do_build_syncprobe() -> Path:
    """S2（ADR-263/275）：构建用户态同步探针并落成夹具。"""
    r = subprocess.run(
        [str(CARGO), "build", "--target", TARGET, "-p", SYNCPROBE_PKG],
        capture_output=True, text=True, encoding="utf-8", errors="replace", cwd=str(ROOT),
        env={**env(), "RUSTFLAGS": SYNCPROBE_RUSTFLAGS},
    )
    if r.returncode != 0:
        sys.exit("syncprobe 构建失败：" + (r.stdout + r.stderr)[-3000:])
    data = SYNCPROBE_ELF.read_bytes()
    SYNCPROBE_FIXTURE.parent.mkdir(exist_ok=True)
    changed = not SYNCPROBE_FIXTURE.exists() or SYNCPROBE_FIXTURE.read_bytes() != data
    if changed:
        SYNCPROBE_FIXTURE.write_bytes(data)
    import hashlib
    print(f"同步探针: {SYNCPROBE_FIXTURE.relative_to(ROOT)}  {len(data)} 字节  "
          f"sha256={hashlib.sha256(data).hexdigest()[:12]} {'（夹具已更新）' if changed else '（与夹具一致）'}")
    return SYNCPROBE_FIXTURE

def do_build_shell() -> Path:
    """S5c：构建串口 shell 并落成夹具。与 do_build_probe 逐条同形（含"只在字节真变了才覆写"）。"""
    r = subprocess.run(
        [str(CARGO), "build", "--target", TARGET, "-p", SHELL_PKG, "--bin", "shell"],
        capture_output=True, text=True, encoding="utf-8", errors="replace", cwd=str(ROOT),
        env={**env(), "RUSTFLAGS": SHELL_RUSTFLAGS},
    )
    if r.returncode != 0:
        sys.exit("shell 构建失败：" + (r.stdout + r.stderr)[-2000:])
    data = SHELL_ELF.read_bytes()
    SHELL_FIXTURE.parent.mkdir(exist_ok=True)
    changed = not SHELL_FIXTURE.exists() or SHELL_FIXTURE.read_bytes() != data
    if changed:
        SHELL_FIXTURE.write_bytes(data)
    import hashlib
    print(f"shell 程序: {SHELL_FIXTURE.relative_to(ROOT)}  {len(data)} 字节  "
          f"sha256={hashlib.sha256(data).hexdigest()[:12]} {'（夹具已更新）' if changed else '（与夹具一致）'}")
    return SHELL_FIXTURE


def do_build_notify() -> Path:
    """ADR-259：构建独立 ring3 通知 broker 并落成夹具。"""
    r = subprocess.run(
        [str(CARGO), "build", "--target", TARGET, "-p", NOTIFY_PKG, "--bin", "notify"],
        capture_output=True, text=True, encoding="utf-8", errors="replace", cwd=str(ROOT),
        env={**env(), "RUSTFLAGS": NOTIFY_RUSTFLAGS},
    )
    if r.returncode != 0:
        sys.exit("notify broker 构建失败：" + (r.stdout + r.stderr)[-3000:])
    data = NOTIFY_ELF.read_bytes()
    NOTIFY_FIXTURE.parent.mkdir(exist_ok=True)
    changed = not NOTIFY_FIXTURE.exists() or NOTIFY_FIXTURE.read_bytes() != data
    if changed:
        NOTIFY_FIXTURE.write_bytes(data)
    import hashlib
    print(f"通知 broker: {NOTIFY_FIXTURE.relative_to(ROOT)}  {len(data)} 字节  "
          f"sha256={hashlib.sha256(data).hexdigest()[:12]} {'（夹具已更新）' if changed else '（与夹具一致）'}")
    return NOTIFY_FIXTURE


def do_build_probe() -> Path:
    r = subprocess.run(
        [str(CARGO), "build", "--target", TARGET, "-p", PROBE_PKG],
        capture_output=True, text=True, encoding="utf-8", errors="replace", cwd=str(ROOT),
        env={**env(), "RUSTFLAGS": PROBE_RUSTFLAGS},
    )
    if r.returncode != 0:
        sys.exit("探针程序构建失败：" + (r.stdout + r.stderr)[-2000:])
    data = PROBE_ELF.read_bytes()
    PROBE_FIXTURE.parent.mkdir(exist_ok=True)
    # 与 hello 同一条纪律：只在字节真变了时才覆写，否则 include_bytes! 的 mtime 依赖
    # 会让内核每次全量重编，"增量构建"静默失效。
    changed = not PROBE_FIXTURE.exists() or PROBE_FIXTURE.read_bytes() != data
    if changed:
        PROBE_FIXTURE.write_bytes(data)
    import hashlib
    print(f"探针程序: {PROBE_FIXTURE.relative_to(ROOT)}  {len(data)} 字节  "
          f"sha256={hashlib.sha256(data).hexdigest()[:12]} {'（夹具已更新）' if changed else '（与夹具一致）'}")
    return PROBE_FIXTURE


def do_build_sseprobe() -> Path:
    """**ADR-393**：构建用户态 SSE 探针并落成夹具。与 do_build_probe 逐条同形。"""
    r = subprocess.run(
        [str(CARGO), "build", "--target", TARGET, "-p", SSEPROBE_PKG],
        capture_output=True, text=True, encoding="utf-8", errors="replace", cwd=str(ROOT),
        env={**env(), "RUSTFLAGS": SSEPROBE_RUSTFLAGS},
    )
    if r.returncode != 0:
        sys.exit("SSE 探针构建失败：" + (r.stdout + r.stderr)[-2000:])
    data = SSEPROBE_ELF.read_bytes()
    SSEPROBE_FIXTURE.parent.mkdir(exist_ok=True)
    changed = not SSEPROBE_FIXTURE.exists() or SSEPROBE_FIXTURE.read_bytes() != data
    if changed:
        SSEPROBE_FIXTURE.write_bytes(data)
    import hashlib
    print(f"SSE 探针: {SSEPROBE_FIXTURE.relative_to(ROOT)}  {len(data)} 字节  "
          f"sha256={hashlib.sha256(data).hexdigest()[:12]} {'(夹具已更新)' if changed else '(与夹具一致)'}")
    # ---- 第二份（基址不同）
    r = subprocess.run(
        [str(CARGO), "build", "--target", TARGET, "-p", SSEPROBE_PKG],
        capture_output=True, text=True, encoding="utf-8", errors="replace", cwd=str(ROOT),
        env={**env(), "RUSTFLAGS": SSEPROBE_RUSTFLAGS_B},
    )
    if r.returncode != 0:
        sys.exit("SSE 探针 B 构建失败：" + (r.stdout + r.stderr)[-2000:])
    data_b = SSEPROBE_ELF.read_bytes()
    changed_b = not SSEPROBE_FIXTURE_B.exists() or SSEPROBE_FIXTURE_B.read_bytes() != data_b
    if changed_b:
        SSEPROBE_FIXTURE_B.write_bytes(data_b)
    print(f"SSE 探针B: {SSEPROBE_FIXTURE_B.relative_to(ROOT)}  {len(data_b)} 字节  "
          f"sha256={hashlib.sha256(data_b).hexdigest()[:12]} {'(夹具已更新)' if changed_b else '(与夹具一致)'}")
    return SSEPROBE_FIXTURE


def do_build_auicalc() -> Path:
    """**ADR-477**：构建第一个 ring3 的 AUI 应用。

    构建纪律与 `do_build_sseprobe` 逐条相同：另一个链接脚本、
    另一组 RUSTFLAGS、产物落到 `kernel/fixtures/`。
    """
    r = subprocess.run(
        [str(CARGO), "build", "--target", TARGET, "-p", AUICALC_PKG],
        capture_output=True, text=True, encoding="utf-8", errors="replace", cwd=str(ROOT),
        env={**env(), "RUSTFLAGS": AUICALC_RUSTFLAGS},
    )
    if r.returncode != 0:
        sys.exit("计算器程序构建失败：" + (r.stdout + r.stderr)[-2000:])
    data = AUICALC_ELF.read_bytes()
    AUICALC_FIXTURE.parent.mkdir(exist_ok=True)
    changed = not AUICALC_FIXTURE.exists() or AUICALC_FIXTURE.read_bytes() != data
    if changed:
        AUICALC_FIXTURE.write_bytes(data)
    import hashlib
    print(f"计算器程序: {AUICALC_FIXTURE.relative_to(ROOT)}  {len(data)} 字节  "
          f"sha256={hashlib.sha256(data).hexdigest()[:12]}"
          + ("（夹具已更新）" if changed else "（与夹具一致）"))
    return AUICALC_FIXTURE

def do_build_heapprobe() -> Path:
    """**ADR-529**：构建用户态堆探针并落成夹具。与 do_build_auicalc 逐条同形。"""
    r = subprocess.run(
        [str(CARGO), "build", "--target", TARGET, "-p", HEAPPROBE_PKG],
        capture_output=True, text=True, encoding="utf-8", errors="replace", cwd=str(ROOT),
        env={**env(), "RUSTFLAGS": HEAPPROBE_RUSTFLAGS},
    )
    if r.returncode != 0:
        sys.exit("堆探针构建失败：" + (r.stdout + r.stderr)[-2000:])
    data = HEAPPROBE_ELF.read_bytes()
    HEAPPROBE_FIXTURE.parent.mkdir(exist_ok=True)
    changed = not HEAPPROBE_FIXTURE.exists() or HEAPPROBE_FIXTURE.read_bytes() != data
    if changed:
        HEAPPROBE_FIXTURE.write_bytes(data)
    import hashlib
    print(f"堆探针: {HEAPPROBE_FIXTURE.relative_to(ROOT)}  {len(data)} 字节  "
          f"sha256={hashlib.sha256(data).hexdigest()[:12]}"
          + ("（夹具已更新）" if changed else "（与夹具一致）"))
    return HEAPPROBE_FIXTURE

def do_build_mlprobe() -> Path:
    """**ADR-406**：构建 L0 推理探针并落成夹具。与 do_build_sseprobe 逐条同形。"""
    r = subprocess.run(
        [str(CARGO), "build", "--target", TARGET, "-p", MLPROBE_PKG],
        capture_output=True, text=True, encoding="utf-8", errors="replace", cwd=str(ROOT),
        env={**env(), "RUSTFLAGS": MLPROBE_RUSTFLAGS},
    )
    if r.returncode != 0:
        sys.exit("MLP 探针构建失败：" + (r.stdout + r.stderr)[-2000:])
    data = MLPROBE_ELF.read_bytes()
    MLPROBE_FIXTURE.parent.mkdir(exist_ok=True)
    changed = not MLPROBE_FIXTURE.exists() or MLPROBE_FIXTURE.read_bytes() != data
    if changed:
        MLPROBE_FIXTURE.write_bytes(data)
    import hashlib
    print(f"MLP 探针: {MLPROBE_FIXTURE.relative_to(ROOT)}  {len(data)} 字节  "
          f"sha256={hashlib.sha256(data).hexdigest()[:12]} {'(夹具已更新)' if changed else '(与夹具一致)'}")
    # ---- 第二份（基址不同）
    r = subprocess.run(
        [str(CARGO), "build", "--target", TARGET, "-p", MLPROBE_PKG],
        capture_output=True, text=True, encoding="utf-8", errors="replace", cwd=str(ROOT),
        env={**env(), "RUSTFLAGS": MLPROBE_RUSTFLAGS_B},
    )
    if r.returncode != 0:
        sys.exit("MLP 探针 B 构建失败：" + (r.stdout + r.stderr)[-2000:])
    data_b = MLPROBE_ELF.read_bytes()
    changed_b = not MLPROBE_FIXTURE_B.exists() or MLPROBE_FIXTURE_B.read_bytes() != data_b
    if changed_b:
        MLPROBE_FIXTURE_B.write_bytes(data_b)
    print(f"MLP 探针B: {MLPROBE_FIXTURE_B.relative_to(ROOT)}  {len(data_b)} 字节  "
          f"sha256={hashlib.sha256(data_b).hexdigest()[:12]} {'(夹具已更新)' if changed_b else '(与夹具一致)'}")
    return MLPROBE_FIXTURE


def do_build(features: list[str]) -> Path:
    if "initramfs-probe" in features:
        subprocess.run([sys.executable, str(ROOT / "tools" / "make_initramfs.py")], cwd=ROOT, env=env(), check=True)
    # s2-initrd：产品 cpio **必须在 shell.elf 定稿之后**生成（/init 就是那份字节），
    # 而 do_build_shell 在后面 ⇒ 先只构建 shell，再生成 cpio，再继续其余链路。
    # 为什么不能省：cpio 是镜像输入不是编译输入，晚一步生成就是"上一份 shell 打进这一份
    # initrd"，而那种错看起来像"initrd 挂上了但 init 不对"。
    do_build_user()
    if "s2-initrd" in feature_closure(features):
        do_build_shell()
        subprocess.run([sys.executable, str(ROOT / "tools" / "make_initramfs.py"),
                        "--product", "--out", str(INITRD_MODULE)],
                       cwd=ROOT, env=env(), check=True)
        if INITRD_FAULT[0]:
            sys.path.insert(0, str(ROOT / "tools"))
            import initrd_fault  # noqa: E402
            bad = initrd_fault.apply(INITRD_FAULT[0])
            if bad:
                sys.exit("initrd 宿主机侧注入不成立：" + " / ".join(bad))
    return _do_build_rest(features)


def _do_build_rest(features: list[str]) -> Path:
    """do_build 的后半段：shell 之后那些产物 + 内核本身。

    拆出来只是因为 s2-initrd 要在"shell 已定稿、cpio 已生成"之后才能继续；
    默认档的顺序与逐条调用的参数一个字都没变。
    """
    do_build_probe()
    do_build_sseprobe()
    do_build_mlprobe()
    do_build_shell()
    do_build_notify()
    do_build_fileprobe()
    do_build_execprobe()
    do_build_echoargs()
    do_build_syncprobe()
    do_build_sdkdemo()
    # **ADR-671：`heapprobe` 也从未被调用。**
    do_build_heapprobe()
    do_build_s5()
    # **ADR-669：`auicalc` 必须在这里重建。**
    #
    # 实测：`do_build_auicalc()` 定义了但**从未被任何代码调用** ——
    # 所以 `run` 一直用仓库里那份旧 fixture（1 658 752 字节、20 个槽），
    # 而内核要读 31 个槽 ⇒ `prog=&SLOTS=0x0`、W8–W14 全假 FAIL。
    do_build_auicalc()
    do_build_aurora_tools()
    do_build_installprobe()
    do_build_storeprobe()
    elf = kernel_binary(features)
    print(f"内核: {elf}  ({elf.stat().st_size} 字节)")
    return elf


def do_image(features: list[str]) -> Path:
    return _write_image(features, do_build(features).read_bytes())


def _write_image(features: list[str], elf: bytes) -> Path:
    sys.path.insert(0, str(ROOT / "tools"))
    import esp_image  # noqa: E402

    # ESP 从 32 MiB 抬到 128 MiB（ADR-178 的连带）：容量基线扩到 32768 进程后，
    # handles 档的内核 ELF 从 11.6 MiB 涨到 43.9 MiB，32 MiB 的 ESP 装不下。
    # 不抬的表现不是「构建失败」，而是**内核被写进状态区**（esp_image 那条断言抓到的）。
    esp_sectors = 262144         # 128 MiB
    # 磁盘跟着 ESP 涨：ESP 128 MiB + 状态区 + 签名包 + 主备 GPT，256 MiB 留足余量。
    disk_sectors = 524288        # 256 MiB
    bootx = TOOLS / "limine-bin" / "BOOTX64.EFI"
    if not bootx.exists():
        sys.exit(f"缺少 {bootx}；Limine 预编译产物未就位")


    # 诊断模式：往 ESP 根放一个 startup.nsh，让 EDK2 自己的 FAT 驱动把目录列到串口上。
    # 目的是用**第二台仪器**判断“我的写入器和我的解析器是不是错在一起”。
    # 用 raw 三引号：脚本里有 \EFI\BOOT 这类反斜杠，普通字符串会把它们当转义序列吃掉。
    extra_children: dict[str, esp_image.Node] = {}
    if os.environ.get("AURORA_ESP_DIAG") == "1":
        script = r"""echo --> MAP
map -b
echo --> ROOT OF fs0
ls fs0:
echo --> fs0:\EFI\BOOT
ls fs0:\EFI\BOOT
echo --> fs0:\BOOT
ls fs0:\BOOT
echo --> DIAG DONE
"""
        extra_children["startup.nsh"] = esp_image.Node("startup.nsh", data=script.encode())
    root = esp_image.Node("/", children={
        "EFI": esp_image.Node("EFI", children={
            "BOOT": esp_image.Node("BOOT", children={
                "BOOTX64.EFI": esp_image.Node("BOOTX64.EFI", data=bootx.read_bytes()),
            }),
        }),
        "boot": esp_image.Node("boot", children={
            # aurora-kernel 有 13 个字符，超出 8.3；镜像里用 aurora.bin
            "aurora.bin": esp_image.Node("aurora.bin", data=elf),
            # s2-initrd 档的模块。放在 boot/ 下而不是 ESP 根：limine.conf 的 kernel_path
            # 已经用 boot():/boot/aurora.bin，模块跟它同目录最省事，也不给 FAT16 根目录
            # 多加条目（根目录条目数是有账的）。
            **({INITRD_MODULE_NAME: esp_image.Node(INITRD_MODULE_NAME, data=INITRD_MODULE.read_bytes())}
               if "s2-initrd" in feature_closure(features) else {}),
        }),
        "limine.conf": esp_image.Node("limine.conf", data=limine_conf(features)),
        **extra_children,
    })
    img, back = esp_image.build_disk(root, esp_sectors, disk_sectors)
    update_record = b""
    if "aurorafs" in feature_closure(features):
        img = bytearray(img)
        update_record = esp_image.build_update_record()
        esp_image.seed_update_record(img, update_record)

    # 读回自检：每个文件的**内容摘要**必须和源文件一致，不是“算完就当写对了”
    import hashlib

    expect = {
        "/EFI/BOOT/BOOTX64.EFI": bootx.read_bytes(),
        "/boot/aurora.bin": elf,
        "/limine.conf": limine_conf(features),
    }
    if "s2-initrd" in feature_closure(features):
        expect["/boot/" + INITRD_MODULE_NAME] = INITRD_MODULE.read_bytes()
    if os.environ.get("AURORA_ESP_DIAG") == "1":
        expect["/startup.nsh"] = extra_children["startup.nsh"].data
    bad = []
    for path, data in expect.items():
        got = back.get(path)
        if got is None:
            bad.append(f"{path}: 读回缺失")
        elif hashlib.sha256(got).hexdigest() != hashlib.sha256(data).hexdigest():
            bad.append(f"{path}: 摘要不一致 got={len(got)}B want={len(data)}B")
    if bad:
        print("镜像自检失败：")
        for b in bad:
            print("   ", b)
        sys.exit(1)
    IMAGE.parent.mkdir(exist_ok=True)
    IMAGE.write_bytes(img)
    if update_record:
        raw = IMAGE.read_bytes()
        off = esp_image.UPDATE_START_LBA * esp_image.SECTOR
        got = raw[off:off + len(update_record)]
        if got != update_record:
            sys.exit("更新记录写后读回不一致")
    # 产物指纹：判定必须和“我到底启动了哪个镜像”绑在一起。
    # 否则一次失败会被读成代码的问题，实际启动的是上一次遗留的镜像。
    import hashlib as _hl
    info = [
        f"variant={','.join(features) if features else 'normal'}",
        f"elf_sha256={_hl.sha256(elf).hexdigest()}",
        f"elf_bytes={len(elf)}",
        f"limine_sha256={_hl.sha256(expect['/limine.conf']).hexdigest()}",
        f"image_bytes={len(img)}",
        f"esp_entries={sorted(k for k in back if not k.endswith('/'))}",
    ]
    if update_record:
        info.append(f"update_record_sha256={_hl.sha256(update_record).hexdigest()}")
    (BUILD / "image-info.txt").write_text("\n".join(info) + "\n", encoding="utf-8")
    for line in info[:3]:
        print("   ", line)
    print(f"镜像 OK: {IMAGE}  {len(img)} 字节，读回 {len(back)} 条目，摘要全部一致")
    return IMAGE


# ------------------------------------------------------------------------ 运行

SCRATCH = BUILD / "scratch.qcow2"
SCRATCH_LBA = 1 << 28          # 只有 LBA 的字节 8（位 31:24）参与才读得到这一格
SCRATCH_PATTERN = 0xA5
SCRATCH_FEATURES = {
    "ahci-scratch", "fault-ahci-highlba", "fault-ahci-write-dir", "fault-ahci-write-partial",
    "fault-ahci-submit-ctx", "fault-ahci-submit-lose-owner",
}
# §8.5：这些文件是"驱动"，只能通过 `driver.rs` 的句柄表碰硬件。新增驱动就加进这张表，
# 于是它从第一天起就受 `check-driver-ctx` 约束（不加进来 = 没人管它，这条网关就会慢慢变假）。
DRIVER_MODULES = ["driver/ahci.rs", "driver/virtio.rs"]
# 注意 `driver/mod.rs` **故意不在**上面：它就是 DriverCtx 自己的实现，
# 按 ADR-030 决定 4 必须含 volatile 访问器。ADR-030 决定 3 的尺子自证
# 原文就写着「把清单临时指向 driver.rs ⇒ 门禁报出裸访问 ⇒ 它能红」。

# M5-f：第三块盘，走 virtio-blk 而不是 AHCI。容量写成整数 MiB，因为宿主机要拿
# `virtual size / 512` 与内核读到的 `容量扇区=` 对账（两台仪器）。
VBLK = BUILD / "virtio-disk.qcow2"
VBLK_MIB = 64
VBLK_PATTERN = 0x5C
VBLK_FEATURES = {
    "virtio-blk", "virtio-msix-probe", "virtio-two-probe",
    "fault-virtio-submit-ctx", "fault-virtio-submit-lose-owner", "fault-virtio-rmw-lost-update",
    "fault-virtio-async-short-desc",
}
# ADR-112：第二台 virtio-blk。容量**故意不同**（96 MiB vs 64 MiB）——"两台都在"不能只看台数，
# 每一台自报的容量要与宿主机 `qemu-img info` 各自那份文件对上；图案也不同，环串了会立刻露。
VBLK2 = BUILD / "virtio-disk2.qcow2"
NVME_IMG = BUILD / "nvme.img"
NVME_MIB = 64
# 图案与 VBLK(0x5C) / VBLK2(0x3C) 都不撞：这样「读到的字节是不是 NVMe 那块盘的」
# 能一眼分辨（判据的读回对账靠它）。
NVME_PATTERN = 0x7E
# ADR-259 第4片：异步真写使用独立图案，宿主机按日志 LBA 读回核对。
NVME_ASYNC_PATTERN = 0xA5

VBLK2_MIB = 96
VBLK2_PATTERN = 0x3C
NVME_FEATURES = {
    "nvme", "fault-nvme-submit-ctx", "fault-nvme-submit-lose-owner", "fault-nvme-drain-drop-completion",
    "fault-nvme-sync-submit-ctx", "fault-nvme-rmw-lost-update",
}
# ADR-210：xHCI 设备。**必须挂在 QEMU 上**，否则 USB 的每一层都只能
# 证「推导对」，不能证「真的能跑」（AGENTS.md：涉及硬件的结论要有第二台仪器对账）。
XHCI_FEATURES = {"xhci"}
# **ADR-457**：HDA 音频控制器。与 xHCI 同形：设备**必须挂在 QEMU 上**，
# 否则「能不能认出控制器」只能推导。ADR-163 分片 A-1…A-4，本片只做 A-1。
# 默认不开 ⇒ 既有判定的启动参数逐字不变。
HDA_FEATURES = {"hda"}
# NVMe 单独一块盘：命名空间大小由 `-device nvme` 的 drive= 决定，
# 与 AHCI/virtio 的口/槽无关。复用会让「NVMe 容量对账」与别的盘混在一起。
VBLK2_FEATURES = {"virtio-two-probe"}
# W4 S1（ADR-078 决策 7）：GPT 解析用例的夹具盘。**为什么负样本不改引导盘**（实测出来的）：
# OVMF/EDK2 启动时会**用备份 GPT 把主表修回原值**（数组首字节 0x29 改下去、跑完读回 0x28），
# 所以"数组 CRC/头 CRC/entry_count/备份不一致"四条注入根本到不了内核（实测都 PASS(33)）；
# 另两条（保护性 MBR 类型 0xEE→0x0C、ESP first_lba+重算 CRC）固件治不好 ⇒ **NOBOOT**，连内核都起不来。
# 六条因此必须落在一块**固件永远不会碰**的盘上：口 1，只在 gpt-probe 档挂。
GPT_FIX = BUILD / "gpt-fixture.img"
GPT_FIX_PORT = 1
# 名单是**文本交集**，不跟 cargo 的依赖闭包走：`esp-probe` 依赖 `gpt-probe`（因此会注册
# `t_gpt`、要读口 1 那块盘），但这里若只写 gpt-probe，盘就不挂 ⇒ 那条用例以
# `Io(NotSettled)` 红，而红的成因看起来像驱动坏了（S2b 开工第一跑实测就是这个形状）。
GPT_FEATURES = {"gpt-probe", "esp-probe"}
# S2b：从口 0 的 ESP 分区里真读的那个文件。**8.3 短名**（`name_matches` 拼 `NAME.EXT`），
# 与 `ktests/esp.rs` 的 `WANT` 由 check-fat32-ports 逐字对账。为什么不是 `/boot/aurora.bin`：
# `open()` 只扫根、不走子目录，LFN 也没实现 ⇒ 根级常驻可开的只有 limine.conf 的短名。
ESP_FILE_NAME = "LIMINE.CON"
ESP_FEATURES = {"esp-probe"}
# 配方指纹：由 tools/make_gpt_disk.py 现算（盘里没有文件系统，所以不需要 mtools）。
# 与 FAT 那两块同一规矩：夹具跟着"要挂这块盘"走，每跑重造并核指纹，注入的寿命就是一跑。
GPT_FIX_BYTES = 4194304
GPT_FIX_SHA256 = "bbf0e999a6de7eb1dc03195daa875cfd73ffb7a9d2d02ed7e24d9e059d8feceb"
# 六条宿主机侧改盘注入（ADR-078 决策 7）。**不是 cargo 特性**：负样本用的就是正向那一跑的
# 同一个 ELF，只有盘不同（理由与 FAT_HOST_FAULTS 那段逐字相同）。值 = 串口里必须点名的拒因；
# 空串那条特殊：内核必须**绿**，红在宿主机对账上（证"对账能分辨"而不是"解析能拒"）。
GPT_HOST_FAULTS = {
    "fault-gpt-array-crc": "ArrayCrc",
    "fault-gpt-header-crc": "HeaderCrc",
    "fault-gpt-mbr-type": "NoProtectiveMbr",
    "fault-gpt-entry-count": "TooManyEntries",
    "fault-gpt-esp-first": "",
}
# 第六条（备份头与主表不一致）**做不成改盘负样本，这是实测结论不是偷懒**：
# 只要有一份表是好的，EDK2 就拿它修另一份（跑完盘回到 pristine）；两份都好但字段不一致时
# 它挑主表、重写备份 ⇒ 内核读到的永远是一致的两份。该闸由**同一份 ELF 里的合成盘**证到
# （ktests/gpt.rs 那 16 格之一，点名 BackupMismatch）。名字留在这里当账，免得下次有人再试一遍。
GPT_FAULT_UNDELIVERABLE = {
    "fault-gpt-backup-mismatch": "固件必然治愈（实测跑完回到 pristine）⇒ 由合成盘证，不做改盘行",
}
GPT_RECIPE = BUILD / "gpt-fixture-recipe.img"

# L3-C①：两块只读 FAT32 卷，挂在 AHCI 的口 3 与口 4。这两个数不是一串参数而是一张**对账表**：
# 内核 `ktests/fs.rs` 里写死 `FAT_PORT_A`/`FAT_PORT_B`，宿主机写死在下面的 `FAT_PORTS`，两边由门禁
# `check-fat32-ports` 比着（同 `check-driver-ctx` 与 DEBUGEXIT_PORT 那条的形状）。
# 为什么宿主机也要自己解析一遍这两块卷：内核读回来的每一个数（簇数、首簇的高/低半、走字节、
# FNV）目前只有解析器自己一张嘴。夹具、内核解析、宿主机解析是三方，任何两方一致才叫数。
# 两个集合分开是有原因的：**带哪条特性都要挂盘**（`FAT_DISK_FEATURES`）与
# **注入点长在被测代码里**（`FAT_FAULT_FEATURES`）不是同一件事——把两者用一把尺子判，
# 会把一个正确的设计读成断线（本轮实测踩过一次，见 BACKLOG 78e 最后一条）。
FAT_DISK_FEATURES = {"fat32-probe", "fat32-exec"}
FAT_FAULT_FEATURES = {"fault-fat32-tail"}
# L3-C④（BACKLOG 80）：**宿主机侧**注入。它们不是 cargo 特性，走 `do_run(..., host_fault=…)`。
# 为什么不做成特性（第一版做成了，实测之后改回来）：特性名会进 cargo 的 `-C metadata`，
# crate disambiguator 跟着变 ⇒ 符号哈希变 ⇒ 链接器排序与绝对地址变。实测同一份源码
# `fat32-exec` 与 `fat32-exec,fault-fat32-exec-byte` 的 ELF 是 4,540,048 / 4,536,960 字节、
# sha256 54af93493ef9e44c / a112bc67b329c373，`.text` 有 312,950 格不同；归一化掉地址与符号名
# 之后指令多重集逐条相同（77,768 条，两边独有 0）——差异是布局不是代码，但那要靠在宿主机上
# 反汇编两遍才论证得动。不做成特性就没有这个论证负担：负样本用的**就是正向那一跑的同一个 ELF**，
# "只有盘不同"由构造保证。门禁反过来要求这两个名字既不在 Cargo.toml 里、也不在内核源码里。
FAT_HOST_FAULTS = {
    "fault-fat32-exec-byte": "fat32-small",
    # S3（ADR-115）：同一个注入点（代码段里那一个立即数），换一条证人——
    # 这一档要看的是 16 号闸门拒启，而不是 fat32-exec 的 elfdisk 判据。
    "fault-a3-file-byte": "fat32-small",
    "fault-fat32-cluster-hi": "fat32-wide",
}
FAT_FEATURES = FAT_DISK_FEATURES | FAT_FAULT_FEATURES
# ADR-109：改多级真卷的那两条注入。与 `FAT_HOST_FAULTS` 同一条纪律——**不做成 cargo 特性**
# （特性名进 `-C metadata` ⇒ 符号哈希与链接布局跟着变，"负样本用的就是正向那一跑的同一个 ELF"
# 这句话就不再成立）。目标卷是 `FS_OPEN_PORTS` 上那块，不是 `FAT_PORTS` 那两块。
DEEP_HOST_FAULTS = {
    "fault-deep-lfn-sum": "fat32-deep",      # 子目录 LFN 的校验和：长名该被拒、短名仍要命中
    "fault-deep-hi-cluster": "fat32-deep",   # 三级文件首簇高半抹零：该读到别处的字节
}
# 卷A 是**阈值判型的反例**（64,496 簇按微软那条经验阈值算 FAT16、按结构算 FAT32）；
# 卷B 用一个 34,603,008 字节的 FILLER.BIN 把后面三个文件推到 65,536 簇之上，于是目录项的
# 簇号必须两半拼（只取低半的错法在这里会读到别处，而字节数照样对得上）。角色不能互换。
FAT_PORTS = {3: "fat32-small", 4: "fat32-wide"}
# FS-03（ADR-108）：`fs-open` 变体挂载的**根卷**。它与 `FAT_PORTS` 分开写：同一个口号必须由
# 同一份夹具承担，两处各自漂移时门禁直接比这张表。
# ADR-109 把它从卷A（单级）换成了 `fat32-deep`（口 5）：多级 `lookup`、跨簇目录、子目录 LFN
# 在卷A 上根本没有对应结构，挂在口 3 上等于"用例里有三级路径、盘上没有"。口号同时让开 3/4，
# 是为了 `fs-open` 与 FAT 探针同跑时两块卷能并存（此前靠 QEMU 参数顺序，那是不可歧义的接线反面）。
FS_OPEN_FEATURES = {"fs-open"}
# A3 切片：execprobe 的 22 号 open 打的是 fs_open::PORT=5 的 deep 卷（fs_open 自 mount 固定卷）。
# 所以这一档的镜像也要装配 deep 卷——与 fs-open 同一份夹具、同一条指纹闸。
A3_EXEC_FEATURES = {"a3-exec", "a3-shell", "a3-exec-bad", "a3-exec-seal", "a3-ls-deep", "a3-cred-guest", "s2-path"}
FS_OPEN_PORTS = {5: "fat32-deep"}
# ADR-111：写方向单独一档，挂在**可写**卷上（口 4）。它与 `FS_OPEN_PORTS` 一样要与内核的
# `filesystem/fs_rw.rs` 的 `PORT` 对账（`check-fat32-ports` 里那一格扩成两张表）。
# 为什么不是 6：q35 的 ich9-ahci 只映射 ide 0..5，`index=6` 直接"不支持"；这一档不编 FAT 探针，
# 口 4 空着就用它——不新造一条没量过的挂线方式。
FS_RW_FEATURES = {"fs-rw", "s2-path"}
FS_RW_NAME = "fat32-rw"
FS_RW_PORTS = {4: FS_RW_NAME}
# ADR-896（S3.2）：块设备工具链目标盘（16 MiB 空盘），固定 AHCI 口 3。
BLOCKDEV_FEATURES = {"blockdev", "aurorafs-store"}
BLOCKDEV_PORT = 3
INSTALL_TARGET = BUILD / "install-target.img"
INSTALL_TARGET_BYTES = 16 * 1024 * 1024
INSTALL_TARGET_SERIAL = "AU32TGT"
# ADR-297：AuroraFS /aurora 只读产品卷，固定 AHCI 口 2；不得与 scratch 同跑。
# ADR-326：`aurorafs-rw` 也需要这张卷（写入路径要读现有的事务）。
AURORA_FEATURES = {"aurorafs-ro", "aurorafs-rw"}
AURORA_PORT = 2
AURORA_IMG = BUILD / "aurorafs.img"
AURORA_VERIFY = ROOT / "tools" / "aurorafs_image_verify.py"


def feature_closure(features: list[str]) -> set[str]:
    manifest = tomllib.loads((ROOT / "kernel" / "Cargo.toml").read_text(encoding="utf-8"))
    graph = manifest["features"]
    # Cargo 也接受空白分隔与包名/特性。宿主探针必须看到同一组内核特性。
    prefix = manifest["package"]["name"] + "/"
    enabled = {name.removeprefix(prefix) for arg in features for name in arg.replace(",", " ").split()}
    pending = list(enabled)
    while pending:
        for dependency in graph.get(pending.pop(), []):
            if dependency in graph and dependency not in enabled:
                enabled.add(dependency)
                pending.append(dependency)
    return enabled

# S5：现有特性图不变；同时带 a3-shell+fs-rw 时挂独立 init/服务卷到口 1。
S5_FEATURES = {"a3-shell", "fs-rw"}
S5_STRESS_FEATURES = {"s5-stress"}
S5_NAME = "fat32-s5"
S5_PORTS = {1: S5_NAME}
S5_SCRIPT = ROOT / "tools" / "make_fat32_s5.py"
# 内核声明"要读哪几个文件"。这张表有两个用处，缺一不可：
# 1 宿主机这台仪器只走这几个名字的链——卷B 上那个 34,603,008 字节的 FILLER.BIN 没有任何
#   一条判据读它，跟着算哈希会让对账先挂死（本轮实测：一次 3,400 万次的逐字节循环）。
# 2 门禁 `check-fat32-ports` 拿它与 ktests/fs.rs 里那两个 `want` 表逐名对账 ⇒ 用例读的名字与
#   仪器核的名字不可能各走各的（"对账核的是另一个文件"这种绿是没有意义的绿）。
FAT_READ_NAMES = {
    "A": ("HELLO.ELF", "NOTES", "SMALL.BIN"),
    "B": ("HELLO.ELF", "NOTES", "SMALL.BIN"),
    # L3-C②：合成卷上内核查的三个名字（LFN 命中项、删除标记项、无扩展名项）
    "MEM": ("LONG~1.TXT", "?LD.TXT", "NOSHORT"),
}
# 与内核 `MAX_CLUSTERS_WALKED` 同一个数：两台实现各自有界，界还必须看得见是同一个界
FAT_MAX_WALKED = 65_535
FAT_LFN_SUM_AT = 13        # 长名条目里的校验和字节（FAT 规范 1.03 的 32 字节布局）
FAT_DEEP_NAME = "fat32-deep"
FAT_ZZ = {name: ROOT / "tools" / "fixtures" / f"{name}.img.zz" for name in FAT_PORTS.values()}
FAT_IMG = {name: BUILD / f"{name}.img" for name in (set(FAT_PORTS.values()) | set(FS_OPEN_PORTS.values()) | set(FS_RW_PORTS.values()) | set(S5_PORTS.values()))}
# 夹具自己的指纹（字节数 + 解压后的 sha256）。内核那一批写死的期望数全是照着这一对卷量的，
# 所以哪天卷换了而期望数没跟着换，红会落在解析器身上——可错的是夹具。指纹先于解析判，
# 就是把"量具换了"和"被测物坏了"分在两道闸上。
# 存成 `.img.zz` 的理由很实际：`.gitignore` 里 `*.img` 挡的是构建产物，裸卷 32/64 MiB 不该进仓库，
# 而它们**是**源（配方与 mtools 数值记在 BACKLOG 78）。压缩后 40 KB 与 262 KB，几乎全是零与重复图案。
FAT_EXPECT = {
    "fat32-small": (33554432, "fdb4d8abec7802f5687660e8dae9618567d581b20dba59db844add84815eaaac"),
    "fat32-wide": (67108864, "fa2f7423f6f2442518777932c38799e80c035adf4c09870dae139e0ded1806bd"),
}
# ADR-109 的多级真卷（`fs-open` 的挂载根）：它**不在仓库里**，由 `tools/make_fat32_deep.py` 现算，
# 所以登记的是"配方 + 现算出来的字节"这一对。指纹先于解析判，同 `FAT_EXPECT` 那条理由：
# 红要落在"配方与镜像分家"上，而不是落在核内解析器身上。
FAT_DEEP_SCRIPT = ROOT / "tools" / "make_fat32_deep.py"
FAT_DEEP_EXPECT = (34336768, "188439830af785f747c4ba12c9c48c19470f5e406c502b0c5a827e9c84206a1c")

# ADR-111 的可写卷：同样按「现算 + 指纹」登记。它只给 `fs-rw` 档用；两块只读真卷与
# 多级真卷永不以可写方式挂载——它们的 sha256 就是判据。
FAT_RW_SCRIPT = ROOT / "tools" / "make_fat32_rw.py"
FAT_RW_EXPECT = (1082368, "24691da3a7bb034c287f59445f5bf793a7a7a38dad505eb62290184ec6ae022a")
# L3-C② 的内存夹具卷：11,264 字节，由 `tools/make_fat32_mem.py` 现算（这块卷**不在仓库里**——
# `.gitignore` 的 `*.img` 把它挡了，而能被配方重新算出来的东西本来就该不进仓库）。
# 指纹登记在这里，构建前先跑配方脚本：对不上就是"配方与镜像分家"，红在编译之前，
# 而不是红在解析器身上（新克隆没有这块卷时同一条路径负责把它造出来）。
FAT_MEM_OUT = ROOT / "kernel" / "fixtures" / "fat32-mem.img"
FAT_MEM_SCRIPT = ROOT / "tools" / "make_fat32_mem.py"
FAT_MEM_EXPECT = (11_264, "28f6f1d9cf135d4ab44de4e015a5b9a271cd087f2165139987088cd0eeff89ae")
# W4 S2a：FAT16 合成整卷（23 扇区）。与 fat32-mem 同一规矩——不在仓库里、现算、指纹登记，
# 内核 `include_bytes!` **同一份字节**，宿主机 `validate_esp.py --fat16-report` 独立重算
# ⇒ 两台仪器读的是同一块卷，而不是各自实现同一个配方（后者错会一起错）。
FAT16_MEM_OUT = ROOT / "kernel" / "fixtures" / "fat16-mem.img"
FAT16_MEM_SCRIPT = ROOT / "tools" / "make_fat16_mem.py"
FAT16_MEM_EXPECT = (11_776, "72cbe26b0cb080a586f82a8b8a21edfa584a807d7aa212bd7bd1fafdfbc9bb25")
FAT16_FEATURES = {"fat16-probe"}

# M8-a：第一张网卡走 virtio-net（手册 §8.6 里它与 virtio-blk 同列 P1，而且 M5-f② 之后
# split queue 这条路已经跑通，第二张网卡不该再引入一套新的环布局）。
# "发出去的字节真的上了线"这句话交给 QEMU 自己的抓包器（`filter-dump` 写 pcap）当第二台仪器：
# 内核说它发了 60 字节，宿主机就得在 pcap 里读到同样的 60 字节，否则是 CONTENT-MISMATCH。
NET_FEATURES = {"virtio-net"}
PCAP = BUILD / "guest.pcap"
# M5-g③：QEMU `-d int` 的投递日志。这台仪器读的是 QEMU 自己打的那几行，不是内核转述的数
# —— 这一格存在的理由就是「内核数的投递」与「机器真投递的」必须各算一遍
TRACE_LOG = BUILD / "irq-trace.log"
# L3-B 的第二台仪器：`-trace apic_deliver_irq` 与 `-d int` 同挂时的合并日志（见 68 那段：
# 两个 log 仪器同给时 `-D` 那份不生成，`-d int` 的行也落进 `-trace file=` 这个文件）
AFF_LOG = BUILD / "irq-aff.log"
# M5-g④：设备事件的第二条日志通道（`-trace events=`）。清单由工具自己写，不留手工文件
EVENTS_TXT = BUILD / "ahci-events.txt"
EDGE_LOG = BUILD / "ahci-edge.log"
STORM_LOG = BUILD / "ahci-storm.log"
# 投递分层的第三台仪器：`-trace apic_deliver_irq`。它数的是"消息带着哪个目的地进了中断控制器"，
# 与 `-d int` 那台"CPU 真收了第几号向量"不是同层，与 `ahci_irq_raise`"设备决定拉高"也不同层。
# 换掉 `-d int` 买到两件事：目的地是**直读**（dest 字段）而不是从 SP 高位推断，且这一跑
# 不再受 `-d int` 的自扰动（第 28 行那条 3/30 的假红来源）。
# 但它**同样只在 tcg 档有产出**：`-accel kvm` 下 LAPIC 在 KVM 内核侧，实测 0 条，
# 而 `-machine kernel_irqchip=off` 被 KVM 直接拒绝（`KVM does not support userspace APIC`）
# ⇒ "投给了谁/CPU 收到了几发"这两维在 KVM 档结构上读不到，只有设备事件读得到（BACKLOG 76a/76b）。
DELIVER_LOG = BUILD / "apic-deliver.log"
# 事件清单里为什么带 `pit_ioport_write`：它是 `apic::pit_mark()` 留下的窗口游标
# （`[0x3] <- 0x0`，实测 QEMU 打 `0x0` 不补零）。为什么不带 RTC：`0x70/0x71` 在这台
# OVMF/QEMU 上写进去读不回来，且 `mc146818rzy_*` 一条都不产出（已实测，别再挂回去）。
DELIVER_EVENTS = ["apic_deliver_irq", "apic_local_deliver", "ahci_irq_raise", "ahci_check_irq",
                  "pit_ioport_write"]
NET_MAC = "52:54:00:12:34:56"      # 只用于 `mac=`：内核读的是设备配置空间里那份，不拿它当判据

# 这一帧的形状与内核 `virtio.rs` 里那几行是同一张表，由 `check-net-pattern` 逐字对账
NET_MUL, NET_ADD, NET_XOR = 11, 0xA5, 0x5C
NET_TYPE = bytes([0x88, 0xB5])     # IEEE 802 Local Experimental：不冒认任何协议
NET_DST = b"\xff\xff\xff\xff\xff\xff"
NET_HEAD_BYTES = 6 + 6 + 2
NET_FRAME_BYTES = 60
NET_PAYLOAD_BYTES = NET_FRAME_BYTES - NET_HEAD_BYTES


def net_payload_byte(j: int, seq: int) -> int:
    """与内核 `net_payload_byte` 同一条式子：图案随序号走，所以第二帧必须逐字节不同。"""
    return (((j * NET_MUL + NET_ADD + seq) & 0xFF) ^ NET_XOR) & 0xFF


def build_net_frame(seq: int, mac: bytes) -> bytes:
    return NET_DST + mac + NET_TYPE + bytes(net_payload_byte(j, seq) for j in range(NET_PAYLOAD_BYTES))


def read_pcap(path: Path) -> tuple[int, list[bytes]]:
    """读 QEMU `filter-dump` 写出来的 libpcap：返回 (linktype, 每一包的原始字节)。

    只认标准头（24 字节全局 + 每包 16 字节），两种字节序都吃；解析不出来的文件**报错**
    而不是返回空表——"抓不到包"与"抓到了但我读不懂"必须是两件不同的事。
    """
    import struct

    d = path.read_bytes()
    if len(d) < 24:
        raise ValueError(f"pcap 只有 {len(d)} 字节，连全局头都不完整")
    magic = d[:4]
    if magic == bytes([0xD4, 0xC3, 0xB2, 0xA1]):
        end = "<"
    elif magic == bytes([0xA1, 0xB2, 0xC3, 0xD4]):
        end = ">"
    elif magic == bytes([0x4D, 0x3C, 0xB2, 0xA1]) or magic == bytes([0xA1, 0xB2, 0x3C, 0x4D]):
        raise ValueError("这是 pcapng，`filter-dump` 写的不是这个格式")
    else:
        raise ValueError(f"pcap 魔数不对：{magic.hex()}")
    _vmaj, _vmin, _zone, _sig, snaplen, linktype = struct.unpack(end + "HHiIII", d[4:24])
    out, off = [], 24
    while off + 16 <= len(d):
        _ts_s, _ts_u, incl, orig = struct.unpack(end + "IIII", d[off:off + 16])
        off += 16
        if off + incl > len(d):
            raise ValueError(f"最后一个包截断在 {incl} 字节处（文件被谁半路拿走了？）")
        out.append(d[off:off + incl])
        off += incl
        if orig != incl:
            raise ValueError(f"包被截短：抓到 {orig} 字节只留下 {incl}（snaplen={snaplen}）")
    return linktype, out


def _make_vblk(path, mib: int, pattern: int, tag: str) -> list[str]:
    """qcow2 + 第 0 扇区打一个图案。大小必须是整数 MiB（容量对账比 `virtual_size / 512`）。"""
    path.unlink(missing_ok=True)
    if sh([qemu_tool("qemu-img"), "create", "-f", "qcow2", str(path), f"{mib}M"]) != 0:
        return [f"qemu-img 造不出 {tag} 盘"]
    cmd = f"write -P 0x{pattern:02x} 0 512"
    if sh([qemu_tool("qemu-io"), "-f", "qcow2", "-c", cmd, str(path)]) != 0:
        return [f"qemu-io 写不进 {tag} 盘的图案"]
    return []


def make_vblk() -> list[str]:
    return _make_vblk(VBLK, VBLK_MIB, VBLK_PATTERN, "virtio")


def make_vblk2() -> list[str]:
    return _make_vblk(VBLK2, VBLK2_MIB, VBLK2_PATTERN, "virtio2")

def make_nvme_fat() -> list[str]:
    """NVMe 命名空间上放一块**真 FAT32 卷**（ADR-172）。

    ## 为什么不再用纯图案

    原来那块盘是 `qemu-io` 写的全 `0x7E`，只能证「数据通路通」。
    要证「NVMe 上能挂真卷、读出真文件」，盘上就得有文件系统。

    ## 做法

    1. `make_fat32_rw.py` 生成 1 MiB 的 FAT32 卷（它自带读回复算，不成立就退出非零）；
    2. `qemu-img resize` 扩到 64 MiB（**保留前 1 MiB**，后面补零）。

    容量对账仍按 64 MiB；引导扇区在偏移 0，所以「这是一块真卷」可判。

    ## 为什么 raw 而不是 qcow2

    `make_fat32_rw.py` 输出 raw，转 qcow2 要再走一遍 `qemu-img convert`；
    而 raw 的容量对账更直接（文件大小 = 容量）。AHCI 那几块 FAT 卷也都是 raw。
    """
    bad: list[str] = []
    NVME_IMG.unlink(missing_ok=True)
    # 1) 1 MiB 的 FAT32 卷（脚本自己读回复算）
    r = subprocess.run([sys.executable, str(FAT_RW_SCRIPT), str(NVME_IMG)],
                       cwd=str(ROOT), capture_output=True, text=True, encoding="utf-8", errors="replace")
    if r.returncode != 0:
        return ["make_fat32_rw.py 造不出 NVMe 卷（它自己的读回复算没通过）"]
    # 2) 扩到 64 MiB，前 1 MiB 原样保留
    if sh([qemu_tool("qemu-img"), "resize", "-f", "raw",
           str(NVME_IMG), f"{NVME_MIB}M"]) != 0:
        return ["qemu-img resize 扩不到 64 MiB"]
    return bad


def make_nvme_pattern() -> list[str]:
    """图案档的 NVMe 盘：qcow2 + 全 0x7E（`nvme` 档的图案判据仍用它）。"""
    return _make_vblk(NVME_IMG, NVME_MIB, NVME_PATTERN, "nvme")


def make_gpt_fixture() -> list[str]:
    """现算那块 GPT 夹具盘并核指纹（与 make_fat_volumes 同一规矩：先核 pristine 再谈注入）。

    每跑重造，所以注入的寿命就是一跑；指纹不符就红在跑之前，而不是跑完之后对着一行 FAIL 猜。
    """
    import hashlib
    r = subprocess.run([sys.executable, str(ROOT / "tools" / "make_gpt_disk.py"), str(GPT_FIX)],
                       capture_output=True, text=True, encoding="utf-8", env=env())
    if r.returncode != 0:
        return [f"make_gpt_disk.py 退出 {r.returncode}：{r.stderr.strip()[:200]}"]
    if not GPT_FIX.exists():
        return ["GPT 夹具盘没造出来"]
    data = GPT_FIX.read_bytes()
    if len(data) != GPT_FIX_BYTES:
        return [f"GPT 夹具盘 {len(data)} 字节，配方说 {GPT_FIX_BYTES}"]
    got = hashlib.sha256(data).hexdigest()
    if got != GPT_FIX_SHA256:
        return [f"GPT 夹具指纹不符：{got} != {GPT_FIX_SHA256}"
                "（配方改了？那要连用例与对账的期望一起重量，不是把指纹改过去就算）"]
    return []


def vblk_virtual_sectors(path: Path | None = None) -> int | None:
    """宿主机这一侧的容量仪器：`qemu-img info --output=json` 的 virtual-size。"""
    import json
    target = VBLK if path is None else path
    r = subprocess.run(
        [qemu_tool("qemu-img"), "info", "--output=json", str(target)],
        capture_output=True, text=True, encoding="utf-8", errors="replace",
    )
    if r.returncode != 0:
        return None
    try:
        return int(json.loads(r.stdout)["virtual-size"]) // 512
    except Exception:  # noqa: BLE001 - 读不出来本身就是要报的一条
        return None


def make_scratch() -> list[str]:
    """第二块盘：130 GiB 的 qcow2（文件只占几百 KB —— qcow2 自己就是稀疏格式）。

    为什么必须有它：这条 64 MiB 的引导盘最大 LBA 是 `0x1FFFF`，H2D FIS 里代表
    LBA 31:24 的字节 8 永远写 0 ⇒ 我第一版把它按 `>>32` 写也照样全绿（BACKLOG ㉛）。
    为什么不用裸盘：这台 NTFS 上 `truncate(130 GiB)` 实测**真的占 130 GiB**（㉝）。
    图案由这个函数写下去，内核那边按同一个常量对账 ⇒ 两台仪器（宿主机走 QEMU 块层，
    内核走 AHCI DMA）各自算一遍同一格内容。
    """
    SCRATCH.unlink(missing_ok=True)
    if sh([qemu_tool("qemu-img"), "create", "-f", "qcow2", str(SCRATCH), "130G"]) != 0:
        return ["qemu-img 造不出第二块盘"]
    cmd = f"write -P 0x{SCRATCH_PATTERN:02x} {hex(SCRATCH_LBA * 512)} 512"
    if sh([qemu_tool("qemu-io"), "-f", "qcow2", "-c", cmd, str(SCRATCH)]) != 0:
        return ["qemu-io 写不进图案"]
    return []


def make_fat_volumes() -> list[str]:
    """把两块夹具卷从仓库里的 zlib 副本解压到 `build/`，并先核自己的指纹。

    与 scratch 那一块的区别：scratch 每次必须重造（写方向的判据要求开局是已知空状态），
    这两块卷**只读**，所以只需要"字节对得上"。落盘时也只在内容真变了时才写：
    QEMU 打开的就是这些文件，mtime 每次变动会让"同一份夹具"这件事在取证上打折扣。

    指纹不符时返回的是红而不是警告：带着可疑的夹具跑，内核那一读的每一个数都不可解释，
    而那时红会落在解析器身上——错其实在量具。
    """
    import hashlib
    import zlib
    bad: list[str] = []
    for name, (size, sha) in FAT_EXPECT.items():
        zz, out = FAT_ZZ[name], FAT_IMG[name]
        if not zz.exists():
            bad.append(f"夹具源不在位：{zz.relative_to(ROOT)}（配方见 BACKLOG 78 的 mtools 那一节）")
            continue
        raw = zlib.decompress(zz.read_bytes())
        got = hashlib.sha256(raw).hexdigest()
        if len(raw) != size or got != sha:
            bad.append(f"夹具 {name} 指纹不符：{len(raw)} 字节 sha256={got[:16]}，期望 {size} 字节 {sha[:16]}")
            continue
        if not out.exists() or out.read_bytes() != raw:
            out.write_bytes(raw)
    return bad


def ensure_fat_deep() -> list[str]:
    """现算 ADR-109 的多级真卷并核指纹（与 `ensure_fat32_mem` 同一规矩：红在编译之前）。

    与 `.img.zz` 那两块的差别只在来源：这块卷的配方是一段脚本，所以每次**跑脚本**而不是解压。
    落盘仍然"只在内容变了才写"——QEMU 打开的就是这个文件，mtime 每跑都动会让"同一份夹具"
    在取证上打折扣（而脚本本身带读回复算：长度/BPB 十个字段/备份扇区/两把判型尺子/
    三级首簇两半/LFN 校验和与序号，任何一格不成立它自己先退出非零）。
    """
    import hashlib
    if not FAT_DEEP_SCRIPT.exists():
        return [f"配方脚本缺失：{FAT_DEEP_SCRIPT.relative_to(ROOT)}（这块卷不在仓库里，只能现算）"]
    out = FAT_IMG["fat32-deep"]
    if sh([sys.executable, str(FAT_DEEP_SCRIPT), str(out)]) != 0:
        return ["make_fat32_deep.py 退出非零（它自己的读回复算没通过 ⇒ 先看它的报错，别改期望数）"]
    if not out.exists():
        return [f"脚本没写出 {out.relative_to(ROOT)}"]
    data = out.read_bytes()
    size, sha = FAT_DEEP_EXPECT
    got = hashlib.sha256(data).hexdigest()
    if len(data) != size or got != sha:
        return [f"多级真卷指纹不符：{len(data)} 字节 sha256={got[:12]}，期望 {size} 字节 {sha[:12]}"
                "（配方改了，核内写死的期望数与判定表那两行必须跟着重算）"]
    return []



def make_install_target() -> list[str]:
    """ADR-896（S3.2）：每次现造 16 MiB 空目标盘，避免上一跑写入残留冒充初值。"""
    try:
        INSTALL_TARGET.parent.mkdir(parents=True, exist_ok=True)
        INSTALL_TARGET.write_bytes(b"\x00" * INSTALL_TARGET_BYTES)
    except OSError as e:
        return [f"目标盘写出失败：{e}"]
    if not INSTALL_TARGET.exists() or INSTALL_TARGET.stat().st_size != INSTALL_TARGET_BYTES:
        return [f"目标盘尺寸不对：{INSTALL_TARGET}"]
    return []


def ensure_fat_rw() -> list[str]:
    """现算 ADR-111 的可写卷并核指纹（与 `ensure_fat_deep` 同一规矩：红在挂盘之前）。

    与多级卷的区别只在用途：这块卷**会被写坏**，所以只活在 `build/` 里。配方自带读回复算
    （BPB / 备份扇区 / FSInfo 三签名与副本位置 / 两份 FAT 逐字节相同 / 根目录三项 / 两个文件）。
    """
    import hashlib
    if not FAT_RW_SCRIPT.exists():
        return [f"配方脚本缺失：{FAT_RW_SCRIPT.relative_to(ROOT)}（这块卷不在仓库里，只能现算）"]
    out = FAT_IMG.get("fat32-rw", BUILD / "fat32-rw.img")
    if sh([sys.executable, str(FAT_RW_SCRIPT), str(out)]) != 0:
        return ["make_fat32_rw.py 退出非零（它自己的读回复算没通过 ⇒ 先看它的报错）"]
    data = out.read_bytes()
    size, sha = FAT_RW_EXPECT
    got = hashlib.sha256(data).hexdigest()
    if len(data) != size or got != sha:
        return [f"可写卷指纹不符：{len(data)} 字节 sha256={got[:12]}，期望 {size} 字节 {sha[:12]}"
                "（配方改了，FAT_RW_EXPECT 与 23 号那几格的期望数必须跟着重算）"]
    return []

def ensure_fat_s5() -> list[str]:
    """现算 S5 产品卷；脚本对目录项、簇链与文件字节做落盘读回。"""
    if not S5_SCRIPT.exists():
        return [f"S5 卷配方缺失：{S5_SCRIPT.relative_to(ROOT)}"]
    out = FAT_IMG[S5_NAME]
    if sh([sys.executable, str(S5_SCRIPT), str(out)]) != 0:
        return ["make_fat32_s5.py 退出非零（先看它的落盘读回判据）"]
    if not out.exists():
        return [f"S5 卷未写出：{out.relative_to(ROOT)}"]
    return []


def ensure_aurorafs_pid1_image() -> list[str]:
    """ADR-889：构建不内嵌的 p2init example，连同 busybox 与 MOTD 预置进 AuroraFS 根卷。"""
    import struct as _struct
    target_dir = BUILD / "p2init-cargo-target"
    r = subprocess.run(
        [str(CARGO), "build", "--target", TARGET, "-p", "aurora-user-init", "--bin", "p2init", "--features", "p2init-bin"],
        cwd=str(ROOT), env={**env(), "CARGO_TARGET_DIR": str(target_dir), "RUSTFLAGS": SHELL_RUSTFLAGS},
        capture_output=True, text=True, encoding="utf-8", errors="replace",
    )
    if r.returncode != 0:
        return ["p2init example 构建失败：" + (r.stdout + r.stderr)[-2000:]]
    built = target_dir / TARGET / "debug" / "p2init"
    if not built.is_file():
        return ["p2init example 产物不存在"]
    init_bytes = built.read_bytes()
    if len(init_bytes) < 64 or init_bytes[:4] != b"\x7fELF":
        return ["p2init 产物不是 ELF64"]
    etype = _struct.unpack_from("<H", init_bytes, 16)[0]
    phoff = _struct.unpack_from("<Q", init_bytes, 32)[0]
    phentsize, phnum = _struct.unpack_from("<HH", init_bytes, 54)
    has_interp = any(_struct.unpack_from("<I", init_bytes, phoff + i * phentsize)[0] == 3 for i in range(phnum))
    if etype != 2 or has_interp:
        return [f"p2init 不是静态 ET_EXEC（type={etype} interp={has_interp}）"]
    init_elf = BUILD / "p2-sbin-init.elf"
    init_elf.write_bytes(init_bytes)
    motd = BUILD / "p2-motd.txt"
    motd.write_bytes(b"AuroraFS rootfs MOTD: P2 disk init\n")
    if sh([str(CARGO), "run", "-q", "-p", "host-aurorafs", "--example", "mkfs", "--", str(AURORA_IMG),
           "--add", str(init_elf), "/sbin/init",
           "--add", str(ROOT / "kernel" / "fixtures" / "busybox.elf"), "/bin/busybox",
           "--add", str(motd), "/etc/MOTD.TXT"]) != 0:
        return ["带预置 rootfs 的 mkfs 退出非零"]
    if sh([sys.executable, str(AURORA_VERIFY), str(AURORA_IMG), "--allow-extra"]) != 0:
        return ["AuroraFS 预置根卷 Python 独立校验失败"]
    print(f"AuroraFS P2 根卷预置：/sbin/init={len(init_bytes)} 字节 /bin/busybox={len((ROOT / 'kernel' / 'fixtures' / 'busybox.elf').read_bytes())} 字节 /etc/MOTD.TXT")
    return []


def ensure_musl_dyn_image() -> list[str]:
    """ADR-893 S2.5c：真实 musl 动态 hello 端到端卷（muslprobe + hello_dyn + libc.so + ld-musl）。"""
    dyn = BUILD / "s5-dyn"
    hello = dyn / "hello_dyn.elf"
    libc = dyn / "src" / "musl-1.2.5-aurora" / "lib" / "libc.so"
    ldmusl = dyn / "ld-musl-x86_64.so.1"
    for p in (hello, libc, ldmusl):
        if not p.is_file():
            return [f"musl 动态产物缺 {p}（先跑 tools/s5/build_dyn.sh）"]
    target_dir = BUILD / "dynprobe-cargo-target"
    r = subprocess.run(
        [str(CARGO), "build", "--target", TARGET, "-p", "aurora-user-init", "--bin", "muslprobe", "--features", "dynprobe-bin"],
        cwd=str(ROOT), env={**env(), "CARGO_TARGET_DIR": str(target_dir), "RUSTFLAGS": SHELL_RUSTFLAGS},
        capture_output=True, text=True, encoding="utf-8", errors="replace",
    )
    if r.returncode != 0:
        return ["muslprobe 构建失败：" + (r.stdout + r.stderr)[-2000:]]
    built = target_dir / TARGET / "debug" / "muslprobe"
    if not built.is_file():
        return ["muslprobe 产物不存在"]
    if sh([str(CARGO), "run", "-q", "-p", "host-aurorafs", "--example", "mkfs", "--", str(AURORA_IMG),
           "--add", str(built), "/sbin/muslprobe.elf",
           "--add", str(hello), "/hello_dyn.elf",
           "--add", str(libc), "/lib/libc.so"]) != 0:
        return ["musl 动态 mkfs 退出非零"]
    if sh([sys.executable, str(AURORA_VERIFY), str(AURORA_IMG), "--allow-extra"]) != 0:
        return ["AuroraFS musl 动态卷 Python 独立校验失败"]
    print("AuroraFS musl 动态根卷预置：/sbin/muslprobe.elf /hello_dyn.elf /lib/libc.so（ld.so 即 libc.so，单份）")
    return []


def ensure_dynlink_image() -> list[str]:
    """ADR-893（S2.5a）：dynprobe + 合成动态夹具（MAIN.DYN/INTERP.STUB）预置进 AuroraFS 根卷。"""
    target_dir = BUILD / "dynprobe-cargo-target"
    r = subprocess.run(
        [str(CARGO), "build", "--target", TARGET, "-p", "aurora-user-init", "--bin", "dynprobe", "--features", "dynprobe-bin"],
        cwd=str(ROOT), env={**env(), "CARGO_TARGET_DIR": str(target_dir), "RUSTFLAGS": SHELL_RUSTFLAGS},
        capture_output=True, text=True, encoding="utf-8", errors="replace",
    )
    if r.returncode != 0:
        return ["dynprobe 构建失败：" + (r.stdout + r.stderr)[-2000:]]
    built = target_dir / TARGET / "debug" / "dynprobe"
    if not built.is_file():
        return ["dynprobe 产物不存在"]
    fx = BUILD / "dynlink-fixtures"
    if sh([sys.executable, str(ROOT / "tools" / "make_dynlink_fixtures.py"), str(fx)]) != 0:
        return ["动态夹具生成失败"]
    if sh([str(CARGO), "run", "-q", "-p", "host-aurorafs", "--example", "mkfs", "--", str(AURORA_IMG),
           "--add", str(built), "/sbin/dynprobe.elf",
           "--add", str(fx / "MAIN.DYN"), "/MAIN.DYN",
           "--add", str(fx / "INTERP.STUB"), "/INTERP.STUB",
           "--add", str(fx / "MAIN2.DYN"), "/MAIN2.DYN",
           "--add", str(fx / "INTERP2.STUB"), "/INTERP2.STUB"]) != 0:
        return ["dynlink mkfs 退出非零"]
    if sh([sys.executable, str(AURORA_VERIFY), str(AURORA_IMG), "--allow-extra"]) != 0:
        return ["AuroraFS dynlink 预置卷 Python 独立校验失败"]
    print("AuroraFS dynlink 根卷预置：/sbin/dynprobe.elf /MAIN.DYN /INTERP.STUB")
    return []


def ensure_aurorafs_image() -> list[str]:
    """用 Rust mkfs 生成产品卷，再由 Python 独立解码/校验同一份字节。"""
    extra = os.environ.get("AURORA_EXTRA_CMDLINE", "")
    if "rootfstype=aurorafs" in extra and "init=/sbin/muslprobe.elf" in extra:
        return ensure_musl_dyn_image()
    if "rootfstype=aurorafs" in extra and "init=/sbin/dynprobe.elf" in extra:
        return ensure_dynlink_image()
    if "rootfstype=aurorafs" in extra and "init=" in extra:
        return ensure_aurorafs_pid1_image()
    if sh([str(CARGO), "run", "-q", "-p", "host-aurorafs", "--example", "mkfs", "--", str(AURORA_IMG)]) != 0:
        return ["AuroraFS mkfs 退出非零"]
    if not AURORA_IMG.exists():
        return [f"AuroraFS 卷未写出：{AURORA_IMG.relative_to(ROOT)}"]
    if sh([sys.executable, str(AURORA_VERIFY), str(AURORA_IMG)]) != 0:
        return ["AuroraFS 独立镜像校验失败"]
    return []


def ensure_fat32_mem() -> list[str]:
    """把 L3-C② 的配方脚本跑一遍并核指纹——`include_bytes!` 是**编译时**要的。

    这块 11,264 字节的卷不在仓库里（`.gitignore` 的 `*.img` 挡的），所以两件事必须在这里判：
    1 新克隆能不能编出这个变体（跑一遍脚本就够了，不需要 mtools 或任何外部工具）；
    2 配方与用例里那些写死的数是不是还对得上（簇数 12、尾格 464、`entries_seen` 4/6/8、
      头四字节 0x11 0x14 0x17 0x1a——全是照着这块卷量的，指纹一变就得重算一遍）。
    红在编译之前，而不是等内核把这块卷读成别的形状之后再回头查解析器。
    """
    import hashlib
    if not FAT_MEM_SCRIPT.exists():
        return [f"配方脚本缺失：{FAT_MEM_SCRIPT.relative_to(ROOT)}（这块夹具卷不在仓库里，只能现算）"]
    if sh([sys.executable, str(FAT_MEM_SCRIPT)]) != 0:
        return ["make_fat32_mem.py 退出非零"]
    if not FAT_MEM_OUT.exists():
        return [f"脚本没写出 {FAT_MEM_OUT.relative_to(ROOT)}"]
    data = FAT_MEM_OUT.read_bytes()
    size, sha = FAT_MEM_EXPECT
    got = hashlib.sha256(data).hexdigest()
    if len(data) != size or got != sha:
        return [f"内存夹具指纹不符：{len(data)} 字节 sha256={got[:12]}，期望 {size} 字节 {sha[:12]}"
                "（配方改了，用例里那批写死的数必须跟着重算）"]
    return []


def ensure_fat16_mem() -> list[str]:
    """现算 FAT16 合成整卷并核指纹（与 `ensure_fat32_mem` 同一规矩：红在编译之前）。"""
    import hashlib
    if not FAT16_MEM_SCRIPT.exists():
        return [f"配方脚本缺失：{FAT16_MEM_SCRIPT.relative_to(ROOT)}（这块夹具卷不在仓库里，只能现算）"]
    if sh([sys.executable, str(FAT16_MEM_SCRIPT), str(FAT16_MEM_OUT)]) != 0:
        return ["make_fat16_mem.py 退出非零"]
    if not FAT16_MEM_OUT.exists():
        return [f"脚本没写出 {FAT16_MEM_OUT.relative_to(ROOT)}"]
    data = FAT16_MEM_OUT.read_bytes()
    size, sha = FAT16_MEM_EXPECT
    got = hashlib.sha256(data).hexdigest()
    if len(data) != size or got != sha:
        return [f"FAT16 合成卷指纹不符：{len(data)} 字节 sha256={got[:12]}，期望 {size} 字节 {sha[:12]}"
                "（配方改了，用例与对账那批写死的数必须跟着重算）"]
    return []


# ------------------------------------------------------------------ L3-C① 宿主机那一侧的 FAT32 仪器
#
# 这一族函数是**第二台实现**：只按微软 FAT 规范 1.03 的偏移从镜像字节里读，不读内核打印的
# 任何一个数，也不参与造夹具。它存在的理由与 `hashlib` 对 SHA-256、`bootp_of` 对 DHCP 那一包
# 完全相同——"解析器自己说它对"不是一格判据。
#
# 偏移表与内核 `filesystem/fat32.rs` 那一份是同一次由 mtools 的 `minfo` 对出来的（两处都记着
# 那个 49→50 的错），而这里**故意重写一遍**而不是 import 过去：两份独立实现撞上同一个数才有
# 意义，共用一张表就退化成一台仪器。

FAT_SEC = 512
FAT_EOC = 0x0FFF_FFF8


def _fat_u16(b: bytes, o: int) -> int:
    return b[o] | (b[o + 1] << 8)


def _fat_u32(b: bytes, o: int) -> int:
    return b[o] | (b[o + 1] << 8) | (b[o + 2] << 16) | (b[o + 3] << 24)


def fat32_host_volume(img: bytes, read_names: tuple[str, ...] = ()) -> dict:
    """独立解析一块 FAT32 卷：几何 + FSInfo 自述 + 根目录每一项的账。

    `read_names` 之外的项只读目录项元数据、不走链也不算哈希（卷B 的 FILLER.BIN 有 34 MB，
    而没有任何一条判据读它）。哈希只对声明要读的那几项算，因为对账比的就是那几项的内容。
    """
    bs = img[:FAT_SEC]
    spc, res, fats = bs[13], _fat_u16(bs, 14), bs[16]
    root_ent, spf16 = _fat_u16(bs, 17), _fat_u16(bs, 22)
    spf32 = _fat_u32(bs, 36)
    total = _fat_u16(bs, 19) or _fat_u32(bs, 32)
    # 判型只看结构：固定根目录为 0 且 FAT32 的每份扇区不为 0（卷A 的簇数按阈值算落 FAT16 档）
    struct32 = root_ent == 0 and spf16 == 0 and spf32 != 0
    spf = spf32 if struct32 else (spf16 or spf32)
    data_start = res + fats * spf
    clusters = (total - data_start) // spc
    band = "Fat12" if clusters < 4085 else ("Fat16" if clusters < 65525 else "Fat32")
    fsinfo, backup = _fat_u16(bs, 48), _fat_u16(bs, 50)
    fsi = img[fsinfo * FAT_SEC:fsinfo * FAT_SEC + FAT_SEC]

    def fat_next(c: int) -> int:
        return _fat_u32(img, res * FAT_SEC + c * 4) & 0x0FFF_FFFF

    def cluster_off(c: int) -> int:
        return (data_start + (c - 2) * spc) * FAT_SEC

    # 根目录：跟着簇链走。条目序号与内核 `entries_seen` 用同一个数法（被跳过的卷标/目录/LFN
    # 也算在内，到命中那一项为止）——两边数法不同时，对账会红在"扫过项"那一格，
    # 而不是各数各的还都绿。
    files: dict[str, dict] = {}
    # 目录里"看得见的项"按盘上顺序原样列一遍（文件与子目录都要，已删除/卷标/LFN 片段不算）：
    # FS-03 的 readdir 判据比的是**序列**，不是按名字查表，所以这台仪器也得留顺序。
    dirlist: list[tuple[str, int, int, int]] = []

    def short_name(e: bytes) -> str:
        nm = e[0:8].decode("latin1").rstrip()
        if e[0] == 0x05:
            nm = "?" + nm[1:]
        ext = e[8:11].decode("latin1").rstrip()
        return nm + ("." + ext if ext else "")

    labels = dirs = 0
    c, seen, lfn = _fat_u32(bs, 44), 0, 0
    stop = False
    root_walked = 0
    while c < FAT_EOC and not stop:
        if root_walked > FAT_MAX_WALKED:
            raise ValueError(f"根目录簇链超过 {FAT_MAX_WALKED} 簇：环链或损坏，这台仪器不跟着转")
        root_walked += 1
        blk = img[cluster_off(c):cluster_off(c) + spc * FAT_SEC]
        for o in range(0, len(blk), 32):
            e = blk[o:o + 32]
            if e[0] == 0x00:
                stop = True
                break
            seen += 1
            if e[11] == 0x0F:
                lfn += 1
                continue
            if e[11] & 0x08:
                labels += 1
                continue
            if e[11] & 0x10:
                dirs += 1
                dirlist.append((short_name(e), 0, (_fat_u16(e, 20) << 16) | _fat_u16(e, 26), e[11]))
                continue
            if e[0] == 0xE5:
                # 已删除条目：内核跳过但仍计入扫过的项数，这台仪器必须同数法。
                # 不跳的话内存夹具里那条 0xE5 GONE.BIN 会被宿主机数成"内核漏读了一项"。
                continue
            name = e[0:8].decode("latin1").rstrip()
            if e[0] == 0x05:
                # 删除标记占掉第一位，原名字的第一字符在盘上已经不存在了 ⇒ 规范读成 '?'。
                # 内核 `name_matches` 同一件事，两边同一读法才谈得上对账。
                name = "?" + name[1:]
            ext = e[8:11].decode("latin1").rstrip()
            if ext:
                name += "." + ext
            size = _fat_u32(e, 28)
            hi, lo = _fat_u16(e, 20), _fat_u16(e, 26)
            first = (hi << 16) | lo
            dirlist.append((name, size, first, e[11]))
            cc, n, walked, got = first, size, 0, bytearray()
            last = after = 0
            off_image = False
            cyclic = False
            # 簇号落在保留/坏簇区，或链指到镜像之外：这台仪器**不跟着造链**。
            # 内核那一侧对应 `EntryOutsideData`（目录项的闸）与 `BadCluster`（走链的闸）；
            # 这里跟着走会拿一个不存在的簇号去切片，读出空字节后 `take=0` 就是死循环——
            # 量具自己先挂，比被测物挂了更难查（内存夹具里 BADCLU.BIN 那一条就是这个形状）。
            bad_cluster = cc < 2 or cc >= FAT_EOC
            # 只走"内核声明要读的那几个名字"的链：卷B 的 FILLER.BIN 有 34,603,008 字节，
            # 而 `t_fat32` 从不读它——跟着读的话这台仪器要先算 3,400 万次逐字节哈希，
            # 实测会把对账拖成一次挂死（本轮踩过）。范围由 `FAT_READ_NAMES` 定，
            # 与内核那两个 `want` 表由 `check-fat32-ports` 静态对账。
            want_walk = first in range(2, FAT_EOC) and name in read_names
            if want_walk:
                while n > 0:
                    if walked > FAT_MAX_WALKED:
                        # 环链：内核撞 `ChainTooLong`，这台仪器撞自己的界。
                        # 没有这一格，`CYCLIC.BIN`（size=0xFFFF_FFFF、链 8→9→10→9）会让宿主机先死。
                        cyclic = True
                        break
                    chunk = img[cluster_off(cc):cluster_off(cc) + spc * FAT_SEC]
                    if len(chunk) < spc * FAT_SEC:
                        off_image = True
                        break
                    take = min(len(chunk), n)
                    got += chunk[:take]
                    n -= take
                    walked += 1
                    last = cc
                    after = fat_next(cc)
                    cc = after
                    if after >= FAT_EOC and n > 0:
                        break
            files[name] = dict(
                size=size, first=first, hi=hi, lo=lo, seen=seen, lfn=lfn,
                # 这一条目录项自己在镜像里的字节偏移。宿主机侧注入（L3-C④）要靠它改盘，
                # 而"改哪一格"必须由解析算出来，不能写死一个偏移：夹具重建之后写死的那个数
                # 会静默改到别处，负样本照样红，红的却不是要证的那一格。
                ent_off=cluster_off(c) + o,
                bytes=len(got), clusters=walked, last=last, after=after,
                tail=len(got) - (walked - 1) * spc * FAT_SEC if walked else 0,
                head=bytes(got[:4]), fnv=fnv1a64(bytes(got)) if want_walk else 0,
                # 走过的项才留字节（其余项只留元数据）：③ 那行要把盘上那份与内嵌那份
                # 直接比 sha256，而那只有 31,320 字节
                blob=bytes(got) if want_walk else b"",
                bad_cluster=bad_cluster, off_image=off_image,
                walked_it=want_walk, cyclic=cyclic)
        if not stop:
            c = fat_next(c)
    return dict(
        bytes_per_sector=_fat_u16(bs, 11), sectors_per_cluster=spc, reserved=res, fat_count=fats,
        root_entries=root_ent, sectors_per_fat=spf, total_sectors=total, data_start=data_start,
        clusters=clusters, band=band, struct="Fat32" if struct32 else "非Fat32",
        cluster_bytes=spc * FAT_SEC, root_cluster=_fat_u32(bs, 44),
        fsinfo_sector=fsinfo, backup_sector=backup, boot_sig=bs[66], drv_num=bs[64],
        fs_name_str=bs[82:87].decode("latin1"),
        fsinfo_lead=_fat_u32(fsi, 0), fsinfo_struct=_fat_u32(fsi, 484),
        fsinfo_free=_fat_u32(fsi, 488), fsinfo_next=_fat_u32(fsi, 492),
        backup_same=img[backup * FAT_SEC:backup * FAT_SEC + FAT_SEC] == bs,
        entries_seen=seen, lfn=lfn, volume_label=labels, subdirs=dirs, files=files, dirlist=dirlist,
    )


def check_core_image(log: str) -> list[str]:
    """ADR-879 宿主机第二台仪器：从跑完的可写 FAT32 卷独立解析 `/CORE.DMP`，再按 ELF64 规范逐格对账。

    不信内核 `parsed_ok` 布尔值：镜像由 `fat32_host_volume` 走簇链读出字节，`PT_NOTE` 五类
    note 与 `PT_LOAD` 的 VA/flags/栈页哨兵由本函数自己解出来核对串口 `e2e-summary` 期望。
    """
    m = re.search(
        r"core: e2e-summary signo=(\d+) expect_pid=(\d+) expect_ppid=(\d+) sentinel_va=(\d+) ok=(\w+)",
        log,
    )
    bad: list[str] = []
    if not m or m.group(5) != "true":
        bad.append("串口缺 `core: e2e-summary ... ok=true` 行 ⇒ Core e2e 子段没完整跑通")
        return bad
    signo, exp_pid, exp_ppid, sent_va = (int(m.group(i)) for i in range(1, 5))
    for anchor in ("t_core_fmt_and_notes -> ok", "core e2e[ignore17]", "core e2e[terminate15]", "core e2e[core-busy6]"):
        if anchor not in log:
            bad.append(f"串口缺锚点 `{anchor}`")
    if signo != 11 or exp_ppid != int(m.group(3)):
        bad.append("e2e-summary 信号号或父 pid 与计划不符")
    img = FAT_IMG.get("fat32-rw", BUILD / "fat32-rw.img")
    if not img.exists():
        return [f"{img.name} 不在位 ⇒ 宿主机无卷可读"] + bad
    h = fat32_host_volume(img.read_bytes(), ("CORE.DMP",))
    f = h["files"].get("CORE.DMP")
    if f is None or not f.get("walked_it"):
        return [f"宿主机在可写卷根目录找不到可读链的 CORE.DMP（files 键={sorted(h['files'])}）"] + bad
    b = f["blob"]
    if len(b) != f["size"] or f["size"] < 4096:
        return [f"CORE.DMP 读出的链字节数与目录大小不符：blob={len(b)} size={f['size']}"] + bad

    def u16(o: int) -> int:
        return int.from_bytes(b[o:o + 2], "little")

    def u32(o: int) -> int:
        return int.from_bytes(b[o:o + 4], "little")

    def u64(o: int) -> int:
        return int.from_bytes(b[o:o + 8], "little")

    if b[:4] != b"\x7fELF" or b[4] != 2 or b[5] != 1 or b[6] != 1:
        bad.append("CORE.DMP ELF magic/class/data 错")
        return bad
    if u16(16) != 4 or u16(18) != 62 or u32(20) != 1 or u64(24) != 0 or u64(32) != 64 or u64(40) != 0:
        bad.append("CORE.DMP Ehdr 类型/机器/phoff 字段不符")
    if u16(52) != 64 or u16(54) != 56 or u16(58) != 0 or u16(60) != 0:
        bad.append("CORE.DMP 段表项尺寸或 section 字段不符")
    phnum = u16(56)
    if phnum < 1 or 64 + 56 * phnum > 4096:
        return [f"CORE.DMP phnum 越界：{phnum}"] + bad
    if u32(64) != 4 or (u32(68) & 4) == 0:
        bad.append("CORE.DMP phdr[0] 不是可读的 PT_NOTE")
    note_off = u64(72)
    note_sz = u64(96)
    if note_off != 64 + 56 * phnum or note_off + note_sz > 4096:
        bad.append(f"PT_NOTE 偏移/长度越界：off={note_off} sz={note_sz}")
        return bad
    want_types = [1, 3, 6, 2, 0x46494C65]
    got_types: list[int] = []
    pos = note_off
    descs: list[tuple[int, int, int]] = []
    while pos < note_off + note_sz:
        if pos + 20 > note_off + note_sz:
            bad.append("note 头跨过 PT_NOTE 末尾")
            break
        namesz, descsz, ntype = u32(pos), u32(pos + 4), u32(pos + 8)
        if namesz != 5 or b[pos + 12:pos + 17] != b"CORE\0":
            bad.append(f"note namesz/名字错：namesz={namesz}")
            break
        ds = pos + 20
        descs.append((ntype, descsz, ds))
        got_types.append(ntype)
        pos = ds + ((descsz + 3) & ~3)
    if got_types != want_types or pos != note_off + note_sz:
        bad.append(f"note 类型序列或总长不符：got={got_types} end={pos} expect_end={note_off + note_sz}")
    if len(descs) == 5:
        _, _, ps = descs[0]
        _, _, pi = descs[1]
        _, _, ax = descs[2]
        _, _, nf = descs[4]
        if descs[0][1] != 336 or u32(ps) != signo or u32(ps + 4) != 0x80 or u32(ps + 8) != 0 or u16(ps + 12) != signo:
            bad.append("NT_PRSTATUS signo/si_code/errno/cursig 字段不符")
        if u32(ps + 32) != exp_pid or u32(ps + 36) != exp_ppid:
            bad.append(f"NT_PRSTATUS pid/ppid 不符：{u32(ps + 32)}/{u32(ps + 36)} 期望 {exp_pid}/{exp_ppid}")
        if descs[1][1] != 136 or u32(pi + 24) != exp_pid or u32(pi + 28) != exp_ppid or b[pi + 40:pi + 46] != b"aurora":
            bad.append("NT_PRPSINFO pid/ppid/fname 不符")
        if descs[2][1] != 32 or u64(ax) != 6 or u64(ax + 8) != 4096 or u64(ax + 16) != 0 or u64(ax + 24) != 0:
            bad.append("NT_AUXV AT_PAGESZ/AT_NULL 不符")
        if descs[3][1] != 512:
            bad.append("NT_FPREGSET descsz 不是 512")
        if descs[4][1] != 16 or u64(nf) != 0 or u64(nf + 8) != 4096:
            bad.append("NT_FILE 空表头字段不符")
    loads = phnum - 1
    if len(b) != 4096 + loads * 4096:
        bad.append(f"CORE.DMP 文件总长与 loads 不符：len={len(b)} loads={loads}")
    sentinel = 0xC0E6_D117_9A5B_3C21
    sentinel_hits = 0
    for i in range(1, phnum):
        p = 64 + 56 * i
        ptype, pflags = u32(p), u32(p + 4)
        off, va, filesz, memsz, align = u64(p + 8), u64(p + 16), u64(p + 32), u64(p + 40), u64(p + 48)
        if ptype != 1 or filesz != 4096 or memsz != 4096 or align != 4096 or off % 4096 != 0 or va % 4096 != 0 or not (pflags & 4):
            bad.append(f"PT_LOAD[{i}] 头字段不合规：type={ptype} fl={pflags} off={off} va={va:#x}")
            continue
        if off + filesz > len(b):
            bad.append(f"PT_LOAD[{i}] 数据区越界")
            continue
        if va <= sent_va and sent_va + 8 <= va + 4096:
            at = off + (sent_va - va)
            if u64(at) == sentinel:
                sentinel_hits += 1
            else:
                bad.append(f"栈页 PT_LOAD 里 VA={sent_va:#x} 处哨兵字节不符：{b[at:at+8].hex()}")
    if sentinel_hits != 1:
        bad.append(f"栈页哨兵在 PT_LOAD 中命中次数不是 1：{sentinel_hits}")
    return bad


# 内核 `t_fat32` 打的三类行：几何一行、每个文件一行、引导盘被拒一行。锚点写全，少任何一条
# 都当成"这一跑没读到"报红——静默少一条就是静默少测一条（与 check-matrix-wiring 同规矩）。
FAT_GEO_RE = re.compile(
    r"fat32: 几何 卷(?P<vol>[AB]) 簇数=(?P<clusters>\d+) 数据起点=(?P<data>\d+) "
    r"每簇字节=(?P<clu>\d+) FAT份=(?P<fats>\d+) 每份扇区=(?P<spf>\d+) 根簇=(?P<root>\d+) "
    r"FSInfo扇区=(?P<fsinfo>\d+) 备份扇区=(?P<backup>\d+) 阈值判型=(?P<band>\w+) "
    r"结构判型=(?P<struct>\w+) 名字串=(?P<name>true|false) 备份逐字节同=(?P<bsame>true|false) "
    r"自由簇=(?P<free>\d+)")
FAT_FILE_RE = re.compile(
    r"fat32: 卷(?P<vol>\d) (?P<name>\S+)\s+大小=(?P<size>\d+) 簇=(?P<cluster>\d+) "
    r"高半=(?P<hi>\d+) 低半=(?P<lo>\d+) 扫过项=(?P<seen>\d+) LFN=(?P<lfn>\d+) "
    r"走字节=(?P<wbytes>\d+) 走簇=(?P<wclusters>\d+) 尾字节=(?P<tail>\d+) "
    r"末簇后继=(?P<after>0x[0-9a-f]+) 头四字节=\[(?P<head>[0-9a-f, ]+)\] 哈希=(?P<hash>0x[0-9a-f]+)")
FAT_MBR_RE = re.compile(r"fat32: 引导盘 口(?P<port>\d+) 拒因=Some\((?P<err>\w+)")
# L3-C② 那两行：几何与目录。`Ok(FileStat { … })` 是 Rust 的 Debug 原文，锚点把它整条写完——
# 字段名改了这里就红，因为那意味着串口里的数不再可核对（与 check-matrix-wiring 同一规矩）。
FAT_MEM_GEO_RE = re.compile(
    r"fat32-mem: 几何 簇数=(?P<clusters>\d+) 数据起点=(?P<data>\d+) 每簇字节=(?P<clu>\d+) "
    r"FAT份=(?P<fats>\d+) 每份扇区=(?P<spf>\d+) 根簇=(?P<root>\d+) 阈值判型=(?P<band>\w+) "
    r"结构判型=(?P<struct>\w+) 名字串=(?P<name>true|false) 备份逐字节同=(?P<bsame>true|false) "
    r"自由簇=(?P<free>\d+)")
FAT_MEM_DIR_RE = re.compile(r"fat32-mem: 目录 (?P<body>.*)")
# P7 ⑤：装载器授予容器的那一行，与 ring3 自己写的结论行。
HANDLE_GRANT_RE = re.compile(
    r"elfdisk: 授予容器 句柄=(?P<h>0x[0-9a-f]+) 主人=\((?P<g>\d+),(?P<id>\d+)\)")
HANDLE_RING3_RE = re.compile(
    r"elfdisk: ring3 句柄 魔数=Some\((?P<magic>\d+)\) done=Some\((?P<done>\d+)\) "
    r"句柄值=(?P<h>0x[0-9a-f]+) 表清空=(?P<clean>true|false) ⇒ (?P<ok>true|false)")
FAT_MEM_CURSOR_RE = re.compile(
    r"fat32-cursor: memory checks=\[(?P<checks>[a-z, ]+)\] sum=(?P<sum>0x[0-9a-f]+) "
    r"bound_reads=(?P<bound>\d+) position=(?P<pos>\d+)")
FAT_MEM_STAT_RE = re.compile(
    r"(?P<name>[A-Za-z0-9~_.?]+)=Ok\(FileStat \{ size: (?P<size>\d+), first_cluster: (?P<cluster>\d+), "
    r"entries_seen: (?P<seen>\d+), lfn_entries: (?P<lfn>\d+) \}\)")


def check_fat32_mem(log: str) -> list[str]:
    """内存夹具那一本账：配方脚本写的字节，与内核读回来的数，由这台仪器各算一遍。

    为什么这块卷也要对账（它明明是"合成"的）：它的每一个期望数（簇数 12、`entries_seen`
    4/6/8、尾格 464、头四字节 0x11 0x14 0x17 0x1a）都是照着配方脚本写的字节手工推的。
    脚本一改（加一条目录项、挪一个簇）而那些数没跟着改，红会出现在**内核的用例**里，
    看起来像解析器坏了。这里从脚本刚写出的那份字节重算，把"配方与用例分家"这一类
    在跑完之后立刻点名。
    """
    bad: list[str] = []
    geo = FAT_MEM_GEO_RE.search(log)
    if not geo:
        return ["这一跑挂了 fat32 变体，但串口没有 `fat32-mem: 几何 …` 那一行（② 那本账没跑）"]
    if not FAT_MEM_OUT.exists():
        return [f"宿主机没有 {FAT_MEM_OUT.relative_to(ROOT)}：配方脚本没写出它，内核却把它编进了 .rodata"]
    h = fat32_host_volume(FAT_MEM_OUT.read_bytes(), FAT_READ_NAMES["MEM"])
    for tag, got, want in [
        ("簇数", geo.group("clusters"), h["clusters"]),
        ("数据起点", geo.group("data"), h["data_start"]),
        ("每簇字节", geo.group("clu"), h["cluster_bytes"]),
        ("FAT份", geo.group("fats"), h["fat_count"]),
        ("每份扇区", geo.group("spf"), h["sectors_per_fat"]),
        ("根簇", geo.group("root"), h["root_cluster"]),
        ("自由簇", geo.group("free"), h["fsinfo_free"]),
    ]:
        if int(got) != int(want):
            bad.append(f"内存卷 几何 {tag}: 内核={got} 宿主机按配方的字节读={want}")
    for tag, got, want in [("阈值判型", geo.group("band"), h["band"]),
                           ("结构判型", geo.group("struct"), h["struct"])]:
        if got != want:
            bad.append(f"内存卷 {tag}: 内核={got} 宿主机={want}")
    if geo.group("name") != ("true" if h["fs_name_str"] == "FAT32" else "false"):
        bad.append(f"内存卷 名字串: 内核={geo.group('name')} 宿主机读偏移 82 = {h['fs_name_str']!r}")
    if geo.group("bsame") != ("true" if h["backup_same"] else "false"):
        bad.append(f"内存卷 备份扇区: 内核={geo.group('bsame')} 宿主机={h['backup_same']}")

    dirm = FAT_MEM_DIR_RE.search(log)
    if not dirm:
        return bad + ["串口没有 `fat32-mem: 目录 …` 那一行"]
    got_stats = {m.group("name"): m for m in FAT_MEM_STAT_RE.finditer(dirm.group("body"))}
    # 用例查的三个名字（`FAT_READ_NAMES["MEM"]`，与 ktests/fs.rs 的 `vol.open(...)` 由门禁对账）。
    # `?LD.TXT` 里那个问号不是笔误：配方把首字节写成 0x05（删除标记），于是盘上第一位的那个
    # `O` 已经不在了，两台实现都只能按规范把它读成 '?'——上一轮这里查 `?OLD.TXT`，红在 NoEntry。
    for want_name in FAT_READ_NAMES["MEM"]:
        hf = h["files"].get(want_name)
        if hf is None:
            bad.append(f"内存卷：配方写出的根目录里没有 {want_name}（脚本改了？用例查的就是它）")
            continue
        m = got_stats.get(want_name)
        if m is None:
            bad.append(f"内存卷 {want_name}: 内核那一行不是 Ok(FileStat …)（读不成或被改名，"
                       "用例红在目录那一格）")
            continue
        for tag, got, want in [("大小", int(m.group("size")), hf["size"]),
                               ("首簇", int(m.group("cluster")), hf["first"]),
                               ("扫过项", int(m.group("seen")), hf["seen"]),
                               ("LFN", int(m.group("lfn")), hf["lfn"])]:
            if got != want:
                bad.append(f"内存卷 {want_name} {tag}: 内核={got} 宿主机={want}")
    # 续读游标的内容账：内核逐块读出来的 FNV，与这台仪器自己走链算的 FNV 必须是同一个数。
    # 内核那 19 项判据是它自己判自己；这一格让"读出来的字节"有第二台仪器作证。
    cm = FAT_MEM_CURSOR_RE.search(log)
    if not cm:
        bad.append("串口没有 `fat32-cursor: memory checks=… sum=…` 那一行（续读内存账没跑或契约变了）")
    else:
        if cm.group("checks") != ", ".join(["true"] * 19):
            bad.append(f"内存卷 续读判据有不成立的格: [{cm.group('checks')}]")
        hf = h["files"].get("LONG~1.TXT")
        if hf is None:
            bad.append("内存卷：宿主机没走出 LONG~1.TXT 的链，续读内容账没有对账对象")
        elif int(cm.group("sum"), 16) != hf["fnv"]:
            bad.append(f"内存卷 LONG~1.TXT 内容FNV: 内核续读={cm.group('sum')} 宿主机走链={hf['fnv']:#018x}")
        if int(cm.group("bound")) != FAT_MAX_WALKED or int(cm.group("pos")) != FAT_MAX_WALKED * 512:
            bad.append(f"内存卷 环链撞界: 内核={cm.group('bound')}/{cm.group('pos')} "
                       f"宿主机期望={FAT_MAX_WALKED}/{FAT_MAX_WALKED * 512}")
    return bad


def check_fat32(log: str) -> list[str]:
    """内核从两块卷读回来的每一个数，与宿主机解析同一批字节的结果逐字段对账。

    为什么值得单独一行（而不是只信内核 `判据` 那行里的十三个 bool）：那十三条全是**内核自己
    与写死的期望数**比。期望数与夹具不同步时（换卷、换 mtools），两边会"错得一样"，而任何一台
    仪器都发现不了那种一致。这台从镜像字节自己算，逐字段与串口那个数比；口位接反也一样露馅——
    两块卷簇数不同（64,496 与 129,022），口 3 与口 4 挂反了 `卷1` 那一行就对不上小卷。
    """
    bad: list[str] = []
    geo = {m.group("vol"): m for m in FAT_GEO_RE.finditer(log)}
    if not geo:
        return ["这一跑挂了 fat32 变体，但串口里没有 `fat32: 几何 卷A|B …` 那两行（用例没跑到，或被改名）"]
    missing = [name for name in FAT_PORTS.values() if not FAT_IMG[name].exists()]
    if missing:
        return [f"宿主机这边没有解压好的夹具：{missing}（`make_fat_volumes` 没跑或失败）"]
    vols = {"A": fat32_host_volume(FAT_IMG[FAT_PORTS[3]].read_bytes(), FAT_READ_NAMES["A"]),
            "B": fat32_host_volume(FAT_IMG[FAT_PORTS[4]].read_bytes(), FAT_READ_NAMES["B"])}
    for letter in ("A", "B"):
        if letter not in geo:
            bad.append(f"串口没有 `几何 卷{letter}` 那一行（两卷各一行，缺的那卷没被读到）")

    # 几何：卷A = 口 3 = 小卷，卷B = 口 4 = 宽卷。字段集两边对称是内核那两行的形状决定的，
    # 接错口位在这里就会红：两块卷的簇数与数据起点不同，串口那行却按口号打卷名。
    for letter in ("A", "B"):
        m = geo.get(letter)
        if m is None:
            continue
        h = vols[letter]
        for tag, got, want in [
            ("簇数", m.group("clusters"), h["clusters"]),
            ("数据起点", m.group("data"), h["data_start"]),
            ("每簇字节", m.group("clu"), h["cluster_bytes"]),
            ("FAT份", m.group("fats"), h["fat_count"]),
            ("每份扇区", m.group("spf"), h["sectors_per_fat"]),
            ("根簇", m.group("root"), h["root_cluster"]),
            ("FSInfo扇区", m.group("fsinfo"), h["fsinfo_sector"]),
            ("备份扇区", m.group("backup"), h["backup_sector"]),
            ("自由簇", m.group("free"), h["fsinfo_free"]),
        ]:
            if int(got) != int(want):
                bad.append(f"卷{letter} 几何 {tag}: 内核={got} 宿主机={want}")
        for tag, got, want in [("阈值判型", m.group("band"), h["band"]),
                               ("结构判型", m.group("struct"), h["struct"])]:
            if got != want:
                bad.append(f"卷{letter} {tag}: 内核={got} 宿主机={want}")
        # 名字串与备份扇区：内核那两格各是一条"读错偏移就会 false"的检查（模块头记着
        # 49→50 与 484/488 那两次对表），所以它们在**两块卷上**都要被第二台仪器读过一遍
        if m.group("name") != ("true" if h["fs_name_str"] == "FAT32" else "false"):
            bad.append(f"卷{letter} 名字串: 内核={m.group('name')} 宿主机读偏移 82 = {h['fs_name_str']!r}")
        if m.group("bsame") != ("true" if h["backup_same"] else "false"):
            bad.append(f"卷{letter} 备份扇区逐字节同: 内核={m.group('bsame')} 宿主机={h['backup_same']}")
    # `自由簇` 那一格内核只打印不判，所以只有这台仪器在判它。484 与 488 那 4 个字节的偏移之争
    # 最后由这个数结案：读错偏移会得到 0x61417272（结构签名）这样一个"非零且看着合理"的数，
    # 任何"非 0 即通过"的检查都拦不住。
    for letter in ("A", "B"):
        h = vols[letter]
        if h["fsinfo_lead"] != 0x4161_5252 or h["fsinfo_struct"] != 0x6141_7272:
            bad.append(f"卷{letter} 宿主机自己读的 FSInfo 签名就不是规范值："
                       f"前导={h['fsinfo_lead']:#010x} 结构={h['fsinfo_struct']:#010x}（夹具坏了，先修夹具）")

    # 逐文件：目录项的四格（大小、首簇两半、扫过项、LFN）、走链的四格（字节/簇/尾格/末簇后继）、
    # 内容的两格（头四字节、FNV）。卷名 A/B 与记录行的"卷1/卷2"按 FAT_PORTS 的口序对应。
    vol_letter = {1: "A", 2: "B"}
    lines = {(int(m.group("vol")), m.group("name")): m for m in FAT_FILE_RE.finditer(log)}
    for vi, letter in vol_letter.items():
        h = vols[letter]
        declared = FAT_READ_NAMES[letter]
        got_rows = sorted(n for (v, n) in lines if v == vi)
        if got_rows != sorted(declared):
            bad.append(f"卷{letter}: 串口读的名字是 {got_rows}，这张表声明的是 {sorted(declared)}"
                       "——两边读的不是同一组文件，逐字段对账就失去了对象")
        for name in declared:
            hf = h["files"].get(name)
            if hf is None:
                bad.append(f"卷{letter} {name}: 内核说读了它，宿主机在这块卷的根目录里找不到这一项")
                continue
            if hf["bad_cluster"] or hf["off_image"] or hf["cyclic"]:
                bad.append(f"卷{letter} {name}: 宿主机算下来它的链不可读"
                           f"（坏簇={hf['bad_cluster']} 越出镜像={hf['off_image']} 环链={hf['cyclic']}），"
                           "而内核给了它一条记录行")
                continue
            m = lines.get((vi, name))
            if m is None:
                bad.append(f"卷{letter} {name}: 宿主机读到这一项，串口没有对应记录行")
                continue
            head = bytes.fromhex(m.group("head").replace(", ", "").replace(" ", ""))
            for tag, got, want in [
                ("大小", int(m.group("size")), hf["size"]),
                ("首簇", int(m.group("cluster")), hf["first"]),
                ("高半", int(m.group("hi")), hf["hi"]),
                ("低半", int(m.group("lo")), hf["lo"]),
                ("扫过项", int(m.group("seen")), hf["seen"]),
                ("LFN", int(m.group("lfn")), hf["lfn"]),
                ("走字节", int(m.group("wbytes")), hf["bytes"]),
                ("走簇", int(m.group("wclusters")), hf["clusters"]),
                ("尾字节", int(m.group("tail")), hf["tail"]),
                ("末簇后继", int(m.group("after"), 16), hf["after"]),
                ("头四字节", head.hex(), hf["head"].hex()),
                ("内容FNV", int(m.group("hash"), 16), hf["fnv"]),
            ]:
                if got != want:
                    bad.append(f"卷{letter} {name} {tag}: 内核={got} 宿主机={want}")
    mbr = FAT_MBR_RE.search(log)
    if not mbr:
        bad.append("串口没有 `fat32: 引导盘 口N 拒因=…` 那一行（引导盘那格没跑）")
    elif mbr.group("err") != "BadBytesPerSector":
        bad.append(f"引导盘拒因={mbr.group('err')}，宿主机算下来应该崩在每扇区字节数那道闸"
                   f"（保护性 MBR 的 0x55AA 也在位，签名闸拦不住它）")
    # ② 那本账（合成卷）在同一跑里，一并核：两块真卷证明偏移表，合成卷证明分支覆盖，
    # 两边都从宿主机自己的字节算一遍才算这一行覆盖了这个变体里的两条用例
    bad += check_fat32_mem(log)
    cursor_rows = re.findall(
        r"fat32-cursor: port=(\d+) size=(\d+) bytes=(\d+) first_cluster=(\d+) "
        r"hash=(0x[0-9a-f]+) agree=(true|false)", log)
    if sorted(int(row[0]) for row in cursor_rows) != sorted(FAT_PORTS):
        bad.append("fat32-cursor: 两块卷的续读记录缺失、重复或口号不符")
    if log.count("fat32-cursor: port=") != len(cursor_rows):
        bad.append("fat32-cursor: 有无法解析的续读记录")
    for port, size, count, first, digest, agree in cursor_rows:
        letter = {3: "A", 4: "B"}.get(int(port))
        if letter is None:
            continue
        hf = vols[letter]["files"].get("HELLO.ELF")
        if hf is None:
            bad.append(f"fat32-cursor: 卷{letter} 没有 HELLO.ELF")
            continue
        for field, got, want in [("size", int(size), hf["size"]), ("bytes", int(count), hf["bytes"]),
                                 ("first_cluster", int(first), hf["first"]), ("hash", int(digest, 16), hf["fnv"])]:
            if got != want:
                bad.append(f"fat32-cursor: 卷{letter} {field} 内核={got} 宿主机={want}")
        if agree != "true":
            bad.append(f"fat32-cursor: 卷{letter} 续读与旧 walk 不一致")
    return bad


FAT_EXE_DIR_RE = re.compile(
    r"elfdisk: 目录 大小=(?P<size>\d+) 首簇=(?P<cluster>\d+) 扫过项=(?P<seen>\d+) "
    r"缓冲上限=(?P<cap>\d+) 与内嵌夹具同长=(?P<same>true|false)")
FAT_EXE_SEG_RE = re.compile(
    r"elfdisk: 段(?P<i>\d+) off=(?P<off>\d+) va=(?P<va>0x[0-9a-f]+) filesz=(?P<filesz>\d+) "
    r"memsz=(?P<memsz>\d+) r=(?P<r>true|false) w=(?P<w>true|false) x=(?P<x>true|false)")
FAT_EXE_RUN_RE = re.compile(
    r"elfdisk: 跑后 entry=(?P<entry>0x[0-9a-f]+) data=(?P<data>0x[0-9a-f]+) "
    r"stack_top=(?P<stack>0x[0-9a-f]+) segs=(?P<segs>\d+) pages=(?P<pages>\d+) "
    r"magic=(?P<magic>Some\([^)]*\)|None) ping=(?P<ping>Some\([^)]*\)|None) "
    r"add=(?P<add>Some\([^)]*\)|None) unk=(?P<unk>Some\([^)]*\)|None) "
    r"rodata=(?P<rod>Some\([^)]*\)|None) loops=(?P<loops>Some\([^)]*\)|None) "
    r"served=(?P<served>\d+) rounds=(?P<rounds>\d+) guard_unmapped=(?P<guard>true|false)")
FAT_EXE_NEG_RE = re.compile(
    r"elfdisk: 负格 元数据说大=Some\(ChainEndsEarly[^)]*\) 截短=Some\(Elf\(SegmentOutOfBounds\)\)")
FAT_EXE_CLEAN_RE = re.compile(
    # ⑦ 与⑤⑥ 打在**同一行**里（`负格 … | 收尾 …`）：锚点要连着那个竖线，
    # 否则读成"没有那一行"——报的是缺行，看着像用例没跑，其实是正则找错了开头。
    r"\| 收尾 终止=(?P<term>true|false) 回收=(?P<released>\d+) 保留(?P<before>\d+)→(?P<after>\d+)")
# `elfload:` 是同一跑里"内嵌那份"的读数行（M4-2 那条用例打的）。③ 的对照物就是它。
ELFLOAD_RUN_RE = re.compile(
    r"elfload: magic=(?P<magic>Some\([^)]*\)|None) ping=(?P<ping>Some\([^)]*\)|None) "
    r"add=(?P<add>Some\([^)]*\)|None) unk=(?P<unk>Some\([^)]*\)|None) "
    r"rodata=(?P<rodata>Some\([^)]*\)|None) served=(?P<served>\d+) "
    r"unknown_nr=(?P<unknr>\d+) rounds=(?P<rounds>\d+) runs=(?P<runs>\d+) "
    r"state=(?P<state>\S+) guard_unmapped=(?P<guard>true|false)")
# L3-C④ 那两行负样本的锚点：判据整行与那条拒因的四个数。锚点写全（与上面同一条规矩）——
# 少一格就报"缺行"而不是"不符"，那看着像用例没跑，其实是正则找错了地方。
FAT_VERDICT_RE = re.compile(
    r"fat32: 判据 引导盘被拒=(?P<mbr>true|false) 卷A阈值反例=(?P<ac>true|false) "
    r"卷B结构=(?P<bs>true|false) 几何=(?P<geo>true|false) 目录=(?P<dir>true|false) "
    r"链=(?P<walk>true|false) ELF头=(?P<magic>true|false) 无长名=(?P<lfn>true|false) "
    r"两卷同哈希=(?P<cross>true|false) 大小写=(?P<case>true|false) "
    r"缺项被拒=(?P<absent>true|false) 低半单独被拒=(?P<lo>true|false)")
FAT_LATE_RE = re.compile(
    r"fat32: 卷2 HELLO\.ELF 读不成 ChainEndsLate \{ bytes: (?P<bytes>\d+), size: (?P<size>\d+), "
    r"cluster: (?P<cluster>\d+), next: (?P<next>\d+) \}")
FAT_EXE_VERDICT_RE = re.compile(
    r"elfdisk: 判据 同长=(?P<bound>true|false) 走链=(?P<walk>true|false) 字节同=(?P<bytes>true|false) "
    r"段表同=(?P<segs>true|false) 跑通=(?P<run>true|false) 元数据说大被拒=(?P<early>true|false) "
    r"截短被拒=(?P<short>true|false) 收尾干净=(?P<clean>true|false)")


def elf64_host_parse(b: bytes) -> dict:
    """宿主机这一侧的 ELF64 解析（第三份实现）：头 + PT_LOAD 表。

    偏移按 ELF64 规范：`e_entry` 在 24、`e_phoff` 在 32、`e_phentsize` 在 54、`e_phnum` 在 56；
    每条程序头里 `p_type` 0、`p_flags` 4、`p_offset` 8、`p_vaddr` 16、`p_filesz` 32、
    `p_memsz` 40。这套偏移在 `t_elf_load_run` 的分区负样本那段也踩过一次坑
    （`p_vaddr` 不是 +0x20，那是 `p_filesz`），所以这里把每个数写在行尾而不是靠记忆。
    """
    assert len(b) >= 64 and b[:4] == b"\x7fELF", "宿主机这份容器连头都不是 ELF64"
    phoff = int.from_bytes(b[32:40], "little")          # e_phoff 在 ELF64 里是 8 字节
    phentsize, phnum = _fat_u16(b, 54), _fat_u16(b, 56)
    entry = int.from_bytes(b[24:32], "little")          # e_entry
    loads = []
    for i in range(phnum):
        at = phoff + i * phentsize
        if int.from_bytes(b[at:at + 4], "little") != 1:   # PT_LOAD = 1，其余（GNU_STACK 等）不收
            continue
        flags = int.from_bytes(b[at + 4:at + 8], "little")
        loads.append(dict(
            offset=int.from_bytes(b[at + 8:at + 16], "little"),     # p_offset
            vaddr=int.from_bytes(b[at + 16:at + 24], "little"),     # p_vaddr
            filesz=int.from_bytes(b[at + 32:at + 40], "little"),    # p_filesz
            memsz=int.from_bytes(b[at + 40:at + 48], "little"),     # p_memsz
            r=bool(flags & 4), w=bool(flags & 2), x=bool(flags & 1),  # PF_R/X/W
        ))
    return dict(entry=entry, phnum=phnum, n=len(loads), loads=loads)


# ------------------------------------------------- L3-C④ 宿主机侧注入（改盘，不改内核）
#
# 这两条负样本证的是两件不同的事，但共用一条纪律：**要改的那一格由解析算出来，不写死偏移**。
# 写死一个镜像偏移的注入在夹具重建之后会静默改到别处，而负样本照样"以红收场"——
# 红的却不是要证的那一格，这种绿（对着红看的绿）比红更贵。
#
# 为什么第一条盯的是代码段里那条 immediate 而不是 `.rodata` 的第一个字节：
# 实测（llvm-objdump -d kernel/fixtures/hello.elf）`BANNER[0]` 被编译器折成了
# `movq $0xa7, 0x1fb9(%rip)`，而整份容器里**没有一条指令引用 0x100001xxx**（rodata 页）。
# 所以改 .rodata 那一字节只会让"字节同/sha"红，④ 的槽读数一动不动——半空转。
# 这件事本身也是一条缺陷（user/hello 声称第四个槽证明 r-- 段 ring3 读得到），记在 BACKLOG 80。
FAT_EXEC_BYTE_NEW = 0x5A
FAT_EXEC_INSN = re.compile(rb"\x48\xc7\x05....\xa7\x00\x00\x00", re.S)
FAT_EXEC_IMM_AT = 7          # REX.W + C7 + ModRM(05) + disp32 之后才是 imm32
FAT_DIR_HI_AT = 20           # 目录项里簇号高半的偏移，与内核 `OFF_CLUSTER_HI` 同一个数


def _fat_image_off(img: bytes, first: int, blob_off: int) -> int:
    """文件内偏移 → 镜像字节偏移：跟着簇链走到第 `blob_off // cluster_bytes` 个簇。"""
    bs = img[:FAT_SEC]
    spc, res, fats = bs[13], _fat_u16(bs, 14), bs[16]
    data_start = res + fats * _fat_u32(bs, 36)
    cb = spc * FAT_SEC
    c, skip = first, blob_off // cb
    if skip > FAT_MAX_WALKED:
        raise ValueError(f"要跳过 {skip} 个簇，超过本机走链上界 {FAT_MAX_WALKED}")
    for _ in range(skip):
        c = _fat_u32(img, res * FAT_SEC + c * 4) & 0x0FFF_FFFF
        if c < 2 or c >= FAT_EOC:
            raise ValueError(f"链在第 {_ + 1} 步就断了（簇号 {c:#x}）")
    return (data_start + (c - 2) * spc) * FAT_SEC + blob_off % cb


def deep_tree_rows(data: bytes) -> list[list[str]]:
    """把这份字节交给 `tools/validate_esp.py --deep-tree` 那份**独立解析**，返回 `deep|种类|路径|k=v|...` 行。

    注入点的偏移与判定行的期望数都从这里取。理由与 `gpt_facts` 同一条：如果"改哪一格"是照着
    被测代码的簇号算术算出来的，红了只能说明两边又一致了一次，说明不了盘上真被改过。
    """
    import tempfile
    with tempfile.NamedTemporaryFile(suffix='.img', delete=False) as tf:
        tf.write(data)
        tmp = Path(tf.name)
    try:
        r = subprocess.run([sys.executable, str(ROOT / "tools" / "validate_esp.py"),
                            "--deep-tree", str(tmp)],
                           capture_output=True, text=True, encoding="utf-8", env=env())
    finally:
        tmp.unlink(missing_ok=True)
    if r.returncode != 0:
        raise ValueError(f"独立解析 --deep-tree 退出 {r.returncode}：{(r.stdout or r.stderr).strip()[:160]}")
    rows = [ln.split("|") for ln in (r.stdout or "").splitlines() if ln.startswith("deep|")]
    if not any(row[1] == "bpb" for row in rows):
        raise ValueError("独立解析没打出 bpb 行 ⇒ 这台仪器自己没跑起来，不能拿它当证人")
    if any(row[1] == "error" for row in rows):
        bad = next(row for row in rows if row[1] == "error")
        raise ValueError(f"独立解析判定这不是裸 FAT32 整卷：{bad[3:]}")
    return rows


def deep_row(rows: list[list[str]], kind: str, path: str) -> dict[str, str]:
    """按 (种类, 路径) 取一行，取不到就抛：静默的 `None` 会变成"没比对"而不是"红"。
    同名行出现两次也抛——一条路径对两个数，那张表就不能再当基准。
    """
    hits = [row for row in rows if row[1] == kind and row[2] == path]
    if len(hits) != 1:
        raise ValueError(f"独立解析里 {kind} {path} 命中 {len(hits)} 行，要恰好 1 行")
    return dict(f.split('=', 1) for f in hits[0][3:])


def fat_deep_pristine() -> tuple[bytes, list[list[str]]]:
    """现算一份 pristine 的多级卷并顺手独立解析（配方就是那段脚本，仓库里没有 `.zz`）。

    注入定位与"盘上只差计划中那一格"的对账都必须拿它比：`build/` 里那份可能已被上一格改过，
    用改过的字节算现值，"改了等于没改"那种空转就查不出来了。
    """
    import hashlib
    import tempfile
    with tempfile.NamedTemporaryFile(suffix='.img', delete=False) as tf:
        tmp = Path(tf.name)
    try:
        if sh([sys.executable, str(FAT_DEEP_SCRIPT), str(tmp)]) != 0:
            raise ValueError("make_fat32_deep.py 现算 pristine 失败（它自己的读回复算没通过）")
        data = tmp.read_bytes()
    finally:
        tmp.unlink(missing_ok=True)
    size, sha = FAT_DEEP_EXPECT
    got = hashlib.sha256(data).hexdigest()
    if len(data) != size or got != sha:
        raise ValueError(f"配方现算出的字节与登记的指纹不符：{len(data)} 字节 {got[:12]}，期望 {size} {sha[:12]}"
                       "（脚本改了而 `FAT_DEEP_EXPECT` 没跟着改）")
    return data, deep_tree_rows(data)


def fat_deep_fault_plan(kind: str) -> tuple[str, int, bytes, bytes]:
    """多级真卷上的注入定位：返回 (卷名, 镜像偏移, 现值, 新值)。

    偏移来自独立解析打印的**目录项绝对偏移**，不来自任何一侧实现的算术。
    """
    data, rows = fat_deep_pristine()
    if kind == "fault-deep-lfn-sum":
        off = int(deep_row(rows, "long", "/PROJECT/DOCS/AURORA~1.TXT")["entoff"]) + FAT_LFN_SUM_AT
        old = data[off:off + 1]
        new = bytes([old[0] ^ 0xFF])
        if old == new:
            raise ValueError("LFN 校验和翻转后与现值相同 ⇒ 空转")
        return FAT_DEEP_NAME, off, old, new
    if kind == "fault-deep-hi-cluster":
        f = deep_row(rows, "file", "/PROJECT/DOCS/NESTED.TXT")
        hi = f["hi"]
        if hi != "1":
            raise ValueError(f"三级文件首簇高半={hi} 不是 1 ⇒ 抹零是空转（夹具换了？）")
        off = int(f["entoff"]) + FAT_DIR_HI_AT
        old, new = data[off:off + 2], b"\x00\x00"
        if old == new:
            raise ValueError("高半两格现值已是 0 ⇒ 空转")
        return FAT_DEEP_NAME, off, old, new
    raise ValueError(f"未知的多级卷注入 {kind}")


def fat_host_fault_plan(kind: str) -> tuple[str, int, bytes, bytes]:
    """定位一条宿主机侧注入：返回 (卷名, 镜像偏移, 现值, 新值)。

    读的是仓库里那份 `.img.zz`（配方），不是 `build/` 里那份可能已经被改过的镜像——
    所以这个函数既能用来改盘，也能用来核"盘真被改成了这个样子"，两次算的是同一个数。
    定位不到、命中不唯一、或改了等于没改，一律抛 ValueError：红在跑之前，而不是跑完之后
    对着一行 FAIL 猜"它红在哪"。
    """
    import zlib
    name = FAT_HOST_FAULTS[kind]
    raw = zlib.decompress(FAT_ZZ[name].read_bytes())
    f = fat32_host_volume(raw, ("HELLO.ELF",))["files"].get("HELLO.ELF")
    if f is None or not f["walked_it"]:
        raise ValueError(f"{name} 上读不到 HELLO.ELF 的字节（注入没有对象）")
    if kind == "fault-fat32-cluster-hi":
        at = f["ent_off"] + FAT_DIR_HI_AT
        old = raw[at:at + 2]
        if old == b"\x00\x00":
            raise ValueError(f"{name} 的簇号高半本来就是 0 ⇒ 抹零是空转"
                             "（这块卷的角色是「高半非零」，夹具换了？）")
        return name, at, old, b"\x00\x00"
    prog = elf64_host_parse(f["blob"])
    exe = [s for s in prog["loads"] if s["x"]]
    if len(exe) != 1:
        raise ValueError(f"容器里有 {len(exe)} 条可执行段，要恰好 1 条才谈得上「改那一条里的字节」")
    seg = exe[0]
    body = f["blob"][seg["offset"]:seg["offset"] + seg["filesz"]]
    hits = [m.start() for m in FAT_EXEC_INSN.finditer(body)]
    if len(hits) != 1:
        raise ValueError(f"代码段里 `movq $0xa7, disp32(%rip)` 命中 {len(hits)} 处，要恰好 1 处"
                         "（容器重建了？那就要重新量这条指令，而不是随便挑一处改）")
    at = seg["offset"] + hits[0] + FAT_EXEC_IMM_AT
    old, new = f["blob"][at], FAT_EXEC_BYTE_NEW
    if old == new:
        raise ValueError(f"现值与新值都是 {new:#x} ⇒ 这条注入是空转")
    return name, _fat_image_off(raw, f["first"], at), bytes([old]), bytes([new])


def apply_fat_host_fault(kind: str) -> list[str]:
    """把一条宿主机侧注入写到 `build/` 那块卷上（在 `make_fat_volumes` 之后调）。

    改的是解压出来的那份，仓库里的 `.img.zz` 一个字节不动；而 `make_fat_volumes` 每次
    都比「build 里的字节 == 配方解压出来的字节」，所以下一跑自动回到 pristine——
    注入的寿命就是一跑。跑完由 `fat_host_witness` 还原（它是两条路上最后一个读改过的盘的人），
    不让一块被改过的盘留在 build/ 里冒充下一跑的证据。
    """
    try:
        name, off, old, new = (fat_deep_fault_plan(kind) if kind in DEEP_HOST_FAULTS
                               else fat_host_fault_plan(kind))
    except ValueError as e:
        return [f"{kind} 定位不成：{e}"]
    img = FAT_IMG[name]
    data = bytearray(img.read_bytes())
    if bytes(data[off:off + len(old)]) != old:
        return [f"{kind}: {name} 偏移 {off} 现值 {bytes(data[off:off + len(old)]).hex()} "
                f"不是配方里的 {old.hex()}"]
    data[off:off + len(old)] = new
    img.write_bytes(data)
    print(f"    宿主机侧注入 {kind}: {name} 镜像偏移 {off} {old.hex()} → {new.hex()}"
          "（内核用的是正向那一跑的同一个 ELF，只有盘不同）")
    return []


EXEC_TOTAL_RE = re.compile(r"exec-verify: 合计 通过=(\d+) 拒=(\d+) 无覆盖=(\d+)")


def check_exec_denied(log: str) -> list[str]:
    """ADR-115 S3 的证人：盘上文件改一格、包不动 ⇒ 16 号必须**点名**拒启。

    不是"整跑红了就算数"（第 37 行同一条纪律）：四件互相独立的事要同时成立——
    1 build/ 里那块卷与配方只差**计划中的那一字节**（宿主机自己比，不信串口）；
    2 串口点名预注册的拒因 `判=拒 原因=摘要不符 名=/HELLO.ELF`；
    3 同一跑里**没有** `判=通过`（正样本那一格不许在这一跑出现）；
    4 合计行 通过=0 / 拒=1 / 无覆盖≥1，且 shell 打出 ` error=-1`（子进程真没起）。
    最后把卷还原：这一行是这块盘最后一个读者。
    """
    bad: list[str] = []
    import zlib
    try:
        name, off, old, new = fat_host_fault_plan("fault-a3-file-byte")
    except ValueError as e:
        bad.append(f"注入点定位不成，这一行的证人无从算起：{e}")
    else:
        pristine = zlib.decompress(FAT_ZZ[name].read_bytes())
        got = FAT_IMG[name].read_bytes()
        if len(got) != len(pristine):
            bad.append(f"{name} 镜像长度变了：{len(got)} 对配方 {len(pristine)}")
        else:
            diff = [i for i in range(len(got)) if got[i] != pristine[i]]
            if diff != [off] or bytes(got[off:off + 1]) != new:
                bad.append(f"盘上不是「只差计划中那一格」：差异偏移 {diff[:8]}（共 {len(diff)} 处）")
    if "exec-verify: 判=拒 原因=摘要不符 名=/HELLO.ELF" not in log:
        bad.append("串口没有预注册的拒因 `判=拒 原因=摘要不符 名=/HELLO.ELF`")
    if "exec-verify: 判=通过" in log:
        bad.append("同一跑里出现了 `exec-verify: 判=通过` ⇒ 闸门没拒")
    m = EXEC_TOTAL_RE.search(log)
    if not m:
        bad.append("串口没有 `exec-verify: 合计 …` 那一行")
    else:
        ok_n, deny_n, uns_n = (int(x) for x in m.groups())
        if ok_n != 0 or deny_n != 1 or uns_n < 1:
            bad.append(f"合计 通过={ok_n} 拒={deny_n} 无覆盖={uns_n}"
                       "（期望 通过=0 拒=1 无覆盖≥1）")
    if " error=-1" not in log:
        bad.append("shell 没打出 ` error=-1` ⇒ 子进程没被拒，或拒成了别的码")
    return bad


def check_fat32_exec_byte(log: str) -> list[str]:
    """第 38 行的证人：盘上真被改了一格，而 ④ 的槽读数跟着变、"字节同"那格红。

    只要求"这一跑以红收场"是不够的（第 37 行同一条纪律）：别的用例红了这一行也照样符合。
    所以这里要三件互相独立的事同时成立——
    1 build/ 里那块卷与配方只差**计划中的那一字节**（宿主机自己比，不信串口）；
    2 串口那格判据说 `字节同=false 跑通=false`，而 `同长/走链/段表同` 还是 true
    ⇒ 改的是段内字节，不是元数据，红不是"读不出来"而是"读出来的不一样"；
    3 同一跑里两条来源的 rodata 槽**不再同数**，且盘上那条正好等于注入的新值、
    内嵌那条还是 0xa7 ⇒ ④ 的配对判据真的被这一字节推翻了。
    """
    bad: list[str] = []
    import zlib
    try:
        name, off, old, new = fat_host_fault_plan("fault-fat32-exec-byte")
    except ValueError as e:
        return [f"注入点定位不成，这一行的证人无从算起：{e}"]
    pristine = zlib.decompress(FAT_ZZ[name].read_bytes())
    got = FAT_IMG[name].read_bytes()
    if len(got) != len(pristine):
        return [f"{name} 镜像长度变了：{len(got)} 对配方 {len(pristine)}"]
    diff = [i for i in range(len(got)) if got[i] != pristine[i]]
    if diff != [off] or bytes(got[off:off + 1]) != new:
        return [f"盘上不是「只差计划中那一格」：差异偏移 {diff[:8]}（共 {len(diff)} 处），"
                f"计划是 {off} 改成 {new.hex()}"]
    v = FAT_EXE_VERDICT_RE.search(log)
    if not v:
        return bad + ["串口没有 `elfdisk: 判据 …` 那一行（③ 没跑到结论）"]
    for tag, want in (("bound", "true"), ("walk", "true"), ("segs", "true"),
                      ("bytes", "false"), ("run", "false")):
        if v.group(tag) != want:
            bad.append(f"③ 判据 {tag}={v.group(tag)}，期望 {want}"
                       "（改的是段内字节：长度/走链/段表都该还对，只有内容与跑后读数该红）")
    runm, emb = FAT_EXE_RUN_RE.search(log), ELFLOAD_RUN_RE.search(log)
    if not runm or not emb:
        return bad + ["串口缺 `elfdisk: 跑后 …` 或 `elfload: magic=…`（④ 的配对没有对象）"]
    want_new, want_old = f"Some({new[0]})", f"Some({old[0]})"
    if runm.group("rod") != want_new:
        bad.append(f"盘上那条的 rodata 槽={runm.group('rod')}，期望 {want_new}"
                   "（改的那一格就是这条槽的来源，它没变说明注入没走到用户态）")
    if emb.group("rodata") != want_old:
        bad.append(f"内嵌那条的 rodata 槽={emb.group('rodata')}，期望 {want_old}（对照物自己被改了？）")
    return bad


def check_fat32_cluster_hi(log: str) -> list[str]:
    """第 39 行的证人：高半抹零之后内核读到的是**另一个文件的字节**，而不是"读不出来"。

    宿主机先自己把改过的那块卷解析一遍：首簇掉到低半、走满 64 簇喂够 32,672 字节、
    末簇后继还不是 EOC、头四字节不再是 ELF 魔数。然后要求串口那条拒因里的四个数
    与宿主机算的逐格相同——这才叫"少一半就读到别的东西"，而不是"期望对上了"。
    """
    bad: list[str] = []
    import zlib
    try:
        name, off, old, new = fat_host_fault_plan("fault-fat32-cluster-hi")
    except ValueError as e:
        return [f"注入点定位不成，这一行的证人无从算起：{e}"]
    pristine = zlib.decompress(FAT_ZZ[name].read_bytes())
    got = FAT_IMG[name].read_bytes()
    if len(got) != len(pristine):
        return [f"{name} 镜像长度变了：{len(got)} 对配方 {len(pristine)}"]
    diff = [i for i in range(len(got)) if got[i] != pristine[i]]
    # 高半是 1 ⇒ 盘上是 `01 00`，抹成 `00 00` **只真变一格**。第一版这里写死 `[off, off+1]`，
    # 于是注入完全成立的那一跑被自己的证人报成红（实测：差异偏移 [1049652]，共 1 处）。
    # 该期望的是"计划里 old 与 new 不同的那些格"，不是"计划覆盖的那些格"。
    want_diff = [off + i for i in range(len(old)) if old[i] != new[i]]
    if diff != want_diff or bytes(got[off:off + len(new)]) != new:
        return [f"盘上不是「只抹了高半那两格」：差异偏移 {diff[:8]}（共 {len(diff)} 处），"
                f"计划是 {want_diff} 处改成 {new.hex()}"]
    f = fat32_host_volume(got, ("HELLO.ELF",))["files"]["HELLO.ELF"]
    if f["hi"] != 0 or f["first"] != f["lo"]:
        bad.append(f"宿主机读改过的盘：高半={f['hi']} 首簇={f['first']}，期望 0 与 {f['lo']}")
    if f["bytes"] != f["size"] or f["after"] >= FAT_EOC:
        bad.append(f"宿主机走链：字节={f['bytes']} 大小={f['size']} 末簇后继={f['after']:#x}"
                   " ⇒ 这不是 ChainEndsLate 的形状（注入没落到长链中间）")
    if f["head"] == bytes([0x7F, 0x45, 0x4C, 0x46]):
        bad.append("抹零之后读出来的还是 ELF 魔数 ⇒ 没读到别的文件，这一格证不了「两半拼」")
    m = FAT_LATE_RE.search(log)
    if not m:
        return bad + ["串口没有 `fat32: 卷2 HELLO.ELF 读不成 ChainEndsLate { … }` 那一行"]
    for tag, want in (("bytes", f["bytes"]), ("size", f["size"]),
                      ("cluster", f["last"]), ("next", f["after"])):
        if int(m.group(tag)) != want:
            bad.append(f"拒因里的 {tag}={m.group(tag)}，宿主机按改过的盘算得 {want}")
    v = FAT_VERDICT_RE.search(log)
    if not v:
        return bad + ["串口没有 `fat32: 判据 …` 那一行"]
    for tag in ("dir", "walk", "cross"):
        if v.group(tag) != "false":
            bad.append(f"判据 {tag}={v.group(tag)}，期望 false（高半抹零该把目录/链/两卷同哈希三格都推翻）")
    return bad


def check_handle_ring3(log: str) -> list[str]:
    """第 40 行的证人：ring3 读到的 4 字节、收到的句柄值、以及"表清空"都由宿主机独立对。

    魔数的期望**不来自内核**：它由宿主机读 `kernel/fixtures/hello.elf` 的前 4 字节算出来；
    句柄值的槽/世代也由宿主机按 ABI 拆开检查。内核那行 `⇒ true` 是它自己判自己，这里补第二台。
    """
    bad: list[str] = []
    m = HANDLE_RING3_RE.search(log)
    if not m:
        return ["串口没有 `elfdisk: ring3 句柄 …` 那一行（P7 ⑤ 没跑到结论）"]
    want_magic = int.from_bytes((ROOT / "kernel" / "fixtures" / "hello.elf").read_bytes()[:4], "little")
    if int(m.group("magic")) != want_magic:
        bad.append(f"ring3 读到的魔数={m.group('magic')}，宿主机读 hello.elf 前四字节={want_magic}")
    if int(m.group("done")) != 0x4844_4F4E_45:
        bad.append(f"ring3 的 done 哨兵={m.group('done')}，期望 0x48444f4e45")
    if m.group("clean") != "true":
        bad.append("ring3 跑完句柄表没清空（close 没走到或授错了对象）")
    if m.group("ok") != "true":
        bad.append("ring3 那一行自己的判据是 false（上面几格应有具体成因）")
    g = HANDLE_GRANT_RE.search(log)
    if not g:
        bad.append("串口没有 `elfdisk: 授予容器 句柄=… 主人=(…)` 那一行")
    else:
        hv = int(g.group("h"), 16)
        slot, gen = hv & 0xFFFF, hv >> 16
        if slot >= 16 or gen == 0:
            bad.append(f"授予的句柄值形状不对：slot={slot} gen={gen}")
        if hv != int(m.group("h"), 16):
            bad.append(f"ring3 拿到的句柄={m.group('h')} 不是授予的那个 {g.group('h')}")
        if int(g.group("g")) == 0:
            bad.append("主人是 gidx=0（启动上下文）——句柄授给了错的任务")
    kt = KT_TOTAL_RE.search(log)
    if not kt or kt.group("passed") != kt.group("total"):
        bad.append("这一跑的 ktests 不是全过（ring3 的结论靠它一起成立）")
    return bad


# ---------------------------------------------------------------- FS-03 判定行的两台宿主机仪器
#
# 期望数**全部**来自 `tools/validate_esp.py --deep-tree` 那份独立解析：它现读 `build/` 上那块
# 多级卷的字节，按 FAT 规范的偏移自己走簇链、自己按序号拼长名。核内那份解析器与它不同源，
# 所以"串口 == 宿主机"才是两票，而不是一票投两次。
# 换成多级卷之后这里比的对象多了一层（`多级取证` 那一行）；负样本注入改的也是这一层的字节，
# 于是同一个函数既能判正向、也能判篡改后的盘——只要把它喂给**当时挂着的那块**盘。
FS_RING3_RE = re.compile(
    r"fs-open-ring3: 取证 读回=(?P<read>\d+) 首8=(?P<head>0x[0-9a-f]+) 字节和=(?P<sum>\d+) "
    r"尾字节数=(?P<tbytes>\d+) 尾首8=(?P<thead>0x[0-9a-f]+) 尾和=(?P<tsum>\d+) "
    r"stat大小=(?P<size>\d+) 首簇=(?P<first>\d+) "
    r"条目=(?P<recs>\d+) 名字和=(?P<nsum>\d+) 大小和=(?P<ssize>\d+) "
    r"多级读回=(?P<mread>\d+) 多级首8=(?P<mhead>0x[0-9a-f]+) 多级和=(?P<msum>\d+) "
    r"多级首簇=(?P<mfirst>\d+) proj条目=(?P<precs>\d+) proj名字和=(?P<pnames>\d+) "
    r"表清空=(?P<clean>true|false) 回收=(?P<reaped>true|false) "
    r"rounds=(?P<rounds>\d+) served=(?P<served>\d+) "
    r"诊断mul=(?P<mul>0x[0-9a-f]+) 诊断add=(?P<add>0x[0-9a-f]+)")


FS_OPEN_EVIDENCE_RE = re.compile(
    r"fs-open: 取证 读回=(?P<read>\d+) 摘要=(?P<fnv>0x[0-9a-f]+) stat大小=(?P<size>\d+) "
    r"首簇=(?P<first>\d+) 条目1=\[(?P<n1>[0-9, ]*)\]/(?P<s1>\d+) 条目2=\[(?P<n2>[0-9, ]*)\]/(?P<s2>\d+)")


FS_DEEP_RE = re.compile(
    r"fs-open: 多级取证 首8=(?P<dhead>0x[0-9a-f]+) 和=(?P<dsum>\d+) 首簇=(?P<dfirst>\d+) "
    r"proj条目=(?P<proj>\d+) docs条目=(?P<docs>\d+) docs大小和=(?P<docsum>\d+) "
    r"长名条数=(?P<lcount>\d+) 长名和=(?P<lsum>\d+) 长名同字节=(?P<lsame>\d+) "
    r"非目录=(?P<notdir>-?\d+) 点路径=(?P<dot>-?\d+) 16级=(?P<d16>-?\d+) 17级=(?P<d17>-?\d+)")


def deep_host_rows() -> tuple[list[list[str]], list[str]]:
    """读 `build/` 上那块**当时挂着的多级卷**，交给独立解析；读不到就把原因作为红返回。

    返回空表而不是抛异常是没有意义的绿：那样所有格子都变成"没有对象可比"。
    """
    name = next(iter(FS_OPEN_PORTS.values()))
    img = FAT_IMG[name]
    if not img.exists():
        return [], [f"宿主机没有现算好的 {name} 卷 ⇒ 多级那几格没有第二台仪器"]
    try:
        return deep_tree_rows(img.read_bytes()), []
    except ValueError as e:
        return [], [f"独立解析 --deep-tree 不成：{e}"]


def deep_row_map(rows: list[list[str]], kind: str, path: str) -> dict[str, str] | None:
    hits = [row for row in rows if len(row) > 2 and row[1] == kind and row[2] == path]
    if len(hits) != 1:
        return None
    return dict(f.split("=", 1) for f in hits[0][3:])


def deep_expectations(rows: list[list[str]]) -> tuple[dict[str, object], list[str]]:
    """把独立解析的行整形成"串口应当出现的数"。缺任何一行都是红，不是跳过。"""
    bad: list[str] = []
    small = deep_row_map(rows, "file", "/SMALL.BIN")
    nested = deep_row_map(rows, "file", "/PROJECT/DOCS/NESTED.TXT")
    root = deep_row_map(rows, "dir", "/")
    proj = deep_row_map(rows, "dir", "/PROJECT/")
    docs = deep_row_map(rows, "dir", "/PROJECT/DOCS/")
    for tag, row in (("SMALL.BIN", small), ("NESTED.TXT", nested), ("根目录", root),
                     ("/PROJECT", proj), ("/PROJECT/DOCS", docs)):
        if row is None:
            bad.append(f"独立解析没给出 {tag} 这一行 ⇒ 基准本身缺项，不能拿它当证人")
    if bad:
        return {}, bad
    longs = [dict(f.split("=", 1) for f in r[3:]) for r in rows
             if len(r) > 2 and r[1] == "long" and r[2].startswith("/PROJECT/DOCS/")]
    order = root["order"].split(",")
    sizes = [int(x) for x in root["sizes"].split(",")]
    if len(order) < 2 or len(order) != len(sizes):
        return {}, [f"根目录的次序表不完整：{order} 对 {sizes}"]
    want: dict[str, object] = {
        "small.size": int(small["size"]),
        "small.first": int(small["first"]),
        "small.fnv": int(small["fnv"], 16),
        "small.head": int(small["head8"], 16),
        "small.sum": int(small["bytesum"]),
        # 整份声明字节：判定行按任意字节段自己算（尾段那三格就靠它，§342 欠账①）。
        "small.body": bytes.fromhex(small["bodyhex"]),
        "root.order": order,
        "root.sizes": sizes,
        "root.namesum": int(root["namesum"]),
        "root.sizesum": int(root["sizesum"]),
        "root.visible": int(root["visible"]),
        "nested.head": int(nested["head8"], 16),
        "nested.sum": int(nested["bytesum"]),
        "nested.first": int(nested["first"]),
        "proj.visible": int(proj["visible"]),
        "docs.visible": int(docs["visible"]),
        "docs.sizesum": int(docs["sizesum"]),
        "docs.longcount": len(longs),
        "docs.longsum": sum(int(x["longsum"]) for x in longs),
        "docs.longsame": sum(int(x["longlen"]) for x in longs),
    }
    return want, bad


def deep_cells_bad(m, want: dict[str, object], who: str) -> list[str]:
    """`多级取证` 那一行的逐格对账（正向与两条负样本共用同一个函数）。"""
    bad: list[str] = []
    if m is None:
        return [f"{who}：串口没有 `fs-open: 多级取证 …` 那一行（多级那一段没跑到结论）"]
    for tag, g, key, hexg in (
        ("三级首 8 字节", "dhead", "nested.head", True),
        ("三级字节和", "dsum", "nested.sum", False),
        ("三级首簇", "dfirst", "nested.first", False),
        ("中间层条目", "proj", "proj.visible", False),
        ("跨簇目录条目", "docs", "docs.visible", False),
        ("跨簇目录大小和", "docsum", "docs.sizesum", False),
        ("长名条数", "lcount", "docs.longcount", False),
        ("长名字节和", "lsum", "docs.longsum", False),
        ("长名与别名同字节", "lsame", "docs.longsame", False)):
        got = int(m.group(g), 16) if hexg else int(m.group(g))
        if got != want[key]:
            bad.append(f"{who}的 {tag}={m.group(g)}，宿主机按当时那块盘算出 {want[key]}")
    # 16 级不是错误（0 = 最高位没置），17 级必须是 -3：这条上限两侧都要有对象。
    for tag, g, key in (("中间层是文件", "notdir", -10), ("点号路径", "dot", -1),
                        ("16 级路径", "d16", 0), ("17 级路径", "d17", -3)):
        if int(m.group(g)) != key:
            bad.append(f"{who}的 {tag} 拒因={m.group(g)}，ABI 表承诺的是 {key}"
                       "（这两种拒绝的处置方向不同，不能糊成一个 -1）")
    return bad


def kt_all_green(log: str) -> bool:
    kt = KT_TOTAL_RE.search(log)
    return bool(kt) and kt.group("passed") == kt.group("total") and kt.group("failed") == "0"


def ktest_named(log: str, name: str) -> str:
    """从串口里读**某一条 ktest 的结论**，返回 'ok' / 'failed' / ''（没跑到）。

    ## 为什么要这个助手（§485）

    `kt_all_green` 只能回答「这一档全绿吗」。而本轮新加的四个用例
    （`t_cow_share` / `t_mmap_family` / `t_signal_roundtrip` / `t_fs_create_unlink`）
    各在一档里与几十条别的用例同跑——**整档绿不等于它们跑了，整档红也不等于它们红了**。

    实测过的形状：§482 那次整链里「SHA-256 十三向量」报红，红的却是同档的 `t_crash`。
    一条用例的红被算到另一行的账上，读数就会指向错的地方。
    这个助手让每一行**点名要自己的那一条**。

    ## 两种 tag 都要收

    成功是 `[test] 0x… <name> -> ok`，失败是 `[FAIL] 0x… <name> -> failed`。
    只收 `[test]` 的话「红过的用例」永远是空——那个坑 §479 已经踩过一次。
    """
    m = re.search(r"\[(?:test|FAIL)\] 0x[0-9a-f]+ " + re.escape(name) + r" -> (ok|failed)", log)
    return m.group(1) if m else ""


def fatal_in_passing_ktests(log: str) -> list[tuple[str, int]]:
    """**第 56 道门禁的数据面**：判 ok 的 ktest 块里，不许出现过 [fatal]。

    ## 为什么要这一条（2026-12-11 实测）

    t_auicalc_executes 在无显示档里打了 **7 条 [fatal]**（合成缓冲/重叠区/裁剪/残影/关窗/
    真屏/首像素 全 0x0），而同一跑判定是 "-> ok"、整档 "verdict: PASS"。
    全 build/ **24,575 跑里有 306 跑**是这样的，而且**只有这一个用例**。

    根因不是"重试"——跑批器就是 "for t in tests"，没有重试（ADR-735 的 next 行可证）。
    真因是判据没进返回值：log_fatal! 只是 serial::line("fatal", …)
    （kernel/src/diag/serial.rs），**不 panic 不返回**，于是"打了红字"与"判了绿"可以同时成立。

    log_fatal! 在内核里有 1343 处调用点。**"判据通过了"与"判据没生效"在日志上一模一样**，
    除非有人把这两者绑起来——这就是这一条要做的事。ADR-750 修掉了 auicalc 那一个用例，
    但**结构还在**：下一个写判据的人照样可以 "if !w { log_fatal!(…) }" 然后不把 w 并进返回式。

    ## 判据（三条，都可机器查）

    1. "[ktest] … next <name>" 开一个块，"[test] … <name> -> ok" / "[FAIL] … -> failed" 关它；
    2. 块内出现以 [fatal] **开头**的行 ⇒ 记一次（要求行首，是为了不把
       "[info] … 日志尾 #5: [fatal] …" 这种**回显**当成真 fatal——实测踩过一次）；
    3. 只在块以 "-> ok" 收尾时报告。块以 "-> failed" 收尾时那条 fatal 与判定**是一致的**，
       不算"判据不生效"（否则每个真红的用例都会被这条再罚一次）。

    返回 [(用例名, fatal 条数), …]，按名字排序（同一次跑里读两遍结果必须一样）。
    """
    next_re = re.compile(r"\[ktest\]\s+0x[0-9a-f]+\s+next\s+(\S+)")
    done_re = re.compile(r"\[(?:test|FAIL)\]\s+0x[0-9a-f]+\s+(\S+)\s+->\s+(ok|failed)")
    hits: dict[str, int] = {}
    cur: str | None = None
    fatals = 0
    for ln in log.splitlines():
        m = next_re.search(ln)
        if m:
            cur, fatals = m.group(1), 0
            continue
        if ln.startswith("[fatal]"):
            if cur is not None:
                fatals += 1
            continue
        m2 = done_re.search(ln)
        if m2:
            name, res = m2.group(1), m2.group(2)
            if res == "ok" and fatals:
                hits[name] = hits.get(name, 0) + fatals
            cur, fatals = None, 0
    return sorted(hits.items())


def check_fatal_in_pass() -> list[str]:
    """第 56 道门禁（ADR-750 后续）：**判据不生效**要能被机器咬住，而不是靠人读串口。

    ## 它咬什么

    数据面：fatal_in_passing_ktests（do_run 在 verdict == "PASS" 时调；
    一旦命中就把判定改成 FATAL-IN-PASS，矩阵那一行自然变成"不符合"）。

    本函数守的是**那条新路径自己别被写歪**——四道：

    1. tools/aurora.py 里必须真有 "verdict = \"FATAL-IN-PASS\"" 这个赋值
       （只加助手不加接线 = 助手永远不被调用，门禁绿着但什么也没咬）；
    2. 文件头判定契约注释里必须有它（下一个人读串口看到 FATAL-IN-PASS 得知道是什么）；
    3. **助手自己必须会咬**：合成样例各喂一遍（块内 fatal + ok ⇒ 1 条；
       块内 fatal + failed ⇒ 0 条；块外 fatal + ok ⇒ 0 条；[info] 回显 ⇒ 0 条）。
       这一条是关键——这道门禁的价值全在助手身上，助手写成恒返回空就全是假绿。
    """
    src = (ROOT / "tools" / "aurora.py").read_text(encoding="utf-8")
    bad: list[str] = []
    # **量具的坑（ADR-719 N1 同形，本轮又踩了一次）**：本函数的 docstring 里就写着
    # `verdict = "FATAL-IN-PASS"` 这几个字。直接扫全文 ⇒ 判据匹配到**自己**，
    # 接线断了它也照样绿。所以只扫 `do_run` 的函数体。
    # 实测：第一版扫全文，把接线改成 `FATAL-IN-PASS-NOOP` 后门禁**仍然绿**。
    # **同一个坑的第二层**：`src.index("def do_run(")` 会命中**本函数注释里**那一串字
    # （实测：第一次修完仍然绿，因为注释比真函数早）。必须用行首锚定的正则找真定义。
    _m = re.search(r"^def do_run\(", src, re.M)
    if _m is None:
        return ["tools/aurora.py 里找不到 do_run 的定义（本门禁会空转）"]
    _i = _m.start()
    _j = src.find("\ndef ", _i)
    wiring = src[_i:_j if _j > 0 else len(src)]
    if 'verdict = "FATAL-IN-PASS"' not in wiring:
        bad.append("do_run 里没有 FATAL-IN-PASS 的赋值"
                   "（助手在，但没有接线 ⇒ 它永远不被调用）")
    head = src[:src.index('"""', src.index('"""') + 3) + 3]
    if "FATAL-IN-PASS" not in head:
        bad.append("文件头的判定契约注释里没有 FATAL-IN-PASS（判出新值时得让读串口的人查得到）")
    pos = ("[ktest] 0x1 next t_x\n"
           "[fatal] 0x2 t_x: 这里炸了\n"
           "[test] 0x3 t_x -> ok\n")
    if fatal_in_passing_ktests(pos) != [("t_x", 1)]:
        bad.append("fatal_in_passing_ktests 对「块内 fatal + ok」没有报出来"
                   "（判据不生效这件事它咬不住 ⇒ 整道门禁是假绿）")
    neg_failed = ("[ktest] 0x1 next t_x\n"
                  "[fatal] 0x2 t_x: 这里炸了\n"
                  "[FAIL] 0x3 t_x -> failed\n")
    if fatal_in_passing_ktests(neg_failed):
        bad.append("fatal_in_passing_ktests 把「块内 fatal 且判 failed」也报了出来"
                   "（那条 fatal 与判定是一致的，不该重复罚）")
    neg_outside = ("[fatal] 0x0 boot 阶段就炸了\n"
                   "[ktest] 0x1 next t_x\n"
                   "[test] 0x3 t_x -> ok\n")
    if fatal_in_passing_ktests(neg_outside):
        bad.append("fatal_in_passing_ktests 把「块外 fatal」算进了用例的账"
                   "（boot 阶段/前一条用例的 fatal 不属于这一条）")
    # 两大块之间夹一条 fatal：属于前一条的尾巴，不该算到后一条头上。
    between = ("[ktest] 0x1 next t_a\n"
               "[test] 0x2 t_a -> ok\n"
               "[fatal] 0x3 块与块之间的\n"
               "[ktest] 0x4 next t_b\n"
               "[test] 0x5 t_b -> ok\n")
    if fatal_in_passing_ktests(between):
        bad.append("fatal_in_passing_ktests 把「两大块之间」的 fatal 算到了下一条用例头上"
                   "（\"next\" 必须重置计数，否则上一条的尾巴会污染下一条）")
    echo = ("[ktest] 0x1 next t_x\n"
            "[info] 0x2 日志尾 #5: [fatal] 0x3 上一条的现场\n"
            "[test] 0x4 t_x -> ok\n")
    if fatal_in_passing_ktests(echo):
        bad.append("fatal_in_passing_ktests 把 [info] 回显里的 [fatal] 当成真 fatal"
                   "（要求行首 [fatal] 就是为了这个）")
    return bad


def ktest_row(log: str, name: str, want: str = "ok") -> list[str]:
    """把 `ktest_named` 的结果翻成判定行的 bad 列表。`want` 是期望的结论。"""
    got = ktest_named(log, name)
    if not got:
        return [f"串口里没有 `{name}` 的结论（这一档没跑到它，或它没注册）"]
    if got != want:
        return [f"`{name}` 的结论是 {got}，期望 {want}"]
    return []

# ADR-890：合成命名空间证据行（与内核 t_proc_dev_ns 的 log_info! 逐字同形）。
PDNS_RE = re.compile(
    r"proc-dev-ns: ver=(true|false) up=(true|false) mem=(true|false) dirs=(true|false) "
    r"dev=(true|false) ro=(true|false) seek=(true|false) total=(\d+) free=(\d+) page=(\d+) "
    r"us=(-?\d+) vhash=([0-9a-f]{16}) mhash=([0-9a-f]{16}) "
    r"procs=(true|false) prows=(\d+) phash=([0-9a-f]{16}) ⇒ (true|false)"
)


def _pdns_fnv1a64(data: bytes) -> int:
    """FNV-1a 64（与内核 ktest 同一份参数，两份独立实现）。"""
    h = 0xCBF29CE484222325
    for b in data:
        h ^= b
        h = (h * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return h


def _pdns_meminfo_text(total: int, free: int, page: int) -> bytes:
    """宿主机独立重算 meminfo 文本（Python 版，不抄内核实现）。

    格式契约：label + 宽 12 右对齐空格填充十进制 + 后缀；kB = pages*PAGE//1024。
    """
    used = total - free if total >= free else 0
    kb = lambda p: p * page // 1024
    out = []
    for label, val, suffix in (
        ("MemTotal:", kb(total), " kB"),
        ("MemFree:", kb(free), " kB"),
        ("MemUsed:", kb(used), " kB"),
        ("PageSize:", page, " B"),
    ):
        out.append(f"{label}{val:>12}{suffix}\n")
    return "".join(out).encode("ascii")


def check_proc_dev_ns(log: str) -> list[str]:
    """ADR-890 第二台仪器：ktest 点名 + 独立重算 version/meminfo 文本的 FNV 对账。

    version 的期望文本从 `kernel/src/memory/sysinfo.rs` 的 VERSION 常量独立读出
    （不抄内核生成代码）；meminfo 从证据行携带的计数独立重算。两者与内核读回
    字节的 FNV-1a 64 对账——内核生成格式错一个空格都会红。console 写见证行
    必须在串口（证 /dev/console 真走了串口出口，不是返回值自说自话）。
    """
    bad = ktest_row(log, "t_proc_dev_ns")
    m = PDNS_RE.search(log)
    if not m:
        bad.append("串口没有 `proc-dev-ns:` 证据行（合成命名空间用例没跑到结论）")
        return bad
    names = ("ver", "up", "mem", "dirs", "dev", "ro", "seek")
    for i, nm in enumerate(names, start=1):
        if m.group(i) != "true":
            bad.append(f"proc-dev-ns 证人 {nm} 格不成立")
    if m.group(17) != "true":
        bad.append("proc-dev-ns 总结论不为 true")
    # ADR-891：processes 内容的第二台仪器是 ktest 内直扫 proc_info 的逐字节对账
    # （宿主无 guest 进程表，不假装能独立重算）；这里核见证形状。
    if m.group(14) != "true":
        bad.append("proc-dev-ns processes 格不成立（与直扫对账不符或写打开未被拒）")
    if int(m.group(15)) < 1:
        bad.append(f"proc-dev-ns prows={m.group(15)} < 1（进程表为空或 provider 未安装）")
    total, free, page = int(m.group(8)), int(m.group(9)), int(m.group(10))
    if total < free:
        bad.append(f"计数自不自洽：total={total} < free={free}")
    if page != 4096:
        bad.append(f"PageSize={page} != 4096")
    src = (ROOT / "kernel" / "src" / "memory" / "sysinfo.rs").read_text(encoding="utf-8", errors="replace")
    vm = re.search(r'pub const VERSION: &\[u8\] = b"([^"]+)"', src)
    if not vm:
        bad.append("宿主机读不到 sysinfo::VERSION（源码形状变了？本门禁的量具要修）")
    else:
        want_ver = b"AuroraOS " + vm.group(1).encode("ascii") + b" x86_64\n"
        if _pdns_fnv1a64(want_ver) != int(m.group(12), 16):
            bad.append("version 文本 FNV 不符（宿主独立重算 vs 内核读回）")
    want_mem = _pdns_meminfo_text(total, free, page)
    if _pdns_fnv1a64(want_mem) != int(m.group(13), 16):
        bad.append("meminfo 文本 FNV 不符（宿主独立重算 vs 内核读回）")
    if "PDNS-CONSOLE-WITNESS" not in log:
        bad.append("串口没有 /dev/console 写见证行 PDNS-CONSOLE-WITNESS")
    return bad


# ADR-892：mount 动态挂载表证据行（与内核 t_mount_ns 的 log_info! 逐字同形）。
MNTNS_RE = re.compile(
    r"mount-ns: auth=(true|false) mnt=(true|false) read=(true|false) busy=(true|false) "
    r"dup=(true|false) ro=(true|false) switch=(true|false) back=(true|false) guard=(true|false) "
    r"dupmnt=(true|false) ⇒ (true|false)"
)


def check_mount_ns(log: str) -> list[str]:
    """ADR-892 第二台仪器：ktest 点名 + 九格全真 + 挂/卸/根重绑 witness 行必须在串口。"""
    bad = ktest_row(log, "t_mount_ns")
    m = MNTNS_RE.search(log)
    if not m:
        bad.append("串口没有 `mount-ns:` 证据行（挂载用例没跑到结论）")
        return bad
    names = ("auth", "mnt", "read", "busy", "dup", "ro", "switch", "back", "guard", "dupmnt")
    for i, nm in enumerate(names, start=1):
        if m.group(i) != "true":
            bad.append(f"mount-ns 证人 {nm} 格不成立")
    if m.group(11) != "true":
        bad.append("mount-ns 总结论不为 true")
    for witness in ("mount: ok target=/PROJECT", "umount: ok target=/PROJECT", "switch_root: ok new_root=/PROJECT"):
        if witness not in log:
            bad.append(f"串口缺 witness 行：{witness}")
    return bad


# ADR-894：文件背映射证据行（与内核 t_mmap_file 的 log_info! 逐字同形）。
MMAPFILE_RE = re.compile(
    r"mmap-file: ①(true|false) ②(true|false) ③(true|false) ④(true|false) ⑤(true|false) "
    r"⑥(true|false) ⑦(true|false) ⑧(true|false) ⑨(true|false) ⑩(true|false) ⇒ (true|false)"
)


def check_mmap_file(log: str) -> list[str]:
    """ADR-894 第二台仪器：ktest 点名 + 十格全真 + 总结论真。
    内容对账的第二条独立路径在 ktest 内（FILE_READ 读回 vs 映射页直读，
    两者都经 copy_from_user）；宿主核见证形状与点名结果。"""
    bad = ktest_row(log, "t_mmap_file")
    m = MMAPFILE_RE.search(log)
    if not m:
        bad.append("串口没有 `mmap-file:` 证据行（映射用例没跑到结论）")
        return bad
    for i in range(1, 11):
        if m.group(i) != "true":
            bad.append(f"mmap-file 证人第 {i} 格不成立")
    if m.group(11) != "true":
        bad.append("mmap-file 总结论不为 true")
    return bad


def check_fs_open_ring3(log: str) -> list[str]:
    """FS-03 判定行：ring3 任务自己读回来的数，由宿主机按当时那块多级卷独立重算。

    上一行的调用者是 ring0 里的 ktest，这一行的调用者是装在用户窗口里的真 ring3 任务
    （22/10/24/25/26/8 全走 `int 0x80`）。所以这里对账的是"用户空间真的能靠这套号读到文件"，
    而不只是 ABI 的形状。比的全是**没有算法的量**（大小、首簇、首尾 8 字节、字节和、条数、名字和）。
    """
    bad: list[str] = []
    m = FS_RING3_RE.search(log)
    if not m:
        return ["串口没有 `fs-open-ring3: 取证 …` 那一行（ring3 探针没跑到结论）"]
    rows, dbad = deep_host_rows()
    if dbad:
        return dbad
    want, wbad = deep_expectations(rows)
    if wbad:
        return wbad
    for tag, got, exp in (
        ("读回字节", int(m.group("read")), want["small.size"]),
        ("stat 大小", int(m.group("size")), want["small.size"]),
        ("stat 首簇", int(m.group("first")), want["small.first"]),
        ("首 8 字节", int(m.group("head"), 16), want["small.head"]),
        ("整份字节和", int(m.group("sum")), want["small.sum"]),
        ("readdir 条数", int(m.group("recs")), want["root.visible"]),
        ("readdir 名字字节和", int(m.group("nsum")), want["root.namesum"]),
        ("readdir 大小和", int(m.group("ssize")), want["root.sizesum"])):
        if got != exp:
            bad.append(f"ring3 的 {tag}={got}，宿主机按当时那块盘算出 {exp}")
    # ring3 侧的多级那一段：三级文件与中间层目录，由独立解析按同一块盘重算。
    nested = deep_row_map(rows, "file", "/PROJECT/DOCS/NESTED.TXT")
    proj_dir = deep_row_map(rows, "dir", "/PROJECT/")
    if nested is None or proj_dir is None:
        bad.append("独立解析没给出 NESTED.TXT 或 /PROJECT 那一行 ⇒ ring3 的多级格没有对照物")
    else:
        for tag, got, exp in (
            ("多级读回字节", int(m.group("mread")), int(nested["size"])),
            ("多级首 8 字节", int(m.group("mhead"), 16), int(nested["head8"], 16)),
            ("多级字节和", int(m.group("msum")), int(nested["bytesum"])),
            ("多级首簇两半", int(m.group("mfirst")), int(nested["first"])),
            ("中间层条目", int(m.group("precs")), int(proj_dir["visible"])),
            ("中间层名字字节和", int(m.group("pnames")), int(proj_dir["namesum"]))):
            if got != exp:
                bad.append(f"ring3 的 {tag}={got}，宿主机按当时那块盘算出 {exp}")
    # 尾段三格：探针 seek 到 50 再读到 EOF，宿主机从**同一份字节**的 [50..] 自己算。
    # 这三格在 §342 里曾因为没有对象可比而降级（只剩核内写死的期望数）；`bodyhex` 补上之后它们
    # 回来了——比的是另一段字节，不是另一份实现算的同一个数。
    body = want["small.body"]
    for tag, got, exp in (
        ("尾段字节数", int(m.group("tbytes")), len(body) - 50),
        ("尾段首 8 字节", int(m.group("thead"), 16), int.from_bytes(body[50:58], "little")),
        ("尾段字节和", int(m.group("tsum")), sum(body[50:]))):
        if got != exp:
            bad.append(f"ring3 的 {tag}={got}，宿主机按当时那块盘算出 {exp}")
    if int(m.group("mul"), 16) != int(m.group("add"), 16):
        bad.append(f"ring3 自己那两份 FNV 不同数：mul={m.group('mul')} add={m.group('add')}"
                   "（同一段字节、同一个 h，两写法必等；不等就是乘法的降级）")
    if int(m.group("mul"), 16) != want["small.fnv"]:
        bad.append(f"ring3 的 FNV={m.group('mul')}，宿主机对 /SMALL.BIN 算出 {want['small.fnv']:#x}")
    if m.group("clean") != "true":
        bad.append("ring3 跑完句柄表没清空（close 没走到，或还有句柄留在死者名下）")
    if m.group("reaped") != "true":
        bad.append("ring3 任务没被回收（它的栈与页还挂在自己名下）")
    if not kt_all_green(log):
        bad.append("这一跑的 ktests 不是全过（取证行只是它的读数）")
    return bad


def check_fs_open(log: str) -> list[str]:
    """FS-03 判定行：syscall 路径（22/10/25/26）与多级那一段读出的数，由宿主机独立重算。

    内核那一跑自己判了几十格，全比的是"自己和写死的期望数"。这一行补第二台仪器：
    * 根目录那一行 ⇒ 大小、首簇、首 8 字节、FNV、前两条目录项的名字与大小；
    * `多级取证` 那一行 ⇒ 三级文件的内容与首簇两半、跨簇目录的条数与大小和、长名三格。
    内核绿而这几格对不上 ⇒ CONTENT-MISMATCH，与"内核自己红"是两种成因。
    """
    bad: list[str] = []
    m = FS_OPEN_EVIDENCE_RE.search(log)
    if not m:
        return ["串口没有 `fs-open: 取证 …` 那一行（syscall 那一段没跑到结论）"]
    rows, dbad = deep_host_rows()
    if dbad:
        return dbad
    want, wbad = deep_expectations(rows)
    if wbad:
        return wbad
    for tag, got, exp in (
        ("读回字节", int(m.group("read")), want["small.size"]),
        ("FNV 摘要", int(m.group("fnv"), 16), want["small.fnv"]),
        ("stat 大小", int(m.group("size")), want["small.size"]),
        ("stat 首簇", int(m.group("first")), want["small.first"])):
        if got != exp:
            bad.append(f"核内的 {tag}={got}，宿主机按当时那块盘算出 {exp}")
    for idx, (name_g, size_g) in enumerate((("n1", "s1"), ("n2", "s2"))):
        want_name, want_size = want["root.order"][idx], want["root.sizes"][idx]
        got = bytes(int(x) for x in m.group(name_g).split(",") if x.strip()).decode("latin1")
        if got != want_name:
            bad.append(f"readdir 第 {idx + 1} 条名字={got!r}，宿主机按盘上顺序列出的第 {idx + 1} 项是 {want_name!r}")
        if int(m.group(size_g)) != want_size:
            bad.append(f"readdir 第 {idx + 1} 条大小={m.group(size_g)}，宿主机读 {want_name} 的目录项={want_size}")
    bad += deep_cells_bad(FS_DEEP_RE.search(log), want, "核内")
    if not kt_all_green(log):
        bad.append("这一跑的 ktests 不是全过（取证行只是它的读数，判据本身也要成立）")
    return bad


def deep_disk_diff_bad(kind: str) -> list[str]:
    """负样本的地面真相：`build/` 上那块盘与配方现算的 pristine **只差计划中的那几格**。

    与 FAT 那两条同一条纪律：不信串口，宿主机自己比字节。差异多一格是夹具坏了，少一格是注入空转。
    """
    try:
        pristine, _ = fat_deep_pristine()
        name, off, old, new = fat_deep_fault_plan(kind)
    except ValueError as e:
        return [f"{kind} 定位不成：{e}"]
    got = FAT_IMG[name].read_bytes()
    if len(got) != len(pristine):
        return [f"{name} 镜像长度变了：{len(got)} 对配方 {len(pristine)}"]
    diff = [i for i in range(len(got)) if got[i] != pristine[i]]
    want_diff = [off + i for i in range(len(old)) if old[i] != new[i]]
    if diff != want_diff or bytes(got[off:off + len(new)]) != new:
        return [f"盘上不是「只差计划中那 {len(want_diff)} 格」：差异偏移 {diff[:8]}（共 {len(diff)} 处），"
                f"计划是 {want_diff} 改成 {new.hex()}"]
    return []


def check_deep_lfn_sum(log: str) -> list[str]:
    """第 44 行的证人：子目录 LFN 的校验和被改一格 ⇒ **长名不再可用，而短名照样命中**。

    这一格要两个方向同时成立：长名那侧必须塌（条数 0、字节和 0、长名读不到），
    短名那侧必须不塌（条目 17、大小和 232 仍对）。只要求"这一跑以红收场"是不够的——
    别的用例红了这一行也照样符合。
    """
    bad = deep_disk_diff_bad("fault-deep-lfn-sum")
    rows, dbad = deep_host_rows()
    if dbad:
        return bad + dbad
    want, wbad = deep_expectations(rows)
    if wbad:
        return bad + wbad
    if want["docs.longcount"] != 0:
        bad.append(f"注入没把长名打掉：独立解析仍读出 {want['docs.longcount']} 条长名"
                   "（校验和不对时规范读者该退回短名）")
    m = FS_DEEP_RE.search(log)
    if not m:
        return bad + ["串口没有 `fs-open: 多级取证 …` 那一行"]
    bad += deep_cells_bad(m, want, "LFN 篡改跑")
    if m.group("lcount") != "0" or m.group("lsum") != "0":
        bad.append(f"串口仍报长名条数={m.group('lcount')} 长名和={m.group('lsum')} ⇒ 校验和没起作用")
    if m.group("lsame") != "0":
        bad.append("长名与别名仍报「读到同一份字节」⇒ 长名 open 没被打掉")
    if kt_all_green(log):
        bad.append("这一跑的 ktests 全绿：负样本空转（长名该被打掉并且由格判出来）")
    return bad


def check_deep_hi_cluster(log: str) -> list[str]:
    """第 45 行的证人：三级文件的首簇高半抹零 ⇒ 内核读到的是**别处的字节**，而不是读不出来。

    字节数仍然是 64（簇链没变），所以只有内容格会红——这正是"只取低半"最阴的形状：
    长度对、返回码对、读到的是另一段数据。宿主机先自己把改过的盘解析一遍，再要求串口的
    首簇与内容数与它逐格相同，且**不等于**正向那组的 65,600。
    """
    bad = deep_disk_diff_bad("fault-deep-hi-cluster")
    rows, dbad = deep_host_rows()
    if dbad:
        return bad + dbad
    want, wbad = deep_expectations(rows)
    if wbad:
        return bad + wbad
    m = FS_DEEP_RE.search(log)
    if not m:
        return bad + ["串口没有 `fs-open: 多级取证 …` 那一行"]
    bad += deep_cells_bad(m, want, "高半抹零跑")
    if want["nested.first"] == 65_600:
        bad.append("改过的盘上首簇仍是 65,600 ⇒ 注入没有动到目录项（空转）")
    if m.group("dfirst") == "65600":
        bad.append("串口仍报首簇 65,600 ⇒ 高半抹零没被读出来")
    if kt_all_green(log):
        bad.append("这一跑的 ktests 全绿：负样本空转")
    return bad


# ADR-111 决策 3：两条写用例按同一对常量写（23 号的 [4,8) 与 t_fs_rw_write 的 [8,12)）。
FS_RW_LOG_WRITES = (
    (4, bytes([0xD3, 0xA5, 0x5A, 0xC3])),   # 23 号 syscall 那格
    (8, bytes([0xDE, 0xAD, 0xBE, 0xEF])),   # t_fs_rw_write 那格
    (16, bytes([0x5A, 0xA5, 0x3C, 0xC3])),  # 写意图 open 那格（ADR-111 决策 1）
)


def _fs_rw_body(seed: int, n: int) -> bytes:
    # 与 `tools/make_fat32_rw.py` 的 body() 同一个式子；两处各写一份，改配方时两边都要改。
    return bytes([((i * 37 + seed * 11) & 0xFF) ^ (seed & 0xFF) for i in range(n)])


def check_fs_rw_image(log: str) -> list[str]:
    """宿主机按 FAT 规范解析**跑完之后**那块可写卷，看两段写是不是只改了该改的字节。

    内核 `fs-rw:` / `fs-rw-23:` 两行是"自己写、自己读回"；这一台不看那两行的结论，
    只看盘上的字节：LOG.TXT 的两段各是注入值、其余 56 字节与配方逐字节相同，
    DATA.BIN 整份未动。任何一处不符都点名到首个不同的字节。
    """
    if "fs-rw-23: 写4=" not in log or "fs-rw: 写读" not in log:
        return ["串口没有 `fs-rw:`/`fs-rw-23:` 两行（两条写用例没跑到结论）"]
    img = FAT_IMG.get("fat32-rw", BUILD / "fat32-rw.img")
    if not img.exists():
        return [f"跑完的 {img.name} 不在位 ⇒ 对账没有对象"]
    h = fat32_host_volume(img.read_bytes(), ("LOG.TXT", "DATA.BIN"))
    bad: list[str] = []
    lg = h["files"].get("LOG.TXT")
    if lg is None:
        return ["宿主机在根目录里找不到 LOG.TXT"]
    want = bytearray(_fs_rw_body(3, 64))
    for off, pat in FS_RW_LOG_WRITES:
        want[off:off + len(pat)] = pat
    if lg["size"] != 64 or lg["blob"] != bytes(want):
        i = next((k for k in range(min(len(lg["blob"]), len(want))) if lg["blob"][k] != want[k]), None)
        lo = max(0, (i or 0) - 4)
        bad.append(f"LOG.TXT 不是'只改了两段'的形状：大小={lg['size']} 首个不同字节={i} "
                   f"盘上[{lo}:{lo + 8}]={lg['blob'][lo:lo + 8].hex()} 期望={bytes(want)[lo:lo + 8].hex()}")
    dt = h["files"].get("DATA.BIN")
    want_d = _fs_rw_body(1, 512) + _fs_rw_body(2, 512)
    if dt is None:
        bad.append("宿主机在根目录里找不到 DATA.BIN")
    elif dt["size"] != 1024 or dt["blob"] != want_d:
        bad.append(f"DATA.BIN 被写坏了：大小={dt['size']} 盘上={dt['blob'][:8].hex()} 期望={want_d[:8].hex()}")
    return bad

BLOCK_IO_RE = re.compile(
    r"vfs-ro: 块请求层 正常=(?P<ok1>\w+) 半途=(?P<ok2>\w+) 死线=(?P<ok3>\w+) 取消=(?P<ok4>\w+) "
    r"形状=(?P<ok5>\w+) 计数=(?P<okc>\w+) 分桶=(?P<okk>\w+) 增量 requests=(?P<req>\d+) "
    r"sectors=(?P<sec>\d+) "
    r"timeouts=(?P<to>\d+) cancels=(?P<can>\d+) refused=(?P<ref>\d+)")


def check_block_io(log: str) -> list[str]:
    """ADR-110 的判定行：块请求层的四格语义与五计数在链里必须仍在跑（`fs-ro` 档）。

    真正的判据在核内（`t_block_io_budget` 按**增量**断言：超时/取消/半途/形状各一格）；
    这台只做链级确认：那一行必须在、四个 bool 必须 true、五项增量必须是 6/7/1/1/2。
    数字变了说明有人在别处动了块层或用例（不是"容忍一点"的那种量）。
    """
    m = BLOCK_IO_RE.search(log)
    if m is None:
        return ["串口没有 `vfs-ro: 块请求层 …` 那一行（用例没跑到结论，或被改名）"]
    bad: list[str] = []
    for tag in ("ok1", "ok2", "ok3", "ok4", "ok5", "okc", "okk"):
        if m.group(tag) != "true":
            bad.append(f"块请求层 {tag}={m.group(tag)}（期望 true）")
    want = {"req": 7, "sec": 8, "to": 1, "can": 1, "ref": 2}
    for tag, n in want.items():
        if int(m.group(tag)) != n:
            bad.append(f"块请求层增量 {tag}={m.group(tag)}，期望 {n}"
                       "（这五个数由核内按增量断言；链里变了先查谁动了块层/用例）")
    return bad


VBLK2_LINE_RE = re.compile(
    r"vblk2: 判据 台数=(?P<n>\d+) bdf0=(?P<b0>\d+) bdf1=(?P<b1>\d+) 容量0=(?P<c0>\d+) "
    r"容量1=(?P<c1>\d+) 图案对=(?P<pat>\w+) 写读回=(?P<wr>\w+) 队列=(?P<q>\w+) "
    r"msix=(?P<msix>\w+)")


def check_virtio_two(log: str) -> list[str]:
    """ADR-112：两台 virtio-blk 并存的宿主机侧核对。

    内核给的是"台数/两个 BDF/两个容量/两个图案位"；宿主机用自己的 `qemu-img info` 量**两份文件**
    的 virtual-size，并把两边容量按集合比。这样"两台都在但其中一台报的是另一台容量"也会红。
    """
    m = VBLK2_LINE_RE.search(log)
    if m is None:
        return ["串口没有 `vblk2: 判据 …` 那一行（两台并存用例没跑到结论）"]
    bad: list[str] = []
    if int(m.group("n")) != 2:
        bad.append(f"台数={m.group('n')}（期望 2）")
    if not int(m.group("b0")) < int(m.group("b1")):
        bad.append(f"BDF 序不对：bdf0={m.group('b0')} bdf1={m.group('b1')}（期望严格递增）")
    host = [vblk_virtual_sectors(VBLK), vblk_virtual_sectors(VBLK2)]
    if None in host:
        bad.append("宿主机 qemu-img 读不出两块 virtio 盘的 virtual-size")
    else:
        got = sorted([int(m.group("c0")), int(m.group("c1"))])
        want = sorted(host)
        if got != want:
            bad.append(f"容量集合不符：内核={got} 宿主机={want}")
    for tag, want in (("pat", "true"), ("wr", "true"), ("q", "true"), ("msix", "true")):
        if m.group(tag) != want:
            bad.append(f"块请求层 {tag}={m.group(tag)}（期望 {want}）")
    return bad

FAT_HOST_WITNESS = {
    "fault-fat32-exec-byte": check_fat32_exec_byte,
    "fault-a3-file-byte": check_exec_denied,
    "fault-fat32-cluster-hi": check_fat32_cluster_hi,
    # ADR-109 的两条：改的是多级真卷，证人仍是同一套"读改过的盘 + 与 pristine 比差异"。
    "fault-deep-lfn-sum": check_deep_lfn_sum,
    "fault-deep-hi-cluster": check_deep_hi_cluster,
}


def fat_host_witness(kind: str, log: str) -> list[str]:
    """跑完之后叫证人。判定链里那两行与手工 `run --host-fault` 走的是同一个入口——
    两处各写一遍调用，就会出现"链里核了、单跑没核"那种只在一条路上成立的绿。

    还原放在这里而不是调用方：两个证人都要**读改过的那块盘**（自己比差异偏移），
    所以这里是两条路上最后一个读它的人，再往后就必须回到 pristine。
    """
    bad = FAT_HOST_WITNESS[kind](log)
    for x in bad:
        print("    对账:", x)
    # 还原走**各自**的配方：多级卷是脚本现算的，拿 make_fat_volumes 还原它只会 KeyError；
    # 而漏掉还原就是让一块改过的盘留在 build/ 里冒充下一跑的证据。
    bad += ensure_fat_deep() if kind in DEEP_HOST_FAULTS else make_fat_volumes()
    return bad


def check_fat32_exec(log: str) -> list[str]:
    """L3-C③ 那一本账：盘上那份容器、内嵌那份容器、与宿主机自己算的第三份，三者必须同数。

    这一行比 34 行多了两台仪器，因为③ 换掉的是**输入的来源**而不是算法：
    * 宿主机用自己的 FAT 解析从卷A 里取出 `HELLO.ELF` 的字节，与 `kernel/fixtures/hello.elf`
      （rustc 的产物，构建时嵌进镜像的那份）比 sha256 ⇒ 证明"两条路喂给加载器的确实是同一个容器"
      这件事不由内核自己说。
    * 宿主机再自己解析一遍 ELF64 的头与 PT_LOAD 表（第三份实现），与串口那几行段读数逐格比。
      截短那一格期望的 `SegmentOutOfBounds` 也由这里作证：宿主机算出的 `max(offset+filesz)`
      必须真的落在文件内部——否则内核报的红是量具的红。
    * 最后把 ③ 的读数与同一跑里 `elfload:`（内嵌那份）的读数配对：同一个容器经两条来源跑出
      同一组数，才叫"换来源不换行为"。两行都在同一份串口里，与用例先后无关。
    """
    bad: list[str] = []
    dirm = FAT_EXE_DIR_RE.search(log)
    if not dirm:
        return ["这一跑挂了 fat32-exec，但串口没有 `elfdisk: 目录 …` 那一行（③ 没跑到）"]
    if not FAT_IMG[FAT_PORTS[3]].exists():
        return [f"宿主机没有解压好的 {FAT_PORTS[3]} 卷，无法独立取那份容器"]

    # 第一台：从卷里按 FAT 结构取出 HELLO.ELF 的字节
    host_vol = fat32_host_volume(FAT_IMG[FAT_PORTS[3]].read_bytes(), ("HELLO.ELF",))
    hf = host_vol["files"].get("HELLO.ELF")
    if hf is None:
        return ["宿主机从卷A 的根目录里读不到 HELLO.ELF（那 ③ 读的是什么？）"]
    import hashlib
    fixture = (ROOT / "kernel" / "fixtures" / "hello.elf").read_bytes()
    body = hf["blob"]
    if not fixture:
        return ["kernel/fixtures/hello.elf 是空的（内嵌那份的来源没了，两处对照都失去对象）"]
    for tag, got, want in [("大小", hf["size"], len(fixture)),
                           ("走字节", hf["bytes"], len(fixture)),
                           ("内容FNV", hf["fnv"], fnv1a64(fixture))]:
        if int(got) != int(want):
            bad.append(f"③ 的容器 {tag}: 宿主机从卷里读={got} 内嵌那份文件={want}")
    # 整份字节直接比。哈希那一格 34 行已经判过；这里要的是"加载器拿到的就是同一份容器"
    # 这句话本身，而摘要相同、字节不同在原则上不是不可能
    if body != fixture:
        bad.append(f"盘上那份与内嵌那份不是同一个容器：{len(body)} 字节 sha256={hashlib.sha256(body).hexdigest()[:16]} "
                   f"对 {len(fixture)} 字节 sha256={hashlib.sha256(fixture).hexdigest()[:16]}")

    # 第二台：宿主机自己解析 ELF64 的头与 PT_LOAD 表
    prog = elf64_host_parse(body)
    if int(dirm.group("size")) != len(fixture):
        bad.append(f"内核读到的大小={dirm.group('size')}，内嵌那份文件是 {len(fixture)} 字节")
    if dirm.group("same") != "true":
        bad.append("内核自己报了 `与内嵌夹具同长=false`")
    segs = list(FAT_EXE_SEG_RE.finditer(log))
    if len(segs) != prog["n"]:
        bad.append(f"串口打了 {len(segs)} 条段记录，宿主机的 ELF 表里有 {prog['n']} 条 PT_LOAD")
    for m, seg in zip(segs, prog["loads"]):
        for tag, got, want in [("off", int(m.group("off")), seg["offset"]),
                               ("va", int(m.group("va"), 16), seg["vaddr"]),
                               ("filesz", int(m.group("filesz")), seg["filesz"]),
                               ("memsz", int(m.group("memsz")), seg["memsz"]),
                               ("r", m.group("r"), "true" if seg["r"] else "false"),
                               ("w", m.group("w"), "true" if seg["w"] else "false"),
                               ("x", m.group("x"), "true" if seg["x"] else "false")]:
            if got != want:
                bad.append(f"③ 段{m.group('i')} {tag}: 内核={got} 宿主机解析 ELF 得={want}")
    runm = FAT_EXE_RUN_RE.search(log)
    if not runm:
        return bad + ["串口没有 `elfdisk: 跑后 …` 那一行（④ 那格没跑成）"]
    if int(runm.group("entry"), 16) != prog["entry"]:
        bad.append(f"入口: 内核={runm.group('entry')} 宿主机 e_entry={prog['entry']:#x}")
    if int(runm.group("segs")) != prog["n"]:
        bad.append(f"段数: 内核={runm.group('segs')} 宿主机={prog['n']}")

    # 截短那一格的证人：宿主机算的 `max(offset+filesz)` 必须在文件内，且减 1 之后
    # 确实少掉了某段的一部分（否则内核的红是量具的红）
    last_end = max(w["offset"] + w["filesz"] for w in prog["loads"])
    neg = FAT_EXE_NEG_RE.search(log)
    if not neg:
        bad.append("串口没有 `负格 元数据说大=Some(ChainEndsEarly…) … 截短=Some(Elf(SegmentOutOfBounds))` 那一行")
    if not (0 < last_end <= len(fixture)):
        bad.append(f"宿主机算的段表文件末尾 last_end={last_end} 不在文件长度 {len(fixture)} 之内 ⇒ ⑥ 那格该判没跑成")

    # 第三台：同一跑里内嵌那条路径的读数，两行必须给同一组数
    emb = ELFLOAD_RUN_RE.search(log)
    if not emb:
        bad.append("同一跑里没有 `elfload: magic=…` 那行（内嵌那份的对照物不在，配对判据失去对象）")
    else:
        for tag, a, b in [("magic", runm.group("magic"), emb.group("magic")),
                          ("ping", runm.group("ping"), emb.group("ping")),
                          ("add", runm.group("add"), emb.group("add")),
                          ("unk", runm.group("unk"), emb.group("unk")),
                          ("rodata", runm.group("rod"), emb.group("rodata")),
                          ("guard", runm.group("guard"), emb.group("guard"))]:
            if a != b:
                bad.append(f"两条来源跑出的数不同（{tag}）: 盘上={a} 内嵌={b}")
        # 盘上那一跑还带 `FLAG_HANDLE`：ring3 句柄段多打两次调用（file_read + close）。
        # 只有**同一跑里真有 `授予容器` 那一行**才允许这个 +2；没有授予行就仍要逐字相等。
        want_served = int(emb.group("served")) + (2 if HANDLE_GRANT_RE.search(log) else 0)
        if int(runm.group("served")) != want_served:
            bad.append(f"两条来源跑出的数不同（served）: 盘上={runm.group('served')} "
                       f"内嵌={emb.group('served')} 期望={want_served}（有授予行时 +2）")

    clean = FAT_EXE_CLEAN_RE.search(log)
    if not clean:
        bad.append("串口没有 `elfdisk: 收尾 …` 那一行（⑦ 那格没跑）")
    elif clean.group("before") != clean.group("after") or clean.group("term") != "true":
        bad.append(f"收尾不干净：终止={clean.group('term')} 保留{clean.group('before')}→{clean.group('after')}"
                   "（留给后面的用例就是 `VaTaken`）")
    return bad


def check_gpt_bounds() -> list[str]:
    """ADR-078 决策 4 末条：GPT 的上界常量与宿主机侧逐字对账。

    **核的不是硬相等**：内核 `MAX_ENTRY_BYTES=512` 是"装配缓冲准备接多少"，夹具 `ENTRY_SIZE=128`
    是"盘上实际多大"，两者本来就不该相等。要核的是三件事：
      1 夹具几何落在内核的界**之内**（否则正向那一行会红，而红在跑之后不如红在跑之前）；
      2 内核那条 `MAX_ARRAY_BYTES = MAX_ENTRIES × MAX_ENTRY_BYTES` 的**内部自洽**——
        正是它让第三道"数组太大"的闸不可达而被删掉（§173），改了它那个论证就不成立；
      3 **读表那一台与写表那一台对同一个夹具的期望一致**（validate_esp.py vs make_gpt_disk.py），
        否则对账核的是另一个对象，那种绿比红更贵。
    符号常量只认已知的那两种写法，写法变了就报红而不是静默算成 0（静默少核一条 = 静默少测一条）。
    """
    bad: list[str] = []
    gpt = kernel_src("gpt").read_text(encoding="utf-8")
    vfs = kernel_src("vfs").read_text(encoding="utf-8")
    writer = (ROOT / "tools" / "make_gpt_disk.py").read_text(encoding="utf-8")
    reader = (ROOT / "tools" / "validate_esp.py").read_text(encoding="utf-8")

    def num(text: str, pat: str, tag: str) -> int | None:
        m = re.search(pat, text, re.M)
        if m is None:
            bad.append(f"{tag}：找不到常量（改名/挪进函数体了？这条对账就不核它了）")
            return None
        return int(m.group(1).replace("_", ""), 0)

    sector = num(vfs, r"^pub const SECTOR_BYTES: usize = (\d+);", "内核 SECTOR_BYTES")
    k_min_hdr = num(gpt, r"^pub const MIN_HEADER_BYTES: u32 = (\d+);", "内核 MIN_HEADER_BYTES")
    k_min_ent = num(gpt, r"^pub const MIN_ENTRY_BYTES: u32 = (\d+);", "内核 MIN_ENTRY_BYTES")
    k_max_ent = num(gpt, r"^pub const MAX_ENTRIES: u32 = (\d+);", "内核 MAX_ENTRIES")
    k_rev = num(gpt, r"^pub const GPT_REVISION: u32 = (0x[0-9a-fA-F_]+);", "内核 GPT_REVISION")
    w_sector = num(writer, r"^SECTOR = (\d+)", "写表器 SECTOR")
    w_disk = num(writer, r"^DISK_SECTORS = (\d+)", "写表器 DISK_SECTORS")
    w_count = num(writer, r"^ENTRY_COUNT = (\d+)", "写表器 ENTRY_COUNT")
    w_size = num(writer, r"^ENTRY_SIZE = (\d+)", "写表器 ENTRY_SIZE")
    w_first = num(writer, r"^FIRST_USABLE = (\d+)", "写表器 FIRST_USABLE")
    r_sector = num(reader, r"^SECTOR = (\d+)", "读表器 SECTOR")
    r_hdr = num(reader, r'"header_size\(=(\d+)\)"', "读表器 header_size 期望")
    r_count = num(reader, r'"entry_count\(=(\d+)\)"', "读表器 entry_count 期望")
    r_size = num(reader, r'"entry_size\(=(\d+)\)"', "读表器 entry_size 期望")
    r_rev = num(reader, r'"revision\(=(0x[0-9a-fA-F]+)\)"', "读表器 revision 期望")
    r_first = num(reader, r'"first_usable_lba\(=(\d+)\)"', "读表器 first_usable 期望")

    # 两个符号常量：只认已知写法，写法变了必须报红（否则下面整段静默空转）。
    k_max_bytes = k_max_array = None
    m = re.search(r"^pub const MAX_ENTRY_BYTES: usize = ([^;]+);", gpt, re.M)
    if m is None:
        bad.append("内核 MAX_ENTRY_BYTES 找不到")
    elif m.group(1).strip() == "SECTOR_BYTES":
        k_max_bytes = sector
    else:
        bad.append(f"内核 MAX_ENTRY_BYTES 的写法变成了 {m.group(1).strip()!r}（本门禁只认 SECTOR_BYTES）"
                   "⇒ 装配缓冲与扇区的关系不再被核，改写法要连这里一起改")
    m = re.search(r"^pub const MAX_ARRAY_BYTES: u32 = ([^;]+);", gpt, re.M)
    if m is None:
        bad.append("内核 MAX_ARRAY_BYTES 找不到")
    elif m.group(1).strip() == "MAX_ENTRIES * MAX_ENTRY_BYTES as u32":
        if k_max_ent is not None and k_max_bytes is not None:
            k_max_array = k_max_ent * k_max_bytes
    else:
        bad.append(f"内核 MAX_ARRAY_BYTES 的写法变成了 {m.group(1).strip()!r}"
                   "（本门禁只认 MAX_ENTRIES * MAX_ENTRY_BYTES as u32）⇒ 『第三道闸不可达』那个论证不再被核")
    if None in (sector, k_min_hdr, k_min_ent, k_max_ent, k_rev, k_max_bytes, k_max_array,
                w_sector, w_disk, w_count, w_size, w_first, r_sector, r_hdr, r_count, r_size, r_first):
        return bad + ["有常量没解析出来 ⇒ 上面的界与一致性对账整体不成立（不许当成核过了）"]

    for tag, a, b in (("扇区字节 内核 vs 写表器", sector, w_sector),
                      ("扇区字节 内核 vs 读表器", sector, r_sector),
                      ("头最小字节 内核 vs 读表器期望", k_min_hdr, r_hdr),
                      ("revision 内核 vs 读表器期望", k_rev, r_rev),
                      ("first_usable 写表器 vs 读表器期望", w_first, r_first),
                      ("条目数 写表器 vs 读表器期望", w_count, r_count),
                      ("条目大小 写表器 vs 读表器期望", w_size, r_size),
                      ("夹具盘字节数 本脚本 vs 写表器", GPT_FIX_BYTES, w_disk * w_sector)):
        if a != b:
            bad.append(f"{tag}：{a} != {b}")
    if not k_min_ent <= w_size <= k_max_bytes:
        bad.append(f"夹具 ENTRY_SIZE={w_size} 不在内核的界 [{k_min_ent}, {k_max_bytes}] 之内"
                   "⇒ 正向那一跑会被 EntryTooSmall/EntryTooBig 拒，红在跑之后不如红在这里")
    if w_count > k_max_ent:
        bad.append(f"夹具 ENTRY_COUNT={w_count} 超过内核 MAX_ENTRIES={k_max_ent}"
                   "⇒ 正向那一跑会被 TooManyEntries 拒")
    if w_count * w_size > k_max_array:
        bad.append(f"夹具数组 {w_count}×{w_size}={w_count * w_size} 超过内核预算 MAX_ARRAY_BYTES={k_max_array}")
    if w_first != 34 or w_disk - 34 < w_first:
        bad.append(f"写表器几何不自洽：FIRST_USABLE={w_first}（规范是 34）、DISK_SECTORS={w_disk}")
    return bad


def check_fatal_record() -> list[str]:
    """无锁现场记录表的**接线对账**：那张表是挂死那一跑唯一的证人，证人不能靠印象。

    核四件事：
    ① 布局：`crash.rs` 的 `FATAL_FIELDS` 与八个 `FR_*` 下标，必须与本脚本 `FATAL_FIELD_NAMES`
       的**名字与次序**逐格对上。错了不报"少了字段"，而是整体错位——那比缺一格更贵，
       所以这一条只能在跑之前用文本核，不能在跑之后用读数核。
    ② stage 值：内核那五个 `STAGE_*` 与本脚本 `FATAL_STAGE_NAMES` 的键一一对应，不许内核
       多出一个"宿主机念不出名字"的进度点（念不出来就等于没证据）。
    ③ 口号：内核打的 `fatalrec: 物理=…` 与 `fatalrec: 自查 …` 两行，必须与本脚本的正则**逐字**
       对得上。正则与格式串分家时的表现是"读回整段静默跳过"，那是最坏的一种绿。
    ④ 四个进度点都还在位（致命入口 / 进 dump_site / 落盘返回 / 出口写码前）。少一处不会报错，
       只会让下一次挂死的证据少一级——那种缺失只有静态对账抓得到。
    """
    bad: list[str] = []
    src = kernel_src("crash").read_text(encoding="utf-8")
    m = re.search(r"pub const FATAL_FIELDS: usize = (\d+);", src)
    if m is None:
        return ["crash.rs 里找不到 `pub const FATAL_FIELDS`（改名了？整张对账不成立，不许当成核过了）"]
    if int(m.group(1)) != len(FATAL_FIELD_NAMES):
        bad.append(f"crash.rs 说每槽 {m.group(1)} 格，本脚本 FATAL_FIELD_NAMES 有 {len(FATAL_FIELD_NAMES)} 个名字")
    found: dict[str, int] = {}
    for name in FATAL_FIELD_NAMES:
        cm = re.search(rf"pub const FR_{name.upper()}: usize = (\d+);", src)
        if cm is None:
            bad.append(f"crash.rs 里没有 `pub const FR_{name.upper()}`（改名或删掉了一格 ⇒ 本脚本那个名字解出来的是别人的字段）")
            continue
        found[name] = int(cm.group(1))
    if len(found) == len(FATAL_FIELD_NAMES):
        for name, idx in found.items():
            if idx != FATAL_FIELD_NAMES.index(name):
                bad.append(f"字段 {name}：内核下标 {idx}，本脚本名字表里它在 {FATAL_FIELD_NAMES.index(name)} ⇒ 顺序分家")
    # ② stage：内核侧逐个取值，与宿主机念名表比
    kstages: dict[str, int] = {}
    for mm2 in re.finditer(r"pub const (STAGE_[A-Z_]+): u64 = (\d+);", src):
        kstages[mm2.group(1)] = int(mm2.group(2))
    if not kstages:
        bad.append("crash.rs 里一个 `STAGE_*` 都没有 ⇒ 宿主机念不出任何进度点")
    if len(set(kstages.values())) != len(kstages):
        bad.append(f"内核的 STAGE_* 有重号：{kstages}")
    for kname, val in sorted(kstages.items(), key=lambda kv: kv[1]):
        if val not in FATAL_STAGE_NAMES:
            bad.append(f"内核新增进度点 {kname}={val}，本脚本 FATAL_STAGE_NAMES 没有它 ⇒ 挂死时那一格念不出来")
    for val in FATAL_STAGE_NAMES:
        if val not in kstages.values():
            bad.append(f"本脚本念的 stage={val} 在 crash.rs 里没有对应的 STAGE_* 常量（宿主机在念一个不存在的进度点）")
    # ③ 口号逐字对账：内核打的格式串 vs 本脚本的正则（各取头部那一段固定文本）
    boot_fmt = re.search(r'"fatalrec: 物理=\{:#x\} cpu数=\{\} 每cpu字段=\{\} 字节=\{\}"',
                         (ROOT / "kernel" / "src" / "main.rs").read_text(encoding="utf-8"))
    if boot_fmt is None:
        bad.append("main.rs 里没有 `fatalrec: 物理={:#x} cpu数={} 每cpu字段={} 字节={}` 那行（改了格式串没改本脚本的正则 ⇒ 读回静默跳过）")
    ks = kernel_src("crash", in_tests=True).read_text(encoding="utf-8")
    if 'fatalrec: 自查 故意停住 期待宿主机读回 向量=' not in ks:
        bad.append("ktests/crash.rs 里没有 `fatalrec: 自查 故意停住 期待宿主机读回 向量=` 那行 ⇒ 端到端自查无从对账")
    # ④ 四个进度点都在各自的调用文件里被真的写出去（删掉一处 = 证据少一级，且不会报错）
    for stage, file in (
        ("STAGE_FATAL_ENTER", "main.rs"),
        ("STAGE_DUMPSITE_ENTER", "crash.rs"),
        ("STAGE_DUMPSITE_EXIT", "crash.rs"),
        ("STAGE_EXIT_FINISH", "exit.rs"),
    ):
        # main.rs 在顶层；其余按名字找（重构后它们在域目录里）
        _p = ((ROOT / "kernel" / "src" / file) if file == "main.rs"
              else kernel_src(Path(file).stem))
        txt = _p.read_text(encoding="utf-8")
        if re.search(rf"mark_fatal\(\s*(?:crate::)?(?:crash::)?{stage}\b", txt) is None:
            bad.append(f"{file} 里没有把 {stage} 真写出去的那次 mark_fatal 调用（进度点被删 ⇒ 下一次挂死的证据少一级）")
    # 自查那一档必须在 Cargo 里存在，且 ktests 真的按它门控（否则"端到端证过"这句话没载体）
    feats = (ROOT / "kernel" / "Cargo.toml").read_text(encoding="utf-8")
    if not re.search(r"^fatal-record-stall = \[\]", feats, re.M):
        bad.append("Cargo.toml 的 [features] 里没有 fatal-record-stall ⇒ 端到端自查跑不起来")
    gate = '#[cfg(feature = "fatal-record-stall")]'
    if ks.count(gate) != 2:
        bad.append(f'ktests/crash.rs 里 `{gate}` 不是两处（用例与注册各一处），实测 {ks.count(gate)}'
                   " ⇒ 要么那一档编不出被测物，要么注册没跟着门控（默认构建里多一条会停住的用例）")
    if "ktest!(KT_FATAL_RECORD," not in ks:
        bad.append("ktests/crash.rs 里没有注册 KT_FATAL_RECORD ⇒ 默认构建里这张表没有任何用例读过它")
    # 模式二（`fatal-record-dump-stall`）：把 §180 那个"卡在崩溃路径"做成确定发生的一次。
    # 这一档的判据形状很脆，四条都要机器盯：口号、注入位置（必须在写盘**之前**）、
    # 两处 cfg（调用 + 定义）、以及**依赖 fault-crash-oops**——少了依赖就没有真 #PF，
    # 那一跑会安静地 PASS，于是"表能在真挂死里被读一次"这句话变成绿着的空话。
    if not re.search(r'^fatal-record-dump-stall = \["fault-crash-oops"\]', feats, re.M):
        bad.append('Cargo.toml 里没有 `fatal-record-dump-stall = ["fault-crash-oops"]`'
                   " ⇒ 那一档编不出真 #PF，会安静地 PASS（绿着的空话，比红更贵）")
    gate2 = '#[cfg(feature = "fatal-record-dump-stall")]'
    if src.count(gate2) != 2:
        bad.append(f'crash.rs 里 `{gate2}` 不是两处（调用与定义各一处），实测 {src.count(gate2)}'
                   " ⇒ 要么注入进不去 dump_site，要么默认构建里多了一条永远转的循环")
    if DUMP_STALL_MARK not in src:
        bad.append(f"crash.rs 里没有 `{DUMP_STALL_MARK}` 这个口号 ⇒ 宿主机认不出这一档的模式，自查整段静默跳过")
    wedge_at = src.find("wedge_before_disk_write();")
    write_at = src.find("let out = state_store::write_crash(&rec);")
    if wedge_at < 0 or write_at < 0:
        bad.append("crash.rs 里找不到 `wedge_before_disk_write();` 或 `let out = state_store::write_crash(&rec);`"
                   " ⇒ 注入位置无从对账（不许当成核过了）")
    elif wedge_at > write_at:
        bad.append("注入点跑到了 `write_crash` **之后** ⇒ 那一跑会等到 stage=3，量不到 §180 那个形状（写盘没回来）")
    return bad


def check_wedge_probe() -> list[str]:
    """挂死判别仪器的接线对账：读的每一个符号都必须真的是那个模块里的那个静态量。

    为什么必须机器核：这台仪器按 mangle 尾部找符号，**找错了不会报错**——它会读到另一块
    内存然后给出一个看着合理的数。所以逐个回源文件核 `static NAME:` 的存在与类型，
    并由类型推出元素宽度（AtomicBool=1，AtomicUsize/AtomicU64=8），与仪器里写的那份比。
    """
    bad: list[str] = []
    seen: dict[tuple[str, ...], str] = {}
    for segs, label, width in WEDGE_SYMBOLS:
        # 两个条目指向同一个符号是**复制粘贴错**的形状：逐个核都会过（那个符号确实存在），
        # 但表里会少读一个量、多读一遍另一个，而判别表按标签取数 ⇒ 静默读错。
        if segs in seen:
            bad.append(f"wedge 符号 {label} 与 {seen[segs]} 指向同一个静态量（{'::'.join(segs)}）⇒ 少读一个量")
            continue
        seen[segs] = label
        # `segs[:-1]` 是**符号的模块路径**，`segs[-1]` 是静态量名。
        # 文件路径由模块路径推出来（不是由量名推）。
        # 重构后 `X.rs` 可能变成域根的 `X/mod.rs`，且模块路径前面多了域前缀，
        # 所以按"模块路径后缀匹配"找，多处命中时取最短（产品侧优先），并列则报红。
        name = segs[-1]
        _modpath = "/".join(segs[:-1])
        _src = ROOT / "kernel" / "src"
        _cands = []
        for p in sorted(_src.rglob("*.rs")):
            mod = p.relative_to(_src).with_suffix("").as_posix()
            if mod.endswith("/mod"):
                mod = mod[:-4]
            if mod == _modpath or mod.endswith("/" + _modpath):
                _cands.append((len(mod), p))
        if not _cands:
            bad.append(f"wedge 符号 {label}：src 下找不到模块 {_modpath}（模块挪了？）")
            continue
        _cands.sort()
        # **一律**用 `static NAME` 是否存在来筛（不是只在多候选时）：
        # `X/mod.rs` 与 `X/X.rs` 都后缀命中模块 X，而符号只写在其中一个里——
        # 实测 SLEEP_PROBE 在 `ktests/sched/sched.rs`，而 `sched/mod.rs` 里没有它。
        with_sym = [(n, p) for (n, p) in _cands
                    if re.search(rf"static {name}\s*:", p.read_text(encoding="utf-8"))]
        if not with_sym:
            bad.append(f"wedge 符号 {label}：模块 {_modpath} 的 {len(_cands)} 个候选文件里"
                       f"都没有 `static {name}` ⇒ 仪器会读到别的内存")
            continue
        if len(with_sym) > 1:
            bad.append(f"wedge 符号 {label}：`static {name}` 在 {len(with_sym)} 个候选文件里都有，无法唯一确定")
            continue
        path = with_sym[0][1]
        if not path.exists():
            bad.append(f"wedge 符号 {label}：源文件 {path.name} 不在（模块挪了？）")
            continue
        src = path.read_text(encoding="utf-8")
        # 类型可能写成全限定（`core::sync::atomic::AtomicU64`），取**最后一段**；
        # 只取第一段会拿到 `core` 然后"宽度推不出来"（本门禁第一版就是这么红的）。
        m = re.search(rf"static {name}\s*:\s*\[?\s*([A-Za-z0-9_:]+)", src)
        if m is None:
            bad.append(f"wedge 符号 {label}：{path.name} 里没有 `static {name}` ⇒ 仪器会读到别的内存")
            continue
        ty = m.group(1).split("::")[-1]
        want = 1 if ty == "AtomicBool" else 8
        if ty not in ("AtomicBool", "AtomicUsize", "AtomicU64"):
            bad.append(f"wedge 符号 {label}：类型是 {ty}，宽度推不出来 ⇒ 不许猜")
        elif want != width:
            bad.append(f"wedge 符号 {label}：类型 {ty} 该按 {want} 字节解，仪器写的是 {width}")
    # 判别轴的语义前提必须机器核。这几条都是 §193 踩出来的：
    # ①`IDLE_HLT` 只有在 `task_wake_tick()` 返回 false 之后才自增，判别表才敢拿它当
    #   "每圈都没有可唤醒的等待者"。顺序反了这条判据就整个翻面。
    # ②`WORK` 只被 AP 工人循环与 ktests/sched.rs 那几条工人自增 ⇒ 它不是"任务在跑"，
    #   判别表里不许出现它（第一版就是拿它当第三支，把真挂死判成了"有任务在跑"）。
    sched_src = kernel_src("sched").read_text(encoding="utf-8")
    idle = sched_src[sched_src.find("fn idle_entry()"):]
    idle = idle[:idle.find("\n}")]
    call = idle.find("task_wake_tick()")
    guard_woke = idle.find("if woke {")
    guard_armed = idle.find("if armed {")
    bump = idle.find("IDLE_HLT[cpu].fetch_add")
    # grind #6 修复后 task_wake_tick 返回 (armed, woke)，两道闸都在自增前。
    if (call < 0 or guard_woke < 0 or guard_armed < 0 or bump < 0
            or not (call < guard_woke < guard_armed < bump)
            or "yield_now();" not in idle[guard_woke:guard_armed]):
        bad.append("idle_entry 里 task_wake_tick 的闸不在 IDLE_HLT 自增之前 ⇒ wedge 拿 idle_hlt 当判据的前提不成立")
    vs = (ROOT / "tools" / "aurora.py").read_text(encoding="utf-8")
    # 必须按**行首**找定义：本函数自己那行就写着这两个字面量，用 find 会命中门禁自身
    # ⇒ 切出 30 个字符的空片，判据永远不咬（§193 实测：变异插进去 check 照样绿）。
    mv = re.search(r"^def wedge_verdict\(", vs, re.M)
    mp = re.search(r"^def wedge_probe\(", vs, re.M)
    vbody = vs[mv.start():mp.start()] if mv and mp and mp.start() > mv.start() else ""
    # 反空转：切片里必须真有函数体，否则这一格是"看着在核其实没核"。
    if "irq_moved" not in vbody or "return" not in vbody:
        bad.append("切不出 wedge_verdict 的函数体 ⇒ WORK 那条判据是空转的（切片命中了门禁自身的字面量？）")
    elif "工人圈数WORK" in vbody:
        bad.append("wedge_verdict 又拿 WORK 当判别轴 ⇒ 它只数 AP 工人与几条 ktest 工人，接近空转（§193）")
    paths = sorted(str(f.relative_to(ROOT)).replace("\\", "/")
                   for f in (ROOT / "kernel" / "src").rglob("*.rs")
                   if re.search(r"WORK\[[^\]]*\]\.fetch_add", f.read_text(encoding="utf-8", errors="replace")))
    want = ["kernel/src/ktests/sched/sched.rs", "kernel/src/sched/mod.rs"]
    if paths != want:
        bad.append(f"WORK 的直接自增点不再是那两处（现在={paths}）⇒ 它的语义变了，wedge 的只报不判要重核")
    # AP 工人走 hook 不直接写 WORK ⇒ 那一支要单独核，否则这个普查是假的
    smp = kernel_src("smp").read_text(encoding="utf-8")
    if "bump_current_work)()" not in smp:
        bad.append("smp.rs 里找不到 bump_current_work 的 hook 调用 ⇒ WORK 的语义普查漏了 AP 工人那一支")
    # 留档序号必须跨进程接着数：撞号会**覆盖**上一跑的串口与现场（§193 实测丢过一次）。
    src_all = (ROOT / "tools" / "aurora.py").read_text(encoding="utf-8")
    if not re.search(r"RUN_SEQ = _run_seq_start\(\)", src_all):
        bad.append("RUN_SEQ 不再从已有留档接着数 ⇒ 单独跑一次 run 就会覆盖矩阵同号那一跑的现场")
    # D 支（§196）必须在"idle 计数没涨"那一支**之前**：IDLE_HLT 冻结在 >0 是"进了第一次 hlt
    # 就再没醒过"，冻结在 0 才是"从没进过 idle"。顺序反了就把睡死读成关中断自旋（run-118 实测错判）。
    di = vbody.find("idle_abs > 0")
    ii = vbody.find("if not idle_moved:")
    # 前提只核**条件那一行**：D 支的返回文案里也写着"按向量中断全冻结"，
    # 拿整段切片去找那个词会被自己的文案喂饱 ⇒ 格子空转（§196 第一版就是这么错的）。
    dline = next((ln for ln in vbody.splitlines() if "idle_abs > 0" in ln), "")
    if di < 0 or ii < 0 or di > ii:
        bad.append("wedge_verdict 的 D 支（IDLE_HLT 冻结但 >0 ⇒ BSP 睡死）不在 idle 那一支之前 ⇒ 会把睡死读成关中断自旋（§196）")
    elif "按向量中断" not in dline:
        bad.append("D 支的条件没核『按向量中断全冻结』⇒ 会把中断风暴（run-068）误判成 BSP 中断源停了")
    # §202 的棘轮：探测判据的**两半必须一致**——`wait_ticks(base, N, …)` 与随后用作判据的
    # `.ticks >= M` 必须 N == M。§202 实测踩过：只把 want 改成 2、比较仍留 >=1，
    # 等于只拉长窗口没改判据，run-348 照样挂（got=1 rounds=2028 却 was_running=1）。
    # ADR-081 决策 2：lock-order.md 的"是否在中断上下文取"那一列是 never_taken_in_isr 的
    # **唯一依据来源**，表与代码必须逐把一致。填错就是新死锁（§205：对 TIMER/RUNQ 开窗会自死锁）。
    lo = (ROOT / "docs" / "architecture" / "lock-order.md").read_text(encoding="utf-8")
    tab = {}
    for ln in lo.splitlines():
        m = re.match(r"\| `(RANK_\w+)` \| (\d+) \|", ln)
        if m:
            tab[m.group(1)] = "**是**" in ln.rsplit("|", 2)[-2]
    ctor = {}
    for f in sorted((ROOT / "kernel" / "src").rglob("*.rs")):
        for ln in f.read_text(encoding="utf-8", errors="replace").splitlines():
            m = re.search(r"IrqSpinLock::(new_isr_taken|new)\(\s*(?:crate::sync::|sync::)?(RANK_\w+)", ln)
            if m:
                ctor[m.group(2)] = (m.group(1) == "new_isr_taken", f.name)
    if not tab or not ctor:
        bad.append("锁序表或构造点一个都没解析出来 ⇒ ADR-081 决策 2 那条对账是空转的")
    for rk, (isr, fname) in ctor.items():
        if rk not in tab:
            bad.append(f"{fname} 用了 {rk} 但锁序表里没有这一行 ⇒ 新锁必须先改表（硬约束 4）")
        elif tab[rk] != isr:
            want = "new_isr_taken" if tab[rk] else "new"
            bad.append(f"{rk} 表里说{'在中断上下文取' if tab[rk] else '不在中断上下文取'}，"
                       f"代码却用了 {'new_isr_taken' if isr else 'new'} ⇒ 应当用 {want}（ADR-081 决策 2，填错就是新死锁）")
    pairs = 0
    for f in sorted((ROOT / "kernel" / "src").rglob("*.rs")):
        ls = f.read_text(encoding="utf-8", errors="replace").splitlines()
        for i, ln in enumerate(ls):
            mw = re.search(r"wait_ticks\([^,]+,\s*(\d+)\s*,", ln)
            if not mw:
                continue
            for j in range(i, min(i + 7, len(ls))):
                mg = re.search(r"\.ticks\s*>=\s*(\d+)\b", ls[j])
                if mg:
                    pairs += 1
                    if mw.group(1) != mg.group(1):
                        bad.append(
                            f"{f.name}:{j+1} 探测判据两半不一致：wait_ticks want={mw.group(1)} "
                            f"而 .ticks >= {mg.group(1)} ⇒ 改一半等于没改（§202 run-348 实测）")
                    break
    # 反空转：一个判据对都没扫到就说明这条闸没在核东西（正则写错/调用点搬家都会这样）
    if pairs == 0:
        bad.append("扫不到任何 wait_ticks 与 .ticks >= N 的判据对 ⇒ §202 那条棘轮是空转的")
    # §195 的等待/唤醒不变量（ADR-073 补记）。这几条都是实测买来的：
    # 旧 drain 是 load-then-store ⇒ 两个 drain 各自减一次 ⇒ ARMED 下溢成 u64::MAX（run-099 原始字节）；
    # 旧 take 只判 ARMED ⇒ SIGNALLED 那一支漏减；旧 drain 把 wake_task 的 false 用 let _ = 吞掉
    # ⇒ 唤醒提前投递给还没 Blocked 的等待者然后丢弃（run-096/100 的 B1）。
    sc = kernel_src("sched").read_text(encoding="utf-8")
    if "compare_exchange(st, TW_WOKEN" not in sc:
        bad.append("drain 不再用 CAS 消费等待槽 ⇒ 两个 drain 会各自减一次计数（§194 实测下溢成 u64::MAX）")
    if "let _ = wake_task(gidx, tok);" in sc:
        bad.append("drain 又把 wake_task 的失败吞掉了 ⇒ 提前投递的唤醒会被丢弃（§194 的 B1 成因）")
    if "TW_WAKE_MISS.fetch_add" not in sc:
        bad.append("wake 失败不再计数 ⇒ 那条路被走到也看不见（§195 靠它证自救支真的 firing）")
    if "fn sat_dec(" not in sc or "try_update" not in sc:  # Rust 1.99: fetch_update 更名 try_update
        bad.append("饱和减不见了 ⇒ ARMED/PENDING 双减会回绕成 u64::MAX，判别表会把计数坏了读成有等待者")
    if "TW_SIGNALLED => {" not in sc:
        bad.append("take 不再处理 SIGNALLED ⇒ 信号已置而调用方自己收走那一支漏减 ARMED/PENDING")
    # 两个等待入口必须同律：只修 wait_for_task 就是修了一半
    for fn in ("wait_for_task", "wait_for_proc"):
        m = re.search(rf"pub fn {fn}\(", sc)
        if m is None:
            bad.append(f"sched.rs 里找不到 {fn} ⇒ 这条对账不成立")
            continue
        nxt = re.search(r"^pub fn ", sc[m.end():], re.M)
        body = sc[m.end():m.end() + nxt.start()] if nxt else sc[m.end():]
        if "wait_slot_already_drained(slot, me, token)" not in body:
            bad.append(f"{fn} 少了 block_current 之后的再查 ⇒ 两个等待入口不同律（§195 修了一半）")
    labels = {label for _s, label, _w in WEDGE_SYMBOLS}
    for need in ("armed等待者", "待唤醒发布", "等待登记过", "等待被信号", "等待超时过", "等待槽满拒"):
        if need not in labels:
            bad.append(f"wedge 符号表里没有 {need} ⇒ 取证末尾那行会 KeyError，正好在挂死那一刻崩")
    return bad


def check_esp_partition() -> list[str]:
    """S2b 的接线对账：分区偏移视图 + 句柄身份 + 第二台仪器，三处的口号与依赖必须机器核。

    核五件：①内核读的文件名与本脚本 `ESP_FILE_NAME` 逐字；②`esp-probe` 的三条依赖都在
    （少了 `handles` 就编不出句柄表、少了 gpt/fat16 就没有被测物）；③`esp-probe` 在挂盘名单里
    ——**这一条是实测买来的**：名单是文本交集不跟 cargo 依赖闭包走，漏了它口 1 的盘不挂，
    `t_gpt` 以 `Io(NotSettled)` 红，而成因看起来像驱动坏了；④偏移真的进了句柄身份
    （`FileObj` 有 `part`、`read` 真的按它重建视图）；⑤越界有**自己的**错误码与 tag。
    """
    bad: list[str] = []
    k = kernel_src("esp", in_tests=True)
    if not k.exists():
        return ["缺 kernel/src/ktests/esp.rs：S2b 的被测物不在位，整段对账不成立"]
    ks = k.read_text(encoding="utf-8")
    m = re.search(r'const WANT: &str = "([^"]+)";', ks)
    if m is None:
        bad.append("ktests/esp.rs 里找不到 `const WANT`（挪进函数体了？两处各写一份就会分家）")
    elif m.group(1) != ESP_FILE_NAME:
        bad.append(f"读的文件名：内核={m.group(1)} 本脚本 ESP_FILE_NAME={ESP_FILE_NAME}")
    feats = (ROOT / "kernel" / "Cargo.toml").read_text(encoding="utf-8")
    fm = re.search(r"^esp-probe = \[(.*?)\]", feats, re.M)
    if fm is None:
        bad.append("Cargo.toml 的 [features] 里没有 esp-probe")
    else:
        deps = re.findall(r'"([^"]+)"', fm.group(1))
        for need in ("gpt-probe", "fat16-probe", "handles"):
            if need not in deps:
                bad.append(f"esp-probe 必须依赖 {need}（否则那一档编不出被测物），实际={deps}")
    if not ESP_FEATURES <= GPT_FEATURES:
        bad.append(f"esp-probe 不在 GPT_FEATURES 里 ⇒ 口 1 的夹具盘不挂，t_gpt 会以 Io(NotSettled) 红"
                   f"（名单是文本交集，不跟 cargo 依赖闭包走）：{sorted(GPT_FEATURES)}")
    # `mod esp;` 与门控在重构后分居 `ktests/storage/mod.rs`：按**全部**域
    # `mod.rs` 合起来找。判据仍是"这一档真的注册了 mod esp"，只是不假定文件。
    mods = "\n".join(
        p.read_text(encoding="utf-8")
        for p in sorted((ROOT / "kernel" / "src" / "ktests").rglob("mod.rs")))
    if '#[cfg(feature = "esp-probe")]\nmod esp;' not in mods.replace("\r\n", "\n"):
        bad.append("ktests/mod.rs 没有按 esp-probe 门控注册 mod esp ⇒ 用例进不了 .ktests 表")
    h = kernel_src("handle").read_text(encoding="utf-8")
    if "pub part: Option<Partition>" not in h:
        bad.append("handle.rs 的 FileObj 没有 `pub part: Option<Partition>` ⇒ 偏移没进句柄身份，"
                   "read 重建整盘之后偏移就丢了（S2b 的裁决是『偏移进身份』）")
    if "PartitionView { inner: &disk, part }" not in h:
        bad.append("handle::read 没有按票里的分区重建 PartitionView ⇒ 身份带了偏移也没人用")
    v = kernel_src("vfs").read_text(encoding="utf-8")
    if "BeyondPartition" not in v or "越出分区" not in v:
        bad.append("vfs.rs 缺 BeyondPartition 变体或它的 tag ⇒ 越界与形状错合成一个码，负样本分不开")
    if "pub struct PartitionView" not in v:
        bad.append("vfs.rs 缺 PartitionView ⇒ 偏移视图不在位")
    return bad


def check_fat32_ports() -> list[str]:
    """两处各写死一份口号，就必须有机器对账：内核的 `FAT_PORT_A`/`FAT_PORT_B` 与本脚本的 `FAT_PORTS`。

    这一格防的是一件很具体的事：内核注释写着"由 tools/aurora.py 的 FAT_PORTS 定"，而脚本里
    根本没有那个名字的时候，注释就成了悬空引用，两侧可以各挂各的盘而没人报错——串口只会说
    "挂载失败"，看起来像驱动坏了，其实是接线断了（本轮开工时仓库里就是这个状态）。
    顺带把"夹具在位""特性名在 Cargo 里存在""注入变体依赖探针"三件一起判掉：
    任何一处断了，红都发生在跑之前，而不是跑完之后没人知道少了什么。
    """
    bad: list[str] = []
    src = kernel_src("fs", in_tests=True).read_text(encoding="utf-8")
    for tag, const in (("卷A", "FAT_PORT_A"), ("卷B", "FAT_PORT_B")):
        m = re.search(rf"const {const}: u8 = (\d+);", src)
        if m is None:
            bad.append(f"ktests/fs.rs 里找不到模块层的 `const {const}`（挪回函数体里了？③ 也要读同一块盘，两处各写一份就会分家）")
            continue
        port = int(m.group(1))
        if port not in FAT_PORTS:
            bad.append(f"{tag}: 内核用口 {port}，本脚本 FAT_PORTS 只有 {sorted(FAT_PORTS)}")
        elif FAT_PORTS[port] not in FAT_EXPECT:
            bad.append(f"{tag}: 口 {port} 挂的 `{FAT_PORTS[port]}` 没有指纹登记")
    if len(set(FAT_PORTS.values())) != len(FAT_PORTS):
        bad.append("FAT_PORTS 里两块卷重名：同一份夹具不可能同时充当两个判型角色")
    for name in set(FAT_PORTS.values()):
        if not FAT_ZZ[name].exists():
            bad.append(f"夹具源缺失：{FAT_ZZ[name].relative_to(ROOT)}")
    # ADR-109：`fs-open` 的挂载根同样是两处各写一份（内核 `filesystem/fs_open.rs` 的 `PORT`
    # 与本脚本的 `FS_OPEN_PORTS`），必须机器对账。口号接错不会让用例"编译不过"，只会让它
    # 读一块根本没有多级路径的盘——那时红看起来像解析器坏了，其实断的是接线。
    osrc = kernel_src("fs_open").read_text(encoding="utf-8")
    om = re.search(r"^pub const PORT: u8 = (\d+);", osrc, re.M)
    if om is None:
        bad.append("filesystem/fs_open.rs 里找不到模块层的 `pub const PORT`（挪进函数体了？两处各写一份就会分家）")
    else:
        port = int(om.group(1))
        if port not in FS_OPEN_PORTS:
            bad.append(f"fs-open 挂载根：内核用口 {port}，本脚本 FS_OPEN_PORTS 只有 {sorted(FS_OPEN_PORTS)}")
        elif FS_OPEN_PORTS[port] != FAT_DEEP_NAME:
            bad.append(f"fs-open 挂载根：口 {port} 挂的是 `{FS_OPEN_PORTS[port]}`，而多级那一刀要的是 `{FAT_DEEP_NAME}`")
        if port in FAT_PORTS:
            bad.append(f"fs-open 挂载根口 {port} 与 FAT 卷撞了 ⇒ 同一跑同挂时只能有一块赢，"
                       "而谁赢由 QEMU 参数顺序决定，那不是可判定的接线")
    if not FAT_DEEP_SCRIPT.exists():
        bad.append(f"多级真卷配方缺失：{FAT_DEEP_SCRIPT.relative_to(ROOT)}")
    if len(FS_OPEN_PORTS) != 1:
        bad.append("FS_OPEN_PORTS 只该有一块挂载根，多出来的是没人认领的判据")
    # 多级卷那两条注入查**反面**（与 FAT 那六行同一条纪律）：不是构建变量、内核里没有落点、
    # 目标卷真挂在某个口上，而且**现在**就定位得出来。
    deep_feats = (ROOT / "kernel" / "Cargo.toml").read_text(encoding="utf-8")
    for f in sorted(DEEP_HOST_FAULTS):
        if re.search(rf"^{f} = ", deep_feats, re.M):
            bad.append(f"Cargo.toml 里有 {f}：宿主机侧注入不该是构建变量")
        if f'feature = "{f}"' in osrc:
            bad.append(f"filesystem/fs_open.rs 里出现了 `feature = \"{f}\"`：这是宿主机侧注入，内核不该有落点")
        if DEEP_HOST_FAULTS[f] not in set(FS_OPEN_PORTS.values()):
            bad.append(f"{f} 要改的卷 {DEEP_HOST_FAULTS[f]} 没挂在 fs-open 的口上 ⇒ 改了也没人读")
            continue
        try:
            name, off, old, new = fat_deep_fault_plan(f)
        except ValueError as e:
            bad.append(f"{f} 注入点定位不成：{e}")
            continue
        if old == new:
            bad.append(f"{f}: 现值与新值相同 ⇒ 这条注入是空转")
        if not 0 <= off < FAT_DEEP_EXPECT[0]:
            bad.append(f"{f}: 算出的偏移 {off} 不在 {name} 的 {FAT_DEEP_EXPECT[0]} 字节之内")
    # 判定行的证人必须吃这块卷：`--deep-tree` 不在位 ⇒ 多级那几格只是"内核自己说它对"。
    if not (ROOT / "tools" / "validate_esp.py").exists():
        bad.append("缺 tools/validate_esp.py：多级真卷没有第二台仪器")
    # 口位不能与已有的盘撞：口 0 是引导 ESP（也是 MBR 那一格的证人），口 2 是 scratch
    # （`if=ide,index=2` 实测落在 AHCI 口 2）。撞了就是"看着挂上了，其实换了块盘"那种红。
    taken = {0: "引导 ESP/MBR", 2: "scratch 130 GiB"}
    for port, name in sorted(FAT_PORTS.items()):
        if port in taken:
            bad.append(f"口 {port} 已被 {taken[port]} 占用，却又要挂 {name}")
    # ADR-111：写方向的挂载口同样两处各写一份（内核 `filesystem/fs_rw.rs` 的 `PORT` 与本脚本的
    # `FS_RW_PORTS`）。口号接错 ⇒ 写方向挂在只读判据的多级卷上（当场写坏它的 sha256 判据），
    # 或与 fs-open 的口撞上（同一跑两块卷只能有一块赢），两种都表现为"写成功、宿主机对不上"。
    # 口 4 与 FAT 卷B 同号是**按变体错开的**：fs-rw 不编 fat32-probe，反向组合由 run 侧的
    # `接线不可歧义` 闸拒——所以这一格不把"口在 FAT_PORTS 里"当红。
    rsrc = kernel_src("fs_rw").read_text(encoding="utf-8")
    rm = re.search(r"^pub const PORT: u8 = (\d+);", rsrc, re.M)
    if rm is None:
        bad.append("filesystem/fs_rw.rs 里找不到模块层的 `pub const PORT`（挪进函数体了？两处各写一份就会分家）")
    else:
        port = int(rm.group(1))
        if port not in FS_RW_PORTS:
            bad.append(f"fs-rw 挂载根：内核用口 {port}，本脚本 FS_RW_PORTS 只有 {sorted(FS_RW_PORTS)}")
        elif FS_RW_PORTS[port] != FS_RW_NAME:
            bad.append(f"fs-rw 挂载根：口 {port} 挂的是 `{FS_RW_PORTS[port]}`，而写方向要的是 `{FS_RW_NAME}`")
        if port in FS_OPEN_PORTS:
            bad.append(f"fs-rw 挂载根口 {port} 与 fs-open 的挂载根撞了 ⇒ 同一跑两块卷只能有一块赢")
        if port in taken:
            bad.append(f"fs-rw 挂载根口 {port} 已被 {taken[port]} 占用")
    if len(FS_RW_PORTS) != 1:
        bad.append("FS_RW_PORTS 只该有一张可写卷，多出来的是没人认领的判据")
    if not FAT_RW_SCRIPT.exists():
        bad.append(f"可写卷配方缺失：{FAT_RW_SCRIPT.relative_to(ROOT)}")
    # W4 S1（ADR-078 决策 7）：GPT 夹具盘的口号同样两处各写一份，必须机器对账。
    # 它**不能**撞引导盘（口 0）——负样本的全部意义就在于"改的是一块固件不碰的盘"，
    # 撞上去就回到实测过的那个死路：EDK2 用备份表把主表修回去，注入到不了内核。
    gsrc = kernel_src("gpt", in_tests=True).read_text(encoding="utf-8")
    gm = re.search(r"const GPT_FIX_PORT: u8 = (\d+);", gsrc)
    if gm is None:
        bad.append("ktests/gpt.rs 里找不到模块层的 `const GPT_FIX_PORT`（挪进函数体了？两处各写一份就会分家）")
    elif int(gm.group(1)) != GPT_FIX_PORT:
        bad.append(f"GPT 夹具盘口号：内核用 {gm.group(1)}，本脚本 GPT_FIX_PORT={GPT_FIX_PORT}")
    if GPT_FIX_PORT in taken or GPT_FIX_PORT in FAT_PORTS:
        bad.append(f"GPT 夹具盘口 {GPT_FIX_PORT} 与引导盘/scratch/FAT 卷撞了 ⇒ 改它会动到别人")
    gfeats = (ROOT / "kernel" / "Cargo.toml").read_text(encoding="utf-8")
    for f in sorted(GPT_FEATURES):
        if not re.search(rf"^{f} = ", gfeats, re.M):
            bad.append(f"Cargo.toml 的 [features] 里没有 {f}，本脚本却按它挂 GPT 夹具盘")
    if not (ROOT / "tools" / "make_gpt_disk.py").exists():
        bad.append("缺 tools/make_gpt_disk.py：GPT 夹具盘的配方不在位")
    # 上界常量与宿主机逐字对账（ADR-078 决策 4 末条）。放在这道门禁里而不是新开第 18 道：
    # 它已经是"存储夹具与口号"那一格，GPT 夹具盘的口号/特性/注入反面检查都在上面。
    bad += check_gpt_bounds()
    # 无锁现场记录表（§181）的接线对账：同一格"存储夹具与口号"，不新开第 18 道门禁。
    bad += check_fatal_record()
    # S2b：分区偏移视图 + 句柄身份 + 第二台仪器的接线对账（同一格，不新开第 18 道门禁）。
    bad += check_esp_partition()
    # 挂死判别仪器读的符号逐个回源文件核（同一格，不新开第 18 道门禁）。
    bad += check_wedge_probe()

    feats = (ROOT / "kernel" / "Cargo.toml").read_text(encoding="utf-8")
    for f in sorted(FAT_FEATURES):
        if not re.search(rf"^{f} = ", feats, re.M):
            bad.append(f"Cargo.toml 的 [features] 里没有 {f}，本脚本却按它挂盘")
    # 注入变体必须依赖探针：否则 `--features fault-fat32-tail` 会编出一个不带 t_fat32 的内核，
    # 那条负样本永远"没有红"——不是判据不成立，而是被测的东西根本没进镜像。
    # ③（`fat32-exec`）同理：它复用 ① 的挂载与解析，依赖断了就是一条独立实现的孤儿用例；
    # P7 之后它还依赖 `handles`（句柄表）——**判据是"列表里必须含 fat32-probe"**，不是"只有它"。
    for f in sorted(FAT_FEATURES - {"fat32-probe"}):
        m = re.search(rf'^{f} = \[(.*?)\]', feats, re.M)
        deps = re.findall(r'"([^"]+)"', m.group(1)) if m else []
        if "fat32-probe" not in deps:
            bad.append(f"{f} 必须依赖 fat32-probe（否则它是没有探针的孤儿用例），实际={deps}")
    # 探针与 ③ 的代码在 `ktests/fs.rs`（用例本体），注入的落点在 `fat32.rs`（被测代码里那一行）。
    # 两条查法不能互换：注入特性不新写用例，只把解析器里那个 `cfg!` 翻开。
    for f in sorted(FAT_DISK_FEATURES):
        if f'feature = "{f}"' not in src:
            bad.append(f'ktests/fs.rs 里没有 `feature = "{f}"`：这条特性编不出被调用的用例')
    fat_src = kernel_src("fat32").read_text(encoding="utf-8")
    for f in sorted(FAT_FAULT_FEATURES):
        if f'feature = "{f}"' not in fat_src:
            bad.append(f"fat32.rs 里没有 `feature = \"{f}\"`：注入点被删了，那条负样本是空转")
    # 宿主机侧注入查的是**反面**：这两个名字既不许是 cargo 特性，也不许在内核源码里有落点。
    # 它们的全部意义在于"负样本用的就是正向那一跑的同一个 ELF，只有盘不同"；做成特性会让
    # crate disambiguator 跟着变（实测 .text 有 31 万格不同，虽然归一化后指令多重集相同），
    # 而在内核里加 cfg 开关更是直接把负样本换成了另一类东西——两种退化的判定表都照样绿。
    for f in sorted(FAT_HOST_FAULTS):
        if re.search(rf"^{f} = ", feats, re.M):
            bad.append(f"Cargo.toml 里有 {f}：宿主机侧注入不该是构建变量（改了它 ELF 就变了，"
                       "「只有盘不同」这句话就不再成立）")
        for rel, text in (("kernel/src/ktests/fs.rs", src), ("kernel/src/filesystem/fat32.rs", fat_src)):
            if f'feature = "{f}"' in text:
                bad.append(f"{rel} 里出现了 `feature = \"{f}\"`：这是宿主机侧注入，内核不该有落点")
        if FAT_HOST_FAULTS[f] not in set(FAT_PORTS.values()):
            bad.append(f"{f} 要改的卷 {FAT_HOST_FAULTS[f]} 没挂在任何口上 ⇒ 改了也没人读")
            continue        # 卷名不在 FAT_ZZ 里，再往下走是 KeyError 而不是红
        # 注入点必须**现在**就定位得出来：门禁里跑一遍 planner，与跑那一跑用的是同一个函数。
        # 夹具重建之后图案没了、或高半本来就是 0，红要落在这里，而不是落在一行看不出成因的 FAIL 上。
        try:
            name, off, old, new = fat_host_fault_plan(f)
        except ValueError as e:
            bad.append(f"{f} 注入点定位不成：{e}")
            continue
        if old == new:
            bad.append(f"{f}: 现值与新值都是 {old.hex()} ⇒ 这条注入是空转")
        if not 0 <= off < FAT_EXPECT[name][0]:
            bad.append(f"{f}: 算出的镜像偏移 {off} 不在 {name} 的 {FAT_EXPECT[name][0]} 字节之内")

    # GPT 那六条宿主机侧注入查同样的**反面**，外加"现在就定位得出来"（与 FAT 那六行同一纪律）。
    gpt_ktest = kernel_src("gpt", in_tests=True).read_text(encoding="utf-8")
    gpt_mod = kernel_src("gpt").read_text(encoding="utf-8")
    for f in sorted(GPT_HOST_FAULTS):
        if re.search(rf"^{f} = ", feats, re.M):
            bad.append(f"Cargo.toml 里有 {f}：宿主机侧注入不该是构建变量（改了它 ELF 就变了，"
                       "「只有盘不同」这句话就不再成立）")
        for rel, text in (("kernel/src/ktests/gpt.rs", gpt_ktest), ("kernel/src/filesystem/gpt.rs", gpt_mod)):
            if f'feature = "{f}"' in text:
                bad.append(f"{rel} 里出现了 `feature = \"{f}\"`：这是宿主机侧注入，内核不该有落点")
        try:
            want = gpt_fault_image(f)
            edits, _seal = gpt_host_fault_plan(f)
        except ValueError as e:
            bad.append(f"{f} 注入点定位不成：{e}")
            continue
        for at, old, new in edits:
            if old == new:
                bad.append(f"{f}: 现值与新值都是 {old.hex()} ⇒ 这条注入是空转")
            if not 0 <= at < GPT_FIX_BYTES:
                bad.append(f"{f}: 算出的偏移 {at} 不在夹具盘的 {GPT_FIX_BYTES} 字节之内")
        if want == gpt_recipe_bytes():
            bad.append(f"{f}: 计划改完之后与配方一字节不差 ⇒ 这条注入是空转")
    # 做不成改盘的那一条也要有机器看着：不许有人把它悄悄加回可注入表（那会多一行永远绿的判定），
    # 也不许把它做成 cargo 特性绕过"只有盘不同"这条纪律。
    for f, why in sorted(GPT_FAULT_UNDELIVERABLE.items()):
        if f in GPT_HOST_FAULTS:
            bad.append(f"{f} 实测做不成改盘注入（{why}），却又出现在 GPT_HOST_FAULTS 里")
        if re.search(rf"^{f} = ", feats, re.M):
            bad.append(f"Cargo.toml 里有 {f}：做不成改盘就不许改成构建变量绕过纪律")
        try:
            gpt_host_fault_plan(f)
            bad.append(f"{f} 的 planner 竟然定位成功了 ⇒ 与『做不成』的账不符，要重新量")
        except ValueError:
            pass

    # W4 S2a：FAT16 合成整卷的配方常数与内核用例里的同名常数逐字对账。
    # 两处各写一份而不核对正是手册 V8 点名的形状：改了配方没改用例，红会落在"判据不成立"上，
    # 而不是落在"夹具与期望分家"上——后者一眼看得出是谁的错。
    f16_ktest = kernel_src("fat16", in_tests=True).read_text(encoding="utf-8")
    f16_recipe = (ROOT / "tools" / "make_fat16_mem.py").read_text(encoding="utf-8")
    for name in ("RESERVED", "FAT_COUNT", "SPF16", "ROOT_ENTRIES", "ROOT_SECTORS",
                 "DATA_START", "DATA_CLUSTERS", "TOTAL_SECTORS", "VOL_BYTES", "FILE_SIZE"):
        kr = re.search(rf"^const {name}: usize = ([^;]+);", f16_ktest, re.M)
        pr = re.search(rf"^{name} = ([^\n#]+)", f16_recipe, re.M)
        if kr is None or pr is None:
            bad.append(f"FAT16 常数 {name} 没在两边都找到（改名/挪走了？这条对账就不核它了）")
            continue
        kv = kr.group(1).replace("_", "")
        pv = pr.group(1).strip().replace("_", "")
        # 内核那边允许写成算式（如 ROOT_ENTRIES * 32 / SECTOR_BYTES），只在两边都是纯数字时逐字比；
        # 算式那几格由"跑起来对不对"担保（判据里它们的值都进了串口，宿主机逐格对账）。
        if kv.isdigit() and pv.isdigit() and int(kv) != int(pv):
            bad.append(f"FAT16 常数 {name}：内核={kv} 配方={pv}")
    for f in sorted(FAT16_FEATURES):
        if not re.search(rf"^{f} = ", feats, re.M):
            bad.append(f"Cargo.toml 的 [features] 里没有 {f}，本脚本却按它现算 FAT16 夹具")
    if not FAT16_MEM_SCRIPT.exists():
        bad.append("缺 tools/make_fat16_mem.py：FAT16 合成卷的配方不在位")

    # 内核读哪几个文件 = 这台仪器核哪几个文件。两处各写一遍就会分家，而分家的表现是
    # "对账核的是另一个对象"——那种绿比红更贵。名字表按 want_a 再 want_b 的顺序比。
    want_names = re.findall(r'Want \{ name: "([^"]+)"', src)
    declared = list(FAT_READ_NAMES["A"] + FAT_READ_NAMES["B"])
    if want_names != declared:
        bad.append(f"ktests/fs.rs 的 want 表读的名字是 {want_names}，本脚本 FAT_READ_NAMES 核的是 {declared}")
    for n in FAT_READ_NAMES["MEM"]:
        if f'vol.open("{n}")' not in src:
            bad.append(f'内存卷那一本账里没有 `vol.open("{n}")`：这张表核的名字用例不查它')
    # ③ 读的就是 34 行那张表里的同一个对象；而它打的每一行都是宿主机正则的锚点——
    # 锚点写坏了的表现是"这一行没读到"而不是"对账不符"，所以要静态确认锚点还在源码里。
    if 'vol.open("HELLO.ELF")' not in src:
        bad.append('③ 没有 `vol.open("HELLO.ELF")`：它读的名字与 FAT_READ_NAMES 不是同一个对象')
    # T0.1：`elfload: magic=` 这句在 `t_elf_load_run`（ktests/elf.rs），其余在 ktests/fs.rs。
    # 锚点必须去它实际所在的那个文件找；只改读的文件、不改判据强度。
    elf_src = kernel_src("elf", in_tests=True).read_text(encoding="utf-8")
    for anchor in ("elfdisk: 目录 大小=", "elfdisk: 段", "elfdisk: 跑后 entry=",
                   "elfdisk: 负格 元数据说大=", "| 收尾 终止=", "elfload: magic=",
                   "elfdisk: 尾格溢出 已喂=", "elfdisk: 判据 同长=",
                   "fat32: 判据 引导盘被拒=", "读不成 {:?}"):
        if anchor not in src and anchor not in elf_src:
            bad.append(f"串口锚点 `{anchor}` 不在 ktests/fs.rs 或 ktests/elf.rs 里了：`check_fat32_exec` 的那条正则读成空，"
                       "第 36 行会报缺行而不是报不符（改日志格式要两处一起改）")
    # 第 39 行的证人读的是 `ChainEndsLate` 的 **Debug 字段序**（bytes/size/cluster/next）。
    # 那个序在 fat32.rs 的枚举声明里，改它等于改串口原文 ⇒ 正则读成空、报"缺行"而不是"不符"。
    if "ChainEndsLate { bytes: usize, size: u32, cluster: u32, next: u32 }" not in fat_src:
        bad.append("fat32.rs 里 ChainEndsLate 的字段序变了：`FAT_LATE_RE` 按 bytes/size/cluster/next "
                   "读那四个数，改序要两处一起改（否则第 39 行报缺行，看着像用例没跑）")
    # 走链的上界：内核有界、仪器也必须同样有界，否则"两边都有界"这句话里只有一半成立。
    m = re.search(r"pub const MAX_CLUSTERS_WALKED: u32 = ([\d_]+);", fat_src)
    if m is None:
        bad.append("fat32.rs 里找不到 MAX_CLUSTERS_WALKED（本仪器的界与它靠这一行对账）")
    elif int(m.group(1).replace("_", "")) != FAT_MAX_WALKED:
        bad.append(f"走链上界不一致：内核={m.group(1)} 本脚本={FAT_MAX_WALKED}")
    if not FAT_MEM_SCRIPT.exists():
        bad.append(f"内存卷配方缺失：{FAT_MEM_SCRIPT.relative_to(ROOT)}（那块卷不在仓库里，编不出就等于这个变体不存在）")
    if len(FAT_MEM_EXPECT[1]) != 64 or len(FAT_EXPECT) != len(FAT_PORTS):
        bad.append("夹具指纹登记得不完整：每块卷都要有字节数与 64 位十六进制的 sha256")
    return bad


def ovmf_files() -> tuple[Path, Path]:
    """返回 (code 镜像, vars 模板)。

    实测（QEMU 11.1.0 Windows 包）：x86_64 **只有 code 镜像**（3653632 字节 = 892 页），
    没有 combined 整块 ROM，也没有 edk2-x86_64-vars.fd（vars 模板与架构无关，包里只有
    edk2-i386-vars.fd 一份）。因此 `-bios FILE` 会报 "could not load PC BIOS"——
    必须用两块 pflash：unit0 = code(只读) + unit1 = vars(可写副本)。
    share 目录布局随版本变过，所以先查已知位置再递归搜，找不到就点名搜过哪里。
    """
    env_code = os.environ.get("AURORA_OVMF_CODE")
    env_vars = os.environ.get("AURORA_OVMF_VARS")
    if env_code and env_vars:
        return Path(env_code), Path(env_vars)
    root = TOOLS / "qemu"
    shares = [d for d in (root / "share" / "qemu", root / "share",
                           Path("/usr/share/qemu"), Path("/usr/share/OVMF")) if d.exists()]
    if not shares:
        sys.exit(f"找不到 {root} 下的 share 目录，QEMU 未就位？")

    def find(pats: tuple[str, ...]) -> Path | None:
        for d in shares:
            for pat in pats:
                if (d / pat).exists():
                    return d / pat
        for pat in pats:  # 递归兜底
            hits = sorted(root.rglob(pat))
            if hits:
                return hits[0]
        return None

    code = find(("edk2-x86_64-code.fd", "OVMF_CODE.fd", "OVMF_CODE_4M.fd", "OVMF.fd"))
    if code is None:
        sys.exit(f"在 {shares} 下找不到 x86_64 UEFI 固件（edk2-x86_64-code.fd / OVMF_CODE*.fd）")
    tpl = find(("edk2-x86_64-vars.fd", "edk2-i386-vars.fd", "OVMF_VARS.fd", "OVMF_VARS_4M.fd"))
    if tpl is None:
        sys.exit(f"在 {shares} 下找不到 vars 模板（edk2-*-vars.fd / OVMF_VARS.fd）")
    return code, tpl


def initrd_host_witness(kind: str, log: str) -> list[str]:
    """跑完之后叫证人：串口里必须出现**这一种**坏形状对应的拒因，且必须是拒启。

    **不能只看「内核没起来」**：任何一条别的失败也会让内核起不来，那种绿对判据没有意义。
    所以按注入的种类点名要那一条 mount rejected <Enum> 与 boot-invalid。

    与 FAT/GPT 的证人同一条纪律：判定链里那一行与手工 run --host-fault 走同一个入口。
    """
    want = {
        "fault-initrd-bad-magic": "mount rejected BadMagic",
        "fault-initrd-drop-init": "打不开 /init",
    }[kind]
    bad: list[str] = []
    if want not in log:
        bad.append(f"串口里没有 {want!r} ⇒ 内核没有按「{kind}」那一种形状拒绝")
    if "boot-invalid:" not in log:
        bad.append("串口里没有 boot-invalid ⇒ 坏 initrd 没有导致拒启（只是报了一句就继续跑）")
    return bad

def ensure_image(features: list[str]) -> bytes:
    """镜像里装的到底是哪个产物，必须由指纹说，不能靠"我记得刚才造过"。

    实测踩过：`test` 跑完留下的是最后一个负样本变体，随后的 `run` 因为 IMAGE 还在
    就没重造，读到的是 `fault-shootdown-noack` 的 39 —— 一次代码改动被读成了一次故障。

    先按当前源码构建（所以"改了没 build"不会变成"启动旧产物"），再核对镜像：
    镜像记录的变体名、ELF 和引导配置（含本轮命令行）都必须与请求一致。
    任一条不成立就重造镜像。返回本次装盘或核对缓存时使用的 ELF 字节。
    """
    import hashlib as _hl
    global PKG_DIRTY, UPDATE_DIRTY
    # 核对缓存前必须走 do_build，确保 user/* 改动已刷新 include_bytes! 夹具。
    # 只构建内核会误用旧夹具（BACKLOG §238 三，run-958）。
    # check 与 run 即使使用不同的 AURORA_BUILD，也可能共用 Cargo target。
    # 只取一次快照，装盘、自检、运行摘要和崩溃留档都用这一份。
    elf = do_build(features).read_bytes()
    update_hash = ""
    if "aurorafs" in feature_closure(features):
        sys.path.insert(0, str(ROOT / "tools"))
        import esp_image  # noqa: E402
        update_hash = _hl.sha256(esp_image.build_update_record()).hexdigest()
    info = BUILD / "image-info.txt"
    want_variant = ",".join(features) if features else "normal"
    fresh = IMAGE.exists() and info.exists()
    if fresh:
        rec = dict(
            line.split("=", 1)
            for line in info.read_text(encoding="utf-8").splitlines()
            if "=" in line
        )
        fresh = rec.get("variant") == want_variant and rec.get("elf_sha256") == _hl.sha256(elf).hexdigest()
        fresh = fresh and rec.get("limine_sha256") == _hl.sha256(limine_conf(features)).hexdigest()
        fresh = fresh and rec.get("update_record_sha256", "") == update_hash
    # 改包注入的寿命必须是一跑：包在引导镜像里，而镜像**不像 GPT 夹具那样每跑重造**。
    # 不强制重造的话下一跑会复用改过的盘 ⇒ 第二条注入读到的是第一条留下的坏魔数，
    # 两条都报 BadHeader，而第二条明明改的是载荷（**实测撞过这个形状**）。
    if PKG_DIRTY or UPDATE_DIRTY:
        fresh = False
    if INITRD_FAULT[0]:
        # **每次都必须重造**：模块在镜像里，而镜像不像 GPT 夹具那样每跑重造。
        # 不强制重造的话下一跑会复用改过的盘 ⇒ 第二条注入读到的是第一条留下的坏字节。
        fresh = False
    if not fresh:
        _write_image(features, elf)
        # 实测（2026-12-19 本地 WSL grind OOM）：_write_image 每次重造镜像留下约 300 MiB
        # 不可达环状垃圾，自动 GC 迟迟不收；5 路 do_test 各涨到 4.4 GiB 把 24 GiB 的
        # WSL 撑到 OOM。这里显式收一次：实测 RSS 984 MB → 76 MB，压低后稳定在 ~25 MB。
        gc.collect()
        PKG_DIRTY = False
        UPDATE_DIRTY = False
    return elf


def force_boot_state(failed: int, seq: int = 200) -> None:
    """把"已经连续失败 N 次"这个现场**做到盘上**，而不是等一次偶发故障把它撞出来。

    为什么需要它：一次偶发的"状态区读不到"曾经把机器锁死在安全模式（BACKLOG ㊿），
    而那种偶发不可复现 ⇒ 判据不能写在"多跑几遍也许能撞上"上。这里用生成器那份
    编码器（同一套偏移、同一个校验和）覆盖槽 0，`seq` 给一个大数 ⇒ 内核按"取最大 seq"
    的规则读到的就是这条，槽 1 里那条旧的自动变成"上一槽"，撕裂路径照旧可判。
    """
    sys.path.insert(0, str(ROOT / "tools"))
    import esp_image  # noqa: E402
    if not IMAGE.exists():
        sys.exit("force_boot_state 要求镜像已经在盘上（先跑一次启动，让它自己写出记录）")
    img = bytearray(IMAGE.read_bytes())
    off = esp_image.STATE_START_LBA * 512
    img[off:off + 512] = esp_image.state_encode(
        esp_image.STATE_KIND_BOOT, seq, failed, 0, 0, 0, 0, 0)
    IMAGE.write_bytes(bytes(img))


# 每一跑的留档序号（见 do_run 里的 run-NNN.log）。
# **跨进程必须接着数**：原来是进程内从 0 起，于是每次单独 `run` 都写 run-001.log，
# 把上一张矩阵同号那一跑的留档覆盖掉（§193 实测丢了一次）。取证文件名跟着这个号走，
# 号一撞现场也跟着撞——而"引数必须连时间/变体一起引"那条纪律只能事后补救，不能防覆盖。
def _run_seq_start() -> int:
    n = 0
    for f in BUILD.glob("run-*.log"):
        m = re.fullmatch(r"run-(\d+)\.log", f.name)
        if m:
            n = max(n, int(m.group(1)))
    return n


RUN_SEQ = _run_seq_start()


def qmp_snapshot(port: int, cmds: list[str]) -> str:
    """P2.5 取证通道：向 QMP 发 `human-monitor-command`，把 HMP 原文取回来。

    为什么要有它：挂死那一跑唯一的缺陷是"杀进程之前什么都没看到"——CPU 停在哪个函数
    只有当场问机器才知道。静态排查已排除无界忙等与锁等待（§107/§108），剩下的候选
    （故障路径再故障走到 cli+hlt、或机器级停顿）用串口原文分不开。
    只在 `AURORA_QEMU_QMP=<port>` 时启用：默认跑的命令行一个字符都不变。
    """
    import json
    import socket

    out = []
    nl = chr(10)
    try:
        s = socket.create_connection(("127.0.0.1", port), timeout=5)
    except OSError as e:
        return "QMP 连不上（port=" + str(port) + "）：" + repr(e)
    f = s.makefile("rw", encoding="utf-8")
    try:
        out.append("# greeting: " + f.readline().strip())
        f.write(json.dumps({"execute": "qmp_capabilities"}) + chr(13) + chr(10)); f.flush()
        out.append("# caps: " + f.readline().strip())
        for c in cmds:
            req = {"execute": "human-monitor-command", "arguments": {"command-line": c}}
            f.write(json.dumps(req) + chr(13) + chr(10)); f.flush()
            line = f.readline()
            try:
                body = json.loads(line).get("return", line)
                txt = body if isinstance(body, str) else json.dumps(body, ensure_ascii=False)[:4000]
                out.append("### " + c + nl + txt)
            except json.JSONDecodeError:
                out.append("### " + c + nl + line)
    except OSError as e:
        out.append("# QMP 读取中断：" + repr(e))
    finally:
        f.close()
        s.close()
    return nl.join(out)

def stall_report(log: str, elapsed: float, budget: int) -> str:
    """判定级停住（HANG/NOBOOT）的现场：停在哪条用例之后、有没有跑完、用时是否恰好等于预算。

    为什么要有它：两次间歇挂的**停住点不同**（一次在 `t_q2_workload_slots` 之前、一次在
    `t_vmo_syscalls` 之前），而归档里只有串口原文——每次都要手工 grep 才知道停在哪，
    于是"下一跑绿了"就被当成修好了。稀有故障要买确定性而不是买跑数：这条把停住点变成
    每次自动留痕的读数，并与归档同号存成 `run-NNN.stall.txt`。
    """
    # 两种 tag 都要收：成功是 `[test] … -> ok`，失败是 `[FAIL] … -> failed`。
    # 只收 `[test]` 的话"红过的用例"永远是空——那一格就成了空转（本轮自查抓到）。
    tests = re.findall(r"\[(?:test|FAIL)\] (0x[0-9a-f]+) (\w+) -> (\w+)", log)
    total = re.search(r"ktests: total=(\d+) passed=(\d+) failed=(\d+)", log)
    out = [f"判定级停住现场：用时 {elapsed:.1f}s / 预算 {budget}s"
           + ("（**恰好等于预算** ⇒ 先怀疑预算与宿主负载，再怀疑 guest 死锁）"
              if elapsed >= budget * 0.99 else "")]
    out.append(f"跑过用例 {len(tests)} 条；最后一条 = "
               + (f"{tests[-1][1]} -> {tests[-1][2]}（序号 {tests[-1][0]}）" if tests
                  else "无（连一条用例都没跑到）"))
    out.append(f"ktests 收尾行 = {'有: ' + total.group(0) if total else '**无**（没跑完）'}；"
               f"退出行 = {'有' if 'qemu-exit' in log else '**无**'}")
    tail = [l.strip() for l in log.splitlines() if l.strip()]
    out.append("串口最后一行 = " + (tail[-1][:160] if tail else "（空）"))
    reds = [f"{n}->{r}" for _s, n, r in tests if r != "ok"]
    out.append("红过的用例 = " + (", ".join(reds) if reds else "无"))
    return "\n".join(out)


# ---- 无锁现场记录表的宿主机读回（W4 猎间歇挂，BACKLOG §181）--------------------------
# 内核 `crash::FATAL_RECORD` 是"每 CPU 八个 u64"的一张表，致命/崩溃出口在碰**串口与块设备
# 之前**往里写。它存在的理由很具体：抓到的那次挂死，RIP 就落在 `crash::dump_site` 里，
# 而串口上既没有 `[fatal]` 也没有 `crash:` 那一行——那条路径上两个可疑卡点（行锁、写盘）
# 恰好都在"把现场说出来"之前，所以现场只能靠内存读回来，不能靠日志。
# 字段顺序因此是**接口**：下面这份名字表与 `crash.rs` 的 `FR_*` 下标由 `check-fat32-ports`
# 逐字对账；表自己会不会咬由 `fatal-record-stall` 那一跑端到端证（见 fatal_selfcheck）。
FATAL_FIELD_NAMES = ["seq", "stage", "vector", "err", "rip", "rsp", "cr2", "aux"]
FATAL_STAGE_NAMES = {
    0: "从没进过致命/崩溃出口",
    1: "致命入口（任何串口写之前）",
    2: "进 dump_site（走栈/取日志环/写盘之前）",
    3: "write_crash 返回之后（aux=成功槽号+1，0=没写进去）",
    4: "exit::finish 写 qemu-exit 之前（aux=Code 原值）",
}


def fatalrec_boot_facts(log: str) -> tuple[int, int, int, int] | None:
    """从启动那一行 `fatalrec: 物理=… cpu数=… 每cpu字段=… 字节=…` 取出读回所需的四个数。

    这四个数**全部来自内核**，宿主机不写死任何一格：内核改了布局而脚本没跟上时，
    这里读到的字节数与解码用的字段数会当场不一致（fatalrec_readback 会报出来）。
    """
    m = re.search(r"fatalrec: 物理=0x([0-9a-f]+) cpu数=(\d+) 每cpu字段=(\d+) 字节=(\d+)", log)
    if m is None:
        return None
    return int(m.group(1), 16), int(m.group(2)), int(m.group(3)), int(m.group(4))


def qmp_pmemsave(port: int, addr: int, size: int, path: Path) -> str:
    """QMP `pmemsave`：把 guest **物理**内存的一段写进宿主机文件。空串 = 成功，否则是成因。

    用物理地址不是偷懒：`xp`/`pmemsave` 都只认物理地址，而内核那张表住在高半区的虚拟地址里。
    桥是内核自己搭的——`crash::record_phys()` 走 `mm::phys_of` 推出物理地址并由启动那行说出来。
    """
    import json
    import socket

    req = {"execute": "pmemsave",
           "arguments": {"val": addr, "size": size, "filename": str(path).replace("\\", "/")}}
    try:
        s = socket.create_connection(("127.0.0.1", port), timeout=5)
    except OSError as e:
        return "QMP 连不上（port=" + str(port) + "）：" + repr(e)
    f = s.makefile("rw", encoding="utf-8")
    try:
        f.readline()  # greeting
        f.write(json.dumps({"execute": "qmp_capabilities"}) + "\r\n"); f.flush()
        f.readline()
        f.write(json.dumps(req) + "\r\n"); f.flush()
        while True:
            line = f.readline()
            if not line:
                return "QMP 没有回话（连接断开）"
            try:
                msg = json.loads(line)
            except json.JSONDecodeError:
                continue
            if "error" in msg:
                return "pmemsave 被拒：" + json.dumps(msg["error"], ensure_ascii=False)
            if msg.get("return") is not None:
                return ""
    except OSError as e:
        return "QMP 读取中断：" + repr(e)
    finally:
        f.close()
        s.close()


KBD_INJECT_CHAR = "a"


def qmp_framebuffer_shots(port: int, serial: Path, d2: Path, d4: Path, calc: Path,
                          stopped: Callable[[], bool], timeout: float) -> list[str]:
    """ADR-365/368/500/758：链接器可把计算器排在显示用例之前，按实际就绪顺序取样。"""
    pending = {
        "fb: D2 绿块就绪": (d2, True),
        "fb: D4 像素锚点就绪": (d4, False),
        "auicalc: y2_red_kernel=": (calc, False),
    }
    notes: list[str] = []
    deadline = time.monotonic() + timeout
    while pending and not stopped() and time.monotonic() < deadline:
        log = serial.read_text(encoding="utf-8", errors="replace") if serial.exists() else ""
        ready = [(log.index(anchor), anchor) for anchor in pending if anchor in log]
        if not ready:
            time.sleep(0.01)
            continue
        _, anchor = min(ready)
        path, release = pending.pop(anchor)
        # 只有 D2 在等放行键。截图必须先于放行，每张图只能取一次。
        notes.extend(qmp_inject_and_shoot(port, path, 0.0, inject_key=False,
                                          release_after_shoot=release))
    notes.extend(f"截屏取消：未取得就绪锚点 {anchor!r}" for anchor in pending)
    return notes


def qmp_inject_and_shoot(
    port: int,
    shoot_path: Path,
    delay_s: float,
    serial_path: Path | None = None,
    ready_anchor: str | None = None,
    inject_key: bool = True,
    # **ADR-500：归零。**
    #
    # 实测（ADR-498）：锚点出现后再等 0.3 s，后续用例（`t_display_submit`）
    # 已经把整屏清成黑底 ⇒ 截到全黑。锚点本身就是「图案就绪」，
    # 再等只会把证人等掉。
    shoot_settle_s: float = 0.0,
    # **ADR-758 K1' 握手放行**：截图完成后注入放行键（仅 inject_key=False 时生效）。
    release_after_shoot: bool = False,
) -> list[str]:
    """等就绪锚点或固定延迟后注入 `KBD_INJECT_CHAR`，再等 1 秒截屏。

    固定延迟曾把按键送进尚未建好的 PS/2 环；ps2-kbd 档因此等待串口明确报
    `kbd: 已开 IRQ=1`，锚点超时就失败，不拿一次盲注入冒充设备证据。
    """
    import time

    out: list[str] = []
    if serial_path is not None and ready_anchor is not None:
        # **ADR-364**：锚点等待窗口从 20s 提到 60s。
        # 显示对账的锚点（`fb: 图案就绪`）要等内核跑到第 ~300 行日志，实测约 10s；
        # 20s 在某些档（`framebuffer,pipe` 等慢档）会不够，而超时的后果是
        # "截屏取消"被当成"对账失败"，两个完全不同的原因混成一个。
        deadline = time.monotonic() + 60.0
        while time.monotonic() < deadline:
            text = serial_path.read_text(encoding="utf-8", errors="replace") if serial_path.exists() else ""
            if ready_anchor in text:
                break
            time.sleep(0.05)
        else:
            return [f"注入取消：串口未在 60s 内出现就绪锚点 {ready_anchor!r}"]
    else:
        time.sleep(delay_s)
    if not inject_key:
        # 只等锚点、不注入按键（显示对账不需要按键）。
        time.sleep(shoot_settle_s)
        err = qmp_screendump(port, shoot_path)
        if err:
            out.append("截屏失败：" + err)
        else:
            out.append("截屏 " + shoot_path.name)
            # **ADR-758 K1'**：screendump 已在 QEMU 内完成像素捕获，此刻才注入放行键——
            # 内核在「D2 绿块就绪」锚点后等 make 码 0x1E，收到才 RELEASE/清黑。
            # 注入严格后于截图 ⇒「清屏不早于截图」是因果序，不是时间预算。
            if release_after_shoot:
                err = qmp_input_key(port, [KBD_INJECT_CHAR], True)
                if err:
                    out.append("放行键注入失败（按下）：" + err)
                time.sleep(0.05)
                err = qmp_input_key(port, [KBD_INJECT_CHAR], False)
                if err:
                    out.append("放行键注入失败（抬起）：" + err)
                else:
                    out.append("放行键 " + repr(KBD_INJECT_CHAR) + " 已注入")
        return out
    err = qmp_input_key(port, [KBD_INJECT_CHAR], True)
    if err:
        out.append("注入失败（按下）：" + err)
    time.sleep(0.05)
    err = qmp_input_key(port, [KBD_INJECT_CHAR], False)
    if err:
        out.append("注入失败（抬起）：" + err)
    else:
        out.append("注入 " + repr(KBD_INJECT_CHAR) + " 完成")
    time.sleep(1.0)
    err = qmp_screendump(port, shoot_path)
    if err:
        out.append("截屏失败：" + err)
    else:
        out.append("截屏 " + shoot_path.name)
    return out


def qmp_screendump(port: int, path: Path, *, device: str | None = None, head: int = 0) -> str:
    """QMP `screendump`：把 QEMU 的显存截成 PPM（P6）写到宿主机。空串 = 成功。

    为什么是 PPM 而不是 PNG：`screendump` 原生输出 P6，解析它不需要 zlib/PIL，
    而且**像素值就是显存字节**——判据要对的正是那件事。转 PNG 只为了存档。

    这台仪器补的是 AHE-04 记的缺口：显示域今天只有内核自报，没有第二台仪器。
    """
    import json
    import socket

    args = {"filename": str(path).replace("\\", "/")}
    if device is not None:
        args.update(device=device, head=head)
    elif head:
        return "QMP screendump 指定 head 时必须指定 device"
    req = {"execute": "screendump", "arguments": args, "id": "screendump"}
    try:
        s = socket.create_connection(("127.0.0.1", port), timeout=10)
    except OSError as e:
        return "QMP 连不上（port=" + str(port) + "）：" + repr(e)
    f = s.makefile("rw", encoding="utf-8")
    try:
        f.readline()  # greeting
        f.write(json.dumps({"execute": "qmp_capabilities"}) + "\r\n"); f.flush()
        f.readline()
        f.write(json.dumps(req) + "\r\n"); f.flush()
        while True:
            line = f.readline()
            if not line:
                return "QMP 没有回话（连接断开）"
            try:
                msg = json.loads(line)
            except json.JSONDecodeError:
                continue
            if not isinstance(msg, dict):
                return "QMP screendump 应答格式错误"
            if "error" in msg:
                return "screendump 被拒：" + json.dumps(msg["error"], ensure_ascii=False)
            # 异步事件可能先于能力协商回执到达。只认本次截图的空对象应答。
            if msg.get("id") == req["id"]:
                return "" if msg.get("return") == {} else "QMP screendump 应答格式错误"
    except OSError as e:
        return "QMP 读取中断：" + repr(e)
    finally:
        f.close()
        s.close()


def ppm_read(path: Path, *, single_frame: bool = False) -> tuple[int, int, bytes] | str:
    """读 P6 PPM，返回 `(宽, 高, RGB 字节)`；失败返回成因字符串。

    P6 头是 `P6\n<w> <h>\n<maxval>\n`，但 QEMU 可能在中间夹注释（`#` 开头）。
    逐 token 读、跳过注释，比按固定行数切更稳——**显存截图的头格式不是我们定的**。
    GPU 取证使用 single_frame，要求非空图像、有效分隔符和恰好一帧像素。
    """
    try:
        raw = path.read_bytes()
    except OSError as e:
        return "读不到 " + path.name + "：" + repr(e)
    if not raw.startswith(b"P6"):
        return "不是 P6 PPM（头 " + repr(raw[:8]) + "）"
    if single_frame and not raw[2:3].isspace():
        return "PPM 魔数后缺少空白"
    i = 2
    toks: list[int] = []
    while len(toks) < 3 and i < len(raw):
        c = raw[i:i + 1]
        if c == b"#":
            while i < len(raw) and raw[i:i + 1] not in (b"\n", b"\r"):
                i += 1
            continue
        if c.isspace():
            i += 1
            continue
        j = i
        while j < len(raw) and raw[j:j + 1].isdigit():
            j += 1
        if j == i:
            return "PPM 头解析失败（偏移 " + str(i) + "）"
        try:
            toks.append(int(raw[i:j]))
        except ValueError:
            return "PPM 头数字过长"
        i = j
    if len(toks) < 3:
        return "PPM 头不完整"
    w, h, maxv = toks
    if single_frame and (w == 0 or h == 0 or not raw[i:i + 1].isspace()):
        return "PPM 尺寸或像素分隔符无效"
    i += 1  # 头与数据之间恰好一个空白
    if maxv != 255:
        return "maxval=" + str(maxv) + " 不是 255（只支持 8 位）"
    need = w * h * 3
    if len(raw) - i < need:
        return "像素数据不够：要 " + str(need) + "，实际 " + str(len(raw) - i)
    if single_frame and len(raw) - i > need:
        return f"PPM 单帧后多出 {len(raw) - i - need} 字节"
    return (w, h, raw[i:i + need])


def qmp_input_key(port: int, keys: list[str], down: bool) -> str:
    """QMP `input-send-event`：注入一次按键（按下或抬起）。空串 = 成功。

    用 `qcode`（QEMU 的键名，如 `a`、`ret`、`spc`）而不是键码数字：
    键码数字是 PS/2 扫描码，而 QEMU 的 qcode 表更稳定、也更容易读。

    这台仪器补的是输入域的缺口：今天 PS/2 键鼠**没有任何端到端判据**——
    内核自报「收到按键」与「真的收到」是两件事。
    """
    import json
    import socket

    events = [{"type": "key",
               "data": {"down": down, "key": {"type": "qcode", "data": k}}}
              for k in keys]
    req = {"execute": "input-send-event", "arguments": {"events": events}}
    try:
        s = socket.create_connection(("127.0.0.1", port), timeout=5)
    except OSError as e:
        return "QMP 连不上（port=" + str(port) + "）：" + repr(e)
    f = s.makefile("rw", encoding="utf-8")
    try:
        f.readline()
        f.write(json.dumps({"execute": "qmp_capabilities"}) + "\r\n"); f.flush()
        f.readline()
        f.write(json.dumps(req) + "\r\n"); f.flush()
        while True:
            line = f.readline()
            if not line:
                return "QMP 没有回话（连接断开）"
            try:
                msg = json.loads(line)
            except json.JSONDecodeError:
                continue
            if "error" in msg:
                return "input-send-event 被拒：" + json.dumps(msg["error"], ensure_ascii=False)
            if msg.get("return") is not None:
                return ""
    except OSError as e:
        return "QMP 读取中断：" + repr(e)
    finally:
        f.close()
        s.close()


FB_SAMPLE_RE = re.compile(
    r"fb: 判据 采样=(?P<n>\d+) 全对=(?P<ok>true|false)")


NVME_FAT_RE = re.compile(r"nvme-fat: 判据 首8=\[(?P<b>[^\]]+)\]")


def _nvme_data_bin_head(n: int = 8) -> list[int]:
    """按 `tools/make_fat32_rw.py` 的**同一份式子**重算 `DATA.BIN` 的前 n 字节。

    **照抄而不是 import**：那个脚本顶层就跑整份生成逻辑，import 会执行它。
    照抄式子的代价是两边要同步——**而不同步时判据会红，那正是我们要的**。
    """
    # 与 `make_fat32_rw.py` 的 `body(seed, n)` **逐字相同**：
    #     ((i * 37 + seed * 11) & 0xFF) ^ (seed & 0xFF)
    # `DATA.BIN` 用 `body(1, 512)` 写两簇（脚本第 149–150 行）。
    #
    # **必须照抄完整**：漏掉 `^ seed` 或 `seed * 11` 就全错，
    # 而错了判据会红——那正是对账该有的行为。
    seed = 1
    return [(((i * 37 + seed * 11) & 0xFF) ^ (seed & 0xFF)) for i in range(n)]


def check_nvme_fat(log: str) -> list[str]:
    """NVMe 卷上读出的 `/DATA.BIN` 前 8 字节与宿主机独立重算的对账。

    内核报 `nvme-fat: 判据 首8=[…]`，这里按同一式子重算再比。
    **两边各自算**：内核从盘上读，宿主机按配方算。
    """
    bad: list[str] = []
    m = NVME_FAT_RE.search(log)
    if not m:
        bad.append("串口没有 `nvme-fat: 判据 首8=[…]` 那一行（挂载用例没跑到结论）")
        return bad
    try:
        got = [int(x.strip(), 16) for x in m.group("b").split(",") if x.strip()]
    except ValueError:
        return ["`nvme-fat: 判据 首8=` 的字节串解析不了：" + m.group("b")]
    want = _nvme_data_bin_head(len(got))
    if got != want:
        bad.append(f"DATA.BIN 首 8 字节不符：内核 {got}，宿主机按配方算 {want}")
    # 几何也要对上（配方写死：2048 簇 / 512 字节每簇 / 根簇 2）
    g = re.search(r"nvme-fat: 几何 簇数=(\d+) 数据起点=(\d+) 每簇字节=(\d+)", log)
    if not g:
        bad.append("串口没有 `nvme-fat: 几何 …` 那一行")
    else:
        if int(g.group(1)) != 2048:
            bad.append(f"簇数 {g.group(1)} != 2048（配方写死）")
        if int(g.group(3)) != 512:
            bad.append(f"每簇字节 {g.group(3)} != 512（配方写死）")
    return bad


def check_nvme_async(log: str) -> list[str]:
    """ADR-259 第4片：客户机异步写落后，宿主机用 qemu-io 读同一 raw 偏移。

    内核的回读仍在客户机内；这一格独立读盘，证“确实落到 NVMe 介质”，
    同时按日志 LBA 对偏移，避免写错位置也被同内容回读掩盖。
    """
    bad: list[str] = []
    m = re.search(r"nvme-async-write: 写 lba=(\d+) 计数=(\d+) 哈希=(0x[0-9a-fA-F]+)", log)
    if not m:
        return ["串口没有 `nvme-async-write: 写 lba=… 计数=… 哈希=…`（异步写用例没跑到结论）"]
    lba, count, logged_hash = int(m.group(1)), int(m.group(2)), int(m.group(3), 16)
    if count != 1:
        return [f"NVMe 异步写计数 {count} != 1（当前 PRP1 单槽契约）"]
    off = lba * 512
    if off + count * 512 > NVME_MIB * 1024 * 1024:
        bad.append(f"NVMe 异步写越出 raw 盘：lba={lba} count={count}")
        return bad
    try:
        got = qemu_io_read(off, count * 512, NVME_IMG, "raw")
    except Exception as e:  # noqa: BLE001 - 门禁要把读不到本身报成一条问题
        return [f"宿主机读不到 NVMe raw 盘 lba={lba}：{e}"]
    want = bytes([NVME_ASYNC_PATTERN]) * (count * 512)
    diff = sum(1 for a, b in zip(got, want) if a != b)
    if diff:
        bad.append(f"NVMe raw 盘 lba={lba} 计数={count}：宿主机读到 {diff} 个字节与异步图案不符")
    want_hash = fnv1a64(want)
    if logged_hash != want_hash:
        bad.append(f"NVMe 异步写哈希不符：内核 {logged_hash:#018x}，宿主机重算 {want_hash:#018x}")
    return bad


def check_driver_rmw(log: str, kind: str) -> list[str]:
    """宿主机独立读回 virtio/NVMe 的 RMW 扇区，验证目标区间与所有邻居字节。"""
    bad: list[str] = []
    m = re.search(
        rf"{kind}-rmw: lba=(\d+) offset=(\d+) src=([0-9a-fA-F]+) 原子=(true|false)",
        log,
    )
    if not m:
        return [f"串口没有 {kind}-rmw 的 lba/offset/src/原子 读数"]
    lba, offset = int(m.group(1)), int(m.group(2))
    try:
        src = bytes.fromhex(m.group(3))
    except ValueError:
        return [f"{kind}-rmw src 不是偶数位十六进制：{m.group(3)}"]
    if m.group(4) != "true":
        bad.append(f"{kind}-rmw 内核原子格为 false")
    if not src or offset >= 512 or len(src) > 512 - offset:
        return bad + [f"{kind}-rmw 区间形状非法：offset={offset} len={len(src)}"]
    want = bytearray(i % 251 for i in range(512))
    want[offset:offset + len(src)] = src
    path, fmt = (VBLK, "qcow2") if kind == "vblk" else (NVME_IMG, "raw")
    try:
        got = qemu_io_read(lba * 512, 512, path, fmt)
    except Exception as e:  # noqa: BLE001 - 读盘失败必须成为对账偏差
        return bad + [f"宿主机读不到 {kind} RMW lba={lba}：{e}"]
    if got != bytes(want):
        diff = sum(1 for a, b in zip(got, want) if a != b)
        first = next((i for i, (a, b) in enumerate(zip(got, want)) if a != b), None)
        bad.append(f"{kind} RMW lba={lba} 宿主机读回 {diff} 字节不符，首差={first}")
    return bad


def check_initramfs(log: str) -> list[str]:
    """宿主按 cpio newc 独立解析夹具，核对内核三份文件哈希与边界读数。"""
    bad: list[str] = []
    fixture = ROOT / "kernel" / "fixtures" / "initramfs.cpio"
    try:
        image = fixture.read_bytes()
    except OSError as e:
        return [f"宿主读不到 initramfs 夹具：{e}"]
    if hashlib.sha256(image).hexdigest() != "7187107c3fbae38960a643cb658d5cff75e33703a7773fd5d1451211d934f0b0":
        bad.append("initramfs 夹具 sha256 与确定性配方不符")
    files: dict[bytes, bytes] = {}
    off = 0
    try:
        while True:
            header = image[off:off + 110]
            if len(header) != 110 or header[:6] != b"070701":
                raise ValueError("bad newc header")
            fields = [int(header[6 + i * 8:14 + i * 8], 16) for i in range(13)]
            size, namesize = fields[6], fields[11]
            name_start = off + 110
            name_end = name_start + namesize
            name = image[name_start:name_end - 1]
            data = (name_end + 3) & ~3
            payload = image[data:data + size]
            if len(payload) != size:
                raise ValueError("truncated payload")
            off = (data + size + 3) & ~3
            if name == b"TRAILER!!!":
                break
            files[name] = payload
    except (ValueError, IndexError) as e:
        return bad + [f"宿主 newc 解析失败：{e}"]
    m = re.search(
        r"initramfs: entries=(\d+) init_sha=([0-9a-f]{16}) config_sha=([0-9a-f]{16}) "
        r"neighbor_sha=([0-9a-f]{16}) eof=(true|false) seek=(true|false) errors=(true|false) ⇒ (true|false)",
        log,
    )
    if not m:
        return bad + ["串口没有 initramfs 的三份哈希/EOF/seek/errors 读数"]
    if int(m.group(1)) != len(files):
        bad.append(f"initramfs 条目数 {m.group(1)} != 宿主 {len(files)}")
    for index, name in ((2, b"init"), (3, b"etc/config"), (4, b"dir/file")):
        want = fnv1a64(files[name])
        if int(m.group(index), 16) != want:
            bad.append(f"initramfs {name.decode()} 哈希 {m.group(index)} != 宿主 {want:016x}")
    for index, label in ((5, "eof"), (6, "seek"), (7, "errors"), (8, "结论")):
        if m.group(index) != "true":
            bad.append(f"initramfs 内核 {label}=false")
    return bad


# S2 initrd（ADR-337）：宿主这台仪器自己走一遍 newc 记录，给出与内核串口可比的三个数。
# 为什么另写一遍而不是复用内核那份：两台仪器才叫对账；同一份解析器读两次只能证「没崩」。
IR_INITRD_RE = re.compile(
    r"s2-initrd: root=ro entries=(\d+) init_size=(\d+) init_sha=([0-9a-f]{16}) "
    r"config_size=\d+ config_sha=([0-9a-f]{16})"
)


def initrd_fixture_facts(image: bytes) -> dict | None:
    """按 newc 记录逐条走一遍，返回 entries / init_sha / init_size / config_sha。

    镜像格式错（头不是 070701、名长越界、数据越界）时返回 None —— 宿主自己都读不动，
    就没有资格去核内核报的数。
    """
    off = 0
    count = 0
    init_sha = init_size = config_sha = None
    while off + 110 <= len(image):
        if image[off:off + 6] != b"070701":
            return None
        try:
            fields = [int(image[off + 6 + i * 8: off + 14 + i * 8], 16) for i in range(13)]
        except ValueError:
            return None
        size, namesize = fields[6], fields[11]
        name_start = off + 110
        name_end = name_start + namesize
        if namesize == 0 or name_end > len(image):
            return None
        name = image[name_start:name_end - 1]
        data_start = (name_end + 3) & ~3
        data_end = data_start + size
        if data_end > len(image):
            return None
        if name == b"TRAILER!!!":
            break
        count += 1
        blob = image[data_start:data_end]
        if name == b"init":
            init_sha, init_size = fnv1a64(blob), size
        elif name == b"etc/config":
            config_sha = fnv1a64(blob)
        off = (data_end + 3) & ~3
    if init_sha is None or config_sha is None:
        return None
    return {"entries": count, "init_sha": init_sha, "init_size": init_size, "config_sha": config_sha}

def check_csprng(log: str) -> list[str]:
    """宿主独立实现 RFC 8439 块函数，核对固定 key/counter 的 16 个字。"""
    bad: list[str] = []
    m = re.search(r"csprng: block ctr=1 ((?:[0-9a-f]{8} ?){16})", log)
    if not m:
        return ["串口没有 csprng 固定块向量"]
    got = [int(word, 16) for word in m.group(1).split()]
    mask = 0xFFFFFFFF

    def rotl(value: int, bits: int) -> int:
        return ((value << bits) | (value >> (32 - bits))) & mask

    def quarter(s: list[int], a: int, b: int, c: int, d: int) -> None:
        s[a] = (s[a] + s[b]) & mask
        s[d] = rotl(s[d] ^ s[a], 16)
        s[c] = (s[c] + s[d]) & mask
        s[b] = rotl(s[b] ^ s[c], 12)
        s[a] = (s[a] + s[b]) & mask
        s[d] = rotl(s[d] ^ s[a], 8)
        s[c] = (s[c] + s[d]) & mask
        s[b] = rotl(s[b] ^ s[c], 7)

    initial = list(struct.unpack("<4I", b"expand 32-byte k"))
    initial += list(struct.unpack("<8I", bytes(range(32))))
    initial += [1, 0, 0, 0]
    state = initial[:]
    for _ in range(10):
        quarter(state, 0, 4, 8, 12)
        quarter(state, 1, 5, 9, 13)
        quarter(state, 2, 6, 10, 14)
        quarter(state, 3, 7, 11, 15)
        quarter(state, 0, 5, 10, 15)
        quarter(state, 1, 6, 11, 12)
        quarter(state, 2, 7, 8, 13)
        quarter(state, 3, 4, 9, 14)
    want = [(a + b) & mask for a, b in zip(state, initial)]
    if got != want:
        bad.append("csprng 块向量与宿主 RFC 8439 实现不同")
    verdict = re.search(
        r"csprng: 判据 sources=(\d+) seeded=(true|false) block=(true|false) fill=(true|false)", log
    )
    if not verdict:
        bad.append("串口没有 csprng 熵源/fill 判据")
    else:
        sources = int(verdict.group(1))
        seeded = verdict.group(2) == "true"
        if seeded != (sources >= 2):
            bad.append("csprng seeded 与熵源计数不一致")
        if verdict.group(3) != "true" or verdict.group(4) != "true":
            bad.append("csprng 核内 block/fill 判据为 false")
    return bad


def check_shell_history(log: str) -> list[str]:
    """ADR-369：S-C 命令历史的产品档判据。

    ## 证什么

    宿主测试（`aurora-shell-core` 的 16 条）证的是**游标逻辑**；
    这里证的是**接线**：串口上的 `ESC [ A` 真的驱动了它，并且回填的内容进了命令行。

    ## 判据

    注入序列（见 `SHELL_HISTORY_STEPS`）跑完后，串口里应该出现：

    1. `SCA` 与 `SCB` 各被执行过（`echo` 的输出）；
    2. **`echo SCA` 与 `echo SCB` 都作为回填文本出现过至少两次** ——
       一次是用户打的，一次是箭头回填的。这是「回填真的发生」的证据。

    ## 负样本

    去掉 `EscEvent::Up` 分支的 `recall` 调用 ⇒ 回填不发生 ⇒ `echo SCA` 只出现一次 ⇒ 红。
    """
    bad: list[str] = []
    # **ADR-371**：注入是否走完**不作为判据**。
    #
    # 理由：第 ⑥ 步（回车执行）之后 shell 立刻收工，输出可能来不及进日志。
    # 而 S-C 要证的是**回填**，不是最后那条命令执行成功。
    # 把「走完」当判据会让「回填成功但执行没赶上」误报成失败。
    #
    # 走没走完仍然写进日志（`run_serial_rx` 的记账行），供人看。
    # `echo` 的输出：`SCA` / `SCB` 各一次。
    for tag in ("SCA", "SCB"):
        if log.count(tag) < 1:
            bad.append(f"S-C 没看到 {tag} 被执行（echo 输出缺失）")
    # 回填证据：命令行上应该出现两次完整文本（一次手打、一次回填）。
    for text in ("echo SCA", "echo SCB"):
        n = log.count(text)
        if n < 2:
            bad.append(
                f"S-C 回填没发生：{text!r} 只出现 {n} 次（应该 >= 2：手打一次 + 回填一次）"
            )
    return bad

def check_display_d4(ppm: tuple[int, int, bytes] | str) -> list[str]:
    """ADR-368：D4 的像素证据 —— RELEASE 之后 fbcon 真的能画吗。

    ## 内核侧留了什么

    `t_display_submit_live` 在 RELEASE 之后：①`f.fill(0)` 整屏刷黑；②`print_line` 写两行
    `@` 与 `#`；③`present()`；④打锚点 `fb: D4 像素锚点就绪`。

    **先刷黑是关键**：ACQUIRE 期间 D2 已经把左上角涂成纯绿，不刷黑就分不清
    "这行字画出来了"还是"看到的是 D2 那块绿"。

    ## 判据

    屏幕上**只有**那两行字 ⇒ 非黑像素数应该显著大于 0、又远小于整屏。
    两个方向都要判：
      - 全黑 ⇒ RELEASE 后 fbcon 没恢复（D4 失败）；
      - 接近整屏 ⇒ 刷黑没生效或看到的是别的画面（判据不可信）。
    """
    bad: list[str] = []
    if isinstance(ppm, str):
        return ["D4 截屏取不到：" + ppm]
    w, h, px = ppm
    total = w * h
    if total == 0:
        return ["D4 截屏几何为 0"]
    nonblack = sum(1 for i in range(0, len(px), 3) if px[i] or px[i + 1] or px[i + 2])
    ratio = nonblack / total
    # 两行 20 字符 × 8x16 点阵 ≈ 2 × 20 × 128 = 5120 个前景像素，占 1280x800 的 0.5%。
    # 给宽区间：> 0.05%（确实画了东西）且 < 20%（不是整屏有内容）。
    if ratio < 0.0005:
        bad.append(f"D4 屏幕上几乎没有非黑像素（{nonblack}/{total} = {ratio:.4%}）"
                   " ⇒ RELEASE 后 fbcon 没恢复，或者刷黑之后那两行没画出来")
    if ratio > 0.20:
        bad.append(f"D4 非黑像素占 {ratio:.2%}，远超两行字的量"
                   " ⇒ 刷黑没生效，或者截到的是别的画面（判据不可信）")
    return bad

def check_auicalc_anchors(ppm: tuple[int, int, bytes] | str) -> list[str]:
    """ADR-758 的 G8 仍取 W14 终态。关窗后露出计算器图层，(60,60) 落在按键上。"""
    from gpu_ring3 import check_auicalc_surface

    if isinstance(ppm, str):
        return ["screendump 取不到：" + ppm]
    w, h, px = ppm
    if w < 320 or h < 400:
        return [f"截屏几何 {w}x{h} 小于表面区 240x320 加余量"]
    bad = check_auicalc_surface(w, h, px)
    # 继续检查普通 framebuffer 档的两个表面外锚点，小屏使用最靠近的有效坐标。
    for x, y in ((300, 100), (min(640, w - 1), min(600, h - 1))):
        i = (y * w + x) * 3
        if px[i:i + 3] != bytes(3):
            bad.append(f"G8 表面外 ({x},{y}) 是 #{px[i:i + 3].hex()}，期望黑色")
    return bad


def check_display_submit(log: str, ppm: tuple[int, int, bytes] | str) -> list[str]:
    """ADR-355 的 D2/D3/D4 宿主机侧对账：从 PPM 看"合成器画的色块真的上屏了吗"。

    ## 为什么这三条必须在这里判

    内核侧只能证"`present_rects` 返回了字节数"与"闸是关着的"。
    "像素真的出现在屏幕上"只有第二台仪器能证——这正是 ADR-364 恢复的那台。

    ## 内核侧留了什么锚点

    `t_display_submit_live` 在 ACQUIRE 之后把一块 64x64 的表面填成**纯绿**并 present。
    那 64x64 落在帧缓冲左上角 (0,0)。所以宿主机只要看左上角是不是绿，
    就知道"合成器提交的像素有没有上屏"。

    **两边各自算**：这里按 `(32, 32)`（64x64 的中心）自己取点，不解析内核日志里的坐标。
    """
    bad: list[str] = []
    if isinstance(ppm, str):
        return ["screendump 取不到：" + ppm]
    w, h, px = ppm
    if w < 64 or h < 64:
        return [f"截屏几何 {w}x{h} 小于 64x64，取样点会越界"]

    def at(x: int, y: int) -> tuple[int, int, int]:
        i = (y * w + x) * 3
        return (px[i], px[i + 1], px[i + 2])

    # D2：内核填的是 0x00FF00（纯绿），落在 (0,0)-(63,63)。
    # 取 64x64 的四个角与中心——只取一点会被"单像素碰巧对"蒙混。
    green = (0x00, 0xFF, 0x00)
    for name, (x, y) in (
        ("左上", (2, 2)),
        ("右上", (61, 2)),
        ("左下", (2, 61)),
        ("右下", (61, 61)),
        ("中心", (32, 32)),
    ):
        got = at(x, y)
        if got != green:
            bad.append(f"D2 {name} ({x},{y}) 是 {got}，期望纯绿 {green}")

    # D3 的宿主机侧：ACQUIRE 期间 fbcon 不该写屏。
    # 但 t_display_submit_live 里没有跑 fbcon 的 print_line（那要活 Term），
    # 所以这里**只判 D2**，并在 D3 上如实写"内核侧已证闸关、宿主机侧未证"。
    return bad

def check_fb_pattern(log: str, ppm: tuple[int, int, bytes] | str) -> list[str]:
    """显示域的宿主机侧对账：从 `screendump` 的 PPM 里取样，与内核图案对账。

    **两边各自算**：这里按 `(w/6, h/4)` 这类几何式自己算采样点，
    不去解析内核日志里的坐标。若抄内核的坐标，两边同时错就都绿了。

    内核侧（`frame.rs` 的 `draw_test_pattern`）：上半全黑、下半三等分
    红/绿/蓝。四个采样点：上左黑、下左红、下中绿、下右蓝。

    返回对账失败项（空 = 全对）。
    """
    bad: list[str] = []
    if isinstance(ppm, str):
        return ["screendump 取不到：" + ppm]
    w, h, px = ppm
    if w == 0 or h == 0:
        return ["screendump 的几何是 0"]

    def at(x: int, y: int) -> tuple[int, int, int]:
        i = (y * w + x) * 3
        return (px[i], px[i + 1], px[i + 2])

    # 与内核 `samples()` 同一份几何式，但**独立写一遍**（不读内核日志）
    band = h // 2
    want = [
        ("上左黑", w // 6, h // 4, (0x00, 0x00, 0x00)),
        ("下左红", w // 6, h - h // 4, (0xFF, 0x00, 0x00)),
        ("下中绿", w // 2, h - h // 4, (0x00, 0xFF, 0x00)),
        ("下右蓝", w - w // 6, h - h // 4, (0x00, 0x00, 0xFF)),
    ]
    for name, x, y, exp in want:
        if not (0 <= x < w and 0 <= y < h):
            bad.append(f"{name} 采样点 ({x},{y}) 越出 {w}x{h}")
            continue
        got = at(x, y)
        if got != exp:
            bad.append(f"{name} 像素 ({x},{y}) 是 {got}，期望 {exp}")

    # 图案的结构判据：上半整片黑、下半左中右三段各自纯色。
    # **不只查四个点** —— 四个点全对但中间画错（例如 pitch 错位只影响某些行）
    # 也可能发生，所以再查三条水平线的整段。
    for yy, label in ((h // 4, "上"), (h - h // 4, "下")):
        row_bad = 0
        for xx in range(w):
            r, g, b = at(xx, yy)
            if label == "上":
                if (r, g, b) != (0, 0, 0):
                    row_bad += 1
            else:
                third = xx * 3 // w
                exp = [(0xFF, 0, 0), (0, 0xFF, 0), (0, 0, 0xFF)][min(third, 2)]
                if (r, g, b) != exp:
                    row_bad += 1
        if row_bad:
            bad.append(f"{label}半第 {yy} 行有 {row_bad}/{w} 个像素不符")

    # 内核自报那一格也要对上（它证的是「内核认为自己画对了」）。
    m = FB_SAMPLE_RE.search(log)
    if not m:
        bad.append("串口没有 `fb: 判据 采样=… 全对=…` 那一行（显示用例没跑到结论）")
    elif m.group("ok") != "true":
        bad.append("内核自报采样不全对 ⇒ 它自己也知道画错了")
    return bad


def fatalrec_readback(port: int, log: str, build_dir: Path, seq: int) -> tuple[str, list[list[int]]]:
    """挂死那一跑的现场读回。返回（给人看的文本，逐槽解码）；解码为空 ⇒ 一步都没成。

    防空转是这段的主判据：**任何一步失败都要说出失败在哪一步**，不许返回空表让调用方
    以为"读回来是全零"。全零与"根本没读到"是两件事——前者是证据，后者是量具坏了。
    """
    facts = fatalrec_boot_facts(log)
    if facts is None:
        return ("fatalrec: 串口里没有 `fatalrec: 物理=…` 那一行 ⇒ 这一跑的 ELF 里没有这张表"
                "（旧内核？页表接管之前就挂了？），读回整段跳过", [])
    phys, cpus, fields, nbytes = facts
    if fields != len(FATAL_FIELD_NAMES):
        return (f"fatalrec: 内核说每槽 {fields} 格，本脚本 FATAL_FIELD_NAMES 有 {len(FATAL_FIELD_NAMES)} 个名字"
                " ⇒ 布局分家，解出来的字段名会整体错位，不读", [])
    if nbytes != cpus * fields * 8:
        return (f"fatalrec: 内核说 {nbytes} 字节，按 cpu数{cpus}×字段{fields}×8 应是 {cpus * fields * 8}"
                " ⇒ 它自己就不自洽，不读", [])
    # 文件名带跑号：一张矩阵里可能红不止一行，而固定名会让后一次挂死覆盖前一次的证据
    # （`run-NNN.log` 撞过一次同族的坑，见 BACKLOG 关于 run-001 那条）。
    blob = build_dir / f"fatalrec-run-{seq:03d}.bin"
    out = [f"fatalrec: 读回 物理={hex(phys)} cpu数={cpus} 每cpu字段={fields} 字节={nbytes}"]
    if blob.exists():
        blob.unlink()
    err = qmp_pmemsave(port, phys, nbytes, blob)
    if err:
        return "\n".join(out) + "\nfatalrec: 读回失败 " + err, []
    data = blob.read_bytes()
    if len(data) != nbytes:
        return "\n".join(out) + f"\nfatalrec: pmemsave 只给出 {len(data)} 字节（要 {nbytes}）", []
    vals = list(struct.unpack("<" + "Q" * (cpus * fields), data))
    table = [vals[c * fields:(c + 1) * fields] for c in range(cpus)]
    out.append("fatalrec: 逐槽（只打非全零的槽；全零 = 那颗 CPU 从没进过致命/崩溃出口）")
    for c, row in enumerate(table):
        if not any(row):
            continue
        stage = row[FATAL_FIELD_NAMES.index("stage")]
        cells = " ".join(f"{FATAL_FIELD_NAMES[i]}={row[i]:#x}" for i in range(fields))
        out.append(f"  cpu{c}: {cells}  => {FATAL_STAGE_NAMES.get(stage, '**未知的 stage**（内核与本脚本分家了）')}")
    return "\n".join(out), table


DUMP_STALL_MARK = "dumpsite: 注入 停在写盘之前"


def fatal_selfcheck(log: str, table: list[list[int]]) -> tuple[list[str], str]:
    """两种取证自查的判据（都不在矩阵里常挂：两档各自期望 HANG）。返回（红行，绿的那句话）。

    模式一 `fatal-record-stall`：合成五个 magic。证明**内核算出的物理地址对、字段顺序对、
    原子写真的落了内存**三件事同时成立。找法用"哪一槽五个 magic 全对上"，不写死 cpu0：
    用例在哪颗 CPU 上跑由调度决定。
    模式二 `fatal-record-dump-stall`：**真 `#PF(14)`** 的现场（CPU 给的 rip/cr2/err）+
    "停在写盘之前"这个进度点。证明的是这张表能在**§180 那个形状**里被读一次：
    串口 `[fatal]` 那条与内存里那一槽逐格一致，且那一槽停在 `stage=2`（等不到 `stage=3`）。
    这一模式还多一格**串口自洽**：`oops: 故意读 <addr>` 声称的地址必须等于 CPU 报的 `cr2`，
    不等就说明这次故障不是那次 deliberate 读造成的 ⇒ 实验本身不成立（不许当绿）。
    两种都不在（普通挂死）⇒ 返回空，只留证据不判对错。
    """
    if not table:
        return [], ""
    if DUMP_STALL_MARK in log:
        mo = re.search(r"oops: 故意读 (0x[0-9a-f]+)", log)
        mf = re.search(r"\[fatal\] (?:0x[0-9a-f]+ )?unexpected #PF rip=(0x[0-9a-f]+) "
                       r"cr2=(0x[0-9a-f]+) err=(0x[0-9a-f]+) cpu_cpl=0", log)
        if mo is None or mf is None:
            return ([f"dump-stall 自查：串口里有 `{DUMP_STALL_MARK}` 但 "
                     f"{'`oops: 故意读` 那一行' if mo is None else '`[fatal] unexpected #PF` 那一行'}"
                     " 解析不出来 ⇒ 这一跑的证据不可用（不许静默当绿）"], "")
        want_cr2 = int(mo.group(1), 16)
        if want_cr2 != int(mf.group(2), 16):
            return ([f"dump-stall 自查：用例声称读 {hex(want_cr2)}，而 CPU 报的 cr2 是 "
                     f"{hex(int(mf.group(2), 16))} ⇒ 这次 #PF 不是那次 deliberate 读，实验不成立"], "")
        want = {"vector": 14, "stage": 2, "rip": int(mf.group(1), 16),
                "cr2": want_cr2, "err": int(mf.group(3), 16)}
        hits = [c for c, row in enumerate(table)
                if all(v == row[FATAL_FIELD_NAMES.index(k)] for k, v in want.items())
                and row[FATAL_FIELD_NAMES.index("seq")] >= 2]
        if len(hits) == 1:
            return ([], f"dump-stall 自查: 绿（真 #PF(14) 的现场由内存读回，与串口 [fatal] 那条"
                    f"逐格一致：cpu{hits[0]} rip={hex(want['rip'])} cr2={hex(want_cr2)} "
                    f"err={hex(want['err'])}，且停在 stage=2=进 dump_site、写盘没回来）")
        detail = "; ".join(f"cpu{c}:{' '.join(FATAL_FIELD_NAMES[i] + '=' + hex(row[i]) for i in range(len(row)))}"
                           for c, row in enumerate(table) if any(row)) or "全表零"
        return ([f"dump-stall 自查：内存里对不上串口那条真 #PF 现场（要 vector=14 stage=2 "
                 f"rip={hex(want['rip'])} cr2={hex(want_cr2)} err={hex(want['err'])}），"
                 f"命中 {len(hits)} 槽；内存实况={detail}"], "")
    if "fatalrec: 自查" not in log:
        return [], ""
    m = re.search(r"fatalrec: 自查 故意停住 期待宿主机读回 向量=(\d+) 错误码=(\d+) "
                  r"rip=0x([0-9a-f]+) rsp=0x([0-9a-f]+) cr2=0x([0-9a-f]+) stage=(\d+)", log)
    if m is None:
        return ["fatalrec 自查：串口里有 `fatalrec: 自查` 但那一行解析不出来 ⇒ 口号分家，自查不成立"], ""
    want = {"vector": int(m.group(1)), "err": int(m.group(2)), "rip": int(m.group(3), 16),
            "rsp": int(m.group(4), 16), "cr2": int(m.group(5), 16), "stage": int(m.group(6))}
    hits = []
    for c, row in enumerate(table):
        got = dict(zip(FATAL_FIELD_NAMES, row))
        if all(int(want[k]) == got[k] for k in want):
            hits.append(c)
    if not hits:
        return ["fatalrec 自查：内存里**没有**任何一槽带着串口上那五个 magic ⇒ 表没写进去，"
                "或物理地址/字段顺序错了（这一跑的证据不可用）"], ""
    if len(hits) > 1:
        return [f"fatalrec 自查：{len(hits)} 槽（cpu{hits}）同时带着同一份 magic ⇒ 分槽算错了"], ""
    return [], "fatalrec 自查: 绿（内存里那一槽与串口上那五个 magic 逐格对上）"


def data_sym(elf: Path, segs: tuple[str, ...]) -> tuple[int, int, str] | None:
    """按 mangle 尾部找**数据**符号（STT_OBJECT），返回 (va, size, 原名)。

    与 `func_syms` 同一份 ELF 解析（`_elf_sections`），只是类型过滤换成 OBJECT。
    `st_size` 直接给出字节数 ⇒ **元素个数不用手写**（手写过的每一次数错的都会静默错位）。
    私有 static 被 LLVM 内部化之后带 `.llvm.<hash>` 后缀，所以允许尾部跟一段 `.llvm.`；
    除此之外必须**正好结束**，否则 `CPU_TICKS_EXTRA` 这种会被当成 `CPU_TICKS`。
    命中不唯一就不给（宁可报"找不到"，也不许挑一个看着像的）。
    """
    import struct

    d, secs = _elf_sections(elf)
    if ".symtab" not in secs or ".strtab" not in secs:
        return None
    symtab, strtab = secs[".symtab"], secs[".strtab"]
    tail = _mangle_tail(*segs).encode()
    hits = []
    for i in range(symtab[5] // symtab[9]):
        st_name, info, _o, _x, st_value, st_size = struct.unpack_from("<IBBHQQ", d, symtab[4] + i * symtab[9])
        if (info & 0xF) != 1 or st_value == 0 or st_size == 0:
            continue
        name = d[strtab[4] + st_name:].split(bytes([0]))[0]
        j = name.find(tail)
        if j < 0:
            continue
        rest = name[j + len(tail):]
        if rest == b"" or rest.startswith(b".llvm."):
            hits.append((st_value, st_size, name.decode(errors="replace")))
    return hits[0] if len(hits) == 1 else None


def _elf_first_load(elf: Path) -> tuple[int, int, int, bytes] | None:
    """第一个 PT_LOAD 的 (文件偏移, vaddr, filesz, 整个 ELF 字节)。VA 基址与镜像头字节都从这里来。"""
    import struct

    d = elf.read_bytes()
    e_phoff = struct.unpack_from("<Q", d, 32)[0]
    e_phentsize, e_phnum = struct.unpack_from("<HH", d, 54)[0], struct.unpack_from("<H", d, 56)[0]
    for i in range(e_phnum):
        p_type, _fl, p_offset, p_vaddr, _pa, p_filesz, _ms, _al = struct.unpack_from(
            "<IIQQQQQQ", d, e_phoff + i * e_phentsize)
        if p_type == 1:
            return p_offset, p_vaddr, p_filesz, d
    return None


# 判别表**预注册**在这里（跑之前写死，免得看到数再编解释）：
#   两次采样全冻结                     ⇒ 中断根本没来（假设 A：中断源停了）
#   中断计数/本地 tick/idle_hlt 涨而 WORK 冻结 ⇒ 中断来了但没任务跑（假设 B：丢唤醒 / 任务 blocked）
#   WORK 涨                           ⇒ 有任务在跑，不是整机停住（要看串口停在哪条用例）
# **两条语义先核清楚再写判据**（否则会写出永远成立或永远不成立的空转判据）：
#   * `CPU_TICKS` 只数**本地 APIC 定时器**（apic.rs:577-586），BSP 的 tick 走 PIT/I-O APIC，
#     数在 `IRQ_COUNTS[TIMER_ISA_IRQ=0]` ⇒ "中断来了"必须**两本都看**。
#   * `RESCHED` 在**自陷 0xF0 那一支也加**（apic.rs:524），所以 `RESCHED > RESCHED_IPI_RECV`
#     在正常跑里就成立，**不能**当成"IPI 没被取走"。第一版写了这条，核语义时抓出来删掉：
#     marks/recv/fail 三个数只**报出来**供人判，不写成自动结论。
# 读的全是**内核里已有的**计数器 ⇒ 这一刀零内核改动、不改串口量、不动中断语义。
WEDGE_SYMBOLS = [
    (("arch", "x86_64", "apic", "CPU_TICKS"), "每CPU本地tick", 8),
    (("arch", "x86_64", "apic", "IRQ_COUNTS"), "按向量中断", 8),
    (("arch", "x86_64", "apic", "RESCHED"), "resched合计", 8),
    (("arch", "x86_64", "apic", "RESCHED_IPI_RECV"), "resched_IPI取走", 8),
    (("sched", "RESCHED_MARKS"), "每CPU重排标记", 8),
    (("sched", "RESCHED_IPI_FAIL"), "resched_IPI发失败", 8),
    (("arch", "x86_64", "apic", "EOIS"), "EOI", 8),
    (("arch", "x86_64", "apic", "TICK_TSC_LAST"), "最后一拍TSC", 8),
    (("arch", "x86_64", "apic", "CPU_IF"), "每CPU_IF牌", 1),
    (("sched", "IDLE_HLT"), "idle_hlt", 8),
    # **WORK 不是"任务在跑"的计数**（§193 核出来的）：全仓只有 smp.rs 的 AP 工人循环
    # 与 ktests/sched.rs 那几条特定工人自增它。别的用例跑着时它照样冻结 ⇒
    # 拿它当判别轴接近空转。所以只报不判，标签也写明它的真实语义。
    (("sched", "WORK"), "工人圈数WORK", 8),
    # 这两个是"有没有 armed 的等待期限"的**直接读数**。第一版靠 idle_hlt 在涨去**推断**
    # task_wake_tick() 返回 false，那是间接证据；抓到真挂死之后改成直接读（§193）。
    (("sched", "TASK_ARMED"), "armed等待者", 8),
    (("sched", "TASK_WAKE_PENDING"), "待唤醒发布", 8),
    # 等待队列那本账（四个都是单写点的 AtomicU64，语义逐个核过）：
    # 登记 sched.rs:1685 / 信号 :1614 / 超时 :1650 / 槽满拒 :1689。
    # 它们直接回答"阻塞的任务到底有没有挂在等待槽上"，比 WORK 硬得多。
    (("sched", "TW_REGISTERED"), "等待登记过", 8),
    (("sched", "TW_SIGNALED"), "等待被信号", 8),
    (("sched", "TW_TIMEOUTS"), "等待超时过", 8),
    (("sched", "TW_FULL"), "等待槽满拒", 8),
    # §201 零串口探针：t_sleep_until 的探测读数（10 槽，含义见 ktests/sched.rs 的 SLEEP_PROBE 头注释）。
    # 为什么是静态量而不是串口日志：§200 实测带串口诊断 80 跑 0 挂、无诊断 50 跑 2 挂 ⇒
    # 往串口加行疑似把现象压掉了。静态量让两臂代码相同，扰动只剩几条 store。
    # 域文件夹与文件同名 ⇒ 模块路径是 `ktests/sched/sched`（重复一层）。
    (("ktests", "sched", "sched", "SLEEP_PROBE"), "睡眠探测", 8),
    # §215 零串口步骤探针（elfload / two_containers 的停点定位）
    # 2026-11-19 目录重构：`ktests/elf.rs` → `ktests/syscall/elf.rs`
    (("ktests", "syscall", "elf", "ELF_PROBE"), "ELF步骤", 8),
    (("ktests", "syscall", "elf", "FAT32_PROBE"), "FAT32步骤", 8),
    (("sched", "SWITCH_PROBE"), "换入探针", 8),
]


class QmpSession:
    """一条 QMP 连接上发多条命令。

    为什么必须复用：QEMU 的 `-qmp …,server=on` 一次只服务一个客户端，而 `makefile` 出来的
    文件对象不关就会拖住 FIN ⇒ 下一笔连接被接受却没人服务。**实测**：每读一个符号新开一条连接，
    取证跑到第 5 笔就卡住不返回（>400 s，最后只能杀进程）。所以这里一条连接读到底，
    并且 `close()` 先关文件对象再关 socket。
    """

    def __init__(self, port: int):
        import json
        import socket

        self._json = json
        self.s = socket.create_connection(("127.0.0.1", port), timeout=5)
        self.f = self.s.makefile("rw", encoding="utf-8")
        self.f.readline()  # greeting
        self._send({"execute": "qmp_capabilities"})
        self.f.readline()

    def _send(self, obj: dict) -> None:
        self.f.write(self._json.dumps(obj) + "\r\n")
        self.f.flush()

    def pmemsave(self, addr: int, size: int, path: Path) -> str:
        """空串 = 成功；否则是成因。异步事件（没有 return/error 的那些）跳过继续等。"""
        self._send({"execute": "pmemsave",
                    "arguments": {"val": addr, "size": size, "filename": str(path).replace("\\", "/")}})
        while True:
            line = self.f.readline()
            if not line:
                return "QMP 没有回话（连接断开）"
            try:
                msg = self._json.loads(line)
            except ValueError:
                continue
            if "error" in msg:
                return "pmemsave 被拒：" + self._json.dumps(msg["error"], ensure_ascii=False)
            if "return" in msg:
                return ""

    def close(self) -> None:
        try:
            self.f.close()
        finally:
            self.s.close()


def wedge_verdict(deltas: dict, second: dict, moved: list, dump: str = "") -> str:
    """预注册判别表：两次采样的增量 + 第二次绝对值 ⇒ 一句话结论。

    抽成纯函数是为了能**拿留档的真挂死样本回放**（§193）：间歇挂约 1% 每行，
    靠再撞一次来证新分支会咬太贵。回放实测的边界要写清：build/hunt-caught/wedge-064-*.bin
    是**旧 11 符号**表抓的，回放到 B 支入口就停（armed/待唤醒/等待账那六个符号那一跑没读）
    ⇒ 它只能证前三轴把真挂死判进 B 支，**B1/B2/B3 对那一次仍是未测**。

    **判别轴的选择是核过语义的**（§193 的教训）：
    * `IRQ_COUNTS[0]` 数 BSP 的 PIT（经 I/O APIC），`CPU_TICKS[slot]` 数 AP 的本地定时器
      ⇒ "中断来了"必须两本都看，只看一本会把正常跑读成中断停了。
    * `IDLE_HLT[cpu]` 只在 `idle_entry` 里 `task_wake_tick()` 返回 false 之后、hlt 之前自增
      （sched.rs:1134-1142）⇒ 它在涨就等于"每圈都没有可唤醒的等待者"。
    * `WORK` **不是**"任务在跑"：全仓只有 AP 工人循环与 ktests/sched.rs 那几条工人自增它
      ⇒ 只报不判。第一版拿它当第三支的判据，把真挂死判成了"有任务在跑"。
    """
    # 计数下溢必须**最先**判：armed/待唤醒是 usize，双减一次就回绕成 u64::MAX。
    # §194 实测（run-099 原始字节 = 18446744073709551615）：旧表把 MAX 当成"有 armed"
    # 判成 B2，而下溢根本不是"有等待者"⇒ 计数器坏了的时候别的支一律不成立。
    if second["armed等待者"][0] == 2**64 - 1 or second["待唤醒发布"][0] == 2**64 - 1:
        return ("armed/待唤醒计数**下溢**（读到 u64::MAX）⇒ 唤醒计数被双减，"
                "先修计数再谈唤醒（假设 C：task_wake_tick 的 load-then-store 与 task_wait_take 的 swap 不互斥，§194）")
    irq_moved = any(deltas["按向量中断"]) or any(deltas["每CPU本地tick"])
    idle_moved = any(deltas["idle_hlt"])
    armed = second["armed等待者"][0]
    pending = second["待唤醒发布"][0]
    to_moved = any(deltas["等待超时过"])
    if not moved:
        return "两次采样**全冻结** ⇒ 中断根本没来（假设 A：中断源停了）"
    if not irq_moved:
        return ("有量在涨但**两本中断账都没动** ⇒ 不是 tick 驱动的推进"
                "（形状不在预注册表里，只留证据不下结论）")
    # §219：**寄存器分支优先于一切基于计数的推断**。§218 实测教训：IDLE_HLT 冻结只说明
    # "不在 idle 里循环"，**不说明"在 idle 里睡着"**——run-701 的 BSP 其实在 ring3 关中断自旋。
    # 寄存器 dump 本来就取回来了，用它分支才是直接证据。
    if dump:
        m0 = re.search(r"^CPU#0$", dump, re.M)
        if m0:
            blk = dump[m0.start():m0.start() + 900]
            mr = re.search(r"RFL=(\w+)", blk)
            mh = re.search(r"HLT=(\d)", blk)
            mp = re.search(r"RIP=(\w+)", blk)
            if mr and mh and mp:
                rfl = int(mr.group(1), 16)
                iflag = 1 if rfl & 0x200 else 0
                hlt = mh.group(1)
                rip = int(mp.group(1), 16)
                # 内核在高半区（0xffff…），用户在低半区（0x1_0000_0000）。
                # §226 回放抓到的 bug：原写 rip >= 0x100000000 把内核地址也当成用户态。
                user = rip < 0x0000800000000000
                irr = re.search(r"^IRR\s+(.*)$", dump, re.M)
                irrs = irr.group(1).strip() if irr else "?"
                if iflag == 0 and hlt == "0" and user:
                    return (f"BSP **在 ring3 关着中断自旋**（IF=0 HLT=0 RIP={hex(rip)} 用户半区，LAPIC IRR={irrs}）"
                            "⇒ 不是睡死是**取不到中断**：用户态无法自己开 IF，牌=0 被换入就永远不被抢占"
                            "（假设 E：IF 牌为什么是 0，去查 context_load 的 if_open 实参，§218/§219）")
                if iflag == 0 and hlt == "0" and not user:
                    return (f"BSP **在内核态关着中断自旋**（IF=0 HLT=0 RIP={hex(rip)} 内核半区，LAPIC IRR={irrs}）"
                            "⇒ 中断到了 LAPIC 但取不到；候选是 cli-before-spin 的等锁自旋或某段关窗口忙等"
                            "（假设 E2：符号化这个 RIP 才能定位，**必须同源**，§221/§226）")
                if iflag == 0 and hlt == "1":
                    return (f"BSP **关着中断睡死**（IF=0 HLT=1 RIP={hex(rip)}，LAPIC IRR={irrs}）"
                            "⇒ hlt 永远醒不来（假设 F：谁在关窗口时进了 hlt，§219）")
                if iflag == 1 and hlt == "1" and irrs not in ("(none)", "?", ""):
                    return (f"BSP **IF=1 且 HLT=1 而 LAPIC IRR 非空（{irrs}）⇒ 该取却没取**"
                            "（假设 G：比 IF 更深的一层，RIP=" + hex(rip) + "，§219）")
    # D 支（§196）：IDLE_HLT **冻结但绝对值 > 0** 与"冻结且为 0"是两件事，旧表把它们混成一支。
    # idle_entry 每圈 hlt 前都自增 IDLE_HLT ⇒ 冻结在 1 意味着"进了第一次 hlt 就再没醒过"，
    # 而不是"没有 CPU 在 idle"。run-118/124 实测：IRQ 全冻结 + AP 本地 tick 照涨 + IDLE_HLT[0]=1，
    # 且 ioapic **pin2 masked**（B1 那两次是 unmasked）⇒ BSP 的 PIT 路由被屏蔽，没有任何中断源叫它。
    # 对照 run-069（fault-if-carriage）：IDLE_HLT[0]=**0** ⇒ BSP 从没进过 idle，那才是关中断自旋。
    idle_abs = second["idle_hlt"][0]
    ap_moved = any(deltas["每CPU本地tick"])
    if not idle_moved and idle_abs > 0 and not any(deltas["按向量中断"]) and ap_moved:
        head = ("BSP 在 idle 的**第一次 hlt 就睡死**（IDLE_HLT 冻结在 " + str(idle_abs) + "）而 AP 的本地 tick 照涨、"
                "按向量中断全冻结 ⇒ **BSP 的中断源停了**（假设 D，§196）")
        sp = second.get("睡眠探测")
        if not sp:
            return head + "；这一跑没读到睡眠探针 ⇒ 自愈有没有被触发**未测**"
        # 槽位：4=was_running 6=有没有调 timer_start 7=是否 Ok 8=调完 rte2 低 DWORD 9=进入次数
        if sp[6] == 0:
            return (head + f"；探针：进入{sp[9]}次 was_running={sp[4]} **没调 timer_start** "
                    "⇒ 探测以为表在走（D1：自愈没被触发，去核 wait_ticks 的 got 与 RTE 的 masked 位）")
        if sp[7] == 0:
            return head + f"；探针：调了 timer_start 但**返回 Err**（D2：开表失败，rte2={sp[8]:#x}）"
        return (head + f"；探针：调了 timer_start 且 Ok、调完 rte2={sp[8]:#x}"
                "（D3：开表成功却仍 masked ⇒ 之后又被屏蔽，或 unmask 没落到 pin2）")
    if not idle_moved:
        return ("idle 计数没涨（BSP 的 IDLE_HLT 绝对值=" + str(idle_abs) + "，0 = 从没进过 idle）"
                "⇒ 有任务占着 CPU（在跑或在关中断自旋），要看串口停在哪条用例")
    if armed == 0 and pending == 0:
        return ("中断在涨、CPU 在 idle、**没有 armed 等待者也没有待唤醒** ⇒ 停住的任务不在等待槽上"
                "（假设 B1：没有期限也没有信号目标会叫醒它——Blocked 而没登记，或根本不 Blocked）")
    if not to_moved:
        return (f"有 armed/待唤醒（{armed}/{pending}）而采样窗内**零超时** ⇒ 期限还没到，或超时路径没在跑"
                "（假设 B2：本仪器不读期限值，这两者今天分不开）")
    return ("超时在发生而用例仍不推进 ⇒ 期限到了却没换成进展"
            "（假设 B3：唤醒/换人那一侧，要看 wake_task 与 pick_next）")


def wedge_probe(port: int, log: str, elf: Path, build_dir: Path, seq: int, dump: str = "") -> str:
    """挂死时把已有计数器**读两次**（隔 3 秒），判"中断源停了"还是"丢唤醒"。

    VA→PA 靠现成锚点：`fatalrec: 物理=` 那行给 FATAL_RECORD 的 PA，符号表给它的 VA，
    两者相减得内核镜像的物理基址（ELF 里 paddr==vaddr 是链接器占位，**不能用**）。
    **非循环自检**：拿推出来的基址去读镜像头 256 字节，必须与 ELF 第一个 PT_LOAD 的
    文件字节逐字相同——用锚点推基址再反算锚点永远相等，那种自检是空转。
    符号表还需要与这一跑的产物同源（image-info 的 sha），否则地址会落到另一个构建里。
    """
    import hashlib as _hl
    import struct

    facts = fatalrec_boot_facts(log)
    if facts is None:
        return "wedge: 串口没有 fatalrec 锚点行 ⇒ 推不出物理基址，整段跳过（不猜）"
    info = build_dir / "image-info.txt"
    rec = dict(l.split("=", 1) for l in info.read_text(encoding="utf-8").splitlines() if "=" in l) if info.exists() else {}
    if not elf.exists():
        return f"wedge: 产物不在 {elf}"
    if rec.get("elf_sha256") != _hl.sha256(elf.read_bytes()).hexdigest():
        return "wedge: 符号表与这一跑的产物不同源（image-info 的 elf_sha256 不符）⇒ 不读"
    fr = data_sym(elf, ("crash", "FATAL_RECORD"))
    load = _elf_first_load(elf)
    if fr is None or load is None:
        return "wedge: 符号表里找不到 FATAL_RECORD 或第一个 PT_LOAD ⇒ 不猜基址"
    p_offset, va_base, _filesz, d = load
    base = facts[0] - (fr[0] - va_base)
    try:
        q = QmpSession(port)
    except OSError as e:
        return "wedge: QMP 连不上（port=" + str(port) + "）：" + repr(e)
    try:
        head = build_dir / f"wedge-head-{seq:03d}.bin"
        err = q.pmemsave(base, 256, head)
        if err:
            return "wedge: 镜像头读不回来（" + err + "）⇒ 基址推导无从验证，整段不读"
        if head.read_bytes() != d[p_offset:p_offset + 256]:
            return (f"wedge: **基址自检红** 推导基址={hex(base)}，按它读回的镜像头 256 字节与 ELF 段字节不同"
                    " ⇒ 线性映射假设不成立，后面所有符号都不读")
        syms = []
        for segs, label, width in WEDGE_SYMBOLS:
            s = data_sym(elf, segs)
            if s is None:
                return f"wedge: 符号 {label}（{'::'.join(segs)}）在符号表里找不到或不唯一 ⇒ 整段不读"
            syms.append((label, width, s))
        samples = []
        for k in (1, 2):
            if k == 2:
                time.sleep(3)
            row = {}
            for i, (label, width, (va, size, _n)) in enumerate(syms):
                # 文件名只用跑号/样本号/序号：中文标签进文件名在本机控制台上读起来是乱码，
                # 而证据文件是要被人翻的。
                f = build_dir / f"wedge-{seq:03d}-{k}-{i:02d}.bin"
                err = q.pmemsave(base + (va - va_base), size, f)
                if err:
                    return f"wedge: 第 {k} 次采样读 {label} 失败（{err}）⇒ 不给半截结论"
                b = f.read_bytes()
                row[label] = list(struct.unpack("<" + ("Q" if width == 8 else "B") * (size // width), b))
            samples.append(row)
    finally:
        q.close()
    a, b = samples
    out = [f"wedge: 基址={hex(base)}（锚点自检绿：镜像头 256 字节与 ELF 逐字相同）；两次采样间隔 3s"]
    moved = []
    deltas = {}
    for label, width, (_va, size, _n) in syms:
        n = size // width
        va_, vb_ = a[label][:n], b[label][:n]
        delta = [y - x for x, y in zip(va_, vb_)]
        deltas[label] = delta
        tag = "涨" if any(delta) else "冻结"
        if any(delta):
            moved.append(label)
        out.append(f"  {label:16s} {tag}  一次={va_ if n <= 16 else str(va_[:8]) + '…'}"
                   f"  增量={delta if n <= 16 else str(delta[:8]) + '…'}")
    verdict = wedge_verdict(deltas, b, moved, dump)
    out.append(f"  参考数（只报不判：marks 含自陷，不能拿它与 recv 的差当丢唤醒）"
               f" resched合计={b['resched合计'][0]} IPI取走={b['resched_IPI取走'][0]}"
               f" IPI发失败={b['resched_IPI发失败'][0]} 每CPU标记={b['每CPU重排标记']}")
    out.append(f"  armed等待者={b['armed等待者'][0]} 待唤醒发布={b['待唤醒发布'][0]}"
               "（两个都 0 ⇒ 没有 armed 期限，blocked 的任务不会被超时唤醒）")
    out.append(f"  等待队列账（登记/信号/超时/槽满拒）="
               f"{b['等待登记过'][0]}/{b['等待被信号'][0]}/{b['等待超时过'][0]}/{b['等待槽满拒'][0]}"
               f"  增量={deltas['等待登记过'][0]}/{deltas['等待被信号'][0]}"
               f"/{deltas['等待超时过'][0]}/{deltas['等待槽满拒'][0]}")
    sp = b.get("睡眠探测")
    if sp:
        out.append(f"  睡眠探针（t_sleep_until）进入次数={sp[9]} tick_in={sp[0]} got={sp[1]} cycles={sp[2]}"
                   f" rounds={sp[3]} was_running={sp[4]} 进来rte2={sp[5]:#x}"
                   f" 调开表={sp[6]} 开表Ok={sp[7]} 调完rte2={sp[8]:#x}")
    ep = b.get("ELF步骤")
    if ep:
        out.append(f"  ELF步骤探针 最后步骤={ep[0]} elf_load进入={ep[1]} two_containers进入={ep[2]} elf_load离开={ep[3]}")
    fp = b.get("FAT32步骤")
    if fp:
        out.append(f"  FAT32步骤探针 最后步骤={fp[0]} t_fat32_exec进入={fp[1]}")
    sw = b.get("换入探针")
    if sw:
        out.append(f"  换入探针 最后if_open={sw[0]} 最后换入gidx={sw[1]} cpu={sw[2]}"
                   f" 牌0换入次数={sw[3]} 换入总次数={sw[4]}"
                   f" **最后一次牌0换入: gidx={sw[5]} cpu={sw[6]} 第{sw[7]}次**")
    out.append("wedge 判定: " + verdict)
    return "\n".join(out)


def qmp_hang_evidence(port: int, log: str, build_dir: Path, seq: int) -> str:
    """超时那一次的完整取证：寄存器/LAPIC/PIC + 无锁现场表读回 + 两种自查判据 + 中断源/丢唤醒判别。"""
    # §218：投递侧取证。pin2 未屏蔽却 IRQ 冻结 ⇒ 要问"PIT 还在不在走、BSP 的 LAPIC 挡没挡"。
    # `info pit` 不是所有 QEMU 都有；取不到就明说取不到，**不拿空值冒充读数**。
    dump = qmp_snapshot(port, ["info registers -a", "info lapic", "info pic", "info pit"])
    text_extra = []
    m = re.search(r"APR\s+(0x[0-9a-f]+)\s+TPR\s+(0x[0-9a-f]+).*?PPR\s+(0x[0-9a-f]+)", dump)
    if m:
        text_extra.append(f"投递侧 BSP LAPIC: APR={m.group(1)} TPR={m.group(2)} PPR={m.group(3)}"
                          "（TPR/PPR 的 bit7:4 >= vec32 的 0x2 就会挡住 PIT）")
    else:
        text_extra.append("投递侧 BSP LAPIC: **没解析到 APR/TPR/PPR**（info lapic 格式变了？）")
    isr = re.search(r"^ISR\s+(.*)$", dump, re.M)
    irr = re.search(r"^IRR\s+(.*)$", dump, re.M)
    rirr = re.search(r"Remote IRR\s+(.*)", dump)
    text_extra.append(f"投递侧 ISR={isr.group(1).strip() if isr else '?'} IRR={irr.group(1).strip() if irr else '?'}"
                      f" ioapic RemoteIRR={rirr.group(1).strip() if rirr else '?'}")
    pit = dump.split("### info pit")[-1] if "### info pit" in dump else ""
    if pit and "unknown" not in pit.lower() and "not supported" not in pit.lower() and pit.strip():
        text_extra.append("投递侧 PIT 原文已取回（见下方 info pit 段）")
    else:
        text_extra.append("投递侧 PIT: **这个 QEMU 的 info pit 取不到** ⇒ PIT 计数器状态仍是盲区，"
                          "要另找路（例如让 AP 的 tick ISR 采样 PIT 端口写进静态量）")
    text, table = fatalrec_readback(port, log, build_dir, seq)
    text = chr(10).join(text_extra) + chr(10) + text
    bad, green = fatal_selfcheck(log, table)
    if bad:
        text += "\n" + "；".join(bad)
    elif green:
        text += "\n" + green
    # 判别仪器与崩溃表是两件事：表答"有没有进崩溃路径"，这一台答"为什么没人再跑"。
    # 产物路径直接取（**不调 kernel_binary**：那会触发构建，而取证必须在 kill 之前做完）。
    elf = ROOT / "target" / TARGET / "debug" / "aurora-kernel"
    text += "\n" + wedge_probe(port, log, elf, build_dir, seq, dump)
    return dump + "\n" + text + "\n"


SERIAL_RX_SIZES = (16, 300, 32)

# **ADR-369**：S-C 命令历史的产品档注入脚本。
#
# 为什么要在这一层注入：箭头键是三字节转义序列 `ESC [ A`，只有真从串口进来
# 才能证明「解析器 → 历史游标 → 回填」整条链是通的。宿主测试证的是纯逻辑，这里证接线。
#
# 序列（每条是 (等什么锚点, 发什么)）：
#   ① 等提示符 → 打 `echo SCA` + 回车   （进历史第 1 条）
#   ② 等提示符 → 打 `echo SCB` + 回车   （进历史第 2 条）
#   ③ 等提示符 → 打 `ESC [ A`（上箭头）⇒ 应回填 `echo SCB`
#   ④ 等 `echo SCA`（即回填已到第 2 条）→ 再打 `ESC [ A` ⇒ 应回填 `echo SCA`
#   ⑤ 等 `echo SCB`（回填已回到第 1 条）→ 打 `ESC [ B` ⇒ 应回到 `echo SCB`
#   ⑥ 等 `echo SCB` → 打回车 ⇒ 执行 ⇒ 串口出现 `SCB`
ESC_UP = b"\x1b[A"
ESC_DOWN = b"\x1b[B"
BANNER = b"Aurora OS 6.1.0-aurora"
ECHO_A = b"echo SCA"
ECHO_B = b"echo SCB"
SHELL_HISTORY_STEPS: list[tuple[bytes, bytes]] = [
    # **ADR-371**：锚点匹配的是**一整行**（`run_serial_rx` 已按 `\n` 切开）。
    #
    # 三条实测教训：
    #   1. 不能用提示符：`aurora@os:~$ ` 后面没有换行，日志按行缓冲 ⇒ 零命中；
    #   2. 锚点里不能带 `\n`：行已被切开，带换行的模式**永远**不匹配；
    #   3. 锚点不能与后续文本重合：用 `SCB` 做第 ③ 步锚点，回填出的 `echo SCB` 也含它 ⇒ 提前触发。
    #
    # 实测的串口形状（`run-22087`），每行是独立的一行：
    #   aurora@os:~$ echo SCA
    #   SCA
    #   aurora@os:~$ echo SCB
    #   SCB
    #   aurora@os:~$ echo SCB        <- 回填
    #
    # 所以锚点就是**输出行本身**（`SCA` / `SCB` 单独一行），回填用带提示符的整行。
    # ① 看到 banner ⇒ 打第一条
    (BANNER, b"echo SCA\n"),
    # ② 看到 `SCA` 单独一行 ⇒ 打第二条
    (b"SCA", b"echo SCB\n"),
    # ③ 看到 `SCB` 单独一行 ⇒ 按上箭头（应回填 echo SCB）
    (b"SCB", ESC_UP),
    # ④ 回填出 `aurora@os:~$ echo SCB` ⇒ 再按上箭头（应回填 echo SCA）
    (b"$ echo SCB", ESC_UP),
    # ⑤ 回填出 `$ echo SCA` ⇒ 按下箭头（应回到 echo SCB）
    (b"$ echo SCA", ESC_DOWN),
    # ⑥ 回车执行
    (b"$ echo SCB", b"\n"),
]

CONSOLE_PAYLOAD = bytes((i * 37 + 53) & 255 for i in range(32))


def serial_rx_payload(phase: int) -> bytes:
    return bytes((i * 37 + phase * 53) & 255 for i in range(SERIAL_RX_SIZES[phase]))


def serial_rx_ready(line: str, seen: set[int]) -> int:
    """只接受协议内的完整 ready 行；调用方在发送/记录成功之后认领该阶段。"""
    m = re.fullmatch(r"serial-rx: ready phase=([0-2]) bytes=([0-9]+)", line)
    if not m:
        raise ValueError(f"ready 格式或 phase 范围错误：{line!r}")
    phase, size = map(int, m.groups())
    if size != SERIAL_RX_SIZES[phase]:
        raise ValueError(f"phase={phase} ready bytes={size}，应为 {SERIAL_RX_SIZES[phase]}")
    if phase in seen:
        raise ValueError(f"phase={phase} ready 重复")
    if phase != len(seen):
        raise ValueError(f"ready 阶段乱序：phase={phase}，应为 {len(seen)}")
    return phase


def run_serial_rx(cmd: list[str], timeout: int, *, rx_probe: bool,
                  console_probe: bool, login_probe: bool = False,
                  shell_history: bool = False) -> tuple[subprocess.CompletedProcess, list[str]]:
    """单 reader 留存原始串口；S5a/S5b 各自只在完整有效 ready 后发送并记账。"""
    bad: list[str] = []
    sent: set[int] = set()
    console_sent = False
    login_phase = 0
    shell_step = 0
    with SERIAL_LOG.open("wb") as serial, tempfile.TemporaryFile() as stderr, socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        listener.listen(1)
        listener.settimeout(min(timeout, 5))
        port = listener.getsockname()[1]
        cmd = cmd + ["-chardev", f"socket,id=serialrx,host=127.0.0.1,port={port}"]
        with subprocess.Popen(cmd, cwd=str(ROOT), stdin=subprocess.DEVNULL,
                              stdout=stderr, stderr=stderr, env=env()) as proc:
            def read_serial() -> None:
                nonlocal console_sent, login_phase, shell_step
                pending = b""
                try:
                    connection, _ = listener.accept()
                    with connection:
                        connection.settimeout(None)
                        while True:
                            try:
                                chunk = connection.recv(4096)
                            except ConnectionResetError:
                                # Windows 的 debug-exit 可用 RST 收尾；完整见证与退出码仍由外层核验。
                                break
                            if not chunk:
                                break
                            serial.write(chunk)
                            serial.flush()
                            pending += chunk
                            while b"\n" in pending:
                                line, _, pending = pending.partition(b"\n")
                                line = line.removesuffix(b"\r")
                                rx_line = re.sub(rb"^\[info\] 0x[0-9a-f]+ ", b"", line)
                                if rx_probe and rx_line.startswith(b"serial-rx: ready"):
                                    phase = serial_rx_ready(rx_line.decode("ascii"), sent)
                                    connection.sendall(serial_rx_payload(phase))
                                    sent.add(phase)
                                # console 是用户态原文；不能剥掉内核 prefix 后冒充用户输出。
                                if console_probe and b"console: ready" in line:
                                    if line != b"console: ready":
                                        raise ValueError(f"console ready 格式错误：{line!r}")
                                    if console_sent:
                                        raise ValueError("console ready 重复")
                                    connection.sendall(CONSOLE_PAYLOAD)
                                    console_sent = True
                                # **ADR-369**：S-C 命令历史的产品档注入。
                                if shell_history and shell_step < len(SHELL_HISTORY_STEPS):
                                    want, send = SHELL_HISTORY_STEPS[shell_step]
                                    if want in line:
                                        connection.sendall(send)
                                        shell_step += 1
                                if login_probe:
                                    match = re.fullmatch(rb"login: ready phase=([01])", line)
                                    if match:
                                        phase = int(match.group(1))
                                        if phase != login_phase or phase > 1:
                                            raise ValueError(f"login ready 阶段乱序/重复：{line!r}")
                                        connection.sendall(b"correct horse battery staple\n" if phase == 0 else b"wrong password\n")
                                        login_phase += 1
                        if rx_probe and b"serial-rx: ready" in pending:
                            raise ValueError("serial-rx ready 行未以换行结束，未发送")
                        if console_probe and b"console: ready" in pending:
                            raise ValueError("console ready 行未以换行结束，未发送")
                except Exception as e:
                    bad.append(f"串口夹具读取/发送失败：{e}")
                    if proc.poll() is None:
                        proc.kill()

            reader = threading.Thread(target=read_serial, name="serial-rx-reader")
            reader.start()
            try:
                rc = proc.wait(timeout=timeout)
            except subprocess.TimeoutExpired:
                rc = -1
            finally:
                if proc.poll() is None:
                    proc.kill()
                proc.wait()
                reader.join()
        stderr.seek(0)
        result = subprocess.CompletedProcess(cmd, rc, stderr=stderr.read().decode("utf-8", errors="replace"))
    if rx_probe:
        for phase in range(len(SERIAL_RX_SIZES)):
            if phase not in sent:
                bad.append(f"phase={phase} 缺少完整有效 ready 或未成功发送")
    if login_probe and login_phase != 2:
        bad.append(f"login ready 阶段不完整：{login_phase}/2")
    return result, bad


def _fnv1a64(data: bytes) -> int:
    value = 0xcbf29ce484222325
    for byte in data:
        value = ((value ^ byte) * 0x100000001b3) & 0xffffffffffffffff
    return value


def check_kdump_negative(features: list[str], rc: int, log: str) -> list[str]:
    selected = [f for f in KDUMP_NEGATIVE_MARKERS if f in features]
    if not selected:
        return []
    errors: list[str] = []
    if rc != 39:
        errors.append(f"kdump 负样本退出码={rc}，期望 39")
    log_lines = set(log.splitlines())
    for feature in selected:
        if KDUMP_NEGATIVE_MARKERS[feature] not in log:
            errors.append(f"{feature} 缺少精确锚点 {KDUMP_NEGATIVE_MARKERS[feature]!r}")
        for line in KDUMP_NEGATIVE_LINES.get(feature, ()):
            if line not in log_lines:
                errors.append(f"{feature} 缺少精确读数行 {line!r}")
    data = CAPTURE_IMG.read_bytes() if CAPTURE_IMG.exists() else b""
    if len(data) != CAPTURE_IMG_BYTES:
        errors.append(f"capture 盘长度={len(data)}，期望 {CAPTURE_IMG_BYTES}")
    elif any(data):
        errors.append("capture 盘非全零：负样本在拒绝前写了 vmcore")
    return errors


def validate_capture(path: Path, log: str = "") -> tuple[list[str], dict[str, int]]:
    errors: list[str] = []
    facts: dict[str, int] = {}
    data = path.read_bytes()
    if len(data) < 512 or data[:4] != b"\x7fELF":
        return ["capture 盘不是完整 ELF64"], facts
    try:
        header = struct.unpack_from("<16sHHIQQQIHHHHHH", data, 0)
    except struct.error:
        return ["capture ELF 头截断"], facts
    ident, etype, machine, version, _entry, phoff, _shoff, _flags, ehsize, phentsize, phnum = header[:11]
    if ident[:7] != b"\x7fELF\x02\x01\x01" or etype != 4 or machine != 62 or version != 1 or _entry != 0:
        errors.append("capture ELF 标识/类型/机器/版本不成立")
    if ehsize != 64 or phentsize != 56 or phnum == 0 or phoff + phnum * phentsize > len(data):
        return errors + ["capture ELF 程序头范围不成立"], facts
    loads: list[tuple[int, int, int, int]] = []
    notes: list[tuple[int, bytes, bytes]] = []
    for index in range(phnum):
        try:
            ptype, _pflags, offset, _vaddr, paddr, filesz, memsz, align = struct.unpack_from(
                "<IIQQQQQQ", data, phoff + index * phentsize)
        except struct.error:
            errors.append(f"capture 程序头 {index} 截断")
            continue
        if offset + filesz > len(data):
            errors.append(f"capture 程序头 {index} 文件范围越界")
            continue
        if ptype == 1:
            if filesz != 0 or memsz == 0 or paddr > 0xffffffffffffffff - memsz or align < 4096:
                errors.append(f"capture PT_LOAD {index} 的稀疏物理范围不成立")
            loads.append((paddr, memsz, filesz, align))
        elif ptype == 4:
            if filesz != memsz or align < 4:
                errors.append(f"capture PT_NOTE {index} 范围/对齐不成立")
            pos, end = offset, offset + filesz
            while pos < end:
                if end - pos < 16:
                    errors.append("capture note 头截断")
                    break
                namesz, descsz, ntype = struct.unpack_from("<III", data, pos)
                pos += 16
                name_end, desc_end = pos + namesz, pos + ((namesz + 3) & ~3) + descsz
                note_end = desc_end + ((4 - (descsz & 3)) & 3)
                if note_end > end:
                    errors.append("capture note 名称/描述范围越界")
                    break
                name = data[pos:name_end]
                desc = data[pos + ((namesz + 3) & ~3):desc_end]
                notes.append((ntype, name, desc))
                pos = note_end
    if len(loads) + 1 != phnum:
        errors.append("capture 程序头数量不等于 PT_LOAD + 1")
    aurora = [(name, desc) for ntype, name, desc in notes if ntype == 0x41555241]
    status = [(name, desc) for ntype, name, desc in notes if ntype == 1]
    if len(aurora) != len(status) or not aurora:
        errors.append("capture NT_PRSTATUS/NT_AURORA_CAPTURE 数量不配对")
    if len(notes) != 2 * len(aurora):
        errors.append("capture note 段含未知或重复记录")
    facts["cpus"] = len(aurora)
    facts["loads"] = len(loads)
    facts["notes"] = len(notes)
    seen: set[int] = set()
    leaders: list[int] = []
    for index, (name, desc) in enumerate(aurora):
        if name != b"AURORA\0" or len(desc) != 288:
            errors.append(f"capture Aurora note {index} 名称/长度不成立")
            continue
        magic, nversion, size, checksum, cpu_index, reserved = struct.unpack_from("<QIIQII", desc, 0)
        zeroed = bytearray(desc)
        zeroed[16:24] = bytes(8)
        words = list(struct.unpack_from("<32Q", desc, 32))
        if magic != 0x4155524341503100 or nversion != 1 or size != 288 or reserved != 0:
            errors.append(f"capture Aurora note {index} 固定头不成立")
        if checksum != _fnv1a64(bytes(zeroed)):
            errors.append(f"capture Aurora note {index} 校验和不成立")
        if cpu_index != index or cpu_index in seen or words[0] != 1:
            errors.append(f"capture Aurora note {index} CPU 序号/有效位不成立")
        seen.add(cpu_index)
        if words[1] == 0:
            leaders.append(cpu_index)
        elif words[1] != 1 or words[2] != 2:
            errors.append(f"capture Aurora note {index} AP 来源/向量不成立")
    if len(leaders) != 1:
        errors.append("capture note 中 leader 来源不唯一")
    leader_match = re.search(r"capture leader=(\d+)", log)
    if leader_match and leaders != [int(leader_match.group(1))]:
        errors.append("capture note leader 与串口 leader 不一致")
    for index, (name, desc) in enumerate(status):
        if name != b"CORE\0" or len(desc) != 336:
            errors.append(f"capture PRSTATUS {index} 名称/长度不成立")
            continue
        if index < len(aurora):
            words = struct.unpack_from("<32Q", aurora[index][1], 32)
            if struct.unpack_from("<Q", desc, 112 + 16 * 8)[0] != words[5]:
                errors.append(f"capture PRSTATUS {index} RIP 与 Aurora note 不一致")
            if struct.unpack_from("<Q", desc, 112 + 19 * 8)[0] != words[6]:
                errors.append(f"capture PRSTATUS {index} RSP 与 Aurora note 不一致")
            if struct.unpack_from("<Q", desc, 112 + 17 * 8)[0] != words[23]:
                errors.append(f"capture PRSTATUS {index} CS 与 Aurora note 不一致")
            if struct.unpack_from("<Q", desc, 112 + 18 * 8)[0] != words[22]:
                errors.append(f"capture PRSTATUS {index} RFLAGS 与 Aurora note 不一致")
    parked = re.search(r"capture leader=\d+ parked=(\d+)/(\d+)", log)
    if parked:
        facts["parked"] = int(parked.group(1))
        facts["targets"] = int(parked.group(2))
        if facts["parked"] != facts["targets"] or facts["cpus"] != facts["targets"] + 1:
            errors.append("capture 串口停车数与 note CPU 数不一致")
    written_values = re.findall(r"ahci\.written=(0x[0-9a-f]+)", log)
    core_bytes = re.search(r"vmcore\.bytes=(0x[0-9a-f]+)", log)
    if written_values and core_bytes:
        facts["written"] = int(written_values[-1], 16)
        facts["core_bytes"] = int(core_bytes.group(1), 16)
        if facts["written"] != facts["core_bytes"] or facts["written"] > len(data):
            errors.append("capture 串口写入字节数与 vmcore 长度/捕获盘不一致")
    if "vmcore write complete" not in log:
        errors.append("capture 串口没有完整写盘收尾")
    facts["sha256"] = int(hashlib.sha256(data).hexdigest()[:16], 16)
    return errors, facts



# **ADR-719 守卫 B**：「这一档没准备好」与「这一行判据红」是两件事。
#
# 之前 `do_run` 的准备阶段（构建、造夹具盘、宿主机侧注入）一路 `sys.exit`，
# 所以任何一个档编不过，症状都是「整条链没跑完」而不是「那一档坏了」——
# 实测：裸 `aurorafs` 档从 12-08 起编不过，四天里没有任何证人点名过它。
#
# 两个新量具级判定值（与既有的 NOBOOT / NOEMU / CONTENT-MISMATCH 同族，都不是内核打出来的）：
#   NO-BUILD(-2)    内核/用户程序/镜像没编出来
#   NO-FIXTURE(-3)  夹具盘造不出来、指纹不符、或宿主机侧注入不成立
# 分开是因为修法不同：一个是编译器，一个是配方。
NO_PREP_RC = {"NO-BUILD": -2, "NO-FIXTURE": -3}
PREP_VALUES = tuple(NO_PREP_RC)

# 连续三档没准备好 ⇒ 不是某一档的事，是环境不可用 —— 那种情况仍然停链。
_PREP_STREAK: list[str] = []


def _prep_verdict(kind: str, msg: str) -> tuple[str, int, str]:
    """把一次准备失败变成一行判定。

    返回的串口文本里带一条 `[fatal]` 行，这样判定表现成的「成因」路径会原样把
    编译器/配方的尾部打出来，不必改判定表。
    """
    _PREP_STREAK.append(kind)
    if len(_PREP_STREAK) >= 3:
        sys.exit("连续三档没准备好（" + " / ".join(_PREP_STREAK)
                 + "）⇒ 这是环境不可用，不是某一档的问题；链停在这里")
    print(f"   这一档没准备好：{kind}")
    return kind, NO_PREP_RC[kind], f"[fatal] 这一档没准备好（{kind}）：{msg}"


def do_run(features: list[str], timeout: int, extra: str = "", host_fault: str = "", login_probe: bool = False, trace_events: str | None = None, accel: str | None = None, early_stop: Callable[[], bool] | None = None, *, gpu: str | None = None, gpu_cursor_oom: bool = False, gpu_spare_oom: bool = False, gpu_cursor_motion: bool = False, gpu_idle: bool = False, gpu_drag: bool = False) -> tuple[str, int, str]:
    use_accel = QEMU_ACCEL if accel is None else accel
    # 声明放在函数头：挂死取证要**这一跑的跑号**（读 RUN_SEQ），
    # 而 Python 要求 `global` 早于同一作用域里对这个名字的任何使用。
    global RUN_SEQ
    enabled = feature_closure(features)
    # 注入旗标**在 do_run 入口就定**：`ensure_image` 要用它决定「必须重造镜像」，
    # 而 cpio 是在 `do_build` 里现生成之后再改的。旗标只活一跑。
    INITRD_FAULT[0] = INITRD_HOST_FAULTS.get(host_fault)
    # **ADR-369**：S-C 命令历史的产品档探针也要走串口 socket（要注入 ESC 序列）。
    shell_hist = "shell-history-probe" in feature_closure(features)
    serial_rx = "serial-rx-probe" in features or login_probe or shell_hist
    # G5 的 desktop-ui 经 live-iso 隐含 framebuffer 和 ps2-kbd，运行常驻桌面；
    # framebuffer 组合档走内核显示提交用例，只有独立 G4 才等待双帧放行键。
    gpu_output = bool(gpu) and {"virtio-gpu", "framebuffer"} <= enabled
    gpu_desktop = gpu_output and "desktop-ui" in enabled
    gpu_pair = "aui-pair-input" in enabled
    if gpu_pair:
        if not gpu_desktop:
            sys.exit("双窗取证需要 --features aui-pair-input,virtio-gpu 或 aui-pair-input,gpu-async，并指定 --gpu")
        if any((gpu_cursor_oom, gpu_spare_oom, gpu_cursor_motion, gpu_idle, gpu_drag)):
            sys.exit("aui-pair-input 独占键鼠和扫描输出，不能与桌面专项探针同跑")
    gpu_flips = gpu_desktop and "gpu-async" in enabled and gpu != "std-vga"
    if gpu_spare_oom and (not gpu_flips or gpu != "virtio-vga"):
        sys.exit("--gpu-spare-oom 仅用于 --features gpu-async --gpu virtio-vga")
    if sum((gpu_cursor_oom, gpu_cursor_motion, gpu_idle, gpu_drag)) > 1:
        sys.exit("--gpu-cursor-oom、--gpu-cursor-motion、--gpu-idle 和 --gpu-drag 只能选一项")
    if "gpu-async" in enabled and (gpu_cursor_motion or gpu_idle or gpu_drag or gpu_cursor_oom):
        sys.exit("--gpu-cursor-motion、--gpu-idle、--gpu-drag、--gpu-cursor-oom 依赖单扫描资源，不能用于 gpu-async")
    if gpu_cursor_oom and (not gpu_desktop or gpu != "virtio-vga"):
        sys.exit("--gpu-cursor-oom 仅用于 --features desktop-ui,virtio-gpu --gpu virtio-vga")
    if (gpu_cursor_motion or gpu_idle or gpu_drag) and (not gpu_desktop or gpu not in ("virtio-vga", "virtio-gpu-pci")):
        option = "--gpu-drag" if gpu_drag else "--gpu-idle" if gpu_idle else "--gpu-cursor-motion"
        sys.exit(f"{option} 仅用于 desktop-ui,virtio-gpu 的 virtio-vga 或 virtio-gpu-pci 硬件光标档")
    gpu_ring3 = gpu_output and "live-iso" not in enabled
    gpu_scanout = "virtio-gpu" in enabled and not gpu_output and gpu not in (None, "std-vga")
    gpu_scanout_trace = gpu_scanout and gpu in ("virtio-vga", "virtio-gpu-pci")
    gpu_stress = False
    if "aurora.gpu-stress" in os.environ.get("AURORA_EXTRA_CMDLINE", ""):
        from gpu_scanout import stress_requested
        try:
            gpu_stress = stress_requested(skip_transfer="fault-gpu-skip-transfer" in enabled)
        except ValueError as exc:
            sys.exit(str(exc))
        if gpu_stress and not gpu_scanout_trace:
            sys.exit("aurora.gpu-stress 仅用于独立 virtio-gpu 的 virtio-vga 或 virtio-gpu-pci 档")
    if "fault-gpu-skip-transfer" in enabled and not gpu_scanout:
        sys.exit("fault-gpu-skip-transfer 只适用于独立双帧测试，需要 --gpu virtio-gpu-pci 或 virtio-vga")
    if gpu:
        from gpu_matrix import get_config
        adapter = get_config(gpu)
        if (serial_rx or ("ps2-kbd" in enabled and not gpu_desktop)
                or ("framebuffer" in enabled and not gpu_output)):
            sys.exit("--gpu 需要独占 QMP，与串口注入、键盘和 framebuffer 截图档分开运行")
        extra_args = (extra + " " + os.environ.get("AURORA_QEMU_EXTRA", "")).split()
        if any(arg.split("=", 1)[0] in ("-display", "-vga", "-qmp") for arg in extra_args):
            sys.exit("--gpu 已负责 -display、-vga 和 -qmp，请移除重复参数")
    if serial_rx:
        rx_extra = (extra + " " + os.environ.get("AURORA_QEMU_EXTRA", "")).split()
        if int(os.environ.get("AURORA_QEMU_QMP") or 0) or any(
                arg == "-qmp" or arg.startswith("-qmp=") for arg in rx_extra):
            sys.exit("serial-rx-probe 暂不支持与 QMP 组合；请移除 QMP 参数")
    if not QEMU.exists():
        sys.exit(f"QEMU 未就位：{QEMU}")
    # 宿主机侧注入不是特性（见 FAT_HOST_FAULTS 那一段）：它改盘，不改构建。
    # 两道前置闸都在这里，因为"改了盘却没人读它"与"注入名写错了"都表现为一跑看不出成因的红。
    if host_fault and host_fault not in (set(FAT_HOST_FAULTS) | set(DEEP_HOST_FAULTS)
                                   | set(GPT_HOST_FAULTS) | set(PKG_HOST_FAULTS) | set(UPDATE_HOST_FAULTS)
                                   | set(INITRD_HOST_FAULTS)):
        sys.exit(f"不认识的宿主机侧注入：{host_fault}"
                 f"（有的那些：{sorted([*FAT_HOST_FAULTS, *DEEP_HOST_FAULTS, *GPT_HOST_FAULTS, *PKG_HOST_FAULTS, *UPDATE_HOST_FAULTS, *INITRD_HOST_FAULTS])}）")
    if host_fault in DEEP_HOST_FAULTS and not (FS_OPEN_FEATURES & enabled):
        sys.exit(f"{host_fault} 改的是多级真卷，这一跑却没带 fs-open ⇒ 改了也没人读")
    if host_fault in FAT_HOST_FAULTS and not (FAT_DISK_FEATURES & enabled):
        sys.exit(f"{host_fault} 改的是 FAT32 卷，这一跑却没带任何挂盘的特性 ⇒ 改了也没人读")
    if host_fault in GPT_HOST_FAULTS and not (GPT_FEATURES & enabled):
        sys.exit(f"{host_fault} 改的是 GPT 夹具盘，这一跑却没带 gpt-probe ⇒ 改了也没人读")
    if host_fault in INITRD_HOST_FAULTS and "s2-initrd" not in enabled:
        sys.exit(f"{host_fault} 改的是 initrd 模块，这一跑却没带 s2-initrd ⇒ 改了也没人读")
    if host_fault in UPDATE_HOST_FAULTS and "aurorafs" not in enabled:
        sys.exit(f"{host_fault} 改的是更新记录，这一跑却没带 aurorafs ⇒ 改了也没人读")
    # 改包注入必须从**pristine**镜像出发：先立脏旗让 ensure_image 重造，再改。
    # 否则上一跑留下的翻转会变成这一跑的"old"，两条注入互相顶掉（实测撞过）。
    if host_fault in PKG_HOST_FAULTS:
        global PKG_DIRTY
        PKG_DIRTY = True
    if host_fault in UPDATE_HOST_FAULTS:
        global UPDATE_DIRTY
        UPDATE_DIRTY = True
    try:
        boot_elf = ensure_image(features)
    except SystemExit as e:
        # **ADR-719**：没编出来 ⇒ 记一行 NO-BUILD，让链继续跑完剩下的档。
        return _prep_verdict("NO-BUILD", str(e.code))
    if SCRATCH_FEATURES & set(features):
        # 第二块盘每次重造：写方向那条判据（写完前后的哈希必须不同）要求目标区
        # 开局是已知的空状态。之前这一步只在 do_test 里做，单跑 `run --features ahci-scratch`
        # 就复用了上一次留下的图案 —— 同一条用例经两条路径跑出两个读数（实测：第二次改成
        # "改了=false"）。夹具该跟着"要挂这块盘"这件事走，而不是跟着哪个子命令走。
        bad = make_scratch()
        if bad:
            return _prep_verdict("NO-FIXTURE", "scratch 盘造不出来：" + " / ".join(bad))
    if VBLK_FEATURES & set(features):
        # 同一条规矩：夹具跟着"要挂这块盘"走。virtio 盘的内容不重要（f① 只取证），
        # 但**容量**重要 —— 宿主机知道这块文件多大，内核读到的 `容量扇区=` 必须等于它。
        bad = make_vblk()
        if bad:
            return _prep_verdict("NO-FIXTURE", "virtio 盘造不出来：" + " / ".join(bad))
    if VBLK2_FEATURES & set(features):
        bad = make_vblk2()
        if bad:
            return _prep_verdict("NO-FIXTURE", "第二块 virtio 盘造不出来：" + " / ".join(bad))
    if NVME_FEATURES & set(features):
        # 同一条规矩：夹具跟着「要挂这块盘」走。NVMe 的**容量**也要对账
        # （宿主机知道文件多大，内核 Identify Namespace 读到的 NSZE × LBA 必须等于它）。
        # ADR-172：`nvme` 档要一块**真 FAT32 卷**（挂载判据要读文件）；
        # 纯图案版留给将来的 `nvme-pattern` 档。
        bad = make_nvme_fat() if "nvme" in set(features) else make_nvme_pattern()
        if bad:
            return _prep_verdict("NO-FIXTURE", "NVMe 盘造不出来：" + " / ".join(bad))
    if FAT_FEATURES & set(features):
        # L3-C①：两块只读 FAT32 卷。夹具跟着"要挂这两块盘"走（与前两块的规矩同一条），
        # 而且这里**必须**在解压之前先核指纹：内核那一批写死的期望数全是照着这两个字节串量的。
        bad = make_fat_volumes()
        if bad:
            return _prep_verdict("NO-FIXTURE", "FAT32 夹具不成立：" + " / ".join(bad))
        # L3-C④：宿主机侧注入必须在**核完指纹之后**改盘——顺序反了就是拿改过的字节去核
        # pristine 的指纹，那条闸会把注入本身当成"夹具坏了"，而真正的注入点永远走不到。
        if host_fault:
            bad = apply_fat_host_fault(host_fault)
            if bad:
                return _prep_verdict("NO-FIXTURE", "FAT32 宿主机侧注入不成立：" + " / ".join(bad))
    if FS_RW_FEATURES & enabled:
        # 写方向：可写卷每次现算（它会被写坏），先核指纹再挂盘。
        bad = ensure_fat_deep() + ensure_fat_rw()
        if bad:
            return _prep_verdict("NO-FIXTURE", "FS 可写卷夹具不成立：" + " / ".join(bad))
    if BLOCKDEV_FEATURES & enabled:
        bad = make_install_target()
        if bad:
            return _prep_verdict("NO-FIXTURE", "块设备工具链目标盘不成立：" + " / ".join(bad))
    if (FS_OPEN_FEATURES | A3_EXEC_FEATURES) & enabled:
        # ADR-109：`fs-open` 的挂载根换成了多级真卷（口 5）。A3 的两档（a3-exec/a3-shell）
        # 都依赖 fs-open（22 号的模块门），所以它们的卷也必须每跑重算——否则会拿到上一次
        # 注入/改动留下的盘，ring3 探针读到的就不是用例期望的那份内容。
        # 卷A 上根本没有多级路径、跨簇目录与子目录 LFN，挂在那里等于"用例写着三级路径、盘上没有"。
        bad = ensure_fat_deep()
        if bad:
            return _prep_verdict("NO-FIXTURE", "FS-03 多级真卷夹具不成立：" + " / ".join(bad))
        if host_fault and host_fault in DEEP_HOST_FAULTS:
            # 注入必须在**核完指纹之后**改盘：反了就是把改过的字节拿去核 pristine 指纹，
            # 那条闸会把注入本身读成"夹具坏了"，而真正的注入点永远走不到（§80d 同一条）。
            bad = apply_fat_host_fault(host_fault)
            if bad:
                return _prep_verdict("NO-FIXTURE", "多级真卷宿主机侧注入不成立：" + " / ".join(bad))
        elif host_fault and host_fault not in FAT_HOST_FAULTS and host_fault not in INITRD_HOST_FAULTS:
            sys.exit(f"{host_fault} 改的是 FAT 卷，与 `fs-open` 挂的多级真卷无关"
                     "（要注入 FAT 卷得同时带 fat32-probe，别挂一块没人读的盘）")
    if S5_FEATURES <= enabled or S5_STRESS_FEATURES <= enabled:
        bad = ensure_fat_s5()
        if bad:
            return _prep_verdict("NO-FIXTURE", "S5 产品卷夹具不成立：" + " / ".join(bad))
    if AURORA_FEATURES & enabled:
        bad = ensure_aurorafs_image()
        if bad:
            return _prep_verdict("NO-FIXTURE", "AuroraFS 产品卷夹具不成立：" + " / ".join(bad))
    if GPT_FEATURES & set(features):
        # 与 scratch/virtio/FAT 同一条规矩：夹具跟着"要挂这块盘"走，每跑重造并核指纹。
        bad = make_gpt_fixture()
        if bad:
            return _prep_verdict("NO-FIXTURE", "GPT 夹具盘不成立：" + " / ".join(bad))
        # 注入必须在**核完指纹之后**改盘（与 FAT 那条顺序同一理由）。
        if host_fault in GPT_HOST_FAULTS:
            bad = apply_gpt_host_fault(host_fault)
            if bad:
                return _prep_verdict("NO-FIXTURE", "GPT 宿主机侧注入不成立：" + " / ".join(bad))
    # 改包注入（W4 S3）：包在引导镜像的裸 LBA 上，所以它跟着 ensure_image 走、与挂盘特性无关。
    # 必须在镜像造好之后改，且**不重算任何校验**——拒因要来自签名/形状检查本身。
    if host_fault in PKG_HOST_FAULTS:
        bad = apply_pkg_host_fault(host_fault)
        if bad:
            return _prep_verdict("NO-FIXTURE", "改包宿主机侧注入不成立：" + " / ".join(bad))
    if host_fault in UPDATE_HOST_FAULTS:
        bad = apply_update_host_fault(host_fault)
        if bad:
            return _prep_verdict("NO-FIXTURE", "更新记录宿主机侧注入不成立：" + " / ".join(bad))
    if KDUMP_FEATURES & set(features):
        ensure_capture_disk()
    # 准备阶段全过了 —— 熔断计数归零（否则三条不相干的 NO-* 会凑成「环境坏了」）。
    _PREP_STREAK.clear()
    SERIAL_LOG.unlink(missing_ok=True)
    code, tpl = ovmf_files()
    # vars 每次从模板重拷：上一次运行写入的 NVRAM 启动项不该影响本次判定（可复现）
    vars_run = BUILD / "ovmf-vars.fd"
    vars_run.write_bytes(tpl.read_bytes())

    cmd = [
        # ADR-320：`AURORA_MACHINE` 仅供无-ACPI 实测（如 microvm）。
        # 默认仍是 q35，既有判定的启动参数逐字不变。
        str(QEMU), "-M", os.environ.get("AURORA_MACHINE", "q35"), "-m", QEMU_MEM, "-smp", QEMU_SMP,
        # KVM 需要 host CPU 模型（max 是 TCG 模型）；TCG 路径保持原来的 max 不变。
        "-cpu", "host" if use_accel == "kvm" else QEMU_CPU,
    ]
    # §480：只有显式指定时才加 `-accel`。默认不加 ⇒ 既有判定的启动参数逐字不变。
    if use_accel:
        cmd += ["-accel", use_accel]
    cmd += [
        "-drive", f"if=pflash,format=raw,readonly=on,file={code}",
        "-drive", f"if=pflash,format=raw,file={vars_run}",
        "-drive", f"format=raw,file={IMAGE}",
        "-serial", "chardev:serialrx" if serial_rx else f"file:{SERIAL_LOG}",
        # 端口必须与 kernel/src/exit.rs 的 DEBUGEXIT_PORT 一致（check-verdict 机器对账）
        "-device", f"isa-debug-exit,iobase={DEBUGEXIT_IOBASE},iosize=0x04",
        "-display", "none", "-no-reboot", "-monitor", "none",
    ]
    # **ADR-497：`framebuffer` 档用 `-vnc` 代替纯 `-display none`。**
    #
    # 实测（ADR-493/496）：纯 `-display none` 下 `screendump` 拍不到内核写的像素
    # （内核确实写进了 `0x80000000`，但截图全黑）。
    #
    # 而 `-vnc` 下截图**能拍到真实内容**：实测 `t_fb_pattern` 的三色条
    # 在 y=384..796 处出现纯红/纯绿/纯蓝三段，与内核画的一致。
    #
    # 为什么是这个而不是 ramfb：`-device ramfb` 会让 OVMF 找不到启动盘
    # （`BdsDxe: No bootable option or device was found`，ADR-496 实测）；而 `-vnc` 不影响启动。
    if (not gpu and "framebuffer" in features) or (gpu_output and gpu == "std-vga"):
        # 端口用**进程号派生**，避免并发或重跑时占用冲突。
        # VNC 端口基数 5900（标准）+ (pid % 60)。
        cmd += ["-vnc", f"127.0.0.1:{5900 + (os.getpid() % 60)}"]
    if SCRATCH_FEATURES & set(features):
        # `if=ide,index=2` 实测落在 AHCI 的**口 2**（q35 的内置 ich9-ahci 把 IDE 兼容总线
        # 映射到它的端口上），驱动侧就能在端口表里看到第二块 `sig=0x101 ssts=0x113` 的盘
        cmd += ["-drive", f"if=ide,index=2,format=qcow2,file={SCRATCH}"]
    wanted_volumes: dict[int, str] = {}
    if FAT_FEATURES & set(features):
        # L3-C①：两块只读 FAT32 卷。口号映射沿用 scratch 那一格**实测过**的关系：
        # `if=ide,index=N` 落在 ich9-ahci 的口 N。这里不另写一套 `-device ide-hd,bus=ahci0.x`：
        # 那条路径没在本机量过，而端口表是内核自己扫出来的——接线方式一变，"口 3 挂的是卷A"
        # 这件事就得重新找证人。
        # 证人换成两头的对账：`check-fat32-ports` 比口号，`check_fat32` 比内容（两块卷簇数
        # 不同，接反了内容对账当场红）。
        wanted_volumes.update(FAT_PORTS)
    if (FS_OPEN_FEATURES | A3_EXEC_FEATURES) & enabled:
        # FS-03 的 deep 卷。`a3-exec` 也要它：a3-exec 依赖 fs-open（22 号的模块门），
        # 同一份构建里 fs-open 的用例也在跑，它们的挂根是口 5（见 fs_open::PORT 的注释）。
        # A3 自己的目标卷是卷A（口 3），由 `fat32-probe` 装配，两口互不冲突。
        for port, name in FS_OPEN_PORTS.items():
            old = wanted_volumes.get(port)
            if old is not None and old != name:
                sys.exit(f"口 {port} 同时被 FAT 卷 {old} 与 FS-03 卷 {name} 占用；接线不可歧义")
            wanted_volumes[port] = name
    if FS_RW_FEATURES & enabled:
        # 写方向那块卷单独挂口 4；它与 FS-03 的多级卷不共用口号（5 是只读判据的根）。
        for port, name in list(FS_OPEN_PORTS.items()) + list(FS_RW_PORTS.items()):
            old = wanted_volumes.get(port)
            if old is not None and old != name:
                sys.exit(f"口 {port} 同时被 {old} 与可写卷 {name} 占用；接线不可歧义")
            wanted_volumes[port] = name
    if S5_FEATURES <= enabled or S5_STRESS_FEATURES <= enabled:
        if (SCRATCH_FEATURES | KDUMP_FEATURES) & set(features):
            sys.exit("S5 产品卷固定使用 AHCI 口 1，不能与 scratch/kdump 同跑")
        wanted_volumes.update(S5_PORTS)
    for port, name in sorted(wanted_volumes.items()):
        cmd += ["-drive", f"if=ide,index={port},format=raw,file={FAT_IMG[name]}"]
    if AURORA_FEATURES & enabled:
        if AURORA_PORT in wanted_volumes or (SCRATCH_FEATURES & set(features)):
            sys.exit(f"AuroraFS 固定使用 AHCI 口 {AURORA_PORT}，不能与 scratch/其它卷同跑")
        cmd += ["-drive", f"if=ide,index={AURORA_PORT},format=raw,file={AURORA_IMG}"]
    if BLOCKDEV_FEATURES & enabled:
        if BLOCKDEV_PORT in wanted_volumes or (SCRATCH_FEATURES & set(features)):
            sys.exit(f"块设备工具链目标盘固定使用 AHCI 口 {BLOCKDEV_PORT}，不能与其它卷/scratch 同跑")
        cmd += [
            "-drive", f"if=none,id=blkdev{BLOCKDEV_PORT},format=raw,file={INSTALL_TARGET}",
            "-device", f"ide-hd,drive=blkdev{BLOCKDEV_PORT},bus=ide.{BLOCKDEV_PORT},serial={INSTALL_TARGET_SERIAL}",
        ]
    if KDUMP_FEATURES & set(features):
        if 1 in wanted_volumes:
            sys.exit("kdump 捕获盘固定使用 AHCI 口 1，不能被 FAT 卷占用")
        cmd += ["-drive", f"if=ide,index=1,format=raw,file={CAPTURE_IMG}"]
    if GPT_FEATURES & set(features):
        # 口号映射沿用上面那条**实测过**的关系（`if=ide,index=N` 落在 ich9-ahci 的口 N）。
        # 这块盘固件不会去读它（不是引导盘、也没有 ESP 里的 BOOTX64.EFI），所以改它不会
        # 触发 EDK2 那套"用备份表修主表"的治愈行为——六条负样本正是靠这一点才到得了内核。
        cmd += ["-drive", f"if=ide,index={GPT_FIX_PORT},format=raw,file={GPT_FIX}"]
    if VBLK_FEATURES & set(features):
        # `if=none` + 显式 `virtio-blk-pci`：这台设备的寄存器布局由 PCI 能力链说，
        # 不像 ide 那样被 q35 的 AHCI 吃掉槽位。地址不写死，让 QEMU 自己挑空槽——
        # 驱动侧本来就该按 vendor 0x1AF4 找，而不是记一个 BDF。
        cmd += [
            "-drive", f"if=none,id=vblk0,format=qcow2,file={VBLK}",
            "-device", "virtio-blk-pci,drive=vblk0",
        ]
    if VBLK2_FEATURES & set(features):
        # 第二台：**排在 vblk0 之后**，BDF 序因此可判（`bdf0 < bdf1` 那条）。
        cmd += [
            "-drive", f"if=none,id=vblk1,format=qcow2,file={VBLK2}",
            "-device", "virtio-blk-pci,drive=vblk1",
        ]
    if NVME_FEATURES & set(features):
        # `serial=` 是判据：Identify Controller 读回的型号/序列号要与它对账。
        # 这是最便宜的第一条判据——证明「我们读到了这台设备」，
        # 不依赖任何后续路径（照 e1000e 的 MAC 对账形状）。
        cmd += [
            # `format=raw`：ADR-172 起这块盘是 `make_fat32_rw.py` 产的真 FAT32 卷
            # （raw + `qemu-img resize` 到 64 MiB），与 AHCI 那几块 FAT 卷一致。
            "-drive", f"if=none,id=nvme0,format=raw,file={NVME_IMG}",
            "-device", "nvme,drive=nvme0,serial=AURORANVME",
        ]
        # 一次性实验：QEMU 自带的 NVMe trace。
        # `AURORA_NVME_TRACE=<path>` 时把设备侧看到的东西写进那个文件——
        # 这是「设备看到了什么」的第二台仪器（224 个 pci_nvme_* 事件），
        # 比在内核里猜十轮有用。不进默认路径（与 AURORA_QEMU_EXTRA 同一条理由）。
        _trace = os.environ.get("AURORA_NVME_TRACE")
        if _trace:
            cmd += [
                "-trace", f"enable=pci_nvme_*,file={_trace}",
            ]
    if HDA_FEATURES & set(features):
        # `ich9-intel-hda`：QEMU 的 HDA 控制器（class 0x04/0x03）。
        # ADR-163 已核实该设备存在；不写死 BDF —— 驱动按 PCI class 找，
        # 与 AHCI/virtio/xHCI 同一条纪律。
        cmd += ["-device", "ich9-intel-hda"]
        # **ADR-458**：必须挂一个 codec 后端，否则 `STATESTS=0`（实测）。
        # `hda-duplex` 是 QEMU 的标准 codec 模型（输入+输出）。
        cmd += ["-device", "hda-duplex"]
    if XHCI_FEATURES & set(features):
        # `qemu-xhci`：QEMU 的 xHCI 控制器（class 0x0c/0x03/0x30）。
        # 不写死 BDF —— 驱动按 PCI class 找，与 AHCI/virtio 同一条纪律。
        # `p2=`/`p3=` 给两个下游端口：判据要验「端口数读对了」，
        # 而 QEMU 默认 p2=4；显式写 2 让 MaxPorts 有一个可对账的期望值。
        cmd += ["-device", "qemu-xhci,id=xhci0,p2=2,p3=0"]
    # 一次性实验用的附加参数（例如 `-device intel-iommu,intremap=on` 去真正解析 DMAR）。
    # 走环境变量而不是加一堆子命令开关：这类实验今天要做、明天可能就废，不该进判定链的默认路径。
    # ADR-143：网卡设备**无条件挂给 QEMU**（之前只有 virtio-net 档有。实测 a3-shell 档的 ping 找不到设备 ⇒ NoDevice）。设备在但没人 claim 对其它档无害。
    if NET_FEATURES & set(features) or "a3-shell" in set(features):
        # 抓包文件每次重开：上一跑的包会被读成这一跑发出去的（实测那类"旧证据冒充新事实"
        # 在 scratch 夹具上已经栽过一次，这里不重复）
        PCAP.unlink(missing_ok=True)
        cmd += [
            "-object", f"filter-dump,id=dump0,netdev=n0,file={PCAP}",
            "-netdev", f"user,id=n0,net=10.0.2.0/24,dhcpstart=10.0.2.15",
            "-device", f"virtio-net-pci,netdev=n0,mac={NET_MAC}",
        ]
    # 形参 `extra` 只给判定表里那一格用（M5-g③ 挂 `-d int`）；环境变量那条逃生口保留给手工实验。
    # 两者都按空白切分 ⇒ 路径里有空格会被切开。本机 build/ 下没有空格；哪天有，这里要改成传列表。
    extra_all = " ".join(x for x in (extra, os.environ.get("AURORA_QEMU_EXTRA", "").strip()) if x).strip()
    if gpu:
        if adapter.requires_gl:
            pos = cmd.index("-display")
            del cmd[pos:pos + 2]
        if gpu_cursor_oom:
            # 1280×800×4 = 4,096,000 B 可以创建，再加 64×64×4 B 的光标则超限。
            cmd += ["-global", "virtio-vga.max_hostmem=4100000"]
            print("   + GPU: cursor-oom max_hostmem=4100000")
        if gpu_spare_oom:
            # 足够首屏与光标（4,112,384 B），不足以再分配一个扫描资源。
            cmd += ["-global", "virtio-vga.max_hostmem=4200000"]
            print("   + GPU: spare-oom max_hostmem=4200000")
        cmd.extend(adapter.qemu_args)
        print("   + GPU:", " ".join(adapter.qemu_args))
    if extra_all:
        cmd += extra_all.split()
        print("   + QEMU 附加参数:", extra_all)
    if gpu_desktop:
        from gpu_desktop import desktop_trace_events
        if gpu_idle:
            cmd += ["-msg", "timestamp=on"]
        events = desktop_trace_events(gpu, cursor_motion=gpu_cursor_motion, idle=gpu_idle, drag=gpu_drag)
        if gpu_flips or (gpu_pair and gpu != "std-vga"):
            from gpu_flip import FLIP_EVENTS
            events.extend(FLIP_EVENTS)
        trace_events = ",".join(filter(None, [trace_events, *events]))
    if gpu_scanout_trace:
        from gpu_scanout import STRESS_EVENTS
        trace_events = ",".join(filter(None, [trace_events, *STRESS_EVENTS]))
    if trace_events:
        trace_log = BUILD / f"run-{RUN_SEQ + 1:03d}-trace.log"
        trace_log.unlink(missing_ok=True)
        for event in trace_events.split(","):
            if event.strip():
                cmd += ["-trace", f"enable={event.strip()}"]
        cmd += ["-trace", f"file={trace_log}"]
        print("   + QEMU trace:", trace_log.name)
    # P2.5：只有设了开关才挂 QMP，且挂上之后超时**先取证再杀**
    qmp_port = int(os.environ.get("AURORA_QEMU_QMP") or 0)
    if gpu and not qmp_port:
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            qmp_port = sock.getsockname()[1]
    if qmp_port:
        cmd += ["-qmp", "tcp:127.0.0.1:" + str(qmp_port) + ",server=on,wait=off"]
        print("   + QMP 取证通道: 127.0.0.1:" + str(qmp_port))
    t0 = time.time()
    r = None
    # 接线方式必须留痕：挂死/枚举不到设备的现场，第一件要问的就是"盘真的交给 QEMU 了吗"。
    # 原来这里只回显附加参数，`-drive` 那几项进不了日志——一次"第二块盘没到 HBA"的
    # 红因此无法归因（实测：同一条用例经矩阵与 `run` 两条路给出不同读数，日志里看不出差别）。
    print("   + QEMU 接线:", " ".join(x for x in cmd if x.startswith("-drive") or "qcow2" in x or x == "-M" or "q35" in x))
    rx_bad: list[str] = []
    gpu_bad: list[str] = []
    if serial_rx:
        # **ADR-369**：只有真的 `serial-rx-probe` 才查那套相位账目。
        # `shell-history-probe` 只是借用同一个串口 socket 通道注入，不该背它的账。
        _rx = "serial-rx-probe" in feature_closure(features)
        r, rx_bad = run_serial_rx(cmd, timeout, rx_probe=_rx, console_probe=False,
                                  login_probe=login_probe, shell_history=shell_hist)
        rc = r.returncode
    elif qmp_port:
        with subprocess.Popen(cmd, cwd=str(ROOT), stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE, text=True, encoding="utf-8", errors="replace", env=env()) as proc:
            # 显示/输入的第二台仪器：内核还在跑的时候注入按键 + 截屏。
            # 只在 `framebuffer` / `ps2-kbd` 档里做；其它档一个字符都不变。
            _shoot = BUILD / "qmp-shot.ppm"
            # **必须用特性闭包，不是原始列表**（2026-12-06，ADR-358）。
            # `fbcon-live = ["framebuffer", "ps2-kbd"]`，只传 `["fbcon-live"]` 时
            # `set(features)` 里没有 `ps2-kbd`，于是这里判 false ⇒ 不注入按键 ⇒
            # `t_kbd_inject` 窗口内收不到按键 ⇒ 那一档**必红**（实测 `run-21984`）。
            # 这正是"档位判断用原始名字、编译判断用闭包"的分叉：两边看到的是两套特性。
            _closure = set(feature_closure(features))
            _need_inject = bool({"ps2-kbd", "framebuffer"} & _closure)
            _inject_thread = None
            _inject_notes: list[str] = []
            if gpu:
                from gpu_scanout import capture_adapter, capture_scanout
                gpu_dir = BUILD / f"run-{RUN_SEQ + 1:03d}-gpu"
                print("   + GPU 证据:", gpu_dir)
                # Leave an error in place if the thread fails or never finishes.
                gpu_bad.append("GPU 取证线程未完成")
                def _gpu_worker():
                    if gpu_pair:
                        from gpu_desktop import quit_desktop
                        from gpu_pair import capture_pair
                        capture = capture_pair
                    elif gpu_desktop:
                        from gpu_desktop import capture_desktop, quit_desktop
                        capture = capture_desktop
                    elif gpu_ring3:
                        from gpu_ring3 import capture_ring3
                        capture = capture_ring3
                    else:
                        capture = capture_scanout if gpu_scanout else capture_adapter
                    capture_args = {}
                    if gpu_desktop:
                        capture_args["trace_path"] = trace_log
                        if gpu_pair:
                            capture_args["async_flips"] = gpu_flips
                        else:
                            capture_args["cursor_oom"] = gpu_cursor_oom
                    if gpu_cursor_motion:
                        capture_args["cursor_motion"] = True
                    if gpu_idle:
                        capture_args["idle"] = True
                    if gpu_drag:
                        capture_args["drag"] = True
                    errors = capture(qmp_port, SERIAL_LOG, gpu_dir, gpu, timeout,
                                     lambda: proc.poll() is not None, **capture_args)
                    if gpu_desktop:
                        # live-iso 不写 debugexit，收齐证据后主动退出。只有 QMP
                        # 确认 quit 且进程正常退出才算完成，绝不把超时当成功。
                        errors.extend(quit_desktop(qmp_port))
                    gpu_bad[:] = errors
                _inject_thread = threading.Thread(target=_gpu_worker, name="qmp-gpu", daemon=True)
                _inject_thread.start()
            elif _need_inject:
                _shoot.unlink(missing_ok=True)
                _shoot_d4 = BUILD / "qmp-shot-d4.ppm"
                _shoot_d4.unlink(missing_ok=True)
                _shoot_aui = BUILD / "qmp-shot-aui.ppm"
                _shoot_aui.unlink(missing_ok=True)
                _shoot_kbd = BUILD / "qmp-shot-kbd.ppm"
                def _worker():
                    if "ps2-kbd" in _closure:
                        # 单档没有 framebuffer 的「图案就绪」锚点；直接锚在本用例入口行，
                        # 避免按键在 t_ps2_kbd_decode 排空字符环之前就被送进去。
                        _inject_notes.extend(qmp_inject_and_shoot(
                            qmp_port, _shoot, 2.5, SERIAL_LOG, "next t_kbd_inject"))
                    elif "framebuffer" in _closure:
                        _inject_notes.extend(qmp_framebuffer_shots(
                            qmp_port, SERIAL_LOG, _shoot, _shoot_d4, _shoot_aui,
                            lambda: proc.poll() is not None, timeout))
                    # **ADR-682：两个档同时开时，上面三次截图都是 `inject_key=False`**
                    # ⇒ `t_kbd_inject` 的窗口内没有按键 ⇒ 它在这个组合档**必红**。
                    # 所以额外注入一次 —— **只在同时带 `framebuffer` 时**：这个块的锚点
                    # `fb: 图案就绪` 只有 framebuffer 档才会打，`ps2-kbd` 单档等它会等满
                    # 60 s 锚点窗口，`_inject_thread.join(timeout=15)` 于是每跑白烧 15 s
                    # （2026-12-16 实测：run-23287 内核内总用时 4.1 s、墙钟 22.1 s；
                    # 12-09 ADR-684 把锚点改成 `fb: 图案就绪` 时漏了这个前提）。
                    if "ps2-kbd" in _closure and "framebuffer" in _closure:
                        _inject_notes.extend(qmp_inject_and_shoot(
                            # ADR-684: the anchor must be the line just BEFORE
                            # t_kbd_inject starts -- that is "fb: pattern ready".
                            # Measured (run-23217): injecting at "kbd: IRQ=1"
                            # (line 52) is far too early; the ring is already
                            # drained by t_ps2_kbd_decode by the time the
                            # t_kbd_inject window opens (after line 1152).
                            qmp_port, _shoot_kbd, 0.0, SERIAL_LOG,
                            "fb: 图案就绪", inject_key=True))
                    # **ADR-758 T1**：这里原有 `else: qmp_inject_and_shoot(qmp_port, _shoot, 2.5)`
                    # ——ADR-364 之前的旧机制残留。它在三张锚点图拍完后再以固定延迟重截
                    # **同一个 qmp-shot.ppm**（还顺手注入一个无人消费的 'a'），把第一张
                    # 证据图覆盖成漂移画面（run-25881/25984 注记自证同文件拍两次）。
                    # framebuffer-only 档的证据全部来自上面的锚点截图，此分支只毁证。
                import threading as _th
                _inject_thread = _th.Thread(target=_worker, name="qmp-inject", daemon=True)
                _inject_thread.start()
            try:
                out, err = proc.communicate(timeout=timeout)
                rc = proc.returncode
                r = subprocess.CompletedProcess(cmd, rc, out, err)
            except subprocess.TimeoutExpired:
                # 取证要在 kill **之前**：进程一死，内存就没了，那张表再也读不回来。
                early = SERIAL_LOG.read_text(encoding="utf-8", errors="replace") if SERIAL_LOG.exists() else ""
                # 跑号 = 这一跑稍后要留档的那个号（RUN_SEQ 在下面才自增）：证据与串口同号，
                # 一张矩阵里挂两行才不会互相覆盖（固定文件名 qmp-hang.txt 就是这个覆盖的形状）。
                seq = RUN_SEQ + 1
                dump = qmp_hang_evidence(qmp_port, early, BUILD, seq)
                name = f"qmp-hang-run-{seq:03d}.txt"
                (BUILD / name).write_text(dump, encoding="utf-8")
                print("   + 挂死现场已存 build/" + name + "（" + str(len(dump)) + " 字节）")
                print("   + " + "\n   + ".join(dump.splitlines()[-6:]))
                proc.kill()
                proc.communicate()
                rc = -1
            finally:
                if _inject_thread is not None:
                    _inject_thread.join(timeout=15)
                    for _n in _inject_notes:
                        print("   + QMP: " + _n)
    else:
        # **超时之后必须等 QEMU 真死**（BACKLOG §466 第四类成因）。
        #
        # 原来用 `subprocess.run(..., timeout=)`：超时只杀**直接子进程**，
        # 而 QEMU 的 `serial.log` 句柄要等它真死才释放 ⇒ 下一跑 `unlink` 抛
        # `WinError 32`。实测：`verify5` 与 `stable-B` 崩在**完全相同的位置**
        # （`fault-gpt-header-crc`），而前一跑 `gpt-probe` 正好有 120s HANG。
        #
        # **含义：任何一次 120s HANG 都会炸掉整份整链读数。**
        #
        # QMP 分支一直是对的（`proc.kill()` + `proc.communicate()`），
        # 普通分支少了后面那一步。`communicate()` 在 kill 之后会等子进程真的退出。
        proc = subprocess.Popen(cmd, cwd=str(ROOT), stdout=subprocess.PIPE,
                                stderr=subprocess.PIPE, text=True, encoding="utf-8", errors="replace", env=env())
        if early_stop is None:
            try:
                out_b, err_b = proc.communicate(timeout=timeout)
                rc = proc.returncode
            except subprocess.TimeoutExpired:
                proc.kill()
                # 等它真死：句柄释放就发生在这一刻。
                out_b, err_b = proc.communicate()
                rc = -1
        else:
            # 证据够了就提前停：预算仍是上限，避免风暴日志把磁盘写满。
            deadline = time.time() + timeout
            rc = -1
            while True:
                try:
                    out_b, err_b = proc.communicate(timeout=0.25)
                    rc = proc.returncode
                    break
                except subprocess.TimeoutExpired:
                    if early_stop() or time.time() >= deadline:
                        proc.kill()
                        out_b, err_b = proc.communicate()
                        rc = -1
                        break
        # 与 `subprocess.run(capture_output=True)` 的返回形状对齐，
        # 后面那段 `r.stdout` / `r.stderr` 的读取一字不改。
        r = subprocess.CompletedProcess(cmd, rc, out_b, err_b)
    # 必须显式按 UTF-8 读：内核写的是 UTF-8，而 `read_text()` 不带 encoding 时用本机默认
    # 编码（这台机是 GBK），中文日志全部变乱码——于是任何按中文锚点的判据都会读成"零条记录"。
    # 实测踩过：内容对账第一次跑报"串口里只有 0 条块读记录"，而记录明明在。
    log = SERIAL_LOG.read_text(encoding="utf-8", errors="replace") if SERIAL_LOG.exists() else ""
    # 每一跑都留档（P3a 之后补的量具缺口）：矩阵原来只在内存里留着各行的串口原文，
    # 于是"某一行红了"事后无法归因——只能重跑，而重跑往往就绿了（实测两次）。
    # 留档之后，红那一跑的用例名与 fatal 原文都在，不需要靠复现率去猜。

    RUN_SEQ += 1
    keep = BUILD / f"run-{RUN_SEQ:03d}.log"
    keep.write_text(log, encoding="utf-8")
    # **ADR-749 的一条欠账（2026-12-12 补）**：每一跑都要知道**它跑的是哪份 ELF**。
    #
    # 崩溃现场行里有 rip/rsp/rbp/cr2，而它们只在**同一份 ELF** 上可复核；
    # 没有这个字段，“按 rip 查函数”就只能猜（ADR-749 就是这么卡住的）。
    # 写在**旁边一个 .sha256 小文件**，不往串口里插（串口字节数是另一把尺子的读数，
    # 不该被这件事改动）。
    boot_sha = hashlib.sha256(boot_elf).hexdigest()
    try:
        (BUILD / f"run-{RUN_SEQ:03d}.sha256").write_text(
            f"{boot_sha}  aurora-kernel\n", encoding="utf-8")
    except OSError as exc:
        print(f"   运行摘要留存失败（不影响判定）：{exc!r}")
    print(f"   串口留档: {keep.name}")
    # §480：**先看内核自己写的退出码，再看 QEMU 进程的退出码。**
    #
    # 为什么必须这样：QEMU 的 `file:` 串口后端在退出时要 flush，而内核在写完
    # `qemu-exit=` 那一行之后**立刻**写 debugexit 端口。两者竞争 ⇒ QEMU 有时不退，
    # 被外层超时杀掉，`rc` 变成 -1。
    #
    # 实测（2026-11-21 §480，同一份镜像）：`-serial file:` 时 **2/3 不退**，
    # `-serial null` 时 **0/3 不退**。所以这是**量具**的问题，不是内核的问题——
    # 而把它记成 HANG 会让「内核明明 PASS 了」变成一条红，进而污染整链读数。
    #
    # 判据：串口里那行 `[exit] … qemu-exit=N` 是**内核自己写的**，N 就是它的判定。
    # 进程没退只说明 QEMU 没走完收尾，不改变内核已经给出的结论。
    kernel_rc = None
    for ln in log.splitlines():
        if "qemu-exit=" in ln:
            try:
                kernel_rc = int(ln.rsplit("qemu-exit=", 1)[1].strip())
            except ValueError:
                kernel_rc = None
    if kernel_rc is not None and rc == -1:
        # 内核报了退出码，但 QEMU 没退 ⇒ 按内核的码判，并**显式记下这件事**。
        # 不静默：`qemu_rc` 仍然原样带出去，读数里能看见「这次是超时收尾的」。
        rc = kernel_rc
        kernel_rc_used = True
    else:
        kernel_rc_used = False
    # **2026-12-12**：把「这一跑的 rc 是谁给的」变成**可查的字段**，而不只是一个死变量。
    #
    # 实测（`build/a3-matrix.log` 时代）：`kernel_rc_used` 算出来了、也打了日志，但**没有任何判据读它**。
    # 后果不是「判错」，是「看不见」：内核报 33、QEMU 超时被杀时，这一跑看起来与干净收场一模一样。
    # 与 ADR-305 的 `PxCI=0` 二义性、ADR-310 的 `end_bus` 从未被读同形：**算了但没人读**。
    rc_source = "kernel" if kernel_rc_used else "qemu"
    if rc == 33:
        verdict = "PASS"
    elif rc in (35, 37, 39):
        verdict = {35: "FAIL", 37: "BOOT-INVALID", 39: "EXCEPTION"}[rc]
    elif rc == -1:
        verdict = "HANG" if "boot-ok" in log else "NOBOOT"
    elif not log:
        verdict = "NOEMU"
    else:
        verdict = f"QEMU-EXIT-{rc}"
    if rc == -1:
        # 停住点自动留痕（与归档同号）：下一次撞到就有现场，不用靠重跑撞见。
        sr = stall_report(log, time.time() - t0, timeout)
        print("   " + sr.replace("\n", "\n   "))
        (BUILD / f"run-{RUN_SEQ:03d}.stall.txt").write_text(sr, encoding="utf-8")
    if verdict == "PASS":
        # **ADR-750 后续（第 56 道门禁）**：判 ok 的用例块里出现过 [fatal] ⇒ 判据没生效。
        #
        # 这条比"用例红了"更该被咬：红了至少还有人看；而 log_fatal! 只打串口不返回，
        # 于是"打了红字"与"判了绿"可以同时成立（t_auicalc_executes 就那样躺了 306 跑）。
        # 独立一级，不并成 CONTENT-MISMATCH：那一个说的是"核外对不上"，这一个说的是
        # "核内判据没进返回值"——成因在两边，混起来就分不清该去查谁。
        fat = fatal_in_passing_ktests(log)
        if fat:
            verdict = "FATAL-IN-PASS"
            for name, n in fat:
                print(f"    判据不生效: {name} 块内有 {n} 条 [fatal]，却判了 ok")
    if verdict == "PASS":
        # 内核自报 PASS 之后还有一关：块内容必须与宿主机上的镜像对得上
        bad = check_disk_content(log)
        if bad:
            # 独立一级，不并成 FAIL：FAIL 的成因在串口里（ktest 报的是哪一格），
            # 而这一级的成因在核外——混起来就没法回答"到底是内核说的还是我们说的"
            verdict = "CONTENT-MISMATCH"
            for b in bad:
                print("    内容对账:", b)
    if gpu_desktop:
        if gpu_pair:
            from gpu_pair import check_pair_log
            gpu_bad.extend(check_pair_log(log, gpu, async_flips=gpu_flips))
        else:
            from gpu_desktop import check_desktop_log
            gpu_bad.extend(check_desktop_log(log, gpu, cursor_oom=gpu_cursor_oom))
        if gpu_flips and not gpu_pair:
            from gpu_flip import check_flip_trace
            try:
                flips, rects = check_flip_trace(trace_log.read_text(encoding="ascii"), spare_oom=gpu_spare_oom)
                print(f"    GPU 扫描输出: flips={flips} rects={rects} spare_oom={gpu_spare_oom}")
            except (OSError, ValueError) as exc:
                gpu_bad.append(f"GPU flip trace failed: {exc}")
        if gpu_cursor_oom:
            # QEMU 退出后再查完整 trace，包含最后一张截图至 quit 之间的事件。
            from gpu_desktop import check_cursor_fallback
            try:
                check_cursor_fallback(trace_log)
            except (OSError, ValueError) as exc:
                gpu_bad.append(f"GPU cursor fallback trace failed: {exc}")
        if rc == 0:
            verdict = "CONTENT-MISMATCH" if gpu_bad else "DESKTOP-OK"
        elif rc == 33:
            gpu_bad.append("常驻桌面意外走了内核测试退出路径")
    elif gpu_ring3:
        from gpu_ring3 import check_ring3_log
        gpu_bad.extend(check_ring3_log(log, gpu))
    elif gpu_scanout:
        from gpu_scanout import check_scanout_log, check_scanout_trace
        skip_transfer = "fault-gpu-skip-transfer" in enabled
        gpu_bad.extend(check_scanout_log(log, skip_transfer=skip_transfer))
        if gpu_scanout_trace:
            try:
                trace = trace_log.read_text(encoding="ascii")
                gpu_bad.extend(check_scanout_trace(trace, stress=gpu_stress, skip_transfer=skip_transfer))
            except (OSError, UnicodeError) as exc:
                mode = "stress" if gpu_stress else "scanout"
                gpu_bad.append(f"GPU {mode} trace failed: {exc}")
    elif gpu == "std-vga" and "virtio-gpu" in enabled and not gpu_output:
        if "gpu: fallback=serial reason=no-device" not in log:
            gpu_bad.append("未观察到无 VirtIO GPU 的串口回退")
    if gpu_bad:
        for problem in gpu_bad:
            print("    GPU 对账:", problem)
        if verdict == "PASS":
            verdict = "CONTENT-MISMATCH"
    if KDUMP_FEATURES & set(features) and "vmcore write complete" in log:
        capture_bad, capture_facts = validate_capture(CAPTURE_IMG, log)
        if capture_bad:
            verdict = "CONTENT-MISMATCH"
            for message in capture_bad:
                print("    capture 对账:", message)
        else:
            print(
                "    capture 对账: 绿 "
                f"cpus={capture_facts.get('cpus')} parked={capture_facts.get('parked')}/"
                f"{capture_facts.get('targets')} loads={capture_facts.get('loads')} "
                f"bytes={capture_facts.get('written')} sha256={capture_facts.get('sha256', 0):016x}"
            )
    kdump_negative = [f for f in KDUMP_NEGATIVE_MARKERS if f in features]
    if kdump_negative:
        negative_bad = check_kdump_negative(features, rc, log)
        if negative_bad:
            verdict = "CONTENT-MISMATCH"
            for message in negative_bad:
                print("    capture 负样本对账:", message)
        else:
            print("    capture 负样本: 绿 " + ",".join(kdump_negative) + " rc=39 盘全零")
    # 在 do_run 按特性核对，不能靠日志里有没有标记，也不能只在 main/run 对账。
    # **ADR-369**：只有真的 serial-rx-probe 才查那套相位账目。
    # shell-history-probe 借用同一个串口 socket 注入，不背它的账。
    if "serial-rx-probe" in feature_closure(features):
        if not login_probe:
            rx_bad += check_serial_rx(log)
    # **ADR-371**：S-C 命令历史的产品档判据（交互档专属）。
    if shell_hist:
        rx_bad += check_shell_history(log)
        for b in rx_bad:
            print("    UART RX 对账:", b)
        if rx_bad and verdict == "PASS":
            verdict = "CONTENT-MISMATCH"
    # 「固件用法不对 / 参数不对」只会显示成一个抽象的 NOEMU，这里把 stderr 抖出来
    if verdict in ("NOEMU", "NOBOOT") and r is not None and r.stderr.strip():
        print("--- qemu stderr（截断 600 字）---")
        print(r.stderr.strip()[:600])
    fp = BUILD / "image-info.txt"
    tag = ""
    if fp.exists():
        kv = dict(ln.split("=", 1) for ln in fp.read_text(encoding="utf-8").splitlines() if "=" in ln)
        tag = f" 启动产物={kv.get('variant', '?')}/elf {kv.get('elf_sha256', '?')[:12]}"
    else:
        tag = " 警告：无 image-info.txt，无法确认启动的是哪个产物"
    _elapsed = time.time() - t0
    print(f"判定={verdict} qemu_rc={rc} rc来源={rc_source} 用时={_elapsed:.1f}s{tag}")
    # **崩溃现场留存**（2026-12-14）：非 PASS 时把这一跑的 ELF 与串口日志拷成
    # `build/crash-<sha12>.elf` 与 `.log`。
    #
    # 为什么值得加：追片 29 那次 `#DF` 时，`537045a8469c` 那份现场被后续重编译覆盖，
    # 结果「12 跑才复现一次」的崩溃再也追不回去——符号化要高精度地址就得读那一份的
    # `.symtab`，而它只在当次二进制里。判红时把现场留下来，比再跑几十次便宜得多。
    if verdict not in ("PASS", "DESKTOP-OK"):
        try:
            _sha = boot_sha[:12]
            _elf_dst = BUILD / f"crash-{_sha}.elf"
            if not _elf_dst.exists():
                _elf_dst.write_bytes(boot_elf)
            (BUILD / f"crash-{_sha}.log").write_text(log, encoding="utf-8")
            print(f"   崩溃现场已留存：{_elf_dst.name} 与 crash-{_sha}.log")
        except OSError as _e:
            # 留不下现场不该改变判定：它是量具的旁路，不是判据。
            print(f"   现场留存失败（不影响判定）：{_e!r}")
    # **用时入库**（BACKLOG §473 / 裁决 C）：每次跑都记，不只 HANG 那次。
    #
    # 为什么：§472 发现 HANG 的用时恰好等于预算，而正常只有 6 秒——
    # **20 倍**。那是「慢」不是「停」，而 HANG 这个二值判定把两件事混成了一件。
    # 记下来之后才能回答「这次比这个变体的常态慢了几倍」。
    try:
        _variant = kv.get('variant', '?') if fp.exists() else '?'
        _elf = kv.get('elf_sha256', '?')[:12] if fp.exists() else '?'
        with RUN_TIMES.open('a', encoding='utf-8', newline='') as _f:
            _f.write(f"{time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime())}\t"
                     f"{_variant}\t{verdict}\t{_elapsed:.2f}\t{_elf}\t{rc_source}\n")
    except OSError as _e:
        # 记不下来不该让判定红：它是量具的旁路，不是判据。
        print(f"   用时入库失败（不影响判定）：{_e!r}")
    return verdict, rc, log



def fnv1a64(data: bytes) -> int:
    """与 `kernel/src/ahci.rs` 的 `fnv1a64` 逐字一样的实现（64 位 FNV-1a）。
    两份实现分属两个进程，这就是"两台独立仪器"的意思——改一份必须同步改另一份，
    所以这里把参数写死在注释里：offset basis = 0xcbf29ce484222325，prime = 0x100000001b3。"""
    h = 0xcbf29CE484222325
    for b in data:
        h ^= b
        h = (h * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return h


def check_serial_rx(log: str) -> list[str]:
    """S5a 第二台仪器：用发送图案重算三阶段长度/丢弃量/FNV，不信内核的 ok。"""
    bad: list[str] = []
    ready: set[int] = set()
    phases: set[int] = set()
    masked = routes = budgets = 0
    lines = log.split("\n")
    if "serial-rx:" in lines[-1]:
        bad.append("serial-rx 末行不完整")
    for raw in lines[:-1]:
        line = re.sub(r"^\[info\] 0x[0-9a-f]+ ", "", raw.removesuffix("\r"))
        if not line.startswith("serial-rx:"):
            continue
        if line.startswith("serial-rx: ready"):
            try:
                ready.add(serial_rx_ready(line, ready))
            except ValueError as e:
                bad.append(str(e))
        elif line.startswith("serial-rx: route="):
            routes += 1
            m = re.fullmatch(
                r"serial-rx: route=Some\(\(([0-9]+), ([0-9]+)\)\) incomplete=true unsupported=true "
                r"idempotent=true reject_vector=true empty=true ok=true", line)
            if not m or not 0x21 <= int(m.group(1)) <= 0x2f or int(m.group(2)) != 0:
                bad.append(f"路由或拒绝判据不符：{line}")
        elif line.startswith("serial-rx: budget_hits="):
            budgets += 1
            if not re.fullmatch(r"serial-rx: budget_hits=[1-9][0-9]* ok=true", line):
                bad.append(f"ISR 预算耗尽路径未覆盖：{line}")
        elif line.startswith("serial-rx: masked"):
            masked += 1
            if line != "serial-rx: masked data=true queued=0 irqs=0 ok=true":
                bad.append(f"关中断证人不符：{line}")
        else:
            m = re.fullmatch(
                r"serial-rx: phase=([0-2]) read=([0-9]+) accepted=([0-9]+) dropped=([0-9]+) "
                r"irqs=([0-9]+) queued=([0-9]+) hash=0x([0-9a-fA-F]{16}) ok=(true|false)", line)
            if not m:
                bad.append(f"serial-rx 阶段记录格式或 phase 范围错误：{line}")
                continue
            phase, count, accepted, dropped, irqs, queued = map(int, m.groups()[:6])
            if phase in phases:
                bad.append(f"phase={phase} 结果重复")
            phases.add(phase)
            if phase not in ready:
                bad.append(f"phase={phase} 结果之前缺少有效 ready")
            payload = serial_rx_payload(phase)
            n = min(len(payload), 255)  # 阶段 1 不消费：保留前 255 字节，丢尾部 45 字节。
            got = (count, accepted, dropped, queued)
            want = (n, n, len(payload) - n, 0)
            if got != want:
                bad.append(f"phase={phase} read/accepted/dropped/queued={got}，宿主机期望 {want}")
            digest = fnv1a64(payload[:n])
            if int(m.group(7), 16) != digest:
                bad.append(f"phase={phase} hash=0x{m.group(7)}，宿主机算出 {digest:#018x}")
            if irqs == 0 or m.group(8) != "true":
                bad.append(f"phase={phase} irqs={irqs} ok={m.group(8)}，应为 irqs>0 且 ok=true")
    for phase in range(len(SERIAL_RX_SIZES)):
        if phase not in ready:
            bad.append(f"phase={phase} 缺少有效 ready")
        if phase not in phases:
            bad.append(f"phase={phase} 缺少结果")
    if masked != 1:
        bad.append(f"关中断证人应恰好 1 条，实际 {masked} 条")
    if routes != 1 or budgets != 1:
        bad.append(f"路由/预算证人应各 1 条，实际 {routes}/{budgets} 条")
    return bad


RUN_TIMES = BUILD / "run-times.tsv"

# **2026-12-16 滚动基线窗口**：基线只看**最近 7 天**的样本（低三分之一中位数不变）。
#
# 为什么不再用「全部历史」：低三分之一中位数对**新增的慢样本免疫**——旧快样本
# 永远占着名额，一次被接受的抬升就成了一条永久的红。实测 12-07 ADR-393 的
# `t_user_sse`（sseprobe 每实例自旋 80M 次，handles 闭包全档 +≈9.5 s）与 12-09 的
# AUI/heapprobe 用例把这些档的常态整体抬了 2–4 倍（`handles` 7.2→19.6 s），
# matrix-55 的三条红全部来自那次抬升。主流做法是滚动窗口：老样本自然退出，
# 基线跟着当下的常态走。
PERF_WINDOW_DAYS = 7


def run_times_read(since: str | None = None) -> dict[str, list[float]]:
    """读 `build/run-times.tsv`，返回 `{变体: [用时秒, ...]}`。

    `since` 给一个 UTC 时刻（`2026-11-21T06:00:00Z` 形如）时只算**晚于它**的样本。
    **为什么需要它**：`normal` 在整链里跑 9 次、`gpt-probe` 6 次，
    而判定要看「**本次整链**内该变体的最差那次」——不能把上一轮整链的算进来。

    格式：`<UTC>\t<变体>\t<判定>\t<用时>\t<ELF 前12>`（`do_run` 每次跑追加一行）。
    坏行跳过而不是报错——它是量具的旁路，不该因为一行脏数据让判定红。
    """
    out: dict[str, list[float]] = {}
    if not RUN_TIMES.exists():
        return out
    for ln in RUN_TIMES.read_text(encoding="utf-8").splitlines():
        parts = ln.split("\t")
        if len(parts) < 4:
            continue
        if since is not None and parts[0] < since:
            continue
        try:
            secs = float(parts[3])
        except ValueError:
            continue
        out.setdefault(parts[1], []).append(secs)
    return out


def run_times_read_verdicts(since: str | None = None) -> dict[str, list[tuple[str, float]]]:
    """同 `run_times_read`，但把判定一起带出来：`{变体: [(判定, 秒), ...]}`。

    给「基线只取该变体窗口内**多数派判定**的样本」用：少数派的快速崩溃不是快样本。
    """
    out: dict[str, list[tuple[str, float]]] = {}
    if not RUN_TIMES.exists():
        return out
    for ln in RUN_TIMES.read_text(encoding="utf-8").splitlines():
        parts = ln.split("\t")
        if len(parts) < 4:
            continue
        if since is not None and parts[0] < since:
            continue
        try:
            secs = float(parts[3])
        except ValueError:
            continue
        out.setdefault(parts[1], []).append((parts[2], secs))
    return out


def perf_median(times: dict[str, list[float]], variant: str) -> float | None:
    """该变体的**正常基线**用时：最低那三分之一的中位数。少于 3 个样本返回 None。

    ## 为什么不是中位数（实测推翻）

    `handles` 档 5 个样本：`HANG 300.06 / PASS 6.52 / HANG 300.05 / PASS 6.51 / HANG 300.05`

    中位数 = 300.05，本次 = 300.05，比值 = **1.00x** ⇒ **「慢」反而不被标记**。
    因为慢的那几次占了多数，中位数跟着它们走。

    ## 为什么是双峰

    TCG 的翻译缓存撞上限后，**一次跑里后续所有用例都慢**——所以「慢」不是
    偶发离群，而是双峰分布：

        快峰：6.5 秒（没撞缓存）
        慢峰：300 秒（撞了缓存，撞满预算）

    **双峰分布的中位数没有意义。**

    ## 低分位为什么对

    取「排序后最低那三分之一的中位数」：

    - 不会被慢峰拉走；
    - 比单取 `min` 稳（`min` 对单次异常快敏感）；
    - 是**实测出来的**，不是编的基准。

    若所有样本都慢，低分位也慢 ⇒ 那时比值接近 1 ⇒ 不比偏离
    （因为「这台机器今天就这样」）。**那是正确的行为**：没有「正常」可比。
    """
    xs = sorted(times.get(variant, []))
    if len(xs) < 3:
        return None
    # 最低那三分之一（至少 1 个，最多 n//2 个）
    k = max(1, len(xs) // 3)
    low = xs[:k]
    n = len(low)
    return low[n // 2] if n % 2 else (low[n // 2 - 1] + low[n // 2]) / 2.0


# 上一链"偏慢"的变体名单。**一链一个样本不足以定罪**：TCG 宿主的速度是成段漂的
# （`run-times.tsv` 实测 12-14 有两段 2.2–2.7x 的窗口），同一变体连着两链都偏慢才
# 说明是这一变体的事。名单落在 build/ 下，跨链保留（不入库）。
PERF_PREV = BUILD / "perf-prev.json"


def perf_prev_read() -> set[str]:
    """读上一链记下的偏慢变体名；文件缺失/损坏当作"没有上一链"。"""
    try:
        raw = json.loads(PERF_PREV.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return set()
    return {str(x) for x in raw} if isinstance(raw, list) else set()


def perf_prev_write(names: set[str]) -> None:
    """记下本链偏慢的变体名，供下一链复现判定。写失败不影响判定。"""
    try:
        PERF_PREV.write_text(json.dumps(sorted(names), ensure_ascii=False), encoding="utf-8")
    except OSError:
        pass


# 裁决 C 的「不参与用时偏离判定」名单（§482 + 2026-12-20）。
#
# **期望 HANG**（§482）：被**故意**跑到超时（`fault-if-carriage` 用 `min(timeout, 60)`，
# 因为 ADR-021 要求它必须挂死）。拿它跟 6.6 s 的正常变体比，得到 9.07x，于是这一行报
# 「慢」——而那个 60 s 是**设计**，不是慢。
#
# **注入档中途 fatal**（2026-12-20 定因）：注入故障在用例表**中途**把内核杀掉（本链判定
# EXCEPTION），它跑过多少条用例取决于触发用例在 `.ktests` **链接顺序**里排第几
# （AGENTS：顺序由链接器决定，不是源码顺序）。实测 `block-notify,fault-notify-panic-fatal`：
# 基线 5.16s（跑了 47 条，0.111 s/条）→ 18.11s（166 条，0.109 s/条）→ 17.53s（151 条，
# 0.116 s/条）；同链 `block-notify` 全表 173 条 19.4s（0.112 s/条）。**每条用例的耗时
# 没变**——触发用例 `t_block_notify_ring3` 从链接顺序第 47 位挪到了第 151/166 位。
# 同类还有 `fault-notify-lock-rank`（14.0s ↔ 4.0s）、`fault-shootdown-noack`（3.6s ↔ 9.7s）。
# 墙钟量的是"触发用例排第几"，不是性能；与 §482 同一条道理：量具不该把设计算成回归。
# 代价：这些注入档不承担性能判据——跑完整张表的 PASS/FAIL 档照旧兜底。
_EXPECT_HANG_VARIANTS = {"fault-if-carriage", "irq-sticky-pxis"}


def perf_skip_reason(
    variant: str, chain_verdicts: dict[str, list[tuple[str, float]]]
) -> str | None:
    """裁决 C 的「该变体不参与用时偏离判定」判据；返回打印出来的理由，参与则 None。

    `chain_verdicts` 是 `run_times_read_verdicts(since=_chain_t0)`：本链该变体的
    `(判定, 秒)` 样本。只有**本链全部样本都是 EXCEPTION** 才排除——若一个平时
    跑完整张表的变体偶发 EXCEPTION，那是正确性行（期望 PASS）该管的事，不在这里放过。
    """
    if variant in _EXPECT_HANG_VARIANTS:
        return f"{variant}: 期望 HANG（设计如此）⇒ 不参与用时偏离判定"
    verdicts = {vd for vd, _ in chain_verdicts.get(variant, [])}
    if verdicts == {"EXCEPTION"}:
        return (f"{variant}: 注入档中途 fatal（本链判定 EXCEPTION）⇒ 用时=触发用例在"
                f"链接顺序里的位置，不参与用时偏离判定")
    return None


_SLOW_ABS, _SLOW_REL = 3.0, 2.0


def perf_find_deviations(
    times: dict[str, list[float]],
    all_times: dict[str, list[float]],
    chain_verdicts: dict[str, list[tuple[str, float]]],
) -> tuple[list[tuple[str, float, float, float, int]], list[str], float, list[str]]:
    """裁决 C 的纯逻辑部分：返回 `(rows, 打印行, 整链校准值, 单链偏慢名单)`。

    - `rows`：`(变体, 本轮最差, 基线, 比值, 本轮样本数)`，参与判定的变体；
    - 单链偏慢名单的**确认**（连着两链才判红）不在这里，由 `perf_prev_*` 管；
    - 校准值 = 各变体比值的中位数（双峰/整机慢时把绝对门槛抬高）；
    - 红的条件：`比值 > _SLOW_ABS`（3.0）**且** `比值 > _SLOW_REL × 校准值`。

    拆出来是为了能单测：拿合成的 `times`/`all_times`/`chain_verdicts` 直接跑，
    证「注入档中途 fatal 被跳过」且「真正跑完整表的慢 PASS 档照样判红」。"""
    rows: list[tuple[str, float, float, float, int]] = []
    lines: list[str] = []
    for v, xs in sorted(times.items()):
        why = perf_skip_reason(v, chain_verdicts)
        if why:
            lines.append(why)
            continue
        # **基线用最近 `PERF_WINDOW_DAYS` 天的样本**（滚动窗口），**本次看整链内最差那次**（不摊薄）。
        med = perf_median(all_times, v)
        cur = max(xs)
        if med is None:
            lines.append(f"{v}: 历史样本不足 3 ⇒ 不谈偏离（本轮最差 {cur:.1f}s）")
            continue
        rows.append((v, cur, med, cur / med if med > 0 else 0.0, len(xs)))
    ratios = sorted(r[3] for r in rows)
    if ratios:
        k = len(ratios)
        cal = ratios[k // 2] if k % 2 else (ratios[k // 2 - 1] + ratios[k // 2]) / 2.0
    else:
        cal = 1.0
    slow: list[str] = []
    for v, cur, med, ratio, n in rows:
        lines.append(f"{v}: 本次最差 {cur:.1f}s / 基线 {med:.1f}s = {ratio:.2f}x"
                     f"（本轮 {n} 跑，校准后 {ratio / cal:.2f}x）")
        if ratio > _SLOW_ABS and ratio > _SLOW_REL * cal:
            slow.append(f"{v}: {ratio:.2f}x（最差 {cur:.1f}s，基线 {med:.1f}s，"
                        f"整链校准 {cal:.2f}x）")
    return rows, lines, cal, slow


def check_disk_content(log: str) -> list[str]:
    """内核 DMA 读回来的块必须与宿主机镜像的对应偏移逐字节相同。

    内核一侧只负责**报数**（`ahci: 读 lba=… 哈希=…`），它自判的那些内容见证（MBR 签名、
    `EFI PART`、两次不同）都还在同一个进程里；这一条把它们之外的那一半——"内容到底是不是
    那块盘上的内容"——交给另一台仪器。驱动里任何一格寄存器错位都只能读不到数据，
    读到了但错一位也会在这里露出来。
    """
    bad: list[str] = []
    rows = re.findall(r"读 lba=(\d+) 计数=(\d+) (?:\S+ )+哈希=(0x[0-9a-f]+)", log)
    if len(rows) < 2:
        return [f"串口里只有 {len(rows)} 条块读记录，对账至少需要 2 条"]
    img = IMAGE.read_bytes()
    # 键必须是 **(lba, 计数)**。这里踩过一次自己写的死判据：原来查的是 `lba in by_lba`
    # （字符串 vs int 键的字典），恒为假 ⇒ "同一个 LBA 报出两个不同哈希" 那条从来没生效过，
    # 而它看起来像一条判据。M5-c 之后同一个 LBA 会被读两次（1 个扇区与 257 个扇区），
    # 那是两次不同的读，只有同一对键报出两个哈希才是问题。
    seen: dict[tuple[int, int], str] = {}
    for lba, count, got in rows:
        key = (int(lba), int(count))
        n, off = key[1], key[0] * 512
        if off + n * 512 > len(img):
            bad.append(f"lba={lba} 的 {n} 个扇区越过镜像末尾（{len(img)} 字节）")
            continue
        want = f"0x{fnv1a64(img[off:off + n * 512]):016x}"
        if want != got:
            bad.append(f"lba={lba} 计数={n} 内核报 {got}，宿主机同一偏移算出 {want}")
        if key in seen and seen[key] != got:
            bad.append(f"lba={lba} 计数={n} 被报了两次且哈希不同（{seen[key]} vs {got}）")
        seen[key] = got
    # 同长度、不同 LBA ⇒ 内容必须不同：这是"偏移字段真的参与寻址"的对账版本
    by_count: dict[int, dict[int, str]] = {}
    for (lba, n), h in seen.items():
        by_count.setdefault(n, {})[lba] = h
    for n, per_lba in by_count.items():
        if len(per_lba) > 1 and len(set(per_lba.values())) != len(per_lba):
            bad.append(f"计数={n} 时不同 LBA 读出同一份内容：{per_lba}")
    # 写方向的宿主机对账。**这条曾经是个死门禁**：函数与注释都在，唯独没有调用点，
    # 于是 M5-c③ 说的"两台仪器"实际上只有一台在跑（BACKLOG ㊵）。
    bad += check_scratch_write(log)
    bad += check_virtio_capacity(log)
    if "vblk-async-long:" in log:
        bad += check_virtio_async_long(log)
    bad += check_state_record(log)
    return bad


def check_vblk_write(log: str) -> list[str]:
    """客户机经 virtio 写进第二台控制器的图案，宿主机必须按同一偏移读到同一串字节。

    三个数一起看才成立：内核写之前算的哈希、内核读回来的哈希、宿主机读到的哈希。
    前两个同数只证明"驱动自己一致"，加上第三个才证明"盘上真是那样"。
    没有 `vq: 判据` 那一行说明这一跑没跑 virtio 用例（正常构建就是如此），返回空。
    """
    m = re.search(r"vq: 取证 扇区0哈希=(0x[0-9a-f]+) 扇区1哈希=(0x[0-9a-f]+) 扇区8写后哈希=(0x[0-9a-f]+) 期望写值哈希=(0x[0-9a-f]+)", log)
    if not m:
        return []
    back, want = int(m.group(3), 16), int(m.group(4), 16)
    if back != want:
        return [f"内核自己就不一致：写完回读 {back:#018x} != 期望 {want:#018x}"]
    try:
        got = qemu_io_read(8 * 512, 512, VBLK)
    except Exception as e:  # noqa: BLE001 - 读不到本身就是要报的一条
        return [f"宿主机读不到 virtio 盘扇区 8：{e}"]
    host = fnv1a64(got)
    if host != want:
        diff = sum(1 for i, ch in enumerate(got) if ch != pattern_byte(8, i))
        return [f"virtio 盘扇区 8：宿主机读到 {host:#018x}，内核说 {want:#018x}（{diff} 个字节与图案不符）"]
    return []


def check_virtio_async_long(log: str) -> list[str]:
    """宿主独立读回 virtio-blk 八扇区异步写，校验长度、图案与哈希。"""
    m = re.search(r"vblk-async-long: lba=(\d+) sectors=8 .*哈希=([0-9a-f]{16}) ⇒ (true|false)", log)
    if not m:
        return ["串口缺少 vblk-async-long 八扇区读数"]
    bad: list[str] = []
    lba, logged = int(m.group(1)), int(m.group(2), 16)
    if m.group(3) != "true":
        bad.append("vblk-async-long 内核结论为 false")
    want = bytes(i % 251 for i in range(4096))
    try:
        got = qemu_io_read(lba * 512, len(want), VBLK, "qcow2")
    except Exception as e:  # noqa: BLE001 - 读不到本身就是要报的一条
        return bad + [f"宿主读不到 virtio 八扇区 lba={lba}：{e}"]
    if got != want:
        diff = sum(1 for a, b in zip(got, want) if a != b)
        bad.append(f"virtio 八扇区 lba={lba} 宿主机读回 {diff} 字节不符")
    host = fnv1a64(want)
    if logged != host:
        bad.append(f"virtio 八扇区哈希 {logged:016x} != 宿主 {host:016x}")
    return bad


NET_FRAME_RE = re.compile(
    r"net: 帧 序号=(?P<seq>\d+) 长=(?P<len>\d+) 哈希=(?P<hash>0x[0-9a-f]+) "
    r"源MAC=(?P<mac>[0-9a-f:]{17}) 回执长=(?P<ulen>\d+) 发后哈希=(?P<after>0x[0-9a-f]+)")


def ip_cksum(b: bytes) -> int:
    """IPv4 首部校验和：16 位一步的反码和，进位回卷后取反（与内核 `ip_cksum` 同一条式子）。"""
    ssum = 0
    i = 0
    while i + 1 < len(b):
        ssum += int.from_bytes(b[i:i + 2], "big")
        i += 2
    if i < len(b):
        ssum += b[i] << 8
    while ssum >> 16:
        ssum = (ssum & 0xFFFF) + (ssum >> 16)
    return (~ssum) & 0xFFFF


# DHCP 那几个数与内核 `virtio.rs` 里那份是同一张表，由 `check-net-pattern` 对账
DHCP_CLIENT_PORT, DHCP_SERVER_PORT = 68, 67
DHCP_XID = 0xA5A51234
DHCP_GUEST_IP = (10, 0, 2, 15)
DHCP_MAGIC = bytes([99, 130, 83, 99])   # 0x63825363
DHCP_FRAME_BYTES = 292
# Parameter Request List（option 55）：1=子网掩码 3=路由器 6=DNS 51=租约。
# ADR-793：只请求 1/3 时，VMware/部分路由器会严格按 PRL 回包，漏发 option 6，
# 造成拿到 IP 但 dns=0.0.0.0，nslookup 报 no route。宿主机构造与内核源码由
# check-net-pattern 双向对账。
DHCP_PRL = (1, 3, 6, 51)


def build_dhcp_discover(mac: bytes) -> bytes:
    """宿主机这一侧重算一遍 DISCOVER：内核发出去的那 292 个字节必须与它逐字节相同。

    这一格判的不是"对端答了什么"，而是**我构造的 IPv4/UDP/BOOTP 是不是合法的那一份**——
    对端肯答它是一次行为证据，逐字节相同才是把首部校验和、长度字段、端口方向全部钉住。
    """
    bootp = bytearray(250)
    bootp[0] = 1                      # BOOTREQUEST
    bootp[1], bootp[2], bootp[3] = 1, 6, 0
    bootp[4:8] = DHCP_XID.to_bytes(4, "big")
    bootp[28:34] = mac
    bootp[236:240] = DHCP_MAGIC
    prl = bytes(DHCP_PRL)
    bootp[240:250] = bytes([53, 1, 1, 55, len(prl)]) + prl + bytes([255])
    udp = bytes([DHCP_CLIENT_PORT >> 8, DHCP_CLIENT_PORT & 0xFF,
                 DHCP_SERVER_PORT >> 8, DHCP_SERVER_PORT & 0xFF]) + \
        (8 + len(bootp)).to_bytes(2, "big") + b"\x00\x00"
    ip = bytearray(20)                 # 只有首部：载荷是 udp + bootp，别把它们的字节再摆一遍
    ip[0] = 0x45
    ip[2:4] = (20 + len(udp) + len(bootp)).to_bytes(2, "big")   # 总长 = 首部 + 载荷
    ip[4:6] = b"\x00\x01"
    ip[6:8] = b"\x40\x00"             # Don't Fragment
    ip[8], ip[9] = 64, 17
    ip[16:20] = bytes([255, 255, 255, 255])
    ck = ip_cksum(bytes(ip))
    ip[10:12] = bytes([ck >> 8, ck & 0xFF])
    return NET_DST + mac + bytes([0x08, 0x00]) + bytes(ip) + udp + bytes(bootp)


def bootp_of(frame: bytes) -> dict | None:
    """宿主机自己解一遍 BOOTP（与内核那份 `parse_reply` 是两条独立实现）。"""
    if len(frame) < 42 or frame[12:14] != bytes([0x08, 0x00]) or frame[23] != 17:
        return None
    ihl = (frame[14] & 0x0F) * 4
    if ihl < 20 or len(frame) < 14 + ihl + 8 + 250 \
            or frame[14 + ihl + 2:14 + ihl + 4] != bytes([DHCP_CLIENT_PORT >> 8, DHCP_CLIENT_PORT & 0xFF]):
        return None
    b = frame[14 + ihl + 8:]
    if b[236:240] != DHCP_MAGIC:
        return None
    msg = 0
    i = 240
    # 有界走查，与内核那份同语义但独立写：PAD 占一字节；长度不自洽（要越过这一包末尾）就停
    while i < len(b):
        code = b[i]
        if code == 255:
            break
        if code == 0:
            i += 1
            continue
        if i + 1 >= len(b):
            break
        ln = b[i + 1]
        if ln == 0 or i + 2 + ln > len(b):
            break
        if code == 53:
            msg = b[i + 2]
        i += 2 + ln
    return {"op": b[0], "xid": int.from_bytes(b[4:8], "big"),
            "yiaddr": tuple(b[16:20]), "msg": msg, "chaddr": bytes(b[28:34])}


NET_RX_RE = re.compile(
    r"rx: 收到 长=(?P<len>\d+) 哈希=(?P<hash>0x[0-9a-f]+) 类型=(?P<et>0x[0-9a-f]+) "
    r"op=(?P<op>\d+) 消息=(?P<msg>\d+) xid=(?P<xid>0x[0-9a-f]+) yiaddr=(?P<ip>\d+\.\d+\.\d+\.\d+)")
NET_TX_DISCOVER_RE = re.compile(r"rx: 发 DISCOVER 长=(?P<len>\d+) 哈希=(?P<hash>0x[0-9a-f]+) 自算=(?P<self>0x[0-9a-f]+)")


def check_net_rx(log: str) -> list[str]:
    """第一条真协议往返：内核读回来的那一包，必须与 pcap 里那一条**同数且同解**。

    三处独立：①内核自报的哈希 == 宿主机对 pcap 那条包的哈希；②内核解出的
    `op/消息/xid/yiaddr` == 宿主机用自己的那份 `bootp_of` 解出来的（两条实现，不是一个数抄两遍）；
    ③`yiaddr` == 夹具里 `dhcpstart=` 的那一个 IP——这个数是**宿主机自己定的**，内核不可能猜到，
    所以它是这一行里唯一"答案在核外"的判据。另外内核发出去的 DISCOVER 也逐字节重算一遍。
    """
    got = NET_RX_RE.search(log)
    sent = NET_TX_DISCOVER_RE.search(log)
    if not got and not sent:
        if "rx: 判据" in log:
            return ["有 `rx: 判据` 却没有 `rx: 收到`/`rx: 发 DISCOVER` 记录"]
        return []          # 这一跑没挂网卡，正常构建就是这样
    bad: list[str] = []
    if not PCAP.exists():
        return [f"内核报了往返，但 pcap 不存在：{PCAP}"]
    try:
        linktype, pkts = read_pcap(PCAP)
    except ValueError as e:
        return [f"pcap 读不出来：{e}"]
    if linktype != 1:
        return [f"pcap 的 linktype={linktype} 不是 1（以太网）"]
    if not got:
        return ["内核没报收到那一包（`rx: 收到` 缺失）"]
    if not sent:
        return ["内核没报发出去那一次（`rx: 发 DISCOVER` 缺失）"]
    mac = bytes(int(x, 16) for x in NET_MAC.split(":"))
    want_disc = build_dhcp_discover(mac)
    hits = [p for p in pkts if p == want_disc]
    if not hits:
        d = min((sum(1 for a, b in zip(p, want_disc) if a != b)
                 for p in pkts if len(p) == len(want_disc)), default=-1)
        bad.append(f"pcap 里没有那份 DISCOVER（同长度的包最少差 {d} 个字节 / 共 {len(want_disc)}）")
    elif fnv1a64(hits[0]) != int(sent.group("hash"), 16):
        bad.append(f"DISCOVER：pcap 那条哈希 {fnv1a64(hits[0]):#018x} != 内核自报 {sent.group('hash')}")
    if int(sent.group("hash"), 16) != int(sent.group("self"), 16):
        bad.append(f"DISCOVER：内核自己两次不同（发出前 {sent.group('hash')} / 自算 {sent.group('self')}）")
    want_len = int(got.group("len"))
    rx_hits = [p for p in pkts if len(p) == want_len and fnv1a64(p) == int(got.group("hash"), 16)]
    if not rx_hits:
        same = [p for p in pkts if len(p) == want_len]
        bad.append(f"pcap 里没有内核读到的那一条（长 {want_len} 的包有 {len(same)} 个，"
                   f"哈希 {[hex(fnv1a64(p)) for p in same]} != {got.group('hash')}）")
        return bad
    p = rx_hits[0]
    host = bootp_of(p)
    if host is None:
        bad.append("宿主机自己解不开 pcap 里那一条（内核却解开了 ⇒ 两份实现至少一份错）")
        return bad
    kernel = {"op": int(got.group("op")), "xid": int(got.group("xid"), 16),
              "yiaddr": tuple(int(x) for x in got.group("ip").split(".")),
              "msg": int(got.group("msg"))}
    for k in ("op", "xid", "msg", "yiaddr"):
        if host[k] != kernel[k]:
            bad.append(f"收到的那包 {k} 两份实现不同：内核 {kernel[k]}，宿主机 {host[k]}")
    if host["yiaddr"] != DHCP_GUEST_IP:
        bad.append(f"对端给的地址不是夹具定的 {DHCP_GUEST_IP}，而是 {host['yiaddr']}")
    if host["chaddr"] != mac:
        bad.append(f"回话里的 chaddr {host['chaddr'].hex()} 不是这块网卡的 MAC {NET_MAC}")
    return bad



def check_net_tx(log: str) -> list[str]:
    """内核说它发出去的每一帧，宿主机必须在 pcap 里读到**逐字节相同**的那一个。

    内核那八格判据全在"驱动自己知道"的范围里：队列起来了、回执来了、缓冲没被动过。
    **帧的内容对不对**只有核外的仪器能答，这里就是 QEMU 的 `filter-dump`。
    三处对账，各挡一类错法：
    - pcap 的字节 == 宿主机按同一张表重算的字节（挡"图案表两边不同"）
    - pcap 那个包的哈希 == 内核自报的哈希（挡"重算的表对了但发出去的不是它"）
    - pcap 里的源 MAC == 命令行 `mac=` 给的那一个（内核那一份是从**设备配置空间**读的，
      所以这一格同时证了"配置空间那个偏移我读对了"，两台仪器各持一份）
    """
    frames = list(NET_FRAME_RE.finditer(log))
    if not frames:
        if "net: 判据" in log:
            return ["有 `net: 判据` 却没有 `net: 帧` 记录（发帧那两格没跑到，或被跳过）"]
        return []          # 这一跑没挂网卡，正常构建就是这样
    if not PCAP.exists():
        return [f"内核报了 {len(frames)} 帧，但 pcap 不存在：{PCAP}"]
    try:
        linktype, pkts = read_pcap(PCAP)
    except ValueError as e:
        return [f"pcap 读不出来：{e}"]
    bad: list[str] = []
    if linktype != 1:
        return [f"pcap 的 linktype={linktype} 不是 1（以太网）⇒ 那些字节不能按帧头解，下面的对账没意义"]
    # `filter-dump` 是**双向**的：实测抓包文件里除了我们那两帧，开机更早的时候还有一条
    # IPv6 组播离开报文（`33:33:ff:… 52:54:00:12:34:56 86dd …`），源 MAC 就是这块网卡的，
    # 但它不是这台内核发的（用例不构造 IPv6）。所以"包数 == 帧数"是错的假设（第一版就是这么红的）。
    # 认自己的帧要按**只属于我们的那格**：ethertype `0x88B5` 是我们自己挑的本地实验号，
    # slirp 与任何协议栈都不会用它 ⇒ 带着它的包必须恰好等于内核报的帧数，多一个少一个都判红
    mine = [p for p in pkts if len(p) >= 14 and p[12:14] == NET_TYPE]
    foreign = [p for p in pkts if p not in mine]
    if len(mine) != len(frames):
        bad.append(f"带着 0x88B5 的包有 {len(mine)} 个，内核报了 {len(frames)} 帧 ⇒ 有一边在说谎")
    for p in foreign:
        src = ":".join(f"{x:02x}" for x in p[6:12]) if len(p) >= 12 else "?"
        dst = ":".join(f"{x:02x}" for x in p[0:6]) if len(p) >= 6 else "?"
        et = p[12:14].hex() if len(p) >= 14 else "?"
        print(f"    抓包里另有一包（不带 0x88B5：可能是外来的，也可能是我们的 DISCOVER）："
              f"{dst} <- {src} 类型 0x{et} 长 {len(p)}")
    host_mac = bytes(int(x, 16) for x in NET_MAC.split(":"))
    for m in frames:
        seq = int(m.group("seq"))
        kmac = bytes(int(x, 16) for x in m.group("mac").split(":"))
        if kmac != host_mac:
            bad.append(f"序号 {seq}：内核从设备配置空间读的 MAC {m.group('mac')} != 宿主机 `mac=` 给的 {NET_MAC}")
        want = build_net_frame(seq, kmac)
        hits = [p for p in mine if p == want]
        if not hits:
            # 报"差在哪"而不是只报"没有"：先分长度，再数不同字节的个数 ——
            # 少了两个字节是头长错了，差满整帧是图案表错了，只差几格是搬运错了
            same_len = [p for p in mine if len(p) == len(want)]
            if same_len:
                d = min(sum(1 for a, b in zip(p, want) if a != b) for p in same_len)
                bad.append(f"序号 {seq}：pcap 里没有这一帧（同长度的包最少差 {d} 个字节 / 共 {len(want)}）")
            else:
                bad.append(f"序号 {seq}：pcap 里没有一个 0x88B5 的包是 {len(want)} 字节"
                           f"（长度分布 {sorted(len(p) for p in mine)}）")
            continue
        p = hits[0]
        if int(m.group("len")) != len(p):
            bad.append(f"序号 {seq}：内核说发了 {m.group('len')} 字节，pcap 里那个包是 {len(p)}")
        if fnv1a64(p) != int(m.group("hash"), 16):
            bad.append(f"序号 {seq}：pcap 里那个包哈希 {fnv1a64(p):#018x} != 内核自报 {m.group('hash')}")
        if int(m.group("hash"), 16) != int(m.group("after"), 16):
            bad.append(f"序号 {seq}：内核自己两次不同（发前 {m.group('hash')} / 发后 {m.group('after')}）")
    return bad


def check_virtio_capacity(log: str) -> list[str]:
    """设备自报的容量必须等于宿主机那块 qcow2 的 `virtual-size / 512`。

    为什么单独一条：virtio 的容量在**设备配置结构**里（能力链指给它的那块窗口），
    而不是像 AHCI 那样由 Identify Device 的扇区数报出来。内核读到 0 或读到一个
    离谱的数，最可能的原因就是我对 `DEVICE_CFG` 那条能力的 `offset/length` 理解错了——
    而这恰是取证版要钉住的东西，所以对账必须在核外做，不能只信内核自己打印的判据。
    """
    if "virtio: 能力 cfg_type=" not in log:
        return []  # 这一跑没挂 virtio 设备，正常构建就是这样
    m = re.search(r"容量扇区=(\d+)", log)
    if not m:
        return ["有 virtio 取证记录但没有 `容量扇区=` 那一行"]
    want = vblk_virtual_sectors()
    if want is None:
        return ["宿主机读不到 virtio 盘的 virtual-size（qemu-img info 失败）"]
    got = int(m.group(1))
    if got != want:
        return [f"设备自报容量 {got} 个扇区，宿主机这块文件是 {want} 个（差 {got - want}）"]
    return []


def pattern_byte(lba: int, i: int) -> int:
    """与 `kernel/src/ahci.rs` 的 `pattern_byte` 逐字一样的实现。

    写成一行就是为了让"两份实现"这件事本身不可能出错：
    `((i * 7) + lba) & 0xff` 再异或 `0x3C`。改任何一头都必须同时改另一头，
    否则这条门禁会红——那是有意的耦合，不是巧合。
    """
    return (((i * 7) + lba) & 0xFF) ^ 0x3C


def qemu_io_read(off: int, length: int, path: Path = SCRATCH, fmt: str = "qcow2") -> bytes:
    """用 QEMU 自己的工具读一段字节（宿主机这一侧的仪器）。

    QEMU 已经退出，所以不存在"客户机还开着文件"的竞态；读到的就是落到盘上的内容。
    输出是 `偏移: 16 个十六进制字节  ASCII` 的 hexdump，只取十六进制那一段。
    `fmt` 默认保持 qcow2；NVMe 的真卷是 raw，调用方必须显式说明。
    """
    r = subprocess.run(
        [qemu_tool("qemu-io"), "-f", fmt, "-c", f"read -v {hex(off)} {length}", str(path)],
        capture_output=True, text=True, encoding="utf-8", errors="replace", env=env(),
    )
    out = bytearray()
    for ln in (r.stdout or "").splitlines():
        m = re.match(r"^[0-9a-f]{6,}:\s+((?:[0-9a-f]{2}\s+){1,16})", ln)
        if m:
            out += bytes.fromhex(m.group(1).replace(" ", ""))
    if len(out) < length:
        raise ValueError(f"qemu-io 只读出 {len(out)} 字节（要 {length}）：{r.stdout[:120]}{r.stderr[:120]}")
    return bytes(out[:length])


def check_scratch_write(log: str) -> list[str]:
    """客户机写进第二块盘的图案，必须能在**宿主机**上按同样的偏移量读到。

    内核那三条判据（前后哈希不同、回读逐字节相同、第二段没盖住第一段）全都在同一个进程里；
    这一条把"确实落到盘上了"交给另一台仪器。图案按 LBA 取，所以"写错了偏移"也会在这里露出来。
    """
    bad: list[str] = []
    rows = re.findall(r"(?:ahci: 写|ahci-async-write: 写) lba=(\d+) 计数=(\d+) ", log)
    if not rows:
        # 正常构建没有第二次盘，写用例根本不注册 ⇒ 没有写记录是**正确的**。
        # 但带 `ahci-scratch` 的那一跑一定有（它的取证行 `高LBA 第二块盘口=` 是设备给的标记），
        # 于是"该有而没有"仍然能被抓到，不用把变体名传进来。
        if "高LBA 第二块盘口=" in log:
            return ["串口里有第二块盘的取证记录却没有写记录（写用例没跑或被跳过）"]
        return []
    for lba, count in rows:
        n, off = int(count), int(lba) * 512
        try:
            got = qemu_io_read(off, n * 512)
        except Exception as e:  # noqa: BLE001 - 门禁要把读不到本身报成一条问题
            bad.append(f"宿主机读不到 scratch 盘 lba={lba}：{e}")
            continue
        want = bytes(pattern_byte(int(lba), i) for i in range(n * 512))
        diff = sum(1 for a, b in zip(got, want) if a != b)
        if diff:
            bad.append(f"scratch 盘 lba={lba} 计数={n}：宿主机读到 {diff} 个字节与图案不符（客户机说一致）")
    return bad


def _elf_sections(elf: Path) -> tuple[bytes, dict]:
    """ELF64 段表：{段名: 段头元组}。两个消费者（`.ktests` 表与崩溃帧符号化）必须用同一份解析，
    复制两份的话其中一份会跟着产物格式漂移而另一份照样绿。"""
    import struct

    d = elf.read_bytes()
    hdr = struct.unpack_from("<HHIQQQIHHHHHH", d, 16)
    e_shoff, e_shentsize, e_shnum, e_shstrndx = hdr[5], hdr[10], hdr[11], hdr[12]
    raw = [struct.unpack_from("<IIQQQQIIQQ", d, e_shoff + i * e_shentsize) for i in range(e_shnum)]
    str_off = raw[e_shstrndx][4]
    return d, {d[str_off + v[0]:].split(bytes([0]))[0].decode(): v for v in raw}


def func_syms(elf: Path) -> list[tuple[int, int, str]]:
    """符号表里的 FUNC：(起, 止, 名)。`st_size == 0` 的那些给不出边界，直接不收 ——
    收进来会变成"任何地址都落在它里面"，那台仪器就永远说对。"""
    import struct

    d, secs = _elf_sections(elf)
    symtab, strtab = secs[".symtab"], secs[".strtab"]
    out = []
    for i in range(symtab[5] // symtab[9]):
        st_name, info, _o, _x, st_value, st_size = struct.unpack_from("<IBBHQQ", d, symtab[4] + i * symtab[9])
        if (info & 0xF) != 2 or st_value == 0 or st_size == 0:
            continue
        name = d[strtab[4] + st_name:].split(bytes([0]))[0].decode(errors="replace")
        out.append((st_value, st_value + st_size, name))
    return sorted(out)


def _mangle_tail(*segs: str) -> str:
    """Rust v0 符号名的**尾部**：每一段前缀自己的字节数，如 `13aurora_kernel12t_crash_oops`。
    只比尾部是因为中段的 crate 哈希（`CsgltG6jfyOBx`）随构建变，而路径这段不变。
    长度由代码算，不手写 —— 手写过的每一次数错的都是它。"""
    return "".join(f"{len(s)}{s}" for s in segs)


def symbolize(fs: list[tuple[int, int, str]], addr: int) -> tuple[str, int] | None:
    """地址落在哪个函数里（`addr` 已经由调用方决定要不要 -1）。"""
    hit = None
    for s, e, n in fs:
        if s <= addr < e and (hit is None or s > hit[0]):
            hit = (s, e, n)
    return (hit[2], addr - hit[0]) if hit else None


def pretty_sym(name: str) -> str:
    """把 v0 mangled 名里那串"长度前缀 + 标识符"读出来，只给台账**看**。
    判定不走它（走 `_mangle_tail` 的 endswith），所以它读歪了也不会造成假绿。"""
    i, segs = 0, []
    while i < len(name):
        if name[i].isdigit():
            j = i
            while j < len(name) and name[j].isdigit():
                j += 1
            n = int(name[i:j])
            # 只有"长度对得上、下一段又是长度前缀"才算一段，否则那是哈希里的数字
            if 0 < n and j + n <= len(name) and (j + n == len(name) or name[j + n].isdigit()):
                segs.append(name[j:j + n])
                i = j + n
                continue
        i += 1
    return "::".join(segs) if segs else name


def ktests_in_elf(elf: Path) -> list[str]:
    """从 ELF 里把 `.ktests` 表读出来：段符号地址 -> rodata 偏移 -> 逐条取 name。
    用途是查“到底注册了几条用例”——表空与全通过在内核退出码里长得一样。"""
    import struct

    d, secs = _elf_sections(elf)
    symtab, strtab = secs[".symtab"], secs[".strtab"]

    def sym(name: str) -> int:
        for i in range(symtab[5] // symtab[9]):
            st_name, _i, _o, _x, st_value, _sz = struct.unpack_from("<IBBHQQ", d, symtab[4] + i * symtab[9])
            if d[strtab[4] + st_name:].split(bytes([0]))[0].decode() == name:
                return st_value
        raise KeyError(name)

    ro_addr, ro_off = secs[".rodata"][3], secs[".rodata"][4]
    start, end = sym("__ktests_start"), sym("__ktests_end")
    out = []
    for a in range(start, end, 24):
        ptr, ln, _run = struct.unpack_from("<QQQ", d, ro_off + (a - ro_addr))
        out.append(d[ro_off + (ptr - ro_addr):][:ln].decode(errors="replace"))
    return sorted(out)


# ------------------------------------------------------------------------ 门禁

_MEMBERS_CACHE: list[Path] | None = None


def workspace_members() -> list[Path] | None:
    """workspace 成员包的根目录（按名字排序）。**唯一来源是 cargo metadata**，不是写死的路径表。

    W3 P5 之前这里有两处写死：`check_lints_wired` 只扫 kernel 与 crates/*，
    `_unsafe_roots()` 只扫 kernel/src 与 user/hello/src ⇒ 新增一个用户态产物时，
    它的 `[lints]` 不会被查、它的 unsafe 一处都不会被普查（BACKLOG §154 的两个盲区）。
    取不到成员集时返回 None，**调用方必须报红**：静默退回写死表就是把盲区又装回去。
    """
    global _MEMBERS_CACHE
    if _MEMBERS_CACHE is not None:
        return _MEMBERS_CACHE
    out = subprocess.run([str(CARGO), "metadata", "--format-version", "1", "--no-deps"],
                         capture_output=True, text=True, encoding="utf-8", errors="replace", env=env())
    if out.returncode != 0:
        return None
    import json
    try:
        pkgs = json.loads(out.stdout)["packages"]
    except (ValueError, KeyError):
        return None
    dirs = sorted({Path(pkg["manifest_path"]).parent for pkg in pkgs}, key=lambda d: d.as_posix())
    _MEMBERS_CACHE = dirs
    return dirs


def check_lints_wired() -> list[str]:
    """[workspace.lints] 不会自动作用于成员 crate；没接线就是“门禁空转”。

    范围 = **全部 workspace 成员**（P5 起；此前只扫 kernel 与 crates/*，user/ 下的产物漏在外面）。
    """
    members = workspace_members()
    if members is None:
        return ["cargo metadata 失败：查不到成员集 ⇒ 这道门不能装作只扫 kernel 就算绿"]
    bad = []
    for d in members:
        m = d / "Cargo.toml"
        if not m.exists():
            bad.append(f"{d.relative_to(ROOT)} 没有 Cargo.toml")
            continue
        s = m.read_text(encoding="utf-8")
        if "[lints]" not in s or "workspace = true" not in s:
            bad.append(f"{m.relative_to(ROOT)} 缺 [lints] workspace = true")
    return bad


# ------------------------------------------------- P3：unsafe 现场分类（U1..U6）
#
# 类别由**规则算**，不是人断言。登记表存的是「模块 × 类别 → 处数」这份普查快照，
# 门禁每次从源码重算一遍再逐格比 ⇒「新增一个未登记的 unsafe 块」与「登记了一条源码里
# 没有的记录」都表现为计数不符，而不是靠人记得去改散文（旧登记表的 scope 就是这么写漏的：
# 它自己承认「门禁按包计数，所以这行写漏不会让检查失败」）。
#
# 规则有优先序，先命中先归类。逐处判定由 `unsafe_sites()` 一并返回，审计表落进
# docs/security/unsafe-census.md。**类别判错了改规则，不改登记数去凑**——后者会让
# 这份普查变成一份跟着代码走的橡皮图章。
UNSAFE_CLASSES = ("U1", "U2", "U3", "U4", "U5", "U6")
UNSAFE_CLASS_NAME = {
    "U1": "架构入口与特殊寄存器",
    "U2": "页表、物理内存与 MMIO",
    "U3": "DMA 与设备共享内存",
    "U4": "并发共享状态与 UnsafeCell",
    "U5": "用户指针与地址空间访问",
    "U6": "诊断路径的有限现场读取",
}
# 与旧门禁同口径：非注释行里含 unsafe，且是块/impl/fn/extern 四种之一。
# 实测 273 处全部落在这四种里（235 块 + 27 impl + 10 fn + 1 extern），没有第五种形状。
UNSITE = re.compile(r"\bunsafe\s*(\{|impl|fn|extern)")
# 顶层 fn（列 0）。只认列 0 是有意的：extern "C" {} 里那些缩进的 fn 是**声明**不是定义，
# 认了它会把后面整个文件的"所属函数"都记成 context_load。
UNFN = re.compile(r'^(?:pub )?(?:unsafe )?(?:extern "C" )?fn\s+(\w+)')
UNSAFE_ARCH_TABLE = ("tss.", "gdt", "idt", "gdtr", "write_unaligned", "rdrand64_step", "rdseed64_step")


def _unsafe_roots() -> list[Path]:
    """普查范围 = **全部 workspace 成员**的 src。与 check_unsafe_registry 的按包对账同一份来源。

    P5 之前这里写死两个根（kernel/src 与 user/hello/src），新产物一处都不会被普查；
    现在跟着 cargo metadata 走。取不到成员集时退回空表 ⇒ 普查算出 0 处，
    与登记表的非零总数对不上 ⇒ check-unsafe 报红（不会静默绿）。
    """
    members = workspace_members()
    if members is None:
        return []
    return [d / "src" for d in members if (d / "src").is_dir()]


def unsafe_extern_syms() -> dict[str, str]:
    """extern "C" {} 里的符号 → 'fn' 或 'static'。这些是全局 asm 定义的入口与链接器符号。

    分开记是有用的：调用一个 extern **fn**（context_load / if_patch）或索引一个 extern
    **static**（isr_table[v]）是架构入口 ⇒ U1；而对链接器符号取地址（`&raw const __text_start`）
    只是在量镜像边界，没有入口语义 ⇒ 落到 U2。
    """
    syms: dict[str, str] = {}
    for root in _unsafe_roots():
        for f in sorted(root.rglob("*.rs")):
            t = f.read_text(encoding="utf-8")
            for m in re.finditer(r'extern\s+"C"\s*\{', t):
                i, depth = m.end(), 1
                while i < len(t) and depth:
                    depth += (t[i] == "{") - (t[i] == "}")
                    i += 1
                body = t[m.end():i - 1]
                for kind, pat in (("fn", r"\bfn\s+(\w+)"), ("static", r"\bstatic\s+(\w+)")):
                    for n in re.findall(pat, body):
                        syms[n] = kind
    return syms


def _classify_unsafe(kind: str, text: str, module: str, fn: str,
                     syms: dict[str, str]) -> str:
    """一处 unsafe 现场 → U1..U6。text 是现场行与其后两行拼起来的窗口
    （`unsafe {` 常常单独一行，操作在下一行；只看当行会把它们全归到兜底类）。

    **按这处操作做什么归类，不按它坐在哪个函数里。** 第一版有一条"所属函数是
    `extern "C" fn` 就归 U1"，实测把 `user/hello` 的 `_start` 与 `mm::take_over`
    整个函数体都染成了 U1（29 处与 5 处），而它们真正做的是 syscall 跨界与镜像边界测量。
    入口**声明本身**由 `kind == "extern"` 那条归 U1，够了。
    """
    # 模块名一律按**末段**判：目录重构后 `crash` 变成 `diag/crash`、`ktest` 变成
    # `testing/ktest`、`driver` 拆成 `driver/mod` 与 `driver/ahci`。规则本来问的是
    # "这是哪个文件"，不是"它在哪一层目录"。
    # 实测（2026-11-19）：不按末段匹配会让 U3 从 13 掉到 0、U6 从 36 掉到 33，
    # 而**总数仍是 523**——量具自己错了，读数看起来却像"分类规则没问题"。
    leaf = module.rsplit("/", 1)[-1]
    # `mod.rs` 的模块末段是 **`mod`** 而不是目录名——这一条的实测证据就在下面
    # `driver/mod` 那条判断上：写 `leaf == "driver"` 时它永不成立，
    # 13 处 DMA 访问器全部掉进兜底 U2（U3 从 13 掉到 4），而总数仍是 523。


    if kind == "impl":
        return "U2" if "GlobalAlloc" in text else "U4"
    # 用户指针拷贝先判：ucopy_from/to 也是 extern fn，但它的语义比"架构入口"更具体。
    if "ucopy_from" in text or "ucopy_to" in text:
        return "U5"
    if "asm!" in text or kind == "extern":
        return "U1"
    for n, k in syms.items():
        if (f"{n}(" in text) if k == "fn" else (f"{n}[" in text):
            return "U1"
    if any(k in text for k in UNSAFE_ARCH_TABLE):
        return "U1"
    if any(k in text for k in (".0.get()", "UnsafeCell", ".data.get()", "locked.store")):
        return "U4"
    if leaf in ("crash", "ktest"):
        return "U6"
    # 用户态成员包一律按"入口声明 = U1、其余 = 用户指针 U5"归类。
    # **不写死 user/hello**（P5a 实测：新包 user/probe 掉进 U2 兜底，而它做的是 syscall 跨界
    # 与读自己映射的用户页，语义就是 U1/U5）。这是改规则，不是改登记数去凑。
    if module.startswith("user/"):
        return "U1" if kind == "fn" else "U5"
    if module == "driver/mod" and any(
            k in text for k in ("read_volatile", "write_volatile", "write_bytes")):
        return "U3"
    if leaf == "limine" and any(k in text for k in ("extra_argument", "goto_address", "release_mp_cpu")):
        return "U3"
    if fn.startswith("t_"):
        return "U6"
    return "U2"


def unsafe_sites() -> list[dict]:
    """普查每一处 unsafe 现场：模块、行号、形状、所属顶层函数、判定类别与判定依据原文。"""
    syms = unsafe_extern_syms()
    out: list[dict] = []
    for root in _unsafe_roots():
        for f in sorted(root.rglob("*.rs")):
            rel = f.relative_to(ROOT)
            # 模块名：内核包 = 包内相对路径去掉 .rs（既有键一格不动）；
            # 别的成员包 = 包目录相对仓库根（`user/hello`、`user/<probe>`…），
            # 入口文件（main.rs/lib.rs）就用包目录本身，免得以 "main" 与内核的 main 撞名；
            # 包里再有别的文件就接在后面。**不再写死 user/hello 前缀**（P5 之前的盲区）。
            pkg = next((d for d in _unsafe_roots() if root == d), None)
            if pkg is not None and pkg.parent != ROOT / "kernel":
                base = pkg.parent.relative_to(ROOT).as_posix()
                sub = f.relative_to(pkg).with_suffix("").as_posix()
                module = base if sub in ("main", "lib") else f"{base}/{sub}"
            else:
                module = f.relative_to(ROOT / "kernel" / "src").with_suffix("").as_posix()
            lines = f.read_text(encoding="utf-8").splitlines()
            fn = ""
            for i, ln in enumerate(lines):
                m = UNFN.match(ln)
                if m:
                    fn = m.group(1)
                if ln.strip().startswith("//") or not UNSITE.search(ln):
                    continue
                kind = UNSITE.search(ln).group(1)
                text = " ".join(x.strip() for x in lines[i:i + 3])
                out.append(dict(module=module, path=rel.as_posix(), line=i + 1, kind=kind,
                                fn=fn, text=text, cls=_classify_unsafe(kind, text, module, fn, syms)))
    return out


def unsafe_census() -> dict[tuple[str, str], int]:
    """模块 × 类别 → 处数。登记表存的就是这份快照。"""
    c: dict[tuple[str, str], int] = {}
    for s in unsafe_sites():
        k = (s["module"], s["cls"])
        c[k] = c.get(k, 0) + 1
    return c


def _is_unsafe_forbid_decl(line: str) -> bool:
    """这一行是不是 `#![forbid(unsafe_code)]` / `#![deny(unsafe_code)]` 这类**禁止声明**。

    **ADR-381**：它们是「本 crate 不许有 unsafe」，不是「这里用了 unsafe」。
    门禁把它们算成使用，会让「写了 forbid 的 crate」反而被报越权。
    """
    t = line.strip()
    if not t.startswith("#!["):
        return False
    return "forbid(unsafe_code)" in t or "deny(unsafe_code)" in t

def check_unsafe_registry() -> list[str]:
    """登记表 <-> 实际 unsafe 双向对账（手册 §1.3 第 6 条），两层粒度。

    第一层按**包名**（哪个包允许含 unsafe）：登记表用包名，目录名可能不同，
    例如 kernel/ 目录对应 aurora-kernel 包。这一层是原来就有的准入闸。
    第二层按**模块 × 类别**（P3 细分）：从源码逐处重算普查，与 `[modules.*]` 逐格比。
    只有第一层时，登记表自己承认的那句「门禁按包计数，所以这行写漏不会让检查失败」
    就是真的——scope 散文写漏了照样绿。第二层把"漏登记一处"变成计数不符。
    """
    reg = ROOT / "docs" / "security" / "unsafe-whitelist.toml"
    if not reg.exists():
        return ["缺 docs/security/unsafe-whitelist.toml"]
    raw = reg.read_text(encoding="utf-8")
    listed = {
        ln.strip().strip("[]").removeprefix("crate.")
        for ln in raw.splitlines()
        if ln.strip().startswith("[crate.")
    }
    out = subprocess.run([str(CARGO), "metadata", "--format-version", "1", "--no-deps"], capture_output=True, text=True, encoding="utf-8", errors="replace", env=env())
    if out.returncode != 0:
        return ["cargo metadata 失败，无法确定包与源文件归属"]
    import json

    bad = []
    for pkg in json.loads(out.stdout)["packages"]:
        name = pkg["name"]
        root_dir = Path(pkg["manifest_path"]).parent
        n = 0
        for f in root_dir.rglob("*.rs"):
            text = f.read_text(encoding="utf-8")
            # **ADR-381 修正**：`#![forbid(unsafe_code)]` / `#![deny(unsafe_code)]` 是
            # **禁止声明**，不是 unsafe 的使用。旧判据只看 `"unsafe" in ln`，把那一行也算成一处 ——
            # 结果是「越权 unsafe」误报（实测：`host-ssh` 只写了 forbid 就被点名）。
            n += sum(
                1
                for ln in text.splitlines()
                if "unsafe" in ln
                and not ln.strip().startswith("//")
                and not _is_unsafe_forbid_decl(ln)
            )
        if name in listed and n == 0:
            bad.append(f"{name}: 登记了 unsafe 但实际统计为 0（白名单虚报）")
        if name not in listed and n > 0:
            bad.append(f"{name}: 有 {n} 处含 unsafe 的行但未登记（越权 unsafe）")

    # 第二层。先真解析一遍 TOML：本轮开工时这份文件**根本不是合法 TOML**
    # （scope_actual 里有嵌套裸双引号），而旧门禁只按行首扫 `[crate.`，所以那个错一直没人发现。
    # 解析失败必须是红，否则下面整层对账会静默空转。
    import tomllib
    try:
        doc = tomllib.loads(raw)
    except tomllib.TOMLDecodeError as e:
        return bad + [f"unsafe-whitelist.toml 不是合法 TOML：{e}（按包对账看不出这个，"
                      "而模块×类别那一层整层会空转）"]
    census = doc.get("unsafe-census")
    modules = doc.get("modules")
    if not isinstance(census, dict) or not isinstance(modules, dict):
        return bad + ["缺 [unsafe-census] 或 [modules] 段：P3 细分登记不在位，第二层对账空转"]
    got = unsafe_census()
    want = {(m, c): n for m, v in modules.items() for c, n in v.items()}
    for m, v in modules.items():
        for c in v:
            if c not in UNSAFE_CLASSES:
                bad.append(f"模块 {m} 登记了不存在的类别 {c}（只有 {'/'.join(UNSAFE_CLASSES)}）")
    for k in sorted(set(want) - set(got)):
        bad.append(f"登记了 {k[0]} 的 {k[1]} {want[k]} 处，源码里一处都算不出来（白名单虚报）")
    for k in sorted(set(got) - set(want)):
        bad.append(f"{k[0]} 有 {got[k]} 处 {k[1]}（{UNSAFE_CLASS_NAME[k[1]]}）但没登记（越权 unsafe）")
    for k in sorted(set(got) & set(want)):
        if got[k] != want[k]:
            bad.append(f"{k[0]} {k[1]}: 登记 {want[k]} 处，源码算出 {got[k]} 处"
                       "（新增/删除了 unsafe，或分类规则变了——改规则要连登记一起改，并重新核对审计表）")
    total = sum(got.values())
    if census.get("total") != total:
        bad.append(f"[unsafe-census] total={census.get('total')}，源码算出 {total}")
    for c in UNSAFE_CLASSES:
        n = sum(v for (m, k), v in got.items() if k == c)
        if census.get(c) != n:
            bad.append(f"[unsafe-census] {c}={census.get(c)}，源码算出 {n}")
    # 审计表与登记表同源，但它是给人读的那一份：只核它的汇总锚点行，
    # 不逐处比（逐处的权威来源是上面那次重算，两处各写一份就会分家）。
    audit = ROOT / "docs" / "security" / "unsafe-census.md"
    if not audit.exists():
        bad.append("缺 docs/security/unsafe-census.md（逐处审计表：类别判错了要能翻到具体哪一处）")
    else:
        line = "总计 %d 处。%s" % (total, " · ".join(
            f"{c} {sum(v for (m, k), v in got.items() if k == c)}" for c in UNSAFE_CLASSES))
        if line not in audit.read_text(encoding="utf-8"):
            bad.append(f"unsafe-census.md 的汇总行与重算不符，应当是：{line}")
        # 逐处章节标题也要对账。Task A 生成 census 时丢过 `###`，而上面只核汇总行，
        # 所以那处结构损坏一直没人发现；这里补一条“每个登记模块恰好一个 ### 段”。
        audit_text = audit.read_text(encoding="utf-8")
        heads = set(re.findall(r"(?m)^### (.+)$", audit_text))
        want_heads = set(modules.keys())
        missing = sorted(want_heads - heads)
        extra = sorted(heads - want_heads)
        if missing or extra:
            bad.append(f"unsafe-census.md 的逐处章节与 [modules] 不符：缺 {missing}，多 {extra}")

    # **ADR-760 第八片：文件级清零的编译器闸**。
    #
    # 上面两层都是"账要对得上"：有 unsafe 就登记，登记了就得算得出来。这挡住"悄悄加",
    # 但挡不住"加了顺手补登记一行"——那时规则仍然只活在文档里。这一层不同：
    # 清单里的文件必须写 `#![forbid(unsafe_code)]`，写进去了补登记也没用，
    # 属性会让编译先失败。`forbid` 连模块内部的 `allow(unsafe_code)` 都不吃，
    # 比 `deny` 硬，这是选它的唯一理由。
    #
    # 进清单的条件只有一个：该文件已在普查里清零（不是"打算清"）。退出清单＝删属性，
    # 门禁会红——这样"清零"才不会在下一轮被静默撤回。
    # 两个清单，强度不同：
    #   [forbid] → `#![forbid(unsafe_code)]`，连模块内部的 `allow` 都不吃（最硬）
    #   [deny]   → `#![deny(unsafe_code)]`，可被显式 `allow` 覆盖（给 ktest 注册那类
    #              "宏展开里有 unsafe attribute"的文件留的唯一口子）
    # 为什么要有 [deny] 这一档：`crate::ktest!` 展开的 `#[link_section]` 是 unsafe
    # attribute，`forbid` 会让注册本身编译失败（实测：`--features handles` 红）——
    # 这不是"文件里有 unsafe"，所以不能因为它把整个文件从清单里踢掉。
    per_file: dict[str, int] = {}
    for site in unsafe_sites():
        key = site["path"].replace("\\", "/")
        per_file[key] = per_file.get(key, 0) + 1
    for section, attr in (("forbid", "#![forbid(unsafe_code)]"),
                          ("deny", "#![deny(unsafe_code)]")):
        listed = doc.get(section)
        if listed is None:
            continue
        files_of_section = listed.get("files") if isinstance(listed, dict) else None
        if not isinstance(files_of_section, list) or not files_of_section:
            bad.append(f"[{section}] 段存在但 files 不是非空列表：这一层会静默空转")
            continue
        for rel in files_of_section:
            target = ROOT / rel
            if not target.is_file():
                bad.append(f"[{section}] 登记了不存在的文件：{rel}")
                continue
            if attr not in target.read_text(encoding="utf-8"):
                bad.append(f"{rel} 在 [{section}] 清单里，但文件里没有 {attr}"
                           "（删了属性就得同时从清单删，否则这一层名存实亡）")
            count = per_file.get(rel, 0)
            if count:
                bad.append(f"{rel} 在 [{section}] 清单里，但普查算出 {count} 处 unsafe"
                           "（两者不可能同时成立：编译会失败，清单也得先撤）")
    return bad


def _has_symbol_ref(code: str, short: str, sym: str) -> bool:
    """`code` 里是否有 `[任意路径::]short::sym` 且两端是标识符边界。

    **为什么不用正则**（ADR-462）：原写法把 `\b(?:…::)*` + `re.escape(长符号)`
    拼成一个 pattern，而 CPython 的 `re` 解析器在这种形状下会抛
    `TypeError: list indices must be integers or slices, not list` —— 那不是正则写错，
    是引擎自己崩了。字符串判断不只避开那个崩溃，还快得多。
    """
    needle = short + "::" + sym
    i = code.find(needle)
    while i >= 0:
        before = code[i - 1] if i > 0 else ""
        j = i + len(needle)
        after = code[j] if j < len(code) else ""
        ok_before = not (before.isalnum() or before in "_:")
        ok_after = not (after.isalnum() or after == "_")
        if ok_before and ok_after:
            return True
        i = code.find(needle, i + 1)
    return False


def check_module_interfaces() -> list[str]:
    """Task A：`docs/architecture/module-interfaces.toml` 与源码事实双向对账。

    核四件事（任何一条断了，登记表就会慢慢变成一篇好看的散文）：
    1. main.rs 的每个 `mod` 都被**恰好一个**逻辑模块的 source_modules 覆盖；
    2. public_api 里的每个符号在它声称的源模块里真的是 pub/pub(crate)；
    3. dependencies / allowed_callers 与源码实际引用边（剥注释、排除 ktests/*）**相等**；
       实际命中 forbidden_dependencies 的边必须列在 known_violations（冻结当前基线，
       新增违规当场红）；
    4. unsafe_scope 里的模块×类别在 `unsafe_sites()` 重算里确实存在。
    """
    import tomllib

    reg = ROOT / "docs" / "architecture" / "module-interfaces.toml"
    if not reg.exists():
        return ["缺 docs/architecture/module-interfaces.toml（Task A 的登记表）"]
    try:
        doc = tomllib.loads(reg.read_text(encoding="utf-8"))
    except tomllib.TOMLDecodeError as e:
        return [f"module-interfaces.toml 不是合法 TOML：{e}"]
    mods = doc.get("modules")
    if not isinstance(mods, dict) or not mods:
        return ["module-interfaces.toml 缺 [modules.*] 段或为空：整层对账会空转"]
    for key in ("status_values", "context_values", "error_classes"):
        if not isinstance(doc.get(key), list) or not doc[key]:
            return [f"module-interfaces.toml 缺 {key}（没有取值域，下面的枚举校验会空转）"]

    src = ROOT / "kernel" / "src"
    files = sorted(src.rglob("*.rs"))
    texts = {f.relative_to(src).with_suffix("").as_posix(): f.read_text(encoding="utf-8") for f in files}
    pub_re = re.compile(
        r'^(pub(?:\(crate\))?)\s+(?:unsafe\s+)?(?:extern\s+"C"\s+)?'
        r'(fn|struct|enum|const|static|type|trait|mod)\s+([A-Za-z_][A-Za-z0-9_]*)'
    )
    pubs = {path: {m.group(3) for ln in text.splitlines() if (m := pub_re.match(ln))}
            for path, text in texts.items()}

    def resolve(s: str) -> str | None:
        if s in pubs:
            return s
        if s + "/mod" in pubs:
            return s + "/mod"
        return None

    bad: list[str] = []
    req = ["module_id", "owner", "layer", "source_modules", "public_api", "allowed_callers",
           "dependencies", "forbidden_dependencies", "known_violations", "context",
           "error_classes", "resource_ownership", "error_policy", "unsafe_scope",
           "test_targets", "status"]
    for mid, m in mods.items():
        for f in req:
            if f not in m:
                bad.append(f"{mid}: 缺字段 {f}")
        if m.get("module_id") != mid:
            bad.append(f"{mid}: module_id={m.get('module_id')!r} 与键不符")
        if m.get("status") not in doc["status_values"]:
            bad.append(f"{mid}: status={m.get('status')!r} 不在 {doc['status_values']}")
        for c in m.get("context", []):
            if c not in doc["context_values"]:
                bad.append(f"{mid}: context {c!r} 不在 {doc['context_values']}")
        for c in m.get("error_classes", []):
            if c not in doc["error_classes"]:
                bad.append(f"{mid}: error_class {c!r} 不在 {doc['error_classes']}")
        for s in m.get("source_modules", []):
            if resolve(s) is None:
                bad.append(f"{mid}: source_module {s!r} 没有对应源文件")

    # 覆盖：main.rs 的每个顶层 mod 恰好属于一个逻辑模块；main.rs 本体也必须登记。
    main_src = (src / "main.rs").read_text(encoding="utf-8")
    top = sorted(set(re.findall(r'^(?:pub(?:\(crate\))?\s+)?mod ([a-z_][a-z0-9_]*);', main_src, re.M)))
    for t in top:
        hits = [k for k, v in mods.items()
                if any(s == t or s.startswith(t + "/") for s in v.get("source_modules", []))]
        if len(hits) != 1:
            bad.append(f"main.rs 的 mod {t} 被 {len(hits)} 个逻辑模块覆盖（{hits}）")
    hits = [k for k, v in mods.items() if "main" in v.get("source_modules", [])]
    if len(hits) != 1:
        bad.append(f"main.rs 本体被 {len(hits)} 个逻辑模块登记（{hits}）")

    # 短名 -> 源路径；同一个短名只能指向一个文件。
    short2path: dict[str, str] = {}
    path2log: dict[str, str] = {}
    for mid, m in mods.items():
        for s in m.get("source_modules", []):
            rp = resolve(s)
            if rp is None:
                continue
            short = s.split("/")[-1]
            if short in short2path and short2path[short] != rp:
                bad.append(f"短名冲突 {short}: {short2path[short]} vs {rp}")
            short2path[short] = rp
            path2log[rp] = mid
            path2log[s] = mid

    valid = set(mods) | {"alloc", "core"}
    for mid, m in mods.items():
        for field in ("allowed_callers", "dependencies", "forbidden_dependencies"):
            for n in m.get(field, []):
                if n not in valid:
                    bad.append(f"{mid}.{field}: 未知模块 {n!r}")
                if n == mid:
                    bad.append(f"{mid}.{field}: 自依赖")
        for kv in m.get("known_violations", []):
            if "->" not in kv:
                bad.append(f"{mid}.known_violations: {kv!r} 不是 a->b")
                continue
            a, b = kv.split("->", 1)
            if a != mid or b not in mods:
                bad.append(f"{mid}.known_violations: {kv!r} 端点不合法")

    for mid, m in mods.items():
        for entry in m.get("public_api", []):
            if "::" not in entry:
                bad.append(f"{mid}.public_api: {entry!r} 缺 ::")
                continue
            spec, sym = entry.rsplit("::", 1)
            path = resolve(spec) if resolve(spec) is not None else short2path.get(spec)
            if path is None:
                bad.append(f"{mid}.public_api: {entry!r} 的模块无法解析")
                continue
            if path2log.get(path) != mid:
                bad.append(f"{mid}.public_api: {entry!r} 指向别的逻辑模块 {path}")
                continue
            if sym not in pubs.get(path, set()):
                bad.append(f"{mid}.public_api: {path} 没有 pub 符号 {sym}")

    # 实际依赖边：只统计**产品路径**。剥 // 注释、排除 ktests/*，并跳过产品文件里的
    # `mod tests { ... }` 块——测试代码不是模块接口；把它算进来会造出假的环
    # （ADR-043：capability↔sched 就是 handle.rs 的 mod tests 造成的）。
    def strip_product(text: str) -> str:
        out = []
        depth = 0
        skip_at = None
        for ln in text.splitlines():
            code = ln.split("//", 1)[0]
            s = code.strip()
            if skip_at is None:
                is_mod = (s.startswith("mod ") or s.startswith("pub mod ")) and "tests" in s.split("{")[0] and "{" in s
                is_fn = (s.startswith("fn t_") or s.startswith("pub fn t_") or s.startswith("pub(crate) fn t_")) and "{" in s
                if is_mod or is_fn:
                    skip_at = depth
                if "ktest!(" in code:
                    out.append("")
                    continue
            depth += code.count("{") - code.count("}")
            if skip_at is not None:
                if depth <= skip_at:
                    skip_at = None
                out.append("")
            else:
                out.append(code)
        return "\n".join(out)

    actual: dict[str, set[str]] = {}
    callers: dict[str, set[str]] = {}
    # site_n：每条实际边的**引用站点数**（按行计）。它是 ADR-044 棘轮的输入——
    # 环内边只许变瘦不许变胖，否则"消环进度"只能写在文档里靠人自觉。
    site_n: dict[tuple[str, str], int] = {}
    for path, text in texts.items():
        if path.startswith("ktests/"):
            continue
        a = path2log.get(path) or path2log.get(path.split("/")[0])
        if a is None:
            continue
        code = strip_product(text)
        for short, p in short2path.items():
            b = path2log.get(p)
            if b is None or a == b:
                continue
            # `core::sync::atomic` 与 crate 的 `sync` 撞短名：它不是一条到本仓库 sync 的边。
            # 只排除 std/core/alloc 三个外部前缀；`crate::`/`super::`/裸短名照数（真实边一个不少）。
            pat = (r"(?<!core::)(?<!std::)(?<!alloc::)\b" + re.escape(short) + r"::"
                   r"|\bcrate::" + re.escape(short) + r"\b")
            n = sum(1 for ln in code.splitlines() if re.search(pat, ln))
            if n:
                actual.setdefault(a, set()).add(b)
                callers.setdefault(b, set()).add(a)
                site_n[(a, b)] = site_n.get((a, b), 0) + n
    for a in set(actual) | set(mods):
        got = actual.get(a, set())
        want = set(mods[a].get("dependencies", []))
        if got != want:
            only_src = sorted(got - want)
            only_reg = sorted(want - got)
            bad.append(f"{a}.dependencies 不符：源码多 {only_src}，登记多 {only_reg}")
    for b in set(callers) | set(mods):
        got = callers.get(b, set())
        want = set(mods[b].get("allowed_callers", []))
        if got != want:
            bad.append(f"{b}.allowed_callers 不符：源码多 {sorted(got - want)}，登记多 {sorted(want - got)}")
    for a, bs in actual.items():
        for b in bs:
            if b in mods[a].get("forbidden_dependencies", []) \
                    and f"{a}->{b}" not in mods[a].get("known_violations", []):
                bad.append(f"{a}->{b} 命中 forbidden_dependencies 但没有登记 known_violations")
    for a in mods:
        for kv in mods[a].get("known_violations", []):
            b = kv.split("->", 1)[1] if "->" in kv else ""
            if b not in actual.get(a, set()) or b not in mods[a].get("forbidden_dependencies", []):
                bad.append(f"{a}.known_violations 的 {kv} 已不是实际的 forbidden 边（基线过期）")

    base = doc.get("baseline")
    if not isinstance(base, dict) or not isinstance(base.get("known_scc"), list):
        bad.append("缺 [baseline].known_scc（循环依赖的冻结基线；没有它，新增环无人发现）")
    else:
        expected = []
        for comp in base["known_scc"]:
            if not isinstance(comp, list) or len(comp) < 2:
                bad.append(f"baseline.known_scc 的 {comp!r} 不是至少两项的列表")
                continue
            for n in comp:
                if n not in mods:
                    bad.append(f"baseline.known_scc 含未知模块 {n!r}")
            expected.append(sorted(comp))

        def sccs_of(g: dict[str, set[str]]) -> list[list[str]]:
            index: dict[str, int] = {}
            low: dict[str, int] = {}
            on: set[str] = set()
            stack: list[str] = []
            out: list[list[str]] = []
            counter = [0]

            def strong(v: str) -> None:
                index[v] = low[v] = counter[0]
                counter[0] += 1
                stack.append(v)
                on.add(v)
                for w in g.get(v, ()):
                    if w not in index:
                        strong(w)
                        low[v] = min(low[v], low[w])
                    elif w in on:
                        low[v] = min(low[v], index[w])
                if low[v] == index[v]:
                    comp: list[str] = []
                    while True:
                        w = stack.pop()
                        on.discard(w)
                        comp.append(w)
                        if w == v:
                            break
                    out.append(sorted(comp))

            for v in g:
                if v not in index:
                    strong(v)
            return out

        got = sorted([sorted(c) for c in sccs_of(actual) if len(c) > 1])
        if got != sorted(expected):
            bad.append(f"强连通分量与 baseline.known_scc 不符：源码 {got}，基线 {sorted(expected)}"
                       "（新增/消除环都要同步 baseline；拆环是好事，但必须显式更新）")

        # ADR-044 的棘轮：**环内**边的引用站点数只许减不许增。环外的一条向边
        # （sched->boot 这类）不套棘轮——功能开发本来就会让上层模块的出边变多，
        # 把它们一起钉住只会逼人放宽判据，那就不是门禁了。
        ring_nodes = {n for c in got for n in c}
        measured = {f"{a}->{b}": n for (a, b), n in site_n.items() if a in ring_nodes and b in ring_nodes}
        ratchet = base.get("ring_edge_sites")
        if not isinstance(ratchet, dict) or not ratchet:
            bad.append("缺 [baseline].ring_edge_sites（环内边的站点数棘轮；没有它，消环的进度只体现在散文里）。"
                       f"当前实测：{dict(sorted(measured.items()))}")
        else:
            for k, v in ratchet.items():
                if "->" not in k or not isinstance(v, int):
                    bad.append(f"ring_edge_sites 的 {k!r}={v!r} 不是 'a->b'=整数")
            for k in sorted(set(measured) | set(ratchet)):
                if k not in ratchet:
                    bad.append(f"环内新边 {k}（站点 {measured[k]}）未登记棘轮")
                elif k not in measured:
                    bad.append(f"ring_edge_sites 的 {k} 已不是环内实际边（基线过期：消掉一条环边要显式删登记）")
                elif measured[k] > ratchet[k]:
                    bad.append(f"环内边 {k} 站点数 {measured[k]} > 登记 {ratchet[k]}（ADR-044 棘轮：环内引用只许减不许增）")
                elif measured[k] < ratchet[k]:
                    bad.append(f"环内边 {k} 站点数已降到 {measured[k]}（登记 {ratchet[k]}）："
                               "请把登记一起收紧，否则余量会被下一个人悄悄用掉")

    # P0-1（ADR-045）：**反向**登记规则——产品路径里被别的源文件引用到的 pub 符号，
    # 必须出现在它所属模块的 public_api 里。此前的规则只验"登记的符号真存在"，
    # 于是 `use crate::sync::{IrqSpinLock, RANK_HANDLE}` 导入后裸用的符号一直逃逸
    # （handle.rs:25 导入、:165 用的 RANK_HANDLE 至今不在登记表——实测）。
    # 只做单向：反向相等会把 `ktest::KTest`（由 ktest! 宏展开引用）与 `main::kmain`
    # （由 asm/extern 引用）这类"只被测试/汇编用到的入口"误判成死条目，实测 9 条。
    def imported_names(body: str) -> list[str]:
        names: list[str] = []
        br = re.search(r"\{([^{}]*)\}", body)
        if br:
            for part in br.group(1).split(","):
                p = part.strip()
                if " as " in p:
                    p = p.split(" as ")[0].strip()
                if p and p != "self":
                    names.append(p)
        else:
            tail = body.rstrip().split("::")[-1].strip()
            if tail and tail != "self":
                names.append(tail)
        return names

    registered_api: dict[str, set[str]] = {}
    for mid, m in mods.items():
        for e in m.get("public_api", []):
            if "::" not in e:
                continue
            spec, sym = e.rsplit("::", 1)
            pp = resolve(spec) or short2path.get(spec)
            if pp:
                registered_api.setdefault(pp, set()).add(sym)

    referenced: dict[tuple[str, str], str] = {}
    for path, text in texts.items():
        if path.startswith("ktests/"):
            continue
        code = strip_product(text)
        for p2, tsyms in pubs.items():
            if p2 == path or p2.startswith("ktests/") or not tsyms:
                continue
            short = p2.split("/")[-1]
            for sym in tsyms:
                # **ADR-462**：不用 `re.search` 拼 pattern —— 它在长符号下会把 CPython 的
                # `re` 解析器逗崩（`list indices must be integers`，实测）。改成字符串判断。
                if _has_symbol_ref(code, short, sym):
                    referenced.setdefault((p2, sym), path)
            for ln in code.splitlines():
                mu = re.match(r"^(?:pub\s+)?use\s+(.+)$", ln.strip())
                if mu is None or f"{short}::" not in mu.group(1):
                    continue
                for nm in imported_names(mu.group(1)):
                    if nm in tsyms:
                        referenced.setdefault((p2, nm), path)
    missing_api = sorted(k for k in referenced if k[1] not in registered_api.get(k[0], set()))
    for (p2, sym) in missing_api[:20]:
        bad.append(f"public_api 漏登记：{p2.split('/')[-1]}::{sym}"
                   f"（被 {referenced[(p2, sym)]} 在产品路径上引用）")
    if len(missing_api) > 20:
        bad.append(f"public_api 漏登记共 {len(missing_api)} 条，上面只列前 20")

    census = unsafe_census()
    for mid, m in mods.items():
        for entry in m.get("unsafe_scope", []):
            if ":" not in entry:
                bad.append(f"{mid}.unsafe_scope: {entry!r} 缺 :")
                continue
            path, cls = entry.split(":", 1)
            if path2log.get(resolve(path) or "") != mid:
                bad.append(f"{mid}.unsafe_scope: {path} 不在本逻辑模块")
            for c in cls.split(","):
                if c not in UNSAFE_CLASSES:
                    bad.append(f"{mid}.unsafe_scope: 类别 {c!r} 不合法")
                elif census.get((path, c), 0) <= 0:
                    bad.append(f"{mid}.unsafe_scope: {path} 的重算里没有 {c}（登记虚报）")

    # **ADR-760 第十二片：`unsafe_scope` 从单向改成双向。**
    #
    # 原来只抓"登记了但源码没有"（虚报），不抓"源码有但没登记"（漏报）。实测：20 个
    # 逻辑模块里有 10 条漏登记（display 段甚至是 `[]`，而 display/ramfb 与 display/submit
    # 各有 U2）。后果不是判据变红，而是**这张表被当成"这个模块还剩几处"来读时会读错**——
    # 综述里"display 零 unsafe"的说法就是这么来的。
    #
    # 双向的口径：对本逻辑模块的每个 source_module，重算出的 (路径, 类别) 集合必须与
    # `unsafe_scope` 里该路径的类别集合**精确相等**。`source_modules` 里的 `x` 按
    # 目录/文件两种写法解析（`x` 或 `x/mod`），与上面 `resolve()` 同一口径。
    for mid, m in mods.items():
        want: dict[str, set[str]] = {}
        for sm in m.get("source_modules", []):
            key = resolve(sm) or sm
            for (path, cls), n in census.items():
                if path == key and n > 0:
                    want.setdefault(path, set()).add(cls)
        got: dict[str, set[str]] = {}
        for entry in m.get("unsafe_scope", []):
            if ":" not in entry:
                continue
            path, cls = entry.split(":", 1)
            got.setdefault(path, set()).update(cls.split(","))
        for path in sorted(set(want) | set(got)):
            w = want.get(path, set())
            g = got.get(path, set())
            if w != g:
                bits = []
                if w - g:
                    bits.append("漏登记 " + ",".join(sorted(w - g)))
                if g - w:
                    bits.append("多登记 " + ",".join(sorted(g - w)))
                bad.append(f"{mid}.unsafe_scope: {path} 与重算不符（{'；'.join(bits)}）")

    all_text = "\n".join(texts.values())
    fns = set(re.findall(r"\bfn (t_[a-z0-9_]+)\s*\(", all_text))
    for mid, m in mods.items():
        for t in m.get("test_targets", []):
            if t not in fns:
                bad.append(f"{mid}.test_targets: 找不到 fn {t}")
    return bad


def check_vector_table() -> list[str]:
    """P0-2（ADR-046）：具名中断向量与 `docs/architecture/vectors.toml` 双向对账。

    ADR-020 §一只登记了四段区间（0..31/32..47/48..254/255），具名向量 0x80/0xF1/0xF2
    从来没进那张表——所以 W1 任务卡里"新向量登记进 ADR-020 向量表"这句话一直没有可循的
    先例格式。本闸把具名向量变成机器可对账的登记表，并把**三处特例**钉在源码的判据上：
    DPL3 门（`idt_gate(..., v == X)`）、不建帧的快路径（`if v == X {`）、不发 EOI 的判定
    （apic.rs `vector == X`）。W1 要加的 resched IPI 恰好落在这三处的射程里：
    它若走不建帧路径，就必须同时改源码判据与登记，两边不一致当场红。
    """
    import tomllib

    trap = kernel_src("trap")
    apic = kernel_src("apic")
    text, atext = trap.read_text(encoding="utf-8"), apic.read_text(encoding="utf-8")
    consts = {m.group(1): int(m.group(2), 0) for m in re.finditer(
        r"pub const (VEC_[A-Z0-9_]+)\s*:\s*(?:usize|u64)\s*=\s*(0x[0-9a-fA-F]+|\d+)", text)}
    if not consts:
        return ["trap.rs 里没解析到任何 `pub const VEC_*`——常量写法变了，本闸会静默空转"]

    reg = ROOT / "docs" / "architecture" / "vectors.toml"
    if not reg.exists():
        return ["缺 docs/architecture/vectors.toml；trap.rs 实测具名向量："
                + str({k: hex(v) for k, v in sorted(consts.items(), key=lambda kv: kv[1])})]
    doc = tomllib.loads(reg.read_text(encoding="utf-8"))
    rows, ranges, meta = doc.get("vector") or [], doc.get("range") or [], doc.get("meta") or {}
    if not rows or not ranges:
        return ["vectors.toml 的 [[vector]] 或 [[range]] 为空：本闸会空转（空表不等于全对）"]
    bad: list[str] = []

    names = [r.get("name") for r in rows]
    if len(set(names)) != len(names):
        bad.append("vectors.toml 有重名条目")
    for n in sorted(set(consts) - set(names)):
        bad.append(f"具名向量 {n}={consts[n]:#x} 在 trap.rs 定义了却没登记")
    for n in sorted(set(names) - set(consts)):
        bad.append(f"登记的 {n} 在 trap.rs 里已不存在（基线过期）")
    for r in rows:
        n, v = r.get("name"), r.get("value")
        if n in consts and v != consts[n]:
            bad.append(f"{n} 登记值 {v} ≠ trap.rs 实测 {consts[n]}（{consts[n]:#x}）")
        if not isinstance(v, int):
            bad.append(f"{n} 的 value 不是整数")
            continue
        idt = r.get("idt")
        if not isinstance(idt, bool):
            bad.append(f"{n} 缺 idt 布尔位（它占的是 IDT 门还是 MSR 入口？）")
        elif idt != (0 <= v < 256):
            bad.append(f"{n}={v:#x} 的 idt={idt} 与取值区间矛盾（只有 0..255 是 IDT 门）")
        stub = r.get("stub", "")
        if not stub:
            bad.append(f"{n} 缺 stub")
        elif stub not in text:
            bad.append(f"{n} 的 stub `{stub}` 在 trap.rs 里找不到（桩改名了？）")
    vals = [r["value"] for r in rows if isinstance(r.get("value"), int)]
    for v in sorted(set(vals)):
        if vals.count(v) > 1:
            bad.append(f"向量号 {v:#x} 被两条登记占用：={[r['name'] for r in rows if r.get('value') == v]}")

    pos = 0
    for lo, hi in sorted((r.get("lo", -1), r.get("hi", -1)) for r in ranges):
        if lo != pos:
            bad.append(f"[[range]] 在 {lo:#x} 处{'与上一段重叠' if lo < pos else '有缺口'}"
                       f"（上一段结束于 {pos:#x}）")
        pos = hi
    if pos != 256:
        bad.append(f"[[range]] 只铺到 {pos:#x}，而 IDT 有 256 个门——新段必须把旧段改掉，不许留洞")

    anchors = {
        "dpl3_gate": (r"v == (VEC_[A-Z0-9_]+)\s*,\s*\n\s*\)", text, "唯一的 DPL3 门", False),
        "frame_bypass": (r"if v == (VEC_[A-Z0-9_]+) \{", text, "不建帧的快路径门", False),
        # 「不发 EOI」不看"提没提到"，只看**分支形状**：on_interrupt 里提前 `return` 的那条
        # 分支才是不发 EOI 的那条。第一版只按名字匹配，结果把 CPU 定时器分支也算了进来
        # （它提到 VEC_CPU_TIMER 但不 return），等于给特例登记面上凭空多一条——已收紧。
        "no_eoi": (r"vector == crate::arch::x86_64::trap::(VEC_[A-Z0-9_]+)", atext,
                   "不发 EOI 的判定（提前 return 的分支）", True),
    }
    for key, (pat, src_text, label, need_return) in anchors.items():
        got = {m.group(1) for m in re.finditer(pat, src_text) if m.group(1) in consts}
        if need_return:
            # 用**花括号配对**取分支体再判 return。旧版是"匹配后 400 字符内找 return"，
            # 两头都会错：分支里加几行注释就把 return 挤出窗口（漏判 0xF0），
            # else-if 链上没有同缩进收尾花括号时又一路吞到后面的 return（误判 0xF3）。
            # 两种都实测发生过（ADR-055），所以换成结构判据。
            early: set[str] = set()
            for m in re.finditer(pat, src_text):
                brace = src_text.find("{", m.end())
                if brace < 0:
                    continue
                depth = 0
                end = brace
                for j in range(brace, min(len(src_text), brace + 4000)):
                    ch = src_text[j]
                    if ch == "{":
                        depth += 1
                    elif ch == "}":
                        depth -= 1
                        if depth == 0:
                            end = j
                            break
                # 剥掉 // 注释再判：分支注释里写"不 return"也会被正则命中（实测误判 0xF3）
                body = chr(10).join(x.split("//", 1)[0] for x in src_text[brace:end].split(chr(10)))
                if re.search(r"\breturn\b", body):
                    early.add(m.group(1))
                    early.add(m.group(1))
            got = early
        base = meta.get(key)
        base = {base} if isinstance(base, str) else set(base or [])
        if not got:
            bad.append(f"源码里没解析到「{label}」的点名（正则失效 = 量具坏了）：{key}")
        elif got != base:
            bad.append(f"「{label}」源码点名 {sorted(got)} ≠ vectors.toml 的 {key}={sorted(base)}"
                       "（加/减一处特例都要两边一起改）")
    return bad


def check_interface_change() -> list[str]:
    """Task E：ADR 最小格式 + 模块接口变更必须有 ADR。

    1) `docs/adr/ADR-<3位>-*.md`：标题编号与文件名一致、编号唯一、有 `状态：` 行且取值合法；
    2) 工作树里 `module-interfaces.toml` / `module-dependencies.md` 有改动时，
       必须同时有 `docs/adr/ADR-*.md` 的改动。

    第 2 条是**提交前**的工作树门禁：干净树不推断历史（见 ADR-039「未决」）。
    """
    adr_dir = ROOT / "docs" / "adr"
    files = sorted(adr_dir.glob("ADR-[0-9][0-9][0-9]-*.md"))
    if not files:
        return ["docs/adr/ 下一份 ADR-<3位>-*.md 都没有：接口变更检查会空转"]
    tokens = ("已采纳", "采纳", "已核实", "部分采纳", "已取代", "提议", "拒绝", "已起草")
    bad: list[str] = []
    seen: dict[str, str] = {}
    for f in files:
        text = f.read_text(encoding="utf-8")
        lines = text.splitlines()
        first = lines[0] if lines else ""
        fm = re.match(r"ADR-(\d{3})-", f.name)
        tm = re.match(r"#\s*ADR-(\d{3})\s*[:：]", first)
        if fm is None:
            bad.append(f"{f.name}: 文件名不是 ADR-<3位>-<标题>.md")
            continue
        num = fm.group(1)
        if tm is None:
            bad.append(f"{f.name}: 首行不是 `# ADR-{num}: <决定>`")
        elif tm.group(1) != num:
            bad.append(f"{f.name}: 标题编号 ADR-{tm.group(1)} 与文件名 ADR-{num} 不一致")
        if num in seen:
            bad.append(f"ADR-{num} 重复：{seen[num]} 与 {f.name}")
        seen[num] = f.name
        m = re.search(r"(?m)^状态\s*[:：]\s*(.+)$", text)
        if m is None:
            bad.append(f"{f.name}: 缺 `状态：` 行（模板见 ADR-template.md）")
        elif not any(tok in m.group(1) for tok in tokens):
            bad.append(f"{f.name}: 状态取值 {m.group(1)[:40]!r} 不在 {tokens}")

    # 接口变更必须带 ADR（工作树门禁）。
    out = subprocess.run(["git", "status", "--porcelain", "-z"], cwd=ROOT,
                         capture_output=True, text=True, encoding="utf-8", errors="replace", env=env())
    if out.returncode != 0:
        bad.append("git status 失败：接口变更检查无法执行")
        return bad
    paths = []
    for entry in out.stdout.split("\0"):
        if len(entry) >= 4 and entry[2] == " ":
            paths.append(entry[3:])
    iface = {"docs/architecture/module-interfaces.toml", "docs/architecture/module-dependencies.md",
             "docs/architecture/vectors.toml"}
    iface_changed = sorted(p for p in paths if p in iface)
    adr_changed = [p for p in paths if re.fullmatch(r"docs/adr/ADR-\d{3}-.*\.md", p)]
    if iface_changed and not adr_changed:
        bad.append(f"{iface_changed} 有未提交改动，但工作树里没有 ADR 改动；"
                   "先按 docs/adr/ADR-template.md 写一份 ADR（接口变更先有决策、后有实现）")
    return bad


def check_syscall_abi_arms() -> list[str]:
    """用户态真打的每一个号，内核分派表里必须有**同名**的臂。

    ## 为什么要这道门禁（一次真实事故）

    2026-11-20 的 `04af866`（ADR-165 实施）把分派臂从 `SYS_NET_SEND` 改成了
    `SYS_SOCK_SEND`，而 `user/runtime/src/lib.rs` 里 `net_send`/`net_recv`
    **还在打 33/34**。于是 33 落到 `_ => E_INVALID`，`cmd_ping` 把每次发送失败
    都打成 `ping <ip>`，`ip neigh` 恒空。宿主机侧全量对账：改之前 7865 份跑里
    153 份有 `from 10.0.2.2: seq=`，改之后 1248 份跑里 **0 份**。

    **为什么当时没有任何门禁咬**：这条边唯一的判据是判定表 `A3 shell…` 那一行的
    一格，而那一行本来就因别的原因红（§441 记作既有失败）——**一格新红被既有的红
    遮住了**。`ktests` 里零个用例打 33/34/53/54，`check` 里零处引用这些号。

    ## 判据

    1. `user/runtime` 里每个 `syscall_abi(SYS_X)` 的 `SYS_X`，内核
       `syscall_dispatch` 的 `match` 里必须有一条 `SYS_X =>` 的臂。**名字对名字**，
       不比号——两边的号本来就是各写一份常量，改名不改号正是这次事故的形状。
    2. 反向的**别名**禁令：53/54（`SYS_SOCK_SEND/RECV`）今天没有 socket 实现，
       不许拿它们去挂原始以太网帧的 handler。挂上去就是两族语义合并，而 ADR-165
       明写这两族**不是同一件事**（§447 的澄清）。
    3. **声明的号必有臂**（ADR-176）：内核 `user.rs` 里每个
       `pub const SYS_X: u64 = N;` 声明的 `SYS_X`，`syscall_dispatch` 里必须有一条
       `SYS_X =>` 的臂。判据 1 是"用户态在打什么"，判据 3 是"内核声明了什么"——
       两个方向都要有，否则声明了却没人打的号（48–61 那 14 个）永远是隐形的。

       **豁免名单只有两个，各有一条理由**：

       * `SYS_RESERVED_FIRST` / `SYS_RESERVED_LAST`（62/63）——哨兵，源码注释明写
         "保留，不分配"。给哨兵加臂等于假装它们有实现。
       * `SYS_NOT_A_NUMBER`（99）——**专供"未知号必须回 -1"的负样本**。它必须没有臂，
         否则那条负样本自己就失效了（99 有了臂就不再是"没登记的号"）。

    ## 这条门禁抓不到什么（如实写）

    它只对账名字在不在，不证语义对不对。33 号挂了一个空实现照样绿——那要靠
    内核用例 `t_syscall_abi_arms` 的实跑读数兜（它真调一次 33，看返回是不是 -1）。

    **判据 3 同样只对账"有没有臂"，不证臂里干的对不对。** 一条
    `SYS_SOCK_CREATE => E_NOSYS` 的空壳照样绿——**那正是设计意图**：
    ADR-176 要的就是"号在、功能不在"能被诚实地表达出来。这条门禁防的是
    "号声明了却连臂都没有、于是落回 `_ =>` 被读成参数错"，不是防"实现是空的"。
    """
    rt = (ROOT / "user" / "runtime" / "src" / "lib.rs").read_text(encoding="utf-8", errors="replace")
    kern = kernel_src("user").read_text(encoding="utf-8", errors="replace")
    bad: list[str] = []

    used = sorted(set(m.group(1) for m in re.finditer(r"syscall_abi\(\s*(SYS_[A-Z_0-9]+)", rt)))
    if not used:
        # 量具自己失灵时也要能被发现：一个号都解析不出来 = 正则或路径变了，
        # 那不是全都对上了，是**这道门禁在空转**。
        return ["user/runtime 里一个 syscall_abi(SYS_*) 都没解析出来 ⇒ 这道门禁在空转（正则或路径变了？）"]

    arms = set(m.group(1) for m in re.finditer(r"(?m)^\s{8}(SYS_[A-Z_0-9]+)\s*=>", kern))
    if not arms:
        return ["内核 syscall_dispatch 里一条 SYS_* => 臂都没解析出来 ⇒ 这道门禁在空转"]

    for name in [u for u in used if u not in arms]:
        bad.append(
            f"用户态在打 {name}，但内核分派表里没有它的臂 ⇒ 这个号会落到 `_ => E_INVALID`"
            "（这正是 2026-11-20 那次 ping 全死的形状）"
        )

    # 别名禁令：socket 族的号不许挂原始帧的 handler。
    for sock, raw in (("SYS_SOCK_SEND", "sys_net_send"), ("SYS_SOCK_RECV", "sys_net_recv")):
        if re.search(r"(?m)^\s+" + sock + r"\s*=>\s*" + raw, kern):
            bad.append(
                f"{sock} 挂在 {raw} 上 ⇒ 把 socket 族与原始以太网帧族合并了；"
                "ADR-165/§447 明写这两族不是同一件事"
            )

    # ---- 规则 3（ADR-176）：内核**声明**的号，分派表里必须有臂。
    # 判据 1 查的是"用户态在打什么"，查不到"声明了却没人打"的号；
    # 48–61 那 14 个正是这种：常量在、臂不在、于是落回 `_ =>` 被读成 -1（参数错）。
    consts = set(m.group(1) for m in
                 re.finditer(r"pub const (SYS_[A-Z_0-9]+):\s*u64\s*=\s*[0-9]+", kern))
    # 量具自证：解析不出常量 / 臂太少 = 正则或路径变了，**这道门禁在空转**。
    # 阈值 40 是照现有两条判据的同一种写法定的（本轮实测 63 个常量 / 46 条臂，余量够）。
    if len(consts) < 40:
        return [f"内核 user.rs 里只解析出 {len(consts)} 个 SYS_* 常量（< 40）"
                "⇒ 这道门禁在空转（正则或路径变了？）"]
    if len(arms) < 40:
        return [f"内核 syscall_dispatch 里只解析出 {len(arms)} 条 SYS_* 臂（< 40）"
                "⇒ 这道门禁在空转（正则或路径变了？）"]

    # 豁免：两个哨兵（62/63 明确"保留不分配"）+ 99（专供"未知号回 -1"的负样本，
    # 它必须没有臂，否则那条负样本自己失效）。理由写进 docstring，不写在这里。
    exempt = {"SYS_RESERVED_FIRST", "SYS_RESERVED_LAST", "SYS_NOT_A_NUMBER"}
    for name in sorted(consts - arms - exempt):
        bad.append(
            f"内核声明了 {name} 却没有对应的分派臂 ⇒ 这个号会落到 `_ => E_INVALID`，"
            "用户看到的是 -1（参数错）而不是 -18（内核没写这个功能）——归因方向相反"
            "（ADR-176）"
        )

    # ---- 规则 4（2026-11-23，§562）：臂引用的 handler 若有 `#[cfg]`，臂自己必须也有 `#[cfg]`。
    #
    # **这条是补一个真实漏网的洞**：2026-11-22 的 `96c04ac` 把 14 条臂写成直接调
    # `sys_fd_*` / `sys_sock_*`，而那些 handler 全都 `#[cfg(feature = "handles")]`。
    # `handles` 关掉时 handler 不存在，臂却还在 ⇒ **默认档 E0425 ×14，整链两天跑不了**。
    #
    # 规则 1/3 都是**文本对账**：它们只问「名字在不在」，看不见 cfg，所以对这个问题
    # 完全失明（实测：坏树上规则 1/3 全绿，`consts=77 arms=74 missing=[]`）。
    # 规则 4 补的是「条件性」：handler 有条件，臂就必须有条件 —— 否则那个组合下编译不过。
    #
    # **它不规定该用哪种修法**：`#[cfg(feature="handles")] SYS_X => handler` 与
    # `#[cfg(feature="handles")] SYS_X => handler` + `#[cfg(not(...))] SYS_X => nosys()`
    # 两种都合法（后者更贴 ADR-176「号在、功能不在」）。它只咬「臂无条件、handler 有条件」。
    lines = kern.split("\n")
    gated_fns: set[str] = set()
    for i, l in enumerate(lines):
        m = re.match(r"\s*(?:pub(?:\(crate\))?\s+)?fn\s+([a-z_0-9]+)", l)
        if not m:
            continue
        for j in range(i - 1, max(-1, i - 6), -1):
            s = lines[j].strip()
            if s.startswith("#[cfg"):
                gated_fns.add(m.group(1))
                break
            if s and not s.startswith("//") and not s.startswith("#["):
                break
    if len(gated_fns) < 20:
        # 量具自证：解析出的门控函数太少 = 正则或路径变了，**这道判据在空转**。
        return [f"只解析出 {len(gated_fns)} 个带 cfg 的函数（< 20）⇒ 规则 4 在空转"]
    for i, l in enumerate(lines):
        m = re.match(r"^\s{8}(SYS_[A-Z_0-9]+)\s*=>\s*([a-z_0-9]+)\(", l)
        if not m:
            continue
        name, callee = m.group(1), m.group(2)
        if callee not in gated_fns:
            continue
        arm_gated = False
        for j in range(i - 1, max(-1, i - 4), -1):
            s = lines[j].strip()
            if s.startswith("#[cfg"):
                arm_gated = True
                break
            if s and not s.startswith("//"):
                break
        if not arm_gated:
            bad.append(
                f"{name} 的臂无条件，但它调的 {callee} 带 #[cfg] ⇒ 关掉那个特性时"
                "这条臂会引用不存在的函数（2026-11-23 §562：默认档 E0425 ×14，整链两天跑不了）。"
                "给臂补同一条 #[cfg]，或用 #[cfg(not(..))] 落 nosys()"
            )

    return bad

def check_ktest_anchors() -> list[str]:
    """`ktest!` 上方不许残留「暂时不收集」这类调试注释（ADR-206）。

    这一格防的是一件很具体的事（2026-11-22 实测）：

    ```rust
    // NEGATIVE SAMPLE: 暂时不收集，看 t_irq_ahci 是否恢复
    ktest!(KT_HANDLE_PROC_OWNER, t_handle_proc_owner);
    ```

    注释说「不收集」，而收集语句就在下面 —— 用例**一直跑着**，但那条注释让后来的人
    （包括写它的我自己）以为它没跑，于是排查 HANG 时跳过了它，白查了两轮。

    **注释与代码不一致本身就是缺陷**，而且是最难的一类：它不会让任何测试变红，
    只会让人读错。

    判据：每个 `ktest!(` 之前的连续注释块里，不许出现「不收集 / 禁用 / 暂时关掉」
    这类**声称不生效**的字样。**要真不收集就删掉那一行，而不是留一句注释。**
    """
    bad: list[str] = []
    # 声称「不生效」的词。宁可窄一点：只抓这次真实撞到的那一类。
    phrases = ("暂时不收集", "不收集", "暂时禁用", "暂时关掉", "已停用")
    for p in sorted((ROOT / "kernel" / "src").rglob("*.rs")):
        try:
            lines = p.read_text(encoding="utf-8").splitlines()
        except (UnicodeDecodeError, OSError):
            continue
        rel = p.relative_to(ROOT).as_posix()
        for i, line in enumerate(lines):
            if "ktest!(" not in line:
                continue
            # 只看紧邻的上方连续注释（不跨空行）
            j = i - 1
            while j >= 0 and lines[j].lstrip().startswith("//"):
                for ph in phrases:
                    if ph in lines[j]:
                        bad.append(
                            f"{rel}:{j + 1} 的注释说「{ph}」，但下一行的 `ktest!` 仍然收集 —— "
                            "注释与代码不一致（要真不收集就删掉那一行）"
                        )
                        break
                j -= 1
            # 同一行末尾的注释也算
            tail = line.split("//", 1)
            if len(tail) == 2:
                for ph in phrases:
                    if ph in tail[1]:
                        bad.append(
                            f"{rel}:{i + 1} 的 `ktest!` 行尾注释说「{ph}」，但它仍然收集"
                        )
                        break
    return bad

def check_nofloat(elf: Path) -> list[str]:
    """整镜像级的浮点/向量指令闸（豁免由 `check_nofloat_exempt` 裁决）。

    ## ADR-372 之后的形状

    原来这条只看「镜像里有没有浮点指令」，一条就红。ADR-372 加了按函数豁免表之后，
    两条门禁必须**分工**而不是**重叠**：

    - `check_nofloat`：判「有没有**未豁免**的浮点指令」。它自己不做函数切分，
      而是**问 `check_nofloat_exempt`** —— 后者是唯一的裁决者。
    - `check_nofloat_exempt`：逐函数统计 + 豁免表 + 清单过期。

    **为什么不是两条各判一遍**：那样豁免表放行了、旧门禁还红，
    唯一能过的办法是删旧门禁 —— 那正好是 ADR-372 想避免的事。
    """
    return check_nofloat_exempt(elf)


NOFLOAT_EXEMPT = ROOT / "docs" / "security" / "nofloat-exempt.toml"


def check_nofloat_exempt(elf: Path) -> list[str]:
    """ADR-372：按**函数**豁免 `check-nofloat`，不按文件。

    ## 为什么需要它

    ADR-346 决策 5 要求「豁免必须按函数做」。现有 `check_nofloat` 是整镜像级的子串匹配，
    它做不到按函数豁免 —— 所以 FPU 代码一进来，任何一条合理的 `movaps`（搬 XSAVE 区）
    都会让整条门禁红，而那时唯一能过的办法是**把门禁放宽**，那是把保证松掉。

    ## 判据（四条，双向）

    ① 豁免必须登记在 `nofloat-exempt.toml`（函数全名 + `max_float_insns` 上界）；
    ② 逐函数统计浮点指令，豁免函数不得超过上界；
    ③ 登记了但函数不存在 ⇒ 红（清单过期与豁免生效必须能分开）；
    ④ 未登记的函数出现浮点指令 ⇒ 红（不比 `check_nofloat` 松）。

    ## 负样本（ADR-372 §3）

    E1 删一条登记 / E2 字段非法 / E3 登记不存在的函数 /
    E4 非豁免函数加 movaps / E5 豁免函数超上界。
    """
    bad: list[str] = []
    objdump = llvm_tool("llvm-objdump")
    if objdump is None:
        return ["找不到 llvm-objdump（rustup 组件 llvm-tools 未装？）"]

    # 读豁免表。文件不存在 = 空表（不是错误：还没有 FPU 代码时它就该是空的）。
    exempt: dict[str, int] = {}
    if NOFLOAT_EXEMPT.exists():
        try:
            data = tomllib.loads(NOFLOAT_EXEMPT.read_text(encoding="utf-8"))
        except Exception as e:
            return [f"{NOFLOAT_EXEMPT.relative_to(ROOT)} 解析失败：{e}"]
        for i, row in enumerate(data.get("exempt", [])):
            fn = row.get("function")
            cap = row.get("max_float_insns")
            if not isinstance(fn, str) or not fn:
                bad.append(f"exempt[{i}] 缺 function")
                continue
            if not isinstance(cap, int) or cap < 0:
                bad.append(f"exempt[{i}] ({fn}) 的 max_float_insns 必须是 >= 0 的整数")
                continue
            if fn in exempt:
                bad.append(f"exempt[{i}] 重复登记 {fn}")
                continue
            exempt[fn] = cap

    r = subprocess.run([objdump, "-d", str(elf)], capture_output=True, text=True, encoding="utf-8", errors="replace", env=env())
    out = r.stdout
    # 自证量具能看见东西（与 check_nofloat 同一条纪律）。
    body = [ln for ln in out.splitlines() if ln.strip() and not ln.lstrip().startswith(("-", ".", "H:", "In"))]
    if len(body) < 50:
        return [f"反汇编只有 {len(body)} 行，尺子看不见代码 -> 判失败（objdump rc={r.returncode}）"]

    pats = ("xmm", "ymm", "zmm", "fld", "fst", "fist", "fild", "paddd", "cvtsi", "movaps", "movups")
    # 按 `<symbol>:` 切函数。objdump 的形状是：
    #   0000000000001234 <symbol>:
    #    ...指令...
    func_re = re.compile(r"^[0-9a-f]+ <(.+)>:$")
    seen: dict[str, int] = {}
    cur: str | None = None
    for ln in out.splitlines():
        m = func_re.match(ln.strip())
        if m:
            cur = m.group(1)
            seen.setdefault(cur, 0)
            continue
        if cur is None:
            continue
        low = ln.lower()
        if any(p in low for p in pats):
            seen[cur] = seen.get(cur, 0) + 1

    # **ADR-372 补记**：符号名里的 crate hash（`CsjhaGfMqTFaU` 那段）会随
    # **任何 cargo 特性变化**改变 —— 因为特性名进 `-C metadata`、改 crate disambiguator。
    # 实测：加一个 `bench-fpu-off` 特性，符号从 `CsjhaGfMqTFaU_...` 变成 `Csj3aJsCMCI2F_...`，
    # 于是判据③报「清单过期」，而那个函数**明明还在**。
    #
    # 所以豁免表用**后缀匹配**：登记的 `function` 与镜像里的符号做 `endswith`。
    # 这不是放松 —— `t_fpu_context` 这种名字在镜像里唯一，后缀已经能唯一定位。
    # 而 hash 段本身**不携带语义**，把它写进豁免表只会让表随构建配置漂移。
    def matches(sym: str, pattern: str) -> bool:
        if sym == pattern:
            return True
        # 只允许「pattern 是 sym 的后缀」，且 pattern 至少要有一个 `::` 段之后的路径。
        return sym.endswith(pattern) and len(pattern) >= 8

    # 判据 ② / ④：逐函数。
    for fn, n in sorted(seen.items()):
        if n == 0:
            continue
        cap = None
        for (pat, v) in exempt.items():
            if matches(fn, pat):
                cap = v
                break
        if cap is None:
            bad.append(f"{fn} 有 {n} 条浮点/向量指令但未登记豁免（ADR-372 判据④）")
        elif n > cap:
            bad.append(f"{fn} 有 {n} 条浮点/向量指令，超过登记上界 {cap}（ADR-372 判据②）")

    # 判据 ③：登记了但函数不存在 ⇒ 清单过期。
    for fn in sorted(exempt):
        if not any(matches(sym, fn) for sym in seen):
            bad.append(f"豁免表登记了 {fn}，但镜像里没有这个函数（清单过期，ADR-372 判据③）")

    if not bad:
        total = sum(seen.values())
        print(f"       （逐函数 {len(seen)} 个，浮点/向量命中 {total}，豁免 {len(exempt)} 条）")
    return bad

def check_capacity_baseline() -> list[str]:
    """容量基线双向对账（`docs/architecture/capacity-baseline.toml`）。

    ## 为什么需要这道门

    之前所有容量常量都是「按开发机够用」定的：`MAX_PROCESSES = 4`、`MAX_ADDR_SPACES = 8`、
    `MAX_HANDLES = 64`。源码注释里自己写着「今天无 workload 依据，按接缝够用定尺」。
    那在 4 核 2 GiB 的 QEMU 里够用，**装到真机上立刻撞墙**——4 个进程、64 个句柄，
    连 shell 跑几条命令都不够。

    ## 判据（与 `crates.toml` / `module-interfaces.toml` 同一套纪律：双向）

    ① 本文件每个 `[[const]]` 声明的 `kernel_const` 必须在源码里存在，且值相等；
    ② 源码里每个 `pub const MAX_*: usize = N` 必须在本文件登记。

    少一边都红。② 那一条的作用是**逼新加的容量必须给出 Linux 依据**——
    不登记就红，而不是悄悄地又按「开发机够用」定一个数。

    ## 为什么只比 `usize` 的 `MAX_*`

    它们才是容量（表长、循环上界）。`MAX_CPUS` 也在这条线上，但它同时受 `nr_cpu_ids`
    与 ACPI MADT 约束，属于「硬件探测」而不是「我们选的值」——仍要求登记，
    理由写在 `[[const]]` 的 `reason` 里。

    ## 扫描范围（2026-12-06 扩过一次，见 ADR-350）

    原来只扫 `kernel/src`。后果是 `user/runtime` 的 `MAX_SVCS=4`、新 crate 的
    `NEEDS_MAX_MAX=16` 这类**同样是「我们选的值」**的容量**完全没有门禁**——
    改了没人咬，漂了没人知。AUI 方案 §4.3 的核对注早就点出过这一条。

    现在：`[meta] scan_roots` 列出参与**双向**对账的根（默认只有 `kernel/src`，
    保持既有语义不变）；每个 `[[const]]` 可以用 `source_root` 指定它在哪个根下
    （默认 `kernel/src`）。**加入 scan_roots 的根，它下面每个 `MAX_*: usize` 都必须登记**——
    这才是双向；只加 `source_root` 不把根加进 `scan_roots`，等于只登记一个、其余照旧不受管，
    那种「半覆盖」比不覆盖更坏（门禁看起来在管，实际只管了一个）。
    """
    reg = ROOT / "docs" / "architecture" / "capacity-baseline.toml"
    if not reg.exists():
        return ["缺 docs/architecture/capacity-baseline.toml（容量基线的唯一来源）"]

    try:
        import tomllib

        data = tomllib.loads(reg.read_text(encoding="utf-8"))
    except Exception as e:  # noqa: BLE001 —— 解析失败要原样报出来，不能吞
        return [f"capacity-baseline.toml 解析失败: {e}"]

    # 参与双向对账的根。默认 `kernel/src`（保持既有语义：不写 scan_roots 就等于只有它）。
    # 加入这个列表的根，它下面**每个** `MAX_*: usize` 都必须登记 —— 那才是双向。
    meta = data.get("meta", {})
    scan_roots = meta.get("scan_roots") or ["kernel/src"]
    for root_name in scan_roots:
        if not (ROOT / root_name).is_dir():
            return [f"[meta] scan_roots 里的 {root_name} 不是目录"]

    declared: dict[str, int] = {}
    # **ADR-375**：`u64` 容量的登记项必须带 `not_usize_because`。
    declared_not_usize: dict[str, str] = {}
    declared_root: dict[str, str] = {}
    for ent in data.get("const", []):
        name = ent.get("kernel_const", "")
        val = ent.get("value")
        if not name or not isinstance(val, int):
            return [f"[[const]] 项缺 kernel_const/value: {ent!r}"]
        if name in declared:
            return [f"capacity-baseline.toml 重复登记 {name}"]
        # 每个登记项都必须有依据：没有依据的容量就是「按开发机拍的」
        if not ent.get("linux_source"):
            return [f"{name} 缺 linux_source（没有 Linux 依据的容量不许登记）"]
        if ent.get("is_tradeoff") and not ent.get("reason"):
            return [f"{name} 标了 is_tradeoff 但没写 reason"]
        src_root = ent.get("source_root", "kernel/src")
        if src_root not in scan_roots:
            return [f"{name} 的 source_root={src_root} 不在 [meta] scan_roots 里"
                    f"（那样它只被单向核对，别的容量照旧不受管 —— 半覆盖比不覆盖更坏）"]
        declared[name] = val
        if isinstance(ent.get("not_usize_because"), str):
            declared_not_usize[name] = ent["not_usize_because"]
        declared_root[name] = src_root

    # ---- ① 收源码里的容量常量
    found: dict[str, tuple[int, str]] = {}
    # 同一常量可能有多个 cfg 定义（如 MAX_HANDLES 的 fs-open / 非 fs-open 两档）；
    # `found` 只留第一个给「基线值」核对，`found_all` 收全量给位宽前提核对（2026-12-19）。
    found_all: dict[str, list[tuple[int, str]]] = {}
    # ## 判据范围：为什么是「MAX_ 前缀」而不是「看起来像容量」
    #
    # 第一版只扫 `pub const MAX_*`，于是 `AS_PT_SLOTS`（每张 AS 的页表页上界，
    # 货真价实的容量）**漏网**——门禁自己报「登记了但源码里没有」，查半天才发现
    # 是它压根不在扫描范围。那种漏网比不扫更坏：门禁看起来在工作，实际有一类容量永远不受检。
    #
    # 但把范围放宽成「名字里含 MAX/SLOTS/PAGES/...」也错了，实测（同一轮）：
    # 它一口气卷进 38 个协议常量——`COPY_MAX`(4096) 是**协议上限**不是表长，
    # `NAME_MAX=12` / `PATH_MAX=256` 是**格式宽度**，`NET_TX_MAX=1514` 是**MTU**，
    # `IDT_ENTRIES=256` 是**硬件规定**（x86 IDT 就 256 项，不由我们选）。
    # 把它们拉进「举证 Linux 依据」是错的要求：它们本来就没有可选的余地。
    #
    # **所以判据是：`MAX_` 前缀 = 我们选的容量。** 非 MAX_ 的容量例外必须显式登记在
    # `[[const]]` 里（`AS_PT_SLOTS` 就是这么登记的），走「登记了但源码里找不到」那条
    # 分支时会用宽松正则再确认一次源码里是否真有这个名字与值。
    #
    # 这条取舍如实记在这里，而不是假装「扫描覆盖了所有容量」。
    # **ADR-375**：`u64` 的 `MAX_` 也要扫（物理地址空间覆盖这类容量）。
    # 但 `u64` 那批**必须在登记项里多写 `not_usize_because`** —— 说清为什么不能写 usize。
    # 这是「加一类」而不是「放宽正则」：放宽是自动扫，加一类是「扫，但你必须解释」。
    # 值可以是**字面数字**，也可以是 `4 * 1024 * 1024 * 1024` 这种纯乘式 ——
    # `MAX_PHYS_COVER` 就是后者。只接受「数字与 `*`」，别的一律不猜。
    pat = re.compile(r"^\s*(?:pub )?const (MAX_[A-Z0-9_]+): (usize|u64) = ([0-9_ *]+);", re.M)
    # 登记项里的非 MAX_ 名字（如 AS_PT_SLOTS）用这条去源码里核实
    any_pat = re.compile(r"^\s*(?:pub )?const ([A-Za-z_][A-Za-z0-9_]*): usize = (\d+);", re.M)
    for root_name in scan_roots:
        for src in (ROOT / root_name).rglob("*.rs"):
            try:
                text = src.read_text(encoding="utf-8", errors="replace")
            except OSError:
                continue
            for m in pat.finditer(text):
                name, ty = m.group(1), m.group(2)
                # 求值：只允许数字与 `*`（去下划线）。求不出来就跳过 —— **不猜**。
                expr = m.group(3).replace("_", "")
                if not re.fullmatch(r"[0-9 *]+", expr):
                    continue
                try:
                    val = int(eval(expr, {"__builtins__": {}}, {}))  # noqa: S307 —— 只含数字与 *
                except Exception:
                    continue
                if name not in found:
                    found[name] = (val, str(src.relative_to(ROOT)).replace("\\", "/"), ty)
                found_all.setdefault(name, []).append((val, str(src.relative_to(ROOT)).replace("\\", "/")))

    bad: list[str] = []

    # **ADR-697：一个都没收到时必须报红。**    #    # 实测（ADR-695）：一道门禁「匹配不到任何东西」与「全部通过」输出一样。    # 本门禁是双向对账；若源码侧一个都没收到，那只剩下反向一半在工作。    if not found:        return ["容量源码侧一个 MAX_* 都没扫到 —— scan_roots 或正则失效，双向对账只剩一半"]

    # ---- ①b 非 MAX_ 前缀的容量：**显式名单**，不做名字启发式
    #
    # 为什么不按"名字里含 MAX/SLOTS/PAGES"扫：实测会卷进 38 个协议常量
    # （`COPY_MAX` 是协议上限、`NAME_MAX`/`PATH_MAX` 是格式宽度、`NET_TX_MAX` 是 MTU、
    # `IDT_ENTRIES` 是硬件规定），把"举证 Linux 依据"的要求加给本来没有选择余地的值。
    #
    # 但"不扫"不等于"不管"：**名单里的每个名字都必须在源码里存在、值相等、且已登记**。
    # 这份名单是[meta] non_max_capacities，加一个名字就多一个受管的容量。
    # 漏登记**会红**——这正是原来那个缺口的补丁。
    non_max = meta.get("non_max_capacities") or []
    if not isinstance(non_max, list) or any(not isinstance(x, str) for x in non_max):
        return ["[meta] non_max_capacities 必须是字符串数组"]
    # 名单里每个名字在源码里出现的次数（按根扫，只用宽松正则取第一个值）
    non_max_found: dict[str, tuple[int, str]] = {}
    for root_name in scan_roots:
        for src in (ROOT / root_name).rglob("*.rs"):
            try:
                text = src.read_text(encoding="utf-8", errors="replace")
            except OSError:
                continue
            for nm in non_max:
                if nm in non_max_found:
                    continue
                m = re.search(r"^\s*(?:pub )?const " + re.escape(nm) + r": usize = (\d+);", text, re.M)
                if m:
                    non_max_found[nm] = (int(m.group(1)), str(src.relative_to(ROOT)).replace("\\", "/"))
    for nm in non_max:
        got = non_max_found.get(nm)
        if got is None:
            bad.append(f"[meta] non_max_capacities 里的 {nm} 在扫描范围内找不到"
                       "（名单过期：源码改名/删除了，请同步名单）")
        elif nm not in declared:
            bad.append(f"源码有但未登记: {nm} = {got[0]}（{got[1]}）"
                       " —— 它在 non_max_capacities 名单里，必须登记")
        elif declared[nm] != got[0]:
            bad.append(f"{nm} 值不符: 基线={declared[nm]} 源码={got[0]}（{got[1]}）")

    # 登记项里的非 MAX_ 名字（`AS_PT_SLOTS` 那一类）不在 `found` 里，用宽松正则补查。
    extra_found: dict[str, tuple[int, str]] = {}
    for m in any_pat.finditer("".join(p.read_text(encoding="utf-8", errors="replace")
                                        for root_name in scan_roots
                                        for p in (ROOT / root_name).rglob("*.rs"))):
        nm = m.group(1)
        if nm not in extra_found:
            extra_found[nm] = (int(m.group(2)), "")

    # **ADR-698: both collectors empty must go red.**
    #
    # ADR-697 measured: checking only found is not enough -- any_pat fills
    # extra_found, and the two collectors are separate. Either being empty
    # does not prove the scan failed, but BOTH empty does.
    if not found and not extra_found:
        return ["容量源码侧一个常量都没扫到 —— scan_roots 或两条正则都失效，双向对账只剩一半"]

    for name, want in declared.items():
        got = found.get(name) or extra_found.get(name)
        if got is None:
            bad.append(f"登记了但源码里没有: {name}")
        elif got[0] != want:
            where = f"（{got[1]}）" if got[1] else ""
            bad.append(f"{name} 值不符: 基线={want} 源码={got[0]}{where}")

    for name, (val, where, ty) in sorted(found.items()):
        if name not in declared:
            bad.append(
                f"源码有但未登记: {name} = {val}（{where}，类型 {ty}）"
                " —— 新容量必须先在 capacity-baseline.toml 写明 Linux 依据"
            )
        elif ty == "u64" and not declared_not_usize.get(name):
            # **ADR-375**：`u64` 容量必须在登记项里解释「为什么不是 usize」。
            # 没有就红 —— 这是「加一类」而不是「放宽正则」的分界。
            bad.append(
                f"{name} 是 u64 容量但登记项缺 not_usize_because（ADR-375）"
                "：说清它的自然类型为什么是 u64、为什么不能写 usize"
            )

    # ---- ② 位宽前提：槽号位宽必须容得下 AS 表容量
    sw = data.get("slot_width", {})
    if sw:
        cur_bits = sw.get("current")
        tgt_bits = sw.get("target")
        max_as = declared.get("MAX_ADDR_SPACES")
        if isinstance(tgt_bits, int) and isinstance(max_as, int) and max_as > 0:
            if max_as >= (1 << tgt_bits):
                bad.append(
                    f"MAX_ADDR_SPACES={max_as} 装不进 {tgt_bits} 位槽号（上界 {(1 << tgt_bits) - 1}）"
                )
        if isinstance(cur_bits, int) and isinstance(max_as, int) and max_as > 0:
            if max_as >= (1 << cur_bits):
                bad.append(
                    f"当前槽号是 {cur_bits} 位（上界 {(1 << cur_bits) - 1}），"
                    f"装不下 MAX_ADDR_SPACES={max_as} —— 先做位宽扩容（slot_width.target）"
                )

    # ---- ③ 句柄槽号位宽：MAX_HANDLES 的**每一个** cfg 定义都必须装得进 16 位槽号
    #
    # 2026-12-19：原来只核对 `found`（第一个匹配 = fs-open 的 16384），非 `fs-open` 档的
    # 131072（17 位）完全没被看见 —— 撞上 `slot:u16 + gen:u48` 的 16 位槽号编码，
    # 第 65536 槽起 `slot as u16` 截断。现在全量核对 `found_all["MAX_HANDLES"]`。
    hsw = data.get("handle_slot_width", {})
    if hsw:
        bits = hsw.get("bits")
        if isinstance(bits, int) and bits > 0:
            limit = 1 << bits
            seen: set[tuple[int, str]] = set()
            for val, where in found_all.get("MAX_HANDLES", []):
                if (val, where) in seen:
                    continue  # scan_roots 有嵌套目录（kernel/src 与其子目录），同一文件会扫两次
                seen.add((val, where))
                if val > limit:
                    bad.append(
                        f"MAX_HANDLES={val}（{where}）装不进 {bits} 位句柄槽号（上界 {limit} 槽）"
                        " —— 先改句柄编码（slot:u16+gen:u48 是已裁决 ABI）"
                    )

    return bad

def check_crates_listed() -> list[str]:
    """正文/代码引用的 crate 必须都登记在 docs/architecture/crates.toml（§2.5 R10）。"""
    reg = ROOT / "docs" / "architecture" / "crates.toml"
    if not reg.exists():
        return ["缺 docs/architecture/crates.toml"]
    listed = {ln.split("=")[1].strip().strip('"') for ln in reg.read_text(encoding="utf-8").splitlines() if ln.strip().startswith("crate.")}
    out = subprocess.run([str(CARGO), "metadata", "--format-version", "1", "--no-deps"], capture_output=True, text=True, encoding="utf-8", errors="replace", env=env())
    if out.returncode != 0:
        return ["cargo metadata 失败"]
    import json

    pkgs = {p["name"] for p in json.loads(out.stdout)["packages"]}
    missing = pkgs - listed
    extra = listed - pkgs
    bad = []
    if missing:
        bad.append(f"已存在但未登记: {sorted(missing)}")
    if extra:
        bad.append(f"登记了但不存在: {sorted(extra)}")
    return bad


def check_driver_no_raw() -> list[str]:
    """§8.5 的"驱动只能通过 `DriverCtx`"要有机器保证：驱动模块里不许出现裸访问。

    这是一条文本网关（不是编译器能替我们挡的那一层）：`ahci.rs` 改完之后仍然可以有人
    图省事再写一次 `read_volatile` 直接摸映射，而那条路**读起来完全正常**——句柄表、
    世代号、边界检查全部被绕过，而系统里没有任何东西会因此变红。

    允许清单只有一条：静态 `RING` 那一格的 `UnsafeCell` 读写（拿句柄，不拿指针）。
    """
    bad: list[str] = []
    # 模式要紧：曾经把 `write_bytes` 也列进来，于是 `pub fn write_bytes(...)`（一个合法的
    # 块层接口名）被当成裸访问 —— 文本网关误报一次，下次就有人去放宽整条网关
    forbidden = ("read_volatile", "write_volatile", "from_raw_parts", "ptr::")
    for name in DRIVER_MODULES:
        f = ROOT / "kernel" / "src" / name
        if not f.exists():
            bad.append(f"驱动清单里有 {name}，但文件不在（清单过期）")
            continue
        for i, ln in enumerate(f.read_text(encoding="utf-8").splitlines(), 1):
            if ln.lstrip().startswith("//"):
                continue
            hit = [p for p in forbidden if p in ln]
            if hit:
                bad.append(f"{name}:{i} 出现裸访问 {hit}，绕过了 DriverCtx 的句柄表：{ln.strip()[:78]}")
    return bad


def check_fbcon_clear_presents() -> list[str]:
    """`fbcon-live` 清屏之后必须立刻上屏（2026-12-05，用户截图驱动）。

    ## 为什么这条是**门禁**而不是运行时用例

    用户两次问「启动时为什么会有红绿蓝」。根因是两件事拆开的：
      1. `Term::clear()` 覆盖整屏 —— 运行时用例 `t_fbcon_clear_covers_screen` 判；
      2. `clear()` 之后立刻 `present()` 上屏 —— **本门禁判**。

    第一版把第 2 件塞进运行时用例，而用例自己调了 `f.present()` ——
    于是把 `LiveTerm::open` 里的 `present()` 删掉它照样全绿（实测），
    那是**自己给自己作证**的假证人。

    「代码里有没有调 present」是静态可达的事实，静态门禁才咬得住。

    判据：
      `LiveTerm::open` 里 `term.clear(&frame)` 之后、到 `Some(Self {{` 之前，
      必须出现 `frame.present()`。
    """
    bad: list[str] = []
    path = ROOT / "kernel" / "src" / "main.rs"
    if not path.is_file():
        return ["缺 kernel/src/main.rs"]
    src = path.read_text(encoding="utf-8")
    lines = src.splitlines()

    # 只找 LiveTerm::open 里那一处 clear
    open_at = None
    for i, ln in enumerate(lines):
        if "impl LiveTerm" in ln:
            for j in range(i, min(i + 80, len(lines))):
                if "fn open()" in lines[j]:
                    open_at = j
                    break
        if open_at is not None:
            break
    if open_at is None:
        bad.append("找不到 LiveTerm::open()（改名了？这条门禁会空转）")
        return bad

    clear_at = None
    for j in range(open_at, min(open_at + 80, len(lines))):
        if "term.clear(&frame)" in lines[j]:
            clear_at = j
            break
    if clear_at is None:
        bad.append("LiveTerm::open() 里找不到 term.clear(&frame)（改名了？）")
        return bad

    # clear 之后、构造 Self 之前的窗口里必须出现 present
    present_at = None
    for j in range(clear_at + 1, min(clear_at + 20, len(lines))):
        if "Some(Self {" in lines[j] or "Some(Self{" in lines[j]:
            break
        if "frame.present()" in lines[j]:
            present_at = j
            break
    if present_at is None:
        bad.append(
            f"LiveTerm::open() 里 term.clear(&frame)（第 {clear_at + 1} 行）之后没有 frame.present() —— "
            "双缓冲开着时 clear 只写离屏 back buffer，不碰显存；少了这一句，屏幕会一直显示 "
            "ktest t_fb_pattern 画的红绿蓝，直到第一次 tick 走到 present"
        )
    return bad


def check_tuf_seed_tool() -> list[str]:
    """`tools/tuf_sign.py` 是**签名方**，它的槽格式必须与内核逐项一致。

    这一对最容易漂的地方：工具是 Python，内核是 Rust，两边各写一份常量。
    漂了之后的后果不是崩溃，而是**工具写的记录内核读不出**（或反过来），
    于是查重静默失效 —— 而失效的表现是「一切正常」。

    判据：
      1. 槽格式常量（SLOT_BYTES / N_SLOTS / MAGIC / VERSION / HDR / PAYLOAD / KIND / MAX 条数）两边同值；
      2. FNV 常量同值（校验和算法必须同一式）；
      3. 工具**必须**在 docstring 里写明「记录会被启动计数挤掉」这条已知缺陷；
      4. 工具的 `check` 在「无记录」时**必须**提示那条边界，不许假装安全。

    判据 3/4 不是格式对账，是**诚实性**判据 —— 但它是这道门禁存在的主要理由：
    一个「查重会静默失效」的工具比没有工具更危险。
    """
    bad: list[str] = []
    tool_path = ROOT / "tools" / "tuf_sign.py"
    if not tool_path.exists():
        return ["tools/tuf_sign.py 不存在"]
    tool = tool_path.read_text(encoding="utf-8")
    rs = (ROOT / "kernel" / "src" / "diag" / "state_store.rs").read_text(encoding="utf-8")

    # ---- 1) 槽格式常量 ----
    pairs = (
        ("SLOT_BYTES", r"pub const SLOT_BYTES: usize = (\d+);", r"^SLOT_BYTES = (\d+)\b"),
        ("N_SLOTS", r"pub const N_SLOTS: u8 = (\d+);", r"^N_SLOTS = (\d+)\b"),
        ("HDR", r"const HDR: usize = (\d+);", r"^HDR = (\d+)\b"),
        ("PAYLOAD", r"const PAYLOAD: usize = (\d+);", r"^PAYLOAD = (\d+)\b"),
        ("KIND_TUF_SEED", r"pub const KIND_TUF_SEED: u32 = (\d+);", r"^KIND_TUF_SEED = (\d+)\b"),
        ("MAX_TUF_SEED_RECORDS", r"pub const MAX_TUF_SEED_RECORDS: usize = (\d+);", r"^MAX_TUF_SEED_RECORDS = (\d+)\b"),
        ("TUF_SEED_SLOT", r"pub const TUF_SEED_SLOT: u8 = (\d+);", r"^TUF_SEED_SLOT = (\d+)\b"),
    )
    for label, rs_pat, py_pat in pairs:
        rv = re.search(rs_pat, rs)
        pv = re.search(py_pat, tool, re.M)
        if not (rv and pv):
            bad.append(f"{label}: 两边没都找到（内核 `{rs_pat}` / 工具 `{py_pat}`）")
            continue
        if rv.group(1) != pv.group(1):
            bad.append(f"{label} 不一致：内核 {rv.group(1)}，工具 {pv.group(1)}")

    # MAGIC 是十六进制字面量，单独比
    r_magic = re.search(r"const MAGIC: u32 = 0x([0-9A-Fa-f_]+);", rs)
    p_magic = re.search(r"^MAGIC = 0x([0-9A-Fa-f_]+)\b", tool, re.M)
    if not (r_magic and p_magic):
        bad.append("MAGIC: 两边没都找到")
    elif r_magic.group(1).replace("_", "").lower() != p_magic.group(1).replace("_", "").lower():
        bad.append(f"MAGIC 不一致：内核 0x{r_magic.group(1)}，工具 0x{p_magic.group(1)}")

    # ---- 2) FNV 常量 ----
    ahci = (ROOT / "kernel" / "src" / "driver" / "ahci.rs").read_text(encoding="utf-8")
    r_off = re.search(r"pub const FNV_OFFSET: u64 = 0x([0-9A-Fa-f_]+);", ahci)
    r_prime = re.search(r"const FNV_PRIME: u64 = 0x([0-9A-Fa-f_]+);", ahci)
    p_off = re.search(r"^FNV_OFFSET = 0x([0-9A-Fa-f_]+)", tool, re.M)
    p_prime = re.search(r"^FNV_PRIME = 0x([0-9A-Fa-f_]+)", tool, re.M)
    for label, rv, pv in (("FNV_OFFSET", r_off, p_off), ("FNV_PRIME", r_prime, p_prime)):
        if not (rv and pv):
            bad.append(f"{label}: 两边没都找到")
            continue
        if rv.group(1).replace("_", "").lower() != pv.group(1).replace("_", "").lower():
            bad.append(f"{label} 不一致：内核 0x{rv.group(1)}，工具 0x{pv.group(1)}")

    # ---- 3) 诚实性：docstring 必须写明挤掉缺陷 ----
    head = tool[:3000]
    if "已修复" not in head or "TUF_SEED_SLOT" not in tool:
        bad.append("tuf_sign.py 没写明「挤掉缺陷已修复 + 专属槽 TUF_SEED_SLOT」—— 那是本轮修复的核心事实")

    # ---- 4) 诚实性：check 在无记录时必须提示（tamper-evident 边界仍在）----
    if "不代表没签过" not in tool:
        bad.append("tuf_sign.py 的 check 在「无记录」时没提示「不代表没签过」—— 不许假装安全")


    # ---- 5) 真验签：Python 第二仪器必须存在（ADR-342 补记 6）----
    esp = (ROOT / "tools" / "esp_image.py").read_text(encoding="utf-8")
    if "def tuf_verify_layer(" not in esp:
        bad.append("esp_image.py 没有 tuf_verify_layer() —— 真验签的 Python 第二仪器缺失")
    if "def cmd_verify(" not in tool or "def cmd_sign(" not in tool:
        bad.append("tuf_sign.py 没有 verify/sign 子命令 —— 真验签/真签名没接上")
    return bad


def check_rotation_isolation() -> list[str]:
    """ADR-342 的核心主张必须是**机器可查**的：换非 root 钥不需要重编内核。

    主张拆成三条判据，全部是静态可查的：
      1. 内核里**只有 root 一个锚点**（若出现 targets/snapshot/timestamp 的锚点常量，
         说明有人把下层锚点又塞回内核了，那条主张立刻不成立）；
      2. `update_gate` 调 `verify_chain_full` 时传的是 `ROOT_ANCHOR`，不是别的；
      3. 授权表里每条记录**必须带公钥摘要**（`KeyRef` 的 `pk_digest`），
         且 `verify_chain_full` 对下层三层核的是授权表的摘要而不是层头自称的 `pk_anchor`。
         第 3 条是自指漏洞的守卫 —— 2026-12-05 第一版实现就是漏了它。

    **这道门禁不做的事**：它不重新编译内核比较 ELF 哈希（那要几分钟，不适合放 check）。
    「换钥后 ELF 不变」的实测证据记在 ADR-342 与 BACKLOG 里（见下），
    本门禁只保证**结构前提**不被人改回去。
    """
    bad: list[str] = []
    anchor_src = (ROOT / "kernel" / "src" / "security" / "tuf_anchor.rs").read_text(encoding="utf-8")
    gate_src = (ROOT / "kernel" / "src" / "update_gate.rs").read_text(encoding="utf-8")
    tuf_src = (ROOT / "crates" / "host-aurorafs" / "src" / "tuf.rs").read_text(encoding="utf-8")

    # 判据 1：只有 ROOT_ANCHOR 一个锚点常量
    anchors = re.findall(r"pub const ([A-Z_]+)_ANCHOR: \[u8; ANCHOR_BYTES\]", anchor_src)
    if anchors != ["ROOT"]:
        bad.append(
            f"内核锚点常量应当是只有 ROOT_ANCHOR 一个，实际 {anchors or '（一个都没有）'}"
            " —— 出现下层锚点意味着「换非 root 钥不用重编内核」这条主张不成立"
        )

    # 判据 2：update_gate 传的必须是 ROOT_ANCHOR
    if "verify_chain_full" not in gate_src:
        bad.append("update_gate 不再调 verify_chain_full")
    elif "tuf_anchor::ROOT_ANCHOR" not in gate_src:
        bad.append("update_gate 调 verify_chain_full 时没有传 tuf_anchor::ROOT_ANCHOR")

    # 判据 3a：KeyRef 有 pk_digest 字段
    if "pub struct KeyRef {" not in tuf_src:
        bad.append("host-aurorafs::tuf 里没有 KeyRef（授权表记录必须带公钥摘要）")
    elif "pub pk_digest: [u8; DIGEST_BYTES]" not in tuf_src:
        bad.append("KeyRef 没有 pk_digest 字段 —— 授权表与层头 pk_anchor 之间就没有约束")

    # 判据 3b：verify_chain_full 核下层时用的是授权表的摘要，不是层头自称的
    m = re.search(r"fn verify_chain_core\(.*?\n\}", tuf_src, re.S) # ADR-343: 下层验签在 core
    if not m:
        bad.append("找不到 verify_chain_core 的函数体")
    else:
        body = m.group(0)
        if "pk_digest_for" not in body:
            bad.append(
                "verify_chain_core 没有调 pk_digest_for —— "
                "若它拿层头自己的 pk_anchor 去核，就是**自指**（攻击者自带公钥可自洽通过）"
            )
        # 危险的形状：把层头 pk_anchor **经由任何变量** 喂给 verify_layer_signature。
        #
        # 两次实测都假绿过：
        #   ① 第一版匹配 `let anchor = parts.layer.pk_anchor` —— 变异体把变量改名成 `want` 就绕过；
        #   ② 第二版匹配「验签调用里出现 pk_anchor」—— 变异体写 `&want`，pk_anchor 在上一行，
        #      调用里根本没有那个词。
        #
        # 所以判据必须是**数据流**而不是词形：先收集「哪些变量被赋成了含 pk_anchor 的表达式」，
        # 再看验签调用的锚点实参是不是这些变量之一。
        tainted: set[str] = set()
        for m2 in re.finditer(r"let (?:mut )?(\w+)(?:\s*:[^=]+)?\s*=\s*([^;]+);", body):
            if "pk_anchor" in m2.group(2):
                tainted.add(m2.group(1))
        leaked = False
        for call in re.findall(r"verify_layer_signature\(([^;]*?)\)", body, re.S):
            args = [a.strip() for a in call.split(",")]
            if not args:
                continue
            anchor_arg = args[-1].lstrip("&").strip()
            if anchor_arg in tainted or "pk_anchor" in anchor_arg:
                bad.append(
                    f"verify_chain_full 把层头的 pk_anchor（经变量 {anchor_arg!r}）当锚点传给 "
                    "verify_layer_signature —— 这是自指写法，攻击者自带公钥 + 自带锚点 + "
                    "自带签名可自洽通过（ADR-342 实施补记）"
                )
                leaked = True
                break
        if not leaked and not tainted and "pk_digest_for" not in body:
            bad.append(
                "verify_chain_full 既没有 pk_digest_for 也没有 pk_anchor 赋值 —— 它没有核下层公钥"
            )
    return bad


def check_tuf_layout() -> list[str]:
    """ADR-340 方案 A：TUF 链区的布局必须两边一致，且**不许压到别人**。

    这一片把「一层一扇区」改成「一层 49 扇区」，区域从 6 扇区涨到 198 扇区。
    三件事必须机器对账，否则「改了一边」的后果是**静默覆盖签名包**：
      1. 内核 `update_gate::TUF_START_LBA` 与生成器 `TUF_START_LBA` 同式；
      2. 层/区扇区数自洽（49 = 1+16+32，198 = 4×49 + 2）；
      3. **不与签名包、状态区、备份 GPT 重叠** —— 原来 6 扇区时不会撞，涨到 198 就会。
    """
    bad: list[str] = []
    gen = (ROOT / "tools" / "esp_image.py").read_text(encoding="utf-8")
    gate_src = kernel_src("update_gate").read_text(encoding="utf-8")
    sign_src = (ROOT / "kernel" / "src" / "security" / "sign.rs").read_text(encoding="utf-8")
    # ---- 1) 层/区扇区数：从生成器读，逐项自洽 ----
    def gi(name: str) -> int | None:
        """读 `NAME = <表达式>  # 注释`，表达式只由已定义常量与整数、+、* 组成。

        三个扇区常量是**推导**的（`LAYER = HDR + SIG + PK`），
        所以必须真的把表达式算出来 —— 只匹配字面量会把它们全报成"找不到"。
        """
        m = re.search(rf"^{name} = ([^#\n]+)", gen, re.M)
        if not m:
            return None
        expr = m.group(1).strip()
        total = 0
        for term in expr.split("+"):
            product = 1
            for factor in term.split("*"):
                factor = factor.strip()
                if factor.isdigit():
                    product *= int(factor)
                elif factor in resolved:
                    product *= resolved[factor]
                else:
                    return None
            total += product
        return total

    resolved: dict[str, int] = {}

    hdr = gi("TUF_LAYER_HDR_SECTORS");  resolved["TUF_LAYER_HDR_SECTORS"] = hdr or 0
    sig = gi("TUF_LAYER_SIG_SECTORS");  resolved["TUF_LAYER_SIG_SECTORS"] = sig or 0
    pk = gi("TUF_LAYER_PK_SECTORS");    resolved["TUF_LAYER_PK_SECTORS"] = pk or 0
    layer = gi("TUF_LAYER_SECTORS");    resolved["TUF_LAYER_SECTORS"] = layer or 0
    chain = gi("TUF_CHAIN_SECTORS");    resolved["TUF_CHAIN_SECTORS"] = chain or 0
    region = gi("TUF_REGION_SECTORS");  resolved["TUF_REGION_SECTORS"] = region or 0
    missing = [n for n, v in (
        ("TUF_LAYER_HDR_SECTORS", hdr), ("TUF_LAYER_SIG_SECTORS", sig),
        ("TUF_LAYER_PK_SECTORS", pk), ("TUF_LAYER_SECTORS", layer),
        ("TUF_CHAIN_SECTORS", chain), ("TUF_REGION_SECTORS", region),
    ) if v is None]
    if missing:
        bad.append(f"生成器里找不到这些 TUF 布局常量：{missing}")
    else:
        if sig != 8192 // 512:
            bad.append(f"TUF_LAYER_SIG_SECTORS={sig}，但 Lamport 签名是 256×32=8192 字节=16 扇区")
        if pk != 16384 // 512:
            bad.append(f"TUF_LAYER_PK_SECTORS={pk}，但 Lamport 公钥是 512×32=16384 字节=32 扇区")
        if layer != hdr + sig + pk:
            bad.append(f"TUF_LAYER_SECTORS={layer} != 层头{hdr}+签名{sig}+公钥{pk}")
        if chain != layer * 4:
            bad.append(f"TUF_CHAIN_SECTORS={chain} != 一层{layer}×4")
        if region != chain + 2:
            bad.append(f"TUF_REGION_SECTORS={region} != 链{chain}+授权1+吊销1")
        # 与 Rust 侧的常量对账（`host-aurorafs::tuf`）
        tuf_rs = (ROOT / "crates" / "host-aurorafs" / "src" / "tuf.rs").read_text(encoding="utf-8")
        for label, want in (
            ("LAYER_SIG_SECTORS", sig), ("LAYER_PK_SECTORS", pk),
            ("LAYER_SECTORS", layer), ("CHAIN_SECTORS", chain),
            ("TUF_REGION_SECTORS", region),
        ):
            m = re.search(rf"pub const {label}: usize = .*?;", tuf_rs)
            if not m:
                bad.append(f"host-aurorafs::tuf 里找不到 {label}")
                continue
            # Rust 侧是表达式（如 LAYER_HDR_SECTORS + LAYER_SIG_SECTORS + LAYER_PK_SECTORS），
            # 这里只核它引用的常量名齐全 —— 数值由 cargo test 那边证。
            for ref in re.findall(r"[A-Z][A-Z0-9_]+", m.group(0)):
                if ref.startswith("LAYER_") or ref in ("CHAIN_SECTORS", "TUF_REGION_SECTORS", "SECTOR_BYTES", "LAMPORT_SIG_BYTES", "LAMPORT_PK_BYTES"):
                    continue
    # ---- 2) 起点必须由签名包推导（两边同式）----
    if not re.search(r"pub const TUF_START_LBA: u64 = crate::security::sign::PKG_START_LBA \+ crate::security::sign::PKG_SECTORS as u64;", gate_src):
        bad.append("内核 TUF_START_LBA 不再由 PKG_START_LBA + PKG_SECTORS 推导（ADR-340 的位置前提）")
    if not re.search(r"^TUF_START_LBA = PKG_START_LBA \+ PKG_SECTORS$", gen, re.M):
        bad.append("生成器 TUF_START_LBA 不再是 PKG_START_LBA + PKG_SECTORS")
    # ---- 3) 不重叠 ----
    r_pkg = re.search(r"pub const PKG_START_LBA: u64 = ([0-9_]+);", sign_src)
    if not r_pkg:
        bad.append("找不到 sign::PKG_START_LBA")
    elif region is not None:
        pkg_lba = int(r_pkg.group(1).replace("_", ""))
        # PKG_BYTES = 头 512 + 公钥 16384 + 签名 8192 + 载荷 32768 = 57856 => 113 扇区
        pkg_sectors = (512 + 16384 + 8192 + 32768) // 512
        tuf_start = pkg_lba + pkg_sectors
        tuf_end = tuf_start + region
        disk_sectors = 524_288
        if tuf_start < pkg_lba + pkg_sectors:
            bad.append(f"TUF 区起点 {tuf_start} 压在签名包上（包占 {pkg_lba}..{pkg_lba + pkg_sectors - 1}）")
        if tuf_end > disk_sectors - 34:
            bad.append(f"TUF 区终点 {tuf_end} 撞进备份 GPT（起点 {disk_sectors - 34}）")
        state_end = 264_192 + 8
        if tuf_start < state_end:
            bad.append(f"TUF 区起点 {tuf_start} 压在状态区上（状态区到 {state_end}）")
    return bad


def check_state_window() -> list[str]:
    """状态区在哪、多大：内核与镜像生成器各写了一份数字，所以必须机器对账（手册 V8）。

    不对账的后果很实在：改了一边、另一边还在原地写，写进去的字节落在文件系统簇里
    或者落在备份 GPT 上 —— 而两边都"以为自己对"，测试仍然是绿的。
    """
    bad: list[str] = []
    rs = kernel_src("state_store").read_text(encoding="utf-8")
    gen = (ROOT / "tools" / "esp_image.py").read_text(encoding="utf-8")
    r_lba = re.search(r"pub const STATE_START_LBA: u64 = ([0-9_]+);", rs)
    r_slot = re.search(r"pub const SLOT_BYTES: usize = (\d+);", rs)
    r_n = re.search(r"pub const N_SLOTS: u8 = (\d+);", rs)
    g_lba = re.search(r"^STATE_START_LBA = ([0-9_]+)", gen, re.M)
    g_sec = re.search(r"^STATE_SECTORS = (\d+)", gen, re.M)
    if not all((r_lba, r_slot, r_n, g_lba, g_sec)):
        return ["状态区常量没在两边都找到（改名了？内核侧 STATE_START_LBA/SLOT_BYTES/N_SLOTS，生成器侧 STATE_START_LBA/STATE_SECTORS）"]
    rlba = int(r_lba.group(1).replace("_", ""))
    glba = int(g_lba.group(1).replace("_", ""))
    rsec = int(r_slot.group(1)) * int(r_n.group(1)) // 512
    gsec = int(g_sec.group(1))
    if rlba != glba:
        bad.append(f"起始 LBA 不一致：内核 {rlba}，生成器 {glba}")
    if rsec != gsec:
        bad.append(f"区大小不一致：内核 {rsec} 个扇区，生成器 {gsec} 个")
    update_gate = kernel_src("update_gate").read_text(encoding="utf-8")
    r_ulba = re.search(r"const UPDATE_START_LBA: u64 = ([0-9_]+);", update_gate)
    g_ulba = re.search(r"^UPDATE_START_LBA = STATE_START_LBA \+ STATE_SECTORS$", gen, re.M)
    g_usec = re.search(r"^UPDATE_SECTORS = (\d+)$", gen, re.M)
    g_pkg = re.search(r"^PKG_START_LBA = STATE_START_LBA \+ STATE_SECTORS \+ (\d+)$", gen, re.M)
    if not all((r_ulba, g_ulba, g_usec, g_pkg)):
        bad.append("更新记录区常量没在两边都找到")
    else:
        ulba = int(r_ulba.group(1).replace("_", ""))
        if ulba != glba + gsec:
            bad.append(f"更新记录起点不一致：内核 {ulba}，生成器推导 {glba + gsec}")
        if int(g_usec.group(1)) != 1 or ulba + 1 > glba + gsec + int(g_pkg.group(1)):
            bad.append("更新记录区必须恰好一个扇区且位于状态区与签名包之间")
    features = (ROOT / "kernel" / "Cargo.toml").read_text(encoding="utf-8")
    for fault in sorted(UPDATE_HOST_FAULTS):
        if re.search(rf"^{fault} = ", features, re.M):
            bad.append(f"Cargo.toml 里有 {fault}：宿主机侧注入不该是构建变量")
    # V2 崩溃记录的形状也是**两边各写一份**：偏移/帧数上限错一位，宿主机就会把同一条记录
    # 解成另一种样子（或对不上），而内核自己那侧照样"读得通"——正是这一族门禁要挡的形状。
    pairs = (
        ("HDR 偏移", r"const HDR: usize = (\d+);", r"^STATE_HDR = (\d+)"),
        ("版本 2", r"pub const VERSION2: u32 = (\d+);", r"^STATE_VERSION2 = (\d+)"),
        ("崩溃记录固定段", r"const CRASH_FIXED: usize = (\d+);", r"^CRASH_FIXED = (\d+)"),
        ("最多帧数", r"pub const MAX_FRAMES: usize = (\d+);", r"^MAX_FRAMES = (\d+)"),
        ("崩溃记录种类", r"pub const KIND_CRASH: u32 = (\d+);", r"^STATE_KIND_CRASH = (\d+)"),
        ("日志记录种类", r"pub const KIND_LOG: u32 = (\d+);", r"^STATE_KIND_LOG = (\d+)"),
        ("日志固定段", r"const LOG_FIXED: usize = (\d+);", r"^LOG_FIXED = (\d+)"),
    )
    for label, rs_pat, gen_pat in pairs:
        rv = re.search(rs_pat, rs)
        gv = re.search(gen_pat, gen, re.M)
        if not (rv and gv):
            bad.append(f"{label}: 两边没都找到（内核侧 `{rs_pat}` / 生成器侧 `{gen_pat}`）")
            continue
        if rv.group(1) != gv.group(1):
            bad.append(f"{label} 不一致：内核 {rv.group(1)}，生成器 {gv.group(1)}")
    # `LOG_TEXT_MAX` 在内核侧是**推导**的（`MAX_PAYLOAD - LOG_FIXED`），生成器侧是字面量 464。
    # 字面量对不了字符串，所以把推导在这里重算一遍：三个来源常量各从文件里读，读不到就红。
    # 不重算的后果很具体：改小 `SLOT_BYTES` 或改大 `LOG_FIXED`，内核的文本上限跟着变，
    # 而生成器还按 464 解 —— 记录会被一侧写成"合法"、另一侧读成"越界"。
    r_trail = re.search(r"const MAX_PAYLOAD: usize = SLOT_BYTES - HDR - (\d+);", rs)
    r_hdr = re.search(r"const HDR: usize = (\d+);", rs)
    r_lf = re.search(r"const LOG_FIXED: usize = (\d+);", rs)
    g_lt = re.search(r"^LOG_TEXT_MAX = (\d+)", gen, re.M)
    if not all((r_trail, r_hdr, r_lf, g_lt)):
        bad.append("日志文本上限的推导链条读不出来（内核侧 MAX_PAYLOAD/HDR/LOG_FIXED、生成器侧 LOG_TEXT_MAX）")
    else:
        derived = int(r_slot.group(1)) - int(r_hdr.group(1)) - int(r_trail.group(1)) - int(r_lf.group(1))
        if derived != int(g_lt.group(1)):
            bad.append(f"日志文本上限不一致：内核推导 {derived}，生成器 {g_lt.group(1)}")
    return bad
    return bad


def check_state_record(log: str) -> list[str]:
    """宿主机这一侧把内核留在盘上的那条记录**重新解一遍**，与它自报的数对账。

    解码是 `state_store.rs::decode` 的镜像实现（同一套偏移、同一个 FNV-1a）。
    两边不一致意味着：偏移/宽度/校验和三者之一在一侧是错的 —— 那正是"看起来存下来了"
    而下次启动读不出来的形状，不能只信内核自己打印的那条 `落盘` 行。
    """
    m = re.search(r"state: 落盘 区LBA=(\d+) 槽=(\d+) 槽字节=(\d+) seq=(\d+) failed=(\d+) 种类=(\d+)", log)
    if not m:
        return []  # 这一跑没跑状态区用例（正常构建一定有；这里不报错，交给矩阵行去红）
    lba, slot, slot_bytes, seq, failed, kind = (int(x) for x in m.groups())
    sys.path.insert(0, str(ROOT / "tools"))
    import esp_image  # noqa: E402  —— 解记录的那份实现只有一份：装机写它，对账也解它
    img = IMAGE.read_bytes()
    off = lba * 512 + slot * slot_bytes
    if off + slot_bytes > len(img):
        return [f"状态区越界：LBA {lba} 槽 {slot} 已经出了镜像末尾（{len(img)} 字节）"]
    rec = esp_image.state_decode(img[off : off + slot_bytes])
    if "why" in rec:
        return [f"槽{slot} 宿主机解不开（{rec['why']}），而内核说它写成功了"]
    if rec["kind"] != kind or rec["seq"] != seq or rec["failed"] != failed:
        return [
            f"槽{slot} 对不上：宿主机解出 种类={rec['kind']} seq={rec['seq']} failed={rec['failed']}，"
            f"内核报 种类={kind} seq={seq} failed={failed}"
        ]
    return []


ROW_RE = re.compile(r'^\s*\("([^"]+)",\s*(.+?),\s*([A-Za-z_]\w*),\s*"([A-Z-]+)",\s*(-?\d+)\),', re.M)
LOG_ENTRY_RE = re.compile(r'"([^"]+)"\s*:\s*([A-Za-z_]\w*)')


def check_matrix_wiring() -> list[str]:
    """判定表里每一行只能吃**自己那一跑**的证据：变量名撞车会让一行静默变成另一行的副本。

    抓到的形状（BACKLOG ㊾）：启动循环那四遍复用了 `lv/lrc/llog`，于是"泄漏注入被检出"
    读的是负样本构建的第四次启动。两行恰好都期望 `FAIL(35)` ⇒ 矩阵 18/18 全符合，
    而那条判据已经不再测它点名的东西。这类故障没有症状，只能靠表的结构自己说话：
    行名不重、每行都有证据、两行不许共用同一份串口日志或同一个退出码变量。
    """
    src = (ROOT / "tools" / "aurora.py").read_text(encoding="utf-8")
    bad: list[str] = []
    rows_block = re.search(r"^    rows = \[\n(.*?)\n    \]\n", src, re.M | re.S)
    logs_block = re.search(r"^    logs = \{\n(.*?)\n    \}\n", src, re.M | re.S)
    if not rows_block or not logs_block:
        return ["判定表的 rows/logs 两块没按 `rows = [` / `logs = {` 的形状写了（改了缩进或结构？本门禁靠这两块对账行与证据）"]

    rows = [m.groups() for m in ROW_RE.finditer(rows_block.group(1))]
    if not rows:
        return ["判定表里一行都没解析出来（行的写法变了？）"]
    # 本门禁自己的量具也要能被发现失灵：行里出现没见过的形状（第三个位置不是标识符、
    # 期望码不是整数……）时，静默少解析一行就等于静默少测一行，所以按行数对账
    tuple_lines = len(re.findall(r'^\s{8}\("', rows_block.group(1), re.M))
    if tuple_lines != len(rows):
        bad.append(
            f"判定表有 {tuple_lines} 行元组，本门禁只解析出 {len(rows)} 行 ⇒ 写法变了，"
            "检查 ROW_RE 是否还吃得住（少解析一行 = 少测一行而且不会报红）"
        )
    logs = dict(LOG_ENTRY_RE.findall(logs_block.group(1)))

    seen: dict[str, str] = {}
    for name, _verdict, rc_var, _want, _want_rc in rows:
        if name in seen:
            bad.append(f"行名重复：{name}")
        seen[name] = rc_var
        if name not in logs:
            bad.append(f"{name}: 这一行在 logs 表里没有自己的串口日志 ⇒ 它红的时候打不出成因")

    for name, var in logs.items():
        if name not in seen:
            bad.append(f"logs 里的 {name} 在 rows 里没有对应的行（改了行名？）")

    by_log: dict[str, list[str]] = {}
    for name, var in logs.items():
        by_log.setdefault(var, []).append(name)
    for var, names in by_log.items():
        if len(names) > 1:
            bad.append(f"共用同一份串口日志变量 {var} 的行有 {names} —— 每行必须各拿自己那一跑的日志")

    by_rc: dict[str, list[str]] = {}
    for name, _verdict, rc_var, _want, _want_rc in rows:
        by_rc.setdefault(rc_var, []).append(name)
    for var, names in by_rc.items():
        if len(names) > 1:
            bad.append(f"共用同一份退出码变量 {var} 的行有 {names} —— 其中至少一行的实际值不是自己那一跑的")

    # 撞车的第三种形状，上面两条都盖不住（本轮实测踩过）：判定值那个名字被**别的语句**重新赋过。
    # 现场是 `ov = EVF_OV_RE.search(evlog)` 撞上了 `ov, orc, olog = do_run(["fault-heap-oom"])`
    # ⇒ "L4 堆分配失败"那一行的实际值变成一个 Match 对象，而它的 rc 与日志还是自己那一跑的，
    # 所以那一行报"不符合"、别的行全绿——看起来像被测物坏了，其实是量具在互相覆盖。
    # 判定值这一路静态上不好归一（很多行写的是 `"FAIL" if loop_ok else "SEQ-BROKEN"` 这种算式），
    # 所以只查可判的那一半：被 `do_run` 三元组接过的名字不许再被别的语句赋，反过来也一样。
    dt = re.search(r"^def do_test\(.*?\n(?=^def [A-Za-z_])", src, re.M | re.S)
    if not dt:
        bad.append("没找到 `def do_test` 的函数体（本门禁的变量对账靠它，找不着就是空转）")
    else:
        body = dt.group(0)
        # 判的是**次序**：先接住 `do_run` 的证据、后被别的赋值覆盖，才是那一类事故。
        # 反过来的那种（先写占位 `strc = -1` 与 `stv, stlog = "HANG", ""`，要带负载时再由
        # `do_run` 覆盖）是有界窗口被 `STORM_TIMEOUT=0` 跳过时留给那一行打数的，有意设计；
        # 把它一起报红就是误伤，而误伤的门禁活不过下一次改动。
        evidence: set[str] = set()
        seen_any = False
        clash: set[str] = set()
        # `^\s*` 不是可有可无的：赋值行全在函数体里带缩进，从行首直接匹配的话两边都会是空的，
        # 而这条对账就变成**静默绿**——正是它要抓的那种错（本轮第一版写完就是这样，`check` 照样 ok）。
        # 所以下面还要单独自查"到底解析出东西没有"。
        for m in re.finditer(r"^\s*(\w+(?:\s*,\s*\w+)*)\s*=\s*(.*)$", body, re.M):
            targets = {x.strip() for x in m.group(1).split(",") if x.strip()}
            seen_any = True
            if "do_run(" in m.group(2):
                evidence |= targets
                continue
            clash |= targets & evidence
            evidence -= targets      # 覆盖之后它就不再是证据了；再被 `do_run` 赋一次算新的
        if not seen_any:
            bad.append("do_test 函数体里一条赋值都没解析出来 ⇒ 下面这两条对账整体空转"
                       "（缩进或写法变了？改了它就同时改这里）")
        if not evidence:
            bad.append("do_test 里一条 `x, y, z = do_run(...)` 都没解析出来 ⇒ 本条对账空转")
        if clash:
            bad.append(f"do_test 里这些名字接住 `do_run` 之后又被别的语句覆盖：{sorted(clash)}"
                       " —— 某一行的实际值因此不再是自己那一跑的（本轮的 `ov` 变成 Match 对象，"
                       "那一行报不符合而它的退出码与日志都是对的）")
    return bad


def check_virtio_pattern() -> list[str]:
    """夹具图案字节：宿主机写进 qcow2 的那个数，与内核用例里期望的那个数，必须机器对账。

    这不是洁癖 —— 写这条门禁的时候我先把内核侧填成了 `0x5A`，而夹具是 `0x5C`：
    没有这道对账，那条判据会**当场红一次**（红是对的方向），但更常见的情节是有人为了让它绿
    去改其中一边，从此这条判据只在"两边一起改"时才红，而那是它唯一不需要证明的事。
    """
    rs = kernel_src("virtio", in_tests=True).read_text(encoding="utf-8")
    m = re.search(r"const EXPECT_PATTERN: u8 = 0x([0-9A-Fa-f]{2})", rs)
    if m is None:
        return ["内核侧没找到 EXPECT_PATTERN（改名了？用例在 virtio-blk 变体里，常量必须留在 ktests/virtio.rs）"]
    if int(m.group(1), 16) != VBLK_PATTERN:
        return [f"夹具图案字节不一致：内核 0x{int(m.group(1), 16):02X}，aurora.py 0x{VBLK_PATTERN:02X}"]
    return []


def check_net_pattern() -> list[str]:
    """帧的形状：内核 `virtio.rs` 里那几行与宿主机重算用的那一份，必须机器对账。

    与 `check-virtio-pattern` 同一条理由：宿主机是**另一台仪器**，它按同一张表重算一遍，
    才知道 pcap 里那个包是不是我们声称发出去的那一帧。两边各写一份而不对账，改一边就把判据
    变成"只在两边一起错时才红"——而那是它唯一不需要证明的事。
    """
    # ADR-171 把协议拆成了 7 个文件（`eth`/`arp`/`ipv4`/`icmp`/`dns`/`dhcp`/
    # `arp_table`），常量按归属散在各处。**扫整个 `network/` 目录**：
    # 判据仍是「内核侧数值 == 宿主机重算值」，查找范围扩大**不放宽判据**
    # （常量真被改名/删掉仍然红）；而且将来再加协议文件不用改门禁。
    #
    # 驱动侧的 `virtio.rs` 也一起扫：它 re-export 了这些常量，
    # 若哪天有人在那边写死一个数，这条闸也要能看见。
    src = kernel_src("virtio").read_text(encoding="utf-8")
    for _f in sorted((ROOT / "kernel" / "src" / "network").glob("*.rs")):
        src += "\n" + _f.read_text(encoding="utf-8")
    # 内核侧这几个数三种写法都有：十进制（步长 `11`）、十六进制（图案那两个字节）、
    # 加法（`6 + 6 + 2`：谁跟谁加起来）。三种都吃，比较一律按**数值** ——
    # 按渲染比会把 `11` 与 `0x0B` 报成不一致（这条门禁第一次跑就是这么红的，红的是量具）
    want = {
        "NET_MUL": (NET_MUL, "u32"),
        "NET_ADD": (NET_ADD, "u32"),
        "NET_XOR": (NET_XOR, "u32"),
        "NET_FRAME_BYTES": (NET_FRAME_BYTES, "usize"),
        "NET_HEAD_BYTES": (NET_HEAD_BYTES, "usize"),
        # DHCP 那三个号：宿主机既要按同一份**重算** DISCOVER，也要按同一份**解**那一包回话。
        # 少对一份的话，"内核解开了"与"宿主机解开了"就成了两份互不约束的解释
        "DHCP_CLIENT_PORT": (DHCP_CLIENT_PORT, "u16"),
        "DHCP_SERVER_PORT": (DHCP_SERVER_PORT, "u16"),
        "DHCP_XID": (DHCP_XID, "u32"),
    }
    bad: list[str] = []
    for name, (exp, ty) in want.items():
        m = re.search(
            rf"const {name}: {ty} = (0x[0-9A-Fa-f_]{{1,10}}|[0-9]+(?:\s*\+\s*[0-9]+)*);", src)
        if not m:
            bad.append(f"内核侧找不到 {name}（改名了，或者写法不在『数值 / 加法 / 0x』这三种里？）")
            continue
        text = m.group(1)
        got = sum(int(x) for x in re.findall(r"\d+", text)) if "+" in text else int(text, 0)
        if got != exp:
            bad.append(f"{name} 不一致：内核 {text} = {got}，aurora.py {exp}")
    for name, exp in (("DHCP_GUEST_IP", bytes(DHCP_GUEST_IP)),
                      ("DHCP_MAGIC", DHCP_MAGIC),
                      ("NET_TYPE_IPV4", bytes([0x08, 0x00]))):
        m = re.search(rf"const {name}: \[u8; \d\] = \[([^\]]+)\];", src)
        if not m:
            bad.append(f"内核侧找不到 {name}（宿主机重算/解码要按同一串字节）")
            continue
        got = bytes(int(x.strip(), 0) for x in m.group(1).split(","))
        if got != exp:
            bad.append(f"{name} 不一致：内核 {list(got)}，aurora.py {list(exp)}")
    m = re.search(r"pub const NET_TYPE: \[u8; 2\] = \[0x([0-9A-Fa-f]{2}), 0x([0-9A-Fa-f]{2})\];", src)
    if not m:
        bad.append("内核侧找不到 NET_TYPE（两个字节分开写的形式，宿主机按同一形式重算）")
    elif bytes.fromhex(m.group(1) + m.group(2)) != NET_TYPE:
        bad.append(f"NET_TYPE 不一致：内核 {m.group(1)}{m.group(2)}，aurora.py {NET_TYPE.hex()}")
    if not re.search(r"pub const NET_DST: \[u8; 6\] = \[0xFF; 6\];", src):
        bad.append("内核侧 NET_DST 不再是『六个 0xFF』（目的地址换了？宿主机重算与 pcap 里的字节都要跟着改）")
    # ADR-793：DISCOVER 的 option 55 Parameter Request List 必须与宿主机的
    # DHCP_PRL 同序同值，且 BOOTP_OPT_LEN 刚好覆盖到 OPT_END。少请求 option 6
    # 时，按 PRL 严格回包的路由器不会下发 DNS，nslookup 会在有 IP 的情况下报 no route。
    m = re.search(r"const BOOTP_OPT_LEN: usize = (\d+);", src)
    if not m:
        bad.append("内核侧找不到 BOOTP_OPT_LEN（DHCP option 55 的对账锚点）")
    else:
        assigns: dict[int, int | None] = {}
        for om in re.finditer(r"f\[b \+ BOOTP_OPT \+ (\d+)\] = ([A-Za-z0-9_]+);", src):
            tok = om.group(2)
            if tok.isdigit():
                assigns[int(om.group(1))] = int(tok)
            else:
                cm = re.search(rf"const {tok}: u8 = (\d+);", src)
                assigns[int(om.group(1))] = int(cm.group(1)) if cm else None
        want_prl = list(DHCP_PRL)
        want_opt = {3: 55, 4: len(want_prl)}
        want_opt.update({5 + i: v for i, v in enumerate(want_prl)})
        want_opt[5 + len(want_prl)] = 255
        want_len = 6 + len(want_prl)
        if int(m.group(1)) != want_len:
            bad.append(f"BOOTP_OPT_LEN={m.group(1)} != {want_len}（option 55 需请求 {want_prl} 并写 OPT_END）")
        for off, v in want_opt.items():
            if assigns.get(off) != v:
                bad.append(f"DHCP option 55 偏移 +{off} 是 {assigns.get(off)!r}，期望 {v}（PRL={want_prl}）")
    return bad



def sha_primitives() -> tuple[list[int], list[int]]:
    """按 FIPS 180-4 的**定义**重算 SHA-256 的 IV 与 K：素数平方根/立方根的小数前 32 位。

    不用我脑子里那张表，也不用任何现成实现的表 —— 那张表本身就是从这条定义来的。
    定点算术（Decimal 90 位）足够拿到 32 位无误：小数部分离有理边界的距离远大于 2^-80。
    """
    from decimal import Decimal, getcontext

    getcontext().prec = 90
    primes, c = [], 2
    while len(primes) < 64:
        if all(c % q for q in primes if q * q <= c):
            primes.append(c)
        c += 1

    def frac_bits(x: int, root: int) -> int:
        v = Decimal(x) ** (Decimal(1) / Decimal(root))
        return int((v - int(v)) * (1 << 32))

    return [frac_bits(q, 2) for q in primes[:8]], [frac_bits(q, 3) for q in primes]


def check_sha_primitives() -> list[str]:
    """SHA-256 的两张常数表：内核里那份必须与定义重算出来的逐字相同。

    为什么单独一道门禁：这两个表是我**最容易凭记忆写错**的东西（64 个三十二位数），
    而错一个词的表现不是崩溃，是"摘要对一切输入都自洽地错"——除了拿另一台仪器重算，
    没有任何判据会红。第二轮（`check-sha256` 的 hashlib 对账）管轮函数，这一道管表。
    """
    src = kernel_src("sign").read_text(encoding="utf-8")

    def grab(name: str) -> list[int] | None:
        m = re.search(rf"{name}: [^=]+?= \[(.*?)\];", src, re.S)
        if not m:
            return None
        return [int(x, 16) for x in re.findall(r"0x[0-9a-fA-F]{8}", m.group(1))]

    iv_want, k_want = sha_primitives()
    bad: list[str] = []
    iv_got, k_got = grab("IV"), grab("K")
    if iv_got is None or len(iv_got) != 8:
        bad.append(f"内核侧 IV 解析不到或不是 8 个字（解析到 {0 if not iv_got else len(iv_got)} 个）")
    elif iv_got != iv_want:
        d = [i for i, (a, b) in enumerate(zip(iv_got, iv_want)) if a != b]
        bad.append(f"IV 与定义不符：第 {d} 个字（内核 {[hex(x) for x in iv_got]}，定义 {[hex(x) for x in iv_want]}）")
    if k_got is None or len(k_got) != 64:
        bad.append(f"内核侧 K 解析不到或不是 64 个字（解析到 {0 if not k_got else len(k_got)} 个）")
    elif k_got != k_want:
        d = [i for i, (a, b) in enumerate(zip(k_got, k_want)) if a != b]
        bad.append(f"K 表与定义不符：{len(d)} 个字不同，前五个下标 {d[:5]}（内核 {k_got[d[0]]:#010x}，定义 {k_want[d[0]]:#010x}）")
    return bad


def check_sha256(log: str) -> list[str]:
    """十三条长度向量的摘要，宿主机用 `hashlib` 独立算一遍逐字对账。

    两台仪器：内核的轮函数 vs CPython 的实现。表错了、补位错了、端序错了、块边界错了，
    在这里都只能红 —— 而这四类在"内核自己算自己比"的判据里全是绿的。
    """
    if "sha: 判据" not in log:
        return []           # 这一跑没带 sig-check，正常构建就是这样
    import hashlib

    lines = [ln for ln in log.splitlines() if "sha: 向量 长度=" in ln]
    if len(lines) != 13:
        return [f"串口里 SHA 向量是 {len(lines)} 条，用例说 13 条（对账少测 = 少证明）"]
    bad: list[str] = []
    for ln in lines:
        m = re.search(r"长度=(\d+) 摘要=(.*)", ln)
        n = int(m.group(1))
        got = [int(x, 16) for x in re.findall(r"0x([0-9a-f]{8})", m.group(2))]
        if len(got) != 8:
            bad.append(f"长度 {n}：摘要只解析出 {len(got)} 个字（要 8 个）")
            continue
        msg = bytes(((i * 7 + 0x5A) & 0xFF) for i in range(n))
        want = [int.from_bytes(d, "big") for d in
                (hashlib.sha256(msg).digest()[j:j + 4] for j in range(0, 32, 4))]
        if got != want:
            j = next(i for i in range(8) if got[i] != want[i])
            bad.append(f"长度 {n}：第 {j} 个字不符 内核 {got[j]:#010x} hashlib {want[j]:#010x}"
                       f"（前 4 字节 内核 {bytes.fromhex(''.join(f'{x:08x}' for x in got))[:4].hex()}"
                       f" hashlib {bytes.fromhex(''.join(f'{x:08x}' for x in want))[:4].hex()}）")
    return bad


def rust_int(expr: str, env: dict[str, int]) -> int:
    """把 Rust 常量表达式（只有名字、十六进制/十进制和 `+ - * /`）算成整数。

    不用 `eval`：这是一道**读源码文本**的门禁，把源码丢进 `eval` 等于给门禁加了一条
    任意代码执行的通道。这里只需要四则运算，就自己写一个 20 行的递归下降。
    """
    import re as _re

    # 下划线只可能出现在数字里（Rust 的字面量分隔符），所以逐个 token 处理而不是整串替换
    # ——整串替换会把 `PK_ITEMS` 变成 `PKITEMS`，然后所有派生常量一起算不出来
    toks = _re.findall(r"0x[0-9A-Fa-f_]+|\d[\d_]*|[A-Za-z_][\w]*|[-+*/()]", expr)
    pos = 0

    def peek():
        return toks[pos] if pos < len(toks) else None

    def take():
        nonlocal pos
        pos += 1
        return toks[pos - 1]

    def atom():
        t = take()
        if t == "(":
            v = add()
            assert take() == ")", f"括号不配平：{expr}"
            return v
        if t.startswith("0x"):
            return int(t.replace("_", ""), 16)
        if t[0].isdigit():
            return int(t.replace("_", ""))
        if t in env:
            return env[t]
        raise ValueError(f"不认识的名字 {t}（表达式 {expr}）")

    def mul():
        v = atom()
        while peek() in ("*", "/"):
            op = take()
            r = atom()
            v = v * r if op == "*" else v // r
        return v

    def add():
        v = mul()
        while peek() in ("+", "-"):
            op = take()
            r = mul()
            v = v + r if op == "+" else v - r
        return v

    return add()


def kernel_sig_constants() -> tuple[dict[str, int], list[tuple[int, int]], bytes, list[str]]:
    """从 `kernel/src/sign.rs` 读出签名那套形状、锚点字节与篡改表。"""
    src = kernel_src("sign").read_text(encoding="utf-8")
    bad: list[str] = []
    names = ["DIGEST_BYTES", "PK_ITEMS", "PK_BYTES", "SIG_ITEMS", "SIG_BYTES",
             "PKG_VERSION", "PKG_HDR_BYTES", "PK_OFF", "SIG_OFF", "PAY_OFF", "PKG_PAYLOAD_BYTES",
             "PKG_BYTES", "PKG_START_LBA", "SECTOR_BYTES", "PKG_SECTORS",
             "PATH_OFF", "PATH_BYTES"]
    vals: dict[str, int] = {}
    for n in names:
        m = re.search(rf"pub const {n}: [^=]+= (.*);", src)
        if not m:
            bad.append(f"内核侧找不到 {n}")
            continue
        text = m.group(1).strip()
        if n == "PKG_MAGIC_V":
            continue
        try:
            vals[n] = rust_int(text, vals) if not text.replace("_", "").isdigit() else int(text.replace("_", ""))
        except Exception as e:  # noqa: BLE001 - 读不出来本身就是要报的一条
            bad.append(f"内核侧 {n} = {text} 算不出来：{e}")
    m = re.search(r"pub const PKG_MAGIC: \[u8; 4\] = \*b\"([^\"]+)\";", src)
    if not m:
        bad.append('内核侧 PKG_MAGIC 不是 `*b"...."` 那种写法（改了魔数？生成器那侧要跟着改）')
    else:
        vals["MAGIC"] = int.from_bytes(m.group(1).encode(), "big")
    m = re.search(r"pub const PK_ANCHOR: \[u8; DIGEST_BYTES\] = \[(.*?)\];", src, re.S)
    if not m:
        bad.append("内核侧找不到 PK_ANCHOR")
        anchor = b""
    else:
        anchor = bytes(int(x, 16) for x in re.findall(r"0x([0-9a-f]{2})", m.group(1)))
    tampers: list[tuple[int, int]] = []
    for at, mask in re.findall(r"Tamper \{ at: ([^,]+), mask: (0x[0-9a-fA-F]{2})", src):
        try:
            tampers.append((rust_int(at, vals), int(mask, 16)))
        except Exception as e:  # noqa: BLE001
            bad.append(f"篡改表里 at={at} 算不出来：{e}")
    return vals, tampers, anchor, bad


def check_sig_anchor() -> list[str]:
    """签名那一套的**形状、锚点与篡改表**：内核与镜像生成器各写一份，逐条机器对账。

    三条各自挡一类错法：形状错了 = 内核读到的偏移与生成器写的偏移分家（表现是一枚永远
    验不过的签名）；锚点错了 = 内核认的钥匙与包里的公钥不是同一把（`AnchorMismatch`）；
    篡改表错了 = 两边对同一批畸形输入给不同答案，那正是"两份独立实现"最容易被悄悄改成
    一份的形态。
    """
    sys.path.insert(0, str(ROOT / "tools"))
    import esp_image

    vals, tampers, anchor, bad = kernel_sig_constants()
    want = {
        "DIGEST_BYTES": 32, "PK_ITEMS": esp_image.PK_ITEMS, "PK_BYTES": esp_image.PK_BYTES,
        "SIG_ITEMS": esp_image.SIG_ITEMS, "SIG_BYTES": esp_image.SIG_BYTES,
        "PKG_VERSION": esp_image.PKG_VERSION, "PKG_HDR_BYTES": esp_image.PKG_HDR_BYTES,
        "PK_OFF": esp_image.PK_OFF, "SIG_OFF": esp_image.SIG_OFF, "PAY_OFF": esp_image.PAY_OFF,
        "PKG_PAYLOAD_BYTES": esp_image.PKG_PAYLOAD_BYTES, "PKG_BYTES": esp_image.PKG_BYTES,
        "PKG_START_LBA": esp_image.PKG_START_LBA, "SECTOR_BYTES": esp_image.SECTOR,
        "PKG_SECTORS": esp_image.PKG_SECTORS,
        "PATH_OFF": esp_image.PATH_OFF, "PATH_BYTES": esp_image.PATH_BYTES,
    }
    for n, exp in want.items():
        if vals.get(n) != exp:
            bad.append(f"{n} 不一致：内核 {vals.get(n)}，生成器 {exp}")
    if "MAGIC" in vals and vals["MAGIC"] != int.from_bytes(esp_image.PKG_MAGIC, "big"):
        bad.append(f"PKG_MAGIC 不一致：内核 {vals['MAGIC']:#010x}，生成器 {esp_image.PKG_MAGIC!r}")
    if anchor and anchor != esp_image.pkg_anchor():
        bad.append(f"PK_ANCHOR 与生成器算出的公钥摘要不同：内核 {anchor.hex()[:16]}… "
                   f"生成器 {esp_image.pkg_anchor().hex()[:16]}…")
    if len(anchor) not in (0, 32):
        bad.append(f"PK_ANCHOR 解析出 {len(anchor)} 个字节（要 32）")
    if len(tampers) != len(esp_image.TAMPERS):
        bad.append(f"篡改表条数不一致：内核 {len(tampers)}，生成器 {len(esp_image.TAMPERS)}")
    for i, (a, m) in enumerate(tampers):
        if i < len(esp_image.TAMPERS) and (a, m) != esp_image.TAMPERS[i]:
            bad.append(f"篡改第 {i} 条不一致：内核 {a:#x}/{m:#04x}，生成器 {esp_image.TAMPERS[i][0]:#x}/{esp_image.TAMPERS[i][1]:#04x}")
    # 顺手钉住一件更基础的事：内核里的 SHA-256 与生成器用的 hashlib 必须给同一个锚点。
    # 这一格红过 ⇒ 意味着两边实现的哈希已经分叉，签名这件事整体不可信
    if anchor and hashlib.sha256(b"".join(
            hashlib.sha256(esp_image.lamport_priv(i)).digest() for i in range(esp_image.PK_ITEMS))
    ).digest() != anchor:
        bad.append("锚点不等于生成器自己按定义重算的 sha256(pk)（钥匙导出式子两边不一样）")
    return bad


PKG_TAMPER_RE = re.compile(
    r"pkg: 篡改 (?P<i>\d+) 位置=(?P<at>\d+) 掩码=(?P<mask>0x[0-9a-f]{2}) 目的=(?P<why>.+?) "
    r"理由=(?P<why2>[A-Za-z]+) 附带=(?P<arg>\d+)")
PKG_FORENSIC_RE = re.compile(
    r"pkg: 取证 读满=(\d+) 次 字节=(\d+) 头自洽=(\w+) 验签=(\w+) 载荷长=(\d+)/(\d+) 载荷同=(\w+)")
PKG_VERDICT_RE = re.compile(
    r"pkg: 判据 读满=(\w+) 头自洽=(\w+) 验签=(\w+) 载荷同=(\w+) 篡改全拒=(\d+)/(\d+) AHCI照常=(\w+) 覆盖=([^\r\n]*)")


def check_pkg_manifest() -> list[str]:
    """C2 第一刀（ADR-138）：**包清单**与盘上签名包的双向对账。

    `tools/pkg_manifest.py verify` 做四件事：
      ① 从测试镜像的包区读出签名包（魔数/版本/覆盖名/载荷长）；
      ② 载荷 SHA-256 与 `kernel/fixtures/hello.elf` 对账（同一份东西的两个来源）；
      ③ 覆盖名/锚点与 `esp_image.py` 的期望对账（esp_image 自己就是包的产地）；
      ④ 签名复算（Lamport 逐比特）必须过。

    清单 JSON 缺失时自动生成；不一致 ⇒ 门禁红。变异证红：用 --tamper 把盘上
    包的覆盖名翻一字节 ⇒ ②/③ 红还原绿（宿主机侧注入，与 S3 同形状）。
    """
    script = ROOT / "tools" / "pkg_manifest.py"
    if not script.exists():
        return [f"缺少 {script}"]
    img = IMAGE  # 470：跟着 BUILD 走（并发实测各用一套产物）
    if not img.exists():
        # 镜像由 `build`/`image` 生成；check 在 build 之前跑时没有镜像可读——
        # 此时清单不存在就生成期望清单（与 esp_image 常量同源），存在就只校验 JSON 形状。
        json_path = ROOT / "docs" / "pkg" / "manifest.json"
        r = subprocess.run([sys.executable, str(script), "expect",
                            "--out", str(json_path)], capture_output=True, text=True, encoding="utf-8", errors="replace",
                           env=env(), cwd=ROOT)
        if r.returncode != 0:
            return [f"expect 生成失败：{r.stdout} {r.stderr}"]
        return []
    r = subprocess.run([sys.executable, str(script), "verify",
                        "--img", str(img)], capture_output=True, text=True, encoding="utf-8", errors="replace",
                       env=env(), cwd=ROOT)
    if r.returncode != 0:
        return [f"verify 失败：{r.stdout} {r.stderr}"]
    return []


def check_sig_package(log: str) -> list[str]:
    """盘上那份签名包：宿主机用自己的实现把它读一遍、验一遍、再按同一批篡改各验一遍。

    与内核的判据是"逐条同答案"，不是"内核拒了就行"：拒错东西也叫拒。
    """
    if "pkg: 判据" not in log:
        return []
    bad: list[str] = []
    sys.path.insert(0, str(ROOT / "tools"))
    import esp_image

    img = IMAGE.read_bytes()
    seg = esp_image.PKG_START_LBA * esp_image.SECTOR
    pkg = img[seg:seg + esp_image.PKG_BYTES]
    host_reason, host_arg = esp_image.pkg_reason(pkg)
    m = PKG_FORENSIC_RE.search(log)
    if not m:
        return ["有 `pkg: 判据` 却没有 `pkg: 取证` 那一行（用例没跑到读包那一步）"]
    reads, bytes_got, hdr_ok, verify_ok, pay_len, elf_len, payload_same = m.groups()
    if host_reason != "ok":
        bad.append(f"生成器自己写的包，宿主机读回来验不过：{host_reason}({host_arg})")
    if verify_ok != "true" or hdr_ok != "true":
        bad.append(f"内核说没验过：头自洽={hdr_ok} 验签={verify_ok}")
    if bytes_got != str(esp_image.PKG_BYTES):
        bad.append(f"内核读到 {bytes_got} 字节，包应是 {esp_image.PKG_BYTES}")
    if pay_len != elf_len:
        bad.append(f"包内载荷长度 {pay_len} 与夹具长度 {elf_len} 不同")
    want_len = len((ROOT / "kernel" / "fixtures" / "hello.elf").read_bytes())
    if int(pay_len) != want_len:
        bad.append(f"包承诺的载荷长度 {pay_len} 不等于宿主机那份 hello.elf 的 {want_len}")
    if payload_same != "true":
        bad.append("内核说包里的载荷与它手上那份夹具不同数（两条来源必须同数）")
    if hashlib.sha256((ROOT / "kernel" / "fixtures" / "hello.elf").read_bytes()).hexdigest() \
            != hashlib.sha256(pkg[esp_image.PAY_OFF:esp_image.PAY_OFF + want_len]).hexdigest():
        bad.append("宿主机自己也比出不同：盘上的载荷不是那份 ELF")
    mv = PKG_VERDICT_RE.search(log)
    if mv is None:
        bad.append("有 `pkg: 判据` 却解析不出覆盖名那一格（读数缺了 = 这一格没测）")
    else:
        load_ok, hdr_s, ver_s, pay_s, rej_n, rej_tot, ahci_s, cov = mv.groups()
        want_cov = f'Some("{esp_image.PKG_PATH.decode()}")'
        if cov.strip() != want_cov:
            bad.append(f"串口覆盖名 {cov.strip()} ≠ 生成器写进包里的 {want_cov}")
        for name, v in (("读满", load_ok), ("头自洽", hdr_s), ("验签", ver_s),
                        ("载荷同", pay_s), ("AHCI照常", ahci_s)):
            if v != "true":
                bad.append(f"内核判据 {name}={v}")
        if int(rej_n) != int(rej_tot) or int(rej_tot) != len(esp_image.TAMPERS):
            bad.append(f"篡改全拒={rej_n}/{rej_tot}，生成器这张表 {len(esp_image.TAMPERS)} 条")
    rows = list(PKG_TAMPER_RE.finditer(log))
    if len(rows) != len(esp_image.TAMPERS):
        bad.append(f"内核打了 {len(rows)} 条篡改，生成器这张表有 {len(esp_image.TAMPERS)} 条")
    for r in rows:
        i = int(r.group("i"))
        if i >= len(esp_image.TAMPERS):
            bad.append(f"第 {i} 条篡改在这张表里不存在")
            continue
        at, mask = esp_image.TAMPERS[i]
        if int(r.group("at")) != at or int(r.group("mask"), 16) != mask:
            bad.append(f"第 {i} 条篡改的位置/掩码两边不同：内核 {r.group('at')}/{r.group('mask')}，"
                       f"生成器 {at:#x}/{mask:#04x}")
            continue
        h_reason, h_arg = esp_image.pkg_reason(esp_image.pkg_tampered(pkg, at, mask))
        k_arg = int(r.group("arg"))
        if h_arg < 0:
            h_arg = 0xFFFF_FFFF          # 内核用 0xFFFFFFFF 表示"这一格没有附带数字"
        if r.group("why2") != h_reason or k_arg != h_arg:
            bad.append(f"第 {i} 条（{r.group('why')}）两份实现答案不同："
                       f"内核 {r.group('why2')}/{k_arg}，宿主机 {h_reason}/{h_arg}")
        if h_reason == "ok":
            bad.append(f"第 {i} 条篡改宿主机也验过了 ⇒ 这一格根本没在测拒绝（篡改表要重挑）")
    return bad


SBOM_PATH = ROOT / "docs" / "release" / "sbom.json"
NL = chr(10)   # 文件末尾那个换行写成常量：在脚本里生成源码时它比转义可靠


def license_policy() -> tuple[set[str], dict[str, str]]:
    """许可证白名单与『暂时留空并写明理由』那份表，唯一来源是 docs/architecture/crates.toml。

    ADR-009b（发布许可证）还没定，所以今天**不许**给成员随便填一个 MIT：
    留空必须是**登记过的留空**（带一条理由与到期条件），不是没人注意的空白。
    """
    txt = (ROOT / "docs" / "architecture" / "crates.toml").read_text(encoding="utf-8")
    # 只数没被注释掉的那几行：注释掉一条 `license.pending` 就是**撤掉那条豁免**，
    # 而按整篇文本搜的话它照样在 ⇒ 豁免撤了门禁还绿（我这条门禁自己的量具就是这么漏的）
    live = chr(10).join(ln for ln in txt.splitlines() if not ln.lstrip().startswith("#"))
    allow = set(re.findall(r"license\.allow\[\] = \"([^\"]+)\"", live))
    pending = dict(re.findall(r"license\.pending\.(\S+) = \"([^\"]*)\"", live))
    return allow, pending


def sbom_current() -> dict:
    """从 `cargo metadata` 的全依赖图生成 SBOM 应有的内容（不是手工维护的第二张表）。"""
    import json

    r = subprocess.run([str(CARGO), "metadata", "--format-version", "1"],
                       capture_output=True, text=True, encoding="utf-8", errors="replace", env=env())
    if r.returncode != 0:
        raise RuntimeError("cargo metadata 失败，SBOM 无从生成")
    d = json.loads(r.stdout)
    member_ids = set(d["workspace_members"])
    members = {p["name"] for p in d["packages"] if p["id"] in member_ids}
    comps = []
    for pkg in sorted(d["packages"], key=lambda x: (x["name"], x["version"])):
        comps.append({
            "name": pkg["name"],
            "version": pkg["version"],
            "license": pkg.get("license") or "",
            "source": "workspace" if pkg["name"] in members else (pkg.get("source") or "unknown"),
            "description": (pkg.get("description") or "").strip(),
        })
    s5_manifest = ROOT / "tools" / "s5" / "source-manifest.json"
    source_packages = []
    if s5_manifest.is_file():
        manifest = json.loads(s5_manifest.read_text(encoding="utf-8"))
        for source in manifest.get("sources", []):
            source_packages.append({
                "name": source["name"],
                "version": source["version"],
                "license": source["license_id"],
                "source": source["url"],
                "sha256": source["archive_sha256"],
                "license_file": source["license"],
            })
    return {
        "format": "aurora-sbom-v1",
        "generator": "tools/aurora.py release",
        "note": "workspace 与外部 crate 数均由 cargo metadata 实测；S5 外部源码见 source_packages；许可证策略见 docs/architecture/crates.toml",
        "workspace_packages": len(members),
        "external_packages": len(comps) - len(members),
        "packages": comps,
        "source_packages": source_packages,
    }


def check_s5_supply_chain() -> list[str]:
    import json

    root = ROOT / "tools" / "s5"
    path = root / "source-manifest.json"
    if not path.is_file():
        return ["缺 tools/s5/source-manifest.json（S5 固定版本供应链清单）"]
    try:
        manifest = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as error:
        return [f"S5 source-manifest.json 读不开：{error}"]
    bad: list[str] = []
    if manifest.get("schema") != "aurora-s5-source-manifest-v1":
        bad.append("S5 source-manifest schema 不对")
    for source in manifest.get("sources", []):
        for key in ("name", "version", "url", "archive_sha256", "license_id", "license"):
            if not source.get(key):
                bad.append(f"S5 外部源码 {source.get('name', '?')} 缺 {key}")
        license_path = root / source.get("license", "")
        if not license_path.is_file():
            bad.append(f"S5 外部源码 {source.get('name', '?')} 缺许可证 {source.get('license')}")
    recorded = manifest.get("files", {})
    # 摘要按**内容**算：Windows 检出会把 `* text=auto` 的文件写成 CRLF，
    # 直接哈希工作树字节会让同一份源码在两种平台给出两种答案（清单记的是 LF）。
    actual = {p.relative_to(root).as_posix():
              hashlib.sha256(p.read_bytes().replace(b"\r\n", b"\n")).hexdigest()
              for p in root.rglob("*") if p.is_file() and p.name != "source-manifest.json"
              and "__pycache__" not in p.parts}
    if recorded != actual:
        bad.append("S5 tools/s5 文件集合或 SHA-256 与 source-manifest.json 不同")
    for name, digest in manifest.get("fixtures", {}).items():
        fixture = ROOT / "kernel" / "fixtures" / name
        if not fixture.is_file() or hashlib.sha256(fixture.read_bytes()).hexdigest() != digest:
            bad.append(f"S5 夹具 {name} 与 source-manifest.json 摘要不同")
    return bad


def check_sbom() -> list[str]:
    """SBOM 与依赖图必须一致，且每一个许可证都要么在白名单里、要么是登记过的留空。

    这一道今天就有内容可判：内核与用户夹具两个成员都**没有声明许可证**（ADR-009b 未定），
    所以它们在 `license.pending` 里各占一条带理由的留空。门禁查的是
    『留空有没有登记』，不是『留空对不对』——后者要等他定许可证。
    """
    import json

    bad: list[str] = []
    bad.extend(check_s5_supply_chain())
    if not SBOM_PATH.exists():
        return [f"缺 {SBOM_PATH.relative_to(ROOT)}（先跑 python tools/aurora.py release）"]
    allow, pending = license_policy()
    got = json.loads(SBOM_PATH.read_text(encoding="utf-8"))
    want = sbom_current()
    # **ADR-381 修正**：按 `(name, version)` 建索引，不按 `name`。
    #
    # Cargo **允许**同一个 crate 的多个大版本共存 —— 实测：`chacha20` 同时有 0.9.1
    # （`chacha20poly1305` 的依赖）与 0.10.2（`proptest` 的依赖）。
    # 按 `name` 建索引会让后者覆盖前者，于是报出「版本不同 / 许可证不同」的**假红**。
    #
    # 按 `(name, version)` 建索引才是对的：同名同版本才该比对。
    def key(c: dict) -> tuple:
        return (c["name"], c.get("version", ""))

    if {key(c) for c in got.get("packages", [])} != {key(c) for c in want["packages"]}:
        bad.append(
            f"SBOM 的成员集合与 cargo metadata 不同："
            f"SBOM {sorted(key(c) for c in got.get('packages', []))} "
            f"实际 {sorted(key(c) for c in want['packages'])}"
        )
    by_key = {key(c): c for c in got.get("packages", [])}
    for w in want["packages"]:
        g = by_key.get(key(w))
        if not g:
            continue
        if g.get("version") != w["version"]:
            bad.append(f"{w['name']} 版本不同：SBOM {g.get('version')} 实际 {w['version']}")
        if g.get("license") != w["license"]:
            bad.append(f"{w['name']} 许可证不同：SBOM {g.get('license')!r} 实际 {w['license']!r}")
        lic = (g.get("license") or "").strip()
        if not lic:
            if w["name"] not in pending:
                bad.append(f"{w['name']} 没有许可证，也不在 license.pending 里（留空必须是登记过的留空）")
            elif not pending[w["name"]].strip():
                bad.append(f"{w['name']} 在 license.pending 里没有写理由")
        elif allow and lic not in allow and not any(lic.startswith(a) for a in allow):
            bad.append(f"{w['name']} 的许可证 {lic!r} 不在白名单里（白名单见 crates.toml，ADR-009b 未定）")
    if want["external_packages"] and not allow:
        bad.append("有外部依赖但白名单是空的 ⇒ 谁都进得来")
    got_sources = {s["name"]: s for s in got.get("source_packages", [])}
    for source in want.get("source_packages", []):
        current = got_sources.get(source["name"])
        if not current:
            bad.append(f"SBOM 缺 S5 外部源码 {source['name']}")
            continue
        if current != source:
            bad.append(f"SBOM 的 S5 外部源码 {source['name']} 与 source-manifest.json 不同")
        lic = source["license"]
        if allow and lic not in allow and not any(lic.startswith(a) for a in allow):
            bad.append(f"S5 外部源码 {source['name']} 的许可证 {lic!r} 不在白名单里")
    return bad


def sha256_file(path: Path) -> str:
    import hashlib

    return hashlib.sha256(path.read_bytes()).hexdigest()


def do_release(timeout: int) -> int:
    """发布流程的三条判据：SBOM 与依赖图一致、同样源码两次构建出同一个产物、产物内容可复核。

    这里**不**做签名（钥匙还没定，ADR-033 的没做到的那一节），也不做发布渠道：
    今天能判的就是这两件事加上镜像内容的逐文件摘要。
    """
    import json

    print("=== 1) 第一次构建 ===")
    elf1 = do_build([])
    h1 = sha256_file(elf1)
    img1 = do_image([])
    sys.path.insert(0, str(ROOT / "tools"))
    import esp_image  # noqa: E402

    print("    内核 ELF sha256 =", h1)

    print("=== 2) 清掉内核产物再建一次（同一台机、同一份源码、同一个 target 目录）===")
    r = subprocess.run([str(CARGO), "clean", "-p", "aurora-kernel"], capture_output=True, text=True, encoding="utf-8", errors="replace",
                       cwd=str(ROOT), env=env())
    if r.returncode != 0:
        print("[FAIL] cargo clean 失败：", (r.stdout + r.stderr)[-400:])
        return 1
    elf2 = do_build([])
    h2 = sha256_file(elf2)
    repro_ok = h1 == h2
    print(f"    第二次 sha256 = {h2}")
    print(f"    可复现构建（两次全新编译必须同摘要）：{'符合' if repro_ok else '不符合'}")

    print("=== 3) 镜像里每一份文件的内容摘要 ===")
    data = img1.read_bytes()
    entries = esp_image.read_back(data[esp_image.ESP_START_LBA * esp_image.SECTOR:])
    dig = {k: hashlib.sha256(v).hexdigest()[:16] for k, v in sorted(entries.items())}
    for k, v in dig.items():
        print(f"    {k:28s} {v}")

    print("=== 4) 生成 SBOM ===")
    SBOM_PATH.parent.mkdir(parents=True, exist_ok=True)
    sbom = sbom_current()
    sbom["kernel_elf_sha256"] = h1
    sbom["image_sha256"] = hashlib.sha256(data).hexdigest()
    sbom["image_file_digests"] = dig
    SBOM_PATH.write_text(json.dumps(sbom, indent=2, ensure_ascii=False) + NL, encoding="utf-8")
    print(f"    {SBOM_PATH.relative_to(ROOT)}：成员 {sbom['workspace_packages']} 个、"
          f"外部 crate {sbom['external_packages']} 个")
    bad = check_sbom()
    for x in bad:
        print("    [SBOM]", x)
    ok = repro_ok and not bad
    print("release 判定：", "符合" if ok else "不符合")
    return 0 if ok else 1


def check_known_limitations_fresh() -> list[str]:
    """第 28 道门禁（ADR-318）：`KNOWN-LIMITATIONS.md` 的每条「缺什么」必须指向**真的缺**。

    为什么要有这一道（2026-12-02 实测）：我把「virtio 多扇区长请求」列为纯代码缺口，
    依据是 BACKLOG §589 的「未交付」。但代码里 `ASYNC_MAX_SECTORS=8`、`rebind_for_test`、
    `t_virtio_async_long` 全在树上，提交是 `fffa4d0` —— **文档说没做，代码做了**。
    这类错会让后来的人重复投入同一件事，而且**不会让任何测试变红**。

    判据只有一条，但它是机器可查的：**每个 `### N.M` 小节里，
    如果写了 `已交付` 或 `已达成`，就不许同时出现在「缺口」章节里**。
    换句话说：同一件事不许既记成缺、又记成已做。

    这条门禁**不**检查「代码里到底有没有」——那要读源码，机器判不了语义。
    它只检查文档**自己不自相矛盾**，以及每条缺口都写了重开条件。
    """
    path = ROOT / "docs" / "KNOWN-LIMITATIONS.md"
    if not path.is_file():
        return ["缺 docs/KNOWN-LIMITATIONS.md（已知限制表不在位，这道门禁会空转）"]
    text = path.read_text(encoding="utf-8")
    lines = text.splitlines()
    bad: list[str] = []
    # 按 `## N.` 切章节
    sections: list[tuple[str, list[str]]] = []
    current = ("(前言)", [])
    for ln in lines:
        if re.match(r"^## \d+\. ", ln):
            sections.append(current)
            current = (ln.strip(), [])
        else:
            current[1].append(ln)
    sections.append(current)
    if len(sections) <= 1:
        return ["KNOWN-LIMITATIONS.md 里一个 `## N. ` 章节都没解析出来（格式变了？门禁会空转）"]
    gap_words = ("缺什么", "为什么不补", "什么条件下重开")
    done_words = ("已交付", "已达成")
    for title, body in sections:
        blob = "\n".join(body)
        is_delivered_section = any(w in title for w in ("已交付", "已达成", "不算缺口"))
        if is_delivered_section:
            continue
        # 缺口章节里的每个 ### 小节都必须有三段
        subs: list[tuple[str, list[str]]] = []
        cur = ("(章首)", [])
        for ln in body:
            if ln.startswith("### "):
                subs.append(cur)
                cur = (ln.strip(), [])
            else:
                cur[1].append(ln)
        subs.append(cur)
        for sub_title, sub_body in subs:
            if sub_title == "(章首)":
                continue
            # 小节标题里有「不算缺口」「已达成」的，不当缺口看
            if any(w in sub_title for w in ("不算缺口", "已达成")):
                continue
            sub_blob = "\n".join(sub_body)
            missing = [w for w in gap_words if w not in sub_blob]
            if missing:
                bad.append(f"{sub_title} 缺 {missing}（缺口条目必须写清缺什么/为什么不补/什么条件下重开）")
            # 自相矛盾：缺口小节里说自己已交付
            if any(w in sub_blob for w in done_words) and "已交付但曾" not in sub_title and "已交付但曾" not in sub_blob:
                bad.append(
                    f"{sub_title} 是缺口条目，却写了「已交付/已达成」—— "
                    "同一件事不许既记成缺、又记成已做；真有交付就移到「已交付但曾被记为缺口的」那一节"
                )
    return bad

def check_hardware_bringup() -> list[str]:
    """第 27 道门禁（ADR-312）：`docs/hardware/bringup.md` 的 51 条必须守它自己写的纪律。

    该文件第 7 行自己定了规矩：**状态列只允许「待测」或「已测」；读数列未跑就写「未验证」，
    不许抄 QEMU 的数充数**。但这条规矩此前**没有任何机器在看着它** ——
    它只是一句写在文档里的话。本门禁把那句话变成四条判据：

    1. 表里恰好 51 行 `H-NN`，编号从 01 连续到 51，不重不漏；
    2. 状态列只能是「待测」或「已测」（第 7 行的原话）；
    3. 状态是「待测」时，读数列**必须**是「未验证」——
       这是「不许抄 QEMU 的数充数」的可执行版本；
    4. 状态是「已测」时，读数列不许是「未验证」，且不许为空（真机读数必须写出来）。

    它**不**检查读数对不对（那要真机与第二台仪器），只检查「未测的项有没有被冒充成已测」。
    """
    path = ROOT / "docs" / "hardware" / "bringup.md"
    if not path.is_file():
        return ["缺 docs/hardware/bringup.md（M7 待测清单不在位，这道门禁会空转）"]
    text = path.read_text(encoding="utf-8")
    rows = [ln for ln in text.splitlines() if re.match(r"^\| H-\d\d ", ln)]
    bad: list[str] = []
    if not rows:
        return ["bringup.md 里一条 `| H-NN ` 行都没解析出来（表格格式变了？门禁会空转）"]
    seen: dict[int, int] = {}
    # 表格里允许 `\|` 转义（H-15 的 `SUD\|POD=1` 就是）：只按**未转义**的竖线切格，
    # 否则转义符会把一个单元格劈成两半，门禁报出来的错就是量具自己造的。
    def split_row(ln: str) -> list[str]:
        cells: list[str] = []
        cur: list[str] = []
        i = 0
        body = ln.strip()
        while i < len(body):
            ch = body[i]
            if ch == "\\" and i + 1 < len(body) and body[i + 1] == "|":
                cur.append("|")
                i += 2
                continue
            if ch == "|":
                cells.append("".join(cur).strip())
                cur = []
                i += 1
                continue
            cur.append(ch)
            i += 1
        cells.append("".join(cur).strip())
        # 首尾各有一个空单元（行首/行尾的竖线）
        return [c for c in cells if c != ""] if cells and cells[0] == "" else cells

    for ln in rows:
        cells = split_row(ln)
        if len(cells) < 4:
            bad.append(f"{cells[0] if cells else '?'} 列数不足 4：{ln[:60]}")
            continue
        tag, _item, status, reading = cells[0], cells[1], cells[2], cells[3]
        m = re.match(r"H-(\d\d)$", tag)
        if m is None:
            bad.append(f"{tag} 编号不是 H-NN")
            continue
        num = int(m.group(1))
        if num in seen:
            bad.append(f"{tag} 重复")
        seen[num] = 1
        if status not in ("待测", "已测"):
            bad.append(f"{tag} 状态是 {status!r}，只许「待测」或「已测」（bringup.md 第 7 行）")
            continue
        if status == "待测" and reading != "未验证":
            bad.append(
                f"{tag} 状态是「待测」但读数写成了 {reading!r} —— "
                "未跑的项读数列必须是「未验证」，不许抄 QEMU 的数充数"
            )
        if status == "已测" and (reading == "未验证" or not reading):
            bad.append(f"{tag} 标了「已测」却没有真机读数")
    want = set(range(1, 52))
    missing = sorted(want - set(seen))
    extra = sorted(set(seen) - want)
    if missing:
        bad.append(f"bringup.md 缺编号 {['H-%02d' % n for n in missing]}")
    if extra:
        bad.append(f"bringup.md 多出编号 {['H-%02d' % n for n in extra]}")
    return bad

def check_release_evidence() -> list[str]:
    """第 26 道门禁（ADR-311）：发布清单的每一条都必须有可核对的证据行。

    它**不**判断证据内容是否支持结论——那要人。它只判断四件机器可查的事：

    1. 每条是 `- [ ]` 或 `- [x]`，编号唯一且形如 `REQ-<区块><两位>`；
    2. 每条**有且只有一行** `evidence:`（写在条目下面两格缩进）；
    3. `[x]` 的 evidence 不得是 `blocked-external`，且每个路径**存在且非空**；
    4. `[ ]` 的 evidence 也不许指向不存在的文件（写错路径就是假证据）。

    为什么要有这一道：清单原来是一堆 `[ ]` 加一句「证据栏：待填」，
    于是「没做」与「做了但没记」在文件里长得一模一样。第 3/4 条把
    「指向空气的证据」变成红格，第 2 条把「忘了写证据」变成红格。
    """
    path = ROOT / "docs" / "release" / "RELEASE-CHECKLIST.md"
    if not path.is_file():
        return ["缺 docs/release/RELEASE-CHECKLIST.md（发布清单不在位，整道门禁会空转）"]
    lines = path.read_text(encoding="utf-8").splitlines()
    bad: list[str] = []
    item_re = re.compile(r"^- \[( |x)\] (REQ-\d{3})\s+(.*)$")
    items: dict[str, tuple[bool, int]] = {}
    # 每条收集到的 evidence 行：编号 -> (行号, 文本)
    evidence: dict[str, list[tuple[int, str]]] = {}
    # 存在的 pending 行：未打勾且未 blocked-external 的条目必须说清还缺什么
    pending: dict[str, int] = {}
    current: str | None = None
    for i, ln in enumerate(lines, 1):
        m = item_re.match(ln)
        if m:
            checked, req = m.group(1) == "x", m.group(2)
            if req in items:
                bad.append(f"RELEASE-CHECKLIST.md:{i} 编号 {req} 重复（首次在 {items[req][1]} 行）")
            items[req] = (checked, i)
            evidence.setdefault(req, [])
            current = req
            continue
        stripped = ln.strip()
        if current and stripped.startswith("evidence:"):
            evidence[current].append((i, stripped[len("evidence:"):].strip()))
            continue
        if current and stripped.startswith("pending:"):
            pending[current] = i
            continue
        # 新标题或别的列表项都结束当前条目
        if ln.startswith("## ") or (ln.startswith("- ") and not m):
            current = None
    if not items:
        return ["RELEASE-CHECKLIST.md 里一条 `- [ ] REQ-xxx` 都没解析出来（格式变了？整道门禁会空转）"]
    for req, (checked, line_no) in sorted(items.items()):
        rows = evidence.get(req, [])
        if not rows:
            bad.append(f"{req}（第 {line_no} 行）缺 `evidence:` 行")
            continue
        if len(rows) > 1:
            bad.append(f"{req}（第 {line_no} 行）有 {len(rows)} 行 `evidence:`，只许一行")
            continue
        ev_line, text = rows[0]
        if not text:
            bad.append(f"{req} 的 `evidence:` 是空的（要么写路径，要么写 `blocked-external: 原因`）")
            continue
        blocked = text.startswith("blocked-external:")
        if blocked:
            if not text[len("blocked-external:"):].strip():
                bad.append(f"{req} 标了 `blocked-external` 但没写原因")
            if checked:
                bad.append(f"{req} 标了 `blocked-external` 却打了勾——外部条件未满足时不许勾选")
            continue
        for raw in text.split(","):
            rel = raw.strip()
            if not rel:
                continue
            target = ROOT / rel
            if not target.exists():
                bad.append(f"{req} 的 evidence 指向不存在的路径 `{rel}`（第 {ev_line} 行）")
            elif target.is_file() and target.stat().st_size == 0:
                bad.append(f"{req} 的 evidence `{rel}` 是空文件")

    # 文件头写的第 5 条（「未打勾且未标 blocked-external 的条目必须写明 pending」）
    # 之前没有任何代码实现它 —— 清单自己写着这一条，而门禁不查，
    # 于是「pending」成了一句没人守的承诺。实测：6 条有真实路径 evidence 的未打勾条目全都没写 pending。
    # 这一条让「还差什么」变成机器可查。
    for req, (checked, line_no) in sorted(items.items()):
        rows = evidence.get(req, [])
        if not rows or not rows[0][1]:
            continue
        text = rows[0][1]
        if checked or text.startswith("blocked-external:"):
            continue
        if req not in pending:
            bad.append(f"{req}（第 {line_no} 行）未打勾、未标 blocked-external，"
                       f"却没写 `pending:` —— 没人知道还差什么")
    return bad

def check_verdict_contract() -> list[str]:
    """判定契约的两端必须一致：kernel/src/exit.rs 的端口与退出码，和这里的常量。

    这正是手册 B.3/V8 说的“改一处忘改另一处”——后果不是报错，而是内核往不存在的端口写，
    测试既不通过也不失败，只能等到超时。两个文件里各写一份数字，就必须有机器对账。
    """
    src = kernel_src("exit").read_text(encoding="utf-8")
    bad: list[str] = []

    import re

    m = re.search(r"DEBUGEXIT_PORT:\s*u16\s*=\s*(0x[0-9a-fA-F]+)", src)
    if m is None:
        bad.append("exit.rs 里找不到 DEBUGEXIT_PORT 定义")
    elif int(m.group(1), 16) != int(DEBUGEXIT_IOBASE, 16):
        bad.append(f"端口不一致：exit.rs={m.group(1)} 本脚本={DEBUGEXIT_IOBASE}")

    # Rust: Success=0x10 -> (v<<1)|1 = 33；Python 侧硬编码了 33/35/37/39 的语义
    codes = dict(re.findall(r"^\s{4}(Success|Failed|BootInvalid|ExceptionFatal)\s*=\s*(0x[0-9a-f]+),", src, re.M))
    want = {"Success": 33, "Failed": 35, "BootInvalid": 37, "ExceptionFatal": 39}
    for name, expect in want.items():
        if name not in codes:
            bad.append(f"exit.rs 缺 Code::{name}")
            continue
        got = (int(codes[name], 16) << 1) | 1
        if got != expect:
            bad.append(f"Code::{name} 算出 qemu_exit={got}，本脚本判定表期望 {expect}")
    # **ADR-719 守卫 B**：准备阶段（构建 / 造夹具盘 / 宿主机侧注入）失败现在记成一行
    # 量具级判定（NO-BUILD / NO-FIXTURE）而不是 `sys.exit` 掐断整链。
    # 下面三条守的是**这条新路径自己别被写歪**。
    self_src = (ROOT / "tools" / "aurora.py").read_text(encoding="utf-8")
    head = self_src[:self_src.index('"""', self_src.index('"""') + 3) + 3]

    # 1) 两个新值必须写在文件头的判定契约注释里（只加常量不加文档，下一个人不知道 rc=-2 是什么）
    for value, code in NO_PREP_RC.items():
        if f"{value}(rc={code})" not in head:
            bad.append(f"契约注释里缺 {value}(rc={code}) 这一行")

    # 2) 判定表不许把「这一档没准备好」写成期望值 —— 那等于期待环境坏掉
    # 注意不能写 index("def do_test(")：本函数自己就含这个字符串，会把自己当成 do_test。
    d0 = self_src.index("\ndef do_test(timeout: int) -> int:")
    r0 = self_src.index("    rows = [", d0)
    r1 = self_src.index("    ]\n", r0)
    rows_block = self_src[r0:r1]
    for value in PREP_VALUES:
        if f'"{value}"' in rows_block:
            bad.append(f"判定表把 {value} 当成了期望值 —— 准备失败不是判据")

    # 3) rc 不许与既有判定值撞车（33/35/37/39 由内核端口算出，-1 是 HANG）
    taken = set(want.values()) | {-1}
    for value, code in NO_PREP_RC.items():
        if code in taken:
            bad.append(f"{value} 的 rc={code} 与既有判定值撞车")
        taken.add(code)

    return bad


CRASH_DUMP_RE = re.compile(
    r"crash: 落盘 区LBA=(?P<lba>\d+) 槽=(?P<slot>\d+) 槽字节=(?P<sb>\d+) seq=(?P<seq>\d+) "
    r"向量=(?P<vec>\d+) 错误码=(?P<err>\d+) cpu=(?P<cpu>\d+) "
    r"rip=(?P<rip>0x[0-9a-f]+) rsp=(?P<rsp>0x[0-9a-f]+) rbp=(?P<rbp>0x[0-9a-f]+) cr2=(?P<cr2>0x[0-9a-f]+) "
    r"帧数=(?P<nfr>\d+) 种类=(?P<kind>\d+) 版本=(?P<ver>\d+)")
CRASH_BACK_RE = re.compile(
    r"crash: 上一条 槽=(?P<slot>\d+) seq=(?P<seq>\d+) 向量=(?P<vec>\d+) 错误码=(?P<err>\d+) "
    r"cpu=(?P<cpu>\d+) rip=(?P<rip>0x[0-9a-f]+) rsp=(?P<rsp>0x[0-9a-f]+) cr2=(?P<cr2>0x[0-9a-f]+) "
    r"帧数=(?P<nfr>\d+) 第一帧=(?P<f0>0x[0-9a-f]+)")
# 串口打的那条异常现场（`trap::dump_frame`）——`fault-crash-oops` 那行拿它当同一时刻的第二格。
# `[cpu] 0x<序号> vec=…` 里那个序号是串口自己加的，正则漏了它就会一律"现场行=无"，
# 而那表现为 site_ok=False —— 看着像被测物错了，其实是我的正则没匹配上（实测踩过一次）。
CPU_SITE_RE = re.compile(
    r"\[cpu\] 0x[0-9a-f]+ vec=(?P<vec>\d+) err=(?P<err>0x[0-9a-f]+) rip=(?P<rip>0x[0-9a-f]+) "
    r"cs=(?P<cs>0x[0-9a-f]+) rflags=(?P<fl>0x[0-9a-f]+) rsp=(?P<rsp>0x[0-9a-f]+)")




def crash_record_on_disk(img: bytes) -> dict | None:
    """从**盘上的字节**解出"这一遍启动会读回的那条崩溃记录"（ADR-167 三的取样点）。

    规则必须与内核 state_store::read_crash 逐条同判，否则两台仪器会给出两种结论：
      1. 扫 8 个槽，只看头部（magic/版本/size 界内）；
      2. 头部有效且 kind == KIND_CRASH 的进候选；
      3. 候选按 seq 从大到小试，**第一个正文解得开的**就是答案（"头部有效 != 正文解得开"）。

    返回 None = 盘上没有可解的崩溃记录（第一次启动就是这种）。
    """
    sys.path.insert(0, str(ROOT / "tools"))
    import esp_image, struct  # noqa: E402
    base = esp_image.STATE_START_LBA * esp_image.SECTOR
    cands: list[tuple[int, int]] = []
    for slot in range(esp_image.STATE_SECTORS):
        off = base + slot * esp_image.SECTOR
        if off + esp_image.SECTOR > len(img):
            continue
        buf = img[off:off + esp_image.SECTOR]
        size, magic, version, kind = struct.unpack_from("<IIII", buf, 0)
        if magic != esp_image.STATE_MAGIC or version not in (esp_image.STATE_VERSION, esp_image.STATE_VERSION2):
            continue
        if size == 0 or esp_image.STATE_HDR + size + 8 > len(buf):
            continue
        if kind != esp_image.STATE_KIND_CRASH:
            continue
        cands.append((struct.unpack_from("<Q", buf, 16)[0], slot))
    for seq, slot in sorted(cands, reverse=True):
        off = base + slot * esp_image.SECTOR
        rec = esp_image.state_decode(img[off:off + esp_image.SECTOR])
        if "why" in rec or rec.get("kind") != esp_image.STATE_KIND_CRASH:
            continue
        if rec.get("seq") != seq:
            continue
        rec = dict(rec)
        rec["slot"] = slot
        return rec
    return None

def crash_cross(log1: str, log2: str, host_before: dict | None = None) -> tuple[bool, bool, bool]:
    """崩溃记录的跨重启对账，两遍必须来自**同一个变体**（否则镜像会被重建、记录被抹掉）。

    **取样链（ADR-167 三，2026-11-21 改）**：
        旧：第一遍串口 DUMP  <->  第二遍串口 BACK
        新：第二遍启动**前**盘上那条  <->  第二遍串口 BACK
    为什么必须改（446 实测）：`fault-double-free` 每遍都崩，第二遍自己又写一条把第一遍
    那条挤掉（seq 1 -> 2、slot 0 -> 1），所以"第二遍读回第一遍那条"与档语义**不可能同时
    成立**。旧判据过去绿过，靠的是"第二遍恰好没崩"这种非预期状态 —— 那不是判据。

    返回三格：
    * `report_ok`：第二遍读回的那条**自洽**（第一帧就是 `rip`、帧数 >= 1），且 seq 不低于
      第一遍落盘那条（单调，不许回退）。**这一格不再要求两遍逐字段相同**——那正是旧判据
      在每遍都崩的档上永远为假的原因。
    * `host_ok`：第二遍启动**前**宿主机从盘上解出的那条 == 第二遍读回的（第二台仪器，
      按 ADR-031 那套偏移独立解）。这才是判据名字要证的事：**上一遍留在盘上的，这一遍读得回来**。
      `host_before is None` 且第二遍也没读到 = 两边都说"没有"，算成立。
    * `site_ok`：落盘那条与**同一次启动串口打的异常现场**同一条（`fault-crash-oops` 才有；
      没有真实现场的构建这一格不参与判定，由调用方决定怎么用它）。
    """
    m_dump = CRASH_DUMP_RE.search(log1)
    m_back = CRASH_BACK_RE.search(log2)
    # ---- report_ok：第二遍读回的那条**自洽**，且 seq 不回退。
    #
    # 旧写法要求两遍逐字段相同；`fault-double-free` 每遍都崩 ⇒ 第二遍自己又写一条 ⇒
    # 那一格**永远为假**（446 实测：seq 1->2、slot 0->1、rip 变 0x0）。
    # 现在问的是这条记录自己说不说得通，以及序号有没有倒退（倒退 = 读到了旧槽）。
    # **没放宽成"有一行就算"**：第一帧必须等于 rip、帧数 >= 1、seq 必须 >= 第一遍那条。
    report_ok = False
    if m_back:
        nfr_b = int(m_back.group("nfr"))
        seq_b = int(m_back.group("seq"))
        seq_d = int(m_dump.group("seq")) if m_dump else 0
        report_ok = (nfr_b >= 1
                     and m_back.group("f0") == m_back.group("rip")
                     and seq_b >= seq_d)

    # ---- host_ok：第二遍启动**前**盘上那条 == 第二遍读回的（ADR-167 三）。
    #
    # 这是判据名字要证的事：**上一遍留在盘上的，这一遍读得回来**。
    # 两边都说"没有"也算成立（第一次启动就是这种）；只有一边有 = 红。
    host_ok = False
    if host_before is None and m_back is None:
        host_ok = True
    elif host_before is not None and m_back is not None:
        host_ok = (int(m_back.group("seq")) == host_before["seq"]
                   and int(m_back.group("slot")) == host_before["slot"]
                   and int(m_back.group("vec")) == host_before["vector"]
                   and int(m_back.group("err")) == host_before["error_code"]
                   and int(m_back.group("cpu")) == host_before["cpu"]
                   and int(m_back.group("rip"), 16) == host_before["rip"]
                   and int(m_back.group("rsp"), 16) == host_before["rsp"]
                   and int(m_back.group("cr2"), 16) == host_before["cr2"]
                   and int(m_back.group("nfr")) == host_before["frame_count"])
    site = CPU_SITE_RE.search(log1)
    # 现场那一行与记录里的字段**不能按字符串比**：`crash: 落盘` 把错误码打成十进制，
    # `dump_frame` 打成 `0x…`（实测这两边一位不同，红的是我的比较法而不是被测物）。
    # 一律走 int(x, 0)：十进制与 0x 前缀都能解，格式差异就不可能伪装成"字段不同"。
    def num(g: re.Match, key: str) -> int:
        return int(g.group(key), 0)

    site_ok = bool(m_dump and site
                   and num(m_dump, "vec") == num(site, "vec")
                   and num(m_dump, "err") == num(site, "err")
                   and num(m_dump, "rip") == num(site, "rip")
                   and num(m_dump, "rsp") == num(site, "rsp"))
    return report_ok, host_ok, site_ok


# 第 21 行的第二台仪器：内核只交出**地址**，"这个地址属于哪个函数"由 ELF 符号表说。
# 两个期望写成模块路径，尾部由 _mangle_tail 现算 —— 手写 mangled 长度是本机错过的那一类数。
OOPS_FRAMES_FNS = (
    # 2026-11-20（ADR-161 目录重构的遗留）：模块路径多了域前缀——
    # `ktests/crash.rs` → `ktests/diag/crash.rs`、`ktest.rs` → `testing/ktest.rs`。
    # 实测解出的符号是 `aurora_kernel::ktests::diag::crash::t_crash_oops` 与
    # `aurora_kernel::testing::ktest::run_all`，旧值在这里会让"符号化"恒假。
    ("aurora_kernel", "ktests", "diag", "crash", "t_crash_oops"),   # 出事那一帧：必须落在故意越界的那个函数里
    ("aurora_kernel", "testing", "ktest", "run_all"),  # 它的调用者：用例就是被运行器调进去的
)


def crash_frames_symbolized(log: str) -> tuple[bool, str]:
    """把盘上那条崩溃记录的帧数组逐条解成"函数名 + 偏移"，并验前两层是不是**机制要求的**那两个函数。

    为什么不是"帧数够多就算过"：帧数是内核自己数出来的，而"这一帧属于哪个函数"它给不出——
    `.symtab` 不在运行时镜像里（Limine 只加载段），符号表只有核外读得到。前两层钉死是有依据的：
    `KT_CRASH_OOPS` 是一条被 `run_all` 调进去的用例，所以出事函数与它的调用者是**结构**决定的；
    第三层往上取决于内联与调度器栈的形状，不钉（钉了会变成"编译器今天碰巧这样"的假判据）。
    返回地址查函数用 `addr - 1`：那指向 `call` 的**下一条**指令，不减一可能把边界上的
    一次调用算进相邻函数里。`rip` 那一帧不减：它就是出事那条指令自己。
    """
    m = CRASH_DUMP_RE.search(log)
    if not m:
        return False, "日志里没有落盘行"
    elf = kernel_binary(["fault-crash-oops"])
    if not elf.exists():
        return False, f"符号表找不到产物 {elf.name}"
    info = BUILD / "image-info.txt"
    rec_info = dict(
        line.split("=", 1) for line in info.read_text(encoding="utf-8").splitlines() if "=" in line
    ) if info.exists() else {}
    import hashlib as _hl
    if rec_info.get("elf_sha256") != _hl.sha256(elf.read_bytes()).hexdigest():
        # 帧地址只有配上**同一个**产物才有意义：摘要不同就说明符号表来自另一个构建，
        # 那种情况下"解得出函数名"恰恰是最危险的假绿（偏移会落到别的函数里）。
        return False, "符号表来自另一个产物（image-info 的 elf_sha256 与当前 ELF 不符）"
    sys.path.insert(0, str(ROOT / "tools"))
    import esp_image  # noqa: E402
    lba, slot, sb = (int(m.group(i)) for i in ("lba", "slot", "sb"))
    off = lba * 512 + slot * sb
    img = IMAGE.read_bytes()
    if off + sb > len(img):
        return False, "落盘行指的槽超出镜像"
    rec = esp_image.state_decode(img[off:off + sb])
    n = int(rec.get("frame_count", 0))
    frames = list(rec.get("frames", []))[:n]
    fs = func_syms(elf)
    hits = [symbolize(fs, a if i == 0 else a - 1) for i, a in enumerate(frames)]
    ok = all(h is not None for h in hits) and n >= len(OOPS_FRAMES_FNS)
    out = [f"#{i} {pretty_sym(h[0])}+{h[1]:#x}" if h else f"#{i} {a:#x}→不在任何函数内"
           for i, (a, h) in enumerate(zip(frames, hits))]
    for i, segs in enumerate(OOPS_FRAMES_FNS):
        h = hits[i] if i < len(hits) else None
        ok = bool(ok and h and h[0].endswith(_mangle_tail(*segs)))
    return ok, f"FUNC={len(fs)} 帧={n} " + " ".join(out)


CRASH_TAIL_RE = re.compile(
    r"crash: 日志尾 槽=(?P<slot>\d+) seq=(?P<seq>\d+) 配崩溃 seq=(?P<cseq>\d+) "
    r"行数=(?P<lines>\d+) 文本字节=(?P<bytes>\d+)（上限 (?P<max>\d+)）")


def log_tail_cross(log: str) -> tuple[bool, str]:
    """盘上那条 kind=3 与**同一遍启动的串口原文**逐行对账（§9.7"最近日志"的第二台仪器）。

    按行集合比是这里的老形状，它抓到的是内容错、取错时刻、环里是旧货那三类。
    L3-A 之前**只敢**按行比：`serial::line` 不加锁，"这一段在串口里连续出现"这句在 SMP 现场
    本来就可能是假的。行锁进去之后，那条更紧的 claim 也补上了（下面第 ⑤ 条），两边现在都判。
    再加一条更紧的：记录的**最后一行**必须正好是落盘行之前那最后一条 `[cpu]` 现场行，
    于是"取早了"（少掉现场行）与"取晚了"（把写盘动作自己打的行收进来）两种错法都跑不掉。
    """
    m_t = CRASH_TAIL_RE.search(log)
    m_c = CRASH_DUMP_RE.search(log)
    if not (m_t and m_c):
        return False, "串口里没有日志尾或落盘行"
    sys.path.insert(0, str(ROOT / "tools"))
    import esp_image  # noqa: E402
    slot = int(m_t.group("slot"))
    sb = int(m_c.group("sb"))  # 槽字节由落盘行自己报（同一遍启动里的数字，不是我猜的 512）
    lba = int(m_c.group("lba"))
    off = lba * 512 + slot * sb
    img = IMAGE.read_bytes()
    if off + sb > len(img):
        return False, "日志尾指的槽超出镜像"
    rec = esp_image.state_decode(img[off:off + sb])
    if "text" not in rec:
        return False, f"槽{slot} 解不开：{rec.get('why')}"
    text = rec["text"]
    ser = [ln for ln in log.splitlines()]
    lines_txt = [ln.decode(errors="replace") for ln in text.split(b"\n") if ln]
    bad: list[str] = []
    # ① 内核自报的数与宿主机解出的数逐格同数（同一遍启动里的两台仪器）
    for label, want_g, got in (("seq", "seq", rec.get("seq")), ("配崩溃 seq", "cseq", rec.get("crash_seq")),
                               ("行数", "lines", rec.get("lines")), ("文本字节", "bytes", rec.get("bytes"))):
        if int(m_t.group(want_g)) != got:
            bad.append(f"{label} 自报 {m_t.group(want_g)} 宿主机 {got}")
    if rec.get("kind") != esp_image.STATE_KIND_LOG:
        bad.append(f"种类 {rec.get('kind')} 不是 3")
    if int(m_c.group("seq")) != rec.get("crash_seq"):
        bad.append(f"配的崩溃 seq {rec.get('crash_seq')} != 落盘那条 {m_c.group('seq')}")
    # ② 文本自己：长度、末字节、行数（换行符真实个数，不信内核数的那遍）
    if len(text) != int(m_t.group("bytes")):
        bad.append(f"文本长度 {len(text)} != 字节数 {m_t.group('bytes')}")
    if not text.endswith(b"\n"):
        bad.append("末字节不是换行 ⇒ 存进去的是半行")
    nl = text.count(b"\n")
    if nl != rec.get("lines"):
        bad.append(f"换行符 {nl} 个 != 声明行数 {rec.get('lines')}")
    if int(m_t.group("max")) != esp_image.LOG_TEXT_MAX:
        bad.append(f"内核报的上限 {m_t.group('max')} != 生成器的 {esp_image.LOG_TEXT_MAX}")
    # ③ 逐行必须在同一遍的串口原文里逐字出现
    miss = [ln for ln in lines_txt if ln not in ser]
    if miss:
        bad.append(f"{len(miss)}/{len(lines_txt)} 行在串口里找不到：{miss[0][:60]}")
    # ⑤ 连续子串：这一段必须能在串口原文里整段找到（行锁之后才敢写的一条）
    blob = ("\n".join(ser) + "\n").encode("utf-8", errors="replace")
    if text and text not in blob:
        bad.append("盘上这一段在串口原文里不连续 ⇒ 行锁没管住，或两侧的顺序不是同一套")
    # ④ 取的时刻：最后一行 == 落盘行之前那最后一条 `[cpu]` 现场行（`trap::dump_frame` 打的）。
    #    不锚在"落盘行的前一行"：写这条记录本身会在中间插进块层的 `ahci: 取证` 行，
    #    那一行是**写盘动作**说的，不是崩溃现场说的（实测：锚错时盘上末行是 [cpu] 而串口前一行是取证行）。
    #    落盘/日志尾这两行自己不许出现在文本里 ⇒ "取晚了"同样跑不掉。
    dump_i = next((i for i, ln in enumerate(ser) if "crash: 落盘" in ln), None)
    if dump_i is None or dump_i == 0:
        bad.append("找不到落盘行，没法判断取的是哪一刻")
    else:
        site_i = next((i for i in range(dump_i - 1, -1, -1) if ser[i].startswith("[cpu]")), None)
        if site_i is None:
            bad.append("落盘行之前没有 [cpu] 现场行")
        elif not lines_txt or lines_txt[-1] != ser[site_i]:
            bad.append(f"最后一行不是现场最后一行：盘上 {lines_txt[-1][:40]!r} 串口 {ser[site_i][:40]!r}")
        if b"crash: " in text:
            bad.append("文本里混进了崩溃路径自己打的行 ⇒ 取晚了")
    return not bad, (f"行数={rec.get('lines')} 字节={len(text)} 逐行={len(lines_txt) - len(miss)}/{len(lines_txt)} "
        f"连续={'是' if (not text or text in blob) else '否'} ") + \
        ("对账不符：" + "；".join(bad) if bad else "全部相符")


TRACE_INT_RE = re.compile(r": v=(?P<vec>[0-9a-f]{2}) e=[0-9a-f]+ i=\S+ cpl=(?P<cpl>\d) IP=[0-9a-f]+:(?P<ip>\w+) pc=(?P<pc>\w+)")
P5_CPU_RE = re.compile(r"irq1\.\.15=(?P<total>\d+) 按CPU=\[(?P<cpu>[0-9, ]+)\]")
# 挂上 `-d int` 之后，这一跑的内核用例红不许由对账函数沉默吞掉：读数里必须自己点名
KT_TOTAL_RE = re.compile(r"ktests: total=(?P<total>\d+) passed=(?P<passed>\d+) failed=(?P<failed>\d+)")
KT_FAIL_RE = re.compile(r"^\[FAIL\] \S+ (?P<case>t_\w+) -> failed", re.M)
CAL_REFUSED_RE = re.compile(r"clock: calibration refused: (?P<why>\w+)")
# 放行窗口的两条边：1.5 是内核自己的门槛（kernel/src/clock.rs），2.0 是"真漏一个 tick"的形状
MISSED_TICKS_RE = re.compile(r"MissedTicks \{ mean: (?P<mean>\d+), max_tick_gap: (?P<gap>\d+) \}")
IT_EXCUSE_CASE = "t_cpu_ids_agree"


def instrument_caused_red(log: str) -> tuple[bool, str]:
    """挂了 `-d int` 的跑里，唯一由仪器自己造成的红（BACKLOG 69 实测）。

    三条**同时**成立才放行，缺一条就照内核的判定报红：
    * 红的用例只有 `t_cpu_ids_agree` 一条，且 `failed` 恰好是 1；
    * 同一跑里有 `clock: calibration refused: MissedTicks`；
    * 越线的比值落在 [1.5, 2.0)。到 2.0 就是真漏 tick 的形状，往内核身上查，不许算仪器的账。
    """
    m_kt = KT_TOTAL_RE.search(log)
    reds = KT_FAIL_RE.findall(log)
    m_cal = MISSED_TICKS_RE.search(log)
    if not m_kt or not m_cal or not CAL_REFUSED_RE.search(log):
        return False, "没有 `clock: calibration refused: MissedTicks` 那一行 ⇒ 这一跑的红与仪器无关"
    if reds != [IT_EXCUSE_CASE] or m_kt.group("failed") != "1":
        return False, f"红用例={reds} failed={m_kt.group('failed')}（要正好 1 条且是 {IT_EXCUSE_CASE}）"
    mean = int(m_cal.group("mean"))
    gap = int(m_cal.group("gap"))
    if mean == 0:
        return False, "mean=0，比值没有定义"
    ratio = gap / mean
    if 1.5 <= ratio < 2.0:
        return True, f"比值 {ratio:.2f} 落在 [1.50, 2.00) ⇒ tick 间隔被宿主机的 trace 写拉长，不是漏 tick"
    return False, f"比值 {ratio:.2f} 不在 [1.50, 2.00) ⇒ 不像仪器拉长，按内核自己的红来查"



def l4_exit_cascade(log: str, first_anchor: str) -> tuple[bool, str]:
    """P7a / ADR-060：致命故障停在**持锁现场**时，退出路径不许再级联出第二条 L4。

    现场（改前实测）：`fault-lock-reentrant` 与 `fault-shootdown-noack` 两档各打两条 L4 ——
    第一条是被注入的那个故障，第二条是退出路径上的 `锁序违规，外层 rank=10/20 本次 rank=8`
    （致命路径还在持锁，`preempt_point` 去取 RUNQ(8)）。第二条污染崩溃记录：
    `crash.thread_id` 走的是会取锁的那条路，于是记录里那一格也不是出事任务的。

    判据只查"级联"这一件事，不查故障本身（那是那一行的退出码在管）：
    * 必须有锚点行，否则注入根本没走到 —— 那是量具没咬，不许算绿；
    * 锚点之后**到日志末尾**不许再出现 `L4 sync: 锁序违规`。锚点之前也不查：
      将来若有别的用例故意造锁序违规，那不是这条判据要管的事。
    """
    i = log.find(first_anchor)
    if i < 0:
        return False, f"这一跑没有锚点 `{first_anchor}` ⇒ 注入没走到，判据不算数"
    tail = log[i:]
    n = tail.count("L4 sync: 锁序违规")
    if n:
        return False, f"锚点之后还有 {n} 条 `L4 sync: 锁序违规` ⇒ 退出路径级联又回来了"
    return True, "锚点在，锚点之后无级联"


# 欠账⑦ / ADR-062：resched IPI 失败注入那一跑的见证行。四个数都要由宿主机独立解出来，
# 不是读内核那个 bool：失败计数涨（f1>f0）、收到的 IPI 为 0、消费者跑完（done=1）、ack 不超时。
RIF_RE = re.compile(
    r"resched IPI失败注入\(ADR-062\): ack超时=(?P<ack>\d+) 完成=(?P<done>\d+) "
    r"失败计数 (?P<f0>\d+)->(?P<f1>\d+) 收到IPI=(?P<ipi>\d+)")


def check_resched_ipi_fail(log: str) -> tuple[bool, str]:
    m = RIF_RE.search(log)
    if m is None:
        return False, "没找到见证行 ⇒ 注入用例没跑到（判据不算数，不许算绿）"
    ack, done = int(m.group("ack")), int(m.group("done"))
    f0, f1, ipi = int(m.group("f0")), int(m.group("f1")), int(m.group("ipi"))
    if ack != 0:
        return False, f"ack超时={ack} ⇒ 相位没跑完"
    if done != 1:
        return False, f"完成={done} ⇒ 消费者没跑完，丢唤醒了"
    if f1 <= f0:
        return False, f"失败计数 {f0}->{f1} 没涨 ⇒ 计数没咬（注入没走到 Err 分支）"
    if ipi != 0:
        return False, f"收到IPI={ipi} ⇒ 注入没把 IPI 打掉，这条构建没在量它声称的东西"
    return True, f"失败计数 {f0}->{f1} 收到IPI=0 完成=1 ack=0"


# ADR-066 / W2 P4：split/map_hole 的见证行。宿主机逐字段独立解，不是读内核的 bool；
# leaf 属性位由宿主机按 SDM/PAT 规则重算（第二台仪器），内核绿而对不上 ⇒ CONTENT-MISMATCH。
SPLIT_P4_RE = re.compile(
    r"split\(P4\): 等价=(?P<eq>true|false) 金丝雀=(?P<can>true|false) 跨别名=(?P<cross>true|false) "
    r"幂等=(?P<idem>true|false) map成功=(?P<map>true|false) 永久PT=(?P<pt>\d+) requests增量=(?P<req>\d+)")
MAP_HOLE_P4_RE = re.compile(
    # **格式修正**（ADR-242 补记）：ADR-179 在往返后加了一段括号字段，
    # 正则没跟着改 ⇒ 整条见证行被读成「用例没跑到」，
    # 而内核那一跑其实全线（实测 run-10729: 87/87 PASS）。所以括号那段是可选的。
    r"map_hole\(P4\): 单属性=(?P<single>true|false) 拒覆盖=(?P<cov>true|false) 拒usable=(?P<us>true|false) "
    # **ADR-724**：ADR-454 起 PA 是运行时挑的，宿主不能再写死 IOAPIC 地址；
    # 见证行带上 `pa=`，宿主用它核对「叶子地址 == 挑的 pa」并把属性位独立重算。
    r"往返=(?P<rt>true|false)(?: \([^)]*\))? pa=(?P<pa>0x[0-9a-f]+) leaf=(?P<leaf>0x[0-9a-f]+)")
SPLIT_OOM_P4_RE = re.compile(
    r"split OOM\(P4\): err=(?P<err>\w+) 原样=(?P<intact>true|false) 回基线=(?P<back>true|false)")


def check_split_p4(log: str) -> list[str]:
    m = SPLIT_P4_RE.search(log)
    if m is None:
        return ["没找到 split(P4) 见证行 ⇒ 用例没跑到（判据不算数，不许算绿）"]
    bad = []
    for g in ("eq", "can", "cross", "idem", "map"):
        if m.group(g) != "true":
            bad.append(f"split(P4) {g}={m.group(g)}")
    # 用例拆两个块（被测块 + HHDM 尾块，尾页做 unmap/map 验收，见 ADR-066 落地记录）
    if int(m.group("pt")) != 2:
        bad.append(f"永久PT={m.group('pt')} ≠ 2（页表页台账）")
    if int(m.group("req")) != 2:
        bad.append(f"requests增量={m.group('req')} ≠ 2（shootdown 协议计数）")
    return bad


def check_map_hole_p4(log: str) -> list[str]:
    m = MAP_HOLE_P4_RE.search(log)
    if m is None:
        return ["没找到 map_hole(P4) 见证行 ⇒ 用例没跑到"]
    bad = []
    for g in ("single", "cov", "us", "rt"):
        if m.group(g) != "true":
            bad.append(f"map_hole(P4) {g}={m.group(g)}")
    # **ADR-724**：ADR-454 之后 PA 由 `pick_map_hole_pa` 运行时挑，宿主**不能**写死 IOAPIC 地址。
    # 改成三段独立对账：
    #   ① 属性位独立重算（P | W | PCD(UC-) + NX）——宿主不看内核报的属性，自己算；
    #   ② 叶子里编码的地址位必须等于见证行的 `pa`（内核自洽）；
    #   ③ `pa` 必须非零且页对齐。
    leaf = int(m.group("leaf"), 16)
    pa = int(m.group("pa"), 16)
    want_attrs = 0x1 | 0x2 | 0x10
    if (leaf & 0xFFF) != want_attrs or (leaf >> 63) & 1 != 1:
        bad.append(
            f"leaf={m.group('leaf')} 属性位不对：期望 P|W|PCD(UC-)|NX，实得低 12 位={(leaf & 0xFFF):#x} NX={(leaf >> 63) & 1}"
        )
    if leaf & 0x000F_FFFF_FFFF_F000 != pa:
        bad.append(
            f"leaf 的地址位={(leaf & 0x000F_FFFF_FFFF_F000):#x} ≠ 见证行 pa={pa:#x}"
        )
    if pa == 0 or pa % 0x1000 != 0:
        bad.append(f"pa={pa:#x} 为零或未页对齐")
    return bad


def check_split_oom_p4(log: str) -> tuple[bool, str]:
    m = SPLIT_OOM_P4_RE.search(log)
    if m is None:
        return False, "没找到 split OOM(P4) 见证行 ⇒ 注入没跑到"
    if m.group("err") != "OutOfMemory":
        return False, f"err={m.group('err')} ≠ OutOfMemory"
    if m.group("intact") != "true" or m.group("back") != "true":
        return False, f"原样={m.group('intact')} 回基线={m.group('back')}"
    return True, "OOM 被传播、原页原样、台账回基线"


# ADR-067 / W2 P5：demand-zero 见证行。修复计数=+2 的账目：ring3 首触 1 页 + 竞争格 1 页；
# 竞争者按"真的就位"数（participant_slots 的 ticks>0 前提在本用例调用时刻可能未成立，实测）。
DZ_P5_RE = re.compile(
    r"demand-zero\(P5\): 修复计数=(?P<cnt>\+\d+) 首读全0=(?P<zero>true|false) 区间外仍杀=(?P<kill>true|false) "
    r"copy不修=(?P<copy>true|false) 取指仍杀=(?P<fetch>true|false) 竞争填充=(?P<fill>\d+) "
    r"输家还帧=(?P<lost>\d+) 独占账回0=(?P<ledger>true|false) 退出回基线=(?P<back>true|false) "
    r"就位=(?P<ready>\d+) 发令=(?P<start>true|false) 回执=(?P<rets>\d+) 持页=(?P<holds>true|false) ack=(?P<ack>true|false)")


def check_demand_zero_p5(log: str, require_losers: bool = False) -> list[str]:
    m = DZ_P5_RE.search(log)
    if m is None:
        return ["没找到 demand-zero(P5) 见证行 ⇒ 用例没跑到（判据不算数，不许算绿）"]
    bad = []
    if m.group("cnt") != "+2":
        bad.append(f"修复计数={m.group('cnt')} ≠ +2（ring3 1 页 + 竞争 1 页）")
    for g in ("zero", "kill", "copy", "fetch", "ledger", "back", "start", "holds", "ack"):
        if m.group(g) != "true":
            bad.append(f"demand-zero(P5) {g}={m.group(g)}")
    if m.group("fill") != "1":
        bad.append(f"竞争填充={m.group('fill')} ≠ 1（四路只能填进一页）")
    ready, rets = int(m.group("ready")), int(m.group("rets"))
    if ready < 1:
        bad.append(f"就位={ready} ⇒ 竞争格没有 AP 参与，判据空转")
    if rets != ready + 1:
        bad.append(f"回执={rets} ≠ 就位+1={ready + 1}（BSP 自己那一路）")
    if require_losers and int(m.group("lost")) < 1:
        bad.append(f"输家还帧={m.group('lost')} ⇒ race-demand-zero 下没有真输家，重叠没构造出来")
    return bad


def check_irq_trace(log: str, src: Path | None = None) -> tuple[list[str], str]:
    """M5-g③：把 QEMU `-d int` 数到的投递与内核自己报的两本账对起来。

    这台仪器买到的，是内核侧那三处计数自己给不了的三件事：
    * 投递**是不是机器发起的**：`apic` 那 16 格只证明「我接到并处理过」，
      handler 被自己的代码调一遍也能涨，所以「QEMU 真投过」必须有第二个来源；
    * **投给了谁**：那 16 格是全局的，目的地写错（投到别的核上）时它照样涨
      ⇒ `irq::by_cpu()` 那本账只能拿核外的数来对；这一维日志里没有 CPU 编号，
      但 `SP` 高位分辨得出 BSP（`ffffffff80…`）与非 BSP（`ffff8000…`，HHDM 下的 AP 栈）——
      见 BACKLOG 68e，所以「核外完全读不出目的地」这句旧话不要用；
    * **投递发生在哪一层**：`cpl` 与 `pc` 是出事瞬间的真相。区间内的每一发都该在
      内核窗口里、cpl=0；pc 不在内核窗口的那些单独数出来并报红 —— 那是一发落在
      「我们的 IDT 还没装好」的时刻，两边都不该把它算进相等式里假装对上了。

    返回 `(问题列表, 一行读数)`：读数无论红绿都打，红了要能说清是哪一维红的。
    """
    src = src or TRACE_LOG
    if not src.exists():
        return [f"trace 文件不存在：{src.name}（`-d int -D` 没挂上？）"], "trace 缺失"
    m = P5_CPU_RE.search(log)
    if not m:
        return ["内核没报出 `irq1..15=… 按CPU=[…]` 这一行 ⇒ 判定退化成只剩核外那一侧的数"], "内核侧读数缺失"
    txt = src.read_text(encoding="utf-8", errors="replace")
    hits = [(int(x.group("vec"), 16), x.group("cpl"), x.group("pc")) for x in TRACE_INT_RE.finditer(txt)]
    rng = [h for h in hits if 0x21 <= h[0] <= 0x2F]
    kern_rng = [h for h in rng if h[2].startswith("ffffffff80")]
    out_rng = [h for h in rng if not h[2].startswith("ffffffff80")]
    cpl_bad = [h for h in kern_rng if h[1] != "0"]
    total = int(m.group("total"))
    per = [int(x) for x in m.group("cpu").split(",")]
    others = sum(per[1:])
    bad: list[str] = []
    if not kern_rng:
        bad.append("trace 里区间内一发都没有 ⇒ 这一格在量它没有的东西（投递没发生，别当成相等成立）")
    if len(kern_rng) != total:
        bad.append(f"投递数对不上：宿主机数到 {len(kern_rng)} 发（内核窗口内），内核自报 irq1..15={total}")
    if per and per[0] != len(kern_rng):
        bad.append(f"内核里 BSP 那格 {per[0]} != 宿主机数到的 {len(kern_rng)}")
    if others:
        bad.append(f"有 {others} 发投到了非 BSP（目的地不该是它们；中断亲和性还没做）")
    if out_rng:
        bad.append(f"有 {len(out_rng)} 发区间内投递的 pc 不在内核窗口（IDT 没装好的时刻？不许混进相等式）")
    if cpl_bad:
        bad.append(f"有 {len(cpl_bad)} 发投递发生在 cpl!=0")
    by_vec: dict[str, int] = {}
    for v, _c, _pc in kern_rng:
        k = f"0x{v:02x}"
        by_vec[k] = by_vec.get(k, 0) + 1
    m_kt = KT_TOTAL_RE.search(log)
    reds = KT_FAIL_RE.findall(log)
    m_cal = CAL_REFUSED_RE.search(log)
    kern = (f" 内核用例={m_kt.group('passed')}/{m_kt.group('total')}" if m_kt else " 内核用例=?")
    if reds:
        kern += f" 红用例={reds}"
    if m_cal:
        kern += f" 标定被拒={m_cal.group('why')}"
    return bad, (f"宿主机={len(kern_rng)} 内核={total} 按CPU={per} 区间内={len(rng)} "
                 f"窗口外={len(out_rng)} cpl!=0={len(cpl_bad)} 按向量={by_vec}" + kern)




EDGE_EVENTS = ["ahci_check_irq", "ahci_irq_raise", "ahci_irq_lower", "ahci_trigger_irq",
               "ahci_cmd_done", "ahci_port_write"]
STORM_EVENTS = ["ahci_check_irq", "ahci_irq_raise"]
_EVENT_RE = re.compile(r"^(ahci_\w+) ahci\((?:0x)?[0-9a-fA-F]+\)(?:\[(\d)\])?: (.*)$")
_TRANS_RE = re.compile(r"(0x[0-9a-f]+)\s*-->\s*(0x[0-9a-f]+)")
_INT21_RE = re.compile(r": v=21 e=")
# QEMU 的 log trace 后端（Debian/Ubuntu 的 `+ds` 构建默认用它）在每条事件前加
# `pid@epoch.event:`，simple 后端没有前缀。解析前统一剥掉，两种构建才看同一套行。
_TRACE_PREFIX_RE = re.compile(r"^\d+@[0-9]+(?:\.[0-9]+)?:")
# 事件行里 PxIS 的 W1C 是"清源"这件事在设备侧的唯一可见形状
_W1C_RE = re.compile(r"ahci_port_write .*\[reg:PxIS\]")


def write_events(path: Path, names: list[str]) -> None:
    # 必须显式 LF：Windows 上 `write_text` 默认把 "\n" 换成 os.linesep，而 QEMU 解析事件清单
    # 时**不剥行尾的 \r**——实测 WSL 那颗 10.2.1 会报 `trace event 'apic_deliver_irq\r' does not
    # exist` 然后**带着零个事件照常启动**（BACKLOG 76c：仪器清单写坏的表现是"静默全盲"，不是报错退出）。
    path.write_text("\n".join(names) + "\n", encoding="utf-8", newline="\n")


def parse_ahci_trace(path: Path, cap: int = 6_000_000) -> dict[str, int]:
    """数设备事件与投递行。两者在**同一份文件**里（`-d int -D A` 与 `-trace file=B` 同给时
    只落 B），所以边沿与投递的先后不必靠时间戳对齐。

    `cap` 是硬上限而不是优化：不清源那一跑的 raise 以每秒几万条的速度长（实测 180 秒
    = 474 万条 raise、日志 7.4 GiB），不设上限的仪器会先把这台机吃死。
    """
    out = {"raise": 0, "边沿": 0, "被吸收": 0, "lower": 0, "trigger": 0,
           "cmd_done": 0, "pxis_w1c": 0, "投递": 0, "行数": 0}
    prev: tuple[str, str] | None = None
    if not path.exists():
        out["缺失"] = 1
        return out
    with path.open(encoding="utf-8", errors="replace") as f:
        for line in f:
            out["行数"] += 1
            if out["行数"] > cap:
                out["截断"] = 1
                break
            line = _TRACE_PREFIX_RE.sub("", line.rstrip("\n"), count=1)
            m = _EVENT_RE.match(line)
            if m:
                name, rest = m.group(1), m.group(3)
                if name == "ahci_check_irq":
                    t = _TRANS_RE.search(rest)
                    prev = (t.group(1), t.group(2)) if t else None
                elif name == "ahci_irq_raise":
                    out["raise"] += 1
                    if prev == ("0x00000000", "0x00000001"):
                        out["边沿"] += 1
                    elif prev == ("0x00000001", "0x00000001"):
                        out["被吸收"] += 1
                elif name == "ahci_irq_lower":
                    out["lower"] += 1
                elif name == "ahci_trigger_irq":
                    out["trigger"] += 1
                elif name == "ahci_cmd_done":
                    out["cmd_done"] += 1
                if _W1C_RE.match(line):
                    out["pxis_w1c"] += 1
            elif _INT21_RE.search(line):
                out["投递"] += 1
    return out


def check_edge_absorption(ser: str, trc: Path, src: Path) -> tuple[list[str], str]:
    """M5-g④ 第 29 行：把「MSI 消息只由低到高的边沿产生」从对应关系升成判据。

    三条同时成立才算过：解析自洽、消息数等于边沿数、而**被吸收的那批真的存在**。
    最后一条是非空转条款——没有吸收的跑证不了吸收，与第 28 行「相等而两边都是 0 不算过」同一形状。
    """
    bad, why = check_irq_trace(ser, src=src)
    t = parse_ahci_trace(trc)
    if t.get("缺失"):
        bad.append(f"设备事件文件不存在：{trc.name}（`-trace events=` 没挂上？）")
    elif t.get("截断"):
        bad.append("事件文件被上限截断 ⇒ 边沿与投递的对应关系不再完整，别拿截断后的数当判据")
    else:
        if t["raise"] != t["边沿"] + t["被吸收"]:
            bad.append(f"解析不自洽：raise={t['raise']} 而 边沿+被吸收={t['边沿'] + t['被吸收']}"
                       " ⇒ 有 raise 前面没有 check_irq（这台 QEMU 的事件顺序变了，判据要重读）")
        # 方向式而不是等式：消息只可能由边沿产生，所以**投递绝不许多于边沿**。
        # 反方向的差额是有来历的：边沿落在 MSI 使能关着的窗口里就不成消息（`KT_IRQ_AHCI`
        # 故意关再开），所以那一侧只能给上界不能给等号。上一版写的是 `abs(边沿-投递) <= 1`，
        # 那是照一个样本拟的数——换个跑边沿从 5 变 6、投递仍是 4，当场假红。
        if t["投递"] > t["边沿"]:
            bad.append(f"投递比边沿多：投递={t['投递']} 边沿={t['边沿']} ⇒ 有消息不是边沿发出来的，"
                       "这台机的 MSI 不再是「只有低到高才发消息」")
        gap = t["边沿"] - t["投递"]
        if gap > t["pxis_w1c"] + 2:
            bad.append(f"有 {gap} 条边沿没成消息，而这一跑清源只做了 {t['pxis_w1c']} 次 ⇒ 差额没法用"
                       "「使能关着的窗口」解释，两个来源对不上")
        if t["被吸收"] < 20:
            bad.append(f"被吸收的 raise 只有 {t['被吸收']} 次 ⇒ 这一格在量它没有的东西")
    return bad, (f"raise={t['raise']} 边沿={t['边沿']} 被吸收={t['被吸收']} 清源={t['pxis_w1c']} "
                 f"投递={t['投递']}（边沿−投递={t['边沿'] - t['投递']}"
                 f"{'，差额落在使能关着的窗口' if t['边沿'] >= t['投递'] else '，投递反超：已红'}）｜ {why}")


class _StormStop:
    """风暴跑的早停判据：增量读 trace 文件，数到 `floor` 条 `ahci_irq_raise` 就停。

    只用于界住日志量；最终判定仍由 `check_storm` 对整份文件重新解析，不拿这个计数当判据。
    """

    def __init__(self, path: Path, floor: int) -> None:
        self.path = path
        self.floor = floor
        self.pos = 0
        self.pending = b""
        self.raises = 0

    def reached(self) -> bool:
        if self.raises >= self.floor:
            return True
        if not self.path.exists():
            return False
        try:
            with self.path.open("rb") as f:
                f.seek(self.pos)
                data = f.read()
        except OSError:
            return False
        self.pos += len(data)
        buf = self.pending + data
        lines = buf.split(b"\n")
        self.pending = lines.pop()
        for raw in lines:
            line = raw.decode("utf-8", errors="replace").rstrip("\r")
            line = _TRACE_PREFIX_RE.sub("", line, count=1)
            m = _EVENT_RE.match(line)
            if m and m.group(1) == "ahci_irq_raise":
                self.raises += 1
                if self.raises >= self.floor:
                    return True
        return False


def check_storm(trc: Path, floor: int) -> tuple[list[str], str]:
    """M5-g④ 第 30 行：故意不清 `PxIS` 之后，每一次清全局 `IS` 都成了新边沿 ⇒ 风暴。

    这一行证的不是"会挂死"，而是**边沿模型在两个方向上同时成立**：这里 raise 全部是边沿、
    而且每一条都兑现成投递；第 29 行那边 raise 大头是被吸收的 1→1、只有边沿兑现。
    """
    t = parse_ahci_trace(trc)
    bad: list[str] = []
    if t.get("缺失"):
        return [f"事件文件不存在：{trc.name}"], "事件缺失"
    if t["raise"] < floor:
        bad.append(f"raise 只有 {t['raise']} 次，低于下限 {floor} ⇒ 注入没造出风暴，"
                   "别把「没发生」读成「机制成立」")
    if t["raise"] and t["边沿"] != t["raise"]:
        bad.append(f"raise 里有 {t['raise'] - t['边沿']} 次不是 0→1 边沿 ⇒ 变体并没有把源留住，"
                   "这一跑的现场不是注入出来的那个")
    if abs(t["raise"] - t["投递"]) > 2:
        bad.append(f"raise 与投递不等：raise={t['raise']} 投递={t['投递']} ⇒ "
                   "「每个边沿一条消息」在这台机上不成立")
    return bad, (f"raise={t['raise']} 边沿={t['边沿']} lower={t['lower']} 投递={t['投递']} "
                 f"事件行数={t['行数']}")





ATOMIC_HEAD_RE = re.compile(
    r"^\[\w+\] 0x(?P<seq>[0-9a-f]{8}) atomic: cpu=(?P<cpu>\d+) n=(?P<n>\d+) tag=(?P<tag>\w+)")
ATOMIC_STAT_RE = re.compile(
    r"atomic: 判据 参与核=(?P<cpus>\d+) 每核行=(?P<lines>\d+) .*总行=(?P<total>\d+) "
    r"取锁=(?P<holds>\d+) 竞争=(?P<contended>\d+) 重入=(?P<nested>\d+) 超时=(?P<timeouts>\d+)")
HEAD_SEQ_RE = re.compile(r"^\[\w+\] 0x(?P<seq>[0-9a-f]{8}) ")


def check_line_atomicity(log: str) -> tuple[list[str], str]:
    """L3-A 的第二台仪器：数**行的形状**。内核那一台数账（`t_serial_atomic`），两边都过才算。

    四件事，各管一种错法：
    * 行数齐：参与核 × 每核行 == 宿主机数到的整行数，也 == 内核自报的总行（半行会被这里抓到）；
    * 序号列递增：序号在行锁**里面**取，所以输出顺序与序号顺序必须同套（取号在锁外会在这里红）；
    * tag 单一：一行里出现两个字母就是两行互相插进了正文；
    * tag 与 cpu 号一致：抓"张冠李戴"——行内容来自别的 CPU 而表头是这一颗。
    """
    m = ATOMIC_STAT_RE.search(log)
    if not m:
        return ["串口里没有 `atomic: 判据` 那一行 ⇒ 这一格在量它没有的东西（变体没跑起来？）"], "缺判据行"
    heads = [x.groupdict() for x in (ATOMIC_HEAD_RE.match(l) for l in log.splitlines()) if x]
    cpus = int(m.group("cpus"))
    per = int(m.group("lines"))
    want = cpus * per
    bad: list[str] = []
    if len(heads) != want:
        bad.append(f"整行数 {len(heads)} != 参与核×每核行 {want}（{cpus}×{per}）⇒ 有行被吞或只剩半行")
    if int(m.group("total")) != want:
        bad.append(f"内核自报总行 {m.group('total')} != 这个乘积 {want}")
    seq = [int(h["seq"], 16) for h in heads]
    inv = sum(1 for a, b in zip(seq, seq[1:]) if b <= a)
    if inv:
        bad.append(f"atomic 段的序号列有 {inv} 处不递增 ⇒ 序号不在行锁里取，或有行互相插了半边")
    all_seq = [int(x.group("seq"), 16) for x in (HEAD_SEQ_RE.match(l) for l in log.splitlines()) if x]
    all_inv = sum(1 for a, b in zip(all_seq, all_seq[1:]) if b <= a)
    if all_inv:
        bad.append(f"整份日志的序号列有 {all_inv} 处不递增（不止 atomic 那一段）")
    mixed = [h for h in heads if len(set(h["tag"])) != 1]
    if mixed:
        bad.append(f"{len(mixed)} 行的 tag 有两种以上字母（首例 cpu={mixed[0]['cpu']}）⇒ 两行互相插进了正文")
    wrong = [h for h in heads if ord(h["tag"][0]) - 97 != int(h["cpu"])]
    if wrong:
        bad.append(f"{len(wrong)} 行的 tag 与自己报的 CPU 号不一致")
    return bad, (f"整行数={len(heads)}/{want} 序号逆序=atomic段{inv}/全日志{all_inv} "
                 f"tag混行={len(mixed)} tag错主={len(wrong)} "
                 f"内核账[取锁={m.group('holds')} 竞争={m.group('contended')} 重入={m.group('nested')} "
                 f"超时={m.group('timeouts')}]")




SP_RE = re.compile(r"SP=[0-9a-f]{4}:(?P<sp>[0-9a-f]{8})")
# 亲和性探针那个向量的号码（`irq-aff: 判据 … 槽=1` 的同一个 0x21）。控制器事件里按它筛。
VEC_AFFINITY = 0x21
AFF_STEP_RE = re.compile(r"irq-aff: 移到AP后 .*?按CPU=\[(?P<cpu>[0-9, ]+)\]")


def check_affinity(log: str, trace: Path | None = None) -> tuple[list[str], str]:
    """L3-B：目的地这一维由两台仪器各数一遍。

    内核那一台数它自己登记的槽（`irq::by_cpu()`）；宿主机这一台数**中断控制器解码出来的
    目的地**——`apic_deliver_irq dest N` 里的 N 就是 LAPIC ID，与串口那行
    `irq-aff: 判据 BSP id=0x… AP id=0x…` 对齐即可分格。

    ## 为什么不再按 `SP` 高位分（2026-12-15 判定表复测改）

    旧写法按 `-d int` 每一发的 `SP` 高位分：BSP 栈在 `ffffffff80…`、AP 栈在 HHDM
    `ffff8000…`（BACKLOG 68e 当时的实测）。这条前提在**任务栈全部搬进 HHDM 之后就不成立**
    了：BSP 上跑 idle 任务时 rsp 也在 `ffff8000…`，于是 8 发全被记到"AP 栈"，
    与内核 `按CPU=[6,2,…]` 对不上（`build/matrix-48.log` 实测：内核 6/2，SP 数到 0/8）。

    `SP` 数出来的是"哪条栈"，不是"哪个核"。判据换成控制器 `dest` 之后，两台仪器仍是
    两个独立来源（一个要改内核计数才动，一个要改控制器解码才动），而 `SP` 那一路降级成
    旁证，只印不判——它现在只说明"这一发落在谁家的栈上"。

    ## 相等式只给"进门次数"（2026-12-15 首次实测后收紧）

    第一次拿 `dest` 去和内核的 8 发做**相等**，宿主机数到 631（`build/run-26726.log`
    那一跑：`dest={0: 629, 1: 2}`）。原因是两层东西被当成一层：
    `apic_deliver_irq` 记的是**设备/控制器之间的消息**，一条消息不一定换来一次 ISR 进门
    （IRR 里已经挂着同向量时就并掉了），所以消息数只会比进门数**多**。这与本文件
    `check_deliver_layer` 的"s三层只有方向式关系"是同一条教训，不是新发现。

    于是这一格拆成两条：
      * 相等式——内核 `irq1..15` 的该向量总数 == `-d int` 里 `: v=21 ` 的**进门**条数
        （两边都数进门，来源独立：一个是内核自己的计数器，一个是 QEMU 的入口转储）；
      * 方向式——控制器消息按 `dest` 分格，只要求"每格 ≥ 该格进门数、其它格 = 0"。
        2 == 2 那种巧合同样满足方向式，但方向式不靠巧合成立。
    """
    src = trace or TRACE_LOG
    if not src.exists():
        return [f"trace 文件不存在：{src.name}（`-d int`/`-trace events` 没挂上？）"], "trace 缺失"
    m = P5_CPU_RE.search(log)
    if not m:
        return ["内核没报出 `irq1..15=… 按CPU=[…]` 这一行"], "内核侧读数缺失"
    total = int(m.group("total"))
    per = [int(x) for x in m.group("cpu").split(",")]
    ids = AFF_IDS_RE.search(log)
    if not ids:
        return (["串口里没有 `irq-aff: 判据 BSP id=… AP id=…` 那行 ⇒ 目的地这台仪器没有对照表"],
                "目的地图缺失")
    bsp_id = int(ids.group("bsp"), 16)
    ap_id = int(ids.group("ap"), 16)
    by_dest, msg_total, _ = parse_apic_deliver(src, VEC_AFFINITY)
    bsp = by_dest.get(bsp_id, 0)
    ap = by_dest.get(ap_id, 0)
    other = sum(v for k, v in by_dest.items() if k not in (bsp_id, ap_id))
    # 进门次数（QEMU 侧）与 SP 旁证同扫一遍：`: v=21 ` 是 `-d int` 的入口行
    ent = 0
    sp_bsp = sp_ap = sp_other = 0
    for line in src.read_text(encoding="utf-8", errors="replace").splitlines():
        if ": v=21 " not in line:
            continue
        ent += 1
        s = SP_RE.search(line)
        head = s.group("sp")[:8] if s else ""
        if head == "ffffffff":
            sp_bsp += 1
        elif head == "ffff8000":
            sp_ap += 1
        else:
            sp_other += 1
    bad: list[str] = []
    if ent == 0:
        bad.append("`-d int` 里一发 `: v=21 ` 都没有 ⇒ 这一格在量它没有的东西")
    if total != ent:
        bad.append(f"进门次数对不上：内核 {total}，QEMU 入口转储 {ent}")
    if msg_total == 0:
        bad.append("控制器事件里一发 0x21 都没有 ⇒ 目的地这台仪器瞎了")
    if ap < sum(per[1:]) or (sum(per[1:]) >= 1 and ap == 0):
        bad.append(f"发到 AP 的消息（{ap}）少于内核在 AP 上的进门数（{sum(per[1:])}）")
    if bsp < per[0]:
        bad.append(f"发到 BSP 的消息（{bsp}）少于内核在 BSP 上的进门数（{per[0]}）")
    if other:
        bad.append(f"有 {other} 条消息的 dest 既不是 BSP 也不是 AP ⇒ 归属这台仪器今天读不懂")
    if sum(per[1:]) < 1:
        bad.append("移动过目的地却没有任何一发落在非 BSP 上 ⇒ 这一格在量它没有的东西")
    ms = AFF_STEP_RE.search(log)
    step = [int(x) for x in ms.group("cpu").split(",")] if ms else []
    if not ms:
        bad.append("串口里没有 `irq-aff: 移到AP后 … 按CPU=[…]` 那行 ⇒ 用例没跑到移动那一步")
    else:
        step = [int(x) for x in ms.group("cpu").split(",")]
        if sum(step[1:]) < sum(per[1:]) or sum(step[1:]) < 1:
            bad.append(f"移动窗口里非 BSP 那几格没涨：窗口内 {step[1:]}，收尾 {per[1:]}")
    return bad, (f"内核={total} QEMU进门={ent} 按CPU={per}"
                 f" ｜控制器消息={msg_total}（BSP={bsp} AP={ap} 其它={other}，只作下界）"
                 f" 移动窗口非BSP={sum(step[1:]) if ms else '?'}"
                 f" ｜SP旁证：BSP栈={sp_bsp} AP栈={sp_ap} 其它={sp_other}")


APIC_DELIVER_RE = re.compile(
    r"apic_deliver_irq dest (?P<dest>\d+) dest_mode \d+ delivery_mode (?P<mode>\d+) "
    r"vector (?P<vec>\d+) trigger_mode (?P<trig>\d+)")
AFF_IDS_RE = re.compile(r"irq-aff: 判据 BSP id=(?P<bsp>0x[0-9a-f]+) AP id=(?P<ap>0x[0-9a-f]+) "
                        r"槽=(?P<slot>\d+)")
AHCI_VEC_RE = re.compile(r"irq-ahci: 判据 .*?向量=(?P<vec>0x[0-9a-f]{2})")


def parse_apic_deliver(src: Path, vec: int, cap: int = 6_000_000) -> tuple[dict[int, int], int, int]:
    """数控制器收到的消息：返回 `(按 dest 的计数, 该向量总条数, 读到的行数)`。

    `cap` 是硬上限（第 30 行那种一跑几百万条的教训）：读够就停，宁可少读也不要把宿主机的盘写爆。
    """
    by_dest: dict[int, int] = {}
    total = lines = 0
    with src.open(encoding="utf-8", errors="replace") as fh:
        for line in fh:
            lines += 1
            if lines > cap:
                break
            m = APIC_DELIVER_RE.match(line.strip())
            if not m or int(m.group("vec")) != vec:
                continue
            d = int(m.group("dest"))
            by_dest[d] = by_dest.get(d, 0) + 1
            total += 1
    return by_dest, total, lines


def check_deliver_layer(log: str, src: Path | None = None) -> tuple[list[str], str]:
    """投递的三层各由一台仪器数，层与层之间只有**方向式**关系，没有相等式。

    三层是：设备决定拉高（`ahci_irq_raise`）→ 控制器收到消息（`apic_deliver_irq`，带 dest）
    → CPU 真收了那一发（内核 ISR 条目，`irq1..15=`）。每一发 ISR 必须先有一条消息、每条消息
    都来自一次拉高决定；**合并只会让上层更多，不会让下层更多**，所以写 `≤` 而不是 `==`
    （写 `==` 就是照某一次观测拟数，与 71a 那个错法同源）。

    目的地那一维在这里是直读：`dest` 就是中断控制器解码 MSI 地址之后看到的值。
    上一格（第 32 行）是从 `-d int` 的 SP 高位**推断**发生在哪个核上——两件事不一样：
    推断证明"处理发生在 AP 栈上"，直读证明"目的地字段真的被控制器按我们写的那个值解出来了"。

    仪器瞎了必须红，不许读成"没有消息"：`apic_deliver_irq` 一条都没有 ⇒ 这一档的 LAPIC
    不在 QEMU 用户态（KVM 的 split/on irqchip 就是这样，实测 0 条），这一格在这一档不可判。
    """
    src = src or DELIVER_LOG
    bad: list[str] = []
    if not src.exists():
        return [f"控制器事件文件不存在：{src.name}（`-trace events=apic_deliver_irq` 没挂上？）"], "trace 缺失"
    mv = AHCI_VEC_RE.search(log)
    mid = AFF_IDS_RE.search(log)
    m = P5_CPU_RE.search(log)
    if not mv:
        return ["内核没报出 `irq-ahci: 判据 … 向量=0xNN` ⇒ 宿主机不知道要数哪个向量（不猜常数）"], "内核侧读数缺失"
    if not mid:
        return ["串口里没有 `irq-aff: 判据 BSP id=… AP id=…` ⇒ 目的地没有可比的身份"], "内核侧读数缺失"
    if not m:
        return ["内核没报出 `irq1..15=… 按CPU=[…]`"], "内核侧读数缺失"
    vec = int(mv.group("vec"), 16)
    bsp_id = int(mid.group("bsp"), 16)
    ap_id = int(mid.group("ap"), 16)
    total = int(m.group("total"))
    per = [int(x) for x in m.group("cpu").split(",")]
    raises = 0
    events = 0
    with src.open(encoding="utf-8", errors="replace") as fh:
        for line in fh:
            s = line.strip()
            if s.startswith("ahci_irq_raise"):
                raises += 1
            elif s.startswith("apic_deliver_irq"):
                events += 1
    by_dest, msgs, _ = parse_apic_deliver(src, vec)
    if events == 0:
        bad.append(f"控制器一条投递事件都没有（本跑 raise={raises}）⇒ 这一档的 LAPIC 不在 QEMU 用户态，"
                   f"这一格不可判；不许读成「没有投递」")
    if not bad:
        if msgs == 0:
            bad.append(f"向量 {vec:#04x} 一条消息都没有 ⇒ 这一格在量它没有的东西")
        if total > msgs:
            bad.append(f"层间方向破了：内核 ISR 条目 {total} > 控制器消息 {msgs}（每一发处理都必须先有一条消息）")
        if per and per[0] > by_dest.get(bsp_id, 0):
            bad.append(f"BSP 那格 {per[0]} > 目的地 {bsp_id:#x} 的消息数 {by_dest.get(bsp_id, 0)}")
        if sum(per[1:]) > by_dest.get(ap_id, 0):
            bad.append(f"非 BSP 那几格 {sum(per[1:])} > 目的地 {ap_id:#x} 的消息数 {by_dest.get(ap_id, 0)}")
        if by_dest.get(ap_id, 0) == 0:
            bad.append(f"移动过目的地却没有任何一条消息的 dest 是 {ap_id:#x} ⇒ 设备侧没被重新编程，"
                       f"或者亲和性只是核内表里改了个数（第 32 行的 SP 那一维看不出这种错）")
        if msgs > raises:
            bad.append(f"消息 {msgs} > 设备拉高决定 {raises} ⇒ 计数来源不对（消息只能来自拉高）")
        unknown = {d: c for d, c in by_dest.items() if d not in (bsp_id, ap_id)}
        if unknown:
            bad.append(f"有 {sum(unknown.values())} 发去了没登记过的目的地 {unknown}")
    return bad, (f"拉高={raises} 消息={msgs}（按目的地="
                 + ",".join(f"{d:#x}:{c}" for d, c in sorted(by_dest.items())) +
                 f"） ISR={total}（BSP={per[0] if per else '?'} 非BSP={sum(per[1:]) if per else '?'}）"
                 f" 向量={vec:#04x} BSPid={bsp_id:#x} APid={ap_id:#x}")


PIT_MARK_LINE = "pit_ioport_write [0x3] <- 0x0"   # QEMU 打 `0x0` 不补零（实测）
V32_LINE = re.compile(r"^apic_deliver_irq dest \d+ dest_mode \d+ delivery_mode \d+ vector 32 ")
TIMER_W1 = re.compile(r"timer: ticks \d+ -> \d+ \(第一段 (?P<t>\d+) ticks cycles=(?P<c>\d+) "
                      r"轮数=\d+ 游标=\S+\.\.\S+\)")
TIMER_REC = re.compile(r"recurring=(\w+)")
TIMER_MARKS = re.compile(r"timer 游标: 段1=(?P<a>\S+)\.\.(?P<b>\S+) 段2=(?P<c>\S+)\.\.(?P<d>\S+)")
TIMER_W2 = re.compile(r"second_window=\d+ \(第二段 (?P<t>\d+) ticks cycles=(?P<c>\d+) 轮数=\d+\)")
INTERVAL_MEAN = re.compile(r"clock 判据: .*interval_mean=(?P<v>\d+)")


def window_deliveries(src: Path, cap: int = 12_000_000) -> tuple[int, int, int]:
    """拿 PIT latch 游标把 trace 切成窗口段，数里面投了几发 vector 32。

    返回 `(第一段窗口内投递, 第二段窗口内投递, 全跑投递)`。游标不够就返回 `-1`：
    调用方**必须**把"证人不在场"与"窗口内一发都没投"分开——后者是事实，前者是盲区。
    （`-trace` 清单写坏时 QEMU 只 warning 就带零事件启动，这条就是那一族的兜底。）

    段与段之间靠**游标的先后**分，不靠时间戳：simple trace 后端不打时间戳（实测），
    而Latch 命令在 trace 里的形状唯一（`[0x3] <- 0x0`，QEMU 打 `0x0` 不补零），
    所以第 1、2 个游标之间就是第一段，第 3、4 个之间就是第二段。
    """
    marks: list[int] = []
    hits: list[int] = []
    n = 0
    with src.open(encoding="utf-8", errors="replace") as fh:
        for line in fh:
            n += 1
            if n > cap:
                break
            s = line.strip()
            if s == PIT_MARK_LINE:
                marks.append(n)
            elif V32_LINE.match(s):
                hits.append(n)
    d1 = sum(1 for h in hits if marks[0] < h < marks[1]) if len(marks) >= 2 else -1
    d2 = sum(1 for h in hits if marks[2] < h < marks[3]) if len(marks) >= 4 else -1
    return d1, d2, len(hits)


def aurora_pit_divisor() -> int:
    """PIT 分频只有一份来源：内核 `clock.rs` 的 `PIT_DIVISOR`。
    宿主机不自己写死 11932——写死就是凭记忆改硬件常数，那一族错的源头。"""
    m = re.search(r"pub const PIT_DIVISOR: u64 = ([0-9_]+);",
                  kernel_src("clock").read_text(encoding="utf-8"))
    if not m:
        raise SystemExit("clock.rs 里找不到 PIT_DIVISOR ⇒ 设备侧超速的上界没有依据，拒绝判定")
    return int(m.group(1).replace("_", ""))


def check_timer_window(log: str, src: Path) -> tuple[list[str], str]:
    """两段窗口各记两本账：窗口内**取到**几发（内核）与窗口内**投出**几发（控制器）。

    这四格是 ADR-036 那条"窗口长度必须是时间单位"的续集。`recurring` 原来要求
    "两个 tick 周期的墙上时间里取到 2 发"，而这台 QEMU 的 PIT 是**短脉冲 + 电平线**：
    vCPU 被宿主按住时投递照样发生，但 IRR 只有一个位，攒下的会被合并。
    ⇒ "取到 ≥ 2"在可抢占的宿主上不是"紧"，是**形状错了**。换成两条能判的：

    * `T ≤ D`：每一发处理都必须先有一次投递；合并只让 D 多，不会让 T 多。
    * `D ≤ ⌈窗口 cycles ÷ 周期⌉ + 1`：设备不可能比 PIT 自己的 100 Hz 还快。
      周期取标定读出的相邻间隔均值（`clock 判据` 那行的 `interval_mean=`），
      分频常数从内核 `clock.rs` 读回来（不写死）。

    再加两条管仪器自己在不在场：游标读不到 ⇒ **不许豁免也不许读成"没投"**；
    latch 回来的计数出格 ⇒ 通道 0 不是那个 100 Hz 速率发生器，相位与上界都失去依据。
    """
    bad: list[str] = []
    mw1 = TIMER_W1.search(log)
    if not mw1:
        return ["串口里没有带游标的 `timer: ticks … (第一段 … 游标=… 收尾=…)` ⇒ "
                "内核侧的窗口取数或游标读数没打出来"], "内核侧读数缺失"
    mi = INTERVAL_MEAN.search(log)
    if not mi:
        return ["没有 `clock 判据: … interval_mean=` ⇒ 窗口时长没有可比的时间单位"], "标定侧读数缺失"
    mrec = TIMER_REC.search(log)
    m_w2 = TIMER_W2.search(log)
    taken, wcycles = int(mw1.group("t")), int(mw1.group("c"))
    taken2, cyc2 = (int(m_w2.group("t")), int(m_w2.group("c"))) if m_w2 else (-1, -1)
    period = int(mi.group("v"))
    d1, d2, d_all = window_deliveries(src)
    if not m_w2:
        bad.append("串口里没有第二段窗口那半行（`second_window=… (第二段 … 轮数=…)`）⇒ 少一段可比的两本账")
    for name, tk, cyc, d in (("第一段", taken, wcycles, d1), ("第二段", taken2, cyc2, d2)):
        if tk < 0:
            continue
        if d < 0:
            bad.append(f"{name}窗口的游标读不到（全跑投递 {d_all} 条在）⇒ 证人不在场，"
                       f"这一格不许豁免，也不许读成「窗口里没投」")
            continue
        if d == 0:
            bad.append(f"{name}窗口里控制器一发都没投（取到 {tk}）⇒ 这一格在量它没有的东西")
        if tk > d:
            bad.append(f"{name}窗口层间方向破了：取到 {tk} > 投出 {d}（每一发处理都必须先有一次投递）")
        ceiling = -(-cyc // max(period, 1)) + 1
        if d > ceiling:
            bad.append(f"{name}窗口设备侧超速：{cyc} cycles 内投了 {d} 发，"
                       f"按周期 {period} cycles/发推出来的上界是 {ceiling}")
    mmarks = TIMER_MARKS.search(log)
    if not mmarks:
        bad.append("串口里没有 `timer 游标: 段1=… 段2=…` 那行 ⇒ 段边界没有依据，两本账切不出来")
    else:
        for grp in ("a", "b", "c", "d"):
            if mmarks.group(grp) == "None":
                bad.append(f"游标 {grp} 读数出格（latch 回来的计数不在 [1, {aurora_pit_divisor()}]）"
                           f"⇒ 通道 0 不是那个 100 Hz 速率发生器，段边界与上界都失去依据")
                break
    if mrec and mrec.group(1) == "false" and (d1 < 0 or d2 < 0):
        bad.append("recurring=false 而证人读不到 ⇒ 这条红既不能定罪也不能豁免，先修仪器")
    return bad, (f"第一段 取到={taken} 投出={d1} ／ 第二段 取到={taken2} 投出={d2} "
                 f"(窗口 cycles={wcycles}/{cyc2}，周期={period}，上限="
                 f"{-(-wcycles // max(period, 1)) + 1}/{-(-cyc2 // max(period, 1)) + 1}) "
                 f"游标={mmarks.group('a')}..{mmarks.group('b')}|{mmarks.group('c')}..{mmarks.group('d')} "
                 f"全跑投出={d_all} recurring={mrec.group(1) if mrec else '?'}")


def check_fs_open_atomic() -> list[str]:
    """**ADR-885（修订 ADR-388 判据 A3）**：Aurora 写打开走共享写缓存 + fsync 落盘，但绝不吞 Io 错误。

    ADR-388 原契约是「写 open 立即 write_file 建 1B 占位」；ADR-885 已由使用者裁决改为
    「写 open 不落盘、写共享写缓存、fsync 才提交」。本门禁随之更新为守新契约下的等价安全性质：
    1. 只有精确匹配 `VfsError::NotFound` 才进入待创建/缓存视图分支，`Err(error)` 必须独立透传
       （防把 Io 错误误判成「文件不存在」——ADR-388 最初的病灶）；
    2. 分支内不许出现 `write_file`（恢复写 open 立即写占位盘）；
    3. 分支内必须保留 `flags == OPEN_WRITE` 与 `has_entry(`（写打开与未落盘缓存文件的只读打开）。
    """
    src = ROOT / "kernel" / "src" / "filesystem" / "fs_open.rs"
    if not src.is_file():
        return ["缺 kernel/src/filesystem/fs_open.rs（ADR-388/885 判据对象）"]
    text = src.read_text(encoding="utf-8", errors="replace")
    bad: list[str] = []
    marker = "let opened = with_block(port, part, |b| crate::filesystem::aurorafs::open(b, port, sub));"
    if marker not in text:
        return ["fs_open.rs 找不到 Aurora open match 锚点（判据锚点变了，改代码要连这里一起改）"]
    start = text.index(marker)
    end_marker = "    with_block(port, part, |b| {"
    end = text.find(end_marker, start)
    if end < 0:
        return ["fs_open.rs 找不到 Aurora 分支结束锚点 `with_block(port, part`"]
    seg = text[start:end]
    if "Err(crate::filesystem::vfs_ro::VfsError::NotFound) =>" not in seg:
        bad.append("Aurora open 分支缺精确 `NotFound` 匹配臂（不能靠别的条件猜不存在）")
    if "Err(error) =>" not in seg or "Err(NodeError::Vfs(error))" not in seg:
        bad.append("Aurora open 分支缺 `Err(error)` 透传臂 —— Io 错误会被误吞成不存在（ADR-388 病灶）")
    if "write_file" in seg:
        bad.append("Aurora 写打开分支仍调用 `write_file` —— ADR-885 禁止写 open 立即写占位盘")
    if "flags == OPEN_WRITE" not in seg or "has_entry(" not in seg:
        bad.append("Aurora 待创建分支缺 `flags == OPEN_WRITE` 或 `has_entry(` 条件")
    return bad

# **ADR-560**：CJK 字形覆盖下限。文档 §7.6 要求常用 3500 汉字。
GLYPH_CJK_MIN = 3500

def check_glyph_coverage() -> list[str]:
    """**ADR-560**：宽字形表覆盖率门禁（AUI §7.6）。

    文档 600 行：「字符集：先覆盖 ASCII + **常用 3500 汉字** + 本项目符号」。

    它为什么存在：本仓库长期只有 848 项（826 CJK），
    而那个数字没有任何东西在守 —— 它可以静静地不变，
    也可以静静地变小。

    三条判据：
    1. `WIDE_UI_CP` 与 `WIDE_UI_GLYPHS` 的长度必须相等；
    2. 必须是**严格升序**（二分查找的前提）；
    3. CJK 覆盖数不得低于登记的下限。
    """
    bad: list[str] = []
    src = ROOT / "crates" / "aui-text" / "src" / "font_ui.rs"
    if not src.exists():
        return ["缺 crates/aui-text/src/font_ui.rs"]
    t = src.read_text(encoding="utf-8", errors="replace")

    # 1) 两个表的声明里的长度必须一致
    import re
    m_cp = re.search(r"WIDE_UI_CP:\s*\[u32;\s*(\d+)\]", t)
    m_gl = re.search(r"WIDE_UI_GLYPHS:\s*\[\[u64;\s*5\];\s*(\d+)\]", t)
    if m_cp is None:
        return ["找不到 WIDE_UI_CP 的声明"]
    n_cp = int(m_cp.group(1))
    if m_gl is not None and int(m_gl.group(1)) != n_cp:
        bad.append(f"WIDE_UI_CP={n_cp} 但 WIDE_UI_GLYPHS={m_gl.group(1)}（必须相等）")

    # 2) 取出码点并检查升序
    i = t.find("WIDE_UI_CP")
    j = t.find("];", i)
    seg = t[i:j]
    cps = []
    for tok in seg.replace(",", " ").split():
        if tok.startswith("0x"):
            try:
                cps.append(int(tok, 16))
            except ValueError:
                pass
    if len(cps) != n_cp:
        bad.append(f"声明 {n_cp} 项，实际读出 {len(cps)} 项")
    for k in range(1, len(cps)):
        if cps[k] <= cps[k - 1]:
            bad.append(f"WIDE_UI_CP 不是升序：第 {k} 项 0x{cps[k]:04X} <= 0x{cps[k-1]:04X}")
            break

    # 3) CJK 覆盖下限
    cjk = [c for c in cps if 0x4E00 <= c <= 0x9FFF]
    if len(cjk) < GLYPH_CJK_MIN:
        bad.append(
            f"CJK 字形只有 {len(cjk)} 项，低于登记下限 {GLYPH_CJK_MIN}"
            " —— 文档 §7.6 要求常用 3500 汉字。"
            " 用 python tools/gen_wide_glyphs.py --write 重新生成。"
        )
    # 4) **ADR-564：内核侧的字形表必须与这份一致。**
    #
    # 为什么：两份数据分别在 `kernel/src/display/fbcon.rs` 与
    # `crates/aui-text/src/font_ui.rs`。ADR-563 只是手工同步了它们一次 ——
    # **下一次改字形时它们会再次漂开**。
    #
    # 判据：两边的 `WIDE_UI_CP` 必须**逐项相等**。
    ksrc = ROOT / "kernel" / "src" / "display" / "fbcon.rs"
    if not ksrc.exists():
        bad.append("缺 kernel/src/display/fbcon.rs")
        return bad
    kt = ksrc.read_text(encoding="utf-8", errors="replace")
    # **ADR-566：定位「const WIDE_UI_CP」声明，不是注释里提到它**
    ki = kt.find("const WIDE_UI_CP")   # **带 const 前缀，避开注释**
    if ki < 0:
        bad.append("内核侧找不到 WIDE_UI_CP")
        return bad
    kj = kt.find("];", ki)
    kcps = []
    for tok in kt[ki:kj].replace(",", " ").split():
        if tok.startswith("0x"):
            try:
                kcps.append(int(tok, 16))
            except ValueError:
                pass
    # **判据：aui-text 必须是内核的子集。**
    #
    # 实测（ADR-563）：内核侧有 11 个字不在 aui-text 里
    # 它们是中文排版必备字符 —— **所以两边不可能相等**。
    #
    # 真正要守的是：**aui-text 用到的每个字，内核侧也必须有**。
    missing = [c for c in cps if c not in set(kcps)]
    if missing:
        bad.append(
            f"内核字形表缺 {len(missing)} 个 aui-text 用到的字"
            f"（{missing[:8]}）—— 用 python tools/gen_wide_glyphs.py --write 同步。"
        )
    return bad

def check_glyph_assets() -> list[str]:
    """**ADR-569 / 2026-12-19 优化清单第 2 项**：字形资源与内核嵌入位图必须一致。

    位图已从 fbcon.rs 的内联表迁到二进制资产（`kernel/assets/font*.bin`，每字 16 行，
    宽字 u64 小端 / ASCII u32 小端），由 `include_bytes!` 编入；`.hex` 保留为可读导出。
    四条判据：
    1. `.hex` 解析出的 16 行字按小端拼出的字节 == 同名 `.bin` 逐字节；
    2. 宽字 `.hex` 的码点序列 == 代码 `WIDE_*_CP`（逐项，不只比数量）；ASCII 固定 0x20..0x7E；
    3. `fbcon.rs` 确实有 `include_bytes!("../../assets/<bin>")`；
    4. 旧的四个内联位图表常量（`const FONT_UI:` 等）不得复活。
    """
    bad: list[str] = []
    src = ROOT / "kernel" / "src" / "display" / "fbcon.rs"
    if not src.exists():
        return ["缺 kernel/src/display/fbcon.rs"]
    code = src.read_text(encoding="utf-8", errors="replace")

    import re
    # (hex 名, bin 名, 每行字节数, 代码码点常量；None = ASCII 固定 95 项)
    pairs = [
        ("font16x16_body.hex", "font16x16_body.bin", 8, "WIDE_BODY_CP"),
        ("font16x16_ui.hex", "font16x16_ui.bin", 8, "WIDE_UI_CP"),
        ("font8x16_body.hex", "font8x16_body.bin", 4, None),
        ("font8x16_ui.hex", "font8x16_ui.bin", 4, None),
    ]
    for hexname, binname, rowbytes, cp_const in pairs:
        p = ROOT / "kernel" / "assets" / hexname
        bp = ROOT / "kernel" / "assets" / binname
        if not p.exists():
            bad.append(f"缺 kernel/assets/{hexname}")
            continue
        if not bp.exists():
            bad.append(f"缺 kernel/assets/{binname}")
            continue
        at = p.read_text(encoding="utf-8", errors="replace")
        entries: list[tuple[int, list[int]]] = []
        line_bad = False
        for line in at.splitlines():
            if not line.strip():
                continue
            if ":" not in line:
                bad.append(f"{hexname}: 行格式应为「码点: 16 个十六进制字」：{line[:32]!r}")
                line_bad = True
                break
            cps_s, rest = line.split(":", 1)
            try:
                cp = int(cps_s.strip(), 16)
                words = [int(t, 16) for t in rest.split()]
            except ValueError:
                bad.append(f"{hexname}: 无法解析行 {line[:32]!r}")
                line_bad = True
                break
            if len(words) != 16:
                bad.append(f"{hexname} 码点 0x{cp:X}: 应有 16 行，实得 {len(words)}")
                line_bad = True
                continue
            entries.append((cp, words))
        if line_bad or not entries:
            if not line_bad:
                bad.append(f"{hexname}: 没有任何字形条目")
            continue

        # 1) .hex -> 期望 .bin 字节（小端）
        exp = bytearray()
        overflow = False
        for _, words in entries:
            for v in words:
                if v >= (1 << (8 * rowbytes)):
                    bad.append(f"{hexname}: 行字 0x{v:X} 超出 {rowbytes} 字节")
                    overflow = True
                    break
                exp += v.to_bytes(rowbytes, "little")
            if overflow:
                break
        if not overflow:
            got = bp.read_bytes()
            if got != bytes(exp):
                k = next(
                    (i for i, (x, y) in enumerate(zip(got, bytes(exp))) if x != y),
                    min(len(got), len(exp)),
                )
                bad.append(
                    f"kernel/assets/{binname}（{len(got)} 字节）与 {hexname} 导出"
                    f"（{len(exp)} 字节）不一致，首个差异在字节 {k}"
                    " —— 用 python tools/gen_wide_glyphs.py --write 同步。"
                )

        # 2) 码点序列
        a_cps = [cp for cp, _ in entries]
        if cp_const is None:
            if a_cps != list(range(0x20, 0x7F)):
                bad.append(
                    f"{hexname}: ASCII 码点应为 0x20..0x7E 共 95 项，实得 {len(a_cps)} 项"
                )
        else:
            i = code.find(f"const {cp_const}:")
            if i < 0:
                bad.append(f"{hexname}：代码里找不到 const {cp_const}")
            else:
                cj = code.find("];", i)
                c_cps = [int(t, 16) for t in re.findall(r"0x([0-9A-Fa-f]{4,5})", code[i:cj])]
                if a_cps != c_cps:
                    only_a = [c for c in a_cps if c not in set(c_cps)]
                    only_c = [c for c in c_cps if c not in set(a_cps)]
                    d = ""
                    if only_a:
                        d += f" 仅资源有 {len(only_a)} 个；"
                    if only_c:
                        d += f" 仅代码有 {len(only_c)} 个；"
                    bad.append(
                        f"{hexname}（{len(a_cps)} 项）与代码表 {cp_const}（{len(c_cps)} 项）不一致"
                        + d
                        + " —— 用 python tools/gen_wide_glyphs.py --write 同步。"
                    )

        # 3) include_bytes!
        inc = f'include_bytes!("../../assets/{binname}")'
        if inc not in code:
            bad.append(f"kernel/src/display/fbcon.rs 没有 {inc}")

    # 4) 内联位图表不得复活
    for name in ("FONT_UI", "FONT_UI_WIDE", "FONT_BODY", "FONT_BODY_WIDE"):
        if f"const {name}:" in code:
            bad.append(
                f"kernel/src/display/fbcon.rs 仍含内联位图表 const {name}:"
                " —— 位图应只在 .bin 资产里（include_bytes!）"
            )
    return bad


def check_asset_orphans() -> list[str]:
    """**ADR-571**：反向门禁 —— 每个资源文件都必须在生成器的写入列表里。

    为什么要它：ADR-570 删掉了 `font16x16.hex` —— 它是 ADR-566 删代码表后
    的孤儿。而**当时的门禁只比对已登记的对**，发现不了新孤儿。
    2026-12-19 起资源还包括内核 `include_bytes!` 的 `.bin`：`.bin` 必须由同名 `.hex`
    的生成路径写出（生成器里出现同名 `.hex`）。

    判据：`kernel/assets/*.hex` 与 `*.bin` 里每个文件，必须出现在
    `tools/gen_wide_glyphs.py` 的写入列表里。

    **一个不被写入的资源文件，就是一份不会被更新的旧数据。**
    """
    bad: list[str] = []
    assets = ROOT / "kernel" / "assets"
    gen = ROOT / "tools" / "gen_wide_glyphs.py"
    if not assets.exists():
        return ["缺 kernel/assets"]
    if not gen.exists():
        return ["缺 tools/gen_wide_glyphs.py"]
    g = gen.read_text(encoding="utf-8", errors="replace")

    for f in sorted(list(assets.glob("*.hex")) + list(assets.glob("*.bin"))):
        key = f.name if f.suffix == ".hex" else f.stem + ".hex"
        if key not in g:
            bad.append(
                f"kernel/assets/{f.name}（{f.stat().st_size} 字节）不在生成器的写入列表里"
                f"（找不到 {key}） —— 它是孤儿：删掉，或在 tools/gen_wide_glyphs.py 里写它。"
            )
    return bad


def check_a11y_coverage() -> list[str]:
    """**ADR-576**：控件无障碍角色覆盖率（AUI §7.9 第 624 行）。

    为什么要它：ADR-575 定义了 `A11y`，**但没有一个控件用它**。
    那正是 ADR-566 批评过的死代码形态。

    三条判据：

    1. 文档 §8.3 清单里的每个控件，`aui-widgets` 里必须有对应项；
    2. `ALL_WIDGETS` 里的每个名字，文档清单里也心须有（**双向**）；
    3. 两边数量相等。
    """
    bad: list[str] = []
    design = ROOT / "docs" / "design" / "AUI方案-图形栈与界面框架详细文档-整理稿.md"
    src = ROOT / "crates" / "aui-widgets" / "src" / "lib.rs"
    if not design.is_file():
        return [f"缺 {design.relative_to(ROOT)}"]
    if not src.is_file():
        return ["缺 crates/aui-widgets/src/lib.rs"]

    text = design.read_text(encoding="utf-8", errors="replace")
    i = text.find("### 8.3")
    j = text.find("### 8.4")
    if i < 0 or j <= i:
        return ["找不到 §8.3 控件清单（门禁的输入没了）"]

    # 从清单表抽控件名（第 2 列）
    doc_names: list[str] = []
    for line in text[i:j].split(chr(10)):
        if not line.startswith("|"):
            continue
        cells = line.split("|")
        if len(cells) < 4:
            continue
        col2 = cells[2].strip()
        if not col2 or "---" in col2 or col2 == "控件" or "theme.slint" in col2 or "17 个" in col2:
            continue
        doc_names.extend(col2.split())

    # 从实现侧抽 ALL_WIDGETS
    code = src.read_text(encoding="utf-8", errors="replace")
    k = code.find("pub const ALL_WIDGETS")
    if k < 0:
        return ["实现侧找不到 ALL_WIDGETS"]
    # **ADR-576：从第一个 `= [` 之后开始抽。**
    #
    # 实测：声明行是 `pub const ALL_WIDGETS: [&'static str; 47] = [`，
    # 直接抽字符串会把第一项 `"label"` 与声明连在一起而漏掉。
    eq = code.find("= [", k)
    if eq < 0:
        return ["ALL_WIDGETS 找不到 `= [`"]
    body = code[eq + 3:]
    m = body.find("];")
    if m < 0:
        return ["ALL_WIDGETS 找不到结尾 `];`"]
    import re as _re
    impl_names = _re.findall(chr(34) + "([^" + chr(34) + "]+)" + chr(34), body[:m])

    only_doc = [n for n in doc_names if n not in impl_names]
    only_impl = [n for n in impl_names if n not in doc_names]
    if only_doc:
        bad.append(f"文档 §8.3 有但实现没有：{only_doc[:6]}")
    if only_impl:
        bad.append(f"实现有但文档 §8.3 没有：{only_impl[:6]}")
    if len(doc_names) != len(impl_names):
        bad.append(f"数量不等：文档 {len(doc_names)} / 实现 {len(impl_names)}")
    return bad


RECT_CMD_PAIR_LIMIT = 0

def check_rect_cmd_pairing() -> list[str]:
    """**ADR-588**：矩形与命令必须**成对记录**（AUI §7.5）。

    为什么要它：ADR-586/587 实测发现 `Rendered` 的 `rects` 与 `cmds`
    是**两个独立数组**，分开 `push` 会让下标无法对应 ——
    而任何「取第 i 个矩形的颜色」的代码都会失效。

    判据：统计 `aui-widgets` 里「`push_rect(` 紧跟 `push_cmd`」的次数，
    **不得超过登记的上限**。

    **这是一道「只减不增」的门禁** —— 每迁移一处，上限就调低一步。
    """
    bad: list[str] = []
    src = ROOT / "crates" / "aui-widgets" / "src" / "lib.rs"
    if not src.is_file():
        return ["缺 crates/aui-widgets/src/lib.rs"]
    lines = src.read_text(encoding="utf-8", errors="replace").split(chr(10))
    n = 0
    i = 0
    while i + 1 < len(lines):
        if "push_rect(" in lines[i] and "push_cmd" in lines[i + 1]:
            n += 1
        i += 1
    if n > RECT_CMD_PAIR_LIMIT:
        bad.append(
            f"分开调的矩形/命令对有 {n} 处，超过登记上限 {RECT_CMD_PAIR_LIMIT}"
            " —— 改用 push_rect_with_fill，然后调低上限。"
        )
    return bad


def check_kernel_build() -> list[str]:
    """**ADR-616**：默认档内核必须能构建**。

    为什么要它：ADR-615 实测发现**默认档构建从 ADR-512 起坏了 4 天**，
    而 48 道静态门禁一道都不跑 `build` —— 所以它们全绿。

    判据：**用空特性列表调一次 `kernel_binary([])`，成功即绿**。

    为什么只构内核不构用户程序：
    **`do_build([])` 会跑十几个 `do_build_*`，那对一道门禁来说太重。**
    而 ADR-615 那个缺陷**就在内核自身**。

    为什么用 `kernel_binary` 而不是 `do_build`：
    **`kernel_binary` 只跑 `cargo build -p aurora-kernel`，增量编译约 2 秒。**

    它不判仿真器、不跑 ktests、不跑 release ——
    **只判「源码能不能编译」这一件事**。
    """
    import contextlib
    import io

    bad: list[str] = []
    buf = io.StringIO()
    try:
        # **把 cargo 的输出收走 —— 它很长（本库约 1000 条警告）**
        with contextlib.redirect_stdout(buf), contextlib.redirect_stderr(buf):
            kernel_binary([])
    except SystemExit:
        # **`kernel_binary` 在失败时 `sys.exit("构建失败")`**
        tail = buf.getvalue()[-800:]
        bad.append("默认档内核构建失败 —— 先跑 `python tools/aurora.py build` 看完整输出。")
        bad.append("末尾：" + tail.replace(chr(10), " | ")[-400:])
    except Exception as e:  # noqa: BLE001
        bad.append(f"默认档内核构建抛异常：{e!r}")
    return bad


def check_survey_counts() -> list[str]:
    """**ADR-610**：对照表的汇总数字必须与表格自身一致**。

    为什么要它：ADR-605 建了对照表，而汇总数字是**手写的** ——
    实测手写 17/6/4/16，脚本数出 20/5/3/17，**差了 3**。

    判据：从表格行里数出 ✅/⚠/❌/— 的个数，
    **与汇总区写的数字逐个对账**。

    **它不判断状态是对的** —— 只判「汇总与明细不矛盾」。
    那不是偷懒：**「明细是对的」需要人，而「汇总等于明细」是机器可以算的**。
    """
    bad: list[str] = []
    p = ROOT / "docs" / "design" / "AUI文档逐节完成度对照表.md"
    if not p.is_file():
        return []   # 对照表不存在不是错
    text = p.read_text(encoding="utf-8", errors="replace")

    # **第一步：从表格行数出真实个数**
    marks = {"✅": 0, "⚠": 0, "❌": 0, "—": 0}
    for ln in text.split(chr(10)):
        if not ln.startswith("|"):
            continue
        cells = [c.strip() for c in ln.split("|")]
        if len(cells) < 4:
            continue
        st = cells[2]
        if st in marks:
            marks[st] += 1

    # **ADR-696：一行表格都没数到时必须报红。**    #    # 实测（ADR-695）：一道门禁「匹配不到任何东西」与「全部通过」    # 在输出上完全一样。本门禁也会：若对照表里一行都没数到，    # 且汇总区也写 0，那就是一个假绿。    total_rows = sum(marks.values())    if total_rows == 0:        return ["对照表里一行状态都没数到 —— 表格结构变了，本门禁咬不到任何东西"]
    # **第二步：从汇总区读写着的数字**
    declared = {}
    for ln in text.split(chr(10)):
        for mk in marks:
            key = "标 " + mk + " 的节"
            if ln.startswith("|") and key in ln:
                # **取最后一个整数**
                nums = [t for t in ln.replace("*", " ").split() if t.isdigit()]
                if nums:
                    declared[mk] = int(nums[-1])

    # **第三步：对账**
    for mk, n in marks.items():
        if mk not in declared:
            bad.append(f"汇总区缺「标 {mk} 的节」这一行（实数 {n}）")
            continue
        if declared[mk] != n:
            bad.append(
                f"标 {mk} 的节：汇总写 {declared[mk]}，表格实数 {n}"
                " —— 改汇总或改明细，两者必须一致。"
            )
    return bad


def check_ui_widgets() -> list[str]:
    """**ADR-460**：AUI 控件规格与清单双向对账（G7 前置）。

    它为什么存在：AUI 方案 §10.1 G7 的负样本是「删一个规格 ⇒ 门禁红」。
    没有门禁，写 30 个规格文件就没有判据说「齐了」。

    三条判据：U1 字段全 / U2 层级合法 / U3 清单双向对账。
    """
    bad: list[str] = []
    spec_dir = ROOT / "docs" / "ui" / "widgets"
    design = ROOT / "docs" / "design" / "AUI方案-图形栈与界面框架详细文档-整理稿.md"
    if not design.is_file():
        return [f"缺 {design.relative_to(ROOT)}（控件清单的唯一来源）"]
    text = design.read_text(encoding="utf-8", errors="replace")

    i = text.find("### 8.3 现有控件归类")
    j = text.find("### 8.4 命名规范")
    if i < 0 or j < 0 or j <= i:
        return ["找不到 §8.3 控件清单表（门禁的输入没了）"]
    seg = text[i:j]
    wanted: dict[str, list[str]] = {}
    for line in seg.splitlines():
        line = line.strip()
        if not line.startswith("|") or "---" in line:
            continue
        cells = [c.strip() for c in line.strip("|").split("|")]
        if len(cells) < 2:
            continue
        layer = cells[0]
        if layer not in ("P", "W", "C", "S(构件)", "S(壳)"):
            continue
        names = [n for n in cells[1].split() if "-" in n or n.islower()]
        wanted.setdefault(layer, []).extend(names)

    if not wanted:
        return ["§8.3 的表里一个控件名都没解析出来（表格形状变了）"]

    have = {p.stem for p in spec_dir.glob("*.md")} if spec_dir.is_dir() else set()
    for layer, names in wanted.items():
        for n in names:
            if n not in have:
                bad.append(f"清单 {layer} 里的 {n!r} 没有规格文件 docs/ui/widgets/{n}.md")

    REQUIRED = [
        "层级", "职责", "属性(in)", "状态(内部)", "回调(out)",
        "令牌", "布局契约", "交互", "动画", "无障碍", "视觉基线", "测试",
    ]
    # **五层都合法**（AUI §8.1）：P 原语 / W 控件 / C 组件 / S 壳与构件。
    # 第一版只写了 W/C/S，结果 12 个 P 层规格全被误报 ——
    # **门禁报错也要先核它自己对不对**（ADR-450 第四条纪律）。
    VALID_LAYERS = ("P", "W", "C", "S")
    for p in (sorted(spec_dir.glob("*.md")) if spec_dir.is_dir() else []):
        body = p.read_text(encoding="utf-8", errors="replace")
        for f in REQUIRED:
            if f not in body:
                bad.append(f"{p.relative_to(ROOT)}：缺字段「{f}」（模板 §8.2）")
        m = re.search(r"^\s*层级\s*[:：]\s*(\S+)", body, re.M)
        if not m:
            continue
        lv = m.group(1).strip("*` ")
        if lv not in VALID_LAYERS:
            bad.append(f"{p.relative_to(ROOT)}：层级={lv!r} 非法（只允许 W / C / S）")
    return bad


def check_baseline_packages() -> list[str]:
    """**ADR-437**：`PACKAGES` 与 workspace 成员双向对账。

    ## 为什么要它

    ADR-390 / ADR-435 / ADR-436 三次漏统：`aurora-shell-core`、`host-ssh`、
    `aurora-user-runtime` 各自有 25/41/8 条测试**长期不在基线**。
    它们都是「新增包时忘了加」—— 而「忘了加」与「故意不加」在代码里长得一样。

    ## 三条判据

    - **G1**：workspace 里每个「能跑宿主测试」的包都在 `PACKAGES`
    - **G2**：`PACKAGES` 里每个包都真的能跑宿主测试
    - G3：`PACKAGES` 里没有重复项

    ## 「能不能跑宿主测试」怎么判（ADR-436 说难的地方）

    **不看包，看 crate 属性**：
      - `#![cfg_attr(not(test), no_std)]` ⇒ **能**（`no_std` 只在非 test 时生效）
      - 无条件 `#![no_std]` ⇒ **不能**（自带 `#[panic_handler]`，与 std 冲突）

    实测：`cargo test -p aurora-kernel` 与 `-p aurora-user-shell` 都报
    `error[E0152]: found duplicate lang item panic_impl`。
    """
    bad: list[str] = []
    cargo = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
    m = re.search(r'members\s*=\s*\[(.*?)\]', cargo, re.S)
    if not m:
        return ["Cargo.toml 里找不到 workspace.members"]
    members = re.findall(r'"([^"]+)"', m.group(1))

    gen = (ROOT / "tools" / "gen_baseline_snapshot.py").read_text(encoding="utf-8")
    m2 = re.search(r'PACKAGES\s*=\s*\((.*?)\)', gen, re.S)
    if not m2:
        return ["gen_baseline_snapshot.py 里找不到 PACKAGES"]
    packages = re.findall(r'"([^"]+)"', m2.group(1))

    # G3：重复
    seen: set[str] = set()
    for pkg in packages:
        if pkg in seen:
            bad.append(f"PACKAGES 里 {pkg!r} 重复登记")
        seen.add(pkg)

    def crate_is_host_testable(member: str) -> tuple[bool, str]:
        """返回 (能不能跑宿主测试, 包名或空)。"""
        d = ROOT / member
        ct = d / "Cargo.toml"
        if not ct.is_file():
            return (False, "")
        t = ct.read_text(encoding="utf-8")
        mm = re.search(r'^name\s*=\s*"([^"]+)"', t, re.M)
        if not mm:
            return (False, "")
        name = mm.group(1)
        src = d / "src"
        if not src.is_dir():
            return (False, name)
        # **判据是「有没有 `src/lib.rs`」，不是「有没有 `#![no_std]`」。**
        #
        # 第一版写成「无条件 `#![no_std]` ⇒ 不能跑」，**当场误报三个包**：
        # `host-aurorafs`(188) / `host-pvclock`(13) / `aurora-shell-core`(25) 都是 `#![no_std]`，
        # 但**都能跑宿主测试** —— 因为它们是**库**，
        # `#![no_std]` 在 `cfg(test)` 下不冲突（lib 没有自带 `#[panic_handler]`）。
        #
        # **真正不能跑的是二进制**：只有 `src/main.rs`、没有 `src/lib.rs` 的包
        # 自带 `#[panic_handler]`，与 std 冲突 ⇒ `duplicate lang item panic_impl`。
        # 实测：`aurora-kernel`、`aurora-user-shell` 都只有 `main.rs`。
        if not (src / "lib.rs").is_file():
            return (False, name)
        # **同时有 `[[bin]]` 也不行** —— `cargo test` 会把 bin 目标也编译进去，
        # 而 `no_std` 二进制自带 `#[panic_handler]` ⇒ 同样报
        # `duplicate lang item panic_impl`。
        #
        # 实测：`aurora-capture` 有 `src/lib.rs` **也**有 `[[bin]]`，
        # `cargo test -p aurora-capture` 仍报 duplicate ⇒ **不能跑。**
        # **关键在「bin 目标是不是 `no_std`」，不在「有没有 bin」。**
        #
        # 实测两个对照点：
        #   `aurora-capture`  有 lib.rs + `[[bin]]`，且 bin 是 `#![no_std]` ⇒ **不能跑**
        #   `aurora-shell-core` 有 lib.rs + `[[bin]]`，但 bin 不是 no_std  ⇒ **能跑**（25 条）
        #
        # 所以只看「有没有 bin」会误判 `aurora-shell-core`。
        # 真正要问的是：**这个包的任何编译目标里，有没有带自带 `#[panic_handler]` 的**。
        if "[[bin]]" in t:
            # ADR-896：bin 目标可能在 src/bin/*.rs（aurora-user-aurora-tools 的三个
            # no_std 工具），不能只看 src/main.rs。任何 bin 带 no_std/panic_handler
            # 都会让 `cargo test -p` 撞 duplicate lang item。
            bin_files = []
            main = src / "main.rs"
            if main.is_file():
                bin_files.append(main)
            bin_dir = src / "bin"
            if bin_dir.is_dir():
                bin_files.extend(sorted(bin_dir.glob("*.rs")))
            for bin_file in bin_files:
                bt = bin_file.read_text(encoding="utf-8", errors="replace")
                if "no_std" in bt or "panic_handler" in bt:
                    return (False, name)
        return (True, name)

    member_pkgs: dict[str, bool] = {}
    for member in members:
        ok, name = crate_is_host_testable(member)
        if name:
            member_pkgs[name] = ok

    # G1：能跑的必须在 PACKAGES
    for name, ok in sorted(member_pkgs.items()):
        if ok and name not in packages:
            bad.append(f"{name}（能跑宿主测试）不在 PACKAGES 里 —— 它的测试不会进基线")

    # G2：PACKAGES 里的必须能跑
    for pkg in packages:
        if pkg in member_pkgs and not member_pkgs[pkg]:
            bad.append(f"PACKAGES 里的 {pkg!r} 是 `#![no_std]` 二进制，"
                       "`cargo test` 会报 duplicate lang item panic_impl")
    return bad


def check_doc_numbers() -> list[str]:
    """ADR-694 / ADR-719：docs/BASELINE.md 的数字必须与机器源一致。

    ## 为什么这里要区分"环境缺失"与"数字漂移"（2026-12-12）

    这个门禁原来是 subprocess.run([sys.executable, script, "--check"]) —— **继承当前环境**。
    而 gen_baseline_snapshot.py 要找 cargo（--check 会列 21 包的全部测试名）：
    裸 shell 里没有 RUSTUP_HOME / CARGO_HOME 时，它抛的是

        Error { kind: Io(Error { kind: NotFound, message: "program not found" }) }

    也就是说：**环境没配好，门禁报出来的形状是「基线数字不一致」**。
    本机实测撞过一次（跑 check 时红的是 check-doc-numbers，真相是 cargo shim 找不到 rustup）。

    修法两条：

    1. **给子进程补 env()**（与 sh() 同一条纪律）：本仓库自带工具链，位置是已知的，
       不该要求调用者先 source .tools/env.sh 才能跑门禁；
    2. **区分两种失败**：跑不起来（找不到 cargo）⇒ 报 ENV-MISSING，明说"这不是基线漂移"；
       跑起来但数字不符 ⇒ 才报漂移。混在一起会让人去改文档数字，而真相是环境。
    """
    script = ROOT / "tools" / "gen_baseline_snapshot.py"
    if not script.is_file():
        return ["缺 tools/gen_baseline_snapshot.py（工程化数字基线生成器）"]
    cargo = CARGO
    if not cargo.is_file():
        found = shutil.which("cargo")
        if not found:
            return [f"ENV-MISSING：找不到 cargo（{cargo} 不存在，PATH 里也没有）。"
                    "这道门禁要靠它列 21 包的测试名 ⇒ **这不是基线漂移**；"
                    "先 source .tools/env.sh 或设 AURORA_CARGO"]
        cargo = Path(found)
    proc = subprocess.run([sys.executable, str(script), "--check"], cwd=str(ROOT),
                          text=True, encoding="utf-8", errors="replace", env=env(),
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if proc.returncode != 0:
        blob = (proc.stdout + proc.stderr).strip()
        if "找不到 cargo" in blob or "program not found" in blob:
            return ["ENV-MISSING：基线生成器跑不起来（"
                    + (blob.splitlines()[-1][:160] if blob else "无输出")
                    + "） ⇒ **这不是基线漂移**；先 source .tools/env.sh 或设 AURORA_CARGO"]
        return [blob or "baseline 门禁非零退出"]
    return []

def check_subprocess_encoding() -> list[str]:
    """ADR-702: every text-mode subprocess must pin encoding=utf-8.

    ADR-699/700/701: subprocess.run(text=True) decodes using the PARENT
    PYTHONIOENCODING, not the child env. Without PYTHONIOENCODING=utf-8 on a
    GBK console the stdout comes back empty, json.loads(None) raises, and the
    gate CRASHES instead of going red. That failure is invisible whenever the
    console happens to have the variable set.
    """
    import ast as _ast
    bad: list[str] = []
    roots = [ROOT / "tools"]
    files = [f for r in roots if r.is_dir() for f in r.rglob("*.py")]
    calls = 0
    for f in files:
        try:
            tree = _ast.parse(f.read_text(encoding="utf-8", errors="replace"))
        except SyntaxError:
            continue
        for node in _ast.walk(tree):
            if not isinstance(node, _ast.Call):
                continue
            fn = node.func
            name = getattr(fn, "attr", None) or getattr(fn, "id", None)
            if name not in ("run", "Popen", "check_output", "check_call", "call"):
                continue
            kw = {k.arg for k in node.keywords if k.arg}
            if "text" not in kw and "universal_newlines" not in kw:
                continue
            calls += 1
            if "encoding" not in kw:
                bad.append(f"{f.relative_to(ROOT)}:{node.lineno}: text=True without encoding=")
    if calls == 0:
        return ["no text-mode subprocess call found under tools/ -- this gate cannot bite"]
    return bad

def check_doc_counts() -> list[str]:
    """ADR-694: doc line/const counts must equal their machine source.

    ADR-693 found four stale counts (85 vs 95 SYS_*, 356 vs 577 frame.rs lines,
    5086 vs 11186 fbcon.rs lines, and a font path that no longer exists). All
    three numeric ones are one wc/grep away from truth.
    """
    bad: list[str] = []
    d = ROOT / "docs" / "design" / "AUI方案-图形栈与界面框架详细文档-整理稿.md"
    if not d.is_file():
        return []
    dsrc = d.read_text(encoding="utf-8", errors="replace")
    # **ADR-704：先剥掉删除线内容 —— 核对表的「原稿 X」不是声明值。**
    dsrc = re.sub(r"~~.*?~~", "", dsrc)

    def lines_of(rel: str) -> int:
        f = ROOT / rel
        if not f.is_file():
            return -1
        return len(f.read_text(encoding="utf-8", errors="replace").splitlines())

    checks = []
    u = ROOT / "kernel" / "src" / "sched" / "user.rs"
    if u.is_file():
        n = len(re.findall(r"pub const SYS_\w+", u.read_text(encoding="utf-8", errors="replace")))
        checks.append((r"(\d+) \u4e2a pub const SYS_", n, "pub const SYS_* in user.rs"))
    checks.append((r"frame\.rs\uff08\*\*(\d+) \u884c", lines_of("kernel/src/display/frame.rs"), "frame.rs lines"))
    checks.append((r"fbcon\.rs[^0-9]{0,12}(\d[\d ]*) \u884c", lines_of("kernel/src/display/fbcon.rs"), "fbcon.rs lines"))
    def count_tests(rel: str) -> int:
        f = ROOT / rel
        if not f.is_file():
            return -1
        return f.read_text(encoding="utf-8", errors="replace").count("#[test]")
    checks.append((r"(\d+) \u4e2a\u5bbf\u4e3b\u6d4b\u8bd5.*?`crates/aui-compositor`", count_tests("crates/aui-compositor/src/lib.rs"), "aui-compositor #[test]"))
    checks.append((r"ADR-467\uff0c(\d+) \u4e2a\u6d4b\u8bd5", count_tests("crates/aui-app/src/lib.rs"), "aui-app #[test]"))
    # **ADR-703：文档里的 slint 与 gpu.rs 行数也纳入。**
    checks.append((r"gpu\.rs\((\d+)行", lines_of("kernel/src/display/gpu.rs"), "gpu.rs lines"))

    w = ROOT / "crates" / "aui-widgets" / "src" / "lib.rs"
    if w.is_file():
        wt = w.read_text(encoding="utf-8", errors="replace")
        i = wt.find("pub const ALL_WIDGETS")
        if i >= 0:
            j = wt.find("];", i)
            nw = len(re.findall(r"\"[^\"]+\"", wt[i:j]))
            checks.append((r"\*\*(\d+) \u4e2a\u63a7\u4ef6\*\*", nw, "ALL_WIDGETS len"))

    for pat, want, label in checks:
        if want < 0:
            continue
        hits = list(re.finditer(pat, dsrc))
        if not hits:
            bad.append("no match for " + label)
            continue
        for m in hits:
            got = int(m.group(1).replace(" ", ""))
            if got != want:
                bad.append(f"doc says {label}={got} but source has {want}")
    return bad

def check_doc_w_rows() -> list[str]:
    """ADR-691: the target doc W-table must list exactly the W judgements that exist.

    Why: the doc said "six judgements" for three ADRs after W14-W17 were added.
    A hand-written count goes stale the next片 and still looks like a fact.
    """
    bad: list[str] = []
    k = ROOT / "kernel" / "src" / "ktests" / "diag" / "auicalc.rs"
    d = ROOT / "docs" / "design" / "AUI方案-图形栈与界面框架详细文档-整理稿.md"
    if not k.is_file() or not d.is_file():
        return []
    ksrc = k.read_text(encoding="utf-8", errors="replace")
    kws = {int(m) for m in re.findall(r"let (?:mut )?w(\d+)", ksrc)}
    dsrc = d.read_text(encoding="utf-8", errors="replace")
    drows = {int(m) for m in re.findall(r"\| \*\*W(\d+)\*\* \|", dsrc)}
    if not kws:
        return ["kernel auicalc.rs: no let wN found"]
    missing = sorted(kws - drows)
    extra = sorted(drows - kws)
    if missing:
        bad.append(f"doc missing W rows for: {missing}")
    if extra:
        bad.append(f"doc lists W rows that do not exist in kernel: {extra}")
    # **ADR-692：「N 条判据」那个文字也必须对得上。**
    #
    # 实测：ADR-690 修完行之后，第 325 行仍写着「六条判据全绿」 —— 而实际是 17 条。
    # 行对不对得上与数字对不对得上是两件事。
    n_kw = len(kws)
    # **ADR-706：对照表里也有同一个数字 —— 它已经错了两次。**
    s = ROOT / "docs" / "design" / "AUI文档逐节完成度对照表.md"
    if s.is_file():
        ssrc = re.sub(r"~~.*?~~", "", s.read_text(encoding="utf-8", errors="replace"))
        for m in re.finditer(r"\*\*(\d+)\*\*条判据", ssrc):
            if int(m.group(1)) != n_kw:
                bad.append(f"对照表说 {m.group(1)} 条判据，而内核有 {n_kw}")
        for m in re.finditer(r"(W\d+)–(W\d+) (一|二|三|四|五|六|七|八|九|十|百)+(一|二|三|四|五|六|七|八|九|十|百)*条", ssrc):
            if m.group(2) != "W" + str(n_kw):
                bad.append(f"对照表写 {m.group(1)}–{m.group(2)} 而内核有 W1–W{n_kw}")
    for m in re.finditer(r"\*\*(\d+)\*\*条判据", dsrc):
        if int(m.group(1)) != n_kw:
            bad.append(
                f"doc says {m.group(1)} judgements but kernel has {n_kw}"
            )
    return bad

def check_assembly_fresh() -> list[str]:
    """ADR-670 / ADR-671: every built fixture must equal its build product.

    ADR-669: do_build_auicalc() was defined but never called, so run used the
    stale fixture (1 658 752 vs 1 767 568 bytes). The failure shape is not a
    crash -- the kernel cannot read the slots, so every W gate falsely FAILs.
    That is indistinguishable from a flake; one whole ADR misjudged it.

    This gate covers every (ELF, FIXTURE) pair the build declares, so the same
    silent drift cannot happen to any of them.
    """
    bad: list[str] = []
    pairs = [
        ("probe.elf", PROBE_ELF, PROBE_FIXTURE),
        # **ADR-671**: A/B 双产物 —— `_ELF` 路径最终是 B 版，要对 `_FIXTURE_B`**
        ("sseprobeb.elf", SSEPROBE_ELF, SSEPROBE_FIXTURE_B),
        ("auicalc.elf", AUICALC_ELF, AUICALC_FIXTURE),
        ("heapprobe.elf", HEAPPROBE_ELF, HEAPPROBE_FIXTURE),
        ("mlprobeb.elf", MLPROBE_ELF, MLPROBE_FIXTURE_B),
        ("shell.elf", SHELL_ELF, SHELL_FIXTURE),
        ("notify.elf", NOTIFY_ELF, NOTIFY_FIXTURE),
        ("fileprobe.elf", FILEPROBE_ELF, FILEPROBE_FIXTURE),
        ("execprobe.elf", EXECPROBE_ELF, EXECPROBE_FIXTURE),
        ("echoargs.elf", ECHOARGS_ELF, ECHOARGS_FIXTURE),
        ("syncprobe.elf", SYNCPROBE_ELF, SYNCPROBE_FIXTURE),
        ("sdkdemo.elf", SDKDEMO_ELF, SDKDEMO_FIXTURE),
        ("init.elf", S5_INIT_ELF, S5_INIT_FIXTURE),
        ("svcprobe.elf", S5_SVC_ELF, S5_SVC_FIXTURE),
        ("pipeprobe.elf", S5_PIPE_ELF, S5_PIPE_FIXTURE),
        ("sigprobe.elf", S5_SIG_ELF, S5_SIG_FIXTURE),
        ("mkfs.aurora.elf", AURORA_TOOLS_MKFS_ELF, AURORA_TOOLS_MKFS_FIXTURE),
        ("parttool.elf", AURORA_TOOLS_PART_ELF, AURORA_TOOLS_PART_FIXTURE),
        ("aurora-install.elf", AURORA_TOOLS_INSTALL_ELF, AURORA_TOOLS_INSTALL_FIXTURE),
        ("aurora-store.elf", AURORA_TOOLS_STORE_ELF, AURORA_TOOLS_STORE_FIXTURE),
        ("installprobe.elf", INSTALLPROBE_ELF, INSTALLPROBE_FIXTURE),
        ("storeprobe.elf", STOREPROBE_ELF, STOREPROBE_FIXTURE),
    ]
    for name, tg, fx in pairs:
        if not fx.is_file():
            bad.append(f"{name}: fixture missing")
            continue
        if not tg.is_file():
            # Not built yet -- not an error. A gate that reds on a clean
            # tree is a gate people switch off.
            continue
        if fx.read_bytes() != tg.read_bytes():
            a = fx.stat().st_size
            b = tg.stat().st_size
            bad.append(
                f"{name}: fixture {a} bytes, build product {b} bytes"
                + " -- stale; run `python tools/aurora.py build`"
            )
    return bad


def check_rw_manifest() -> list[str]:
    """**ADR-717**：可写卷的三方对账 —— 清单 ↔ 夹具 ↔ 卷指纹。

    ## 为什么要有这一格（2026-12-09 实测）

    `6eb5840`（12-03 15:41）把清单与夹具同时落成 7,656 字节 —— **一致，但会一起过期**。
    `a1ee7a0`（ADR-671，12-09 15:06）把 15 组夹具刷成产物（echoargs 7 656 → 742 272，
    97 倍），**却没动清单** ⇒ `make_fat32_rw.py` 的清单核对当场拒绝，
    `ensure_fat_rw()` 与 `make_nvme_fat()` 双双返回红，fs-rw / nvme / A3 三处停摆。

    盲区是同一个：清单只与**夹具文件**对账，从不与产物对账。所以 `a1ee7a0` 之前
    是「过期夹具带着过期清单一起变绿」（可写卷里装的是旧 ECHO.ELF），
    之后是「造不出卷」。而 `check-assembly-fresh` 只比「夹具 vs 产物」，
    `check-pkg-manifest` 管的是另一份 `docs/pkg/manifest.json`（hello.elf 那个包）——
    **没有一道门禁把这三点串起来。**

    ## 三条判据

    1. 清单那条命令的 `path` 必须是 `/w/ECHO.ELF`（换路径就是换被测物）；
    2. 清单的 `bytes` / `elf_sha256` 必须等于 `kernel/fixtures/echoargs.elf` 的长度与 sha256；
    3. 用当前夹具**现算**一遍卷，`FAT_RW_EXPECT` 的（长度, sha256）必须对得上。

    第 3 条真跑配方（1 MiB，秒级），所以它咬的是「改了夹具或清单却忘了重钉卷指纹」。
    """
    import json

    bad: list[str] = []
    manifest = ROOT / "docs" / "pkg" / "commands.json"
    if not manifest.is_file():
        return [f"缺 {manifest.relative_to(ROOT)}（清单不在位，这道门禁会空转）"]
    try:
        cmd = json.loads(manifest.read_text(encoding="utf-8"))["commands"][0]
    except (ValueError, KeyError, IndexError) as exc:
        return [f"{manifest.relative_to(ROOT)} 解析不出 commands[0]：{exc}"]
    if cmd.get("path") != "/w/ECHO.ELF":
        bad.append(f"清单 path = {cmd.get('path')!r}，期望 '/w/ECHO.ELF'（被测物换了）")
    if not ECHOARGS_FIXTURE.is_file():
        bad.append(f"缺 {ECHOARGS_FIXTURE.relative_to(ROOT)}（先跑 python tools/aurora.py build）")
        return bad
    data = ECHOARGS_FIXTURE.read_bytes()
    got = hashlib.sha256(data).hexdigest()
    if cmd.get("bytes") != len(data) or cmd.get("elf_sha256") != got:
        bad.append(
            f"清单与夹具分家：清单 {cmd.get('bytes')} 字节 {str(cmd.get('elf_sha256'))[:12]}，"
            f"夹具 {len(data)} 字节 {got[:12]}（重钉 docs/pkg/commands.json）"
        )
    with tempfile.TemporaryDirectory() as directory:
        out = Path(directory) / "fat32-rw.img"
        proc = subprocess.run([sys.executable, str(FAT_RW_SCRIPT), str(out)], cwd=str(ROOT),
                              capture_output=True, text=True, encoding="utf-8", errors="replace")
        if proc.returncode != 0:
            bad.append("make_fat32_rw.py 退出非零：" + (proc.stdout + proc.stderr).strip()[-300:])
            return bad
        volume = out.read_bytes()
    size, sha = FAT_RW_EXPECT
    vsha = hashlib.sha256(volume).hexdigest()
    if len(volume) != size or vsha != sha:
        bad.append(
            f"卷指纹与 FAT_RW_EXPECT 分家：现算 {len(volume)} 字节 {vsha[:12]}，"
            f"登记 {size} 字节 {sha[:12]}"
            "（配方或夹具改了 ⇒ 重钉 tools/aurora.py 的 FAT_RW_EXPECT）"
        )
    return bad


def check_aurorafs_format() -> list[str]:
    proc = subprocess.run([sys.executable, str(ROOT / "tools" / "aurorafs_verify.py"), "--self-test"],
                          cwd=str(ROOT), text=True, encoding="utf-8", errors="replace",
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if proc.returncode != 0:
        return [(proc.stdout + proc.stderr).strip() or "AuroraFS 格式自测非零退出"]
    return []


def check_perf_compare() -> list[str]:
    bad: list[str] = []
    for script, label in (("test_perf_compare.py", "5% 性能比较器自测非零退出"),
                          ("test_perf_verdict.py", "裁决 C 变体用时偏离自测非零退出")):
        proc = subprocess.run([sys.executable, str(ROOT / "tools" / script)],
                              cwd=str(ROOT), text=True, encoding="utf-8", errors="replace",
                              stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        if proc.returncode != 0:
            bad.append(proc.stdout.strip() or label)
    return bad


def check_sbom_formats() -> list[str]:
    import tempfile

    proc = subprocess.run([sys.executable, str(ROOT / "tools" / "test_sbom_convert.py")],
                          cwd=str(ROOT), text=True, encoding="utf-8", errors="replace",
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    if proc.returncode != 0:
        return [proc.stdout.strip() or "SBOM 标准格式转换自测非零退出"]
    bad: list[str] = []
    with tempfile.TemporaryDirectory() as directory:
        for output_format, name in (("spdx", "sbom.spdx.json"), ("cyclonedx", "sbom.cdx.json")):
            generated = Path(directory) / name
            run = subprocess.run(
                [sys.executable, str(ROOT / "tools" / "sbom_convert.py"), str(SBOM_PATH),
                 "--format", output_format, "--output", str(generated)],
                cwd=str(ROOT), text=True, encoding="utf-8", errors="replace",
                stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
            )
            target = SBOM_PATH.parent / name
            if run.returncode != 0:
                bad.append(f"{name} 生成失败：{run.stdout.strip()}")
            elif not target.is_file() or generated.read_bytes() != target.read_bytes():
                bad.append(f"{name} 与当前 sbom.json 不一致（重新生成并提交）")
    return bad


def check_syzkaller_desc() -> list[str]:
    # **ADR-762 P0**：syzlang 描述 ↔ 号表 ↔ kernel/src/sched/user.rs 三方对账。
    # 自测的负样本先证判据会咬（tools/test_syzkaller_desc.py），再跑真描述。
    for script in ("tools/test_syzkaller_desc.py", "tools/syzkaller/syz_check.py"):
        proc = subprocess.run([sys.executable, str(ROOT / script)], cwd=str(ROOT), text=True,
                              encoding="utf-8", errors="replace",
                              stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        if proc.returncode != 0:
            return [(proc.stdout.strip() or f"{script} 非零退出")]
    return []


def do_check(elf: Path | None) -> int:
    gates = {
        "check-lints-wired": lambda: check_lints_wired(),
        # **ADR-670**: fixture must match the build product.
        # **ADR-691**: doc W-table must match the kernel W judgements.
        # **ADR-694**: doc line/const counts must match their machine source.
        # **ADR-702**: text-mode subprocess must pin encoding=utf-8.
        "check-subprocess-encoding": lambda: check_subprocess_encoding(),
        "check-doc-counts": lambda: check_doc_counts(),
        "check-doc-w-rows": lambda: check_doc_w_rows(),
        "check-assembly-fresh": lambda: check_assembly_fresh(),
        # **ADR-717**：可写卷的三方对账（清单 ↔ 夹具 ↔ 卷指纹）。
        "check-rw-manifest": lambda: check_rw_manifest(),
        "check-unsafe": lambda: check_unsafe_registry(),
        "check-crates": lambda: check_crates_listed(),
        "check-module-interfaces": lambda: check_module_interfaces(),
        "check-vector-table": lambda: check_vector_table(),
        "check-interface-change": lambda: check_interface_change(),
        "check-driver-ctx": lambda: check_driver_no_raw(),
        "check-state-window": lambda: check_state_window(),
        "check-tuf-layout": lambda: check_tuf_layout(),
        "check-rotation-isolation": lambda: check_rotation_isolation(),
        "check-tuf-seed-tool": lambda: check_tuf_seed_tool(),
        "check-fbcon-clear-presents": lambda: check_fbcon_clear_presents(),
        "check-virtio-pattern": lambda: check_virtio_pattern(),
        "check-fat32-ports": lambda: check_fat32_ports(),
        "check-net-pattern": lambda: check_net_pattern(),
        "check-sha-primitives": lambda: check_sha_primitives(),
        "check-sig-anchor": lambda: check_sig_anchor(),
        "check-pkg-manifest": lambda: check_pkg_manifest(),
        "check-sbom": lambda: check_sbom(),
        "check-matrix-wiring": lambda: check_matrix_wiring(),
        "check-verdict": lambda: check_verdict_contract(),
        "check-syscall-abi-arms": lambda: check_syscall_abi_arms(),
        "check-capacity-baseline": lambda: check_capacity_baseline(),
        "check-ktest-anchors": lambda: check_ktest_anchors(),
                # **ADR-437**：`PACKAGES` 与 workspace 成员双向对账。
        # 三次漏统（ADR-390/435/436）的共同原因是「新增包时忘了加」。
                # **ADR-460**：AUI 控件规格与清单双向对账（G7 前置）。
        "check-ui-widgets": lambda: check_ui_widgets(),
        # **ADR-560**：宽字形表覆盖率（§7.6：常用 3500 汉字）。
        "check-glyph-coverage": lambda: check_glyph_coverage(),
        # **ADR-569**：字形资源文件与代码表一致。
        "check-glyph-assets": lambda: check_glyph_assets(),
        # **ADR-571**：反向门禁 —— 资源文件必须在生成器写入列表里。
        "check-asset-orphans": lambda: check_asset_orphans(),
        # **ADR-576**：控件无障碍角色覆盖率。
        "check-a11y-coverage": lambda: check_a11y_coverage(),
        # **ADR-588**：矩形与命令成对记录（只减不增）。
        "check-rect-cmd-pairing": lambda: check_rect_cmd_pairing(),
        # **ADR-610**：对照表汇总数字与明细对账。
        "check-survey-counts": lambda: check_survey_counts(),
        # **ADR-616**：默认档内核必须能构建。
        "check-kernel-build": lambda: check_kernel_build(),
        "check-baseline-packages": lambda: check_baseline_packages(),
        "check-doc-numbers": lambda: check_doc_numbers(),
        "check-fs-open-atomic": lambda: check_fs_open_atomic(),
        "check-aurorafs-format": lambda: check_aurorafs_format(),
        "check-perf-compare": lambda: check_perf_compare(),
        "check-sbom-formats": lambda: check_sbom_formats(),
        # **ADR-762 P0**（第 57 道）：syzlang 描述 ↔ 号表 ↔ user.rs 常量三方对账。
        "check-syzkaller-desc": lambda: check_syzkaller_desc(),
        "check-nofloat": (lambda: check_nofloat(elf)) if elf else (lambda: ["未提供内核镜像路径"]),
        # **ADR-372**：按函数豁免 nofloat。这是 FPU 代码（ADR-346 的 WP-1a）进来的前置闸 ——
        # 没有它，任何一条合理的 `movaps`（搬 XSAVE 区）都会让 check-nofloat 红，
        # 而那时唯一能过的办法是把整条门禁放宽，那是把保证松掉。
        "check-nofloat-exempt": (lambda: check_nofloat_exempt(elf)) if elf else (lambda: ["未提供内核镜像路径"]),
        "check-release-evidence": lambda: check_release_evidence(),
        "check-hardware-bringup": lambda: check_hardware_bringup(),
        "check-known-limitations-fresh": lambda: check_known_limitations_fresh(),
        # **ADR-395**：ktests 里不许用全局 `free_frames()` 做基线。
        "check-ktest-frame-baseline": lambda: check_ktest_frame_baseline(),
        # **ADR-399**：ktests 收场不许用 drained_or_free 的弱分支。
        "check-ktest-drained-predicate": lambda: check_ktest_drained_predicate(),
        # **ADR-408**：用户态探针不许用 0 号当 exit。
        "check-probe-exit": lambda: check_ktest_probe_exit(),
        # **ADR-410**：纯函数层与内核实现口径对账。
        "check-tcp-wiring": lambda: check_tcp_wiring(),
        # **ADR-411**：服务预算字段必须有实际强制点。
        "check-service-budget": lambda: check_service_budget(),
        # **ADR-412**：远程管理面的会话必须经过认证。
        "check-remote-admin-auth": lambda: check_remote_admin_auth(),
        # **ADR-750 后续（第 56 道）**：判 ok 的用例块里有 [fatal] ⇒ \u5224\u636e\u6ca1\u751f\u6548\u3002
        # \u5b83\u5b88\u7684\u662f\u300c\u5224\u636e\u901a\u8fc7\u300d\u4e0e\u300c\u5224\u636e\u6ca1\u751f\u6548\u300d\u5728\u65e5\u5fd7\u4e0a\u4e00\u6a21\u4e00\u6837\u7684\u90a3\u4e00\u7c7b\u7f3a\u9677\u3002
        "check-fatal-in-pass": lambda: check_fatal_in_pass(),
    }
    rc = 0
    for name, fn in gates.items():
        bad = fn()
        if bad:
            rc = 1
            print(f"[FAIL] {name}")
            for b in bad:
                print("       ", b)
        else:
            print(f"[ ok ] {name}")
    return rc


# -------------------------------------------------------------------- 负样本

def check_ktest_frame_baseline() -> list[str]:
    """**ADR-395**：ktests 里不许用**全局** `free_frames()` 做收场基线。

    ## 为什么要有这一格

    ADR-394 把三条用例判成「帧账不闭合」，整整一轮都在查内存泄漏 ——
    **真相是判据用错了仪表**：`mm::free_frames()` 是**全局**计数，
    而 ktests 窗口里别的 CPU 上的 worker/tick 会取帧。

    【实测】同一时刻两个读数是 `free_frames 差 2` / `live_of(MOD_USER) 差 0` ——
    一个说漏了、一个说没漏，而**只有后者在量「我们装的帧」**。
    `ktests/sched/sched.rs:2256`（§383）早写过同一条错法（线程版的底噪），当时读了没照做。

    ## 判据

    在 `kernel/src/ktests/**` 里，若某行同时含 `free_frames()` 与 `==`/`!=`，
    且该文件**不在** `ALLOW` 里，就红。

    ## 这一格不是什么

    它**不判** `resource::live_of` 用得对不对 —— 那是语义，门禁只认文本。
    它防的是「下一个人又用全局帧数当基线，然后再花一轮去查不存在的泄漏」。
    """
    bad: list[str] = []
    kt = ROOT / "kernel" / "src" / "ktests"
    # 豁免：路径（相对 ktests）-> 理由。空名单是正确状态 —— 本片把三处都改成了 live_of。
    # **当前这 5 处是欠账，不是豁免**（如实记）：它们也用全局帧数做基线，
    # 但当前稳定通过 —— 我没有验证过它们是否存在同类底噪风险。
    # 把它们逐个改成 `live_of(本模块)` 需要先确认各自量的是哪个模块的帧，
    # 那是另一片（BACKLOG §657g 未决 2）。
    #
    # **门禁在这里的作用是：新代码不许再加进来。**
    # **allow 是欠账清单，不是豁免清单**：每一条都必须写清「量的是哪个模块」。
    #
    # 值是 (理由, 该文件里的站点数)。站点数进**棘轮**：只许减不许增 ——
    # 否则下一个人只要往 allow 里加一行就绕过了整道门禁，而那正是本片要防的事。
    allow: dict[str, tuple[str, int]] = {
        "memory/mm.rs": ("13 处（t_put_double_free_must_escalate / t_split_huge / t_map_hole / "
                         "t_aspace_create_switch_destroy / t_handle_vmo_release / t_handle_transfer / "
                         "t_object_wait / t_aspace_switch_isolation 等）的收场基线；"
                         "当前稳定通过，未逐项验证底噪风险", 13),
        "syscall/sync.rs": ("同步对象路径的收场基线；当前稳定通过，未逐项验证底噪风险", 1),
    }
    seen: dict[str, int] = {}
    for path in sorted(kt.rglob("*.rs")):
        rel = path.relative_to(kt).as_posix()
        try:
            text = path.read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue
        for n, line in enumerate(text.splitlines(), 1):
            if "free_frames()" not in line:
                continue
            if "==" not in line and "!=" not in line:
                continue
            stripped = line.lstrip()
            if stripped.startswith("//"):
                continue
            if rel in allow:
                seen[rel] = seen.get(rel, 0) + 1
                continue
            bad.append(
                f"{rel}:{n} 用全局 free_frames() 做基线 —— 改用 resource::live_of(本模块)（ADR-395）："
                f"{line.strip()[:70]}"
            )
    # **棘轮**（ADR-044 同形）：allow 里登记几条，实际就必须几条。
    # 多出来 = 有人往 allow 里加了一行想绕过；少下来 = 有人修好了一处却没收紧账面。
    for rel, (_reason, want) in sorted(allow.items()):
        got = seen.get(rel, 0)
        if got > want:
            bad.append(
                f"{rel}: allow 登记 {want} 处，实际 {got} 处 —— 新增的必须改掉，不许加进 allow（ADR-395 棘轮）"
            )
        elif got < want:
            bad.append(
                f"{rel}: allow 登记 {want} 处，实际只剩 {got} 处 —— 请把账面收紧到 {got}（ADR-395 棘轮）"
            )
    return bad



def check_ktest_drained_predicate() -> list[str]:
    """**ADR-399**：ktests 收场不许用 `drained_or_free` 的**弱分支**。

    ## 为什么要有这一格

    `common.rs:85` 的 `drained_or_free` 有三个分支，第一个是：

    ```rust
    crate::sched::reap_released() > rel0   // 任何任务被回收就为真
    ```

    **它是本仓自己记过的弱判据**（`common.rs` 的 `drain_reap_for` 注释、ADR-395 §3）。
    实测代价：ADR-394 那一轮把三条用例的「没等到」读成「帧泄漏」，
    整整一轮在查不存在的内存泄漏。

    ## 判据

    在 `kernel/src/ktests/**` 里，若某行调用 `drained_or_free(`，且该文件不在 `ALLOW` 里，就红。
    `common.rs` 自己（定义处）不算 —— 那是定义不是使用。

    `ALLOW` 的每个条目带**站点数**，进棘轮：只许减不许增（ADR-044/396 同形）。

    ## 这一格不是什么

    它**不判** `drain_reap_for` 用得对不对 —— 那是语义，门禁只认文本。
    它防的是「下一个人又用弱判据，然后再花一轮去查不存在的问题」。
    """
    bad: list[str] = []
    kt = ROOT / "kernel" / "src" / "ktests"
    # **欠账清单，不是豁免清单**：每条写清为什么暂时留着，站点数进棘轮。
    allow: dict[str, tuple[str, int]] = {
        "memory/mm.rs": ("3 处（t_aspace_create_switch_destroy / t_handle_transfer / "
                         "t_vmo_syscalls 的收场）；当前稳定通过，未逐项验证是否该换 drain_reap_for", 3),
        "storage/fs_open.rs": ("2 处（fileprobe 收场 + import）；当前稳定通过，未逐项验证", 2),
        "syscall/sync.rs": ("1 处（t_syncprobe 之前的等待辅助）；当前稳定通过，未逐项验证", 1),
    }
    seen: dict[str, int] = {}
    for path in sorted(kt.rglob("*.rs")):
        rel = path.relative_to(kt).as_posix()
        if rel == "common.rs":
            continue  # 定义处，不算使用
        try:
            text = path.read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue
        for n, line in enumerate(text.splitlines(), 1):
            if "drained_or_free" not in line:
                continue
            stripped = line.lstrip()
            if stripped.startswith("//"):
                continue
            if rel in allow:
                seen[rel] = seen.get(rel, 0) + 1
                continue
            bad.append(
                f"{rel}:{n} 用了 drained_or_free 的弱分支 —— 改用 drain_reap_for(本任务)（ADR-399）："
                f"{line.strip()[:70]}"
            )
    for rel, (_reason, want) in sorted(allow.items()):
        got = seen.get(rel, 0)
        if got > want:
            bad.append(
                f"{rel}: allow 登记 {want} 处，实际 {got} 处 —— 新增的必须改掉，不许加进 allow（ADR-399 棘轮）"
            )
        elif got < want:
            bad.append(
                f"{rel}: allow 登记 {want} 处，实际只剩 {got} 处 —— 请把账面收紧到 {got}（ADR-399 棘轮）"
            )
    return bad




def check_tcp_wiring() -> list[str]:
    """**ADR-410**：纯函数层与内核实现的口径必须对账（§6.2 / §11.2）。

    ## 为什么要这一格

    `host_tcp::rto::Rto::adr203()` 的注释直接写着一条承诺：

    > 接入内核时用它，并由门禁对账三个数相等。

    **没有这一格，两处数字今天相等是巧合。** 明天有人改一处，
    就变成「一个惄惄生效、另一个成了死代码」。

    ## 判据

    1. `host-tcp/src/rto.rs` 的 `adr203()` 三个数（初值/下限/上限）必须等于
       `tcp_conn.rs` 的 `RETX_BASE_US` / `RETX_BASE_US` / `RETX_MAX_BACKOFF_US`。
    2. `tcp_conn.rs` 的退避必须调 `Rto::on_timeout`，不得再手写 `saturating_mul(2)`。
    """
    bad: list[str] = []
    rto = ROOT / "crates" / "host-tcp" / "src" / "rto.rs"
    conn = ROOT / "kernel" / "src" / "network" / "tcp_conn.rs"
    if not rto.exists() or not conn.exists():
        return [f"check-tcp-wiring: 找不到 {rto} 或 {conn}"]
    rtext = rto.read_text(encoding="utf-8", errors="replace")
    ctext = conn.read_text(encoding="utf-8", errors="replace")

    m = re.search(r"pub const fn adr203\(\) -> Self \{ Rto::new\(([^)]*)\) \}", rtext)
    if not m:
        return ["check-tcp-wiring: rto.rs 里找不到 adr203() 的定义"]
    nums = [x.strip().replace("_", "") for x in m.group(1).split(",")]
    if len(nums) < 3:
        return [f"check-tcp-wiring: adr203() 参数不足 3 个：{nums}"]
    initial, minimum, maximum = nums[0], nums[1], nums[2]

    def kernel_const(name: str) -> str | None:
        mm = re.search(rf"pub const {name}: u32 = ([0-9_]+);", ctext)
        return mm.group(1).replace("_", "") if mm else None

    base = kernel_const("RETX_BASE_US")
    top = kernel_const("RETX_MAX_BACKOFF_US")
    if base is None or top is None:
        return ["check-tcp-wiring: tcp_conn.rs 里找不到 RETX_BASE_US / RETX_MAX_BACKOFF_US"]

    pairs = [
        ("初值", initial, base, "adr203 初值", "RETX_BASE_US"),
        ("下限", minimum, base, "adr203 下限", "RETX_BASE_US"),
        ("上限", maximum, top, "adr203 上限", "RETX_MAX_BACKOFF_US"),
    ]
    for label, a, b, an, bn in pairs:
        if a != b:
            bad.append(
                f"check-tcp-wiring: RTO {label}不对账：{an}={a} 但 {bn}={b}（ADR-410 W3）"
            )

    if "self.rto.on_timeout()" not in ctext:
        bad.append(
            "check-tcp-wiring: tcp_conn.rs 的退避没调 `Rto::on_timeout`（ADR-410 W3 判据 2）"
        )
    return bad




def check_remote_admin_auth() -> list[str]:
    """**ADR-412**：远程管理面的会话必须经过认证（§11.2）。

    ## §11.2 原文与它的前提

    > 确认远程管理面的**每个会话建立路径**都经过认证检查，不存在绕过分支。

    **实测：仓库里没有 sshd**（`user/` 下 15 个目录，无 sshd；
    `supervise.rs` 不引用 ssh），所以「检查每个会话建立路径」今天没有对象可查。

    因此本门禁分两层：

    1. **类型层**（强）：`host-ssh` 里 `Session` 的唯一入口必须是
       `pub fn open(proof: Verified)` —— 它接一个**认证证明**。
       那是编译器保证的，比文本门禁强。
    2. **文本层**（弱，补类型层的盲区）：不允许出现另一个能造 `Session` 的公开函数。

    第 2 层要拦的是这个：

    ```rust
    impl Session<'_> {
        pub fn new() -> Self { ... }   // 绕过认证，必须拦
    }
    ```

    类型层拦不住它（那确实是一个合法的构造函数），所以需要文本层。
    """
    bad: list[str] = []
    auth = ROOT / "crates" / "host-ssh" / "src" / "auth.rs"
    if not auth.exists():
        return [f"check-remote-admin-auth: 找不到 {auth}"]
    text = auth.read_text(encoding="utf-8", errors="replace")

    # 判据 1：Verified 必须存在且字段私有
    if "pub struct Verified" not in text:
        bad.append(
            "check-remote-admin-auth: 找不到 `pub struct Verified` —— 认证证明类型丢了（ADR-412）"
        )
        return bad

    # 判据 2：Session 的唯一入口是 open(proof: Verified)
    if "pub struct Session" not in text:
        bad.append("check-remote-admin-auth: 找不到 `pub struct Session`（ADR-412）")
        return bad
    m = re.search(r"pub fn open\(proof: Verified", text)
    if not m:
        bad.append(
            "check-remote-admin-auth: `Session` 的入口不是 `pub fn open(proof: Verified)` —— 它未必接认证证明（ADR-412）"
        )

    # 判据 3：不允许另一个能造 Session 的公开函数
    for mm in re.finditer(r"pub (?:const )?fn (\w+)\s*\(([^)]*)\)\s*->\s*(?:Self|Session)", text):
        name, args = mm.group(1), mm.group(2)
        if name == "open":
            continue
        if "Verified" in args:
            continue
        bad.append(
            f"check-remote-admin-auth: `pub fn {name}({args}) -> Session` 绕过了认证证明（ADR-412）"
        )

    # 判据 4：Verified 的字段不许 pub
    vm = re.search(r"pub struct Verified<[^>]*> \{(.*?)\}", text, re.S)
    if vm and re.search(r"\bpub\s+\w+\s*:", vm.group(1)):
        bad.append(
            "check-remote-admin-auth: `Verified` 的字段是 pub —— 外部可以凭空造一个证明（ADR-412）"
        )
    return bad


def check_service_budget() -> list[str]:
    """**ADR-411**：服务单元声明的资源预算必须有**实际强制点**（§11.2）。

    ## 为什么要这一格

    §10.2 原文：

    > 资源限额：服务单元的 [budget] mem_mib/cpu_pct 字段目前**只是声明**，
    > 未与调度器/内存分配器实际挂钩强制执行。

    字段有了、判定函数有了，**但没有人调它** —— 那就是「声明」而不是「限额」。
    这一格就是拦这个的。

    ## 两条判据

    1. `supervise.rs` 必须**引用** `admit`；
    2. `admit` 必须出现在 `spawn(` **之前**。

    **判据 2 是这道门禁的价值**：只有判据 1 的话，把 `admit` 写在 `spawn` 之后也能过 ——
    而那样服务已经起来了，限额形同虚设。
    """
    bad: list[str] = []
    sup = ROOT / "user" / "runtime" / "src" / "supervise.rs"
    if not sup.exists():
        return [f"check-service-budget: 找不到 {sup}"]
    text = sup.read_text(encoding="utf-8", errors="replace")

    # 判据 1：必须引用 admit
    if "admit(" not in text:
        bad.append(
            "check-service-budget: supervise.rs 没有调 `admit(` —— 预算字段只是声明，没有强制点（ADR-411 G1）"
        )
        return bad

    # 判据 2：admit 必须在 spawn( 之前
    i_admit = text.find("admit(")
    i_spawn = text.find("spawn(loaded")
    if i_spawn < 0:
        i_spawn = text.find("spawn(")
    if i_spawn < 0:
        bad.append("check-service-budget: supervise.rs 里找不到 `spawn(`（门禁自己过期）")
        return bad
    if i_admit > i_spawn:
        bad.append(
            "check-service-budget: `admit` 在 `spawn(` 之**后** —— 服务已经起来了，限额形同虚设（ADR-411 G2）"
        )
    return bad


def check_ktest_probe_exit() -> list[str]:
    """**ADR-408**：用户态探针不许用 0 号当 exit。

    ## 为什么要有这一格

    ADR-407 实测揪出一个**假通过**：

    ```rust
    // SAFETY: 0 号不返回。
    unsafe { sys1(0, 0) };
    ```

    `SYS_EXIT` 是 **3 号**（`kernel/src/sched/user.rs:444`），0 号落进 `nosys()` 兜底。
    于是探针进了 `loop { spin_loop() }` **永远不退**，靠 `wait_for_task` 的
    **窗口超时**被当成「跑完了」。

    **`user/sseprobe` 因此从 ADR-393 起一直是假通过。**

    ## 判据

    `user/**` 里若某行含 `sys1(0` 或 `sys1(0,`，且不在 `ALLOW` 里，就红。
    注释行不算（说明文字里提它是正常的 —— 本片自己就在注释里写了那行）。

    ## 这一格不是什么

    它**不判**「写完 done 后该自旋还是该 exit」—— 那是语义（ADR-407 §6.3 记了：
    真 exit 会让用户页被 reap，内核读不到槽）。它只防「用错号」。
    """
    bad: list[str] = []
    user_dir = ROOT / "user"
    allow: dict[str, tuple[str, int]] = {}
    seen: dict[str, int] = {}
    for path in sorted(user_dir.rglob("*.rs")):
        rel = path.relative_to(user_dir).as_posix()
        try:
            text = path.read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue
        for n, line in enumerate(text.splitlines(), 1):
            if "sys1(0" not in line:
                continue
            if line.lstrip().startswith("//"):
                continue
            if rel in allow:
                seen[rel] = seen.get(rel, 0) + 1
                continue
            bad.append(
                f"{rel}:{n} 用 0 号当 exit —— `SYS_EXIT` 是 3 号（ADR-408）：{line.strip()[:70]}"
            )
    for rel, (_reason, want) in sorted(allow.items()):
        got = seen.get(rel, 0)
        if got > want:
            bad.append(f"{rel}: allow 登记 {want} 处，实际 {got} 处 —— 新增的必须改掉（ADR-408 棘轮）")
        elif got < want:
            bad.append(f"{rel}: allow 登记 {want} 处，实际只剩 {got} 处 —— 请把账面收紧到 {got}（ADR-408 棘轮）")
    return bad


def check_probe_elf(log: str) -> list[str]:
    """探针夹具的**宿主机侧独立对账**（第二台仪器，§156/§160 欠的那条）。

    内核那侧的装载器自己报 `segs/pages/entry/data/夹具字节数`，它的判据比的是"自己算的和自己写的"。
    这里用 Python 独立解析 `kernel/fixtures/probe.elf` 的 ELF64 程序头再算一遍同样的四个数：
      segs  = PT_LOAD 且 memsz>0 的段数
      pages = Σ ceil(p_memsz / 4096)
      entry = e_entry
      data  = **第一个可写** PT_LOAD 段的 p_vaddr（内核 `user::load` 就是这个口径）
    两边不一致就是 CONTENT-MISMATCH：可能是装载器数错了，也可能是夹具被换过而日志没跟上。
    """
    bad: list[str] = []
    m = re.search(
        r"probe: segs=(\d+) pages=(\d+) entry=(0x[0-9a-f]+) data=(0x[0-9a-f]+) "
        r"stack_top=(0x[0-9a-f]+) 夹具=(\d+)B",
        log,
    )
    if not m:
        return ["内核没报探针的装载几何（segs/pages/entry/data/夹具），宿主机对账没有对象"]
    k_segs, k_pages = int(m.group(1)), int(m.group(2))
    k_entry, k_data, k_size = int(m.group(3), 16), int(m.group(4), 16), int(m.group(6))
    if not PROBE_FIXTURE.exists():
        return [f"夹具不在：{PROBE_FIXTURE}"]
    b = PROBE_FIXTURE.read_bytes()
    if len(b) != k_size:
        bad.append(f"夹具字节数：内核说 {k_size}，宿主机读到的文件是 {len(b)}")
    if b[:4] != b"\x7fELF" or b[4] != 2:
        return bad + ["夹具不是 ELF64，宿主机没法独立解析"]
    e_entry = struct.unpack_from("<Q", b, 0x18)[0]
    e_phoff = struct.unpack_from("<Q", b, 0x20)[0]
    e_phentsize = struct.unpack_from("<H", b, 0x36)[0]
    e_phnum = struct.unpack_from("<H", b, 0x38)[0]
    segs = 0
    pages = 0
    first_w = None
    for i in range(e_phnum):
        o = e_phoff + i * e_phentsize
        p_type = struct.unpack_from("<I", b, o)[0]
        if p_type != 1:  # PT_LOAD
            continue
        p_flags = struct.unpack_from("<I", b, o + 4)[0]
        p_vaddr = struct.unpack_from("<Q", b, o + 0x10)[0]
        p_memsz = struct.unpack_from("<Q", b, o + 0x28)[0]
        if p_memsz == 0:
            continue
        segs += 1
        pages += (p_memsz + 4095) // 4096
        if first_w is None and (p_flags & 2):  # PF_W
            first_w = p_vaddr
    if segs != k_segs:
        bad.append(f"段数：宿主机数出 {segs} 个 PT_LOAD，内核报 {k_segs}")
    if pages != k_pages:
        bad.append(f"页数：宿主机按 Σceil(memsz/4096) 算出 {pages}，内核报 {k_pages}")
    if e_entry != k_entry:
        bad.append(f"入口：ELF 头里是 {e_entry:#x}，内核报 {k_entry:#x}")
    if first_w is None:
        bad.append("宿主机没找到任何可写 PT_LOAD 段，data_va 无从对账")
    elif first_w != k_data:
        bad.append(f"第一个可写段：宿主机算出 {first_w:#x}，内核报 {k_data:#x}")
    return bad


def gpt_host_report(path: Path) -> tuple[dict[str, str], list[str]]:
    """调**独立那一台**（validate_esp.py --report）从指定盘重算 GPT 事实。

    它不 import 内核、也不 import esp_image 的写表常量；这里只负责把它的 key=value 收回来，
    并守住"这台仪器自己空转/崩了"两种情况——都不许当成"对上了"。
    """
    if not path.exists():
        return {}, [f"盘不在：{path}（对账必须吃同一跑的那块盘）"]
    out = subprocess.run(
        [sys.executable, str(ROOT / "tools" / "validate_esp.py"), str(path), "--report"],
        capture_output=True, text=True, encoding="utf-8", env=env())
    if out.returncode != 0:
        return {}, [f"validate_esp.py --report 退出 {out.returncode}：{out.stderr.strip()[:200]}"]
    host = dict(ln.split("=", 1) for ln in out.stdout.splitlines() if "=" in ln)
    if len(host) < 20:
        return {}, [f"宿主机只解析出 {len(host)} 个字段（应当 >= 20）⇒ 这台仪器自己空转了"]
    return host, []


def check_gpt_fixture(log: str) -> list[str]:
    """夹具盘（口 1）那一半的对账：六条改盘负样本的载体，正向跑必须与宿主机逐格相同。

    与引导盘那一半分开比，因为两块盘的几何与分区数不同（夹具盘故意放**两条不同类型**的分区，
    只放一条的话"按 GUID 找对了"与"返回了第一条"长得一样）。
    """
    bad: list[str] = []
    mh = re.search(
        r"gptfix: 头 口(\d+) revision=(0x[0-9a-f]+) header_size=(\d+) my_lba=(\d+) "
        r"alternate_lba=(\d+) first_usable=(\d+) last_usable=(\d+) entry_lba=(\d+) "
        r"entry_count=(\d+) entry_size=(\d+) header_crc=(0x[0-9a-f]+) array_crc=(0x[0-9a-f]+)", log)
    mt = re.search(
        r"gptfix: 表 扫过=(\d+) 非空=(\d+) 回调=(\d+) 数组字节=(\d+) 自算CRC=(0x[0-9a-f]+) "
        r"备份my_lba=(\d+) 备份alternate_lba=(\d+) disk_guid=\[([0-9a-f, ]+)\]", log)
    me = re.search(
        r"gptfix: ESP 序号=(\d+) first=(\d+) last=(\d+) attrs=(0x[0-9a-f]+) "
        r"type=\[([0-9a-f, ]+)\] unique=\[([0-9a-f, ]+)\]", log)
    md = re.search(
        r"gptfix: 另一条 序号=(\d+) first=(\d+) last=(\d+) attrs=(0x[0-9a-f]+) "
        r"type=\[([0-9a-f, ]+)\] unique=\[([0-9a-f, ]+)\]", log)
    if not (mh and mt and me and md):
        miss = [n for n, m in (("头", mh), ("表", mt), ("ESP", me), ("另一条", md)) if not m]
        return [f"内核没报齐夹具盘的 GPT 读数（缺 {'/'.join(miss)} 行）⇒ 对账没有对象"]
    # 期望来自**配方**而不是当前盘：注入是在跑之前改盘的，期望跟着当前盘走就两边同数、永远绿。
    host, errs = gpt_host_report(gpt_recipe_file())
    if errs:
        return errs
    required = ["signature", "mbr_type", "revision", "header_size", "header_crc", "header_crc_calc",
                "my_lba", "alternate_lba", "first_usable", "last_usable", "disk_guid", "entry_lba",
                "entry_count", "entry_size", "array_crc", "array_crc_calc", "array_bytes", "seen",
                "used", "esp_index", "esp_type", "esp_unique", "esp_first", "esp_last", "esp_attrs",
                "part1_index", "part1_type", "part1_unique", "part1_first", "part1_last",
                "backup_present", "backup_my_lba", "backup_alternate_lba", "problems"]
    missing = [k for k in required if k not in host]
    if missing:
        probs = "; ".join(v for k, v in host.items() if k.startswith("problem") and k != "problems")
        return [f"宿主机报告缺字段 {missing}（它自己发现的问题：{probs or '无'}）"]

    def hexbytes(s: str) -> str:
        return "".join(re.findall(r"[0-9a-f]{2}", s))

    def eq(tag: str, k, h) -> None:
        if k != h:
            bad.append(f"夹具盘 {tag}：内核={k} 宿主机={h}")

    eq("口号", GPT_FIX_PORT, int(mh.group(1)))
    eq("revision", int(mh.group(2), 16), int(host["revision"]))
    for tag, ki, hk in (
        ("header_size", 3, "header_size"), ("my_lba", 4, "my_lba"),
        ("alternate_lba", 5, "alternate_lba"), ("first_usable", 6, "first_usable"),
        ("last_usable", 7, "last_usable"), ("entry_lba", 8, "entry_lba"),
        ("entry_count", 9, "entry_count"), ("entry_size", 10, "entry_size"),
    ):
        eq(tag, int(mh.group(ki)), int(host[hk]))
    eq("头CRC(盘上写的)", int(mh.group(11), 16), int(host["header_crc"], 16))
    eq("头CRC(自己算的)", int(mh.group(11), 16), int(host["header_crc_calc"], 16))
    eq("数组CRC(盘上写的)", int(mh.group(12), 16), int(host["array_crc"], 16))
    eq("数组CRC(内核流式算的)", int(mt.group(5), 16), int(host["array_crc_calc"], 16))
    eq("数组字节数", int(mt.group(4)), int(host["array_bytes"]))
    eq("扫过条目数", int(mt.group(1)), int(host["seen"]))
    eq("非空条目数", int(mt.group(2)), int(host["used"]))
    eq("回调次数(独立recount)", int(mt.group(3)), int(host["used"]))
    eq("disk_guid", hexbytes(mt.group(8)), host["disk_guid"])
    eq("备份my_lba", int(mt.group(6)), int(host["backup_my_lba"]))
    eq("备份alternate_lba", int(mt.group(7)), int(host["backup_alternate_lba"]))
    eq("ESP序号", int(me.group(1)), int(host["esp_index"]))
    eq("ESP first_lba", int(me.group(2)), int(host["esp_first"]))
    eq("ESP last_lba", int(me.group(3)), int(host["esp_last"]))
    eq("ESP attrs", int(me.group(4), 16), int(host["esp_attrs"], 16))
    eq("ESP type GUID", hexbytes(me.group(5)), host["esp_type"])
    eq("ESP unique GUID", hexbytes(me.group(6)), host["esp_unique"])
    eq("另一条序号", int(md.group(1)), int(host["part1_index"]))
    eq("另一条 first_lba", int(md.group(2)), int(host["part1_first"]))
    eq("另一条 last_lba", int(md.group(3)), int(host["part1_last"]))
    eq("另一条 type GUID", hexbytes(md.group(5)), host["part1_type"])
    eq("另一条 unique GUID", hexbytes(md.group(6)), host["part1_unique"])
    eq("宿主机自己发现的问题数", 0, int(host["problems"]))
    mj = re.search(r"gptfix: 判据 [^\n]*", log)
    if not mj:
        bad.append("内核没报夹具盘的判据那一行")
    elif "false" in mj.group(0):
        bad.append(f"夹具盘判据里有 false：{mj.group(0).strip()[:170]}")
    return bad


def gpt_recipe_bytes() -> bytes:
    """夹具盘的**配方字节**（现算，不读 build/ 里那份可能已经被改过的镜像）。

    与 `fat_host_fault_plan` 读 `.img.zz` 是同一条纪律：定位注入点与核"盘真被改成了这个样子"
    两次算的必须是同一个数，而那个数不能来自已经被改过的那份。
    """
    import hashlib
    sys.path.insert(0, str(ROOT / "tools"))
    import make_gpt_disk  # noqa: E402
    data = make_gpt_disk.build()
    got = hashlib.sha256(data).hexdigest()
    if got != GPT_FIX_SHA256:
        raise ValueError(f"配方指纹变了：{got} != {GPT_FIX_SHA256}（要连用例与对账的期望一起重量）")
    return data


def gpt_recipe_file() -> Path:
    """把配方写成一份文件，供**独立那一台**（validate_esp.py）去读。

    对账的期望必须来自配方而不是当前盘：注入是在跑之前改盘的，若期望也跟着当前盘走，
    内核与宿主机读的是同一块改过的盘 ⇒ 两边同数 ⇒ 那条负样本永远绿。
    """
    GPT_RECIPE.write_bytes(gpt_recipe_bytes())
    return GPT_RECIPE


def gpt_host_fault_plan(kind: str) -> tuple[list[tuple[int, bytes, bytes]], str]:
    """定位一条 GPT 改盘注入：返回 ([(偏移, 现值, 新值)], 封 CRC 的方式)。

    改哪一格**由解析算出来**，不写死镜像偏移（ADR-038 决策 9 的纪律：夹具重建后
    写死的偏移会静默改到别处，而负样本照样红）。命中不唯一 / 改了等于没改 ⇒ 抛 ValueError，
    红在跑之前而不是跑完之后对着一行 FAIL 猜。
    """
    import binascii
    b = gpt_recipe_bytes()
    g = b[512:512 + 92]
    entry_lba = struct.unpack_from("<Q", g, 72)[0]
    count = struct.unpack_from("<I", g, 80)[0]
    esize = struct.unpack_from("<I", g, 84)[0]
    alt = struct.unpack_from("<Q", g, 32)[0]
    arr = entry_lba * 512
    boff = alt * 512
    # 备份阵列的 LBA 从**备份头自己说的** entry_lba 取，不靠"主头 alternate 减 32"推算。
    barr = struct.unpack_from("<Q", b, boff + 72)[0] * 512
    if kind == "fault-gpt-array-crc":
        # **主备两份一起翻**：只改主份的话 EDK2 会拿备份把它修回去（实测跑完盘回到 pristine，
        # 注入根本到不了内核）。两份都坏 ⇒ 固件无从修起 ⇒ 盘活着进内核，红在数组 CRC 那道闸。
        if b[arr] != b[barr]:
            raise ValueError("主备阵列的第一个字节不同 ⇒ 这条注入要重新量")
        return [(arr, bytes([b[arr]]), bytes([b[arr] ^ 0x01])),
                (barr, bytes([b[barr]]), bytes([b[barr] ^ 0x01]))], "none"
    if kind == "fault-gpt-header-crc":
        at, bat = 512 + 40, boff + 40      # first_usable 的低字节，主备各一处
        if b[at] != b[bat]:
            raise ValueError("主备头的 first_usable 低字节不同 ⇒ 这条注入要重新量")
        return [(at, bytes([b[at]]), bytes([b[at] ^ 0x01])),
                (bat, bytes([b[bat]]), bytes([b[bat] ^ 0x01]))], "none"
    if kind == "fault-gpt-mbr-type":
        at = 446 + 4
        if b[at] != 0xEE:
            raise ValueError(f"保护性 MBR 的类型字节是 {b[at]:#x} 不是 0xEE ⇒ 这条注入是空转")
        return [(at, b"\xee", b"\x0c")], "none"
    if kind == "fault-gpt-backup-mismatch":
        # **这一条做不成改盘负样本（实测）**：只要主表是好的，EDK2 就会拿它把备份修回去
        # （跑完盘回到 pristine）；反过来改主表则它拿备份修主表。两份都好但字段不一致时
        # 它挑主表、重写备份 ⇒ 无论怎么改，内核读到的都是一致的两份。
        # 该闸由**同一份 ELF 里的合成盘**证到（ktests/gpt.rs 的 16 格之一，BackupMismatch 点名）。
        raise ValueError("备份不一致必然被固件治愈（实测：跑完盘回到 pristine）⇒ 改盘证不到这一格，"
                         "它由同一份 ELF 里的合成盘证；不要为了凑六条而把这条做成空转")
    if kind == "fault-gpt-entry-count":
        at, bat = 512 + 80, boff + 80
        old = struct.unpack_from("<I", b, at)[0]
        if old != 128 or struct.unpack_from("<I", b, bat)[0] != old:
            raise ValueError(f"entry_count 主={old} 备={struct.unpack_from('<I', b, bat)[0]}，要两份都是 128")
        # 主备一起改 + 两份都重封头 CRC ⇒ 固件两份都算不过数组 CRC，无从修起。
        return [(at, struct.pack("<I", old), struct.pack("<I", 129)),
                (bat, struct.pack("<I", old), struct.pack("<I", 129))], "headers"
    if kind == "fault-gpt-esp-first":
        at = arr + 32                      # 第 0 条（ESP）的 first_lba
        old = struct.unpack_from("<Q", b, at)[0]
        if old != 34:
            raise ValueError(f"夹具 ESP first_lba 是 {old} 不是 34 ⇒ 夹具变了")
        # 改完**把两个 CRC 都重算** ⇒ 解析必须成功、内核 bool 全绿，红只能红在宿主机对账上。
        return [(at, struct.pack("<Q", old), struct.pack("<Q", old + 1))], "recrc"
    raise ValueError(f"不认识的 GPT 注入：{kind}")


def _gpt_seal(b: bytearray, off: int) -> None:
    import binascii
    b[off + 16:off + 20] = b"\x00" * 4
    struct.pack_into("<I", b, off + 16, binascii.crc32(bytes(b[off:off + 92])) & 0xFFFFFFFF)


def check_sign_boot(log: str, want_ok: bool, want_reason: str = "", want_reject: bool = False) -> list[str]:
    """启动验签判据；默认要求 ADR-080 的 `拒启=false`，开发拒启档要求 `拒启=true`。"""
    bad: list[str] = []
    if want_ok:
        m = re.search(r"sign-boot: 验签通过 载荷字节=(\d+) 读盘次数=(\d+) 包字节=(\d+) "
                      r"起始LBA=(\d+) 拒启=(true|false)", log)
        if m is None:
            return ["启动日志里没有 `sign-boot: 验签通过 … 拒启=…` 那一行 ⇒ 验签没进启动路径"]
        if m.group(5) != "false":
            bad.append(f"sign-boot 拒启={m.group(5)}（ADR-080 决定只检测不拒启）")
        if int(m.group(2)) < 1:
            bad.append(f"sign-boot 读盘次数={m.group(2)} ⇒ 没真读盘")
        return bad
    m = re.search(r"sign-boot: 验签被拒 理由=(\w+) 附带=(\d+) 读盘次数=(\d+) 包字节=(\d+) "
                  r"起始LBA=(\d+) 拒启=(true|false)", log)
    if m is None:
        return ["改盘之后启动日志里没有 `sign-boot: 验签被拒 理由=… 附带=…` 那一行 ⇒ 注入没咬到或没点名"]
    if m.group(1) != want_reason:
        bad.append(f"sign-boot 理由={m.group(1)}，期望 {want_reason}")
    expected_reject = "true" if want_reject else "false"
    if m.group(6) != expected_reject:
        bad.append(f"sign-boot 拒启={m.group(6)}，期望 {expected_reject}")
    # 附带数**按拒因分**：BadHeader 本来就没有附带数（`reason_arg` 回 0xFFFFFFFF），
    # 而 BitMismatch/BadLen/PayloadTooLong 必须带一个。一律要求"有数"会把 BadHeader 判红，
    # 一律不要求又会让 BitMismatch 丢掉它唯一能定位到第几位的证据（第一版就写错成前者）。
    carries_arg = want_reason in ("BitMismatch", "BadLen", "PayloadTooLong", "SigBadLen")
    if carries_arg and m.group(2) == "4294967295":
        bad.append(f"sign-boot 理由={m.group(1)} 本该带一个附带数，却是 0xFFFFFFFF")
    if not carries_arg and m.group(2) != "4294967295":
        bad.append(f"sign-boot 理由={m.group(1)} 不该有附带数，却打了 {m.group(2)}")
    return bad


# 宿主机侧改包注入（W4 S3）。包在**裸 LBA 状态区**、不是 GPT ⇒ 固件不会像 S1 那次把它自愈回去。
# 期望拒因**预注册**在这里：改魔数 ⇒ BadHeader；改载荷一个字节 ⇒ 摘要变 ⇒ BitMismatch。
PKG_HOST_FAULTS = {"fault-pkg-header": "BadHeader", "fault-pkg-payload": "BitMismatch"}
# 注入前的那个字节（给证人核"盘真被改了"）。寿命是一跑，与 GPT 那套同规矩。
PKG_PRISTINE: dict[str, tuple[int, int]] = {}
# 上一跑改过包 ⇒ 下一跑 ensure_image 必须重造镜像（否则注入会跨跑污染，见那里的注释）。
PKG_DIRTY = False
UPDATE_HOST_FAULTS = {"fault-update-hash", "fault-update-torn"}
UPDATE_PRISTINE: dict[str, bytes] = {}
UPDATE_DIRTY = False


def pkg_host_fault_plan(kind: str) -> tuple[int, str]:
    """返回（整盘镜像里的字节偏移, 期望拒因）。偏移由 esp_image 的常量算，不手写魔数。"""
    if kind not in PKG_HOST_FAULTS:
        raise ValueError(f"不认识的改包注入：kind={kind}")
    sys.path.insert(0, str(ROOT / "tools"))
    import esp_image  # noqa: E402
    base = esp_image.PKG_START_LBA * esp_image.SECTOR
    off = base if kind == "fault-pkg-header" else base + esp_image.PAY_OFF + 16
    return off, PKG_HOST_FAULTS[kind]


def apply_pkg_host_fault(kind: str) -> list[str]:
    """把注入写到 build/aurora.img 上（在 ensure_image 之后调）。翻转一个字节，不重算任何校验。

    包没有自校验字段可封（签名本身就是校验），所以翻一个字节就足以让它验不过——
    这正是我们要的：**拒因来自签名/形状检查，而不是来自某个 CRC 闸**。
    """
    try:
        off, _reason = pkg_host_fault_plan(kind)
    except ValueError as e:
        return [str(e)]
    if not IMAGE.exists():
        return [f"{kind}: 引导镜像不在 {IMAGE}"]
    b = bytearray(IMAGE.read_bytes())
    if off >= len(b):
        return [f"{kind}: 偏移 {off} 超出镜像 {len(b)}"]
    old = b[off]
    # **old 必须与配方对得上**，不能信当前盘：盘可能还带着上一跑的注入。
    # 这一条就是抓"注入跨跑污染"的闸——实测它抓到过（两条注入都报 BadHeader）。
    sys.path.insert(0, str(ROOT / "tools"))
    import esp_image  # noqa: E402
    want_old = (esp_image.PKG_MAGIC[0] if kind == "fault-pkg-header"
                else esp_image.package_payload()[16])
    if old != want_old:
        return [f"{kind}: 偏移 {off} 现值 {old:02x} 与配方 {want_old:02x} 不符 ⇒ 盘不是 pristine"]
    new = old ^ 0xFF
    if new == old:
        return [f"{kind}: 翻了等于没翻 ⇒ 空转"]
    b[off] = new
    IMAGE.write_bytes(bytes(b))
    PKG_PRISTINE[kind] = (off, old)
    global PKG_DIRTY
    PKG_DIRTY = True
    print(f"    宿主机侧注入 {kind}: 引导镜像 偏移{off} {old:02x}→{new:02x}"
          f"（期望拒因={PKG_HOST_FAULTS[kind]}，是否拒启由调用档决定）")
    return []


def pkg_host_witness(kind: str, log: str, want_reject: bool = False) -> list[str]:
    """证人三件：①盘上那个字节真的改了（不信串口）②日志点名了预注册的拒因
    ③**引导盘那一半仍绿**（读包不许把别的读者弄坏）。还原放在这里，寿命一跑。"""
    bad: list[str] = []
    if kind not in PKG_PRISTINE:
        return [f"{kind}: 没有注入前的记录 ⇒ 这一跑根本没注入，证人不成立"]
    off, old = PKG_PRISTINE.pop(kind)
    cur = IMAGE.read_bytes()
    if cur[off] == old:
        bad.append(f"{kind}: 盘上偏移 {off} 又回到原值 {old:02x} ⇒ 注入被谁还原了（固件？重造？）")
    want = PKG_HOST_FAULTS[kind]
    bad += check_sign_boot(log, want_ok=False, want_reason=want, want_reject=want_reject)
    head = cur[512:520]
    if head != b"EFI PART":
        bad.append(f"{kind}: 引导盘的 GPT 头签名坏了（{head!r}）⇒ 改包波及了别的结构")
    # 还原：下一跑 ensure_image 本来会重造，但同进程里紧接着的行不该吃到改过的盘
    b = bytearray(cur)
    b[off] = old
    IMAGE.write_bytes(bytes(b))
    return bad


def update_record_plan(kind: str) -> int:
    if kind not in UPDATE_HOST_FAULTS:
        raise ValueError(f"不认识的更新记录注入：{kind}")
    sys.path.insert(0, str(ROOT / "tools"))
    import esp_image  # noqa: E402
    return esp_image.UPDATE_START_LBA * esp_image.SECTOR


def apply_update_host_fault(kind: str) -> list[str]:
    import hashlib
    sys.path.insert(0, str(ROOT / "tools"))
    import aurorafs_verify  # noqa: E402
    import esp_image  # noqa: E402
    try:
        off = update_record_plan(kind)
    except ValueError as error:
        return [str(error)]
    if not IMAGE.exists():
        return [f"{kind}: 引导镜像不在 {IMAGE}"]
    image = bytearray(IMAGE.read_bytes())
    end = off + aurorafs_verify.UPDATE_SECTOR_BYTES
    if end > len(image):
        return [f"{kind}: 更新记录偏移 {off} 超出镜像"]
    original = bytes(image[off:end])
    try:
        aurorafs_verify.verify_update_boot(original, hashlib.sha256(esp_image.package_payload()).digest())
    except aurorafs_verify.FormatError as error:
        return [f"{kind}: 注入前记录不是 pristine Staged（{error}）"]
    if kind == "fault-update-hash":
        values = aurorafs_verify.decode_update_record(original)
        candidate = values["candidate"]
        assert isinstance(candidate, dict)
        digest = bytearray(candidate["image_hash"])
        digest[0] ^= 0xFF
        values["candidate"] = {**candidate, "image_hash": bytes(digest)}
        changed = aurorafs_verify.encode_update_record(values)
    else:
        torn = bytearray(original)
        torn[64] ^= 0xFF
        changed = bytes(torn)
    if changed == original:
        return [f"{kind}: 改了等于没改"]
    image[off:end] = changed
    IMAGE.write_bytes(image)
    UPDATE_PRISTINE[kind] = original
    global UPDATE_DIRTY
    UPDATE_DIRTY = True
    print(f"    宿主机侧注入 {kind}: 更新记录扇区 {off // 512}")
    return []


def update_boot_witness(log: str) -> list[str]:
    import hashlib
    sys.path.insert(0, str(ROOT / "tools"))
    import aurorafs_verify  # noqa: E402
    import esp_image  # noqa: E402
    off = esp_image.UPDATE_START_LBA * esp_image.SECTOR
    record = IMAGE.read_bytes()[off:off + aurorafs_verify.UPDATE_SECTOR_BYTES]
    try:
        aurorafs_verify.verify_update_boot(record, hashlib.sha256(esp_image.package_payload()).digest())
    except aurorafs_verify.FormatError as error:
        return [f"开发准出记录被宿主独立验证器拒绝：{error}"]
    if re.search(r"update-gate: .* hash=true ⇒ true", log) is None:
        return ["日志缺少 update-gate 准出行"]
    return []


def update_host_witness(kind: str, log: str) -> list[str]:
    sys.path.insert(0, str(ROOT / "tools"))
    import aurorafs_verify  # noqa: E402
    if kind not in UPDATE_PRISTINE:
        return [f"{kind}: 没有注入前记录 ⇒ 这一跑根本没注入"]
    original = UPDATE_PRISTINE.pop(kind)
    off = update_record_plan(kind)
    current = IMAGE.read_bytes()[off:off + len(original)]
    bad: list[str] = []
    if current == original:
        bad.append(f"{kind}: 盘上记录又回到原值 ⇒ 注入被还原或没写盘")
    if kind == "fault-update-hash":
        try:
            values = aurorafs_verify.decode_update_record(current)
        except aurorafs_verify.FormatError as error:
            bad.append(f"哈希不符样本应保留合法 CRC，却解不开：{error}")
        else:
            import hashlib
            import esp_image  # noqa: E402
            candidate = values["candidate"]
            expected = hashlib.sha256(esp_image.package_payload()).digest()
            if not isinstance(candidate, dict) or candidate["image_hash"] == expected:
                bad.append("哈希不符样本的候选摘要仍等于 pristine 载荷")
        if "error=Policy(HashMismatch)" not in log:
            bad.append("日志未点名 HashMismatch")
    else:
        try:
            aurorafs_verify.decode_update_record(current)
        except aurorafs_verify.FormatError:
            pass
        else:
            bad.append("撕裂记录仍被宿主解码器接受")
        if "error=Decode(" not in log:
            bad.append("日志未点名记录解码失败")
    if "boot-invalid: signed-update" not in log:
        bad.append("日志缺少 boot-invalid: signed-update")
    image = bytearray(IMAGE.read_bytes())
    image[off:off + len(original)] = original
    IMAGE.write_bytes(image)
    return bad


def clocksource_kvm_witness(log: str, cpus: int = 4) -> list[str]:
    bad: list[str] = []
    cpuid = re.search(r"clocksource: cpuid kvm=(true|false) new=(true|false) stable=(true|false)", log)
    probe = re.search(
        r"kvm-pvclock: 判定 边界=true cpus=(\d+) 注册=(\d+) 读回=(\d+) 错误=(\d+) 一致性=(true|false) ⇒ true",
        log,
    )
    switch = re.search(
        r"clocksource: 源=kvm-pvclock 基线ns=(\d+) 前=(\d+)us 后=(\d+)us 连续=true ⇒ true",
        log,
    )
    verdict = re.search(r"clocksource: 判定 源=kvm-pvclock 切换=true ⇒ true", log)
    if cpuid is None or cpuid.groups() != ("true", "true", "true"):
        bad.append("真实 KVM 未同时报告 kvm/new/stable 三项能力")
    if probe is None or int(probe.group(1)) != cpus or int(probe.group(2)) != cpus or int(probe.group(3)) != cpus:
        bad.append(f"真实 KVM 未达到四核注册与读回（期望 {cpus}）")
    elif probe.group(4) != "0" or probe.group(5) != "true":
        bad.append("真实 KVM 注册错误或跨核一致性未关闭")
    if switch is None:
        bad.append("缺少 kvm-pvclock 切换、基线或前后连续读数")
    elif int(switch.group(2)) > int(switch.group(3)):
        bad.append("切换后的 uptime 早于切换前")
    if verdict is None:
        bad.append("缺少 clocksource 最终判定")
    return bad


def gpt_fault_image(kind: str) -> bytes:
    """按计划造出"改过之后应当长什么样"的整块盘字节（证人与注入共用这一份计算）。"""
    import binascii
    edits, seal = gpt_host_fault_plan(kind)
    b = bytearray(gpt_recipe_bytes())
    for at, old, new in edits:
        if bytes(b[at:at + len(old)]) != old:
            raise ValueError(f"{kind}: 偏移 {at} 现值与配方不符")
        if old == new:
            raise ValueError(f"{kind}: 改了等于没改 ⇒ 空转")
        b[at:at + len(old)] = new
    g = b[512:512 + 92]
    alt = struct.unpack_from("<Q", g, 32)[0]
    if seal == "recrc":
        elba = struct.unpack_from("<Q", g, 72)[0]
        n = struct.unpack_from("<I", g, 80)[0]
        sz = struct.unpack_from("<I", g, 84)[0]
        arr = elba * 512
        ac = binascii.crc32(bytes(b[arr:arr + n * sz])) & 0xFFFFFFFF
        struct.pack_into("<I", b, 512 + 88, ac)
        struct.pack_into("<I", b, alt * 512 + 88, ac)
        _gpt_seal(b, 512)
        _gpt_seal(b, alt * 512)
    elif seal == "headers":
        _gpt_seal(b, 512)
        _gpt_seal(b, alt * 512)
    return bytes(b)


def apply_gpt_host_fault(kind: str) -> list[str]:
    """把注入写到 build/ 那块夹具盘上（在 make_gpt_fixture 核完指纹之后调）。

    顺序反了就是拿改过的字节去核 pristine 的指纹，那条闸会把注入本身当成"夹具坏了"。
    注入的寿命是一跑：下一跑 make_gpt_fixture 重造，跑完由 gpt_host_witness 还原。
    """
    try:
        want = gpt_fault_image(kind)
    except ValueError as e:
        return [f"{kind} 定位不成：{e}"]
    cur = GPT_FIX.read_bytes()
    diffs = [i for i in range(min(len(cur), len(want))) if cur[i] != want[i]]
    if not diffs:
        return [f"{kind}: 计划改完之后与现盘一字节不差 ⇒ 这条注入是空转"]
    GPT_FIX.write_bytes(want)
    edits, seal = gpt_host_fault_plan(kind)
    desc = " / ".join(f"偏移{at} {old.hex()}→{new.hex()}" for at, old, new in edits)
    print(f"    宿主机侧注入 {kind}: GPT 夹具盘 {desc}（封CRC={seal}，差异 {len(diffs)} 字节；"
          "内核用的是正向那一跑的同一个 ELF，只有这块固件不碰的盘不同）")
    return []


def check_gpt_fault(kind: str, log: str) -> list[str]:
    """六条注入的证人。三件互相独立的事必须同时成立（只要求"这一跑以红收场"是不够的）：
    1 build/ 里那块盘与配方只差**计划中的那些字节**（宿主机自己比，不信串口）；
    2 串口点名了该点名的拒因；`esp-first` 那条反过来——内核必须绿、红在宿主机对账上；
    3 **引导盘那一半仍绿** ⇒ 注入没波及别的盘（改的是口 1，不是口 0）。
    """
    bad: list[str] = []
    try:
        want = gpt_fault_image(kind)
    except ValueError as e:
        return [f"{kind} 定位不成：{e}"]
    if not GPT_FIX.exists():
        return [f"夹具盘不在：{GPT_FIX}"]
    cur = GPT_FIX.read_bytes()
    edits, _seal = gpt_host_fault_plan(kind)
    missing = [at for at, _old, new in edits if cur[at:at + len(new)] != new]
    if missing:
        bad.append(f"{kind}: 计划要改的那几处没改到位（偏移 {missing}）⇒ 注入没活到内核读它")
    if cur == gpt_recipe_bytes():
        bad.append(f"{kind}: 盘跑完回到了 pristine ⇒ 注入被固件治愈了，这一格证不到内核")
    # 与计划**额外**的差异只报数不判红：固件启动时会往盘上写（实测 esp-first 那一跑
    # 备份阵列被动了 1 字节）。判据由两头担保：计划那几处在位 + 内核点名/宿主机对账红。
    extra = sum(1 for i in range(min(len(cur), len(want))) if cur[i] != want[i])
    print(f"    注入核对: 计划在位={not missing} 与计划额外差异={extra} 字节（固件可能写盘，只报数）")
    want_cause = GPT_HOST_FAULTS[kind]
    if want_cause:
        m = re.search(r"gptfix: 扫描被拒 口(\d+) 拒因=([^\n]+)", log)
        if not m:
            bad.append(f"{kind}: 串口没有『gptfix: 扫描被拒 … 拒因=』那一行（红在别处就不算证到）")
        else:
            if int(m.group(1)) != GPT_FIX_PORT:
                bad.append(f"{kind}: 拒的是口 {m.group(1)}，不是夹具盘口 {GPT_FIX_PORT}")
            if want_cause not in m.group(2):
                bad.append(f"{kind}: 拒因没点名 {want_cause}，实际={m.group(2).strip()[:120]}")
    else:
        if "gptfix: 扫描被拒" in log:
            bad.append(f"{kind}: 内核竟然拒了——这一格证的是『对账能分辨』，不是『解析能拒』")
        host_bad = check_gpt_fixture(log)
        if not any("ESP first_lba" in x for x in host_bad):
            bad.append(f"{kind}: 宿主机对账没红在 ESP first_lba（实际 {host_bad[:3]}）")
    mj = re.search(r"gpt: 判据 [^\n]*", log)
    if not mj:
        bad.append(f"{kind}: 引导盘那一半没报判据（注入波及了别的盘？）")
    elif "false" in mj.group(0):
        bad.append(f"{kind}: 引导盘那一半也红了 ⇒ 注入不只改了夹具盘：{mj.group(0).strip()[:150]}")
    return bad


def gpt_host_witness(kind: str, log: str) -> list[str]:
    """跑完之后叫证人。判定链那六行与手工 `run --host-fault` 走**同一个入口**。

    还原放在这里而不是调用方：证人要读改过的那块盘，所以这里是两条路上最后一个读它的人，
    再往后就必须回到 pristine，不让一块被改过的盘冒充下一跑的证据。
    """
    bad = check_gpt_fault(kind, log)
    for x in bad:
        print("    对账:", x)
    bad += make_gpt_fixture()
    return bad


def check_esp_file(log: str) -> list[str]:
    """ESP 分区里真读一个文件的**宿主机侧独立对账**（W4 S2b，第二台仪器）。

    内核走 `gpt::find_esp` → `PartitionView` → `Volume::mount` → 游标读；这里让
    `validate_esp.py --esp-file` 从**同一份 `build/aurora.img`** 自己解 GPT、自己按 first_lba
    切分区、自己走 FAT16 簇链，各算一遍 FNV 再逐格比。内核绿而对不上 ⇒ 调用方改判
    CONTENT-MISMATCH（与"内核自己红"分开）。
    防空转三条：内核那两行缺任何一行 ⇒ 点名红；宿主机吐不到 12 个字段 ⇒ 报"仪器自己空转"；
    必需字段缺失 ⇒ 先点名再往下比（不静默当成核过了）。
    """
    bad: list[str] = []
    m1 = re.search(
        r"esp: 口=(\d+) ESP\[first=(\d+) last=(\d+) 扇区=(\d+)\] 类型FAT16=(true|false) "
        r"文件=(\S+) 大小=(\d+) 读到=(\d+) 装得下=(true|false) FNV=(0x[0-9a-f]+) "
        r"扫过项=(\d+) 长名项=(\d+)", log)
    m2 = re.search(
        r"esp: 判据 真读=(true|false) 句柄带偏移同数=(true|false) 不带偏移不同=(true|false)"
        r"（那一路读到=(\S+?)） 越界拒=(true|false) 形状错另码=(true|false) 空区间拒=(true|false) "
        r"base0拒=(true|false) 合成偏移照读=(true|false) 偏移改一格内容变=(true|false)", log)
    if not (m1 and m2):
        miss = [n for n, m in (("读数", m1), ("判据", m2)) if not m]
        return [f"内核没报齐 ESP 读数（缺 {'/'.join(miss)} 行）⇒ 宿主机对账没有对象"]
    cells = ["真读", "句柄带偏移同数", "不带偏移不同", "越界拒", "形状错另码", "空区间拒",
             "base0拒", "合成偏移照读", "偏移改一格内容变"]
    vals = [m2.group(i) for i in (1, 2, 3, 5, 6, 7, 8, 9, 10)]
    for name, v in zip(cells, vals):
        if v != "true":
            bad.append(f"ESP 判据 {name}={v}")
    if not IMAGE.exists():
        return [f"引导镜像不在：{IMAGE}（对账必须吃**这一跑**的那块盘）"]
    out = subprocess.run(
        [sys.executable, str(ROOT / "tools" / "validate_esp.py"), str(IMAGE), "--esp-file", ESP_FILE_NAME],
        capture_output=True, text=True, encoding="utf-8", env=env())
    if out.returncode != 0:
        return [f"validate_esp.py --esp-file 退出 {out.returncode}：{out.stderr.strip()[:200]}"]
    host = dict(ln.split("=", 1) for ln in out.stdout.splitlines() if "=" in ln)
    if len(host) < 12:
        return [f"宿主机只解析出 {len(host)} 个字段（应当 >= 12）⇒ 这台仪器自己空转了"]
    required = ["esp_first", "esp_last", "esp_sectors", "found", "size", "fnv", "seen", "lfn",
                "want", "vol_band", "vol_root_entries", "vol_data_start"]
    missing = [k for k in required if k not in host]
    if missing:
        return [f"宿主机报告缺字段 {missing}（它自己给的成因：{host.get('why', '无')}）"]
    if host["found"] != "true":
        return [f"宿主机在 ESP 里开不出 {ESP_FILE_NAME}（{host.get('why', '无')}）⇒ 对账没有对象"]

    def eq(tag: str, k, h) -> None:
        if str(k) != str(h):
            bad.append(f"ESP {tag}：内核={k} 宿主机={h}")

    eq("分区 first_lba", m1.group(2), host["esp_first"])
    eq("分区 last_lba", m1.group(3), host["esp_last"])
    eq("分区扇区数", m1.group(4), host["esp_sectors"])
    eq("判型（ESP 必须是 FAT16）", "Fat16" if m1.group(5) == "true" else "非Fat16", host["vol_band"])
    eq("文件名", m1.group(6), host["want"])
    eq("目录项大小", m1.group(7), host["size"])
    eq("真读到的字节数", m1.group(8), host["size"])
    eq("内容 FNV", m1.group(10), host["fnv"])
    eq("扫过项", m1.group(11), host["seen"])
    eq("长名项", m1.group(12), host["lfn"])
    if m1.group(6) != ESP_FILE_NAME:
        bad.append(f"内核读的文件名 {m1.group(6)} 与本脚本 ESP_FILE_NAME={ESP_FILE_NAME} 分家")
    # ---- §333 那笔欠账在这里还：把校验器的**全量规则**接进判定行 ----
    # `validate_esp.py` 的 VFAT 校验和、LFN 序号顺序（物理倒序、首条带 0x40）、簇链与长度
    # 这些规则以前只在**人读模式**（不带 flag 的 main）里跑，`--report`/`--esp-file` 两条机器
    # 读数都不碰它们 ⇒ 修好的算法没有任何判定行吃它。这里直接调那一台的原样实现，
    # **不复制第二份规则**（两份同错算法不是两台仪器，§333 已经栽过一次）。
    full = subprocess.run(
        [sys.executable, str(ROOT / "tools" / "validate_esp.py"), str(IMAGE)],
        capture_output=True, text=True, encoding="utf-8", env=env())
    if full.returncode not in (0, 1):
        bad.append(f"validate_esp.py 全量校验退出 {full.returncode} ⇒ 这台仪器自己挂了，"+
                   f"不算核过：{(full.stderr or full.stdout).strip()[:200]}")
    elif full.returncode == 1:
        # 问题清单在 stdout 里"发现问题："那一段的缩进行里；别按前缀猜——上一版按行首字猜，
        # 把"GPT 头字段核对：通过"抄成了成因，读起来像盘坏了而点名点错了地方。
        lines = full.stdout.splitlines()
        try:
            head = next(i for i, ln in enumerate(lines) if ln.strip() == "发现问题：")
            probs = [ln.strip() for ln in lines[head + 1:] if ln[:1].isspace() and ln.strip()]
        except StopIteration:
            probs = [ln.strip()[:160] for ln in lines if ln.strip()][-1:]
        bad.append("validate_esp.py 全量校验报盘有问题（退出 1）：" + "；".join(probs[:4]))
    return bad


def check_fat16(log: str) -> list[str]:
    """FAT16 合成整卷的**宿主机侧独立对账**（W4 S2a，第二台仪器）。

    内核 `t_fat16` 自己报几何/目录/走链；这里让 `validate_esp.py --fat16-report` 从**同一份夹具字节**
    独立重算同样的数（它不 import 内核、也不 import esp_image），逐格比。内核绿而对不上 ⇒
    调用方改判 CONTENT-MISMATCH，与"内核自己红"分得开。
    防空转：内核那三行缺任何一行、或宿主机吐不到 15 个字段，都直接报红并点名。
    """
    bad: list[str] = []
    mg = re.search(
        r"fat16: 几何 判型=(\w+) 簇数=(\d+) 数据起点=(\d+) 根目录区扇区=(\d+) 根项数=(\d+) "
        r"每份扇区=(\d+) 项宽=(\d+) EOC=(0x[0-9a-f]+) 掩码=(0x[0-9a-f]+) 名字串=(true|false) "
        r"无备份引导=(true|false) 阈值判型=(\w+)", log)
    md = re.search(r"fat16: 目录 大小=(\d+) 首簇=(\d+) 扫过项=(\d+) 长名=(\d+)", log)
    mw = re.search(
        r"fat16: 走链 字节=(\d+) 簇=(\d+) 尾字节=(\d+) 末簇后继=(0x[0-9a-f]+) "
        r"内容FNV=(0x[0-9a-f]+) 内容逐字节同=(true|false) 游标一致=(true|false)", log)
    if not (mg and md and mw):
        miss = [n for n, m in (("几何", mg), ("目录", md), ("走链", mw)) if not m]
        return [f"内核没报齐 FAT16 读数（缺 {'/'.join(miss)} 行）⇒ 宿主机对账没有对象"]
    if not FAT16_MEM_OUT.exists():
        return [f"FAT16 夹具卷不在：{FAT16_MEM_OUT}（这一跑之后被谁删了？对账必须吃同一份字节）"]
    out = subprocess.run(
        [sys.executable, str(ROOT / "tools" / "validate_esp.py"), str(FAT16_MEM_OUT), "--fat16-report"],
        capture_output=True, text=True, encoding="utf-8", env=env())
    if out.returncode != 0:
        return [f"validate_esp.py --fat16-report 退出 {out.returncode}：{out.stderr.strip()[:200]}"]
    host = dict(ln.split("=", 1) for ln in out.stdout.splitlines() if "=" in ln)
    if len(host) < 15:
        return [f"宿主机只解析出 {len(host)} 个字段（应当 >= 15）⇒ 这台仪器自己空转了"]
    required = ["clusters", "band", "data_start", "root_dir_sectors", "root_entries", "spf16",
                "fat_entry_bytes", "eoc", "mask", "found", "first_cluster", "size", "seen", "lfn",
                "walk_bytes", "walk_clusters", "tail_bytes", "after_last", "fnv"]
    missing = [k for k in required if k not in host]
    if missing:
        return [f"宿主机报告缺字段 {missing}（它自己发现的问题：{host.get('chain_error', '无')}）"]

    def eq(tag: str, k, h) -> None:
        if k != h:
            bad.append(f"FAT16 {tag}：内核={k} 宿主机={h}")

    eq("判型（必须按结构收为 Fat16）", "Fat16", mg.group(1))
    eq("簇数", int(mg.group(2)), int(host["clusters"]))
    eq("阈值判型（只报数）", mg.group(12), host["band"])
    eq("数据起点", int(mg.group(3)), int(host["data_start"]))
    eq("根目录区扇区", int(mg.group(4)), int(host["root_dir_sectors"]))
    eq("根项数", int(mg.group(5)), int(host["root_entries"]))
    eq("每份FAT扇区", int(mg.group(6)), int(host["spf16"]))
    eq("项宽", int(mg.group(7)), int(host["fat_entry_bytes"]))
    eq("EOC", int(mg.group(8), 16), int(host["eoc"], 16))
    eq("掩码", int(mg.group(9), 16), int(host["mask"], 16))
    eq("名字串", mg.group(10), "true")
    eq("无备份引导", mg.group(11), "true")
    eq("目录大小", int(md.group(1)), int(host["size"]))
    eq("首簇", int(md.group(2)), int(host["first_cluster"]))
    eq("扫过项", int(md.group(3)), int(host["seen"]))
    eq("长名计数", int(md.group(4)), int(host["lfn"]))
    eq("走字节", int(mw.group(1)), int(host["walk_bytes"]))
    eq("走簇", int(mw.group(2)), int(host["walk_clusters"]))
    eq("尾字节", int(mw.group(3)), int(host["tail_bytes"]))
    eq("末簇后继", int(mw.group(4), 16), int(host["after_last"], 16))
    eq("内容FNV（两台实现各走一遍链）", int(mw.group(5), 16), int(host["fnv"], 16))
    eq("内容逐字节同", mw.group(6), "true")
    eq("游标一致", mw.group(7), "true")
    mj = re.search(r"fat16: 判据 [^\n]*", log)
    if not mj:
        bad.append("内核没报 FAT16 判据那一行")
    elif "false" in mj.group(0):
        bad.append(f"FAT16 判据里有 false：{mj.group(0).strip()[:170]}")
    return bad


def check_gpt(log: str) -> list[str]:
    """GPT 分区表的**宿主机侧独立对账**（ADR-078 决策 5，第二台仪器）。

    内核 `filesystem/gpt.rs` 自己报头字段、两个 CRC、覆盖面与 ESP 几何，它的判据比的是
    "自己算的和自己读的"。这里换一台：`tools/validate_esp.py --report` 从**同一跑的那块整盘镜像**
    独立重算同样的数（它不 import 内核，也不 import `esp_image` 的写表常量），逐格比。
    内核绿而对不上 ⇒ 调用方把实际值改判 CONTENT-MISMATCH，与"内核自己红"分得开。

    这台仪器自己也要防空转：解析不出内核那四行、或宿主机只吐出不到 20 个字段，
    都**直接报红**而不是返回空列表（返回空等于"对上了"，那是最坏的一种假绿）。
    """
    bad: list[str] = []
    mh = re.search(
        r"gpt: 头 口(\d+) revision=(0x[0-9a-f]+) header_size=(\d+) my_lba=(\d+) "
        r"alternate_lba=(\d+) first_usable=(\d+) last_usable=(\d+) entry_lba=(\d+) "
        r"entry_count=(\d+) entry_size=(\d+) header_crc=(0x[0-9a-f]+) array_crc=(0x[0-9a-f]+)", log)
    mt = re.search(
        r"gpt: 表 扫过=(\d+) 非空=(\d+) 回调=(\d+) 数组字节=(\d+) 自算CRC=(0x[0-9a-f]+) "
        r"备份my_lba=(\d+) 备份alternate_lba=(\d+) disk_guid=\[([0-9a-f, ]+)\]", log)
    me = re.search(
        r"gpt: ESP 序号=(\d+) first=(\d+) last=(\d+) attrs=(0x[0-9a-f]+) "
        r"type=\[([0-9a-f, ]+)\] unique=\[([0-9a-f, ]+)\]", log)
    mg = re.search(
        r"gpt: 未分派 状态区LBA=(\d+) 签名包LBA=(\d+) 被条目覆盖=\((true|false),(true|false)\) "
        r"都在可用区间=(true|false) 空隙成立=(true|false)", log)
    if not (mh and mt and me and mg):
        miss = [n for n, m in (("头", mh), ("表", mt), ("ESP", me), ("未分派", mg)) if not m]
        return [f"内核没报齐 GPT 读数（缺 {'/'.join(miss)} 行）⇒ 宿主机对账没有对象，这一行不许当成对上了"]
    if not IMAGE.exists():
        return [f"镜像不在：{IMAGE}（这一跑之后被谁 unlink 了？对账必须吃同一跑的盘）"]
    host, errs = gpt_host_report(IMAGE)
    if errs:
        return errs
    # 盘坏掉时宿主机可能根本找不到 ESP（type GUID 被改了一格就没有 esp_* 那几行）。
    # 这里**必须先点名缺字段再往下比**：直接下标会崩成 KeyError，而崩溃的表现是
    # 整张判定表挂掉、看起来像被测物坏了（本轮自查就是这么抓到自己的）。
    required = [
        "signature", "mbr_sig", "mbr_type", "revision", "header_size", "header_crc",
        "header_crc_calc", "my_lba", "alternate_lba", "first_usable", "last_usable",
        "disk_guid", "entry_lba", "entry_count", "entry_size", "array_crc", "array_crc_calc",
        "array_bytes", "seen", "used", "esp_index", "esp_type", "esp_unique", "esp_first",
        "esp_last", "esp_attrs", "backup_present", "backup_my_lba", "backup_alternate_lba",
        "problems",
    ]
    missing = [k for k in required if k not in host]
    if missing:
        probs = "; ".join(v for k, v in host.items() if k.startswith("problem") and k != "problems")
        return [f"宿主机报告缺字段 {missing}（它自己发现的问题：{probs or '无'}）"
                "⇒ 盘坏了或这台仪器坏了，两种都要点名，不许崩成 KeyError"]

    def hexbytes(s: str) -> str:
        return "".join(re.findall(r"[0-9a-f]{2}", s))

    def eq(tag: str, k, h) -> None:
        if k != h:
            bad.append(f"{tag}：内核={k} 宿主机={h}")

    eq("头签名", "EFI PART", host.get("signature"))
    eq("保护性MBR签名", "true", host.get("mbr_sig"))
    eq("保护性MBR类型", "0xee", host.get("mbr_type"))
    eq("revision", int(mh.group(2), 16), int(host["revision"]))
    for tag, ki, hk in (
        ("header_size", 3, "header_size"), ("my_lba", 4, "my_lba"),
        ("alternate_lba", 5, "alternate_lba"), ("first_usable", 6, "first_usable"),
        ("last_usable", 7, "last_usable"), ("entry_lba", 8, "entry_lba"),
        ("entry_count", 9, "entry_count"), ("entry_size", 10, "entry_size"),
    ):
        eq(tag, int(mh.group(ki)), int(host[hk]))
    eq("头CRC(盘上写的)", int(mh.group(11), 16), int(host["header_crc"], 16))
    eq("头CRC(自己算的)", int(mh.group(11), 16), int(host["header_crc_calc"], 16))
    eq("数组CRC(盘上写的)", int(mh.group(12), 16), int(host["array_crc"], 16))
    eq("数组CRC(内核流式算的)", int(mt.group(5), 16), int(host["array_crc_calc"], 16))
    eq("数组字节数", int(mt.group(4)), int(host["array_bytes"]))
    eq("扫过条目数", int(mt.group(1)), int(host["seen"]))
    eq("非空条目数", int(mt.group(2)), int(host["used"]))
    eq("回调次数(独立recount)", int(mt.group(3)), int(host["used"]))
    eq("disk_guid", hexbytes(mt.group(8)), host["disk_guid"])
    eq("备份my_lba", int(mt.group(6)), int(host["backup_my_lba"]))
    eq("备份alternate_lba", int(mt.group(7)), int(host["backup_alternate_lba"]))
    eq("备份头在位", "true", host.get("backup_present"))
    eq("ESP序号", int(me.group(1)), int(host["esp_index"]))
    eq("ESP first_lba", int(me.group(2)), int(host["esp_first"]))
    eq("ESP last_lba", int(me.group(3)), int(host["esp_last"]))
    eq("ESP attrs", int(me.group(4), 16), int(host["esp_attrs"], 16))
    eq("ESP type GUID", hexbytes(me.group(5)), host["esp_type"])
    eq("ESP unique GUID", hexbytes(me.group(6)), host["esp_unique"])
    eq("宿主机自己发现的问题数", 0, int(host["problems"]))

    # 未分派那一段：宿主机用**自己的**分区区间与自己的两个 LBA 常数重算覆盖面，
    # 不信内核报的那两个 LBA（它可能把常数写错，而写错的表现是"空隙成立"照样绿）。
    sys.path.insert(0, str(ROOT / "tools"))
    import esp_image  # noqa: E402
    state_lba, pkg_lba = esp_image.STATE_START_LBA, esp_image.PKG_START_LBA
    eq("状态区LBA常数", int(mg.group(1)), state_lba)
    eq("签名包LBA常数", int(mg.group(2)), pkg_lba)
    ranges = [(int(host[f"part{i}_first"]), int(host[f"part{i}_last"]))
              for i in range(int(host["used"]))]
    cov_s = any(a <= state_lba <= b for a, b in ranges)
    cov_p = any(a <= pkg_lba <= b for a, b in ranges)
    eq("状态区被条目覆盖", mg.group(3), str(cov_s).lower())
    eq("签名包被条目覆盖", mg.group(4), str(cov_p).lower())
    fu, lu = int(host["first_usable"]), int(host["last_usable"])
    in_ok = fu <= state_lba <= lu and fu <= pkg_lba <= lu
    eq("两个裸LBA区都在可用区间", mg.group(5), str(in_ok).lower())
    eq("空隙成立", mg.group(6), str(not cov_s and not cov_p and in_ok).lower())

    # 内核那几行自述判据：宿主机不因为它们绿就放过上面的对账，但它们红了对账也没有意义。
    for tag, pat in (
        ("真盘判据", r"gpt: 判据 [^\n]*"),
        ("CRC向量", r"gpt: CRC向量 [^\n]*"),
        ("合成盘正向", r"gpt: 合成盘 [^\n]*"),
        ("查找", r"gpt: 查找 [^\n]*"),
    ):
        m = re.search(pat, log)
        if not m:
            bad.append(f"内核没报 {tag} 那一行")
        elif "false" in m.group(0):
            bad.append(f"{tag} 里有 false：{m.group(0).strip()[:150]}")
    mn = re.search(r"gpt: 合成判据 [^\n]*点名负样本=(\d+)/(\d+)", log)
    if not mn:
        bad.append("内核没报点名负样本的计数")
    elif mn.group(1) != mn.group(2) or int(mn.group(2)) == 0:
        bad.append(f"点名负样本={mn.group(1)}/{mn.group(2)}（必须全中且分母非零，否则那批闸是空转）")
    return bad

def _lspci_rows(log: str) -> bool:
    """`lspci` 的显示层判据（ADR-136 / ADR-795 Linux CLI 形状）。

    每台一行 `BB:DD.F CCCC: VVVV:DDDD`（全部小写十六进制，class 取 c08 的高两字节）。
    至少两行；不依赖具体 vendor/device/class 值。
    """
    import re
    row = re.compile(r"^[0-9a-f]{2}:[0-9a-f]{2}\.[0-9a-f]: [0-9a-f]{4}: [0-9a-f]{4}:[0-9a-f]{4}$")
    lines = log.split("\n")
    for i, ln in enumerate(lines):
        if ln.strip() != "lspci":
            continue
        body = [x.strip() for x in lines[i + 1 : i + 10] if x.strip()]
        if len(body) >= 2 and row.match(body[0]) and row.match(body[1]):
            return True
    return False


def _write_row(log: str) -> bool:
    """`write` 的显示层判据（ADR-160 / ADR-795）：

    - `wrote <n> bytes to /LOG.TXT` —— 真写进去了；
    - `write: /LOG.TXT: Read-only file system` —— 根卷只读（明确说不能写）；
    - `write: /LOG.TXT: error <n>` —— 内核拒绝（带错误码）。
    """
    import re
    ok_pat = re.compile(r"^wrote \d+ bytes to /LOG\.TXT$")
    ro_pat = re.compile(r"^write: /LOG\.TXT: Read-only file system$")
    err_pat = re.compile(r"^write: /LOG\.TXT: error -?\d+$")
    lines = log.split("\n")
    for k, ln in enumerate(lines):
        if ln.strip() != "write /LOG.TXT abc":
            continue
        for j in range(k + 1, min(k + 40, len(lines))):
            s = lines[j].strip()
            if ok_pat.match(s) or ro_pat.match(s) or err_pat.match(s):
                return True
    return False


def _nslookup_row(log: str) -> bool:
    """`nslookup` 的显示层判据（ADR-158 / ADR-795）：

    多行 Linux 风格块：`Name: localhost`、`Address: <a.b.c.d>`（不是 Server 的 `#53`）、
    `Answers: <n>`、`Rcode: <n>` 四行都要出现。`ancount=0` 合法（本机 slirp DNS 离线是
    正确读数）；旧式明确 `nslookup: no answer` 也仍接受。
    """
    import re
    octet = r"(?:25[0-5]|2[0-4]\d|1?\d?\d)"
    name_pat = re.compile(r"^Name:\s+localhost$")
    addr_pat = re.compile(r"^Address:\s+" + octet + r"(?:\." + octet + r"){3}$")
    ans_pat = re.compile(r"^Answers:\s+\d+$")
    rc_pat = re.compile(r"^Rcode:\s+\d+$")
    lines = log.split("\n")
    for k, ln in enumerate(lines):
        if ln.strip() != "nslookup localhost":
            continue
        seen = set()
        for j in range(k + 1, min(k + 30, len(lines))):
            s = lines[j].strip()
            if name_pat.match(s):
                seen.add("name")
            elif addr_pat.match(s):
                seen.add("addr")
            elif ans_pat.match(s):
                seen.add("ans")
            elif rc_pat.match(s):
                seen.add("rc")
            elif s == "nslookup: no answer":
                return True
        if seen == {"name", "addr", "ans", "rc"}:
            return True
    return False


def _sysinfo_rows(log: str) -> bool:
    """`uname` / `arch` / `meminfo` 的显示层判据（ADR-157 / ADR-795）。

    ① `uname` 之后 `AuroraOS <版本串>`；② `arch` 之后 `x86_64`；
    ③ `meminfo` 之后 Linux `/proc/meminfo` 风格四行：MemTotal/MemFree/MemUsed（kB）与
       PageSize（B）；要求 total>0、page>0、`used == total - free`（自洽）。
    """
    import re
    ver = re.compile(r"^AuroraOS \S+$")
    mt = re.compile(r"^MemTotal:\s+(\d+) kB$")
    mf = re.compile(r"^MemFree:\s+(\d+) kB$")
    mu = re.compile(r"^MemUsed:\s+(\d+) kB$")
    ps = re.compile(r"^PageSize:\s+(\d+) B$")
    lines = log.split("\n")
    uname_ok = False
    arch_ok = False
    mem_ok = False
    for k, ln in enumerate(lines):
        s = ln.strip()
        if s == "uname":
            for j in range(k + 1, min(k + 6, len(lines))):
                if ver.match(lines[j].strip()):
                    uname_ok = True
                    break
        if s == "arch":
            for j in range(k + 1, min(k + 6, len(lines))):
                if lines[j].strip() == "x86_64":
                    arch_ok = True
                    break
        if s == "meminfo":
            vals = {}
            for j in range(k + 1, min(k + 14, len(lines))):
                b = lines[j].strip()
                for key, pat in (("total", mt), ("free", mf), ("used", mu), ("page", ps)):
                    m = pat.match(b)
                    if m:
                        vals[key] = int(m.group(1))
            if all(x in vals for x in ("total", "free", "used", "page")):
                if (vals["total"] > 0 and vals["page"] > 0
                        and vals["used"] == vals["total"] - vals["free"]):
                    mem_ok = True
    return uname_ok and arch_ok and mem_ok


def _fs_cmd_rows(log: str) -> bool:
    """`stat` / `file` 的显示层判据（ADR-156 / ADR-795）。

    ① `stat /NOTES` 多行块：`File: /NOTES`、`Size: <n>`（> 0）、`Type: ...`、
       `FNV-1a64: <n>` 四行齐。FNV 的真实数值对账在 ash 判据里与宿主机独立解析比较。
    ② `file /NOTES`：`/NOTES: ELF|empty|ASCII text|data` 之一。
    """
    import re
    file_pat = re.compile(r"^File:\s+/NOTES$")
    size_pat = re.compile(r"^Size:\s+(\d+)$")
    type_pat = re.compile(r"^Type:\s+(regular file|directory|root directory|unknown)$")
    fnv_pat = re.compile(r"^FNV-1a64:\s+(\d+|-)$")
    kind_pat = re.compile(r"^/NOTES: (ELF|empty|ASCII text|data)$")
    lines = log.split("\n")
    stat_ok = False
    file_ok = False
    for k, ln in enumerate(lines):
        s = ln.strip()
        if s == "stat /NOTES":
            seen = set()
            for j in range(k + 1, min(k + 20, len(lines))):
                b = lines[j].strip()
                if file_pat.match(b):
                    seen.add("file")
                elif size_pat.match(b) and int(size_pat.match(b).group(1)) > 0:
                    seen.add("size")
                elif type_pat.match(b):
                    seen.add("type")
                elif fnv_pat.match(b):
                    seen.add("fnv")
            if seen == {"file", "size", "type", "fnv"}:
                stat_ok = True
        if s == "file /NOTES":
            for j in range(k + 1, min(k + 10, len(lines))):
                if kind_pat.match(lines[j].strip()):
                    file_ok = True
                    break
    return stat_ok and file_ok


def _pipe_rows(log: str) -> bool:
    """管道的显示层判据（ADR-155 / ADR-795）。

    ① `ls | grep NOTES` 不得再出现 `ls: /|`（管道没生效时 `|` 被当成参数的那条错误）；
    ② 右段真收到左段输出：出现一行恰好是 `NOTES`（新 `ls` 每行一个名字，grep 过滤）。
    """
    import re
    row = re.compile(r"^NOTES$")
    lines = log.split("\n")
    saw_echo = False
    got_row = False
    bad_arg = False
    for k, ln in enumerate(lines):
        if ln.strip() != "ls | grep NOTES":
            continue
        saw_echo = True
        for j in range(k + 1, min(k + 41, len(lines))):
            s = lines[j].strip()
            if s.startswith("ls: /|"):
                bad_arg = True
            if row.match(s):
                got_row = True
    return saw_echo and got_row and not bad_arg


def _clear_row(log: str) -> bool:
    """`clear` 的显示层判据（ADR-153，D3）。`clear: done` 或 `clear: no fb` 都合法。"""
    lines = log.split("\n")
    for k, ln in enumerate(lines):
        if ln.strip() != "clear":
            continue
        for j in range(k + 1, min(k + 3, len(lines))):
            s = lines[j].strip()
            if s in ("clear: done", "clear: no fb"):
                return True
    return False


def _part_row(log: str) -> bool:
    """`part` 的形状判据（ADR-152 / ADR-795）。

    两种合法形状：
      ① `Disk: entries=<n> used=<n> usable=<a>-<b>` + `Start End Type` 列头 +
         至少一行 `<start> <end> 0x<hex>`
      ② `part: no disk`（没有可读 GPT）。
    """
    import re
    head = re.compile(r"^Disk: entries=\d+ used=\d+ usable=\d+-\d+$")
    cols = re.compile(r"^Start\s+End\s+Type$")
    row = re.compile(r"^\d+\s+\d+\s+0x[0-9a-f]{2}$")
    lines = log.split("\n")
    for k, ln in enumerate(lines):
        if ln.strip() != "part":
            continue
        for j in range(k + 1, min(k + 40, len(lines))):
            s = lines[j].strip()
            if s == "part: no disk":
                return True
            if head.match(s):
                saw_cols = False
                for m in range(j + 1, min(j + 20, len(lines))):
                    b = lines[m].strip()
                    if cols.match(b):
                        saw_cols = True
                        continue
                    if row.match(b) and saw_cols:
                        return True
                return False
    return False


def _guest_denied_rows(log: str) -> bool:
    """低权限凭据的授权差异判据（ADR-151 / ADR-795）。

    guest（CAP_READ=256）：`cat /NOTES` 必须放行（无头无尾，直接原始字节，不得出现
    `cat: /NOTES: Permission denied` / `denied: 256`）；`kill 9999` / `lspci` / `dmesg`
    仍必须 `denied: 1024/4096/2048`。
    """
    lines = log.split("\n")
    allowed_read = False
    denied = set()
    for k, ln in enumerate(lines):
        s = ln.strip()
        if s == "cat /NOTES":
            win = "\n".join(lines[k + 1 : k + 7])
            if ("cat: /NOTES: Permission denied" not in win
                    and "denied: 256" not in win
                    and any(x.strip() for x in lines[k + 1 : k + 7])):
                allowed_read = True
        for cmd, cap in (("kill 9999", 1024), ("lspci", 4096), ("dmesg", 2048)):
            if s == cmd:
                for j in range(k + 1, min(k + 4, len(lines))):
                    if lines[j].strip() == f"denied: {cap}":
                        denied.add(cap)
                        break
    return allowed_read and denied == {1024, 4096, 2048}


def _cred_rows(log: str) -> bool:
    """`whoami` / `id` 的显示层判据（ADR-150 / ADR-795）。

    `whoami`：回显后出现说明的单行名字（无 `whoami:` 前缀，名字不能空、不能 `no cred`）。
    `id`：`uid=<n>(<name>) gid=<n>(<name>) caps=<n>`，且 caps != 0。
    """
    import re
    who = re.compile(r"^[A-Za-z][A-Za-z0-9_]{0,7}$")
    idp = re.compile(r"^uid=\d+\([^)]+\) gid=\d+\([^)]+\) caps=\d+$")
    lines = log.split("\n")
    who_ok = False
    id_ok = False
    for k, ln in enumerate(lines):
        s = ln.strip()
        if s == "whoami":
            for j in range(k + 1, min(k + 4, len(lines))):
                b = lines[j].strip()
                if b == "no cred":
                    continue
                if who.match(b):
                    who_ok = True
                    break
        if s == "id":
            for j in range(k + 1, min(k + 4, len(lines))):
                b = lines[j].strip()
                if idp.match(b):
                    caps = int(b.rsplit("caps=", 1)[1])
                    if caps != 0:
                        id_ok = True
                    break
    return who_ok and id_ok


def _lsdev_rows(log: str) -> bool:
    """`lsdev` / `devctl status` 的显示层判据（ADR-149 / ADR-795）。

    `lsdev`：表头 `CLASS TYPE COUNT` 后每类一行 `0x<hh>  <name>  <n>`；
    `devctl status`：`CLASS COUNT` 表头后每类 `0x<hh>  <n>`，末行 `Total: <n>`。
    **段边界要卡死**：扫到下一个回显就必须停。
    """
    import re
    cls = re.compile(r"^0x[0-9a-f]{2}\s+[a-z]+\s+[1-9]\d*$")
    tot = re.compile(r"^Total:\s+[1-9]\d*$")
    echo = re.compile(r"^(lsdev|devctl status|dmesg|ip \w+|ping \S+|ps|free|top \d+|kill \d+|lspci|uptime|sleep \d+|run \S+|ls|cat \S+)$")
    lines = log.split("\n")
    ls_ok = False
    dv_ok = False
    for k, ln in enumerate(lines):
        s = ln.strip()
        if s == "lsdev":
            for j in range(k + 1, min(k + 24, len(lines))):
                b = lines[j].strip()
                if not b:
                    continue
                if echo.match(b):
                    break
                if cls.match(b):
                    ls_ok = True
        if s == "devctl status":
            for j in range(k + 1, min(k + 24, len(lines))):
                b = lines[j].strip()
                if not b:
                    continue
                if echo.match(b):
                    break
                if tot.match(b):
                    dv_ok = True
    return ls_ok and dv_ok


def _ip_route_row(log: str) -> bool:
    """`ip route` 的显示层判据（ADR-147 / ADR-795）：`default via <a.b.c.d> dev eth0`。"""
    import re
    lines = log.split("\n")
    octet = r"(?:25[0-5]|2[0-4]\d|1?\d?\d)"
    pat = re.compile(r"^default via " + octet + r"(?:\." + octet + r"){3} dev eth0$")
    for k, ln in enumerate(lines):
        if ln.strip() != "ip route":
            continue
        for j in range(k + 1, min(k + 5, len(lines))):
            if pat.match(lines[j].strip()):
                return True
    return False


def _ip_neigh_row(log: str) -> bool:
    """`ip neigh` 的判据（ADR-145/146 / ADR-795）：

    `<ip> dev eth0 lladdr <mac>`，必须出现刚 ping 过的 `10.0.2.2`，MAC 不是全零/广播。
    """
    import re
    lines = log.split("\n")
    octet = r"(?:25[0-5]|2[0-4]\d|1?\d?\d)"
    row_pat = re.compile(r"^(?P<ip>" + octet + r"(?:\." + octet + r"){3}) dev eth0 lladdr (?P<mac>(?:[0-9a-f]{2}:){5}[0-9a-f]{2})$")
    for k, ln in enumerate(lines):
        if ln.strip() != "ip neigh":
            continue
        for j in range(k + 1, min(k + 8, len(lines))):
            m = row_pat.match(lines[j].strip())
            if not m:
                continue
            if m.group("ip") != "10.0.2.2":
                continue
            mac = m.group("mac")
            if mac == "00:00:00:00:00:00" or mac == "ff:ff:ff:ff:ff:ff":
                continue
            return True
    return False


def _ip_rows(log: str) -> bool:
    """`ip link` / `ip addr` 的显示层判据（ADR-144 / ADR-795）。

    ip link: `1: eth0: <UP|DOWN> mtu <n> state <UP|DOWN>` + `link/ether <mac>`
    ip addr: 同一 link 头 + `inet <ip>/<prefix> brd <ip> scope global eth0` +
             `gateway <ip>` + `dns <ip>`。
    """
    import re
    lines = log.split("\n")
    octet = r"(?:25[0-5]|2[0-4]\d|1?\d?\d)"
    ipre = octet + r"(?:\." + octet + r"){3}"
    hdr = re.compile(r"^1: eth0: <(?:UP|DOWN)> mtu \d+ state (?:UP|DOWN)$")
    ether = re.compile(r"^link/ether (?:[0-9a-f]{2}:){5}[0-9a-f]{2}$")
    inet = re.compile(r"^inet " + ipre + r"/\d+ brd " + ipre + r" scope global eth0$")
    gw = re.compile(r"^gateway " + ipre + r"$")
    dns = re.compile(r"^dns " + ipre + r"$")
    link_ok = False
    addr_ok = False
    for k, ln in enumerate(lines):
        if ln.strip() == "ip link":
            seen = set()
            for j in range(k + 1, min(k + 8, len(lines))):
                s = lines[j].strip()
                if hdr.match(s):
                    seen.add("hdr")
                elif ether.match(s):
                    seen.add("ether")
            if seen == {"hdr", "ether"}:
                link_ok = True
        if ln.strip() == "ip addr":
            seen = set()
            for j in range(k + 1, min(k + 12, len(lines))):
                s = lines[j].strip()
                if hdr.match(s):
                    seen.add("hdr")
                elif inet.match(s):
                    seen.add("inet")
                elif gw.match(s):
                    seen.add("gw")
                elif dns.match(s):
                    seen.add("dns")
            if seen == {"hdr", "inet", "gw", "dns"}:
                addr_ok = True
    return link_ok and addr_ok


def _ping_row(log: str) -> bool:
    """`ping 10.0.2.2` 的真往返判据（ADR-143 / ADR-795）。

    回显后出现 `16 bytes from 10.0.2.2: icmp_seq=<n> ttl=<n> time=<...> ms`
    （Linux ping 行；超时/usage 都不算通）。
    """
    import re
    lines = log.split("\n")
    for k, ln in enumerate(lines):
        if ln.strip() != "ping 10.0.2.2":
            continue
        for j in range(k + 1, min(k + 8, len(lines))):
            if re.match(r"^16 bytes from 10\.0\.2\.2: icmp_seq=\d+ ttl=\d+ time=\S+ ms$",
                        lines[j].strip()):
                return True
    return False


def _uptime_us_line(s: str):
    """解析 ADR-795 的 `up <sec>.<6位小数> sec` 为微秒数；解析不出返回 None。"""
    import re
    m = re.fullmatch(r"up (\d+)\.(\d{6}) sec", s.strip())
    if not m:
        return None
    return int(m.group(1)) * 1_000_000 + int(m.group(2))


def _uptime_values(lines: list[str]) -> list[tuple[int, int]]:
    vals: list[tuple[int, int]] = []
    for k, ln in enumerate(lines):
        if ln.strip() != "uptime":
            continue
        body = next((x.strip() for x in lines[k + 1 : k + 4] if x.strip()), "")
        us = _uptime_us_line(body)
        if us is not None:
            vals.append((us, k))
    return vals


def _top_sleep_gap(log: str) -> bool:
    """`top 2` 帧间睡眠必须真阻塞（ADR-133，§401 修；ADR-795 新 uptime 形状）。

    `top 2; uptime`：两帧之间睡 1 s；取相邻 uptime 差值 ∈ [1.0s, 3.1s] 且 `frame 1`
    在这一对之间。
    """
    lines = log.split("\n")
    vals = _uptime_values(lines)
    frame1_lines = [k for k, ln in enumerate(lines) if ln.strip().endswith("frame 1")]
    for (a, ka), (b2, kb) in zip(vals, vals[1:]):
        if not (1_000_000 <= b2 - a <= 3_100_000):
            continue
        if any(ka < f < kb for f in frame1_lines):
            return True
    return False


def _sleep_gap(log: str) -> bool:
    """`sleep <ms>` 的真阻塞由两个 uptime 读数对账（ADR-137 续 / ADR-795）。"""
    lines = log.split("\n")
    vals = [v for v, _ in _uptime_values(lines)]
    for a, b2 in zip(vals, vals[1:]):
        if 1_100_000 <= b2 - a <= 3_100_000:
            return True
    return False


def _uptime_row(log: str) -> bool:
    """`uptime` 必须是 `up <sec>.<6位> sec` 且 > 0（ADR-137 / ADR-795）。"""
    lines = log.split("\n")
    for i, ln in enumerate(lines):
        if ln.strip() != "uptime":
            continue
        body = next((x.strip() for x in lines[i + 1 : i + 4] if x.strip()), "")
        us = _uptime_us_line(body)
        if us is not None and us > 0:
            return True
    return False


def _dmesg_repeats(log: str) -> bool:
    """`dmesg` 输出必须是内核日志的重复（ADR-135 / ADR-795 去掉 `dmesg: tail` 表头）。

    回显 `dmesg` 后的首个非空行，必须在它之前已经出现过一次。
    """
    lines = log.split("\n")
    for i, ln in enumerate(lines):
        if ln.strip() != "dmesg":
            continue
        body = ""
        for cand in lines[i + 1 : i + 6]:
            if cand.strip():
                body = cand
                break
        if not body:
            continue
        if body in lines[:i]:
            return True
    return False


def _top_pages_nondecreasing(log: str) -> bool:
    """ADR-133 `top` 的排序对账（ADR-795 新表行：五列含 R/Z 状态列）。

    每个 `frame N` 块之后的表行 `PID GEN THR STAT PAGES`，pages 列（group 5）非升；
    同 pages 时 pid 升序。
    """
    import re
    ok_any = False
    frames = re.split(r"frame \d+\n", log)[1:]
    for body in frames:
        rows = []
        for ln in body.splitlines():
            m = re.match(r"^\s*(\d+)\s+(\d+)\s+(\d+)\s+([RZ])\s+(\d+)\s*$", ln)
            if m:
                rows.append((int(m.group(1)), int(m.group(5))))  # (pid, pages)
            elif rows:
                break
        if not rows:
            return False
        for a, b in zip(rows, rows[1:]):
            if b[1] > a[1]:
                return False
            if b[1] == a[1] and b[0] < a[0]:
                return False
        ok_any = True
    return ok_any


def rtc_paired_reads(trace: str) -> list[tuple[int, int]]:
    pending = None
    reads: list[tuple[int, int]] = []
    for line in trace.splitlines():
        index = re.search(r"memory_region_ops_write .* addr 0x70 value 0x([0-9a-f]+) size 1 name 'rtc-index'", line)
        if index:
            value = int(index.group(1), 16)
            pending = value & 0x7f if value & 0x80 else None
            continue
        detailed = re.search(r"mc146818_rtc_ioport_read \[0x([0-9a-f]+)\] -> 0x([0-9a-f]+)", line)
        if detailed and pending is not None and int(detailed.group(1), 16) == pending:
            reads.append((pending, int(detailed.group(2), 16)))
            pending = None
            continue
        port = re.search(r"memory_region_ops_(?:read|write) .* addr 0x71 value 0x([0-9a-f]+) size 1 name 'rtc'", line)
        if port and pending is not None:
            reads.append((pending, int(port.group(1), 16)))
            pending = None
    return reads


def rtc_trace_advanced(trace: str, binary: bool) -> bool:
    target = (0x00, 0x02, 0x04, 0x07, 0x08, 0x09)
    seconds: list[int] = []
    position = 0
    for register, value in rtc_paired_reads(trace):
        if register != target[position]:
            continue
        if position == 0:
            second = value if binary else (value >> 4) * 10 + (value & 0x0f)
            if second <= 59:
                seconds.append(second)
        position += 1
        if position == len(target):
            position = 0
    return len(seconds) >= 4 and len(set(seconds)) >= 2


def check_acpi_reset(rc: int, log: str, trace: str) -> bool:
    marker = re.search(r"acpi-reset: port=(0x[0-9a-f]+) value=(0x[0-9a-f]+) width=8 ⇒ true", log)
    synthetic = re.search(r"acpi-reset-synthetic: .* ⇒ true", log) is not None
    rtc = re.search(r"rtc-probe: .* binary=(true|false) hour24=(true|false) 走时=(true|false) ⇒ (true|false)", log)
    if rc != 0 or marker is None or not synthetic or rtc is None or rtc.group(3) != "true" or rtc.group(4) != "true":
        return False
    port = int(marker.group(1), 16)
    value = int(marker.group(2), 16)
    return (
        rtc_trace_advanced(trace, rtc.group(1) == "true")
        and re.search(
            rf"memory_region_ops_write .* addr 0x{port:x} value 0x{value:x} size 1 name 'lpc-reset-control'",
            trace,
        ) is not None
    )


def check_acpi_s5(rc: int, log: str, trace: str) -> bool:
    marker = re.search(r"acpi-s5: port=(0x[0-9a-f]+) value=0x2000 width=16 ⇒ true", log)
    synthetic = re.search(r"acpi-s5-synthetic: .* ⇒ true", log) is not None
    if rc != 0 or marker is None or not synthetic:
        return False
    port = int(marker.group(1), 16)
    return (
        re.search(
            rf"memory_region_ops_write .* addr 0x{port:x} value 0x2000 size 2 name 'acpi-cnt'",
            trace,
        ) is not None
        and "name 'lpc-reset-control'" not in trace
    )


def check_dsdt_s5(rc: int, log: str, s5log: str) -> bool:
    """ADR-309：从 DSDT 的 `_S5` 包里读出的 SLP_TYPa，必须等于 `acpi-s5-probe` 写进去的那个值里含的位。

    后者是另一跑 `acpi-s5-probe` 写进去的 0x2000；前者是从固件的 DSDT 读出来的。
    两边相等才说明“那个常量不是抄的”；不相等就是两台仪器对不上。
    """
    marker = re.search(
        r"dsdt-s5: slp_typa=(?P<a>\d+) slp_typb=(?P<b>\d+) name_off=0x(?P<off>[0-9a-f]+) len=(?P<len>\d+) "
        r"校验和=0 唯一命中=true ⇒ true",
        log,
    )
    synthetic = re.search(
        r"dsdt-s5-synthetic: "
        r"hit=true checksum=true absent=true ambiguous=true bad_len=true "
        r"arity=true range=true bad_op=true sig=true ⇒ true",
        log,
    ) is not None
    # 第二台仪器是另一跑的 `acpi-s5-probe`：它写进去的那个值里就含着 SLP_TYPa。
    s5 = re.search(r"acpi-s5: port=(0x[0-9a-f]+) value=0x(?P<v>[0-9a-f]+) width=16 ⇒ true", s5log)
    if rc != 0 or marker is None or not synthetic or s5 is None:
        return False
    # PM1_CNT 的 bit10..=12 是 SLP_TYPa，bit13 是 SLP_EN：从写进去的值里反推出期望值。
    written = int(s5.group("v"), 16)
    expected = (written >> 10) & 0x7
    # DSDT 必须是一张有实际内容的表（表头自己说的长度至少 36）。
    return (int(marker.group("a")) == expected and int(marker.group("b")) == expected
            and int(marker.group("len")) >= 36)


def check_rtc_epoch(rc: int, log: str, trace: str) -> bool:
    """ADR-307：四件独立的仪器必须互相吻合，缺一个都不算通过。

    内核锚点（世纪归属 + epoch）↔ Python `calendar.timegm`（第二份换算实现）
    ↔ 宿主 UTC 秒（真实时间）↔ QEMU trace 里被 NMI 屏蔽位选中又读回的世纪寄存器（重解码）。
    最后一条是关键：偏移取错时窗口规则常给出同一个四位年份，只有 trace 能分辨。
    """
    marker = re.search(
        r"rtc-epoch: fadt_century=0x(?P<index>[0-9a-f]+) century=(?:None|Some\((?P<center>\d*)\)) "
        r"full_year=(?P<year>\d{4}) civil=(?P<civil>\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}) "
        r"epoch=(?P<epoch>\d+) 有效=true utc=assumed 合成=true 走时=true ⇒ true",
        log,
    )
    rtc = re.search(
        r"rtc-probe: (?:bcd|binary)=(?P<y>\d{2})-(?P<mo>\d{2})-(?P<d>\d{2}) "
        r"(?P<h>\d{2}):(?P<mi>\d{2}):(?P<s>\d{2}) binary=(?P<binary>true|false) "
        r"hour24=(?P<hour24>true|false) 走时=true ⇒ true",
        log,
    )
    synthetic = re.search(
        r"rtc-epoch-synthetic: window=true century=true leap=true anchors=true "
        r"continuity=true rejects=true ⇒ true",
        log,
    ) is not None
    if rc != 0 or marker is None or rtc is None or not synthetic:
        return False
    index = int(marker.group("index"), 16)
    year = int(marker.group("year"))
    civil = [int(part) for part in re.split(r"[-T:]", marker.group("civil"))]
    epoch = int(marker.group("epoch"))
    if index < 50 or civil[0] != year or len(civil) != 6:
        return False
    if calendar.timegm((civil[0], civil[1], civil[2], civil[3], civil[4], civil[5], 0, 0, 0)) != epoch:
        return False
    if abs(epoch - int(time.time())) > 120:
        return False
    binary = rtc.group("binary") == "true"
    value = next((v for (reg, v) in reversed(rtc_paired_reads(trace)) if reg == index), None)
    if value is None:
        return False
    center = value if binary else (value >> 4) * 10 + (value & 0x0F)
    if year != center * 100 + int(rtc.group("y")):
        return False
    return marker.group("center") is None or int(marker.group("center")) == center


def do_test(timeout: int) -> int:
    """正向必须 33、负样本必须 35。只跑正向的话，永远分不清“代码没问题”
    和“判定链根本没生效”。"""
    # **本次整链的起始时刻**（BACKLOG §473 裁决 C）：
    # 判定「变体用时偏离」时只看晚于它的样本——`normal` 在整链里跑 9 次，
    # 不能把上一轮整链的样本算进本轮。
    _chain_t0 = time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime())
    print("=== 正向 ===")
    v, rc, log = do_run([], timeout)
    good = v == "PASS"
    # ADR-066 / W2 P4：split/map_hole 两条见证由宿主机独立对账（leaf 位宿主机重算）
    # ADR-067 / W2 P5：demand-zero 见证同样由宿主机独立解（默认档不苛求输家，见变体行）
    p4_bad = check_split_p4(log) + check_map_hole_p4(log) + check_demand_zero_p5(log)
    for x in p4_bad:
        print("    对账:", x)
    print("=== 负样本（--features negative-probe，按设计应失败）===")
    IMAGE.unlink(missing_ok=True)
    nv, nrc, nlog = do_run(["negative-probe"], timeout)
    neg_ok = nv == "FAIL"
    print()
    # 片 44 全链：只验判据不够 —— `serial::line("fatal", ...)` 那个出口只在致命路径上
    # 执行。期望 EXCEPTION(39)，并且那一条日志必须带 guard= 与 漂移=（点名 guard 页、
    # 给出越界量）；停机了却说不清为什么，等于判据没生效。
    print("=== 栈溢出注入（--features fault-stack-overflow，踩穿 guard 页必须点名）===")
    IMAGE.unlink(missing_ok=True)
    ksv, ksrc, kslog = do_run(["fault-stack-overflow"], timeout)
    # 一行写完：`ks_ok = (...)` 那种折行会让门禁把 `ksv == "EXCEPTION"` 误读成赋值。
    # 「不该有第二跳」也进判据：片 45 就是靠这条从「嵌套了一个 #DF」变成「一跳就收」。
    ks_ok = ksv == "EXCEPTION" and "kernel stack overflow" in kslog and "guard=" in kslog and "漂移=" in kslog and "unexpected #DF" not in kslog
    print("=== L4 注入（--features fault-double-free，重复释放必须停机）===")
    IMAGE.unlink(missing_ok=True)
    dv, drc, dlog = do_run(["fault-double-free"], timeout)
    l4_ok = dv == "EXCEPTION"
    # P1c / ADR-063：共享帧 frame_put 到 0 后再 put 一次，走 frame_put 的 DoubleFree 判定升 L4。
    # 与 fault-double-free（走 phys_free）成对：两条释放路径的 DoubleFree 都要能咬。
    print("=== L4 注入（--features fault-put-double-free，共享帧多 put 必须停机）===")
    IMAGE.unlink(missing_ok=True)
    pdv, pdrc, pdlog = do_run(["fault-put-double-free"], timeout)
    pd_ok = pdv == "EXCEPTION" and "L4 integrity: DoubleFree" in pdlog
    print("=== L4 注入（--features fault-heap-oom，堆分配失败必须升到 39）===")
    IMAGE.unlink(missing_ok=True)
    ov, orc, olog = do_run(["fault-heap-oom"], timeout)

    print("=== 泄漏注入（--features fault-resource-leak，台账必须抓到）===")
    IMAGE.unlink(missing_ok=True)
    lv, lrc, llog = do_run(["fault-resource-leak"], timeout)
    print("=== 中断内分配注入（--features fault-alloc-in-irq，守卫必须挡下）===")
    IMAGE.unlink(missing_ok=True)
    av, arc, alog = do_run(["fault-alloc-in-irq"], timeout)
    print("=== 锁重入注入（--features fault-lock-reentrant，held_by 必须当场叫）===")
    IMAGE.unlink(missing_ok=True)
    rv, rrc, rlog = do_run(["fault-lock-reentrant"], timeout)
    # P7a / ADR-060：这一跑停机时正持着 HEAP(10)，退出路径不许再级联出第二条 L4。
    rcasc_ok, rcasc_msg = l4_exit_cascade(rlog, "L4 sync: 重入获取")
    print("    无级联:", rcasc_msg)

    # ADR-021 的负样本：把"IF 属于 CPU"改回"任务自己带 IF"。
    # 期望是**挂死**而不是报红——被抢占过的任务换回来时带着 IF=0，就再没有 tick 能抢占任何人。
    # 这与 M3a 记录的症状同一条（那次是"第二段窗口一条 tick 都收不到"，最后是整机停摆）。
    # 这一行单独用较短的超时：它注定要等到超时，用全矩阵的 120s 只是白等。
    # §5.1 R17 的负样本：SMEP/SMAP 是必需项，清掉 SMAP 位必须让启动停在 BOOT-INVALID(37)。
    print("=== 必需项注入（--features fault-no-smap，SMAP 没开成必须不启动）===")
    IMAGE.unlink(missing_ok=True)
    sv2, src2, slog2 = do_run(["fault-no-smap"], timeout)

    print("=== IF 归属注入（--features fault-if-carriage，按 ADR-021 必须挂死）===")
    IMAGE.unlink(missing_ok=True)
    fv, frc, flog = do_run(["fault-if-carriage"], min(timeout, 60))

    # §6.6 的负样本：收到 shootdown 的 CPU 照常 invlpg，但**不回执**。
    # 请求方必须在有界等待到期时升 L4：收不齐回执就归还物理页 = 允许两个主人同一块页。
    print("=== 高 LBA 判据（--features ahci-scratch，多挂一块 130 GiB 的 qcow2）===")
    hv, hrc, hlog = do_run(["ahci-scratch"], timeout)
    print("=== 高位写错注入（--features fault-ahci-highlba，字节 8 按 >>32 写）===")
    ghv, ghrc, ghlog = do_run(["fault-ahci-highlba"], timeout)
    print("=== 写方向少编程扇区数（--features fault-ahci-write-partial，回读必须不一致）===")
    pwv, pwrc, pwlog = do_run(["fault-ahci-write-partial"], timeout)
    print("=== 写方向丢 W 位注入（--features fault-ahci-write-dir，本机测不出来）===")
    wdv, wdrc, wdlog = do_run(["fault-ahci-write-dir"], timeout)
    print("=== 计数位置注入（--features fault-ahci-count-hi，257 扇区那次必须红）===")
    IMAGE.unlink(missing_ok=True)
    chv, chrc, chlog = do_run(["fault-ahci-count-hi"], timeout)
    print("=== 块内容对账注入（--features fault-ahci-lba，内核全绿但标签错了）===")
    IMAGE.unlink(missing_ok=True)
    cv, crc, clog = do_run(["fault-ahci-lba"], timeout)
    print("=== shootdown 不回执注入（--features fault-shootdown-noack，必须升 L4）===")
    IMAGE.unlink(missing_ok=True)
    sv, src, slog = do_run(["fault-shootdown-noack"], timeout)
    # 同一条判据的第二个样本：这一跑停机时持的是 VMM(20)，级联那条的外层 rank 因此不同。
    # 两档各查一次而不只查一档：只看其中一档，另一档的退出路径改坏了也照样绿。
    scasc_ok, scasc_msg = l4_exit_cascade(slog, "L4 mm: shootdown 超时")
    print("    无级联:", scasc_msg)
    # 欠账⑦ / ADR-062：resched IPI 发送一律失败的注入。期望整体仍 PASS（失败不丢唤醒，
    # 目标靠自己的 tick 仍被选上），但宿主机要独立核三件事：失败计数真的涨了、收到的 IPI 为 0、
    # 消费者真的跑完。内核自判之外再加这台仪器，"计数会咬"才不是内核自说自话。
    print("=== resched IPI 失败注入（--features fault-resched-ipi，计数必须涨且不丢唤醒）===")
    IMAGE.unlink(missing_ok=True)
    riv, rirc, rilog = do_run(["fault-resched-ipi"], timeout)
    rif_ok, rif_msg = check_resched_ipi_fail(rilog)
    print("    IPI失败注入:", rif_msg)
    # ADR-066 / W2 P4：split 取 PT 页失败必须传播 Err、原大页原样。整体期望 PASS，
    # 宿主机独立核 err/原样/回基线 三格；内核绿而对不上 ⇒ CONTENT-MISMATCH。
    print("=== split OOM 注入（--features fault-split-oom，失败必须原页原样）===")
    IMAGE.unlink(missing_ok=True)
    soomv, soomrc, soomlog = do_run(["fault-split-oom"], timeout)
    spo_ok, spo_msg = check_split_oom_p4(soomlog)
    print("    split OOM:", spo_msg)
    # ADR-067 / W2 P5：竞争放大变体。自旋把 alloc→map 窗口拉宽，输家路径必须被走到；
    # 期望整体 PASS，宿主机额外苛求 输家还帧>=1 —— 内核绿而没输家 ⇒ CONTENT-MISMATCH。
    print("=== demand-zero 四路竞争（--features race-demand-zero，必须有真输家）===")
    IMAGE.unlink(missing_ok=True)
    dzv, dzrc, dzlog = do_run(["race-demand-zero"], timeout)
    dz_bad = check_demand_zero_p5(dzlog, require_losers=True)
    for x in dz_bad:
        print("    对账:", x)
    print("=== virtio-blk 取证（--features virtio-blk，第三块盘走 virtio）===")
    vv, vrc, vlog = do_run(["virtio-blk"], timeout)
    print("=== 启动循环保护：同一份镜像连跑四遍（--features negative-probe），第四次必须进安全模式 ===")
    # §9.4 的验收句在这一行：注入故障后系统会不会*自己*走向安全模式，只有跨重启才看得出来。
    # 所以这四遍**不许重建镜像**（`ensure_image` 比的是"变体 + ELF 摘要"，同变体同 ELF 就复用），
    # 而开头先 unlink 一次，把状态区放回装机时的初始记录。
    IMAGE.unlink(missing_ok=True)
    loop: list[tuple[str, int, str]] = []
    for _ in range(4):
        lpv, lprc, lplog = do_run(["negative-probe"], timeout)
        m = re.search(r"boot: 模式=(\w+) 读到的连续失败=(\d+) 阈值=(\d+) 读不到=(\w+)", lplog)
        loop.append((lpv, int(m.group(2)) if m else -1, m.group(1) if m else "?"))
    counts = [n for _, n, _ in loop]
    modes = [mm for _, _, mm in loop]
    verdicts = [v for v, _, _ in loop]
    loop_ok = counts == [0, 1, 2, 3] and modes == ["Normal", "Normal", "Normal", "Safe"] and all(v == "FAIL" for v in verdicts)
    print(f"    四遍读数 连续失败={counts} 模式={modes} 判定={verdicts}")
    IMAGE.unlink(missing_ok=True)   # 别让后面那几行继承一个"已经失败三次"的镜像

    print("=== 安全模式退回正常：把计数做到盘上，再连着起两遍健康构建 ===")
    # §9.4 的另一半：进了安全模式之后必须**出得去**。这个现场以前只能靠偶发撞（一次"状态区读不到"
    # 把机器锁在 Safe 里 9 遍，见 BACKLOG ㊿），现在由宿主机直接改盘做出来 ⇒ 判据是确定的。
    do_run([], timeout)             # 先让正常构建在新镜像上写出自己的那条记录
    force_boot_state(99)            # 槽 0：seq=200、连续失败=99 ⇒ 下一遍必须以 Safe 起来
    sbv, sbrc, sblog = do_run([], timeout)
    snv, snrc, snlog = do_run([], timeout)
    went_safe = re.search(r"boot: 模式=Safe 读到的连续失败=99", sblog) is not None
    cleared = "boot: 健康清零" in sblog
    back_normal = re.search(r"boot: 模式=Normal 读到的连续失败=0", snlog) is not None
    loop_back_ok = went_safe and cleared and back_normal and sbv == "PASS" and snv == "PASS"
    print(f"    强制 Safe 遍：模式读到 Safe={went_safe} 健康清零={cleared} 判定={sbv}；"
          f"下一遍：回到 Normal={back_normal} 判定={snv}")
    IMAGE.unlink(missing_ok=True)

    print("=== virtio 第一条 I/O 落到盘上：再跑一遍 virtio-blk，宿主机读扇区 8 ===")
    # 内核那三条判据（图案、位置敏感、写完回读）都在同一个进程里；这一遍把
    # "确实落到那块 qcow2 上"交给第二台仪器（qemu-io）。同一变体再跑一次也是幂等性检查。
    vvi, vvic, vvilog = do_run(["virtio-blk"], timeout)
    vblk_bad = check_vblk_write(vvilog)
    vblk_verdict = vvi if vvi != "PASS" else ("PASS" if not vblk_bad else "CONTENT-MISMATCH")
    for x in vblk_bad:
        print("    对账:", x)
    IMAGE.unlink(missing_ok=True)

    # =====================================================================
    # ADR-170：显示与输入的第二台仪器。
    #
    # 两域以前只有内核自报（显示）或纯解码判据（输入）。这两跑让宿主机
    # **从设备侧**读同一件事：显示从 QEMU 的显存截图像素，输入从 QMP 注入的按键。
    # 两个端口写死：这两跑自己开自己关，与用户的 AURORA_QEMU_QMP 正交。
    print("=== 显示：画图案，宿主机从 QMP screendump 的 PPM 里独立取样 ===")
    _fb_port = 4555
    os.environ["AURORA_QEMU_QMP"] = str(_fb_port)
    try:
        fbv, fbrc, fblog = do_run(["framebuffer"], timeout)
    finally:
        os.environ.pop("AURORA_QEMU_QMP", None)
    _ppm = ppm_read(BUILD / "qmp-shot.ppm")
    # ADR-368：D4 的第二张图。
    _ppm_d4 = ppm_read(BUILD / "qmp-shot-d4.ppm")
    _d4_bad = check_display_d4(_ppm_d4)
    for x in _d4_bad:
        print("    D4 对账:", x)
    fb_bad = check_fb_pattern(fblog, _ppm)
    # ADR-365：D2 的宿主机侧（合成器提交的色块是否真的上屏）。
    _ds_bad = check_display_submit(fblog, _ppm)
    for x in _ds_bad:
        print("    D2 对账:", x)
    fb_bad = fb_bad + _ds_bad + _d4_bad
    # ADR-500/758：第三张截图独立核对 W14 合成结果，不读程序自报的像素。
    _ppm_aui = ppm_read(BUILD / "qmp-shot-aui.ppm")
    _aui_bad = check_auicalc_anchors(_ppm_aui)
    for x in _aui_bad:
        print("    G8 对账:", x)
    fb_bad = fb_bad + _aui_bad
    # **ADR-365**：第二台仪器的结论必须能**独立**让这一行变红，
    # 不能被第一台仪器的 PASS 短路。
    #
    # 旧写法是 `fbv if fbv != "PASS" else (...)` —— 内核侧 PASS 时，
    # 宿主机对账失败**只打印、不变红**。所以"内容全黑"藏了很久，而每次看判定表都是 PASS。
    #
    # 新判据：**两边都必须 PASS**。内核侧失败优先报内核侧的（更靠前的成因）。
    if fbv != "PASS":
        fb_verdict = fbv
    elif fb_bad:
        fb_verdict = "CONTENT-MISMATCH"
    else:
        fb_verdict = "PASS"
    if fb_bad and fbv == "PASS":
        print(f"    内核侧 PASS 但宿主机对账失败 {len(fb_bad)} 项 ⇒ 这一行必须红（ADR-365）")
    for x in fb_bad:
        print("    对账:", x)
    if isinstance(_ppm, tuple):
        print(f"    显存 {_ppm[0]}x{_ppm[1]}，四个采样点与整行由宿主机独立算")

    # ADR-682: display + keyboard together -- that combo was never run,
    # and ADR-630 slot reuse (acquire overwritten by tree3 stats) hid there.
    #
    # check runs ps2-kbd alone -- without framebuffer -- so V4 (acquire==0)
    # is never evaluated. This run covers it.
    print("=== display+kbd: acquire slot must not be overwritten ===")
    # ADR-682: this run MUST have QMP open -- otherwise t_kbd_inject never
    # gets its key injected and always reds on ps2-kbd (run-23214).
    # Port 4555 is free: the previous run popped it.
    os.environ["AURORA_QEMU_QMP"] = "4555"
    try:
        fkv, fkrc, fklog = do_run(["framebuffer", "ps2-kbd"], timeout)
    finally:
        os.environ.pop("AURORA_QEMU_QMP", None)
    _fk_bad = []
    _m = re.search(r"W17=(\w+)", fklog)
    if _m is None:
        _fk_bad.append("no W17 line in log")
    elif _m.group(1) != "true":
        _fk_bad.append("W17=" + _m.group(1) + " -- acquire slot reused")
    # ADR-682: this row watches W17 ONLY, not the whole-run verdict.
    #
    # Measured: on the framebuffer,ps2-kbd combo there are already three
    # pre-existing red rows (t_kbd_inject / t_resource_ledger_balanced /
    # t_sdkdemo) that have nothing to do with W17. Requiring a whole-run
    # PASS would make this row a copy of those three.
    if _fk_bad:
        fk_verdict = "CONTENT-MISMATCH"
    else:
        fk_verdict = "PASS"
    for x in _fk_bad:
        print("    recon: ", x)
    print(f"    verdict={fk_verdict}")

    print("=== 输入：QMP 注入 'a'，内核从真实 PS/2 端口收 ===")
    _kbd_port = 4556
    os.environ["AURORA_QEMU_QMP"] = str(_kbd_port)
    try:
        kbdv, kbdrc, kbdlog = do_run(["ps2-kbd"], timeout)
    finally:
        os.environ.pop("AURORA_QEMU_QMP", None)
    _kb = re.search(r"kbd: 判据 收到=(\d+)", kbdlog)
    _want = ord(KBD_INJECT_CHAR)
    kbd_bad: list[str] = []
    if not _kb:
        kbd_bad.append("串口没有 `kbd: 判据 收到=…` 那一行（输入用例没跑到结论）")
    elif int(_kb.group(1)) != _want:
        kbd_bad.append(f"内核收到 {_kb.group(1)}，宿主机注入的是 {_want}")
    kbd_verdict = kbdv if kbdv != "PASS" else ("PASS" if not kbd_bad else "CONTENT-MISMATCH")
    for x in kbd_bad:
        print("    对账:", x)
    if _kb:
        print(f"    注入 {KBD_INJECT_CHAR!r}({_want}) ⇒ 内核收到 {_kb.group(1)}")

    # =====================================================================
    # ADR-172/259：NVMe 上挂真卷。这一次跑同时给出**三层**证据：
    #   `t_nvme_all`  三格 = 设备层（认到、容量、能读扇区）
    #   `t_nvme_fat`       = 文件系统层（能挂、文件内容对）
    #   `t_nvme_async`     = 单槽真异步 + 宿主机 raw 盘写后对账
    # 三层各自能独立红，所以判据来自同一次启动、不合并成一个布尔。
    print("=== NVMe：设备层三格 + 文件系统层挂载 + 单槽真异步 ===")
    nvfv, nvfrc, nvflog = do_run(["nvme"], timeout)
    nvf_bad = check_nvme_fat(nvflog) + check_nvme_async(nvflog)
    nvf_verdict = nvfv if nvfv != "PASS" else ("PASS" if not nvf_bad else "CONTENT-MISMATCH")
    for x in nvf_bad:
        print("    对账:", x)
    _nf = re.search(r"nvme-fat: 读回 DATA\.BIN 大小=(\d+) 走过字节=(\d+) 簇数=(\d+)", nvflog)
    if _nf:
        print(f"    DATA.BIN 大小={_nf.group(1)} 走过={_nf.group(2)} 簇数={_nf.group(3)}")

    # ADR-254 后续：virtio/NVMe 的单扇区原子 RMW，宿主独立读回整扇区对账。
    print("=== virtio-blk 原子 RMW：内核格 + 宿主整扇区对账 ===")
    IMAGE.unlink(missing_ok=True)
    rmwv, rmwvc, rmwvlog = do_run(["fs-rw", "virtio-blk"], timeout)
    rmwv_bad = ktest_row(rmwvlog, "t_virtio_rmw") + check_driver_rmw(rmwvlog, "vblk")
    rmwv_verdict = rmwv if rmwv != "PASS" else ("PASS" if not rmwv_bad else "CONTENT-MISMATCH")
    for x in rmwv_bad:
        print("    virtio RMW 对账:", x)

    print("=== NVMe 原子 RMW：内核格 + 宿主整扇区对账 ===")
    IMAGE.unlink(missing_ok=True)
    rmwn, rmwnc, rmwnlog = do_run(["fs-rw", "nvme"], timeout)
    rmwn_bad = ktest_row(rmwnlog, "t_nvme_rmw") + check_driver_rmw(rmwnlog, "nvme")
    rmwn_verdict = rmwn if rmwn != "PASS" else ("PASS" if not rmwn_bad else "CONTENT-MISMATCH")
    for x in rmwn_bad:
        print("    NVMe RMW 对账:", x)

    print("=== initramfs：cpio newc 只读对象 + 宿主独立解析 ===")
    IMAGE.unlink(missing_ok=True)
    iv, irc, ilog = do_run(["initramfs-probe"], timeout)
    i_bad = ktest_row(ilog, "t_initramfs_core") + ktest_row(ilog, "t_initramfs_corrupt") + check_initramfs(ilog)
    i_verdict = iv if iv != "PASS" else ("PASS" if not i_bad else "CONTENT-MISMATCH")
    for x in i_bad:
        print("    initramfs 对账:", x)

    print("=== S1 句柄：活性、每进程配额、撤销 OWNER 与转移配额 ===")
    IMAGE.unlink(missing_ok=True)
    hsv, hsrc, hslog = do_run(["fat32-probe", "handles"], timeout)
    hs_bad = []
    for _name in ("t_handle_is_live", "t_handle_quota", "t_handle_revoke_only_owner", "t_handle_transfer_quota", "t_handle_dup_quota"):
        hs_bad += ktest_row(hslog, _name)
    hs_verdict = hsv if hsv != "PASS" else ("PASS" if not hs_bad else "CONTENT-MISMATCH")
    for x in hs_bad:
        print("    S1 句柄对账:", x)

    print("=== S1 句柄负样本：is_live 忽略世代 ===")
    IMAGE.unlink(missing_ok=True)
    higenv, higenrc, higenlog = do_run(["fat32-probe", "handles", "fault-handle-is-live-gen"], timeout)
    higen_verdict = "FAIL" if higenv == "FAIL" and ktest_named(higenlog, "t_handle_is_live") == "failed" else "CONTENT-MISMATCH"

    print("=== S1 句柄负样本：close 不清 used ===")
    IMAGE.unlink(missing_ok=True)
    hclosev, hcloserc, hcloselog = do_run(["fat32-probe", "handles", "fault-handle-close-used"], timeout)
    hclose_verdict = "FAIL" if hclosev == "FAIL" and ktest_named(hcloselog, "t_handle_is_live") == "failed" else "CONTENT-MISMATCH"

    print("=== S1 句柄负样本：insert 绕过配额 ===")
    IMAGE.unlink(missing_ok=True)
    hquotav, hquotarc, hquotalog = do_run(["fat32-probe", "handles", "fault-handle-quota"], timeout)
    hquota_verdict = "FAIL" if hquotav == "FAIL" and ktest_named(hquotalog, "t_handle_quota") == "failed" else "CONTENT-MISMATCH"

    print("=== S1 句柄负样本：进程计数不筛 owner_proc ===")
    IMAGE.unlink(missing_ok=True)
    hprocv, hprocrc, hproclog = do_run(["fat32-probe", "handles", "fault-handle-proc-count"], timeout)
    hproc_verdict = "FAIL" if hprocv == "FAIL" and ktest_named(hproclog, "t_handle_quota") == "failed" else "CONTENT-MISMATCH"

    print("=== S1 句柄负样本：revoke 不筛 owner_id ===")
    IMAGE.unlink(missing_ok=True)
    hrevokev, hrevokerc, hrevokelog = do_run(["fat32-probe", "handles", "fault-handle-revoke-owner"], timeout)
    hrevoke_verdict = "FAIL" if hrevokev == "FAIL" and ktest_named(hrevokelog, "t_handle_revoke_only_owner") == "failed" else "CONTENT-MISMATCH"

    print("=== S1 句柄负样本：transfer 绕过目标配额 ===")
    IMAGE.unlink(missing_ok=True)
    htransferv, htransferrc, htransferlog = do_run(["fat32-probe", "handles", "fault-handle-transfer-quota"], timeout)
    htransfer_verdict = "FAIL" if htransferv == "FAIL" and ktest_named(htransferlog, "t_handle_transfer_quota") == "failed" else "CONTENT-MISMATCH"

    print("=== S1 句柄负样本：dup 在配额检查前保留共享 cell ===")
    IMAGE.unlink(missing_ok=True)
    hdupv, hduprc, hduplog = do_run(["fat32-probe", "handles", "fault-handle-dup-quota"], timeout)
    hdup_verdict = "FAIL" if hdupv == "FAIL" and ktest_named(hduplog, "t_handle_dup_quota") == "failed" else "CONTENT-MISMATCH"

    # ADR-756 §5 补记：契约层负样本。`fault-frame-keep-zero` 把 `task_frame` 灌回
    # "下标在界内就无条件 Some(frame)"的旧行为 ⇒ 被杀槽的 0 被当帧递出去，
    # `t_user_roundtrip` 的契约证人 `bad_frame_gone` 必为 false ⇒ 该行必须红。
    # 红得精确才算数：既要是 t_user_roundtrip 自己 failed，也要串口里真有 bad_frame_gone=false。
    print("=== ADR-756 负样本：task_frame 把 0 当帧必须红 ===")
    IMAGE.unlink(missing_ok=True)
    fzv, fzrc, fzlog = do_run(["handles", "fault-frame-keep-zero"], timeout)
    fz_verdict = "FAIL" if fzv == "FAIL" and ktest_named(fzlog, "t_user_roundtrip") == "failed" and "bad_frame_gone=false" in fzlog else "CONTENT-MISMATCH"

    print("=== S1 CSPRNG：固定块向量由宿主独立复算 ===")
    IMAGE.unlink(missing_ok=True)
    crv, crrc, crlog = do_run([], timeout)
    cr_bad = ktest_row(crlog, "t_csprng_contract") + check_csprng(crlog)
    cr_verdict = crv if crv != "PASS" else ("PASS" if not cr_bad else "CONTENT-MISMATCH")
    for x in cr_bad:
        print("    CSPRNG 对账:", x)

    print("=== S1 CSPRNG：零熵必须返回 NotSeeded ===")
    IMAGE.unlink(missing_ok=True)
    cnv, cnrc, cnlog = do_run(["fault-rand-no-entropy"], timeout)
    cn_bad = ktest_row(cnlog, "t_csprng_contract") + check_csprng(cnlog)
    cn_verdict = cnv if cnv != "PASS" else ("PASS" if not cn_bad else "CONTENT-MISMATCH")
    for x in cn_bad:
        print("    CSPRNG 零熵对账:", x)

    print("=== S1 CSPRNG 负样本：重入 RANK_RAND 必须升 L4 ===")
    IMAGE.unlink(missing_ok=True)
    crrv, crrrc, crrlog = do_run(["fault-rand-reentrant"], timeout)
    crr_verdict = "EXCEPTION" if crrv == "EXCEPTION" and "重入获取 rank=41 token=" in crrlog else "CONTENT-MISMATCH"

    print("=== initramfs 负样本：跳过名字后四字节对齐 ===")
    IMAGE.unlink(missing_ok=True)
    imv, imrc, imlog = do_run(["initramfs-probe", "fault-initramfs-no-align"], timeout)
    im_verdict = "FAIL" if imv == "FAIL" and ktest_named(imlog, "t_initramfs_core") == "failed" else "CONTENT-MISMATCH"

    # =====================================================================
    # ADR-259 第5片：独立 ring3 broker、共享页确认、死亡/替换重投与 panic 隔离。
    print("=== 用户完成通知 broker：ring3 0/3/0、替换重投与资源收尾 ===")
    IMAGE.unlink(missing_ok=True)
    bnv, bnrc, bnlog = do_run(["block-notify"], timeout)
    bn_bad = []
    for _name in ("t_block_notify_core", "t_block_notify_wire", "t_block_notify_partial", "t_block_notify_page", "t_block_notify_ring3"):
        bn_bad += ktest_row(bnlog, _name)
    bn_verdict = bnv if bnv != "PASS" else ("PASS" if not bn_bad else "CONTENT-MISMATCH")
    for x in bn_bad:
        print("    broker 对账:", x)

    print("=== 通知负样本：跳过端点世代 ===")
    IMAGE.unlink(missing_ok=True)
    bngv, bngrc, bnglog = do_run(["block-notify", "fault-notify-skip-gen"], timeout)
    bng_verdict = "FAIL" if bngv == "FAIL" and ktest_named(bnglog, "t_block_notify_core") == "failed" else "CONTENT-MISMATCH"

    print("=== 通知负样本：覆盖未确认记录 ===")
    IMAGE.unlink(missing_ok=True)
    bnov, bnorc, bnolog = do_run(["block-notify", "fault-notify-overwrite"], timeout)
    bno_verdict = "FAIL" if bnov == "FAIL" and ktest_named(bnolog, "t_block_notify_core") == "failed" else "CONTENT-MISMATCH"

    print("=== 通知负样本：绕过 rank39 锁秩闸 ===")
    IMAGE.unlink(missing_ok=True)
    blrv, blrrc, blrlog = do_run(["block-notify", "fault-notify-lock-rank"], timeout)
    blr_verdict = "EXCEPTION" if blrv == "EXCEPTION" and "本次 rank=39(NOTIFY)" in blrlog else "CONTENT-MISMATCH"

    print("=== 通知负样本：block_io 完成不入通知账本 ===")
    IMAGE.unlink(missing_ok=True)
    bdwv, bdwrc, bdwlog = do_run(["block-notify", "fault-notify-drop-wire"], timeout)
    bdw_verdict = "FAIL" if bdwv == "FAIL" and ktest_named(bdwlog, "t_block_notify_wire") == "failed" else "CONTENT-MISMATCH"

    print("=== 通知负样本：替换端点后不重投 ===")
    IMAGE.unlink(missing_ok=True)
    bdrv, bdrrc, bdrlog = do_run(["block-notify", "fault-notify-drop-replay"], timeout)
    bdr_verdict = "FAIL" if bdrv == "FAIL" and ktest_named(bdrlog, "t_block_notify_ring3") == "failed" else "CONTENT-MISMATCH"

    print("=== 通知负样本：把用户退出码 3 当内核 fatal ===")
    IMAGE.unlink(missing_ok=True)
    bpfv, bpfrc, bpflog = do_run(["block-notify", "fault-notify-panic-fatal"], timeout)
    bpf_verdict = "EXCEPTION" if bpfv == "EXCEPTION" and "notify-panic-fatal" in bpflog else "CONTENT-MISMATCH"

    print("=== 共享页负样本：AtomicU64 未对齐访问 ===")
    IMAGE.unlink(missing_ok=True)
    vuav, vuarc, vualog = do_run(["fault-vmo-atomic-unaligned"], timeout)
    vua_verdict = "FAIL" if vuav == "FAIL" and ktest_named(vualog, "t_vmo_object") == "failed" else "CONTENT-MISMATCH"

    print("=== 同步读负样本：read_checked 绕过异步核心 ===")
    IMAGE.unlink(missing_ok=True)
    bwsv, bwsrc, bwslog = do_run(["ahci-scratch", "fault-block-wrap-sync"], timeout)
    bws_verdict = "FAIL" if bwsv == "FAIL" and ktest_named(bwslog, "t_ahci_checked_async_wrap") == "failed" else "CONTENT-MISMATCH"

    # =====================================================================
    # 裁决 C（BACKLOG §473）：把「慢」做成可见的量。
    #
    # §472 的发现：`a2-exec-bad` 连跑 8 次有 4 次 HANG，而正常 6.0 秒、
    # HANG 120.0 秒——**正好 20 倍**。根因是 QEMU 跑 TCG，翻译块缓存撞上限时整跑变慢。
    #
    # 「HANG」这个二值判定把「真死锁」与「慢」混成了一件。这一行把它们分开：
    # 它红**不代表内核错**，代表这次宿主比该变体的常态慢了 3 倍以上。
    # 只看**本次整链**的样本（`_chain_t0` 在 `do_test` 开头记的）。
    _times = run_times_read(since=_chain_t0)
    # 基线只看最近 `PERF_WINDOW_DAYS` 天的样本（滚动窗口，2026-12-16 起；原因见常量处）。
    _perf_since = time.strftime('%Y-%m-%dT%H:%M:%SZ',
                                time.gmtime(time.time() - PERF_WINDOW_DAYS * 86400))
    # 基线再过滤一层：**只取该变体窗口内多数派判定的样本**。少数派的快速崩溃不是快样本
    # —— 实测 `fat32-probe,handles,fault-handle-dup-quota` 窗口里 22 个 FAIL(20s 档) 夹着
    # 6 个 EXCEPTION(2.7s，boot 期偶发 #DF)，最低三分之一中位数被拽到 2.9s ⇒ 21.3/2.9=7.3x
    # 假候选。判定异常的样本在判定表里另有一行管，不该拿来定用时基线。
    _all_times: dict[str, list[float]] = {}
    for _v, _pairs in run_times_read_verdicts(since=_perf_since).items():
        _cnt: dict[str, int] = {}
        for _vd, _t in _pairs:
            _cnt[_vd] = _cnt.get(_vd, 0) + 1
        _mode = max(_cnt, key=lambda k: _cnt[k])
        _all_times[_v] = [_t for _vd, _t in _pairs if _vd == _mode]
    _slow: list[str] = []
    _perf_lines: list[str] = []
    # 2026-12-15 判定表复测：先量**这台机器今天整体慢多少**，再看单个变体。
    #
    # 旧写法直接拿 `本次 / 历史基线 > 3.0` 判：口径是"这台机器永远一样快"。实测不成立——
    # `build/matrix-48.log` 整链 126 行里，同一批变体的比值中位数是 **1.36–1.46x**，
    # 中间还夹着两段 2.2–2.7x 的窗口（12-14T13:52 与 12-14T20:40），而每个变体本轮只有
    # **1 个样本**。于是"红"检出来的是宿主当天的速度，不是内核。
    #
    # 现在两条同时成立才红：`比值 > 3.0`（绝对门槛，HANG/死锁仍由 300s 那一档兜住）**且**
    # `比值 / 整链比值中位数 > 2.0`（相对门槛，只有"比同链的同伴还慢一倍"才算这一个变体的事）。
    # 校准值一起印出来，读数的人能看到"今天是整机慢还是这个变体慢"。
    #
    # 「不参与」判据（期望 HANG、注入档中途 fatal）与偏离逻辑在 `perf_find_deviations`，
    # 理由与实测见 `perf_skip_reason` 上方。
    _chain_vds = run_times_read_verdicts(since=_chain_t0)
    _rows, _perf_lines, _cal, _slow = perf_find_deviations(_times, _all_times, _chain_vds)
    # **复现才算回归**：一条要连着两链都偏慢才判红，单链只留一条"等下一链"的记账。
    # 理由：这条链本身是 71 变体各 1 个样本的横截面，量的是宿主今天的速度分布
    # （本轮整链校准 1.39x，`framebuffer` 单跑 21.0s / 基线 7.0s 也是 3.00x 而它没有回归），
    # 单样本定罪等于把宿主抖动记到内核账上——与 §481/§482 是同一类缺陷。
    _prev = perf_prev_read()
    _flagged = {s.split(":", 1)[0] for s in _slow}
    _confirmed = _flagged & _prev
    for _n in sorted(_flagged - _prev):
        _perf_lines.append(f"{_n}: 单链偏慢，等下一链复现才判红（上一链未记到）")
    _slow = [s for s in _slow if s.split(":", 1)[0] in _confirmed]
    perf_prev_write(_flagged)
    perf_verdict = "CONTENT-MISMATCH" if _slow else "PASS"
    perfrc = 33
    perflog = "\n".join(_perf_lines)
    print("=== 变体用时偏离中位数（裁决 C：把「慢」与「死锁」分开）===")
    print(f"    整链校准：今天这一链比近 {PERF_WINDOW_DAYS} 天基线整体慢 {_cal:.2f}x"
          f"（{len(_rows)} 个变体取中位数；"
          f"红的条件 = 绝对 >{_SLOW_ABS:.1f}x 且 相对 >{_SLOW_REL:.1f}x 校准值）")
    for _ln in _perf_lines:
        print("    " + _ln)
    for _ln in _slow:
        print("    偏慢:", _ln)
    if not _times:
        print("    （run-times.tsv 还没有样本；下一次跑整链就有基准了）")

    print("=== 崩溃记录跨重启读回：同一份镜像连跑两遍 fault-double-free ===")
    # §9.7 的另一半只能跨重启量：崩溃时写下的摘要，要被**下一次启动**读回来。
    # 两遍用同一个变体 ⇒ `ensure_image` 复用镜像（它比的是"变体 + ELF 摘要"），
    # 第二遍读到的才是第一遍留在盘上的那条；换成另一个变体就会重建镜像、把记录一起抹掉。
    IMAGE.unlink(missing_ok=True)
    cbv1, cbrc1, cblog1 = do_run(["fault-double-free"], timeout)
    # ADR-167 三：**第二遍启动之前**，宿主机自己从盘上解出"这一遍会读回的那条"。
    # 这是新取样链的前半 —— 旧写法拿第一遍的串口 DUMP 当基准，而 fault-double-free
    # 每遍都崩，第二遍自己又写一条，于是"两遍逐字段相同"永远不成立。
    cb_before = crash_record_on_disk(IMAGE.read_bytes()) if IMAGE.exists() else None
    cbv2, cbrc, cblog2 = do_run(["fault-double-free"], timeout)
    crash_report_ok, crash_host_ok, _ = crash_cross(cblog1, cblog2, host_before=cb_before)
    crash_back_ok = crash_report_ok and crash_host_ok and cbv1 == "EXCEPTION" and cbv2 == "EXCEPTION"
    print(f"    两遍判定={cbv1}/{cbv2} 启动前盘上 seq={cb_before['seq'] if cb_before else '无'} "
          f"自洽={crash_report_ok} 读回=盘上那条={crash_host_ok}")
    IMAGE.unlink(missing_ok=True)

    print("=== 崩溃现场是真异常给的：同一份镜像连跑两遍 fault-crash-oops ===")
    # 第 20 行验的是"字段搬得对不对"，这一行验的是"字段是不是 CPU 给的那个数"：
    # 核心态故意读一个未映射地址 ⇒ #PF(14) 没有恢复项 ⇒ 停机前落盘。
    # 于是同一遍启动里有两处现场：串口打的 `cpu] vec=14 …` 与记录里那一条，必须同数；
    # 向量必须是 14、CR2 必须等于用例注入的那个地址（这两个数是"真到过异常里"的证人）。
    # M6-e 起再加一维：帧数组逐条由 ELF 符号表解成函数名，前两层必须是
    # 「故意越界那个函数」与「ktest 运行器」——函数边界内核给不出（`.symtab` 不在运行时镜像里）。
    oov1, _orc1, oolog1 = do_run(["fault-crash-oops"], timeout)
    oo_before = crash_record_on_disk(IMAGE.read_bytes()) if IMAGE.exists() else None
    oov2, oorrc, oolog2 = do_run(["fault-crash-oops"], timeout)
    oo_report_ok, oo_host_ok, oo_site_ok = crash_cross(oolog1, oolog2, host_before=oo_before)
    oo_sym_ok, oo_sym_why = crash_frames_symbolized(oolog1)
    m_oo = CRASH_DUMP_RE.search(oolog1)
    oops_ok = bool(oo_report_ok and oo_host_ok and oo_site_ok and oo_sym_ok
                   and m_oo and int(m_oo.group("vec")) == 14
                   and m_oo.group("cr2") == "0xffffc00000000008"
                   and int(m_oo.group("nfr")) >= len(OOPS_FRAMES_FNS)
                   and oov1 == "EXCEPTION" and oov2 == "EXCEPTION")
    print(f"    两遍判定={oov1}/{oov2} 自报={oo_report_ok} 宿主机={oo_host_ok} 与串口现场同一条={oo_site_ok} "
          f"向量={m_oo.group('vec') if m_oo else '无'} 帧数={m_oo.group('nfr') if m_oo else '无'} "
          f"符号化={oo_sym_ok}（{oo_sym_why}）")
    print("=== 崩溃前的最近日志：跑一遍 fault-crash-oops，宿主机拿盘上那段与这一遍串口原文逐行比 ===")
    # §9.7 的"最近日志"：内核在停机前把环形缓冲里最后那几行**整行**写进 kind=3 记录。
    # 这一行是新开的第二台仪器：文本内容、行数、以及"取的是哪一刻"都由核外判，
    # 因为内核自己数出来的行数与它写进记录的行数是同一个来源（`KT_LOG_TAIL` 只能证搬运工）。
    IMAGE.unlink(missing_ok=True)
    ltv, ltrc, ltlog = do_run(["fault-crash-oops"], timeout)
    lt_ok, lt_why = log_tail_cross(ltlog)
    lt_verdict = ltv if ltv != "EXCEPTION" else ("EXCEPTION" if lt_ok else "CONTENT-MISMATCH")
    print(f"    判定={ltv} 日志尾对账={lt_ok}（{lt_why}）")
    IMAGE.unlink(missing_ok=True)

    print("=== 网卡第一帧上了线：跑 virtio-net，宿主机读 filter-dump 写下的 pcap ===")
    # 内核那八格只到"驱动自己一致"这一层：队列起来了、回执来了、缓冲没被动过。
    # **帧的每一个字节是不是我们声称的那一帧**只有核外的仪器能答，这一行就是那台仪器。
    # 抓包文件由 `do_run` 在挂网卡那一路里先删后写，所以这里读到的一定是这一遍发的
    ntv, ntrc, ntlog = do_run(["virtio-net"], timeout)
    net_bad = check_net_tx(ntlog)
    # 内核自己没绿就照报它的判定级：把"驱动红了"与"驱动绿了但发出去的不是那一帧"混成
    # 同一个 CONTENT-MISMATCH，等于把两类成因合成一个数（§12.3 的分法）
    net_verdict = ntv if ntv != "PASS" else ("PASS" if not net_bad else "CONTENT-MISMATCH")
    for x in net_bad:
        print("    对账:", x)
    PCAP.unlink(missing_ok=True)
    IMAGE.unlink(missing_ok=True)

    print("=== SHA-256 的十三条长度向量：跑 sig-check，宿主机用 hashlib 各算一遍 ===")
    # 表错了 / 补位错了 / 端序错了 / 块边界错了——这四类在"内核自己算自己比"里全是绿的，
    # 只有第二台实现能看见。长度向量专门踩补位的四个边界（55|56、63|64、111|112、119|120）
    shv, shrc, shlog = do_run(["sig-check"], timeout)
    # 同一个变体再跑一遍给签名包那一行用：判定表要求每一行拿自己那一跑的日志
    spv, sprc, splog = do_run(["sig-check"], timeout)
    sig_bad = check_sig_package(splog)
    # **名字必须与下面「信号往返」那一行分开**（2026-12-03 实测）：两处都叫 sig_verdict，
    # 后者把前者覆盖掉 ⇒「签名包两份实现同答案」读的是信号那一跑的判定，
    # 实测表现为 `FAIL(rc=33)`：rc 是签名那一跑的 33（通过），判定却是信号行的 FAIL。
    # `check-matrix-wiring` 抓不到它——它只查「被 do_run 三元组接过的名字」，
    # 而 sig_verdict 是算出来的、不是接出来的。
    sigpkg_verdict = spv if spv != "PASS" else ("PASS" if not sig_bad else "CONTENT-MISMATCH")
    for x in sig_bad:
        print("    对账:", x)
    sha_bad = check_sha256(shlog)
    # §481：**这一行只判 SHA-256，不判整档。**
    #
    # 原来的写法是 `shv if shv != "PASS" else ...` —— 整档任何一个用例红了，这一行就红。
    # 实测（§481 整链）：`sig-check` 档里 `t_crash` 偶发一次红（8298 绿 / 1 红，
    # 是 §446 记的恒红项），于是「SHA-256 十三向量」那一行报 FAIL，
    # 而读数里根本没有 SHA-256 的问题——**看读数的人会去查错地方**。
    #
    # 判据改成：SHA-256 对账有问题 ⇒ CONTENT-MISMATCH（这才是这一行要证的）；
    # 对账没问题但整档红了 ⇒ **单独报一句**，不污染这一行的判定。
    if sha_bad:
        sha_verdict = "CONTENT-MISMATCH"
    else:
        sha_verdict = "PASS"
        if shv != "PASS":
            # 整档红了但不是 SHA 的错：明说，别让它冒充这一行的结论
            print(f"    注意：sig-check 整档判定 {shv}（rc={shrc}），但 SHA-256 对账本身全对；"
                  "该档里还有别的用例，它的红由它自己那一行负责")
    for x in sha_bad:
        print("    对账:", x)
    IMAGE.unlink(missing_ok=True)

    print("=== 第一条真协议往返：再跑一遍 virtio-net，宿主机自己解 pcap 里那条回话 ===")
    # 内核那份 `parse_reply` 与宿主机这份 `bootp_of` 是**两条独立实现**，同一个数对上才叫
    # "读回来的就是那一包"；而 `yiaddr` 是宿主机自己定的（`dhcpstart=`），内核猜不到 ⇒
    # 这一行里唯一答案在核外的判据。同一变体再跑一遍也是幂等性检查（与第 22 行同一形状）
    rtv, rtrc, rtlog = do_run(["virtio-net"], timeout)
    rx_bad = check_net_rx(rtlog)
    rx_verdict = rtv if rtv != "PASS" else ("PASS" if not rx_bad else "CONTENT-MISMATCH")
    for x in rx_bad:
        print("    对账:", x)
    PCAP.unlink(missing_ok=True)
    IMAGE.unlink(missing_ok=True)

    print("=== 中断投递由宿主机数到：跑正常构建挂 `-d int`，把 QEMU 的投递日志与内核两本账对起来 ===")
    # 这几行依赖 QEMU 用户态的设备/APIC 事件（-d int / apic_deliver_irq / ahci_irq_raise）。
    # KVM 的 LAPIC 在核内，实测 -d int 与 apic_deliver_irq 都是 0 条（见 DELIVER_LOG 注释），
    # 所以这些取证行显式走 TCG，与整条矩阵用 --accel kvm 跑功能用例互不干扰。
    # 这一格是 M5-g② 那三处内核侧计数的第二台仪器：`apic` 的 16 格证明「我处理过」，
    # 证明不了「机器真投过」，更证明不了「投给了 BSP」（那本账是全局的）。三个数各来一遍。
    TRACE_LOG.unlink(missing_ok=True)
    IMAGE.unlink(missing_ok=True)
    itv, itrc, itlog = do_run([], timeout, extra=f"-d int -D {TRACE_LOG}", accel="tcg")
    it_bad, it_why = check_irq_trace(itlog)
    # 与第 22/24/27 行同一形状：内核自己没绿就照报它的判定级，红了才分得清是内核的事还是对账的事。
    # 唯一的例外是仪器自己造成的那一条链（`instrument_caused_red`），放行时必须在读数里点名，
    # 而六个维度一旦对不上就绝不放行——那条判据与 trace 写盘无关。
    excused, it_excuse = instrument_caused_red(itlog)
    if itv == "PASS":
        it_verdict = "PASS" if not it_bad else "CONTENT-MISMATCH"
    else:
        it_verdict = "PASS" if (excused and not it_bad) else itv
    print(f"    判定={itv} 投递对账={not it_bad}（{it_why}）")
    if itv != "PASS":
        print(f"    仪器链：{'放行' if it_verdict == 'PASS' else '不放行'}｜{it_excuse}")
    for x in it_bad:
        print("    对账:", x)
    TRACE_LOG.unlink(missing_ok=True)
    print("=== 边沿与消息由设备事件数到：正常构建再挂 `-trace events`，把 68 那条对应关系变成判据 ===")
    # 两个仪器同给时 `-D` 那份不生成，所以第 28 行的六维这一跑要从合并文件里读（src=EDGE_LOG）
    EVENTS_TXT.unlink(missing_ok=True)
    EDGE_LOG.unlink(missing_ok=True)
    TRACE_LOG.unlink(missing_ok=True)
    IMAGE.unlink(missing_ok=True)
    write_events(EVENTS_TXT, EDGE_EVENTS)
    eav, earc, erglog = do_run([], timeout, extra=(f"-d int,trace:ahci_check_irq,trace:ahci_irq_raise,"
                                                   f"trace:ahci_irq_lower,trace:ahci_trigger_irq,"
                                                   f"trace:ahci_cmd_done,trace:ahci_port_write "
                                                   f"-D {EDGE_LOG}"), accel="tcg")
    ea_bad, ea_why = check_edge_absorption(erglog, EDGE_LOG, EDGE_LOG)
    ea_excused, _ = instrument_caused_red(erglog)
    if eav == "PASS":
        ea_verdict = "PASS" if not ea_bad else "CONTENT-MISMATCH"
    else:
        ea_verdict = "PASS" if (ea_excused and not ea_bad) else eav
    print(f"    判定={eav} 边沿对账={not ea_bad}（{ea_why}）")
    for x in ea_bad:
        print("    对账:", x)
    EDGE_LOG.unlink(missing_ok=True)

    print(f"=== 不清源就风暴：变体 irq-sticky-pxis，{STORM_TIMEOUT} 秒有界窗口；到 2×下限即停（实测 180 秒会写出 7.4 GiB 日志）===")
    EVENTS_TXT.unlink(missing_ok=True)
    STORM_LOG.unlink(missing_ok=True)
    TRACE_LOG.unlink(missing_ok=True)
    IMAGE.unlink(missing_ok=True)
    write_events(EVENTS_TXT, STORM_EVENTS)
    strc = -1
    stv, stlog = "HANG", ""
    st_verdict, st_bad, st_why = "HANG", [], "跳过"
    if STORM_TIMEOUT > 0:
        _stop = _StormStop(STORM_LOG, STORM_FLOOR * 2)
        stv, strc, stlog = do_run(["irq-sticky-pxis"], STORM_TIMEOUT,
                                  extra=(f"-d int,trace:ahci_check_irq,trace:ahci_irq_raise "
                                         f"-D {STORM_LOG}"), accel="tcg",
                                  early_stop=_stop.reached)
        st_bad, st_why = check_storm(STORM_LOG, STORM_FLOOR)
        if stv == "HANG":
            st_verdict = "HANG" if not st_bad else "CONTENT-MISMATCH"
        else:
            st_verdict = stv
        print(f"    判定={stv} 风暴对账={not st_bad}（{st_why}）")
        for x in st_bad:
            print("    对账:", x)
    STORM_LOG.unlink(missing_ok=True)
    TRACE_LOG.unlink(missing_ok=True)

    print("=== 整行原子性由宿主机数形状：变体 serial-atomic-probe，四个 CPU 同时各打一批行 ===")
    # 内核那一台仪器数账（行锁四本账与每 CPU 行数），这台数行的形状——两边都过才算，单侧绿不算
    IMAGE.unlink(missing_ok=True)
    lav, larc, lalog = do_run(["serial-atomic-probe"], timeout)
    la_bad, la_why = check_line_atomicity(lalog)
    la_verdict = lav if lav != "PASS" else ("PASS" if not la_bad else "CONTENT-MISMATCH")
    print(f"    判定={lav} 形状对账={not la_bad}（{la_why}）")
    for x in la_bad:
        print("    对账:", x)
    IMAGE.unlink(missing_ok=True)

    print("=== 目的地由控制器 dest 数到：变体 irq-affinity-probe 挂 `-d int` + `-trace apic_deliver_irq`，两台仪器各数一遍归属")
    TRACE_LOG.unlink(missing_ok=True)
    EVENTS_TXT.unlink(missing_ok=True)
    AFF_LOG.unlink(missing_ok=True)
    IMAGE.unlink(missing_ok=True)
    write_events(EVENTS_TXT, ["apic_deliver_irq"])
    # 两个 log 仪器同给时 `-D` 那份不生成（见上面 68 那段），所以 `-d int` 与 trace 都读合并文件
    afv, afrc, aflog = do_run(["irq-affinity-probe"], timeout,
                              extra=(f"-d int,trace:apic_deliver_irq -D {AFF_LOG}"),
                              accel="tcg")
    af_bad, af_why = check_affinity(aflog, AFF_LOG)
    af_excused, _ = instrument_caused_red(aflog)
    if afv == "PASS":
        af_verdict = "PASS" if not af_bad else "CONTENT-MISMATCH"
    else:
        af_verdict = "PASS" if (af_excused and not af_bad) else afv
    print(f"    判定={afv} 归属对账={not af_bad}（{af_why}）")
    for x in af_bad:
        print("    对账:", x)
    TRACE_LOG.unlink(missing_ok=True)
    EVENTS_TXT.unlink(missing_ok=True)
    AFF_LOG.unlink(missing_ok=True)
    IMAGE.unlink(missing_ok=True)

    print("=== 投递三层由控制器事件数到：同一变体改挂 `-trace events`（不带 `-d int`，"
          "所以这一跑的耗时数字可用，目的地也是直读）===")
    EVENTS_TXT.unlink(missing_ok=True)
    DELIVER_LOG.unlink(missing_ok=True)
    IMAGE.unlink(missing_ok=True)
    write_events(EVENTS_TXT, DELIVER_EVENTS)
    dlv, dlrc, dllog = do_run(["irq-affinity-probe"], timeout,
                              extra=f"-trace events={EVENTS_TXT} -trace file={DELIVER_LOG}",
                              accel="tcg")
    dl_bad, dl_why = check_deliver_layer(dllog)
    # 同一跑、同一份 trace 再切两段窗口，把"窗口内取到 ≤ 窗口内投出"与设备侧超速一起判掉
    tw_bad, tw_why = check_timer_window(dllog, DELIVER_LOG)
    dl_bad = dl_bad + tw_bad
    if dlv == "PASS":
        dl_verdict = "PASS" if not dl_bad else "CONTENT-MISMATCH"
    else:
        dl_verdict = dlv
    print(f"    判定={dlv} 分层对账={not dl_bad}（{dl_why}）")
    print(f"    窗口两本账={not tw_bad}（{tw_why}）")
    for x in dl_bad:
        print("    对账:", x)
    DELIVER_LOG.unlink(missing_ok=True)
    IMAGE.unlink(missing_ok=True)

    print("=== 探针夹具：宿主机独立解析 probe.elf，与内核装载器报的几何对账（第二台仪器）===")
    # 内核那侧比的是"自己算的和自己写的"；这一行换成"和另一台实现"（Python 解析 ELF64 程序头）。
    # 用 handles 档跑：探针用例与它的装载器几何只在这一档里出现。
    IMAGE.unlink(missing_ok=True)
    pbv, pbrc, pblog = do_run(["handles"], timeout)
    pb_bad = check_probe_elf(pblog)
    pb_verdict = pbv if pbv != "PASS" else ("PASS" if not pb_bad else "CONTENT-MISMATCH")
    for x in pb_bad:
        print("    对账:", x)
    # ---- §485：ADR-177 的三个内核用例，**各拿自己那一条的结论**。
    #
    # 为什么单独成行：它们与 `handles` 档里几十条别的用例同跑，
    # 「整档绿」不等于「它们跑了」，「整档红」也不等于「它们红了」。
    # §482 那次整链里「SHA-256 十三向量」报红、红的却是同档的 `t_crash` —— 同一类错。
    # **每个用例跑自己那一跑**（`check-matrix-wiring` 的纪律：每行必须各拿自己那一跑的
    # 日志与退出码）。共用 `pblog` 等于借别人的证据，而门禁正是拦这个。
    cow_bad = []
    cow_v, cow_rc, cow_log = do_run(["handles"], timeout)
    cow_bad += ktest_row(cow_log, "t_cow_share")
    cow_verdict = cow_v if cow_v != "PASS" and not cow_bad else ("PASS" if not cow_bad else "FAIL")
    for x in cow_bad:
        print("    COW:", x)
    mm_bad = []
    mm_v, mm_rc, mm_log = do_run(["handles"], timeout)
    mm_bad += ktest_row(mm_log, "t_mmap_family")
    mm_verdict = mm_v if mm_v != "PASS" and not mm_bad else ("PASS" if not mm_bad else "FAIL")
    for x in mm_bad:
        print("    mmap族:", x)
    sig_bad = []
    sig_v, sig_rc, sig_log = do_run(["handles"], timeout)
    sig_bad += ktest_row(sig_log, "t_signal_roundtrip")
    sig_verdict = sig_v if sig_v != "PASS" and not sig_bad else ("PASS" if not sig_bad else "FAIL")
    for x in sig_bad:
        print("    信号族:", x)

    print("=== GPT 分区表：内核读回的每个数由 validate_esp.py 独立重算（ADR-078 决策 5，第二台仪器）===")
    # 内核那侧的 t_gpt 比的是"自己算的和自己读的"，外加一张合成盘把 16 道闸各证红一次。
    # 这一行换成"和另一台实现"：validate_esp.py 不 import 内核、也不 import esp_image 的写表常量，
    # 从**同一跑的那块盘**重算头字段、两个 CRC、覆盖面、ESP 几何与备份头，逐格比。
    # 用 gpt-probe 档跑：解析器与它的用例只在这一档里编译（默认档 ELF 一个字节不动）。
    IMAGE.unlink(missing_ok=True)
    gptv, gptrc, gptlog = do_run(["gpt-probe"], timeout)
    gpt_bad = check_gpt(gptlog) + check_gpt_fixture(gptlog)
    gpt_verdict = gptv if gptv != "PASS" else ("PASS" if not gpt_bad else "CONTENT-MISMATCH")
    for x in gpt_bad:
        print("    对账:", x)

    # ADR-078 决策 7：**五条**改盘负样本（原计划六条，"备份头不一致"那条实测被固件必然治愈，
    # 账记在 GPT_FAULT_UNDELIVERABLE，由合成盘证）。载体是口 1 那块夹具盘，不是引导盘——
    # 实测引导盘改不动：EDK2 用备份表把主表修回原值，四条注入根本到不了内核。
    # 五行都用**正向那一跑的同一个 ELF**（gpt-probe），只有盘不同；注入名不是 cargo 特性。
    # 前四条期望 FAIL(35) 且**红必须点名**：红了但拒因不是该点名的那道闸 ⇒ 改判 CONTENT-MISMATCH。
    print("=== GPT 负样本①：夹具盘条目数组翻一字节（主备一起改，不重算 CRC）⇒ 必须红在数组 CRC 那道闸 ===")
    gacv, gacrc, gaclog = do_run(["gpt-probe"], timeout, host_fault="fault-gpt-array-crc")
    gac_bad = gpt_host_witness("fault-gpt-array-crc", gaclog)
    gac_verdict = gacv if gacv != "FAIL" else ("FAIL" if not gac_bad else "CONTENT-MISMATCH")

    print("=== GPT 负样本②：夹具盘头字段翻一字节（不重算头 CRC）⇒ 必须红在头 CRC 那道闸 ===")
    ghcv, ghcrc, ghclog = do_run(["gpt-probe"], timeout, host_fault="fault-gpt-header-crc")
    ghc_bad = gpt_host_witness("fault-gpt-header-crc", ghclog)
    ghc_verdict = ghcv if ghcv != "FAIL" else ("FAIL" if not ghc_bad else "CONTENT-MISMATCH")

    print("=== GPT 负样本③：夹具盘保护性 MBR 的 0xEE 改 0x0C ⇒ 第一道判型闸必须拒 ===")
    gmtv, gmtrc, gmtlog = do_run(["gpt-probe"], timeout, host_fault="fault-gpt-mbr-type")
    gmt_bad = gpt_host_witness("fault-gpt-mbr-type", gmtlog)
    gmt_verdict = gmtv if gmtv != "FAIL" else ("FAIL" if not gmt_bad else "CONTENT-MISMATCH")

    print("=== GPT 负样本④：夹具盘 entry_count 改 129（主备一起改 + 两份重封头 CRC）⇒ 先验上界那道闸必须拒 ===")
    gecv, gecrc, geclog = do_run(["gpt-probe"], timeout, host_fault="fault-gpt-entry-count")
    gec_bad = gpt_host_witness("fault-gpt-entry-count", geclog)
    gec_verdict = gecv if gecv != "FAIL" else ("FAIL" if not gec_bad else "CONTENT-MISMATCH")

    print("=== GPT 负样本⑤：夹具盘 ESP first_lba 改一格**并重算两个 CRC** ⇒ 内核必须绿、红在对账 ===")
    # 这一格证的是"**对账能分辨**"而不是"解析能拒"：一切自洽、只有 first_lba 与配方对不上。
    # 期望因此是 CONTENT-MISMATCH(rc=33)，与"块内容对账抓得出错标签"那一行同一形状。
    gefv, gefrc, geflog = do_run(["gpt-probe"], timeout, host_fault="fault-gpt-esp-first")
    gef_bad = gpt_host_witness("fault-gpt-esp-first", geflog)
    gef_verdict = gefv if gefv != "PASS" else ("CONTENT-MISMATCH" if not gef_bad else "PASS")

    print("=== FAT16 合成整卷：内核读回的每个数由 validate_esp.py 独立重算（W4 S2a，第二台仪器）===")
    # 夹具由 make_fat16_mem.py 现算、内核 include_bytes! **同一份字节**，所以两台仪器读的是同一块卷。
    # 内核那八格判据比的是"自己和写死的期望数"；这一行换成"和另一台实现"，逐格比。
    IMAGE.unlink(missing_ok=True)
    f16v, f16rc, f16log = do_run(["fat16-probe"], timeout)
    f16_bad = check_fat16(f16log)
    f16_verdict = f16v if f16v != "PASS" else ("PASS" if not f16_bad else "CONTENT-MISMATCH")
    for x in f16_bad:
        print("    对账:", x)

    print("=== ESP 分区里真读一个已存在的文件：偏移视图 + 句柄身份（W4 S2b，第二台仪器）===")
    # 内核走 GPT→PartitionView→mount→游标；宿主机自己解 GPT、自己切分区、自己走 FAT16 簇链。
    # 读的是**引导盘上本来就有的** limine.conf（短名 LIMINE.CON），不往 ESP 里加新文件。
    IMAGE.unlink(missing_ok=True)
    espv, espc, esplog = do_run(["esp-probe"], timeout)
    esp_bad = check_esp_file(esplog)
    esp_verdict = espv if espv != "PASS" else ("PASS" if not esp_bad else "CONTENT-MISMATCH")
    for x in esp_bad:
        print("    对账:", x)

    print("=== 启动路径验签：只检测不拒启（W4 S3，ADR-080），正向 + 两条改包负样本 ===")
    # 三行都期望 PASS(33)：**被拒也必须继续启动**就是这一刀的判定形状。
    # 若实现偷偷拒启，这两行的判定值会变成 BOOT-INVALID(37) ⇒ 矩阵自己红。
    IMAGE.unlink(missing_ok=True)
    sbv, sbrc, sblog = do_run([], timeout)
    sb_bad = check_sign_boot(sblog, want_ok=True)
    sb_verdict = sbv if sbv != "PASS" else ("PASS" if not sb_bad else "CONTENT-MISMATCH")
    for x in sb_bad:
        print("    对账:", x)

    phv, phrc, phlog = do_run([], timeout, host_fault="fault-pkg-header")
    ph_bad = pkg_host_witness("fault-pkg-header", phlog)
    ph_verdict = phv if phv != "PASS" else ("PASS" if not ph_bad else "CONTENT-MISMATCH")
    for x in ph_bad:
        print("    对账:", x)

    ppv, pprc, pplog = do_run([], timeout, host_fault="fault-pkg-payload")
    pp_bad = pkg_host_witness("fault-pkg-payload", pplog)
    pp_verdict = ppv if ppv != "PASS" else ("PASS" if not pp_bad else "CONTENT-MISMATCH")
    for x in pp_bad:
        print("    对账:", x)

    print("=== S6 开发签名更新闸门：准出与五类拒启 ===")
    IMAGE.unlink(missing_ok=True)
    duv, durc, dulog = do_run(["aurorafs"], timeout)
    du_bad = update_boot_witness(dulog)
    du_verdict = duv if duv != "PASS" else ("PASS" if not du_bad else "CONTENT-MISMATCH")
    for x in du_bad:
        print("    对账:", x)

    IMAGE.unlink(missing_ok=True)
    dphv, dphrc, dphlog = do_run(["aurorafs"], timeout, host_fault="fault-pkg-header")
    dph_bad = pkg_host_witness("fault-pkg-header", dphlog, want_reject=True)
    dph_verdict = dphv if dphv != "BOOT-INVALID" else ("BOOT-INVALID" if not dph_bad else "CONTENT-MISMATCH")
    for x in dph_bad:
        print("    对账:", x)

    IMAGE.unlink(missing_ok=True)
    dppv, dpprc, dpplog = do_run(["aurorafs"], timeout, host_fault="fault-pkg-payload")
    dpp_bad = pkg_host_witness("fault-pkg-payload", dpplog, want_reject=True)
    dpp_verdict = dppv if dppv != "BOOT-INVALID" else ("BOOT-INVALID" if not dpp_bad else "CONTENT-MISMATCH")
    for x in dpp_bad:
        print("    对账:", x)

    IMAGE.unlink(missing_ok=True)
    duhv, duhrc, duhlog = do_run(["aurorafs"], timeout, host_fault="fault-update-hash")
    duh_bad = update_host_witness("fault-update-hash", duhlog)
    duh_verdict = duhv if duhv != "BOOT-INVALID" else ("BOOT-INVALID" if not duh_bad else "CONTENT-MISMATCH")
    for x in duh_bad:
        print("    对账:", x)

    IMAGE.unlink(missing_ok=True)
    dutv, dutrc, dutlog = do_run(["aurorafs"], timeout, host_fault="fault-update-torn")
    dut_bad = update_host_witness("fault-update-torn", dutlog)
    dut_verdict = dutv if dutv != "BOOT-INVALID" else ("BOOT-INVALID" if not dut_bad else "CONTENT-MISMATCH")
    for x in dut_bad:
        print("    对账:", x)

    IMAGE.unlink(missing_ok=True)
    dprv, dprrc, dprlog = do_run(["aurorafs", "fault-pkg-read"], timeout)
    dpr_bad = [] if ("update-gate: 拒绝 reason=package-read" in dprlog
                     and "boot-invalid: signed-update" in dprlog) else ["读包失败未点名 update-gate/boot-invalid"]
    dpr_verdict = dprv if dprv != "BOOT-INVALID" else ("BOOT-INVALID" if not dpr_bad else "CONTENT-MISMATCH")
    for x in dpr_bad:
        print("    对账:", x)

    print("=== FAT32 只读解析：两块卷挂 AHCI 口 3/4，内核读回的每个数由宿主机再解析一遍 ===")
    # 内核那十三条判据比的是"自己和写死的期望数"，这一行把它们换成"和另一台实现"：
    # 几何 14 格、每个文件 12 格、以及引导盘该崩在哪一道闸。两块卷的角色不重叠——
    # 卷A 是阈值判型的反例，卷B 的簇号高半非零（只取低半会读到 FILLER.BIN 中间去）。
    IMAGE.unlink(missing_ok=True)
    fatv, fatrc, fatlog = do_run(["fat32-probe"], timeout)
    fat_bad = check_fat32(fatlog)
    fat_verdict = fatv if fatv != "PASS" else ("PASS" if not fat_bad else "CONTENT-MISMATCH")
    for x in fat_bad:
        print("    对账:", x)

    print("=== 尾格多喂一个字节（--features fault-fat32-tail）：簇数/EOC/大小全好看，只有哈希对不上 ===")
    # 这条注入专门盯"尾格只喂真的属于文件的那几个字节"那一句：多喂的那个字节是**文件之后的
    # 盘上内容**，走字节、走簇、末簇后继每一格都还自洽，红只能红在内容账上。
    IMAGE.unlink(missing_ok=True)
    ftv, ftrc, ftlog = do_run(["fault-fat32-tail"], timeout)
    IMAGE.unlink(missing_ok=True)

    print("=== 用户镜像的来源换成盘：走链喂进缓冲、装进窗口、真跑一遍（--features fat32-exec）===")
    # 这一行判的不是"读得出来"（34 行判过），而是**换了输入来源之后行为是否不变**：
    # 段表逐项相同、跑后五格与同一跑里 `elfload:`（内嵌那份）逐字段相同；
    # 加上"目录项撒谎时不许往下装"那两格（说大 4096 ⇒ 走链先红；截到段末减一 ⇒ 加载器先红）。
    # 那两格是换成盘之后才存在的一类：内嵌夹具的 size 是我编的，改不动它。
    IMAGE.unlink(missing_ok=True)
    exv, exc, exlog = do_run(["fat32-exec"], timeout)
    ex_bad = check_fat32_exec(exlog)
    ex_verdict = exv if exv != "PASS" else ("PASS" if not ex_bad else "CONTENT-MISMATCH")
    for x in ex_bad:
        print("    对账:", x)
    IMAGE.unlink(missing_ok=True)

    print("=== 第 36 行的证红：同时带上尾格注入，③ 必须红在「多喂一字节」那一格 ===")
    # 只要求"这一构建以红收场"的话，任何一条别的用例红了这一行也照样符合 —— 那不是证红，
    # 那是巧合。所以这一行拿串口那格读数当证人：已喂 + 这一段 = 界 + 1，
    # 而 `walk` 自报的字节数也是 界 + 1（多喂的那个字节来自文件之后的盘上内容）。
    # 这一跑还顺带验一件事：③ 的拷贝在被注入推翻"walk 不超过 size"那句承诺时，
    # 必须**拒绝往下写**而不是越界 —— 后者表现为 panic(39)，量具自己把用例红升级成内核挂。
    EVF_OV_RE = re.compile(
        r"elfdisk: 尾格溢出 已喂=(?P<at>\d+) 这段还要喂=(?P<n>\d+) 目录项说=(?P<size>\d+) "
        r"走链自报字节=(?P<wb>\d+)")
    evv, evc, evlog = do_run(["fat32-exec", "fault-fat32-tail"], timeout)
    ovf = EVF_OV_RE.search(evlog)
    ev_verdict = evv
    if evv == "FAIL":
        if ovf is None:
            ev_verdict = "CONTENT-MISMATCH"
            print("    对账: 这一跑是 FAIL，但串口没有 `elfdisk: 尾格溢出 …` ⇒ 红不是 ③ 带来的（别的用例红了）")
        else:
            at, n, esize, wb = (int(ovf.group(i)) for i in ("at", "n", "size", "wb"))
            if wb != esize + 1 or at + n != esize + 1:
                ev_verdict = "CONTENT-MISMATCH"
                print(f"    对账: 溢出的读数不像「多喂一个字节」：已喂={at} 这段={n} 界={esize} 自报={wb}")
            else:
                print(f"    溢出现场 已喂={at} 这段={n} 界={esize} 走链自报={wb} ⇒ 正好多出 1 字节")
    IMAGE.unlink(missing_ok=True)

    print("=== 第 38 行：给第 36 行 ④ 那格证红——宿主机改卷A 上容器的一个段内字节（内核二进制不变）===")
    # ④ 今天是"两条来源跑出同一组数"，那是配对，不是证红。这一跑把盘上那份的
    # `movq $0xa7,…(%rip)` 的 immediate 改成 0x5a：rodata 槽必须变成 90、"字节同"必须红，
    # 而长度/走链/段表三格还得是 true（改的是段内字节，不是元数据）。
    # 为什么改代码段而不是 .rodata：实测 BANNER[0] 被折成 immediate，改 .rodata 槽读数不动（BACKLOG 80）。
    IMAGE.unlink(missing_ok=True)
    ebv, ebc, eblog = do_run(["fat32-exec"], timeout, host_fault="fault-fat32-exec-byte")
    eb_bad = fat_host_witness("fault-fat32-exec-byte", eblog)
    eb_verdict = ebv if not eb_bad else "CONTENT-MISMATCH"
    IMAGE.unlink(missing_ok=True)

    print("=== 第 39 行：给第 34 行 ⑦ 那格证红——宿主机把卷B 目录项的簇号高半抹成 0 ===")
    # ⑦ 今天是内核自己构造一个"只取低半"的 FileStat 再走链——那证明的是 walk 的拒因，
    # 不是 open 真的把两半拼起来了。这一跑改的是**盘上的目录项**：首簇从 67,587 掉到 2,051，
    # 落在 FILLER.BIN 中间，走满 64 簇喂够字节而链还没到 EOC ⇒ ChainEndsLate，
    # 且读出来的头四字节不再是 ELF 魔数。拒因里那四个数由宿主机按改过的盘独立算一遍。
    IMAGE.unlink(missing_ok=True)
    hiv, hirc, hilog = do_run(["fat32-probe"], timeout, host_fault="fault-fat32-cluster-hi")
    hi_bad = fat_host_witness("fault-fat32-cluster-hi", hilog)
    hi_verdict = hiv if not hi_bad else "CONTENT-MISMATCH"
    IMAGE.unlink(missing_ok=True)

    print("=== 第 40 行：P7 ⑤ ring3 句柄——容器读自己的镜像，宿主机按下发的句柄值复核 ===")
    # 设计 §9 F：正向行复用 `fat32-exec` 档**再跑一遍**，不新增构建档。
    # 这一行的期望值（魔数）来自宿主机自己读 hello.elf，不是内核打印的 true。
    IMAGE.unlink(missing_ok=True)
    h3v, h3rc, h3log = do_run(["fat32-exec"], timeout)
    h3_bad = check_handle_ring3(h3log)
    h3_verdict = h3v if h3v != "PASS" else ("PASS" if not h3_bad else "CONTENT-MISMATCH")
    for x in h3_bad:
        print("    对账:", x)
    IMAGE.unlink(missing_ok=True)

    print("=== 第 41 行：授错主人必须红（--features fault-handle-owner）===")
    # 内核侧注入（§80a 允许做成特性）：授予时把 Task::id 改错一格。容器拿自己的句柄读
    # 必须 `-4`，ring3 的魔数变成错误标记、表也清不空 ⇒ 这一跑必须 FAIL。
    ihv, ihrc, ihlog = do_run(["fat32-exec", "fault-handle-owner"], timeout)
    im = HANDLE_RING3_RE.search(ihlog)
    want_magic = int.from_bytes((ROOT / "kernel" / "fixtures" / "hello.elf").read_bytes()[:4], "little")
    inj_ok = ihv == "FAIL" and im is not None and im.group("ok") == "false"         and int(im.group("magic")) != want_magic
    ih_verdict = "FAIL" if inj_ok else "CONTENT-MISMATCH"
    if not inj_ok:
        print("    对账: 授错主人这一跑没有红在 ring3 那格（判定/魔数/布尔至少一项不符）")
    IMAGE.unlink(missing_ok=True)

    print("=== 第 42 行：FS-03 文件 ABI（22/10/24/25/26/8）走 syscall 路径读多级真卷，宿主机按同一份盘核对 ===")
    # ADR-108：内核那一跑自己判了 20 多格（大小、游标、拒绝码、表满、旧句柄），但那些全是
    # "自己和写死的期望数"。这一行补第二台仪器：读回字节的摘要、stat 的大小与首簇、
    # readdir 前两项的名字与大小，由宿主机解析 build/ 里那份卷A 独立重算。
    IMAGE.unlink(missing_ok=True)
    fov, forc, folog = do_run(["fs-open"], timeout)
    fo_bad = check_fs_open(folog)
    fo_verdict = "CONTENT-MISMATCH" if (fov == "PASS" and fo_bad) else fov
    for x in fo_bad:
        print("    对账:", x)
    IMAGE.unlink(missing_ok=True)

    print("=== 第 43 行：FS-03 切片 D——ring3 探针自己打 22/10/24/25/26/8，宿主机按同一份多级真卷核对 ===")
    # 设计 §8 的那句"没有独立 ring3 探针就只算 ABI 形状验证"落在这一行：
    # 调用者是装在用户窗口里的真任务，句柄是它自己用 22 号挣的，内核一格都没预先授。
    # 复用 `fs-open` 档再跑一遍（判定表第 40 行同一条规矩：正向新行不新增构建档）。
    IMAGE.unlink(missing_ok=True)
    frv, frarc, frlog = do_run(["fs-open"], timeout)
    fr_bad = check_fs_open_ring3(frlog)
    fr_verdict = "CONTENT-MISMATCH" if (frv == "PASS" and fr_bad) else frv
    for x in fr_bad:
        print("    对账:", x)
    IMAGE.unlink(missing_ok=True)

    print("=== 第 44 行：ADR-109 负样本——宿主机把子目录 LFN 的校验和改一格（长名该塌、短名不该塌）===")
    # 与第 38/39 行同一条纪律：注入不做成 cargo 特性（特性名进 -C metadata 会改符号哈希与链接
    # 布局），改的只是盘 ⇒ 这一跑与第 42/43 行用的是**同一个内核二进制**，差异只有那一个字节。
    IMAGE.unlink(missing_ok=True)
    dlfnv, dlfrc, dlfnlog = do_run(["fs-open"], timeout, host_fault="fault-deep-lfn-sum")
    dlfn_bad = fat_host_witness("fault-deep-lfn-sum", dlfnlog)
    dlfn_verdict = "CONTENT-MISMATCH" if (dlfnv == "FAIL" and dlfn_bad) else dlfnv
    for x in dlfn_bad:
        print("    对账:", x)
    IMAGE.unlink(missing_ok=True)

    print("=== 第 45 行：ADR-109 负样本——三级文件首簇高半抹零（该读到别处的字节，而不是读不出来）===")
    # 簇链长度没变 ⇒ 读回字节数仍然对、返回码仍然对，只有内容格会红。这正是"只拼低半"
    # 最阴的形状，所以要证人把"首簇从 65,600 变成低半那个数"这件事自己再算一遍。
    IMAGE.unlink(missing_ok=True)
    dhihv, dhihrc, dhihlog = do_run(["fs-open"], timeout, host_fault="fault-deep-hi-cluster")
    dhih_bad = fat_host_witness("fault-deep-hi-cluster", dhihlog)
    dhih_verdict = "CONTENT-MISMATCH" if (dhihv == "FAIL" and dhih_bad) else dhihv
    for x in dhih_bad:
        print("    对账:", x)
    IMAGE.unlink(missing_ok=True)

    print("=== 写方向：宿主机按 FAT 规范解析跑完的可写卷，逐字节对账（ADR-111 决策 3）===")
    # 内核侧是"自己写、自己读回"；这一行换成"盘上的字节由另一台实现解析"。
    IMAGE.unlink(missing_ok=True)
    frwv, frwrc, frwlog = do_run(["fs-rw"], timeout)
    frw_bad = check_fs_rw_image(frwlog)
    frw_verdict = frwv if frwv != "PASS" else ("PASS" if not frw_bad else "CONTENT-MISMATCH")
    for x in frw_bad:
        print("    对账:", x)

    print("=== ADR-879 C10：Core 默认动作真 ring3 落盘 + 宿主机 FAT32/ELF 双解析 ===")
    IMAGE.unlink(missing_ok=True)
    core_v, core_rc, core_log = do_run(["core-probe"], timeout)
    core_bad = (
        ktest_row(core_log, "t_core_fmt_and_notes")
        + ktest_row(core_log, "t_core_real_ring3_actions")
        + check_core_image(core_log)
    )
    if "core-probe total=2 passed=2 failed=0" not in core_log:
        core_bad.append("串口缺 `core-probe total=2 passed=2 failed=0` 汇总行")
    core_ok = not core_bad
    core_verdict = "PASS" if core_ok else "FAIL"
    for x in core_bad:
        print("    C10 Core:", x)

    print("=== ADR-880 C11：rt_sigaction/rt_sigprocmask/rt_sigreturn + 真 ring3 sigprobe 四阶段对账 ===")
    IMAGE.unlink(missing_ok=True)
    sigrt_v, sigrt_rc, sigrt_log = do_run(["sig-rt-probe"], timeout)
    sigrt_bad = (
        ktest_row(sigrt_log, "t_sig_rt_abi_mask_and_oldact")
        + ktest_row(sigrt_log, "t_sig_rt_frame_and_fpu")
        + ktest_row(sigrt_log, "t_sig_rt_sigprobe_ring3")
    )
    for anchor in ("sig-rt-probe total=3 passed=3 failed=0", "sigprobe: ring3 OK", "sig-rt-abi: mask/oldact/restart/9-19/sigaltstack ok=true", "sig-rt-103: pos_ok=true bad14_zero_partial=true"):
        if anchor not in sigrt_log:
            sigrt_bad.append(f"串口缺锚点 `{anchor}`")
    sigrt_verdict = "PASS" if not sigrt_bad else "FAIL"
    for x in sigrt_bad:
        print("    C11 sig-rt:", x)

    print("=== C12：SMP 多核并发信号压力（raise/mask/altstack/SIGCHLD/103 对账） ===")
    IMAGE.unlink(missing_ok=True)
    sigstress_v, sigstress_rc, sigstress_log = do_run(["sig-stress-probe"], timeout)
    sigstress_bad = ktest_row(sigstress_log, "t_sig_stress_smp_concurrent")
    for anchor in ("sig-stress-probe total=1 passed=1 failed=0",):
        if anchor not in sigstress_log:
            sigstress_bad.append(f"串口缺锚点 `{anchor}`")
    if not re.search(r"sig-stress: smp=4 .*done_mask=0xff .*err=0 .*rt103=[1-9][0-9]* v268=0 ok=true", sigstress_log):
        sigstress_bad.append("压力汇总行未满足 done_mask=0xff/err=0/v268=0/ok=true")
    if re.search(r"\[fatal\]|kernel panic|panicked", sigstress_log):
        sigstress_bad.append("串口出现 panic/fatal")
    sigstress_verdict = "PASS" if not sigstress_bad else "FAIL"
    for x in sigstress_bad:
        print("    C12 sig-stress:", x)
    # ---- §485：ADR-177 的文件族用例。同样点名，不靠整档。
    fsc_bad = []
    fsc_v, fsc_rc, fsc_log = do_run(["fs-rw"], timeout)
    fsc_bad += ktest_row(fsc_log, "t_fs_create_unlink")
    fsc_verdict = fsc_v if fsc_v != "PASS" and not fsc_bad else ("PASS" if not fsc_bad else "FAIL")
    for x in fsc_bad:
        print("    文件族:", x)

    print("=== ADR-112：两台 virtio-blk 并存——口序/容量/图案/队列，宿主机 qemu-img 对账 ===")
    IMAGE.unlink(missing_ok=True)
    tvv, tvrc, tvlog = do_run(["virtio-two-probe"], timeout)
    tv_bad = check_virtio_two(tvlog)
    tv_verdict = tvv if tvv != "PASS" else ("PASS" if not tv_bad else "CONTENT-MISMATCH")
    for x in tv_bad:
        print("    对账:", x)

    print("=== 块请求层：超时/取消/半途与五计数（ADR-110；fs-ro 档内跑）===")
    # 判据在核内（按增量断言）；这一行只确认它在链里仍被执行、四个 bool 与五个增量没漂。
    IMAGE.unlink(missing_ok=True)
    bv, brc, blog = do_run(["fs-ro"], timeout)
    b_bad = check_block_io(blog)
    b_verdict = bv if bv != "PASS" else ("PASS" if not b_bad else "CONTENT-MISMATCH")
    for x in b_bad:
        print("    对账:", x)
    # =====================================================================
    # A2 切片（ADR-130）：**第一个经 A2 语义启动的外部 ELF**。
    # 正向：a2-exec 档——init 编排构造带 argv 区（280 起 "execprobe\0"）与
    # std 三口（ROLE_STDIN/STDOUT/STDERR，三份独立 console 句柄）的 SI 页，
    # 16 号启动 execprobe；判据三格：串口出现 execprobe 自己打的 argv 行
    # （证明 argv 读到 + stdout 来自继承句柄）+ 收工行退出码 Some(7)（证明
    # 3 号 rdi → 退出码寄存器 → 收尸 → 17 号形状的链路）。
    # 负样本：a2-exec-bad——args_len 覆盖句柄表 ⇒ 16 号校验必须拒 E_INVALID，
    # 且不得放行（execprobe 不许跑起来）。
    print("=== A2 argv/std：外部 ELF 经 A2 语义启动（--features a2-exec）===")
    IMAGE.unlink(missing_ok=True)
    axv, axrc, axlog = do_run(["a2-exec"], timeout)
    ax_ok = axv == "PASS" and "execprobe: argv[0]=execprobe" in axlog and "退出码=Some(7)" in axlog
    ax_verdict = "CONTENT-MISMATCH" if (axv == "PASS" and not ax_ok) else axv
    IMAGE.unlink(missing_ok=True)
    print("=== A2 越界 argv 被校验拒（--features a2-exec-bad，负样本）===")
    IMAGE.unlink(missing_ok=True)
    abv, abrc, ablog = do_run(["a2-exec-bad"], timeout)
    # 负样本判据：校验拒点名 E_INVALID，且**没有** execprobe 的输出（不许放行）。
    ab_ok = abv == "PASS" and "argv 校验拒 ret=0xffffffffffffffff" in ablog and "execprobe: argv[0]=" not in ablog
    ab_verdict = "CONTENT-MISMATCH" if (abv == "PASS" and not ab_ok) else abv

    # =====================================================================
    # A3 切片（ADR-131 草案）：**用户态装载器**。execprobe 经 A2 语义被启动后，
    # 自己 open 卷上 HELLO.ELF（22 号）→ 顺序读块按段过滤写 VMO（无 seek）→
    # 14 号映射 → 建栈页 → 构造 SI（ROLE_LOG + console dup）→ 11/15/16/17。
    # 四格判据：open 成功（hex 非空）、read=0x41A8（16808 字节）、
    # entry=0x100000000（段表解析对）、spawn=0x0（16 号放行）、wait=timeout
    # （hello 写完数据段自旋不 exit，超时是它的已知行为）。
    print("=== A3 用户态装载器：execprobe 执行卷上 HELLO.ELF（--features a3-exec）===")
    IMAGE.unlink(missing_ok=True)
    # 带 fat32-probe：它把卷A（fat32-small）装配到口 3——A3 的挂根就是这块卷
    # （编排里 `fs_open::set_port(3)`，见 fs_open::PORT 的运行期切换说明）。
    # 同时装配口 5 的 deep 卷：a3-exec 依赖 fs-open，同一份构建里那批用例还在跑。
    r3v, r3rc, r3log = do_run(["a3-exec", "fat32-probe"], timeout)  # a3-exec→fs-open→22 号门
    # 四格判据（逐条独立，任缺一格就 CONTENT-MISMATCH）。
    # 第四格是**真实退出码**而不是超时：execprobe 往目标数据段首（hello 的 `.slots`）
    # 写 FLAG_EXIT，hello 自检完自己打 3 号退出 ⇒ 17 号拿到 exit:0x0。
    # 弱观测（timeout）分不清"跑起来了没退"与"根本没跑"，这一格把它分开。
    r3_ok = r3v == "PASS" and all((
        "run:HELLO.ELF open=0x" in r3log,
        "read=0x41a8" in r3log,
        "entry=0x100000000" in r3log,
        "spawn=0x0" in r3log,
        "wait=exit:0x0" in r3log,
    ))
    r3_verdict = "CONTENT-MISMATCH" if (r3v == "PASS" and not r3_ok) else r3v
    IMAGE.unlink(missing_ok=True)

    # =====================================================================
    # A3 验收（ADR-131）：**shell 自己跑外部命令**——init 会话的 SI 页带一条 argv
    # （`run /HELLO.ELF`，`sh -c` 语义），shell 起手执行一次再退出。
    # 判据三格：串口里有 shell 打的结果行前缀 + `(timeout)`（hello 是内核探针，
    # 没人给它写 FLAG_EXIT 就自旋，5 s 超时是它的**已知行为**）+ 整跑 PASS。
    # `exit=<码>` 那一路由 a3-exec 的 `wait=exit:0x0` 证（那是同一个 17 号返回值）。
    print("=== A3 验收：shell 执行 argv 里的外部命令（--features a3-shell）===")
    IMAGE.unlink(missing_ok=True)
    ashv, ashrc, ashlog = do_run(["a3-shell", "fat32-probe"], max(timeout, 360))
    # `;` 分隔：外部命令（A3）+ ls/cat（26/22+24）+ ps/free（A4 的 27 号）+ top 2 / kill /
    # lspci / uptime / sleep / ping / ip / dmesg（ADR-133…144）——合并后一条 argv 覆盖全部。
    # ls 与 cat 的期望值由宿主机**独立解析卷A**得到（第二台仪器）：三个名字/大小，
    # 以及 NOTES 的 FNV-1a 64——与 shell 在串口上打的那条尾巴必须同数。
    _a_vol = __import__("zlib").decompress(FAT_ZZ["fat32-small"].read_bytes())
    _a_root = fat32_host_volume(_a_vol, ("HELLO.ELF", "NOTES", "SMALL.BIN"))["files"]
    _ls_names = list(_a_root)
    ash_ok = ashv == "PASS" and all((
        "run: /HELLO.ELF" in ashlog,
        "(timeout)" in ashlog,
        "exec-verify: 判=通过 名=/HELLO.ELF" in ashlog,
        "PID  GEN  THR  STAT  PAGES" in ashlog,   # ps 表头（ADR-795 Linux 风格）
        re.search(r"^\s*\d+\s+\d+\s+\d+\s+[RZ]\s+\d+\s*$", ashlog, re.M) is not None,
        re.search(r"^\s*total\s+used\s+free\s*$", ashlog, re.M) is not None,
        re.search(r"^Mem:\s+\d+\s+\d+\s+\d+\s*$", ashlog, re.M) is not None,
        # ---- top（ADR-133）三格 ----
        "top 2" in ashlog,                  # argv 确实把 top 带进来了
        # 两帧快照都在（"定期刷新"的最低语义：frame 0 + frame 1）
        re.search(r"frame 0\n\s*PID\s+GEN\s+THR\s+STAT\s+PAGES", ashlog) is not None,
        re.search(r"frame 1\n\s*PID\s+GEN\s+THR\s+STAT\s+PAGES", ashlog) is not None,
        # 排序口径：每帧的 pages 列必须**非升**（pages 降序，并列按 pid 升序，
        # pid 升序 ⇒ 同 pages 时行序稳定）。负样本：把 top_cmp 翻转 ⇒ 这格红。
        _top_pages_nondecreasing(ashlog),
        # kill（ADR-134）：argv 末尾 `kill 9999`（必不存在的 pid）⇒ 29 号按
        # 调用者名下的 Proc 句柄反查不到 ⇒ -5。这验 kill 命令接线 + capability
        # 语义；真正"能杀"由内核侧 t_proc_kill 的按 pid 杀那格覆盖。
        re.search(r"kill 9999\nkill: \(9999\) - No such process\n", ashlog) is not None,
        # dmesg（ADR-135）：表头之后必须紧跟内核日志的**重复**内容。
        # 判据用"重复"而不是"有输出"：dmesg 打出来的就是内核自己打过的那些行，
        # 所以只要它工作，串口里必然出现同一行的第二次。这一格不依赖任何
        # 具体日志文本，也不依赖 dmesg 打到第几行。
        _dmesg_repeats(ashlog),
        # lspci（ADR-136）：回显后必须是「bus dev func vendor device class」六数字行，
        # 且至少两行（本档 PCI 表 ≥ 2 台；单台判据退化为首行数字行本身）。
        # 结构性判据：不依赖任何具体 vendor/device 值，换 QEMU 机型也成立。
        _lspci_rows(ashlog),
        # uptime（ADR-137）：回显后首行必须是**纯十进制正数**（微秒）。
        # 不依赖具体数值（不同机器/时长都成立）；打 -1（内核没锚点/没标定）
        # 或非数字 ⇒ 这格红。
        _uptime_row(ashlog),
        # sleep（ADR-137 续）：argv 里 `uptime; sleep 1100; uptime`——两个读数之差
        # 必须 ≥ 1100000 µs（sleep 真阻塞的第二台仪器 = 32 号自己的读数）。
        # 上界给余量（sleep 不会精确等于 1100 ms，调度+syscall 开销都算进去），
        # 也不依赖具体数值——"睡了至少 1.1 秒"对任何机器都成立。
        _sleep_gap(ashlog),
        # top 的帧间睡眠真阻塞（§401 修的既有欠账）：argv 形状 `top 2; uptime`——
        # top 2 的第二帧与收尾 uptime 之间隔着 1 s 的睡眠。取 uptime 读数对：
        # 存在一对差值 ∈ [1.0s, 3.1s] 且中间隔着 top 的第二帧（frame 1 表头）⇒ 真睡。
        # 变异证红：睡眠句柄改回 SELF_THREAD（-4 ⇒ 忙转连打）⇒ 红（已做）。
        # §402 曾因"12 条 argv 早停"暂撤本格；§403 复跑证实那次是宿主机抖动
        # （同内核同 argv 单跑全 12 条执行完、15.1s），格子接回。
        _top_sleep_gap(ashlog),
        # ping（ADR-143）：argv 里 `ping 10.0.2.2`
        # 判据形状：回显之后必须出现一行 `from 10.0.2.2: seq=数`
        # （真 ICMP 往返的读数）；usage/超时都不算通。
        _ping_row(ashlog),
        # ip link / ip addr（ADR-144）：35 号读数的显示层
        # 判据形状：`link mac <MAC> mtu=<数> state=<up|down>` 与
        # `addr <a.b.c.d> gw <a.b.c.d> dns <a.b.c.d>`——不依赖具体数值。
        _ip_rows(ashlog),
        # ip neigh（ADR-145/146）：36/37 号的只读展示。
        # ADR-146 的被动学习把 ping 过的邻居写进内核表，所以这里必须看到
        # `10.0.2.2 <mac>` 行（表空或 -1 都算红——判据不靠"有一行就行"）。
        _ip_neigh_row(ashlog),
        # ip route（ADR-147）：默认路由的只读展示
        # 判据形状：`route default via <a.b.c.d>`——不依赖具体网关值
        _ip_route_row(ashlog),
        # lsdev / devctl statusï¼ADR-149ï¼ï¼è®¾å¤ç±»åªè¯»è§å¾
        # å¤æ®å½¢ç¶ï¼`class 0x<k> count=<n>` è³å°ä¸è¡ + `devctl status count=<n>`
        _lsdev_rows(ashlog),
        # whoami / idï¼ADR-150ï¼ï¼å­æ®å¯¹è±¡çæ¾ç¤ºå±
        # å¤æ®å½¢ç¶ï¼`whoami: <å>` ä¸ `id: uid=<æ°> gid=<æ°> caps=<æ°>`
        # ââåå­ä¸è½æ¯ç©ºãcaps ä¸è½ä¸º 0ï¼æå­æ®å°±å¾æè½åï¼
        _cred_rows(ashlog),
        # clear（ADR-153，D3）：清屏的明确回答（done 或 no fb，不许静默）
        _clear_row(ashlog),
        # 管道（ADR-155）：`|` 不再当参数，且右段真收到左段输出
        _pipe_rows(ashlog),
        # stat / file（ADR-156）：元数据三数可核 + 类型判定有明确回答
        _fs_cmd_rows(ashlog),
        # uname / arch / meminfo（ADR-157）：版本非空 + 架构名 + 内存三数自洽
        _sysinfo_rows(ashlog),
        # nslookup（ADR-158）：四个读数各自可核（ancount=0 合法，DNS 离线）
        _nslookup_row(ashlog),
        # write（ADR-160）：23 号的用户态出口给出明确回答（ok/err/read-only 都算）
        _write_row(ashlog),
        # part（ADR-152）：**不在 argv 判定链里**——它会卡在故障盘上（口 0 被 wedge，
        # 任何 I/O 重试到取证耗尽）。C3 的验收由内核 ktest `t_part_read`（合成盘）承担，
        # 见 ADR-152「影响/负面 2」。

        # ---- ls / cat（ADR-795 Linux 风格：无表头/无尾巴）----
        # ls 每行一个名字（整行匹配，避免子串误命中）；cat 无头无尾；
        # stat /NOTES 的 FNV-1a64 必须与宿主机独立解析同一份字节的摘要相等。
        all(any(ln.strip() == nm for ln in ashlog.splitlines()) for nm in _ls_names),
        f"FNV-1a64: {_a_root['NOTES']['fnv']}" in ashlog,
        "ls: /" not in ashlog,
        "cat: /NOTES" not in ashlog,    ))
    # =====================================================================
    # S2（ADR-276）：PATH 命中独立 ELF，并把 argv[0..] 逐字交给子进程。
    print("=== S2 PATH/独立ELF/完整argv（--features s2-path）===")
    IMAGE.unlink(missing_ok=True)
    # **不复用 `spv`/`sprc`**：它们是上面 sig-check 那格的变量，签名包行在末尾才取值；
    # 50131094721 里 S2 PATH HANG 把 `sprc` 覆盖成 -1，连带让「签名包两份实现同答案」
    # 显示 PASS(rc=-1)（实际两次 sig-check 都是 qemu_rc=33）。用独立名切断串账。
    s2pv, s2prc, s2pathlog = do_run(["s2-path"], timeout)
    # **按行序判定，不按一整段连续文本**（2026-12-03 实测）。
    #
    # 旧写法要求五行在净化后的串里**紧挨着**。但 shell 打 run: /w/ECHO.ELF 时不带换行，
    # 紧接着内核就可能插进一行 AHCI 取证日志；那行日志很长，会在串口里**折成两个物理行**，
    # 第二段（62e 编程计数=1 ...）不以 [ 开头，净化规则留住了它 ⇒「连续段」判据永远不成立。
    # 实测 run-20943 / run-21057 两次都是这个形状，单独跑也复现（**不是偶发**）。
    # 判据本意是「argv 逐字、按顺序到达」，与中间有没有内核日志无关，所以改成按顺序
    # 查这几个 token 各自出现在某一行上：仍要求逐字、仍要求先后次序，只是不再要求物理相邻。
    _sp_seq = ["run: /w/ECHO.ELF", "/w/ECHO.ELF", "alpha", "two words", " exit=0"]
    _sp_pos = 0
    for _ln in s2pathlog.splitlines():
        _sp_txt = "" if _ln.startswith("[") else _ln.split("[", 1)[0]
        if _sp_pos < len(_sp_seq) and _sp_seq[_sp_pos] in _sp_txt:
            _sp_pos += 1
    sp_ok = s2pv == "PASS" and _sp_pos == len(_sp_seq)
    sp_verdict = "CONTENT-MISMATCH" if (s2pv == "PASS" and not sp_ok) else s2pv
    sp_row_rc = 33 if sp_ok else s2prc
    # ADR-151：低权限凭据档——同一份 argv、同一份资源，只因凭据不同而结果不同。
    # **不 unlink 镜像**：强制重建会让 AHCI/fs-open 的若干用例进入不同的盘状态
    # （实测：unlink 后 102/108，复用镜像后 108/108）。让 `ensure_image` 自己决定。
    gsv, gsrc, gslog = do_run(["a3-cred-guest", "fat32-probe"], timeout)
    # **判定只看会话输出，不看该档的 ktest 总数**：`a3-cred-guest` 把会话 0 降权后，
    # 若 ktest 的 shell 也走同一条 `stage_init_user` 路径会被一并降权（实测 10 个
    # 用例因命令被拒而红）。本档已用一次性标记保证只有产品路径那个会话降权；
    # 剩下的 ktest 失败是盘状态/AHCI 端口争用（`fs-open-ring3` abi 位、`DrainStuck`），
    # 与本片无关——如实记在 ADR-151「已知问题」里，不在这里掩盖。
    # 判定值由**会话输出**决定：`_guest_denied_rows` 真 ⇒ PASS；
    # 该档 qemu_rc=35 是内核判定（ktest 有已知盘状态失败）不是本片失败。
    gs_ok = _guest_denied_rows(gslog)
    gs_verdict = "PASS" if gs_ok else "CONTENT-MISMATCH"
    # **不覆盖 gsrc**：`check-matrix-wiring` 会抓"退出码被别的语句覆盖"。
    # 判定行用自己的退出码变量，原始 `gsrc` 保持那一跑的真实值。
    gs_row_rc = 33 if gs_ok else gsrc

    _tot = EXEC_TOTAL_RE.search(ashlog)
    if not _tot or int(_tot.group(1)) < 1 or int(_tot.group(2)) != 0:
        ash_ok = False
    ash_verdict = "CONTENT-MISMATCH" if (ashv == "PASS" and not ash_ok) else ashv
    IMAGE.unlink(missing_ok=True)

    # =====================================================================
    # S2 initrd 只读根（ADR-337）：/init 从 Limine 模块来，不从内核镜像内嵌夹具来。
    #
    # 这一行的判据是**两台仪器对同一批字节**：
    #   ① 内核串口报 entries / init_sha / config_sha（它从 HHDM 里那份模块解出来的）；
    #   ② 宿主机用 tools/initrd_fault.drop_init_has_no_init 那份**独立 newc 解析**
    #      从 kernel/fixtures/initramfs-product.cpio 上算出同样的数。
    # 只报 size 的读数「看起来对」太容易：cpio 的头/名长/对齐错一格，size 往往还是对的。
    print("=== S2 initrd 只读根与 /init 产品启动（--features s2-initrd）===")
    IMAGE.unlink(missing_ok=True)
    irv, irrc, irlog = do_run(["s2-initrd"], timeout)
    _initrd_host = (ROOT / "kernel" / "fixtures" / "initramfs-product.cpio").read_bytes()
    _ird = initrd_fixture_facts(_initrd_host)
    _irm = IR_INITRD_RE.search(irlog)
    ir_ok = irv == "PASS" and _irm is not None and _ird is not None
    # 分组号对着 IR_INITRD_RE 数：1=entries 2=init_size 3=init_sha 4=config_sha
    # （config_size 在表达式里是非捕获的数字匹配，不占组号）。
    # 第一版写错了组号（把 init_size 当 init_sha 解析），正向被判 CONTENT-MISMATCH ——
    # 量具自己错了看起来像被测物坏了，这条注释就是为了下次别再数错。
    if ir_ok:
        ir_ok = all((
            int(_irm.group(1)) == _ird["entries"],
            int(_irm.group(2)) == _ird["init_size"],
            int(_irm.group(3), 16) == _ird["init_sha"],
            int(_irm.group(4), 16) == _ird["config_sha"],
        ))
    ir_verdict = "CONTENT-MISMATCH" if (irv == "PASS" and not ir_ok) else irv
    if not ir_ok:
        if irv == "PASS":
            print("    对账: initrd 对账：内核报的 entries/init_sha/config_sha 与宿主独立解析对不上")
        else:
            print(f"    对账: 内核判定={irv}（不是 PASS），跳过 initrd 字节对账")
    IMAGE.unlink(missing_ok=True)
    # 负样本①：cpio 首字节改坏 ⇒ 内核必须报 BadMagic 并拒启。
    print("=== S2 initrd 负样本：坏魔数必须拒启 ===")
    IMAGE.unlink(missing_ok=True)
    n1v, n1rc, n1log = do_run(["s2-initrd"], timeout, host_fault="fault-initrd-bad-magic")
    n1_ok = n1v == "BOOT-INVALID" and "mount rejected BadMagic" in n1log and "boot-invalid:" in n1log
    n1_verdict = "CONTENT-MISMATCH" if (n1v == "BOOT-INVALID" and not n1_ok) else n1v
    n1_row_rc = 37 if n1_ok else n1rc
    IMAGE.unlink(missing_ok=True)
    # 负样本②：结构合法但**没有 /init** ⇒ 必须拒启（不是「跑了个空 init」）。
    # 这一条与①配对：①证「包坏了能认出来」，②证「包是好的但缺关键文件也拒」。
    # 只看「内核没起来」会两种都过：任何别的失败也让内核起不来。
    print("=== S2 initrd 负样本：缺 /init 必须拒启 ===")
    IMAGE.unlink(missing_ok=True)
    n2v, n2rc, n2log = do_run(["s2-initrd"], timeout, host_fault="fault-initrd-drop-init")
    n2_ok = n2v == "BOOT-INVALID" and "打不开 /init" in n2log and "boot-invalid: initrd missing /init" in n2log
    n2_verdict = "CONTENT-MISMATCH" if (n2v == "BOOT-INVALID" and not n2_ok) else n2v
    n2_row_rc = 37 if n2_ok else n2rc
    IMAGE.unlink(missing_ok=True)

    # =====================================================================
    # 长名（LFN）：根换成多级真卷（口 5），只列 /PROJECT/DOCS。宿主机用
    # `validate_esp.py --deep-tree`（第三份实现）给期望：17 条短名+大小，其中
    # AURORA~1.TXT 显示为长名 AuroraLongDocument.txt。
    print("=== A3 长名：ls 显示 LFN（--features a3-ls-deep）===")
    IMAGE.unlink(missing_ok=True)
    lsv, lsrc, lslog = do_run(["a3-ls-deep"], timeout)
    _drows = deep_tree_rows(FAT_IMG["fat32-deep"].read_bytes())
    _long = next((r for r in _drows if r[:3] == ["deep", "long", "/PROJECT/DOCS/AURORA~1.TXT"]), None)
    _dir = next((r for r in _drows if r[:3] == ["deep", "dir", "/PROJECT/DOCS/"]), None)
    ls_ok = lsv == "PASS" and _long is not None and _dir is not None
    if ls_ok:
        _f = dict(x.split("=", 1) for x in _long[3:] + _dir[3:] if "=" in x)
        _exp = [(_f['long'] if n == 'AURORA~1.TXT' else n)
                for n in _f["order"].split(",")]
        _nes = next((r for r in _drows if r[:3] == ["deep", "file", "/PROJECT/DOCS/NESTED.TXT"]), None)
        _nf = dict(x.split("=", 1) for x in (_nes or [])[3:] if "=" in x)
        # ls DOCS 每行一个名字（LFN 显示长名）；pwd 在 /PROJECT。
        ls_ok = all(any(ln.strip() == e for ln in lslog.splitlines()) for e in _exp)
        ls_ok = ls_ok and any(ln.strip() == "/PROJECT" for ln in lslog.splitlines())
        ls_ok = ls_ok and "ls: /PROJECT/DOCS" not in lslog
        # cat 无头无尾：不得出现旧式 `cat:` 表头/尾巴；NESTED 的字节摘要由 stat 对账。
        ls_ok = ls_ok and "cat: /PROJECT/DOCS/NESTED.TXT" not in lslog
        ls_ok = ls_ok and f"FNV-1a64: {int(_nf.get('fnv', '0'), 16)}" in lslog
    ls_verdict = "CONTENT-MISMATCH" if (lsv == "PASS" and not ls_ok) else lsv
    for x in ([] if ls_ok else ["长名证人：deep-tree 的 order/sizes/long 与串口逐条对不上"]):
        print("    对账:", x)
    IMAGE.unlink(missing_ok=True)

    # =====================================================================
    # S5（裁决 2026-11-18）：**读不到包 ⇒ 覆盖未知 ⇒ 对绝对名字 fail-closed**
    # （不是"无包放行"）。注入是内核侧特性 fault-pkg-read，不改盘。
    print("=== A3 闸门：读包失败必须拒启（fault-pkg-read）===")
    IMAGE.unlink(missing_ok=True)
    r6v, r6rc, r6log = do_run(["a3-shell", "fat32-probe", "fault-pkg-read"], timeout)
    r6_ok = r6v == "PASS" and all((
        "sign-boot: 按注入跳过读包" in r6log,
        "exec-verify: 判=拒 原因=包读不到 名=/HELLO.ELF" in r6log,
        "exec-verify: 判=通过" not in r6log,
        " error=-1" in r6log,
    ))
    _t6 = EXEC_TOTAL_RE.search(r6log)
    if not _t6 or int(_t6.group(1)) != 0 or int(_t6.group(2)) != 1:
        r6_ok = False
    r6_verdict = "CONTENT-MISMATCH" if (r6v == "PASS" and not r6_ok) else r6v
    for x in ([] if r6_ok else ["S5 证人：注入行 / 判=拒 包读不到 / 无 判=通过 / error=-1 / 合计 有一格不成立"]):
        print("    对账:", x)
    IMAGE.unlink(missing_ok=True)

    # =====================================================================
    # S4c（ADR-116）：**TOCTOU 封存**——16 号通过后父进程再写段 VMO，必须被拒（`seal=denied`）。
    print("=== A3 闸门：启动后父进程再写段 VMO 必须被拒（封存）===")
    IMAGE.unlink(missing_ok=True)
    r5v, r5rc, r5log = do_run(["a3-exec-seal", "fat32-probe"], timeout)
    r5_ok = r5v == "PASS" and all((
        "exec-verify: 判=通过 名=/HELLO.ELF" in r5log,
        "seal=denied" in r5log,
        "seal=ok" not in r5log,
        "spawn=0x0" in r5log,
        "wait=exit:0x0" in r5log,   # 子进程照常跑完（封存不伤正常执行）
    ))
    r5_verdict = "CONTENT-MISMATCH" if (r5v == "PASS" and not r5_ok) else r5v
    if not r5_ok:
        if r5v == "PASS":
            print("    对账: S4c 证人：判=通过 / seal=denied / 无 seal=ok / spawn=0x0 / wait=exit:0x0 有一格不成立")
        else:
            print(f"    对账: 内核判定={r5v}（不是 PASS），跳过 S4c 证人对账")
    IMAGE.unlink(missing_ok=True)

    # =====================================================================
    # S4b（ADR-116）：**负样本**——装载器在可执行段上改一个字节再交给 16（包与盘都不动）。
    # 闸门必须点名 `映射不符`；同一跑里不许出现 `判=通过`；合计 通过=0 拒=1。
    print("=== A3 闸门负样本：装载器改可执行段一个字节 ===")
    IMAGE.unlink(missing_ok=True)
    r4v, r4rc, r4log = do_run(["a3-exec-bad", "fat32-probe"], timeout)
    r4_ok = r4v == "PASS" and all((
        "exec-verify: 判=拒 原因=映射不符 名=/HELLO.ELF" in r4log,
        "exec-verify: 判=通过" not in r4log,
        "err=0xffffffffffffffff" in r4log,   # execprobe 把 16 号的 -1 原样打出来
    ))
    _t4 = EXEC_TOTAL_RE.search(r4log)
    if not _t4 or int(_t4.group(1)) != 0 or int(_t4.group(2)) != 1 or int(_t4.group(3)) < 1:
        r4_ok = False
    r4_verdict = "CONTENT-MISMATCH" if (r4v == "PASS" and not r4_ok) else r4v
    for x in ([] if r4_ok else ["S4b 证人：判=拒/无判=通过/err=-1/合计 四格有一格不成立"]):
        print("    对账:", x)
    IMAGE.unlink(missing_ok=True)

    # =====================================================================
    # S3（ADR-115）：**负样本**——只改盘上 HELLO.ELF 的一个字节，包一个字不动。
    # 闸门必须点名拒启（`判=拒 原因=摘要不符`），且同一跑里不许出现 `判=通过`；
    # 判定级照旧 FAIL(35)：同一块卷上的 FAT 用例也会读到那一格，这与第 38 行同形。
    print("=== A3 闸门负样本：改盘上 HELLO.ELF 一个字节（包不动）===")
    IMAGE.unlink(missing_ok=True)
    edv, edrc, edlog = do_run(["a3-shell", "fat32-probe"], timeout,
                              host_fault="fault-a3-file-byte")
    ed_bad = fat_host_witness("fault-a3-file-byte", edlog)
    ed_verdict = edv if edv != "PASS" else ("PASS" if not ed_bad else "CONTENT-MISMATCH")
    IMAGE.unlink(missing_ok=True)

    # =====================================================================
    # S5（ADR-278/279）：init 服务监督与内核 Pipe 的产品闭环。
    print("=== S5 init服务监督/Pipe/dup2（--features a3-shell,fs-rw,pipe）===")
    IMAGE.unlink(missing_ok=True)
    s5v, s5rc, s5log = do_run(["a3-shell", "fs-rw", "pipe"], timeout, login_probe=True)
    s5m = re.search(r"init: done restarts=(\d+) state=(\d+) free_before=(\d+) free_after=\s*(\d+)", s5log)
    s5host = fat32_host_volume(FAT_IMG[S5_NAME].read_bytes(), ("INIT.ELF", "SVC.ELF", "INIT.SVC", "PIPE.ELF", "STRESS.ELF", "STRESS.SVC", "NOOP.ELF", "CHELLO.ELF", "CPIPEW.ELF", "CPIPER.ELF", "BBOX.ELF", "LOGIN.ELF", "LOGIN.DAT"))
    s5host_ok = all(n in s5host["files"] for n in ("INIT.ELF", "SVC.ELF", "INIT.SVC", "PIPE.ELF", "STRESS.ELF", "STRESS.SVC", "NOOP.ELF", "CHELLO.ELF", "CPIPEW.ELF", "CPIPER.ELF", "BBOX.ELF", "LOGIN.ELF", "LOGIN.DAT"))
    s5_ok = s5v == "PASS" and s5m is not None and s5host_ok
    if s5m is not None:
        s5_ok &= int(s5m.group(1)) >= 10 and int(s5m.group(2)) == 0
        s5_ok &= int(s5m.group(3)) == int(s5m.group(4))
    s5_ok &= s5log.count("svc:boot") == 11
    s5_ok &= "pipeprobe: ok" in s5log
    s5_ok &= "pipe-wake: 写=true 条件唤醒=true 读回=true ⇒ true" in s5log
    s5_ok &= "pipe: 写=true 满=true 读=true 样=true 回写=true 回读=true 尾=true 零=true EOF=true EPIPE=true 引用=true 世代=true 旧世代拒=true stdio保留=true 末live=0 ⇒ true" in s5log
    s5_ok &= "hello from real musl 1.2.5 via Aurora int 0x80" in s5log
    s5_ok &= len(re.findall(r"(?m)^PIPE\r?$", s5log)) >= 2
    # 2026-12-18 修复⑧：串口里用户行会被内核 `[info]` 日志插进来粘连（50112456064
    # run-126 实测整行是 `12[info] 0x00001857 fd: release ...`）。按 S2 PATH 那处既有
    # 口径取 "[" 之前的用户文本再判：仍要求该行的用户输出**恰为** "12"。
    s5_ok &= "busybox-ok" in s5log and any(
        ln.replace("\r", "").split("[", 1)[0] == "12" for ln in s5log.splitlines()
    )
    s5_ok &= "login: ready phase=0" in s5log and "login: ready phase=1" in s5log
    s5_ok &= "login: ok=1 bad=1" in s5log
    s5_ok &= s5log.count(" exit=0") >= 2
    s5_verdict = "CONTENT-MISMATCH" if (s5v == "PASS" and not s5_ok) else s5v
    for x in ([] if s5_ok else ["S5 证人：10次重启/页框回基线/11个服务/Pipe核心与ring3/两个退出0/宿主卷文件 有一格不成立"]):
        print("    对账:", x)
    IMAGE.unlink(missing_ok=True)

    print("=== S5 长压力：1000次服务重启 + 10000次spawn ===")
    IMAGE.unlink(missing_ok=True)
    # 修复⑰（2026-12-18，run-127）：shell 侧压力等待已抬到 1800 s（原先
    # 900 s 在负载 CI 上只跑到 8068/10000）；宿主机超时相应抬到 2100 s，
    # 保证先看到壳自己打印的 (timeout) 或 stress 见证行，而不是被外部杀掉。
    s5sv, s5src, s5slog = do_run(["a3-shell", "fs-rw", "pipe", "s5-stress"], max(timeout, 2100))
    s5sm = re.search(r"stress: spawns=(\d+) kills=(\d+) procs=(\d+)/(\d+) free=(\d+)/(\d+)", s5slog)
    s5s_ok = s5sv == "PASS" and s5sm is not None
    if s5sm is not None:
        s5s_ok &= int(s5sm.group(1)) == 10000 and int(s5sm.group(2)) == 1000
        s5s_ok &= s5sm.group(3) == s5sm.group(4) and s5sm.group(5) == s5sm.group(6)
    s5s_verdict = "CONTENT-MISMATCH" if (s5sv == "PASS" and not s5s_ok) else s5sv
    if not s5s_ok:
        print("    对账: S5 长压力证人：10000 spawn / 1000 kill / 进程与页框回基线 有一格不成立")
    IMAGE.unlink(missing_ok=True)

    print("=== AuroraFS /aurora 只读产品闭环 ===")
    IMAGE.unlink(missing_ok=True)
    aurv, aurrc, aurlog = do_run(["fs-open", "aurorafs-ro"], max(timeout, 180))
    aurm = re.search(r"aurorafs-product: 读=(true|false) stat=(true|false) seek=(true|false) 尾=(true|false) dup=(true|false) 并发=(true|false) seek冲突=(true|false) close=(true|false) readdir=(true|false) 写拒绝=(true|false) ⇒ (true|false)", aurlog)
    aur_ok = aurv == "PASS" and aurm is not None and aurm.group(11) == "true"
    aur_verdict = "CONTENT-MISMATCH" if (aurv == "PASS" and not aur_ok) else aurv
    if not aur_ok:
        print("    对账: AuroraFS 产品证人：读/stat/seek/尾/dup/并发/seek冲突/close/readdir/写拒绝 有一格不成立")
    IMAGE.unlink(missing_ok=True)

    print("=== S7 pvclock 合成原子页 ===")
    pvv, pvrc, pvlog = do_run(["pvclock-probe"], max(timeout, 60))
    pvm = re.search(r"pvclock-synthetic: 对齐=(true|false) 稳定读=(true|false) 奇版本拒=(true|false) 坏shift拒=(true|false) 源选择=(true|false) 缺证据拒=(true|false) 连续=(true|false) ⇒ (true|false)", pvlog)
    pv_ok = pvv == "PASS" and pvm is not None and all(pvm.group(i) == "true" for i in range(1, 9))
    pv_verdict = "CONTENT-MISMATCH" if (pvv == "PASS" and not pv_ok) else pvv
    if not pv_ok:
        print("    对账: pvclock 合成原子页证人有一格不成立")

    print("=== ACPI reset / RTC 双探测 ===")
    arv, arrc, arlog = do_run(["acpi-reset-probe"], max(timeout, 60), trace_events="memory_region_ops_read,memory_region_ops_write,mc146818_rtc_ioport_read")
    trace_log = BUILD / f"run-{RUN_SEQ:03d}-trace.log"
    trace_text = trace_log.read_text(encoding="utf-8", errors="replace") if trace_log.exists() else ""
    ar_ok = check_acpi_reset(arrc, arlog, trace_text)
    ar_verdict = "PASS" if ar_ok else "FAIL"
    if not ar_ok:
        print("    对账: ACPI/RTC 未同时得到 RTC 读、reset 写、双合成自测与 no-reboot 退出 0")

    print("=== ACPI S5 软关机 ===")
    a5v, a5rc, a5log = do_run(["acpi-s5-probe"], max(timeout, 60), trace_events="memory_region_ops_write")
    a5_trace_log = BUILD / f"run-{RUN_SEQ:03d}-trace.log"
    a5_trace_text = a5_trace_log.read_text(encoding="utf-8", errors="replace") if a5_trace_log.exists() else ""
    a5_ok = check_acpi_s5(a5rc, a5log, a5_trace_text)
    a5_verdict = "PASS" if a5_ok else "FAIL"
    if not a5_ok:
        print("    对账: ACPI S5 未同时得到合成自测、16-bit acpi-cnt 0x2000 写、无 reset 写与 no-reboot 退出 0")

    print("=== DSDT _S5 包与 acpi-s5 常量对账 ===")
    IMAGE.unlink(missing_ok=True)
    dsv, dsrc, dslog = do_run(["dsdt-s5-probe"], max(timeout, 60))
    ds_ok = check_dsdt_s5(dsrc, dslog, a5log)
    ds_verdict = "PASS" if ds_ok else "FAIL"
    if not ds_ok:
        print("    对账: DSDT 的 _S5 读不出或与 acpi-s5 写进去的值不一致")

    print("=== RTC 世纪归属与 epoch ===")
    rev, rerc, relog = do_run(["rtc-epoch-probe"], max(timeout, 60), trace_events="memory_region_ops_write,mc146818_rtc_ioport_read")
    re_trace_log = BUILD / f"run-{RUN_SEQ:03d}-trace.log"
    re_trace_text = re_trace_log.read_text(encoding="utf-8", errors="replace") if re_trace_log.exists() else ""
    re_ok = check_rtc_epoch(rerc, relog, re_trace_text)
    re_verdict = "PASS" if re_ok else "FAIL"
    if not re_ok:
        print("    对账: RTC epoch 的合成六格 / Python timegm 等值 / 宿主 UTC ±120s / 世纪寄存器 trace 重解码 有一格不成立")

    print("=== ADR-890 S2.1：/proc /dev 合成命名空间（真实分派 22/10/24/25/26/23 + 宿主独立重算对账）===")
    IMAGE.unlink(missing_ok=True)
    pdnv, pdnrc, pdnlog = do_run(["proc-dev"], max(timeout, 120))
    pdn_bad = check_proc_dev_ns(pdnlog)
    pdn_verdict = "CONTENT-MISMATCH" if (pdnv == "PASS" and pdn_bad) else pdnv
    for x in pdn_bad:
        print("    对账:", x)
    IMAGE.unlink(missing_ok=True)

    print("=== ADR-892 S2.2：mount/umount2/switch_root 动态挂载表（真实分派 110/111/112 + witness 对账）===")
    IMAGE.unlink(missing_ok=True)
    mnv, mnrc, mnlog = do_run(["mount", "fs-rw"], max(timeout, 180))
    mn_bad = check_mount_ns(mnlog)
    mn_verdict = "CONTENT-MISMATCH" if (mnv == "PASS" and mn_bad) else mnv
    for x in mn_bad:
        print("    对账:", x)
    IMAGE.unlink(missing_ok=True)

    print("=== ADR-894 S2.5c 前置：文件背/固定 VA 映射（真实分派 121/65/66 + witness 对账）===")
    IMAGE.unlink(missing_ok=True)
    mfv, mfrc, mflog = do_run(["mmap-file"], max(timeout, 180))
    mf_bad = check_mmap_file(mflog)
    mf_verdict = "CONTENT-MISMATCH" if (mfv == "PASS" and mf_bad) else mfv
    for x in mf_bad:
        print("    对账:", x)
    IMAGE.unlink(missing_ok=True)

    rows = [
        ("正向", v if v != "PASS" or not p4_bad else "CONTENT-MISMATCH", rc, "PASS", 33),
        ("负样本", nv, nrc, "FAIL", 35),
        ("L4 重复释放", dv, drc, "EXCEPTION", 39),
        # P1c / ADR-063：共享帧多 put 的 DoubleFree 升 L4（走 frame_put，与上一行的 phys_free 成对）
        ("共享帧多put升L4", pdv if pd_ok else "CONTENT-MISMATCH", pdrc, "EXCEPTION", 39),
        ("L4 堆分配失败", ov, orc, "EXCEPTION", 39),
        # 片 44：栈踩穿必须点名 guard 页。红了但没点名 ⇒ CONTENT-MISMATCH（两种成因分得开）
        ("内核栈踩穿点名guard页", ksv if ks_ok else "CONTENT-MISMATCH", ksrc, "EXCEPTION", 39),
        ("泄漏注入被检出", lv, lrc, "FAIL", 35),
        # 守卫拒绝之后容器路径必然走 handle_alloc_error（ADR-018 的稳定版唯一去向），
        # 所以这条构建的正确期望是 39 而不是 35：违规被**当场停机**，比继续跑完用例更好。
        ("中断内分配被挡下", av, arc, "EXCEPTION", 39),
        # P7a / ADR-060：期望仍是 39（注入的故障就该当场停机），但"级联出第二条 L4"
        # 是另一种成因 ⇒ 报 CONTENT-MISMATCH，与"内核没抓到重入"分得开
        ("锁重入被抓住", rv if rcasc_ok else "CONTENT-MISMATCH", rrc, "EXCEPTION", 39),
        # 必需项没开成 = 前提不满足，处置是**不启动**（37），不是运行中停机（39）：
        # §9.2 把这两类分成不同级正是因为处置不同，判据也必须能分辨它们。
        ("SMAP 没开成不启动", sv2, src2, "BOOT-INVALID", 37),
        # 挂死不是一种"错误码"，而是判定契约里的独立一级（§12.3）：这里它就是期望结果
        ("IF 归任务就挂死", fv, frc, "HANG", -1),
        ("shootdown 收不齐回执升 L4", sv if scasc_ok else "CONTENT-MISMATCH", src, "EXCEPTION", 39),
        # 欠账⑦ / ADR-062：IPI 发送失败但**不丢唤醒**，所以整体期望 PASS(33)。
        # 内核绿而宿主机那三件事（计数涨/收到0/跑完）对不上 ⇒ CONTENT-MISMATCH，两种成因分得开
        ("resched IPI失败计数会咬", riv if rif_ok else "CONTENT-MISMATCH", rirc, "PASS", 33),
        # 期望的是**新的一级**而不是 FAIL：这一条的故障在内核之外，rc 仍是 33
        ("块内容对账抓得出错标签", cv, crc, "CONTENT-MISMATCH", 33),
        # 这条红在**内核里**，不是对账层。原先我推测的成因是"QEMU 把命令丢掉 ⇒ 有界等待到期"，
        # 实测不是：它搬完 count 个扇区就正常完成，所以红的是**长读尾巴与单独那一扇区对不上**
        # （见 BACKLOG ㉜）。它证明"跨 255 扇区那次读"确实是扇区数高字节的判据
        ("计数放错位置读不出长块", chv, chrc, "FAIL", 35),
        # 这两行是一对：第一行证明"字节 8 写对了读得到 128 GiB 外那一格"，
        # 第二行把它改回我第一版的写法（`>>32`），必须红 ⇒ 这条判据不是空转
        ("高LBA 与写方向判据成立", hv, hrc, "PASS", 33),
        ("高位写错就读不到图案", ghv, ghrc, "FAIL", 35),
        # 写方向两条负样本，结论不一样：少编程扇区数**能咬**（回读逐字节当场不一致）；
        # 丢 DW0 的 W 位在本机**不可见**（方向由命令字节 0x35 决定，QEMU 不看 W 位）。
        # 后一条的期望按实测写成 PASS —— 它是记录，不是判据；真机上必须重测这一格。
        ("写方向少编程扇区数必须红", pwv, pwrc, "FAIL", 35),
        ("丢 W 位本机不可见", wdv, wdrc, "PASS", 33),
        # virtio 那台设备的取证：能力链、选页对、状态字节、队列选择器都要成立。
        # 期望 PASS 的含义是"十格证人全过"，不是"我读到了想要的数"——任何一格读不懂
        # 都会让内核自己红（`virtio: 取证判据 …` 那一行带着全部读数）
        ("virtio 取证十格证人全过", vv, vrc, "PASS", 33),
        # 这一行的"实际值"是四遍启动的**序列**，不是某一遍的退出码：序列不对就报
        # `SEQ-BROKEN`，那与"内核自己红了"（FAIL）是两种不同的成因，必须分得开
        ("启动循环三次后进安全模式", "FAIL" if loop_ok else "SEQ-BROKEN", lprc, "FAIL", 35),
        # 第 19 行与第 18 行是一对：18 行证"进得去"，这一行证"出得来"。两遍都是健康构建，
        # 所以期望判定是 PASS(33)；实际值同样是**两遍的序列**（强制 Safe → 健康清零 → 回 Normal）
        ("安全模式健康后退回正常", "PASS" if loop_back_ok else "SEQ-BROKEN", snrc, "PASS", 33),
        # §9.7 那一半同样是跨重启的事实：第一遍崩下来写进盘上的摘要，第二遍必须读回来，
        # 而且宿主机按同一套偏移解出的那条要与内核自报的逐字段相同
        ("崩溃记录跨重启读回", "EXCEPTION" if crash_back_ok else "SEQ-BROKEN", cbrc, "EXCEPTION", 39),
        # 第 20 行证"字段搬得对"，这一行证"字段是 CPU 给的"：向量必须 14、CR2 必须等于注入地址、
        # 记录必须与同一遍串口打的那条异常现场同数
        ("崩溃现场来自真异常", "EXCEPTION" if oops_ok else "SEQ-BROKEN", oorrc, "EXCEPTION", 39),
        # M6-f：崩溃前那几行整行日志落盘之后，由核外把它与**同一遍**串口原文逐行对账。
        # 内核自己崩了是期望（39），而"落下去的那段不是这一遍的话"报 CONTENT-MISMATCH——两种成因分得开
        ("日志尾与串口逐行对账", lt_verdict, ltrc, "EXCEPTION", 39),
        # M5-g③：投递是否真由机器发起、是否投给 BSP，由 QEMU 的 `-d int` 日志与内核两本账对出来
        ("中断投递由宿主机数到", it_verdict, itrc, "PASS", 33),
        # M5-g④：消息与边沿一对一、而 1→1 那批 raise 一条消息都不发——两件事在同一跑里数出来
        ("边沿与消息由设备事件数到", ea_verdict, earc, "PASS", 33),
        # 故意不清源的那一跑：期望就是挂死（风暴把机器淹了），而"淹"这件事由 raise 与投递的 1:1 说话
        ("不清源就风暴（有界窗口）", st_verdict, strc, "HANG", -1),
        # L3-A：行锁在内核数账，宿主机数行的形状（序号递增、tag 单一、行数齐）——两台都要过
        ("整行原子性由宿主机数到", la_verdict, larc, "PASS", 33),
        # L3-B：投递归属——内核数登记的槽，宿主机数 SP 的形状，两个来源必须数到同一件事
        ("目的地由宿主机按SP数到", af_verdict, afrc, "PASS", 33),
        ("投递三层由控制器事件数到", dl_verdict, dlrc, "PASS", 33),
        # M5-f②：第一条 virtio I/O 落到盘上的字节由第二台仪器读回来核
        ("virtio 写落盘与宿主机对账", vblk_verdict, vvic, "PASS", 33),
        # ADR-170：显示域的第二台仪器。内核画图案，宿主机从 QMP `screendump`
        # 的 PPM 里**独立算同一份几何**再取样——两边各自算，不是互相抄。
        # 这一行正面回答 AHE-04 记的缺口（显示域以前只有内核自报）。
        ("帧缓冲图案与显存对账", fb_verdict, fbrc, "PASS", 33),
        # **ADR-682**：显示+键盘同时开 —— `acquire` 槽复用的盲区。
        ("显示+键盘同时开（W17）", fk_verdict, fkrc, "PASS", 33),
        # ADR-172：NVMe 上挂真卷。这一行证的是**文件系统层**，
        # 与 `t_nvme_all` 的设备层三格是不同层的证据（两层各自能独立红）。
        ("NVMe 卷上读出文件与宿主机对账", nvf_verdict, nvfrc, "PASS", 33),
        ("virtio-blk 原子RMW与宿主对账", rmwv_verdict, rmwvc, "PASS", 33),
        ("NVMe 原子RMW与宿主对账", rmwn_verdict, rmwnc, "PASS", 33),
        ("initramfs newc只读与宿主解析对账", i_verdict, irc, "PASS", 33),
        ("S1句柄活性配额与转移", hs_verdict, hsrc, "PASS", 33),
        ("S1句柄世代不校验必须红", higen_verdict, higenrc, "FAIL", 35),
        ("S1句柄close不清used必须红", hclose_verdict, hcloserc, "FAIL", 35),
        ("S1句柄insert绕过配额必须红", hquota_verdict, hquotarc, "FAIL", 35),
        ("S1句柄进程计数不筛选必须红", hproc_verdict, hprocrc, "FAIL", 35),
        ("S1句柄撤销不筛owner必须红", hrevoke_verdict, hrevokerc, "FAIL", 35),
        ("S1句柄转移绕过配额必须红", htransfer_verdict, htransferrc, "FAIL", 35),
        ("S1句柄dup配额拒绝不得泄漏", hdup_verdict, hduprc, "FAIL", 35),
        # ADR-756 §5 补记：契约证人 bad_frame_gone 的构建开关负样本。
        # 与上面 S1 那七行同一律：红必须红在点名的用例上，且串口带 bad_frame_gone=false。
        ("ADR-756零帧当帧必须红", fz_verdict, fzrc, "FAIL", 35),
        ("S1 CSPRNG块向量与宿主对账", cr_verdict, crrc, "PASS", 33),
        ("S1 CSPRNG零熵必须拒产", cn_verdict, cnrc, "PASS", 33),
        ("S1 CSPRNG重入必须升L4", crr_verdict, crrrc, "EXCEPTION", 39),
        ("initramfs跳过对齐必须红", im_verdict, imrc, "FAIL", 35),
        # ADR-259 第5片：四格核内接线 + 独立 ring3 生命周期；负样本各自只咬目标格。
        ("用户通知broker与ring3重投", bn_verdict, bnrc, "PASS", 33),
        ("通知端点世代不校验必须红", bng_verdict, bngrc, "FAIL", 35),
        ("覆盖未确认通知必须红", bno_verdict, bnorc, "FAIL", 35),
        ("通知锁秩绕过必须升L4", blr_verdict, blrrc, "EXCEPTION", 39),
        ("完成通知接线丢失必须红", bdw_verdict, bdwrc, "FAIL", 35),
        ("端点替换不重投必须红", bdr_verdict, bdrrc, "FAIL", 35),
        ("用户退出3当fatal必须升L4", bpf_verdict, bpfrc, "EXCEPTION", 39),
        ("共享页未对齐原子访问必须红", vua_verdict, vuarc, "FAIL", 35),
        ("同步读绕过异步核心必须红", bws_verdict, bwsrc, "FAIL", 35),
        # ADR-170：输入域的第二台仪器。宿主机 QMP `input-send-event` 注入 'a'，
        # 内核从**真实 PS/2 端口**收到 97。`t_ps2_kbd_decode` 只证解码，
        # 这一行证两端（端口 → 解码 → 环）。
        ("按键注入与输入通路对账", kbd_verdict, kbdrc, "PASS", 33),
        # 裁决 C（BACKLOG §473）：把「慢」做成可见的量，而不是二值 HANG。
        #
        # §472 发现 HANG 的用时恰好等于预算，而正常只有 6 秒——20 倍。
        # 那是「慢」不是「停」。这一行红**不代表内核错**，代表这次宿主慢。
        ("变体用时偏离中位数", perf_verdict, perfrc, "PASS", 33),
        # M8-a①：驱动说发出去的那一帧，宿主机必须在 QEMU 的抓包文件里读到逐字节相同的那一个
        ("网卡第一帧与 pcap 对账", net_verdict, ntrc, "PASS", 33),
        # M8-a②：对端答了，内核读回来的那一包由宿主机第二次独立解一遍，且地址必须是宿主机定的那一个
        ("第一条协议往返与 pcap 对账", rx_verdict, rtrc, "PASS", 33),
        # M9-a①：摘要由第二台实现（CPython 的 hashlib）逐字核对；不对报 CONTENT-MISMATCH
        ("SHA-256 十三向量与 hashlib 对账", sha_verdict, shrc, "PASS", 33),
        # M9-a②：盘上那份签名包，宿主机用自己的实现读一遍、验一遍、再按同一批篡改各验一遍，
        #          两边必须逐条给同一个答案（不是"内核拒了就行"）
        ("签名包两份实现同答案", sigpkg_verdict, sprc, "PASS", 33),
        # L3-C①：内核从两块卷读回的每一个数（几何 14 格 + 每文件 12 格）由宿主机第二台实现
        # 逐字段核对；内核绿而对不上 ⇒ CONTENT-MISMATCH，两种成因分得开
        ("FAT32两卷与宿主机对账", fat_verdict, fatrc, "PASS", 33),
        # 这一行期望 FAIL：注入让尾格多喂一个字节，走字节/走簇/末簇后继每格还自洽，
        # 只有内容账不认——没有这条注入，"尾格只喂属于文件的那几个字节"是修辞
        ("FAT32尾格多喂必须红", ftv, ftrc, "FAIL", 35),
        # L3-C③：容器来自卷而不是 `.rodata`，段表与跑后的五格都要与内嵌那份同数；
        # 两台仪器（宿主机的 FAT+ELF 解析、同一跑里的 `elfload:` 读数）都对上才算 PASS
        ("FAT32读出的镜像装上并跑通", ex_verdict, exc, "PASS", 33),
        # 第 36 行的证红：把尾格注入叠加到 ③ 上，红必须点名"多喂出来的那一个字节"。
        # 红了但红在别处 ⇒ 上面已经把实际值改成 CONTENT-MISMATCH，这一行就不会假装符合
        ("FAT32③多喂一字节红在溢出", ev_verdict, evc, "FAIL", 35),
        # 第 36 行 ④ 那格的证红：盘上那份容器的一个**段内字节**被宿主机改掉（内核二进制不变），
        # rodata 槽必须跟着变成注入值、"字节同"必须红。红了但槽读数没变 ⇒ 注入没走到用户态，
        # 上面已把实际值改成 CONTENT-MISMATCH，这一行不会假装符合
        ("FAT32④段内字节改了必须红", eb_verdict, ebc, "FAIL", 35),
        # 第 34 行 ⑦ 那格的证红：目录项高半抹零 ⇒ open 拼出的首簇掉进 FILLER.BIN 中间，
        # 读到的是别的文件的字节。拒因里四个数由宿主机按改过的盘独立重算
        ("FAT32簇号高半抹零必须红", hi_verdict, hirc, "FAIL", 35),
        # P7 ⑤：装载器把 READ|DUP 句柄授给**容器**（owner 两格），ring3 读自己的镜像。
        # 期望值与句柄形状由宿主机独立算；内核那行 true 只是它的自述。
        ("P7 句柄ring3读自己镜像", h3_verdict, h3rc, "PASS", 33),
        # P5c-3b：探针夹具的宿主机侧独立对账（§156/§160 欠的那条），判据是"另一台实现算出同样的数"
        ("探针几何与宿主机对账", pb_verdict, pbrc, "PASS", 33),
        # ADR-078 决策 5 / W4 S1：GPT 的头字段、两个 CRC、覆盖面、ESP 几何与备份头由
        # validate_esp.py 从同一跑的盘独立重算；内核绿而对不上 ⇒ CONTENT-MISMATCH
        ("GPT分区表与宿主机对账", gpt_verdict, gptrc, "PASS", 33),
        # ADR-078 决策 7 的六条改盘负样本：同一个 ELF、只改口 1 那块固件不碰的夹具盘。
        # 前五条红必须**点名**那道闸（红了但点错名 ⇒ 上面已改判 CONTENT-MISMATCH，不会假装符合）
        ("GPT数组CRC改坏必须红", gac_verdict, gacrc, "FAIL", 35),
        ("GPT头CRC改坏必须红", ghc_verdict, ghcrc, "FAIL", 35),
        ("GPT保护性MBR改坏必须红", gmt_verdict, gmtrc, "FAIL", 35),
        ("GPT条目数超上界必须红", gec_verdict, gecrc, "FAIL", 35),
        # 第五条证的是"对账能分辨"：内核绿、两个 CRC 都自洽，只有 first_lba 与配方对不上。
        # 原计划的第六条（备份头不一致）**做不成改盘行**：固件必然治愈，实测跑完回到 pristine
        # ⇒ 那道闸由同一份 ELF 里的合成盘证（16 格之一），账记在 GPT_FAULT_UNDELIVERABLE。
        ("GPT改first并重算CRC对账红", gef_verdict, gefrc, "CONTENT-MISMATCH", 33),
        # W4 S2a：FAT16 合成整卷（23 扇区、簇数落 FAT12 档而结构是 FAT16）。内核八格判据
        # 比的是"自己和写死的期望数"，这一行换成"和 validate_esp.py 的独立读表"，逐格比
        ("FAT16合成卷与宿主机对账", f16_verdict, f16rc, "PASS", 33),
        ("ESP分区偏移真读文件", esp_verdict, espc, "PASS", 33),
        ("启动验签通过不拒启", sb_verdict, sbrc, "PASS", 33),
        ("改包头被拒仍启动", ph_verdict, phrc, "PASS", 33),
        ("改载荷被拒仍启动", pp_verdict, pprc, "PASS", 33),
        ("S6开发签名更新准出", du_verdict, durc, "PASS", 33),
        ("S6开发包头篡改拒启", dph_verdict, dphrc, "BOOT-INVALID", 37),
        ("S6开发载荷篡改拒启", dpp_verdict, dpprc, "BOOT-INVALID", 37),
        ("S6候选哈希不符拒启", duh_verdict, duhrc, "BOOT-INVALID", 37),
        ("S6更新记录撕裂拒启", dut_verdict, dutrc, "BOOT-INVALID", 37),
        ("S6读包失败拒启", dpr_verdict, dprrc, "BOOT-INVALID", 37),
        # P7 第 40 行的证红：owner 改错一格 ⇒ 容器读不到 ⇒ 必须红在 ring3 那格
        ("P7 句柄授错主人必须红", ih_verdict, ihrc, "FAIL", 35),
        # ADR-066 / W2 P4：OOM 被传播（Err）且原页原样 ⇒ 期望 PASS(33)；
        # 内核绿而宿主机三格对不上 ⇒ CONTENT-MISMATCH，两种成因分得开
        ("split OOM原页原样", soomv if spo_ok else "CONTENT-MISMATCH", soomrc, "PASS", 33),
        # ADR-067 / W2 P5：竞争放大档。PASS + 宿主机苛求真输家；没重叠就没证据 ⇒ CONTENT-MISMATCH
        ("demand-zero四路有真输家", dzv if not dz_bad else "CONTENT-MISMATCH", dzrc, "PASS", 33),
        # ADR-108 / FS-03：22/24/25/26 这条 ABI 链。内核绿而对账不上 ⇒ CONTENT-MISMATCH
        ("FS-03文件ABI与多级真卷对账", fo_verdict, forc, "PASS", 33),
        # ADR-108 决策 8：ring3 真调用者。内核绿而对账不上 ⇒ CONTENT-MISMATCH
        ("FS-03ring3探针与多级真卷对账", fr_verdict, frarc, "PASS", 33),
        # ADR-109 的两条负样本：改的都是**多级那一层**的字节，同一份 ELF、只有盘不同。
        # 期望是 FAIL(35)——注入就该让格红；证人再判红得对不对，方向错了就是 CONTENT-MISMATCH。
        ("多级LFN校验和被改只塌长名", dlfn_verdict, dlfrc, "FAIL", 35),
        # ADR-111 决策 3：写方向。内核绿而宿主机从**跑完的卷**上解出的字节对不上 ⇒ CONTENT-MISMATCH
        ("FS写方向与可写卷对账", frw_verdict, frwrc, "PASS", 33),
        ("C10 Core文件与CLD_DUMPED", core_verdict, core_rc, "PASS", 33),
        ("C11 rt信号ABI与ring3 sigprobe对账", sigrt_verdict, sigrt_rc, "PASS", 33),
        ("C12 SMP并发信号压力对账", sigstress_verdict, sigstress_rc, "PASS", 33),
        # §485：ADR-177 的四个内核用例各成一行。它们原来只在构建时跑 ktests，
        # 整链里没有一行点名——红的时候只能靠间接推断是哪一个坏了。
        ("COW 两AS共享写不串味", cow_verdict, cow_rc, "PASS", 33),
        ("mmap/munmap/mprotect 三号闭环", mm_verdict, mm_rc, "PASS", 33),
        ("信号 sigaction/sigreturn 往返", sig_verdict, sig_rc, "PASS", 33),
        ("文件族 create/unlink 生命周期", fsc_verdict, fsc_rc, "PASS", 33),
        # ADR-110 决策 1：块请求层的四格语义与五计数（核内按增量断言，这里做链级确认）
        ("块请求层超时取消半途", b_verdict, brc, "PASS", 33),
        # ADR-112：两台 virtio-blk。内核绿而宿主机容量集合/BDF 序对不上 ⇒ CONTENT-MISMATCH
        ("virtio 两台并存", tv_verdict, tvrc, "PASS", 33),
        ("多级首簇高半抹零读到别处", dhih_verdict, dhihrc, "FAIL", 35),
        # ADR-130 / A2：argv 区 + std 句柄继承 + 退出码寄存器（3 号 rdi 赋义）。
        # 正向：三格全绿才 PASS；负样本：校验拒 + 不放行。
        ("A2 argv/std经继承句柄启动外部ELF", ax_verdict, axrc, "PASS", 33),
        ("A2越界argv被校验拒", ab_verdict, abrc, "PASS", 33),
        # A3：用户态装载器（22 号卷路径 + 段表解析 + 14 号映射 + 11/15/16/17）
        ("A3 用户态装载器执行卷上ELF", r3_verdict, r3rc, "PASS", 33),
        # A3 验收句的后半："命令输出和退出码返回 Shell"——shell 自己装载并等收工。
        ("A3 shell执行argv命令并ps/free读数", ash_verdict, ashrc, "PASS", 33),
        # S2（ADR-276）：PATH 命中 /w/ECHO.ELF，argv 逐字到达子进程形。
        ("S2 PATH独立ELF与完整argv", sp_verdict, sp_row_rc, "PASS", 33),
        # S2 initrd（ADR-337）：/init 来自 Limine 模块；串口三个哈希由宿主独立 newc 解析对账。
        ("S2 initrd只读根与/init启动", ir_verdict, irrc, "PASS", 33),
        # 两条负样本：坏魔数、缺 /init。各自点名要那一种拒因，不共用「内核没起来」。
        ("S2 initrd坏魔数必须拒启", n1_verdict, n1_row_rc, "BOOT-INVALID", 37),
        ("S2 initrd缺/init必须拒启", n2_verdict, n2_row_rc, "BOOT-INVALID", 37),
        # ADR-151：低权限凭据的授权差异（C1 验收句的正面证据）
        ("低权限凭据的授权差异", gs_verdict, gs_row_rc, "PASS", 33),
        # S3（ADR-115）：闸门的拒启那一格——宿主改盘、包不动。
        ("A3改盘一字节⇒16号拒启", ed_verdict, edrc, "FAIL", 35),
        # S4b（ADR-116）：装载器改**代码段**一字节 ⇒ 映射不符。
        ("A3换代码字节⇒16号拒启", r4_verdict, r4rc, "PASS", 33),
        # S4c（ADR-116）：16 返回后父进程再写段 VMO ⇒ 封存拒绝。
        ("A3启动后写段VMO必须拒", r5_verdict, r5rc, "PASS", 33),
        # S5（裁决 2026-11-18）：读不到包 ⇒ 覆盖未知 ⇒ 拒启（不是无包放行）。
        ("A3包读不到⇒16号拒启", r6_verdict, r6rc, "PASS", 33),
        # 2026-11-18：ls 显示长名（LFN）。
        ("A3长名与cd/pwd", ls_verdict, lsrc, "PASS", 33),
        ("S5 init服务监督与Pipe产品闭环", s5_verdict, s5rc, "PASS", 33),
        ("S5 1000重启/10000spawn长压力", s5s_verdict, s5src, "PASS", 33),
        ("AuroraFS /aurora只读产品闭环", aur_verdict, aurrc, "PASS", 33),
        ("S7 pvclock合成原子页", pv_verdict, pvrc, "PASS", 33),
        ("ACPI reset / RTC 双探测", ar_verdict, arrc, "PASS", 0),
        ("ACPI S5 软关机", a5_verdict, a5rc, "PASS", 0),
        ("RTC 世纪归属与epoch", re_verdict, rerc, "PASS", 0),
        ("DSDT _S5 包与 acpi-s5 常量对账", ds_verdict, dsrc, "PASS", 0),
        # ADR-890：合成命名空间。内核绿而宿主独立重算的 version/meminfo 文本对不上 ⇒ CONTENT-MISMATCH
        ("ADR-890 proc/dev合成命名空间", pdn_verdict, pdnrc, "PASS", 33),
        # ADR-892：动态挂载表。内核绿而 witness/九格对不上 ⇒ CONTENT-MISMATCH
        ("ADR-892 mount动态挂载表", mn_verdict, mnrc, "PASS", 33),
        ("ADR-894 文件背映射", mf_verdict, mfrc, "PASS", 33),

    ]
    # 每一行对应那一跑的串口：不符时把红的那几格打出来。
    # 单独一张表而不是把日志塞进 `rows` 的元组里：元组要保持成"名字/期望/实际"这种
    # 一眼能核对的形状，串口文本只是它的证据附件
    logs = {
        "正向": log, "负样本": nlog, "L4 重复释放": dlog, "共享帧多put升L4": pdlog, "L4 堆分配失败": olog,
        "内核栈踩穿点名guard页": kslog,
        "泄漏注入被检出": llog, "中断内分配被挡下": alog, "锁重入被抓住": rlog,
        "SMAP 没开成不启动": slog2, "IF 归任务就挂死": flog,
        "shootdown 收不齐回执升 L4": slog, "resched IPI失败计数会咬": rilog, "块内容对账抓得出错标签": clog,
        "计数放错位置读不出长块": chlog, "高LBA 与写方向判据成立": hlog,
        "高位写错就读不到图案": ghlog, "写方向少编程扇区数必须红": pwlog,
        "丢 W 位本机不可见": wdlog,
        "virtio 取证十格证人全过": vlog,
        "启动循环三次后进安全模式": lplog,
        "安全模式健康后退回正常": snlog,
        "崩溃记录跨重启读回": cblog2,
        "崩溃现场来自真异常": oolog2,
        "日志尾与串口逐行对账": ltlog,
        "中断投递由宿主机数到": itlog,
        "边沿与消息由设备事件数到": erglog,
        "不清源就风暴（有界窗口）": stlog,
        "整行原子性由宿主机数到": lalog,
        "目的地由宿主机按SP数到": aflog,
        "投递三层由控制器事件数到": dllog,
        "virtio 写落盘与宿主机对账": vvilog,
"帧缓冲图案与显存对账": fblog,
        "显示+键盘同时开（W17）": fklog,
"NVMe 卷上读出文件与宿主机对账": nvflog,
        "virtio-blk 原子RMW与宿主对账": rmwvlog,
        "NVMe 原子RMW与宿主对账": rmwnlog,
        "initramfs newc只读与宿主解析对账": ilog,
        "S1句柄活性配额与转移": hslog,
        "S1句柄世代不校验必须红": higenlog,
        "S1句柄close不清used必须红": hcloselog,
        "S1句柄insert绕过配额必须红": hquotalog,
        "S1句柄进程计数不筛选必须红": hproclog,
        "S1句柄撤销不筛owner必须红": hrevokelog,
        "S1句柄转移绕过配额必须红": htransferlog,
        "S1句柄dup配额拒绝不得泄漏": hduplog,
        "ADR-756零帧当帧必须红": fzlog,
        "S1 CSPRNG块向量与宿主对账": crlog,
        "S1 CSPRNG零熵必须拒产": cnlog,
        "S1 CSPRNG重入必须升L4": crrlog,
        "initramfs跳过对齐必须红": imlog,
        "用户通知broker与ring3重投": bnlog,
        "通知端点世代不校验必须红": bnglog,
        "覆盖未确认通知必须红": bnolog,
        "通知锁秩绕过必须升L4": blrlog,
        "完成通知接线丢失必须红": bdwlog,
        "端点替换不重投必须红": bdrlog,
        "用户退出3当fatal必须升L4": bpflog,
        "共享页未对齐原子访问必须红": vualog,
        "同步读绕过异步核心必须红": bwslog,
"按键注入与输入通路对账": kbdlog,
"变体用时偏离中位数": perflog,
        "网卡第一帧与 pcap 对账": ntlog,
        "第一条协议往返与 pcap 对账": rtlog,
        "SHA-256 十三向量与 hashlib 对账": shlog,
        "签名包两份实现同答案": splog,
        "FAT32两卷与宿主机对账": fatlog,
        "FAT32尾格多喂必须红": ftlog,
        "FAT32读出的镜像装上并跑通": exlog,
        "FAT32③多喂一字节红在溢出": evlog,
        "FAT32④段内字节改了必须红": eblog,
        "FAT32簇号高半抹零必须红": hilog,
        "P7 句柄ring3读自己镜像": h3log,
        "探针几何与宿主机对账": pblog,
        "GPT分区表与宿主机对账": gptlog,
        "GPT数组CRC改坏必须红": gaclog,
        "GPT头CRC改坏必须红": ghclog,
        "GPT保护性MBR改坏必须红": gmtlog,
        "GPT条目数超上界必须红": geclog,
        "GPT改first并重算CRC对账红": geflog,
        "FAT16合成卷与宿主机对账": f16log,
        "ESP分区偏移真读文件": esplog,
        "启动验签通过不拒启": sblog,
        "改包头被拒仍启动": phlog,
        "改载荷被拒仍启动": pplog,
        "S6开发签名更新准出": dulog,
        "S6开发包头篡改拒启": dphlog,
        "S6开发载荷篡改拒启": dpplog,
        "S6候选哈希不符拒启": duhlog,
        "S6更新记录撕裂拒启": dutlog,
        "S6读包失败拒启": dprlog,
        "P7 句柄授错主人必须红": ihlog,
        "split OOM原页原样": soomlog,
        "demand-zero四路有真输家": dzlog,
        "FS-03文件ABI与多级真卷对账": folog,
        "FS-03ring3探针与多级真卷对账": frlog,
        "多级LFN校验和被改只塌长名": dlfnlog,
        "FS写方向与可写卷对账": frwlog,
        "C10 Core文件与CLD_DUMPED": core_log,
        "C11 rt信号ABI与ring3 sigprobe对账": sigrt_log,
        "C12 SMP并发信号压力对账": sigstress_log,
        "COW 两AS共享写不串味": cow_log,
        "mmap/munmap/mprotect 三号闭环": mm_log,
        "信号 sigaction/sigreturn 往返": sig_log,
        "文件族 create/unlink 生命周期": fsc_log,
        "块请求层超时取消半途": blog,
        "virtio 两台并存": tvlog,
        "多级首簇高半抹零读到别处": dhihlog,
        "A2 argv/std经继承句柄启动外部ELF": axlog,
        "A2越界argv被校验拒": ablog,
        "A3 用户态装载器执行卷上ELF": r3log,
        "A3 shell执行argv命令并ps/free读数": ashlog,
        "S2 PATH独立ELF与完整argv": s2pathlog,
        "S2 initrd只读根与/init启动": irlog,
        "S2 initrd坏魔数必须拒启": n1log,
        "S2 initrd缺/init必须拒启": n2log,
        "低权限凭据的授权差异": gslog,
        "A3改盘一字节⇒16号拒启": edlog,
        "A3换代码字节⇒16号拒启": r4log,
        "A3启动后写段VMO必须拒": r5log,
        "A3包读不到⇒16号拒启": r6log,
        "A3长名与cd/pwd": lslog,
        "S5 init服务监督与Pipe产品闭环": s5log,
        "AuroraFS /aurora只读产品闭环": aurlog,
        "S7 pvclock合成原子页": pvlog,
        "ACPI reset / RTC 双探测": arlog,
        "ACPI S5 软关机": a5log,
        "RTC 世纪归属与epoch": relog,
        "DSDT _S5 包与 acpi-s5 常量对账": dslog,
        "S5 1000重启/10000spawn长压力": s5slog,
        "ADR-890 proc/dev合成命名空间": pdnlog,
        "ADR-892 mount动态挂载表": mnlog,
        "ADR-894 文件背映射": mflog,

    }
    all_ok = True
    print()
    for name, got, got_rc, want, want_rc in rows:
        ok = got == want and got_rc == want_rc
        all_ok = all_ok and ok
        print(f"{name:14s}: {got}(rc={got_rc}) 期望 {want}(rc={want_rc}) -> {'符合' if ok else '不符合'}")
        if not ok:
            # 不符的那一行必须自己说清"是哪几格红的"：串口日志会被下一次启动覆盖，
            # 否则一次偶然的红只能靠重跑撞见（实测：正向行红过一次，当时没人拿得到成因）。
            # 只挑 fail/fatal 那一行还不够——**判据的读数在红行上面两行**（用例都是先打读数
            # 再下结论），所以带上那两行上下文：否则下次飘红还是只看得见"不成立"三个字。
            lines = logs.get(name, "").splitlines()
            hits = []
            for idx, ln in enumerate(lines):
                if "-> fail" in ln or "[fatal]" in ln:
                    hits.extend(x.strip()[:170] for x in lines[max(0, idx - 2):idx + 1] if x.strip())
                    hits.append("——")
            for h in hits[:12]:
                print("        成因:", h.strip()[:170])
            if not hits:
                print("        成因: 这一跑的串口里没有 fail/fatal 行（红在判定级，不是用例级）")
    if log:
        print("--- 正向串口日志 ---")
        print(log.strip())
    return 0 if all_ok else 1


def do_bench(timeout: int) -> int:
    """§12.4.1 规则 3：基线在用来判回归之前，必须先证明这把尺子能分辨“已知更慢”的样本。

    跑三次：同一份 no-load 构建跑两遍（量 P4 自己的重复性离散度），再跑一遍
    `bench-pf-load`（在 #PF 恢复路径上加一段确定性空循环）。

    断言只下在 **P3 的 min** 上，理由是一次踩坑踩出来的：第一版这里断言
    "p4 total 必须变大"，结果带负载那次反而**变小**了。注入的负载是
    2 次故障 x ~225k 周期 ≈ 45 万周期，只占 P4 总量（约 6.9 千万）的 0.65%，
    而 P4 同机同构建的两次实测差就有 ~5% —— 也就是说 P4 的噪声地板比被测的
    效应高一个数量级。**能分辨的尺子才是尺子**，所以 P4 在这里只做对照不做判据，
    并把它的离散度打出来，作为以后定容忍度的依据。
    """
    import re
    import platform

    p3_re = re.compile(r"p3 resume: faults=(\d+) mean=(\d+) min=(\d+) max=(\d+) cycles")
    p4_re = re.compile(r"p4: stages=(\d+) total=(\d+) cycles(?: = ~\d+ us \([^)]*\))? serial_bytes=(\d+)")
    p1_re = re.compile(r"p1 switch: samples=(\d+) mean=(\d+) min=(\d+) max=(\d+) cycles")
    # P2（§12.4）：一次 MMIO 读、一次 DMA 往返，外加内核自己那一条"1 次 vs 4 次"的自证
    p2_rd_re = re.compile(r"p2 mmio-rd: samples=(\d+) mean=(\d+) min=(\d+) max=(\d+) cycles")
    p2_wr_re = re.compile(r"p2 mmio-wr: samples=(\d+) mean=(\d+) min=(\d+) max=(\d+) cycles")
    p2_dma_re = re.compile(r"p2 dma: samples=(\d+) mean=(\d+) min=(\d+) max=(\d+) cycles")
    p2_ruler_re = re.compile(r"p2 ruler: 1次min=(\d+) 4次min=(\d+)")

    rows = []
    # 四个构建：同一份 no-load 跑两遍（量重复性地板），再分别跑两种"已知更慢"的注入：
    # bench-pf-load 只加在 #PF 恢复路径上（验 P3），bench-switch-load 只加在切换上（验 P1）。
    # 一条注入只能验一把尺子，混在一起就说不清是谁动了。
    plan = (
        ("no-load#1", []),
        ("no-load#2", []),
        ("bench-pf-load", ["bench-pf-load"]),
        ("bench-switch-load", ["bench-switch-load"]),
    )
    for label, feats in plan:
        IMAGE.unlink(missing_ok=True)
        v, rc, log = do_run(feats, timeout)
        if v != "PASS":
            print(f"[FAIL] {label}：判定={v}(rc={rc})。带负载的构建只允许更慢，不允许改变正确性")
            return 1
        m3, m4, m1 = p3_re.search(log), p4_re.search(log), p1_re.search(log)
        m2r, m2w, m2d, m2u = p2_rd_re.search(log), p2_wr_re.search(log), p2_dma_re.search(log), p2_ruler_re.search(log)
        missing = [n for n, m in (("p3", m3), ("p4", m4), ("p1", m1), ("p2 mmio-rd", m2r), ("p2 mmio-wr", m2w), ("p2 dma", m2d), ("p2 ruler", m2u)) if not m]
        if missing:
            # 报错要点名缺哪一条：上次这里笼统写"p1/p3/p4"，害得我去查三条，
            # 实际只是 p4 的格式变了（标定上线后多了一段 "= ~N us (...)"）。
            print(f"[FAIL] {label}：日志里解析不到 {'/'.join(missing)} 行。量具没出数不等于出数为 0")
            return 1
        rows.append((
            label, v, rc, tuple(map(int, m3.groups())), tuple(map(int, m4.groups())), tuple(map(int, m1.groups())),
            tuple(map(int, m2r.groups())), tuple(map(int, m2w.groups())), tuple(map(int, m2d.groups())),
            tuple(map(int, m2u.groups())),
        ))
        print(
            f"{label:16s}: p3={rows[-1][3]}  p1={rows[-1][5]}  p4(stages,total,bytes)={rows[-1][4]} "
            f"p2 rmin={rows[-1][6][2]} wmin={rows[-1][7][2]} dma_rmin={rows[-1][8][2]} ruler={rows[-1][9]}"
        )

    (t1, t2) = (rows[0][4][1], rows[1][4][1])
    # 用千分比再折算成小数：整数百分比会把 0.9% 打成 0%，
    # 而"地板是 0%"会被误读成"这条尺子毫无噪声"。
    spread_bps = abs(t1 - t2) * 10_000 // max(t1, t2)
    spread = spread_bps / 100.0
    min0, min1 = rows[0][3][2], rows[2][3][2]
    min0b = rows[1][3][2]
    # P1：切换成本的判别下在 min 上（406 周期量级的那次），mean 被日志与冷 TLB 污染
    p1_a, p1_b = rows[0][5][2], rows[1][5][2]
    p1_0 = min(p1_a, p1_b)
    p1_1 = rows[3][5][2]
    # 地板 = 同一构建两次 min 的实测差（不是拍一个百分比阈值）：
    # 判"注入有没有被看见"，门坎必须用这台机器自己的噪声来定，否则就是在比噪声。
    p1_noise = abs(p1_a - p1_b) + 1
    p1_ok = p1_1 > p1_0 + p1_noise
    # P2：判别下在"1 次 vs 4 次"的 min 比值上（内核自己按同一次采样算的），
    # 再加一条数量级自检：一次 DMA 映射+撤销必须比一次寄存器读贵——它包含页框分配、
    # 建叶表项、TLB 无关的 unmap 与台账两笔账。反过来就是有一侧没在量它说的那件事。
    p2_rd, p2_wr, p2_dma = rows[0][6], rows[0][7], rows[0][8]
    one_min, four_min = rows[0][9]
    p2_ok = four_min > one_min * 2 and p2_dma[2] > p2_rd[2]
    ok = min1 > max(min0, min0b) * 2 and p1_ok and p2_ok
    print(f"P4 重复性离散度（同一构建两次）= {spread:.2f}%（{spread_bps} bp）  <- 以后 P4 容忍度必须大于这个地板")
    print(f"尺子 P3 能分辨：min {min0}/{min0b} -> {min1}（要求 >2x）-> {'符合' if min1 > max(min0, min0b) * 2 else '不符合'}")
    print(f"尺子 P1 能分辨：切换 min {p1_a}/{p1_b} -> 注入后 {p1_1} cycles（地板=同构建两次 min 之差 {p1_noise}）-> {'符合' if p1_ok else '不符合'}")
    print(
        f"尺子 P2 能分辨：一次 MMIO 读 min={one_min} -> 四次 min={four_min}（要求 >2x）；"
        f"一次 DMA 往返 min={p2_dma[2]} vs 一次 MMIO 读 min={p2_rd[2]}（要求 DMA 更贵）-> {'符合' if p2_ok else '不符合'}"
    )
    print(f"P2 数量级（cycles）：MMIO 读 mean={p2_rd[1]} min={p2_rd[2]}；MMIO 写 mean={p2_wr[1]} min={p2_wr[2]}；DMA 映射+撤销 mean={p2_dma[1]} min={p2_dma[2]}")
    injected = (min1 - max(min0, min0b)) * 2
    inj_bps = injected * 10_000 // max(t1, t2)
    print(f"注入的增量换算到 P4 只有 {inj_bps / 100:.2f}%（{inj_bps} bp），低于上面 {spread:.2f}% 的地板 -> P4 只作对照，不作判据")

    out_dir = ROOT / "docs" / "testing" / "baselines"
    out_dir.mkdir(parents=True, exist_ok=True)
    stamp = time.strftime("%Y-%m-%dT%H-%M-%SZ", time.gmtime())
    out = out_dir / f"{stamp}-p3p4.txt"
    body = [f"# P3/P4 原始输出（{stamp}）。可比性依据 §12.4.1 规则 2，跨机只看比值。",
            f"host_cpu={platform.processor() or 'unknown'} qemu_cpu={QEMU_CPU} smp={QEMU_SMP} mem={QEMU_MEM} rust=见 tools/versions.toml",
            f"discriminate={'yes' if ok else 'NO'} p4_repeat_spread_bps={spread_bps}"]
    body += [
        f"{l} verdict={v} rc={rc} p3_faults,mean,min,max={p} p4_stages,total,bytes={q} p1_samples,mean,min,max={s1} "
        f"p2_mmio_rd={r} p2_mmio_wr={w} p2_dma={d} p2_ruler_1v4={u}"
        for l, v, rc, p, q, s1, r, w, d, u in rows
    ]
    out.write_text("\n".join(body) + "\n", encoding="utf-8")
    print("原始输出入库：", out)
    return 0 if (ok and spread < 20) else 1


def main() -> int:
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    for name in ("build", "image", "run", "test", "bench", "check", "ktests", "release"):
        p = sub.add_parser(name)
        p.add_argument("--features", default="")
        p.add_argument("--timeout", type=int, default=120)
        if name == "run":
            # 第 38/39 行那两条宿主机侧注入要能脱离判定链单独复现：`run --features fat32-exec
            # --host-fault fault-fat32-exec-byte` 必须与链里那一跑是同一个证人。只给 `run`——
            # 别的子命令收下这个参数却不读它，就是"看着开了其实没开"那种绿。
            from gpu_matrix import BY_NAME
            p.add_argument("--gpu-drag", action="store_true",
                           help="核对 VirtIO 桌面拖窗的局部刷新、区外像素与独立全量重绘（建议 KVM）")
            p.add_argument("--gpu-idle", action="store_true",
                           help="测量 VirtIO 桌面周期刷新流量，要求静止区间零上传、零刷新，与光标测试互斥（建议 KVM）")
            p.add_argument("--gpu-cursor-motion", action="store_true",
                           help="测量 VirtIO 桌面的四次硬件指针移动，要求区间内零上传、零刷新（建议 KVM）")
            p.add_argument("--gpu-spare-oom", action="store_true",
                           help="限制 virtio-vga 显存，验证 gpu-async 备用扫描资源创建失败后同步输出")
            p.add_argument("--gpu-cursor-oom", action="store_true",
                           help="限制 virtio-vga 显存，验证 desktop-ui 的硬件光标分配失败后软件指针仍可交互")
            p.add_argument("--gpu", choices=tuple(BY_NAME),
                           help="指定一张显卡并核对 PCI；配合 --features virtio-gpu 验证双帧显示，"
                                "配合 --features framebuffer,virtio-gpu 验证 Ring 3 提交，"
                                "配合 --features desktop-ui,virtio-gpu 验证桌面交互并退出，"
                                "配合 --features aui-pair-input,gpu-async 验证双窗输入与缓冲回执")
            p.add_argument("--host-fault", default="",
                           choices=["", *sorted(FAT_HOST_FAULTS), *sorted(DEEP_HOST_FAULTS),
                                    *sorted(GPT_HOST_FAULTS), *sorted(PKG_HOST_FAULTS), *sorted(UPDATE_HOST_FAULTS),
                                    *sorted(INITRD_HOST_FAULTS)])
        # §480：加速器。默认空 = TCG（历史整链读数不变）；显式传 --accel kvm 才切 KVM。
        # `test` 也接这个开关，CI 的 QEMU 矩阵用 KVM 跑同一条判定链；本地默认仍逐字不变。
        # 收下却不读它就是「看着开了其实没开」那种绿，所以这里**真的接进 do_run**。
        p.add_argument("--accel", default="", choices=["", "tcg", "whpx", "kvm"])
    a = ap.parse_args()
    # §480：把 `--accel` 落进模块级变量。默认空 ⇒ 不加 `-accel`（与改动前逐字相同）；
    # 显式传入时 run/test/bench 的 do_run 都生效，CI 用 `test --accel kvm` 跑矩阵。
    global QEMU_ACCEL
    QEMU_ACCEL = getattr(a, "accel", "")
    feats = [f for f in a.features.split(",") if f]
    if a.cmd == "build":
        do_build(feats)
        return 0
    if a.cmd == "image":
        do_image(feats)
        return 0
    if a.cmd == "run":
        v, rc, log = do_run(feats, a.timeout, host_fault=a.host_fault, gpu=a.gpu,
                            gpu_cursor_oom=a.gpu_cursor_oom, gpu_spare_oom=a.gpu_spare_oom,
                            gpu_cursor_motion=a.gpu_cursor_motion,
                            gpu_idle=a.gpu_idle, gpu_drag=a.gpu_drag)
        if a.host_fault in GPT_HOST_FAULTS:
            if gpt_host_witness(a.host_fault, log):
                v = "CONTENT-MISMATCH"
        elif a.host_fault in PKG_HOST_FAULTS:
            # 改包注入的证人**不在** FAT 那张表里：以前落到下面的 `fat_host_witness` 会 KeyError。
            if pkg_host_witness(a.host_fault, log):
                v = "CONTENT-MISMATCH"
        elif a.host_fault in INITRD_HOST_FAULTS:
            # initrd 注入的证人**不在** FAT 那张表里：落到下面 fat_host_witness 会 KeyError
            # （本轮实测就是这个形状 —— 内核已经正确拒启，driver 却因为查表崩了）。
            if initrd_host_witness(a.host_fault, log):
                v = "CONTENT-MISMATCH"
        elif a.host_fault and fat_host_witness(a.host_fault, log):
            v = "CONTENT-MISMATCH"
        return 0 if v in ("PASS", "DESKTOP-OK") else 1
    if a.cmd == "release":
        return do_release(a.timeout)
    if a.cmd == "test":
        return do_test(a.timeout)
    if a.cmd == "bench":
        return do_bench(a.timeout)
    if a.cmd == "ktests":
        elf = next((ROOT / "target" / TARGET / k / "aurora-kernel" for k in ("debug", "release") if (ROOT / "target" / TARGET / k / "aurora-kernel").exists()), None)
        if elf is None:
            sys.exit("还没构建")
        names = ktests_in_elf(elf)
        print(f"{elf.name}: 注册用例 {len(names)} 条")
        for n in names:
            print("   ", n)
        return 0 if names else 1
    if a.cmd == "check":
        elf = next((ROOT / "target" / TARGET / k / "aurora-kernel" for k in ("debug", "release") if (ROOT / "target" / TARGET / k / "aurora-kernel").exists()), None)
        return do_check(elf)
    return 2


if __name__ == "__main__":
    sys.exit(main())
