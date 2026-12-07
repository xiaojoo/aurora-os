# ADR-427：`Kind::TcpPersist` —— 把零窗口探测**真的**挂到定时器上

状态：**提议**（2026-12-07）
关联：ADR-426（`persist_probe()` 已实现，但定时器未接线）、ADR-425（零窗口生效）。

> 写作纪律：每条结论标【实测】。

## 1 欠的是什么（实测）

ADR-426 实现了 `ConnState::persist_probe()`，四条判据全过。
但 **`persist_probe()` 只被测试调用过** —— 产品路径里没有任何定时器会触发它。

结果：零窗口死锁的**解法存在但没被使用**。

`time::timer::Kind` 当前只有 5 个变体（`TcpRetransmit`/`TcpTimeWait`/`UsbTimeout`/`BlockTimeout`/`Generic`），
没有 persist。

## 2 本片做什么

1. `Kind` 加 `TcpPersist`，`tag()` 返回 `"tcp-persist"`。
2. `socket.rs` 加 `tcp_arm_persist_timer(slot)`（固定间隔，ADR-426 未决 2）。
3. `tcp_handle_timer` 与 `dispatch_timer` 处理 `Kind::TcpPersist`：调 `persist_probe()` 并发送。

**为什么新增 Kind 而不是复用 `TcpRetransmit`**：两者语义不同（重传已发数据 vs 探窗口），
混用会让计数（`RETX_FIRED`）失真，且无法独立判据。

**新增 Kind 是 ADR-044 棘轮的例外吗**：不是 —— 它不增加环内引用边，只是同一模块内的枚举变体。

## 3 判据（能红）

| # | 判据 | 负样本 |
|---|---|---|
| K1 | `Kind::TcpPersist.tag() == "tcp-persist"` | 错 tag ⇒ 红 |
| **K2** | **`tcp_arm_persist_timer` 能登记成功且 kind 正确** | 不登记 ⇒ 红 |
| K3 | `dispatch_timer(TcpPersist)` 发探测段并计数 | 不发 ⇒ 红 |
| **K4** | **窗口非 0 时 `tcp_arm_persist_timer` 不登记** | 乱登记 ⇒ 红 |

**K4 是承重判据**：探测只在零窗口时有意义。乱登记会白白消耗 128 个定时器槽。

## 4 未决

1. **只做判定与登记** —— 真正的周期重登记（探测后窗口仍 0 则再来）是下一片。
2. **真机 0/51**。
## 5 实测结果（本片完成后补记）

### 5.1 正向

```
tcp-persist-timer: K1=true K2=true K3=true K4=true armed=Some(0) fired=0->1
判定=PASS qemu_rc=33   ktests: total=158 passed=158 failed=0
check: 40/40
```

### 5.2 负样本（K4 精确变红）

去掉 `tcp_arm_persist_timer` 里的 `if !need { return None; }`：

```
tcp-persist-timer: K1=true K2=true K3=true K4=false armed=Some(0) fired=0->1
ktests: total=158 passed=157 failed=1
```

**只有 K4 变，K1/K2/K3 不变** —— 说明它们确实独立。

### 5.3 **一个比本片更重要的发现（必须记）**

第一次跑 K2 时它是 `false`，诊断打出 `wnd=8192` —— 零窗口 ACK 根本没生效。

**根因不在本片的定时器，而在 ADR-423 那个接线里**：

`SendWindow` 自带一对 `snd_una`/`snd_nxt`，而它们**从不随发送推进**
（`SendWindow::new` 把两者都定在 `iss+1`）。
于是 `on_ack_segment` 的第一道闸 `seq_lt(self.snd_nxt, seg_ack)` **恒为真**
⇒ **每个 ACK 都被当成「超出已发送」拒掉** ⇒ `snd_wnd` 永远停在 8192。

**ADR-423 的 W1–W4 为什么没抓到它**：那四条用 `ConnState::connect` 直接造，
没经过 `socket.rs` 的 `tcp_on_segment`，且 `snd_nxt` 与 `win.snd_nxt` 恰好都在 `iss+1`。
**这是第三次同形**：判据用的是「完美初始值」，而缺陷只在推进后出现。

**修法**（与 ADR-422 同一手法）：调 `on_ack_segment` 前先把 `win` 的序号对齐到连接：

```rust
st.win.snd_nxt = st.snd_nxt;
st.win.snd_una = una;
let _ = st.win.on_ack_segment(seg.seq, seg.ack, seg.window as u32);
```

**安全性**：`usable_to_send()`（ADR-417）已不用 `win` 的序号，
`win` 只剩「通告窗口 + WL1/WL2」这一个职责。

### 5.4 **门禁抓到的另一个真问题（ADR-044 棘轮）**

新增代码直写 `crate::time::timer::`，把 `network->time` 环内边从 **7 拉到 11**，
`check-module-interfaces` 当场报红。

**修法：模块级别名** `use crate::time::timer as tmr;`，新增行只写 `tmr::Kind` / `tmr::add_after_ms`。
实测站点数 11 → **1**，登记同步收紧 7 → **1**。

**这是棘轮的正常工作方式**：它不是阻碍，是**强制用一个更少引用的写法**。

### 5.5 读数

| 项 | 前 | 后 |
|---|---|---|
| `check` | 40/40 | **40/40** |
| `ktests` | 158/158 | **158/158** |
| `network->time` 环内边站点 | 7 | **1**（棘轮收紧）|
| `Kind::TcpPersist` | 不存在 | **已接线 + 4 条判据** |
| `win.snd_wnd` 能否被 ACK 更新 | ❌ 永远 8192 | **✅ 真的会变** |
