# ADR-440：监听 backlog —— **未采纳，已回退**

状态：**未采纳 / 已回退**（2026-12-08）
关联：ADR-439（`Activation` 已接线，未决 1 需要 `pending_conns`）、WP-7 §10.2。

> 写作纪律：每条结论标【实测】。

## 1 欠的是什么（实测）

`socket.rs:938` 自己写着：

> **代价**：同一时刻一个 `Listen` 槽只能承载一条连接（没有 backlog）。
> 对今天的用例够用；真实服务端需要队列。已写进未决 1。

**这直接卡住 ADR-439 未决 1**：套接字激活要问「这个端口有几个待 accept」，
而**没有队列就没有这个数**。

## 2 本片做了什么（全部已回退）

| 项 | 内容 |
|---|---|
| `LISTEN_BACKLOG = 4` | 队列深度常量 |
| `Pending { used, tcp: Option<ConnState>, peer }` | 一条待 accept 的连接 |
| `Socket.pending: [Pending; 4]` + `pending_len` | 队列本体 |
| `tcp_pending_conns(slot, gen) -> Option<usize>` | 查询（ADR-439 未决 1 要的数）|
| `push_pending` / `pop_pending` | 入队 / 出队 |
| 握手完成 ⇒ 入队 + 槽退回 `Listen` | 行为改动 |
| `tcp_accept` 优先从队列取 | 行为改动 |

## 3 **失败读数（必须记）**

```
[FAIL] 0x000004ad t_tcp_retx -> failed
[FAIL] 0x000004c1 t_idle_drain -> failed
[FAIL] 0x000004c6 t_tcp_socket -> failed
[info] 0x000004d6 tcp-backlog: B1=false B2=false B3=false B4=true hs=2 after_acc=1 ⇒ false
[FAIL] 0x000004db t_tcp_syscall -> failed
```

**四条既有判据同时红**，而且 `B1=false`（`pending` 初始不是 0）、`hs=2`（握手后 pending 是 2 不是 1）。

## 4 为什么会这样（诊断）

**`B1=false` 是最关键的线索**：`pending_len` 初始应为 0，但它不是。

**推断**：`SOCK_EMPTY` 是 `const`，而 `Socket` 里 `pending_len: AtomicU32::new(0)` ——
那本身没问题。**问题更可能在 `hs=2`**：

| 现象 | 可能的成因 |
|---|---|
| `hs=2` | 握手完成被计了两次（`on_segment` 里入队 + 某处又入队）|
| `B1=false` | 前面的用例留下了 `pending` 残留（槽复用时没清零）|
| 四条既有判据红 | 握手后槽退回 `Listen` 破坏了它们的前置假设 |

**我没有验证这些推断** —— 本片在「四条既有判据红」时就停了，没有继续深挖。
**这是对的处置**：在破坏面扩大的时候继续改，只会让回退更难。

## 5 为什么本片记「未完成」

**代码零改动** —— `socket.rs` 与测试都已 `git checkout` 回退，基线 **158/158 已实测恢复**。

## 6 下次该怎么做

1. **先只做 `tcp_pending_conns`，不做行为改动** —— 让它对「无 backlog」回 0，
   那至少给 ADR-439 一个诚实的数（永远是 0，说明「当前不支持按需启动」）。
2. **再单独做队列**，且**不改握手语义** —— 只加一个「旁路记录」：
   握手完成时**额外**记一条到 `pending`，**但槽仍停在 `Established`**。
   这样既有判据不受影响，而 `pending_conns` 有了真实数据。
3. **槽复用时要清零 `pending`** —— 本片没做，`B1=false` 可能就来自这里。

**教训**：本片把「查询能力」与「行为改动」混在一片做。
**查询是加法，行为改动是乘法** —— 混在一起，失败时分不清是哪一个引起的。

## 7 未决

1. **`pending_conns` 查询** —— 用「旁路记录」实现，不改握手语义。
2. **真正的 backlog** —— 需要改握手语义 + 槽退回 `Listen`，那要先让既有判据不依赖旧语义。
3. ADR-439 未决 1 仍未解决。
4. 真机 0/51。
