# ADR-744：`tlb_invalidate` 只是**一条 `invlpg`**，完整返回；挂点在之后的沉默区

状态：**已采纳**（2026-12-10；`tlb: 进` / `tlb: 出` 都打了）
关联：ADR-743、ADR-745（锚点漂移）、ADR-746（`load` 完整返回）

> 写作纪律：已采纳 ADR 与有测试证据的事实优先于本文的目标设计；发现冲突先记差异，
> 不要为了让文档一致去改已经验证的结论。每条结论标「实测」或「推断」。

## 1 背景与缺口

ADR-743 的嫌疑是「`tlb_invalidate` 的用户分支含 shootdown 等回执」。
这一条要**先读函数体**再判——不能凭上一轮的记忆。

## 2 决策

读函数体原文：

```rust
unsafe { asm!("invlpg [{}]", in(reg) va) };
compiler_fence(SeqCst);
```

**它没有 shootdown、没有等待。** 实跑 `user tlb 前 0x100103000 → tlb: 进 → tlb: 出` 证实完整返回。

## 3 备选方案

- **给 `tlb_invalidate` 加超时**：不选。它根本不是阻塞点，加超时只是给自己加噪声。

## 4 影响

- 正面：shootdown 假设第二次被否（这次是在函数体层面）；
- 负面：挂点挪进**未插桩沉默区**：user 链校验 → `owned.push` → `load` 返回 →
  `spawn B` → 等待段。

## 5 验收与读数【实测】

```
user tlb 前 0x100103000 → tlb: 进 → tlb: 出
```

⇒ `tlb` 无 shootdown、无等待、完整返回。

## 6 未决

- 下一步两个标记：① `load` 返回前（`Ok(Loaded` 处）一行；② `spawn_user(lb…)` 之后一行。
