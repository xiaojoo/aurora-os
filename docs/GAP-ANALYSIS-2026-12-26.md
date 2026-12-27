# Aurora OS 对照 Linux 内核差距评估与补强路线（2026-12-26）

> **这份文档只写从源码、门禁与实跑里直接核到的。** 每条给 `路径:行` 或跑号；
> 不是实测的一律标「推断」或「未验证」。
>
> - 评估对象：`H:\aurora-os`，HEAD `c29f4dd`（2026-12-26 复核），对照对象为 Linux 主线 x86-64（`torvalds/linux`）。
> - 口径：Linux 只作为**需求来源**与语义参照，不要求复刻内部实现；「Linux 有」不等于「必须照做」。
> - 与既有文档的关系：
>   - `docs/GAP-ANALYSIS-2026-11-21.md` 是 2026-11-21 的历史快照（其正文自述不再代表现状，不要照抄它的欠账）；
>   - `docs/KNOWN-LIMITATIONS.md` 记剩余缺口与「为什么暂不补」（三段式：缺什么 / 为什么不补 / 什么条件下重开），
>     本份不重复它的三段式，只做跨领域对照与排序；
>   - 配套 ADR：**ADR-858**（路线裁决草案 + 首片「信号屏蔽字接入投递路径」）。
> - 本轮复核读数（2026-12-26，本机）：
>   - `python tools/aurora.py check`：**56/56 绿**（`build/rr-check2.txt`）；
>   - `python tools/aurora.py run --features handles --timeout 300`：**PASS(33)**，ktests **173/173**，
>     ELF `4deb520d3842…`（`build/run-275421.log`）；改动前同档 `2eecbd104997…` PASS(33)、173/173（`build/run-275418.log`）。

---

## 零、先给结论

今天的 Aurora OS 内核是一个**能启动、能跑自有 ABI 用户态、有真实驱动与门禁**的内核，
但离「能承接未修改的 Linux 程序与真实工作负载」差的不是零散几个 syscall，而是四层结构件：

1. **对外契约层**：自有 syscall 号表（96 个 `SYS_*` 常量，`kernel/src/sched/user.rs`）与 Linux x86-64 号表不同；
   ADR-763 已裁决「复刻 Linux syscall 语义、目标为未修改静态二进制」，但其状态行写明 **L0–L4 全部未实现**。
   缺 `futex` / `ioctl` / `poll|select|epoll`，缺文件名字与元数据操作——内核分派层**没有**
   `rename` / `truncate` / `mkdir`（`docs/KNOWN-LIMITATIONS.md` §4.1；`host-aurorafs` 的
   `execute_rename` / `execute_truncate` 事务已在宿主层落地，是内核没接，不是 host 层没做）。
2. **内核机制层**：物理页分配是逐帧线性 first-fit 扫引用计数（`kernel/src/memory/mm.rs:4571 phys_alloc_locked`）；
   堆只有 8 档 ≤ 2048 字节，超过即 `None`（`kernel/src/memory/heap.rs:26-27,266`，`LARGE_MAX=2048`）〔2026-12-27 补记：已修，见 ADR-867——`<=2048` 仍 8 档，`>2048` 走同一 4 MiB 窗口的页粒度大槽，上限 `LARGE_ALLOC_MAX=4,190,208` B，`align>PAGE`/超上限仍拒〕；
   调度是 per-CPU 轮转 + 唤醒位图优先，无优先级/份额，且**没有任务迁移**
   （`kernel/src/sched/mod.rs:3674 pick_next`；注释自述「把『迁移还没做』变成一条可检查的不变量」）；
   产品路径上**没有**内核线程 / 工作队列 / RCU / hrtimer 抽象（`kthread` 只在 `kernel/src/taskmon.rs:11,263`
   命中且两处都是监控显示用的线程名 `kworker-*`/`kthread-<cpu>`，`workqueue` / `\brcu\b` / `hrtimer` 在 `kernel/src`（不含 ktests）0 命中）。
3. **容量与表结构**：大量静态表按「接缝」定尺——`MAX_VMOS=16`、`MAX_VMO_PAGES=16`
   （`kernel/src/memory/vmo.rs:36-37`）、`PAGE_CACHE_MAX=24`（`kernel/src/filesystem/vfs_ro.rs:2551`）、
   ~~`MAX_TIMERS=128`~~（ADR-861 已删除，定时器表改为启动期动态表，容量 = `MAX_TASKS_TOTAL`=2048）、
   ~~`MAX_WAIT_QUEUES=16` × `MAX_WAITERS=16`~~（ADR-863 已删除，等待队列表改为 256 队列 × 每任务等待槽 2048，51,200 B = 13 页）、
   `MAX_SOCKETS=256`（`kernel/src/network/socket.rs:31`）、
   `MAX_PIPES=16`（`kernel/src/capability/pipe.rs:6`）、`MAX_EVENTS=64`（`kernel/src/capability/event.rs:30`）。
   这些不是「再改大一点」就完事（AGENTS「栈数组不许跟容量走」的两次实测），而是要换成**动态表 + 内核堆/页分配**。
4. **安全、设备与平台**：无文件级 DAC（`InodeRecord` 只有 kind/path/data_lba/size，见
   `crates/host-aurorafs/src/namespace.rs`，没有 mode/uid/gid/时间戳）、无 seccomp/LSM/审计/namespace/cgroup；
   驱动只有 8 个文件（`kernel/src/driver/{ahci,e1000,fw_cfg,hda,mod,nvme,virtio,xhci}.rs`），
   无 USB 类驱动、无 GPU 驱动（`display/gpu.rs` 是图形设备字节层，ADR-239）、IOMMU 未启用；
   真机 M7 仍 **0/51 已测**；验签仍只检测不拒启（`docs/KNOWN-LIMITATIONS.md` §2.1、§3.1）。

**本轮复核新发现一条接缝**：信号表的任务槽 `MAX_SIG_TASKS = 96`（`kernel/src/sched/signal.rs:75`），
而全局任务下标上界是 `MAX_TASKS_TOTAL = MAX_TASKS(256) × MAX_CPUS(8) = 2048`
（`kernel/src/sched/mod.rs:38,45`、`kernel/src/arch/x86_64/cpu.rs:17`）——`task >= 96` 的任务
调 `sigaction` 得 `None`、`raise` 得 `false`、`deliver` 不投递（各函数头部的 `task >= MAX_SIG_TASKS` 守卫）。
同处注释写「两份数字由 `t_signal_arity` 对账」，但全仓搜不到这个用例（`t_signal_arity` 只在这条注释里出现 1 次）。
该值在 `docs/architecture/capacity-baseline.toml` 已登记为 `is_tradeoff`（`value = 96`）；
本轮不扩表（扩表要动容量基线），列为后续切片（P1-1）。
**同日补记（ADR-860，阶段 B 首片）**：此接缝已修——信号表改为启动期动态表 `BootTable`，
容量 = `sched::MAX_TASKS_TOTAL`（2048，548,864 B = 134 页），`MAX_SIG_TASKS` 常量与
`capacity-baseline.toml` 对应条目已删除；`t_signal_roundtrip` 的 H 格覆盖 96/2047/越界 2048。
**同日补记（ADR-861，阶段 B 第二片）**：`dyntable` 提升为 crate 根环外叶模块（`time/timer` 第二个使用者不新增 `time->memory` 环内边），新增锁保护普通结构体槽视图 `BootSlice<T>`；定时器表删除 `MAX_TIMERS=128`，改为启动期动态表（2048 槽 × 24 B = 49,152 B = 12 页），`on_tick` 改固定 16 条分批不按容量开栈数组；`capacity-baseline.toml` 对应条目删除。
**同日补记（ADR-863，阶段 B 第三片）**：等待队列表删除 `MAX_WAIT_QUEUES=16` × `MAX_WAITERS=16`，改为启动期动态表（256 队列槽覆盖 `u8` 编号域 + 2048 个每任务等待格，51,200 B = 13 页）；`dyntable` 新增只读共享视图 `BootSlice::get`（U2 4→5，总 676/U2 164）；`capacity-baseline.toml` 两块的 `MAX_WAIT_*` 条目删除。
**同日补记（ADR-864，阶段 B 第四片）**：新增 `memory/pcp.rs` 纯 `FrameCache<const N: usize>` 与每 CPU order-0 页帧缓存（`PCP_CAP=32`，与 `PMM_LOCK` rank 30 同临界区，无新锁/无新 rank）；`FrameInfo.flags` 新增 `FI_CACHED`，order-0 释放进当前 CPU LIFO、分配优先弹出，全局扫描（above/contig/locked）把缓存位当占用，首次失败清缓存后重试一次防假 OOM；`unsafe` +2 U2（`memory/mm` 63→65、总 676→678、U2 164→166）；新增 `crates/host-pcp` 8 条宿主测试，`t_alloc_free_returns_frames` 追加 `pcp_policy_check`（不新增 ktest 行，总数 173）。`memory->arch` 棘轮保持 61（`MEM_CPU_SLOTS` 复用既有静态数组引用抵消）。
**同日补记（ADR-866，阶段 B 第五片）**：新增 `crates/host-dyntable` 独立宿主测试台（`#[path]` 直引 `kernel/src/dyntable.rs`，0 unsafe，8 条用例覆盖 `BootTable` 清零/发布/重复拒绝与 `BootSlice` 对齐/越界/溢出/ZST/并发可见性）；两条变异分别令 `adopt` 少清零 1 字节与放行 ZST 而红，还原复绿；未改内核源码/unsafe 计数/ktest 总数。
**2026-12-27 补记（ADR-867，阶段 B 第六片 B6）**：`> LARGE_MAX=2048` 请求改走同一堆窗口的页粒度大槽（页对齐、同页数自由表 `free_large` 复用、上限 `LARGE_ALLOC_MAX=4,190,208` B，`align>PAGE`/超上限仍 `None`+OOM）；新增纯策略模块 `kernel/src/memory/large.rs` 与宿主测试台 `crates/host-large` 8 条用例；两条宿主变异（页数不再向上取整、放行 `align>PAGE`）与两条内核变异（旁路自由表复用、补映射 `<` 改 `==`）均证红并还原复绿；unsafe 总计 678→684（U2 166→168、U6 51→55）；ktest 总数仍 173，handles 档 PASS(33)；阶段 B 六片全部完成。

---

## 一、优先级总表

