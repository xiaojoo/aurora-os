# 连绿台账（阶段 1 · REQ-302：判定表 127/127 连续 200 次）

口径（2026-12-18 使用者裁决：先试跑 20 次，再决定扩量）：

- 一次「连跑」= 一个 grind shard 在**全新 GitHub KVM runner** 上跑完整
  `python3 tools/aurora.py test --accel kvm --timeout 300`（127 行判定链），
  退出码 0（127 符合 / 0 不符合）才计 1 次。
- **连续** = 按 campaign 内 shard 完成顺序的全绿 streak；任何 shard 红即重置为 0，
  修复后重新起算。s1.yml 的 push run 里 qemu-matrix 全绿也可计入（同参数、同链），
  但必须在本台账逐条登记 run id / commit，不许凭印象累加。
- 目标：streak ≥ 200。达成前不得把 REQ-302 从 blocked-external 改勾。

## 计数

| 日期 | run id | commit | 次数 | 结果 | streak（截至本行） | 备注 |
| --- | --- | --- | --- | --- | --- | --- |
| 2026-12-18 | 50291987981 | 9306608 | 1 | 127/127 | 1 | 阶段 0 收口跑（§三十四），计入 streak 起点 |

## campaign 记录

- **试跑 #1（计划）**：grind workflow_dispatch，count=20，max_parallel=10，
  commit=待定（本文件同批提交）。结果待登记。