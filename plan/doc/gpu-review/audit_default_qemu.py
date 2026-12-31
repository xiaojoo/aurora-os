"""Replay G0 run arguments offline against the pre-GPU Aurora OS revision."""
from __future__ import annotations

import hashlib
from itertools import zip_longest
import os
from pathlib import Path
import subprocess
import sys
import tempfile


ROOT = Path(__file__).resolve().parents[2] / "aurora-os"
sys.path.insert(0, str(ROOT / "tools"))
from test_gpu_qemu import DRIVER, capture_argv


BASE = "ecee4d84d3e2ee825898037ee9712b59fea37b51"
SOURCES = {
    "tools/aurora.py": "4c342dc364050aa94c044bb3a5f5fe49c52b7c60b0b8a935a9028c4b695cd5a6",
    "kernel/Cargo.toml": "482782272bda8aa378c9e707bef7abe5fd77393356528b79b034537607eac4db",
}
CASES = (
    ((), {}),
    (("--accel", "kvm"), {}),
    (("--accel", "tcg"), {}),
    (("--accel", "whpx"), {}),
    (("--features", "framebuffer"), {}),
    (("--features", "wm"), {}),
    (("--features", "framebuffer,ps2-kbd"), {
        "AURORA_QEMU_EXTRA": "-vga std", "AURORA_QEMU_QMP": "4555",
        "AURORA_MEM": "768M", "AURORA_MACHINE": "pc",
    }),
)


def historical_driver(folder: Path) -> Path:
    for name, expected in SOURCES.items():
        source = subprocess.check_output([
            "git", "--no-replace-objects", "-C", str(ROOT), "cat-file", "blob", f"{BASE}:{name}",
        ], env={**os.environ, "GIT_NO_LAZY_FETCH": "1"})
        if hashlib.sha256(source).hexdigest() != expected:
            raise ValueError(f"unexpected historical bytes for {BASE}:{name}")
        path = folder / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(source)
    return folder / "tools/aurora.py"


def compare(before: Path, after: Path, args: tuple[str, ...], env: dict[str, str]) -> bool:
    old = capture_argv(before, args, **env)
    new = capture_argv(after, args, **env)
    print(f"run {args!r} {env!r}  argc={len(old)}/{len(new)}")
    for index, (left, right) in enumerate(zip_longest(old, new)):
        mark = "=" if left == right else "!="
        print(f"  argv[{index:02}] {left!r} {mark} {right!r}")
    return old == new


def main() -> int:
    print(f"historical={BASE}  current=working tree")
    for name in SOURCES:
        source = DRIVER.parents[1] / name
        print(f"  {name} sha256={hashlib.sha256(source.read_bytes()).hexdigest()}")
    with tempfile.TemporaryDirectory() as folder:
        before = historical_driver(Path(folder))
        passed = sum(compare(before, DRIVER, args, env) for args, env in CASES)
    print(f"identical argv: {passed}/{len(CASES)}")
    return 0 if passed == len(CASES) else 1


if __name__ == "__main__":
    sys.exit(main())