| 级 | 编号 | 主题 | 现状（一句话） | 对应 ADR |
|---|---|---|---|---|
| P0 | P0-1 | Linux ABI personality L0–L4 | 方向已裁决，代码全未实现 | ADR-763 |
| P0 | P0-2 | 内存分配基座 | 全局扫描 first-fit；order-0 已有每 CPU LIFO 缓存（ADR-864）；堆 ≤2 KiB 8 档 + >2 KiB 页粒度大槽（ADR-867）；16 页 VMO | 已收口（阶段 B：ADR-860/861/863/864/866/867） |
| P0 | P0-3 | 内核线程与延迟工作 | 无 kthread/workqueue/hrtimer；定时器表已动态化（ADR-861），仍无 hrtimer | 待立（定时器表见 ADR-861） |
| P0 | P0-4 | VFS 名字操作与 inode 元数据 | 内核缺 rename/truncate/mkdir；inode 无 mode/uid/gid | 待立 |
| P0 | P0-5 | 事件与阻塞原语 | 无 futex/ioctl/epoll/poll/select；EINTR 已由 ADR-872 C3 落地（event wait/pipe/进程等待） | 待立（EINTR 见 ADR-872） |
| P0 | P0-6 | 信号补全 | mask 已接入投递（ADR-858 首片）；默认动作表/不可捕获/SIGPIPE 走信号/槽清状态已落地（ADR-869 C1）；18/29 kill 用户任务走 SIGKILL、阻塞唤醒、退出码 137 已落地（ADR-870 C2）；EINTR 与普通信号唤醒阻塞等待已落地（ADR-872 C3）；SIGCHLD 子进程收工通知已落地（ADR-873 C4）；handler-active 时 SIGKILL 立即终止已落地（ADR-874 C5）；event_wait 有限超时单位已修（ADR-875 C6）；真实 Stop/Continue 作业控制状态机已落地（ADR-876 C7）；信号嵌套与 sigaltstack 已落地（ADR-877 C8）；SIGCHLD siginfo/子 pid/退出码、父线程精确选择、去 18/29 3 秒兜底已落地（ADR-878 C9）；Core ELF64 文件与 CLD_DUMPED 已落地（ADR-879 C10），完整 128 B siginfo/ucontext/rt_sigframe、SA_SIGINFO/SA_RESTORER、SIG_BLOCK/UNBLOCK/SETMASK、101/102/103 与用户态 runtime/sigprobe 已落地（ADR-880 C11）；仍余标准信号合并（仅最近一条 siginfo）、无 rt_sigtimedwait/signalfd、SA_RESTART 未实现明确回 -15、无用户态 kill(pid,sig)/进程组/控制终端 | ADR-858 / ADR-869 / ADR-870 / ADR-872 / ADR-873 / ADR-874 / ADR-875 / ADR-876 / ADR-877 / ADR-878 / ADR-879 / ADR-880 |
| P1 | P1-1 | 调度与 SMP | 轮转 + 无迁移（信号表 2048 槽已动态化 ADR-860；定时器表 2048 槽已动态化 ADR-861） | 待立（信号表 ADR-860、定时器表 ADR-861） |
| P1 | P1-2 | 网络补全 | 无 socket options / 路由 / loopback / AF_UNIX；cc 多段判据缺 | 待立 |
| P1 | P1-3 | 权限与安全 | 无文件 DAC / seccomp / LSM / 审计 | 待立 |
| P1 | P1-4 | 设备模型 | 无 USB 类驱动 / GPU / IOMMU / 电源管理 | 待立 |
| P1 | P1-5 | 可观测性 | 无 tracepoint / perf / KASAN-lite | 待立 |
| P1 | P1-6 | 测试面 | syzkaller executor 未落地（ADR-762 已起草）；packetdrill 外部阻塞 | ADR-762 |
| P2 | P2-1 | 内存高级特性 | 无 swap / THP / NUMA | 待立 |
| P2 | P2-2 | 隔离与扩展 | 无 namespaces / cgroups / 内核模块 / eBPF | 待立 |
| P2 | P2-3 | 文件系统与电源 | 无日志式 FS / hibernate | 待立 |
| 冻结 | — | 已裁决暂不做 / 外部阻塞 | KASLR、栈保护、生产拒启、真机、packetdrill | ADR-314 / ADR-315 等 |

排期与退出判据以 **ADR-858 §决策** 为准；本表只负责排序。

---

## 二、分域差距清单（实测）

### 2.1 对外契约：syscall 与 Linux ABI

| 项 | Aurora 现状（实测） | Linux 对应 | 判定 |
|---|---|---|---|
| 号表 | 自有 1..99，96 个 `SYS_*` 常量（含哨兵 62/63、`SYS_NOT_A_NUMBER=99`），`kernel/src/sched/user.rs` | `syscalls_64.h` | 结构性差距（ADR-763 已裁决方向） |
| personality 分派 | 无；ADR-763 的 L0–L4 全部未实现（ADR-763 状态行） | 每进程 ABI 标记 | 未实现 |
| 进程/线程 | 11 `PROCESS_CREATE`、15 `THREAD_CREATE`、16 `PROCESS_START`、17 `PROCESS_WAIT`、18 `PROCESS_KILL`、29 `PROC_KILL_BY_PID`、27/28 `PROC_ENUM`/`PROC_STAT`、83 `PROC_REAP` | fork/clone/wait4/kill/exit | 有自有等价物；无 `clone` + futex 的线程同步语义 |
| 内存 | 12/13 `VMO_CREATE`/`VMO_WRITE`、14 `ASPACE_MAP`、64/65/66 `MMAP`/`MUNMAP`/`MPROTECT` | mmap/brk/mremap | 匿名 `mmap` 已有（只支持匿名、整段 `munmap`/`mprotect`，`docs/design/user-abi-capability.md` §4.4h）；无 `brk`、无文件映射 |
| 文件 | 10/22/23/24/25/26/70/71/80/98（read/open/write/seek/stat/dir_read/create/unlink/append/fsync） | openat/rename/mkdir/truncate/fstat/… | **缺内核入口**：rename/truncate/mkdir（KNOWN-LIMITATIONS §4.1；host 层事务已有 ADR-387/389/402） |
| 信号 | 67/68/69/100 `SIGACTION`/`SIGRETURN`/`SIGMASK`/`SIGALTSTACK` + 101/102/103 `RT_SIGACTION`/`RT_SIGPROCMASK`/`RT_SIGRETURN`（`handles` 档） | rt_sigaction/rt_sigreturn/rt_sigprocmask/rt_sigaltstack | 屏蔽字自 ADR-858 起生效，默认动作/不可捕获自 ADR-869 C1 起生效，18/29 kill 用户任务走 SIGKILL 并唤醒阻塞目标、退出码 137 自 ADR-870 C2 起生效，EINTR 与普通信号唤醒阻塞等待自 ADR-872 C3 起生效（ABI 码 -19）；SIGCHLD 子进程收工通知自 ADR-873 C4 起生效，ADR-878 C9 起携带内核打包 `siginfo`（最近一次子进程 pid/code/status）并精确选择未屏蔽且阻塞等待的父线程；真实 Stop/Continue 状态机自 ADR-876 C7、信号嵌套与 224 B v2 备用栈帧自 ADR-877 C8 起生效；Core 文件（ADR-879 C10）与完整 rt ABI（`rt_sigaction=101`/`rt_sigprocmask=102`/`rt_sigreturn=103`、`SA_SIGINFO` 三参数、`SA_RESTORER`、1040 B `rt_sigframe` 写 128 B `siginfo_t`+`ucontext_t`、Linux 同形 `SIG_BLOCK`/`SIG_UNBLOCK`/`SIG_SETMASK`）及用户态 `runtime::sigrt`/`sigprobe.elf` 已落地（ADR-880 C11）；标准信号仍合并、仅最近一条 siginfo，无实时信号队列 |
| 网络 | 33–37 原始收发/ARP、47 DNS、48–55 socket 族 | socket/bind/listen/connect/accept/send/recv/setsockopt/… | 缺 socket options（`setsockopt`/`getsockopt` 产品路径 0 命中）、缺 poll/select/epoll |
| 同步/事件 | 19 `OBJECT_WAIT`、85/86/87 pipe2/dup2/fcntl、92/93 `EVENT_CREATE`/`EVENT_WAIT`、90/91 `HANDLE_SEND`/`HANDLE_RECV`、81/82 `FW_LOAD`/`FW_CTL` | futex/ioctl/epoll/eventfd/timerfd/signalfd/mq_* | 缺 futex、ioctl、epoll（`event.rs:24` 注释明写「不做 epoll 级多路等待」） |
| 显示/表面 | 88/89/94–97 `SURFACE_*`/`DISPLAY_*`、44/45 `FB_*` | （无直接对应） | 自有 ABI 范围，不计缺口 |
| 音频 | 60/61 常量在，分派 `=> nosys()`（`kernel/src/sched/user.rs:6295-6296`），回 `E_NOSYS` | ALSA/ASoC | 号在功能不在（ADR-176 语义） |

### 2.2 进程、调度与信号

