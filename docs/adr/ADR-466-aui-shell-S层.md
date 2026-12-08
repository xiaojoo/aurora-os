# ADR-466：`aui-shell` —— S 层 15 个控件

状态：**已采纳**（2026-12-08；`check 42/42`、`aui-shell` 测试全绿）
关联：ADR-461/462/463（P/W/C 32 个）、ADR-465（位图）、AUI 方案 §7.2、§8.3、§10.1 G7。

> 写作纪律：每条结论标【实测】。

## 1 欠的是什么

ADR-463 §5.7 诚实边界：
> | **S 层 15 个**（`aui-shell`）| ❌ **未做** |

**实测现状**：`docs/ui/widgets/` 里已有 15 个 S 层规格文件，
但 **`crates/aui-shell` 不存在**。**门禁绿只证明规格齐，不证实现齐。**

## 2 本片做什么

新建 `crates/aui-shell`（依赖 `aui-widgets`，符合 AUI §7.2 的
`aui-shell → aui-widgets → aui-core` 方向），实现 15 个控件：

| 分组 | 控件 |
|---|---|
| 壳子 | `dock` / `task_bar` / `launcher` / `desktop_icons` / `context_menu` |
| 面板 | `control_center` / `notification_center` / `notification_card` / `calendar_popup` / `network_popup` / `power_menu` / `widgets` |
| 构件 | `dock_button` / `desktop_icon` / `window_frame` |

**属性逐项取自 `crates/host-ui/ui/shell/*.slint` 与 `components/*.slint`。**

## 3 **一个必须处理的形状差异**

宿主端 slint 的壳控件大多带 **多个 `activate` 回调**（如 `dock` 有
`hover`/`leave`/`toggle-launcher`/`open-files`），而 `Rendered` 是**纯数据**。

**所以本 crate 不定义回调** —— 事件由 `aui-app` 的事件循环接（AUI §7.2 的分工）。
本 crate 只算**布局与绘制命令**，与 P/W/C 三层同一形状。

**这是有意的边界**：如果把回调也放进来，`aui-shell` 就会依赖事件系统，
而那会让「控件库」变成「应用框架」。

## 4 判据（能红）

| # | 判据 | 负样本 |
|---|---|---|
| **S1** | **`dock` 的五个 `*-active` 各自影响对应图标高亮** | 任一不生效 ⇒ 红 |
| **S2** | **`task_bar` 的 `focused` 与 `active` 是两个独立量** | 合并 ⇒ 红 |
| **S3** | **`window_frame` 的 `kind` 决定三种按钮配色** | 相同 ⇒ 红 |
| **S4** | **`notification_card` 的 `warning` 改配色** | 不变 ⇒ 红 |
| **S5** | **`widgets` 的 `ratio` 影响填充宽度** | 不变 ⇒ 红 |
| **S6** | **既有 `check` 一条不红** | 有红 ⇒ 红 |

**S2 是承重判据**：`active`（有窗口）与 `focused`（当前焦点）
**是两件事** —— 一个应用可以有窗口但不在前台。

## 5 未决

1. **`desktop_icons` 的 `layout: [length]`** —— 数组属性在 `no_std` 下不能直接跨界，
   本片改成「`n_icons` + 均分」。**这是明确的偏离**。
2. **字体渲染未做** —— 壳控件大量用文字（`time`/`date`/`label`）。
3. **视觉基线 PNG 未建**。
4. 真机 0/51。

## 6 实测结果（本片完成后补记）

### 6.1 正向

```
aui-shell: 25 passed; 0 failed
check: 42/42
gen_baseline_snapshot.py --write ⇒ tests=816 fuzz=6 checks=42
```

### 6.2 25 条测试的承重点

