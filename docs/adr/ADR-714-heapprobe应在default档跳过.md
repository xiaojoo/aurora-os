# ADR-714: **`t_heapprobe_heap` 应该在 `default` 档跳过** —— 它要 64 号

状态：**已采纳**（2026-12-09；`check 54/54`、**`default` 档只剩一个既有 FAIL**）
关联：**ADR-713（修好它在 framebuffer 档）**、ADR-393（同族门控）。

> 写作纪律：每条结论标【实测】。

## 1 根因：`SYS_MMAP` 受 `handles` 特性门控【实测】

```rust
// kernel/src/sched/user.rs:6209-6210
#[cfg(feature = "handles")]
SYS_MMAP => sys_mmap(frame),
```

**而 `default` 档的特性列表是空的：**

```toml
# kernel/Cargo.toml:57
default = []
# :410
handles = []      ← **不在默认里**
```

**所以 `default` 档里 64 号回落到 `nosys()` ⇒ `mmap` 返回 -1 ⇒ `heap=0x0`。**

## 2 **同族用例都有门控，只有它没有**【实测】

| ELF（`ktests/common.rs`）| 门控 |
|---|---|
| `PROBE_ELF` | ✅ `#[cfg(feature = "handles")]` |
| `SSEPROBE_ELF` / `_B` | ✅ |
| `MLPROBE_ELF` / `_B` | ✅ |
| `SHELL_ELF` | ✅ |
| **`HEAPPROBE_ELF`（第 36 行）** | ❌ **无门控** |

**而那一行的注释只写了「ADR-529：用户态堆的端到端探针」——**
**它没写「只在 handles 档嵌入」，而它的同族都写了。**

## 3 修法（三处）

```rust
// common.rs
/// **ADR-529**：用户态堆的端到端探针。
/// 只在 `handles` 档嵌入——它要 64 号（`SYS_MMAP`），默认档那个号是 `nosys()`。
#[cfg(feature = "handles")]
pub(crate) static HEAPPROBE_ELF: &[u8] = include_bytes!("../../fixtures/heapprobe.elf");

// display/mod.rs
#[cfg(feature = "handles")]
fn t_heapprobe_heap() -> bool { … }

#[cfg(feature = "handles")]
ktest!(KT_HEAPPROBE_HEAP, t_heapprobe_heap);
```

## 4 **实测：两个档都对了**【实测】

### 4.1 `framebuffer`（有 `handles`）：照常跑，零 FAIL

```
heapprobe: magic=0x48454150 heap=0x100106000 used=64 done=1 max_pages=64
[test] t_heapprobe_heap -> ok
auicalc: V1..V4=true W1..W17=true
fails: 0
```

### 4.2 `default`（无 `handles`）：正确跳过

```
heapprobe present: 0          ← **用例不在表里，不会报红**
fails: [t_elf_load_run]        ← 只剩一个既有 FAIL
t_auicalc_container -> ok
t_auicalc_executes  -> ok
```

**修之前 `default` 档有两个 FAIL；现在只剩一个既有的。**

## 5 读数

```
check: 54/54
framebuffer: 零 FAIL（t_heapprobe_heap -> ok）
default:     只剩 t_elf_load_run（既有）
内核体积: 24 938 384 → 24 033 224 字节（小了 905 160）
```

**体积变小是因为 `default` 档不再嵌入 `heapprobe.elf`。**

## 6 **诚实边界**

| 项 | 状态 |
|---|---|
| **`framebuffer` 档零 FAIL** | ✅ **已实测** |
| **`default` 档正确跳过** | ✅ **已实测** |
| **`check`** | ✅ 54/54 |
| **`t_elf_load_run`** | ❌ **既有 FAIL（VA 已被登记）** |
| **`default` 档的 mmap 本身** | ❌ **仍不可用**（设计如此）|

## 7 **一个必须说清楚的事**

**ADR-713 让 `default` 档的 heapprobe 「前进了」（`served` 0→16、`magic` 对了）——**
**而那个前进反而证明了它不应该在那个档跑。**

| 片 | 对 `default` 档的认知 |
|---|---|
| ADR-713 | 「它从一步没跑到只差 mmap」|
| **ADR-714（本片）** | 「**它根本不应该在这个档跑**」|

**一个用例在缺少必要特性的档里「部分通过」，比它「直接报红」更危险。**

## 8 一个方法论

**「它部分通过了」不是进步 —— 可能是它在一个不该跑的地方跑了。**

| 现象 | 错误理解 | 正确理解 |
|---|---|---|
| `served` 从 0 到 16 | **离修好更近了** | **它本不应在此档跑** |

## 9 **下一步**

| # | 做法 | 为什么 |
|---|---|---|
| 1 | **查 `t_elf_load_run`** | `default` 档剩下的唯一红行 |
| 2 | **扫其他 ELF 是否也有未门控的** | 本片只修了一个 |
| 3 | 解决 NVMe 造盘 | 判定表跑不完 |

## 10 未决

1. **`t_elf_load_run` 既有 FAIL**。
2. **其他 ELF 的门控未扫完**。
3. **帧时钟未实现**（设计取舍）。
4. **§4.9 / §9.1 / §9.2 本机不可完成**（ADR-647）。
5. **真机 0/51**。
6. **完整 `test` 未跑完**（NVMe 造盘）。
7. **W1–W14 抖动未定位**。
8. **真屏未人眼验证**。
9. **字库仅 10 键、无障碍树不存在**。
10. **`wrap`/`for_each_line` 仍两份实现**（ADR-522/604）。
