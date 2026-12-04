# ADR-317：TUF 链的盘上接线（六扇区格式 + `tuf-chain-gate` 档）

状态：**已采纳（2026-12-02）**。关联：ADR-316（TUF 链本身）、ADR-303（开发签名更新闸门）；BACKLOG §613。

## 1. 背景：ADR-316 做完了链，但它只在宿主测试里跑

ADR-316 的 `verify_chain()` 有 11 个测试、5 条变异证红。但**没有任何内核代码调用它** ——
内核 `update_gate.rs` 还在用旧的 `verify_boot_candidate()`，那条路只读一个 256 字节记录，
没有四层角色、没有吊销表。

本片补的就是这段接线，以及它需要的**盘上格式**。

## 2. 决策一：一层一扇区，不打包

```text
LBA 264200       256 字节更新记录（ADR-303 已有，不动）
LBA 264201  root
LBA 264202  targets
LBA 264203  snapshot
LBA 264204  timestamp
LBA 264205  授权表
LBA 264206  吊销表
```

**为什么一层一扇区**：任何一层的更新都不该重写其他层。
root 一年换一次、timestamp 可能一天换一次 —— 放进同一个扇区，
每次刷 timestamp 都要重写 root，**等于把离线保管的 root key 拉回在线**，
那正好废掉了 TUF 分层唯一的收益。

## 3. 决策二：新特性 `tuf-chain-gate` 隔离，不动已验过的路径

`aurorafs` 档的拒启路径（ADR-303）已经有 117 行判定表在跑。本片**不碰它**：

- `tuf-chain-gate` 是独立特性，不蕴含 `aurorafs`；
- `mod update_gate;` 的门控从 `#[cfg(feature = "aurorafs")]` 放宽到 `any(aurorafs, tuf-chain-gate)`；
- 引导路径里 `verify_tuf_chain()` 包在 `#[cfg(feature = "tuf-chain-gate")]` 里，
  `aurorafs` 档的行为**一个字节都不变**。

这条隔离是有代价的教训：ADR-303 初版因为新增独立 Cargo 特性改了 `-C metadata`，
导致无关档的 `t_ahci_recovery` 连续两次失败。所以本片的三档构建必须各自验过。

## 4. 扇区格式

层扇区（512 字节）：

```text
0..8    magic "AURORATF"
8..10   版本 1
10..12  长度 512
12      role (1=root 2=targets 3=snapshot 4=timestamp)
13..16  保留（必须 0）
16..24  version (u64)
24..40  signer key id (16)
40..72  payload digest (32)
72..104 **pk_anchor**（签名者公钥的 SHA-256，32）
104..508 保留（必须 0）
508..512 crc32c
```

**2026-12-04 更正**：上表 72..104 曾写作 `signature (32)`，与代码不符 ——
`encode_layer` 写的是 `layer.pk_anchor`（`tuf.rs:383-384`），**签名本体一个字节都不在扇区里**。
真实 Lamport 签名是 256×32 = **8192 字节 = 16 扇区**，装不进这一个扇区，
所以 `verify_chain` 做的是结构校验（哈希链 + 版本单调 + 授权/吊销），
**不是**真实验签（ADR-319 §6 未决 1）。

**空间账（2026-12-04 复算）**：盘上并不紧张 —— `disk_sectors = 524288`（256 MiB），
TUF 六扇区占 `264201..264206` 之后**仍空 260081 扇区 = 127 MiB**。
「一层 17 扇区 × 4 层 + 授权 + 吊销 = 70 扇区」完全放得下（之后仍剩 260011）。
所以本片缺的**不是空间，是格式裁决**（A 一层 17 扇区 / B 再加公钥上盘 / C 只改名字），
详见 `docs/KNOWN-LIMITATIONS.md` §1.4。

授权表扇区：`AURORATA` + version + count + 4×key id。
吊销表扇区：`AURORATR` + count + 4×key id。

三个解码器都**先验校验和再解释字段**，且保留区必须全零 —— 顺序不能反：
先解释再验校验和，等于拿未验证的字节去索引切片。

## 5. 读数

- `cargo test -p host-aurorafs`：**110 passed**（ADR-316 的 103 + 本片新增 7）。
- 其中 `python_generated_sectors_decode_identically` 是**第二台仪器**：
  Python 独立生成六个扇区（`crates/host-aurorafs/fixtures/tuf-sectors.bin`），
  Rust 解码后必须得到同一条链。两台实现各自算 crc32c 与摘要，不互相抄。
- 三档构建全通过：default / `tuf-chain-gate` / `aurorafs`。
- `run-20588`（`tuf-chain-gate` 档，盘上没有链）：`tuf-gate: error=Sector(Magic)` ⇒
  `update-gate: 拒绝 reason=tuf-chain` ⇒ **BOOT-INVALID(37)**。
  这正是要的行为：**没有链就拒绝，不是静默通过**。

## 6. 负样本：两条**第一版没咬**的判据

这是本片最值得记的部分。首轮三个变异里，**两个变绿了**：

| 变异 | 首轮结果 | 原因 |
|---|---|---|
| M2 扇区不验保留区 | **仍绿** | 改保留区必然改校验和，校验和先抓到它 —— 保留区检查**没有独立测试** |
| M3 授权表不验计数上限 | **仍绿** | 没有测试构造过 `count > MAX` 的扇区 |

补了两个测试之后两条都精确变红：

- `reserved_region_is_checked_independently_of_checksum`：**先重算校验和再解码**，
  这样只有保留区检查能抓到它。第一版之所以测不到，就是因为没重算校验和。
- `auth_count_above_limit_is_rejected_not_panicking`：构造 `count = MAX+1` 的扇区，
  要求返回 `Count` 而**不是切片越界 panic**。

**这条教训**：「判据在代码里」不等于「判据可证伪」。一个检查被前一道检查挡住，
就永远测不到 —— 而它看起来是绿的。

## 7. 没做的

- **仍不是密码学**：`placeholder_sign()` 是 crc32c 混合（ADR-316 §6.1）。
- **没有生成器进仓库**：夹具 `fixtures/tuf-sectors.bin` 是一次性 Python 生成的，
  生成脚本没提交（避免引入一个只在做夹具时用一次的脚本）。重生成需要照 ADR 重写。
- **没有 key 轮换流程**：root 换钥、吊销后重签的运维流程未定义。
- 真机未验证（真机 0/51）。

## 8. 未决

1. 真实密码学：复用 `security/sign.rs` 还是一次性签名方案（ADR-033）。
2. root 轮换的双签过渡（old root + new root 同时签）。
3. 夹具生成脚本是否入库（当前不入库，代价是重生成要照文档重写）。
