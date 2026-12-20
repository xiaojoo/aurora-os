#!/usr/bin/env python3
"""裁决 C（变体用时偏离中位数）不参与判据与偏离判定的自测。

2026-12-20 定因：`block-notify,fault-notify-panic-fatal` 等注入档中途被自己的故障杀掉
（本链判定 EXCEPTION），墙钟 = 触发用例在 `.ktests` 链接顺序里排第几，不是性能信号
（5.16s/47 条 → 18.11s/166 条 → 17.53s/151 条，每条耗时都是 ~0.11s）。
本测试证明两件事：
  1. 本链判定全是 EXCEPTION 的变体被跳过，不参与偏离判定；
  2. **负样本**：把同一个变体的判定换回 PASS，它照样被判红；且真正跑完整表的慢 PASS 档
     与跳过项同链时也照样判红——排除口径没有把判据本身弄哑。
"""
from __future__ import annotations

import importlib.util
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location("aurora_tool", ROOT / "tools" / "aurora.py")
assert SPEC is not None and SPEC.loader is not None
aurora = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(aurora)

PANIC = "block-notify,fault-notify-panic-fatal"


def samples(verdict: str, secs: list[float]) -> list[tuple[str, float]]:
    return [(verdict, s) for s in secs]


class PerfSkipReasonTests(unittest.TestCase):
    def test_hang_variants_always_skipped(self) -> None:
        for v in ("fault-if-carriage", "irq-sticky-pxis"):
            with self.subTest(variant=v):
                why = aurora.perf_skip_reason(v, {v: samples("PASS", [60.0])})
                self.assertIsNotNone(why)
                self.assertIn("期望 HANG", why)

    def test_exception_only_variant_skipped(self) -> None:
        why = aurora.perf_skip_reason(PANIC, {PANIC: samples("EXCEPTION", [5.16, 18.11, 17.53])})
        self.assertIsNotNone(why)
        self.assertIn("注入档中途 fatal", why)

    def test_single_exception_sample_skipped(self) -> None:
        self.assertIsNotNone(aurora.perf_skip_reason(PANIC, {PANIC: samples("EXCEPTION", [17.5])}))

    def test_mixed_verdicts_not_skipped(self) -> None:
        # 平时跑完整张表、偶发 EXCEPTION：那由正确性行（期望 PASS）管，不在用时行放过。
        for mixed in (
            samples("PASS", [9.0, 9.1]) + samples("EXCEPTION", [2.0]),
            samples("FAIL", [9.0]) + samples("EXCEPTION", [9.1]),
        ):
            with self.subTest(mixed=mixed):
                self.assertIsNone(aurora.perf_skip_reason("block-notify", {"block-notify": mixed}))

    def test_non_exception_verdicts_not_skipped(self) -> None:
        for vd in ("PASS", "FAIL", "BOOT-INVALID", "HANG", "QEMU-EXIT-0"):
            with self.subTest(verdict=vd):
                self.assertIsNone(aurora.perf_skip_reason("some-variant", {"some-variant": samples(vd, [9.0])}))

    def test_missing_from_chain_samples_not_skipped(self) -> None:
        # 本链样本缺失是数据不一致：保守地让它参与判定，而不是默认放过。
        self.assertIsNone(aurora.perf_skip_reason(PANIC, {}))


