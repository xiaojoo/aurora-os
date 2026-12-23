#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""AuroraUI 的三条硬约束门禁：no_std / 零堆 / 无 GPU 加速。

对应 docs/adr/ADR-800-AuroraUI的no_std零堆无GPU加速三条硬约束成文与门禁.md。

本脚本只做静态文本扫描，不依赖 cargo/rustc——给没有编译环境、只能读文件的场景一个
可重复运行的真实检查，不是猜。2026-12-23 本轮在 XIAOJOO 设备上实测跑过，见 ADR-800。

三条约束：
  1. no_std：除 aui-host（文档明确的宿主端 std 工具例外）外，每个 aui-* crate 的
     lib.rs/main.rs 必须声明 `#![no_std]` 或 `#![cfg_attr(not(test), no_std)]`。
  2. 零堆：非 `#[cfg(test)]` 代码路径不得出现 Vec/Box/Rc/Arc/String::/HashMap/
     BTreeMap/`extern crate alloc`——固定容量数组 `[T; N]` + 长度字段才是正确写法。
  3. 无 GPU 加速：Cargo.toml 的依赖里不得出现任何 GPU API 绑定关键词
     （wgpu/vulkano/ash/glow/metal/...）。

已知坑（踩过一次，记下来避免重犯）：
  - aui-host 的文档注释里原文写着 "不是漏了 `#![no_std]`"——如果只用裸字符串匹配
    `"#![no_std]" in text`，会把这句解释自己为什么不用 no_std 的注释，
    误判成"声明了 no_std"。必须先读这个 crate 自己的文档边界，不能只靠正则。
  - `#[cfg(test)] mod tests;` 挂在 lib.rs 里时，tests.rs 整个文件的 std/堆用法都是
    合法的——但如果按单文件扫描、只看本文件内有没有 `#[cfg(test)]` 字样，会把
    整个 tests.rs 的 Vec<> 误判成违规。必须先从 lib.rs 解析出哪些 mod 是
    `#[cfg(test)]` 挂进来的整文件，再跳过这些文件。
"""
import json
import os
import re
import sys

GPU_KEYWORDS = [
    "wgpu", "vulkano", "ash", "glow", "metal", "gfx-hal", "glium",
    "three-d", "bevy", "glutin", "naga", "vulkan", "d3d", "directx",
    "opengl", "khronos",
]
ALLOC_PATTERNS = [
    r"\bVec<", r"\bBox<", r"\bRc<", r"\bArc<", r"\bString::",
    r"\bHashMap<", r"\bBTreeMap<", r"extern crate alloc",
]

# 文档明确记录的例外：aui-host 是 "aui-* 里唯一允许用 std 的 crate"
# （见 crates/aui-host/src/lib.rs 头部文档注释），宿主端预览/测试工具，
# 从不编进真机目标，不受这三条约束管。
DOCUMENTED_EXCEPTIONS = {"aui-host"}


def find_test_only_files(crate_dir):
    test_files = set()
    for entry in ("lib.rs", "main.rs"):
        p = os.path.join(crate_dir, "src", entry)
        if not os.path.isfile(p):
            continue
        with open(p, "r", encoding="utf-8", errors="replace") as f:
            text = f.read()
        for m in re.finditer(r"#\[cfg\(test\)\]\s*\n\s*mod\s+(\w+)\s*;", text):
            test_files.add(m.group(1) + ".rs")
    return test_files


def check_crate(root, crate):
    crate_dir = os.path.join(root, crate)
    if crate in DOCUMENTED_EXCEPTIONS:
        return {"status": "exempt", "reason": "文档明确的例外（宿主端 std 工具）"}

    cargo_toml = os.path.join(crate_dir, "Cargo.toml")
    src_dir = os.path.join(crate_dir, "src")
    result = {"no_std_decl": None, "gpu_deps": [], "real_alloc_hits": []}

    if os.path.isfile(cargo_toml):
        with open(cargo_toml, "r", encoding="utf-8", errors="replace") as f:
            toml_text = f.read()
        for kw in GPU_KEYWORDS:
            if re.search(kw, toml_text, re.IGNORECASE):
                result["gpu_deps"].append(kw)

    for entry_file in ("lib.rs", "main.rs"):
        p = os.path.join(src_dir, entry_file)
        if os.path.isfile(p):
            with open(p, "r", encoding="utf-8", errors="replace") as f:
                head = f.read(2000)
            if re.search(r"#!\[cfg_attr\(not\(test\),\s*no_std\)\]", head):
                result["no_std_decl"] = f"{entry_file}: #![cfg_attr(not(test), no_std)]"
            elif "#![no_std]" in head:
                result["no_std_decl"] = f"{entry_file}: #![no_std]"
            break

    test_only_files = find_test_only_files(crate_dir)
    if os.path.isdir(src_dir):
        for dirpath, _, filenames in os.walk(src_dir):
            for fn in filenames:
                if not fn.endswith(".rs") or fn in test_only_files or fn == "tests.rs":
                    continue
                fp = os.path.join(dirpath, fn)
                with open(fp, "r", encoding="utf-8", errors="replace") as f:
                    lines = f.readlines()
                in_test_block = False
                brace_depth_at_test = None
                depth = 0
                for i, line in enumerate(lines, start=1):
                    depth += line.count("{") - line.count("}")
                    if re.search(r"#\[cfg\(test\)\]", line):
                        in_test_block = True
                        brace_depth_at_test = depth
                    if in_test_block and brace_depth_at_test is not None and depth < brace_depth_at_test:
                        in_test_block = False
                    for pat in ALLOC_PATTERNS:
                        if re.search(pat, line) and not in_test_block:
                            result["real_alloc_hits"].append({
                                "file": os.path.relpath(fp, crate_dir),
                                "line": i,
                                "text": line.strip()[:90],
                            })
    return result


def main():
    root = sys.argv[1] if len(sys.argv) > 1 else os.path.join(
        os.path.dirname(os.path.abspath(__file__)), "..", "crates"
    )
    crates = sorted(d for d in os.listdir(root) if d.startswith("aui-"))
    report = {c: check_crate(root, c) for c in crates}

    bad = []
    for c, r in report.items():
        if r.get("status") == "exempt":
            continue
        if not r["no_std_decl"]:
            bad.append(f"{c}: 没有声明 no_std")
        if r["gpu_deps"]:
            bad.append(f"{c}: Cargo.toml 命中 GPU 关键词 {r['gpu_deps']}")
        if r["real_alloc_hits"]:
            bad.append(f"{c}: {len(r['real_alloc_hits'])} 处疑似堆分配")

    print(json.dumps(report, indent=2, ensure_ascii=False))
    if bad:
        print("\n=== 不合规 ===", file=sys.stderr)
        for b in bad:
            print(b, file=sys.stderr)
        sys.exit(1)
    print("\n=== 三条约束全部满足（%d 个 crate，1 个文档例外） ===" % (len(crates) - 1))
    sys.exit(0)


if __name__ == "__main__":
    main()
