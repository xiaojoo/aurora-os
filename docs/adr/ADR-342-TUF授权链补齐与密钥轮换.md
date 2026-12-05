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

## 实施补记 2（2026-12-05）：未决 5「换钥后内核二进制不变」已实测

原来这一条记的是「未实测」。现在测了，方法是一个**双向对照**：

| 步骤 | 改动 | 内核 ELF SHA-256 | 结论 |
|---|---|---|---|
| A | 基线 | `2AB377489C1710D609CFA9D800092837A2F3510DDD521B6F02EE7973B17251FE` | — |
| B | **只改 Python 侧 targets 钥**（`TUF_KEY_B` `0x22`→`0x77`） | **同 A，字节级一致** | 换 targets 钥**不需要重编内核** ✅ |
| C | 只改 Python 侧 root seed（`TUF_SEEDS[1]` `1`→`9`） | **同 A** | 预期：内核源码没动，锚点没变 |
| D | **改内核 `ROOT_ANCHOR[0]`**（`0x80`→`0x81`） | `BF874DF2300088142186EE3888EA8962EDE19ED984A634F8A1D3C765BECC0351` | **变了** —— 证明锚点确实进了镜像 ✅ |
| E | 还原 D | **回到 `2AB37748...`，字节级一致** | 构建可复现 ✅ |

**B 是主张的正向证据，D 是它的反向对照。**
只有 B 不够 —— 如果 `ROOT_ANCHOR` 根本没被链接进镜像（比如被优化掉），
那么「改它 ELF 也不变」会**假绿**，看起来像「换钥不用重编」，实际是「锚点没生效」。
D 排除的正是这个假绿。

