# ADR-559：**`Theme` 终于存在了** —— 令牌容器 + 整体缩放

状态：**已采纳**（2026-12-09；`check 42/42`、**7 个新测试 + 变异证红**）
关联：§7.8（主题与样式）、ADR-558（悬停延迟）、ADR-555（文档过期）。

> 写作纪律：每条结论标【实测】。

## 1 **前提：`Theme` 在整个 `crates/` 里根本不存在**【实测】

```
Get-ChildItem crates -Recurse -Include *.rs | Select-String "pub struct Theme"
→ 一条也没有
```

**而文档 §7.8 用三行要求它：**

| 行 | 要求 |
|---|---|
| 615 | **令牌化**：颜色、间距、圆角、字号、阴影、**动画时长**全部来自 Theme；**控件不得写字面量** |
| 616 | 尺寸也走令牌，并支持**整体缩放系数** |
| 617 | 暗/亮两套 + 毛玻璃强度 + 减少透明度开关 |

## 2 三个结构体

```rust
pub struct Palette { bg, fg, fg_dim, surface, accent, border }   // 六个颜色令牌
pub struct Sizes { space, radius, font, line_h, border_w }        // 五个尺寸令牌
pub struct Theme {
    palette: Palette, sizes: Sizes,
    scale_pct: u16,     // **整体缩放系数**
    shadow: u16, anim_ms: u16, blur: u8, reduce_alpha: bool,
}
```

### 2.1 **它只是容器**

**本片不改造任何现有控件** —— 那是另一个工程。
本片只把令牌**定义出来、可验、可缩放**。

## 3 **缩放的三个细节**

### 3.1 四舍五入

```rust
let n = v as u32 * self.scale_pct as u32 + 50;
let d = n / 100;
```

**用 `+50` 后除以，不是直接除** —— 避开「10 在 105% 下变 10」那种不对称。

### 3.2 最小为 1

```rust
if d < 1 { 1 }
```

**一个字号缩到 0 就没了。**

### 3.3 饱和到 `u16::MAX`

很大的 `scale_pct` 乘很大的 `v` 不会回绕。

## 4 **七个新测试**【实测】

| 测试 | 它咬什么 |
|---|---|
| `theme_default_does_not_scale` | 100% 下尺寸被改了 |
| `theme_scale_200` | 200% 下翻倍不对 |
| **`theme_scale_rounds`** | **105% 下不进位** |
| **`theme_scale_never_zero`** | **缩到 0** |
| `theme_has_two_palettes` | 暗/亮两套相同 |
| `theme_hover_delay_from_token` | 悬停延迟不跟 `anim_ms` 走 |
| `theme_reduce_alpha_switch` | `reduce_alpha` 开关无效 |

```
test result: ok. 30 passed; 0 failed
（原 23）
```

## 5 **变异证红**【实测】

变异：去掉 `+50`（不四舍五入）。

```
test tests::theme_scale_rounds ... FAILED
assertion `left == right` failed: 105% 下 10 应进位到 11
  left: 10
 right: 11
```

还原后 30 个全部通过。

## 6 读数

```
check: 42/42
aui-core: 30 passed（原 23）
全库宿主测试: 1041（原 1034）
```

## 7 **诚实边界**

| 项 | 状态 |
|---|---|
| **`Theme` / `Palette` / `Sizes` 已实现** | ✅ **已实测（7 个测试）** |
| **整体缩放系数** | ✅ 四舍五入 + 最小 1 |
| **暗/亮两套 + 毛玻璃 + 减少透明** | ✅ 字段就位 |
| **变异会红** | ✅ **已实测** |
| **`check`** | ✅ 42/42 |
| **控件真的用上它了吗** | ❌ **没有** —— 所有控件仍写字面量 |
| **阴影真的画了吗** | ❌ **只有字段** |
| **毛玻璃真的做了吗** | ❌ **只有字段** |
| **动态切换主题** | ❌ 未实现 |

**`Theme` 现在存在了；但它还没被任何控件用过。**

## 8 一个必须说清楚的差距

**文档 615 行的原话是「控件不得写字面量」。**

**而现在所有 AUI 控件都在写：**

```rust
// aui-calc：
aui_calc::Colors { bg: 0xFF20_2020, fg: 0xFFE0_E0E0, key_bg: 0xFF40_4040, accent: 0xFF10_3060 }
// aui-shell / aui-widgets：
0xFF112233FF, 0xFFDEADBEEF, ...
```

**本片只把令牌定义出来，没改任何控件。**

**下一步要把 `aui-calc::Colors` 这类东西换成 `Theme::palette`** ——
但那会改动所有调用方，**应该单独一片**。

## 9 未决

1. **控件未用上 Theme** —— 所有控件仍写字面量。
2. **阴影未实现** —— 只有 `shadow` 字段。
3. **毛玻璃未实现** —— 只有 `blur` 字段。
4. **动态切换主题未实现**。
5. **`HoverDelay` 未接 Theme** —— `hover_delay_ms()` 已有，但调用方仍传字面量。
6. **双击 / 右键 / 滚轮未实现** —— §622 列了七种手势。
7. **Alt-Tab 仍未接** —— 修饰键位仍不在 16 字节里。
8. **`auicalc` 走的是 `Router::on_button`，不是 `route_pointer`**。
9. G11 第二条的 1/10 阈值仍未真验。
10. 两套换行实现仍未合并（ADR-522）。
11. 字形表仍只有 848 项（ADR-519）。
12. 真机 0/51。
