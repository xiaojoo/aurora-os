# ADR-742：卡在**用户栈的 `mm::map`**（`flags.user`）—— `0x100103000`

状态：**已采纳**（2026-12-10；`栈 map 前` 打了、之后没有）
关联：ADR-741、ADR-743（`tlb_invalidate` 被否）

> 写作纪律：已采纳 ADR 与有测试证据的事实优先于本文的目标设计；发现冲突先记差异，
> 不要为了让文档一致去改已经验证的结论。每条结论标「实测」或「推断」。

## 1 背景与缺口

ADR-741 之后剩三层：`owned.push`（不阻塞）、`phys_alloc`、栈段的 `mm::map`。
栈段这次 `mm::map` 与已通过两段的差别是 **`flags.user = true`**。

## 2 决策

在栈段三步各打一行（`phys_alloc 后` / `栈 map 前 va=…`）。

## 3 备选方案

- **直接怀疑 PMM 锁**：不选。`phys_alloc 后` 那一行就是为它准备的对照。

## 4 影响

- 正面：PMM 假设退场（`phys_alloc 后` 已打）；
- 观察：`flags.user=true` 时 `set_leaf` 要建/放宽**上级表**，`map` 末尾还有 `effective_flags` 整链校验。

## 5 验收与读数【实测】

```
load: 栈 phys_alloc 后 → load: 栈 map 前 va=0x100103000 →（无输出）
```

⇒ 挂在**用户栈的 `mm::map`**。

## 6 未决

- 下一步把探针窗口从 `0x1000d..0x1000e` 改成 `flags.user` 段（或加 `0x100100000..0x100200000`），
  看它停在 `set_leaf` / `effective_flags` / tlb 三选一。
