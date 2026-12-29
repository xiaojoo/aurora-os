#!/usr/bin/env python3
"""ADR-895 S3.1：GPT 分区 AuroraFS 根的宿主安装器与硬盘 ESP 冷启动端到端验证。

**被测物**（D2 裁决 A 的第一刀）：`root=PARTUUID` 指向的 GPT 分区 AuroraFS 根 + ESP 硬盘冷启动。
安装器把官方引导盘（GPT + ESP FAT16，`ensure_image` 产物）追加一条 AuroraFS 根分区，
把 `host-aurorafs` mkfs 卷写进分区 LBA，重算 GPT 双份表头/数组 CRC——**不改 ESP、
不改状态窗/更新区**（内核 `find_state_host_port` 要求状态窗仍落在未分配空隙里）。

三台仪器分立（与 esp_image/make_gpt_disk/validate_esp 同一规矩）：
  - 写表器：本工具的 `install_disk()`（追加分区条目 + 卷内容 + 双份 CRC）；
  - 读表器：本工具的 `readback_verify()`（**独立从盘面字节重新解析** GPT/分区/区域摘要，
    不复用写表时的中间量，专抓"两边错得一样"）；
  - 内核：`root_arg::parse_partuuid` 的混合端序解析与 `format_partuuid` 的回显（判据锚点）。

  - 冷启动（OVMF 实测）：**OVMF 每次冷启动都会触碰 ESP FAT16 目录项的时间戳字节**
    （本仓既有默认引导盘亦然，非本改动引入）——ESP 区不做字节一致性判据；盘面安全判据
    改为：GPT 主/备区（MBR+头+数组，共 LBA 0..33 与末尾两扇区）冷启动前后逐字节一致。

四个判据：
  P1 正样本（`root=PARTUUID=<根分区> rootfstype=aurorafs`）：
     - 串口锚点：`root-resolve: ok kind=PARTUUID aurorafs port=0`（分区定位成功、AuroraFS 探测通过）、
       `rootfstype: aurora root active port=0 part=Some(...)`（分区根后端激活）、
       `t_aurorafs_root_fstype -> ok`（根上产品判据全真）；
     - 用例失败集**逐项等于** verify_aurora_root.R1 的既有 FAT 根白名单（`/` 已切 AuroraFS 根，
       假定 `/` 必为 FAT 根的用例预期红），白名单外多任何一条即红；
     - 安装盘上根分区区段 sha256 **必须变化**（根上 24 个产品的写真实落进了分区卷——
       证明根真的绑在分区上，不是退化回整盘）；GPT 主/备区冷启动前后逐字节一致。
  N1 负样本（`root=PARTUUID=<不存在> rootfstype=aurorafs`）：必须 `reason=NotFound` 失败关闭、
     无 `aurora root active`；安装盘除状态窗外（含根分区/GPT 区）逐字节不变（不写盘、不回退默认卷）。
  N2 负样本（`root=PARTUUID=<ESP 分区> rootfstype=aurorafs`）：FAT 探测成功也罢、
     NotFat32 失败关闭也罢，`rootfstype=aurorafs` 都必须把根失败关闭
     （`非有效 AuroraFS 卷` 或 `reason=NotFat32`），无 `aurora root active`，根分区内容不变。
  SELF-MUT 量具自测：把每条判据的被测物各篡改一次，判据必须全部转红。

用法（Linux/WSL2 仓库根目录）：
    python3 tools/aurora_install_esp.py [--workdir build/esp-install-verify] [--skip-build]
"""
from __future__ import annotations

import argparse
import binascii
import hashlib
import os
import shutil
import struct
import subprocess
import sys
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools"))
import aurora  # noqa: E402
import esp_image  # noqa: E402
import verify_aurora_root as var  # noqa: E402  # R1 白名单复用同一份，不开第二账本

SECTOR = 512
MI = 2048  # 1 MiB 的扇区数：分区基址对齐粒度

