# ADR-554：**Dock 悬停预览定位已实现** —— 且越界时是平移不是截断

状态：**已采纳**（2026-12-09；`check 42/42`、**7 个新测试 + 变异证红**）
关联：§3.8（预览与最小化）、§10.1（G9）、ADR-545（缩放预览）。

> 写作纪律：每条结论标【实测】。

## 1 文档要求

`docs/design/AUI方案-图形栈与界面框架详细文档-整理稿.md`：

| 行 | 写的是 |
|---|---|
| 344 | 壳客户端请求 `get_window_preview(window_id, max_w, max_h)`，合成器返回缩放后的只读表面 |
| 626 | **Dock / 任务栏 → `aui-shell`，悬停预览走 §3.8** |

**合成器侧的 `preview_scaled`（ADR-545）已有。壳侧还差两件事：**

1. 鼠标在哪个 Dock 项上（命中）；
2. 预览框该放在哪（定位）。

## 2 三个新函数

```rust
pub fn dock_hit(at: Rect, p: Point) -> Option<usize>
pub fn dock_item_rect(at: Rect, idx: usize) -> Option<Rect>
pub fn dock_preview_rect(at: Rect, idx: usize, pw: Px, ph: Px, screen_w: u16) -> Option<Rect>
```

### 2.1 **与 `dock` 用同一个切法**

```rust
let slot = at.w.0 / n;
let w = if i == n - 1 { at.w.sub(Px(slot.0 * (n - 1))) } else { slot };
```

**最后一项向右延伸** —— 与 `dock` 的 `if i == n-1` 分支一致。
两处各算就是 ADR-521 漂移的病因，所以它们必须同一个式子。

## 3 **三个约束**

| 约束 | 为什么 |
|---|---|
| 水平居中于项 | 否则预览看起来不属于那个项 |
| 垂直贴在 Dock 上方 | 否则遮住 Dock 本身 |
| **不越出 `screen_w` 左右边界** | 否则最左/最右两个项的预览会被裁掉 |

### 3.1 **越界时是平移而不是截断**

```rust
if x < 0 { x = 0; }
let max_x = screen_w as i32 - pw.0 as i32;
if max_x >= 0 && x > max_x { x = max_x; }
```

**截断会让预览图变形** —— 宽度不变才能保证是同一张图。

## 4 **七个新测试**【实测】

| 测试 | 它咬什么 |
|---|---|
| `dock_hit_five_items` | 五个项各命中自己的中心 |
| `dock_hit_outside_is_none` | Dock 外也命中 |
| `dock_last_item_extends` | 最后一项不延伸 |
| `dock_preview_centered_above` | 预览没居中 / 没贴在上方 |
| **`dock_preview_clamps_left_edge`** | **左边界没平移** |
| **`dock_preview_clamps_right_edge`** | **右边界没平移** |
| `dock_item_rect_bounds` | 越界项不返 None |

```
test result: ok. 32 passed; 0 failed
（原 25）
```

## 5 **变异证红**【实测】

变异：去掉左边界平移。

```
test tests::dock_preview_clamps_left_edge ... FAILED
assertion `left == right` failed: 不能越出左边界
  left: 65506
 right: 0
```

**`65506` 就是 `-30 as u16` 的回绕值** —— 不平移时，负坐标变成一个巨大的正数。

**这不是「差了 30 像素」，是「预览框跑到屏幕外 65000 像素」。**

还原后 32 个全部通过。

## 6 读数

```
check: 42/42
aui-shell: 32 passed（原 25）
全库宿主测试: 1018（原 1011）
```

## 7 **诚实边界**

| 项 | 状态 |
|---|---|
| **`dock_hit` / `dock_item_rect` / `dock_preview_rect` 已实现** | ✅ **已实测（7 个测试）** |
| **与 `dock` 同一个切法** | ✅ 同一个式子 |
| **变异会红** | ✅ **已实测** |
| **`check`** | ✅ 42/42 |
| **它调 `preview_scaled` 了吗** | ❌ **没有** —— 本片只算位置 |
| **悬停延迟** | ❌ **未实现** —— §616 要求「延迟」 |
| **`get_window_preview` 接口** | ❌ **未实现** —— 文档 344 行的签名 |
| **预览帧率 ≤ 10 fps** | ❌ 未实现 |

**定位已实现；但它还不会真的拿到预览图。**

## 8 一个需要说清楚的差距

**文档 344 行定义的接口与现有的不一样：**

| | 文档 344 | ADR-545 的 `preview_scaled` |
|---|---|---|
| 签名 | `get_window_preview(id, max_w, max_h)` | `preview_scaled(id, dst, dw, dh)` |
| 返回 | 一块只读表面 | 写进调用方缓存 |
| 分配 | 合成器分配 | 调用方分配 |

**差别根源：`aui-compositor` 是 `no_std` 无堆，它分配不了一块表面。**

**要真的按文档 344 行做，得先解决「谁分配那块表面」** ——
那是 `SYS_SURFACE_CREATE` 的事，而**新增 syscall 需要先问**。

## 9 未决

1. **它没调 `preview_scaled`** —— 本片只算位置。
2. **悬停延迟未实现** —— §616 要求「延迟」。
3. **`get_window_preview` 接口未实现** —— 文档 344 行的签名。
4. **预览帧率 ≤ 10 fps 未实现**。
5. **与键盘 Alt/Tab 事件接线未接** —— 需改事件格式（需授权）。
6. **`SYS_SURFACE_CREATE` 未实现** —— 新增 syscall 需要先问。
7. **`auicalc` 走的是 `Router::on_button`，不是 `route_pointer`**。
8. G11 第二条的 1/10 阈值仍未真验。
9. 两套换行实现仍未合并（ADR-522）。
10. 字形表仍只有 848 项（ADR-519）。
11. 真机 0/51。
