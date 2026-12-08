# ADR-592：**计算器接上 `layout_grid` 了** —— 而它暴露了三套布局不一致

状态：**已采纳**（2026-12-09；`check 47/47`、**变异证红**）
关联：ADR-589（Grid）、ADR-591（五个容器到齐）、ADR-540/541（命中测试）。

> 写作纪律：每条结论标【实测】。

## 1 起点：手写双重循环

```rust
// 改之前
let mut row = 0u16;
while row < 3 {
    let mut col = 0u16;
    while col < KEY_COLS {
        let x = inner.origin.x.add(Px(kw.0 * col));
        let y = inner.origin.y.add(Px(48 + kh.0 * row));
        ...
    }
}
```

**这是第二套网格实现** —— 而 ADR-589 已经交付了 `layout_grid`。

## 2 **换成 `layout_grid` 后，暴露了第三个不一致**【实测】

改完 `draw` 后，47 个测试仍然全绿。**但那是假绿** —— 因为我接着查了 `key_at`：

```rust
// key_at 里仍是旧公式
let kw = 64u16;
let x0 = inner.origin.x.0 + kw * col;
```

### 2.1 两套布局的实际数字

```
WIN_W=240, WIN_H=320
card pad 8 => inner w=224, h=304
grid_area: origin=(8,56), w=224, h=256

layout_grid 3x3:  cw = 74, cw_last = 76
                  ch = 85, ch_last = 86
手写循环:          kw = 64, kh = 64
```

| 项 | `layout_grid` | 手写循环 |
|---|---|---|
| 格宽 | **74 / 76** | **64** |
| 格高 | **85 / 86** | **64** |

**`draw` 用新网格、`key_at` 用旧公式 —— 点击位置与显示位置对不上。**

## 3 **三套布局**

| 位置 | 改之前用什么 |
|---|---|
| `draw`（显示）| 手写 64x64 |
| `key_at`（命中）| 手写 64x64 |
| 测试 `key_at_hits_nine_cells_in_order` | **手写 64x64**（第三处）|

**我把 `draw` 改成 `layout_grid` 后，三处变成了两套：`layout_grid` 与手写 64。**

**而 47 个测试仍然全绿 —— 因为测试自己也用 64。**

## 4 统一

```rust
// key_at 与测试都改成：
let pl = aui_core::layout_grid(grid_area, Padding::all(Px(0)), &kids, KEY_COLS, 3);
let cell = pl.get(idx);
```

**三处现在共用同一套 `layout_grid`。**

## 5 **一个中途踩的坑**

**第一次统一后测试红了：**

```
assertion `left == right` failed: 格子(2,0) 中心应命中数字 3
  left: Some(Digit(6))
 right: Some(Digit(3))
```

### 5.1 根因：`key_msg` 的签名

```rust
fn key_msg(row: u16, col: u16) -> Option<CalcMsg> {
    let idx = row * KEY_COLS + col;
    ...
    return Some(CalcMsg::Digit((9 - idx) as u8));
}
```

**它内部会算 `row * KEY_COLS + col`** —— 而我传的是 `(idx / KEY_COLS, idx % KEY_COLS)`，
**那等于把 idx 又展开了一遍，算出来是错的。**

**修正：直接传 `(0, idx)`。**

## 6 **测试也必须改成用 `layout_grid`**

```rust
// 改之前：写死 64
let cx = ix + 64 * col + 32;
let cy = iy + 48 + 64 * row + 32;

// 改之后：从 layout_grid 拿格子中心
let cell = pl.get((row * 3 + col) as usize).unwrap();
let cx = cell.origin.x.0 + cell.w.0 / 2;
let cy = cell.origin.y.0 + cell.h.0 / 2;
```

**否则测试验证的是旧布局，而它会给假绿。**

## 7 **变异证红**【实测】

变异：把 `key_at` 里的行数改成 2（列数仍是 3）。

```
test tests::key_at_hits_nine_cells_in_order ... FAILED
assertion `left == right` failed: 格子(1,0) 中心应命中数字 6
  left: Some(Digit(9))
 right: Some(Digit(6))
```

**它咬住了行列数不一致。** 还原后 47 个全部通过。

## 8 读数

```
check: 47/47
aui-calc: 47 passed
全库宿主测试: 1150
```

## 9 **诚实边界**

| 项 | 状态 |
|---|---|
| **`draw` 用 `layout_grid`** | ✅ **已实测** |
| **`key_at` 用 `layout_grid`** | ✅ **已实测** |
| **测试也用 `layout_grid`** | ✅ **已实测** |
| **三处共用一套布局** | ✅ **已实测** |
| **变异会红** | ✅ **已实测** |
| **`check`** | ✅ 47/47 |
| **其余四个容器接进界面** | ❌ **只接了 Grid** |
| **按键格的图标尺寸** | ⚠ 从 24 改成 16（格子变小了）|
| **真实帧率未验** | ❌ |

**Grid 接进真实界面了；但 Row/Column/Stack/Scroll/Overlay 仍只在库层。**

## 10 一个必须说清楚的事

**这次改动的最大价值不是「用了 layout_grid」，而是「发现有三套」。**

| 若只改 `draw` | 后果 |
|---|---|
| 47 个测试全绿 | **假绿** —— 因为测试自己用旧布局 |
| 点击位置错位 | **用户可见的 bug** |

**「测试全绿」在这一刻是负证据 —— 它说明测试与实现用了同一套错误假设。**

## 11 一个方法论

**改一处布局时，必须同时查：谁在画、谁在命中、谁在测。**

| 角色 | 位置 |
|---|---|
| 画 | `draw` |
| 命中 | `key_at` |
| 测 | `key_at_hits_nine_cells_in_order` |

**三处都用同一套布局参数，才算统一。**

## 12 未决

1. **只接了 Grid** —— Row/Column/Stack/Scroll/Overlay 仍只在库层。
2. **按键格图标从 24 缩到 16**（格子变小）。
3. **真实帧率未验**。
4. **文本换行高度未做**（§7.4 第六条）。
5. **第二/第三棵树未做**。
6. **无障碍树仍不存在**。
7. **Alt-Tab 仍未接** —— 修饰键位仍不在 16 字节里。
8. **`auicalc` 内核用例仍走 `Router::on_button`**。
9. 两套换行实现仍未合并（ADR-522）。
10. 真机 0/51。