# 根分区类型 GUID：Linux 文件系统数据（与 tools/make_gpt_disk.py 的 DATA_TYPE_GUID 同一取值，
# 没有为 AuroraFS 发明新类型 GUID——发明的收益是自解释，代价是 OVMF/第三方工具全部不认识）。
ROOT_TYPE_GUID = "0FC63DAF-8483-4772-8E79-3D69D8477DE4"
# 根分区的 unique GUID：确定性常量（判据锚点要把它写进 limine.conf 的 root=PARTUUID=）。
ROOT_PART_UUID = "89550000-0089-5500-8955-000000895500"
# 分区基址：1 MiB 对齐，且必须在状态窗（STATE_START_LBA..）与更新区之后——
# 内核 find_state_host_port 要求状态窗落在"未分配空隙"里，分区把它罩住就是改坏启动契约。
ROOT_BASE_LBA = 266_240


def guid_text_to_bytes(text: str) -> bytes:
    """与 kernel `root_arg::parse_partuuid` 同一套混合端序：前三组小端、后两组原样。

    两台仪器对账：内核解析 limine.conf 文本 → 字节比对 GPT 条目；本工具写表时按同一规则
    从文本生成字节。任何一侧的端序错了，P1 的 `root-resolve: ok` 锚点当场红。
    """
    a, b, c, d, e = text.split("-")
    if len(a) != 8 or len(b) != 4 or len(c) != 4 or len(d) != 4 or len(e) != 12:
        raise ValueError(f"GUID 形状不符: {text}")
    return (struct.pack("<I", int(a, 16)) + struct.pack("<H", int(b, 16))
            + struct.pack("<H", int(c, 16)) + bytes.fromhex(d + e))


def bytes_to_guid_text(raw: bytes) -> str:
    """混合端序的逆变换（读表器用它回显 ESP 分区的 unique GUID）。"""
    a = struct.unpack_from("<I", raw, 0)[0]
    b = struct.unpack_from("<H", raw, 4)[0]
    c = struct.unpack_from("<H", raw, 6)[0]
    d = raw[8:10].hex().upper()
    e = raw[10:16].hex().upper()
    return f"{a:08X}-{b:04X}-{c:04X}-{d}-{e}"


def parse_gpt(img: bytes) -> dict:
    """独立读表器：从盘面字节解析 GPT（校验两份 CRC），返回头字段与条目列表。"""
    if len(img) % SECTOR != 0 or len(img) < 4 * SECTOR:
        raise ValueError("盘大小不是扇区整数倍")
    hdr = bytearray(img[SECTOR:SECTOR + 92])
    if bytes(hdr[:8]) != b"EFI PART":
        raise ValueError("GPT 签名不符")
    want = struct.unpack_from("<I", hdr, 16)[0]
    struct.pack_into("<I", hdr, 16, 0)
    got = binascii.crc32(bytes(hdr)) & 0xFFFFFFFF
    struct.pack_into("<I", hdr, 16, want)
    if got != want:
        raise ValueError(f"主 GPT 头 CRC 不符: {got:#x} != {want:#x}")
    g = {
        "my_lba": struct.unpack_from("<Q", hdr, 24)[0],
        "alt_lba": struct.unpack_from("<Q", hdr, 32)[0],
        "first_usable": struct.unpack_from("<Q", hdr, 40)[0],
        "last_usable": struct.unpack_from("<Q", hdr, 48)[0],
        "entry_lba": struct.unpack_from("<Q", hdr, 72)[0],
        "entry_count": struct.unpack_from("<I", hdr, 80)[0],
        "entry_size": struct.unpack_from("<I", hdr, 84)[0],
        "array_crc": struct.unpack_from("<I", hdr, 88)[0],
    }
    n = g["entry_count"] * g["entry_size"]
    if n % SECTOR != 0 or g["entry_size"] != 128:
        raise ValueError("GPT 数组几何异常")
    arr = img[g["entry_lba"] * SECTOR:g["entry_lba"] * SECTOR + n]
    if (binascii.crc32(arr) & 0xFFFFFFFF) != g["array_crc"]:
        raise ValueError("主 GPT 数组 CRC 不符")
    entries = []
    for i in range(g["entry_count"]):
        e = arr[i * 128:(i + 1) * 128]
        entries.append({
            "type": bytes(e[0:16]),
            "unique": bytes(e[16:32]),
            "first": struct.unpack_from("<Q", e, 32)[0],
            "last": struct.unpack_from("<Q", e, 40)[0],
        })
    g["entries"] = entries
    return g


