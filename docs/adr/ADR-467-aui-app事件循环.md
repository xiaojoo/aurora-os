# ADR-467：`aui-app` —— 事件循环与窗口协议客户端

状态：**已采纳**（2026-12-08；`check 42/42`、`aui-app` 测试全绿）
关联：ADR-466（S 层）、ADR-464/465（渲染）、AUI 方案 §3.2（事件循环四条硬约束）、§3.3（窗口协议）、§7.2。

> 写作纪律：每条结论标【实测】。

## 1 欠的是什么

ADR-466 §6.8 未决 1：
> **`aui-app`（事件循环）未建** —— 回调与窗口协议都在那里。

**实测现状**：`aui-app` crate **不存在**。事件与输入 syscall 已存在：

| syscall | 状态 |
|---|---|
| `SYS_INPUT_READ` / `SYS_INPUT_POLL` | ✅ 已实现 |
| `SYS_EVENT_WAIT` / `SYS_EVENT_CREATE` | ✅ 已实现 |
| `SYS_DISPLAY_*` / `SYS_SURFACE_*` / `SYS_HANDLE_*` | ✅ 已实现 |

**缺的是那个把它们组织成循环的东西。**

## 2 **AUI §3.2 四条硬约束**（本片的承重部分）

文档明写这是「本方案最容易踩坑的地方」，并举了**三次实测事故**：

| 事故 | 根因 | 读数 |
|---|---|---|
| §305 S9h | 主循环里同步 spawn | 响应 16 s → 0.03 s |
| §312 S9o | 每 tick 整帧搬 4 MB | 点击卡顿 |
| S6u | 每次扫完 8 KiB 环 | 鼠标移动卡顿 |

**四条硬约束**：

1. **单线程，任何一步不许阻塞超过一帧预算（16 ms）**。
2. **输入优先**：先取输入，再合成。反过来会「点在旧画面上」。
3. **脏区驱动**：没有脏区就一个字都不写。
4. **不能依赖「事件到了立刻醒」**：`sync.rs` 没有 wake，p99 约 16 ms。

**本片把这四条写成判据，而不是写成注释。**

## 3 本片做什么

`crates/aui-app`（依赖 `aui-core` + `aui-shell`）：

### 3.1 窗口协议消息（§3.3 的最小子集）

```rust
pub enum ClientMsg { CreateWindow { w, h }, Attach { surface }, Damage { r },
                     Commit, SetTitle, SetState }
pub enum ServerMsg { Configure { w, h, state }, FrameDone { time },
                     PointerEnter/Leave/Motion/Button/Axis, Key, Modifiers,
                     FocusIn/FocusOut, CloseRequest }
```

**只定义消息形状，不实现传输** —— 传输需要共享内存与句柄，
那是 `SYS_*` 层的事。本片只把它变成**可测的数据**。

### 3.2 事件循环（四条约束的落地）

```rust
pub struct Loop { budget_us: u32, dirty: bool, ... }
impl Loop {
    pub fn tick<F>(&mut self, input: &mut dyn InputSource, present: F) -> TickResult
}
```

**关键设计：`tick()` 把四条约束做成可验的形状**：

| 约束 | 实现 |
|---|---|
| 单线程 + 不阻塞 | `tick()` 不做任何等待；它只取一批事件就返回 |
| **输入优先** | **先**取输入；有输入就不合成（下一 tick 再合成）|
| **脏区驱动** | `dirty == false` ⇒ **不调 `present`** |
| 不依赖立刻唤醒 | `tick()` 由调用方驱动，不做 `wait` |

## 4 判据（能红）

| # | 判据 | 负样本 |
|---|---|---|
| **E1** | **无脏区 ⇒ `present` 一次都不调** | 调了 ⇒ 红 |
| **E2** | **有输入 ⇒ 本 tick 不合成（输入优先）** | 合成了 ⇒ 红 |
| **E3** | **脏区 + 无输入 ⇒ `present` 一次** | 不调 ⇒ 红 |
| **E4** | **`present` 后脏区被清** | 没清 ⇒ 红 |
| **E5** | **既有 `check` 一条不红** | 有红 ⇒ 红 |

**E1/E2 是承重判据** —— 它们就是§3.2 那两条「三次事故」的直接对应。

