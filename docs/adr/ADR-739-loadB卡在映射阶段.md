# ADR-739：`load(B)` 卡在**映射阶段**（两段 VA 保留都过了）

状态：**已采纳**（2026-12-10；两段 reserve 都打了，map 没打）
关联：ADR-738、ADR-740（第二段首块 map）

> 写作纪律：已采纳 ADR 与有测试证据的事实优先于本文的目标设计；发现冲突先记差异，
> 不要为了让文档一致去改已经验证的结论。每条结论标「实测」或「推断」。

## 1 背景与缺口

`load` 内四步：`elf::parse` → `check_image_span` → `reserve_va_at_checked` → 逐块 `mm::map`。
ADR-738 只证明了「卡在内部」，没证明在哪一步。

## 2 决策

四步之间各打一行，并把 `pages/k/order` 一起打出来。

## 3 备选方案

- **只在 map 前后打**：不选。若卡在 `reserve`，那样会误判成 map。

## 4 影响

- 正面：`elf::parse` / `check_image_span` / `reserve_va_at_checked` 三步退场；
- 负面：无。

## 5 验收与读数【实测】

```
user-sse: V2 load B 前
load: parse+span ok
load: 段 0x1000d0000 reserve 前
load: 段 0x1000d2000 reserve 前
（无输出）
```

⇒ 两段的 **VA 保留都过了**；卡在**映射阶段**（`while k < pages` 的 `mm::map` / `owned.push`）或其后栈段。

## 6 未决

- `mm::map` 内部取 VMM 锁 → `set_leaf` → `tlb_invalidate`，下一步才二分。
