# ADR-342：TUF 授权链补齐与密钥轮换 —— 只有 root 的锚点嵌内核

状态：提议（2026-12-05，ADR-341 未决 1 的落地；使用者裁定「做轮换那片」）
关联：ADR-033（Lamport 一次性签名）、ADR-317（盘上接线）、ADR-319（真实密码学）、
ADR-340（方案 A 布局）、ADR-341（Ed25519 复核，本条关闭其未决 1）、ADR-011（可信持久存储）；
判定表 124 行；`check` 29 道。

> 写作纪律：已采纳 ADR 与有测试证据的事实优先于本文的目标设计。每条结论标「实测」或「推断」。

## 背景

ADR-341 未决 1 写着：「轮换本身未实现。真正要做的四件事：离线保管、每版本导出、
旧 seed 销毁、锚点跟着换。**最后一件意味着「换 seed 要重编内核」**，这是设计层面的问题。」

本片就是解决那个「设计层面的问题」。

### 根因：授权链只覆盖了四层里的一层（实测）

`check_layer` 的 `authorized_by` 参数，四处调用点分别是：

| 层 | authorized_by | 含义 |
|---|---|---|
| root | `None` | **只能靠锚点** |
| targets | `Some(auth)` | 由 root 的授权表授权 ✅ |
| snapshot | `None` | **只能靠锚点** |
| timestamp | `None` | **只能靠锚点** |

**只有 targets 有授权链**。另外两层没有任何「由上一层授权」的关系 ——
所以它们换钥必须改内核里的锚点，而锚点嵌在 .rodata 里 ⇒ **换 seed 必须重编内核**。

而标准 TUF 的语义是：**root 的 keys 授权所有下层角色**（targets / snapshot / timestamp）。
现在的实现只做了三分之一。

**这不是「缺一个轮换函数」，是授权链本身断了两格。**

## 决策

### 决策 1：授权表从「只授 targets」扩到「按角色授」

把 `TargetsAuthorization`（单张表、只列 targets key）换成 `RoleAuthorization`：

```rust
pub struct RoleAuthorization {
    pub version: u64,
    /// 四个角色各自的授权 key 列表。下标即 `role_byte(role) - 1`。
    pub keys: [[KeyId; MAX_ROLE_KEYS]; 4],
    pub counts: [usize; 4],
}
```

**为什么保留四个槽位而不是一张扁平表**：一张扁平表要靠「这个 key 是给哪个角色的」
额外标注，而标注本身就是可伪造的字段。按角色分槽，`authorizes(role, key)` 直接查，
没有「解释」这一步 —— 少一处可错的语义。

`MAX_ROLE_KEYS = 2`（每角色两把：当前 + 下一把），授权表扇区从 96 字节涨到 176 字节，
仍在一个 512 字节扇区里。

### 决策 2：只有 root 的锚点嵌内核，其余三层的锚点从授权表来

```
内核 .rodata：ROOT_ANCHOR（32 字节）        ← 唯一的内置信任根
盘上授权表：  targets/snapshot/timestamp 的 key 列表（由 root 层签名保护）
```

验证顺序：

```
1. 解 root 层 → sha256(root 公钥) == ROOT_ANCHOR（内核唯一锚点）
2. 解授权表 → 它的摘要必须等于 root 层 payload_digest（结构判据已有）
3. targets/snapshot/timestamp：先查授权表里有没有它的 signer，
   再 sha256(该层公钥) == 该层 pk_anchor
```

**关键**：第 3 步里「该层 pk_anchor」来自**盘上那一层自己的层头**，
所以还要有一条「这个 pk_anchor 可信吗」的判据 —— 由**授权表里记的 key 与 pk_anchor 的对应**保证。

**这里有个必须解决的语义缺口**：授权表现在只记 `KeyId`（16 字节），
而 `KeyId` 是**签这一层的 key 的身份**，不是公钥摘要。两者关系当前没有定义（测试里
`KEY_A = [0x11; 16]` 是随手编的常量）。**换钥时若只改 KeyId 不改 pk_anchor，
攻击者可以保留旧 pk_anchor 换新 KeyId —— 那等于绕过锚点。**

