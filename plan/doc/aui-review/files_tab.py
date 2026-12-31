"""普通 Live 的 /w 文件列表。由 save_qemu.py --files-tab 采集，本文件独立复核。"""

import argparse
from dataclasses import dataclass
from hashlib import sha256
import json
from pathlib import Path
import re
import time

from save_qemu import pixels


MODE = (1280, 800)
MENU_AT = (640, 244)  # 拖过的 Files 窗口，第 1 行中心。188×319 的菜单向右下展开。
SET2 = {"tab": 0x0D, "shift": 0x12, "ctrl": 0x14, "esc": 0x76}
TAB = ("tab",)
BACKTAB = ("shift", "tab")
RIGHT_CLICK = ("right-click",)


@dataclass(frozen=True)
class Step:
    name: str
    keys: tuple[str, ...]
    row: int | None
    menu: bool = False

    def edges(self):
        if self.keys != RIGHT_CLICK:
            for key in self.keys:
                yield key, True
            for key in reversed(self.keys):
                yield key, False


# 两次开菜单都在非首行。每个被拦截的按键后立即 Esc，避免正反移动相互抵消。
STEPS = (
    Step("start", (), None),
    Step("first", TAB, 0),
    Step("reverse-wrap", BACKTAB, 5),
    Step("forward-wrap", TAB, 0),
    Step("anchor", TAB, 1),
    Step("ctrl-tab", ("ctrl", "tab"), 1),
    Step("menu-forward", RIGHT_CLICK, 1, True),
    Step("blocked-forward", TAB, 1, True),
    Step("esc-forward", ("esc",), 1),
    Step("resume-forward", TAB, 2),
    Step("return", BACKTAB, 1),
    Step("menu-reverse", RIGHT_CLICK, 1, True),
    Step("blocked-reverse", BACKTAB, 1, True),
    Step("esc-reverse", ("esc",), 1),
    Step("resume-reverse", BACKTAB, 0),
)


def check_frame(step, rgb):
    if len(rgb) != MODE[0] * MODE[1] * 3:
        raise ValueError(f"{step.name}: RGB 长度异常")
    # gpu_desktop 的标准拖动把标题栏从 (150, 70) 上移 48px。
    for x, color in ((168, "ff5f57"), (188, "febc2e"), (208, "28c840")):
        if not next(pixels(rgb, x, 41, 1, 1, color)):
            raise ValueError(f"{step.name}: 文件窗口未聚焦")
    if sum(pixels(rgb, 170, 336, 3, 18, "3d5afe")) < 44:
        raise ValueError(f"{step.name}: /w 未选中")
    counts = [sum(pixels(rgb, 412, 183 + row * 52, 18, 18, "3d5afe"))
              for row in range(6)]
    selected = [row for row, count in enumerate(counts) if count >= 160]
    expected = [] if step.row is None else [step.row]
    if selected != expected:
        raise ValueError(f"{step.name}: 选中 {selected}，预期 {expected}，蓝色像素 {counts}")

    # 在菜单内部取 740 点，避开边框和鼠标。T_BG3 与列表底色 T_CARD 不同。
    x, y = MENU_AT
    samples = sum(rgb[i:i + 3] == b"\x1b\x22\x30"
                  for j in range(y + 12, y + 308, 8)
                  for i in range((j * 1280 + x + 16) * 3, (j * 1280 + x + 176) * 3, 24))
    if (step.menu and samples < 550) or (not step.menu and samples > 64):
        raise ValueError(f"{step.name}: 菜单预期 open={step.menu}，背景采样 {samples}/740")


def read_edge(lines, key, down, mouse, keyboard, codes=SET2):
    """沿用 InputReceipts.escape 的 set-2 字节与翻译后的单次读取判据。"""
    events = (line for line in lines if line.startswith(
        ("input_event_key_", "ps2_put_keycode ", "ps2_read_data ")))
    raw = [next(events, "")]
    pattern = rf"input_event_key_qcode con -?\d+, key qcode {key}, down {int(down)}"
    if not re.fullmatch(pattern, raw[0]):
        raise ValueError(f"{key} down={down}: QMP 按键不符 {raw[0]}")
    for code in ([codes[key]] if down else [0xF0, codes[key]]):
        raw.append(next(events, ""))
        match = re.fullmatch(r"ps2_put_keycode (0x[0-9a-f]+) keycode (0x[0-9a-f]+)", raw[-1])
        if (not match or int(match[2], 16) != code or match[1] == mouse
                or (keyboard is not None and keyboard != match[1])):
            raise ValueError(f"{key} down={down}: PS/2 扫描码或设备不符 {raw[-1]}")
        keyboard = match[1]
    raw.append(next(events, ""))
    if raw[-1] != f"ps2_read_data {keyboard}":
        raise ValueError(f"{key} down={down}: 缺少键盘读取 {raw[-1]}")
    return keyboard, raw


