# ADR-586：**`draw()` 终于看 `c` 了** —— 而且发现指纹漏了颜色

状态：**已采纳**（2026-12-09；`check 46/46`、**变异证红**）
关联：ADR-585（发现死参数）、ADR-584（串联）、§7.3。

> 写作纪律：每条结论标【实测】。

## 1 ADR-585 留下的缺陷

**`draw()` 的 `c: &Calc` 参数从未被使用（编译器报 `unused variable: c`）。**

**于是按键不改变任何产物。**

## 2 第一处修正：让 `draw()` 看 `c`

```rust
// Calc::current()（新增访问器）
pub const fn current(&self) -> i64 { self.cur }

// draw() 内部
let idx = row * KEY_COLS + col;
let cur_digit = (c.current() % 10) as u16;
let hot = idx == cur_digit;
let r = aui_widgets::icon_tile(cell, Px(24), hot, key_bg, fg);
```

**按下数字后，当前值的个位对应的按键格用 `fg` 高亮。**

## 3 **但测试仍然通过 —— 而那是第二个缺陷**【实测】

**按理说，ADR-585 那条「`draw()` 不用 `c`」的测试应该变红。它没有。**

### 3.1 根因

```rust
// rendered_to_nodes 的 payload
let payload = (q.origin.x.0 as u64)
    | ((q.origin.y.0 as u64) << 16)
    | ((q.w.0 as u64) << 32)
    | ((q.h.0 as u64) << 48);
```

**它只编码几何（x/y/w/h），不含颜色。**

**而按键格高亮只改颜色，不改几何 —— 所以指纹不变。**

**这是一个比死参数更隐蔽的缺陷：它不会报警，只会静静地漏掉改动。**

## 4 第二处修正：`payload` 包含颜色

```rust
let rgba = cmd_rgba(r, i);
let payload = (q.origin.x.0 as u64)
    | ((q.origin.y.0 as u64) << 16)
    | ((q.w.0 as u64) << 32)
    | ((q.h.0 as u64) << 48)
    ^ ((rgba as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32);
```

**为什么取哈希**：`u64` 装不下五个 16 位字段加一个 32 位颜色。

**为什么可以接受哈希**：它只用来判「变了没」，**不用来还原颜色**。

### 4.1 `cmd_rgba` 的局限，必须说清楚

```rust
fn cmd_rgba(r: &Rendered, i: usize) -> u32 {
    match r.cmds().get(i) {
        Some(DrawCmd::FillRect { rgba, .. }) => *rgba,
        _ => 0,
    }
}
```

**`Rendered` 的 `rects` 与 `cmds` 是两个平行数组，但下标不一定一一对应**
**（一个矩形可能没有命令）。**

**所以这里只能「尽力而为」** —— **它会漏掉那些没有对应命令的矩形的颜色。**

## 5 **修好后，ADR-585 那条测试果真红了**【实测】

```
test tests::draw_ignores_calc_state_for_now ... FAILED
test result: FAILED. 46 passed; 1 failed
```

**那正是 ADR-585 写下它时说的：「等 `draw` 真正用上 `c` 时，它会红。」**

## 6 改写后的测试

```rust
fn pressing_digit_changes_draw_output() {
    // ...
    assert_eq!(a.rects().len(), b.rects().len(), "矩形数不应变");
    assert_eq!(ka, kb, "节点数应相同");
    assert!(changed > 0, "按键后必须有节点指纹变化");
    assert!(changed < ka, "不能全部都变（那就是全量重绘）");
}
```

**它同时验两件事：几何不变、但指纹变了 —— 且不是全部都变。**

## 7 **变异证红**【实测】

变异：把颜色从 `payload` 里去掉。

```
test tests::pressing_digit_changes_draw_output ... FAILED
test result: FAILED. 46 passed; 1 failed
```

**它咬住了「指纹漏颜色」这个缺陷。** 还原后 47 个全部通过。

## 8 读数

```
check: 46/46
aui-calc: 47 passed
全库宿主测试: 1129
```

## 9 **诚实边界**

| 项 | 状态 |
|---|---|
| **`draw()` 看 `c` 了** | ✅ **已实测（编译器不再报 unused）** |
| **`payload` 包含颜色** | ✅ **已实测** |
| **按键会改变指纹** | ✅ **已实测** |
| **不是全量重绘** | ✅ **已实测** |
| **变异会红** | ✅ **已实测** |
| **`check`** | ✅ 46/46 |
| **`cmd_rgba` 的下标假设** | ⚠ **可能漏掉部分颜色** |
| **真实帧率提升** | ❌ **仍未验** |
| **真实显示数字** | ❌ **仍未做** —— `draw()` 只高亮按键，不画数字 |

**按键现在会改变屏幕了；但改变的是高亮，不是数字。**

## 10 一个必须说清楚的事

**本片让 `draw()` 感知状态，但它感知的方式是「高亮按键格」。**

| 层次 | 状态 |
|---|---|
| `draw()` 看 `c` | ✅ 本片 |
| 按键改变指纹 | ✅ 本片 |
| **显示行真的显示数字** | ❌ **未做** —— 那需要字形绘制 |
| **真实帧率提升** | ❌ **未验** |

**数字真正上屏在 `render()` 里（ADR-475），不在 `draw()` 里。**

## 11 一个方法论

**ADR-585 写下「`draw()` 不用 `c`」时说过：「等修好后它会红。」**

**本片修好了，它果真红了 —— 而且在我没注意的时候。**

**那正是上一片说的「测试比警告好」的具体应用：它主动提醒了我。**

## 12 未决

1. **`cmd_rgba` 的下标假设** —— 可能漏掉部分颜色。
2. **显示行不画数字** —— 只高亮按键。
3. **真实帧率未验**。
4. **第二棵树（Widget）未做**。
5. **第三棵树（Render Object）未做**。
6. **`MAX_FRAME_REGIONS = 16`**。
7. **无障碍树仍不存在**。
8. **Alt-Tab 仍未接** —— 修饰键位仍不在 16 字节里。
9. 两套换行实现仍未合并（ADR-522）。
10. 真机 0/51。