| 项 | Aurora 现状（实测） | Linux 对应 | 判定 |
|---|---|---|---|
| 调度策略 | per-CPU 轮转 + 唤醒位图优先（`sched/mod.rs:3674 pick_next`，ADR-764） | EEVDF/CFS、RT/DL | 无优先级、无份额/权重、无截止期 |
| SMP 负载均衡 | 无迁移：`pick_next` 只在自己 CPU 的 `MAX_TASKS` 格里选，且过滤 `tasks[slot].cpu() == cpu` | 负载均衡/迁移 | 任务粘在创建它的 CPU 上 |
| 槽位 | `MAX_TASKS=256`（`sched/mod.rs:38`）；`MAX_TASKS_TOTAL = 256×MAX_CPUS(8) = 2048`（`sched/mod.rs:45`、`arch/x86_64/cpu.rs:17`） | 动态分配、无固定 2048 上限 | 静态接缝 |
| 信号投递 | handler 表 / pending 位图 / 224 B v2 信号帧（TrapFrame 184 + 双魔数 + saved_active/saved_mask/frame_flags） / `sigreturn` 校验并恢复（ADR-877）；`deliver` 允许嵌套投递、非 `SA_NODEFER` 自动屏蔽当前信号；`SA_ONSTACK` 可切备用栈 | 信号队列、嵌套、sigaltstack、完整 sigframe | 嵌套与 `sigaltstack`（C8）、128 B `siginfo_t`/`ucontext_t` 用户栈投递与 `SA_RESTORER`/`SA_SIGINFO` 三参数 handler（C11）已落地；缺逐条信号队列 |
| 信号屏蔽字 | ADR-858 首片：`take_pending` 只在 `pending & !mask & !UNBLOCKABLE` 里取最低位；屏蔽位留在 pending，解除后再投（`sched/signal.rs`）；SIGKILL/SIGSTOP 位不看屏蔽字 | `rt_sigprocmask` 语义 | **已生效（本轮）** |
| 信号默认动作 | ADR-869 C1：`sched/sigdefault.rs` 五类 Linux 表；`raise` 对无 handler 信号分流（Ignore 计 `IGNORED`、Terminate/Core 入 pending、Stop 入 pending 待 `deliver` 停进 `Blocked(STOP_TOKEN)`），`deliver` 对 Terminate/Core 按 `128+signo` 终止当前任务并计 `DEFAULT_TERMINATED`；断管写统一 `raise(13)`；ADR-876 C7 真实 Stop/Continue 与 ADR-877 C8 嵌套/sigaltstack 已实现 | 默认动作表（终止/忽略/停/继续/核心转储） | 默认动作（含 Core 写 `/CORE.DMP` ELF64 `ET_CORE`）与作业控制最小状态机已落地（C1/C7/C8/C10） |
| 信号 kill 路径 | ADR-870 C2：`PROCESS_KILL=18`/`PROC_KILL_BY_PID=29` 对 `is_user` 任务统一 `signal::raise(9)` 并唤醒阻塞目标（`signal::raise` 调 `sched::wake_blocked_task`；`signal::kill_pending` + `block_current` 拒二次入睡），等待到 `Free`/槽换住户保持 18 号同步返回线程数，退出码 137；无 ring3 返回点的内部内核线程仍同步 `terminate_task_if`（带快照 id 防 ABA）；ADR-874 C5 起 `signal::take_kill_pending` 原子消费 9 号位，`deliver` 在 `active_of` 早退与普通 `take_pending` 前命中即 `park_fields(137)` 立即终止；ADR-878 C9 起删除约 3 秒 `hz*3` 超时兜底，用户线程只等自身从 ring3 返回点终止，不再摘等待链/强收存活用户线程 | kill/tgkill → 信号 | 已落地（C2+C5+C9）；无 tgkill/进程组信号；无墙钟兜底，若内核不变量破坏导致目标永不返回 ring3 则 18/29 持续等待（已写入 ADR-878 风险） |
| 信号中断与等待唤醒 | ADR-872 C3：`signal::interrupt_pending` 按 `mask & !UNBLOCKABLE` 判可投递 pending；`raise` 对任意可投递信号唤醒阻塞任务；`WaitOps::interrupted` 让 `wait_while`/`wait_while_until` 返回 `Interrupted`（优先级 Condition > Interrupted > TimedOut），`block_current` 用同一判据拒绝带可投递信号的入睡；`E_INTR = -19`（`u64::MAX-18`）用于 `EVENT_WAIT`、pipe 阻塞读写、17/19 进程等待；被屏蔽信号仍留 pending 不打断等待；ADR-875 C6 修 `sys_event_wait` 有限超时：私有 `event_wait_deadline` 复用既有 `wait_cycles`（唯一 `clock::hz()` 站点）向上取整换算成 TSC cycles 绝对截止点交 timer wheel（未标定仍立即回 0，极大超时溢出按 `u64::MAX` 无限等待） | `EINTR` / 可中断 sleep / 有限超时 | 已落地（C3+C6）；整链与其他特性档未跑 |
| SIGCHLD 收工通知 | ADR-873 C4：子进程最后一条线程退出（含 18 号 kill/正常收工）或空进程经 18 号终止时，`proc_thread_exited`/`proc_terminate_empty` 返回 `ChildExit{parent_pid,parent_gen,child_pid,exit_code}`，调度层锁外 `notify_child_exit` 校验 `proc_live` 后按评分选父线程（有 handler+未屏蔽+阻塞等待 0 > 有 handler+未屏蔽 1 > 有 handler 但被屏蔽 2 > 无 handler+未屏蔽 3 > 无 handler 且被屏蔽 4，同分最小 gi，排除 `Blocked(STOP_TOKEN)`），先写每任务 56 bit 打包 `siginfo`（`CLD_EXITED`/`CLD_KILLED`、子 pid、状态）再 `raise(17)`；无 handler 按 C1 默认 Ignore 消费计 `IGNORED`；17/19 既有等待语义不变 | `SIGCHLD` / 父进程收工通知 / `siginfo_t` | 已落地（C4+C9）；仅保留最近一次子进程记录、标准信号合并；128 B `siginfo` 自 C11/ADR-880 起写入用户 rt_sigframe |
| 信号槽状态 | ADR-869 C1：`spawn_inner`/`spawn_user_inner` 复用槽后 `clear_task`；`terminate_task` 与 `reap`（Done→Free）在 RUNQ 临界区置 Free 前 `clear_task` | 槽复用不继承死者 handler/pending/mask | 已收口（J 格覆盖 spawn 槽清、回收清与默认终止；`terminate_task` 直接收槽清无独立专项负样本） |
| 信号表接缝 | **已修（ADR-860，2026-12-26）**：`MAX_SIG_TASKS=96` 与容量基线条目删除；信号表改为启动期动态表（`BootTable`），容量 = `MAX_TASKS_TOTAL`=2048；ADR-877 C8 扩为 851,968 B / 208 页（备用栈与 per-signal flags），ADR-878 C9 追加每任务 `siginfo` 槽后为 **2,187,264 B / 534 页**（ADR-880 C11 扩 128 B siginfo 槽与 rt 扩展区后实测；C9 时为 868,352 B/212 页）；`t_signal_roundtrip` H 格覆盖 96/2047/越界 2048；ADR-861 将框架提升为 crate 根叶模块 `dyntable` | 按 task_struct 内嵌、随进程数动态 | 已收口（阶段 B 首片/B2 框架 + C8/C9 字段扩展）；容量上限仍 2048 |

### 2.3 内存管理

| 项 | Aurora 现状（实测） | Linux 对应 | 判定 |
|---|---|---|---|
| 物理页分配 | `phys_alloc_locked`（`memory/mm.rs`）全局扫描从低地址 `f=1<<order` 起逐帧看 `fi_refcnt(f+k) >= 1 || fi_cached(f+k)`，first-fit；order-0 优先命中每 CPU LIFO 缓存（`PCP_CAP=32`，ADR-864） | buddy + per-CPU pageset | 已有每 CPU order-0 缓存；order>0 与缓存未命中仍 O(物理页数) 线性扫，无 buddy/空闲链表/高水位批量回收 |
| 帧记账 | 逐帧 `FrameInfo` 引用计数 + 按 `ModuleId` 台账（`phys_alloc_locked` 内） | buddy + memcg 等 | 记账已有（比旧版强）；分配算法仍是线性扫 |
| 内核堆 | **已修（ADR-867，2026-12-27）**：`<= LARGE_MAX=2048` 仍 8 档 `CLASSES=[16..2048]`、`align<=16`；`> LARGE_MAX` 走同一 4 MiB 窗口的页粒度大槽，页对齐（`align<=PAGE`）、同页数自由表 `free_large[pages]` LIFO 复用、上限 `LARGE_ALLOC_MAX=4,190,208` B；超上限或 `align>PAGE` 仍 `None`+OOM | slab/slub + vmalloc + 页分配器大块 | 已收口阶段 B 边界；仍无跨页数合并/拆分、`align>PAGE`、超过 4 MiB 的单次分配、页缓存/vmalloc 语义 |
| VMO | `MAX_VMOS=16`、`MAX_VMO_PAGES=16`（`memory/vmo.rs:36-37`） | 匿名/文件映射按页动态 | 单 VMO 上限 64 KiB，全系统 16 个 |
| 地址空间 | `MAX_ADDR_SPACES=32768`、`MAX_AS_MAP_PAGES=16`（`memory/mm.rs:2527,2822`）；惰性区 `MAX_LAZY_REGIONS=4096`、`MAX_LAZY_PAGES=64`（`:3300-3301`） | VMA 树动态 | 每地址空间映射页表项静态 16 格 |
| 页缓存 | `PAGE_CACHE_MAX=24` 静态槽 + `used_at` LRU 淘汰（`filesystem/vfs_ro.rs:2551` 及邻近注释） | page cache 动态 + 回写 + 预读 | 有 LRU、有界 24 页；无脏页回写/预读（写路径走 AuroraFS 写缓冲，KNOWN-LIMITATIONS §4.1） |
| 高级特性 | `swap`/`THP`/`NUMA` 产品路径 0 命中 | swap/THP/NUMA | 无 |

### 2.4 VFS 与文件系统

| 项 | Aurora 现状（实测） | Linux 对应 | 判定 |
|---|---|---|---|
| FAT32 | 只读解析 + 覆盖写 / create / unlink / 原子 RMW（AGENTS 已交付清单） | vfat | 有 |
| AuroraFS | `/aurora` 只读挂载已交付；可写事务/写缓冲/fsync(98) 已交付；**提交点在 `close`**、`fs_open` 占位写覆盖、无并发挂载（KNOWN-LIMITATIONS §4.1，ADR-752 增 fsync 但不改默认语义） | 每次 write 即持久（或延迟写回） | 用户可见语义偏离，需新 ADR |
| 名字操作 | 内核入口只有 create/unlink（70/71）、append(80)；**无 rename/truncate/mkdir**（KNOWN-LIMITATIONS §4.1） | rename/mkdir/rmdir/truncate | 内核分派层缺号（host 层 `execute_rename`/`execute_truncate` 已有） |
| inode 元数据 | `InodeRecord { kind, path, path_len, data_lba, size_bytes }`（`crates/host-aurorafs/src/namespace.rs`） | mode/uid/gid/nlink/atime/mtime/ctime | 无权限位与属主、无时间戳 |
| 链接 | `symlink` / 硬链接：产品路径 0 命中 | symlink/link | 无 |
| 伪文件系统 | `procfs`/`tmpfs`/`devfs` 0 命中 | procfs/sysfs/tmpfs/devtmpfs | 无（信息查询走自有 syscall 27/28/46） |

### 2.5 网络栈

| 项 | Aurora 现状（实测） | Linux 对应 | 判定 |
|---|---|---|---|
| L2/L3 | virtio-net、ARP、IPv4/IPv6、DNS(47) | netdevice/邻居/路由 | 基本收发有 |
| 传输层 | TCP（ADR-199 起；重传队列 ADR-753：`RetxQueue<12>`、192 槽共享载荷池）、UDP | TCP/UDP | 重传队列已交付；多段在途的 cc 分支行为**缺承重判据**（KNOWN-LIMITATIONS §4.2） |
| 路由 | `\bFIB\b` 0 命中；无路由表 | FIB/策略路由 | 缺 |
| loopback | `loopback` 0 命中 | lo 设备 | 缺（本机回环无设备） |
| socket options | `setsockopt`/`getsockopt`/`SO_REUSE` 0 命中 | setsockopt/getsockopt | 缺 |
| 多路复用 | 无 poll/select/epoll；`capability/event.rs` 注释明写「不做 epoll 级多路等待（首期用轮询 + 有界退避）」 | epoll/io_uring | 缺 |
| 地址族 | `AF_INET=2`、`AF_INET6=10`；`SOCK_STREAM=1`、`SOCK_DGRAM=2`（`network/socket.rs`）；`AF_UNIX` 0 命中 | AF_UNIX/AF_PACKET/… | 缺 AF_UNIX |
| 防火墙 | 最小纯函数层 `host-fw`（`fw` 特性）+ 81/82 | netfilter/nftables | 有最小面 |
| 外部测试床 | packetdrill：REQ-501 `blocked-external`（发布清单） | packetdrill | 外部阻塞 |

### 2.6 同步与 IPC 基础设施

| 项 | Aurora 现状（实测） | Linux 对应 | 判定 |
|---|---|---|---|
| 内核锁 | `IrqSpinLock` + `LockRank`（`sync/mod.rs`） | spinlock/mutex/rwsem/RCU | 有锁与锁序门禁；`\brcu\b` 与 `mutex` 产品路径 0 命中（无 RCU、无互斥睡眠锁） |
| 等待队列 | **已修（ADR-863，2026-12-26）**：`MAX_WAIT_QUEUES=16`、`MAX_WAITERS=16` 与静态数组删除；启动期动态表 256 队列槽（`u8` 编号域）+ 2048 个每任务等待格（`2×AtomicU64`/任务），51,200 B = 13 页；`t_waitqueue` 容量格 qid=200 / 24 等待者 | wait_queue_head 动态 | 已收口（阶段 B 第三片）；单队列等待者受全局任务槽上界 2048 约束 |
| 管道 | `MAX_PIPES=16`（`capability/pipe.rs:6`），pipe2/dup2/fcntl 85/86/87（`pipe` 特性） | pipe/pipe2 | 有，静态 16 |
| 事件/句柄通道 | `MAX_EVENTS=64`、`MAX_HANDLE_CHANNELS=16`、`MAX_HANDLE_QUEUE=8`（`capability/`） | eventfd/pipe/socketpair | 有自有事件对象；无 socketpair、无 futex、无 ioctl |
| futex / ioctl | 产品路径 0 命中 | futex/ioctl | 缺（线程同步与驱动的通用入口都没有） |

### 2.7 安全模型

