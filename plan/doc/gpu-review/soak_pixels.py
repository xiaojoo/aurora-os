"""Recheck the six hover snapshots and post-run desktop interaction from QMP."""
from __future__ import annotations

import json
from pathlib import Path

from audit_desktop import PCI, VGA, PciDisplay, check_frames, require, validate_gpu

_HEADER = b"P6\n1280 800\n255\n"
_CARD = bytes.fromhex("171d29")
_HOVER = bytes.fromhex("272d38")
_ACCENT = bytes.fromhex("3d5afe")


def _crop(data, pitch, x, y, width, height):
    return b"".join(data[3 * i:3 * (i + width)]
                    for i in range(pitch * y + x, pitch * (y + height) + x, pitch))


def _window(path):
    raw = path.read_bytes()
    require(raw.startswith(_HEADER) and len(raw) == len(_HEADER) + 1280 * 800 * 3,
            f"{path.name}: wrong PPM header or length")
    # Default Files bounds. Keep the ticking taskbar outside the comparison.
    return _crop(memoryview(raw)[len(_HEADER):], 1280, 150, 70, 1000, 560)


def _check_row(window, *, documents, highlighted):
    row = _crop(window, 1000, 16, 81 if documents else 116, 208, 34)
    # Three pixels of vertical padding on each side of the 28px background.
    bg = [_HOVER if highlighted and 3 <= y < 31 else _CARD for y in range(34)]
    require(_crop(row, 208, 128, 0, 75, 34) == b"".join(c * 75 for c in bg),
            "wrong Files sidebar highlight")
    bar = _ACCENT * 18 if documents else (_HOVER if highlighted else _CARD) * 18
    require(_crop(row, 208, 5, 8, 1, 18) == bar, "wrong selected directory")
    for left, width in ((14, 20), (42, 86)):
        ink = _crop(row, 208, left, 0, width, 34)
        blank = b"".join(c * width for c in bg)
        require(sum(ink[i:i + 3] != blank[i:i + 3] for i in range(0, len(ink), 3)) >= 64,
                "missing Files sidebar icon or label")


def _check_hover(folder, reference, marks):
    names = {f"{n}-{where}.ppm" for n in marks for where in ("documents", "downloads")}
    require({p.name for p in folder.glob("*.ppm")} == names, "wrong set of hover snapshots")
    # Documents is selected throughout. Its highlight remains when the pointer
    # moves away. Downloads alone must light up and return to the neutral state.
    _check_row(reference, documents=True, highlighted=True)
    _check_row(reference, documents=False, highlighted=False)
    active = _window(folder / f"{marks[0]}-downloads.ppm")
    _check_row(active, documents=False, highlighted=True)
    rect = _crop(active, 1000, 16, 116, 208, 34)
    neutral = _crop(reference, 1000, 16, 116, 208, 34)
    changed = sum(rect[i:i + 3] != neutral[i:i + 3] for i in range(0, len(rect), 3))
    restored = bytearray(active)
    stride = 208 * 3
    for y in range(34):
        i = 3 * (1000 * (116 + y) + 16)
        restored[i:i + stride] = neutral[y * stride:(y + 1) * stride]
    require(restored == reference, "Files changed outside Downloads")
    for n in marks:
        require(_window(folder / f"{n}-documents.ppm") == reference, f"{n}: Files did not restore")
        if n != marks[0]:
            require(_window(folder / f"{n}-downloads.ppm") == active, f"{n}: inconsistent Downloads")
    return changed


def check_desktop(run: Path, board: str) -> tuple[dict, int]:
    """Verify the card, display head and eight ordinary desktop screenshots."""
    capture = Path(run) / "run-001-gpu"
    try:
        report = json.loads((capture / "manifest.json").read_text(encoding="utf-8"))
        require(board in (VGA, PCI) and (report["gpu"], report["device"], report["head"],
                report["mode"], report["trace"]) == (board, "aurora-gpu", 0, [1280, 800],
                                                       "run-001-trace.log"), "wrong capture identity")
        pci = report["pci"]
        devices = [PciDisplay(**{**dev, "bars": {int(k): v for k, v in dev["bars"].items()}})
                   for dev in pci["devices"]]
        require(pci["errors"] == [] and not validate_gpu(devices, board)
                and [(d.bus, d.slot, d.function) for d in devices] == [(0, 2, 0)], "wrong PCI evidence")
        require(report["errors"] == [] and isinstance(report["input"], list) and report["input"],
                "missing or failed desktop interaction")
        return report, check_frames(capture, report, board, negative=False)
    except (OSError, AttributeError, KeyError, IndexError, TypeError) as exc:
        raise ValueError(f"incomplete desktop evidence: {exc}") from exc


def check_pixels(run: Path, board: str, *, smoke=False, marks=None) -> dict:
    """Compare both hover states across three checkpoints, then replay eight shots."""
    _, frames = check_desktop(run, board)
    capture = Path(run) / "run-001-gpu"
    try:
        if marks is None:
            marks = (5, 40, 70) if smoke else (100, 5200, 10200)
        changed = _check_hover(Path(run) / "soak", _window(capture / "desktop.ppm"), marks)
        return dict(hover_frames=2 * len(marks), desktop_frames=frames, row_pixels=208 * 34,
                    changed_pixels=changed)
    except (OSError, AttributeError, KeyError, IndexError, TypeError) as exc:
        raise ValueError(f"incomplete desktop evidence: {exc}") from exc
