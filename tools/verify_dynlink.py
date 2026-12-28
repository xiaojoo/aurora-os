#!/usr/bin/env python3
"""ADR-893（S2.5a）端到端验证：盘根 dynprobe 装载 ET_DYN+PT_INTERP，auxv 由 stub 校验。

判据：串口见证 `dynprobe: DYNLINK-E2E-OK` + `P2_PID1_OK`（PID1 退出 0）；
ktest 失败集 ⊆ ADR-885 R1 白名单（rootfstype=aurorafs 下假定 FAT 根的 8 条既定预期）。
用法：python3 tools/verify_dynlink.py
"""
import os
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools"))
from verify_aurora_root import R1_KNOWN_FAT_ROOT_FAILS, parse_failed_tests  # noqa: E402


def main() -> int:
    env = {
        **os.environ,
        "AURORA_EXTRA_CMDLINE": "rootfstype=aurorafs init=/sbin/dynprobe.elf",
        "PYTHONIOENCODING": "utf-8",
        "PYTHONUTF8": "1",
    }
    subprocess.run(
        [sys.executable, str(ROOT / "tools" / "aurora.py"), "run",
         "--features", "dynlink,aurorafs-rw", "--accel", "kvm", "--timeout", "240"],
        cwd=str(ROOT), env=env, capture_output=True, text=True, encoding="utf-8", errors="replace",
    )
    log = (ROOT / "build" / "serial.log").read_text(encoding="utf-8", errors="replace")
    ok = True
    for w in ("dynprobe: DYNLINK-E2E-OK", "dynprobe: DYNLINK-NA-OK", "退出码=Some(0) ok=true"):
        if w not in log:
            print("缺见证:", w)
            ok = False
    extra = sorted(parse_failed_tests(log) - R1_KNOWN_FAT_ROOT_FAILS)
    if extra:
        print("白名单外失败:", extra)
        ok = False
    print("verify_dynlink:", "PASS" if ok else "FAIL")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())