| 项 | Aurora 现状（实测） | Linux 对应 | 判定 |
|---|---|---|---|
| 凭据/能力 | 自有 credential + capability 句柄（38–41 `CRED_*`、8/9 `HANDLE_CLOSE`/`DUP`、`MAX_HANDLES=65536`（fs-open 16384）、`MAX_HANDLES_PER_PROC=1024`、`kernel/src/capability/`） | uid/gid + capabilities + fd 表 | 有自有能力模型；句柄表仍为全局表（AGENTS「仍开着的四个里程碑缺口」第 1 条） |
| 文件 DAC | 无 mode/uid/gid 字段、无 chmod/chown/setuid/setgid（产品路径 0 命中） | inode 权限 + LSM hook | 缺 |
| 沙箱/审计 | `seccomp` / `LSM` / `cgroup` 0 命中；审计无 | seccomp/LSM/audit/cgroup | 缺 |
| 启动验证 | 验签接启动路径但**只检测不拒启**（`KNOWN-LIMITATIONS.md` §2.1） | IMA/安全启动/签名强制 | 已知缺口，等 W5/ADR-011/W12 |
| 加固 | 无 KASLR（ADR-315 已采纳「决定不做」）；无栈保护（ADR-314 已采纳「暂不实施」）；W^X 与 SMEP/SMAP 已达成（`KNOWN-LIMITATIONS.md` §1.1–1.3） | KASLR、canary、W^X、SMEP/SMAP | 两项已裁决冻结；两项已达成 |

### 2.8 驱动与设备模型

| 项 | Aurora 现状（实测） | Linux 对应 | 判定 |
|---|---|---|---|
| 驱动文件 | 8 个：`ahci.rs`、`e1000.rs`、`fw_cfg.rs`、`hda.rs`、`mod.rs`、`nvme.rs`、`virtio.rs`、`xhci.rs`（`kernel/src/driver/`） | drivers/ 数百子系统 | 覆盖面窄 |
| 驱动注册 | `MAX_DRIVERS=8`（`driver/mod.rs:687`）；PCI `MAX_DEVICES=64`（`bus/pci.rs:10`）；ACPI `MAX_TABLES=48`、`MAX_CPUS=8`（`bus/acpi.rs:22,89`） | 总线-设备-驱动模型 + 热插拔 | 静态台账，无热插拔 |
| USB | 只有 xHCI 控制器探针与命令环切片（`xhci` 默认关，`xhci-slot` 默认关）；**无 USB 类驱动**（`usb` 命中 56 处在 `xhci.rs` 内） | USB core + HID/存储/串口类驱动 | 缺 |
| 音频 | `hda.rs` 控制器切片（`hda` 特性默认关，ADR-163）；60/61 syscall `nosys()` | ALSA/ASoC | 控制器切片有，音频 syscall 面没有 |
| 图形 | `display/gpu.rs` 是图形设备字节层（ADR-239）；显示/表面/帧缓冲有；无 GPU 驱动 | DRM/KMS | 缺 |
| IOMMU | `iommu` 仅 2 处命中（`bus/acpi.rs:7`、`driver/ahci.rs:1397`），未启用 | IOMMU/SMMU | 缺 |
| 电源管理 | ACPI reset/S5/DSDT `_S5` 终态探测已交付（ADR-301/306/309）；无 cpuidle、无运行时电源管理 | cpuidle/PM QoS/ACPI | 缺 |

### 2.9 内核基础设施

| 项 | Aurora 现状（实测） | Linux 对应 | 判定 |
|---|---|---|---|
| 内核线程/工作队列 | `workqueue` 0 命中；`kthread` 只在 `taskmon.rs` 2 处；无内核线程产品抽象 | kthread/workqueue/tasklet/softirq | 缺（后台工作今天靠任务上下文或探针） |
| RCU | 0 命中 | RCU | 缺 |
| 定时器 | `MAX_BOTTOM=32`（`MAX_TIMERS=128` 已删，ADR-861） | timer wheel + hrtimer | 动态 2048 槽（容量 = `MAX_TASKS_TOTAL`，`timer: 动态表 槽=2048 字节=49152 页=12`）；无 hrtimer（`hrtimer` 0 命中） |
| 时钟 | TSC/pvclock（`kvm-pvclock-probe` 已交付，ADR-304）、RTC 世纪/epoch 探测（ADR-307） | clocksource/clocksource watchdog/RTC | 基本时钟源有；无 timerfd/clock_gettime 族（自有 32 `CLOCK_UPTIME`） |
| 异步块 I/O | ADR-259 租约状态机 + 三驱动异步 + ring3 完成通知 broker（AGENTS 已交付） | blk-mq/io_uring | 代码侧闭环，真机未验证 |
| 模块加载 | `ebpf` 0 命中；无内核模块加载（`MAX_MODULES=64` 是 `resource/mod.rs` 的资源记账模块，不是可加载模块） | modules/kprobes/eBPF | 缺 |
| 崩溃捕获 | kdump 捕获内核与 vmcore（ADR-247）、串口 crash 留档 | kdump/kexec | 有（探测档） |

### 2.10 可观测性与测试面

| 项 | Aurora 现状（实测） | Linux 对应 | 判定 |
|---|---|---|---|
| 静态门禁 | `python tools/aurora.py check` **56/56 绿**（本轮 `build/rr-check2.txt`） | 自建（无对应） | 强项 |
| 内核用例 | handles 档 ktests **173/173**（本轮 `build/run-275421.log`） | kselftest/LTP | 有自有判据体系 |
| 判定链 | 判定表 126 行（AGENTS）/ 整链 `test` 含多档 QEMU | CI 矩阵 | 有；整链本轮未跑（见 §五） |
| 动态追踪 | 无 tracepoint / ftrace / perf / eBPF（`ebpf` 0 命中） | ftrace/perf/bpf | 缺 |
| 内存检测 | 无 KASAN/KFENCE（产品路径 0 命中） | KASAN/KFENCE | 缺 |
| syzkaller | ADR-762 已起草（描述文件/执行器/QEMU 驱动分期），executor 未落地 | syzkaller | 缺（依赖 Linux ABI） |

### 2.11 冻结项与外部阻塞（不投入排序）

| 项 | 状态 | 出处 |
|---|---|---|
| KASLR | 使用者裁定「暂不实施」 | ADR-315 §5；KNOWN-LIMITATIONS §1.1 |
| 栈保护 | 使用者裁定「暂不实施」 | ADR-314 §7；KNOWN-LIMITATIONS §1.2 |
| 生产拒启 | 等 W5 身份/槽位 + ADR-011 正式方案 + W12 生产钥匙 | KNOWN-LIMITATIONS §2.1；AGENTS 里程碑缺口第 2 条 |
| 真机 M7 | 51 条全「待测/未验证」（0/51 已测） | `docs/hardware/bringup.md`；KNOWN-LIMITATIONS §3.1 |
| packetdrill | REQ-501 `blocked-external` | 发布清单；KNOWN-LIMITATIONS §4.2 |
| AuroraFS「write 返回即持久」 | 需一份会改用户可见保证的新 ADR | KNOWN-LIMITATIONS §4.1 |
| 多段 MCFG | 只解析第一条（多主桥机器会被 `BadMcfgLength` 拒） | KNOWN-LIMITATIONS §3.2 |

---

## 三、补强路线（摘要；权威版本在 ADR-858）

1. **阶段 A（本轮）文档与首片**：本评估 + ADR-858 草案 + 信号屏蔽字接入投递路径（已验证：check 56/56、
   handles 档 173/173、变异 `run-275420` 在 F 格红、还原 `run-275421` 绿）。
2. **阶段 B（P0-2 + P1-1 表动态化）内存基座**：per-CPU 页帧缓存 + 大对象分配/内核堆扩展 + 动态表框架；
   先把信号表（96 → 随 `MAX_TASKS_TOTAL`）、定时器表、等待队列表换成动态/扩容；
   退出判据：分配器独立宿主单测 + 新负样本 + `capacity-baseline.toml` 双向对账绿 + ktests 过。
   **进展（ADR-860，阶段 B 首片）**：动态表框架（首版 `memory/dyntable.rs`，ADR-861 提升为 crate 根叶模块 `kernel/src/dyntable.rs`）+ 信号表去静态已完成
   （2048 槽、134 页，`MAX_SIG_TASKS` 与容量基线条目删除）。
   **进展（ADR-861，阶段 B 第二片 B2）**：`BootSlice<T>` 锁保护普通结构体槽视图 + 定时器表去静态已完成
   （2048 槽、49,152 B = 12 页，`MAX_TIMERS` 与容量基线条目删除，`t_timer` 容量格与变异证红）。
   **进展（ADR-863，阶段 B 第三片 B3）**：等待队列表去静态已完成（256 队列槽 + 2048 每任务等待格，51,200 B = 13 页，`MAX_WAIT_*` 与容量基线条目删除；`BootSlice::get` 只读共享视图；`t_waitqueue` 容量格 qid=200/24 等待者与两种变异证红）。
   **进展（ADR-864，阶段 B 第四片 B4）**：per-CPU order-0 页帧缓存已完成（`memory/pcp.rs` 纯 `FrameCache<32>` + `mm.rs` 的 `FI_CACHED`/缓存栈/扫描重试；`host-pcp` 8 条宿主测试；`t_alloc_free_returns_frames` 追加 `pcp_policy_check`；两种变异证红；无新锁/新 rank，`memory->arch` 棘轮保持 61）。
   **进展（ADR-866，阶段 B 第五片 B5）**：`BootTable`/`BootSlice` 独立宿主单测已完成（`crates/host-dyntable` 8 条，两条宿主测试变异证红并还原复绿；默认构建与 handles 档 173/173 复绿）。
   **进展（ADR-867，阶段 B 第六片 B6）**：大对象分配/内核堆扩展已完成（`memory/heap.rs` 同窗口页粒度大槽 + `free_large[pages]` 同页数复用 + `memory/large.rs` 纯策略 `slot_plan`/`align_up`；`crates/host-large` 8 条宿主测试与两条宿主变异；`t_heap_rejects_oversize` 边界改到 `LARGE_ALLOC_MAX+1`/`align>PAGE` 并验证 2049 B 成功/映射/复用/回基线，`t_heap_slots_are_mapped` 加 2049 B 类走大对象补映射；两条内核变异证红并还原复绿；handles 档 173/173 PASS(33)；unsafe 678→684）。
   阶段 B 六片（B1–B6）全部完成，退出判据已达成；整链 `test`、其它特性档、Miri/fuzz、多核并发大对象压力与真机仍未验证。
