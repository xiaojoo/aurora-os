# 锁等级表（手册 §7.1）

规则：嵌套获取时等级必须**严格递增**。**最后一列是 ADR-081 决策 2 的标志依据**：
"是"⇒ 代码必须用 `IrqSpinLock::new_isr_taken()`（等它时**不许**开窗，否则自己的 tick 进来再取同一把锁就是自死锁）；
"否"⇒ 用 `new()`（等它时可按 ADR-081 决策 1 的三条件开窗）。表与代码不一致由 `check-fat32-ports` 逐把对账。
表中"可被谁持有"这一列就是唯一的依据来源——
新增一把锁或改动一条嵌套关系，必须先改这张表，再改代码；两边不一致就是 §12.3 的门禁项。

| 锁 | 等级 | 保护的量 | 允许在它内部获取 | 依据（实测的调用关系） | 是否在中断上下文取（ADR-081 决策 2：`never_taken_in_isr` 的**唯一依据来源**） |
| --- | --- | --- | --- | --- | --- |
| `RANK_BLOCK_DRIVER` | 1 | 块异步驱动门闩（`block_io.rs`，串行 submit/reap/cancel/lease 访问） | GROW(4)、HEAP(10)、VMM(20)、PMM(30)、台账(40)、BLOCK(37) | **ADR-259（2026-11-26）**：门闩必须先于驱动锁与块队列锁；所有入口拒绝 ISR，等待按 rank<6 可开窗。 | 否 |
| `RANK_FS_TXN` | 2 | AuroraFS COW 写事务互斥与 fsync 快照组装缓冲（`filesystem/aurorafs.rs` 的 `TXN_LOCK`，ADR-885） | 允许内层：纯内存段短暂取 `RANK_WRITEBUF(18)`（块 I/O 发布前必须已放掉 18）；块/驱动内部锁（rank 4 起） | **ADR-885（2026-12-28）**：rank 必须 `< 4` 满足 AHCI 外层 rank<4 硬约束（ADR-248）且高于 `RANK_BLOCK_DRIVER(1)`，`< 6` 可开窗等待块完成。串行化 `read_transaction → execute → publish` 防止并发 COW 覆盖分配器位图；**禁止**持 `RANK_WRITEBUF(18)` 或 `RANK_HANDLE(35)` 再取本锁（18→2/35→2 反向违规）；禁止在持本锁期间调用任何会取 `writebuf` TABLE 的函数（快照与发布严格分阶段）。 | 否 |
| `RANK_GROW` | 4 | 堆**增长**这件事的串行化（`heap::GROW`，不保护堆状态本身） | HEAP(10)、VMM(20)、PMM(30)、台账(40) | **ADR-081 决策 4（2026-11-11，提议→落地）**：增长要调 `mm::map`(VMM20)，而等 VMM 时若持 rank≥6 的锁就不能开窗（开窗会让 tick 取 TIMER(6) 撞锁序）⇒ 取不到 shootdown IPI ⇒ 请求方超时升 L4（BACKLOG §204 根因）。持 GROW(4) 等 VMM 时 `INNERMOST=4 < 6` ⇒ 满足开窗条件。取锁顺序：**GROW(4) → HEAP(10) 读快照 → 放 HEAP → 只持 GROW 调 `mm::map` → 再取 HEAP 提交**。`init()` 是**故意例外**（启动期单核，仍持 HEAP 增长，ADR-081 决策 5） | 否 |
| `RANK_WAITQ` | 5 | `sync::WaitQueue` 的链表头尾与计数（等待者格按任务下标存于启动期动态字区，ADR-863） | RUNQ(8)、HEAP(10)、VMM(20)、PMM(30)、台账(40) | **已落地（ADR-053/P4b，2026-11-08）**：持等待队列锁时叫醒别人即取运行队列锁；实测负样本 `重入获取 rank=5` ⇒ 39、`锁序违规，外层 rank=8 本次 rank=5` ⇒ 39；**ADR-863**：等待队列表去静态（256 队列 + 2048 任务等待格，51,200 B = 13 页），rank 不变 | **是**（保守判是：唤醒路径与 RUNQ 同在中断上下文；判 false 只损失优化不损失正确性） |
| `RANK_TIMER` | 6 | 每 CPU 定时器轮的到期项与计数（`sched::WHEELS`） | RUNQ(8)、HEAP(10)、VMM(20)、PMM(30)、台账(40) | **已落地（ADR-058/P6，2026-11-08）**：`wait_while` 持 WAITQ(5) 注册到期项（5→6），tick 扫轮持 TIMER 叫醒要取 RUNQ(8)（6→8）。扫轮**必须在 need 闸之后**，否则持 VMM 时的同步 #PF 会撞 `外层 rank=20 本次 rank=6`（实测 3/3 39） | **是** |
| `RANK_RUNQ` | 8 | 每 CPU 运行队列的所有权（`sched::RQ` 的 `QueueCell.lock`） | HEAP(10)、VMM(20)、PMM(30)、台账(40) | **已落地（ADR-048，2026-11-08）**：`spawn` 在队列锁内要任务栈 ⇒ 向下要页；实测取证跑 `acquires=348877 order_violations=0 reentrant_hits=0 wait_events=2556 wait_timeouts=0`，重入负样本 `L4 sync: 重入获取 rank=8` ⇒ 39 | **是** |
| `RANK_HEAP` | 10 | `heap::Heap` 的光标/自由链表 | VMM(20)、PMM(30)、台账(40) | **ADR-081 后运行时增长已移出 HEAP**（走 GROW(4)，见上一行）；本行保留 VMM/PMM 是因为 `init()` 仍在持 HEAP 时增长（启动期单核，故意例外）。旧依据 `try_alloc → map_more_through → mm::map` 现在只适用于 `init()` | 否 |
| `RANK_WRITEBUF` | 18 | AuroraFS 写缓冲表（`filesystem/aurorafs_writebuf.rs`，ADR-335） | （叶子：append/peek 都在锁内完成，不放锁调别的） | **ADR-335（2026-12-02）**：照抄 `RANK_PIPE(19)` 的形状 —— 18 < HANDLE(35)，`close` 在**放锁之后**才提交（绝不在 HANDLE 锁内写盘）。 | 否 |
| `RANK_PIPE` | 19 | Pipe 表、4 KiB 环形缓冲、游标与端引用计数（`capability/pipe.rs`，ADR-279） | （叶子：状态变更后放锁，再 wake WAITQ(8/9)） | **ADR-279（2026-11-29）**：HANDLE(35) 只在锁内取 Pipe 引用，锁外调用 retain/release/read/write；WAITQ(5) 的条件只读原子 epoch/端计数，禁止 5→19 与 35→19。 | 否 |
| `RANK_EVENT` | 19 | 事件对象表（`capability/event.rs`，ADR-354） | （叶子：create/release 只在锁内改表；count/refs 是原子量，读写不等锁） | **ADR-354（2026-12-06）**：与 `RANK_PIPE(19)` **同 rank、从不互相嵌套** —— 两者都由 `RANK_HANDLE(35)` 之下的句柄操作调用，内部不取任何别的锁。`wait_while_until` 用的 WAITQ(10) 只在 **放锁之后**才取。 | 否 |
| `RANK_VMM` | 20 | 页表结构与 VA 保留登记表 | PMM(30)、台账(40) | `map`/`alloc_va_range` 内部要新页表页，走 `phys_alloc` | 否 |
| `RANK_PMM` | 30 | 物理帧位图、`free_frames` 计数与每 CPU order-0 页帧缓存（`FrameCache<32>` + `FI_CACHED`，ADR-864） | 台账(40) | `phys_alloc`/`phys_free` 结束时记账；**ADR-864**：per-CPU 缓存与既有 `PMM_LOCK` 同临界区，不新增锁/等级，`fi_cached`/`fi_set_cached` 与扫描重试均在 rank 30 内完成 | 否 |
| `RANK_MOUNT_TABLE` | 33 | 动态挂载表与每挂载开计数（`filesystem/fs_open.rs` 的 `DYN`，ADR-892） | （叶子：临界区只读/写 16 格表项与 opens 计数，不探盘、不取别的锁、不让出） | **ADR-892（2026-12-28）**：与 HANDLE(35) **从不嵌套**——open 计数在 HANDLE 锁外顺序取 33；umount 持 33 读 opens==0 才删（inc 与 umount 同锁串行化）。探盘/魔数校验/target stat 全在锁外（AHCI 外层秩<4，ADR-248）。rank 33 空闲（34=HANDLE_TABLE）。 | 否 |
| `RANK_HANDLE_TABLE` | 34 | 句柄表指针数组 `PROC_TABLES` 与私有表生命周期（`capability/handle.rs`，ADR-766） | HANDLE(35)（再内层由 HANDLE 的允许集决定） | **ADR-766（2026-12-20）**：只保护 pid→`*IrqSpinLock<Table>` 指针数组、全局聚合读数、`release_proc_table` 摘指针与跨表 `transfer` 占位；普通同进程句柄操作只取自己的 `RANK_HANDLE(35)`。页框分配/归还在 34 之外完成；34 < 35，禁止 35→34。 | 否 |
| `RANK_HANDLE` | 35 | 用户句柄表（`kernel/src/handle.rs`，`handles` 特性） | 台账(40) | ADR-007 裁决 E（2026-11-07 批准，同日落地）：第一版对象是只读文件、**不持有页框** ⇒ 表锁内只许调台账、不许调 mm；盘 I/O 在锁外（取票/提交两段）。**P5c-1 起再加一条**：对象**活性判定**也在锁外（`resolve` 取完引用放锁，再判 `mm::aspace_live` ⇒ 那一步要取 VMM(20)）。负样本 M19：把判定留在 35 之内 ⇒ `L4 sync: 锁序违规，外层 rank=35 本次 rank=20` ⇒ EXCEPTION(39) | 否 |
| `RANK_NET` | 36 | socket 表（`network/socket.rs` 的 `TABLE`，ADR-181） | （叶子：队列操作全在本锁内完成） | **ADR-181（2026-11-22）**：socket 表只被 `handle` 层的 socket 句柄操作调用，那些路径已持 `RANK_HANDLE(35)` ⇒ 本锁必须比 35 深。它内部不取任何锁，所以 36 是安全下界。**收包路径今天只从用户态 syscall 侧调**，不从中断里调；若将来接到真收包中断，这一格要改成「是」并重跑 ADR-081 决策 2 的判据 | 否 |
| `RANK_GROW` | 4 | **块设备传输（`driver/ahci.rs` 的 `XFER`）** | 会等完成中断 => 中断里取 TIMER(6) => 必须低于 6（ADR-222）；AHCI 入口拒绝任何外层 rank>=4 的调用（ADR-248）；ADR-259 起锁内还保护单槽异步租约状态 |
| `RANK_GROW` | 4 | 页缓存槽与失效代数（`filesystem/vfs_ro.rs` 的 `CACHE_LOCK`） | （叶子：只读写 24 个槽） | **ADR-250（2026-11-25）**：缓存命中不碰设备；未命中先放锁再走块层，写扇区返回后再失效。与 HEAP/XFER 同 rank 但从不嵌套。 | 否 |
| `RANK_GROW` | 4 | virtio-blk 队列互斥（`driver/virtio.rs` 的 `io_lock`） | 驱动内部叶子；轮询 used.idx 时保持 IF | **ADR-259（2026-11-26）**：同步/异步共用，异步槽非 Free 时拒绝同步穿插；设备等待有界，ISR 不取此锁。 | 否 |
| `RANK_GROW` | 4 | virtio-gpu 控制/光标队列与资源状态（`driver/virtio_gpu/mod.rs` 的 `State` 锁） | 驱动内部叶子；等待 used.idx 有界轮询时保持 IF，不嵌套其它锁、不分配 | **ADR-908**：`control_cmd`/`cursor_cmd`/资源与光标状态共用同 rank 4 单锁；不进入 ISR，失败路径只释放已在途 DMA 不吞错。 | 否 |
| `RANK_GROW` | 4 | NVMe 八槽 DMA 租约与异步台账（`driver/nvme.rs` 的 `State.io_lock`） | 驱动内部叶子；轮询 CQ 时保持 IF | **ADR-259 第4片/补记（2026-11-26）**：同步 `io_lba` 与全部异步入口共用；任一非 Free 槽拒绝同步穿插，poisoned 拒绝新工作但允许迟到 CQE；排空按“完成→删 SQ/CQ→禁用”，恢复重写 AQA/ASQ/ACQ 并重建 I/O 队列；ISR 在取锁前拒绝。 | 否 |
| `RANK_BLOCK` | 37 | 块层请求队列 / 完成队列（`block_io.rs` 的 `QUEUE_LOCK`）| （叶子：只读写静态表）|
| `RANK_DENTRY` | 38 | dentry 缓存（`filesystem/vfs_ro.rs` 的 `DENTRY_LOCK`，ADR-195）| （叶子：只读写缓存表）| **ADR-195（2026-11-22）**：路径解析的 `(卷指纹, 父簇, 名字)` → `Entry` 缓存。**叶子锁**：临界区里只读写那 64 条 `DentrySlot`，不取任何别的锁。比 `RANK_BLOCK(37)` 深：缓存命中时**不碰盘**。**每次 `ReadOnlyFs::mount` 都清缓存** —— 夹具造坏卷的方式是改同一块 img 的目录项，引导扇区指纹不变 ⇒ 不清就会把好卷的结果返回给坏卷（实测两个用例红）。| 否 |
| `RANK_NOTIFY` | 39 | 用户完成通知账本（`filesystem/block_notify.rs` 的 `NOTIFY_LOCK`）| （叶子：只读写定长 Copy 记录）| **ADR-259 第5片（2026-11-26）**：只存 token/result/seq 与端点身份，不碰 VMO、Proc、DMA 或回调；页面镜像在锁外完成。满队列拒绝而不覆盖未确认记录。 | 否 |
| `RANK_LEDGER` | 40 | `resource::Ledger` 的每模块计数 | （叶子） | 不再获取别的锁 | 否 |
| `RANK_RAND` | 41 | `security::rand` 的熵池与 ChaCha20 状态 | （叶子） | 持有期间不取任何锁、不分配、不打日志 | 否 |
| `RANK_FW` | 42 | 防火墙规则表（`network/fw.rs` 的 `FW`：已验证程序、启用开关、世代号，ADR-267） | （叶子：只执行已验证字节码 ≤128 步并读写定长状态） | **ADR-267（2026-11-27）**：取锁点 ①`filter`/`filter_icmp6_frame`（`socket::deliver_frame` 内；`enqueue` 的 NET(36) 在本锁放掉之后才取）②81/82 号（`copy_from_user`/`current_cred` 都在取本锁之前完成；`copy_to_user` 在放锁之后）。不取任何锁、不分配、不打日志、不 yield。**等级 42 是合入时顺延的**（防火墙包原选 41，与 RANK_RAND 冲突），待裁决 R29。**未实跑**：无重入/反向嵌套负样本 | 否 |
| `RANK_NET_RX` | 43 | virtio-net RX 已消费帧 FIFO 与消费进度（`driver/virtio.rs` 的 `RX_STATE`，ADR-765） | DRIVER_TABLE(45)（临界区内只做 DMA/MMIO 访问） | **ADR-765（2026-12-19）**：只在任务/下半部上下文取（`IrqSpinLock::new`）；顶半部只计数 + `post(TIMER(6))`，不取本锁；临界区不调用 `deliver_frame`、socket 表（`RANK_NET(36)`）或防火墙（`RANK_FW(42)`）。 | 否 |
| `RANK_DRIVER_TABLE` | 45 | 驱动资源表与注册表（`driver/mod.rs` 的 `TABLE`/`REGISTRY`） | （叶子：锁内只读/写一格表项，任何 `Drop` 与 probe 调用都在锁外） | **ADR-760 第十八片（2026-12-14）**：两张表同 rank 但**从不互相嵌套**——`probe_device` 先把 `DriverEntry` 快照到栈上再出锁（probe 链会调 `alloc_mmio` 取本 rank），`release_*` 把 `Mapping` 摘出来在锁外 drop（解映射取 VMM(20)）。45 的取值理由：它要能被已持 `BLOCK(37)`/`DENTRY(38)`/`NOTIFY(39)` 的路径调用。 | 否（`new`/`new_isr_taken` 各一把：`REGISTRY` 从不进 ISR，`TABLE` 的 `dma_*` 访问器可能进） |
| `RANK_ACPI` | 50 | ACPI 解析结果静态量 | （叶子，目前只在启动期单独使用） | 解析路径不分配物理帧 | 否 |
| `RANK_TEST` | 60 | 无（跨核竞争用例的自旋占位） | （叶子，**故意**是叶子） | `smp::contention_round`；临界区里只有一次 volatile 读改写 + 一段 `tsc::spin`；`KT_AHCI_LOCK_RANK_GUARD` 也借它制造外层 rank=60，验证 AHCI 在 XFER 前拒绝 | 否 |
| `RANK_IRQ` | 70 | 中断认领表（`irq/mod.rs` 的 `TABLE`：15 格槽 + 世代号 + 目的 CPU） | （叶子：只读/写一格槽，不取任何别的锁） | **ADR-760 第十七片（2026-12-14）**：`dispatch` 在**中断上下文**里取它，而 ISR 可以打断任何持锁任务 ⇒ 判据 `rank <= 外层 ⇒ 违规` 要求它比**所有**可能在开中断状态下被持有的锁都大（含 `RANK_TEST(60)`）。反过来它的临界区只有"读/写一格 + 复制函数指针"，不调任何会取别的锁的函数，所以放最深处不产生"持 70 去取别人"。`dispatch` 调用 handler 与两次 `fetch_add` **都在锁外**（计数已搬进 `CALLS`/`HITS`），因为 `IrqSpinLock` 不可重入。 | **是**（`new_isr_taken`；`dispatch` 里取） |

