# ADR-379：接收侧 SACK 解析 —— 闭环选择性重传

状态：**提议**（2026-12-07）
关联：ADR-377（发端 SACK 块）、ADR-378（选项序列化）、ADR-376（cc）；
`kernel/src/network/tcp.rs`、`tcp_conn.rs`、`socket.rs`。

> 写作纪律：每条结论标【实测】。

## 1 现状（实测）

【实测】`parse_segment` 解析了 `data_off`（头部长度），但**从未解析选项内容**：

```rust
let hdr = data_off as usize * 4;
Some(Segment { ..., data_off, payload: &seg[hdr..] })
```

`Segment` 结构里**没有 SACK 字段**。所以：

- ADR-377 让我们**发出** SACK（告诉对端我们收到了什么）；
- ADR-378 让那些块**真的进报文**；
- **但对端发给我们的 SACK，我们一个字节都没读。**

**结果是半闭环**：我们告诉对端该重传什么，却听不懂对端告诉我们该重传什么。

## 2 本片做什么

三步：

| 步 | 内容 |
|---|---|
| ① 解析 | `parse_segment` 解出 SACK 块（Kind=5），放进 `Segment.sacked` |
| ② 记录 | `ConnState` 持 `Scoreboard`，收到 ACK 时 `update(ack, sacked)` |
| ③ 重传 | 收到 3 个 dup ACK 时用 `next_hole` 找洞，**重传那个洞而不是 snd_una 处的段** |

**第 ③ 步是本片的核心**：没有它，SACK 只是被记录下来，重传行为不变。

## 3 解析（RFC 2018）

选项区从 `seg[20..hdr]`。逐项解析：

```text
Kind=0 (EOL)   => 停止
Kind=1 (NOP)   => 跳过 1 字节
Kind=5 (SACK)  => Length 字节，内含 (2..Length) 每 8 字节一块
其它 Kind      => Length 字节跳过（Length 缺失则停，不猜）
```

**畸形一律丢块不丢段**：选项坏了不代表数据坏了，段照收。

## 4 判据（能红）

| # | 判据 | 负样本 |
|---|---|---|
| R1 | 无选项时 `sacked_n == 0` | 解出垃圾块 ⇒ 红 |
| R2 | 一个 SACK 块（Kind=5, Len=10）被解出，`l`/`r` 正确 | 字节序反 ⇒ 红 |
| R3 | 两个块（Len=18）都解出 | 只解第一个 ⇒ 红 |
| R4 | `NOP` 填充被跳过（不产生块） | NOP 被当 Kind=5 ⇒ 红 |
| R5 | 畸形（Len 小于实际、Kind 未知）**丢块但段仍可解析** | 整段返回 None ⇒ 红 |
| R6 | **`next_hole` 驱动重传：洞在 [100,200) 时重传 100 而不是 snd_una** | 总重传 snd_una ⇒ 红 |

**R6 是本片的核心判据**（对应 §2 的第 ③ 步）。

## 5 风险

**`Segment` 加字段会影响所有构造点**（与 ADR-377 的 `Reply` 同样的形状）。
【实测】`Segment` 在 `parse_segment` 与 ktests 里构造。

用 `&[]` 作默认值，**解析不出 SACK 时行为与今天一致**。

## 6 未决

1. **真实乱序环境造不出来**：QEMU 的 virtio-net 不乱序，所以 R6 只能证
   「状态机按 Scoreboard 找洞」，证不了「真实网络下重传次数真的变少」。
2. **DSACK（重复 SACK）不处理** —— RFC 2883，本片不做。
3. 重传队列仍然只有**一段**（`RetxState` 的能力缺失，ADR-203 未决 1 就记着）。
   所以「重传那个洞」实际上是「把洞的序号记进 `RetxState` 再重传」——
   **一次只能重传一段**这个限制没变。
4. 真机 0/51。
