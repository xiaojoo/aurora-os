# ADR-316：TUF 四角色签名链（REQ-404 的清单签名层）

状态：**已采纳（2026-12-02）**。关联：ADR-011/303（验签）、ADR-281（A/B 状态机）；BACKLOG §612。

## 1. 背景：`update.rs` 回答不了的那个问题

现有 `crates/host-aurorafs/src/update.rs` 已经做得不错：A/B 槽状态机、`rollback_floor` 防降级、
256 字节 CRC32C 记录、1000 次建模中断。14 个测试都绿。

但它只回答「**这个候选该不该装**」，不回答「**这份清单是谁写的、写的人还该不该被信**」。
缺了后者，「验签通过」就只是「某个我们认识的 key 签了它」—— key 一旦泄露就**永远有效**，
没有任何办法在不换镜像的前提下把它踢出去。

## 2. 决策：只实现 TUF 的**一条**核心不变量

TUF 有四层角色，本片只做信任链，不做 threshold、不做时间窗口：

```text
root      ──签──▶  targets 授权表（key 列表 + 版本）的摘要
targets   ──签──▶  要装的镜像的摘要
snapshot  ──签──▶  targets 的**版本号**摘要   ← 防「把旧 targets 拿回来用」
timestamp ──签──▶  snapshot 的**版本号**摘要  ← 防「把旧 snapshot 拿回来用」
```

**这条链的价值**：root key 可以离线保管，日常签名用 targets key。
targets key 泄露时，用 root 重新授权一把新的就行，**不需要动 root**。

## 3. 五条判据

| # | 判据 | 拒绝码 |
|---|---|---|
| 1 | targets 必须由 root 授权表里的 key 签 | `Unauthorized` |
| 2 | root 签的授权表摘要必须等于调用方给的授权表 | `DigestMismatch` |
| 3 | 被吊销的 key 签的东西一律拒绝（**即使它在授权表里**） | `Revoked` |
| 4 | 每层版本必须 > 该层下限（防回滚） | `Stale` |
| 5 | snapshot 签的是 targets 的**版本**，不是镜像 | `DigestMismatch` |

第 3 条是这一层存在的**理由**：授权与吊销是两件事。授权表说「这把 key 能用」，
吊销表说「这把 key 从现在起不能用」—— 后者必须能压过前者，否则 key 泄露就无法止血。

## 4. 负样本（五条，全部实测变红且**失败测试名指向被删的判据**）

| 变异 | 失败的测试 |
|---|---|
| M1 不查 root 授权 targets key | `targets_signed_by_key_not_authorized_by_root_is_rejected` |
| M2 不查吊销表 | `revoked_signer_is_rejected_even_if_authorized` |
| M3 不查版本下限 | `stale_version_below_floor_is_rejected` |
| M4 不校验签名 | `every_single_byte_flip_in_signature_is_rejected` + `tampered_payload_breaks_the_signature` |
| M5 snapshot 签镜像而不是 targets 版本 | `snapshot_must_sign_the_targets_version_not_the_image` + 另两条 |

M4 让**两条**红是对的：签名校验同时支撑「改载荷」与「改签名」两种攻击。

## 5. 读数

- `cargo test -p host-aurorafs tuf`：**11 passed, 0 failed**。
- 其中一个测试是**量具自证**：`every_single_byte_flip_in_signature_is_rejected` 逐字节翻转 32 字节签名，
  每一次都必须被拒 —— 否则「验签」是装饰。
- 六包宿主测试总数待全量跑（本片只加了 tuf 模块）。

## 6. 这一片**没有**做的（重要）

### 6.1 不是密码学

`placeholder_sign()` 是 **crc32c 混合，不是签名**。它挡得住「改了内容忘了改签名」，
挡不住「知道算法就能重算」。本 crate 是 `no_std` 且零依赖，没有 Ed25519。

**真实验签在 `kernel/src/security/sign.rs`（ADR-033）**。
把本模块当成安全边界是错的 —— `docs/KNOWN-LIMITATIONS.md` 会明写这一条。

### 6.2 没接线

`verify_chain()` 目前**只有宿主测试在调**，内核的 `update_gate.rs` 还在用旧的 `verify_boot_candidate()`。
接线是下一步：`update_gate` 要先从盘上读到四层清单（当前只读一个 256 字节记录），
那是新的盘上格式，需要另一个 ADR。

### 6.3 没做的 TUF 特性

- threshold（m-of-n 签名）；
- 时间戳新鲜度窗口（需要可信时钟）；
- root 轮换的「双签过渡」（old root + new root 同时签）；
- 委托（delegations）。

## 7. 对 REQ-404 的影响

`REQ-404`（防回滚下限、revocation、TUF-like 清单与健康确认）**仍是 `[ ]`**：

- 防回滚下限：✅ `update.rs` 已有，本片把版本下限也接进了签名链；
- revocation：✅ 本片新增 `RevocationList`；
- TUF-like 清单：**结构有了，但没接线、且不是密码学签名**；
- 健康确认：✅ `update.rs` 的 `HealthCheck` 阶段已有。

**所以这一条从「完全没做」变成「四分之三有结构、缺接线与真实密码学」。**
但「有结构」不等于「可验收」—— 仍然不能勾。

## 8. 未决

1. 盘上四层清单的格式与位置（`update_gate` 现在只读一个 256 字节记录）。
2. 真实密码学：是复用 `security/sign.rs` 的一次性签名，还是引入 Ed25519（需裁决依赖）。
3. 是否做 threshold 与 root 轮换双签。