**第一次跑 D 时它是无效的**：我在锚点数组那行加了行内注释，编译直接失败
（`error: expected one of `!` or `[`, found EXPERIMENT`），
而 ELF 因为没重新生成仍是旧值 —— 那次读数**不能当证据**。去掉注释重跑才拿到上面 D 的值。

**QEMU 侧交叉印证**：`run-21942` 的启动产物摘要 `elf 2ab377489c17` 与 A 的前 12 位一致。

### 判据固化：第 30 道门禁 `check-rotation-isolation`

上面那张表要几分钟（两次 cargo build + 三次哈希），不适合放进 `check`。
所以门禁只守**结构前提**，实测证据留在本 ADR：

1. 内核里**只有 `ROOT_ANCHOR` 一个锚点常量**（出现下层锚点 ⇒ 主张不成立）；
2. `update_gate` 调 `verify_chain_full` 时传的是 `tuf_anchor::ROOT_ANCHOR`；
3. 授权表记录带 `pk_digest`，且 `verify_chain_full` 不把层头 `pk_anchor` 当锚点。

**判据 3 的写法改过两次，两次都假绿过 —— 这一条值得记下来：**

| 版本 | 判据写法 | 变异体 | 结果 |
|---|---|---|---|
| v1 | 匹配 `let anchor = parts.layer.pk_anchor` | 把变量改名成 `want` | **假绿** |
| v2 | 匹配「验签调用里出现 `pk_anchor`」 | 写 `&want`，`pk_anchor` 在上一行 | **假绿** |
| v3 | **数据流**：收集「被赋成含 `pk_anchor` 表达式的变量」，再看验签锚点实参是不是它们 | 同上两个 | **红**，且点名 `want` |

**词形匹配抓不到间接赋值。** 这是「量具自己也会错，而且错了看起来像被测物坏了」的又一次重演：
v1/v2 都让门禁显示 `[ ok ]`，而漏洞就在那里。

## 实施补记（2026-12-05）：决策 4 落地，但**判据本身被推翻过一次**

### 第一版判据是错的

原计划：内核在验签后把本轮 `(role, version)` 与状态区历史比对，重复即拒启。

**实测发现那会让这台机器只能启动一次**：同一份镜像每次启动的 `(role, version)` 完全相同，
第二次启动就被判成「重复用 seed」⇒ 拒启。

错在把「同一条消息被**验**了两次」当成「同一把 seed **签**了两条消息」：

- **验签不泄露任何东西。** 同一份镜像验一万次，攻击者得不到任何新信息；
- 泄露发生在**签名方**。内核看不到 seed，也不该猜。

内核能做的只有 version 回退检测，那正是 `floors` 已经在做的事。
**所以内核这一格不写。** 第一版代码已删除（`update_gate` 里留了注释说明为什么撤）。

### 真正落地的：格式 + 原语 + 一条 ktest

`KIND_TUF_SEED = 10` 这一格保留，但它的定位改成「**给签名方用的持久记录槽**」：

| 提供什么 | 谁用 |
|---|---|
| `encode_tuf_seed` / `decode_tuf_seed` | 格式层，纯函数 |
| `read_tuf_seed` / `write_tuf_seed` | 盘上原语 |
| `t_tuf_seed_store` ktest | 证这一格**能用**（不是证内核在用） |

**写入方是签名方工具**（将来的真实签名工具或 `tools/esp_image.py`），不是内核。

### 撞到的三个具体问题（都有实测）

**问题 1：u32 字段装不下 64 位 version，而且静默截断。**

这一格复用 V1 的 28 字节 `BootState` 正文，里面只有两个 u32 能装 version。
第一版**没检查**，测试值 `0xAB_CDEF_1234` 被截断成 `0xCDEF_1234`，往返当场红。
修法：加 `StoreError::VersionTooLarge`，**显式拒绝不静默截断**；
第 3 条的打包也从「高 8 位 role + 低 56 位 version」改成「高 32 位 role + 低 32 位 version」，
与另外两条**保持同一宽度** —— 否则调用方要记三种规则。

**问题 2：ktest 里 `wipe()` 把 boot_guard 的启动记录抹了。**

`CONTENT-MISMATCH`：宿主机解出 `failed=0`，内核报 `failed=1`。
`t_state_store` 的约定是「动过盘就必须还原」，我的用例直接 wipe 违反了它。
修法：进用例先 `read(KIND_BOOT)` 存下，结束时写回并核对。

**问题 3：环内边棘轮涨了 2 个站点（15→17）。**

`write_tuf_seed` 第一版自己调 `ahci::boot_port()` + `next_cursor()` + `write_bytes`，
那是对 `write()` 的重复。改成复用 `write(KIND_TUF_SEED, &st)` 后棘轮回到 15 ——
**这是棘轮起作用的样子**：它逼我把重复的那两个站点删掉，而不是去改登记数字。

### 读数

- QEMU `run-21946`：`tuf-seed: 往返=true 超限拒=true 空表=true 种类拒=true version超限拒=true 现场=true seq单调=true 还原=true`
- `ktests 98/98`（新增 `t_tuf_seed_store`），PASS(33)；
- `check` 30/30；
- 新增容量登记 `MAX_TUF_SEED_RECORDS = 3`（`capacity-baseline.toml`）。

### 仍未做

**签名方工具没有实现。** 这一格现在是「能力」，不是「已用的机制」——
没有签名方在写它，就没有东西能真正防住重复用 seed。
那需要真实签名工具（ADR-033「没做到的」第 2 条），本片没有。

## 实施补记 4（2026-12-05）：签名方工具落地，并撞出**记录会被挤掉**的缺陷

### 工具做了什么

`tools/tuf_sign.py` —— 三个子命令：

| 命令 | 作用 |
|---|---|
| `show` | 显示状态区里最新的 seed 记录 |
| `check --role R --version V` | **签名前**查重 |
| `record --role R --version V` | **签名后**记账 |

它独立实现了状态区槽格式（FNV-1a 校验和、24 字节头、28 字节 payload 的字段映射），
与内核逐项对账 —— 由第 31 道门禁 `check-tuf-seed-tool` 守。

**跨语言对账实测**：Python 生成 `kernel/fixtures/tuf-seed-slot.bin`（512 字节，
sha256 `35d2a8a2...`），内核 `t_tuf_seed_store` 用 `decode_tuf_seed` 逐字节解出
`(2,7) (3,1234) (4,0xFFFFFFFF)` —— `跨语言=true`。

### 撞出的缺陷：记录会被启动计数挤掉（**未解决**）

状态区是 8 个槽轮转，而 `boot_guard` **每次启动都写一条 `KIND_BOOT`**。
工具写的 `KIND_TUF_SEED` 也在这 8 个槽里 ⇒ **启动 8 次之后就被覆盖**。

实测（在真镜像上模拟）：

```
槽 0: KIND_BOOT     seq=1
槽 1: KIND_BOOT     seq=2
槽 2: KIND_TUF_SEED seq=3   <- 工具写的
… 再写 8 次 boot（seq 4..11）…
第 8 次落在槽 2  ⇒  latest_seed_record 返回 None
```

**后果**：机器启动 8 次之后，`check` 会报「无记录」并放行重复的 version。

**为什么这是真缺陷**：「防重复用 seed」的价值全在于**长期**有效，
一个启动 8 次就失效的记录等于没有。

**本片的处理（不假装解决）**：
1. `tuf_sign.py` 的模块 docstring 里写明这条边界（边界 2）；
2. `check` 在读不到记录时**明确提示**「不代表没签过」，不假装安全；
3. 门禁 `check-tuf-seed-tool` 的判据 3/4 就是**查这两句话在不在** ——
   删掉它们会红（变异 M3 实测）。

**没做的**：真正修它要改内核的槽位分配（给 `KIND_TUF_SEED` 专属槽，或让 boot 跳过它），
那是内核改动，不是工具能绕过的。记进未决 5。

### 门禁的三条变异（全部实测变红）

| 变异 | 期望红 | 实测 |
|---|---|---|
| M1 `MAX_TUF_SEED_RECORDS` 3→4 | 不一致 | `MAX_TUF_SEED_RECORDS 不一致：内核 3，工具 4` |
| M2 `FNV_PRIME` 改一字节 | 不一致 | `FNV_PRIME 不一致：内核 0x...01b3，工具 0x...01B4` |
| M3 删掉诚实性提示 | 红 | `check 在「无记录」时没提示「不代表没签过」—— 不许假装安全` |

**M1 第一次跑时判据报错了**：变异体在行尾加了注释，而门禁的正则是 `^X = (\\d+)$`，
匹配不上 ⇒ 报的是「两边没都找到」而不是「不一致」。改成 `\\b` 结尾后报对了。
这类「判据报错但报错了原因」的形状，和 ADR-342 补记 2 里 v1/v2 假绿是同一族问题。

### 读数

- `check` **31/31**（新增第 31 道 `check-tuf-seed-tool`）；
- QEMU `run-21947`：`tuf-seed: 往返=true 超限拒=true 空表=true 种类拒=true version超限拒=true 跨语言=true 现场=true seq单调=true 还原=true`，
  `ktests 98/98`，PASS(33)；
- 端到端实测（真镜像）：`show` 空 → `check` OK → `record` 写 seq=3 槽=2 → `show` 读到 → `check` 警告 exit=2。

## 实施补记 5（2026-12-05）：挤掉缺陷**已修复** —— seed 记录专属槽

### 缺陷回顾（补记 4 实测）

状态区 8 个槽全轮转，而 `boot_guard` 每次启动写一条 `KIND_BOOT`。
工具写的 `KIND_TUF_SEED` 也在这 8 个槽里 ⇒ **启动 8 次之后就被覆盖**，
查重静默失效（`check` 报「无记录」并放行重复 version）。

### 修法（内核改动）

1. 新增 `TUF_SEED_SLOT: u8 = 7` —— 把最后一个槽**固定**给 seed 记录；
2. `next_cursor()` 轮转时**跳过 7**（`if next == TUF_SEED_SLOT { next = (next+1)%N_SLOTS }`）——
   `seq` 仍由整块区（含专属槽）的最大值得出，全局单调不变，只把槽位从环里摘掉；
3. `write_tuf_seed()` 固定写到槽 7，不再走轮转游标；
4. 抽出 `write_slot()` 让 `write()` 与 `write_tuf_seed()` 共用 ———
   `diagnostics->driver` 环内边站点数保持 **15**（棘轮只许减不许增，实测第一次涨到 17 被门禁抓住）；
5. `read_body()` 改为 `pub(crate)`，供 ktest 验「专属槽的 raw header 没被覆盖」。

**工具侧同步**：`tools/tuf_sign.py` 增加 `TUF_SEED_SLOT=7`，
`record` 写专属槽、`next_seq()` 取整块区最大 seq+1（不再轮转槽位）；
第 31 道门禁 `check-tuf-seed-tool` 增加 `TUF_SEED_SLOT` 两边同值对账，
并把诚实性判据从「写明缺陷未解决」改成「写明已修复 + 专属槽」。

### 负样本（变异证红，实测）

| 变异 | 读数 | 结论 |
|---|---|---|
| 正向 | `专属槽=7 槽号对=true 写8次后存活=true 头未变=true`，ktests 99/99 | 绿 |
| M-evict：`write_tuf_seed` 改回 `next_cursor()` | `专属槽=0 槽号对=false 存活=false 头未变=false`，ktests 98/99，verdict FAIL | **红** |

**宿主机侧第二仪器**：镜像上真实写 seed 记录后，模拟 8 次 boot 写（槽 0..6 轮转），
`latest_seed_record()` 仍返回 `(2, 7, [(2,7)])` —— 与内核 QEMU 结论一致。

### 读数

- `check` **31/31**；
- QEMU `run-21950`：`tuf-evict: 专属槽=7 槽号对=true 写8次后存活=true 头未变=true 还原=true`，
  `ktests 99/99`（新增 `t_tuf_seed_not_evicted`），PASS(33)；
- 工具端到端（真镜像）：`record → seq=2 槽=7(专属)`，`show → 槽=7`，`check → 警告 exit=2`。

### 未决（这条修完仍开着的）

- 边界 1（tamper-evident）不变：状态区能被整体抹掉/回滚，
  `check` 读不到时仍提示「不代表没签过」。专属槽只解决了「被 boot 计数挤掉」，不解决回滚。

## 实施补记 6（2026-12-05）：接上真验签 —— Python 第二仪器 + sign/verify 子命令

### 工具新增两个子命令

| 命令 | 作用 |
|---|---|
| `verify --image X` | 验镜像上的 TUF 198 扇区链：公钥摘要 + 层头校验和 + **逐比特 Lamport 验签** |
| `sign --role R --version V --payload HEX` | 用测试种子**真签**一层，自检后输出 SHA-256 |

`esp_image.tuf_verify_layer()` 是这次新增的 Python 侧验签器 ——
与内核 `verify_chain_full` 同一式（先核 `sha256(pk) == pk_anchor`，再逐比特）。

**实测**：
- `verify build/aurora.img` 四层全部 `签名=真 锚点=OK`，exit=0；
- 篡改签名一字节 ⇒ `BitMismatch(0)`；换公钥不改锚点 ⇒ `层头 pk_anchor 与盘上公钥不符`。
- `sign --role 2 --version 7 --payload ab...` ⇒ `自检=通过`，exit=0。

### 一个必须写清的架构约束（实测，不是推断）

接真签的过程中核出一条链：

```
下层换 key  ⇒ 授权表摘要变  ⇒ root 签的消息变
同一 root seed 签两条不同消息  ⇒ 泄露一半 root 密钥
换 root seed  ⇒ 新 pk  ⇒ 新 anchor  ⇒ 内核 ROOT_ANCHOR 必须改  ⇒ 重编内核
```

这跟 ADR-342 「非 root 换钥不需要重编内核」**不矛盾**，但要说清边界：
非 root 换钥只改盘上授权表，内核二进制不变（补记 2 实测）；
但**签名方**用固定 root seed 重签授权表，就构成「同 seed 签两条不同消息」。
正确的签名方流程必须是「换 root seed + 重编内核」，
而不是拿同一把 root seed 反复签新的授权表。
**本工具的 sign 子命令用测试种子，仅证明机制能真跑** ——
生产签名流程（钥匙轮换 + 重编内核）没有实现，这是 ADR-342 未决 2 / ADR-343 的范围。

### 门禁

第 31 道 `check-tuf-seed-tool` 新增两条：`esp_image.py 必须有 tuf_verify_layer()`、
`tuf_sign.py 必须有 verify/sign 子命令`。删掉任一会红。

### 读数

- `check` 31/31；QEMU `run-21951` ktests 99/99，PASS(33)；
- 工具端到端四命令全跑通：show / check / record / verify / sign。