# ADR-468：`aui-text` —— 字形与排版（AUI §7.6）

状态：**已采纳**（2026-12-08；`check 42/42`、`aui-text` 测试全绿）
关联：AUI §7.6（文本方案）、§7.5（渲染接口）、ADR-465（位图路径）。

> 写作纪律：每条结论标【实测】。

## 1 欠的是什么

ADR-467 §6.7：`| **字体渲染** | ❌ 未做 |`

**实测现状**：

| 项 | 状态 |
|---|---|
| **字形数据** | ✅ **已存在**！`kernel/src/display/fbcon.rs` 里有三套 |
| `kernel/assets/font8x16*.hex` | ✅ 95 个 ASCII 字符 |
| `kernel/assets/font16x16*.hex` | ✅ 848 个宽字符 |
| **AUI 的字形接口** | ❌ **不存在** |
| **排版（换行/度量）** | ❌ **不存在** |

**所以本片不是「造字形」，是「把已有字形接成 AUI 的形状」。**

**这是本仓库反复踩过的坑**（ADR-418/439/445 三次「没先搜就下判断」）——
先搜了 `kernel/src` 与 `kernel/assets`，**字形就在那里**。

## 2 AUI §7.6 的方案与本片落点

| 项 | 文档方案 | 本片 |
|---|---|---|
| 字形来源 | 预栅格化位图 | ✅ **直接用已有位图** |
| 字符集 | ASCII + 常用汉字 | ✅ 95 ASCII + 848 宽字符 |
| 整形 | 首期不做复杂整形，LTR + CJK 全角 | ✅ 本片只做字宽查表 |
| **换行** | 按字符宽度贪心；CJK 可任意断，西文按空格 | ✅ **本片实现** |
| **度量** | 常量化，布局阶段可算 | ✅ **本片实现** |
| 输入法 | 预留 Text/Preedit | ❌ 本片不做 |

## 3 本片做什么

新建 `crates/aui-text`（依赖 `aui-core`）：

### 3.1 字形表

```rust
pub struct Glyph { pub rows: &'static [u32], pub width: u8, pub height: u8 }
pub struct Font { /* 字宽查表 + 字形引用 */ }
```

**本片先做 ASCII（最小可验证集）**，宽字符表留接口。

### 3.2 排版（换行 + 度量）

```rust
pub fn measure(text: &str, font: &Font) -> (Px, Px)
pub fn wrap(text: &str, font: &Font, max_w: Px) -> WrapResult
```

**换行规则（AUI §7.6）**：

| 类型 | 规则 |
|---|---|
| CJK（全角）| **任意字间可断** |
| 西文 | **按空格断**；单词超长时强制断 |
| `\n` | 硬换行 |

### 3.3 为什么这一片能独立验收

字形与排版是**纯函数**：给定文本与字体，宽度与行列都可算。
**不需要像素，不需要窗口**。

## 4 判据（能红）

| # | 判据 | 负样本 |
|---|---|---|
| **T1** | **`measure` 的宽度 = 字符数 x 字宽** | 差一个字宽 ⇒ 红 |
| **T2** | **CJK 字符宽度 = 2 x ASCII 字宽** | 相同 ⇒ 红 |
| **T3** | **`wrap` 在不超宽时不断行** | 断了 ⇒ 红 |
| **T4** | **`wrap` 不让任何行超出 `max_w`** | 超了 ⇒ 红 |
| **T5** | **`\n` 硬换行不受宽度影响** | 被合并 ⇒ 红 |
| **T6** | **既有 `check` 一条不红** | 有红 ⇒ 红 |

**T2 与 T4 是承重判据**：T2 守字宽语义，T4 守换行正确性。

## 5 未决

1. **宽字符字形未接** —— 本片只接 ASCII。
2. **输入法（拼音候选框）未做** —— AUI §7.6 已裁决必须有，工作量显著。
3. **标点避头尾** 未做。
4. 真机 0/51。

## 6 实测结果（本片完成后补记）

### 6.1 正向

```
aui-text: 22 passed; 0 failed
check: 42/42
gen_baseline_snapshot.py --write ⇒ tests=849 fuzz=6 checks=42
```

### 6.2 **字形不是本片造的（实测发现）**

ADR-468 §1 写着：字形就在 `kernel/src/display/fbcon.rs`（三套位图）与
`kernel/assets/font*.hex`。**本片直接复用那份数据。**

