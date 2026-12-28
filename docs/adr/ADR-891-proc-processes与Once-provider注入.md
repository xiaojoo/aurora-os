# ADR-891：/proc/processes 与 Once provider 注入（S2.1b）

状态：已采纳并验证（2026-12-28，使用者裁决「继续 P2 范围内尚未做的切片」后起草并实施；WSL KVM 实测补记见文末）
关联：ADR-890（S2.1 首片与模块形状）、ADR-886（切片编号）、ADR-760（Once<T> 环外叶先例）、ADR-044（SCC 基线与环内棘轮）、ADR-829（taskmon 聚合先例）

## 一、背景与裁决

ADR-890 交付了 `/proc/{version,uptime,meminfo}` 与 `/dev/{null,zero,console}`，但 `/proc/processes` 被延后：它需要进程表数据（`sched::proc`），而登记表实测 `sched -> capability` 是既有环内边，若 `proc_dev -> sched` 则成 `sched -> capability -> proc_dev -> sched` 三元环，改 `baseline.known_scc`（ADR-044 只许环变瘦）。本片用 **Once provider 注入**解开这个结：

1. `proc_dev` 定义 `ProcRow`（纯整数观测行）与 `ProcProvider = fn(usize) -> Option<ProcRow>`，静态槽 `PROC_SOURCE: Once<(usize, ProcProvider)>`（槽数 + 逐槽查函数）。
2. `sched::proc` 加适配器 `proc_row_for_dev(idx)`（cfg proc-dev），把 `ProcInfo` 填进 `ProcRow`；`main.rs` 的 `stage_root_arg_mount` 末尾（启动早期、任何读者出现之前、单核阶段）调 `install_proc_provider(proc_slots(), proc_row_for_dev)` 一次。
3. 编译期边：`proc_dev -> once`（环外叶，ADR-760 先例）、`integration -> proc_dev`、`sched -> proc_dev`（ADR-890 已有）。**proc_dev 不依赖 sched**，SCC 两环原样。
4. `/proc/processes` 内容：表头 `PID GEN THREADS JOB STATE EXIT PARENT\n` + 每个活进程一行 `<pid> <gen> <threads> <job> live|zombie <exit> <parent>\n`。这是 Aurora 自有观测文件（Linux 无此路径，per-pid 目录仍延后），格式不承诺 Linux 兼容。
5. 读语义：每次读整表重生成（Linux seq_file 同形，成本与 27 号枚举同量级——逐槽 `proc_info` 取 VMM 锁，空槽快跳）；provider 未安装 → EOF（proc-dev 档 boot 必安装，ktest 以非空为判据，不静默）。
6. 零新增 syscall 号、零新增锁（Once 无锁读）、零新增 unsafe（Once 内部 unsafe 已登记）、零堆分配（行缓冲 96B 栈）。

## 二、契约与边界

- 节点 `NODE_PROC_PROCESSES = 8`；`/proc` 目录孩子序变为 version/uptime/meminfo/processes（readdir 判据同步）。
- 写政策不变：`/proc` 挂载闸 writable:false，写打开 -15；`*at` 仍自动 Unsupported/NOSYS。
- stat size 恒 0、后端标志 0x40（ADR-890 约定不变）。
- `install_proc_provider` 重复安装回 false（Once `init` 语义，不静默覆盖）。
- 行上界：pid/threads/job/parent ≤5 位、gen/exit ≤10 位、state ≤6 ⇒ 单行 ≤54B ≤ 96B 缓冲。
- 进程表在 ktest 上下文稳定（无并发 spawn/exit；AP 空闲任务不进进程表），期望文本与读回逐字节对账成立的前提与 ADR-890 meminfo 同条。

## 三、测试与变异计划

- `t_proc_dev_ns` 扩第 ⑧ 组：/proc/processes 读回与 **ktest 直扫 `proc_info` 独立格式化**的期望文本逐字节一致（两条独立代码路径互为第二仪器）；写打开 -15；表头与行数非空。④ 组 /proc readdir 改 4 条名单。
- 证据行扩 `procs=… prows=… phash=…`（FNV-1a 64）；宿主 `check_proc_dev_ns` 同步：procs 格真、prows≥1、见证形状。进程内容的第二台仪器是 ktest 内的直扫对账（宿主无 guest 进程表，不假装能独立重算）。
- 变异：M1 适配器 pid+1 → 逐字节对账红；M2 表头省略 → 红。各还原复绿。
- 零回归：proc-dev 正向 + 默认档 + fs-open（本片改动全在 proc-dev 门内，默认/fs-open 产物应不变）。

## 四、明确未做 / 未验证

- per-pid 目录（`/proc/<pid>/…`）仍延后（需动态目录枚举与更多命名裁决）；`/dev` 块设备节点、console 读、mount（S2.2）、动态链接（S2.5）不做。
- 完整判定链留合并态重验；真机/VMware/Miri/fuzz 未跑。

## 五、实施与实测补记（2026-12-28，WSL2 KVM `/root/adr890-verify`，基线 `d7d76d53`＝ADR-890 分支）

1. **编译与静态门禁**：`do_check` **56/56（rc=0）**。零新增 syscall/锁/unsafe/堆分配。SCC 两环原样：新边 `proc_dev->once`、`integration->proc_dev` 都是环外单向边；环内棘轮零增长（本片未添任何环内站点）。登记更新：`proc_dev` deps+once、callers+integration、public_api+install_proc_provider/ProcRow；`integration` deps+proc_dev；`once` callers+proc_dev；`sched` public_api+proc::proc_row_for_dev。
2. **QEMU 正向（KVM）**：proc-dev **PASS(33)** 52.2s、ktests **212/212**，内核 ELF sha256 `098edfe4787d62af1e2264e7df70ee8fc4efbac1dbf0538a33aeaeb7e2cafb6c`（短哈希 `098edfe4787d`）。`provider installed=true`；证据行 `procs=true prows=2 phash=f1b26918e7752712`（八格全真）；宿主 `check_proc_dev_ns` **bad=[]**。
3. **变异证红**：M1 适配器 `pid+1` → `procs=false` **FAIL(35)**；M2 省略表头 → `procs=false prows=1` **FAIL(35)**。还原后复跑 **PASS(33)** 同短哈希，phash 与正向一致（内容确定性）。
4. **零回归**：默认档 **PASS(33) 118/118**；fs-open **PASS(33) 211/211**。
5. **实施中发现与修复**：① `stream_emit` 的 `dst_off` 初版用 `lo - want_lo`（剩余窗内偏移），进程行会覆写表头——ktest 直扫逐字节对账首轮即咬住（第二台仪器的价值），改为 `lo - pos`（绝对下标）；② `ProcInfo` 字段名是 `parent_pid`（非 parent）；③ if/else 数组字面量须 `&[u8]` 标注统一类型。
6. **ktest 上下文**：ktest 阶段进程表为空（boot 任务不进 proc 表），⑧ 组临时建 job+父+子（子进程覆盖 parent_pid 格），测后 `proc_discard`×2 + `job_destroy` 归还，cleaned 折入判据。
7. **字节对账**：6 个改动文件 Windows/WSL sha256 完全一致。
8. **未做 / 未验证**：per-pid 目录、`/dev` 块设备节点、console 读、mount（S2.2）、动态链接（S2.5）不做；完整判定链留合并态重验（ADR-890/891 两片叠加）；Miri/fuzz、真机、VMware 未跑。AOCI：mm.rs 未变动第 10 条未触发，MCP 工具不在本会话工具表。

> AI生成
