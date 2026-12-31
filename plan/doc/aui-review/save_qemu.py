"""在隔离的 Aurora OS 副本内用 QMP 驱动桌面保存，退出后独立读回 FAT32。"""

from pathlib import Path
import argparse
import json
import os
import sys
import time


EXPECTED = {"NOTE0001.TXT": b"note", "NOTE0002.TXT": b"notex"}


def last_pointer(events, *, hardware=False):
    """沿用桌面检查中最后一份移动回执。边角越界时 delta 大于实际移动量。"""
    for i in range(len(events) - 1, -1, -1):
        event = events[i]
        if "target" not in event:
            continue
        x, y = event["target"]
        reads = event.get("reads")
        # IRQ12 为热点预留 10×16。硬件光标须有独立的队列回执。
        if (not (0 <= x <= 1270 and 0 <= y <= 784) or reads not in (3, 4)
                or (hardware or "position" in event) and event.get("position") != [x, y]):
            raise ValueError("桌面末次指针回执不一致")
        # 末次移动之后可能还有点击。接手时不能带着按下状态或漏算位移。
        for edge in events[i + 1:]:
            if (edge.get("reads") != reads or edge.get("delta", [0, 0]) != [0, 0]
                    or "buttons" not in edge):
                raise ValueError("桌面末次移动后的鼠标回执不完整")
        if events[-1].get("buttons") != 0:
            raise ValueError("接续前鼠标按键未释放")
        return (x, y), reads
    raise ValueError("桌面缺少指针移动回执")


def check_monitor_hand(rgb, pointer, *, corner_visible):
    """用 HAND_MASK 的不透明像素核对软件光标，防止点击命中掩盖落点偏移。"""
    if corner_visible:
        raise ValueError("任务监视器打开后右下角仍有箭头")
    x, y = pointer
    for color, offsets in [
        ("ffffff", [(-1, 0), (0, 0), (2, 5), (5, 5), (8, 6), (-5, 12), (5, 12)]),
        ("070a11", [(1, 2), (1, 3), (-2, 10)]),
    ]:
        if not all(next(pixels(rgb, x + dx, y + dy, 1, 1, color)) for dx, dy in offsets):
            raise ValueError(f"任务监视器图标上的手形光标与 {pointer} 不一致")


def check_result(verdict, rc, copies, expected=EXPECTED):
    errors = []
    if verdict != "DESKTOP-OK" or rc != 0:
        errors.append(f"桌面验证失败 {verdict} rc={rc}")
    if copies != expected:
        errors.append("关机后独立回读的文件名或字节不一致")
    return errors


def pixels(rgb, x, y, w, h, color):
    pixel = bytes.fromhex(color)
    return (rgb[i:i + 3] == pixel for row in range(y, y + h)
            for i in range((row * 1280 + x) * 3, (row * 1280 + x + w) * 3, 3))


def first_line(rgb, width=48):
    """比较首行短文本的前景像素。避开行首两列，重开后的插入光标会回到行首。"""
    ink = bytes(pixels(rgb, 386, 84, width, 18, "1f2328"))
    if sum(ink) < 20:
        raise ValueError("未识别到编辑器首行正文")
    return ink


