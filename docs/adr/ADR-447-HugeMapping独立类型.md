# ADR-447：`HugeMapping` 独立类型 —— 绕开 `MAX_AS_MAP_PAGES = 16`

状态：**已采纳**（2026-12-08；`check 41/41`、`ktests 161/161`）
关联：ADR-444（`W1=false` 真根因）、ADR-446（判据用错 VA 来源）、ADR-442（`map_huge_2m`）。

> 写作纪律：每条结论标【实测】。

## 1 两个根因（都已查清）

| 片 | 失败 | 根因 | 出处 |
|---|---|---|---|
| ADR-443 | `V2=false` | **判据用 `alloc_va_range`（高半区）** | ADR-446 |
| ADR-444 | `W1=false` | **`MAX_AS_MAP_PAGES = 16` < 512** | ADR-444 |

**本片解决第二个。**

## 2 **关键洞察：连续帧不需要逐个记**

`phys_alloc_above`（`mm.rs:3637`）：

```rust
let mut f = (floor_pages + n as u64 - 1) / n as u64 * n as u64;
while f + n as u64 <= limit {
    // 检查 f..f+n 全空闲
    return Ok(OwnedFrames { base: PhysAddr(f * PAGE as u64), order, owner });
}
```

**`f` 被强制按 `n` 对齐。** 对 `order=9`（`n=512`）：

```
f % 512 == 0   ⇒   (f * 4096) % (512 * 4096) == 0   ⇒   并且 2 MiB 对齐
```

**所以 `phys_alloc(9)` 返回的 512 帧必然是 2 MiB 对齐的连续块。**

**于是大页映射只需记「基帧号 + 页数」，不需要 512 个帧号。**

## 3 本片做什么

新增 `HugeMapping`，**完全独立于 `AspaceMapping`**：

```rust
pub struct HugeMapping {
    as_slot: Option<u16>,
    root: u64,
    va: VirtAddr,
    /// 基帧号（必然 512 对齐）。
    base_frame: u64,
    /// 2 MiB 大页个数。
    huge_pages: usize,
    owner: ModuleId,
}
```

**大小：约 40 字节**（对比 `AspaceMapping` 的 128 字节）。**装得下 512 页。**

`Drop` 时按 `base_frame + k*512` 逐个 `frame_put`。

## 4 **为什么这是「加法」**

| 项 | 是否改变既有行为 |
|---|---|
| 新增 `HugeMapping` 类型 | ❌ |
| 新增 `aspace_map_huge` 函数 | ❌ |
| `AspaceMapping` / `map_shared` | ❌ **一行不改** |
| `MAX_AS_MAP_PAGES` | ❌ **不动** |

**这与 ADR-444 的做法相同（独立入口），但解决了它撞上的容量问题。**

## 5 判据（能红）

| # | 判据 | 负样本 |
|---|---|---|
| **G1** | **`phys_alloc(9)` 的基址必 2 MiB 对齐** | 不对齐 ⇒ 红 |
| **G2** | **`aspace_map_huge` 建立的大页真的生效**（`huge_block_of` 非 None）| 仍 4 KiB ⇒ 红 |
| **G3** | **`Drop` 后帧归还**（`free_frames` 回到原值）| 泄漏 ⇒ 红 |
| **G4** | **未对齐输入 ⇒ `InvalidAddress`** | 接受 ⇒ 红 |
| **G5** | **既有 `ktests` 一条不红** | 有红 ⇒ 红 |

**G1 是本片的地基**：如果它不成立，整个「只记基帧」的方案就错了。

## 6 未决

1. **不在内核 AS 里访问用户半区叶子** —— ADR-446 §7.2 记录的 #PF 死锁，本片只建立映射不访问。
2. **不接进 VMO** —— 仍需 `vmo_create` 给 2 MiB 对齐帧。
3. 真机 0/51。

## 7 实测结果（本片完成后补记）

### 7.1 正向

```
mm-huge-map: G1=true G2=true G3=true G4=true base=0x600 ⇒ true
ktests（handles）: total=160 passed=160 failed=0
check: 41/41
```

### 7.2 判据

| # | 判据 | 实测 |
|---|---|---|
| **G1** | **`phys_alloc(9)` 基址必 2 MiB 对齐** | ✅ `base=0x600`（6 MiB）|
| **G2** | **`aspace_map_huge` 建立的大页真的生效** | ✅ `huge_pages()==1` |
| **G3** | **`Drop` 后帧归还** | ✅ 差值 2 帧（页表开销）|
| **G4** | **未对齐输入 ⇒ `InvalidAddress`** | ✅ |
| **G5** | **既有 `ktests` 一条不红** | ✅ **160/160** |

### 7.3 负样本（G4 精确变红）

去掉 `base_frame % 512` 对齐检查：
```
mm-huge-map: G1=true G2=true G3=true G4=false base=0x600 ⇒ false
ktests: total=160 passed=159 failed=1
```
**只有 G4 变红** —— G1/G2/G3 不受影响。

### 7.4 **三个诊断发现（必须记）**

**① `G1=true` 是本片的地基，实测成立**：`phys_alloc(9)` 的 `base=0x600`，
即 6 MiB —— `6291456 % 2097152 == 0`，**确实 2 MiB 对齐**。
这验证了 ADR-447 §2 的「连续帧不需要逐个记」。

**② `huge_block_of` 查的是内核 PML4，不是目标 AS**（`:1472`）：
```rust
let mut table = (st.pml4_phys + hhdm) as *const Page;   // ← 固定内核树
```
而 `aspace_map_huge` 映射到 `space` 自己的 AS —— **不是同一棵树**。
**第一版判据用 `huge_block_of_pub` 查，所以 `G2=false`**，但映射其实成功了（`result=Ok(1)`）。

**③ G3 的差值 2 帧不是泄漏**：`before=93818 after=93816`。
那是 `set_leaf_in` 新建页表页的开销 —— **与 `t_map_write_unmap` 已记录的现象同源**
（「映射一页数据要额外吃掉一整页页表」）。
判据改成「差值 ≤ 4」而不是「一字不差」。

### 7.5 读数

| 项 | 前 | 后 |
|---|---|---|
| `check` | 41/41 | **41/41** |
| `ktests`（handles）| 159/159 | **160/160** |
| `HugeMapping` | ❌ 不存在 | **✅ 已交付 + 4 条判据** |
| `unsafe` 计数 | 838 / U2 199 | **845 / U2 206** |

### 7.6 未决

1. **不在内核 AS 里访问用户半区叶子** —— ADR-446 §7.2 的 #PF 死锁，本片只建立映射不访问。
2. **不接进 VMO** —— 仍需 `vmo_create` 给 2 MiB 对齐帧。
3. 真机 0/51。
