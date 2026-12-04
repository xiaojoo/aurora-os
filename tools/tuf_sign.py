#!/usr/bin/env python3
"""TUF 签名方工具（ADR-342 决策 4 的落地：把 KIND_TUF_SEED 这一格真正用起来）。

## 这个工具做什么

1. **签名前查重**：读盘上的 TUF seed 记录区，确认「本轮要签的 (role, version)」
   没有以**不同消息**签过。Lamport 是一次性签名 —— 同一把 seed 签两条不同消息
   就泄露一半密钥。
2. **签名后记账**：把本轮用掉的 (role, version) 写回状态区，供下次启动与下次签名查重。

## 为什么查重必须在这里而不是内核

内核只**验签**，它看不到 seed。ADR-342 补记 3 实测过：若让内核记「验过哪些 version」，
同一份镜像每次启动的 (role, version) 相同 ⇒ 第二次启动就被判成「重复用 seed」⇒
**这台机器只能启动一次**。泄露发生在签名方，记账也必须在签名方。

## 诚实边界（写在这里，不藏）

### 边界 1：状态区不是 tamper-evident 存储

状态区是**普通扇区**。攻击者能回滚它 ⇒
本工具只防「自己犯蠢重复签」，**防不住主动攻击者回滚**。
真正要防回滚需要不可回退存储（TPM NV / eFuse / 远程证明），那是 ADR-011 的范围。

### 边界 2：记录会被启动计数挤掉（**已知缺陷，未解决**）

状态区是 8 个槽轮转，而 `boot_guard` **每次启动都写一条 `KIND_BOOT`**。
本工具写的 `KIND_TUF_SEED` 也在这 8 个槽里 ⇒ **启动 8 次之后就被覆盖**。

实测（2026-12-05）：槽 0/1 是 boot 的 seq 1/2，槽 2 是 seed 的 seq 3；
再写 8 次 boot（seq 4..11）后，第 8 次落在槽 2 ⇒ `latest_seed_record` 返回 `None`。

**后果**：机器启动 8 次之后，`check` 会报「无记录」并放行重复的 version。

**本工具对此的处理**：`check` 在读不到记录时**明确提示这条边界**，
不假装「没记录 = 没签过」。真正的修法要改内核槽位分配（见 ADR-342 未决 5），
不是工具能绕过的。

## 用法

    python tools/tuf_sign.py check  --role 2 --version 7
    python tools/tuf_sign.py record --role 2 --version 7 --image build/aurora.img
    python tools/tuf_sign.py show   --image build/aurora.img
"""

from __future__ import annotations

import argparse
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools"))

import esp_image as E  # noqa: E402  （复用同一份盘几何常量，不另抄一遍）

# ---- 状态区槽格式（与 kernel/src/diag/state_store.rs 逐字对账）----
# 这些常量**必须**与内核同名常量同值；`check-tuf-seed-tool` 门禁逐项对账。
SLOT_BYTES = 512
N_SLOTS = 8
MAGIC = 0x4253_5541          # 'A' 'U' 'S' 'B'
VERSION_V1 = 1
HDR = 24
PAYLOAD = 28
KIND_TUF_SEED = 10
MAX_TUF_SEED_RECORDS = 3
FNV_OFFSET = 0xCBF2_9CE4_8422_2325
FNV_PRIME = 0x0000_0100_0000_01B3

STATE_START_LBA = E.STATE_START_LBA


def fnv1a64(data: bytes) -> int:
    """与内核 `ahci::fnv1a64` 同一式（FNV-1a，64 位）。"""
    h = FNV_OFFSET
    for b in data:
        h = ((h ^ b) * FNV_PRIME) & 0xFFFF_FFFF_FFFF_FFFF
    return h


def slot_lba(slot: int) -> int:
    return STATE_START_LBA + slot


