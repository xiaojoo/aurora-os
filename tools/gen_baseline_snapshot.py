#!/usr/bin/env python3
"""生成/核对 Aurora OS 的工程化数字基线。"""

from __future__ import annotations

import argparse
import datetime as dt
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
SNAPSHOT = ROOT / "docs" / "baseline-snapshot.json"
BASELINE_DOC = ROOT / "docs" / "BASELINE.md"
# **ADR-390 补记**：`aurora-shell-core` 原来**不在**这个列表里。
#
# 它是 `user/shell-core` 的包名（16 条历史/ESC 判据 + 9 条别名判据），
# 一直在 `cargo test -p aurora-shell-core` 里跑，但**从没进过基线统计** ——
# 那是「门禁看起来在管，实际漏了一个包」的形状。补上。
# **ADR-435 补记**：`host-ssh` 原来**不在**这个列表里。
#
# 它是 `crates/host-ssh` 的包名（SSH 协议层，ADR-381 起），
# 一直在 `cargo test -p host-ssh` 里跑，但**从没进过基线统计** ——
# 那是与 ADR-390（`aurora-shell-core`）**同一形状**的漏。补上。
PACKAGES = ("host-initramfs", "host-tcp", "host-fw", "host-svc", "host-aurorafs", "host-pvclock",
            "host-svc-unit", "aui-core", "aui-render", "aui-host", "aui-widgets", "aui-shell", "aui-app", "aui-text", "aui-compositor", "aui-input", "aui-calc", "aui-ime", "aui-editor", "aui-store", "aui-desktop", "aurora-shell-core", "host-ssh",
            # ADR-760 第七片：`kernel/src/once.rs` 的宿主影子。**必须登记在这里**——
            # 只写进 `cargo test -p` 的命令行而不进 PACKAGES，就是上面注释里那种"跑了但没进基线"的漏。
            "host-once",
            # ADR-760 第二十片：`kernel/src/percpu.rs` 的宿主影子（9 条用例）。
            "host-percpu",
            # ADR-760 第二十六片：`kernel/src/scratch.rs` 的宿主影子（8 条用例）。
            "host-scratch",
            # ADR-864（阶段 B 第四片）：`kernel/src/memory/pcp.rs` 的宿主影子（8 条用例）。
            "host-pcp",
            # ADR-866（阶段 B 第五片）：`kernel/src/dyntable.rs` 的宿主影子（8 条用例）。
            "host-dyntable",
            # ADR-867（阶段 B 第六片）：`kernel/src/memory/large.rs` 的宿主影子（8 条用例）。
            "host-large",
            # ADR-869（阶段 C 第一片）：`kernel/src/sched/sigdefault.rs` 的宿主影子（8 条用例）。
            "host-sigdefault",
            # ADR-865：独立日历应用包 `aui-calendar`（28 条模型/UI/农历用例）。
            "aui-calendar",
            # ADR-868：Qalculate! GTK 风格计算器包 `aui-qalc`（30 条引擎/UI 用例）。
            "aui-qalc",
            # ADR-871：RustMusic 风格音乐播放器包 `aui-music`（27 条模型/UI 用例）。
            "aui-music",
            # ADR-881：ClamAV 风格安全中心包 `aui-security`（22 条模型/UI 用例）。
            "aui-security",
            # ADR-882：AHCI 端口几何与 FIS 槽位容量纯计算宿主影子。
            "host-ahci",
            # ADR-883：`root=` 命令行纯解析宿主影子。
            "host-blocksrc",

            # ADR-879：C10 Core ELF64 构图与 C11 信号 ABI 纯值层宿主测试。
            "host-sigcore", "aurora-user-runtime",
            # ADR-896（S3.2）：AuroraFS 新卷格式与 GPT 装配共享纯库（6 条宿主测试）。
            "aurorafs-mkfs",
            # ADR-897（S3.3）：`.aurpkg` v1 固定格式解析/验签纯库（10 条宿主测试）。
            "aurorafs-pkg")



# **ADR-436：为什么 `aurora-kernel` 与 `aurora-user-shell` 不在这里**

#

# 它们也有 `#[test]`，但**是 `no_std` 二进制**（自带 `#[panic_handler]`），

# `cargo test -p aurora-kernel` 直接报：

#   error[E0152]: found duplicate lang item `panic_impl`

#

# 它们的测试是**内核内 ktest**，由 `ktests` 那一跑覆盖 —— 那是**另一条门禁**。

#

# **把它们加进来会让 `cargo test` 直接失败** —— 那不是「补漏」，是「弄坏门禁」。
FUZZ_SECONDS = 600
FUZZ_MAX_LEN = 4096


def cargo_bin() -> str:
    local = ROOT / ".tools" / "cargo" / "bin" / ("cargo.exe" if os.name == "nt" else "cargo")
    if local.is_file():
        return str(local)
    found = shutil.which("cargo")
    if not found:
        raise RuntimeError("找不到 cargo")
    return found


