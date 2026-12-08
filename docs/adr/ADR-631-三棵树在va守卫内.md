# ADR-631：**三棵树在 `va > 0` 守卫内** —— 无 `framebuffer` 档下一次都不跑

状态：**已采纳（尝试记录；代码已回退）**（2026-12-09）
关联：**ADR-630（三棵树进用户程序）**、ADR-629 §10 第 2/3 条。

> 写作纪律：每条结论标【实测】。

## 1 本片想做的事

**ADR-630 把三棵树放进了 `auicalc`，但它在 `if handled > 0` 里 ——**
**而无 `ps2-kbd` 档下 `handled` 恒为 0。**

**本片要把它改成无条件执行，并读出证据。**

## 2 **第一个发现：它还在另一个守卫里**【实测】

**把三棵树放到初始绘制之后（第 355 行）并读证据槽：**

```
[info] auicalc: 三棵树 compared=-1 objects_rebuilt=4294967278 dirty=-18
```

**`-1` / `-18` 都是 `E_NOSYS` —— 槽还是初始值，说明那段代码没执行。**

### 2.1 用花括号深度定位

```
330 | d= 0 | if (va as i64) > 0 {
355 | d= 1 | // ADR-631：三棵树在这里无条件跑一次。
364 | d= 2 | let same = aui_calc::draw(area, &calc, ...);
376 | d= 2 | SLOTS.acquire.store(v, ...);
```

**三棵树在 `if (va as i64) > 0` 块内（depth=1）。**
**而无 `framebuffer` 档下 `va` 是负数 ⇒ 整块不执行。**

**这就是第二层守卫 —— ADR-630 只发现了 `handled` 那一层。**

## 3 **第二个尝试：挪到守卫外**【实测】

**挪到第 330 行之前（depth=0），并给它一个 16×16 的栈缓冲当 `PixelTarget`：**

```rust
let mut scratch_px = [0u32; 16 * 16];          // 1 KiB，不撞穿 16 KiB 用户栈
let mut scratch = aui_render::MemoryTarget::new(&mut scratch_px, 16, 16, 16);
let same = aui_calc::draw(area3, &calc3, ...);
let f = aui_calc::calc_frame_3t(&same, &same, ..., &mut scratch);
```

**结果：**

```
[info] auicalc: served0=3 served=7                    ← **正常是 2014**
[info] auicalc: 三棵树 compared=0 objects_rebuilt=0 dirty=-18
[fatal] auicalc: 未跑到尾 done=0x0
```

### 3.1 **两个读数都不对**

| 读数 | 应该 | 实际 |
|---|---|---|
| `compared` | 非 0（`draw` 产生了矩形）| **0** |
| `served` | 2014 | **7** |

**而 `compared=0` 有一个确切解释：**

```rust
// aui-calc/src/lib.rs:614-616
if !st.dirty {
    return None;          // **两帧相同 ⇒ 返 None**
}
```

**我传的是 `&same, &same` —— 两帧完全相同 ⇒ `dirty=false` ⇒ 返 `None`。**

**而我写的 `match f { None => u64::MAX }` 应该存 `u64::MAX`，**
**但内核读到 `0` —— 说明 `acquire` 槽被别的东西覆盖了。**

**而 `served=7` 说明程序在这之后卡住了。**

## 4 按纪律回退【实测】

```
$ git checkout -- user/auicalc/src/main.rs kernel/src/ktests/diag/auicalc.rs
$ python -c "import aurora; aurora.do_build_auicalc()"
$ python tools/aurora.py run
[info] auicalc: served0=3 served=2014        ← 恢复
[test] t_auicalc_executes -> ok              ← 恢复
```

## 5 读数

```
check: 49/49
t_auicalc_executes: ok（ADR-630 状态）
本片净交付: 0 行代码
```

## 6 **诚实边界**

| 项 | 状态 |
|---|---|
| **三棵树在 `va > 0` 守卫内** | ✅ **已实测（花括号深度）** |
| **挪到守卫外后 `compared=0`** | ✅ **已实测** |
| **`&same, &same` ⇒ 返 `None`** | ✅ **已实测（代码阅读）** |
| **代码已回退** | ✅ **已实测** |
| **三棵树真的跑过一次吗** | ❌ **仍未证实** |

## 7 **一个必须说清楚的事**

**三棵树有两层守卫，而 ADR-630 只发现了第一层。**

| 层 | 守卫 | 无 `framebuffer` 档 |
|---|---|---|
| 1 | `if handled > 0` | **恒为假** |
| **2** | **`if (va as i64) > 0`** | **恒为假** |

**所以 ADR-630 那个「5/6 通过」，并不证明三棵树跑了 ——**
**它只证明「程序还能跑完」。**

## 8 一个方法论

**「把代码放进去」与「证明它跑了」之间，需要一个读数。**

| 做法 | 得到什么 |
|---|---|
| 只放代码 + 跑测试 | 「程序没崩」|
| **写证据槽 + 读它** | ✅ **「它比较了 N 个节点」** |

**而本片写了证据槽并读了 —— 那才发现 `compared=-1`（槽没被写）。**

## 9 **下一片该怎么做**

| # | 做法 | 为什么 |
|---|---|---|
| 1 | **用两个不同的 `Rendered`**（如 `calc` 与 `calc` 按一个键）| `&same, &same` 必返 `None`，测不到任何东西 |
| 2 | **把证据槽换成没别人写的槽** | `acquire` 被别的路径覆盖了 |
| 3 | **确认程序在三棵树之后不卡住** | `served=7` 说明它卡了 |

**第 1 条是并发前提 —— 不换成两个不同的帧，三棵树永远返 `None`。**

## 10 未决

1. **三棵树是否真的跑过一次仍未证实**。
2. **两层守卫都需要绕开**。
3. **稳定性**（ADR-628 的旧毛病）。
4. **其他 26 处 `load()` 未审**。
5. **`t_elf_load_run` / `t_heapprobe_heap` FAIL**（既有）。
6. **`link.ld` 不在 cargo 依赖图里**。
7. **G11 两条无真实读数**。
8. **`wrap` 与 `for_each_line` 仍两套**（ADR-522/604）。
9. **Alt-Tab 仍未接**。
10. 真机 0/51。
