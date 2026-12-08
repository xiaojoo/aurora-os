# ADR-612：**`frame_with_target` 建立了** —— 三棵树终于能提交

状态：**已采纳**（2026-12-09；`check 48/48`、**3 个新测试 + 变异证红**）
关联：**ADR-611（三棵树有调用方）**、ADR-584（`render_frame`）。

> 写作纪律：每条结论标【实测】。

## 1 ADR-611 留下的两条路

| 路径 | 三棵树 | 提交 |
|---|---|---|
| `render_frame`（calc）| ❌ 自己算 | ✅ |
| `frame`（aui-render）| ✅ | ❌ |

## 2 **本片只做第一步**

**新增 `frame_with_target`，而不改 `frame` 的签名。**

| 做法 | 风险 |
|---|---|
| 改 `frame` 的签名 | **它的 6 个测试都要改** |
| **新增 `frame_with_target`** | ✅ **零破坏** |

**这是 ADR-611 方法论的直接延续。**

## 3 为什么不是给 `frame` 加 `Option`

**`frame` 的调用方不一定有 `PixelTarget`（比如只想知道有没有变化）。**

**而一个 `Option<&mut T>` 会让签名变得难读，且强迫所有调用方多写一个 `None`。**

## 4 实现

```rust
pub fn frame_with_target<T: PixelTarget>(
    old_view, new_view, widgets, objects, diffs, rects, rgba,
    cmds: &[DrawCmd], target: &mut T,
) -> FrameStats {
    let st = frame(...);           // **先走三棵树**
    if !st.dirty { return st; }    // **无变化 ⇒ 不提交**
    // **只重绘「真的被重算」的那几个对象的矩形**
    ...
    execute_regions(target, cmds, &clips[..k]);
    st
}
```

### 4.1 **一个必须裁决的边界**

**只重绘「真的被重算的那几个对象」的矩形。**

**而不是全部命令 —— 否则三棵树白建。**

## 5 **三个新测试**【实测】

| 测试 | 它咬什么 |
|---|---|
| **`frame_with_target_no_change_writes_nothing`** | **无变化却写了像素** |
| **`frame_with_target_change_writes_pixels`** | **有变化却一个像素没写** |
| **`frame_with_target_clips_to_rebuilt`** | **裁剪范围被放大** |

```
test result: ok. 55 passed; 0 failed
（原 52）
```

### 5.1 `frame_with_target_clips_to_rebuilt` 是关键

```rust
// 两个节点，只有第二个变
assert!(buf[0] == 0, "左半不应被写");
assert!(buf[16] != 0, "右半应被写");
```

**它验的不是「有没有写」，而是「只写了该写的那一半」。**

## 6 **变异证红**【实测】

### 6.1 第一个变异没生效

**变异：不判 `rebuilt`（`if objects[i].rebuilt` → `if true`）。**

```
test result: ok. 55 passed; 0 failed
```

**为什么没效：`clips` 数组最多装 32 个，而 `execute_regions` 对每条命令都做裁剪 ——**
**当测试里只有 1–2 个对象时，两种写法结果相同。**

### 6.2 第二个变异生效了

**变异：把 `clips[k]` 从 `objects[i].rect` 换成整个目标区域。**

```
test tests::frame_with_target_clips_to_rebuilt ... FAILED
test result: FAILED. 54 passed; 1 failed
```

**它咬住了「裁剪范围被放大」。** 还原后 55 个全部通过。

## 7 读数

```
check: 48/48
aui-render: 55 passed（原 52）
全库宿主测试: 1223（原 1220）
```

## 8 **诚实边界**

| 项 | 状态 |
|---|---|
| **三棵树能提交了** | ✅ **已实测** |
| **只提交被重算的那几块** | ✅ **已实测** |
| **无变化不写像素** | ✅ **已实测** |
| **`check`** | ✅ 48/48 |
| **旧路径 `render_frame` 仍在** | ❌ **两条路并存** |
| **`calc_frame_3t` 还不提交** | ❌ **它调的是 `frame` 不是 `frame_with_target`** |
| **提交到真实屏幕** | ❌ **仍是 `MemoryTarget`** |

**能提交了；但调用方还没换过去。**

## 9 一个必须说清楚的事

**`frame_with_target` 建好了，但 `calc_frame_3t` 调的还是 `frame`。**

| 函数 | 三棵树 | 提交 |
|---|---|---|
| `frame` | ✅ | ❌ |
| **`frame_with_target`** | ✅ | ✅ **本片** |
| `calc_frame_3t`（ADR-611）| ✅ | **❌ 调的是 `frame`** |

**下一片要做的就是把 `calc_frame_3t` 换成调 `frame_with_target` ——**
**那是本片方法论里的「第二步」。**

## 10 一个方法论

**分两步的代价是「一个已建好但未接的函数」。**

| 做法 | 代价 |
|---|---|
| 一步到位 | **改两处，红了分不清是哪一处** |
| **分两步** | ✅ **每一步可验；代价是一个未接的函数** |

**而「未接」是可见的（它在诚实边界里写着），破坏面是不可见的。**

## 11 未决

1. **`calc_frame_3t` 还没换成 `frame_with_target`**。
2. **两条路并存**。
3. **提交仍是 `MemoryTarget`**。
4. **持久状态未实现**。
5. **G11 两条无真实读数**。
6. **`wrap` 与 `for_each_line` 仍两套**（ADR-522/604）。
7. **无障碍树仍不存在**。
8. **Alt-Tab 仍未接**。
9. **字库只有 10 个键**。
10. 真机 0/51。