def encode_tuf_seed(seq: int, recs: list[tuple[int, int]]) -> bytes:
    """与内核 `state_store::encode_tuf_seed` 同一式。

    recs 是 [(role, version), ...]，最多 MAX_TUF_SEED_RECORDS 条。
    version 必须 < 2^32（这一格复用 V1 的 28 字节正文，只有 u32 槽位）。
    """
    assert len(recs) <= MAX_TUF_SEED_RECORDS, f"最多 {MAX_TUF_SEED_RECORDS} 条，给了 {len(recs)}"
    for role, version in recs:
        assert 0 <= role <= 255, f"role 越界：{role}"
        assert 0 <= version <= 0xFFFF_FFFF, f"version 越界（必须 < 2^32）：{version}"

    # BootState 六个字段的映射（与内核 encode_tuf_seed 的注释逐条对应）
    failed_boots = len(recs)
    good_slot = recs[0][0] if len(recs) >= 1 else 0
    bad_slot = recs[0][1] if len(recs) >= 1 else 0
    last_vector = recs[1][0] if len(recs) >= 2 else 0
    last_cpu = recs[1][1] if len(recs) >= 2 else 0
    last_rip = ((recs[2][0] << 32) | recs[2][1]) if len(recs) >= 3 else 0

    buf = bytearray(SLOT_BYTES)
    buf[0:4] = PAYLOAD.to_bytes(4, "little")
    buf[4:8] = MAGIC.to_bytes(4, "little")
    buf[8:12] = VERSION_V1.to_bytes(4, "little")
    buf[12:16] = KIND_TUF_SEED.to_bytes(4, "little")
    buf[16:24] = seq.to_bytes(8, "little")
    buf[HDR:HDR + 4] = failed_boots.to_bytes(4, "little")
    buf[HDR + 4:HDR + 8] = good_slot.to_bytes(4, "little")
    buf[HDR + 8:HDR + 12] = bad_slot.to_bytes(4, "little")
    buf[HDR + 12:HDR + 16] = last_vector.to_bytes(4, "little")
    buf[HDR + 16:HDR + 20] = last_cpu.to_bytes(4, "little")
    buf[HDR + 20:HDR + 28] = last_rip.to_bytes(8, "little")
    used = HDR + PAYLOAD
    buf[used:used + 8] = fnv1a64(bytes(buf[:used])).to_bytes(8, "little")
    return bytes(buf)


def decode_tuf_seed(buf: bytes) -> tuple[int, list[tuple[int, int]]] | None:
    """解一条槽；不是合法 KIND_TUF_SEED 记录就返回 None（与内核「读不到就是读不到」同义）。"""
    if len(buf) != SLOT_BYTES:
        return None
    size = int.from_bytes(buf[0:4], "little")
    if int.from_bytes(buf[4:8], "little") != MAGIC:
        return None
    if int.from_bytes(buf[8:12], "little") != VERSION_V1:
        return None
    if int.from_bytes(buf[12:16], "little") != KIND_TUF_SEED:
        return None
    if size == 0 or size > SLOT_BYTES - HDR - 8:
        return None
    used = HDR + size
    if int.from_bytes(buf[used:used + 8], "little") != fnv1a64(buf[:used]):
        return None
    seq = int.from_bytes(buf[16:24], "little")
    n = int.from_bytes(buf[HDR:HDR + 4], "little")
    if n > MAX_TUF_SEED_RECORDS:
        return None
    g = lambda off: int.from_bytes(buf[HDR + off:HDR + off + 4], "little")  # noqa: E731
    recs: list[tuple[int, int]] = []
    if n >= 1:
        recs.append((g(4), g(8)))
    if n >= 2:
        recs.append((g(12), g(16)))
    if n >= 3:
        rip = int.from_bytes(buf[HDR + 20:HDR + 28], "little")
        recs.append(((rip >> 32) & 0xFF, rip & 0xFFFF_FFFF))
    return seq, recs

def read_region(image: Path) -> bytes:
    """读整个状态区（8 个槽 = 4 KiB）。"""
    data = image.read_bytes()
    off = STATE_START_LBA * 512
    end = off + N_SLOTS * SLOT_BYTES
    if end > len(data):
        raise SystemExit(f"镜像太小：状态区要到 {end} 字节，镜像只有 {len(data)}")
    return data[off:end]


def latest_seed_record(image: Path) -> tuple[int, int, list[tuple[int, int]]] | None:
    """扫描整块区，返回 seq 最大的那条 KIND_TUF_SEED。没有就返回 None。

    **扫全部槽而不是只看一个**：槽位是轮转的，最新那条可能在任意槽。
    """
    region = read_region(image)
    best: tuple[int, int, list[tuple[int, int]]] | None = None
    for slot in range(N_SLOTS):
        chunk = region[slot * SLOT_BYTES:(slot + 1) * SLOT_BYTES]
        got = decode_tuf_seed(chunk)
        if got is None:
            continue
        seq, recs = got
        if best is None or seq > best[0]:
            best = (seq, slot, recs)
    return best


def next_seq_and_slot(image: Path) -> tuple[int, int]:
    """整块区最大 seq + 1，槽位轮转 —— 与内核 `next_cursor()` 同义。

    内核的 `next_cursor` 用 `scan(KIND_BOOT).any` 取「整块区最新」，
    这里为了不依赖 KIND_BOOT 的具体解码，扫**所有**能解的槽取最大 seq。
    两者在「seq 由整块区共享」这条规则下等价。
    """
    region = read_region(image)
    max_seq = 0
    max_slot = -1
    for slot in range(N_SLOTS):
        chunk = region[slot * SLOT_BYTES:(slot + 1) * SLOT_BYTES]
        size = int.from_bytes(chunk[0:4], "little")
        if int.from_bytes(chunk[4:8], "little") != MAGIC:
            continue
        if size == 0 or size > SLOT_BYTES - HDR - 8:
            continue
        used = HDR + size
        if int.from_bytes(chunk[used:used + 8], "little") != fnv1a64(chunk[:used]):
            continue
        seq = int.from_bytes(chunk[16:24], "little")
        if seq > max_seq:
            max_seq = seq
            max_slot = slot
    if max_slot < 0:
        return 1, 0
    return max_seq + 1, (max_slot + 1) % N_SLOTS


