#!/usr/bin/env python3
"""Compare Aurora performance metrics with a strict 5% regression threshold."""
from __future__ import annotations

import argparse
import json
import sys
from decimal import Decimal, InvalidOperation
from pathlib import Path

FIVE_PERCENT = Decimal("0.05")


class InputError(ValueError):
    pass


def _metrics(path: Path) -> dict[str, dict[str, object]]:
    try:
        raw = json.loads(path.read_text(encoding="utf-8"), parse_float=Decimal, parse_int=Decimal)
    except (OSError, json.JSONDecodeError) as error:
        raise InputError(f"cannot read {path}: {error}") from error
    if not isinstance(raw, dict) or not isinstance(raw.get("metrics"), dict):
        raise InputError("top-level object must contain metrics object")
    return raw["metrics"]


def _value(metric: dict[str, object]) -> tuple[Decimal, str]:
    direction = metric.get("direction")
    if direction not in ("lower", "higher"):
        raise InputError(f"invalid direction {direction!r}")
    value = metric.get("value")
    if not isinstance(value, Decimal):
        raise InputError("metric value must be numeric")
    if not value.is_finite() or value <= 0:
        raise InputError("metric values must be finite and positive")
    return value, direction


def compare(baseline: dict[str, dict[str, object]], current: dict[str, dict[str, object]]) -> tuple[str, list[dict[str, object]]]:
    details: list[dict[str, object]] = []
    regression = False
    for name in sorted(baseline):
        if name not in current:
            raise InputError(f"missing current metric {name}")
        base, direction = _value(baseline[name])
        now, _ = _value(current[name])
        limit = base * (Decimal("1.05") if direction == "lower" else Decimal("0.95"))
        failed = now > limit if direction == "lower" else now < limit
        regression |= failed
        details.append({
            "name": name,
            "direction": direction,
            "baseline": str(base),
            "current": str(now),
            "ratio": str(now / base),
            "verdict": "PERF-REGRESSION" if failed else "PASS",
        })
    if not details:
        raise InputError("metrics object is empty")
    return ("PERF-REGRESSION" if regression else "PASS"), details


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("baseline", type=Path)
    parser.add_argument("current", type=Path)
    args = parser.parse_args(argv)
    try:
        status, details = compare(_metrics(args.baseline), _metrics(args.current))
    except (InputError, InvalidOperation, ZeroDivisionError) as error:
        print(json.dumps({"status": "INVALID", "error": str(error)}, sort_keys=True))
        return 37
    print(json.dumps({"status": status, "metrics": details}, indent=2, sort_keys=True))
    return 35 if status == "PERF-REGRESSION" else 0


if __name__ == "__main__":
    raise SystemExit(main())