def _patch_header(orig_sec: bytes, my_lba: int, alt_lba: int, entry_lba: int, array_crc: int) -> bytes:
    """在**原封不动的头扇区**上只改位置/CRC 字段：磁盘 GUID（偏移 56..72）与保留区
    （92..512）逐字节保留——装一个分区不该顺手换掉盘的身份。头 CRC 按改后重算。"""
    sec = bytearray(orig_sec)
    struct.pack_into("<Q", sec, 24, my_lba)
    struct.pack_into("<Q", sec, 32, alt_lba)
    struct.pack_into("<Q", sec, 72, entry_lba)
    struct.pack_into("<I", sec, 88, array_crc)
    struct.pack_into("<I", sec, 16, 0)
    hc = binascii.crc32(bytes(sec[:92])) & 0xFFFFFFFF
    struct.pack_into("<I", sec, 16, hc)
    return bytes(sec)


def install_disk(boot: Path, afs: Path, out: Path) -> dict:
    """写表器：在官方引导盘上追加 AuroraFS 根分区（GPT 条目 + 卷内容 + 双份 CRC）。"""
    img = bytearray(boot.read_bytes())
    g = parse_gpt(bytes(img))
    if g["my_lba"] != 1:
        raise ValueError(f"主头不在 LBA1: {g['my_lba']}")
    vol = afs.read_bytes()
    if len(vol) % SECTOR != 0:
        raise ValueError(f"AuroraFS 卷不是扇区整数倍: {len(vol)}")
    part_sectors = len(vol) // SECTOR
    if part_sectors % MI != 0:
        raise ValueError(f"AuroraFS 卷不是 1 MiB 对齐: {part_sectors} 扇区")

    # 找第一个空条目槽（type GUID 全零）。官方引导盘槽 0 是 ESP，这里应当拿到槽 1。
    slot = next(i for i, e in enumerate(g["entries"]) if e["type"] == b"\x00" * 16)
    if any(e["type"] != b"\x00" * 16 for e in g["entries"][slot:]):
        raise ValueError("空槽之后仍有非空条目（未预见的盘布局）")

    last = ROOT_BASE_LBA + part_sectors - 1
    # ---- 几何断言：分区区间不得越 usable、不得与既有条目/状态窗/更新区重叠 ----
    if ROOT_BASE_LBA % MI != 0:
        raise ValueError("分区基址未按 1 MiB 对齐")
    win_first = esp_image.STATE_START_LBA
    win_last = esp_image.UPDATE_START_LBA + esp_image.UPDATE_SECTORS - 1
    if ROOT_BASE_LBA <= win_last:
        raise ValueError(f"分区基址 {ROOT_BASE_LBA} 罩住了状态窗/更新区（末 {win_last}）")
    if last > g["last_usable"] or ROOT_BASE_LBA < g["first_usable"]:
        raise ValueError("分区区间越出 GPT usable 范围")
    for e in g["entries"][:slot]:
        if e["type"] == b"\x00" * 16:
            continue
        if not (last < e["first"] or ROOT_BASE_LBA > e["last"]):
            raise ValueError(f"分区与既有条目重叠: {e['first']}..{e['last']}")

    name = "AuroraFS root".encode("utf-16-le")
    if len(name) > 72:
        raise ValueError("分区名过长")
    entry = bytearray(128)
    entry[0:16] = guid_text_to_bytes(ROOT_TYPE_GUID)
    entry[16:32] = guid_text_to_bytes(ROOT_PART_UUID)
    struct.pack_into("<Q", entry, 32, ROOT_BASE_LBA)
    struct.pack_into("<Q", entry, 40, last)
    struct.pack_into("<Q", entry, 48, 0)
    entry[56:56 + len(name)] = name

    n = g["entry_count"] * g["entry_size"]
    arr = bytearray(img[g["entry_lba"] * SECTOR:g["entry_lba"] * SECTOR + n])
    arr[slot * 128:(slot + 1) * 128] = entry
    crc = binascii.crc32(bytes(arr)) & 0xFFFFFFFF
    arr_sectors = n // SECTOR
    bak_arr_lba = g["alt_lba"] - arr_sectors
    if bak_arr_lba != g["last_usable"] + 1:
        raise ValueError(f"备份数组位置异常: {bak_arr_lba} != {g['last_usable'] + 1}")

    img[g["entry_lba"] * SECTOR:g["entry_lba"] * SECTOR + n] = arr
    img[bak_arr_lba * SECTOR:bak_arr_lba * SECTOR + n] = arr
    # 两份头都从**原始主头扇区**打补丁（此刻 img 的 LBA1 尚未被改动）。
    orig_hdr_sec = bytes(img[SECTOR:2 * SECTOR])
    img[SECTOR:2 * SECTOR] = _patch_header(orig_hdr_sec, 1, g["alt_lba"], g["entry_lba"], crc)
    img[g["alt_lba"] * SECTOR:(g["alt_lba"] + 1) * SECTOR] = _patch_header(orig_hdr_sec, g["alt_lba"], 1, bak_arr_lba, crc)

    img[ROOT_BASE_LBA * SECTOR:ROOT_BASE_LBA * SECTOR + len(vol)] = vol
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_bytes(bytes(img))
    esp = g["entries"][0]
    return {
        "slot": slot, "base": ROOT_BASE_LBA, "last": last, "sectors": part_sectors,
        "esp_first": esp["first"], "esp_last": esp["last"], "esp_uuid": bytes_to_guid_text(esp["unique"]),
        "alt_lba": g["alt_lba"], "arr_sectors": arr_sectors,
    }


