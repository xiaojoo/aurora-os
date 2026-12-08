# ADR-461：`aui-widgets` —— P 层 12 个控件的 Rust 实现

状态：**已采纳**（2026-12-08；`check 42/42`、`aui-widgets` 测试全绿）
关联：AUI 方案 §7.2（crate 划分）、§8.2（规格模板）、§10.1 G7、ADR-460（规格门禁）。

> 写作纪律：每条结论标【实测】。

## 1 欠的是什么

ADR-460 §6.6 诚实边界：
> | 规格文件齐（47 个）| ✅ **已达成** |
> | **Rust 实现齐**（`aui-widgets`）| ❌ **未做** —— 47 个规格里，测试栏全部「待补」 |

**本片补上 P 层 12 个控件的 Rust 实现。**

## 2 本片做什么

新建 `crates/aui-widgets`，只依赖 `aui-core`（AUI §7.2 的依赖方向），实现：

| 控件 | 职责（取自规格文件）|
|---|---|
| `label` | 单行文本标签 |
| `divider` | 分隔线（横/纵）|
| `card` | 圆角容器 |
| `section_title` | 分区标题 |
| `avatar` | 首字母头像 |
| `row_icon` | 行首小图标 |
| `icon_tile` | 带图标与文字的瓷砖按钮 |
| `progress_bar` | 进度条（0..1）|
| `glass_panel` | 毛玻璃面板 |
| `boot_glass` | 引导期毛玻璃 |
| `wallpaper_swatch` | 壁纸色块选项 |
| `wallpaper_preview` | 壁纸渐变预览 |

## 3 **本片只做「布局 + 绘制命令」，不碰像素**

`aui-core` 的 `DrawCmd` 是**数据不是动作**：
```rust
pub enum DrawCmd {
    FillRect { rect: Rect, rgba: u32 },
    Blit { dst: Rect, image: u32 },
}
```

**所以每个控件的产出是 `DrawCmd` 列表**，不是画到屏幕。
这正好让判据可以**直接比命令列表**，不需要像素对账（AUI §10.2 的容差问题在这里不存在）。

## 4 判据（能红）

| # | 判据 | 负样本 |
|---|---|---|
| **W1** | **每个控件至少一条布局测试** | 少一条 ⇒ 红（门禁）|
| **W2** | **每个控件至少一条绘制命令测试** | 少一条 ⇒ 红 |
| **W3** | **`divider` 的横/纵两种朝向都产出正确矩形** | 只测一种 ⇒ 红 |
| **W4** | **`progress_bar` 的 0% / 50% / 100% 三个点都正确** | 只测 0 与 100 ⇒ 红 |
| **W5** | **既有 `check` 一条不红** | 有红 ⇒ 红 |

**W3/W4 是承重判据**：它们防「只测边界值就以为覆盖了」。

## 5 **令牌要来自 `theme.slint`，不许字面量**

AUI §8.2 模板要求「令牌：用到的 Theme 令牌（不允许字面量）」。

所以本片定义 `Theme` 常量表，**值与 `theme.slint` 逐个对齐**并加一条对账测试。

## 6 未决

1. **`aui-shell` 未建** —— S 层 15 个控件。
2. **W/C 层 20 个控件未实现** —— 本片只做 P 层。
3. **视觉基线 PNG 未建**。
4. 真机 0/51。

## 7 实测结果（本片完成后补记）

### 7.1 正向

```
aui-widgets: 23 passed; 0 failed
check: 42/42
gen_baseline_snapshot.py --write ⇒ tests=737 fuzz=6 checks=42
```

### 7.2 **23 条测试的分布**

| 控件 | 测试数 | 承重判据 |
|---|---|---|
| `label` | 2 | 行盒高用 `line_h` 而非容器高；**不发命令**（字形由字体引擎画）|
| `divider` | 3 | **W3：横/纵两种朝向** |
| `card` | 2 | padding 内缩；溢出饱和到 0 不下溢 |
| `section_title` | 2 | 底部分隔线在 `line_h` 之后 |
| `avatar` / `row_icon` | 2 | 外接框必须是正方形 |
| `icon_tile` | 2 | 选中/未选中底色不同 |
| `progress_bar` | 4 | **W4：0 / 500 / 1000 三个点** + 超 1000 钳制 |
| `glass_panel` / `boot_glass` | 2 | 前者画自底，后者等同前者 |
| `wallpaper_swatch` | 2 | 两条带；选中多一条描边 |
| `wallpaper_preview` | 2 | **条数固定**（尺寸变了条数不变）|

### 7.3 负样本（两条承重判据都精确变红）

**W3：`divider` 的纵向分支写成横向**
```
test tests::divider_vertical ... FAILED
assertion `left == right` failed: 纵向分隔线宽 1px
test result: FAILED. 22 passed; 1 failed
```

**W4：`progress_bar` 的 50% 算错**
```
test tests::progress_half_is_half_width ... FAILED
assertion `left == right` failed: 50% 有轨道 + 填充
test result: FAILED. 22 passed; 1 failed
```

**都只红该条，还原后 23/23。**

### 7.4 **三道登记门禁同时拦住了（按设计生效）**

第一次 `check` 有 **5 条红**，全部是登记类：

| 门禁 | 报了什么 |
|---|---|
| `check-lints-wired` | `crates\aui-widgets\Cargo.toml 缺 [lints] workspace = true` |
| `check-sbom` | 成员集合与 `cargo metadata` 不同（少 `aui-widgets`）|
| **`check-baseline-packages`** | **`aui-widgets`（能跑宿主测试）不在 PACKAGES 里 —— 它的测试不会进基线** |
| `check-doc-numbers` | baseline workspace 漂移 28 → 29 |
| `check-sbom-formats` | SPDX / CycloneDX 与当前 `sbom.json` 不一致 |

**`check-baseline-packages` 是 ADR-437 交付后首次在真实场景生效** ——
它当场抓到「新 crate 的 23 条测试不会进基线」，正是它被设计来防的那个疏漏。

**这 5 条都不是我写的代码有 bug，而是「新成员没登记」** —— 门禁按设计工作。

### 7.5 读数

| 项 | 前 | 后 |
|---|---|---|
| `check` | 42/42 | **42/42** |
| `host_tests`（基线）| 714 | **737**（+23）|
| `aui-widgets` crate | ❌ 不存在 | **✅ 12 个 P 层控件 + 23 条测试** |
| workspace 成员 | 28 | **29** |

### 7.6 **诚实边界**

| 项 | 状态 |
|---|---|
| P 层 12 个控件的**布局与绘制命令** | ✅ **已达成** |
| **W / C 层 20 个控件** | ❌ **未做** |
| **S 层 15 个控件**（`aui-shell`）| ❌ **未做** |
| **视觉基线 PNG** | ❌ 未建（`docs/testing/a11y-ui/` 不存在）|
| **字体渲染** | ❌ 不在本 crate（AUI §7.6 是「最大的单项工作量」）|

**AUI §10.1 G7 要求「P/W/C 层 35 个控件迁完」** —— 本片只完成了 P 层 12 个。

### 7.7 未决

1. **W/C 层 20 个控件未实现**。
2. **`aui-shell` 未建**（S 层 15 个）。
3. **视觉基线 PNG 未建**。
4. **字体方案未做**（AUI §7.6）。
5. 真机 0/51。
