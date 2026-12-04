# ADR-340：TUF 链的盘上布局「方案 A」—— 一层 49 扇区，签名与公钥都上盘

状态：提议（2026-12-05，ADR-317/319 未决 1 的落地；使用者裁定「方案 A」）
关联：ADR-317（六扇区盘上接线）、ADR-319（TUF 真实密码学）、ADR-033（Lamport 一次性签名）、
ADR-011（可信持久存储）、ADR-044（环内边棘轮）；判定表 124 行；`check` 29 道。

> 写作纪律：已采纳 ADR 与有测试证据的事实优先于本文的目标设计。每条结论标「实测」或「推断」。

## 背景

ADR-319 §6 未决 1 写着：「盘上布局必须重做：一层签名 8 KiB 装不进一个扇区。」
2026-12-04 复算后更正了那句话的**措辞**（`docs/KNOWN-LIMITATIONS.md` §1.4）：
盘上**根本不紧张** —— `disk_sectors = 524288`（256 MiB），TUF 六扇区占 `264201..264206`，
之后空余 260,081 扇区 = 127 MiB。**缺的是格式裁决，不是空间。**

使用者 2026-12-04 裁定：**选方案 A**（一层 17 扇区、公钥不上盘）。

### 实施时发现方案 A 的两个前提不成立（实测）

**问题 1：LBA 撞车。** 原 `TUF_START_LBA = UPDATE_START_LBA + 1 = 264201`，
而 `PKG_START_LBA = 264208`、签名包占 113 扇区（`264208..264320`）。
TUF 区只有 `264201..264207` 这 **7 个扇区**，方案 A 要 70（或 198）⇒ **必然覆盖签名包**。

**问题 2：「公钥不上盘」在真实验签下不成立。** 方案 A 原写「公钥不上盘」，
但 Lamport 验签需要**整张公钥**（512×32 = 16 KiB），而内核只嵌 `pk_anchor`（32 字节摘要）。
光有摘要验不了签名。两种走法都不行：

- 公钥与锚点**都**上盘 ⇒ 自指：攻击者换公钥 + 换锚点 + 换签名，三样一起换就全能过；
- 公钥嵌内核 ⇒ 4×16 KiB = 64 KiB 进 `.rodata`，且等于「编译期信任四把钥匙」，轮换失去意义。

**那句「公钥不上盘」只在旧占位实现下成立** —— 那时 `pk_anchor` 顶替了签名的位置，
而验签根本没做（`verify_chain` 只做结构校验）。

## 决策

### 决策 1：一层 = 层头 1 + 签名 16 + 公钥 32 = **49 扇区**

```text
[0..512)        层头（与 ADR-317 的 encode_layer 同字节）
[512..8704)     Lamport 签名 8192 字节 = 16 扇区
[8704..25088)   Lamport 公钥 16384 字节 = 32 扇区
```

四层 196 扇区 + 授权表 1 + 吊销表 1 = **198 扇区 = 101,376 字节**。

**为什么公钥必须上盘**：见背景问题 2。**为什么锚点必须嵌内核**：
否则就是自指。这个组合（锚点内置、公钥随层交付）与 ADR-033 的签包**同一条纪律**：
先核 `sha256(pk) == anchor`，再逐比特验原像。

### 决策 2：TUF 区挪到签名包**之后**

```rust
pub const TUF_START_LBA: u64 = sign::PKG_START_LBA + sign::PKG_SECTORS as u64;
// = 264208 + 113 = 264321
```

占 `264321..264518`，备份 GPT 从 524254 起，**余量 259,735 扇区**。
这是唯一既不覆盖签名包、也不覆盖状态区/ESP 卷/备份 GPT 的位置。

### 决策 3：验证顺序是「结构 → 锚点 → 逐比特」

```
1. decode_layer_full 拆三段；层头走 decode_layer（保留区、校验和照验）
2. verify_chain（**同一份代码**）跑结构判据：角色顺序、版本单调、授权、吊销
3. 逐层 verify_layer_signature：sha256(盘上公钥) == 内核锚点 → 逐比特验原像
```

**结构在前**：结构不过就不必烧 256 次哈希。
**结构判据不复制**：`verify_chain_full` 直接调 `verify_chain`，
所以真实链不会因为「多验了签名」而少验一项结构。

### 决策 4：缓冲放静态区，不放栈

198 扇区 = 101,376 字节，远超 `LARGE_MAX = 2048`，也远超内核栈（`STACK_PAGES = 4` = 16,384）。
按容量开栈数组会把栈打穿 —— AGENTS.md 的「栈数组不许跟容量走」那条纪律。
所以用 `static TufRegionCell(UnsafeCell<[u8; 101376]>)`，与 `main.rs` 的 `BOOT_PKG_BUF` 同一手法，
并在 `unsafe-whitelist.toml` 登记 2 处 U4。

## 备选方案

- **维持方案 A 原样（一层 17 扇区、公钥不上盘）**：不成立。见背景问题 2 ——
  没有公钥就验不了 Lamport 签名，等于「接线了但还是只做结构校验」。
- **公钥也上盘、锚点也从盘上读**：不成立。自指，攻击者三样一起换。
- **公钥嵌内核 .rodata**：不选。64 KiB 进只读段，且把「轮换」变成「重新编译内核」。
- **TUF 区仍放在 264201**：不成立。只有 7 个扇区，必然覆盖签名包。
- **把签名包挪走、TUF 区留在原处**：不成立。签名包的位置被 `tools/pkg_manifest.py`、
  `check-sig-anchor`、`esp_image.seed_package` 三处对账，挪它的改动面比挪 TUF 区大得多。