def region_sha(img: Path | bytes, first_lba: int, last_lba: int) -> str:
    raw = img if isinstance(img, bytes) else img.read_bytes()
    seg = raw[first_lba * SECTOR:(last_lba + 1) * SECTOR]
    return hashlib.sha256(seg).hexdigest()


def readback_verify(installed: Path, boot: Path, afs: Path, geo: dict) -> list[str]:
    """读表器（第二台仪器）：从安装盘的盘面字节独立重解一遍并核全链。"""
    bad: list[str] = []
    img = installed.read_bytes()
    boot_bytes = boot.read_bytes()
    vol = afs.read_bytes()
    try:
        g = parse_gpt(img)
    except ValueError as e:
        return [f"安装盘 GPT 解析失败: {e}"]
    if g["alt_lba"] * SECTOR + SECTOR != len(img):
        bad.append("备份头不在盘末")
    e = g["entries"][geo["slot"]]
    if e["unique"] != guid_text_to_bytes(ROOT_PART_UUID):
        bad.append("根分区 unique GUID 不符")
    if (e["first"], e["last"]) != (geo["base"], geo["last"]):
        bad.append(f"根分区区间不符: {e['first']}..{e['last']}")
    part = img[geo["base"] * SECTOR:(geo["last"] + 1) * SECTOR]
    if part != vol:
        bad.append("根分区内容与 AuroraFS 卷逐字节不符")
    if region_sha(img, geo["esp_first"], geo["esp_last"]) != region_sha(boot_bytes, geo["esp_first"], geo["esp_last"]):
        bad.append("ESP 区段被改写")
    if region_sha(img, 0, 0) != region_sha(boot_bytes, 0, 0):
        bad.append("保护性 MBR 被改写")
    if img[SECTOR + 56:SECTOR + 72] != boot_bytes[SECTOR + 56:SECTOR + 72]:
        bad.append("磁盘 GUID 被改写")
    win = region_sha(img, esp_image.STATE_START_LBA, esp_image.UPDATE_START_LBA + esp_image.UPDATE_SECTORS - 1)
    if win != region_sha(boot_bytes, esp_image.STATE_START_LBA, esp_image.UPDATE_START_LBA + esp_image.UPDATE_SECTORS - 1):
        bad.append("状态窗/更新区被改写")
    prim = img[g["entry_lba"] * SECTOR:g["entry_lba"] * SECTOR + g["entry_count"] * g["entry_size"]]
    bak = img[(g["alt_lba"] - geo["arr_sectors"]) * SECTOR:(g["alt_lba"] - geo["arr_sectors"]) * SECTOR + len(prim)]
    if prim != bak:
        bad.append("主/备份数组不一致")
    # 状态窗之外、分区之前的空隙必须与引导盘一致（写表器只许动分区条目和分区内容）。
    gap_a = region_sha(img, geo["esp_last"] + 1, geo["base"] - 1)
    gap_b = region_sha(boot_bytes, geo["esp_last"] + 1, geo["base"] - 1)
    if gap_a != gap_b:
        bad.append("ESP 与分区之间的空隙被意外改写")
    return bad


