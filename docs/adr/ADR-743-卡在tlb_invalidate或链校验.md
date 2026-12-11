# ADR-743：卡在 `tlb_invalidate(0x100103000)` **或其后的链校验**

状态：**已采纳**（2026-12-10；user 三行都打了、之后没有）
关联：ADR-742、ADR-744（`tlb_invalidate` 被否）

> 写作纪律：已采纳 ADR 与有测试证据的事实优先于本文的目标设计；发现冲突先记差异，
> 不要为了让文档一致去改已经验证的结论。每条结论标「实测」或「推断」。

## 1 背景与缺口

`flags.user` 的 `mm::map` 有三个可疑点：`set_leaf`（建上级表）、`tlb_invalidate`（若含 shootdown）、
`effective_flags` 链校验。需要一条读数把三者分开。

## 2 决策

把探针细到 user 分支：`user 链校验前` / `user set_leaf 前 va` / `user tlb 前 va`。

## 3 备选方案

- **直接读 `effective_flags_in` 的循环**：不选。先要有「卡在它」的证据。

## 4 影响

- 正面：把三个可疑点收成「`tlb_invalidate` 或紧随的链校验」；
- 对照：`0x1000d2000` 的同一组三行全过（同为 `flags.user`），
  差别只剩**地址所在表**与 **A 已可被任意 CPU 调度**。

## 5 验收与读数【实测】

```
map: user 链校验前 / user set_leaf 前 0x100103000 / user tlb 前 0x100103000 →（无输出）
```
（`0x1000d2000` 的同一组三行全过。）

## 6 未决

- 若 shootdown 在等某颗 CPU 回执 ⇒ 查那颗 CPU 的 IF/临界区（这会是第七个假设，也是最深的一个）。