ADR-255：`XFER` 的 `OpenSpinLock` 在 CAS/rank/深度发布与 Drop 元数据回收时使用短暂
IF=0 窗口；设备等待期间仍允许中断。per-CPU 持锁深度非 0 时 `preempt_point` 不换出，
`terminate_task` 对当前持锁者只挂 `on_cpu` bit3 待办并返回 false；guard Drop 归零后
用 `int 0xF0` 立即兑现终止。锁等级仍为 `GROW(4)`，不新增锁或嵌套关系。

ADR-252：`VfsNode` 的 inode 引用在 HANDLE 锁内只从对象/cell 摘下，`close_node` 在锁外执行；
不在 `RANK_HANDLE(35)` 内取 `INODE_LOCK`，因此不新增嵌套关系。

`RANK_TEST` 单独占一级而不是复用 40/50，是为了让"测试锁混进真实嵌套链"这种错误
当场报成锁序违规，而不是安静地共用别人的数字。

`RANK_HANDLE`(35) **已落地**（`kernel/src/handle.rs`，2026-11-07，`handles` 特性）：硬约束 4 的四件事齐全——
表、代码里的 rank、用例、重入负样本（变异 M6：同一把锁再取 ⇒ 当场 L4 `重入获取 rank=35`）。
盘 I/O **不在锁内**（取票 → 锁外读 → 锁内提交）：AHCI 同步读在关中断下拿不到完成中断，只能走轮询宽限窗。
**重定级条件已触发并裁决（W3 P4 / ADR-074，2026-11-09，使用者在两条路里选了第二条）**：
接持帧对象（VMO）之后 **rank 不动，释放移到锁外**——
句柄表里只存 Copy 的 `ObjRef`（`File(FileObj)` 或 `Vmo { slot }`），对象本体在 `kernel/src/vmo.rs`
的定长表里、由 **VMM(20)** 保护；`close`/`dup`/`revoke_task` 一律
"锁内校验并取走引用 → 放掉 HANDLE → `vmo_ref`/`vmo_unref`"，
所以 HANDLE 锁内**一次 mm 调用都没有**，上表"允许在它内部获取 = 台账(40)"这一格不变。
`revoke_task` 的产品调用点（`sched.rs:343`）也不在 RUNQ 锁内 ⇒ 这条路上没有"拿队列锁等跨 CPU 回执"的形状。
两条负样本：①重入——同一把锁再取 ⇒ L4 `重入获取 rank=35`（沿用既有 M6）；
②把 `vmo_unref` 搬进锁内 ⇒ `锁序违规，外层 rank=35 本次 rank=20` 当场 L4（ADR-074 的 C4）。
**为什么不选第一条（降到 20 以下）**：那要把 HANDLE 写成本文件"持锁期间禁止丢弃 `Mapping`"的
第二个故意例外（第一个是 HEAP），而 `Mapping::drop` 会等别的 CPU 的 shootdown 回执
（上界 `SHOOTDOWN_DEADLINE_CYCLES`；2026-12-19 试跑#3 后为 20e9 周期 ≈ 数秒，旧值 20M ≈ 6 ms），
那段时间里全局句柄表带着 IF=0 被堵住，所有 CPU 的每一次句柄操作都排在后面。

