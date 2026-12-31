"""普通 Live 的编辑器输入。save_qemu.py --editor-ime 采集，本文件从 PPM 和按键回执重放。"""

import argparse
from dataclasses import dataclass
from hashlib import sha256
import json
from pathlib import Path
import re
import time

from files_tab import MODE, read_edge, read_ppm
from save_qemu import editor_state, first_line, pixels


EXPECTED = {"NOTE0001.TXT": b"note", "NOTE0002.TXT": "note是x".encode()}
SET2 = {"ctrl": 0x14, "esc": 0x76, "s": 0x1B, "h": 0x33, "i": 0x43,
        "x": 0x22, "y": 0x35, "z": 0x1A, "spc": 0x29, "ret": 0x5A}


@dataclass(frozen=True)
class Step:
    name: str
    keys: tuple[str, ...]
    body: str = "note"
    spelling: str = ""

    def edges(self):
        for key in self.keys:
            yield key, True
        for key in reversed(self.keys):
            yield key, False


STEPS = (
    Step("base", ()),
    Step("s", ("s",), spelling="s"),
    Step("sh", ("h",), spelling="sh"),
    Step("shi", ("i",), spelling="shi"),
    Step("cancel", ("esc",)),
    Step("retry-s", ("s",), spelling="s"),
    Step("retry-sh", ("h",), spelling="sh"),
    Step("retry-shi", ("i",), spelling="shi"),
    Step("confirm", ("spc",), "note是"),
    Step("undo", ("ctrl", "z")),
    Step("redo", ("ctrl", "y"), "note是"),
    Step("x", ("x",), "note是", "x"),
    Step("accept-x", ("ret",), "note是x"),
    Step("y", ("y",), "note是x", "y"),
    Step("accept-y", ("ret",), "note是xy"),
    Step("undo-y", ("ctrl", "z"), "note是x"),
)


def settings_steps():
    # 1280×800，设置窗口 (140,8)。导航第 4 行与第 1 个下拉框。
    def tab_at(rgb, top):
        return (next(pixels(rgb, 158, 27, 1, 1, "ff5f57"))
                and sum(pixels(rgb, 260, top, 100, 12, "3d5afe")) >= 1100)

    def menu_visible(rgb):
        # 最后一项的右侧留白。指针位于第一项上方或第二项中间。
        return sum(pixels(rgb, 1060, 291, 36, 16, "1b2230")) >= 540

    return (
        ((827, 719), "settings", lambda rgb: tab_at(rgb, 144)),
        ((270, 255), "input", lambda rgb: tab_at(rgb, 249) and not menu_visible(rgb)),
        ((1050, 194), "layouts", lambda rgb: tab_at(rgb, 249) and menu_visible(rgb)),
        ((1050, 269), "pinyin", lambda rgb: tab_at(rgb, 249) and not menu_visible(rgb)),
        ((706, 719), "editor", lambda rgb: editor_state(rgb) == "clean"),
    )


def check_panel(step, rgb, caret, spellings):
    # 插入光标顶端 y=84，正文基线起点 85，加 21px 行高。候选行位于预编辑下 24px。
    top = 106
    selected = sum(pixels(rgb, 410, top + 24, 200, 28, "d6e4ff"))
    if not step.spelling:
        if selected or any(pixels(rgb, 410, top, 200, 24, "f1f4f8")):
            raise ValueError("仍有预编辑或选中候选")
        return None
    if not next(pixels(rgb, caret, top, 1, 1, "f1f4f8")):
        raise ValueError("光标下方缺少预编辑")
    # 比较预编辑文字的轮廓，忽略右侧随候选数变化的空白区。
    ink = bytes(not (bg or white) for bg, white in zip(
        pixels(rgb, caret, top, 48, 24, "f1f4f8"),
        pixels(rgb, caret, top, 48, 24, "ffffff")))
    if sum(ink) < 8 or ink != spellings.get(step.spelling, ink):
        raise ValueError("预编辑文字为空或与上次不一致")
    if step.spelling in ("sh", "shi") and sum(ink) <= sum(spellings[step.spelling[:-1]]):
        raise ValueError("预编辑未追加下一个字母")
    if step.spelling != "shi":
        if selected:
            raise ValueError("无匹配词时出现候选")
        return ink
    if not all(pixels(rgb, caret, top, 140, 1, "f1f4f8")):
        raise ValueError("候选面板宽度不符")
    for i in range(5):
        left = caret + i * 28
        bg = "d6e4ff" if i == 0 else "ffffff"
        if not all(pixels(rgb, left, top + 24, 27, 1, bg)):
            raise ValueError(f"候选 {i + 1} 背景或选择不符")
        if i < 4 and not all(pixels(rgb, left + 27, top + 24, 1, 28, "e4e7ec")):
            raise ValueError(f"候选 {i + 1} 分隔线缺失")
        if sum(pixels(rgb, left + 3, top + 28, 22, 20, bg)) > 420:
            raise ValueError(f"候选 {i + 1} 缺少字形")
    return ink


