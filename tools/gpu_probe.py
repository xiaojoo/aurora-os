#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""G0 GPU 测试档的宿主机对账仪（ADR-904）。

用 QEMU 的 QMP `query-pci` 对三套显示设备配置做结构化对账：
  - `VGA`             : 1234:1111 class 0300，内存 BAR 0/2/6（BAR0=16 MiB）
  - `virtio-vga`      : 1af4:1050 class 0300，内存 BAR 0/2/4/6（BAR0=8 MiB）
  - `virtio-gpu-pci`  : 1af4:1050 class 0380，**没有 BAR0**，内存 BAR 1(4 KiB)/4(16 KiB)

不写死 BAR 的物理地址（由固件/OS 分配），只核对 PCI ID、Class 与 BAR 编号/尺寸。
`--self-test` 不启动 QEMU，用合成 `query-pci` 记录验证检查器本身：正向必须通过，
改错 vendor/device/class/BAR 编号/尺寸/多出 BAR0 等每条变异必须失败。

用法：
  PYTHONIOENCODING=utf-8 PYTHONUTF8=1 python tools/gpu_probe.py
  PYTHONIOENCODING=utf-8 PYTHONUTF8=1 python tools/gpu_probe.py --self-test
  ... --qemu /path/to/qemu-system-x86_64
