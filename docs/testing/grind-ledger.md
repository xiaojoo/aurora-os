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
| 2026-12-19 | 50361646228（全 20 shard） | 81b07b3 | 0 | 11 绿 / 9 红 shard（campaign 12 success / 10 failure） | 0 | 试跑 #3 收齐：9 红 shard = 14 失败 run/14 红行，7 类根因（执行记录 §四十一）；任何红重置，streak 仍为 s1@81b07b3 的 1 |
| 2026-12-19 | 50475531624（已取消） | d378df7 | 0 | 误触发后取消，无 shard 完成 | 0 | 试跑 #4：使用者裁决改本地验证；本地整链 118/127 + 9 红行定因（执行记录 §四十三），不计 CI streak |
| 2026-12-19 | 50489238725（已取消） | 88e4b12 | 0 | 未跑完，取消 | 0 | 试跑 #5：使用者指示先不跑，取消；无 shard 完成，不计 CI streak |
| 2026-12-20 | 50489819872（全 20 shard） | d82a1df | 0 | 18 绿 / 3 红 shard（campaign 19 success / 4 failure） | 0 | 试跑 #6 收齐：六类修复目标行 20/20 shard 全对；红 shard 为 shard13 `S2 initrd只读根与/init启动` FAIL(rc=35)、shard17 `A3启动后写段VMO必须拒` FAIL(rc=35)、shard2 `A3用户态装载器执行卷上ELF` HANG(rc=-1)；均与六类改动无关；已定因并修复（执行记录 §五十二），待新 campaign 验证；任何红重置 streak=0 |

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

- **试跑 #3（已收齐，2026-12-19）**：campaign `50361646228`@`81b07b3`，count=20 parallel=10；**11 绿 shard（1/5/6/7/8/10/11/14/15/18/19）+ 9 红 shard（2/3/4/9/12/13/16/17/20）**，另 plan 绿、campaign-verdict 红 ⇒ 12 success / 10 failure。9 个失败 job 日志与 artifact `build/run-*.log` 全部收齐（`.scratch/grind3-fail/`、`.scratch/grind3-artifacts/s*/`）。14 条红行 ↔ 14 个失败 run：A 等待预算过短 6（psys×2、q2、vmosys、owait 超时×2）、B t_two_containers 早退 1、C owait 快路径假红 1、D t_virtio_two msix 等待在中断窗口外 2、E t_virtio_async 按 target 取完成 1、F shootdown 20M 期限过紧 2、G fat32-exec t_syncprobe HANG 300s 未定因 1。定因表见执行记录 §四十一；本轮未改代码。按口径任何红重置 ⇒ 本 campaign 计 0，streak 仍 1（s1@81b07b3）。
- **试跑 #5（已取消）**：campaign `50489238725`@`88e4b12`，count=20 parallel=10（2026-12-19T12:47:47Z 触发，计划验证六类修复 §四十二 D/F/A/B/C/E + S2 §四十四）。使用者指示「先不跑了」后取消（API 读回 completed/cancelled，20 job cancelled + 1 success(plan) + 1 queued），无 shard 完成，不计 streak。

- **试跑 #6（已收齐，2026-12-20）**：campaign `50489819872`@`d82a1df`（代码=88e4b12），count=20 parallel=10（2026-12-19T12:54:04Z 触发；2026-12-20T01:15:12 CST watcher 记 completed/failure）。**18 success / 4 failure（含 campaign-verdict）**：20 shard 中 18 绿，3 红 shard 各红 1 行——shard13 `S2 initrd只读根与/init启动` FAIL(rc=35)（对账：`initrd 对账：内核报的 entries/init_sha/config_sha 与宿主独立解析对不上`）、shard17 `A3启动后写段VMO必须拒` FAIL(rc=35) 期望 PASS、shard2 `A3用户态装载器执行卷上ELF` HANG(rc=-1) 期望 PASS。失败 job 日志已收 `.scratch/grind6-fail/`。六类修复（§四十二 D/F/A/B/C/E）+ S2（§四十四）的目标行在 18 个全绿 shard 全过，3 个红 shard 的汇总也显示 `shootdown 收不齐回执升 L4`、`virtio-blk 原子RMW与宿主对账`、`virtio 两台并存` 均符合且 ktests 109/109 ⇒ **六类修复目标行 20/20 shard 全对**；但 3 条 A3/S2 新红行未定因，任何红重置 ⇒ 本 campaign 计 0，streak=0。watcher：`.scratch/watch-grind6.ps1` → `.scratch/grind6-status.txt`。

| 2026-12-20 | 50606842393（部分取消） | 6e80b9d | 0 | 10 红 shard / 2 绿 shard / 8 进行中取消 | 0 | 试跑 #7：10 个失败 shard 均为旧代码 `t_release_host_lifetime` KVM 时序红（`resumed=false`，ktests 109/110）；该缺陷已由 `cb2ba2e` 修复，本轮红并非新问题；剩余 8 shard 在确认 campaign 已红后取消以释放 runner；任何红重置，streak 仍 0 |

- **试跑 #7（已取消剩余，2026-12-20）**：campaign `50606842393`@`6e80b9d`（代码早于 `cb2ba2e` 的 host-race 判据修复），count=20 parallel=10。收齐的 shard 1/2/3/5/6/7/8/10/11/12 均 failure，日志显示 `t_release_host_lifetime -> failed`（串口 `host-race: ... released=false` / ktests 109/110，`verdict: FAIL`），对应修复已提交 `cb2ba2e`；shard 4/9 success；shard 13–20 仍在跑时经 API `cancel` 取消，避免继续占用 runner，等待新 HEAD `4d90b33` 的 s1 与后续 campaign 复验。失败 shard job id：1=156154038221、2=156154038217、3=156154038184、5=156154038191、6=156154038225、7=156154038327、8=156154038267、10=156154038224、11=156154038286、12=156154038285。