## ADR-047 新增的两级：等级空间与单向嵌套（RUNQ 已落地 ADR-048；WAITQ 已落地 ADR-053）

**为什么只能落在 1..9。** `sync::INNERMOST` 是 `[AtomicU8; MAX_CPUS]`，初值 0，
而违规判据是 `rank <= prev_rank && prev_rank != 0`（`sync.rs:254`）——**0 是"当前没持锁"的哨兵，
不能当等级用**。现有 10/20/30/35/40/50/60 全在中高段，所以任何"比堆更外层"的新锁只有
1..9 这九个位置可取。本次用掉 5 与 8，剩 1..4、6、7、9。

**方向只有一条。** `WAITQ(5) → RUNQ(8)` 是唯一合法的嵌套方向：唤醒方先锁住等待队列，
再把任务投进目标 CPU 的运行队列。反方向（持运行队列锁去取等待队列锁）在同一 CPU 上就是
锁序违规，机制当场把它升成 L4——这不是文字约定，`sync.rs:253-257` 就是执行它的地方。
所以两把锁落地那天必须各配一条负样本：

- 重入样本：同一 CPU 连取两次 `RANK_RUNQ` ⇒ L4（沿用 `RANK_HANDLE`/rank 35 与堆/rank 10 的做法）。
- 反向嵌套样本：在持 `RUNQ(8)` 的路径上调一次会取 `WAITQ(5)` 的函数 ⇒ `order_violations` 非 0 且 L4。
  这条只能同 CPU 触发：per-CPU 等级栈看不见别的核的嵌套（见下一节），跨核反向锁不在判据射程里。