class PerfFindDeviationsTests(unittest.TestCase):
    @staticmethod
    def _normal_chain(n: int = 4) -> tuple[dict[str, list[float]], dict[str, list[float]], dict[str, list[tuple[str, float]]]]:
        times: dict[str, list[float]] = {}
        all_times: dict[str, list[float]] = {}
        verdicts: dict[str, list[tuple[str, float]]] = {}
        for i in range(n):
            v = f"normal-{i}"
            times[v] = [10.0]
            all_times[v] = [10.0, 10.0, 10.0]
            verdicts[v] = samples("PASS", [10.0])
        return times, all_times, verdicts

    def test_exception_variant_skipped_and_slow_pass_variant_still_flagged(self) -> None:
        times, all_times, verdicts = self._normal_chain()
        # 注入档：基线 5.16s，本轮 18.11s（3.51x）——若参与判定必被判红（见下条负样本）。
        times[PANIC] = [18.11]
        all_times[PANIC] = [5.16, 5.16, 5.16, 5.16]
        verdicts[PANIC] = samples("EXCEPTION", [5.16, 5.16, 5.16, 18.11])
        # 真正跑完整张表的 PASS 档慢了 4 倍：必须照样判红。
        times["block-notify"] = [40.0]
        all_times["block-notify"] = [10.0, 10.0, 10.0, 10.0]
        verdicts["block-notify"] = samples("PASS", [40.0])

        rows, lines, cal, slow = aurora.perf_find_deviations(times, all_times, verdicts)

        self.assertEqual([r[0] for r in rows].count(PANIC), 0)
        self.assertTrue(any("注入档中途 fatal" in ln and ln.startswith(PANIC) for ln in lines), lines)
        self.assertEqual(len(slow), 1, slow)
        self.assertTrue(slow[0].startswith("block-notify: 4.00x"), slow)
        self.assertAlmostEqual(cal, 1.0)

    def test_negative_sample_same_variant_flagged_without_exclusion(self) -> None:
        # 负样本（变异证红）：把 PANIC 的本链判定从 EXCEPTION 换成 PASS，它立刻被判红
        # ⇒ 上面那条「没进 slow」确实是排除判据的功劳，不是这个合成例根本判不出来。
        times, all_times, verdicts = self._normal_chain()
        times[PANIC] = [18.11]
        all_times[PANIC] = [5.16, 5.16, 5.16, 5.16]
        verdicts[PANIC] = samples("PASS", [18.11])

        _, _, _, slow = aurora.perf_find_deviations(times, all_times, verdicts)

        self.assertEqual(len(slow), 1, slow)
        self.assertTrue(slow[0].startswith(f"{PANIC}: 3.51x"), slow)

    def test_threshold_boundaries(self) -> None:
        times, all_times, verdicts = self._normal_chain()
        times["just-under"] = [29.99]   # 2.999x：绝对门槛不到
        all_times["just-under"] = [10.0, 10.0, 10.0]
        verdicts["just-under"] = samples("PASS", [29.99])
        _, _, _, slow = aurora.perf_find_deviations(times, all_times, verdicts)
        self.assertEqual(slow, [])

        times["just-over"] = [30.01]    # 3.001x：过绝对门槛，且 3.0x > 2.0 × 校准 ~1.0
        all_times["just-over"] = [10.0, 10.0, 10.0]
        verdicts["just-over"] = samples("PASS", [30.01])
        _, _, _, slow = aurora.perf_find_deviations(times, all_times, verdicts)
        self.assertEqual(len(slow), 1, slow)
        self.assertTrue(slow[0].startswith("just-over: 3.00x"), slow)

    def test_relative_threshold_suppresses_whole_host_slowdown(self) -> None:
        # 整机都慢 1.8x、只有一个是 3.1x（相对同伴 1.72x < 2.0x）：不判红。
        times: dict[str, list[float]] = {}
        all_times: dict[str, list[float]] = {}
        verdicts: dict[str, list[tuple[str, float]]] = {}
        for i in range(4):
            v = f"host-slow-{i}"
            times[v] = [18.0]
            all_times[v] = [10.0, 10.0, 10.0]
            verdicts[v] = samples("PASS", [18.0])
        times["meh"] = [31.0]
        all_times["meh"] = [10.0, 10.0, 10.0]
        verdicts["meh"] = samples("PASS", [31.0])

        _, _, cal, slow = aurora.perf_find_deviations(times, all_times, verdicts)

        self.assertAlmostEqual(cal, 1.8, places=6)
        self.assertEqual(slow, [])

    def test_insufficient_baseline_reported_not_judged(self) -> None:
        times, all_times, verdicts = self._normal_chain()
        times["new-variant"] = [50.0]
        all_times["new-variant"] = [10.0, 10.0]
        verdicts["new-variant"] = samples("PASS", [50.0])

        rows, lines, _, slow = aurora.perf_find_deviations(times, all_times, verdicts)

        self.assertEqual([r[0] for r in rows].count("new-variant"), 0)
        self.assertEqual(slow, [])
        self.assertTrue(any(ln.startswith("new-variant: 历史样本不足 3") for ln in lines), lines)


if __name__ == "__main__":
    unittest.main()