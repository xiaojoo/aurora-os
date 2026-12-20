#!/usr/bin/env python3
"""ADR-762 P0 负样本：tools/syzkaller/syz_check.py 的每条判据都要能咬。

跑法：python tools/test_syzkaller_desc.py
每条用例只动一个变量（号 / 条目 / sha / 标注 / 覆盖），断言对应判据变红。
"""
from __future__ import annotations

import importlib.util
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def _load(name: str, path: Path):
    spec = importlib.util.spec_from_file_location(name, str(path))
    module = importlib.util.module_from_spec(spec)
    assert spec.loader is not None
    spec.loader.exec_module(module)
    return module


gen = _load("gen_syzkaller_numbers", ROOT / "tools" / "gen_syzkaller_numbers.py")
syz = _load("syz_check", ROOT / "tools" / "syzkaller" / "syz_check.py")

KERNEL = """\
pub const SYS_ALPHA: u64 = 1;
pub const SYS_BETA: u64 = 2;
pub const SYS_GAMMA: u64 = 3;
"""

DESC = """\
# synthetic
resource handle[int32]: -1

# SYS_ALPHA — exit(code)。永不返回。
# 第二行说明：注释块可以多行，号标注取块里第一条 `# SYS_`。
exit(code int32)

# SYS_BETA — close
handle_close(handle handle)
"""


def _numbers(kernel: str) -> str:
    return gen.render(kernel.encode("utf-8"))


def test_baseline_ok() -> None:
    bad = syz.check_texts(KERNEL, _numbers(KERNEL), DESC, min_consts=1, min_calls=1)
    assert bad == [], bad


def test_number_drift() -> None:
    numbers = _numbers(KERNEL).replace("SYS_ALPHA 1", "SYS_ALPHA 9")
    bad = syz.check_texts(KERNEL, numbers, DESC, min_consts=1, min_calls=1)
    assert any("SYS_ALPHA" in b and "不一致" in b for b in bad), bad


def test_missing_entry() -> None:
    numbers = "\n".join(line for line in _numbers(KERNEL).splitlines() if not line.startswith("SYS_BETA ")) + "\n"
    bad = syz.check_texts(KERNEL, numbers, DESC, min_consts=1, min_calls=1)
    assert any("号表缺 SYS_BETA" in b for b in bad), bad


def test_extra_entry() -> None:
    numbers = _numbers(KERNEL) + "SYS_GHOST 99\n"
    bad = syz.check_texts(KERNEL, numbers, DESC, min_consts=1, min_calls=1)
    assert any("SYS_GHOST" in b and "没有这个常量" in b for b in bad), bad


def test_sha_stale() -> None:
    numbers = _numbers(KERNEL)
    kernel_changed = KERNEL.replace("SYS_GAMMA: u64 = 3", "SYS_GAMMA: u64 = 4")
    bad = syz.check_texts(kernel_changed, numbers, DESC, min_consts=1, min_calls=1)
    assert any("sha256 过期" in b for b in bad), bad
    assert any("SYS_GAMMA" in b and "不一致" in b for b in bad), bad


def test_crlf_lf_equivalence() -> None:
    """2026-12-20 回归：user.rs 带 text=auto，Windows 检出 CRLF / Linux 检出 LF。
    sha 必须对 LF 归一化字节取——同一份源码两种行尾要算出同一个号表、同一条 sha，
    否则号表在生成平台绿、在另一平台必红（Linux CI 自 ADR-762 起每 push 必红的根因）。"""
    kernel_crlf = KERNEL.replace("\n", "\r\n")
    assert gen.render(kernel_crlf.encode("utf-8")) == gen.render(KERNEL.encode("utf-8"))
    bad = syz.check_texts(kernel_crlf, _numbers(KERNEL), DESC, min_consts=1, min_calls=1)
    assert bad == [], bad


def test_sha_stale_crlf() -> None:
    """负样本：行尾归一化不许把真漂移放过去——CRLF 文本里改一个号仍须红。"""
    numbers = _numbers(KERNEL)
    kernel_changed = KERNEL.replace("SYS_GAMMA: u64 = 3", "SYS_GAMMA: u64 = 4").replace("\n", "\r\n")
    bad = syz.check_texts(kernel_changed, numbers, DESC, min_consts=1, min_calls=1)
    assert any("sha256 过期" in b for b in bad), bad
    assert any("SYS_GAMMA" in b and "不一致" in b for b in bad), bad


def test_unknown_const_in_desc() -> None:
    desc = DESC + "\n# SYS_NOPE — ghost\ndup2(oldfd handle, newfd handle)\n"
    bad = syz.check_texts(KERNEL, _numbers(KERNEL), desc, min_consts=1, min_calls=1)
    assert any("SYS_NOPE" in b and "没有这个常量" in b for b in bad), bad


def test_missing_annotation() -> None:
    desc = DESC + "\ndup2(oldfd handle, newfd handle) handle\n"
    bad = syz.check_texts(KERNEL, _numbers(KERNEL), desc, min_consts=1, min_calls=1)
    assert any("上方缺 `# SYS_xxx` 号标注" in b for b in bad), bad


def test_duplicate_const() -> None:
    desc = DESC + "\n# SYS_ALPHA — again\ndup2(oldfd handle, newfd handle)\n"
    bad = syz.check_texts(KERNEL, _numbers(KERNEL), desc, min_consts=1, min_calls=1)
    assert any("SYS_ALPHA" in b and "已由" in b for b in bad), bad


def test_duplicate_call_name() -> None:
    desc = DESC + "\n# SYS_GAMMA — again\nexit(code int32)\n"
    bad = syz.check_texts(KERNEL, _numbers(KERNEL), desc, min_consts=1, min_calls=1)
    assert any("调用名 exit" in b and "重复" in b for b in bad), bad


def test_spin_guard() -> None:
    bad = syz.check_texts(KERNEL, _numbers(KERNEL), DESC, min_consts=1, min_calls=5)
    assert any("门禁在空转" in b for b in bad), bad
    bad = syz.check_texts(KERNEL, _numbers(KERNEL), DESC, min_consts=10, min_calls=1)
    assert any("门禁在空转" in b for b in bad), bad


def test_render_deterministic() -> None:
    a = gen.render(KERNEL.encode("utf-8"))
    b = gen.render(KERNEL.encode("utf-8"))
    assert a == b
    body = [line for line in a.splitlines() if not line.startswith("#")]
    assert body == ["SYS_ALPHA 1", "SYS_BETA 2", "SYS_GAMMA 3"], body


def main() -> int:
    cases = [(name, fn) for name, fn in sorted(globals().items()) if name.startswith("test_") and callable(fn)]
    failed = 0
    for name, fn in cases:
        try:
            fn()
            print(f"PASS {name}")
        except AssertionError as exc:
            failed += 1
            print(f"FAIL {name}: {exc}")
    print(f"{len(cases) - failed}/{len(cases)} passed")
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())