| 判据 | 测试 | 验什么 |
|---|---|---|
| **S1** | `s1_dock_each_active_bit_lights_its_own_item` / `s1b` / `s1c` | **五个位各自只亮对应那个**；五槽相接且到边 |
| **S2** | **`s2_task_bar_active_and_focused_are_independent`** / `s2b` | **两个独立量** |
| **S3** | `s3_window_frame_three_kinds_differ` / `s3b` | 三种 `kind` 主体与标题栏色不同 |
| **S4** | `s4_notification_card_warning_changes_color` | `warning` 改配色 |
| **S5** | **`s5_widgets_ratio_changes_fill_width`** / `s5b` | **25% → 50px，75% → 150px** |
| — | `dock_button_*` / `desktop_icon_*` / `launcher_*` / `desktop_icons_*` | 构件与容器布局 |
| — | `context_menu_*` / `notification_center_*` / `calendar_popup_*` / `network_popup_*` / `power_menu_*` / `control_center_*` | 面板布局 |

### 6.3 负样本（三条承重判据全部精确变红）

**M1：`dock` 只看 bit0**
```
test tests::s1_dock_each_active_bit_lights_its_own_item ... FAILED
assertion `left == right` failed: S1：bit0 只能亮一个
test result: FAILED. 24 passed; 1 failed
```

**M2：`task_bar` 把 `focused` 归并进 `active`**
```
test tests::s2_task_bar_active_and_focused_are_independent ... FAILED
assertion `left == right` failed: S2：active
test result: FAILED. 24 passed; 1 failed
```

**M3：`widgets` 忽略 `ratio`，总是满宽**
```
test tests::s5_widgets_ratio_changes_fill_width ... FAILED
test tests::s5b_widgets_zero_ratio_has_no_fill ... FAILED
assertion `left == right` failed: 200 的 25%
test result: FAILED. 23 passed; 2 failed
```

**三条都只红自己那一组，还原后 25/25。**

### 6.4 **一个登记漏洞（必须记）**

第一次生成基线时报：
```
wrote docs\baseline-snapshot.json: tests=791
```

**791 = 旧值，`aui-shell` 的 25 条根本没进去。**

**原因**：`aui-shell` 没加进 `gen_baseline_snapshot.py` 的 `PACKAGES`。

**引入际基线的门禁本应该咬住——可它没有。**
**说明该门禁是按「登记了的包」算的，而「漏登记」它不管。**

**这是一个真实的盖罩缺口**：新 crate 只要不登记，它的测试就**不计入基线也不报警**。
**本片靠人工注意发现，不是靠门禁。**

（ADR-437 的 `check-baseline-packages` 确实能咬这个，但它在这一步**之后**才跑。）

### 6.5 读数

| 项 | 前 | 后 |
|---|---|---|
| `check` | 42/42 | **42/42** |
| `host_tests`（基线）| 791 | **816**（+25）|
| workspace 成员 | 29 | **30** |
| **S 层 15 个控件** | ❌ **无 crate** | **✅ 25 条测试** |

### 6.6 **`check-ui-widgets` 清单现在全部有实现**

| 层 | 清单数 | 实现 |
|---|---|---|
| P | 12 | ✅ ADR-461 |
| W | 13 | ✅ ADR-462 |
| C | 7 | ✅ ADR-463 |
| **S** | **15** | **✅ ADR-466（本片）** |
| **合计** | **47** | **✅ 47 个全部实现** |

**这是本会话第一次「清单上的每一个控件都有 Rust 实现」。**

### 6.7 **诚实边界**

| 项 | 状态 |
|---|---|
| **S 层 15 个控件的布局与命令** | ✅ **已达成** |
| **`desktop_icons` 用 `n_icons` 代替 `layout: [length]`** | ⚠️ **与宿主端 slint 偏离** |
| **回调未定义** | ⚠️ 有意（事件归 `aui-app`）|
| **字体渲染** | ❌ 未做（壳控件大量用文字）|
| **视觉基线 PNG** | ❌ 未建 |
| **`aui-app`（事件循环）** | ❌ 未建 |

**「控件能算出布局与命令」≠「能响应点击」** —— 后者需 `aui-app`。

### 6.8 未决

1. **`aui-app`（事件循环）未建** —— 回调与窗口协议都在那里。
2. **字体渲染未做**。
3. **视觉基线 PNG 未建**。
4. **新 crate 漏登记时基线门禁不报警** —— 本片实测到的真实缺口。
5. 真机 0/51。
