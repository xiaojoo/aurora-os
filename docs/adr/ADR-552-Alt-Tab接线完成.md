# ADR-552：**Alt-Tab 接线完成** —— 四块库层终于一起跑了

状态：**已采纳**（2026-12-09；`check 42/42`、**4 个新测试 + 变异证红**）
关联：ADR-544/545/547（预览）、ADR-549（切换器）、ADR-550/551（句柄）。

> 写作纪律：每条结论标【实测】。

## 1 四块库层都建好了，但从来没一起跑过

| 片 | 交付 |
|---|---|
| ADR-544 | `preview` / `close_window` / `is_alive` |
| ADR-545 | `preview_scaled` |
| ADR-547 | 被遮挡窗口预览正确 |
| ADR-549 | `AltTab` 状态机 + `live_windows` |
| ADR-551 | 稳定句柄 `handle` / `find` |

**它们一直是五件独立的东西。**

## 2 接线：`finish_alttab`

```text
live_windows → AltTab::open → advance → close → handle → raise → find
```

```rust
pub fn finish_alttab(
    comp: &mut Compositor,
    alttab: &mut AltTab,
    live: &[usize],
    handle_buf: &mut [u64],
) -> AltTabOutcome
```

### 2.1 三个关键顺序

| 步 | 为什么必须在这个位置 |
|---|---|
| **先快照句柄** | `raise` 会改下标，快照必须在它之前 |
| 再 `close()` | 它会退出激活态 |
| **最后用句柄重查再 `raise`** | 用 `live[sel]` 就是用陈旧 id |

### 2.2 三种结果，不是一个 `Option`

```rust
pub enum AltTabOutcome {
    Inactive,        // 未激活 —— 这不是一次切换
    Gone,            // 是切换，但目标已不存在
    Raised(u64),     // 成功，返新句柄
}
```

**`Inactive` 与 `Gone` 必须分开**：前者是「没发生切换」，
后者是「发生了但目标没了」。合成一个会让调用方分不清。

## 3 **四个新测试**【实测】

| 测试 | 它咬什么 |
|---|---|
| `alttab_raises_selected_window` | 选中谁却提了别人 |
| **`alttab_twice_does_not_raise_wrong_window`** | **连续两次切换提错窗口** |
| `alttab_inactive_is_noop` | 单独按 Tab 被当成切换 |
| **`alttab_target_gone_reports_gone`** | **目标关掉后去提别人** |

```
test result: ok. 21 passed; 0 failed
（原 17）
```

## 4 **变异证红**【实测】

变异：把 `comp.find(h)` 换成 `Some(live[sel])`（用缓存的 id）。

```
test tests::alttab_target_gone_reports_gone ... FAILED
assertion `left == right` failed: 目标已关闭必须报 Gone
  left: Raised(2)
 right: Gone
```

**`Raised(2)`** —— 它把一个已关闭窗口的位置当成了目标，去提了别人。

还原后 21 个全部通过。

## 5 读数

```
check: 42/42
aui-host: 21 passed（原 17）
全库宿主测试: 1005（原 1001）
```

## 6 **诚实边界**

| 项 | 状态 |
|---|---|
| **`finish_alttab` 已实现** | ✅ **已实测（4 个测试）** |
| **五块库层已串起来** | ✅ **已实测** |
| **连续两次切换不提错** | ✅ 句柄快照 |
| **变异会红** | ✅ **已实测** |
| **`check`** | ✅ 42/42 |
| **画缩略图列表** | ❌ **未做** |
| **与键盘 Alt/Tab 事件接线** | ❌ **未接** |
| **真实窗口** | ❌ 未验 |
| **Dock 悬停预览** | ❌ 未接 |

**Alt-Tab 的逻辑链现在完整了；但它还没接到真实键盘事件。**

## 7 为什么需要 `handle_buf`

```rust
let n = live.len().min(handle_buf.len());
while i < n {
    handle_buf[i] = comp.handle(live[i]).unwrap_or(0);
    i += 1;
}
```

**因为本包是 `no_std`、无堆** —— 不能在函数里分配一个 `Vec<u64>`。
调用方提供缓存，这与 `live_windows` / `preview_scaled` 是同一个约束。

## 8 一个需要说清楚的事

**本片不画任何东西。**

| 要素 | 状态 |
|---|---|
| 切换逻辑 | ✅ 本片 |
| 句柄定位 | ✅ 本片 |
| 提层 | ✅ 本片 |
| 缩略图列表绘制 | ❌ `aui-widgets` 的事 |
| 键盘 Alt/Tab 事件 | ❌ 未接 |

## 9 未决

1. **画缩略图列表未做**。
2. **与键盘 Alt/Tab 事件接线未接**。
3. **真实窗口未验**。
4. **Dock 悬停预览未接**。
5. **`SYS_SURFACE_CREATE` 未实现** —— 新增 syscall 需要先问。
6. **句柄跨进程传递未做**。
7. **`auicalc` 走的是 `Router::on_button`，不是 `route_pointer`**。
8. G11 第二条的 1/10 阈值仍未真验。
9. 两套换行实现仍未合并（ADR-522）。
10. 字形表仍只有 848 项（ADR-519）。
11. 真机 0/51。