def cmd_show(image: Path) -> int:
    got = latest_seed_record(image)
    if got is None:
        print("状态区里没有 TUF seed 记录（全新镜像，或从没签过）")
        return 0
    seq, slot, recs = got
    print(f"最新一条：seq={seq} 槽={slot} 条数={len(recs)}")
    names = {1: "root", 2: "targets", 3: "snapshot", 4: "timestamp"}
    for role, version in recs:
        print(f"  role={role}({names.get(role, '?')}) version={version}")
    return 0


def cmd_check(image: Path, role: int, version: int) -> int:
    """签名**之前**查重：这个 (role, version) 是不是已经签过？

    注意判据是 (role, version) 而**不是**消息摘要 —— 因为 version 进了
    `tuf_role_message`，所以「同 role 同 version」等价于「同一条消息」。
    同一条消息签两次**不泄露**（释放的是同一批原像），所以这里只警告不拒绝；
    真正该拒绝的是「同 role 同 version 但内容不同」，而那在签名侧不可能发生
    （version 决定消息）。所以：**已存在 ⇒ 警告，建议换 version**。
    """
    got = latest_seed_record(image)
    if got is None:
        print(f"（状态区无记录，(role={role}, version={version}) 视为新的）")
        # **必须提示边界**：无记录有两种可能 ——「真没签过」或「记录被启动计数挤掉了」。
        # 后者是已知缺陷（见模块 docstring 边界 2），这里不许假装「没记录 = 没签过」。
        print()
        print("**注意**：状态区 8 个槽轮转，boot_guard 每次启动写一条 KIND_BOOT ⇒")
        print("  本记录**启动 8 次后会被覆盖**。若这台机器启动过多次，「无记录」")
        print("  不代表没签过。已知缺陷，未解决（ADR-342 未决 5）。")
        return 0
    _, _, recs = got
    if (role, version) in recs:
        print(f"**警告**：(role={role}, version={version}) 已在状态区里。")
        print("  同一条消息重签不泄露，但**换一个 version 才是对的** ——")
        print("  若你想签的是不同内容，复用同一 version 会让两版镜像的 role_message 相同，")
        print("  那等于「两份不同内容用了同一条消息」，验签方无法区分。")
        return 2
    print(f"OK：(role={role}, version={version}) 未记录过")
    return 0


def cmd_record(image: Path, role: int, version: int) -> int:
    """签名**之后**记账：把 (role, version) 写回状态区。

    保留最近的 MAX_TUF_SEED_RECORDS 条（旧的挤掉）。
    **写前先读**：写失败时盘上保持原样（内核也是这个语义）。
    """
    got = latest_seed_record(image)
    history = got[2] if got else []
    if (role, version) in history:
        print(f"已记录过 (role={role}, version={version})，不重复写")
        return 0
    merged = (history + [(role, version)])[-MAX_TUF_SEED_RECORDS:]
    seq, slot = next_seq_and_slot(image)
    buf = encode_tuf_seed(seq, merged)
    data = bytearray(image.read_bytes())
    off = slot_lba(slot) * 512
    data[off:off + SLOT_BYTES] = buf
    image.write_bytes(bytes(data))
    print(f"已记账：seq={seq} 槽={slot} 条数={len(merged)} → {merged}")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description="TUF 签名方工具（查重 + 记账）")
    sub = ap.add_subparsers(dest="cmd", required=True)

    for name, help_text in (
        ("show", "显示状态区里最新的 seed 记录"),
        ("check", "签名前查重"),
        ("record", "签名后记账"),
    ):
        p = sub.add_parser(name, help=help_text)
        p.add_argument("--image", type=Path, default=ROOT / "build" / "aurora.img")
        if name != "show":
            p.add_argument("--role", type=int, required=True, help="1=root 2=targets 3=snapshot 4=timestamp")
            p.add_argument("--version", type=int, required=True)

    args = ap.parse_args()
    if not args.image.exists():
        raise SystemExit(f"镜像不存在：{args.image}（先跑 python tools/aurora.py image）")
    if args.cmd == "show":
        return cmd_show(args.image)
    if args.cmd == "check":
        return cmd_check(args.image, args.role, args.version)
    return cmd_record(args.image, args.role, args.version)


if __name__ == "__main__":
    raise SystemExit(main())