3. **阶段 C（P0-6 余项）信号与阻塞语义**：默认动作表、kill 走信号（`SIGKILL`/`SIGSTOP` 不可屏蔽/捕获）、
   `EINTR`、`SIGCHLD`/wait 语义。**改动 ADR-177 已定语义，先写 ADR 裁决。**
   **进展（ADR-869，阶段 C 第一片 C1）**：默认动作表（Linux 1..=32 五类）、9/19 不可捕获、SIGPIPE 统一走 `raise(13)`、
   任务槽复用/回收清信号状态已完成（`sched/sigdefault.rs` + `host-sigdefault` 8 条 + ktest G/I/J 扩展；两条宿主变异与四条内核变异证红并还原复绿；handles 档 173/173 PASS(33)；`check` 56/56）。
   **进展（ADR-870，阶段 C 第二片 C2）**：18/29 `kill` 对用户任务改走 `signal::raise(9)` 并唤醒阻塞目标（`sched::wake_blocked_task` + `signal::kill_pending` + `block_current` 拒睡），等待到 `Free`/槽换住户保持同步返回线程数，退出码 137、`default_terminated`/`user::kills` 各 +1；内部内核线程仍同步 `terminate_task_if`（带快照 id 防 ABA）；`WaitTok`/`this_cpu`/`now_cycles`/`kill_wait_budget` 归一化保持棘轮；三条最终源码变异证红并还原复绿；handles 档 173/173 PASS(33)，`check` 56/56。
   **进展（ADR-872，阶段 C 第三片 C3）**：`signal::interrupt_pending` + `WaitOps::interrupted` 把未屏蔽待处理信号接入阻塞唤醒与 `EINTR`：`wait_while`/`wait_while_until` 新增 `Interrupted` 结局（Condition > Interrupted > TimedOut），`block_current` 用 `wait_interrupted` 拒绝带可投递信号的入睡，`raise` 对任意可投递信号唤醒阻塞目标；ABI 末尾追加 `AbiError::Interrupted=19`（`E_INTR=u64::MAX-18`，不复用 `Denied` 的 -4），event wait/pipe 阻塞读写/17/19 进程等待接入；`sched->sync` 棘轮 36→34；t_signal_roundtrip K（含真实阻塞 event_wait 与 17/19 两支路）与 t_wait_timeout 场景3/4 覆盖，四条最终源码变异证红并还原复绿；handles 173/173、pipe 177/177、`check` 56/56。发现 `sys_event_wait` 有限超时用微秒 deadline 而 wheel 按 TSC cycles 比较的既有缺陷，未在本片修，如实记未决。
   **进展（ADR-873，阶段 C 第四片 C4）**：`SIGCHLD`(17) 子进程收工通知落地——`proc.rs` 把 `parent_pid` 改 `AtomicU16` 并新增 `parent_gen: AtomicU32`；`proc_thread_exited` 只在最后一条线程退出（`prev==1`）时返回 `(parent_pid,parent_gen)`，读取父身份先于发布 `SIG_TERMINATED`；`proc_finish_empty`/`proc_terminate_empty` 把父身份交给 18 号空进程分支；`sched/mod.rs` 新增锁外 `notify_child_exit`（`proc_live(pid,pgen)` 校验父槽世代，优先有 17 handler 的父线程否则活跃回退线程），四个收工出口（`terminate_task_checked`/`trampoline`/`finish_current`/`kill_current_code`）放掉 RUNQ 后通知；无 handler 按默认 Ignore 计数，17/19 既有等待语义不变；`sched->memory` 保持 265。t_signal_roundtrip L 段四格（handler 投递/多线程一次/空进程/世代拒）与四条最终源码变异证红并还原复绿；默认构建零警告 26,009,208 B；handles 173/173 PASS(33)、pipe 177/177 PASS(33)；`check` 56/56。
   **进展（ADR-874，阶段 C 第五片 C5）**：`signal::take_kill_pending(task)` 用 `fetch_and` 原子消费 9 号 pending 位且只摘 9 号位；`user::deliver` 在 `active_of` 不嵌套早退与普通 `take_pending` 之前先处理它，命中即 `note_default_terminated()` + `park_fields(..., exit_code(9)=137)` 返回 true，handler-active 时立即终止，不再依赖 18/29 的 3 秒超时兜底，也不因低号普通信号 pending 而先嵌套投递；普通信号不嵌套语义不变；t_signal_roundtrip M 段（M0 9 号位原子消费、M1 handler-active 立即终止三格）与两条最终源码变异证红并还原复绿；默认构建零警告 26,009,392 B；handles 173/173 PASS(33)、pipe 177/177 PASS(33)；`check` 56/56。
   **进展（ADR-875，阶段 C 第六片 C6）**：修复 C3 发现的 `sys_event_wait` 有限超时单位缺陷——复用既有 `wait_cycles`（唯一 `clock::hz()` 站点）向上取整换算 TSC cycles，新增私有 `event_wait_deadline(timeout_ms)` 加到 `tsc::now()` 后交既有 `wait_while_until` timer wheel；未标定回 `None` 仍立即返回 0，极大超时溢出按 `u64::MAX` 保持无限等待，`E_INTR`/`NoCapacity` 与 `Condition > Interrupted > TimedOut` 不变；t_signal_roundtrip K 段新增 K3（20ms 有限超时断言 elapsed≥预期周期、返回 0、timer 项无残留）与一条最终源码变异证红并还原复绿；默认构建零警告 26,009,416 B；handles 173/173 PASS(33)、pipe 177/177 PASS(33)；`check` 56/56。
   **进展（ADR-876/877/878，阶段 C 第七至九片 C7–C9）**：C7 真实作业控制最小信号层状态机（Stop 停进 `Blocked(STOP_TOKEN)`、SIGCONT 继续、停止/继续计数）；C8 信号嵌套与 `sigaltstack`（`SYS_SIGALTSTACK=100`、`SA_ONSTACK`/`SA_NODEFER`、224 B v2 帧 saved active/mask）；C9 `SIGCHLD` 每任务 56 bit 打包 `siginfo`（子 pid/退出码/`CLD_EXITED`/`CLD_KILLED`）、父线程五档评分精确选择（排除停止态）、删除 18/29 约 3 秒超时兜底并收紧 `sched->sync=32`/`sched->time=28`。
   **进展（ADR-879，阶段 C 第十片 C10）**：`Action::Core` 与 `Terminate` 区分——`user::deliver` 的 Core 臂在任务资源拆掉前调 `coredump::dump_current` 生成 ELF64 `ET_CORE`（`PT_NOTE` 五类 NT_PRSTATUS/NT_PRPSINFO/NT_AUXV/NT_FPREGSET/NT_FILE + 可读用户映射 `PT_LOAD`，固定缓冲、64 KiB 数据上限、锁外写盘），落盘 `/CORE.DMP`；写盘失败计 `failed` 任务仍按 `128+signo` 收工并产生 `CLD_DUMPED`（`CLD_DUMPED` 只看 Core 默认动作，不看写盘成败）；不新增 syscall 号。`core-probe` 2/2 通过且宿主独立 FAT32/ELF 解析 `check_core_image` 对账通过。
   **进展（ADR-880，阶段 C 第十一片 C11）**：保留 67/68/69/100，新增 Linux x86-64 同号 `rt_sigaction=101`、`rt_sigprocmask=102`、`rt_sigreturn=103`；128 B `siginfo` 存储升级为 seqlock 128 B 行并扩 rt 扩展区（`sa_mask`/`sa_restorer`/`rt_flags`/`rt_abi`），新增纯值模块 `sched/sigabi`（`host-sigcore` 独立宿主测试 + 布局断言）；`deliver_rt` 写 1040 B `rt_sigframe`（含 `ucontext` gregs/rflags/cs/ss/mask/FXSAVE）并以 `rdi=signo/rsi=siginfo/rdx=ucontext` 进入 handler，帧顶 `pretcode` 指向 `SA_RESTORER` trampoline；103 校验双魔数/sizes/offsets/restorer/MXCSR/规范地址后整份恢复（坏帧不部分恢复），旧 v2 帧仍由 68 恢复；102 实现 `SIG_BLOCK`/`SIG_UNBLOCK`/`SIG_SETMASK` 并剥 9/19，`SA_RESTART` 回 `-15`。`user/runtime/src/sigrt.rs` 提供结构与封装/ restorer，`user/sigprobe` 真实 ring3 ELF 四阶段与内核 3 条 `t_sig_rt_*` 及 SMP 4 核 `sig-stress-probe` 通过。
   **阶段 C 当前余项**：Core 文件真正生成（`Action::Core` 仍只终止不写 core，留给 C10）；完整 Linux 信号 ABI——128 B `siginfo_t`/`ucontext_t` 写用户栈、`SA_RESTORER`/`SA_SIGINFO` 三参数 handler、`SIG_BLOCK`/`SIG_UNBLOCK`、用户态信号调用入口（留给 C11）；`SIGCHLD` 仅保留最近一次记录、无逐条队列；18/29 无墙钟兜底后在「用户线程永不返回 ring3」的内核不变量故障下会持续等待（ADR-878 显式风险）；真实用户态作业控制入口/进程组/控制终端仍缺。
4. **阶段 D（P0-1，ADR-763）Linux ABI L0–L3**：personality 分派 + Linux 号表/翻译层 + 初始栈 auxv；
   `rename`/`truncate`/`mkdir` 等内核入口按 AGENTS「新增 syscall 号须先裁决」并入 Linux 号表（ADR 补记）。
5. **阶段 E（P0-3 + P0-5）内核线程、工作队列、事件**：kthread/workqueue/hrtimer + futex/epoll/ioctl。
6. **阶段 F（P0-4 + P1-3）VFS 元数据与权限**：`InodeRecord` 扩 mode/uid/gid（动 host-aurorafs 盘上格式，需新 ADR）、
   DAC、tmpfs/devfs/procfs、挂载表。
7. **阶段 G（P1/P2 展开）**：网络补全、设备模型、可观测性、syzkaller executor、P2 项。

每片纪律不变：小步、独立过门禁、配变异证红负样本、硬件/存储/网络/签名结论配第二台仪器；
不重写 `mm`/`sched`/`trap`；新增锁/unsafe/syscall 号/日志契约按 AGENTS 先裁决。

---

## 四、本轮复核的「未验证 / 没做」

- 本轮只跑 `check`（56/56）与 `--features handles` 单档 QEMU（PASS(33)，173/173）；**整链 `test`（126 行）未跑**，
  其余特性档（fs-open、fw、pipe、aurorafs 等）本轮未跑——按「一个会话只做一个任务」不扩跑。
- 真机、KVM/WHPX 加速档、真实掉电/更新中断均未验证（与既有文档一致）。
- `futex`/`ioctl`/`seccomp` 等「Linux 有而 Aurora 无」项以**关键字检索 + syscall 常量表**为证据，
  未逐项读 Linux 源码核对语义细节；属「差距识别」级证据，不是设计级证据。
- 2.2 节「无优先级/份额」依据是 `pick_next` 源码（纯轮转 + 唤醒位图）；未做调度时延/公平性的实测基线（推断：优先级缺失）。
- **2026-12-26 补记（阶段 B 首片 ADR-860）**：仅跑 `check`（56/56，`build/check-860-c.log`）与
  `--features handles` 单档（PASS(33)，ELF `169bc497737e…`，ktests 173/173，H 格全真，`build/run-275422.log`/`run-275424.log`）；
  变异 `slots()→min(96)` FAIL(35)、H 格 `96号=false 2047号=false 越界拒=true`、ktests 172/173（`build/run-275423.log`）；
  整链 `test`、其它特性档、Miri、fuzz、`BootTable` 独立宿主单测与多核信号并发压力仍未验证；阶段 B 余项未做。
- **2026-12-26 补记（阶段 B 第二片 ADR-861）**：默认档构建通过；`check` **56/56、退出 0**（`build/check-861-c.log`；中间 `check-861-b.log` 的 4 项红全部来自并行会话当时未落定的 `aui-store`/`BASELINE`，并行补齐后转绿）；
  handles 档 `PASS(33)`、ELF `f9a00de939b4…`、ktests 173/173、`timer: 动态表 槽=2048 字节=49152 页=12`、`容量=true`（`build/run-275425.log`）；
  变异（`add` 槽截到 128）`FAIL(35)`、`表满=false 容量=true`、t_timer 红（`build/run-275426.log`），还原复绿同 ELF（`build/run-275428.log`）；
  整链 `test`、其它特性档、Miri/fuzz、等待队列表去静态、per-CPU 页帧缓存、新分配器与 `BootTable`/`BootSlice` 宿主单测仍未验证/未做。