def wait_frame(port, gpu, receipts, path, step, unchanged):
    limit = min(receipts.deadline, time.monotonic() + 10)
    last_error = None
    while not receipts.stopped() and time.monotonic() < limit:
        rgb = gpu._screenshot(port, path, MODE)
        try:
            check_frame(step, rgb)
        except ValueError as exc:
            if unchanged:
                raise
            last_error = exc
            time.sleep(0.1)
            continue
        if unchanged:
            # PS/2 读取早于桌面分派。两次观察都必须保持原选择和菜单状态。
            time.sleep(0.25)
            rgb = gpu._screenshot(port, path, MODE)
            check_frame(step, rgb)
        return rgb
    raise ValueError(f"{step.name}: 桌面已退出或等待超时，末次异常 {last_error}")


def capture(port, output_dir, gpu, receipts, pointer):
    """在已有桌面和文件保存判据内接管输入，返回实际指针位置供重开文件。"""
    folder = output_dir / "files-tab"
    folder.mkdir()
    keyboard = None
    previous = None
    records = []
    for step in STEPS:
        edges = []
        if step.keys == RIGHT_CLICK:
            if pointer != MENU_AT:
                gpu._move(port, pointer, MENU_AT, receipts)
                pointer = MENU_AT
            gpu._buttons(port, "right", True, False, receipts=receipts)
        for key, down in step.edges():
            offset = receipts.path.stat().st_size
            error = gpu.qmp_input_key(port, [key], down)
            if error:
                raise ValueError(f"{step.name}: {key} down={down}: {error}")
            lines = receipts._events(offset, f"{step.name} {key} down={down}")
            keyboard, raw = read_edge(lines, key, down, receipts.mouse, keyboard)
            edges.append(raw)
        state = (step.row, step.menu)
        path = folder / f"{step.name}.ppm"
        rgb = wait_frame(port, gpu, receipts, path, step, state == previous)
        records.append({"name": step.name, "edges": edges, "rgb": sha256(rgb).hexdigest()})
        previous = state
        print(f"files-tab: {step.name} row={step.row} menu={step.menu}", flush=True)
    report = {"mouse": receipts.mouse, "steps": records}
    (folder / "events.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    return pointer


def read_ppm(path):
    # 复核只需标准库。按头部解析，不得剥掉首像素恰好为换行或空格的字节。
    data = path.read_bytes()
    header = re.match(rb"P6\s+(?:#[^\n]*\n\s*)*1280\s+800\s+255\r?\n", data)
    if not header:
        raise ValueError(f"{path.name}: 需要 1280×800 P6 255")
    return data[header.end():]


def replay(folder):
    report = json.loads((folder / "events.json").read_text(encoding="utf-8"))
    mouse = report["mouse"]
    if not isinstance(mouse, str) or not re.fullmatch(r"0x[0-9a-f]+", mouse):
        raise ValueError("缺少 PS/2 鼠标设备")
    keyboard = None
    for step, record in zip(STEPS, report["steps"], strict=True):
        if record["name"] != step.name:
            raise ValueError(f"{step.name}: 拍序错误")
        for (key, down), lines in zip(step.edges(), record["edges"], strict=True):
            keyboard, raw = read_edge(lines, key, down, mouse, keyboard)
            if raw != lines:
                raise ValueError(f"{step.name}: 按键回执存在多余内容")
        rgb = read_ppm(folder / f"{step.name}.ppm")
        check_frame(step, rgb)
        if sha256(rgb).hexdigest() != record["rgb"]:
            raise ValueError(f"{step.name}: 截图与取证时 RGB 摘要不符")


def verify(folder):
    replay(folder)
    # 先验完整正样本，再互换本次采集的图。单独考验画面判据，不靠文件名或摘要。
    by_name = {step.name: step for step in STEPS}
    pairs = [("first", "reverse-wrap"), ("blocked-forward", "esc-forward"),
             ("esc-reverse", "resume-reverse")]
    for left, right in pairs:
        for target, source in ((left, right), (right, left)):
            rgb = read_ppm(folder / f"{source}.ppm")
            try:
                check_frame(by_name[target], rgb)
            except ValueError as exc:
                print(f"files-tab: 拒绝 {source} 替换 {target}，{exc}")
            else:
                raise ValueError(f"{target}: 误接受 {source} 的截图")
    print(f"files-tab: {len(STEPS)} 帧及键盘回执复核通过，{len(pairs)} 对互换均拒绝")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path, help="run-001-gpu/files-tab")
    args = parser.parse_args()
    try:
        verify(args.folder)
    except (OSError, ValueError, KeyError, TypeError, AttributeError) as exc:
        parser.exit(1, f"files-tab: {exc}\n")
