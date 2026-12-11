# ADR-737：`spawn_user` 也过，卡在 `load(SSEPROBE_ELF_B)`

状态：**已采纳**（2026-12-10；两个 spawn 前后标记都打了）
关联：ADR-736（VMM 锁被否）、ADR-738（`load(B)` 内部）

> 写作纪律：已采纳 ADR 与有测试证据的事实优先于本文的目标设计；发现冲突先记差异，
> 不要为了让文档一致去改已经验证的结论。每条结论标「实测」或「推断」。

## 1 背景与缺口

ADR-736 把卡点收到「`load` 之后：`spawn_user` 或等待段」。
`spawn_user` 内部有三步（`alloc_va_range` → `phys_alloc` → 找 Free 槽），任一步都可能无限等。

## 2 决策

在 `spawn_user` 前后各打一行（**A 与 B 各一对**，因为 A 成功、B 是同函数第二次调用）。

## 3 备选方案

- **只在 B 的 spawn 前后打**：不选。A 的成功是「函数本身没问题」的对照，只打 B 会失去这个对照。

## 4 影响

- 正面：`spawn_user` 三步全过 ⇒ PMM/VA 分配器在本场景下都不阻塞；
- 负面：真正的卡点又往下挪一层。

## 5 验收与读数【实测】

```
user-sse: V2 load 后 ok
user-sse: V2 spawn A 前
user-sse: V2 spawn A 后
（无输出）
```

⇒ `spawn_user` 三步全过；卡点在**第二实例的 `load(B)` 或其 `Err` 分支的清理**。

## 6 未决

- 「或 `Err` 分支的清理」当时还开着，ADR-738 才把它关掉。
