# ADR-298：AuroraFS 特性隔离与无关档布局回归修复

状态：**已采纳（2026-11-30，S6 布局修复）**。关联：ADR-280/297。本 ADR 固定 AuroraFS 内核依赖与 ktest 的特性边界，防止纯宿主格式层改变无关产品的链接布局。

## 1. 问题与证据

- `abd5731` 起，`host-aurorafs` 成为无条件内核依赖，`filesystem::aurorafs` 与存储 ktest 也无条件编译。
- 完整矩阵中 `block-notify` 同 ELF `f708b5483ec7` 两次在 ring3 `exit` 处失败：`user: exit 没有落脚页（trampoline 没建起来）rip=0x10000017f`。
- 干净工作树二分：`ec028dd`（S5 收口）同档 PASS；`abd5731`（S6 首片）起同档失败，后续 S6 提交均复现。故障在 ring3 notify 用例，Aurora 功能未开启，属于链接布局/ trampoline 回归，不作为环境抖动清除。

## 2. 决定

- `host-aurorafs` 改为 optional 依赖。
- 新特性 `aurorafs = ["dep:host-aurorafs"]`；`aurorafs-ro = ["fs-open", "aurorafs"]`。
- `filesystem::aurorafs` 与 `ktests/storage/aurorafs` 只在 `aurorafs` 下编译。
- 未开启 AuroraFS 的构建不得链接该格式层或运行其 ktest；宿主 crate 仍独立参与六包测试、Miri 与基线。

## 3. 验证

- 修复前 `abd5731` 的 `block-notify` EXCEPTION(39) 是负样本；修复后同档 `run-633` PASS(33)，ELF 变为 `2e298d5538cb`。
- Aurora 产品在隔离后 `run-634` 仍 177/177 PASS；记录/root/payload/写拒绝/长名等判据不变。
- 完整矩阵修复后四条偏差均由同 ELF 单跑清除：`fault-ahci-write-dir` run-750、`sig-check` run-751、`handles` run-752、`a3-shell,fat32-probe` run-753；清除后 109/109 符合。
- 该修复只缩小无关档的链接面，不改变 AuroraFS 格式、锁、unsafe、syscall 或持久化语义。