- **2026-12-26 补记（阶段 B 第三片 ADR-863）**：默认档构建通过；`check` **56/56、退出 0**（`build/check-863-c.log`）；
  handles 档 `PASS(33)`、ELF `32b5e0e3d4fd…`、ktests 173/173、`wait: 动态表 队列=256 等待者槽=2048 字节=51200 页=13`、`waitqueue 容量(ADR-863): qid=200 spawn=24 链上=24 唤醒=24 完成=24 残留=0 通过=true`（`build/run-275429.log`）；
  变异一（队列槽截回 16）`FAIL(35)`、`spawn=0 … 通过=false`（`build/run-275430.log`），变异二（单队列等待者截回 16）`FAIL(35)`、`spawn=24 链上=16 唤醒=16 … 通过=false`（`build/run-275431.log`），还原复绿同 ELF（`build/run-275432.log`）；
  整链 `test`、其它特性档、Miri/fuzz、多核并发等待队列压力、per-CPU 页帧缓存、新分配器与 `BootTable`/`BootSlice` 宿主单测仍未验证/未做。
- **2026-12-26 补记（阶段 B 第四片 ADR-864）**：默认档构建通过（`build/build-864-b.log`，内核 25,637,784 B）；`cargo test -p host-pcp --offline` **8 passed / 0 failed**（`build/test-host-pcp-b4-final.log`）；`check` **56/56、退出 0**（`build/check-864-b.log`，工作树含并行 `aui-calendar` 未提交改动）；
  handles 档 `PASS(33)`、ELF `9f03802cdfbd…`、ktests 173/173、`pcp(ADR-864): frame=0x216 释放后缓存=1 LIFO同帧=true 扫描跳过缓存=true 清空前缓存=2 清出=2 回基线=true 台账回基线=true`、`alloc/free: pcp=true`（`build/run-275438.log`，还原复跑 `build/run-275441.log` 同 ELF）；
  变异一（旁路缓存命中）`FAIL(35)`、`LIFO同帧=false`、`alloc/free: pcp=false`、`t_alloc_free_returns_frames` 红（`build/run-275439.log`）；变异二（连续帧扫描忽略缓存位）先让 `pcp(ADR-864)` 报 `扫描跳过缓存=false` 与 `t_alloc_free_returns_frames` 红，随后触发 `L4 integrity: DoubleFree base=0x216000 owner=16`，判定 `EXCEPTION(39)`（`build/run-275440.log`、`build/crash-271d9019a7be.log`）；
  整链 `test`、其它特性档、Miri/fuzz、多核并发分配压力、大对象分配/内核堆扩展与 `BootTable`/`BootSlice` 宿主单测仍未验证/未做。
- **2026-12-27 补记（阶段 B 第五片 ADR-866）**：新增 `crates/host-dyntable` 8 条宿主测试全过（`build/test-host-dyntable-b5.log`）；`adopt` 少清零 1 字节与 `plain` 放行 ZST 两条变异各 7 passed / 1 failed，还原复绿；默认构建通过（`build/build-866-b.log`）；handles 档 PASS(33)、ELF `9f03802cdfbd…`、ktests 173/173（`build/run-866-b.log` / `build/run-275442.log`）；整链 `test`、其它特性档、Miri/fuzz、大对象分配/内核堆扩展与多核并发压力仍未验证/未做。
- **2026-12-27 补记（阶段 B 第六片 ADR-867）**：新增 `crates/host-large` 8 条宿主测试全过（`build/test-host-large-b6.log`）；宿主变异（页数不再向上取整、放行 `align>PAGE`）分别 3 passed/5 failed 与 7 passed/1 failed，还原复绿；默认构建零警告、内核 25,671,048 B（`build/build-867-b.log`）；handles 档 PASS(33)、ELF `fffe4100590e…`、ktests 173/173，`heap large(ADR-867): mapped=true readback=true reused=true window_used 2048 -> 8192 live_bytes 128 -> 4224 -> 128 live_count 1 -> 2 -> 1`、`heap oversize: got=true oom 0 -> 1; large_align_got=true oom 1 -> 2`、`heap slots: 160 held`（`build/run-867-b.log` / `build/run-275445.log`，还原复跑 `build/run-867-after-b.log` / `build/run-275448.log` 同 ELF）；内核变异一（旁路自由表复用）FAIL(35)、`reused=false`、ktests 172/173（`build/run-867-mut1-b.log` / `build/run-275446.log`）；内核变异二（补映射 `<` 改 `==`）FAIL(35)、`heap slot … lands on unmapped page`、ktests 172/173（`build/run-867-mut2-b.log` / `build/run-275447.log`）；独立 worktree `check` 56/56（`build/check-867-b6-worktree.log`）。整链 `test`、其它特性档、Miri/fuzz、多核并发大对象压力与真机仍未验证/未做；阶段 B 六片全部完成。
- **2026-12-27 补记（阶段 C 第一片 ADR-869）**：新增 `crates/host-sigdefault` 8 条宿主测试全过（`build/test-host-sigdefault-c1-final.log`）；宿主变异（CHLD 移出 Ignore 表、`is_uncatchable` 漏 SIGSTOP）分别 3 passed/5 failed 与 7 passed/1 failed，还原复绿（`build/test-host-sigdefault-mut1.log`/`mut2.log`/`after.log`）；默认构建零警告、内核 25,686,688 B（`build/build-869-final.log`）；handles 档 PASS(33)、ELF `fc71ae07f4cf…`、ktests 173/173，`signal: ... G(KILL拒=true STOP拒=true 待处理=true) ... I(CHLD忽略=true STOP丢弃=true TERM待处理=true) J(槽清=true 回收清=true 默认终止=true) ⇒ true`（`build/run-869-after2.log` / 串口 `build/run-013.log`）；四条内核变异（`is_uncatchable` 改 false、默认终止不调 `park_fields`、reap 不清、spawn_user 不清）均 FAIL(35) 且 ktests 172/173，分别 J 格 `回收清=false` 或 `槽清=false` 或 `默认终止=false`（`build/run-869-mut1c.log`/`mut2c.log`/`mut3.log`/`mut4.log`，串口 `build/run-008.log`/`run-012.log`/`run-010.log`/`run-011.log`）；`check` **56/56、退出 0**（`build/check-869-c1.log`）；整链 `test`、其它特性档、Miri/fuzz、多核压力与真机仍未验证；阶段 C 余项（kill 走信号、EINTR、SIGCHLD/wait、作业控制、嵌套、Core）未做。

- **2026-12-27 补记（阶段 C 第二片 ADR-870）**：18/29 `kill` 对用户任务改走 `signal::raise(9)` 并唤醒阻塞目标（`raise` 9 号调 `sched::wake_blocked_task`；`signal::kill_pending` + `block_current` 拒二次入睡），`kill_process_threads` 等待到 `Free`/槽换住户保持 18 号「真收掉线程数」同步 ABI 与退出码 137，`default_terminated` 与 `user::kills` 各 +1；无 ring3 返回点的内部内核线程仍同步 `terminate_task_if`（带快照 id 防 ABA），约 3 秒超时按快照 token 摘等待链兜底；`WaitTok`/`this_cpu`/`now_cycles`/`kill_wait_budget` 归一化保持 `sched->arch=553`、`sched->sync=36`、`sched->time=29`。默认构建零警告、内核 25,690,952 B（`build/build-870-ratchet.log`）；handles 档 PASS(33)、ELF `0ec40d240be3…`、32,781,800 B、ktests 173/173，`prockill: ... 用户信号=true 阻塞唤醒=true 退出137=true 默认终止=true 用户终止=true 用户清理=true`，`signal: ... G(KILL拒=true STOP拒=true 待处理=true 阻塞拒=true) ... ⇒ true`（`build/run-870-final3.log` / 串口 `build/run-026.log`）；三条最终源码变异（`if !is_user(gi)` 改 `if true`、去掉 `raise` 9 号唤醒、去掉 `block_current` 的 `kill_pending` 检查）均 FAIL(35) 且 ktests 172/173，分别/依次抓到 `prockill ... 退出137=false 默认终止=false`、`prockill ... 退出137=false 默认终止=false`、`signal ... 阻塞拒=false`（`build/run-870f-m1.log`/`run-870f-m2.log`/`run-870f-m3.log`，串口 `build/run-023.log`/`run-024.log`/`run-025.log`）；`check` **56/56、退出 0**（`build/check-870.log`）；handler-active 时 SIGKILL 仍走 3 秒超时兜底（退出码 1）未实现；整链 `test`、其它特性档、Miri/fuzz、多核压力、真机未验证；阶段 C 余项（`EINTR`、`SIGCHLD`/wait、作业控制、嵌套/`sigaltstack`、Core）未做；AOCI 索引未更新（AOCI MCP 不可用）。

- **2026-12-27 补记（阶段 C 第三片 ADR-872）**：未屏蔽待处理信号现在会唤醒阻塞等待并返回 `EINTR`（ABI 新码 -19 = `u64::MAX-18`，不复用 `Denied` 的 -4）：新增 `signal::interrupt_pending(task)`（只读、按 `mask & !UNBLOCKABLE` 过滤），`raise` 对任意可投递信号调 `sched::wake_blocked_task`；`sync::WaitError/WaitOutcome` 追加 `Interrupted`，`WaitOps` 追加 `interrupted` 字段，`wait_while`/`wait_while_until` 条件优先、其次中断、最后超时；`block_current` 改用 `wait_interrupted` 拒绝带可投递信号的入睡（覆盖入队前/阻塞后/醒来后再睡三条时间线）；`sys_event_wait`、pipe 阻塞读写、17/19 进程等待接入 `E_INTR`。默认构建零警告、内核 25,729,976 B（`build/build-872-default-final4.log`）；handles 档 PASS(33)、ELF `2ff20ca8729e…`、32,844,880 B、ktests 173/173，`signal: ... K(屏蔽遮挡=true event中断=true 码-19=true wait中断=true) ... ⇒ true`、`wait 时限(P6b): ... 场景3=Err(Interrupted) took=true 场景4=false elapsed=298699 took=true ⇒ true`（`build/run-872-handles-final2.log` / 串口 `build/run-038.log`）；pipe 档 PASS(33)、ELF `5745bbb2ce8c…`、ktests 177/177（`build/run-872-pipe2.log` / 串口 `build/run-031.log`）；四条最终源码变异（去掉 raise 唤醒、去掉 wait_while_until 的 Interrupted 分支、去掉 wait_while 的 Interrupted 分支、`wait_interrupted_now` 恒假）均 FAIL(35)，还原复绿；`check` **56/56、退出 0**（`build/check-872-final.log`）；`sched->sync` 棘轮 36→34。发现既有疑似缺陷：`sys_event_wait` 用 `time::timer::now_us()` 微秒 deadline，而 `wait_while_until` 的 timer wheel 按 TSC cycles 比较，有限超时可能提前到期返回 0；本片未修，已记 ADR-872 未决。阶段 C 余项（`SIGCHLD`/wait、真实作业控制、信号嵌套/`sigaltstack`、Core 文件、handler-active SIGKILL）仍未做；整链 `test`、其它特性档、Miri/fuzz、多核压力、真机未验证；AOCI 索引未更新（AOCI MCP 不可用）。

