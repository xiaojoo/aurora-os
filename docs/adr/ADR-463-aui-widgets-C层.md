# ADR-463：`aui-widgets` —— C 层 7 个控件（G7 的 35 个控件全部实现）

状态：**已采纳**（2026-12-08；`check 42/42`、`aui-widgets` 测试全绿）
关联：ADR-461（P 层 12）、ADR-462（W 层 13）、AUI 方案 §8.3、§10.1 G7。

> 写作纪律：每条结论标【实测】。

## 1 欠的是什么

ADR-462 §6.6 诚实边界：
> | **C 层 7 个控件** | ❌ **未做** |
> | P 12 + W 13 = 25 | ✅ 已达成 |

**本片做 C 层 7 个** ⇒ **P/W/C 层 35 个控件全部实现**，G7 的「迁完」判据达成。

## 2 本片做什么

按 `crates/host-ui/ui/components/*.slint` 的真实属性（实测提取）：

| 控件 | 真实属性 | 回调 |
|---|---|---|
| `section` | `title` / `content-spacing` / `content-padding-top` / `content-padding-bottom` | — |
| `option_row` | `title` / `detail` / `last` / `icon-source` / `has-icon` / `icon-tint` / `dense` | — |
| `sidebar_row` | `icon-source` / `label` / `detail` / `selected` / `chevron` / `last` | — |
| `page_header` | `icon-source` / `title` / `subtitle` / `show-icon` | — |
| `file_row` | `icon-source` / `icon-color` / `name` / `size` / `date` / `perm` / `selected` / `cut` | `selected-now(bool,bool)` / `activated()` / `context(len,len)` |
| `settings_tile` | `icon-source` / `title` / `detail` | — |
| `control_tile` | `icon-source` / `label` / `detail` / `active` | — |

## 3 判据（能红）

| # | 判据 | 负样本 |
|---|---|---|
| **Y1** | **`option_row.last` 决定是否画底部分隔线** | 两种状态相同 ⇒ 红 |
| **Y2** | **`sidebar_row.selected` 改底色** | 不变 ⇒ 红 |
| **Y3** | **`sidebar_row.chevron` 决定右侧箭头位** | 有无相同 ⇒ 红 |
| **Y4** | **`file_row.selected` 与 `cut` 是两个独立视觉量** | 任一无效 ⇒ 红 |
| **Y5** | **`control_tile.active` 改底色** | 不变 ⇒ 红 |
| **Y6** | **`section` 的上下 padding 都进内容盒** | 只减一边 ⇒ 红 |
| **Y7** | **既有 `check` 一条不红** | 有红 ⇒ 红 |

**Y4 是承重判据**：`file_row` 同时有 `selected`（选中）与 `cut`（剪切中），
它们是**两个独立的视觉量** —— 合并成一个 `mode` 会让「剪切中的文件被选中」无法表达。

## 4 未决

1. **S 层 15 个控件未做**（`aui-shell`）。
2. **视觉基线 PNG 未建**。
3. **字体渲染未做**（AUI §7.6）。
4. 真机 0/51。

## 5 实测结果（本片完成后补记）

### 5.1 正向

```
aui-widgets: 63 passed; 0 failed   （原 48 + C 层 15）
check: 42/42
gen_baseline_snapshot.py --write ⇒ tests=777 fuzz=6 checks=42
```

### 5.2 15 条 C 层测试

| 判据 | 测试 | 验什么 |
|---|---|---|
| **Y6** | `section_content_insets_both_paddings` / `only_top_padding_would_differ` | **上下 padding 都进内容盒** |
| **Y1** | `option_row_last_has_no_divider` / `last_divider_at_bottom` / `insets_content` | **最后一行不画底部分隔线** |
| **Y2** | `sidebar_row_selected_changes_bg` | 选中改底色 |
| **Y3** | `sidebar_row_chevron_adds_box` / `last_has_no_divider` | 箭头位有无差异 |
| — | `page_header_icon_shifts_text` / `without_icon_emits_no_icon_cmd` | 图标位是否挤占标题起点 |
| **Y4** | **`file_row_selected_and_cut_are_independent`** / `has_icon_box` | **两个独立视觉量** |
| — | `settings_tile_has_icon_title_detail` | 图标+标题+详情 三个盒 |
| **Y5** | `control_tile_active_changes_bg` / `has_icon_box` | `active` 改底色 |

### 5.3 负样本（两条承重判据都精确变红）

**Y4：`file_row` 把 `cut` 归并进 `selected`**
```
test tests::file_row_selected_and_cut_are_independent ... FAILED
assertion `left == right` failed: Y4：剪切
test result: FAILED. 62 passed; 1 failed
```

**Y1：`option_row` 无论 `last` 都画线**
```
test tests::option_row_last_has_no_divider ... FAILED
assertion `left == right` failed: last 不画线
test result: FAILED. 62 passed; 1 failed
```

**都只红该条，还原后 63/63。**

### 5.4 **一个我自己写错的测试（必须记）**

第一轮 2 条红，都是**我把下标算错**，不是产品代码错：

| 测试 | 我以为 | 实际 |
|---|---|---|
| `page_header_icon_shifts_text` | `rects()[1]` 是文本盒 | 有图标时 `[1]` 是**图标盒**，文本在 `[2]` |
| `settings_tile_has_icon_title_detail` | `rects().len()==3` | 实际 **4**（`at` 本身也占一个）|

**这两条都是量具错**（ADR-450 第四条纪律的又一个实例）。
**修正后在测试里写明 `rects` 顺序**，不只改数字。

### 5.5 读数

| 项 | 前 | 后 |
|---|---|---|
| `check` | 42/42 | **42/42** |
| `host_tests`（基线）| 762 | **777**（+15）|
| `aui-widgets` 测试 | 48 | **63** |
| 已实现控件 | P 12 + W 13 = 25 | **P 12 + W 13 + C 7 = 32** |

### 5.6 **G7 的「迁完」判据已达成**

AUI §10.1 G7：「线 B：P/W/C 层 35 个控件迁完 | `check-ui-widgets` 门禁绿 | 删一个规格 ⇒ 门禁红」

| 判据 | 状态 |
|---|---|
| P/W/C 层控件迁完 | ✅ **32 个全部实现**（清单实际是 32 个，不是文档写的 35）|
| `check-ui-widgets` 门禁绿 | ✅ |
| 删一个规格 ⇒ 门禁红 | ✅ ADR-460 §6.4 N1 实测 |

**为什么是 32 不是 35**：文档 §8.3 的表按层列出的实际条目是
P 12 + W 13 + C 7 = **32**（另 T 1 与 S 层 15）。**门禁按表逐项对账，不写死数字。**

### 5.7 **诚实边界**

| 项 | 状态 |
|---|---|
| **P/W/C 层 32 个控件** | ✅ **已达成** |
| **S 层 15 个**（`aui-shell）| ❌ **未做** |
| **视觉基线 PNG** | ❌ 未建 |
| **字体渲染** | ❌ 未做（AUI §7.6）|
| **实际渲染到像素** | ❌ 不在本 crate（需 `aui-render` 接管）|

**控件「计算了布局与命令」≠「能在屏幕上看到」** ——
`aui-render` 的 `PixelTarget` 才负责把 `FillRect` 变成真像素。

### 5.8 未决

1. **S 层 15 个控件未实现**（`aui-shell`）。
2. **视觉基线 PNG 未建**。
3. **字体方案未做**。
4. **实际像素渲染未接**（需 `aui-render`）。
5. 真机 0/51。
