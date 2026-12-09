#!/usr/bin/env python3
"""同步 -> 离线构建 -> 启动 宿主桌面 UI(crates/host-ui)。

为什么需要这个脚本,而不是直接 'cargo build -p host-ui':

1. 'crates/host-ui' **不是** 根 workspace 的成员。'docs/architecture/crates.toml' 写明它随
   "WIP 功能后移植"推迟登记(Slint 依赖树会让 SBOM 门禁的假设失效)。根 Cargo.toml 里没有它,
   所以 'cargo build -p host-ui' 会报 did not match any packages。
2. 它的 Cargo.toml 里写着 '[lints] workspace = true',**单独拿出来会编译失败**
   ("failed to find a workspace root")。所以必须在构建目录里生成一份不带 workspace 继承的清单。
3. 本机 Rust 工具链没有进 PATH。仓库自带 '.tools/cargo'(tools/aurora.py 的默认 CARGO 就是它),
   连同 604 个 crate 的离线缓存;用它就不需要联网,也不依赖本机装没装 Rust。

用法:
    python tools/ui_desktop.py                # 同步 + 构建 + 启动
    python tools/ui_desktop.py --no-launch    # 只构建
    python tools/ui_desktop.py --release      # release 构建
    python tools/ui_desktop.py --restart      # 先杀掉正在跑的实例再启动
    python tools/ui_desktop.py --online       # 允许联网(离线缓存缺包时)
    python tools/ui_desktop.py --clean        # 先清掉构建目录

退出码:0 = 构建成功(且启动成功);1 = 构建或启动失败。构建产物落在 build/host-ui/ 下,
'.gitignore' 已经忽略 /build/,不会被误提交。
"""
from __future__ import annotations

import argparse
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CRATE = ROOT / "crates" / "host-ui"
BUILD_ROOT = ROOT / "build" / "host-ui"
CARGO_HOME = ROOT / ".tools" / "cargo"
CARGO = CARGO_HOME / "bin" / "cargo.exe"
EXE_NAME = "aurora-desktop.exe"

# 与 crates/host-ui/Cargo.toml 保持一致;两处差别都是"离开 workspace"必须的:
#   1) 去掉 [lints] workspace = true —— 找不到 workspace 根会直接编译失败;
#   2) 补一个空的 [workspace] 表 —— 构建目录在仓库内,不加的话 cargo 会认为
#      "current package believes it's in a workspace when it's not"。
MANIFEST = """[workspace]

[package]
name = "aurora-desktop-host"
version = "0.1.0"
edition = "2021"
publish = false
build = "build.rs"
description = "Aurora OS host desktop UI built with Slint (out-of-workspace build)"

[[bin]]
name = "aurora-desktop"
path = "src/main.rs"

[dependencies]
chrono = { version = "0.4", default-features = false, features = ["clock"] }
slint = { version = "=1.19.0", default-features = false, features = ["std", "backend-winit", "renderer-software", "software-renderer-systemfonts", "accessibility", "compat-1-2"] }

[build-dependencies]
slint-build = { version = "=1.19.0", default-features = false, features = ["renderer-software", "compat-1-18"] }
"""


def fail(message: str) -> None:
    print(f"[FAIL] {message}", file=sys.stderr)
    raise SystemExit(1)


def newest_source_mtime() -> float:
    """源码树里最新的 .slint / .rs / build.rs 时间戳,用来判构建产物是否够新。"""
    newest = 0.0
    for pattern in ("ui/**/*.slint", "src/**/*.rs", "build.rs"):
        for path in CRATE.glob(pattern):
            newest = max(newest, path.stat().st_mtime)
    return newest


def sync_sources() -> None:
    """把 crate 源码同步进构建目录(不碰 target/,那是增量缓存)。"""
    BUILD_ROOT.mkdir(parents=True, exist_ok=True)
    for name in ("ui", "src"):
        source = CRATE / name
        if not source.is_dir():
            fail(f"缺少源码目录 {source}")
        target = BUILD_ROOT / name
        if target.exists():
            shutil.rmtree(target)
        shutil.copytree(source, target)
    shutil.copy2(CRATE / "build.rs", BUILD_ROOT / "build.rs")
    # 清单由本脚本生成,不复制 crate 里的那份(那份带 workspace 继承)。
    (BUILD_ROOT / "Cargo.toml").write_text(MANIFEST, encoding="utf-8", newline="\n")