def editor_state(rgb):
    """1280×800 默认主题。标题灯、项目栏图标和状态文字须在同一帧。"""
    def count(*args):
        return sum(pixels(rgb, *args))

    # Editor 在 (70, 8)，使用紧凑标题栏。失焦时三个灯变灰。
    for x, color in [(88, "ff5f57"), (108, "febc2e"), (128, "28c840")]:
        if not count(x, 23, 1, 1, color):
            return None
    if count(73, 50, 30, 50, "295fce") < 50:
        return None
    if count(78, 650, 80, 24, "295fce") >= 60:
        return "dirty"
    if count(78, 650, 80, 24, "525b68") >= 70:
        return "notice" if count(160, 650, 110, 24, "525b68") >= 70 else "clean"
    return None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", required=True, type=Path, help="一次性 Aurora OS 构建副本")
    parser.add_argument("--gpu", choices=["std-vga", "virtio-vga", "virtio-gpu-pci"],
                        default="std-vga")
    parser.add_argument("--cursor-oom", action="store_true",
                        help="限制 virtio-vga 显存，在硬件光标分配失败后验证软件光标")
    probe = parser.add_mutually_exclusive_group()
    probe.add_argument("--files-tab", action="store_true",
                       help="在 /w 中分拍检查文件列表 Tab、Shift+Tab 和右键菜单焦点恢复")
    probe.add_argument("--editor-ime", action="store_true",
                       help="从设置页切换中文拼音，分拍检查编辑器预编辑、确认、取消与历史")
    args = parser.parse_args()
    if args.cursor_oom and args.gpu != "virtio-vga":
        parser.error("--cursor-oom 需要 --gpu virtio-vga")
    root = args.repo.resolve()
    if root == (Path(__file__).resolve().parents[2] / "aurora-os").resolve():
        parser.error("请使用独立副本。aurora.py 会重建夹具和测试盘")
    expected_copies = EXPECTED
    if args.files_tab or args.editor_ime:
        option = "--files-tab" if args.files_tab else "--editor-ime"
        if args.gpu != "virtio-vga" or args.cursor_oom:
            parser.error(f"{option} 需要普通 Live --gpu virtio-vga")
        if not args.repo.is_absolute() or root != Path.cwd().resolve():
            parser.error("请从隔离副本根目录运行，--repo 使用该目录的绝对路径")
        build = Path(os.environ.get("AURORA_BUILD", ""))
        if not build.is_absolute() or build.exists():
            parser.error(f"{option} 需要新的绝对路径 AURORA_BUILD")
        if args.files_tab:
            import files_tab
        else:
            import editor_ime
            expected_copies = editor_ime.EXPECTED

    sys.path.insert(0, str(root / "tools"))
    import aurora
    import gpu_desktop as gpu

    disk = aurora.FAT_IMG["fat32-rw"]
    original = gpu.capture_desktop
    probe_dir = None

    def read_copies():
        volume = aurora.fat32_host_volume(disk.read_bytes(), tuple(expected_copies))
        copies = {}
        for name, size, _, _ in volume["dirlist"]:
            if not (name.startswith("NOTE") and name.endswith(".TXT")):
                continue
            item = volume["files"].get(name)
            if name in copies or not item or size != len(item["blob"]):
                raise ValueError(f"{name} 重复、无效或未被完整读回")
            copies[name] = item["blob"]
        return copies

    def capture(port, serial_path, output_dir, backend, timeout, stopped, *, trace_path,
                cursor_oom=False):
        nonlocal probe_dir
        deadline = time.monotonic() + timeout
        errors = original(port, serial_path, output_dir, backend, timeout, stopped,
                          trace_path=trace_path, cursor_oom=cursor_oom)
        if errors:
            return errors

        def key(*keys):
            for pressed in (True, False):
                err = aurora.qmp_input_key(port, list(keys if pressed else reversed(keys)), pressed)
                if err:
                    raise ValueError(err)

        def wait_frame(stage, expected, observe=editor_state):
            path = output_dir / f"editor-{stage}.ppm"
            limit = min(deadline, time.monotonic() + 15)
            state = None
            while not stopped() and time.monotonic() < limit:
                path.unlink(missing_ok=True)
                error = aurora.qmp_screendump(port, path, device=gpu.GPU_QDEV_ID, head=0)
                if error:
                    raise ValueError(error)
                frame = aurora.ppm_read(path)
                if isinstance(frame, str):
                    raise ValueError(frame)
                width, height, rgb = frame
                if (width, height) != (1280, 800):
                    raise ValueError(f"{stage} 分辨率异常 {width}×{height}")
                state = observe(rgb)
                if state == expected:
                    return rgb
                time.sleep(0.1)
            raise ValueError(f"{stage} 等待 {expected} 超时，最后状态 {state}")

        def click(dest, stage, expected, observe=editor_state):
            nonlocal pointer
            if pointer != dest:
                gpu._move(port, pointer, dest, receipts)
                pointer = dest
            gpu._buttons(port, "left", True, receipts=receipts)
            try:
                return wait_frame(stage, expected, observe)
            finally:
                gpu._buttons(port, "left", False, receipts=receipts)

        try:
            if read_copies():
                raise ValueError("初始卷已有 NOTE 文件")
            manifest = json.loads((output_dir / "manifest.json").read_text(encoding="utf-8"))
            if manifest["mode"] != [1280, 800]:
                raise ValueError("编辑器探针需要 1280×800 的桌面")
            w, h = manifest["mode"]
            if (manifest.get("fault") == "cursor-oom") != args.cursor_oom:
                raise ValueError("桌面回退模式与本轮请求不一致")
            hardware = backend != "std-vga" and not cursor_oom
            pointer, packet_size = last_pointer(manifest["input"], hardware=hardware)
            receipts = gpu.InputReceipts(trace_path, packet_size, hardware, deadline, stopped)
            # 从实际指针位置点击 Dock 第 5 号槽的编辑器。
            dock = (w - 578) // 2
            if not hardware and pointer == (dock + 231, h - 81):
                frame = aurora.ppm_read(output_dir / "monitor.ppm")
                if isinstance(frame, str) or frame[:2] != (w, h):
                    raise ValueError("任务监视器截图无效")
                corner = gpu._controls(w, h, frame[2], "bottom-right")
                check_monitor_hand(frame[2], pointer, corner_visible=corner["bottom"])
            print(f"editor-save: start={pointer} reads={packet_size} hardware={hardware}")
            click((dock + 355, h - 81), "opened", "clean")
            key("ctrl", "n")
            wait_frame("draft", "notice")
            for ch in "note":
                key(ch)
            wait_frame("edited", "dirty")
            key("ctrl", "s")
            first = first_line(wait_frame("saved", "notice"))
            if read_copies() != {"NOTE0001.TXT": b"note"}:
                raise ValueError("首次保存内容不符")
            key("ctrl", "s")
            wait_frame("unchanged", "clean")
            if args.editor_ime:
                probe_dir = editor_ime.capture(port, output_dir, gpu, receipts, click)
            else:
                key("x")
                wait_frame("edited2", "dirty")
            key("ctrl", "s")
            second = first_line(wait_frame("saved2", "notice"))
            if read_copies() != expected_copies:
                raise ValueError("再次保存未保留两份独立副本")
            if first == second:
                raise ValueError("两次保存的首行画面无法区分")

            # Ctrl+O 回到前面已上移 48px 的文件窗口。先重开旧版，再重开新版，
            # 这样即使窗口切换成功，残留上份文档的正文也不能通过。
            for index, saved in enumerate((first, second), 1):
                key("ctrl", "o")
                wait_frame(f"files{index}", True,
                           lambda rgb: gpu._controls(w, h, rgb, "drag")["visible"])
                if index == 1:
                    # /w 侧栏项的选中竖条。
                    click((230, 345), "volume", True,
                          lambda rgb: sum(pixels(rgb, 170, 336, 3, 18, "3d5afe")) >= 44)
                    if args.files_tab:
                        pointer = files_tab.capture(port, output_dir, gpu, receipts, pointer)
                        probe_dir = output_dir / "files-tab"
                # 标准夹具的三个文件和 HISTORY.DAT 之后是两个 NOTE 文件。
                # 行高 52px。先确认复选框选中，再次点击行打开。
                row_y = 400 + (index - 1) * 52
                click((555, row_y), f"select{index}", True,
                      lambda rgb: sum(pixels(rgb, 412, row_y - 9, 18, 18, "3d5afe")) >= 160)
                reopened = click((555, row_y), f"reopened{index}", "notice")
                if first_line(reopened) != saved:
                    raise ValueError(f"NOTE{index:04d}.TXT 从 /w 重开后首行不一致")
        except Exception as exc:
            return [f"editor-save: {exc}"]
        return []

    # 保留原桌面所有判据，在其正常 QMP 退出前追加编辑器交互。
    gpu.capture_desktop = capture
    try:
        verdict, rc, _ = aurora.do_run(
            ["live-iso", "desktop-ui", "virtio-gpu"], 150, accel="kvm", gpu=args.gpu,
            gpu_cursor_oom=args.cursor_oom
        )
    finally:
        gpu.capture_desktop = original
    # 退出回执和关机后内容分别判定。即使进程返回 0，缺少 quit 回执仍须失败。
    try:
        actual = read_copies()
    except (OSError, ValueError) as exc:
        raise SystemExit(f"{verdict} rc={rc}，关机后读盘失败：{exc}") from exc
    errors = check_result(verdict, rc, actual, expected_copies)
    if errors:
        if actual == expected_copies:
            print("editor-save: 关机后两份副本字节一致")
        raise SystemExit("\n".join(errors))
    if args.files_tab or args.editor_ime:
        if probe_dir is None:
            raise SystemExit(f"{option}: 缺少本轮分拍取证")
        if args.files_tab:
            files_tab.verify(probe_dir)
        else:
            editor_ime.verify(probe_dir)
    files = " ".join(f"{name}={data.decode('utf-8')}" for name, data in expected_copies.items())
    print(f"editor-save: {files}, GUI + FAT32 reopen OK")


if __name__ == "__main__":
    main()
