# ADR-435：SSH 服务端会话状态机 —— WP-4 §7.3 组装层

状态：**已采纳**（2026-12-08；`host-ssh 46/46`、`check 40/40`、负样本精确变红）
关联：ADR-381（协议纯逻辑层）、ADR-412（认证闸 `Verified`/`Session`）、WP-4 §7.3。

> 写作纪律：每条结论标【实测】。

## 1 欠的是什么（实测）

`crates/host-ssh` 已有 9 个模块，**协议零件齐备**：

| 模块 | 提供什么 |
|---|---|
| `kexinit` | 算法协商（K1–K8 已测）|
| `kex` | Curve25519 + 交换哈希 |
| `kdf` | 密钥派生 |
| `cipher` | 加解密 |
| `auth` | Ed25519 公钥认证 + `Verified`/`Session` 类型闸 |
| `channel` | 通道 |
| `wire` | 报文编解码 |

**但没有「服务端会话」这一层** —— 没有把上面这些按顺序串起来的状态机。
`lib.rs` 自己写着边界：
> **只做协议逻辑**：报文编解码、密钥交换的状态机、认证的状态机。
> 不做 socket、不做线程、不做文件系统 —— 那些是调用方的事。

**「调用方」不存在。** 本片补上它（**仍然不做 socket**）。

## 2 本片做什么

新增 `crates/host-ssh/src/server.rs`：一次 SSH 会话的**状态机**，
输入是收到的字节、输出是要发的字节 + 当前阶段。

```rust
pub enum Phase {
    WaitVersion,        // 等对端版本串
    SentVersion,        // 已发版本，等 KEXINIT
    WaitKexInit,
    WaitKexDh,          // 等对端 Curve25519 公钥
    WaitNewKeys,
    WaitAuth,
    Authenticated,      // 已有 `Session`
    Closed,
}

pub struct Server<'a> {
    phase: Phase,
    kex: Option<Kex>,
    kexinit: KexInitState,
    session: Option<Session<'a>>,
}
```

**关键约束：`Authenticated` 只能由 `auth::authenticate` 的返回值驱动** ——
那正是 ADR-412 那个类型闸的意义：**外部无法凭空构造 `Session`**。

## 3 为什么这不算「改协议语义」

本片**不新增任何协议行为**，只规定「什么时候调哪个已有函数」。

| 之前 | 本片 |
|---|---|
| 零件存在，调用顺序靠调用方记忆 | **顺序写在状态机里** |
| 漏调一个 ⇒ 静默错误 | **漏调 ⇒ 状态不动** |

## 4 判据（能红）

| # | 判据 | 负样本 |
|---|---|---|
| V1 | 初始阶段是 `WaitVersion`，喂版本串后到 `SentVersion` | 不动 ⇒ 红 |
| **V2** | **未认证时 `session()` 恒为 `None`** | 返回 Some ⇒ 红 |
| **V3** | **认证成功后阶段变 `Authenticated` 且 `session()` 为 Some** | 不变 ⇒ 红 |
| **V4** | **跳过认证直接发 channel 请求 ⇒ 拒绝** | 接受 ⇒ 红 |
| V5 | 乱序（未 KEX 就发认证）⇒ 拒绝 | 接受 ⇒ 红 |

**V2/V3/V4 是承重判据**：它们把 ADR-412 的类型闸从「编译期」延伸到「运行期顺序」。

## 5 未决

1. **不做 socket / 线程** —— 仍由调用方驱动（`feed(bytes)` / `poll()`）。
2. **不做 rekey** —— 一次会话只做一次 KEX。
3. **不做多通道** —— 只单通道。
4. 真机 0/51。

## 6 实测结果（本片完成后补记）

### 6.1 正向

```
host-ssh: 46 passed; 0 failed   （原 41 + 新增 5）
check: 40/40
```

### 6.2 五条判据

| # | 判据 |
|---|---|
| V1 | 初始 `WaitVersion`，喂版本串后到 `WaitKexInit`；非 SSH 版本串被拒 |
| **V2** | **未认证时 `session()` 恒为 `None`** |
| **V3** | **走完全流程后 `Authenticated` 且 `session()` 为 `Some`** |
| **V4** | **未认证直接请求通道 ⇒ `BadPhase`** |
| V5 | 乱序（未 KEX 就认证）⇒ `BadPhase`，且 `session()` 仍为 `None` |

**`complete_auth` 只接受 `Verified`** —— 那个类型外部无法凭空构造（ADR-412），
所以状态机不可能被绕过认证直接进入 `Authenticated`。

### 6.3 负样本（V4 精确变红）


去掉 `request_channel` 的认证检查：

```
test tests::v4_channel_requires_auth ... FAILED
test result: FAILED. 45 passed; 1 failed; 0 ignored
```

**只有 V4 变红** —— V1/V2/V3/V5 验的是阶段推进，与通道检查无关。

### 6.4 **一个顺手抓到的基线漏统（必须记）**


本片新增 5 条测试后，`check-doc-numbers` 报：

```
docs/BASELINE.md 的 host_tests=658，实际=653
```

**改完数字仍报差** —— 查下去发现 `tools/gen_baseline_snapshot.py` 的 `PACKAGES` 元组
**根本没有 `host-ssh`**。

**这与 ADR-390 记的 `aurora-shell-core` 是同一形状**：
> 它一直在 `cargo test -p aurora-shell-core` 里跑，但**从没进过基线统计** ——
> 那是「门禁看起来在管，实际漏了一个包」的形状。

`host-ssh` 自 ADR-381 就存在，41 条测试**一直没计入基线**。本片补上：
`PACKAGES` 加 `host-ssh`，`host_tests` 从 653 → **699**（653 + 46）。

### 6.5 读数

| 项 | 前 | 后 |
|---|---|---|
| `check` | 40/40 | **40/40** |
| `host-ssh` | 41/41 | **46/46** |
| `host_tests`（基线）| 653 | **699**（补上 host-ssh 的 46 条）|
| SSH 服务端会话状态机 | ❌ 不存在 | **✅ `server.rs` + 5 条判据** |

### 6.6 未决

1. **不做 socket / 线程** —— 仍由调用方驱动。
2. **不做 rekey** —— 一次会话只做一次 KEX。
3. **不做多通道** —— 只单通道。
4. **真机 0/51**。