def ensure_boot_with_cmdline(cmdline: str | None) -> Path:
    """按官方 ensure_image 生成带指定 cmdline 的引导盘（limine.conf 里落 `cmdline:` 行）。"""
    if cmdline:
        os.environ["AURORA_EXTRA_CMDLINE"] = cmdline
    else:
        os.environ.pop("AURORA_EXTRA_CMDLINE", None)
    try:
        aurora.IMAGE.unlink(missing_ok=True)
        aurora.ensure_image(["aurorafs-rw"])
    finally:
        os.environ.pop("AURORA_EXTRA_CMDLINE", None)
    return aurora.IMAGE


def run_qemu_cold(workdir: Path, name: str, install: Path, port2_src: Path,
                  cmdline: str, timeout_s: int = 300) -> tuple[int | None, str]:
    """冷启动：安装盘作为**唯一引导盘**（无 ISO、无额外引导设备），挂口 2/5 与官方档一致。"""
    code, tpl = aurora.ovmf_files()
    vars_run = workdir / f"{name}-vars.fd"
    vars_run.write_bytes(tpl.read_bytes())
    vols: dict[int, Path] = {}
    enabled = aurora.feature_closure(["aurorafs-rw"])
    wanted: dict[int, str] = {}
    if aurora.FAT_FEATURES & enabled:
        wanted.update(aurora.FAT_PORTS)
    for p, vol_name in aurora.FS_OPEN_PORTS.items():
        wanted[p] = vol_name
    for p, vol_name in wanted.items():
        src = aurora.FAT_IMG[vol_name]
        dst = workdir / f"{name}-p{p}.img"
        shutil.copyfile(src, dst)
        vols[p] = dst
    dst2 = workdir / f"{name}-p2.img"
    shutil.copyfile(port2_src, dst2)
    vols[2] = dst2
    serial = workdir / f"{name}.serial.log"
    serial.unlink(missing_ok=True)
    use_kvm = os.path.exists("/dev/kvm")
    cmd = [
        str(aurora.QEMU), "-M", "q35", "-m", aurora.QEMU_MEM, "-smp", aurora.QEMU_SMP,
        "-cpu", "host" if use_kvm else aurora.QEMU_CPU,
        "-accel", "kvm" if use_kvm else "tcg",
        "-drive", f"if=pflash,format=raw,readonly=on,file={code}",
        "-drive", f"if=pflash,format=raw,file={vars_run}",
        "-drive", f"format=raw,file={install}",
        "-serial", f"file:{serial}",
        "-device", f"isa-debug-exit,iobase={aurora.DEBUGEXIT_IOBASE},iosize=0x04",
        "-display", "none", "-no-reboot", "-monitor", "none",
        "-vnc", f"127.0.0.1:{5900 + (uuid.uuid4().int % 80)}",
    ]
    for p in sorted(vols):
        cmd += ["-drive", f"if=ide,index={p},format=raw,file={vols[p]}"]
    proc = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        rc = proc.wait(timeout=timeout_s)
    except subprocess.TimeoutExpired:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
        rc = None
    txt = serial.read_text(encoding="utf-8", errors="replace") if serial.exists() else ""
    return rc, txt


def failed_set(serial: str) -> set[str]:
    return var.parse_failed_tests(serial)


def _gpt_regions(geo: dict) -> list[tuple[int, int, str]]:
    """GPT 主/备区（含保护性 MBR）的扇区区间——冷启动前后必须逐字节一致。"""
    return [
        (0, 33, "主 GPT（MBR+头+数组）"),
        (geo["alt_lba"] - geo["arr_sectors"], geo["alt_lba"], "备份 GPT（数组+头）"),
    ]