| 项 | 实测 |
|---|---|
| `FONT_ASCII: [[u16; 32]; 95]` | 95 个可显示 ASCII |
| `CELL_W / CELL_H` | **8 / 19** —— `Metrics::DEFAULT` 与它对齐 |
| `kernel/assets/font8x16*.hex` | 6 个文件，95 行 + 848 行宽字符 |

**这是本仓库反复踩过的坑**（ADR-418/439/445 三次「没先搜就下判断」）。
**本片先搜了 `kernel/src` 与 `kernel/assets`，字形就在那里。**

### 6.3 22 条测试的承重点

| 判据 | 测试 | 验什么 |
|---|---|---|
| **T1** | `t1_measure_width_is_cells_times_advance` / `t1b` / `t1c` / `t1d` | 宽 = 字符数 x 字宽；取最长行 |
| **T2** | **`t2_cjk_is_double_width`** / **`t2b_cjk_measure_is_double`** / `t2c` | **CJK = 2 x ASCII** |
| **T3** | `t3_no_wrap_when_fits` / `t3b_wraps_at_space` / `t3c_cjk_wraps_anywhere` | 不超宽不断行 |
| **T4** | **`t4_no_line_exceeds_max_width`** / `t4b_long_word_is_hard_broken` / **`t4c_for_each_line_respects_limits`** | **任何行不超 `max_w`** |
| **T5** | `t5_newline_is_hard_break` / `t5b` / `t5c` | `\n` 硬换行 |
| — | `ascii_rows_covers_printable_range` / `ascii_space_is_blank` / `ascii_exclamation_is_not_blank` | 字形表覆盖与非空 |

### 6.4 负样本（两条承重判据都精确变红）

**M1：CJK 当成半角**
```
test tests::t2_cjk_is_double_width ... FAILED
test tests::t2b_cjk_measure_is_double ... FAILED
assertion `left == right` failed: **T2：CJK 必须是 2**
test result: FAILED. 20 passed; 2 failed
```

**M2：`for_each_line` 从不换行**
```
test tests::t4_no_line_exceeds_max_width ... FAILED
test tests::t4c_for_each_line_respects_limits ... FAILED
test result: FAILED. 20 passed; 2 failed
```

### 6.5 **一个我自己写错的测试**

`t2b` 第一版写成：
```rust
let (w1, _) = measure("ab", M);      // 2 个 ASCII = 16px
let (w2, _) = measure("中文", M);    // 2 个 CJK   = 32px
assert_eq!(w2.0, w1.0, "两个 CJK = 四个 ASCII 宽");  // ❌ 自相矛盾
```

**断言说「两个 CJK = 四个 ASCII」，但取的是 `ab`（两个 ASCII）。**
**数据是对的（CJK 确实是 2），是测试写错了。**

修正后同时比 `abcd`（四个 ASCII）与 `中文`（两个 CJK），**并加一条 `assert_ne!` 守住两者不同**。

### 6.6 读数

| 项 | 前 | 后 |
|---|---|---|
| `check` | 42/42 | **42/42** |
| `host_tests`（基线）| 827 | **849**（+22）|
| workspace 成员 | 31 | **32** |
| **字体渲染** | ❌ 无 crate | **✅ 22 条测试** |

### 6.7 **诚实边界**

| 项 | 状态 |
|---|---|
| **字形数据接入** | ✅ **95 个 ASCII** |
| **度量（宽/行高）** | ✅ **常量化，布局可算** |
| **换行（CJK 任意 / 西文按空格 / `\n`）** | ✅ **已实现** |
| **宽字符（848 个）字形** | ❌ **未接** —— 只接了 ASCII |
| **字形→像素渲染** | ❌ **未做** —— 本 crate 只算布局 |
| **输入法（拼音候选框）** | ❌ **未做** —— AUI §7.6 已裁决必须有 |
| **标点避头尾** | ❌ 未做 |

**「字形数据在手 + 排版算对」≠「能在屏幕上看到字」** ——
字形→像素还需一层。

### 6.8 未决

1. **宽字符（848 个）字形未接** —— 本片只接 ASCII。
2. **字形→像素渲染未做** —— 需在 `aui-render` 加一层。
3. **输入法（拼音候选框）未做** —— AUI §7.6 已裁决必须有。
4. **标点避头尾未做**。
5. 真机 0/51。
