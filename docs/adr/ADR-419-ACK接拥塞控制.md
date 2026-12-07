# ADR-419：ACK 接拥塞控制 —— 补上 `on_segment` 与 `on_ack_with_sack` 之间缺的那条边

状态：**已采纳**（2026-12-07；`ktests 158/158`、`check 40/40`）
关联：ADR-376（拥塞控制）、ADR-416/418（两次失败）、§6.6 判据 1。

> 写作纪律：每条结论标【实测】。

## 1 ADR-418 的诊断是错的

ADR-418 §3 说「`cc.snd_una` 从来没与连接的 `snd_nxt` 同步过」。

**实测反驳**（本片的前置测量）：

```
tcp-probe: can_send=true usable=8192 iss=0x3c663a16 snd_nxt=0x3c663a17 cc.snd_una=0x3c663a17 cwnd=14600
```

`cc.snd_una == snd_nxt == iss+1`，**构造时就是对的**。`can_send()` 返回 `true`。

**ADR-418 看到的 `usable=0` 不是 bug** —— 那个 socket 已经发满了数据，额度本来就该是 0。

## 2 真正的缺口（实测）

`on_ack_with_sack`（`:389`）是唯一推进 `cc.snd_una` 的地方，
而它**只被 `on_ack` 调用**，`on_ack` **只被测试调用**。

`on_segment` 的各个 ACK 分支（`:486` / `:517` / `:546` / `:555`）只比较 `seg.ack == st.snd_nxt`，
**从不调 `on_ack_with_sack`**。

**后果**：收到的 ACK 只推进状态机，**不推进拥塞控制** —— 于是：

| 项 | 后果 |
|---|---|
| `cc.snd_una` | 停在 `iss+1`，永不前进 |
| `flight` | 随发送单调增大 |
| `can_send()` | 发满一个窗口后**永久为 false** |
| `usable_to_send()` | 同上 |

**那正是 ADR-418 看到的 `usable=0`** —— 不是状态没同步，是**ACK 从来没喂进去**。

## 3 本片做什么

在 `on_segment` 的 ESTABLISHED/CLOSE_WAIT 数据分支里，收到**可接受**的 ACK 后调 `on_ack_with_sack`：

```rust
if seg.is_ack() && !seq_lt(st.snd_nxt, seg.ack) && !seq_lt(seg.ack, st.cc.snd_una()) {
    let _ = st.on_ack_with_sack(seg.ack, seg.sacked);
}
```

**为什么带条件**：`on_ack_with_sack` 内部会 `sanitize_blocks`，但**非法 ACK**（超出 `snd_nxt`、
早于 `snd_una`）不该进拥塞控制 —— 那会让 `cwnd` 被伪造的 ACK 打乱。

**为什么用 `on_ack_with_sack` 而不是 `on_ack`**：`seg.sacked` 已经解出来了（ADR-379），
丢掉它等于白算。

## 4 判据（能红）

| # | 判据 | 负样本 |
|---|---|---|
| A1 | 握手后 `can_send()` 为 true | 为 false ⇒ 红 |
| **A2** | **收到 ACK 后 `cc.snd_una` 前进** | 不前进 ⇒ 红 |
| **A3** | **发满窗口后 `can_send()` 转 false，ACK 后恢复 true** | 不恢复 ⇒ 红 |
| A4 | 非法 ACK（超出 `snd_nxt`）**不推进** `cc.snd_una` | 推进 ⇒ 红 |

**A3 是承重判据**：它同时验了「窗口会满」与「ACK 能放开」两件事。

## 5 未决

1. **发送路径的窗口闸仍未接**（ADR-416/418 两次失败）—— 但本片修好的是它的**前提**。
2. **`win.snd_wnd` 仍恒为 8192** —— 产品 ACK 路径还没调 `win.on_ack_segment`。
3. **真机 0/51**。
## 6 实测结果（本片完成后补记）

### 6.1 正向

```
判定=PASS qemu_rc=33   ktests: total=158 passed=158 failed=0
check: 40/40
```

### 6.2 负样本（A2/A3 精确变红）

```
tcp-conn: ACK 喂拥塞不对 A1=true 满=true A2=false A3=false A4=true una=0xfbebb89c->0xfbebb89c cwnd=14600
ktests: total=158 passed=157 failed=1
```

**`una` 一字不动** —— 那就是「ACK 没喂进拥塞控制」的直接证据。

### 6.3 **一个自己造的假通过（必须记）**

变异第一次跑出来时，**A2/A3 日志已经报红，但 `ktests` 仍报 158/158**。

原因：我写的 `if !ack_ok { log_fatal!(...); }` **没有 `ok = false`** ——
只打日志不置结果。

**这是本人造的假通过**：日志里明明写着不对，而判定值说它对。
补上 `ok = false` 后才变成 157/158。

**这一条要引为纪律**：新判据的 `if !x { ... }` 必须同时有**日志**与**置位**，
只有日志的那一行在跑起来时看不出区别。

### 6.4 读数

| 项 | 前 | 后 |
|---|---|---|
| `check` | 40/40 | **40/40** |
| `ktests` | 158/158 | **158/158** |
| ACK → 拥塞控制边 | ❌ 不存在 | **✅ `on_segment` 调 `on_ack_with_sack`** |