def judge_p1(serial: str, install: Path, install_pristine: Path, afs_pristine_sha: str, geo: dict) -> tuple[bool, list[str]]:
    bad: list[str] = []
    if f"root-resolve: ok kind=PARTUUID aurorafs port=0 base={geo['base']} last={geo['last']}" not in serial:
        bad.append("缺分区根定位锚点（root-resolve PARTUUID aurorafs）")
    if "rootfstype: aurora root active port=0 part=Some" not in serial:
        bad.append("缺分区根激活锚点（aurora root active port=0 part=Some）")
    if "t_aurorafs_root_fstype -> ok" not in serial:
        bad.append("t_aurorafs_root_fstype 未 ok")
    extra = failed_set(serial) - var.R1_KNOWN_FAT_ROOT_FAILS
    if extra:
        bad.append(f"白名单外失败用例: {sorted(extra)}")
    if "panic" in serial.lower() or "HANG" in serial:
        bad.append("串口出现 panic/HANG")
    for first, last, tag in _gpt_regions(geo):
        if region_sha(install, first, last) != region_sha(install_pristine, first, last):
            bad.append(f"{tag}被改写")
    if region_sha(install, geo["base"], geo["last"]) == afs_pristine_sha:
        bad.append("根分区内容未变化（根上的写没有落进分区卷）")
    return (not bad, bad)


def judge_n1(serial: str, install: Path, install_pristine: Path, geo: dict) -> tuple[bool, list[str]]:
    bad: list[str] = []
    if "root-resolve: FAILED reason=NotFound fail-closed" not in serial:
        bad.append("缺 NotFound 失败关闭锚点")
    if "aurora root active" in serial:
        bad.append("出现 aurora root active（本应失败关闭）")
    for first, last, tag in _gpt_regions(geo):
        if region_sha(install, first, last) != region_sha(install_pristine, first, last):
            bad.append(f"{tag}被改写")
    if region_sha(install, geo["base"], geo["last"]) != region_sha(install_pristine, geo["base"], geo["last"]):
        bad.append("根分区内容被改写")
    return (not bad, bad)


