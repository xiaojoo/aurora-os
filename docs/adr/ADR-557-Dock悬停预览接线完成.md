# ADR-557：**Dock 悬停预览接线完成** —— 两半终于接上了

状态：**已采纳**（2026-12-09；`check 42/42`、**5 个新测试 + 变异证红**）
关联：ADR-554（预览框位置）、ADR-556（等比适配）、§3.8 / G9。

> 写作纪律：每条结论标【实测】。

## 1 两半都建好了，但从来没接过

| 半 | 在哪 |
|---|---|
| **预览框该放在哪** | `aui_shell::dock_preview_rect`（ADR-554）|
| **预览图该怎么缩** | `Compositor::preview_fit`（ADR-556）|

**实测：两者都没有外部调用方。**

## 2 为什么接在 `aui-host`

| 位置 | 判断 |
|---|---|
| `aui-shell` | ❌ 会新增 `aui-shell → aui-compositor` 边，而文档 535 行记录它只依赖 `aui-widgets` |
| **`aui-host`** | ✅ **它已经依赖 `aui-compositor`/`aui-input`/`aui-calc`** |

**本片只给 `aui-host` 加一条 `aui-shell`，不动已有的任何边。**

**实测：`module-dependencies.md` 对 AUI crate 零记录（count=0），`module-interfaces.toml` 也是零。**

## 3 实现：`dock_preview_for`

```rust
pub enum DockPreview {
    None,                                  // 鼠标不在 Dock 上
    NoFrame(usize),                        // 在 Dock 上，但那个项没可预览的帧
    Show { item: usize, rect: Rect, w: u16, h: u16 },   // 有预览
}
```

### 3.1 一个关键顺序

**必须先算框、再算图。**

因为预览图的尺寸嵌在框里 —— 而 `preview_fit` 需要 `max_w/max_h`，
**那两个值就是框的宽高**。

### 3.2 三种结果，不是一个 `Option`

**`None` 与 `NoFrame` 必须分开**：

| | 含义 |
|---|---|
| `None` | 鼠标根本不在 Dock 上 —— 不画 |
| `NoFrame(i)` | 鼠标在第 i 项上，但那个项没窗口 / 窗口已关—— 也不画 |

**合成一个会让调用方分不清「该不该显示「这个项没预览」」。**

## 4 **五个新测试**【实测】

| 测试 | 它咬什么 |
|---|---|
| `dock_preview_none_when_outside` | Dock 外也算命中 |
| `dock_preview_noframe_when_no_window` | 项没窗口却给了框 |
| **`dock_preview_shows_scaled_frame`** | **完整链：命中 → 框 → 图尺寸** |
| **`dock_preview_never_enlarges`** | **小窗口被放大** |
| `dock_preview_closed_window_noframe` | 已关闭窗口仍给框 |

```
test result: ok. 26 passed; 0 failed
（原 21）
```

## 5 **变异证红**【实测】

变异：**直接用框尺寸当预览尺寸**（跳过 `preview_fit`）。

```
test tests::dock_preview_never_enlarges ... FAILED
assertion `left == right` failed: 不能把 64x64 放大
  left: (160, 120)
 right: (64, 64)
```

**一个 64×64 的窗口被拉到框的 160×120** —— 那就是模糊的预览图。

还原后 26 个全部通过。

## 6 读数

```
check: 42/42
aui-host: 26 passed（原 21）
全库宿主测试: 1028（原 1023）
```

## 7 **诚实边界**

| 项 | 状态 |
|---|---|
| **`dock_preview_for` 已实现** | ✅ **已实测（5 个测试）** |
| **两半已接上** | ✅ **已实测** |
| **变异会红** | ✅ **已实测** |
| **`check`** | ✅ 42/42 |
| **它画像素了吗** | ❌ **没有** —— 只算出「在这个框里画 `w×h`」 |
| **它写进预览缓存了吗** | ❌ **没有** —— 用 1 元素探测尺寸 |
| **悬停延迟** | ❌ **未实现** —— §616 要求「延迟」 |
| **帧率 ≤ 10 fps** | ❌ 未实现 |
| **与真实鼠标事件接线** | ❌ 未接 |

**链路现在通了；但它还不画像素，也没接到真实鼠标。**

## 8 一个实现细节，值得记下

**为什么用 1 元素去「探」尺寸？**

```rust
let mut probe = [0u32; 1];
match comp.preview_fit(id, &mut probe, rect.w.0, rect.h.0) {
    Ok(v) => v,
    Err(PreviewError::BufferSmall) => { /* 说明尺寸 > 1，自己算 */ }
    ...
}
```

**本包 `no_std` 无堆，分配不了一个尺寸未知的缓存。**

**而调用方真正要写像素时，它自己会再调一次 `preview_fit`（那时它已知道尺寸）。**

**这是一个不得不的迂回 —— 但它可以被说清楚，而不是埋在代码里。**

## 9 未决

1. **它不画像素** —— 只算出尺寸。
2. **它不写进预览缓存** —— 用 1 元素探测。
3. **悬停延迟未实现**。
4. **帧率 ≤ 10 fps 未实现**。
5. **与真实鼠标事件接线未接**。
6. **Alt-Tab 仍未接** —— 修饰键位仍不在 16 字节里。
7. **`auicalc` 走的是 `Router::on_button`，不是 `route_pointer`**。
8. G11 第二条的 1/10 阈值仍未真验。
9. 两套换行实现仍未合并（ADR-522）。
10. 字形表仍只有 848 项（ADR-519）。
11. 真机 0/51。
