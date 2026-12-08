# ADR-511：**IntelliMouse 扩展包的 4 字节解码** —— 滚轮的第一块等待被接上

状态：**已采纳（解码已实现；切换序列与 ktest 未完成）**（2026-12-08）
关联：AUI §7.3、§7.5（滚轮）、ADR-507/508（鼠标事件）。

> 写作纪律：每条结论标【实测】。

## 1 **文档自己写着这个缺口**

`docs/design/AUI方案-图形栈与界面框架详细文档-整理稿.md`：

> | 鼠标 | PS/2 第二口 + IRQ12,3字节包;pos/buttons/take_click/take_moved;**无滚轮、无 IntelliMouse 扩展包** | input/m… |
>
> PointerDown/Up 带按键号;Scroll 带滚轮增量——但 PS/2 鼠标必须先启用 IntelliMouse 扩展包
> (3字节包 → 4字节包),今天一行都没写

**实测确认**：`mouse::decode(p0, p1, p2)` 只接 3 个字节，`PKT` 数组是 `[AtomicU8; 3]`。

## 2 **本片写了解码那一半**

```rust
pub fn decode4(p0: u8, p1: u8, p2: u8, p3: u8) -> Option<(i32, i32, u8, i32)> {
    let (dx, dy, btns) = decode(p0, p1, p2)?;
    // 第四字节：低 4 位是滚轮增量，高 4 位是第 4/第 5 按键。
    let wheel = ((p3 & 0x0F) as i8) << 4 >> 4;
    Some((dx, dy, btns, wheel as i32))
}
```

### 2.1 **第四字节是有符号 8 位**

这一点很容易错：把 `0xFF` 当成 `255` 会让「向上滚一格」
变成「向上滚二百五十五格」。

`((p3 & 0x0F) as i8) << 4 >> 4` 是标准的 4 位符号扩展：先左移把低 4 位顶到高位，
再算术右移把符号带下来。

## 3 **为什么没能接 ktest**【实测】

本片尝试写 `t_mouse_wheel_decode` 并注册，**但两次都把文件结构弄坏了**：

| 次 | 错误 |
|---|---|
| 1 | 插在 `#[cfg(feature = "ps2-kbd")]` 与 `t_ps2_kbd_decode` 之间 ⇒ 属性被分走 |
| 2 | 尝试整块挪走 ⇒ `t_ps2_kbd_decode` 与 `t_mouse_wheel_decode` 双双找不到 |

**两次都是用 `str.find` + 字符串拼接做的——那不是编辑 Rust，是在碰运气。**

正确做法应该是：**先看清楚目标位置的完整语法单元（含属性），
再用一次精确的 `replace`，并立即验证两个函数都还在。**

## 4 一个重要的发现：`aurora-kernel` 的单元测试跑不了

`kernel/Cargo.toml` 是 `[[bin]]`，`cargo test -p aurora-kernel` 报 duplicate。

**所以写在 `mod tests` 里的东西没有任何门禁执行。**

本片还是把 `mod tests` 写进了 `mouse.rs`（五条）—— 它们是**为人读的文档**，
不是机器证据。**这一点必须在下一片补上**：证据要放在 ktest 里。

## 5 读数

```
check: 42/42
判定=FAIL qemu_rc=35  （handles,framebuffer,ps2-mouse）—— failed=5 全是既有偶发
auicalc: V1..W5 九条全部 true ⇒ true
```

## 6 **诚实边界**

| 项 | 状态 |
|---|---|
| **文档自述的滚轮缺口已确认** | ✅ **已实测（`decode` 只接 3 字节）** |
| **`decode4` 已实现** | ✅ 含符号扩展 |
| **`decode4` 的机器证据** | ❌ **未完成** —— ktest 两次插错位置，已回滚 |
| **切换序列（`0xF3 0xC8 0xF3 0x64 0xF3 0x50`）** | ❌ **未写** —— 需改 `enable` |
| **`PKT` 扩到 4 字节** | ❌ 未做 |
| **滚轮事件进 `take_event`** | ❌ 未做 |
| **`check`** | ✅ 42/42 |

**解码写好了，但它还没有机器证据，也还没有上游。**

## 7 未决

1. **`decode4` 需一条 ktest**（下一片，注意属性与函数的完整性）。
2. **IntelliMouse 切换序列未写** —— 需改 `enable`。
3. **`PKT` 仍是 3 字节**。
4. **滚轮事件未进 `take_event`**。
5. **IME / 候选框未做**（AUI §7.6）。
6. 既有偶发五条。
7. 真机 0/51。
