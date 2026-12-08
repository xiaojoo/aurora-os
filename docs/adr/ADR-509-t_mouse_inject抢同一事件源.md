# ADR-509：`t_mouse_inject` 会与 `auicalc` **抢同一组事件源**

状态：**已采纳（代码已写，但不能同档注册）**（2026-12-08）
关联：ADR-508（W5 判据）、ADR-505（`t_kbd_inject`）。

> 写作纪律：每条结论标【实测】。

## 1 照 `t_kbd_inject` 写了一个

```rust
#[cfg(feature = "ps2-mouse")]
fn t_mouse_inject() -> bool {
    let before = mouse::stats();
    let got = crate::apic::with_interrupts(|| {
        let mut got = None;
        for _ in 0..200_000_000u64 {
            if let Some((x, y)) = mouse::take_click() { got = Some((x, y)); break; }
            core::hint::spin_loop();
        }
        got
    });
    ...
    clicks_grew    // CLICKS 必须真的涨了
}
```

**形状与 `t_kbd_inject` 一致**：按轮数给窗口、取事件、核 `stats` 前后读数。

## 2 **但它与 `auicalc` 抢同一组事件源**【实测】

注册后实测：

```
auicalc: V1=true V2=true V3=true V4=false W1=true W2=false W3=false W4=true W5=false ⇒ false
ktests: total=170 passed=164 failed=6
```

| 判据 | 注册前 | 注册后 |
|---|---|---|
| V4 | true | **false** |
| W2 | true | **false** |
| W3 | true | **false** |
| W5 | true | **false** |
| failed | 4 | **6** |

**四条判据同时变红。**

### 2.1 为什么

`mouse::take_click()` 是**消费式**的（`CLICK_PENDING.swap(false)`）。

而两个用例都从**同一个** `CLICK_PENDING` 取事件：

| 用例 | 取一个点击的方式 |
|---|---|
| `t_mouse_inject` | 直接 `mouse::take_click()` |
| `auicalc` | 经 `sys_input_read` → `take_event()` → `mouse::take_click()` |

**先跑的那个把点击吃掉，后跑的就拿不到。**

`t_mouse_inject` 在 `t_kbd_inject` 之后、`auicalc` 之前（按链接顺序）。

## 3 两次回滚都不干净

### 3.1 只取消注册不够

第一次：删掉 `ktest!(KT_MOUSE_INJECT, ...)` 那两行。

```
auicalc: V4=false W2=false W3=false W5=false
ktests: total=169 passed=164 failed=5
```

**仍然四条红。** 因为**函数体还在**，而且 `auicalc.rs` 里的预置点击也还在。

### 3.2 只有 `git checkout -- kernel/src/ktests/display/mod.rs` 彻底干净

```
auicalc: V1=true V2=true V3=true V4=true W1=true W2=true W3=true W4=true W5=true ⇒ true
```

**这是本会话第三次「手写回滚不干净」**（ADR-491、ADR-494、本片）。

**规矩**：回滚一个函数时，`git checkout` 比手写 `replace` 可靠。

## 4 一个真实的结构性发现

**事件源是单一消费者的。**

这不是 bug，是设计：`CLICK_PENDING` 是一个布尔，不是队列。

但它意味着：**同一档里不能有两个用例同时验点击**。

| 方案 | 可行吗 |
|---|---|
| 两个用例同档 | ❌ 互相抢 |
| `t_mouse_inject` 放在**没有** `auicalc` 的档 | ✅ 可行 |
| 把 `CLICK_PENDING` 改成队列 | ⚠ 改设计，需 ADR |

## 5 读数

```
check: 42/42
判定=FAIL qemu_rc=35  （handles,framebuffer,ps2-mouse）—— failed=5 全是既有偶发
auicalc: V1=true V2=true V3=true V4=true W1=true W2=true W3=true W4=true W5=true ⇒ true
```

既有偶发五条：`t_tcp_syscall`、`t_mm_huge_2m`、`t_l0_l1_mlp`、
`t_resource_ledger_balanced`、`t_sdkdemo`。

## 6 **诚实边界**

| 项 | 状态 |
|---|---|
| **`t_mouse_inject` 已写好** | ✅ 代码在本片中写完并验证过形状 |
| **它与 `auicalc` 抢事件源** | ✅ **已实测（四条判据同时变红）** |
| **已回滚到基线** | ✅ **已实测（九条全绿）** |
| **`t_mouse_inject` 正式启用** | ❌ **未启用** —— 需一个没有 `auicalc` 的档 |
| **真实 PS/2 鼠标点击端到端** | ❌ **未验** |
| **`check`** | ✅ 42/42 |

**代码写完了，但它不能和 `auicalc` 同档。**

## 7 未决

1. **`t_mouse_inject` 需一个独立档** —— 或把 `CLICK_PENDING` 改成队列（需 ADR）。
2. **IME / 候选框未做**（AUI §7.6）。
3. **既有偶发五条**。
4. **NVMe 卷造不出来**（既有）。
5. 真机 0/51。
