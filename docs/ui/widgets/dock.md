# dock

层级: S

职责: dock 控件。源：`crates\host-ui\ui\shell\dock.slint`。

## 属性(in)

| 名称 | 类型 | 默认 | 取值范围 | 说明 |
|---|---|---|---|---|
| files-active | bool | — | — | `crates\host-ui\ui\shell\dock.slint` |
| term-active | bool | — | — | `crates\host-ui\ui\shell\dock.slint` |
| settings-active | bool | — | — | `crates\host-ui\ui\shell\dock.slint` |
| browser-active | bool | — | — | `crates\host-ui\ui\shell\dock.slint` |
| editor-active | bool | — | — | `crates\host-ui\ui\shell\dock.slint` |
| photos-active | bool | — | — | `crates\host-ui\ui\shell\dock.slint` |
| monitor-active | bool | — | — | `crates\host-ui\ui\shell\dock.slint` |
| focused-window | int | — | — | `crates\host-ui\ui\shell\dock.slint` |
| scales | [float] | — | — | `crates\host-ui\ui\shell\dock.slint` |
| offsets | [float] | — | — | `crates\host-ui\ui\shell\dock.slint` |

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
| hover | (length) | 用户交互时 |
| leave | () | 用户交互时 |
| toggle-launcher | () | 用户交互时 |
| open-files | () | 用户交互时 |
| open-terminal | () | 用户交互时 |
| open-settings | () | 用户交互时 |
| open-browser | () | 用户交互时 |
| open-editor | () | 用户交互时 |
| open-photos | () | 用户交互时 |
| open-monitor | () | 用户交互时 |
| open-other | () | 用户交互时 |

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

待建：`docs/testing/a11y-ui/dock.png`。

## 测试

| 类别 | 状态 |
|---|---|
| 布局 | 待补 |
| 命中 | 待补 |
| 绘制命令 | 待补 |
