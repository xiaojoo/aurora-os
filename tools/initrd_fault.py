"""s2-initrd 的宿主机侧注入（ADR-337）。

与 `FAT_HOST_FAULTS` 同一条纪律：**不是 cargo 特性**。特性名会进 `-C metadata`，
改掉 crate disambiguator ⇒ 符号哈希与链接布局跟着变，负样本就不再是「正向那一跑的
同一个 ELF」。所以这里改的是**镜像里那份 cpio 字节**，构建产物一个字节不动。

两条注入各自对准一种内核必须能分辨的坏形状：
  * `bad-magic` —— 首字节不是 octal 的 0 ⇒ 解析器必须报 `BadMagic`，
    而不是「跳过坏头继续找下一条」（那会把它读成空根，看起来像「挂上了但没文件」）。
  * `drop-init` —— 结构完全合法、只是**没有 /init** ⇒ 这不是「包坏了」，
    而是「包是好的但缺关键文件」；内核必须当场拒启，而不是跑一个空 init。

两条一起才证明「拒启」不是只看了一个条件。
"""

from __future__ import annotations

import importlib.util
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
INITRD_MODULE = ROOT / "kernel" / "fixtures" / "initramfs-product.cpio"


def _build_without_init() -> bytes:
    """用**同一个** cpio 编码器重造一份不含 init 的镜像（只少一条记录）。

    复用 `make_initramfs` 的 `record()`，不另写一份编码器：两份编码器就是两台仪器，
    而这里要证的是内核的解析，不是编码器之间一致。
    """
    spec = importlib.util.spec_from_file_location("mkinitrd", ROOT / "tools" / "make_initramfs.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    # **要用产品那套记录**（`make_initramfs.py --product` 在 `main()` 里现拼的那六条），
    # 不是模块级的 `RECORDS`（那是 probe 那套，init 只有 12 字节）。
    # 用错那一套的话，负样本拷问的是「一个 1 KiB 的 probe 包」，
    # 而正向跑用的是 149 KiB 的产品包 —— 两者根本不是同一个被测量。
    init = (ROOT / "kernel" / "fixtures" / "shell.elf").read_bytes()
    records = [
        ("init", 0o100755, init),
        ("etc", 0o040755, b""),
        ("etc/config", 0o100644, b"mode=product\n"),
        ("dir", 0o040755, b""),
        ("dir/file", 0o100644, bytes(range(64))),
        ("link", 0o120777, b"init"),
    ]
    records = [r for r in records if r[0] != "init"]
    image = b"".join(mod.record(i + 1, *item) for i, item in enumerate(records))
    image += mod.record(len(records) + 1, "TRAILER!!!", 0, b"")
    pad = (-len(image)) % 512
    return image + b"\0" * pad


def apply(kind: str) -> list[str]:
    """改坏模块字节；返回问题列表（空 = 注入成立）。**写后复验**，不「算完就当写对了」。"""
    if not INITRD_MODULE.exists():
        return [f"模块源不在位：{INITRD_MODULE}"]
    if kind == "bad-magic":
        data = bytearray(INITRD_MODULE.read_bytes())
        if len(data) < 8:
            return ["cpio 太短，改不动首字节"]
        data[0] = ord("X")
        INITRD_MODULE.write_bytes(bytes(data))
        return [] if INITRD_MODULE.read_bytes()[0] == ord("X") else ["写后读回不符"]
    if kind == "drop-init":
        image = _build_without_init()
        INITRD_MODULE.write_bytes(image)
        if INITRD_MODULE.read_bytes() != image:
            return ["写后读回不符"]
        return []
    return [f"不认识的 initrd 注入：{kind}"]


def drop_init_has_no_init(image: bytes) -> bool:
    """第二台仪器：按 newc 记录逐个走名字，确认这份镜像里**真的没有** init。

    **不能用 `b"init" in image`**：`/etc/config` 的内容与别的名字里都可能出现这四个字母。
    逐条解析名字才是「有没有这条记录」的判据。
    """
    off = 0
    while off + 110 <= len(image):
        if image[off:off + 6] != b"070701":
            return False
        def hex8(at: int) -> int:
            return int(image[off + 6 + at * 8: off + 14 + at * 8], 16)
        size = hex8(6)
        namesize = hex8(11)
        name_start = off + 110
        name = image[name_start:name_start + namesize - 1]
        if name == b"TRAILER!!!":
            return True
        if name == b"init":
            return False
        data_start = (name_start + namesize + 3) & ~3
        off = (data_start + size + 3) & ~3
    return False
