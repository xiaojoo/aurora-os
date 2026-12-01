#!/usr/bin/env python3
from __future__ import annotations

import importlib.util
import json
import tempfile
import unittest
from decimal import Decimal
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location("perf_compare", ROOT / "tools" / "perf_compare.py")
assert SPEC is not None and SPEC.loader is not None
perf_compare = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(perf_compare)


def metric(value: str | int, direction: str = "lower") -> dict[str, object]:
    return {"value": Decimal(value), "direction": direction}


class PerfCompareTests(unittest.TestCase):
    def test_lower_exact_five_percent_passes_and_six_fails(self) -> None:
        baseline = {"boot_ms": metric(100)}
        self.assertEqual(perf_compare.compare(baseline, {"boot_ms": metric(105)})[0], "PASS")
        self.assertEqual(perf_compare.compare(baseline, {"boot_ms": metric(106)})[0], "PERF-REGRESSION")

    def test_higher_exact_five_percent_drop_passes_and_six_fails(self) -> None:
        baseline = {"throughput": metric(100, "higher")}
        self.assertEqual(perf_compare.compare(baseline, {"throughput": metric(95, "higher")})[0], "PASS")
        self.assertEqual(perf_compare.compare(baseline, {"throughput": metric(94, "higher")})[0], "PERF-REGRESSION")

    def test_improvements_pass(self) -> None:
        self.assertEqual(perf_compare.compare({"boot_ms": metric(100)}, {"boot_ms": metric(80)})[0], "PASS")
        self.assertEqual(perf_compare.compare({"throughput": metric(100, "higher")}, {"throughput": metric(120, "higher")})[0], "PASS")

    def test_missing_metric_fails_closed(self) -> None:
        with self.assertRaises(perf_compare.InputError):
            perf_compare.compare({"boot_ms": metric(100)}, {})

    def test_non_finite_and_zero_values_fail_closed(self) -> None:
        for value in (Decimal("NaN"), Decimal("Infinity"), Decimal(0), Decimal(-1)):
            with self.subTest(value=value), self.assertRaises(perf_compare.InputError):
                perf_compare.compare({"boot_ms": metric(100)}, {"boot_ms": {"value": value, "direction": "lower"}})
        with self.assertRaises(perf_compare.InputError):
            perf_compare.compare({"boot_ms": metric(0)}, {"boot_ms": metric(1)})

    def test_unknown_direction_fails_closed(self) -> None:
        with self.assertRaises(perf_compare.InputError):
            perf_compare.compare({"boot_ms": metric(100, "sideways")}, {"boot_ms": metric(100, "sideways")})

    def test_cli_regression_exit_35(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory) / "base.json"
            current = Path(directory) / "current.json"
            base.write_text(json.dumps({"metrics": {"boot_ms": {"value": 100, "direction": "lower"}}}), encoding="utf-8")
            current.write_text(json.dumps({"metrics": {"boot_ms": {"value": 106, "direction": "lower"}}}), encoding="utf-8")
            self.assertEqual(perf_compare.main([str(base), str(current)]), 35)

    def test_cli_invalid_exit_37(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory) / "base.json"
            current = Path(directory) / "current.json"
            base.write_text(json.dumps({"metrics": {"boot_ms": {"value": 0, "direction": "lower"}}}), encoding="utf-8")
            current.write_text(json.dumps({"metrics": {"boot_ms": {"value": 1, "direction": "lower"}}}), encoding="utf-8")
            self.assertEqual(perf_compare.main([str(base), str(current)]), 37)


if __name__ == "__main__":
    unittest.main()
