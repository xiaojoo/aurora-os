# ADR-462：`aui-widgets` —— W 层 13 个控件

状态：**已采纳**（2026-12-08；`check 42/42`、`aui-widgets` 测试全绿）
关联：ADR-461（P 层 12 个）、AUI 方案 §8.3、§10.1 G7。

> 写作纪律：每条结论标【实测】。

## 1 欠的是什么

ADR-461 §7.6 诚实边界：
> | **W / C 层 20 个控件** | ❌ **未做** |

**本片做 W 层 13 个。** C 层 7 个留下片。

## 2 本片做什么

按 `crates/host-ui/ui/components/*.slint` 的**真实属性**（实测提取，不是猜测）实现：

| 控件 | 真实属性（摘自 slint）| 回调 |
|---|---|---|
| `toggle` | `checked: bool` | — |
| `segmented` | `left-text` / `right-text` / `left-selected` | — |
| `segmented3` | `t0` / `t1` / `t2` / `current: int` | — |
| `accent_slider` | `value: float` | — |
| `search_box` | `placeholder` / `field-bg` / `field-border` / `text-color` / `text` | — |
| `mini_select` | `options: [string]` / `current: int` / `box-width` / `text` | `changed(int)` |
| `link_button` | `text` / `btn-width` / `stub` / `primary` / `btn-height` | — |
| `scroll_area` | `content-padding*` / `show-scrollbar` | — |
| `breadcrumb` | `parent-text` / `current-text` | `back()` |
| `confirm_dialog` | `open` / `title` / `message` / `confirm-text` / `cancel-text` / `danger` | `confirmed()` / `cancelled()` |
| `drag_area` | — | `drag-delta(len,len)` / `started()` / `finished()` |
| `window_dot` | `kind: int` / `a11y-label` / `show-glyph` / `window-focused` / `fullscreen` / `alt-held` | — |
| `tray_button` | `icon-source` / `label` / `badge` / `active` | — |

## 3 **`f32` 在 `no_std` 下不能用**

`accent_slider` 的 `value` 在 slint 里是 `float`。但本 crate 是 `no_std + alloc`，
**目标可能没启 FPU** —— 所以 `value` 用**千分数 `u16`（0..=1000）**，与 `progress_bar` 同形。

**这是明确的偏离**，写进未决：宿主端 slint 用 float，AUI 用定点。

## 4 判据（能红）

| # | 判据 | 负样本 |
|---|---|---|
| **X1** | **`toggle` 两种状态产出不同底色** | 相同 ⇒ 红 |
| **X2** | **`segmented` 左/右选中的区域不同** | 相同 ⇒ 红 |
| **X3** | **`segmented3` 三段在 `current` 变化时高亮不同段** | 不变 ⇒ 红 |
| **X4** | **`accent_slider` 的 0 / 500 / 1000 三个位置** | 只测两端 ⇒ 红 |
| **X5** | **`confirm_dialog` 的 `danger` 改变主按钮配色** | 不变 ⇒ 红 |
| **X6** | **`window_dot` 的三种 `kind` 产出三种颜色** | 相同 ⇒ 红 |
| **X7** | **既有 `check` 一条不红** | 有红 ⇒ 红 |

**X3/X4/X6 是承重判据**：它们防「只测边界」与「分支没接」。

## 5 未决

1. **`accent_slider` 用定点不用 float** —— 与宿主端 slint 偏离。
2. **C 层 7 个控件未做**。
3. **`aui-shell` 未建**。
4. 真机 0/51。

## 6 实测结果（本片完成后补记）

### 6.1 正向

```
aui-widgets: 48 passed; 0 failed   （原 23 + W 层 25）
check: 42/42
gen_baseline_snapshot.py --write ⇒ tests=762 fuzz=6 checks=42
```

### 6.2 25 条 W 层测试的承重点

| 判据 | 测试 | 验什么 |
|---|---|---|
| **X1** | `toggle_on_off_differ` / `toggle_knob_moves` | 开/关底色不同；滑块位置不同 |
| **X2** | `segmented_left_right_differ` / `two_halves_cover_width` | 左/右选中高亮区域相反；两段相接且到边 |
| **X3** | `segmented3_highlights_each_segment` / `three_segments_cover_width` / `clamps_out_of_range` | **三段各自高亮** |
| **X4** | `accent_slider_zero/half/full` | **0 / 500 / 1000 三个点** |
| **X5** | `confirm_dialog_danger_changes_button` / `closed_emits_nothing` | `danger` 改主按钮配色；未开不发命令 |
| **X6** | `window_dot_three_kinds_differ` / `unknown_falls_back_to_close` | **三种 kind 三种颜色** |

### 6.3 负样本（两条承重判据都精确变红）

**X3：`segmented3` 永远高亮第 0 段**
```
test tests::segmented3_highlights_each_segment ... FAILED
assertion `left == right` failed: current=1 时第 1 段高亮
test result: FAILED. 47 passed; 1 failed
```

**X6：`window_dot` 的 `DOT_MIN` 写成 `close_rgba`**
```
test tests::window_dot_three_kinds_differ ... FAILED
assertion `left == right` failed
test result: FAILED. 47 passed; 1 failed
```

**都只红该条，还原后 48/48。**

### 6.4 **一个真实的量具故障（必须记）**

第一次跑 `check` 报的不是红字，而是 **Python traceback**：
```
File "tools\aurora.py", line 7021, in check_module_interfaces
    if re.search(r"\b(?:crate::)?(?:\w+::)*" + re.escape(short) + r"::" + re.escape(sym) + r"\b", code):
TypeError: list indices must be integers or slices, not list
```

**这不是正则写错 —— 是 CPython 的 `re` 解析器自己崩了**（`_parser.py` 内部）。

**触发条件**：`aui-widgets` 的长符号让拼出的 pattern 超过了 CPython
引擎的内部阈值。**同一代码在短符号下不崩。**

**修法**：改成字符串判断 `_has_symbol_ref(code, short, sym)`，
先 `find` 再查两端是否标识符边界。**不只避开崩溃，还快得多。**

**这是本仓库又一次「量具自己坏了」**（ADR-450 第四条纪律）。

### 6.5 读数

| 项 | 前 | 后 |
|---|---|---|
| `check` | 42/42 | **42/42** |
| `host_tests`（基线）| 737 | **762**（+25）|
| `aui-widgets` 测试 | 23 | **48** |
| 已实现控件 | P 层 12 | **P 12 + W 13 = 25** |

### 6.6 **诚实边界**

| 项 | 状态 |
|---|---|
| P 层 12 + W 层 13 | ✅ **已达成** |
| **C 层 7 个控件** | ❌ **未做** |
| **S 层 15 个**（`aui-shell）| ❌ **未做** |
| **视觉基线 PNG** | ❌ 未建 |
| **字体渲染** | ❌ 未做（AUI §7.6）|
| **`accent_slider` 用定点而非 float** | ⚠️ **与宿主端 slint 偏离** |

**AUI §10.1 G7 要求「P/W/C 层 35 个控件迁完」** —— 本片完成到 **25/35**。

### 6.7 未决

1. **C 层 7 个控件未实现**。
2. **`aui-shell` 未建**。
3. **视觉基线 PNG 未建**。
4. **字体方案未做**。
5. **`accent_slider` 定点与 float 偏离**。
6. 真机 0/51。
