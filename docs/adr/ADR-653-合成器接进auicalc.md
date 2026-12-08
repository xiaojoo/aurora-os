# ADR-653: 合成器接进 `auicalc` —— 依赖通了，但一调用 `served` 就从 2014 掉到 10

状态：**已采纳（否定结果，代码已回退）**（2026-12-09；`check 50/50`）
关联：**ADR-631/632（同一个坑，第三次）**、ADR-651（`render()` 不能改）。

> 写作纪律：每条结论标【实测】。

## 1 本片想做的事

**§3.2 写着「`aui-compositor` 53 个测试，**未接真实内核**」。**

**实测：`auicalc` 依赖 6 个 `aui-*`，**但没有 `aui-compositor`**。**

**而 `aui-compositor` 是 `no_std`，只依赖 `aui-core` + `aui-render` —— 两个本包都已有。**

**所以这是一个真实、低风险的缺口。**

## 2 第一步：加依赖 —— 成功

```toml
# user/auicalc/Cargo.toml
aui-compositor = { path = "../../crates/aui-compositor" }
```

**构建通过，但 ELF 里没有 `Compositor` 符号 —— 因为没人调用，链接器把它优化掉了。**

## 3 第二步：加一次真实调用 —— 失败

```rust
// user/auicalc/src/main.rs（已回退）
let mut comp = aui_compositor::Compositor::new(0xFF20_2020);
if let Some(win) = comp.add_window(area) {
    let surf = aui_compositor::Surface {
        pixels: unsafe { core::slice::from_raw_parts(base, 240 * 320) },
        stride: 240,
        opaque: true,
    };
    if comp.commit(win, surf) {
        composed = comp.damage().len() as u32;
    }
}
```

### 3.1 **ELF 真的变了**【实测】

```
加依赖后（未调用）：1 688 344 字节
加调用后：        1 725 752 字节  (+37 408)
回退后：            1 688 344 字节  (完全恢复)
```

**而符号也在：**

```
Compositor -> FOUND
add_window -> FOUND
compose -> FOUND
damage -> FOUND
aui_compositor -> FOUND
```

**所以它真的装进去了。**

### 3.2 **但它跑不完**【实测】

```
[info] auicalc: 装载成功 entry=0x100000980 data_va=0x1000c0000
[test] t_auicalc_container -> ok
[info] auicalc: served0=3 served=10        ← **提前退出**
[FAIL] t_auicalc_executes -> failed
```

**而回退后：**

```
[info] auicalc: served0=3 served=2014      ← **跑完全程**
[test] t_auicalc_executes -> ok
```

## 4 **这是第三次撞同一个坑**【实测】

| 片 | 加了什么 | `served` |
|---|---|---|
| ADR-631 | 把三棵树挪到守卫外 | **7**（卡住）|
| ADR-632 | 换一个位置 | **10**（提前退出）|
| **ADR-653** | **加一次 `commit`** | **10**（提前退出）|

**正常值是 2014。**

**三次都是「在 `_start` 里多做一件事」。**

## 5 为什么会这样（未定位）

**ADR-631/632 已经排除了三个假设（内存屏障、CR3、TLB）。**

**本片又排除一个：**

| 假设 | 否定依据 |
|---|---|
| **合成器代码本身有 bug** | 它在宿主上 53 个测试全绿 |
| **它没装进 ELF** | 符号全 FOUND，大小 +37 408 |

**所以问题在「多做一件事」这件事本身 —— 而那就是 ADR-632 的结论。**

## 6 本片的净交付

| 项 | 状态 |
|---|---|
| `aui-compositor` 已加进 `auicalc` 依赖 | ✅ **保留** |
| 一次真实 `commit` 调用 | ❌ **已回退** |
| 代码净变化 | **1 行（Cargo.toml）** |

**保留依赖是有意的：它证明「它能编进去」，而下一个人不用重试这一步。**

## 7 读数

```
check: 50/50
auicalc.elf: 1 688 344 字节（回退后）
t_auicalc_container -> ok
t_auicalc_executes -> ok（served=2014）
仍存在的 FAIL: t_heapprobe_heap / t_elf_load_run（既有）
```

## 8 **诚实边界**

| 项 | 状态 |
|---|---|
| **合成器能编进用户程序** | ✅ **已实测（+37 408 字节，符号 FOUND）** |
| **它能在内核里跑完** | ❌ **不能（served 10）** |
| **回退后恢复** | ✅ **已实测（served 2014）** |
| **`check`** | ✅ 50/50 |
| **为什么会提前退出** | ❌ **仍未定位** |

## 9 **一个必须说清楚的事**

**本片没有修好 §3.2。**

| 层次 | 状态 |
|---|---|
| 库层（合成器本身）| ✅ **53 个测试全绿** |
| **能编进用户程序** | ✅ **已实测** |
| **能在内核里跑** | ❌ **不能** |

**所以 §3.2 的状态不变，但它的描述可以更精确了。**

## 10 一个方法论

**「它编不进去」与「它编进去了但跑不完」是两个完全不同的问题。**

| 问题 | 修法 |
|---|---|
| 编不进去 | 改依赖、改布局 |
| **编进去了但跑不完** | ✅ **改“为什么多做一件事就掉”** |

**而本片把问题从第一类推到了第二类 —— 那本身是进展。**

## 11 **下一片该怎么做**

| # | 做法 | 为什么 |
|---|---|---|
| 1 | **查 `served` 到底是什么计数** | 它是唯一的诊断键 |
| 2 | **查 `_start` 在 `served` 到 10 时走到哪一行** | 三次都停在同一个地方 |
| 3 | 那之后才能真接 §3.2 | 否则每次都是碰运气 |

## 12 未决

1. **`served=10` 的根因仍未定位**。
2. **§3.2 仍未接真实内核**。
3. **G8 的「三棵树未跑」**（ADR-651 已说明是设计使然）。
4. **G10 需换环境**。
5. **`ExecStats.pixels` 仍无读取者**（ADR-648）。
6. **`t_heapprobe_heap` / `t_elf_load_run` FAIL**（既有）。
7. **`link.ld` 不在 cargo 依赖图里**。
8. **`wrap` 与 `for_each_line` 仍两套**（ADR-522/604）。
9. **字库只有 10 个键**。
10. 真机 0/51。
