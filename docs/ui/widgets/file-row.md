# file-row

层级: C

职责: file-row 控件。源：`crates\host-ui\ui\components\file-row.slint`。

## 属性(in)

| 名称 | 类型 | 默认 | 取值范围 | 说明 |
|---|---|---|---|---|
| icon-source | image | — | — | `crates\host-ui\ui\components\file-row.slint` |
| icon-color | color | — | — | `crates\host-ui\ui\components\file-row.slint` |
| name | string | — | — | `crates\host-ui\ui\components\file-row.slint` |
| size | string | — | — | `crates\host-ui\ui\components\file-row.slint` |
| date | string | — | — | `crates\host-ui\ui\components\file-row.slint` |
| perm | string | — | — | `crates\host-ui\ui\components\file-row.slint` |
| selected | bool | — | — | `crates\host-ui\ui\components\file-row.slint` |
| cut | bool | — | — | `crates\host-ui\ui\components\file-row.slint` |
| size-w | length | — | — | `crates\host-ui\ui\components\file-row.slint` |
| date-w | length | — | — | `crates\host-ui\ui\components\file-row.slint` |
| perm-w | length | — | — | `crates\host-ui\ui\components\file-row.slint` |
| last | bool | — | — | `crates\host-ui\ui\components\file-row.slint` |
| show-border | bool | — | — | `crates\host-ui\ui\components\file-row.slint` |
| show-checkbox | bool | — | — | `crates\host-ui\ui\components\file-row.slint` |
| icon-size | length | — | — | `crates\host-ui\ui\components\file-row.slint` |

## 状态(内部)

| 状态 | 是否存在 | 说明 |
|---|---|---|
| 默认 | ✅ | 常态 |
| 悬停 | ❌ | 无 hover 变化 |
| 按下 | ❌ | 无按下态 |
| 聚焦 | ❌ | 不可聚焦 |
| 禁用 | ❌ | 无禁用态 |
| 选中 | ❌ | 无选中态 |
| 加载 | ❌ | 无加载态 |

## 回调(out)

| 名称 | 参数 | 触发时机 |
|---|---|---|
| selected-now | (bool, bool) | 用户交互时 |
| activated | () | 用户交互时 |
| context | (length, length) | 用户交互时 |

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

无交互（纯展示）。

## 动画

待补（遵循 AUI §7.7：时长与缓动必须显式声明）。

## 无障碍

| 项 | 值 |
|---|---|
| role | 待定 |
| label | 待定 |
| value | 待定 |

## 视觉基线

待建：`docs/testing/a11y-ui/file-row.png`。

## 测试

| 类别 | 状态 |
|---|---|
| 布局 | 待补 |
| 命中 | 待补 |
| 绘制命令 | 待补 |