class Observations:
    """按本轮首行、光标与预编辑轮廓对账。只记录整拍通过的观察值。"""

    def __init__(self, saved):
        self.lines = {"note": (first_line(saved, 80), 410)}
        self.spellings = {}

    def check(self, step, rgb):
        if len(rgb) != 1280 * 800 * 3:
            raise ValueError("RGB 长度异常")
        expected = "clean" if step.body == "note" else "dirty"
        if editor_state(rgb) != expected:
            raise ValueError(f"编辑器焦点或状态不符，预期 {expected}")
        columns = [410 + i for i, dark in enumerate(pixels(rgb, 410, 84, 55, 1, "1e1f22")) if dark]
        if len(columns) != 2 or not all(pixels(rgb, columns[0], 84, 2, 18, "1e1f22")):
            raise ValueError("未找到唯一的正文光标")
        caret = columns[0]
        line = first_line(rgb, 80)
        if step.body in self.lines:
            if (line, caret) != self.lines[step.body]:
                raise ValueError(f"正文或光标不符，预期 {step.body}，光标 x={caret}")
        else:
            prefix, end = self.lines[step.body[:-1]]
            if caret <= end or sum(line) <= sum(prefix):
                raise ValueError(f"未追加 {step.body[-1]}")
            for row in range(18):
                start = row * 80
                stop = start + end - 386
                if line[start:stop] != prefix[start:stop]:
                    raise ValueError("追加时改变了已有正文")
        ink = check_panel(step, rgb, caret, self.spellings)
        self.lines[step.body] = (line, caret)
        if ink is not None:
            self.spellings[step.spelling] = ink


def capture(port, output_dir, gpu, receipts, click):
    folder = output_dir / "editor-ime"
    folder.mkdir()
    for dest, name, observe in settings_steps():
        click(dest, f"ime-{name}", True, observe)
    seen = Observations(read_ppm(output_dir / "editor-saved.ppm"))
    keyboard = None
    records = []
    for step in STEPS:
        edges = []
        for key, down in step.edges():
            offset = receipts.path.stat().st_size
            error = gpu.qmp_input_key(port, [key], down)
            if error:
                raise ValueError(f"{step.name}: {key} down={down}: {error}")
            lines = receipts._events(offset, f"{step.name} {key} down={down}")
            keyboard, raw = read_edge(lines, key, down, receipts.mouse, keyboard, SET2)
            edges.append(raw)
        path = folder / f"{step.name}.ppm"
        limit = min(receipts.deadline, time.monotonic() + 10)
        last_error = None
        while not receipts.stopped() and time.monotonic() < limit:
            rgb = gpu._screenshot(port, path, MODE)
            try:
                seen.check(step, rgb)
                break
            except ValueError as exc:
                last_error = exc
                time.sleep(0.1)
        else:
            raise ValueError(f"{step.name}: 桌面已退出或等待超时，末次异常 {last_error}")
        records.append({"name": step.name, "edges": edges, "rgb": sha256(rgb).hexdigest()})
        print(f"editor-ime: {step.name} body={step.body} preedit={step.spelling}", flush=True)
    report = {"mouse": receipts.mouse, "steps": records}
    (folder / "events.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    return folder


def replay(folder):
    def outer(name):
        rgb = read_ppm(folder.parent / f"editor-{name}.ppm")
        if len(rgb) != 1280 * 800 * 3:
            raise ValueError(f"{name}: RGB 长度异常")
        return rgb

    for _, name, observe in settings_steps():
        if not observe(outer(f"ime-{name}")):
            raise ValueError(f"{name}: 设置页切换或编辑器焦点异常")
    seen = Observations(outer("saved"))
    report = json.loads((folder / "events.json").read_text(encoding="utf-8"))
    mouse = report["mouse"]
    if not isinstance(mouse, str) or not re.fullmatch(r"0x[0-9a-f]+", mouse):
        raise ValueError("缺少 PS/2 鼠标设备")
    keyboard = None
    for step, record in zip(STEPS, report["steps"], strict=True):
        if record["name"] != step.name:
            raise ValueError(f"{step.name}: 拍序错误")
        for (key, down), lines in zip(step.edges(), record["edges"], strict=True):
            keyboard, raw = read_edge(lines, key, down, mouse, keyboard, SET2)
            if raw != lines:
                raise ValueError(f"{step.name}: 按键回执存在多余内容")
        rgb = read_ppm(folder / f"{step.name}.ppm")
        if sha256(rgb).hexdigest() != record["rgb"]:
            raise ValueError(f"{step.name}: RGB 摘要不符")
        try:
            seen.check(step, rgb)
        except ValueError as exc:
            raise ValueError(f"{step.name}: {exc}") from exc
    for name, body in (("reopened1", "note"), ("saved2", "note是x"), ("reopened2", "note是x")):
        frame = outer(name)
        if editor_state(frame) != "notice" or first_line(frame, 80) != seen.lines[body][0]:
            raise ValueError(f"{name}: 保存或重开首行不符")
    return seen


def verify(folder):
    seen = replay(folder)
    by_name = {step.name: step for step in STEPS}
    pairs = [("sh", "shi"), ("shi", "cancel"), ("confirm", "undo"), ("accept-y", "undo-y")]
    for left, right in pairs:
        for target, source in ((left, right), (right, left)):
            rgb = read_ppm(folder / f"{source}.ppm")
            try:
                seen.check(by_name[target], rgb)
            except ValueError as exc:
                print(f"editor-ime: 拒绝 {source} 替换 {target}，{exc}")
            else:
                raise ValueError(f"{target}: 误接受 {source} 的截图")
    print(f"editor-ime: {len(STEPS)} 拍及键盘回执通过，{len(pairs)} 对互换均拒绝")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path, help="run-001-gpu/editor-ime")
    args = parser.parse_args()
    try:
        verify(args.folder)
    except (OSError, ValueError, KeyError, TypeError, AttributeError) as exc:
        parser.exit(1, f"editor-ime: {exc}\n")