所以决策 2 附带一条：**授权表里记的必须是该角色公钥的摘要**（32 字节），
并且验证时要求 `sha256(该层盘上公钥) == 授权表里该角色的摘要`。
这样 `KeyId` 退化成「人读的标签」，真正的信任来自摘要。

### 决策 3：轮换 = 换授权表 + 换那一层，root 不动

| 换谁 | 要改什么 | 要重编内核吗 |
|---|---|---|
| targets | 授权表（root 重签）+ targets 层 | **不要** |
| snapshot | 同上 | **不要** |
| timestamp | 同上 | **不要** |
| **root** | 内核里的 `ROOT_ANCHOR` | **要** |

**root 换钥仍要重编内核，这是 TUF 的固有代价，不是本实现的缺陷** ——
信任根必须在某个地方被钉死。标准 TUF 的做法是「旧 root 签新 root」
（root 轮换链），本片**不做**（见未决 1）。

### 决策 4：`SeedUsage` 的跨进程持久化 —— 用状态区

ADR-341 的 `SeedUsage` 只防「同一进程内重复」。跨机器/跨进程的重复需要持久化记录，
而 ADR-011 的可信存储还没落地。

**本片的做法**：把「已用过的 `(role, version)`」写进**状态区的一个新槽种类**
（`KIND_TUF_SEED = 10`），并在启动时读回来当 `floors` 的一部分。

**为什么不用新分区**：状态区已经存在、已经有 CRC 与双槽轮转、已经过 ADR-031 的「约定空隙」论证。
再开一段新空隙是重复解决同一个问题。

**诚实的边界**：状态区是**普通扇区**，不是 tamper-evident 存储。
攻击者能回滚它 ⇒ 这条只能防「自己犯蠢重复签」，**防不住主动攻击者回滚**。
真正要防回滚需要一个不可回退的存储（TPM NV / eFuse / 远程证明），那是 ADR-011 的范围。

## 备选方案

- **保留「四层锚点全嵌内核」，只把轮换做成「重新编译」**：不选。
  那就是现状，只是把「没做」改写成「设计如此」——而它意味着每发一版都要重编内核。
- **root 轮换链（旧 root 签新 root）**：本片不做。它要「同时保留新旧两把 root 锚点」，
  且需要一个「什么时候允许换根」的策略（TUF 规范里有，但实现量不小）。见未决 1。
- **把授权表改成扁平表 + 角色标注**：不选。标注字段本身可伪造，多一处可错语义（见决策 1）。
- **`KeyId` 保持随手编的 16 字节常量**：不选。那样授权表与 pk_anchor 之间没有约束，
  换钥可以只改 KeyId 不改 pk_anchor（见决策 2 的语义缺口）。
- **用新分区存 SeedUsage**：不选。状态区已经解决过同一个问题（见决策 4）。

## 影响

**正面**：
- targets/snapshot/timestamp 三层换钥**不再需要重编内核**；
- 授权链补齐到标准 TUF 的语义（root 授权所有下层）；
- `KeyId` 与 `pk_anchor` 之间有了机器可查的约束（`sha256(pk) == 授权表里的摘要`）；
- `SeedUsage` 从「进程内」扩到「跨启动」（经状态区）。

**负面 / 代价（必须写）**：
- **授权表格式变了**（96 → 176 字节，且语义从「targets key 列表」变成「四角色 key 摘要列表」）。
  盘上 TUF 区要重新生成；旧镜像会被读成 `SectorError::Magic`（fail-closed）。
- **`ROOT_ANCHOR` 仍是测试种子导出的**。本片让「换非 root 钥」不需要重编内核，
  但**没有让信任根变成真的** —— 生产 root 钥匙的保管仍是 ADR-033「没做到的」第 2 条。
- **状态区不是 tamper-evident**。决策 4 只防自己犯蠢，不防主动回滚。这条必须在文档里写死。
- **`TargetsAuthorization` 是公开 API**（`module-interfaces.toml` 有登记），改名会动接口。

## 验收与负样本

**判据**：
1. 四角色授权表编解码往返；
2. `authorizes(role, key)` 按角色分槽，**A 角色的 key 不能授权 B 角色**（这是关键格）；
3. 授权表里记的公钥摘要与该层盘上公钥的 `sha256` 必须一致，不一致 ⇒ `Signature`；
4. 换 targets 钥（改授权表 + 重签 root + 重签 targets）⇒ 通过，且**内核二进制不变**；
5. `SeedUsage` 经状态区跨启动保留：同一 `(role, version)` 第二次启动时仍报 `SeedReuse`。