"""
import argparse
import json
import os
import pathlib
import shutil
import socket
import subprocess
import sys
import tempfile
import time

REPO = pathlib.Path(__file__).resolve().parent.parent

# 三配置期望表（QEMU 11.1.0 实测，ADR-904）。
# 字段：vendor/device、class（class<<8 | subclass）、内存 BAR 编号 -> (size, mem_type_64)。
EXPECTED = {
    "VGA": {
        "vendor": 0x1234,
        "device": 0x1111,
        "class": 0x0300,
        "bars": {0: (16 * 1024 * 1024, False), 2: (4096, False), 6: (65536, False)},
    },
    "virtio-vga": {
        "vendor": 0x1AF4,
        "device": 0x1050,
        "class": 0x0300,
        "bars": {
            0: (8 * 1024 * 1024, False),
            2: (16384, True),
            4: (4096, False),
            6: (65536, False),
        },
    },
    "virtio-gpu-pci": {
        "vendor": 0x1AF4,
        "device": 0x1050,
        "class": 0x0380,
        "bars": {1: (4096, False), 4: (16384, True)},
    },
}


def find_qemu(explicit=None):
    """按 AURORA_QEMU → 仓库 .tools/qemu → PATH 找 QEMU 可执行文件。"""
    if explicit:
        return str(explicit)
    env = os.environ.get("AURORA_QEMU")
    if env:
        return env
    for name in ("qemu-system-x86_64.exe", "qemu-system-x86_64"):
        cand = REPO / ".tools" / "qemu" / name
        if cand.exists():
            return str(cand)
    which = shutil.which("qemu-system-x86_64")
    if which:
        return which
    raise SystemExit("找不到 qemu-system-x86_64：请设 AURORA_QEMU 或 --qemu")


def devices_from_query_pci(buses):
    """把 `query-pci` 的 bus 列表摊平成 [(bus, dev), ...]。"""
    out = []
    for bus in buses or []:
        bnum = bus.get("bus", 0)
        for dev in bus.get("devices", []) or []:
            out.append((bnum, dev))
    return out


def extract_mem_bars(dev):
    """读一个设备的 memory BAR：{bar: (size, mem_type_64)}（不含 IO BAR）。"""
    bars = {}
    for r in dev.get("regions", []) or []:
        if r.get("type") != "memory":
            continue
        bar = r.get("bar")
        if bar is None:
            continue
        # 同一 bar 若重复出现（不应发生），保留首个并标记失败交给调用方判重
        if bar in bars:
            bars[bar] = (r.get("size", 0), bool(r.get("mem_type_64", False)))  # 覆盖
            bars[("dup", bar)] = True
        else:
            bars[bar] = (r.get("size", 0), bool(r.get("mem_type_64", False)))
    return bars


def check_config(name, devices, expected):
    """核对单个配置：返回 (ok, [错误行])。不检查物理地址。"""
    errs = []
    matches = [
        (bus, dev)
        for (bus, dev) in devices
        if dev.get("id", {}).get("vendor") == expected["vendor"]
        and dev.get("id", {}).get("device") == expected["device"]
        and dev.get("class_info", {}).get("class") == expected["class"]
    ]
    if len(matches) != 1:
        errs.append(
            f"匹配设备数={len(matches)}（期望恰好 1 台 {expected['vendor']:04x}:"
            f"{expected['device']:04x} class {expected['class']:04x}）"
        )
        return False, errs
    _, dev = matches[0]
    bars = extract_mem_bars(dev)
    dups = [k for k in bars if isinstance(k, tuple)]
    if dups:
        errs.append(f"query-pci 报重复 BAR: {dups}")
    bars = {k: v for k, v in bars.items() if not isinstance(k, tuple)}
    want = expected["bars"]
    got_bars = set(bars.keys())
    want_bars = set(want.keys())
    if got_bars != want_bars:
        errs.append(
            f"内存 BAR 集合不符：实际={sorted(got_bars)} 期望={sorted(want_bars)}"
        )
    if name == "virtio-gpu-pci" and 0 in got_bars:
        errs.append("virtio-gpu-pci 不应存在 BAR0")
    for bar, (want_size, want_64) in sorted(want.items()):
        if bar not in bars:
            errs.append(f"缺 BAR{bar}")
            continue
        size, is64 = bars[bar]
        if size <= 0 or (size & (size - 1)) != 0:
            errs.append(f"BAR{bar} 尺寸不是非零 2 的幂: {size:#x}")
        if size != want_size:
            errs.append(f"BAR{bar} 尺寸={size:#x} 期望={want_size:#x}")
        if is64 != want_64:
            errs.append(f"BAR{bar} 64位={is64} 期望={want_64}")
    return (len(errs) == 0), errs


def run_config(qemu, name, expected, timeout=15.0):
    """启动一台 `-S` 的 QEMU（只挂一台显示设备），用 QMP query-pci 取证并核对。"""
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    port = s.getsockname()[1]
    s.close()
    cmd = [
        qemu,
        "-machine", "q35",
        "-nodefaults",
        "-display", "none",
        "-vga", "none",
        "-device", name,
        "-qmp", f"tcp:127.0.0.1:{port},server=on,wait=off",
        "-S",
        "-no-reboot",
    ]
    proc = subprocess.Popen(
        cmd,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
        stdin=subprocess.DEVNULL,
    )
    sock = None
    try:
        deadline = time.time() + timeout
        last_err = None
        while time.time() < deadline:
            if proc.poll() is not None:
                err = proc.stderr.read().decode(errors="replace")
                return False, [f"QEMU 提前退出 rc={proc.returncode}: {err.strip()}"], None
            try:
                sock = socket.create_connection(("127.0.0.1", port), timeout=1.0)
                break
            except OSError as e:
                last_err = e
                time.sleep(0.05)
        if sock is None:
            return False, [f"连不上 QMP（{last_err}）"], None
        sock.settimeout(timeout)
        f = sock.makefile("rwb")

        def read_msg():
            line = f.readline()
            if not line:
                raise RuntimeError("QMP EOF")
            return json.loads(line)

        greeting = read_msg()
        if "QMP" not in greeting and "error" not in greeting:
            # 只消费 greeting；有些 QEMU 版本给 {"QMP": {...}}
            pass
        f.write(b'{"execute":"qmp_capabilities"}\n')
        f.flush()
        cap = read_msg()
        if "return" not in cap:
            return False, [f"qmp_capabilities 失败: {cap}"], None
        f.write(b'{"execute":"query-pci"}\n')
        f.flush()
        while True:
            msg = read_msg()
            if "error" in msg:
                return False, [f"query-pci 失败: {msg['error']}"], None
            if "return" in msg:
                buses = msg["return"]
                break
        devices = devices_from_query_pci(buses)
        ok, errs = check_config(name, devices, expected)
        return ok, errs, buses
    except Exception as e:  # noqa: BLE001 - 对账仪要把任何异常变成明确的失败行
        return False, [f"QMP 异常: {e!r}"], None
    finally:
        if sock is not None:
            try:
                sock.close()
            except OSError:
                pass
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                proc.kill()
        try:
            if proc.stderr:
                proc.stderr.close()
        except Exception:  # noqa: BLE001
            pass


def synthetic_bus():
    """生成与 QEMU 11.1.0 形状一致的合成 query-pci 数据（仅供 --self-test）。"""
    def dev(vendor, device, cls, regions):
        return {
            "id": {"vendor": vendor, "device": device},
            "class_info": {"class": cls},
            "regions": regions,
            "slot": 1,
            "bus": 0,
            "function": 0,
        }

    def mem(bar, size, is64=False):
        return {
            "bar": bar,
            "size": size,
            "type": "memory",
            "mem_type_64": is64,
            "address": -1,
            "prefetch": is64,
        }

    return {
        "VGA": [dev(0x1234, 0x1111, 0x0300, [
            mem(0, 16 * 1024 * 1024), mem(2, 4096), mem(6, 65536),
        ])],
        "virtio-vga": [dev(0x1AF4, 0x1050, 0x0300, [
            mem(0, 8 * 1024 * 1024), mem(2, 16384, True), mem(4, 4096), mem(6, 65536),
        ])],
        "virtio-gpu-pci": [dev(0x1AF4, 0x1050, 0x0380, [
            mem(1, 4096), mem(4, 16384, True),
        ])],
    }


def read_ppm(path):
    """读 P6 PPM，返回 `(w, h, rgb_bytes)`；失败返回错误字符串。"""
    try:
        raw = pathlib.Path(path).read_bytes()
    except OSError as e:
        return f"读不到 {path}: {e!r}"
    if not raw.startswith(b"P6"):
        return f"不是 P6 PPM（头 {raw[:8]!r}）"
    i = 2
    toks = []
    while len(toks) < 3 and i < len(raw):
        c = raw[i:i + 1]
        if c == b"#":
            while i < len(raw) and raw[i:i + 1] not in (b"\n", b"\r"):
                i += 1
            continue
        if c.isspace():
            i += 1
            continue
        j = i
        while j < len(raw) and raw[j:j + 1].isdigit():
            j += 1
        if j == i:
            return f"PPM 头解析失败（偏移 {i}）"
        toks.append(int(raw[i:j]))
        i = j
    if len(toks) < 3:
        return "PPM 头不完整"
    w, h, maxv = toks
    i += 1
    if maxv != 255:
        return f"maxval={maxv} 不是 255"
    need = w * h * 3
    if len(raw) - i < need:
        return f"像素数据不够：要 {need}，实际 {len(raw) - i}"
    return w, h, raw[i:i + need]


def check_scanout_pixels(w, h, rgb):
    """核对 virtio-gpu M4 四象限 + 中心白块锚点（ADR-907）。返回错误列表。"""
    errs = []
    if w <= 0 or h <= 0 or len(rgb) < w * h * 3:
        return [f"像素缓冲形状不对 w={w} h={h} len={len(rgb)}"]
    def px(x, y):
        o = (y * w + x) * 3
        return rgb[o], rgb[o + 1], rgb[o + 2]
    off = 15 if min(w, h) >= 200 else 2
    samples = [
        ("左上(RED)", w // 4, h // 4, (255, 0, 0)),
        ("右上(GREEN)", (3 * w) // 4, h // 4, (0, 255, 0)),
        ("左下(BLUE)", w // 4, (3 * h) // 4, (0, 0, 255)),
        ("右下(YELLOW)", (3 * w) // 4, (3 * h) // 4, (255, 255, 0)),
        ("中心(WHITE)", w // 2, h // 2, (255, 255, 255)),
        ("中心内边缘(WHITE)", w // 2 - off, h // 2 - off, (255, 255, 255)),
    ]
    for label, x, y, want in samples:
        got = px(x, y)
        if got != want:
            errs.append(f"{label} @({x},{y}) 像素={got} 期望={want}")
    # 中心外一点必须回到象限色（防止整屏全白也通过）。
    if min(w, h) >= 200:
        x, y = w // 2 - 20, h // 2 - 20
        if px(x, y) != (255, 0, 0):
            errs.append(f"中心外左上象限 @({x},{y}) 像素={px(x, y)} 期望=(255, 0, 0)")
    return errs


def check_scanout_ppm(path, w=1280, h=800):
    got = read_ppm(path)
    if isinstance(got, str):
        return [got]
    rw, rh, rgb = got
    if (rw, rh) != (w, h):
        return [f"截图尺寸 {rw}x{rh} 期望 {w}x{h}"]
    return check_scanout_pixels(rw, rh, rgb)


def self_test():
    """变异证红：正向三配置全绿；每条改错期望必须被检查器拒绝。"""
    buses = synthetic_bus()
    devices = devices_from_query_pci([{"bus": 0, "devices": d} for d in buses.values()])
    failures = []
    for name, exp in EXPECTED.items():
        devs = devices_from_query_pci([{"bus": 0, "devices": buses[name]}])
        ok, errs = check_config(name, devs, exp)
        if not ok:
            failures.append(f"正向合成样本 {name} 被误拒: {errs}")
    # 每条变异：构造一个坏设备列表，期望 check_config 必须失败
    def one(name, d):
        return devices_from_query_pci([{"bus": 0, "devices": [d]}])

    base = buses["virtio-gpu-pci"][0]
    def clone(d):
        return json.loads(json.dumps(d))
    mutations = {}
    m = clone(base); m["id"]["vendor"] = 0x1234; mutations["vendor"] = m
    m = clone(base); m["id"]["device"] = 0x1051; mutations["device"] = m
    m = clone(base); m["class_info"]["class"] = 0x0300; mutations["class"] = m
    m = clone(base); m["regions"].append({"bar": 0, "size": 4096, "type": "memory", "mem_type_64": False}); mutations["多出BAR0"] = m
    m = clone(base); m["regions"][0]["size"] = 8192; mutations["BAR1尺寸错"] = m
    m = clone(base); m["regions"] = [r for r in m["regions"] if r["bar"] != 4]; mutations["缺BAR4"] = m
    for label, bad in mutations.items():
        ok, errs = check_config("virtio-gpu-pci", one("virtio-gpu-pci", bad), EXPECTED["virtio-gpu-pci"])
        if ok:
            failures.append(f"变异 {label} 竟然通过（量具不咬）")
    # M4 截图检查器：合成 32×20 四象限 + 中心白块的像素缓冲；正向必须全绿，
    # 每条像素变异必须被拒。
    w, h = 32, 20
    buf = bytearray(w * h * 3)
    for y in range(h):
        for x in range(w):
            if w // 2 - 4 <= x < w // 2 + 4 and h // 2 - 4 <= y < h // 2 + 4:
                c = (255, 255, 255)
            elif y < h // 2:
                c = (255, 0, 0) if x < w // 2 else (0, 255, 0)
            elif x < w // 2:
                c = (0, 0, 255)
            else:
                c = (255, 255, 0)
            o = (y * w + x) * 3
            buf[o:o + 3] = bytes(c)
    if check_scanout_pixels(w, h, bytes(buf)):
        failures.append("截图检查器正向合成样本被误拒")
    for label, fix in [
        ("左上改蓝", lambda b: b.__setitem__(slice((5 * w + 8) * 3, (5 * w + 8) * 3 + 3), b"\x00\x00\xff")),
        ("中心改黑", lambda b: b.__setitem__(slice((10 * w + 16) * 3, (10 * w + 16) * 3 + 3), b"\x00\x00\x00")),
        ("右上改红", lambda b: b.__setitem__(slice((5 * w + 24) * 3, (5 * w + 24) * 3 + 3), b"\xff\x00\x00")),
    ]:
        m = bytearray(buf)
        fix(m)
        if not check_scanout_pixels(w, h, bytes(m)):
            failures.append(f"截图变异 {label} 竟然通过（量具不咬）")
    if not check_scanout_pixels(w, h, bytes(buf[:100])):
        failures.append("截断像素缓冲竟然通过")
    if failures:
        print("gpu_probe --self-test: FAIL")
        for line in failures:
            print("  -", line)
        return 1
    print("gpu_probe --self-test: PASS（三配置正向 + 6 条变异 + 扫描像素正向/3 变异被拒）")
    return 0


def main(argv=None):
    ap = argparse.ArgumentParser(description="ADR-904 G0 GPU 配置 QMP 对账仪")
    ap.add_argument("--self-test", action="store_true", help="只跑检查器变异自测")
    ap.add_argument("--qemu", help="qemu-system-x86_64 路径（默认 AURORA_QEMU / 仓库 .tools）")
    ap.add_argument("--check-ppm", help="核对 virtio-gpu 扫描输出截图的锚点像素")
    ap.add_argument("--width", type=int, default=1280)
    ap.add_argument("--height", type=int, default=800)
    args = ap.parse_args(argv)
    if args.self_test:
        return self_test()
    if args.check_ppm:
        errs = check_scanout_ppm(args.check_ppm, args.width, args.height)
        if errs:
            print("gpu_probe --check-ppm: FAIL")
            for e in errs:
                print("    -", e)
            return 1
        print(f"gpu_probe --check-ppm: PASS（{args.width}x{args.height} 四象限+中心锚点符合）")
        return 0
    qemu = find_qemu(args.qemu)
    print(f"QEMU: {qemu}")
    all_ok = True
    for name, exp in EXPECTED.items():
        ok, errs, buses = run_config(qemu, name, exp)
        if buses is not None:
            # 打印匹配设备的摘要（ID/Class/BAR），便于日志留证
            found = None
            for _, d in devices_from_query_pci(buses):
                if d.get("id", {}).get("vendor") == exp["vendor"] and d.get("id", {}).get("device") == exp["device"] and d.get("class_info", {}).get("class") == exp["class"]:
                    found = d
                    break
            if found:
                bars = extract_mem_bars(found)
                bars_txt = " ".join(
                    f"BAR{b}:{v[0]:#x}{'/64' if v[1] else ''}"
                    for b, v in sorted(bars.items()) if not isinstance(b, tuple)
                )
                print(
                    f"  实际 {name}: id={found['id']['vendor']:04x}:{found['id']['device']:04x} "
                    f"class={found['class_info']['class']:04x} 内存BAR=[{bars_txt}]"
                )
        print(f"[{'PASS' if ok else 'FAIL'}] {name}")
        for e in errs:
            print("    -", e)
        all_ok = all_ok and ok
    print("gpu_probe: " + ("PASS（三配置全部符合）" if all_ok else "FAIL"))
    return 0 if all_ok else 1


if __name__ == "__main__":
    sys.exit(main())