# wallpaper-swatch

层级: P

职责: 壁纸色块选项。

## 属性(in)

| 名称 | 类型 | 默认 | 取值范围 | 说明 |
|---|---|---|---|---|
| c1 | color | — | — | 来自 components/wallpaper-swatch.slint |
| c2 | color | — | — | 来自 components/wallpaper-swatch.slint |
| name | string | — | — | 来自 components/wallpaper-swatch.slint |
| on | bool | — | — | 来自 components/wallpaper-swatch.slint |

## 状态(内部)

| 状态 | 是否存在 | 说明 |
|---|---|---|
| 默认 | ✅ | 常态 |
| 悬停 | ❌ | 本控件无 hover 变化 |
| 按下 | ❌ | 无按下态 |
| 聚焦 | ❌ | 不可聚焦 |
| 禁用 | ❌ | 无禁用态 |
| 选中 | ❌ | 无选中态 |
| 加载 | ❌ | 无加载态 |

## 回调(out)

| 名称 | 参数 | 触发时机 |
|---|---|---|
| — | — | 本控件**无回调**（不产生事件） |

## 令牌

从 `theme.slint` 取色与尺寸，**不允许字面量**（AUI §8.2 模板要求）。

## 布局契约

| 项 | 约束 |
|---|---|
| 最小尺寸 | 由内容决定（自适应） |
| 首选尺寸 | 同最小 |
| 最大尺寸 | 无上限 |
| 溢出行为 | 裁剪 |

## 交互

无交互（纯展示）。

## 动画

无动画。

## 无障碍

| 项 | 值 |
|---|---|
| role | 无（装饰性） |
| label | — |
| value | — |

## 视觉基线

待建：`docs/testing/a11y-ui/wallpaper-swatch.png`，容差见 `docs/testing/p4-tolerance.md`。

## 测试

| 类别 | 状态 |
|---|---|
| 布局 | 待补（本控件尚未迁入 aui-widgets） |
| 命中 | 不适用（无交互） |
| 绘制命令 | 待补 |
