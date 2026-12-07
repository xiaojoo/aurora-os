# ADR-425：`rcv_wnd` 必须反映**真实剩余容量** —— 承诺与能力脱节

状态：**提议**（2026-12-07）
关联：ADR-423（对端窗口）、§6.6；`kernel/src/network/socket.rs`、`tcp_conn.rs`。

> 写作纪律：每条结论标【实测】。

## 1 欠的是什么（实测）

| 项 | 值 | 出处 |
|---|---|---|
| `rcv_wnd` | **8192**（恒定，从不改变）| `tcp_conn.rs:326` / `:350` |
| 接收队列容量 | **8 个数据报** | `socket.rs:29` `SOCK_RX_QUEUE` |
| 队列满时 | **丢新包** | `socket.rs:433` `return false` |

**我们向对端承诺了 8192 字节的接收窗口，而实际只能排 8 个包。**

后果：对端按 8192 发送 ⇒ 队列满 ⇒ **静默丢包** ⇒ 对端只能等 RTO 重传。

**这不是「窗口没生效」，是「窗口在说谎」。**

## 2 本片做什么

`rcv_wnd` 改成**由队列剩余容量算出**：

```rust
pub fn rcv_wnd_avail(&self) -> u16 {
    let free = SOCK_RX_QUEUE.saturating_sub(self.rx_count.load(Ordering::Acquire) as usize);
    (free * UDP_PAYLOAD_MAX) as u16   // 每个槽能装多少字节
}
```

**注意**：这个函数在 `socket.rs`（有队列的地方），而 `rcv_wnd` 在 `tcp_conn.rs`。
所以真正的接线是「`tcp_on_segment` 把剩余容量写进 `st.rcv_wnd`」。

## 3 判据（能红）

| # | 判据 | 负样本 |
|---|---|---|
| R1 | 队列空时 `rcv_wnd` = 满额 | 恒定 ⇒ 红 |
| **R2** | **队列占用后 `rcv_wnd` 变小** | 不变 ⇒ 红 |
| **R3** | **队列满时 `rcv_wnd == 0`**（对端必须停发）| 非 0 ⇒ 红 |
| R4 | 取走一个后 `rcv_wnd` 恢复 | 不恢复 ⇒ 红 |

**R3 是承重判据**：零窗口是 TCP 让对端停发的**唯一机制**。
它不生效，流控就完全靠丢包 —— 那是真实的性能缺陷。

## 4 未决

1. **不做窗口缩放**。
2. **不做 persist 定时器**（零窗口后探测 1 字节）—— `needs_probe` 已有判定，但没接线。
3. **真机 0/51**。
## 5 实测结果（本片完成后补记）

### 5.1 正向

```
tcp-conn-rcvwnd: R1=true R2=true R3=true R4=true empty=11776 full=0 back=1472 filled=8
判定=PASS qemu_rc=33   ktests: total=158 passed=158 failed=0
check: 40/40
```

**`empty=11776 → full=0 → back=1472`**：队列满时窗口真的变成 0（对端必须停发），
取走一个后恢复到 1472。`filled=8` 即 `SOCK_RX_QUEUE`。

### 5.2 负样本（R2/R3 精确变红）

把 `st.rcv_wnd` 改回恒定值：

```
tcp-conn-rcvwnd: R1=true R2=false R3=false R4=true empty=8192 full=8192 back=8192 filled=8
ktests: total=158 passed=157 failed=1
```

**`full=8192`** —— 队列已经满了（`filled=8`）却仍告知对端 8192。
那就是「窗口在说谎」的直接证据。

### 5.3 读数

| 项 | 前 | 后 |
|---|---|---|
| `check` | 40/40 | **40/40** |
| `ktests` | 158/158 | **158/158** |
| `rcv_wnd` | 恒 8192（与队列容量无关）| **由剩余槽位算出** |
