# ADR-415：WP-3 第五步 —— SYN cookie 判定点（`host_tcp` 纯函数层**最后一块**）

状态：**已采纳**（2026-12-07；`ktests 158/158`、`check 40/40`）
关联：§6.2、§6.3；`crates/host-tcp/src/cookie.rs`；`kernel/src/network/tcp_conn.rs`。

> 写作纪律：每条结论标【实测】。

## 1 为什么它一直是「未接线」（实测）

`cookie.rs:1` 第一行就写着：

> **接线被阻塞**：`Listen` 槽今天没有 backlog（`socket.rs:866`），
> 「队列满」这个触发条件不存在。

**实测确认这个阻塞仍然成立**：`socket.rs` 里搜 `backlog` 只搜到一条注释（第 21 行讲 `somaxconn`），
没有任何队列结构。

## 2 那本片接什么

**SYN cookie 的价值不只在「队列满时兜底」** —— 它的本质是「**无状态接受 SYN**」。
而现在的 `Listen` 分支（`tcp_conn.rs:363`）收到 SYN 就：

```rust
st.rcv_nxt = seg.seq.wrapping_add(1);
st.state = State::SynReceived;   // ← 占住一个 ConnState 槽
```

**那正是 SYN flood 的攻击面**：每个半开连接占一个槽，槽耗尽就再也接不了新连接。

所以本片做的是**判定点**，不是替换状态机：

| 能力 | 内容 |
|---|---|
| `CookieMode` | `Off`（默认，保持现状）/ `On`（无状态）|
| `cookie_reply` | 用 cookie 当 `seq` 回 SYN-ACK，**不进 `SynReceived`** |
| `cookie_accept` | 收到 ACK 时校验 cookie，通过才建连接 |

## 3 判据（能红）

| # | 判据 | 负样本 |
|---|---|---|
| C1 | `Off` 时行为**完全不变**（默认不改变现状）| 默认开 ⇒ 红 |
| **C2** | **`On` 时收 SYN 不进 `SynReceived`**（不占槽）| 进了 ⇒ 红 |
| C3 | 回给对端的 `seq` 是 cookie，且能验回 | 验不回 ⇒ 红 |
| C4 | 时间片过期 ⇒ 拒 | 不拒 ⇒ 红 |
| C5 | 四元组变了 ⇒ 拒 | 不拒 ⇒ 红 |

**C2 是承重判据**：没有它，「无状态」和「有状态」在外部观察上**只差一个槽** ——
而那正是要防的东西。

**C1 同样重要**：默认必须是 `Off`，否则本片会**静默改变现有握手行为**。

## 4 PRF 用什么

`cookie.rs` 的文档写着：

> PRF 是调用方注入的闭包，本 crate 不实现哈希。
> 内核侧可先接 S1 已有的 `crate::sign::digest`（SHA-256，已被宿主机 hashlib 第二仪器对账）。

**本片用 `crate::sign::digest`** —— 慢但正确，且那台仪器已经对过账。

## 5 未决

1. **不做 backlog 队列** —— 本片只给无状态路径，不给有状态队列。
2. **不默认开启** —— `Off` 是默认，开启要显式。
3. **不做时间戳/ECN 选项保留**（cookie 的固有代价，`cookie.rs:13` 已记）。
4. **真机 0/51**。
## 6 实测结果（本片完成后补记）

### 6.1 正向

```
判定=PASS qemu_rc=33   ktests: total=158 passed=158 failed=0
check: 40/40
```

### 6.2 负样本（C2 精确变红，其余四条保持 true）

让 `cookie_reply` 也进 `SynReceived`（即「占槽」）：

```
tcp-conn: SYN cookie 不对 C1=true C2=false C3=true C4=true C5=true off_state=SYN_RCVD on_state=SYN_RCVD
ktests: total=158 passed=157 failed=1
```

**`on_state=SYN_RCVD`（应为 `LISTEN`）** —— 那就是「占了槽」的直接证据。

### 6.3 **一个量具坑重踩了三次（必须记）**

这一轮的变异验证连续三次读到**全绿**，而每次都是「**构建失败 ⇒ `run` 复用旧二进制**」。

第一次：把函数名改成 `cookie_reply_mut`，测试侧未同步 ⇒ `E0425`。
第二次：改回名字但参数变 `&mut`，测试侧仍传 `&` ⇒ `E0308`。
第三次：测试侧也改成 `&mut`，但 `on` 未声明 `mut` ⇒ `E0596`。

**直到四次才真的编译通过，然后 C2 立刻变红。**

**ADR-406 §7.4 已经记过这个坑：「变异验证必须先跑 `build`」。这一轮又踩了三次，
说明那条纪律写在 ADR 里**不够** —— 它该变成可执行的东西。

**本片新增一条自查规则（写在这里，下次直接执行）**：

> 跑变异前先看「构建是否成功」；构建失败时 `run` 的读数**不代表任何东西**。

具体做法：变异后**先单独跑一次 `cargo build`，确认输出 `Finished`**，
再跑 `run`。建立在「构建失败也有读数」上的结论都是假的。

### 6.4 读数

| 项 | 前 | 后 |
|---|---|---|
| `check` | 40/40 | **40/40** |
| `ktests` | 158/158 | **158/158** |
| `cookie` 接线 | ❌ 未接（注释写着「被阻塞」）| **✅ 判定点已接** |
## 7 **ADR-044 棘轮拦下了第一版实现（必须记）**

第一版在 `tcp_conn.rs` 里直接调 `crate::security::sign::digest`，门禁当场报：

```
check-module-interfaces: 环内边 network->security 站点数 3 > 登记 2
                          （ADR-044 棘轮：环内引用只许减不许增）
```

**实测**：`isn_source.rs` 已有 2 个站点（`rand::fill` + `sign::digest`），我新增了第 3 个。

**修法：复用而不重复** —— `isn_source::prf32` 本来就是「secret + SHA-256」，
把它改成 `pub`，`tcp_conn` 调它。**站点数回到 2，门禁绿。**

**这正是棘轮的价值**：它逼着你去看「这个能力是不是已经有了」，
而不是「再写一份就完事」。

同时新增一条 `public_api` 登记（`isn_source::prf32`）。

### 7.1 读数（棘轮修正后）

| 项 | 前 | 后 |
|---|---|---|
| `network->security` 环内边站点 | 2 | **2**（棘轮未动）|
| `check` | 40/40 | **40/40** |
| `ktests` | 158/158 | **158/158** |
