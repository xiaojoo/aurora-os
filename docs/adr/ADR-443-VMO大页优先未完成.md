# ADR-443：VMO 映射大页优先 —— **未采纳，已回退**

状态：**未采纳 / 已回退**（2026-12-08）
关联：ADR-442（`map_huge_2m` 已交付，未决 2）、WP-2 §5.3、ADR-440（同一形态）。

> 写作纪律：每条结论标【实测】。

## 1 欠的是什么

ADR-442 未决 2：
> **不接进 VMO** —— 本片只给映射原语；VMO 的「大页优先」策略是下一片。

`map_shared`（`mm.rs:2673`）是 `aspace_map` / `aspace_map_self` / `aspace_map_slot` 三个入口的共用铺设体，
它**逐 4 KiB 叶子**铺，**没有大页分支**。

## 2 本片做了什么（全部已回退）

在 `map_shared` 里加**大页优先**分支：条件为「VA 与所有 frame 都 2 MiB 对齐 + 页数是 512 的倍数」。

**我以为这个条件够窄** —— `vmo_create` 逐页 `phys_alloc`，它给的帧几乎不可能全部对齐，
所以现有 VMO 映射应全部走旧路径。

## 3 **失败读数（必须记）**

```
mm-vmo-huge: V1=true V2=false V3=true ⇒ false
[FAIL] 0x00000468 t_mm_vmo_huge -> failed
[FAIL] 0x0000046b t_object_wait -> failed
```

`t_object_wait` 的「收场」判据变红：
```
owait: 判据不成立 阻塞=true 薄壳=true 超时=true 拒绝=true 收场=false
```

## 4 两个问题

**① `V2=false`**：未对齐的 frames **也走了大页路径**。这说明我的「对齐条件」判断有误 ——
可能 `phys_alloc(0)` 在测试环境里给的帧恰好对齐，也可能条件写错。**未验证到底是哪个。**

**② `t_object_wait` 变红**：这是**破坏面扩大的信号**。
`map_shared` 被三个入口共用，改它波及的不只是 VMO 映射。

## 5 **这是 ADR-440 的同一形态（第二次）**

| 片 | 改了什么 | 结果 |
|---|---|---|
| ADR-440 | 握手语义 + `tcp_accept` | 四条既有判据红 |
| **ADR-443** | **`map_shared` 共用铺设体** | **`t_object_wait` 红** |

**共同点：改的是「被多方共用」的路径。**

ADR-440 的教训是「查询与行为改动不能混」，**本片没有混** —— 它只做行为改动。
**但仍然失败**，因为它改的路径**服务多个调用方**。

**更准确的说法**：ADR-440 的教训应扩展为 ——
> **不要改共用路径。** 要么加**新的、独立的**入口（ADR-441/442 的做法），
> 要么先证明**所有调用方**都能承受这个改动。

## 6 为什么本片记「未完成」

**代码零改动** —— 已 `git checkout` 回退，基线 **159/159 已实测恢复**。

## 7 下次该怎么做

**不改 `map_shared`。** 加一个**独立的大页映射入口**（像 ADR-442 的 `map_huge_2m` 那样）：

```rust
pub fn aspace_map_huge_2m(
    space: &AspaceHandle,
    frames: &[u64],
    va: VirtAddr,
    flags: PageFlags,
    owner: ModuleId,
) -> Result<AspaceMapping, MmError>
```

**它只服务「调用方显式要大页」这一条路**，不碰 `map_shared`。

**代价**：重复一部分铺设逻辑。**收益**：零破坏面。
**ADR-441/442 已经证明这个取舍是对的。**

## 8 未决

1. **`V2=false` 的根因** —— 未验证（是对齐条件写错，还是测试环境帧恰好对齐）。
2. **VMO 大页优先** —— 应改为独立入口，不改 `map_shared`。
3. **`vmo_create` 给 2 MiB 对齐帧** —— 未做。
4. 真机 0/51。
