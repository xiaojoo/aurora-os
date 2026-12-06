# ADR-376：WP-3 网络接线第一片 —— NewReno 拥塞控制接进内核发送路径

状态：**提议**（2026-12-07）
关联：ADR-266（`host-tcp` 的接入先例，只接了 `isn`）、WP-3（服务器线第三片）；
`kernel/src/network/tcp_conn.rs`、`kernel/src/network/socket.rs`。

> 写作纪律：每条结论标【实测】。

## 1 现状（实测）

【实测】`cargo test -p host-tcp` **132 passed**。纯函数层齐全：

| 文件 | 内容 | 内核接线状态 |
|---|---|---|
| `cc.rs` | NewReno（RFC 6582 部分确认 + recover 点） | **未接** |
| `rto.rs` | RFC 6298 RTO 估计 | **未接**（内核用 `RETX_BASE_US` 常量达到同口径） |
| `sack.rs` | SACK 块管理 | **未接** |
| `reasm.rs` | 乱序重组 | **未接** |
| `window.rs` | 发送窗口 | **未接** |
| `isn.rs` | ISN 生成 | ✅ 已接（ADR-266，`isn_source.rs`） |

【实测】`tcp_conn.rs` 里有 `RETX_BASE_US = 1_000_000` 与 `backoff_us`，但**没有 `cwnd`/`ssthresh`** ——
发送路径完全不按拥塞窗口限流。

## 2 本片做什么：只接 `cc`

**只接 NewReno，不接 `sack`/`reasm`/`window`。** 理由：

1. **一片只做一件事**。四个模块一起接，红了说不清是谁；
2. `cc` 是**发送路径**的闸（`cwnd` 决定能发多少），它单独接上就能量出行为变化；
3. `sack`/`reasm` 是**接收路径**的优化，接上要改 `socket.rs` 的收包逻辑 —— 那是另一片。

## 3 接法：`ConnState` 里持有一个 `NewReno`

```rust
pub struct ConnState {
    // ...既有字段...
    /// **ADR-376**：拥塞控制。`snd_una` 在握手完成时初始化为 ISS+1。
    cc: host_tcp::cc::NewReno,
}
```

三个调用点：

| 事件 | 调用 | 效果 |
|---|---|---|
| 收到 ACK | `cc.on_ack(ack, snd_nxt)` | 慢启动/拥塞避免/快速重传 |
| RTO 超时 | `cc.on_timeout(snd_nxt)` | `cwnd` 回 IW，`ssthresh` 减半 |
| 决定能否再发 | `flight < cc.cwnd()` | **这是本片真正改变行为的地方** |

## 4 判据（能红）

| # | 判据 | 负样本 |
|---|---|---|
| W1 | 握手后 `cwnd == IW_SEGMENTS * MSS`（10 段） | 初始化为 1 段 ⇒ 红 |
| W2 | 每收到一个新 ACK，`cwnd` 增长（慢启动期翻倍） | 不调 `on_ack` ⇒ `cwnd` 不变 ⇒ 红 |
| W3 | 三个 dup ACK 触发快速重传，`cwnd` 减半 | 不接 dup 检测 ⇒ 只等 RTO ⇒ 红 |
| W4 | RTO 超时后 `cwnd` 回到 IW、`ssthresh` 减半 | 只重传不调 `on_timeout` ⇒ `cwnd` 不变 ⇒ 红 |
| W5 | **`flight >= cwnd` 时不再发新数据** | 删掉那道闸 ⇒ 一次全发出去 ⇒ 红 |

**W5 是本片的核心**：没有它，`cc` 只是一个被调用但不起作用的装饰。

## 5 风险

**最大的风险是「接上之后网速变慢」。** 今天不限流（一次全发），接上之后受 `cwnd` 限制。
本机 QEMU 的 virtio-net 延迟极低，`cwnd` 增长会很快追上，但**初次连接的慢启动阶段会变慢**。

这条必须实测，不能假设。如果变慢到影响既有用例，就要考虑：
- 提高 `IW_SEGMENTS`（RFC 6928 已经是 10）；
- 或者承认「慢启动本来就该慢」，把既有用例的超时调大。

## 6 未决

1. `sack`/`reasm`/`window`/`rto` **本片不接**。
2. 拥塞控制的**真实网络行为**（丢包、乱序、RTT 变化）在本机 QEMU 里造不出来，
   所以 W1–W5 只能证「状态机按 RFC 走」，证不了「真实网络下更快」。
3. 真机 0/51。
