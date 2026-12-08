# ADR-503：**输入通道受 `ps2-kbd` 特性门控** —— 按键进不到应用

状态：**已采纳（根因已定位，修法待下一片）**（2026-12-08）
关联：ADR-502（输入通道接上）、ADR-392（事件通道）。

> 写作纪律：每条结论标【实测】。

## 1 **按键注入本身是成功的**【实测】

QMP `input-send-event` 注入 `5`、`plus`、`3`：

```
key down: {'return': {}}
key up: {'return': {}}
injected 5 + 3
```

**QEMU 接受了三个按键事件。**

## 2 **但应用一个都没收到**【实测】

```
auicalc: info_ret=32 ... acq=0 ... prog=35 done=0x1
```

**`acq=0`** —— 我把 `handled`（处理过的事件数）存在 `acquire` 槽，它是 0。

## 3 **根因：事件通道整体受 `ps2-kbd` 特性门控**【读源码确认】

`kernel/src/sched/user.rs:7460-7495`：

```rust
fn take_event() -> Option<Event> {
    #[cfg(feature = "ps2-kbd")]
    {
        if let Some(ch) = crate::input::kbd::read_char() {
            return Some(Event::key(ch));
        }
    }
    #[cfg(feature = "ps2-mouse")] { ... }
    None
}

fn peek_event() -> bool {
    let mut any = false;
    #[cfg(feature = "ps2-kbd")]
    { any |= crate::input::kbd::has_char(); }
    ...
}
```

**两个函数都在 `#[cfg(feature = "ps2-kbd")]` 里。**

| 档 | `ps2-kbd` | 能拿到事件吗 |
|---|---|---|
| `handles,framebuffer` | ❌ | **不能** —— `take_event()` 永远返 `None` |
| `handles,framebuffer,ps2-kbd` | ✅ | 应该能 |

**而 `sys_input_grab` 也是同一个门：**

```rust
fn sys_input_grab(_frame: &TrapFrame) -> u64 {
    #[cfg(feature = "ps2-kbd")]
    crate::input::kbd::set_ui_capture(true);
    0
}
```

**本档没有 `ps2-kbd` ⇒ GRAB 是空操作、POLL 永远 0、READ 永远拿不到。**

### 3.1 为什么上一片「通道接上了」仍然通过了判据

因为 `auicalc` 的七条判据（V1–V4、W1–W3）**没有一条问「按键处理了几个」**。
它们只验「界面画对了」。

**所以「接上了」与「能工作」是两回事 —— 而判据只验了前者。**

## 4 **一个尝试与它的结果**【实测】

尝试：加 `ps2-kbd` 档。

```
auicalc: info_ret=32 ... acq=0 ... prog=25 done=0x0
auicalc: V1=false ...
```

**仍然 `acq=0`，且 `prog=25 done=0x0` —— 程序卡在输入循环里。**

说明：即使有了特性，**循环上限与按键到达的时朻对不上** ——
程序在按键到来之前已经轮询完 2000 次。

## 5 下一片要怎么修

1. **`ps2-kbd` 必须在档里** —— 否则整个通道是死的。
2. **等待方式要换**：不能用「轮询 N 次」，而要「等到事件或超时」。
   内核没有 sleep syscall，所以可行的是：
   - **用 `SYS_EVENT_WAIT`（93 号）** 等带超时的事件；
   - 或在 ktest 侧**先注入按键再放行程序**。
3. **判据要加一条**：「按键处理数 ≥ 1」。
   当前七条都不问这件事 —— **这是判据的缺口**。

## 6 读数

```
check: 42/42
判定=FAIL qemu_rc=35  （handles,framebuffer）—— 唯一 FAIL 是既有的 t_mm_huge_2m
auicalc: V1=true V2=true V3=true V4=true W1=true W2=true W3=true ⇒ true
```

## 7 **诚实边界**

| 项 | 状态 |
|---|---|
| **按键注入本身成功** | ✅ **已实测（QEMU 接受三个事件）** |
| **应用收不到事件** | ✅ **已实测（`acq=0`）** |
| **根因：事件通道受 `ps2-kbd` 门控** | ✅ **已读源码确认** |
| **加 `ps2-kbd` 后仍拿不到** | ✅ **已实测（时朻对不上）** |
| **按键真正驱动计算器** | ❌ **未达成** |

**这一片把「按键为什么没生效」分成两层：**
**通道被特性门控（确定性的）+ 时朻对不上（实现的）。**

## 8 未决

1. **按键真正驱动计算器未达成** —— 需 `ps2-kbd` + 正确的等待方式。
2. **判据缺口**：七条判据都不问「按键处理数」。
3. **鼠标点击驱动未接**。
4. **IME / 候选框未做**（AUI §7.6）。
5. **`t_mm_huge_2m` 既有失败**。
6. 真机 0/51。