**为什么 8 而不是 9。** 留 9 是给"将来某把比运行队列更外层、但仍在堆之下"的锁；
而 8 与 10 之间留出 9 这一格，也让人不能顺手把 `RANK_RUNQ` 与 `RANK_HEAP` 写成同一级。

**与 shootdown 那条规则的关系。** "处理方不得取任何锁"（下面 M3b-2a 那条）对 resched IPI
同样成立在**同一层**意义上：它的顶半只允许置标志 + EOI，真正的换人动作发生在被中断的
上下文恢复 IF 之后（走 `preempt_point`），否则就是拿等待队列锁的 ISR 撞上请求方。

**第二个应用点：`terminate_task`（P7b/ADR-061，2026-11-08）。** 终止一个 `Blocked` 任务
要收两份注册——等待链上的 waiter（WAITQ 5）与定时器轮里的项（TIMER 6）。
它先在持 RUNQ(8) 的那一段里读出旧 token，**放掉 RUNQ 之后**才去取这两把锁：
持着 8 去取 5 或 6 就是上面那条反向嵌套。顺序也不能倒过来写成"先摘链再标 Free"——
中间插进一次 wake 会把已经终止的任务标回 `Runnable`。
取消本身是幂等的（`remove_task` 找不到返回 false，`timer_del_for_wait` 按 `(task, token)` 匹配），
所以正常唤醒路径上这两句都是无效操作。见证：`t_kill_blocked_cleans_registrations`
（6 轮"阻塞→杀"，改前各漏 6 格、改后 0；见 ADR-061 的红绿两跑）。

