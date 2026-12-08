# task-bar

层级: S

职责: task-bar 控件。源：`crates\host-ui\ui\shell\task-bar.slint`。

## 属性(in)

| 名称 | 类型 | 默认 | 取值范围 | 说明 |
|---|---|---|---|---|
| icon-source | image | — | — | `crates\host-ui\ui\shell\task-bar.slint` |
| label | string | — | — | `crates\host-ui\ui\shell\task-bar.slint` |
| active | bool | — | — | `crates\host-ui\ui\shell\task-bar.slint` |
| focused | bool | — | — | `crates\host-ui\ui\shell\task-bar.slint` |
| time | string | — | — | `crates\host-ui\ui\shell\task-bar.slint` |
| date | string | — | — | `crates\host-ui\ui\shell\task-bar.slint` |
| windows-mode | bool | — | — | `crates\host-ui\ui\shell\task-bar.slint` |
| bar-opacity | float | — | — | `crates\host-ui\ui\shell\task-bar.slint` |
| control-center-open | bool | — | — | `crates\host-ui\ui\shell\task-bar.slint` |
| notifications-open | bool | — | — | `crates\host-ui\ui\shell\task-bar.slint` |
| network-open | bool | — | — | `crates\host-ui\ui\shell\task-bar.slint` |
| calendar-open | bool | — | — | `crates\host-ui\ui\shell\task-bar.slint` |
| focus-icon | image | — | — | `crates\host-ui\ui\shell\task-bar.slint` |
| focus-name | string | — | — | `crates\host-ui\ui\shell\task-bar.slint` |
| has-unread | bool | — | — | `crates\host-ui\ui\shell\task-bar.slint` |
| files-active | bool | — | — | `crates\host-ui\ui\shell\task-bar.slint` |
| term-active | bool | — | — | `crates\host-ui\ui\shell\task-bar.slint` |
| settings-active | bool | — | — | `crates\host-ui\ui\shell\task-bar.slint` |
| browser-active | bool | — | — | `crates\host-ui\ui\shell\task-bar.slint` |
| editor-active | bool | — | — | `crates\host-ui\ui\shell\task-bar.slint` |
| photos-active | bool | — | — | `crates\host-ui\ui\shell\task-bar.slint` |
| monitor-active | bool | — | — | `crates\host-ui\ui\shell\task-bar.slint` |
| focused-window | int | — | — | `crates\host-ui\ui\shell\task-bar.slint` |
| user-btn-x | length | — | — | `crates\host-ui\ui\shell\task-bar.slint` |
| user-btn-y | length | — | — | `crates\host-ui\ui\shell\task-bar.slint` |
| user-btn-w | length | — | — | `crates\host-ui\ui\shell\task-bar.slint` |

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
| desktop | () | 用户交互时 |
| toggle-user-menu | () | 用户交互时 |
| toggle-control-center | () | 用户交互时 |
| toggle-network | () | 用户交互时 |
| toggle-calendar | () | 用户交互时 |
| toggle-notifications | () | 用户交互时 |
| toggle-launcher | () | 用户交互时 |
| open-files | () | 用户交互时 |
| open-terminal | () | 用户交互时 |
| open-settings | () | 用户交互时 |
| open-browser | () | 用户交互时 |
| open-editor | () | 用户交互时 |
| open-photos | () | 用户交互时 |
| open-monitor | () | 用户交互时 |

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

待建：`docs/testing/a11y-ui/task-bar.png`。

## 测试

| 类别 | 状态 |
|---|---|
| 布局 | 待补 |
| 命中 | 待补 |
| 绘制命令 | 待补 |
