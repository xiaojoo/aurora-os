# ADR-499：`clear()` 漏了闸门是真缺陷，但**整屏冻结会破坏判据**

状态：**已采纳（一个真缺陷已修；一个尝试已回滚）**（2026-12-08）
关联：ADR-498（图案被 fbcon 清掉）、ADR-355 §2.3（显示所有权闸）。

> 写作纪律：每条结论标【实测】。

## 1 **一个真缺陷：`clear()` 漏了闸门**【读源码确认】

`fbcon` 模块头写着（`fbcon.rs:4-7`）：

> 本模块带一个一次性闸门 [`FROZEN`]：`freeze_band()` 一旦调用，
> **之后所有写入都是 no-op**。

实际情况：

| 函数 | 查 `FROZEN` 了吗 |
|---|---|
| `print_line` | ✅ `if Self::frozen() \|\| gfx_owns_display() { return 0; }` |
| `put_char` | ✅ 同上 |
| **`clear`** | **❌ 没查，直接 `put_abs` 整屏刷** |

**这是文档与代码不符** —— 模块头说「所有写入」，而 `clear()` 绕过了它。

### 1.1 修法（已采纳）

```rust
pub fn clear(&self, f: &Frame) {
    // 与 `print_line` / `put_char` 同一道闸（ADR-355 §2.3）。
    if Self::frozen() || crate::display::submit::gfx_owns_display() {
        return;
    }
    ...
```

同时新增了 `freeze_all()`（只关闸、不画），与 `freeze_band()`（先写带文字再关闸）区分。

## 2 **但「整屏冻结」会破坏判据**【实测】

尝试：在 `t_fb_pattern` 打完「图案就绪」后立即 `Term::freeze_all()`。

```
run-22592: [test] t_display_submit -> ok      [test] t_display_submit_live -> ok
run-22593: [test] t_display_submit -> ok      [test] t_display_submit_live -> ok
run-22594: [FAIL] t_display_submit -> failed  [FAIL] t_display_submit_live -> failed
          ↑ 加了 freeze_all() 之后
```

**两个用例从 `ok` 变成 `failed` —— 冻结把它们必需的写屏也挡住了。**

**已回滚该调用。** 回滚后实测：

```
[test] 0x00000134 t_fb_pattern -> ok
[test] 0x0000013a t_display_submit -> ok
[test] 0x00000140 t_display_submit_live -> ok
[info] auicalc: V1=true V2=true V3=true V4=true W1=true W2=true W3=true ⇒ true
```

## 3 为什么冻结不是答案

`FROZEN` 是**一次性且不可撤销的全局闸门**。用它保护一幅图案，
代价是**后面所有需要写屏的用例都停摆**。

| 方案 | 代价 |
|---|---|
| 全局 `freeze_all()` | ❌ 带崩 `t_display_submit` 系列 |
| 把 `shoot_settle_s` 改小 | ❌ 赌时朻，取决于机器快慢 |
| **换锚点到一个不会被清的时朻** | ✅ **推荐** |

## 4 下一片的正确方向

`t_fb_pattern` 的图案在 `0x130` 就绪，而紧接着 `0x13b` 的 `t_display_submit`
会把它清掉。**两者相隔不到 1 秒。**

所以正确做法是**在 `t_fb_pattern` 内部完成截图所需的一切**：

1. **把宿主机截图提前到 `t_fb_pattern` 本身** —— 不靠后续用例不清屏。
2. **或者在 `t_fb_pattern` 里用 `ACQUIRE`（拿到显示所有权）** —— 那道闸会让
   `clear()` 与 `print_line` 都 no-op，而 `t_display_submit` 自己会 ACQUIRE/RELEASE，
   不受影响。**这条最有希望。**

## 5 读数

```
check: 42/42
判定=FAIL qemu_rc=35  （handles,framebuffer）—— 唯一 FAIL 是既有的 t_mm_huge_2m
[test] t_fb_pattern -> ok
[test] t_display_submit -> ok
[test] t_display_submit_live -> ok
auicalc: V1=true V2=true V3=true V4=true W1=true W2=true W3=true ⇒ true
```

## 6 **诚实边界**

| 项 | 状态 |
|---|---|
| **`clear()` 漏闸门是真缺陷** | ✅ **已读源码确认并修复** |
| **`freeze_all()` 已新增** | ✅ 已新增（但当前无调用者）|
| **整屏冻结会破坏判据** | ✅ **已实测（两个用例变红）** |
| **已回滚** | ✅ **已实测恢复** |
| **G8 对账通过** | ❌ **未达成** |

**这一片的价值在于：它用一次回滚证明了「冻结」不是对的工具，**
**并且顺手修掉了一个真存在的闸门漏洞。**

## 7 未决

1. **G8 对账未通过** —— 需改用 ACQUIRE 或提前截图。
2. **`t_mm_huge_2m` 既有失败**。
3. **计算器界面未画**。
4. 真机 0/51。