- **改用 Ed25519（签名 64 字节、公钥 32 字节）**：本 ADR 不做，但**必须记一笔**：
  若换 Ed25519，一层只需 1 扇区，整条链 6 扇区 —— 与现在的 198 扇区差 33 倍。
  代价是 TCB 内引入曲线密码（ADR-033 明确拒绝过）。已作为独立选题记进 BACKLOG。

## 影响

**正面**：
- TUF 链**第一次做真实验签**（此前 `verify_chain` 只做结构校验）；
- 公钥与签名都在盘上，且锚点在核内，**不是自指**；
- 第二台仪器（Python）独立算 crc32c / sha256 / Lamport 签名与公钥，
  与 Rust 侧字节级一致（`fixtures/tuf-region.bin`，sha256 `b0bba560f6a9...`）；
- 新增门禁 `check-tuf-layout`（第 29 道），把「不重叠」变成机器判据。

**负面 / 代价（必须写）**：
- **盘上占用从 6 扇区涨到 198 扇区（33 倍）**。在 256 MiB 盘上无所谓，
  但这是 ADR-033 选 Lamport 的直接账单：签名 8 KiB 是 Ed25519 的 128 倍，公钥 16 KiB 是 512 倍。
- **每层一个锚点 = 内核 .rodata 多 128 字节**（可忽略），但**四把钥匙的保管问题变成四个**。
  而轮换、离线保管、吊销一条都没做（ADR-033「没做到的」第 2 条）。
- **锚点是测试种子导出的**（`[1;32]`/`[2;32]`/`[3;32]`/`[4;32]`）。
  这不是生产信任根，`kernel/src/security/tuf_anchor.rs` 的文档注释里写死了这句。
- **一次读 198 扇区**（101 KiB）在启动路径上，比原来 6 扇区慢。实测未测（推断：QEMU 上 <10 ms）。

**对已有 ADR / 测试 / 基线**：
- `capability->storage` 棘轮不变（本片没碰 capability）；
- `module-interfaces.toml` 新增 `sign::PKG_SECTORS`、`tuf_anchor::CHAIN_ANCHORS`，
  并把 `security/tuf_anchor` 加进 `security.source_modules`；
- `unsafe-census` 802 → **804**（U4 237 → 239）；
- `BASELINE.md` 的 host_tests 489 → **496**、checks 28 → **29**。

## 验收与负样本

**正向（实测）**：
- `cargo test -p host-aurorafs`：**151 passed**（ADR-319 的 144 + 本片 7）；
- 其中 `python_generated_full_chain_verifies` 是**第二台仪器**：
  Python 独立生成 198 扇区（`fixtures/tuf-region.bin`），Rust 侧验过；
- `build_disk` 实测：生成 256 MiB 盘，TUF 区字节与夹具 sha256 完全一致；
- `check` **29/29**。

**负样本（变异证红，全部实测）**：

| 变异 | 期望红 | 实测 |
|---|---|---|
| M1 签名改一字节（targets 层） | `ChainError::Signature` | `full_chain_rejects_tampered_signature` 绿→红 |
| M2 公钥改一字节 | `ChainError::Signature`（锚点对不上） | `full_chain_rejects_swapped_public_key` 绿→红 |
| M3 锚点改一字节 | `ChainError::Signature` | `full_chain_rejects_wrong_anchor` 绿→红 |
| M4 区域长度少一字节 | `SectorError::Length` | `layer_full_rejects_wrong_length` 绿→红 |
| M5 门禁：TUF 起点改回 `UPDATE_START_LBA + 1` | 门禁红 | `check-tuf-layout` 红：`生成器 TUF_START_LBA 不再是 PKG_START_LBA + PKG_SECTORS` |
| M6 门禁：公钥扇区 32→16 | 门禁红 | `check-tuf-layout` 红：`TUF_LAYER_PK_SECTORS=16，但 Lamport 公钥是 16384 字节=32 扇区` |

**「不重叠」由生成器断言 + 门禁两处守**：
`esp_image.build_disk` 有 `assert TUF_START_LBA >= PKG_START_LBA + PKG_SECTORS`，
门禁 `check-tuf-layout` 再算一遍 —— 两边各算一次，不互相抄。

## 迁移与回滚

**迁移**：`tuf-chain-gate` 档的盘上布局变了（6 扇区 → 198 扇区，起点 264201 → 264321）。
旧镜像上的 TUF 区会被读成 `SectorError::Magic` ⇒ 拒启（fail-closed，不是静默降级）。
**必须重新生成镜像**（`python tools/aurora.py image`）。

**回滚**：`encode_layer`/`decode_layer`/`verify_chain` **全部保留且未改**，
所以回滚只需把 `update_gate::verify_tuf_chain` 换回旧实现 + 把 `TUF_START_LBA` 改回去。
新格式的 `encode_layer_full`/`decode_layer_full`/`verify_chain_full` 是**纯增量**，删掉不影响旧的。

## 未决

1. **生产钥匙**：四个锚点全是测试种子导出的。没有轮换、没有离线保管、没有吊销流程。
   本片只证明「机制对」，不证明「这台机器跑的是官方镜像」。
2. **Lamport 一次性约束未解**：每层每版本必须换 seed，而当前只有测试里手工按角色区分。
   ADR-319 §6 未决 2 原样开着。
3. **Ed25519 复核**：若换 Ed25519，198 扇区 → 6 扇区。已记进 BACKLOG 作为独立选题，
   因为它要推翻 ADR-033 的「TCB 内不引入曲线密码」。
4. **启动路径耗时未测**：101 KiB 读盘在 QEMU 上约 <10 ms（推断），真机未测。
5. **`verify_chain_full` 的锚点顺序是硬编码的**（`CHAIN_ANCHORS` 的数组顺序）。
   若将来角色顺序变，这里会静默错位 —— 目前靠 `Role` 枚举的 `Ord` 与文档约束，没有机器判据。
