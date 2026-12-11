# ADR-736：`t_user_sse` 卡点再收窄：**VMM 锁假设被否**

状态：**已采纳**（2026-12-10；V1 其实收干净、`load` 没卡）
关联：ADR-735（点名 `t_user_sse`）、ADR-737（下一层）

> 写作纪律：已采纳 ADR 与有测试证据的事实优先于本文的目标设计；发现冲突先记差异，
> 不要为了让文档一致去改已经验证的结论。每条结论标「实测」或「推断」。

## 1 背景与缺口

ADR-735 点名之后读到源码位置 `diag/user_sse.rs`：

```rust
let _ = terminate_task(t1); yield_now(); let _ = drain_reap();   // ← 0x2d3 警告在这
let la = user::load(SSEPROBE_ELF);                               // ← 之后无任何输出
```

`released` 不动、随后第一步 `load()` 要取 **VMM 锁** —— 最可疑的是「遗留任务/资源让某把锁始终被占，
`load` 在取锁处无限自旋（不吃 tick，与 `tick 166→166` 吻合）」。

## 2 决策

两行仪器（不改判据）：

```rust
user-sse: V2 load 前 t1 state={:?} owned={}
user-sse: V2 load 后 ok
```

判据：`state` 仍是 `Runnable` ⇒ 卡在「没人收它」；`load 前`打了而`load 后`没打 ⇒ 卡在 VMM 锁。

## 3 备选方案

- **直接查 VMM 锁的等待实现**：不选。先要证明它真在等，否则又是一次「读起来对」；
- **先修「遗留任务不收」**：不选，同上，`released` 不动可能只是另一个计数口径。

## 4 影响

- 正面：两个假设（遗留任务没人收 / VMM 锁被占）**同时被否**；
- 负面：搜索空间没缩小，只是排除了两条 —— 这在本轮是常态（六个假设逐个排除）。

## 5 验收与读数【实测】

```
user-sse: V2 load 前 t1 state=Free owned=0
user-sse: V2 load 后 ok（没卡在 VMM 锁）
（仍无 [test] t_user_sse）
```

⇒ V1 其实收干净（`released` 不动是另一个计数口径）；`load` **没卡**。
卡点在 `load` 之后：`spawn_user` 或随后的等待段。

四个假设至此全否：mlp 残留 / 注入 / timer 失败 / VMM 锁。

## 6 未决

- 「`released` 不动的另一个计数口径」**没有查清是哪一个口径**，只记为「不是 VMM 锁的证据」；
- 下一层见 ADR-737。
