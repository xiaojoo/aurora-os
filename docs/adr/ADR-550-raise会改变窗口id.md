# ADR-550：**`raise` 会改变窗口 id** —— 这是一个容易踩的陷阱

状态：**已采纳**（2026-12-09；`check 42/42`、**1 个新测试 + 变异证红**）
关联：ADR-549（Alt-Tab）、ADR-548（`live_windows`）、`raise`。

> 写作纪律：每条结论标【实测】。

## 1 **实测：`raise` 挪数组**【实测】

```rust
pub fn raise(&mut self, id: usize) -> bool {
    let w = self.windows[id];
    let mut i = id;
    while i + 1 < self.n {
        self.windows[i] = self.windows[i + 1];   // ← **后面的往前挪**
        i += 1;
    }
    self.windows[self.n - 1] = w;
    ...
}
```

实测：三个窗口 `a(x=0) b(x=10) d(x=20)`，`raise(a)` 之后：

| id | raise 前 | raise 后 |
|---|---|---|
| 0 | a（x=0）| **b（x=10）** |
| 1 | b（x=10）| **d（x=20）** |
| 2 | d（x=20）| **a（x=0）** |

**`id` 是数组下标，而数组被挪动了 ⇒ `id` 指向的窗口变了。**

## 2 为什么这是个真陷阱

Alt-Tab 的正确接法是：

```rust
if let Some(i) = alttab.close() { comp.raise(live[i]); }
```

**而 `raise` 之后，`live` 那个数组里的每一个 id 都已经指向别的窗口了。**

| 场景 | 会发生什么 |
|---|---|
| 连续两次 `raise`（如 Alt-Tab 切两次）| **第二次提的是错窗口** |
| 缓存了 id 再用 | **用到错窗口** |
| 对比两次 `live_windows` | **序号没变，但指向的窗口变了** |

## 3 新测试钉住它

**这一条不是验功能，是验现状** —— 它把一个容易被忽略的行为固定下来，
以便 Alt-Tab 的接线代码知道**要重新取列表**。

```rust
fn raise_moves_window_ids() {
    // 提上 a 之前：id 0 -> x=0
    assert_eq!(c.window_rect(0).unwrap().origin.x.0, 0);
    assert!(c.raise(a));
    // **现在 id 0 是原来的 b（x=10），id 2 是原来的 a（x=0）**
    assert_eq!(c.window_rect(0).unwrap().origin.x.0, 10);
    assert_eq!(c.window_rect(2).unwrap().origin.x.0, 0);
}
```

```
test result: ok. 45 passed; 0 failed
（原 44）
```

## 4 **变异证红**【实测】

变异：让 `raise` 直接 `return true`（不挪数组）。

```
test tests::raise_moves_window_ids ... FAILED
test tests::c2b_raise_changes_order ... FAILED

assertion `left == right` failed: raise 后 id 0 已不是原来那个窗口
  left: 0
 right: 10
```

**两条判据同时变红** —— 新的一条与旧的 `c2b` 都咬住了重叠区。
还原后 45 个全部通过。

## 5 读数

```
check: 42/42
aui-compositor: 45 passed（原 44）
全库宿主测试: 998（原 997）
```

## 6 **诚实边界**

| 项 | 状态 |
|---|---|
| **`raise` 会改 id 已被测试钉住** | ✅ **已实测** |
| **变异会红** | ✅ **已实测（两条同时红）** |
| **`check`** | ✅ 42/42 |
| **这个陷阱被修了吗** | ❌ **没有** —— 本片只把现状写死 |
| **Alt-Tab 接线代码已避开它吗** | ❌ **代码还没写** |
| **窗口句柄稳定性** | ❌ **`id` 不稳定** —— 它是数组下标 |

**本片没有修这个陷阱，只把它写成了可验的事实。**

## 7 为什么不当场修

**要修就得把 `id` 从「数组下标」改成「稳定句柄」** ——
那是一次**结构改动**：要加一张 `handle -> slot` 映射表，
而 `Compositor` 是固定数组、`no_std`、无堆。

**而且这个改动会触及所有已有调用方。** 它应该单独一片。

**所以本片只做一件事：把它变成可验的。**

## 8 对 Alt-Tab 接线的直接影响

接线代码必须这样写：

```rust
// ❌ 错：缓存的 id 在 raise 后失效
if let Some(i) = alttab.close() { comp.raise(live[i]); }

// ✅ 对：先拿到目标窗口的真实特征（如矩形），再匹配
let rect = comp.window_rect(live[i]);
if let Some(i) = alttab.close() { /* 用 rect 重新定位目标 */ }
```

**或者每次 `raise` 后重新取 `live_windows`** 。两种都行，但**不能用旧 id**。

## 9 未决

1. **`id` 不稳定（它是数组下标）** —— 本片未修。
2. **Alt-Tab 接线代码还没写**。
3. **画缩略图列表未做**。
4. **与键盘 Alt/Tab 事件接线未接**。
5. **Dock 悬停预览未接**。
6. **`auicalc` 走的是 `Router::on_button`，不是 `route_pointer`**。
7. G11 第二条的 1/10 阈值仍未真验。
8. 两套换行实现仍未合并（ADR-522）。
9. 字形表仍只有 848 项（ADR-519）。
10. 真机 0/51。