- **2026-12-27 补记（阶段 C 第四片 ADR-873）**：`SIGCHLD`(17) 子进程收工通知落地——子进程最后一条线程退出（含 18 号 kill 与正常收工）或空进程经 18 号终止时，`proc_thread_exited`/`proc_terminate_empty` 返回 `(parent_pid,parent_gen)`，调度层放掉 RUNQ 后经 `notify_child_exit` 按 `proc_live(pid,pgen)` 校验父槽世代并向父进程线程 `raise(17)`（优先注册了 17 handler 的线程，否则第一个活跃线程）；无 handler 按 C1 默认 Ignore 计数，有 handler 进入 pending 走既有投递；17/19 既有等待语义不变；`sched->memory` 保持 265。默认构建零警告 26,009,208 B（`build/build-873-default-final.log`）；handles 档 PASS(33)、ELF `f8b82b3c424b…`、33,179,072 B、ktests 173/173，`signal: ... L(handler投递=true 多线程一次=true 空进程=true 世代拒=true) ... ⇒ true`（`build/run-873-handles-final.log` / 串口 `build/run-045.log`）；pipe 档 PASS(33)、ELF `4447bcd2fdac…`、33,513,848 B、ktests 177/177（`build/run-873-pipe.log` / 串口 `build/run-046.log`）；四条最终源码变异（去掉 terminate 通知、去掉父世代校验、每条线程都返回父身份、去掉空进程通知）均 FAIL(35)，M1 抓 `L(handler投递=false 多线程一次=false 空进程=true 世代拒=true)`、M2 抓 `世代拒=false`、M3 抓 `多线程一次=false`、M4 抓 `空进程=false`，还原复绿（`build/run-873-m1.log`..`m4.log` / 串口 `build/run-040.log`/`run-041.log`/`run-043.log`/`run-044.log`）；`check` **56/56、退出 0**（`build/check-873-final.log`）。阶段 C 余项（真实作业控制、信号嵌套/`sigaltstack`、Core 文件、handler-active SIGKILL、SIGCHLD siginfo/子 pid/退出码）仍未做；整链 `test`、其它特性档、Miri/fuzz、多核压力、真机未验证；AOCI 索引未更新（AOCI MCP 不可用）。

- **2026-12-27 补记（阶段 C 第五片 ADR-874）**：handler-active 时 `SIGKILL` 立即终止落地——`signal::take_kill_pending(task)` 用 `fetch_and` 原子消费 9 号 pending 位且只摘 9 号位；`user::deliver` 在 `task` 边界检查后、`active_of` 早退与普通 `take_pending` 之前先调它，命中即 `note_default_terminated()` + `park_fields(..., exit_code(9)=137)` 返回 true；普通信号不嵌套与 18/29 既有 ABI/超时兜底保留不变；`sched->memory` 保持 265、unsafe 总数 684、无新 syscall/错误码/锁/rank。默认构建零警告 26,009,392 B（`build/build-874-default-final.log`）；handles 档 PASS(33)、ELF `5ae4cca6082e…`、33,198,880 B、ktests 173/173，`signal: ... L(...) J(槽清=true 回收清=true 默认终止=true) M(9号位=true handler活=true 终止=true 不投递=true) ⇒ true`（`build/run-874-handles-final.log` / 串口 `build/run-050.log`）；pipe 档 PASS(33)、ELF `30b798dbefc4…`、33,529,664 B、ktests 177/177（`build/run-874-pipe.log` / 串口 `build/run-051.log`）；两条最终源码变异（9 号放回 `active_of` 早退之后、`take_kill_pending` 只读不消费）均 FAIL(35) 且 ktests 172/173，M1 抓 `M(9号位=true handler活=false 终止=false 不投递=true)`、M2 抓 `M(9号位=false handler活=false 终止=true 不投递=true)`，还原复绿（`build/run-874-m1.log`/`run-874-m2.log` / 串口 `build/run-048.log`/`run-049.log`）；`check` **56/56、退出 0**（`build/check-874-final.log`）。阶段 C 余项（真实作业控制、信号嵌套/`sigaltstack`、Core 文件、SIGCHLD siginfo/子 pid/退出码、多线程父进程目标线程近似选择、`sys_event_wait` 有限超时单位缺陷）仍未做；整链 `test`、其它特性档、Miri/fuzz、多核压力、真机未验证；AOCI 索引未更新（AOCI MCP 不可用）。

- **2026-12-27 补记（阶段 C 第六片 ADR-875）**：C3 发现的 `sys_event_wait` 有限超时微秒/周期单位缺陷已修——`sched/user.rs` 复用既有 `wait_cycles`（唯一 `clock::hz()` 站点，`u128` 定点向上取整/饱和），新增私有 `event_wait_deadline(timeout_ms)` 加到 `tsc::now()` 后交既有 `wait_while_until` timer wheel；未标定回 `None` 仍立即返回 0，极大超时溢出按 `u64::MAX` 保持无限等待，`timeout_ms=0` 快路径、`E_INTR`/`NoCapacity` 与 `Condition > Interrupted > TimedOut` 不变；不改 `time::timer`、`sync`、timer wheel、`clock.rs` 或 public API。`t_signal_roundtrip` K 段新增 K3：`SYS_EVENT_WAIT(timeout=20)` 在 `apic::with_interrupts` 内阻塞，断言 `hz!=0`、返回 0、elapsed≥`ceil(20ms·hz)` cycles、timer wheel 待处理数前后不变，日志 K 段新增 `有限超时=...(...us)`。默认构建零警告 26,009,416 B（`build/build-875-default-final.log`）；handles 档 PASS(33)、ELF `8c84f9e318d7…`、33,209,488 B、ktests 173/173，`signal: ... K(... 有限超时=true(26102us)) ... ⇒ true`（`build/run-875-handles-final.log` / 串口 `build/run-065.log`）；pipe 档 PASS(33)、ELF `23644e682c3c…`、33,544,368 B、ktests 177/177，`有限超时=true(25836us)`（`build/run-875-pipe.log` / 串口 `build/run-066.log`）；最终源码变异 M1 把 deadline 基准改回 `time::timer::now_us()` 微秒口径，FAIL(35)、ktests 172/173、`有限超时=false(128us)`，还原复绿（`build/run-875-m1.log` / 串口 `build/run-064.log`）；`check` **56/56、退出 0**（`build/check-875-final.log`）。阶段 C 余项（真实作业控制、信号嵌套/`sigaltstack`、Core 文件、SIGCHLD siginfo/子 pid/退出码、多线程父进程目标线程近似选择、18/29 超时兜底）仍未做；未标定降级路径与等待精度上界未验证；整链 `test`、其它特性档、Miri/fuzz、多核压力、真机未验证；AOCI 索引未更新（AOCI MCP 不可用）。

- **2026-12-27 补记（阶段 C 第七片 ADR-876）**：真实作业控制最小信号层状态机落地——默认 Stop（19/20/21/22）不再 `DROPPED`：`signal::raise` 将其置 pending，新增 `STOP_MASK`/`clear_stop_pending`；`user::deliver` 在 ring3 返回点消费后调 `sched::stop_current()` 把任务停进 `Blocked(STOP_TOKEN)`（`STOP_QID=u8::MAX-2=253`，与 `TIMER_QID=255`/`TASK_QID=254` 同属保留高号 token，不建真实等待队列、不新增 `TaskState` 分支、不走会在有 pending 信号时拒睡的 `block_current`）；`sched::is_stopped` 精确匹配 `Blocked(STOP_TOKEN)`，`sched::continue_stopped` 用 `wake_task(..., STOP_TOKEN)` 只解锁停止态。`signal::raise` 对 `SIGCONT`(18) 先清 pending Stop 位并 `continue_stopped`（清位或真唤醒则 `CONTINUED`+1），无 handler 的默认 Continue 返回 false 不挂 18 号 pending，有 handler 则继续语义后再把 18 号位交 handler；新增 `STOPPED`/`CONTINUED` 计数及 `stopped()/continued()/note_stopped()/note_continued()` 并纳入 `reset_counters()`。停止态目标的通用 `wake_blocked_task` 只允许无 handler 默认致命动作（Terminate/Core，含 SIGKILL）触发，普通可捕获信号与 Stop 只挂 pending 不误唤醒；`deliver` 的 Stop 分支成功 `note_stopped()` 返回 true、失败 `note_dropped()` 返回 false，Continue 分支 `note_continued()` 返回 false。`docs/architecture/module-interfaces.toml` public_api 新增 `signal::stopped/continued/note_stopped/note_continued` 与 `sched::stop_current/is_stopped/continue_stopped` 共 7 项；零新 syscall/错误码/锁/rank/unsafe（总数保持 684），`sched->memory=265`、`sched->time=29`、`sched->arch=553`、`sched->sync=34` 不变。`t_signal_roundtrip` I 段改为 `STOP待处理` 断言（不要求 `DROPPED`），新增 N 段（不增 ktest 行）：N1 默认 Stop 进 pending 且不涨 `dropped`；N2 `SIGCONT` 清待处理 Stop 位并计 `continued`；N3 `sigstop_worker` 自己 `raise(19)` 经 `deliver` 停进 `Blocked(STOP_TOKEN)`，父任务看到 `is_stopped(w)` 与 `STAGE==2`（10 秒预算）确认 `stopped()+1`、停住时无 pending，随后 `raise(w,18)` 返回 false、目标立刻 `Runnable|Running` 且 `!is_stopped`、`continued()+1`，等工人恢复跑完到 `Stage3` 并 `Done|Free` 后 `drain_reap()`；日志新增 `N(停止待处理=... 继续清=... 真停=... 真续=...)` 纳入 `ok`。默认构建零警告 26,017,560 B（`build/build-876-default-final.log`）；handles 档 PASS(33)、ELF `5bfaf4b5370982c9b61c0fc10a6b5275ca1a5f13d0f022d8d7190aca4873cec9`、33,235,728 B、耗时 23.4s、ktests 173/173，`signal: ... I(CHLD忽略=true STOP待处理=true TERM待处理=true) ... M(...) N(停止待处理=true 继续清=true 真停=true 真续=true) ⇒ true`（`build/run-876-handles-final.log` / 串口 `build/run-074.log`）；pipe 档 PASS(33)、ELF `ce7c1c7680391189b37d33ea0bdcc4aca0941d7c600c53351978474ffcb2a467`、33,574,608 B、耗时 23.2s、ktests 177/177，N 四格全 true（`build/run-876-pipe-final.log` / 串口 `build/run-075.log`）；三条最终源码变异：M1 `deliver` Stop 分支改回 `note_dropped()` 返回 false（`sched/user.rs`）ELF `01d62ac1f90af79f8c8e70a0d4f326fe481fdae9d7728d05ffe0fbae8507e843`、FAIL(35)、ktests 172/173、`N(停止待处理=true 继续清=true 真停=false 真续=false)`（`build/run-876-m1-final.log` / `run-077.log`）；M2 `raise` 默认 Stop 改回 `DROPPED` 不入 pending（`sched/signal.rs`）ELF `dff30d115655baf7953b3535060c3e1823a2d57228f7c587e785161092744ef2`、FAIL(35)、ktests 172/173、`STOP待处理=false` 与 `N(停止待处理=false 继续清=false 真停=false 真续=false)`（`build/run-876-m2-final.log` / `run-078.log`）；M3 `continue_stopped` 恒 false 不唤醒（`sched/mod.rs`）ELF `e31137dddb4603e11bc0c15476bacc86992a55dc0be13ea22adbfc435e63e3e4`、FAIL(35)、ktests 172/173、`N(... 真停=true 真续=false)`（`build/run-876-m3-final.log` / `run-076.log`）；逐字节还原并刷新 mtime 重跑 handles/pipe 复绿（handles 同 ELF `5bfaf4b53709…`）；还原后首次 handles 跑同 ELF 遇到启动早期 `clock: calibration refused: MissedTicks`（`t_q2_workload_slots` 早挂级联，工具预算内未退出），同 ELF 重跑 PASS(33)，按环境形状记「不归因」；`check` **56/56、退出 0**（`build/check-876-final.log`）。阶段 C 仍余：信号嵌套/`sigaltstack`、Core 文件（`Action::Core` 仍按终止不写 core）、`SIGCHLD` siginfo/子 pid/退出码及多线程父进程目标线程近似选择、18/29 约 3 秒超时兜底保留给无法返回 ring3 的异常路径；真实作业控制仅任务粒度信号层状态机，无用户态 `kill(pid,sig)` 入口、无线程组/进程组/控制终端/WUNTRACED/CONTINUED 等待语义；停止态目标被默认致命动作唤醒后用户任务仍需下一次 ring3 返回点才终止、内部内核工人不走 `deliver`；TSTP/TTIN/TTOU 屏蔽与低位优先投递顺序未逐项对账；整链 `test` 126 行、其它特性档、Miri/fuzz、多核并发 Stop/Continue/SIGKILL 竞争压力、真实 ring3 异常出口 Stop 冒烟、真机 M7 未验证；AOCI 索引未更新（AOCI MCP 不可用）。

