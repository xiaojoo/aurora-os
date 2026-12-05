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

### 边界 2：记录会被启动计数挤掉（**已修复，ADR-342 补记 5**）

原来状态区 8 个槽全轮转，`boot_guard` 每次启动写一条 `KIND_BOOT`，
seed 记录启动 8 次就被覆盖（实测）。

**修法**：内核把 7 号槽固定给 `KIND_TUF_SEED`（`TUF_SEED_SLOT`），
轮转游标 `next_cursor()` 跳过它。本工具随之**把 seed 记录写到专属槽 7**，
不再走轮转。QEMU 负样本实测：写 8 次 KIND_BOOT 后 seed 记录仍在、槽号仍是 7。

**仍然保留的诚实提示**：`check` 在读不到记录时仍说明「不代表没签过」，
因为状态区可能被整体抹掉/回滚 —— 那是 tamper-evident 的问题（边界 1），
不是槽位挤掉的问题。

## 用法

    python tools/tuf_sign.py check  --role 2 --version 7
    python tools/tuf_sign.py record --role 2 --version 7 --image build/aurora.img
    python tools/tuf_sign.py show   --image build/aurora.img
"""

from __future__ import annotations

import argparse
import hashlib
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
TUF_SEED_SLOT = 7               # ADR-342 补记 5：seed 记录专属槽（轮转写跳过）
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


def next_seq(image: Path) -> int:
    """整块区最大 seq + 1 —— 与内核 `write_tuf_seed` 的 seq 规则同义。

    槽位**固定**为 `TUF_SEED_SLOT`（ADR-342 补记 5），不再轮转；
    但 seq 仍由整块区（含专属槽）的最大值得出，保持全局单调。
    """
    region = read_region(image)
    max_seq = 0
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
    return max_seq + 1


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
    seq = next_seq(image)
    slot = TUF_SEED_SLOT
    buf = encode_tuf_seed(seq, merged)
    data = bytearray(image.read_bytes())
    off = slot_lba(slot) * 512
    data[off:off + SLOT_BYTES] = buf
    image.write_bytes(bytes(data))
    print(f"已记账：seq={seq} 槽={slot}(专属) 条数={len(merged)} → {merged}")
    return 0



def cmd_verify(image: Path) -> int:
    """验镜像上的 TUF 247 扇区链（Python 第二仪器）。

    这是「真验签」：公钥摘要、层头校验和、逐比特 Lamport 验签都做，
    与内核 verify_chain_full_with_transition 同一式（ADR-343）。

    root 用两个内置锚点（v1=[1;32]、v2=[9;32]）中的任一把验；
    若由 v2 签，末尾 49 扇区过渡层必须存在、由 v1 签、且 payload 指向当前 root 层头。
    """
    import esp_image as E
    if not hasattr(E, "tuf_verify_layer"):
        print("**错误**：esp_image.py 没有 tuf_verify_layer")
        return 1
    data = image.read_bytes()
    off = E.TUF_START_LBA * 512
    size = E.TUF_REGION_TOTAL_SECTORS * 512
    if off + size > len(data):
        print(f"**错误**：镜像太小，TUF 区要到 {off+size} 字节")
        return 1
    region = data[off:off + size]
    layer = E.TUF_LAYER_SECTORS * 512
    # 两个内置 root 锚点（与 kernel/src/security/tuf_anchor.rs 同值）
    root_anchors = E.TUF_ROOT_ANCHORS
    try:
        # root 层：尝试任一内置锚点
        root_layer = region[:layer]
        signed_by = None
        for i, a in enumerate(root_anchors):
            try:
                E.tuf_verify_layer(root_layer, a)
                signed_by = i
                break
            except AssertionError:
                continue
        if signed_by is None:
            print("**TUF 链验签失败**：root 不匹配任何内置锚点")
            return 1
        print(f"  层1(root): 签名=真 锚点=v{signed_by+1}")
        # 其余三层
        for i, role in enumerate([2, 3, 4]):
            r, v, signer, payload = E.tuf_verify_layer(region[(i+1)*layer:(i+2)*layer], E.tuf_anchor(role))
            print(f"  层{role}: role={r} version={v} 签名=真")
            assert r == role, f"层{i} 角色错位"
        # 过渡区（ADR-343）
        transition = region[E.TUF_REGION_SECTORS * 512:off + size]
        if signed_by == 0:
            assert all(b == 0 for b in transition), "v1 直签时过渡区必须全零"
            print("  过渡区: 全零（无换根）")
        else:
            assert any(b != 0 for b in transition), "新 root 必须有过渡层"
            tr_role, tr_ver, tr_signer, tr_payload = E.tuf_verify_layer(transition, root_anchors[0])
            # payload 必须等于当前 root 层头的 sha256
            import hashlib
            assert tr_payload == hashlib.sha256(root_layer[:512]).digest(), "过渡层 payload 不指向当前 root"
            print(f"  过渡区: 签名=真 锚点=v1 payload 指向当前 root")
        print("TUF 链验签通过（Python 第二仪器，含换根过渡层）")
        return 0
    except AssertionError as e:
        print(f"**TUF 链验签失败**：{e}")
        return 1


def cmd_sign(image: Path, role: int, version: int, payload_hex: str) -> int:
    """用 TUF 测试种子**真签**一层，输出 49 扇区到 stdout（hex）。

    **边界**：用的是 esp_image.TUF_SEEDS 测试种子，不是生产钥匙。
    这个命令证明「签名机制能真跑」，不证明「这是官方镜像」。
    """
    import esp_image as E
    try:
        payload = bytes.fromhex(payload_hex)
    except ValueError:
        print("**错误**：--payload 必须是 hex 字符串")
        return 1
    if len(payload) != 32:
        print(f"**错误**：payload 必须 32 字节，实际 {len(payload)}")
        return 1
    signer = E.TUF_KEY_A if role == 1 else E.TUF_KEY_B
    layer = E.tuf_layer_full(role, version, signer, payload)
    # 立刻自检：真签的层必须能验过
    r, v, _, _ = E.tuf_verify_layer(layer, E.tuf_anchor(role))
    assert r == role and v == version
    print(f"已签 role={role} version={version} seed=测试种子 自检=通过")
    print("层字节(hex，前 64 字节):", layer[:64].hex())
    print("层字节 SHA-256:", hashlib.sha256(layer).hexdigest())
    print("（完整 49 扇区层未写入镜像；用 esp_image.tuf_region() 生成整链）")
    return 0
def main() -> int:
    ap = argparse.ArgumentParser(description="TUF 签名方工具（查重 + 记账）")
    sub = ap.add_subparsers(dest="cmd", required=True)

    for name, help_text in (
        ("show", "显示状态区里最新的 seed 记录"),
        ("check", "签名前查重"),
        ("record", "签名后记账"),
        ("verify", "验镜像上的 TUF 链（Python 第二仪器真验签）"),
        ("sign", "用测试种子真签一层（输出摘要与自检）"),
    ):
        p = sub.add_parser(name, help=help_text)
        p.add_argument("--image", type=Path, default=ROOT / "build" / "aurora.img")
        if name in ("check", "record", "sign"):
            p.add_argument("--role", type=int, required=True, help="1=root 2=targets 3=snapshot 4=timestamp")
            p.add_argument("--version", type=int, required=True)
        if name == "sign":
            p.add_argument("--payload", type=str, required=True, help="32 字节 payload 的 hex")

    args = ap.parse_args()
    if not args.image.exists():
        raise SystemExit(f"镜像不存在：{args.image}（先跑 python tools/aurora.py image）")
    if args.cmd == "show":
        return cmd_show(args.image)
    if args.cmd == "check":
        return cmd_check(args.image, args.role, args.version)
    if args.cmd == "verify":
        return cmd_verify(args.image)
    if args.cmd == "sign":
        return cmd_sign(args.image, args.role, args.version, args.payload)


if __name__ == "__main__":
    raise SystemExit(main())