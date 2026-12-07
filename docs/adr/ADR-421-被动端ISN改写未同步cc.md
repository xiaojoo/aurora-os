# ADR-421：被动端 ISN 改写时**没有同步 `cc.snd_una`** —— 三次失败的真根因

状态：**已采纳**（2026-12-07；`ktests 158/158`、`check 40/40`）
关联：ADR-416 / 418 / 420（三次失败）、ADR-417（在途量口径）、ADR-419（ACK 推进）。

> 写作纪律：每条结论标【实测】。

## 1 测量结果（ADR-420 §6 要求的纯测量）

给 `TcpInfo` 加了只读字段 `cc_snd_una`，在 `accept` 前后各打一次：

```
accept-probe: 旧槽 snd_nxt=0x8aae9116 una=0x10000104 差=2058260498
accept-probe: 新槽 snd_nxt=0x8aae9116 una=0x10000104 差=2058260498
```

**`accept` 不是分叉点** —— 旧槽新槽完全一致。

## 2 真根因：`socket.rs:778`

```rust
if st.state == crate::network::tcp_conn::State::Listen {
    if let Some(iss) = isn_for_syn { st.iss = iss; st.snd_nxt = iss; }   // ← 只改了两个
}
```

**这一行把 `iss` 与 `snd_nxt` 改成了 `isn_for` 的值，但 `cc` 里那个 `snd_una` 还是构造时的**
`legacy_isn(slot, gen).wrapping_add(1)`。

| 字段 | 来源 | 值（实测）|
|---|---|---|
| `snd_nxt` | `isn_for(...)`（第 778 行改写）| `0x8aae9116` |
| `cc.snd_una` | `legacy_isn(slot, gen)+1`（构造时固定）| `0x10000104` |

**两者差 20 亿**，落进 `flight > 0x8000_0000 ⇒ 0` 的钳位，于是 `flight` 恒为 0、
`usable_to_send()` 恒为满额度 —— 那正是 ADR-420 看到的 `usable_after=8192`。

## 3 为什么三次都没找到

| 次 | 看的层 | 为什么没看到 778 行 |
|---|---|---|
| ADR-416 | `usable_to_send` 的算法 | 以为是「两份状态」，没往握手看 |
| ADR-418 | `cc` 的构造 | 构造**确实**一致，问题在**改写** |
| ADR-420 | `accept` 分槽 | 分槽确实一致，问题在**更早** |

**三次都在「构造」与「分槽」找，而错在「握手改写」。**

## 4 本片做什么

第 778 行改写 `iss`/`snd_nxt` 时，**同时把 `cc` 的 `snd_una` 对齐**：

```rust
if let Some(iss) = isn_for_syn {
    st.iss = iss;
    st.snd_nxt = iss;
    st.cc.set_snd_una(iss.wrapping_add(1));   // SYN 占一格
}
```

**`NewReno` 需要 `set_snd_una`** —— 那是 `host-tcp` 的纯函数层，加它要有判据。

## 5 判据（能红）

| # | 判据 | 负样本 |
|---|---|---|
| R1 | 被动握手后 `cc.snd_una == snd_nxt + 1`（SYN 占一格）| 不等 ⇒ 红 |
| **R2** | **被动握手后 `usable_to_send() > 0`** | 为 0 ⇒ 红 |
| R3 | `set_snd_una` 只改 `snd_una`，不动 `cwnd` | 动 ⇒ 红 |

**R2 是承重判据**：它正是三次失败时看到 `usable=0` 的那个量。

## 6 未决

1. **发送路径的窗口闸仍未接** —— 但本片修的是它的**真根因**。
2. **`win.snd_wnd` 仍恒为 8192**。
3. **`flight` 钳位仍无计数** —— 它把这次错位吞了三个月没人发现。
4. **真机 0/51**。
## 7 实测结果（本片完成后补记）

### 7.1 正向

```
判定=PASS qemu_rc=33   ktests: total=158 passed=158 failed=0
check: 40/40
```

### 7.2 负样本（R1/R2 精确变红）

去掉 `st.cc.set_snd_una(...)` 那一行：

```
tcpsys: 被动握手序号不同源 R1=false R2=false snd_nxt=0x337ce572 una=0x10000104 差=595387502
ktests: total=158 passed=157 failed=1
```

**差 5.95 亿**（`una` 仍是构造时的 `legacy_isn+1` = `0x10000104`）
—— 与 ADR-420 实测的 20 亿量级同一形状（只是 ISN 随机值不同）。

### 7.3 一个量具坑（必须记）

`kernel/src/network/socket.rs` **全文是 CRLF**（1261 行）。
用 `read_text`/`write_text` 编辑会把它整体转成 LF，`git diff` 会显示几千行增删。

**本片两次碰到**：第一次用 `open(encoding=utf-8)` + `write(newline=chr(10))` 写回，
再读就变成了 LF（索引错位导致断言失败）。后改用 **字节级 `open(p, "rb")` / `wb`**才正常。

**这与 AGENTS 那条「行尾」纪律同源** —— 它只列了 `tools/aurora.py` 与
`tools/make_fat32_mem.py`，而 `socket.rs` 也是 CRLF，应该一并记下。

### 7.4 读数

| 项 | 前 | 后 |
|---|---|---|
| `check` | 40/40 | **40/40** |
| `ktests` | 158/158 | **158/158** |
| 被动端握手后 `cc.snd_una` | `legacy_isn+1`（与 `snd_nxt` 差 20 亿）| **`isn_for+1`（同源）** |
