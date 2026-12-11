# ADR-741：`mm::map` 完整返回、**shootdown 也被否**；卡点在 `map` 之后（栈段）

状态：**已采纳**（2026-12-10；`set_leaf ok` 与 `tlb ok` 都打了）
关联：ADR-740、ADR-742（用户栈 map）

> 写作纪律：已采纳 ADR 与有测试证据的事实优先于本文的目标设计；发现冲突先记差异，
> 不要为了让文档一致去改已经验证的结论。每条结论标「实测」或「推断」。

## 1 背景与缺口

ADR-740 的嫌疑是 `mm::map` 内的 shootdown/IPI 回执等待。需要一条读数区分
「卡在 `set_leaf`」/「卡在 `tlb_invalidate`/shootdown」/「map 已返回」。

## 2 决策

在 `set_leaf` 与 `tlb_invalidate`/shootdown 之间打点。

## 3 备选方案

- **读 `shootdown_inner` 的等待是否无界**：不选。先要有「它真在等」的证据。

## 4 影响

- 正面：shootdown/IPI 假设**被否**；
- 负面：卡点挪到 `map` 返回之后 —— `owned.push`（不阻塞）或**栈段三步**
  （`alloc_user_va_range → phys_alloc(MOD_USER) → 内核栈 mm::map`）。

## 5 验收与读数【实测】

```
map: set_leaf ok 0x1000d2000 → map: tlb ok 0x1000d2000 →（无输出）
```

⇒ `map` 的 `set_leaf` 与 `tlb` 都过。卡点在 map 返回之后。
五假设至此全否（mlp 残留 / 注入 / timer / VMM 锁 / shootdown）。

## 6 未决

- `owned.push` 不可能阻塞，所以下一步查栈段三步；见 ADR-742。
