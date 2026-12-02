# ADR-319：TUF 链的真实密码学（SHA-256 + Lamport）

状态：**已采纳（2026-12-02）**。关联：ADR-316/317（TUF 链与其盘上接线）、ADR-033（Lamport 签名）；BACKLOG §615。

## 1. 背景：`placeholder_sign` 不是签名

ADR-316 §6.1 自己写着：「`placeholder_sign()` 是 crc32c 混合，**不是签名**。
它挡得住『改了内容忘了改签名』，挡不住『知道算法就能重算』。」

本片把那句话删掉 —— 用真实的 SHA-256 + Lamport 一次性签名替换它。

## 2. 为什么是 Lamport 而不是 Ed25519

`host-aurorafs` 是 `no_std` 且**零依赖**。Ed25519 需要域运算与常数表（约 3 KiB 表 + 大整数运算），
而 Lamport 只需要 SHA-256 —— 内核侧 `security/sign.rs` 已经在用同一套（ADR-033）。

**复用已在生产路径上验证过的算法，比引入新依赖更安全。**

## 3. 代价（必须写清楚，这是本片最大的负面）

| 项 | 大小 |
|---|---|
| 公钥 | 512 × 32 = **16 KiB** |
| 签名 | 256 × 32 = **8 KiB** |
| 四层链的签名合计 | **32 KiB** |

**ADR-317 的「一层一扇区」因此不再成立。** 一层签名 8 KiB = 16 个扇区，四层 = 64 个扇区。
本片**没有**改盘上布局（那是另一个切片），而是把签名从结构里挪出来：

- `SignedRole` 现在只带 `pk_anchor`（32 字节，公钥摘要）；
- 签名本体与公钥由 `verify_role()` 的调用方单独传入；
- **盘上布局因此需要重做**，见 §6 未决 1。

### 3.1 一次性约束

同一把 seed 签**两条**消息就会泄露一半密钥。所以：

- TUF 的**每一层**用不同 seed（测试里 `seed_of(role)` 按角色区分）；
- 每一层**每个版本**都必须换新 seed（本片没做自动化轮换，见 §6 未决 2）。

这不是实现缺陷，是 Lamport 的固有约束。

## 4. 实现

**`crates/host-aurorafs/src/sha256.rs`**（新）：FIPS 180-4 的 SHA-256，零依赖零 `unsafe`。
与 `kernel/src/security/sign.rs` 是**同一算法的两份独立实现**：
这里靠 FIPS 官方向量对账，那边靠 `check-sha-primitives` 按 K/IV 的定义重算常量表。

**`crates/host-aurorafs/src/lamport.rs`**（新）：

```text
私钥 seed (32B) ──SHA256(seed ‖ label ‖ i)──▶ 512 个原像
公钥           ──SHA256(原像)──────────────▶ 512 个 32B 摘要
签名           ──按消息摘要的 256 个比特，每比特选一对里的一侧──▶ 256 个原像
```

**`tuf.rs`**：`sign_role` / `verify_role` / `role_message`。
`role_message` 是签名与验证的**共同输入** —— 改它等于换协议，测试里有专门一条盯它。

## 5. 读数与负样本

- `cargo test -p host-aurorafs`：**125 passed**（ADR-317 的 110 + SHA-256 5 + Lamport 6 + 真实验签 4）。
- SHA-256 对三条 FIPS 180-4 官方向量：`abc`、空串、448 位（56 字节，正好踩补位边界）。
- Lamport 有一条**量具自证**：`every_single_bit_flip_in_signature_is_rejected` 逐字节翻转 8192 字节签名，
  8192 次必须全部被拒（耗时 9.5 秒）。
- 四条变异全部精确变红：

| 变异 | 红掉的测试 |
|---|---|
| M1 SHA-256 轮常数错一个 | 三条 FIPS 向量 |
| M2 Lamport 不查锚点 | `wrong_anchor_is_rejected_before_any_bit_check` |
| M3 Lamport 不查逐比特 | `tampered_signature_byte_...` + `wrong_message_...` + `every_single_bit_flip_...` |
| M4 `role_message` 不含 version | `real_lamport_signature_is_message_bound` |

## 6. 未决

1. **盘上布局必须重做**：一层签名 8 KiB 装不进一个扇区。ADR-317 的六扇区格式需要改成
   「一层 16 扇区」或「签名与层头分开存放」。本片**没有**改 `encode_layer` 的扇区数，
   所以 `tuf-chain-gate` 档现在跑的是**结构校验**（`verify_chain`），不是真实验签。
2. **seed 轮换未自动化**：Lamport 一次性要求每版本换 seed，当前只有测试里手工区分角色。
3. 公钥 16 KiB 是否适合盘上传输，未评估；可能需要改用 Merkle 树把公钥压到 32 字节。
4. 真机未验证。
