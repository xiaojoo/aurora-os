"""Check the controls example's documented transcript or a captured stdout file."""

import argparse
from decimal import Decimal, ROUND_HALF_UP
from pathlib import Path

GUIDE = Path(__file__).resolve().parents[2] / "aurora-os/docs/ui/application.md"


def documented_rows() -> list[str]:
    document = GUIDE.read_text(encoding="utf-8")
    sample = document.partition("```text\n")[2].partition("\n```")[0]
    return sample.splitlines()


def expected(scale: int) -> str:
    def px(value: int) -> int:
        scaled = Decimal(value) * scale / 100
        return int(scaled.quantize(Decimal(1), rounding=ROUND_HALF_UP))

    width, height = px(200), px(128)
    left = px(9)
    second = left + 2 * px(26)
    # confirm_dialog has a fixed 64×24 button and 8 px insets at every scale.
    x = width // 6 + (2 * width) // 3 - 8 - 64
    y = height // 4 + height // 2 - 8 - 24
    before, attempted = "A中", "B文"
    candidate = before + attempted
    after = candidate if len(candidate.encode("utf-8")) <= 6 else before
    text = "A文12"
    return (
        f"scale={scale} size={width}x{height} row={left},{second} ok={x},{y} "
        f"selected=2 text={text} bytes={len(text.encode('utf-8'))} "
        f"before={before} attempted={attempted} after={after}"
    )


def verify(lines: list[str]) -> None:
    scales = (100, 125, 150)
    if len(lines) != len(scales):
        raise ValueError(f"expected 3 rows, got {len(lines)}")
    for scale, actual in zip(scales, lines, strict=True):
        wanted = expected(scale)
        if actual != wanted:
            raise ValueError(f"scale={scale} expected {wanted!r}, got {actual!r}")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stdout", type=Path, nargs="?", help="UTF-8 output of cargo run")
    args = parser.parse_args()
    if args.stdout:
        source = args.stdout
        lines = source.read_text(encoding="utf-8").splitlines()
    else:
        source = GUIDE
        lines = documented_rows()
    try:
        verify(lines)
    except ValueError as error:
        raise SystemExit(str(error)) from error
    print(f"{source.name} 3/3")


if __name__ == "__main__":
    main()
