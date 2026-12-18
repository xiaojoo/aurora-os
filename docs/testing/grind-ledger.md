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
| 2026-12-18 | 50306980414（shard9/10） | 77db082 | 0 | 2 红 | 0 | 试跑 #1：shard9 `t_virtio_two` msix=false、shard10 `t_serial_atomic` 超时=2；任何红即重置（§三十六，修复㉕㉖） |
| 2026-12-18 | 50331568069（shard1/5/8） | 8f881a6 | 0 | 3 红（已取消） | 0 | 试跑 #2：`t_nvme_multi` 单次回收=false（shard5/8）、shard1 3 红含 `t_virtio_two` msix=false；未跑完取消 |
| 2026-12-18 | 50334030790（s1） | 81b07b3 | 1 | 127/127 | 1 | s1 push run qemu-matrix 全绿（16/16 success），同参同链按口径计入 |
| 2026-12-19 | 50361646228（shard3/4） | 81b07b3 | 0 | 2 红（进行中） | 0 | 试跑 #3：shard3 `t_virtio_two` msix=false、shard4 红待定因；10 in_progress + 6 queued |

## campaign 记录

- **试跑 #1（进行中）**：grind workflow_dispatch，count=20，max_parallel=10，
  commit=`77db082`，campaign run=`50306980414`（2026-12-18T13:39:34Z 触发）。
  已收：shard9 红（`t_virtio_two` msix=false，run-110）、shard10 红（`t_serial_atomic`
  超时=2 取锁=94<96，run-072）；其余 18 shard 仍在跑。定因与修复㉕㉖见执行记录 §三十六。
- **试跑 #2（计划）**：修复批 commit 上 count=20、max_parallel=10；待试跑 #1 收齐统计后触发。
  全绿则与使用者确认扩量到 200。
## 试跑 #1 进展与修复㉗（2026-12-18）

- campaign `50306980414`@`77db082`（count=20, parallel=10）仍在跑；已收 10 shard：1✓ 6✓，2/3/4/5/7/8/9/10 红（8/10）。
- 已修：㉕ virtio msix、㉖ serial atomic（commit 2ab0120）；㉗ abi unmapped peek 竞态（量具等待写回见证，负样本证红，本批提交）。
- 待修偶发：host-race entered=false / owait 超时=false / reap 窗口 tick / FAT32③ 负样本 HANG / 新增 shard3/4/5 模式（待收齐定因）。
- **试跑 #2**：修复㉗ 上 HEAD 后触发 count=20，验证 abi 是否清零并暴露剩余模式。全绿前不扩量 200。

- **修复㉘㉙（2026-12-18，本批提交）**：host-race probe 栅栏 + 预算（window_cycles(400)）；owait TW_TIMEOUTS 记账收口到 wait_for_proc。两者均带负样本证红、本地默认 109/109 + handles 167/167 复绿、check 56/56。待试跑 #3 在 CI 验证；全绿前不扩量 200。

- **试跑 #2（已取消）**：campaign `50331568069`@`8f881a6`，count=20 parallel=10；收到 8 shard（5 绿 3 红）后取消，红行：`t_nvme_multi` 单次回收=false（shard5/8）、shard1 3 红（含 `t_virtio_two` msix=false）。根因待定（§四十）。
- **试跑 #3（进行中）**：campaign `50361646228`@`81b07b3`，count=20 parallel=10；已收 2 绿（含 shard1）2 红（shard3 `t_virtio_two` msix=false、shard4），10 in_progress + 6 queued。验证 ㉘㉙ 的同一批。
- **本地 grind（WSL2 KVM，2026-12-19 重启）**：5 workers × 20 shard 同参 `--accel kvm --timeout 300`；首跑 02:34 因 `do_image` 每次重建留 ~300MiB 环状垃圾（自动 GC 不收）→ WSL OOM，已修 `ensure_image` 加 `gc.collect()`（RSS 61MB 平稳），已重启，结果未出。