**负样本（变异证红）**：
- M1：授权表把 targets 的 key 塞进 snapshot 槽 ⇒ 判据 2 红（`Unauthorized`）；
- M2：换 targets 钥但**保留旧 pk_anchor** ⇒ 判据 3 红（`Signature`）；
- M3：改授权表但不重签 root ⇒ `DigestMismatch`（root 签的是旧表摘要）；
- M4：状态区里的 seed 记录被清空 ⇒ 判据 5 红（重复签不被拒）。

**第二台仪器**：Python（`tools/esp_image.py`）独立生成四角色授权表与换钥后的链，
Rust 侧必须验过；反之 Rust 生成、Python 校验。

## 迁移与回滚

**迁移**：
1. `TargetsAuthorization` → `RoleAuthorization`（改名 + 扩槽）；
2. 授权表扇区格式变（96 → 176 字节）；
3. 内核锚点从 4 个减到 1 个（`ROOT_ANCHOR`）；
4. `verify_chain_full` 的 `anchors` 参数从 `[&[u8;32]; 4]` 变成 `&[u8;32]`。

**回滚**：授权表格式是盘上格式，回滚要重新生成镜像。
`verify_chain`（结构校验）的判据不变，所以回滚不影响它。

## 未决

1. **root 轮换链未做**。标准 TUF 允许「旧 root 签新 root」，本片仍是「root 换钥要重编内核」。
   要做需要：内核保留 N 个历史 root 锚点 + 一个「允许换根」的版本下限。
2. **生产 root 钥匙仍未配置**。`ROOT_ANCHOR` 是 `[1;32]` 种子导出的。
   本片只让「非 root 钥可换」，没让信任根变成真的。
3. **状态区回滚未防**。决策 4 只防自己犯蠢（见影响）。
4. **授权表的「多签阈值」未做**。标准 TUF 支持「N 把 key 里 M 把签」，本片是「任意一把即可」。
5. **本片没有实测「换钥后内核二进制不变」** —— 判据 4 要真的比较两次构建的 ELF 哈希。

## 实施补记（2026-12-05）：实施中撞出的一个**自指漏洞**

ADR 决策 2 原本写「授权表里记的必须是该角色公钥的摘要（32 字节）」。
第一版实现时**没有落实这一条** —— 沿用了 `KeyId` 槽（16 字节），
而 `KeyId` 与层头的 `pk_anchor` 之间**毫无约束**
（测试里 `KEY_B = [0x22; 16]` 是随手编的常量，与 `anchor_of(Role::Targets)` 无关）。

于是第一版 `verify_chain_full` 是这么写的：

```rust
// 错的
let anchor = parts.layer.pk_anchor;   // ← 来自盘上那一层自己
verify_layer_signature(&parts.layer, parts.sig, parts.pk, &anchor)
```

**这是自指。** 攻击者可以：

1. 生成自己的 keypair；
2. 把公钥写到盘上；
3. 把层头的 `pk_anchor` 设成 `sha256(自己的公钥)`；
4. 用自己的私钥签名。

**四步自洽，全部通过** —— 因为没有任何东西把「授权表说谁可信」与
「层头说自己是哪把公钥」绑起来。

**修法（本片实际落地的）**：

- 授权表的每条记录从 `KeyId(16)` 改成 `KeyRef { id, pk_digest }`（48 字节）；
- `verify_chain_full` 对下层三层核的是 **`sha256(盘上公钥) == 授权表里的 pk_digest`**，
  而不是层头自称的 `pk_anchor`；
- 同时要求 `层头 pk_anchor == 授权表 pk_digest`（层头不能自称别的公钥）。

**负样本** `self_consistent_attacker_key_is_rejected` 就是按上面四步造的：
自带公钥 + 自带锚点 + 自带签名，断言 `verify_chain_full` 返回 `ChainError::Signature`。

**这条记在这里的理由**：ADR 里写对了不等于实现对了。
本片的价值有一半来自「按 ADR 实现时发现 ADR 那句话没被落实」——
而它是个**静默通过的自指**，不写负样本根本看不出来。