## M3b-1：等级栈必须是 per-CPU 的

`sync::INNERMOST` 今天是一个 `[AtomicU8; cpu::MAX_CPUS]`。**之前是一份全局值**，
那在多核下是错的：这张栈描述的是"本 CPU 此刻嵌套到哪一层"，
两个 CPU 交错取锁会互相读到对方的残值——A 核拿堆锁(10) 释放、B 核拿 VMM(20)、
A 核再拿堆锁……任何交错顺序都可能造出 `外层 rank >= 本次 rank` 这种**根本不存在的嵌套**，
报成 L4 锁序违规。这条不是推理出来的：放 AP 之后第一次跑竞争用例，
`order_violations` 就是靠这个非 0 才被要求去解释的。

配套的一条：`IrqGuard` 里存了获取时的 `slot`，`Drop` 只还原**那一个 CPU** 的等级栈。
守卫不可能跨 CPU 移交，因为持锁期间本 CPU 的 IF=0（`save_and_cli`），不会被抢占；
这条也是"持锁期间禁止开中断"的真正理由——一旦允许，per-CPU 等级栈和重入判据同时失效。

## 有界自旋与看门狗（§7.1 R16 的那一条，M3b-1 落地）

| 项 | 值 | 依据 |
| --- | --- | --- |
| 等待上界 | `LOCK_WATCHDOG_CYCLES = 200_000_000` 周期（本机 tsc≈3.32 GHz ⇒ ≈60 ms） | 必须明显大于**最慢的一次合法持锁**；实测最长一次等待 `wait_max=232,076` 周期（≈70 µs），余量约三个数量级 |
| 检查频率 | 每 256 次自旋取一次 TSC | 看门狗自己不能成为被测开销；代价是最坏超界 256 次自旋才被看见 |
| 到期动作 | `L4 sync: 等锁超时 …` → EXCEPTION(39) | 与"重入即 L4"同级：等待方已经无法区分持有者的死活 |
| 竞争记账 | `wait_events / wait_spins_total / wait_max_cycles / wait_timeouts` | 没有这四个数，"锁验证过了"只能指着一句 `violations=0` 空谈 |