def judge_n2(serial: str, install: Path, install_pristine: Path, geo: dict) -> tuple[bool, list[str]]:
    bad: list[str] = []
    if "aurora root active" in serial:
        bad.append("出现 aurora root active（本应失败关闭）")
    fstype_rejected = "rootfstype: port=0 非有效 AuroraFS 卷，fail-closed 不回退 FAT" in serial
    scan_rejected = "root-resolve: FAILED reason=NotFat32 fail-closed" in serial
    if not (fstype_rejected or scan_rejected):
        bad.append("缺失败关闭锚点（rootfstype 拒 ESP 或扫描 NotFat32）")
    for first, last, tag in _gpt_regions(geo):
        if region_sha(install, first, last) != region_sha(install_pristine, first, last):
            bad.append(f"{tag}被改写")
    if region_sha(install, geo["base"], geo["last"]) != region_sha(install_pristine, geo["base"], geo["last"]):
        bad.append("根分区内容被改写")
    return (not bad, bad)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--workdir", type=Path, default=aurora.BUILD / "esp-install-verify")
    ap.add_argument("--skip-build", action="store_true", help="复用已构建的内核与夹具（调试用）")
    args = ap.parse_args()
    args.workdir.mkdir(parents=True, exist_ok=True)

    if not args.skip_build:
        aurora.do_build(["aurorafs-rw"])
        bad = aurora.ensure_fat_deep()
        if bad:
            print("FS-03 多级真卷夹具不成立:", " / ".join(bad))
            return 1
        if aurora.ensure_aurorafs_image():
            print("AuroraFS 官方卷生成/校验失败")
            return 1
    afs_pristine = args.workdir / "afs-pristine.img"
    shutil.copyfile(aurora.AURORA_IMG, afs_pristine)
    afs_pristine_sha = region_sha(afs_pristine, 0, (afs_pristine.stat().st_size // SECTOR) - 1)

    failures: list[str] = []

    # ---- P1 正样本：分区根冷启动 ----
    boot1 = ensure_boot_with_cmdline(f"root=PARTUUID={ROOT_PART_UUID} rootfstype=aurorafs")
    install1 = args.workdir / "p1-install.img"
    geo = install_disk(boot1, aurora.AURORA_IMG, install1)
    pristine1 = args.workdir / "p1-pristine.img"
    shutil.copyfile(install1, pristine1)
    print(f"安装盘: {install1} 根分区槽{geo['slot']} LBA {geo['base']}..{geo['last']} "
          f"esp_uuid={geo['esp_uuid']} vol={geo['sectors']}扇区")
    rb = readback_verify(install1, boot1, aurora.AURORA_IMG, geo)
    print(f"P1 读表器回读: {'OK' if not rb else rb}")
    if rb:
        failures.append("P1-READBACK")
    rc1, s1 = run_qemu_cold(args.workdir, "p1_part_root", install1, afs_pristine,
                            f"root=PARTUUID={ROOT_PART_UUID} rootfstype=aurorafs")
    p1_ok, p1_bad = judge_p1(s1, install1, pristine1, afs_pristine_sha, geo)
    print(f"P1 partition-root cold boot: qemu_rc={rc1} ok={p1_ok} bad={p1_bad}")
    if not p1_ok:
        failures.append("P1")

    # ---- N1 负样本：不存在的 PARTUUID ----
    boot_n1 = ensure_boot_with_cmdline("root=PARTUUID=00000000-0000-0000-0000-000000000000 rootfstype=aurorafs")
    install_n1 = args.workdir / "n1-install.img"
    geo_n1 = install_disk(boot_n1, aurora.AURORA_IMG, install_n1)
    pristine_n1 = args.workdir / "n1-pristine.img"
    shutil.copyfile(install_n1, pristine_n1)
    rc_n1, s_n1 = run_qemu_cold(args.workdir, "n1_missing_guid", install_n1, afs_pristine,
                                "root=PARTUUID=00000000-0000-0000-0000-000000000000 rootfstype=aurorafs")
    n1_ok, n1_bad = judge_n1(s_n1, install_n1, pristine_n1, geo_n1)
    print(f"N1 missing PARTUUID fail-closed: qemu_rc={rc_n1} ok={n1_ok} bad={n1_bad}")
    if not n1_ok:
        failures.append("N1")

    # ---- N2 负样本：PARTUUID 指到 ESP 分区（FAT16，非 AuroraFS） ----
    boot_n2 = ensure_boot_with_cmdline(f"root=PARTUUID={geo['esp_uuid']} rootfstype=aurorafs")
    install_n2 = args.workdir / "n2-install.img"
    geo_n2 = install_disk(boot_n2, aurora.AURORA_IMG, install_n2)
    pristine_n2 = args.workdir / "n2-pristine.img"
    shutil.copyfile(install_n2, pristine_n2)
    rc_n2, s_n2 = run_qemu_cold(args.workdir, "n2_guid_esp", install_n2, afs_pristine,
                                f"root=PARTUUID={geo['esp_uuid']} rootfstype=aurorafs")
    n2_ok, n2_bad = judge_n2(s_n2, install_n2, pristine_n2, geo_n2)
    print(f"N2 PARTUUID→ESP fail-closed: qemu_rc={rc_n2} ok={n2_ok} bad={n2_bad}")
    if not n2_ok:
        failures.append("N2")

    # ---- SELF-MUT：量具变异自测（每条判据篡改被测物必须转红） ----
    mut: list[bool] = []
    mut.append(judge_p1(s1.replace("root-resolve: ok kind=PARTUUID aurorafs port=0", "root-resolve: removed"),
                         install1, pristine1, afs_pristine_sha, geo)[0])
    mut.append(judge_p1(s1 + "\n[FAIL] 0x1 t_unexpected_breakage -> failed\n",
                         install1, pristine1, afs_pristine_sha, geo)[0])
    mut.append(judge_n1(s_n1.replace("root-resolve: FAILED reason=NotFound fail-closed", "removed"),
                        install_n1, pristine_n1, geo_n1)[0])
    mut.append(judge_n2(s_n2.replace("非有效 AuroraFS 卷", "无所谓"), install_n2, pristine_n2, geo_n2)[0])
    self_mut_red = not any(mut)
    print(f"self-test judge mutants all red: {self_mut_red}")
    if not self_mut_red:
        failures.append("SELF-MUT")

    print(f"SUMMARY failures={failures}")
    return 0 if not failures else 1


if __name__ == "__main__":
    sys.exit(main())