def run(args: list[str]) -> str:
    proc = subprocess.run(args, cwd=ROOT, text=True, encoding="utf-8", errors="replace",
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if proc.returncode != 0:
        raise RuntimeError(f"命令失败({proc.returncode}): {' '.join(args)}\n{proc.stderr[-2000:]}")
    return proc.stdout


def canonical_test_name(name: str) -> str:
    """把测试名里 Rustdoc 输出的源文件路径统一成 `/` 分隔。

    `#[path]` 引内核源码的宿主 crate（host-percpu 等）会带出一条 doctest，名字形如
    `crates/host-percpu/src/../../../kernel/src/percpu.rs - percpu_impl::PerCpu (line 52)`。
    rustdoc 按宿主分隔符拼路径：Windows 是 `\\`，Linux 是 `/`。名字要进
    `names_sha256` 与宿主基线比对，不统一就会让同一份源码在 CI（Linux）与本地（Windows）
    算出两个哈希——host-percpu 进基线后（2026-12-14 晚）s1 的 host-tests 全红就是这个原因。
    """
    return name.replace("\\", "/")


def sha_names(names: list[str]) -> str:
    return hashlib.sha256("\n".join(sorted(names)).encode("utf-8")).hexdigest()


def host_tests(cargo: str) -> dict:
    by_crate: dict[str, int] = {}
    names: list[str] = []
    for package in PACKAGES:
        out = run([cargo, "test", "-p", package, "--", "--list"])
        current = [canonical_test_name(line[:-6]) for line in out.splitlines() if line.endswith(": test")]
        by_crate[package] = len(current)
        names.extend(f"{package}::{name}" for name in current)
    ignored = 0
    for package in PACKAGES:
        for path in (ROOT / "crates" / package / "src").rglob("*.rs"):
            ignored += len(re.findall(r"#\s*\[\s*ignore\b", path.read_text(encoding="utf-8")))
    return {
        "minimum": 300,
        "count": len(names),
        "by_crate": by_crate,
        "names_sha256": sha_names(names),
        "ignored": ignored,
    }


def metadata(cargo: str) -> dict:
    data = json.loads(run([cargo, "metadata", "--format-version", "1", "--locked"]))
    members = set(data["workspace_members"])
    return {
        "workspace_members": len(members),
        "external_packages": len(data["packages"]) - len(members),
    }


def check_gates() -> dict:
    src = (ROOT / "tools" / "aurora.py").read_text(encoding="utf-8")
    start = src.index("def do_check(")
    end = src.index("    rc = 0", start)
    names = re.findall(r'^\s*"(check-[^"]+)":', src[start:end], re.M)
    return {"count": len(names), "names_sha256": sha_names(names)}


def fuzz_targets() -> dict:
    targets = sorted(path.stem for path in (ROOT / "fuzz" / "fuzz_targets").glob("*.rs"))
    return {
        "minimum": 6,
        "targets": targets,
        "seconds_per_target": FUZZ_SECONDS,
        "max_len": FUZZ_MAX_LEN,
    }


def collect() -> dict:
    cargo = cargo_bin()
    version = run([cargo, "-V"]).strip().split()[1]
    return {
        "schema_version": 1,
        "source_commit": run(["git", "rev-parse", "HEAD"]).strip(),
        "generated_at": dt.datetime.now(dt.timezone.utc).isoformat(),
        "toolchain": {"cargo": version},
        "workspace": metadata(cargo),
        "checks": check_gates(),
        "host_tests": host_tests(cargo),
        "miri": {"nightly": "nightly", "packages": list(PACKAGES)},
        "fuzz": fuzz_targets(),
        "doc_scope": ["docs/BASELINE.md"],
    }


def marker_values() -> dict[str, str]:
    text = BASELINE_DOC.read_text(encoding="utf-8")
    return dict(re.findall(r"<!-- aurora:metric ([a-z_]+) -->(\d+)<!-- /aurora:metric -->", text))


def validate(data: dict) -> list[str]:
    errors: list[str] = []
    if data["host_tests"]["count"] < data["host_tests"]["minimum"]:
        errors.append(f"宿主测试 {data['host_tests']['count']} < {data['host_tests']['minimum']}")
    if data["host_tests"]["ignored"] != 0:
        errors.append(f"存在 {data['host_tests']['ignored']} 个 ignored 宿主测试")
    if len(data["fuzz"]["targets"]) < data["fuzz"]["minimum"]:
        errors.append(f"fuzz 目标 {len(data['fuzz']['targets'])} < {data['fuzz']['minimum']}")
    if data["fuzz"]["seconds_per_target"] < 600:
        errors.append("fuzz 单目标冒烟不足 600 秒")
    expected = {
        "host_tests": data["host_tests"]["count"],
        "fuzz_targets": len(data["fuzz"]["targets"]),
        "checks": data["checks"]["count"],
    }
    for key, value in marker_values().items():
        if key in expected and int(value) != expected[key]:
            errors.append(f"docs/BASELINE.md 的 {key}={value}，实际={expected[key]}")
    for key in expected:
        if key not in marker_values():
            errors.append(f"docs/BASELINE.md 缺 {key} 数字标记")
    return errors


def main() -> int:
    parser = argparse.ArgumentParser()
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", action="store_true")
    mode.add_argument("--check", action="store_true")
    args = parser.parse_args()
    data = collect()
    errors = validate(data)
    if errors:
        for error in errors:
            print(error, file=sys.stderr)
        return 1
    if args.write:
        SNAPSHOT.write_text(json.dumps(data, ensure_ascii=False, indent=2, sort_keys=True) + "\n",
                            encoding="utf-8", newline="\n")
        print(f"wrote {SNAPSHOT.relative_to(ROOT)}: tests={data['host_tests']['count']} "
              f"fuzz={len(data['fuzz']['targets'])} checks={data['checks']['count']}")
        return 0
    if not SNAPSHOT.is_file():
        print(f"缺 {SNAPSHOT.relative_to(ROOT)}", file=sys.stderr)
        return 1
    old = json.loads(SNAPSHOT.read_text(encoding="utf-8"))
    for key in ("toolchain", "workspace", "checks", "host_tests", "miri", "fuzz", "doc_scope"):
        if old.get(key) != data[key]:
            print(f"baseline {key} 漂移: snapshot={old.get(key)} actual={data[key]}", file=sys.stderr)
            return 1
    print(f"baseline ok: tests={data['host_tests']['count']} fuzz={len(data['fuzz']['targets'])} "
          f"checks={data['checks']['count']}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
