# desktop-icons

层级: S

职责: desktop-icons 控件。源：`crates\host-ui\ui\shell\desktop-icons.slint`。

## 属性(in)

| 名称 | 类型 | 默认 | 取值范围 | 说明 |
|---|---|---|---|---|
| layout | [length] | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |
| selected | int | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |
| area-height | length | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |
| any-dragging | bool | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |
| icons-visible | bool | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |
| scale | float | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |
| icon-w | length | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |
| icon-h | length | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |
| sel0 | bool | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |
| sel1 | bool | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |
| sel2 | bool | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |
| sel3 | bool | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |
| sel4 | bool | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |
| sel5 | bool | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |
| cell-w | length | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |
| cell-h | length | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |
| pad-x | length | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |
| pad-y | length | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |
| boxing | bool | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |
| box-x0 | length | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |
| box-y0 | length | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |
| box-x1 | length | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |
| box-y1 | length | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |
| x0 | length | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |
| y0 | length | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |
| x1 | length | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |
| y1 | length | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |
| x2 | length | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |
| y2 | length | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |
| x3 | length | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |
| y3 | length | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |
| x4 | length | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |
| y4 | length | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |
| x5 | length | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |
| y5 | length | — | — | `crates\host-ui\ui\shell\desktop-icons.slint` |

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
| open-files-at | (string) | 用户交互时 |
| open-terminal | () | 用户交互时 |
| open-editor | () | 用户交互时 |
| open-trash | () | 用户交互时 |
| escape-pressed | () | 用户交互时 |
| toggle-launcher-key | () | 用户交互时 |
| drop-icons | (int, [length]) | 用户交互时 |
| arrange-requested | () | 用户交互时 |
| area-changed | (length, length) | 用户交互时 |
| context-menu | (int, int, length, length) | 用户交互时 |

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

待建：`docs/testing/a11y-ui/desktop-icons.png`。

## 测试

| 类别 | 状态 |
|---|---|
| 布局 | 待补 |
| 命中 | 待补 |
| 绘制命令 | 待补 |
