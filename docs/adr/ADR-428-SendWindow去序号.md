# ADR-428：`SendWindow` 不再持有序号 —— 根治「两份状态」

状态：**提议**（2026-12-08）
关联：ADR-414（引入 `SendWindow`）、ADR-417/422/427（三次被同一问题绊倒）、§6.6。

> 写作纪律：每条结论标【实测】。

## 1 欠的是什么（实测）

`SendWindow` 自带 `snd_una` / `snd_nxt`，而 `ConnState` 也有一份。**同一个事实存了两处。**

这份重复已经绊倒三次：

| 片 | 症状 | 当时的「修法」 |
|---|---|---|
| ADR-417 | `usable_to_send()` 用 `win` 的在途量，与实际不符 | 改用 `cc.snd_una()` —— **绕过** |
| ADR-422 | 发送路径窗口闸首次被误拦 | 改用 `snd_nxt - cc.snd_una()` —— **绕过** |
| ADR-427 | `win.on_ack_segment` 恒拒所有 ACK | 调用前手工对齐 `win.snd_nxt/snd_una` —— **绕过** |

**三次都是「绕过」，没有一次是「消除」。** 于是第四、第五次还会来。

## 2 本片做什么

把序号从 `SendWindow` 里**拿掉**，改成由调用方传入：

```rust
pub struct SendWindow {
    pub snd_wnd: u32,
    wl1: u32,
    wl2: u32,
}

impl SendWindow {
    pub const fn new(wnd: u32) -> Self;
    /// 在途量由调用方算好传入（唯一来源是 `ConnState`）。
    pub fn usable(&self, cwnd: u32, in_flight: u32) -> u32;
    pub fn on_ack_segment(&mut self, seg_seq: u32, seg_ack: u32, seg_wnd: u32,
                          snd_una: u32, snd_nxt: u32) -> bool;
    pub fn needs_probe(&self, in_flight: u32) -> bool;
}
```

**`on_send()` 直接删掉** —— 它唯一的作用就是推进那份重复的 `snd_nxt`，而 `ConnState` 自己会推。

## 3 为什么这是根治而不是又一次绕过

| 之前 | 本片 |
|---|---|
| 两份序号，靠人记得同步 | **只有一份**（在 `ConnState`）|
| 忘了同步 ⇒ 静默错误 | **忘了传参数 ⇒ 编译错** |
| 每次都要「调用前对齐」 | 结构上不可能不同步 |

**关键**：这是把「运行期纪律」换成「编译期约束」。ADR-421 的教训是「钳位会掩盖错位」，
而这里的教训同类 —— **重复的状态会掩盖不同步**。

## 4 判据（能红）

| # | 判据 | 负样本 |
|---|---|---|
| N1 | `usable()` 按传入的在途量算 | 忽略参数 ⇒ 红 |
| **N2** | **`on_ack_segment` 用传入的 `snd_una/snd_nxt` 判合法性** | 用内部值 ⇒ 红 |
| N3 | `needs_probe()` 按传入的在途量算 | 忽略 ⇒ 红 |
| **N4** | **`ConnState` 侧不再有「调用前对齐」代码** | 留着 ⇒ 红 |

**N4 是承重判据**：它是「根治」与「又绕过一次」的分界线。

## 5 未决

1. **`wl1`/`wl2` 仍留在 `SendWindow`** —— 它们是「上次更新窗口的段」，不是连接序号，
   留在窗口里是对的。
2. **真机 0/51**。
## 6 实测结果（本片完成后补记）

### 6.1 正向

```
tcp-conn-nowinseq: N1=true N2=true N3=true N4=true wnd=3072
判定=PASS qemu_rc=33   ktests: total=158 passed=158 failed=0
check: 40/40   host-tcp: 132/132
```

### 6.2 负样本（N1 精确变红）

让 `usable()` 忽略传入的 `in_flight`：

```
tcp-conn-nowinseq: N1=false N2=true N3=true N4=true wnd=3072
ktests: total=158 passed=157 failed=1
```

**只有 N1 变** —— N2/N3 分别验 `on_ack_segment` 与 `needs_probe`，不会被它带红，说明四条确实独立。

### 6.3 本片同时消掉的一个隐形重复

`usable_to_send()`（`tcp_conn.rs`）曾经**自己重算了一遍钳位**（ADR-417/424），
而本片新增的 `in_flight()` 也要算同一件事 —— **算法写两遍就是下一个「两份状态」**。
现在 `usable_to_send()` 直接调 `self.in_flight()`，钳位与计数只在一处。

### 6.4 读数

| 项 | 前 | 后 |
|---|---|---|
| `check` | 40/40 | **40/40** |
| `ktests` | 158/158 | **158/158** |
| `host-tcp` 実例 | 132/132 | **132/132**（用例已改写）|
| `SendWindow` 持有的序号对数 | 2 份（与 `ConnState` 重复）| **0 份** |
| 「调用前对齐」代码 | 2 行（ADR-427）| **已删** |
