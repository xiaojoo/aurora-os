# confirm-dialog

层级: W

职责: confirm-dialog 控件。源：`crates\host-ui\ui\components\confirm-dialog.slint`。

## 属性(in)

| 名称 | 类型 | 默认 | 取值范围 | 说明 |
|---|---|---|---|---|
| open | bool | — | — | `crates\host-ui\ui\components\confirm-dialog.slint` |
| title | string | — | — | `crates\host-ui\ui\components\confirm-dialog.slint` |
| message | string | — | — | `crates\host-ui\ui\components\confirm-dialog.slint` |
| confirm-text | string | — | — | `crates\host-ui\ui\components\confirm-dialog.slint` |
| cancel-text | string | — | — | `crates\host-ui\ui\components\confirm-dialog.slint` |
| danger | bool | — | — | `crates\host-ui\ui\components\confirm-dialog.slint` |
| overlay-width | length | — | — | `crates\host-ui\ui\components\confirm-dialog.slint` |
| overlay-height | length | — | — | `crates\host-ui\ui\components\confirm-dialog.slint` |

## 状态(内部)

| 状态 | 是否存在 | 说明 |
|---|---|---|
| 默认 | ✅ | 常态 |
| 悬停 | ✅ | 鼠标进入 |
| 按下 | ✅ | 按住 |
| 聚焦 | ✅ | Tab 到达 |
| 禁用 | ✅ | 不可用 |
| 选中 | ✅ | 选中态 |
| 加载 | ❌ | 无加载态 |

## 回调(out)

| 名称 | 参数 | 触发时机 |
|---|---|---|
| confirmed | () | 用户交互时 |
| cancelled | () | 用户交互时 |

## 令牌

从 `theme.slint` 取色与尺寸，**不允许字面量**。

## 布局契约

| 项 | 约束 |
|---|---|
| 最小尺寸 | 由内容决定 |
| 首选尺寸 | 同最小 |
| 最大尺寸 | 无上限 |
| 溢出行为 | 裁剪 |

## 交互

单击 / 双击 / 右键 / 拖动 / 键盘 / 滚轮 —— 按控件实际实现逐项确认。

## 动画

待补（遵循 AUI §7.7：时长与缓动必须显式声明）。

## 无障碍

| 项 | 值 |
|---|---|
| role | 待定 |
| label | 待定 |
| value | 待定 |

## 视觉基线

待建：`docs/testing/a11y-ui/confirm-dialog.png`。

## 测试

| 类别 | 状态 |
|---|---|
| 布局 | 待补 |
| 命中 | 待补 |
| 绘制命令 | 待补 |