- **2026-12-27 补记（阶段 C 第八片 ADR-877）**：信号嵌套与 `sigaltstack` ABI/栈切换最小实现落地——新增 `SYS_SIGALTSTACK=100`（Linux x86-64 24 B `stack_t`：`ss_sp@0 u64`、`ss_flags@8 u32`、填充 12..16、`ss_size@16 u64`；`SS_ONSTACK=1`/`SS_DISABLE=2`/`MINSIGSTKSZ=2048`；78/79 按 ADR-263 保持空闲，99 仍是 `SYS_NOT_A_NUMBER` 哨兵）；启用要求 `sp!=0`、`size>=2048`、`sp+size` 不溢出，禁用忽略 sp/size，其它 flags 回 `-1`，当前 rsp 在备用栈内时任何修改回 `-1`，先校验请求、再写 `old_ss`、最后应用，坏指针回 `-2` 且不改配置。`sigaction` flags 只收 `SA_ONSTACK=0x0800_0000`/`SA_NODEFER=0x4000_0000`（其余含旧 `1` 回 `-15`），新增 `sigaction_ex/flags_of` 并保留 `sigaction` 兼容入口，handler==0 清 flags。信号表扩为 4 个 `cap×u32` 头（`pending/active/mask/alt_flags`）+ `sig_flags` `cap×NSIG×u32` + `alt_sp`/`alt_size` 各 `cap×u64` + handlers `cap×NSIG×u64`（cap=2048 时 851,968 B/208 页），`clear_task` 全清（修正 `sig_flags` 偏移误用 `alt_sp_off` 的真实缺陷）。信号帧由 192 B v1 升级为 224 B v2（TrapFrame 184 + `SIG_MAGIC` 8 + `SIG_META_MAGIC` 8 + saved_active 8 + saved_mask 8 + frame_flags 8）；`deliver` 去掉 `active_of != 0` 早退允许嵌套，每层帧内嵌保存 active/mask，非 `SA_NODEFER` 投递自动屏蔽当前信号；`sys_sigreturn` 校验双魔数、`saved_active`/`saved_mask` 范围与 `frame_flags` 非法位后恢复 TrapFrame/active/mask，旧 192 B 帧被拒；`SA_ONSTACK` 且备用栈启用且当前 rsp 不在备用栈内时把 224 B 帧压到 `align_down_16(alt_sp+alt_size)` 以下且不低于 `alt_sp`，否则/已在备用栈上沿普通栈向下回退。`t_signal_roundtrip` 顶部映射备用栈第二页（`stack_va+2*PAGE`，避开普通栈顶/区间重合），新增 O 段六组（不增 ktest 行）：O1 ABI/错误格、O2 flags、O3 备用栈投递/on-stack 拒绝改栈/sigreturn、O4 嵌套 active/mask 与 NODEFER、O5 禁用回退与 `clear_task`、O6 v2 帧负样本（旧 192 B 帧、错元数据魔数、越界 saved_active/saved_mask、非法 frame_flags 均回 `E_INVALID` 且 frame/active/mask 不变、sigreturn 计数不涨）；日志新增 `O(ABI=... flags=... 备用栈=... 嵌套=... NODEFER=... 关闭回退=... 帧拒=...)` 并纳入 `ok`。`docs/architecture/module-interfaces.toml` 登记 9 个 `signal::*` 新符号与 `user::sigaltstack_calls`；`tools/syzkaller/aurora_numbers.txt` 重生成 97 条（新增 `SYS_SIGALTSTACK 100`）；AUI 方案文档 syscall 总数 96→97；`sched->memory=265`、`sched->time=29`、`sched->arch=553`、`sched->sync=34` 不变，零新锁/rank/unsafe。默认构建零警告、内核 26,065,536 B（`build/build-877-default-final.log`）；handles 档 PASS(33)、ELF `92ceea9eba2a0fed85bbbb3c8c64d5781ce77d86a462e4b3268771483c88943a`、33,283,720 B、21.9s、ktests 173/173，O 七格全 true（`build/run-877-handles-final.log` / 串口 `build/run-092.log`）；pipe 档 PASS(33)、ELF `1f0df7361e7e510b71a804952f2d2e1e43d0b205a4319e803ec5d8235a562836`、33,622,448 B、22.6s、ktests 177/177（`build/run-877-pipe-final.log` / 串口 `build/run-093.log`）；四条最终源码变异（禁用备用栈选择、`sigreturn` 不恢复 saved_active、自动屏蔽条件取反、去掉 on-stack 守卫）均 FAIL(35)、ktests 172/173，还原并刷新 mtime 后复绿（`build/run-877-m1-alt-select.log`/`run-877-m2-active-restore.log`/`run-877-m3-auto-mask.log`/`run-877-m4-onstack-guard.log` / 串口 `build/run-086.log`..`run-089.log`）；开发中还修正了 ktest 备用栈页与普通栈顶重合、O2 调用计数 +5→+4 两处测试问题；`check` **56/56、退出 0**（`build/check-877-final.log`）。阶段 C 仍余：Core 文件（`Action::Core` 仍只终止不写 core）、`SIGCHLD` siginfo/子 pid/退出码及多线程父进程目标线程近似选择、18/29 约 3 秒超时兜底保留给无法返回 ring3 的异常路径；信号族仅最小 `sigaltstack` ABI 与嵌套栈切换，无完整 `siginfo_t`/`ucontext_t`/`SA_RESTORER`/`SA_SIGINFO`、`SIG_BLOCK`/`SIG_UNBLOCK` 与用户态调用入口；作业控制仍仅任务粒度信号层状态机、无用户态 `kill(pid,sig)`/进程组/控制终端；整链 `test` 126 行、其它特性档、Miri/fuzz、多核并发信号/嵌套压力、真机 M7 未验证；AOCI 索引未更新（AOCI MCP 不可用）。
- **2026-12-27 补记（阶段 C 第九片 ADR-878）**：`SIGCHLD` siginfo/子 pid/退出码、多线程父进程精确选择与删除 18/29 约 3 秒超时兜底落地。`signal.rs` 新增 `SigInfo`（128 B 值表示，Linux x86-64 偏移 `si_signo@0`/`si_code@8`/`si_pid@16`/`si_status@24`，`to_bytes()` 小端输出）、`SI_USER/SI_KERNEL/CLD_EXITED/CLD_KILLED/CLD_DUMPED/SIGINFO_BYTES`，每任务追加一个 56 bit 打包 `AtomicU64` 的 `siginfo` 槽（标准信号合并只保留最近一次退出；`<=127` 记 `CLD_EXITED+status`，`128+signo` 记 `CLD_KILLED+signo`），信号表 2048 槽由 851,968 B/208 页扩为 **868,352 B/212 页**；`clear_task` 清 siginfo 槽。`proc.rs` 新增 `ChildExit{parent_pid,parent_gen,child_pid,exit_code}`，`proc_thread_exited`/`proc_terminate_empty`/`proc_finish_empty` 返回父通知。`sched/mod.rs::notify_child_exit` 按五档评分（有 handler+未屏蔽+阻塞等待 0 > 有 handler+未屏蔽 1 > 有 handler 但被屏蔽 2 > 无 handler+未屏蔽 3 > 无 handler 且被屏蔽 4）选最小任务号，排除 `Blocked(STOP_TOKEN)`，先 `stash_child_exit` 再 `raise(17)`；`kill_process_threads` 删除 `kill_wait_budget`/pend 快照数组与 3 秒超时后的 token 摘链+`terminate_task_if` 兜底，用户线程 `raise(9)` 后只在调度器驱动循环里等待目标自行从 ring3 返回点终止，内核线程仍同步 `terminate_task_if`。`t_signal_roundtrip` 新增 P 段（P1 `for_child(7,137)` 字节偏移；P2 同父 `w_masked`/`w_wait`/`w_run` 三线程 + 子进程退出码 42，断言只有未屏蔽且阻塞等待的 `w_wait` 收到 pending 且 siginfo 字段正确），不增 ktest 行。`module-interfaces.toml` 登记 `signal::SI_USER/SI_KERNEL/CLD_EXITED/CLD_KILLED/CLD_DUMPED/SIGINFO_BYTES/SigInfo/stash_siginfo/stash_child_exit/stored_siginfo/take_siginfo/pending_of` 与 `proc::ChildExit`，棘轮 `sched->sync` 34→32、`sched->time` 29→28。默认构建零警告、内核 26,084,968 B（`build/build-878-default-final.log`）；handles 档 PASS(33)、ELF `0caf2a39d6a0a3c91a6a546aa39e9d97217daeedfc228610e3e4e82ef29ea056`、33,357,248 B、22.0s、ktests 173/173，`P(布局=true SIGCHLD记录/精确选中=true 清理=true)`（`build/run-878-handles-final.log` / 串口 `build/run-097.log`）；pipe 档 PASS(33)、ELF `1ee5890ae664fc71a29d21821c724725926f006af501cb584d692ab8e3a4eee6`、33,691,856 B、23.3s、ktests 177/177（`build/run-878-pipe-final.log` / 串口 `build/run-098.log`）；变异（评分表退化为「有 handler 即 0 分」）ELF `69df7dee4d7a2ff13dad96554c8f84c923317d4306e91472c0de8ab511affe1d`、FAIL(35)、ktests 172/173、仅 `SIGCHLD记录/精确选中=false`，还原复绿（`build/run-878-mut-select.log` / 串口 `build/run-096.log`）；`check` **56/56、退出 0**（`build/check-878-final.log`）。阶段 C 仍余：Core 文件真正生成（C10）、完整 `siginfo_t`/`ucontext_t`/`SA_RESTORER`/`SA_SIGINFO`/`SIG_BLOCK`/`SIG_UNBLOCK`/用户态入口（C11）；`SIGCHLD` 只保留最近一条；18/29 无墙钟兜底在用户线程永不返回 ring3 的内核不变量故障下持续等待（ADR-878 显式风险）；整链 `test` 126 行、其它特性档、Miri/fuzz、多核并发压力、真实 ring3 信号与真机 M7 未验证；AOCI 索引未更新（AOCI MCP 不可用）。
