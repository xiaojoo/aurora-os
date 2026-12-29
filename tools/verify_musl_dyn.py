#!/usr/bin/env python3
"""ADR-893 S2.5c：真实 musl 动态 hello 端到端验证。
判据：串口 DYN-MUSL-HELLO-OK（musl printf）+ MUSL-DYN-OK（探针）+ PID1 退出 0；
ktest 失败集 ⊆ ADR-885 R1 白名单。先跑 build_dyn.sh 备产物。
"""
import os
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools"))
from verify_aurora_root import R1_KNOWN_FAT_ROOT_FAILS, parse_failed_tests  # noqa: E402


def main() -> int:
    env = {**os.environ, "PYTHONIOENCODING": "utf-8", "PYTHONUTF8": "1"}
    # 本仓工作树可能以 CRLF 落盘；bash 对 CRLF 的 `set -euo pipefail` 会直接报
    # invalid option。按 LF 复制一份到 build/s5-dyn/ 再执行（$0 相对根仍是 ../..）。
    script = (ROOT / "tools" / "s5" / "build_dyn.sh").read_text(encoding="utf-8").replace("\r\n", "\n")
    lf_script = ROOT / "build" / "s5-dyn" / "_build_dyn_lf.sh"
    lf_script.parent.mkdir(parents=True, exist_ok=True)
    lf_script.write_text(script, encoding="utf-8", newline="\n")
    built = subprocess.run(["bash", str(lf_script)], cwd=str(ROOT), env=env,
                           capture_output=True, text=True, encoding="utf-8", errors="replace")
    if built.returncode != 0 or "hello_dyn linked" not in built.stdout:
        print("build_dyn 失败 rc=", built.returncode)
        print((built.stdout + built.stderr)[-1500:])
        return 1
    env["AURORA_EXTRA_CMDLINE"] = "rootfstype=aurorafs init=/sbin/muslprobe.elf"
    feats = "dynlink,mmap-file,aurorafs-rw,quiet-ahci"
    img = subprocess.run(
        [sys.executable, str(ROOT / "tools" / "aurora.py"), "image",
         "--features", feats, "--accel", "kvm"],
        cwd=str(ROOT), env=env, capture_output=True, text=True, encoding="utf-8", errors="replace",
    )
    if img.returncode != 0 or "镜像 OK" not in img.stdout:
        print("aurora.py image 失败 rc=", img.returncode)
        print((img.stdout + img.stderr)[-1500:])
        return 1
    run = subprocess.run(
        [sys.executable, str(ROOT / "tools" / "aurora.py"), "run",
         "--features", feats, "--accel", "kvm", "--timeout", "240"],
        cwd=str(ROOT), env=env, capture_output=True, text=True, encoding="utf-8", errors="replace",
    )
    log = (ROOT / "build" / "serial.log").read_text(encoding="utf-8", errors="replace")
    ok = True
    for w in ("DYN-MUSL-HELLO-OK", "muslprobe: MUSL-DYN-OK", "退出码=Some(0) ok=true"):
        if w not in log:
            print("缺见证:", w)
            ok = False
    extra = sorted(parse_failed_tests(log) - R1_KNOWN_FAT_ROOT_FAILS)
    if extra:
        print("白名单外失败:", extra)
        ok = False
    print("verify_musl_dyn:", "PASS" if ok else "FAIL")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())