实测（`-smp 4`，4 个 CPU 同时抢 `RANK_TEST` 这一把锁，每 CPU 4,000 次临界区）：

```
contention: participants=4 rounds_per_cpu=4000 unlocked_lost=10204 locked_lost=0 wait_events=5358 wait_max=232076
contention lockdep: acquires=16121 order_violations=0 reentrant_hits=0 ack_timeouts=0
contention: 无锁丢数 10204 / 16000 = 6377 bp（这条数字是尺子能分辨的证据）
```

`unlocked_lost > 0` 与 `wait_events > 0` 是这条用例的**对照组**：前者证明这把尺子能分辨
"有没有锁"，后者证明两个 CPU 真的撞上过。少了它们，`locked_lost=0` 可能只是因为压根没有竞争。

ADR-253：`may_open` 路径必须先以 IF=0 尝试 CAS，失败后才开窗自旋，并在下一轮 CAS 前
重新关窗。`open_window_cas_successes` 必须恒为 0；非 0 表示 CAS 成功到 `held_by` 发布
之间仍有关中断窗口，另一个 CPU 可能观察到 `locked=1 / held_by=UNHELD`。

## 为什么顺序是这样，而不是按"重要性"排

等级顺序 = **调用方向**，不是抽象层次的高低。堆在最外面，因为它会向下要页；
台账在最里面，因为它谁也不叫。把顺序写反不会立即出错，只会在真正嵌套时变成
自死锁——而自死锁在单核上的表现是"关中断自旋直到溢出"，归因极难，所以这张表
先于代码存在。

## 句柄表四种新 kind：活性判定在锁外，且**不在句柄层判 `sched` 的对象**（W3 P5c-1，ADR-075 决策 4，2026-11-10）

`ObjRef` 从两种（File/Vmo）扩到六种（加 `Job`/`Proc`/`ASpace`/`Thread`）。两件事由实测定形：

1. **判活性必须在放掉 HANDLE(35) 之后**。`mm::aspace_live` 要取 VMM(20)，留在 35 之内就是
   `35 → 20` 的反向嵌套，机制当场把它升成 L4（M19 就是这么红的）。形状沿用 ADR-074 的
   "取票（锁内）→ 锁外操作 → 提交（锁内）"，所以拒绝计数要在锁外补一次很短的取锁（`handle::note`）。
2. **`sched` 侧的对象（`proc::job_live`/`proc_live`、`sched::thread_live`）干脆不在句柄层判**。
   这不是锁序问题而是**依赖图**问题：`proc.rs`/`user.rs`/`elf.rs` 都属于 `sched` 模块组，
   而 `sched → capability` 已经有 `revoke_task` 那一条边；`capability → sched` 一加上就形成
   `[['capability','sched']]` 这个**新的二元强连通分量**，`sched` 从单例被拖进冻结的核心环，
   `check-module-interfaces` 要一次性登记 `sched` 的十来条环内边（实测：`sched->memory` 113、
   `sched->arch` 258、`sched->sync` 29…）。⇒ 这三类的 `(slot, gen)` / `(gidx, id)` 核对
   归 **`sched` 侧的消费方**（P5c-3 的 11/15/16），线程/进程槽位的生死本来就在 `sched` 入口判，
   安全性没有折扣。用例 `hkind` 的 `活性分工` 与 `线程撤销` 两格把这条分工写成读数。

`close`/`revoke_task` 对这四种 kind **不销毁本体**（撤的是名字，销毁走各自显式路径），
所以 ADR-074 那条"释放移到锁外"的注记对它们不适用；`revoke` 少撤一种 kind 的代价不是"只漏那一格"，
而是把后续每一格用例的收尾闸都打红（M18 实测 `failed=19`）。