def stop_instances() -> list[int]:
    """结束正在跑的 aurora-desktop(不结束就换不了产物文件)。"""
    pids = running_instances()
    for pid in pids:
        subprocess.run(["taskkill", "/PID", str(pid), "/F"],
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    if pids:
        time.sleep(0.8)
    return pids


def build(release: bool, online: bool) -> Path:
    # 产物文件被正在运行的实例锁着,必须先结束它,否则 cargo 换不了文件。
    stopped = stop_instances()
    if stopped:
        print(f"[ui] 已结束旧实例:{', '.join(map(str, stopped))}")
    if not CARGO.is_file():
        fail(
            f"找不到仓库内置 cargo:{CARGO}\n"
            "       本机也没有把 Rust 加进 PATH。先跑 .tools/fetch_*.sh 取工具链,"
            "       或设 AURORA_CARGO 指向本机 cargo。"
        )
    env = dict(os.environ)
    # CARGO_HOME 指向仓库内置的缓存,离线构建才找得到 604 个 crate。
    env["CARGO_HOME"] = str(CARGO_HOME)
    # 内置工具链的 bin 必须在 PATH 里:autocfg/memoffset 这类 build script 会自己去
    # 调 `rustc`,只设 CARGO_HOME 不够(实测报 "program not found")。
    env["PATH"] = str(CARGO_HOME / "bin") + os.pathsep + env.get("PATH", "")
    env["CARGO_TARGET_DIR"] = str(BUILD_ROOT / "target")
    command = [str(CARGO), "build"]
    if release:
        command.append("--release")
    if not online:
        command.append("--offline")
    print(f"[ui] cargo build{" --release" if release else ""}"
          f"{"" if online else " --offline"}  (CARGO_HOME={CARGO_HOME})")
    started = time.time()
    result = subprocess.run(command, cwd=BUILD_ROOT, env=env, text=True, encoding="utf-8", errors="replace",
                            stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    elapsed = time.time() - started
    output = result.stdout or ""
    # 只回显尾部:整段编译日志有几百行,真正有用的是错误和最后一行。
    tail = "\n".join(output.strip().splitlines()[-25:])
    if result.returncode != 0:
        print(tail, file=sys.stderr)
        fail(f"构建失败(exit={result.returncode},{elapsed:.1f}s)")
    print(tail)
    exe = BUILD_ROOT / "target" / ("release" if release else "debug") / EXE_NAME
    if not exe.is_file():
        fail(f"构建成功但找不到产物 {exe}")
    # 产物必须比源码新,否则就是在拿旧二进制骗自己。
    newest = newest_source_mtime()
    if exe.stat().st_mtime + 1.0 < newest:
        fail(
            f"产物比源码旧:{exe.name} "
            f"{time.strftime('%H:%M:%S', time.localtime(exe.stat().st_mtime))}"
            f" < 最新源码 {time.strftime('%H:%M:%S', time.localtime(newest))}"
        )
    print(f"[ ok ] 构建成功 {elapsed:.1f}s -> {exe}")
    return exe


def running_instances() -> list[int]:
    """用 tasklist 找正在跑的 aurora-desktop(不引入 psutil 依赖)。"""
    try:
        result = subprocess.run(
            ["tasklist", "/FI", "IMAGENAME eq aurora-desktop.exe", "/FO", "CSV", "/NH"],
            text=True, encoding="utf-8", errors="replace", stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
        )
    except OSError:
        return []
    pids: list[int] = []
    for line in (result.stdout or "").splitlines():
        fields = [field.strip('"') for field in line.split('","')]
        if len(fields) >= 2 and fields[0].lower().startswith("aurora-desktop"):
            try:
                pids.append(int(fields[1]))
            except ValueError:
                continue
    return pids


def launch(exe: Path, restart: bool) -> None:
    # build() 已经结束过旧实例;这里再兜一次,覆盖"构建失败但旧实例还在"的路径。
    pids = running_instances()
    if pids:
        if not restart:
            print(f"[ui] 已有实例在跑(pid {', '.join(map(str, pids))}),不重复启动;"
                  "要重启加 --restart")
            return
        for pid in pids:
            subprocess.run(["taskkill", "/PID", str(pid), "/F"],
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        time.sleep(0.6)
        print(f"[ui] 已结束旧实例:{', '.join(map(str, pids))}")
    # 用 DETACHED_PROCESS 让 UI 不跟着脚本的控制台一起退出。
    creation = 0x00000008 if os.name == "nt" else 0
    process = subprocess.Popen([str(exe)], cwd=str(exe.parent), creationflags=creation)
    time.sleep(1.5)
    if process.poll() is not None:
        fail(f"启动后立刻退出(exit={process.returncode})")
    print(f"[ ok ] 已启动 pid={process.pid} -> {exe}")


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(
        description="同步 crates/host-ui 到 build/host-ui、离线构建并启动宿主桌面 UI",
        formatter_class=argparse.RawDescriptionHelpFormatter,
        epilog=__doc__,
    )
    parser.add_argument("--release", action="store_true", help="release 构建(默认 debug)")
    parser.add_argument("--no-launch", action="store_true", help="只构建,不启动")
    parser.add_argument("--restart", action="store_true", help="启动前结束正在跑的实例")
    parser.add_argument("--online", action="store_true", help="允许联网(默认 --offline)")
    parser.add_argument("--clean", action="store_true", help="构建前清掉 build/host-ui")
    args = parser.parse_args(argv)

    if args.clean and BUILD_ROOT.exists():
        shutil.rmtree(BUILD_ROOT)
        print(f"[ui] 已清空 {BUILD_ROOT}")

    sync_sources()
    print(f"[ui] 已同步 {CRATE} -> {BUILD_ROOT}")
    exe = build(args.release, args.online)
    if not args.no_launch:
        launch(exe, args.restart)
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))