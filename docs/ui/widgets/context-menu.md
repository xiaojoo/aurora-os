# context-menu

层级: S

职责: context-menu 控件。源：`crates\host-ui\ui\shell\context-menu.slint`。

## 属性(in)

| 名称 | 类型 | 默认 | 取值范围 | 说明 |
|---|---|---|---|---|
| text | string | — | — | `crates\host-ui\ui\shell\context-menu.slint` |
| danger | bool | — | — | `crates\host-ui\ui\shell\context-menu.slint` |
| disabled | bool | — | — | `crates\host-ui\ui\shell\context-menu.slint` |
| expanded | bool | — | — | `crates\host-ui\ui\shell\context-menu.slint` |
| shortcut | string | — | — | `crates\host-ui\ui\shell\context-menu.slint` |
| mark | int | — | — | `crates\host-ui\ui\shell\context-menu.slint` |
| icon-size | int | — | — | `crates\host-ui\ui\shell\context-menu.slint` |
| auto-arrange | bool | — | — | `crates\host-ui\ui\shell\context-menu.slint` |
| align-grid | bool | — | — | `crates\host-ui\ui\shell\context-menu.slint` |
| show-icons | bool | — | — | `crates\host-ui\ui\shell\context-menu.slint` |
| flip-sub | bool | — | — | `crates\host-ui\ui\shell\context-menu.slint` |
| sub-open | int | — | — | `crates\host-ui\ui\shell\context-menu.slint` |
| want | int | — | — | `crates\host-ui\ui\shell\context-menu.slint` |
| sv0 | bool | — | — | `crates\host-ui\ui\shell\context-menu.slint` |
| sv1 | bool | — | — | `crates\host-ui\ui\shell\context-menu.slint` |
| sv2 | bool | — | — | `crates\host-ui\ui\shell\context-menu.slint` |
| sv3 | bool | — | — | `crates\host-ui\ui\shell\context-menu.slint` |
| sv4 | bool | — | — | `crates\host-ui\ui\shell\context-menu.slint` |
| sv5 | bool | — | — | `crates\host-ui\ui\shell\context-menu.slint` |
| ss0 | bool | — | — | `crates\host-ui\ui\shell\context-menu.slint` |
| ss1 | bool | — | — | `crates\host-ui\ui\shell\context-menu.slint` |
| ss2 | bool | — | — | `crates\host-ui\ui\shell\context-menu.slint` |
| ss3 | bool | — | — | `crates\host-ui\ui\shell\context-menu.slint` |
| on-view-sub | bool | — | — | `crates\host-ui\ui\shell\context-menu.slint` |
| on-sort-sub | bool | — | — | `crates\host-ui\ui\shell\context-menu.slint` |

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
| hover-changed | (bool) | 用户交互时 |
| new-folder | () | 用户交互时 |
| new-text | () | 用户交互时 |
| open-terminal | () | 用户交互时 |
| open-display | () | 用户交互时 |
| open-personalize | () | 用户交互时 |
| refresh | () | 用户交互时 |
| arrange | () | 用户交互时 |
| set-icon-size | (int) | 用户交互时 |
| toggle-auto-arrange | () | 用户交互时 |
| toggle-align-grid | () | 用户交互时 |
| toggle-show-icons | () | 用户交互时 |
| sort-by | (int) | 用户交互时 |
| open | () | 用户交互时 |
| rename | () | 用户交互时 |
| copy | () | 用户交互时 |
| delete | () | 用户交互时 |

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

待建：`docs/testing/a11y-ui/context-menu.png`。

## 测试

| 类别 | 状态 |
|---|---|
| 布局 | 待补 |
| 命中 | 待补 |
| 绘制命令 | 待补 |
