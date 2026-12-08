# ADR-549：**Alt-Tab 切换器已实现** —— 只做状态机，不画图

状态：**已采纳**（2026-12-09；`check 42/42`、**7 个新测试 + 变异证红**）
关联：ADR-547（预览）、§10.1（G9）、§1.1（每窗口独立缓冲）。

> 写作纪律：每条结论标【实测】。

## 1 文档要求

| 行 | 写的是 |
|---|---|
| 19 | Dock 悬停预览、**Alt-Tab**、最小化动画在「每窗口独立缓冲」的架构下是**缩放合成** |
| 737 | | G9 | Dock 预览 / **Alt-Tab** / 最小化 | ... |

ADR-544/545/547 把预览层建好了。**Alt-Tab 本身连库层都没有。**

## 2 **本片只做状态机，不画图**

| 职责 | 归谁 |
|---|---|
| 画一个缩略图列表 | `aui-widgets` |
| **选中谁 / 怎么循环 / 松开时提谁** | **本片的 `AltTab`** |

**两件事分开，才能各自测。**

## 3 三个状态与四个动作

```rust
pub struct AltTab { active: bool, sel: usize }
```

| 动作 | 行为 |
|---|---|
| `open(n)` | 激活并选中 0。**已激活时 no-op** |
| `advance(n)` | **循环**后移。未激活时 no-op |
| `close()` | 返 `Some(sel)` 并退出激活；未激活返 `None` |
| `cancel()` | 退出激活，**不返回选中项** |

### 3.1 三个容易写错的地方

| 容易错 | 为什么错 | 本片的做法 |
|---|---|---|
| `open` 允许重复激活 | Alt 长按会产生多次按下消息，选中会被归零 | **`if self.active { return; }`** |
| `advance` 不循环 | 到末尾就卡住 | **`(sel + 1) % n`** |
| 未激活时 `close` 返 0 | 调用方会把「单独按 Tab」当成切换 | **返 `None`** |

## 4 为什么还要 `window_rect` 与 `live_windows`

Alt-Tab 要遍历存活窗口。**而内部数组里有「已关闭但占槽」的项**。

```rust
pub fn window_rect(&self, id: usize) -> Option<Rect>     // 不存活返 None
pub fn live_windows(&self, dst: &mut [usize]) -> usize   // no_std 无堆，调用方给缓存
```

## 5 **七个新测试**【实测】

| 测试 | 它咬什么 |
|---|---|
| **`alttab_cycles_through_windows`** | **Tab 不循环** |
| **`alttab_close_returns_selection`** | **未激活时 close 返了东西** |
| **`alttab_advance_ignored_when_inactive`** | **单独按 Tab 改了选中** |
| **`alttab_open_is_idempotent`** | **Alt 长按把选中归零** |
| `alttab_empty_does_not_activate` | 空列表也激活 |
| **`live_windows_skips_closed`** | **已关闭的窗口出现在列表里** |
| `window_rect_none_when_closed` | 已关闭仍返矩形 |

```
test result: ok. 44 passed; 0 failed
（原 37）
```

## 6 **变异证红**【实测】

变异：把 `advance` 的 `(sel + 1) % n` 改成 `sel + 1`。

```
test tests::alttab_cycles_through_windows ... FAILED
assertion `left == right` failed: Tab 应该循环
  left: 3
 right: 0
```

**它咬住了「不循环」。** 还原后 44 个全部通过。

## 7 读数

```
check: 42/42
aui-compositor: 44 passed（原 37）
全库宿主测试: 997（原 990）
```

## 8 **诚实边界**

| 项 | 状态 |
|---|---|
| **`AltTab` 状态机已实现** | ✅ **已实测（5 个测试）** |
| **`window_rect` / `live_windows` 已实现** | ✅ **已实测（2 个测试）** |
| **变异会红** | ✅ **已实测** |
| **`check`** | ✅ 42/42 |
| **画缩略图列表** | ❌ **未做** —— 那是 `aui-widgets` 的事 |
| **与键盘 Alt/Tab 事件接线** | ❌ 未接 |
| **松开后提到顶层** | ❌ 未实现（`close` 只返序号）|
| **真实窗口** | ❌ 未验 |

**Alt-Tab 的状态机已实现；但它还没被任何真实调用方用过，也不画图。**

## 9 一个必须说清楚的局限

**`close()` 只返序号，不提层。** 提层是合成器的事（`raise`），
本片不把它接进来 —— **那会让状态机同时改 UI 状态**。

正确的接法是调用方：

```rust
if let Some(i) = alttab.close() { comp.raise(live[i]); }
```

## 10 未决

1. **画缩略图列表未做**。
2. **与键盘 Alt/Tab 事件接线未接**。
3. **松开后提到顶层未实现**。
4. **真实窗口未验**。
5. **Dock 悬停预览未接**。
6. **双线性 / 抗锯齿未做**。
7. **`auicalc` 走的是 `Router::on_button`，不是 `route_pointer`**。
8. G11 第二条的 1/10 阈值仍未真验。
9. 两套换行实现仍未合并（ADR-522）。
10. 字形表仍只有 848 项（ADR-519）。
11. 真机 0/51。