## 换人路径在 IF=0 下运行：CR3 写与位图登记都不许取锁（W3 P5b 收尾，ADR-075，2026-11-10）

**事实前提（实测）**：`preempt_point` 的调用点是异常出口
（[kernel/src/arch/x86_64/trap.rs:1124](file:///H:/aurora-os/kernel/src/arch/x86_64/trap.rs#L1124)），
出口代码在 `iretq` 之前没有 `sti`，所以那一刻 **IF=0**。这条不是推测：`aspace_switch` 里那句
CR3 写就在这个窗口里执行。

**由此得到的一条规则**：换人路径上除了 RUNQ(8) 自身，**不许为了换表这件事再取别的锁**。
具体是 `mm::aspace_switch` 不取 VMM(20)：

```
持 VMM 的那颗 CPU（A）正在等 shootdown 回执
    ↓ 它给 B 发了 IPI
B 在 preempt_point 里要取 VMM ⇒ 自旋期间 IF 一直是 0 ⇒ 取不到那枚 IPI
    ↓
A 等 B 的回执，B 等 A 放锁 ⇒ 互等到 SHOOTDOWN_DEADLINE_CYCLES（现 20e9 周期）⇒ L4
```

这就是本页"处理方不得取任何锁"那条的**对偶**：那条管的是 IPI 进门之后，这一条管的是
"还没进门就已经把自己堵在锁外面"。跨 CPU 互等看不见 per-CPU 等级栈，`sync` 判不出来。

**落地形态**：`running_on` 位图从 `AspaceEntry` 里搬到
`static AS_ON: [AtomicU8; MAX_ADDR_SPACES]`（[kernel/src/mm.rs:1733-1741](file:///H:/aurora-os/kernel/src/mm.rs#L1733-L1741)）。
槽号由调用方传入（`Task::as_slot`，登记时已核对过），所以登记不需要查表 ⇒ 不需要锁。
复位只在 `aspace_new` 发布槽位之前 ⇒ 不存在"复位吃掉并发登记"的窗口；
写的是 `fetch_or`，最坏情况是位被**多**记（IPI 集合放宽），不会漏。

**证据（两条各咬一格）**：
- M13（把"相同就不写"的提前返回短路掉，于是每次换人都走登记段）：同 AS 段从 `写CR3 1` 涨到 `写CR3 54`，
  `t_aspace_switch_isolation` 与 `t_aspace_create_switch_destroy` 两格红，且该跑最后落在
  `L4 mm: shootdown 超时 va=0xffff8000205a5000 还差 1 个回执` ⇒ **上面那条互等形状是实测出来的**，
  54 比换人数还大正是因为登记段每次都要取 VMM。
- M15（把 `let _g = vmm();` 原样加回 `aspace_switch`）：新格 `不取锁=(增量1 …)` 红
  ⇒ `判据不成立 … 不换锁=false`，`ktests 79/80`，判定 **FAIL(35)**。这条是**确定性**负样本，
  不需要碰运气撞超时。

**判据本身**（D9，`t_aspace_switch_isolation` 内）：先把 CR3 定回内核根，再单独调一次
`aspace_switch(pml4_a2, me, Some(slot))`，判 `sync::stats().acquires` 增量为 0 **且**位图照样登记。
"先定回内核根"是防**空转出来的绿**：CR3 已经在目标表上时提前返回会同时短路掉取锁与登记，
增量 0 就成了假证人。

## 非 lockdep 的互斥：`FSW`（卷写互斥，ADR-265）

| 项 | 值 |
| --- | --- |
| 实现 | `filesystem/fsw_lock.rs`：`AtomicBool BUSY` + `yield_now` 退避；持有者 `OWNER=(gidx,id)` |
| 等级 | **无**。不进 `INNERMOST` 栈，不占 1..9 的剩余格；`sync::stats().acquires` 不计它 |
| 保护的量 | 可写卷的“定位目录项 → 读 size → 写数据 → 改 size”整段；70/71/80 号在锁内，22 号 open 的 lookup+pin 也在锁内 |
| 约束 | 不得在持有任何 `IrqSpinLock`/`OpenSpinLock` 时调 `fsw_lock::lock()`——它会 `yield_now`，持自旋锁换出。lockdep 看不见这条，只靠 syscall 入口调用点约束 |
| 被杀 | 等待者每 64 轮查持有者；`Free` 但仍在任一 CPU 上运行不算死，确认离 CPU 后才接管并计 `FSW_ORPHANED`；Drop 只释放自己这一代 OWNER |
| 公平性 | 取决于调度器；当前纯轮转，引入优先级后需优先级继承 |
| 计数 | `FSW_ACQUIRES / CONTENDED / YIELDS / ORPHANED / GAVE_UP` |

## 尚未覆盖的（写清楚，不留白）

- **持锁期间禁止**（§7.1）：睡眠、堆分配（`RANK_HEAP` 自己除外，它是分配器的叶子锁）、
  调用未知回调、丢弃 `Mapping`。堆锁内部确实会走到 `mm::map`，这是**有意保留**的例外，
  代价是堆锁不能在被 `Mapping` 丢弃路径上获取。
  **M3b-2a 之后这条有了机制**：`Mapping::drop` → `unmap_pages`（持 VMM(20)）→ 等 shootdown 回执
  → 才 `drop(frames)` 归还物理帧。所以"丢弃 Mapping 可阻塞"是真的会阻塞在**别的 CPU 的中断响应**上。
- **shootdown 的处理方不得取任何锁**（新增，依据 ADR-023）：请求方正拿着 VMM(20) 等回执，
  处理方再取同一把锁就是跨 CPU 死锁，而 `sync` 的重入检测只比令牌（= 本 CPU 的 LAPIC id），
  令牌属于别的 CPU 时**判不出来**。所以 `trap::isr_stub_shootdown` → `mm::shootdown_self`
  这条路径上只有：一次原子读、一条 `invlpg`、两次原子加、一次 EOI 写。
  同理 `isr_stub_cpu_timer`（AP 本地 tick）也不拿锁。
- **等回执的上界** `SHOOTDOWN_DEADLINE_CYCLES = 20_000_000_000`（2026-12-19 由
  `20_000_000`≈6 ms 抬高；2GHz 保守折算 ≈10 秒，与修复㉕/㉖ 的宿主停顿口径一致）与看门狗同理：
  目标 CPU 可能正关着中断在另一个持锁临界区里，也可能整颗 vCPU 被宿主换下数秒，
  那条 IPI 要等它恢复 IF 才被取走。试跑#3 s20 run-058/run-079 实测 20M 在 10 路并发宿主上
  被 `还差 2 个回执` 吃穿而误升 L4；旧值保留在 ADR-023 正文，补记见该 ADR 文末。
  到期动作仍是 L4（`L4 mm: shootdown 超时`），因为"收不齐回执就归还帧"= 允许两个主人同一块页；
  正常路径回执仍是微秒级，只有真缺回执才等满这个上界。
- **多 CPU 并发解映射今天只有一个请求方**（AP 只做映射不做解除映射），所以"VMM 锁串行化
  `SD_VA`"这条论证还没有反例测试，已挂 BACKLOG。
- **AP 侧的取锁样本只有两类**：`trap::install_exception_stack`（AP 进门时走 VMM/PMM/台账）
  与竞争用例。AP 上的**中断上下文取锁**没有被测过，因为两条快路径（tick / shootdown）
  刻意不碰任何锁——这是规则，不是遗漏。
- **看门狗阈值与 §9.6 的配对仍未定**：本实现给的是"等锁上界"，§9.6 要的"持锁者卡死"
  是另一半（需要持锁时间与调用点关联），手册 §12.4.2 明列"有意留空"。

## shootdown 等待 → 超时 → 崩溃落盘：这条路上**没有无界锁等待**（2026-11-11 只读核对，BACKLOG §186 ②）

本页上面那条"持 VMM 的 A 等 B 的回执、B 在锁外面自旋取不到 IPI"的互等形状仍然成立，
但**它不是"某把锁永远等不到"**：把这条路上的每一处等待逐个核过之后，结论是**处处有界**——

- 等待循环本身（`mm.rs:1341-1360`）**零锁**：只有 `SD_*` 原子、`is_online`（原子 load）、
  `rdtsc`、`spin_loop`；它**持着 VMM(20)** 且因此 IF=0，上界 `SHOOTDOWN_DEADLINE_CYCLES`。
- 处理方 `shootdown_self` 无锁（本页"处理方不得取任何锁"那条规则的对象）。
- 超时出口：`acquire_line` 的行锁**有界**（等待上限 `LINE_WAIT_CYCLES = 20e9` TSC 周期，
  2GHz 保守折算 ≈10 秒，周期读数走环外叶模块 `instructions::rdtsc`；到期照样打并计 `TIMEOUTS`。
  2026-12-18 修复㉖前为固定 `LINE_WAIT_MAX = 2_000_000` 次自旋，grind 试跑 #1 shard10 证其在共享 KVM 宿主下假红，见 ADR-079 补记六）；
  每字节 UART 等待**有界**（`1_000_000` 次后丢字节）；`serial::recent_tail` 的环是**原子数组、没有锁**；
  `ahci.rs` **零 `.lock()`**，完成等待按 `clock::hz()`、`start_port` 走 `wait_ms`（TSC 有界）、
  `recover` 有 `RETRY_BUDGET`；连 `IrqSpinLock::lock` 自己都有 `LOCK_WATCHDOG_CYCLES` 兜底升 L4。

**由此得到两条要记住的事**：
1. "挂死 = 卡在崩溃路径的某把锁上"这个推断**不被代码清单支持**（BACKLOG §180 那条要按此削弱）。
   存在的行锁有界，不存在的"环锁"别再加进嫌疑人名单。
2. 这些界全是 **TSC 周期**而不是墙钟。带 `-d int`/`-trace` 的行把 guest 拖慢几个数量级时，
   "周期上有界"**不等于**"在 120 s 墙钟预算内"。要判这一条得量 TSC/墙钟比，**尚未量**（假设）。

> AI生成
