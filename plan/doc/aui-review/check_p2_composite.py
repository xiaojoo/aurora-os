"""Check eight QMP P6 screenshots of the P2 two-client framebuffer replay."""

import argparse
from pathlib import Path
import re


WIDTH, HEIGHT = 520, 400
BG = bytes.fromhex("172330")
# Bottom to top, independent of kernel window indices, damage and frame receipts.
LEFT = (20, 20, bytes.fromhex("ce343a"))
HELD = (20, 20, bytes.fromhex("eebe42"))
RIGHT = (160, 50, bytes.fromhex("113fd7"))
UPDATED = (160, 50, bytes.fromhex("11954a"))
MOVED = (260, 10, LEFT[2])
LAYERS = {
    "overlap": (LEFT, RIGHT),
    "hold": (HELD, RIGHT),
    "update": (HELD, UPDATED),
    "resume": (LEFT, RIGHT),
    "raise": (RIGHT, LEFT),
    "drag": (RIGHT, MOVED),
    "close-a": (RIGHT,),
    "close-b": (),
}
STAGES = tuple(LAYERS)

# Skip comments only between header fields. Never strip whitespace from RGB.
_SEP = rb"(?:\s|#[^\r\n]*[\r\n])+"
_HEADER = re.compile(_SEP.join((rb"P6", rb"(\d+)", rb"(\d+)", rb"255(?:\r\n|\s)")))


def check_frame(path: Path, stage: str, size: tuple[int, int] | None = None) -> tuple[int, int]:
    """Verify every pixel in the top-left target and return the full screen size."""
    if stage not in LAYERS:
        raise ValueError(f"unknown stage {stage!r}")
    return check_layers(path, LAYERS[stage], size)


def check_layers(path: Path, layers, size: tuple[int, int] | None = None) -> tuple[int, int]:
    """Compare the full target with opaque layers in bottom-to-top order."""
    raw = path.read_bytes()
    header = _HEADER.match(raw)
    if not header:
        raise ValueError(f"{path.name}: expected P6 with maxval 255")
    w, h = map(int, header.groups())
    if w < WIDTH or h < HEIGHT:
        raise ValueError(f"{path.name}: {w}x{h} smaller than {WIDTH}x{HEIGHT}")
    if size is not None and size != (w, h):
        raise ValueError(f"{path.name}: got {w}x{h}, expected {size[0]}x{size[1]}")
    if len(raw) - header.end() != w * h * 3:
        raise ValueError(f"{path.name}: wrong RGB length for {w}x{h}")

    for y in range(HEIGHT):
        row = bytearray(BG * WIDTH)
        for left, top, color in layers:
            if top <= y < top + 320:
                row[left * 3:(left + 240) * 3] = color * 240
                if y == top + 127:
                    row[(left + 101) * 3:(left + 133) * 3] = b"\xff" * (32 * 3)
        offset = header.end() + y * w * 3
        actual = raw[offset:offset + WIDTH * 3]
        if row != actual:
            i = next(i for i in range(0, len(row), 3) if actual[i:i+3] != row[i:i+3])
            raise ValueError(f"{path.name}: ({i // 3},{y}) got #{actual[i:i+3].hex()} "
                             f"expected #{row[i:i+3].hex()}")
    return w, h


def verify(directory: Path) -> str:
    size = None
    lines = []
    for stage in STAGES:
        size = check_frame(directory / f"{stage}.ppm", stage, size)
        lines.append(f"{stage}  {size[0]}x{size[1]}  {WIDTH * HEIGHT} pixels OK")
    return "\n".join(lines)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="directory containing all eight .ppm files")
    try:
        print(verify(parser.parse_args().directory))
    except (ValueError, OSError) as error:
        parser.exit(1, f"{error}\n")