## 5 未决

1. **消息传输未实现** —— 只定义形状。
2. **合成器本身未建** —— 本片只做**客户端**的循环。
3. **字体渲染未做**。
4. 真机 0/51。

## 6 实测结果（本片完成后补记）

### 6.1 正向

```
aui-app: 11 passed; 0 failed
check: 42/42
gen_baseline_snapshot.py --write ⇒ tests=827 fuzz=6 checks=42
```

### 6.2 11 条测试的承重点

| 判据 | 测试 | 验什么 |
|---|---|---|
| **E1** | **`e1_no_dirty_never_presents`** / `e1b_mark_dirty_allows_one_more_present` | **1 次合成后，10 次 tick 一次都不调 `present`** |
| **E2** | **`e2_input_defers_presentation`** / `e2b_after_input_consumed_next_tick_presents` | **有输入就不合成，下一 tick 才合成** |
| **E3** | `e3_dirty_without_input_presents_once` | 脏 + 无输入 ⇒ 恰好一次 |
| **E4** | `e4_dirty_cleared_after_present` | 合成后必须清脏 |
| — | `protocol_messages_are_copy_and_comparable` / `win_state_default_is_normal` / `server_msg_configure_carries_state` / `no_input_source_returns_zero` / `tick_passes_through_multiple_inputs_in_one_poll` | 消息形状与输入源语义 |

### 6.3 负样本（两条承重判据都精确变红）

**M1：去掉「无脏区就不写」的闸门**
```
test tests::e1_no_dirty_never_presents ... FAILED
test result: FAILED. 10 passed; 1 failed
```

**M2：去掉「输入优先」的推迟**
```
test tests::e2_input_defers_presentation ... FAILED
test tests::e2b_after_input_consumed_next_tick_presents ... FAILED
test tests::tick_passes_through_multiple_inputs_in_one_poll ... FAILED
test result: FAILED. 8 passed; 3 failed
```

**M1 对应 §3.2 第 3 条（脏区驱动），M2 对应 第 2 条（输入优先）。**
**两条都直接对应§3.2 那三次实测事故。**

### 6.4 **一个静默失败（必须记）**

我第一次跑 `crates.toml` 登记脚本时，它输出：
```
already
```

**我以为已经登记了，实际上只有一行注释提到 `aui-app`。**

```
$ Select-String -Path docs\architecture\crates.toml -Pattern 'aui-app'
53: # **本 crate 不定义回调** —— 事件由 `aui-app` 的事件循环接，
```

**脚本的判断是 `if "aui-app" not in s` —— 它匹配到了那行注释。**

**这是「子串匹配当成了登记存在」**（ADR-450 第四条纪律的又一个实例）。
修正后改成匹配 `crate.aui-app = "aui-app"`。

### 6.5 读数

| 项 | 前 | 后 |
|---|---|---|
| `check` | 42/42 | **42/42** |
| `host_tests`（基线）| 816 | **827**（+11）|
| workspace 成员 | 30 | **31** |
| **`aui-app`** | ❌ 无 crate | **✅ 11 条测试** |

### 6.6 **§3.2 四条硬约束的落地情况**

| 约束 | 状态 |
|---|---|
| 单线程 + 不阻塞 | ✅ `tick()` 不做任何等待（无 `wait`、无循环）|
| **输入优先** | ✅ **E2 实测** |
| **脏区驱动** | ✅ **E1 实测** |
| 不依赖立刻唤醒 | ✅ `tick()` 由调用方驱动 |

**四条都有判据，而不是写成注释。**

### 6.7 **诚实边界**

| 项 | 状态 |
|---|---|
| **事件循环（四条约束）** | ✅ **已达成** |
| **窗口协议消息形状** | ✅ 已定义 |
| **消息传输** | ❌ **未实现** |
| **合成器本身** | ❌ **未建** |
| **字体渲染** | ❌ 未做 |
| **视觉基线 PNG** | ❌ 未建 |

**「循环形状对了」≠「能跑起来」** —— 还需消息传输与合成器。

### 6.8 未决

1. **消息传输未实现**。
2. **合成器本身未建** —— 本片只做客户端循环。
3. **字体渲染未做**。
4. **视觉基线 PNG 未建**。
5. 真机 0/51。
