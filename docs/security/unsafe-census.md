# unsafe 现场普查（逐处审计表）

> 本文件与 `docs/security/unsafe-whitelist.toml` 同源：上面的登记表存「模块 × 类别 → 处数」，这里给出每一处**具体在哪一行、长什么样**，
> 供「类别判错了要能翻到现场」时使用。数字由 `python tools/aurora.py check`（`check-unsafe`）双向对账。
>
> **2026-11-20（ADR-175 跨 AS 读走物理地址）**：`sched/user` U2 9 → 10（`copy_from_user_in` 里 HHDM 别名的单字节读）。**总数 +1**（530 → 531）。

> **2026-12-20（ADR-766 句柄表按进程私有化与位图分配）**：`capability/handle` U2 10 → 11，总计 667 → 668（U2 158 → 159）。
> 新增：引导表连续页清零 1 处、私有表连续页清零+写 `IrqSpinLock<Table>` 1 处、`table_at` 裸引用还原 1 处；
> 删除旧 `SlotArray::allocate` 清零/校验 2 处；`RawArray<T>` 的 `from_raw_parts{,_mut}` 2 处取代旧 `SlotArray` 同形 2 处。
> 对账：667 + 1 = 668；指针来源均为 `alloc_handle_slots` 返回的 HHDM 连续帧，私有表在 `release_proc_table` 摘指针并清空后归还，
> 所有表访问都在 `RANK_HANDLE_TABLE(34)`/`RANK_HANDLE(35)` 的约定下进行。

> **2026-12-22（ADR-795 Linux CLI 文案）**：`user/shell` U1 5→6、U5 10→11，总计 668→670。
> 新增：`msgs2_base` 的 RIP 相对 lea 取 MSGS2 基址 1 处（U1）、`msg2` 对 MSGS2 常量偏移切片 1 处（U5）。
> 对账：668+1+1=670、U1 147+1=148、U5 233+1=234。指针来源均为本程序 `.rodata` 的 `static MSGS2`，
> 偏移/长度来自 `M2_*` 常量，只读、生命周期为整个程序。

> **2026-12-24（ADR-829 任务监视接口）**：`sched/mod` U4 18→19，总计 670→671（U4 76→77）。
> 新增：`task_cpu_cycles` 的只读快照块（逐字段读 `busy_tsc`/`switch_tsc`/`state`，与 `state_of`/`runs_of` 同形，不取 RUNQ）。
> 对账：670+1=671、U4 76+1=77。

> **2026-12-26（ADR-860 阶段 B 首片：启动期动态表与信号表去静态）**：`memory/dyntable` U2 0→3，总计 671→674（U2 159→162）。
> 新增 `BootTable::adopt` 的 `write_bytes` 清零与 `u32s`/`u64s` 两处 `from_raw_parts` 视图；指针来源是 `alloc_boot_contig` 返回的 MOD_BOOT 连续页（启动期单核独占、发布前清零、永不归还），读者 Acquire 取基址后切片、区间 checked 核界。`sched/signal` 改为动态表后 **0 处 unsafe**（不再新增段）。
> 对账：671+3=674、U2 159+3=162。
>
> **2026-12-26（ADR-861 阶段 B 第二片：dyntable 提升叶模块 + 定时器表去静态）**：`memory/dyntable` 改名为顶层叶模块 `dyntable`，并 +1 处 U2（`BootSlice::as_mut_slice` 的 `from_raw_parts_mut`，锁保护普通结构体槽）；`dyntable` U2 3→4，总计 674→675（U2 162→163）。`time/timer` 改为动态表后仍 **0 处 unsafe**（不再新增段）。
> 对账：674+1=675、U2 162+1=163。
>
> **2026-12-26（ADR-863 阶段 B 第三片：等待队列表去静态）**：`dyntable` +1 处 U2（`BootSlice::get` 的单元素只读共享引用；BootSlice 存进 `Once` 后只以 `&self` 读，`idx < len`、`T: Sync`），`dyntable` U2 4→5，总计 675→676（U2 163→164）。`sync` 改为动态表后仍 **0 处 unsafe**（不再新增段）。
> 对账：675+1=676、U2 163+1=164。

> **2026-12-26（ADR-864 阶段 B 第四片：per-CPU order-0 页帧缓存）**：`memory/mm` +2 处 U2（`fi_set_cached` 的 `flags` 读改写、`fi_cached` 的只读 `flags` 检查），总计 676→678（U2 164→166）。
> 两处均在 PMM 锁（rank 30）内访问 `frame_info` 的 HHDM 元数组；先检查 `frame_info` 已接管且 `f < frame_info_frames`，指针来源与生命周期沿用既有 `fi_*` 族。
> 对账：676+2=678、U2 164+2=166。`memory/pcp`（纯 `FrameCache`）0 处 unsafe。

> **2026-12-27（ADR-867 阶段 B 第六片：大对象页粒度分配与复用）**：`memory/heap` U2 5→7（`try_alloc_large` 读同页数自由表 next、`dealloc_large` 写同页数自由表 next），`ktests/memory/heap` U6 6→10（大对象 ktest 的首尾写入、回读与两次 dealloc），总计 678→684（U2 166→168、U6 51→55）。
> 新增指针来源均为 heap 窗口内页对齐大槽（≥ 1 页 = 4096 字节），读/写在 `HEAP(10)` 锁内，释放时以 `slot_plan` 同页数校验长度；`memory/large`（纯策略）与 `crates/host-large` 0 处 unsafe。
> 对账：678+2+4=684、U2 166+2=168、U6 51+4=55。

> **2026-12-27（ADR-879 阶段 C C10：Core ELF64 生成与 HHDM 页读）**：`arch/x86_64/fpu` +1 U1（`save_fx` 的 `fxsave` asm）、+1 U2（`restore_fx`/`save_fx` 的暂存区指针读写）；`memory/mm` +2 U1（两处 `aspace_cr3_read` 读真 CR3）、+3 U2（`user_pages_walk` 与 `read_user_page` 页表项只读解引用及 HHDM 整页拷贝）；总计 684 → 691（U1 148 → 151、U2 168 → 172）。
> **2026-12-29（ADR-894 S2.5c 前置：文件背 mmap 与可执行映射）**：`memory/mm` +5 U2（`lazy_new_file_group` 的 HHDM 填页视图 `from_raw_parts_mut` 与匿名清零 `write_bytes`，demand_zero_try 同律：p 来自 phys_alloc、HHDM 覆盖全部 max_phys、页对齐、帧此刻归填充路径独占，填充在 mm 锁外的 syscall 上下文跑；`lazy_leaf_executable` 的只读页表遍历，lazy_leaf_writable 同律；片 b AS-aware：`mprotect_range` 与 `lazy_release` AS 分支的页表遍历，AspaceMapping::Drop 同律）；`user/init` muslprobe +2 U5（`handle_of_role` ROLE_JOB/ROLE_LOG 两次角色读取，内核映射的只读 StartupInfo 页）。总计 718→725（U2 172→177、U5 251→253）。
> 对账：718+5+2=725、U2 172+5=177、U5 251+2=253。
> **2026-12-29（ADR-896 S3.2：Ring3 块设备与安装工具链）**：`user/runtime` +4 U5（blockdev 122–125 四个 syscall 调用块，用户缓冲由 safe 封装先核长度/对齐）；`user/aurora-tools/bin/{mkfs_aurora,parttool,aurora_install}` 各 +2 U5（入口从内核校验过的只读 SI 页取 console/argv，指针来源与边界由 runtime `si_page`/`args_at` 保证）；`user/installprobe` +2 U5（自家 `.slots` `[u64;48]` 的 `read_volatile`/`write_volatile`，`index<48` 已判界、单线程）。总计 725→737（U5 253→265）。
> 对账：725+4+6+2=737、U5 253+12=265。
> **2026-12-29（ADR-903 S2.4 续：每进程 cwd 与 BusyBox 文本/归档工具）**：`user/runtime` +2 U5（`getcwd` 128 / `chdir` 129 的 `syscall_abi` 调用块；`buf` 与 `path` 指针来自调用方切片，safe 封装先核非空/长度上限，生命周期到调用返回，ring3 上下文）。总计 749→751（U5 275→277）。
> 对账：749+2=751、U5 275+2=277。
总计 751 处。U1 163 · U2 177 · U3 2 · U4 77 · U5 277 · U6 55

> **2026-12-18（修复㉕㉖，ADR-079 补记六）：`instructions` 4 → 5（U1 146 → 147），总计 666 → 667。**
> 新增 `rdtsc`：只读时间戳计数器（`nomem` + `preserves_flags`，不标 readonly/pure——TSC 每次读都不同）。
> 收进环外叶模块的理由与第二十八片 `sync -> instructions` 相同：`diagnostics`（串口行锁）与
> `driver`（virtio MSI-X 旗子等待）的有界等待要周期读数，而 `diagnostics/driver -> time/arch`
> 是 ADR-044 棘轮钉死的环内边，直接调 `time::tsc` 首版实测撞红（35>32、5>3、59>56、21>19）。
> 对账：666+1=667、U1 146+1=147。

> **2026-12-16（内核警告清零）：** `memory/mm` 4 处 `unsafe { &raw const __text_* }` 去掉冗余 unsafe 块
> （U2 67 → 63），`sync/mod` `OpenSpinLock::drop` 的原子 store 不再包 unsafe（U4 5 → 4）；
> 总计 671 → 666。

> **2026-12-15（ADR-760 第四十六片）：`boot/limine` 9 → 7（U2 7 → 5），总计 686 → 684。**
> 收的是 memmap 那两张表：`read_initrd` 的包含判定与 `framebuffer_memmap` 原来各留一处
> `unsafe { &*e }` / `e.as_ref()`，理由写的是"`mmap` 的类型是 `&[*const MemmapEntry]`，
> 由禁改区 `mm` 定死"。但**形状动不了不等于解引用动不了**：`PtrArray::new(slice.as_ptr(),
> slice.len())` 只存值不解引用，把"元素是指针、长度由响应给出、内存在内核生命周期内稳定"
> 这条前提收进第二十七片已有的那个类型。两处 SAFETY 说明各归一处，两处 unsafe 消失。
> 对账：686−2=684、U2 164−2=162。
>
> **2026-12-15（ADR-760 第四十一片）：`sched/user` 28 → 19（U4 8 → 0、U5 6 → 5），总计 708 → 699。**
> 两簇都是"同一个形状在本文件里又写了一遍"：`PROG: AtomicU64` + `ProgCell(UnsafeCell<Option<UserProg>>)`
> 迁进 `Once<UserProg>`（1 处 `unsafe impl Sync` + 3 处解 cell），本文件私有的
> `Scratch(UnsafeCell<[u8; COPY_MAX]>)` 迁进第二十六片就有的 `crate::scratch::Scratch`
> （1 处 `unsafe impl Sync` + 3 处 `&mut *cell.get()`）。`probe_copy_from` 里两个相邻
> `unsafe {}` 块并成一个，U5 −1。对账：708−9=699、U4 104−8=96、U5 235−1=234。
>
> **2026-12-15（ADR-760 第四十片）：`sched/mod` U2 11 → 10，总计 709 → 708。**
> 删掉的是 `stack_case_mark` 里那段 64 字节基线探针（`from_raw_parts` + `all(|b| b == 0xA5)`）。
> 探针的判据本身不成立：内存内容只能证明「填过」，证明不了「没填过」 —— 碰巧全是 0xA5 的
> 旧数据会被当成有基线（读出一个假的最深值），被踩穿到底的栈会被当成没基线（正好漏掉最严重的
> 那一次）。换成 `Task::filled` 字段后两个方向都成立；且该字段在 `init_boot_task` 整体覆盖
> slot 0 时被显式带过来，所以 78 处用例结束都不再清掉这条栈的历史（片 39 那次 29,920 → 17,080
> 的回退正是它造成的）。对账：709−1=708、U2 166−1=165。
>
> **2026-12-14（ADR-760）七刀**：`filesystem/block_notify` 2 → **0**（账本放进 `IrqSpinLock<State>`）·
> `filesystem/vfs_ro` 30 → **0**（dentry/inode/superblock/页缓存四表各进锁）·
> `time/timer` 14 → **0**（定时器表与下半部队列进锁，保持 `new_isr_taken` + `RANK_TIMER`）·
> `filesystem/block_io` 14 → **0**（两个批量池合并进 `IrqSpinLock<BlockQueues>`，仍是同一把 `RANK_BLOCK`）·
> `network/socket` 6 → **0**（重传池进 `IrqSpinLock<[...; 192]>`；再把 `SocketTcp` 的 `UnsafeCell`
> 换成 `Cell`、`MAC_OF` 的 `AtomicU64`+`transmute` 换成 `Once<fn(..)>`，这就是第九片）·
> `bus/acpi` U4 6 → **0**、`bus/pci` U4 7 → **0**（两块"启动期写一次、之后只读"进新的 `Once<T>`）。
> 对账：933−63=870，再 −10=860，再 −4=856；U4 258−63=195，再 −12=183，再 −3=180；
> U2 219−1=218；`Once<T>` 自身带 3 处（U4 1 + U2 2）。
>
> **2026-12-14（ADR-760）第十三刀：DMA 访问走窗口、`ahci::RING` 进 `Once`**：
> `driver/mod` 的 U3 9 → **0**（`dma_read8/16/32`、`dma_write8/16/32`、`dma_copy_in`、`dma_fill`、
> `dma_copy_out` 原来是「`at()` 算裸地址 + 各自 `read_volatile`/`write_volatile`」，现在
> `DmaEntry` 多一个 `win: MmioWindow` 字段、九个访问器只调 `e.win.*`——对齐、越界、volatile
> 三件事自此只有 `bus/hw` 一份实现）· `driver/ahci` U4 9 → **4**（`RING` 从
> `UnsafeCell<Option<Ring>>` + `unsafe impl Sync` 换成 `Once<Ring>`；剩 4 处全是 `ARM`）。
> 对账：838−9−5=824；U3 13−9=4；U4 180−5=175。
>
> **2026-12-14（ADR-760）第十四刀：`driver/virtio` 清零**：`DEVS: [DevCell; 4]` 与
> `NET_DEV: NetCell`（都是 `UnsafeCell<Option<T>>` + `unsafe impl Sync`）换成
> `[Once<Bound>; 4]` 与 `Once<Net>`——注释原本写的就是"槽在 bind 后不再换 `Bound`"、
> "只有 BSP 在驱动路径上取用"，两句都是 `Once` 的契约。文件加
> `#![forbid(unsafe_code)]`（`driver` 下第一个）。
> 对账：824−8=816；U4 175−8=167。
>
> **2026-12-14（ADR-760）第十五刀：`driver/nvme` 清零**：`State { io_lock, inner }` 里
> `inner` 在锁**外面**，`with_io` 靠 `&raw const st.inner as *mut InnerState` 再
> `unsafe { &mut *p }` 拿可变视图——保证只是一句 SAFETY 注释。改成
> `OpenSpinLock<IoPair { inner, io }>` + `static STATE: Once<...>` 之后，两处 `unsafe`
> 一起消失，"碰 `inner` 必须先拿这把锁"进了类型。5 处（U4 4 + U2 1）全清，
> 文件加 `#![forbid(unsafe_code)]`。
> 对账：816−5=811；U2 200−1=199；U4 167−4=163。
>
> **2026-12-14（ADR-760）第十六刀：`driver/xhci` 清零**：`StateCell(UnsafeCell<Option<State>>)`
> + `unsafe impl Sync` + 一把 `STATE_LOCK: IrqSpinLock<()>` 在旁边守着，两处访问各写一个
> `unsafe { &mut *STATE.0.get() }`。合成 `static STATE: IrqSpinLock<Option<State>>` 之后，
> `g.get()` 直接就是那个 `&mut`，`RANK_GROW` 与 `new_isr_taken` 全部不变。
> 文件加 `#![forbid(unsafe_code)]`。对账：811−3=808；U4 163−3=160。
>
> **2026-12-14（ADR-760）第十七刀：`irq/mod` 清零 —— 第一张"ISR 里也要读"的表**：
> 前十六刀收的都是任务上下文里的静态量；这张不一样：`dispatch` 跑在中断上下文，
> 它必须能在"任何持锁任务被打断"的情况下拿到表。所以 `TableCell(UnsafeCell<Table>)`
> + `unsafe impl Sync` 不能照抄 `driver.rs` 那种"建/撤门口挡 ISR"的理由，
> 只能真的换成锁：`static TABLE: IrqSpinLock<Table>`，新等级 `RANK_IRQ = 70`（最内层）。
> 9 处一次清零，文件加 `#![forbid(unsafe_code)]`。对账：808−9=799；U4 160−9=151。
>
> **2026-12-14（ADR-760）第十八刀：`driver/mod` 清零 —— 两座"无锁但声明 Sync"的表**：
> `TABLE`（MMIO/DMA 句柄表）与 `REGISTRY`（驱动注册表）都靠一句"只在 BSP 初始化期写"活着。
> 那句话对**写**成立，对**读**不成立：`dma_read8` 这类访问器会在驱动自己的中断处理里被调。
> 合成 `IrqSpinLock`（新等级 `RANK_DRIVER_TABLE=45`）后 17 处清零。
> 结构上的要点有两个：`mmio_of` 返回 `&MmioEntry` 不能跨锁，改成在锁内跑闭包；
> `probe_device` 在锁内调 probe 链会撞**同 rank** 的 `TABLE`，改成先快照到栈上再出锁。
> **这一片没能加 `#![forbid(unsafe_code)]`**：`mod.rs` 上的 inner attribute 管着整个
> `driver` 模块树，会把 `ahci.rs` 那 4 处 `ARM` 一起判死（实测 4+2 条错）。属性要等 ahci 清零。
> 对账：799−17=782；U4 151−17=134。
>
> **2026-12-14（ADR-760）第十九刀：`driver/ahci` 清零 —— `driver` 整棵树进 forbid**：
> `ARM: ArmCell(UnsafeCell<Option<IrqHandle>>)` + `unsafe impl Sync`，`arm_irq` 写、
> `irq_handle` 读（含顶半）、`disarm_irq_for_test` 置回 `None`。
> 句柄只有三个整数，所以整件事退化成**一个 `AtomicU64` 的打包/解包**
> （`[63:32] gen | [31:8] slot | [7:0] vector`，`0` 作 `None` 哨兵——世代号从 1 起永不为 0）。
> 顶半读它不再需要锁、不需要 rank，也不会与写方互等。4 处清零。
> **更重要的是它解掉了第十八片那个死结**：`driver/mod.rs` 的 `#![forbid(unsafe_code)]`
> 管整棵模块树，之前加不上就是因为这 4 处。现在加上了，`mod/ahci/virtio/nvme/xhci`
> 五个文件一起被这条属性守着。
> 对账：782−4=778；U4 134−4=130。
>
> **2026-12-14（ADR-760）第二十刀：`PerCpu<T, N>` 落地，`arch/x86_64/smp` 17 → 11**：
> 这个文件里有两个同形的静态量——`AP_ARGS: [ApBootCell; MAX_CPUS]`（`UnsafeCell` 数组 +
> `unsafe impl Sync`）和 `AP_ROLE: RoleCell(UnsafeCell<Option<fn()>>)`。前者是教科书级的
> **每 CPU 一份**（BSP 写"别人的槽"、AP 读"自己的槽"，两者不重叠），后者是**单点写、
> 相位期间只读**的可重写句柄。前者进新类型 `PerCpu<ApBoot, MAX_CPUS>`，后者进
> `AtomicUsize`（`0` 作 `None` 哨兵，与第十九片 `ARM` 同一招式）。
> 抽象自身 +3（`percpu` 的 `Sync` impl、`try_get`、`set`），故净 −3。
> 对账：778−3=775；U2 199+4=203、U4 130−7=123。
>
> **2026-12-14（ADR-760）第二十一片：`cli`/`sti`/`hlt` 收进 `arch/x86_64/instructions`**：
> 三条指令各包一次安全函数，`apic` 与 `smp` 的 8 处 asm 全部变成普通调用。
> 同片把 `apic` 的 `STATE_COPY`（`UnsafeCell<Option<State>>` + `unsafe impl Sync`
> + 一个 `AtomicU64` 存在性哨兵）换成 `Once<State>`——"写一次""之后只读"
> "初始化了没有"本来是一件事，不该由三个东西分别表达。
> 这一片的产物不是"少了几处"，而是**这 8 处从此只在这一个文件里被审计**：
> `instructions.rs` 没有状态、没有锁、没有指针，`nomem, nostack` 三条都在
> 一次屏幕内看得完。
> `apic` 9 → 2、`smp` 11 → 7、`instructions` 自身 4，净 −7。
> 对账：775−7=768；U1 159−4=155、U4 123−3=120。
>
> **2026-12-14（ADR-760）第二十二片：`boot/limine` 的两个 `unsafe fn` 改回安全函数**：
> `response<T>()` 与 `memmap_slice()` 原来都写着 `unsafe`，但它们的 `# Safety` 段
> 说的是**同一条 bootloader 契约**（"响应在移交控制权前写入、之后在内核生命周期内稳定"）。
> 那不是调用方的义务——调用方（`get()`）拿不出任何额外信息来满足它，只是把同一句话
> 抄了六遍。改法：把契约写进函数体一次，六个调用点回到纯安全代码。
> 同片还发现 `memmap_slice` 有个更实际的问题：它作为 `unsafe fn` 时，
> "base 非空、条目数在界内"这两条前提散在两个调用点各判一遍；改安全函数后
> 兜底收进函数体（结果不变，但"协议没兑现"从 UB 变成空切片）。
> 19 → 11（另 4 处 U3 未动），净 −8。
> 对账：768−8=760；U2 203−8=195。
>
> **2026-12-14（ADR-760）第二十三片：崩溃路径也能用 `instructions`，`initramfs` 清零**：
> 两件事形状不同，合在一片是因为都只有个位数。
> 一是 `capture` 的 4 处 `cli`/`cli_hlt` 换成 `instructions::` 调用。原来它们留在原处
> 的理由是"崩溃路径故意无锁"——但那条理由管的是 `UnsafeCell` 与锁，不是指令：
> 调一条不碰内存的指令在崩溃上下文里没有任何额外约束，和任务上下文里一模一样。
> 二是 `filesystem/initramfs` 的 `static mut ROOT` 进 `Once`，整段登记删除。
> 对账：760−6=754；U1 155−4=151、U2 195−2=193。
>
> **2026-12-14（ADR-760）第二十四片：`hooks` 的 `Once` + `DEFAULTS`，`fs_open` 的 `AtomicU8`**：
> 两处都不是"数据进锁"，而是两块**根本不需要锁**的静态量被写成了需要 `unsafe` 的样子。
> `arch/hooks` 的 `HooksCell` 换 `Once<SchedHooks>` + `static DEFAULTS`（3 → 0，文件进 forbid），
> `filesystem/fs_open` 的 `static mut ROOT_PORT` 换 `AtomicU8`（2 → 0）。
> 净 −5：754−5=749；U2 193−2=191、U4 120−3=117。
>
> **2026-12-14（ADR-760）第二十五片：`dealloc_small` 并进 `dealloc`，`MP_SNAP` 进 `Once`**：
> 两处都不是"数据进锁"，而是**两个函数/两段声明之间的搬运成本**。
> `memory/heap` 的 `pub unsafe fn dealloc_small` 唯一调用点就在同一个文件的 `dealloc` 里，
> "`unsafe fn` 声明 + 调用块的 `unsafe`"这一对并进 `dealloc` 之后一起消失（7 → 5）。
> `main` 的 `MP_SNAP` 3 处收进 `Once<limine::Mp>`（7 → 2）。
> 净 −5：749−5=744；U2 191−2=189、U4 117−3=114。
>
> **2026-12-14（ADR-760）第二十六片：`Scratch<T>` 落地，四处静态缓冲迁过去**：
> 这一片不是"数据进锁"，恰恰相反——它处理的是**数据不能进锁、也不该进锁**的那一类：
> 101 KiB（TUF 区）/ 113 扇区（签名包）/ 32 KiB（ktest ELF）三块缓冲区，
> 都远超 `LARGE_MAX = 2048`，也远超 16 KiB 内核栈，只能放静态区。
> 原来的写法一律是 `struct X(UnsafeCell<..>) + unsafe impl Sync` + 一句注释说
> "只有一个访问者 / 借用不出本次调用"。新建 `kernel/src/scratch.rs` 把这个形状固定成
> 一个类型：`Scratch<T>` 内部只有 `AtomicBool busy` + `UnsafeCell<T>`，
> 对外唯一入口 `with(|&mut T| -> R) -> Option<R>`——CAS 拿到独占才给 `&mut`，
> 借用活不过闭包，占用时返回 `None` 而不是自旋。
> **它不是锁**：不关中断、不自旋、不参与锁序，所以 `with` 的闭包里取锁、读盘
> （TUF 区读 25 次盘）都不破坏 `RANK_*`。
> 迁移四处：`main` 的 `BOOT_PKG_BUF` 2 → **0**、`update_gate` 的 `TUF_REGION` 2 → **0**、
> `ktests/security/sign` 的 `PKG_BUF` 2 → **0**、`ktests/syscall/elf` 的 `ELF_BUF` 2 → **0**；
> `Scratch` 自身 2 处（`unsafe impl Sync` U4 + `with` 里 `&mut *` U2）。
> 净 −6：744−6=738；U4 114−8+1=107、U2 189+1=190。
> 留一处没迁：`ktests/storage/fs` 的 `ELF_DISK`（1 处 U4）。`t_fat32_exec` 是一整个大函数，
> 迁 `Scratch` 要把后半段连同嵌套闭包整体包进去，改动面与收益不成比例。
>
> **2026-12-14（ADR-760）第二十七片：`boot/limine` 的"指针数组"收进 `PtrArray<T>`**：
> 这一片收的是**第二十二片自己留下的那句话**。当时 census 写着三处（203/206/512）形状一样、
> "能合成 1 处，但那样 `&*p` 会变成循环里的 `as_ref()`——处数不变，只是换了位置。
> 没有收益就不动"。**这个判断只对了一半**：单个消费者确实没收益，但把
> "取第 i 个指针 + 解引用"收进一个**类型**之后，modules/cpus/framebuffers 三个消费者
> 共用同一次 `unsafe`，于是净 −4 而不是 0。
> 另外两处：`bootloader_name` 的逐字节读 + `from_raw_parts` 收进 `read_printable_bytes`（−1）；
> `release_mp_cpu` 的两个不安全块合成一个（−1，声明那处不动）。
> 净 −6：738−6=732；U2 190−4=186、U3 4−2=2。
>
> **2026-12-14（ADR-760）第二十八刀：`instructions` 下沉到 crate 根**：
> `kernel/src/arch/x86_64/instructions.rs` → `kernel/src/instructions.rs`。四处 `pub fn` 一字未改，
> 改的是**位置**：`sync` 的自旋窗口要裸 `sti`/`cli`，而 `sync -> arch` 是环内边，加站点就撞棘轮；
> 本模块只依赖 `core`，所以 `sync -> instructions` 是环外单向边。
> `sync/mod` 的 `open_window_raw`/`close_window_raw` 两处 `asm!` 换成 `instructions::sti()`/`cli()`。
> **`save_and_cli` 的 `pushfq; pop; cli` 保留**：它要"读旧 EFLAGS 再清 IF"在**一次** `asm!` 里完成，
> 拆成 `save_flags() + cli()` 会在中间留一个"保存的是哪一刻的标志"的插入点。
> 净 −2：732−2=730；U1 149。
>
> **2026-12-14（ADR-760）第二十九刀：`crate::port` 落地，`bus/hw` 与 `diag/serial` 的端口 I/O 合一**：
> 六条 `in`/`out`（8/16/32 位）只留一份实现；`bus/hw` 的 `outb/inb/outw/inw/outl/inl` 与
> `diag/serial` 的 `out8/in8/out16` 改成 `pub use ... as ...` 的 re-export——**旧名字保留，调用点一个字未改**
> （`bus/pci`、`driver/fw_cfg`、`diag/exit`、`input/kbd` 全部不动）。
> `bus/hw` U1 6 → 0（剩 4 处 U2 是 MMIO）、`diag/serial` U1 3 → 0（整段登记删除）、`port` 自身 6 处。
> **2026-12-14（ADR-760）第三十片：栈水位哨兵（本次是记账上升，不是收拢）**：
> `spawn_inner` 在建完栈、**写首次运行帧之前**把这段栈填满 `0xA5`；`release_owned_checked`
> 在 `drop(bag)`（= 撤映射）之前从低往高扫出第一个不等于 `0xA5` 的字节，`栈顶 − 它` 就是
> 这条栈历史上最深的一次用量。两处：`write_bytes`（`stack_fill`）与 `from_raw_parts`
> （`stack_used`），都在 `sched/mod`。
> 为什么值得破一次「只减不增」：`--features framebuffer` 那次 `#DF(8)` 只能从 `cr2` 反推出
> 「最后一次踩穿了多少」，回答不了 `STACK_PAGES = 4` 平时够不够——而那正是下一片要定的事。
> 另一条判据也由它给出：扫到 `used == cap` 就是**栈满**，即已经溢出，崩不崩只看下面还有没有洞。
> 净 **+2**：727+2=729；U2 186+2=188。**`STACK_PAGES` 定稿后这两处连同哨兵一起删**
> （欠账记在 ADR-760 §7 第 −1 条）。


| 类别 | 含义 | 处数 |
|---|---|---|
| U1 | 架构入口与特殊寄存器 | 149 |
| U2 | 页表、物理内存与 MMIO | 189 |
| U3 | DMA 与设备共享内存 | 2 |
| U4 | 并发共享状态与 UnsafeCell | 107 |
| U5 | 用户指针与地址空间访问 | 235 |
| U6 | 诊断路径的有限现场读取 | 51 |

> **口径**：本表是**全部 workspace 成员**（38 个包）的合计，含 `user/*` 用户态程序。
> 仅 `kernel/src` 的口径要另算：408 处（产品路径 349 + ktests 59）。
> 这份分解与上表对得上：732 − 321（`user/*`）− 59（`ktests`）= 352。
> 两个数不是一回事，历史上 531 / 543 / 784 都是某一轮的**中间态**，别再拿它们当"内核总数"；
> 543 那一版的分项（480+63）与包级读数差 56，第十七片按"能对上包级读数"的方式重算了一次。

### capability/handle

| 类别 | 行 | 形状 |
|---|---|---|
| U2 | 106 | `unsafe { core::mem::transmute(v as usize) }`（`PROC_OF` 函数指针存取） |
| U2 | 444 | `unsafe { core::slice::from_raw_parts(base as *const T, len) }`（`RawArray::as_slice`：slots/cells/free） |
| U2 | 453 | `unsafe { core::slice::from_raw_parts_mut(base as *mut T, len) }`（`RawArray::as_mut_slice`） |
| U2 | 662 | `unsafe { ... }`（`alloc_boot_table_block`：连续页清零并写 `IrqSpinLock<Table>`） |
| U2 | 706 | `unsafe { ... }`（`alloc_proc_table_block`：私有表连续页清零并写 `IrqSpinLock<Table>`） |
| U2 | 732 | `unsafe { &*(ptr as *const IrqSpinLock<Table>) }`（`table_at`：由 34 锁内发布的非零指针还原静态表锁） |
| U2 | 933 | `unsafe { ... }`（`FdTable::ensure` 清零新页块） |
| U2 | 953 | `unsafe { core::slice::from_raw_parts(base as *const u64, cap) }`（`FdTable::as_slice`） |
| U2 | 963 | `unsafe { core::slice::from_raw_parts_mut(base as *mut u64, cap) }`（`FdTable::as_mut_slice`） |
| U2 | 1043 | `unsafe { ... }`（`FdTable::grow` 拷贝旧表并清尾） |
| U2 | 1155 | `unsafe { ... }`（`FdTable::from_ptr` 清零新页块） |

ADR-179：句柄槽数组从 `.bss` 改为运行时分配，`FdTable` 五处（933/953/963/1043/1155）的指针来源为 `alloc_fd_table_pages`
分出的 MOD_BOOT 连续帧（永不归还），长度 `FD_TABLE_INIT`/`cap`，生命周期整个内核，访问在 `RANK_HANDLE(35)` 锁内。
ADR-766：`RawArray` 两处（444/453）的裸指针来自句柄表页块的槽/共享格/位图三段，长度由表的 `cap` 固定，
引导表块在启动期分配后永不移动、`Table` 的并发访问由 `RANK_HANDLE(35)` 表锁约束；私有表块在 `ensure_proc_table`
锁外分配、在 `RANK_HANDLE_TABLE(34)` 锁内安装，访问表本体时取 35；`alloc_boot_table_block`/`alloc_proc_table_block`
（662/706）只在第一次分配时由单线程（启动或持 34 安装前）调用，清零整块并原地写入 `IrqSpinLock<Table>`，
指针来源为 `alloc_handle_slots` 返回的 HHDM 连续页；`table_at`（732）只接受 34 锁内读到的非零指针，
其生命周期由 `release_proc_table` 在 34 锁内 `swap(0)` 后、等待持有 35 的读者退出再归还页块来保证。

### user/auicalc

| 类别 | 行 | 形状 |
|---|---|---|
| U4 | 160 | `unsafe impl<T> Sync for SingleThreaded<T> {}  impl<T> SingleThreaded<T> {` |
| U4 | 171 | `unsafe fn get(&self) -> &mut T { // SAFETY: 由调用方保证（见上）；"只有一个执行流"这一条由上面的 `Sync` 实现承担。 unsafe { &mut *self.0.get() }` |
| U4 | 173 | `unsafe { &mut *self.0.get() } } }` |
| U5 | 247 | `widgets: unsafe { core::mem::zeroed() }, // SAFETY: `RenderObject` 只含 `Rect`/`u32`/`bool`，全零合法。 objects: unsafe { core` |
| U5 | 249 | `objects: unsafe { core::mem::zeroed() }, old_nodes: [aui_core::ViewNode { kind: aui_core::NodeKind::Rect, payload: 0, ` |
| U1 | 307 | `unsafe fn sys4(nr: u64, a1: u64, a2: u64, a3: u64, a4: u64) -> u64 { let ret: u64; // SAFETY: 只有内核能处理这条中断；号走 rax、参数走 r` |
| U1 | 310 | `unsafe { core::arch::asm!( "int 0x80",` |
| U1 | 325 | `unsafe fn sys1(nr: u64, a1: u64) -> u64 { unsafe { sys4(nr, a1, 0, 0, 0) } }` |
| U5 | 326 | `unsafe { sys4(nr, a1, 0, 0, 0) } }` |
| U1 | 330 | `unsafe fn sys0(nr: u64) -> u64 { unsafe { sys4(nr, 0, 0, 0, 0) } }` |
| U5 | 331 | `unsafe { sys4(nr, 0, 0, 0, 0) } } /// **ADR-502**：两个参数的号（目前只用于 56 号 INPUT_READ）。` |
| U1 | 334 | `unsafe fn sys2(nr: u64, a1: u64, a2: u64) -> u64 { let ret: u64; unsafe {` |
| U1 | 336 | `unsafe { core::arch::asm!( "int 0x80",` |
| U5 | 427 | `let n = unsafe { sys1(SYS_DISPLAY_INFO, info.as_mut_ptr() as u64) }; SLOTS.info_ret.store(n, Ordering::Relaxed); // **` |
| U5 | 445 | `let surf = unsafe { sys4(SYS_SURFACE_CREATE, 240, 320, 0x01, 0) }; SLOTS.surface.store(surf, Ordering::Relaxed);` |
| U5 | 454 | `unsafe { core::ptr::write_volatile(RECT.get(), DirtyRect { w: 240, h: 320, x: 0, y: 0 }) }; let r = unsafe { core::ptr` |
| U5 | 455 | `let r = unsafe { core::ptr::read_volatile(RECT.get()) }; let early = unsafe { sys4(SYS_DISPLAY_PRESENT, surf, &r as *c` |
| U5 | 456 | `let early = unsafe { sys4(SYS_DISPLAY_PRESENT, surf, &r as *const DirtyRect as u64, 1, 0) }; SLOTS.present_early.store` |
| U5 | 474 | `let va = unsafe { sys4(SYS_ASPACE_MAP, surf, 0b01, 0, 0) }; SLOTS.mapped_va.store(va, Ordering::Relaxed); let base = v` |
| U5 | 489 | `let slice = unsafe { core::slice::from_raw_parts_mut(base, 240 * 320) }; let mut target = aui_render::MemoryTarget::ne` |
| U5 | 505 | `let comp = unsafe { COMP.get() }; if let Some(win) = comp.add_window(area) { let surf = aui_compositor::Surface {` |
| U5 | 508 | `pixels: unsafe { core::slice::from_raw_parts(base, 240 * 320) }, stride: 240, opaque: true,` |
| U5 | 524 | `let comp = unsafe { COMP.get() }; if let Some(win) = comp.add_window(area) { let surf = aui_compositor::Surface {` |
| U5 | 527 | `pixels: unsafe { core::slice::from_raw_parts(base, 240 * 320) }, stride: 240, opaque: true,` |
| U5 | 533 | `let cbuf = unsafe { COMP_PX.get() }; let cptr: *mut u32 = cbuf.as_mut_ptr(); let mut ct = aui_render::MemoryTarget::ne` |
| U5 | 537 | `let px0 = unsafe { cptr.read_volatile() }; SLOTS.comp_px.store(px0 as u64, Ordering::Relaxed); SLOTS.comp_wins.store(c` |
| U5 | 549 | `let red = unsafe { COMP_RED.get() }; for i in 0..(32 * 32) { red[i] = 0xFFFF_0000; } let over = aui_core::Rect {` |
| U5 | 559 | `pixels: unsafe { core::slice::from_raw_parts(red.as_ptr(), 32 * 32) }, stride: 32, opaque: true,` |
| U5 | 574 | `let green = unsafe { COMP_GRN.get() }; for i in 0..(32 * 32) { green[i] = 0xFF00_FF00; } let corner = aui_core::Rect {` |
| U5 | 584 | `pixels: unsafe { core::slice::from_raw_parts(green.as_ptr(), 32 * 32) }, stride: 32, opaque: true,` |
| U5 | 593 | `let px_clip = unsafe { cptr.add(60 * 64 + 60).read_volatile() }; SLOTS.comp_clip.store(px_clip as u64, Ordering::Relax` |
| U5 | 596 | `let px_edge = unsafe { cptr.add(63 * 64 + 63).read_volatile() }; SLOTS.comp_edge.store(px_edge as u64, Ordering::Relax` |
| U5 | 600 | `let px_over = unsafe { cptr.add(16 * 64 + 16).read_volatile() }; SLOTS.comp_over.store(px_over as u64, Ordering::Relax` |
| U5 | 602 | `let px_blit = unsafe { cptr.add(40 * 64 + 40).read_volatile() }; SLOTS.comp_blit.store(px_blit as u64, Ordering::Relax` |
| U5 | 620 | `let px_old = unsafe { cptr.add(0 * 64 + 0).read_volatile() }; let px_new = unsafe { cptr.add(28 * 64 + 28).read_volati` |
| U5 | 621 | `let px_new = unsafe { cptr.add(28 * 64 + 28).read_volatile() }; SLOTS.comp_old.store(px_old as u64, Ordering::Relaxed)` |
| U5 | 634 | `let px_closed = unsafe { cptr.add(60 * 64 + 60).read_volatile() }; SLOTS.comp_closed.store(px_closed as u64, Ordering:` |
| U5 | 654 | `let screen_bg = unsafe { base.read_volatile() }; let screen_red = unsafe { base.add(40 * 240 + 40).read_volatile() }; ` |
| U5 | 655 | `let screen_red = unsafe { base.add(40 * 240 + 40).read_volatile() }; SLOTS.screen_bg.store(screen_bg as u64, Ordering:` |
| U5 | 752 | `let v = unsafe { base.add((box_y as usize + yy) * 240 + xx).read_volatile() }; if v != 0xFF2A_2A2A && v != 0xFF10_3060` |
| U5 | 767 | `let c = unsafe { base.add((box_y as usize + 4) * 240 + cell_w + 4).read_volatile() }; SLOTS.ime_box.store(c as u64, Or` |
| U5 | 770 | `let d = unsafe { base.add((box_y as usize + 4) * 240 + 4).read_volatile() }; SLOTS.ime_sel.store(d as u64, Ordering::R` |
| U5 | 775 | `let a = unsafe { base.add(1 * 240 + 1).read_volatile() }; let b = unsafe { base.add(88 * 240 + 40).read_volatile() }; ` |
| U5 | 776 | `let b = unsafe { base.add(88 * 240 + 40).read_volatile() }; SLOTS.px_a.store(a as u64, Ordering::Relaxed); SLOTS.px_b.` |
| U5 | 783 | `let acq = unsafe { sys0(SYS_DISPLAY_ACQUIRE) }; SLOTS.acquire.store(acq, Ordering::Relaxed);` |
| U5 | 792 | `let ok = unsafe { sys4(SYS_DISPLAY_PRESENT, surf, &r as *const DirtyRect as u64, 1, 0) }; SLOTS.present.store(ok, Orde` |
| U5 | 806 | `let _ = unsafe { sys0(SYS_INPUT_GRAB) }; let mut calc2 = aui_calc::Calc::new(); let mut handled = 0u64;` |
| U5 | 814 | `let tt = unsafe { THREE_TREE.get() }; if !tt.init { tt.prev = aui_calc::draw(area2, &calc2, 0xFF20_2020, 0xFFE0_E0E0, ` |
| U5 | 827 | `if unsafe { sys0(SYS_INPUT_POLL) } == 0 { spins += 1; continue;` |
| U5 | 831 | `let got = unsafe { sys2(SYS_INPUT_READ, ev.as_mut_ptr() as u64, EVENT_BYTES) }; if got != 1 { spins += 1;` |
| U5 | 845 | `let router = unsafe { ROUTER.get() }; let down = router.on_button(Some(WIN_ID), true); let up = router.on_button(Some(` |
| U5 | 872 | `let _ = unsafe { sys0(SYS_INPUT_RELEASE) }; SLOTS.handled.store(handled, Ordering::Relaxed); // **ADR-680：第二次 tick —— ` |
| U5 | 913 | `let slice2 = unsafe { core::slice::from_raw_parts_mut(base, 240 * 320) }; let mut t2 = aui_render::MemoryTarget::new(s` |
| U5 | 947 | `let a = unsafe { base.add(2 * 64 + 2).read_volatile() }; let b = unsafe { base.add(2 * 64 + 12).read_volatile() }; SLO` |
| U5 | 948 | `let b = unsafe { base.add(2 * 64 + 12).read_volatile() }; SLOTS.px_a.store(a as u64, Ordering::Relaxed); SLOTS.px_b.st` |
| U5 | 963 | `let rel = unsafe { sys0(SYS_DISPLAY_RELEASE) }; SLOTS.release.store(30, Ordering::Relaxed); let _ = rel;` |
| U5 | 973 | `let _ = unsafe { sys1(SYS_SURFACE_DESTROY, surf) }; SLOTS.release.store(35, Ordering::Relaxed); // **ADR-503**：处理过的事件数` |
| U5 | 987 | `unsafe { sys1(SYS_EXIT, 0) }; loop { core::hint::spin_loop();` |
| U5 | 998 | `unsafe { sys1(SYS_EXIT, 1) }; loop { core::hint::spin_loop();` |

### user/mlprobe

| 类别 | 行 | 形状 |
|---|---|---|
| U1 | 107 | `core::arch::asm!("int 0x80", ...)` |
| U5 | 108 | `in("rdi") a1` 的安全块 |
| U1 | 143 | `core::arch::asm!("2: jmp 2b", ...)` （panic）|
| U1 | 149 | 同上 |

### ktests/storage/vfs_ro

| 类别 | 行 | 形状 |
|---|---|---|
| U6 | 1245 | `unsafe { &mut *core::ptr::addr_of_mut!(IMG) }` （判据的测试盘）|
| U6 | 1248 | `unsafe { &mut *core::ptr::addr_of_mut!(DST) }` （判据的读缓冲）|
| U6 | 2188 | `unsafe { &mut *core::ptr::addr_of_mut!(IMG) }` （ADR-250 迟到失效判据的 512 字节测试盘）|

ADR-194：`t_block_merge` 的两个 `static mut`。**故意进 `.bss` 而不进栈**：
64 KiB 栈数组会打穿内核栈（AGENTS.md 那条纪律），而 128 KiB static 会让收尾路径 HANG。
所以最终缩到 16 KiB + 8 KiB。两处都只在单核判据路径上读写，没有并发访问者。

ADR-250 新增的 512 字节 `IMG` 同样只在 `t_cache_invalidate_inflight` 的单核判据路径读写；
`InvalidateDuringRead` 只在第一次设备读时清缓存，用来证明迟到旧读不会重新填表。

**arch/hooks —— 已清零（第二十四刀）**

3 处：`HooksCell(UnsafeCell<SchedHooks>)` + `unsafe impl Sync` + 读/写各一处。
形状是"**装一次、之后只读**"，但比典型的 `Once` 多一条要求：**装之前也要能返回一份有效表**
（`sched()` 返回 `&'static SchedHooks`，不是 `Option`）。所以是 `Once<SchedHooks>` 加一份
`static DEFAULTS: SchedHooks`（全是空实现），`sched()` 写成
`HOOKS.get().unwrap_or(&DEFAULTS)`。调用方一行没改，整个文件进 `[forbid]`。

**这条值得记的**：`Once` 的标准形状是"要么返回 `Option`、要么调用方保证已装"。
当第三条路是"**没装时有一份默认实现**"时，`DEFAULTS` 比分流到 `Option` 便宜得多——
后者要改每个调用点，而且会让"未装 `sched`"从一份可用的桩退化成一条 `unwrap`。

### instructions

5 处（第二十一片新增，第二十八片从 `arch/x86_64/instructions.rs` 挪到 crate 根；
2026-12-18 修复㉕㉖新增 `rdtsc`，ADR-079 补记六）。
全文件就是五条 `pub fn`，一条指令一个：

```rust
pub fn cli()      { unsafe { asm!("cli",  options(nomem, nostack)) } }   // 57  ①
pub fn sti()      { unsafe { asm!("sti",  options(nomem, nostack)) } }   // 67  ②
pub fn hlt()      { unsafe { asm!("hlt",  options(nomem, nostack)) } }   // 77  ③
pub fn cli_hlt()  { unsafe { asm!("cli", "hlt", options(nomem, nostack)) } }  // 87  ④
pub fn rdtsc()    { unsafe { asm!("rdtsc", lateout("eax") lo, lateout("edx") hi, options(nomem, preserves_flags)) } }  // ⑤
```

⑤ `rdtsc` 只读时间戳计数器：不访问内存、不改条件码、不动栈。`nomem` + `preserves_flags`，
**不**标 `readonly`/`pure`——TSC 每次读都不同，标了 LLVM 会把两次读数合并（理由全文见
`time/tsc.rs` 头注，两处实现刻意同形）。它不序列化，调用方只把它用在有界等待的周期读数
（`diag/serial.rs` 行锁、`driver/virtio.rs` MSI-X 旗子），不拿它当严格序量具。
收进本模块的理由与㉘片相同：`diagnostics/driver -> time/arch` 是 ADR-044 棘轮钉死的
环内边，直接调 `time::tsc` 首版实测撞红；本模块只依赖 `core`，是环外单向边。

**为什么这三条是"安全函数"而不是 `unsafe fn`**：它们都只动 `EFLAGS.IF` 或让出 CPU，
不读写调用方的内存、不改栈、不需要任何指针前提。危险的从来不是"执行 cli"，
而是"在错误的地方执行 cli"——那是调用方的时序契约（比如"持锁期间不能开中断"），
类型签名管不了，写成 `unsafe fn` 只会把 8 个调用点各染一个 `unsafe`，
一处都保护不到。

④ `cli_hlt` 是 ①③ 的原子组合：单写成 `cli(); hlt();` 会留一个"中断被打开、
hlt 还没执行"的窗口（`sti` 后紧跟 `hlt` 有一个一代 CPU 的既有语义在兜底，
但用手写顺序表达不如用一条函数名表达）。

**为什么要挪出 `arch/x86_64/`**：`sync` 是全项目最底层的模块之一，它自旋窗口里的
`open_window_raw`/`close_window_raw` 需要裸 `sti`/`cli`，而 `sync -> arch` 是**环内边**
（`known_scc` 第一项），每加一处站点就撞 ADR-044 的棘轮。于是最底层模块只好自己写
`asm!`——"这三条指令不该让人写 unsafe"这条结论对它整个不适用。本模块不依赖任何东西，
所以 `sync -> instructions` 是环外单向边。归属上它仍是机器层（`owner = "arch"`），
只是层序上必须能垫在 `sync` 之下。

**一处形状接近但不能用它**：`sync::save_and_cli` 要"读 EFLAGS 再清 IF"在**一次** `asm!` 里完成，
拆开就会留下"保存的是哪一刻的标志"的疑点。那里保留自己的 `pushfq; pop; cli`。

**没有收进来的**：`invlpg`、CR 寄存器、MSR、`xsetbv`——它们改的是全局状态
（页表缓存、控制寄存器、型号寄存器），"什么时候调、参数对不对"决定正确性，
继续留 `unsafe fn`，并且继续留在 `arch/x86_64/cpu.rs`、`memory/mm.rs`、`fpu.rs` 里。


### arch/x86_64/apic

2 处（第二十一片，9 → 2）。剩下的都是 MMIO：

| 类别 | 行 | 形状 |
|---|---|---|
| U2 | 303 | `unsafe { core::ptr::read_volatile((base + off) as *const u32) } } ` |
| U2 | 309 | `unsafe { core::ptr::write_volatile((base + off) as *mut u32, v) }; } ` |

这两处等的不是本片，是方案 2 的 `Mmio<T>`——而且它得是 **arch 自己的**一层，
不能借 `bus/hw` 的 `MmioWindow`：`bus` 依赖 `arch`（端口 I/O、APIC 都在 arch 侧），
反着来就是环。

### arch/x86_64/cpu

| 类别 | 行 | 形状 |
|---|---|---|
| U1 | 51 | `unsafe { core::arch::asm!("mov {}, cr4", out(reg) cr4, options(nomem, preserves_flags)); // 只加要加的位，绝不整份覆盖：boot` |
| U1 | 66 | `unsafe { core::arch::asm!("mov {}, cr4", out(reg) v, options(nomem, preserves_flags)) }; v }` |
| U1 | 91 | `unsafe { core::arch::asm!("rdmsr", in("ecx") msr, lateout("eax") lo, lateout("edx") hi, options(nomem, preserv` |
| U1 | 101 | `unsafe { core::arch::asm!("wrmsr", in("ecx") msr, in("eax") v as u32, in("edx") (v >> 32) as u32, options(nome` |
| U1 | 114 | `unsafe { let mut v: u64; core::arch::asm!("mov {}, cr4", out(reg) v, options(nomem, preserves_flags));` |

### scratch

| 类别 | 行 | 形状 |
|---|---|---|
| U4 | 45 | `unsafe impl<T: Send> Sync for Scratch<T> {}` |
| U2 | 67 | `let r = f(unsafe { &mut *self.buf.get() });` （`with` 里 CAS 成功后的那次独占借用）|

**这个模块就是 `UnsafeCell` + `unsafe impl Sync` 那一族的收口。** ADR-760 之前，
每一块"放静态区、只借一会儿"的缓冲都自己写一遍：一个 `struct X(UnsafeCell<[u8; N]>)`、
一句 `unsafe impl Sync`、一行 `unsafe { &mut *X.0.get() }`、再加一段注释说明
"只有一个访问者""借用不出本次调用"。三份这样的代码长在三个文件里，
"只有一次访问"这句话只有 grep 能核。

`Scratch<T>` 把它固定成一个类型：

```rust
pub struct Scratch<T> { busy: AtomicBool, buf: UnsafeCell<T> }
pub fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> Option<R>
```

三条设计判断：

- **`T: Send` 而不是 `T: Send + Sync`**。`Scratch` 永远只把 `&mut T` 给一个人，
  从不共享 `&T`，所以元素只需要能跨线程搬，不需要能并发读。
- **`None` 而不自旋**。占用时的正确动作取决于调用方（启动期是 bug → fatal，
  ktest 是这条用例自己失效 → 返回 false），库里猜不出来。
- **不是锁**。不关中断、不抢 `RANK_*`、不制造顺序依赖。`update_gate` 的 25 次读盘
  就发生在 `with` 的闭包里。万一在 ISR 里被调，它只会返回 `None`，不会死锁。

四条不变量（比原来那三份注释加起来还少一条）：
`with` 是唯一访问路径 · 借用活不过闭包 · 同刻至多一个 `&mut T` · 占用必返回 `None`。
它们都由类型与 `compare_exchange` 表达，不再由注释表达。

不是免费：`T: Send` 是这个类型的实质约束（`limine::Mp` 那种全标量结构天然满足，
带裸指针的就不行），而且闭包里不能 `return`——要提前退出只能让闭包返回一个值。
后者在 `t_sig_package` 里体现得最明显：原来十二条篡改各写一个 `return false`，
现在全部变成"闭包返回 false"。

### percpu

3 处（第二十刀新增的抽象）。三处都在类型自己的实现里：

```rust
unsafe impl<T: Send, const N: usize> Sync for PerCpu<T, N> {}   // ①
// try_get 里：(*self.slots[cpu].v.get()).assume_init_ref()     // ②
// set 里：    *self.slots[cpu].v.get() = MaybeUninit::new(v)    // ③
```

这三处不是"还没收掉的债"，是**收债的成本**：它们替掉了 `smp` 的 6 处，而且从此
所有"每 CPU 一份"的静态量都只要写安全代码。①的理由是"不同槽可以被不同线程同时访问"
（`T: Send`：槽里的值会在 CPU 之间交接），②③的理由是"同一槽同一时刻只有一个 CPU"。
后一条类型系统表达不了（`cpu` 是调用方给的），所以它写在类型文档里，并明确说
**这是本类型验不了的那一半**——`crates/host-percpu` 的 9 条用例 + miri 只覆盖前一半
（布局、无伪共享、并发不别名）。

### arch/x86_64/smp

17 → 11（第二十刀）→ 7（第二十一片）→ **3**（第四十三片）。三个静态量，三种形状：

```rust
static AP_ARGS: PerCpu<ApBoot, MAX_CPUS>;   // 每 CPU 一份：BSP 写它那槽，AP 起来读自己的
static AP_ROLE: AtomicUsize;                // 可重写的单槽句柄：Release 写、Acquire 读，0 = None
static RACE: RaceCell;                      // 竞争用例的计数器：Relaxed 的 load + store
```

`AP_ARGS` 是**每 CPU 一份**：布局（每槽一条 cache line）、索引检查、"每槽同一时刻一个 CPU"
这三件事都由 `PerCpu` 管，读写各一行安全代码：`AP_ARGS.set(slot, ..)` / `AP_ARGS.get(cpu::self_slot())`。
要把地址交给 `limine::release_mp_cpu` 的地方用 `slot_ptr`（只算地址，解引用仍在协议实现里）。

`AP_ROLE` 是**可重写的单槽句柄**：每个相位开始时装一个 `fn()`，相位期间所有 AP 读，收齐回执后
清掉。`Once` 装不下（要能抹掉），也不该配锁（AP 在热路径里读）。它只有一个函数指针那么大，
所以退化成**一个原子字**：`AtomicUsize`，`0` 作 `None`，写 `Release`、读 `Acquire`。

`RACE` 是**故意要丢更新的计数器**（第四十三片）。原来是 `UnsafeCell<u64>` + `unsafe impl Sync`
+ `volatile` 读/写/清，4 处 unsafe。现在是一个 `#[repr(align(64))] struct RaceCell(AtomicU64)`：

```rust
fn race() -> &'static AtomicU64 { &RACE.0 }     // 零 unsafe：内部可变性由原子类型自己提供
let v = race().load(Ordering::Relaxed);
tsc::spin(RACE_GAP);
race().store(v + 1, Ordering::Relaxed);
```

**为什么原子量也照样丢**：丢更新来自"没有读改写"，不来自"没有原子量"。`fetch_add` 才丢不了；
一次 `load` + 一段自旋 + 一次 `store`，两个 CPU 照样读到同一个旧值、各自写回同一个新值。
为什么必须换：`UnsafeCell` + `volatile` 在 Rust/C++ 的内存模型下就是**数据竞争**，而数据竞争
是 UB —— 一件"只有靠 UB 才能观测到现象"的仪器，随时可能被优化器按 UB 处理掉，而它给出的数
看起来还很正常。用例的 `unlocked_lost > 0` 是这条的判据：真换成 `fetch_add`，它立刻变假。

剩下 3 处各有各的理由：

| 形状 | 处数 | 为什么不改 |
| --- | --- | --- |
| `ap_entry_gate` 读汇编符号 | 1 | 只此一处；改成 `fn ap_entry as usize` 能消掉它，但要推翻本文件"不依赖 fn 指针表示"那条注释，属单独裁决 |
| `limine::release_mp_cpu` | 1 | extern fn，无法消；能消的是它的实参（已改成 `slot_ptr`） |
| `transmute::<usize, fn()>`（`AP_ROLE` 读回） | 1 | 第二十片已把写侧做成 `AtomicUsize`；读侧要动相位协议才能消，单独一片 |

`asm!("hlt"/"cli"/"cli hlt")` 那 4 处已清零（第二十一片），调用点现在是
`instructions::hlt()` / `instructions::cli()` / `instructions::cli_hlt()`。


### arch/x86_64/trap

| 类别 | 行 | 形状 |
|---|---|---|
| U4 | 126 | `unsafe { let base = core::ptr::addr_of_mut!((*TABLES[slot].0.get()).tss) as *const u8; Some((` |
| U1 | 197 | `unsafe { core::arch::asm!("int {}", const VEC_RESCHED) }; } ` |
| U4 | 229 | `unsafe impl Sync for TablesSlot {}  static TABLES: [TablesSlot; crate::arch::x86_64::cpu::MAX_CPUS] = [const {` |
| U4 | 254 | `unsafe { &*TABLES[slot].0.get() } } ` |
| U4 | 267 | `unsafe { &mut *TABLES[slot].0.get() } } ` |
| U1 | 357 | `unsafe { isr_table[v] } } ` |
| U1 | 362 | `unsafe { isr_shootdown_gate[0] } } ` |
| U1 | 368 | `unsafe { isr_nmi_gate[0] } } ` |
| U1 | 428 | `unsafe { core::ptr::write_unaligned(core::ptr::addr_of_mut!(t.tss.ist[0]), ist1) }; #[cfg(feature = "kdump")] {` |
| U1 | 433 | `unsafe { core::ptr::write_unaligned(core::ptr::addr_of_mut!(t.tss.ist[1]), nmi_top) }; } ` |
| U1 | 478 | `unsafe { core::arch::asm!("lgdt [{}]", in(reg) &gdtr); flush_segments(SEL_CODE, SEL_DATA);` |
| U1 | 515 | `unsafe { core::ptr::write_unaligned(core::ptr::addr_of_mut!(t.tss.ist[0]), top) }; Ok(ExStackInfo { guard_va, stack_lo, stack_hi, top }) }` |
| U4 | 720 | `unsafe impl Sync for StatsTable {} static STATS: StatsTable = StatsTable(core::cell::UnsafeCell::new([const { new_row() }; crate::arch::x86_64::cpu::MAX_CPUS])); ` |
| U4 | 733 | `unsafe { &(*STATS.0.get())[slot] } } ` |
| U1 | 1227 | `unsafe { core::ptr::write_unaligned(core::ptr::addr_of_mut!(t.tss.rsp0), va) }; // 同一个值发布给快路径：`SYSCALL` 不查 TSS，硬件不给它换栈。 // **一个写入点喂两个消费者**，所以"rsp0 与快路径不同源"这种错法在结构上不会出现；` |
| U1 | 1273 | `pub unsafe extern "C" fn aurora_trap_entry(frame: &mut TrapFrame) { // P3/P5 的下界读数（新边界见 `isr_common` 出口那段的注释：不含异常桩的寄存器保存）。 // 取完就存进本 CPU 的行，致命出口那条路径要从这里回看。` |
| U1 | 1339 | `unsafe { core::arch::asm!("call pf_probe", in("rdi") addr, lateout("rax") ret, options(preserves_flags)); }` |
| U1 | 1371 | `unsafe { core::arch::asm!("cli", "hlt", options(nomem, nostack)) }; } }` |
| U4 | 1415 | `unsafe impl Sync for FastSlotCell {} static FAST_AREAS: [FastSlotCell; crate::arch::x86_64::cpu::MAX_CPUS] = [const { FastSlotCell(core::cell::UnsafeCell::new(FastArea {` |
| U4 | 1434 | `unsafe { &*FAST_AREAS[slot].0.get() } } ` |
| U4 | 1440 | `unsafe { &mut *FAST_AREAS[slot].0.get() } } ` |


### boot/limine

7 处（第二十七片 15 → 9，第四十六片 9 → 7）。分两类：

**① 每张表一次（4 处 U2）**——"协议给的裸指针数组 + 逐条解引用"原来在三个消费者里
各写一遍（modules 2 处、cpus 2 处、framebuffers 1 处），现在收进 `PtrArray<T>`：

| 类别 | 行 | 形状 |
|---|---|---|
| U2 | 311 | `unsafe { p.load(Ordering::Relaxed).cast_const().as_ref() }`（`response` 内部唯一一处）|
| U2 | 347 | `unsafe { (*self.base.add(i)).as_ref() }`（`PtrArray::get`，三张表共用）|
| U2 | 369 | `unsafe { while n < max { let b = p.add(n).read_volatile(); ... } }`（`read_printable_bytes`）|
| U2 | 638 | `unsafe { core::slice::from_raw_parts(base, n) }`（`memmap_slice` 内部唯一一处）|

第四十六片把 memmap 那两张表也收进了同一个类型：`read_initrd` 的包含判定与
`framebuffer_memmap` 各有一处 `&*e`，原来理由是"`&[*const MemmapEntry]` 这个形状由禁改区
`mm` 定死"，但**形状动不了不等于解引用动不了**——`PtrArray::new(slice.as_ptr(), slice.len())`
只存值不解引用，两处 `unsafe` 于是消失。代价是 memmap 条目也按 `'static` 借出（与另外三张表
同一条前提：协议未规定失效条件）。

`PtrArray::new` 是**安全函数**——它只存 `base`/`len`，不解引用。空 `base` 直接退化成
空数组，于是"响应里指针是 NULL"在消费者那边表现为"没有元素"，而不是一次 `null.add(i)`。
这一个决定同时替掉了 `modules`/`framebuffers` 两处 `is_null()` 早退和 `read_mp` 里
那句"上一步已排除空指针"的注释。

**② 一条不能合、一条不能改（1 处 U2 + 2 处 U3）**：

| 类别 | 行 | 形状 |
|---|---|---|
| U2 | 166 | `let b = unsafe { path.add(n).read_volatile() };`（`path_is_initrd` 的逐字节读）|
| U3 | 552 | `pub unsafe fn release_mp_cpu(p: *mut MpInfo, ...)`（声明）|
| U3 | 557 | 写 `extra_argument` + 用 release 语义发布入口（两块合一）|

- `path_is_initrd` **不能**并进 `read_printable_bytes`：那条路径要允许非 ASCII 字节经过
  （limine.conf 的路径前缀可以是中文），改成只收 ASCII 就不再等价。这是本片唯一一处
  "看着像同一个形状，实际不能合"的地方。
- `release_mp_cpu` 的签名收 `*mut MpInfo` 是在**表达前提**：调用方必须来自 MP 响应的
  `cpus` 数组。改成收 `u64` 能让声明那处消失，但前提也就从签名里消失了——
  而 `Mp::cpu_ptrs` 存整数**正是为了避免**"看起来像个合法引用"的错觉，不能一手做一手拆。
  内部两个块合成一个是纯收益：写字段与发布是同一件事的两半，拆成两块只是多一个声明点。
### bus/acpi

| 类别 | 行 | 形状 |
|---|---|---|
| U2 | 310 | `*o = unsafe { core::ptr::read_volatile((va as usize + i) as *const u8) }; } Ok(())` |

**ADR-760 第六片已收掉的 6 处 U4**：`SumCellSync(UnsafeCell<SumCell>)` + `unsafe impl Sync`
+ 一个手写的 `SUMMARY: AtomicU64` ready 哨兵（写一次、读一次），以及
`RefsCell(UnsafeCell<[Option<TableRef>; MAX_TABLES]>)` + `unsafe impl Sync`
（init 里逐个下标写、`table(i)` 按下标读）。现在分别是
`static SUMMARY: Once<Summary>` 与 `#[repr(C, align(64))] AlignedRefs(Once<[...]>)`：
哨兵由 `Once` 自己带，登记表**整份** `init` 一次（`refs` 是 `Copy`，init 后的遍历用副本）。
剩下这一处是读表字节的 volatile——它是硬件访问（U2），不是并发状态。

### bus/hw

| 类别 | 行 | 形状 |
|---|---|---|
| U2 | 44 | `Ok(unsafe { core::ptr::read_volatile((self.base + off as u64) as *const $t) })` —— `mmio_scalar!` 宏体 |
| U2 | 51 | `unsafe { core::ptr::write_volatile((self.base + off as u64) as *mut $t, v) }` —— 同一个宏体 |
| U2 | 103 | `unsafe { core::ptr::copy_nonoverlapping(...) }` —— `write_slice`，整行 memcpy |
| U2 | 120 | `unsafe { let dst = ...; for i in 0..n { write_volatile(...) } }` —— `write_each`，逐像素写 |

**ADR-760 第十一片：U2 7 → 4。** 原来 `read8/16/32`、`write8/16/32` 六个方法各带一个
`unsafe`（六份一模一样的指针换算），现在折进 `mmio_scalar!` 一个宏——**宏体只有十行，
它是这六个方法唯一的 unsafe 来源**，展开多少次都只有这一处需要审。

为什么不写泛型：`read_volatile` / `write_volatile` 没有泛型版本，用 trait 分派得写
六个 `unsafe fn`，审计面反而从 2 处变成 6 处。宏在这里是"少一处要用眼睛看的地方"。

新增 `write_each` 是给帧缓冲一行用的：源是 `AtomicU32` 数组，不能当内存块
`copy_nonoverlapping`（原子类型不是普通内存），只能逐字取出来写。

### port

| 类别 | 行 | 形状 |
|---|---|---|
| U1 | 43 | `unsafe { core::arch::asm!("out dx, al", in("dx") port, in("al") v, options(nomem, nostack, preserves_flags)) }` （`out8`）|
| U1 | 54 | `in al, dx`（`in8`）|
| U1 | 64 | `out dx, ax`（`out16`）|
| U1 | 74 | `in ax, dx`（`in16`）|
| U1 | 84 | `out dx, eax`（`out32`）|
| U1 | 94 | `in eax, dx`（`in32`）|

六处、六个函数，一个位宽一个。它们原来分两处住着：`bus/hw` 的 `outb/inb/outw/inw/outl/inl`
（U1 6）与 `diag/serial` 的 `out8/out16/in8`（U1 3）——**同一批指令写了两份**，
而且两份的注释还在解释同一件事。

**为什么包成安全函数**：与 `instructions` 同一条论证，但多一层。这些指令不访问内存、
不动栈、不改标志位（`options(nomem, nostack, preserves_flags)`）。它们**确实**有副作用
——写错端口会改设备状态——但那不是 UB，设备状态不在 Rust 的内存模型里。`unsafe`
在这里保护不了任何东西，它只会让人以为"写了 `unsafe` 就等于审过了端口号"。
真正的判据只有一条：**端口号是对的**，那只能由调用点的上下文回答。

**为什么不搬进 `arch/x86_64/`**：`arch` 已经依赖 `pci`（`bus/*`，CAM 回退路径）与
`diagnostics`（`diag/*`），端口 I/O 搬进去就是给环内边加站点。`port` 只依赖 `core`，
`bus -> port` 与 `diagnostics -> port` 都是环外单向边——与第二十八片同一个判断。

**一个刻意的选择：新模块按位宽命名，旧名字留成薄壳**。`bus/hw` 的历史名字是
`outb`/`inw`（b/w/l 后缀），`diag/serial` 是 `out8`/`out16`/`in8`；两套名字都有调用者，
而且都登记在各自的 `public_api` 里。所以两个文件各留一组 `#[inline]` 薄壳转发到 `crate::port`：
**接口一个字不动，实现只有一份**。

第一版写的是 `pub use crate::port::{...}`，被门禁当场打回：
`check_module_interfaces` 的 public_api 扫描**只认 `pub fn`，不认重导出**——
九条 `bus/hw 没有 pub 符号 outb` / `diag/serial 没有 pub 符号 in8` 一次报全。
这不是门禁的缺陷：登记表要能对应到"这个模块自己声明的接口"，重导出属于另一层事实。
薄壳是这份登记模型下唯一同时满足"接口不变"与"实现一份"的形状。

顺带记一条测量：`inw` 与 `out16` 目前**没有调用者**，但它们是 `public_api` 的登记项。
薄壳留着的代价是九行转发，删掉的代价是接口变动——按"本片只搬实现"的边界，留着。

### bus/pci

| 类别 | 行 | 形状 |
|---|---|---|
| U2 | 76 | `unsafe { core::ptr::read_volatile((va + o) as *const u32) } } None => {` |
| U2 | 95 | `unsafe { core::ptr::write_volatile((va + o) as *mut u32, v) } } None => {` |
| U2 | 212 | `unsafe { core::ptr::read_volatile((va + o) as *const u32) } } None => 0,` |

**ADR-760 第六片已收掉的 7 处 U4**：`TableCell(UnsafeCell<Option<(Info, [Dev; MAX_DEVICES])>>)`
与 `EcamCell(UnsafeCell<Option<MmioRegion>>)` 各带一个 `unsafe impl Sync`，
加上 `ecam_va` / `info` / `dev` 的三次解引用与两处 `*X.0.get() = Some(...)` 赋值。
现在 `static TABLE: Once<(Info, [Dev; MAX_DEVICES])>`、`static ECAM: Once<MmioRegion>`，
`init` 用 `Once::init`（重复初始化会回 `Err(v)` 并打一条 warn，不静默丢弃），
读侧一次 Acquire、不关中断。剩下 3 处都是 volatile 配置读写（U2）。

**为什么这两个模块适合 `Once` 而不是 `IrqSpinLock`**：读侧要出现在 probe、syscall 与日志里，
给它配锁等于每次读都 `cli` + 自旋；而写侧在单核启动期、任何并发读者出现之前，一次写完后
永不改写。这正是 `Once` 的形状——**发布一次，之后无锁读**。

### diag/crash

| 类别 | 行 | 形状 |
|---|---|---|
| U6 | 270 | `let next = unsafe { (fp as *const u64).read_volatile() }; // SAFETY: 同上，偏移在同一个已映射的帧内（rbp 指向帧头，+8 不会越出这一页的 //  ` |
| U6 | 273 | `let ret = unsafe { ((fp + 8) as *const u64).read_volatile() }; // 先记这一帧，再决定要不要往上走：这一层帧的返回地址是有效的，即使它的上一帧 // 的链断` |

> 以下段落是**已清零模块**的片段记录（原本挂在 `### diag/serial` 下；该模块于第二十九片清零，
> 标题随登记一起删除，段落留在这里）。

**display/frame（ADR-760 第十片 15 → 7，第十一片 7 → 0，已进 `[forbid]`）**

原来的 15 处分两段走的：8 处是 `static mut BACK / ROW_DIRTY / DIRTY_LO / DIRTY_HI` 的读写
（第十片改成 `AtomicU32 / AtomicBool / AtomicUsize`，Relaxed 在 x86 上就是普通 `mov`），
剩 7 处是 MMIO 的 `volatile` 读写（第十一片全部改走 `crate::hw::MmioWindow`）。

值得记的是**第十片为什么不用 `IrqSpinLock`**：逐像素绘制路径一次滚动是百万次写，
逐次 `cli` + CAS 会毁掉 ADR-525 的 0.285 ms/帧；而这里允许撕裂一帧、只不允许数据竞争，
所以原子类型（而不是锁）才是对的形状。

第十一片之后本文件 0 处，`#![forbid(unsafe_code)]` 在位。

**driver/xhci —— 已清零（第十六刀）**

`StateCell(UnsafeCell<Option<State>>)` + `unsafe impl Sync` + 一把独立的
`STATE_LOCK: IrqSpinLock<()>` —— §1 里那 37 个「包装 + 旁边一把锁」的标准形状。
两处访问（`bring_up`、`enable_slot`）各写一个 `unsafe { &mut *STATE.0.get() }`，
保证全在注释里。合成 `IrqSpinLock<Option<State>>` 后 `g.get()` 就是那个 `&mut`。

锁等级 `RANK_GROW(4)` 与 `new_isr_taken` 一个字没动 —— 那两条注释记着 ADR-213 的实测
（第一版用 `RANK_BLOCK(37)`，而 `bring_up` 在持锁时调 `alloc_dma` 取 VMM(20) ⇒
`L4 sync: 锁序违规，外层 rank=37 本次 rank=20` ⇒ 整机 39）。
**driver/ahci —— 已清零（第十九刀）**

4 处全是同一个东西：`ARM: ArmCell(UnsafeCell<Option<IrqHandle>>)` + `unsafe impl Sync`。
其中一处是 `arm_irq` 里的 `*ARM.0.get() = Some(h)`，一处是 `irq_handle()` 的读
（**顶半也走这条**），一处是 `disarm_irq_for_test` 的置 `None`。

这个形状 `Once` 装不下（`disarm` 要把值抹掉），但它也不需要锁：
`IrqHandle` 只有三个整数，整件事退化成**一个 `AtomicU64` 的打包/解包**：

```
[63:32] gen | [31:8] slot | [7:0] vector
```

`0` 作 `None` 的哨兵，依据是 `irq::Table::fresh_gen` 从 1 起、永不为 0
（`if g + 1 == 0 { 1 }`）。写用 `Release`、读用 `Acquire`——顶半读到的必须是一整份句柄，
不能是"新 slot 配旧 gen"那种半新半旧。

**这一片真正解掉的是第十八片那个死结**：`driver/mod.rs` 的 `#![forbid(unsafe_code)]`
管整棵模块树，之前加不上就是因为这 4 处；现在加上了，`mod/ahci/virtio/nvme/xhci`
五个文件一起被守着。这也是这一系列里**第一个"整棵子树"级的 forbid**，前十八片全是单文件。

**driver/mod —— 已清零（第十八刀）**

两座 `UnsafeCell`，都没锁，都写了 `unsafe impl Sync`，理由都是「只在 BSP 的驱动初始化与
ktest 序列里写；中断上下文在建表/撤表门口被 `WrongContext` 挡住」。

这个理由只挡写，不挡读：`dma_read8`/`dma_read32` 这些访问器会被驱动自己的 ISR 调用，
那时 BSP 完全可能在任务上下文里跑 `alloc_dma`。所以问题不是"有没有并发写者"，
而是"读侧要不要排他"——要。

改法三处比"换个类型"要多想一步：

1. **`mmio_of` 不能返回 `&MmioEntry`。** `MmioRegion` 里有一个 `Mapping`（有 `Drop`），
   所以它不能 `Copy`，引用一放锁就失效。改成 `mmio_do(h, owner, |e| ...)`：
   校验与"用它的那半步"一起在锁内，而临界区里只有一次 volatile 读写。
2. **DMA 侧反过来不需要闭包。** 真正要用的只有 `win`（`MmioWindow`，`Copy`）与 `len`，
   `Mapping` 只负责 drop 时解映射。所以锁只包住"校验 + 复制两个字段"，
   之后的批量填 512 字节全在锁外。
3. **`probe_device` 必须先快照再出锁。** 它在锁内调 `probe` 链，而 probe 会调
   `alloc_mmio` → 取 `TABLE`，与本表**同 rank(45)**。同 rank 嵌套当场就是锁序违规。
   `DriverEntry` 是 `Copy`，8 个槽整个复制进栈只是一个 memcpy。

**这一片没能加 `#![forbid(unsafe_code)]`，而且原因值得记住**：`driver/mod.rs` 是模块根，
它顶部的 inner attribute 作用于**整个 `driver` 模块树**，会把 `ahci.rs` 剩下的 4 处
`ARM` 一起判死（实测：4 条 `usage of an unsafe block` + 2 条 `implementation of an unsafe trait`）。
所以属性只能等 ahci 清零之后再加。前十七片都是叶子文件，没暴露过这条规则。

**driver/nvme —— 已清零（第十五刀）**

形状与 `virtio`/`ahci` 那一族不同：不是"整块 `Option<State>` 读一次"，而是
**锁与它保护的数据分家**——`State { io_lock: OpenSpinLock<AsyncIoState>, inner: InnerState }`，
`inner` 在锁外，访问靠 `&raw const` + 注释。修法是把 `inner` 搬进锁里
（`OpenSpinLock<IoPair { inner, io }>`），`Once` 只管启动期那一次发布。
**filesystem/fs_open —— 已清零（第二十四刀）**

2 处都是 `static mut ROOT_PORT: u8` 上的 volatile 读写。`volatile` 想表达的是"别优化掉"，
它同时也把"这块内存有人写"变成了一件需要 `unsafe` 的事——而这件事其实只需要一个原子字节：
`AtomicU8` 的 `load`/`store` 既不会被优化掉，也不允许被 `&mut` 别名。`0` 作"没设置"的哨兵照旧。

**irq/mod —— 已清零（第十七刀）**

9 处全是同一个形状：`TableCell(UnsafeCell<Table>)` + `unsafe impl Sync` + 8 个
`unsafe { &*TABLE.0.get() }` / `&mut *TABLE.0.get()`。改成 `IrqSpinLock<Table>` 之后
`g.get()` 就是那个引用，一个 `unsafe` 都不剩。

三处比"换个类型"要多想一步：

1. **`RANK_IRQ = 70` 是新的最内层**。`dispatch` 在 ISR 里取锁，而 ISR 可以打断任何持锁的任务；
   判据是 `rank <= 外层 ⇒ 违规`，所以"ISR 里能取的锁"必须比所有可能在开中断状态下被持有的锁都大。
   放 60（`RANK_TEST`）之前会漏：任务持 `TEST` 时来一发中断就报违规。
2. **`dispatch` 的锁只包住"复制一个函数指针"**。`fn() -> bool` 是 `Copy`，取出 guard 之后
   在锁外调用 —— 处理函数里若调 `request`/`release` 就是自死锁（`IrqSpinLock` 不可重入，
   当场升 L4，不是"阻塞一下"）。
3. **计数从 `Entry` 搬进 `CALLS`/`HITS` 两个平行数组**。这是上面第 2 条的直接后果：
   计数若还在 `Entry` 里，`dispatch` 就必须在调用 handler 期间一直持锁（`Entry` 的引用
   借用自 `Table`）。代价是"格子"和"计数"不再原子地一起消失，所以 `release` 与 `request`
   都要把这两格清零 —— 否则新主人的计数会从旧值往上加。

### ktests/boot/acpi

| 类别 | 行 | 形状 |
|---|---|---|
| U6 | 33 | `let got = unsafe { core::ptr::read_volatile((raw as *const u8).add(i)) }; if got != SIG[i] { crate::log_fatal!` |
| U6 | 143 | `let live = unsafe {` （ADR-308：按字面常量 109/110/112..116 对真 FACP 再读一遍，长度已声明 ≥116、整表校验和已过） |
| U6 | 199 | `let (live_start, live_end) = unsafe {`（ADR-310：对真 MCFG 按字面常量 54/55 再读一遍，长度已声明 ≥60、整表校验和已过） |

### ktests/diag/crash

| 类别 | 行 | 形状 |
|---|---|---|
| U6 | 249 | `let v = unsafe { (BAD as *const u64).read_volatile() }; crate::log_fatal!("oops: 没有发生故障，读到 {:#x} ⇒ 这条构建没在量它声称的` |

### ktests/memory/heap

| 类别 | 行 | 形状 |
|---|---|---|
| U6 | 45 | `unsafe { core::ptr::write_bytes(p, 0x5a, 100) }; // SAFETY: 同一槽位归还 unsafe {` |
| U6 | 47 | `unsafe { heap::AuroraGlobal.dealloc(p, l) }; let b = heap::try_alloc(l);` |
| U6 | 77 | `unsafe { core::ptr::write_volatile(p, 0x5a); core::ptr::write_volatile(p.add(heap::LARGE_MAX), 0xa5);` |
| U6 | 82 | `let read_ok = unsafe { core::ptr::read_volatile(p) == 0x5a && core::ptr::read_volatile(p.add(heap::LARGE_MAX)) == 0xa5 };` |
| U6 | 87 | `unsafe { heap::AuroraGlobal.dealloc(p, l) }; let freed = heap::stats();` |
| U6 | 94 | `unsafe { heap::AuroraGlobal.dealloc(p2, l) }; } let after = heap::stats();` |
| U6 | 163 | `unsafe { core::ptr::write_volatile(p, 0x4c); core::ptr::write_volatile(p.add(cls - 1), 0x7a);` |
| U6 | 168 | `let head_ok = unsafe { core::ptr::read_volatile(p) } == 0x4c;` |
| U6 | 169 | `let tail_ok = unsafe { core::ptr::read_volatile(p.add(cls - 1)) } == 0x7a;` |
| U6 | 186 | `unsafe { heap::AuroraGlobal.dealloc(p, l) }; } frontier && ...` |

### ktests/memory/mm

| 类别 | 行 | 形状 |
|---|---|---|
| U6 | 27 | `let v = unsafe { core::ptr::read_volatile(p as *const u8) }; v == 0xa5 };` |
| U6 | 220 | `unsafe { core::ptr::write_volatile(m.virt().0 as *mut u64, MAGIC) }; // SAFETY: 同上 let got = unsafe { core::pt` |
| U6 | 222 | `let got = unsafe { core::ptr::read_volatile(m.virt().0 as *mut u64) }; let mapped_before = mm::is_mapped(m.vir` |
| U6 | 372 | `unsafe { core::ptr::write_volatile((va0.0 + k * mm::PAGE as u64) as *mut u64, MAGIC ^ k) }; } if cfg!(feature ` |
| U6 | 381 | `let canary = unsafe { core::ptr::read_volatile(va0.0 as *const u64) }; let intact = err == Some(mm::MmError::O` |
| U6 | 423 | `let got = unsafe { core::ptr::read_volatile(va as *const u64) }; canary &= got == MAGIC ^ k; let eff = mm::eff` |
| U6 | 477 | `let cross = unsafe { core::ptr::write_volatile(m.virt().0 as *mut u64, MAGIC ^ 0xAA); let r1 = core::ptr::read` |
| U6 | 601 | `let w_cross = unsafe { mm::aspace_switch(pml4, me, Some(h.slot())) }; let mut same_writes = 0usize; for _ in 0` |
| U6 | 604 | `if unsafe { mm::aspace_switch(pml4, me, Some(h.slot())) } { same_writes += 1; }` |
| U6 | 610 | `let w_back = unsafe { mm::aspace_switch_kernel(me) }; let c1 = mm::counters(); let a2 = w_cross && same_writes` |
| U6 | 690 | `let _ = unsafe { mm::aspace_switch(pml4, me, Some(h.slot())) }; let _ = unsafe { mm::aspace_switch_kernel(me) ` |
| U6 | 691 | `let _ = unsafe { mm::aspace_switch_kernel(me) }; let bm_after_switch = mm::aspace_running_on(0).unwrap_or(0); ` |
| U2 | 975 | `unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr(), f.base().via_hhdm().0 as *mut u8, bytes.len()); }` |
| U6 | 1148 | `unsafe { core::ptr::copy_nonoverlapping(blob2.as_ptr(), (code2_frame + mm::hhdm()) as *mut u8, blob2.len()); }` |
| U2 | 2049 | `unsafe { core::ptr::read_volatile((fr as usize + 10 * 8) as *const u64) } } None => u64::MAX,` |
| U2 | 2658 | `let v = unsafe { core::ptr::read_volatile(AS_VA as *const u64) }; ASR[idx].store(v, Ordering::Release); crate:` |
| U6 | 2767 | `let _ = unsafe { mm::aspace_switch_kernel(me) }; let lock_in = crate::sync::stats().acquires; // SAFETY: pml4_` |
| U6 | 2770 | `wrote_a2 = unsafe { mm::aspace_switch(pml4_a2, me, Some(a2.slot())) }; let d = crate::sync::stats().acquires.w` |
| U6 | 2773 | `back_kernel = unsafe { mm::aspace_switch_kernel(me) }; lock_delta = d; if d == 0 {` |
| U6 | 2788 | `let _ = unsafe { mm::aspace_switch_kernel(me) }; // SAFETY: 同一个内核根再切一次；返回 false 才说明 CR3 确实已经在内核表上 let back = !` |
| U6 | 2790 | `let back = !unsafe { mm::aspace_switch(mm::our_cr3(), me, None) }; // 任务先死、映射再丢、AS 最后销毁（ADR-074 的契约顺序） let _ =` |

### ktests/sched/sched

| 类别 | 行 | 形状 |
|---|---|---|
| U6 | 1571 | `unsafe { core::ptr::addr_of!((*f.as_ptr()).rflags) as u64 - base } }; let size_ok = core::mem::size_of::<trap:` |
| U1 | 1581 | `unsafe { sched::if_patch(words.as_mut_ptr() as u64, 1) }; let opened = words[20]; // SAFETY: 同上` |
| U1 | 1584 | `unsafe { sched::if_patch(words.as_mut_ptr() as u64, 0) }; let closed = words[20]; // 另外还要确认"置位"这条分支幂等，且不会顺手清掉别` |
| U1 | 1589 | `unsafe { sched::if_patch(words.as_mut_ptr() as u64, 1) }; let idempotent = words[20]; let untouched = words` |
| U6 | 1766 | `unsafe { core::ptr::write_volatile(win.0 as *mut u64, 0x5a5a_5a5a_5a5a_5a5a) }; let written = unsafe { core::p` |
| U6 | 1767 | `let written = unsafe { core::ptr::read_volatile(win.0 as *const u64) }; drop(m); let after = mm::shootdown_sta` |

**ktests/security/sign（已清零，保留为终点记录）**

原 2 处 U4 = `PkgScratch` 的 `unsafe impl Sync` + `t_sig_package` 里那次
`&mut *PKG_BUF.0.get()`。第二十六片换成 `Scratch<[u8; sign::PKG_BYTES]>`，
读包 + 十二条篡改 + 判据整段进 `with` 闭包，闭包返回 `bool`，里面原来的
`return false` 变成"闭包返回 false"。缓冲被重入时 `with` 给 `None`，
用例自己报 `log_fatal!` 并返回 `false`（原来这种情况是直接被 `unsafe` 越过、
读到一个正被另一半改着的缓冲区）。
### ktests/storage/fs

| 类别 | 行 | 形状 |
|---|---|---|
| U4 | 556 | `unsafe impl Sync for ElfDiskScratch {} #[cfg(feature = "fat32-exec")] static ELF_DISK: ElfDiskScratch = ElfDis` |
| U6 | 650 | `unsafe { let buf = &mut *dst; buf[fed..fed + chunk.len()].copy_from_slice(chunk);` |
| U6 | 660 | `let head = unsafe { (*dst).as_ptr() }; (w, unsafe { core::slice::from_raw_parts(head, size) }) }` |
| U6 | 661 | `(w, unsafe { core::slice::from_raw_parts(head, size) }) } Err(e) => {` |

### user/heapprobe

| 类别 | 行 | 形状 |
|---|---|---|
| U1 | 72 | `unsafe impl Sync for AllocCell {}` |
| U1 | 76 | `unsafe impl core::alloc::GlobalAlloc for Heap {` |
| U4 | 77 | `unsafe fn alloc(&self, layout: core::alloc::Layout) -> *mut u8 {` |
| U4 | 79 | `let a = unsafe { &mut *ALLOC.0.get() };` |
| U5 | 80 | `unsafe { a.alloc(layout.size(), layout.align()) }` |
| U4 | 83 | `unsafe fn dealloc(&self, _ptr: *mut u8, _layout: core::alloc::Layout) ` |
| U5 | 150 | `let np = unsafe { core::alloc::GlobalAlloc::alloc(&GLOBAL, layout) } a` |
| U5 | 157 | `unsafe { core::ptr::write(np.add(i), core::ptr::read(self.ptr.add(i)))` |
| U5 | 164 | `unsafe { core::ptr::write(self.ptr.add(self.len), v) };` |

### user/sseprobe

| 类别 | 行 | 形状 |
|---|---|---|
| U1 | 75 | `core::arch::asm!("int 0x80", ...)` |
| U1 | 87 | `core::arch::asm!("movq xmm0, {}", ...)` |
| U1 | 96 | `core::arch::asm!("movq {}, xmm0", ...)` |
| U1 | 105 | `core::arch::asm!("movdqu xmm1, [{p}]", ...)` |
| U1 | 114 | `core::arch::asm!("movdqu [{p}], xmm1", ...)` |
| U1 | 152 | `core::arch::asm!("0 号不返回")` + 自跳转 |
| U1 | 157 | `core::arch::asm!("2: jmp 2b", ...)` |
| U5 | 105 | `pair.as_ptr()` 栈上 16 字节 |

### arch/x86_64/fpu

| 类别 | 行 | 形状 |
|---|---|---|
| U1 | 138 | `core::arch::asm!("mov {}, cr0", ...)` / `mov cr0, {}` |
| U1 | 158 | `cr4 |= (1 << 9) | (1 << 10) | (1 << 18)` + `mov cr4, {}` |
| U1 | 168 | `core::arch::asm!("xsetbv", ...)` |
| U1 | 72 | `core::arch::asm!("xgetbv", ...)` |
| U1 | 145 | `core::arch::asm!("clts", ...)` |
| U2 | 200 | `unsafe { core::ptr::write_volatile((hhdm + pa + i) as *mut u8, 0) }` |
| U2 | 215 | `core::arch::asm!("xsave [{}]", ...)` |
| U2 | 232 | `core::arch::asm!("xrstor [{}]", ...)` |

### ktests/boot/fpu

| 类别 | 行 | 形状 |
|---|---|---|
| U1 | 60 | `core::arch::asm!("movq xmm0, {}", ...)` |
| U1 | 68 | `core::arch::asm!("movq xmm0, {}", ...)` |
| U1 | 76 | `core::arch::asm!("movq {}, xmm0", ...)` |
| U1 | 84 | `core::arch::asm!("movq {}, xmm0", ...)` |

### display/ramfb

| 类别 | 行 | 形状 |
|---|---|---|
| U2 | 96 | `unsafe { core::ptr::write_volatile((hhdm + pa + i as u64) as *mut u8, 0) };` |

### display/submit

| 类别 | 行 | 形状 |
|---|---|---|
| U2 | 289 | `let v = unsafe { core::ptr::read_volatile((hhdm + pa) as *const u32) };` |
| U2 | 224 | `unsafe { core::ptr::write_volatile((hhdm + pa + off as u64) as *mut u32, px) };` |

### ktests/display/mod

| 类别 | 行 | 形状 |
|---|---|---|
| U6 | 630 | `unsafe { core::ptr::write_volatile(kva as *mut u64, MAGIC); let got = core::ptr::read_volatile(kva as *const u64); ...` |

**ktests/syscall/elf（已清零，保留为终点记录）**

原 2 处 U4 = `ElfScratch` 的 `unsafe impl Sync` + `with_elf_copy` 里那次
`&mut *ELF_BUF.0.get()`。第二十六片换成 `Scratch<[u8; ELF_SCRATCH]>`，
`with_elf_copy` 的两条失败路（缓冲不够 / 已被占用）在 `Option` 上合成一条，
返回类型 `Option<R>` 与原来完全一致，调用方一个字没改。
### ktests/syscall/user

| 类别 | 行 | 形状 |
|---|---|---|
| U6 | 146 | `let w = unsafe { [ core::ptr::read_volatile(f as *const u64),` |

### main

2 处。**ADR-760 第二十五片**：`MP_SNAP` 的 3 处（`MpCell` 包装 + `unsafe impl Sync` +
读/写各一）收进 `Once<limine::Mp>`。`Mp` 全部是标量与定长数组——`cpu_ptrs` 特意存成
`[u64; N]` 而不是指针数组，源码注释写着"存成整数就没有'看起来像个合法引用'的错觉"
——所以 `Send + Sync` 成立，不需要退成"只快照几个数值字段"。

剩 2 处：`capture::enter_capture` 的调用、s2-initrd 的 `from_raw_parts`。两者都只能挪不能消
（挪进 `capture`/`limine` 总数不变）。

**ADR-760 第二十六片**：`BOOT_PKG_BUF` 的 2 处（`BootPkgCell` 包装 +
`unsafe impl Sync`）换成 `Scratch<[u8; sign::PKG_BYTES]>`，U4 清零。
`stage_signature_check` 从"取 `&mut`"改成整段包进 `BOOT_PKG_BUF.with(|buf| ...)`，
读包 + 验签 + 十二条判据全在闭包里；`with` 返回 `None`（缓冲被重入）时
`log_fatal!` + `exit::boot_invalid`。这里没有用 `update_gate::reject`，
因为后者在 `sig-check` 档下被 cfg 掉了，而这个 `else` 分支必须在**所有**能编出
`stage_signature_check` 的档里都能 diverge。

**这个模块是全 ADR 唯一一个"降到 0 也锁不住"的**：`main.rs` 是 crate 根，
在这里写 `#![forbid(unsafe_code)]` 会禁掉整个内核 crate。所以它降下来之后，
拦着它长回来的只有 check-unsafe 的模块计数棘轮，没有编译器那一层。
| U2 | 207 | `unsafe { capture::enter_capture(&site, frame) }` （崩溃入口，只能挪不能消）|
| U2 | 679 | `unsafe { core::slice::from_raw_parts(va as *const u8, size) }` （s2-initrd 模块响应，同上）|
### memory/heap

7 处。**ADR-760 第二十五片**：原来的 7 处里有 2 处是纯粹的搬家成本——
`pub unsafe fn dealloc_small` 的声明，以及它唯一调用点的 `unsafe` 块。把那个函数并进
`GlobalAlloc::dealloc` 之后两处一起消失：`dealloc` 本来就要承担同一条契约
（`ptr` 来自同一次 `alloc`、已无人持有），链表写不需要再多一层证明。

剩下 5 处：`unsafe impl GlobalAlloc` + `alloc`/`dealloc` 两个 `unsafe fn`（trait 签名要求，
消不掉），自由链表的读（`alloc_small` 命中）与写（`dealloc` 归还）各一（本性需要）。

**ADR-867 阶段 B 第六片**：大对象（`> LARGE_MAX`）页粒度槽位新增同页数自由表
`free_large[pages]`，因此 +2 处 U2：`try_alloc_large` 命中时读槽位首字的 next 指针、
`dealloc_large` 归还时写槽位首字的 next 指针。槽位在 heap 窗口内且页对齐、至少一页
（≥ 8 字节），所有访问都在 `HEAP(10)` 锁内；释放前 `slot_plan` 按同页数复核长度并拒绝
ISR/越界/未页对齐指针。`core::ptr::write_bytes` 清零复用槽位与原有小对象复用路径一致
（不新增 unsafe 块）。小对象自由链表读/写两处原址未动。

| 类别 | 行 | 形状 |
|---|---|---|
| U2 | 332 | `st.free_large[pages] = unsafe { *(p as *const usize) };`（大对象自由表读） |
| U2 | 386 | `st.free[ci] = unsafe { *(p as *const usize) };`（小对象自由表读） |
| U2 | 487 | `unsafe { *(ptr as *mut usize) = st.free_large[pages] };`（大对象自由表写） |
| U2 | 497 | `unsafe impl GlobalAlloc for AuroraGlobal` |
| U2 | 498 | `unsafe fn alloc(&self, layout: Layout) -> *mut u8` |
| U2 | 515 | `unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout)` |
| U2 | 540 | `unsafe { *(ptr as *mut usize) = st.free[ci] };`（小对象自由表写） |

**合并唯一的结构变化是失败路径**：从"返回 `false` 交给调用方 fatal"变成"就地 fatal"。
原来每个 `return false` 都顺手 drop 了 guard，现在必须自己保证报错时不持锁——
窗口检查那一处因此先 `drop(g)`，并把 `base`/`bump` 复制到局部变量再交给日志。
三条失败原因也拆成了三句（大小类 / ISR 内释放 / 指针越界），原来共用一句会把
"ISR 里释放"伪装成"大小类不合法"。

### memory/mm

> ADR-760 第三十八片：107 → 84。新增的 `Leaf` 类型占 4 处（`get`/`set` 各一条解引用、
> ADR-864：80 → 82（新增 `fi_set_cached` 的 flags 读改写与 `fi_cached` 的 flags 只读两处 U2；per-CPU order-0 页帧缓存的 `FI_CACHED` 位只在 PMM 锁内、`f < frame_info_frames` 且元数据已接管时访问）。
> `present` 复用 `get`、`walk_leaf_in` 里构造 `Leaf` 一条取址），19 个调用点各少一条 `unsafe { *e }`。

| 类别 | 行 | 形状 |
|---|---|---|
| U4 | 413 | `unsafe impl Sync for StateCell {} static S: StateCell = StateCell(UnsafeCell::new(State {` |
| U4 | 445 | `unsafe impl Sync for RegionsCell {} static REGIONS: RegionsCell = RegionsCell(UnsafeCell::new(` |
| U4 | 454 | `unsafe { &mut *REGIONS.0.get() } }` |
| U4 | 463 | `unsafe { &mut *S.0.get() } }` |
| U2 | 498 | `let end_va = unsafe { &__bss_end as *const u8 as u64 }; if end_va < st.img_va_lo { return None;` |
| U2 | 833 | `unsafe { core::slice::from_raw_parts_mut(p as *mut VaReservation, MAX_VA_RESERVATIONS) } }` |
| U2 | 857 | `unsafe { let p = va as *mut VaReservation; for i in 0..MAX_VA_RESERVATIONS {` |
| U2 | 1181 | `let e = unsafe { &*p }; if n >= MAX_REGIONS { return Err(MmError::Unsupported);` |
| U1 | 1262 | `unsafe { core::arch::asm!( "call mm_relocate",` |
| U2 | 1311 | `let f: fn() -> Option<u16> = unsafe { core::mem::transmute(v as usize) }; f() }` |
| U4 | 1336 | `let t = unsafe { &*ASPACES.0.get() }; for (i, e) in t.items.iter().enumerate() { if e.used && e.pml4 != 0 && (e.pml4 & !(PAGE as u64 - 1)) == root {` |
| U2 | 1516 | `unsafe { core::ptr::write_bytes((phys + st.hhdm) as *mut u8, 0, PAGE) }; Some(phys) }` |
| U2 | 1540 | `unsafe { *self.p } }` |
| U2 | 1547 | `unsafe { *self.p = v } }` |
| U2 | 1570 | `unsafe fn walk_leaf(va: u64, create: bool, huge: bool, user: bool) -> Option<Leaf> { // SAFETY: 同 walk_leaf_in；根取内核那份 PML4，所以既有调用点的语义逐字不变（ADR-074 决策 3） unsafe { walk_leaf_in(s().pml4_phys, None, va, create, huge, user) }` |
| U2 | 1572 | `unsafe { walk_leaf_in(s().pml4_phys, None, va, create, huge, user) } }` |
| U2 | 1579 | `unsafe fn walk_leaf_in( root: u64, as_slot: Option<u16>,` |
| U2 | 1594 | `let mut entry = Leaf { p: unsafe { &mut (*table).0[idx(va, level)] as *mut u64 } }; if level == stop { return Some(entry);` |
| U2 | 1637 | `let mut e = unsafe { walk_leaf_in(root, as_slot, va, true, huge, user).ok_or(MmError::OutOfMemory)? }; if e.present() { return Err(MmError::AlreadyMapped);` |
| U2 | 1663 | `unsafe { let mut table = (root + hhdm) as *const Page; for level in (1u8..=3u8).rev() {` |
| U2 | 1682 | `unsafe { let mut table = (st.pml4_phys + hhdm) as *const Page; for level in (1u8..=3u8).rev() {` |
| U1 | 1976 | `unsafe { core::arch::asm!("invlpg [{}]", in(reg) va, options(nomem)) }; core::sync::atomic::compiler_fence(Ordering::SeqCst); }` |
| U2 | 1982 | `if let Some(mut e) = unsafe { walk_leaf(va.0, false, false, false) } { e.set(0); tlb_invalidate(va.0);` |
| U1 | 2025 | `let cr3 = unsafe { aspace_cr3_read() }; // SAFETY: 目标栈 16 页全部可写、`cont` 声明为 `-> !`；换栈之后不可能 ret 回来 unsafe {` |
| U1 | 2027 | `unsafe { core::arch::asm!( "call mm_relocate",` |
| U2 | 2093 | `unsafe { let mut table = (s().pml4_phys + hhdm) as *const Page; let mut level = 3u8;` |
| U1 | 2143 | `let root = unsafe { aspace_cr3_read() }; let f = effective_flags_in(root, va); // **ADR-725 打点（打点整体在 mm 内部 ⇒ 零新增环内引用）**：` |
| U2 | 2219 | `unsafe { let mut table = (root + hhdm) as *const Page; let mut level = 3u8;` |
| U2 | 2274 | `unsafe { let mut table = (root + hhdm) as *const Page; let mut level = 3u8;` |
| U2 | 2303 | `unsafe { let mut table = (s().pml4_phys + hhdm) as *const Page; let mut level = 3u8;` |
| U2 | 2340 | `let pd_entry: *mut u64 = unsafe { let mut table = (s().pml4_phys + hhdm) as *mut Page; let e3 = &mut (*table).0[idx(block, 3)] as *mut u64;` |
| U2 | 2361 | `let old = unsafe { *pd_entry }; if old & P_PRESENT == 0 { return Err(MmError::NotMapped);` |
| U2 | 2379 | `unsafe { let pt_page = (pt_phys + hhdm) as *mut Page; for k in 0..512u64 {` |
| U2 | 2388 | `unsafe { *pd_entry = new_pd }; tlb_invalidate(block); shootdown_others(block);` |
| U4 | 2571 | `unsafe impl Sync for AspaceCell {} static ASPACES: AspaceCell = AspaceCell(UnsafeCell::new(AspaceTable { items: [AS_EMPTY; MAX_ADDR_SPACES] }));` |
| U4 | 2587 | `unsafe { &mut *ASPACES.0.get() } }` |
| U2 | 2623 | `unsafe { let mine = (e.pml4 + hhdm) as *const Page; let kernel = (s().pml4_phys + hhdm) as *const Page;` |
| U2 | 2645 | `unsafe { let mine = (e.pml4 + hhdm) as *const Page; Some((0..256).filter(\|&i\| (*mine).0[i] & P_PRESENT != 0).count())` |
| U2 | 2679 | `unsafe { let mine = (pml4 + hhdm) as *mut Page; core::ptr::write_bytes(mine as *mut u8, 0, PAGE);` |
| U2 | 2847 | `let leaf = unsafe { walk_leaf_in(e.pml4, None, va.0, false, false, false)? }; let v = leaf.get(); if v & P_PRESENT == 0 { None } else { Some(v) }` |
| U2 | 2930 | `if let Some(mut leaf) = unsafe { walk_leaf_in(self.root, None, a, false, false, false) } { // // ADR-177 切片 2：**清叶子之前先读它现在指向哪个帧**。` |
| U2 | 3088 | `if let Some(mut leaf) = unsafe { walk_leaf_in(self.root, None, a, false, false, false) } { leaf.set(0); tlb_invalidate(a);` |
| U2 | 3138 | `if let Some(leaf) = unsafe { walk_leaf_in(root, None, a, false, false, false) } { if leaf.present() { return Err(MmError::AlreadyMapped);` |
| U2 | 3154 | `if let Some(mut leaf) = unsafe { walk_leaf_in(root, None, b, false, false, false) } { leaf.set(0); tlb_invalidate(b);` |
| U2 | 3203 | `if let Some(leaf) = unsafe { walk_leaf_in(root, None, a, false, false, false) } { if leaf.present() { return Err(MmError::AlreadyMapped);` |
| U2 | 3222 | `if let Some(mut leaf) = unsafe { walk_leaf_in(root, None, b, false, false, false) } { leaf.set(0); tlb_invalidate(b);` |
| U1 | 3269 | `pub unsafe fn aspace_switch(pml4: u64, me: usize, as_slot: Option<u16>) -> bool { // SAFETY: 读 CR3 是特权读，调用方在 ring0；原语在上方 global_asm 里，只动 CR3 let cur = unsafe { aspace_cr3_read() };` |
| U1 | 3271 | `let cur = unsafe { aspace_cr3_read() }; if cur == pml4 { return false;` |
| U1 | 3276 | `unsafe { aspace_cr3_write(pml4) }; CR3_WRITES.fetch_add(1, Ordering::Relaxed); // ADR-072：登记"这颗 CPU 曾跑过这个 AS"。只增不减（换走时不摘）。` |
| U2 | 3293 | `pub unsafe fn aspace_switch_kernel(me: usize) -> bool { // SAFETY: our_cr3 是启动时建的内核表，前提由 take_over 保证；内核表没有 AS 槽 unsafe { aspace_switch(our_cr3(), me, None) }` |
| U2 | 3295 | `unsafe { aspace_switch(our_cr3(), me, None) } }` |
| U4 | 3351 | `unsafe impl Sync for LazyCell {} static LAZY: LazyCell = LazyCell(UnsafeCell::new(LazyTable { items: [LAZY_EMPTY; MAX_LAZY_REGIONS] }));` |
| U4 | 3357 | `unsafe { &mut *LAZY.0.get() } }` |
| U2 | 3500 | `let Some(mut leaf) = (unsafe { walk_leaf_in(root, None, va, false, false, true) }) else { continue; };` |
| U2 | 3529 | `let leaf = unsafe { walk_leaf_in(root, None, va & !(PAGE as u64 - 1), false, false, true) }?; let v = leaf.get(); if v & P_PRESENT == 0 {` |
| U2 | 3580 | `unsafe { core::ptr::write_bytes((p + s().hhdm) as *mut u8, 0, PAGE) }; // 竞争变体（ADR-067 验收⑥的确定性构造）：把"已查未填 → 分配 → 装页"的窗口拉宽， // 让四路竞争者重叠；默认构建不睡，重叠与否由 TCG 现实时序决定。` |
| U2 | 3747 | `let Some(mut leaf) = (unsafe { walk_leaf_in(root, None, va.0, false, false, true) }) else { return false; };` |
| U2 | 3784 | `let Some(leaf) = (unsafe { walk_leaf_in(root, None, va, false, false, true) }) else { return false; };` |
| U2 | 3810 | `if let Some(mut leaf) = unsafe { walk_leaf_in(root, None, va, false, false, true) } { let v = leaf.get(); if v & P_PRESENT != 0 && v & P_COW != 0 && (v & ADDR_MASK) / PAGE as u64 == frame {` |
| U2 | 3831 | `unsafe { let hhdm = s().hhdm; core::ptr::copy_nonoverlapping((old_pa + hhdm) as *const u8, (np + hhdm) as *mut u8, PAGE);` |
| U2 | 3866 | `unsafe { (*arr.add(f as usize)).refcnt.load(Ordering::Relaxed) } }` |
| U2 | 3887 | `let Some(mut leaf) = (unsafe { walk_leaf_in(root, None, va, false, false, true) }) else { return false; };` |
| U2 | 3907 | `let leaf = unsafe { walk_leaf_in(root, None, va, false, false, true) }?; let v = leaf.get(); if v & P_PRESENT == 0 {` |
| U2 | 3932 | `let Some(leaf) = (unsafe { walk_leaf_in(root, None, va, false, false, true) }) else { return false; };` |
| U2 | 3951 | `if let Some(mut leaf) = unsafe { walk_leaf_in(root, None, va, false, false, true) } { let v = leaf.get(); if v & P_PRESENT != 0 && v & P_COW != 0 && (v & ADDR_MASK) / PAGE as u64 == frame {` |
| U2 | 3968 | `unsafe { let hhdm = s().hhdm; core::ptr::copy_nonoverlapping((old_pa + hhdm) as *const u8, (np + hhdm) as *mut u8, PAGE);` |
| U2 | 3977 | `let Some(mut leaf) = (unsafe { walk_leaf_in(root, None, va, false, false, true) }) else { COW_FAILED.fetch_add(1, Ordering::Relaxed); let _ = phys_free(PhysAddr(np), 0, crate::vmo::MOD_VMO);` |
| U2 | 4178 | `unsafe { let e = &mut *arr.add(f as usize); e.refcnt = AtomicU32::new(if used { 1 } else { 0 });` |
| U2 | 4300 | `unsafe { let e = &mut *arr.add(f as usize); if cached { e.flags |= FI_CACHED; } else { e.flags &= !FI_CACHED; } }`（fi_set_cached，ADR-864：PMM 锁内改 flags，f<frame_info_frames 且 frame_info 已接管） |
| U2 | 4321 | `unsafe { (*arr.add(f as usize)).flags & FI_CACHED != 0 }`（fi_cached，ADR-864：只读 flags，f<frame_info_frames 且 frame_info 已接管） |
| U2 | 4338 | `unsafe { (*arr.add(f as usize)).refcnt.load(Ordering::Relaxed) } }` |
| U2 | 4346 | `unsafe { (*arr.add(f as usize)).owner } }` |
| U2 | 4354 | `unsafe { let e = &mut *arr.add(f as usize); e.refcnt.store(if used { 1 } else { 0 }, Ordering::Relaxed);` |
| U2 | 4367 | `unsafe { (*arr.add(f as usize)).refcnt.fetch_add(1, Ordering::Relaxed); } }` |
| U2 | 4375 | `unsafe { (*arr.add(f as usize)).refcnt.fetch_sub(1, Ordering::Relaxed); } }` |
| U2 | 4400 | `unsafe { let e = &mut *arr.add(frame as usize); if e.flags & FI_USED == 0 {` |
| U2 | 4419 | `unsafe { (*arr.add(frame as usize)).flags & FI_SEALED != 0 } }` |
| U2 | 4689 | `unsafe { core::ptr::write_bytes(ptr, 0, cap) }; Ok(KBuf { frames, ptr, len: bytes }) }` |
| U2 | 4709 | `unsafe { core::slice::from_raw_parts(self.ptr, self.len) } } pub fn as_mut_slice(&mut self) -> &mut [u8] {` |
| U2 | 4713 | `unsafe { core::slice::from_raw_parts_mut(self.ptr, self.len) } } }` |
| U2 | 4802 | `unsafe { core::ptr::write_volatile((st.hhdm + base + b) as *mut u8, 0xa5) }; } if !ledger_free(owner, 1) {` |
| U2 | 4851 | `unsafe { core::ptr::write_volatile((st.hhdm + base.0 + b) as *mut u8, 0xa5) }; } if !ledger_free(owner, n) {` |

### memory/vmo

| 类别 | 行 | 形状 |
|---|---|---|
| U4 | 90 | `unsafe impl Sync for VmoCell {}  static T: VmoCell = VmoCell(core::cell::UnsafeCell::new(VmoTable {` |
| U4 | 102 | `unsafe { &mut *T.0.get() } } ` |
| U2 | 160 | `unsafe { core::ptr::write_bytes((pa + hhdm) as *mut u8, 0, PAGE) }; frames[got] = pa / PAGE as u64; got += 1;` |
| U2 | 273 | `unsafe { core::ptr::copy(src.as_ptr().add(done), (pa + hhdm) as *mut u8, k) }; done += k; }` |
| U2 | 306 | `unsafe { core::ptr::copy((pa + hhdm) as *const u8, dst.as_mut_ptr().add(done), k) }; done += k; }` |
| U2 | 340 | `let atom = unsafe { &*(pa as *const core::sync::atomic::AtomicU64) };` |
| U2 | 3749 | `let buf = unsafe { core::slice::from_raw_parts_mut((p + s().hhdm) as *mut u8, PAGE) };`（ADR-894 `lazy_new_file_group`：p 来自 phys_alloc、HHDM 覆盖全部 max_phys、页对齐、帧此刻归填充路径独占，填充在 mm 锁外 syscall 上下文，demand_zero_try 同律） |
| U2 | 3754 | `unsafe { core::ptr::write_bytes(buf.as_mut_ptr(), 0, PAGE) };`（ADR-894 匿名模式清零整页：同上独占与锁外纪律；自由帧毒化 0xA5，不填就是交陈旧内存，ADR-064 同律） |
| U2 | 3877 | `let leaf = unsafe { walk_leaf_in(root, None, va & !(PAGE as u64 - 1), false, false, true) }?;`（ADR-894 `lazy_leaf_executable`：只读页表遍历取 NX 位，root 是当前 PML4、va 页对齐、持 VMM、不建表，lazy_leaf_writable 同律） |
| U2 | 3909 | `let Some(mut leaf) = (unsafe { walk_leaf_in(root, None, a, false, false, true) }) else { break; };`（ADR-894 片 b `mprotect_range`：非惰性映射的 AS-aware W↔R 直接 PTE 修改，root 是调用方当前 AS 的 PML4、a 页对齐、持 VMM、不建表） |
| U2 | 4184 | `if let Some(mut leaf) = unsafe { walk_leaf_in(root, None, a, false, false, false) } {`（ADR-894 片 b `lazy_release` AS 分支：读叶子实际帧→清叶子→shootdown_masked→锁外 frame_put，AspaceMapping::Drop 同律，root 刚核对过、持 VMM） |


### dyntable

（ADR-861：原 `memory/dyntable`，提升为 crate 根环外叶模块；ADR-863 新增 `BootSlice::get`。行号按当前 `kernel/src/dyntable.rs`。）

| 类别 | 行 | 形状 |
|---|---|---|
| U2 | 86 | `unsafe { core::ptr::write_bytes(va as *mut u8, 0, bytes); }`（`BootTable::adopt`：清零启动期连续页后发布；va 来自 `alloc_boot_contig` 的 MOD_BOOT 页，页对齐、发布前独占、永不归还） |
| U2 | 110 | `unsafe { core::slice::from_raw_parts((base + byte_off as u64) as *const AtomicU32, len) }`（`BootTable::u32s`：区间 checked 核界且 4 字节对齐） |
| U2 | 128 | `unsafe { core::slice::from_raw_parts((base + byte_off as u64) as *const AtomicU64, len) }`（`BootTable::u64s`：区间 checked 核界且 8 字节对齐） |
| U2 | 211 | `unsafe { core::slice::from_raw_parts_mut(self.base as *mut T, self.len) }`（`BootSlice::as_mut_slice`：锁保护普通结构体槽；`plain::<T>` 已核 T 对齐/长度与 `T` 全零位型合法，每个区域只取一次视图并放进 `IrqSpinLock<Table>`，`&mut self` 独占） |
| U2 | 229 | `Some(unsafe { &*((self.base as *const T).add(idx)) })`（`BootSlice::get`，ADR-863：启动期写一次后存进 `Once` 只读共享，`idx < len` 且有 `T: Sync`；sync 的 256 个 `WaitQueue` 槽发布后不再取可变切片） |


**update_gate（已清零，保留为终点记录——它不再是 `[modules]` 条目，所以不占 `###`）**

原 2 处 U4 = `unsafe impl Sync for TufRegionCell {}` + `verify_tuf_chain` 里那次
`&mut *TUF_REGION.0.get()`。ADR-760 第二十六片把它换成
`static TUF_REGION: Scratch<[u8; TUF_REGION_BYTES]>`，`verify_tuf_chain` 缩成
"取 port + `TUF_REGION.with(|region| verify_region(port, region, floors))`"。
"198 扇区不能上栈"这条理由一字未变（`LARGE_MAX = 2048`、内核栈 16 KiB），
变的只是"谁保证同一时刻只有一个借用者"——从注释与 grep 变成 `Scratch::with` 的 CAS。

**network/socket（已清零，保留为终点记录——它不再是 `[modules]` 条目，所以不占 `###`）**

**ADR-760 第五片收掉 3 处**：重传载荷池原来是 `struct RetxPool(UnsafeCell<[[u8; 1460]; 192]>)`
+ `unsafe impl Sync` + 旁边一把 `RETX_BUF_LOCK: IrqSpinLock<()>`（274 KiB，全部访问都在锁内）。
改成 `static RETX_POOL: IrqSpinLock<[[u8; 1460]; 192]>` 后，`retx_buf_store_at` / `retx_buf_load_at`
走 `guard.get()`，`RANK_NET=36` 与关中断行为一字未改。

**ADR-760 第九片收掉最后 4 处**（`unsafe impl Sync for SocketTcp`、`SocketTcp::get`/`with` 的两处
`UnsafeCell::get`、`mac_of` 的 `transmute`）。两条路都**不是**"改成 `&mut self`"——
那条路要动全部调用点，而且把"表锁在保护它"这件事仍然留在注释里：

- `SocketTcp`：`ConnState` 是 `#[derive(Clone, Copy)]` 的纯数值，所以在持 `TABLE` 锁的前提下
  "读副本 → 改副本 → 写回"与"`&mut` 原地改"结果相同。换成 `core::cell::Cell` 后三处一起消失。
  `Cell` 是 `!Sync`，但 `SocketTable` 只被放进 `IrqSpinLock<SocketTable>`（`Sync` 由锁给，
  元素只需 `Send`），所以 `unsafe impl Sync` 直接删掉即可。
- `MAC_OF`：原来是 `AtomicU64` 存函数指针地址、读回来 `transmute` 成 `fn`。换成
  `Once<fn([u8; 4]) -> Option<[u8; 6]>>` 后没有整数中转——`fn` 指针本身就是 `Copy` 值。
  `install_mac_of` 改回 `bool`（重复安装回 `false`），判据档用 `Once::reset_for_test`
  造"未装"状态。

### network/arp_table

| 类别 | 行 | 形状 |
|---|---|---|
| U4 | 28 | `unsafe impl Sync for ArpCell {} static ARP: ArpCell = ArpCell(core::cell::UnsafeCell::new(ArpTable { ips: [[0;` |
| U4 | 38 | `let t = unsafe { &mut *ARP.0.get() }; let mut i = 0usize; while i < t.n {` |
| U4 | 54 | `let t = unsafe { &mut *ARP.0.get() }; t.learns += 1; let mut i = 0usize;` |
| U4 | 85 | `let t = unsafe { &*ARP.0.get() }; ArpStats { hits: t.hits, misses: t.misses, learns: t.learns, evicts: t.evict` |
| U4 | 94 | `let t = unsafe { &*ARP.0.get() }; let mut n = 0usize; let mut i = cursor as usize;` |
| U4 | 110 | `let t = unsafe { &*ARP.0.get() }; t.n as u32 }` |

### sched/mod

| 类别 | 行 | 形状 |
|---|---|---|
| U1 | 119 | `unsafe { core::arch::asm!("mov {}, rsp", out(reg) rsp, options(nomem, nostack, preserves_flags)); }` |
| U1 | 162 | `unsafe { core::arch::asm!("mov {}, rsp", out(reg) rsp, options(nomem, nostack, preserves_flags)); }` |
| U1 | 182 | `unsafe { core::arch::asm!("mov {}, rsp", out(reg) rsp, options(nomem, nostack, preserves_flags)); }` |
| U2 | 280 | `unsafe { core::ptr::write_bytes(lo as *mut u8, STACK_SENTINEL, n) }; }` |
| U2 | 290 | `let s = unsafe { core::slice::from_raw_parts(lo as *const u8, n) }; match s.iter().position(\|&b\| b != STACK_SENTINEL) { Some(i) => n - i,` |
| U4 | 1362 | `unsafe impl Sync for QueueCell {} static RQ: [QueueCell; crate::arch::x86_64::cpu::MAX_CPUS] = [const { QueueCell { lock: crate::sync::IrqSpinLock::new_isr_taken(crate::sync::RANK_RUNQ, ()), data: core::cell::UnsafeCell::new(EMPTY_QUEUE) }` |
| U4 | 1383 | `unsafe { &*self.cell.data.get() } } }` |
| U4 | 1390 | `unsafe { &mut *self.cell.data.get() } } }` |
| U4 | 1607 | `unsafe { (*RQ[cpu].data.get()).current } }` |
| U1 | 1886 | `unsafe { core::arch::asm!("int {}", const crate::arch::x86_64::trap::VEC_RESCHED) }; }` |
| U2 | 1956 | `Some(unsafe { core::ptr::read_volatile((f as usize + RFLAGS_OFF) as *const u64) }) }` |
| U4 | 1966 | `unsafe { (*RQ[cpu_of(i)].data.get()).tasks[slot_of(i)].owned.count() } }` |
| U4 | 1986 | `let (state, frame) = unsafe { let t = &(*RQ[cpu_of(task)].data.get()).tasks[slot_of(task)]; (t.state, t.frame)` |
| U4 | 2107 | `unsafe impl Sync for IdleStackCell {} static IDLE_STACKS: [IdleStackCell; crate::arch::x86_64::cpu::MAX_CPUS] = [const { IdleStackCell(core::cell::UnsafeCell::new(IdleStack([0; IDLE_STACK_BYTES]))) };` |
| U1 | 2161 | `unsafe { core::arch::asm!("hlt", options(nomem, nostack)) }; } }` |
| U2 | 2319 | `unsafe { core::ptr::write_volatile((f + i * 8) as *mut u64, *v) }; } let gi = gidx(cpu, slot);` |
| U2 | 2463 | `unsafe { core::ptr::write_volatile((f + i * 8) as *mut u64, *v) }; } s.entries[slot] = Some(entry);` |
| U2 | 2572 | `unsafe { core::ptr::write_volatile((f + i * 8) as *mut u64, *v) }; } let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);` |
| U4 | 3235 | `Some(unsafe { (*RQ[cpu_of(i)].data.get()).tasks[slot_of(i)].cpu() }) }` |
| U4 | 3244 | `let t = unsafe { &(*RQ[cpu_of(i)].data.get()).tasks[slot_of(i)] }; if t.stack_lo == 0 { return None;` |
| U4 | 3261 | `let t = unsafe { &(*RQ[cpu_of(i)].data.get()).tasks[slot_of(i)] }; if t.kstack_hi == 0 { return None;` |
| U4 | 3273 | `unsafe { (*RQ[cpu_of(i)].data.get()).tasks[slot_of(i)].state } }` |
| U2 | 3295 | `unsafe { core::ptr::write_volatile((f as usize + 10 * 8) as *mut u64, arg) }; true }` |
| U4 | 3306 | `unsafe { (*RQ[cpu_of(i)].data.get()).tasks[slot_of(i)].user } }` |
| U4 | 3318 | `unsafe { (*RQ[cpu_of(i)].data.get()).tasks[slot_of(i)].resident } }` |
| U4 | 3367 | `let s = unsafe { (*RQ[cpu].data.get()).tasks[slot_of(gi)].as_slot }; if s == NO_ASPACE { None` |
| U4 | 3410 | `unsafe { (*RQ[cpu_of(i)].data.get()).tasks[slot_of(i)].as_slot } }` |
| U4 | 3421 | `unsafe { (*RQ[cpu_of(i)].data.get()).tasks[slot_of(i)].id } }` |
| U4 | 3434 | `unsafe { (*RQ[cpu_of(i)].data.get()).tasks[slot_of(i)].proc_id } }` |
| U4 | 3442 | `unsafe { (*RQ[cpu_of(i)].data.get()).tasks[slot_of(i)].runs } }` |
| U2 | 3481 | `pub unsafe fn preempt_point(frame: u64, cpu: usize) { // 不跑调度器的 CPU 直接把标志倒掉再返回。今天 AP 的中断根本不经过这里 // （`isr_stub_cpu_timer` 是独立快路径），这条判断是给"把 AP 接进调度"留的` |
| U2 | 3638 | `unsafe { mm::aspace_switch(target, cpu, next_as_slot) }; // 换出去的那次中断不会经过异常桩出口，所以在这里替它记账（见 trap::p3_record_irq） trap::p3_record_irq(cpu, crate::tsc::now().wrapping_sub(trap::entry_tsc_of(cpu)));` |
| U1 | 3662 | `unsafe { p1_extra_flush(frame) }; crate::tsc::spin(20_000); }` |
| U1 | 3734 | `unsafe { context_load(resume, if_open as u64) } }` |
| U2 | 3770 | `unsafe { preempt_point(frame, cpu) } }` |

### sched/proc

| 类别 | 行 | 形状 |
|---|---|---|
| U4 | 115 | `unsafe impl Sync for StateCell {}  static S: StateCell = StateCell(core::cell::UnsafeCell::new(ProcState {` |
| U4 | 125 | `unsafe { &mut *S.0.get() } } ` |
| U4 | 132 | `unsafe { &*S.0.get() } } ` |

### sched/user

| 类别 | 行 | 形状 |
|---|---|---|
| U2 | 980 | `let raw = unsafe { core::slice::from_raw_parts(frame as *const _ as *const u8, frame_bytes as usize) };` |
| U2 | 1056 | `unsafe { &*(buf.as_ptr() as *const crate::arch::x86_64::trap::TrapFrame) }; frame.r15 = saved.r15; frame.r14 = saved.r14;` |
| U2 | 2319 | `let got = unsafe { core::slice::from_raw_parts(phys.via_hhdm().0 as *const u8, take) }; if got != &want[..take] { let mut k = 0usize;` |
| U2 | 5778 | `unsafe { core::ptr::write_bytes(f.base().via_hhdm().0 as *mut u8, 0, mm::PAGE); core::ptr::write_volatile(` |
| U2 | 5891 | `unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr(), cf.base().via_hhdm().0 as *mut u8, bytes.len()); // 三个槽先填"没写过"的哨兵，用例才能区分"用户真写了"与"页本来就是 0"` |
| U5 | 6582 | `let got = unsafe { ucopy_from(dst.as_mut_ptr().add(done), at as *const u8, want) }; done += got; if got < want {` |
| U5 | 6609 | `let got = unsafe { ucopy_to(at as *mut u8, src.as_ptr().add(done), want) }; done += got; if got < want {` |
| U2 | 6663 | `unsafe { let kva = mm::PhysAddr(pa + (at % pg)).via_hhdm(); core::ptr::write_volatile(kva.0 as *mut u8, src[done]);` |
| U5 | 6699 | `let got = unsafe { ucopy_to(at as *mut u8, buf.as_ptr().add(done), want) }; done += got; if got < want {` |
| U5 | 6741 | `let got = unsafe { ucopy_from(buf.as_mut_ptr().add(done), at as *const u8, want) }; done += got; if got < want {` |
| U5 | 6762 | `mm::with_vmm_lock(\|\| with_scratch(\|buf\| unsafe { ucopy_from(buf.as_mut_ptr(), va as *const u8, len) })) }` |
| U1 | 6787 | `unsafe { core::arch::asm!("pushfq", "pop {}", out(reg) f, options(nomem, preserves_flags)) }; f & (1 << 18) != 0 }` |
| U2 | 6936 | `unsafe { core::ptr::write_bytes(fill as *mut u8, 0, mm::PAGE) }; if copy > 0 { let at = seg.offset + page_in_seg * mm::PAGE as u64;` |
| U2 | 6944 | `unsafe { core::ptr::copy_nonoverlapping(src.as_ptr(), fill as *mut u8, copy) }; } }` |
| U2 | 6968 | `unsafe { core::ptr::write_volatile(sf.base().via_hhdm().0 as *mut u64, 0) }; let m = mm::map(VirtAddr(stack_va), sf, PageFlags::USER_RW).map_err(LoadError::Mm)?; owned.push(m).map_err(LoadError::Mm)?;` |
| U2 | 7051 | `unsafe { core::ptr::write_bytes(fill as *mut u8, 0, mm::PAGE) }; if copy > 0 { let at = seg.offset + page_in_seg * mm::PAGE as u64;` |
| U2 | 7058 | `unsafe { core::ptr::copy_nonoverlapping(src.as_ptr(), fill as *mut u8, copy) }; } // `aspace_map_slot` 收的是**帧号**不是物理地址（它自己乘 PAGE，见 mm.rs 的` |
| U2 | 7092 | `unsafe { core::ptr::write_bytes(stack_frames.base().via_hhdm().0 as *mut u8, 0, 8 * mm::PAGE) }; let mut pas: [u64; 8] = [0; 8]; for j in 0..7u64 {` |
| U2 | 7199 | `let b = unsafe { let kva = mm::PhysAddr(pa + (at % pg)).via_hhdm(); core::ptr::read_volatile(kva.0 as *const u8)` |

### security/cred

| 类别 | 行 | 形状 |
|---|---|---|
| U4 | 104 | `unsafe impl Sync for Cell {}  static TABLE: Cell = Cell(core::cell::UnsafeCell::new(Table {` |
| U4 | 122 | `let t = unsafe { &mut *TABLE.0.get() }; let mut slot = CRED_MAX; let mut i = 0usize;` |
| U4 | 168 | `let t = unsafe { &mut *TABLE.0.get() }; t.stats.lookups = t.stats.lookups.wrapping_add(1); let slot = id.slot ` |
| U4 | 195 | `let t = unsafe { &mut *TABLE.0.get() }; t.stats.denies = t.stats.denies.wrapping_add(1); false` |
| U4 | 207 | `let t = unsafe { &*TABLE.0.get() }; t.n as u32 }` |
| U4 | 220 | `let t = unsafe { &*TABLE.0.get() }; const REC: usize = 28; let mut n = 0usize;` |
| U4 | 250 | `let t = unsafe { &*TABLE.0.get() }; t.stats }` |

### security/rand

| 类别 | 行 | 形状 |
|---|---|---|
| U1 | 159 | `unsafe { core::arch::x86_64::_rdrand64_step(&mut value) }`；CPUID.1:ECX[30] 已确认，只写栈上 u64，四轮共 32 字节 |
| U1 | 175 | `unsafe { core::arch::x86_64::_rdseed64_step(&mut value) }`；CPUID.7.0:EBX[18] 已确认，只写栈上 u64，四轮共 32 字节 |

### sync/mod

| 类别 | 行 | 形状 |
|---|---|---|
| U4 | 614 | `unsafe { &mut *self.lock.data.get() } } }` |
| U4 | 634 | `unsafe impl<T: Send> Sync for IrqSpinLock<T> {} /// SAFETY: 与 `IrqSpinLock` 同一理由 —— `locked` 是原子量；`data` 只在 `OpenGuar…` |
| U4 | 637 | `unsafe impl<T: Send> Sync for OpenSpinLock<T> {}` |
| U4 | 660 | `unsafe { &mut *self.lock.data.get() } } }` |
| U1 | 685 | `unsafe { core::arch::asm!( "pushfq",` |
| U1 | 718 | `unsafe { core::arch::asm!("push {r}", "popfq", r = in(reg) f) }; }` |

第二十八片之前这里是 12 处：`open_window_raw` 的 `asm!("sti")` 与 `close_window_raw` 的
`asm!("cli")` 各占一处。它们现在调 `crate::instructions::sti()`/`cli()`——`instructions`
不在任何环里，所以这条边可以加。剩下两处 U1 **不能**这样换：

* `save_and_cli`（675）要"读 EFLAGS 再清 IF"在**一次** `asm!` 里完成，拆成
  `save_flags() + cli()` 会在两者之间留一个插入点，"保存的是哪一刻的标志"就不再能一眼看出；
* `restore_flags`（708）是 `push; popfq` 一次写回整份 EFLAGS，本来就是一次原子恢复。

**ADR-760 第六片最初把 `Once<T>` 写进本文件，那是错的**：`check-module-interfaces`
立刻红——`环内新边 pci->sync（站点 5）未登记棘轮`。`pci` 与 `sync` 本来就在同一个
强连通分量里（`baseline.known_scc` 的第一项），所以 `pci` 用 `sync::Once` 等于给环加一条边，
ADR-044 的棘轮不许。**修法不是放宽棘轮**，而是把 `Once` 独立成顶层模块 `crate::once`：
它只依赖 `core`、不在任何环里，`pci -> once` 是一条环外单向边。这条弯路留着，
因为"往 `sync` 里加一个原语"看起来天经地义，而在这个仓库里会直接撞门禁。
`instructions` 的第二十八片是**同一个道理的第二次应用**：类型/函数往哪个模块放，
在这一仓库里首先由"它能不能垫在需要它的那个环内模块之下"决定，而不是由"它属于哪一层"决定。


### once

| 类别 | 行 | 形状 |
|---|---|---|
| U4 | 55 | `unsafe impl<T: Send + Sync> Sync for Once<T> {}` （发布/读取的语义由 `state` 的 Acquire/Release 表达）|
| U2 | 71 | `Some(unsafe { (*self.v.get()).assume_init_ref() })` （`get`：读到 `ONCE_READY` 之后构造 `&T`）|
| U2 | 99 | `unsafe { (*self.v.get()).write(v) }` （`init`：CAS 抢到 `EMPTY→BUSY` 之后写入）|

**为什么这 3 处值得单独立一个模块**：`bus/acpi` 与 `bus/pci` 原有 13 处
`UnsafeCell` + `unsafe impl Sync`，每处都要人肉证明"这里真的没有并发写"；
`Once` 把这条证明**做一次**，之后四个静态量都只是 `Once::new()` / `init` / `get`。
审计范围从"四张表各自交代"缩成"一个类型交代一次"——这是 ADR-760 反复强调的口径：
数字只是副产品，缩小审计面才是目标。

### testing/ktest

| 类别 | 行 | 形状 |
|---|---|---|
| U6 | 61 | `let tests = unsafe { core::slice::from_raw_parts(start as *const KTest, bytes / size) };  let mut passed = 0us` |


### time/tsc

| 类别 | 行 | 形状 |
|---|---|---|
| U1 | 31 | `unsafe { core::arch::asm!( "rdtsc",` |

### user/syncprobe

| 类别 | 行 | 形状 |
|---|---|---|
| U1 | 36 | `unsafe { core::arch::asm!("lea {}, [rip + {sym}]", out(reg) p, sym = sym STATE,` |
| U1 | 47 | `unsafe { core::arch::asm!("lea {}, [rip + {sym}]", out(reg) p, sym = sym worker,` |
| U5 | 104 | `let work_proc = match unsafe { rt::find_role(si_va, WORK_PROC_ROLE) } {` |
| U5 | 108 | `let self_proc = match unsafe { rt::find_role(si_va, rt::ROLE_SELF_PROC) } {` |
| U5 | 112 | `let self_aspace = match unsafe { rt::find_role(si_va, rt::ROLE_SELF_ASPACE) } {` |
| U5 | 116 | `let self_thread = match unsafe { rt::find_role(si_va, rt::ROLE_SELF_THREAD) } {` |
| U5 | 176 | `unsafe { let p = core::ptr::addr_of!(SLOTS) as *mut u64;` |

### user/echoargs

| 类别 | 行 | 形状 |
|---|---|---|
| U5 | 10 | `let console = match unsafe { rt::find_console(si_va) } {` |
| U5 | 15 | `let args = match unsafe { rt::args_at(si_va) } {` |

### user/execprobe

| 类别 | 行 | 形状 |
|---|---|---|
| U1 | 63 | `unsafe { core::arch::asm!( "lea {}, [rip + {sym}]",` |
| U1 | 78 | `unsafe { core::arch::asm!( "lea {}, [rip + {sym}]",` |
| U5 | 91 | `unsafe { core::slice::from_raw_parts((msgs_base() + m.0 as u64) as *const u8, m.1) } } ` |
| U5 | 106 | `let b = [unsafe { *table.get_unchecked(nib) }]; let _ = rt::console_write(out, &b); }` |
| U5 | 129 | `let chunk = unsafe { core::slice::from_raw_parts_mut(chunk_base(), 4096) }; let hn = match rt::file_read(fh, c` |
| U5 | 243 | `let job = match unsafe { rt::handle_of_role(si_va, rt::ROLE_JOB) } { Some(h) => h, None => fail(out, M_ERR, -8` |
| U1 | 403 | `unsafe { core::arch::asm!("2: jmp 2b", options(nomem, nostack, noreturn)) }; } }` |
| U5 | 411 | `let stdout = match unsafe { rt::handle_of_role(si_va, rt::ROLE_STDOUT) } { Some(h) => h, None => rt::exit(11),` |
| U5 | 416 | `let args = match unsafe { rt::args_at(si_va) } { Some(a) if !a.is_empty() => a, _ => rt::exit(22),` |

### user/fileprobe

| 类别 | 行 | 形状 |
|---|---|---|
| U1 | 109 | `unsafe { core::arch::asm!("2: jmp 2b", options(nomem, nostack, noreturn)) }; } }` |
| U1 | 117 | `unsafe { core::arch::asm!("lea {}, [rip + {sym}]", out(reg) b, sym = sym SLOTS, options(nomem, nostack, preser` |
| U1 | 126 | `unsafe fn sys3(nr: u64, a1: u64, a2: u64, a3: u64) -> u64 { let ret: u64; // SAFETY: 只有内核能处理这条中断；号走 rax、参数 rdi` |
| U1 | 130 | `unsafe { core::arch::asm!( "int 0x80",` |
| U5 | 147 | `unsafe { core::ptr::write_volatile((slots_base() + off) as *mut u64, v) }; } ` |
| U5 | 152 | `unsafe { core::ptr::write_volatile((slots_base() + off) as *mut u8, b) }; } ` |
| U5 | 157 | `unsafe { core::ptr::read_volatile((slots_base() + off) as *const u8) } } ` |
| U5 | 162 | `unsafe { core::ptr::read_volatile((slots_base() + off) as *const u32) } } ` |
| U5 | 229 | `let n = unsafe { sys3(SYS_FILE_READ, h, slots_base() + off + total, cap - total) }; last = n; if (n as i64) <=` |
| U5 | 247 | `let n = unsafe { sys3(SYS_DIR_READ, h, slots_base() + BUF_DIR, 512) }; if (n as i64) <= 0 \|\| records >= 64 {` |
| U5 | 269 | `unsafe { put(SLOT_ABI, sys3(SYS_ABI_INFO, 0, 0, 0)); ` |
| U5 | 365 | `let _ = unsafe { sys3(SYS_EXIT, 0, 0, 0) }; } }` |

### user/hello

| 类别 | 行 | 形状 |
|---|---|---|
| U1 | 115 | `unsafe { core::arch::asm!("mov {}, rsp", out(reg) rsp, options(nomem, nostack, preserves_flags)) }; rsp & !0xf` |
| U1 | 148 | `unsafe { core::arch::asm!("2: jmp 2b", options(nomem, nostack, noreturn)) }; } }` |
| U1 | 265 | `unsafe fn syscall_fast(nr: u64, a1: u64, a2: u64) -> u64 { let ret: u64; let mut c0: u64;` |
| U1 | 270 | `unsafe { core::arch::asm!( "syscall",` |
| U1 | 291 | `unsafe { core::arch::asm!("mov {}, cs", out(reg) v, options(nomem, nostack, preserves_flags)) }; v as u64 }` |
| U1 | 299 | `unsafe { core::arch::asm!("mov {}, ss", out(reg) v, options(nomem, nostack, preserves_flags)) }; v as u64 }` |
| U1 | 309 | `unsafe fn syscall(nr: u64, a1: u64, a2: u64) -> u64 { let ret: u64; // SAFETY: 见上。`preserves_flags` 是对的：中断门在内核` |
| U1 | 313 | `unsafe { core::arch::asm!( "int 0x80",` |
| U1 | 337 | `unsafe fn syscall3(nr: u64, a1: u64, a2: u64, a3: u64) -> u64 { let ret: u64; // SAFETY: 同 `syscall`；rdx 只是第三个` |
| U1 | 340 | `unsafe { core::arch::asm!( "int 0x80",` |
| U5 | 359 | `let n = unsafe { syscall(SYS_PING, 0, 0) }; SLOTS.ping.store(n, Ordering::Relaxed); // **P7 归因的换位实验**（第一次归因给出 ` |
| U5 | 368 | `let _ = unsafe { syscall(SYS_PING, 1, 0) }; // 2) 参数确实穿过边界：0x2a + 0x12 = 0x3c let sum = unsafe { syscall(SYS_A` |
| U5 | 370 | `let sum = unsafe { syscall(SYS_ADD, 0x2a, 0x12) }; SLOTS.add.store(sum, Ordering::Relaxed); // 3) 没人认领的号必须回 -1` |
| U5 | 373 | `let bad = unsafe { syscall(SYS_NOBODY, 0, 0) }; SLOTS.unknown.store(bad, Ordering::Relaxed); // 读一次 .rodata 再写` |
| U5 | 382 | `let _ = unsafe { syscall(SYS_PING, n, 0) }; n += 1; }` |
| U5 | 401 | `let good = unsafe { syscall(SYS_PEEK, core::ptr::addr_of!(probe) as u64, 0) }; SLOTS.peek_ok.store(good, Order` |
| U5 | 404 | `if unsafe { core::ptr::read_volatile(core::ptr::addr_of!(probe)) } == 0 { SLOTS.peek_ok.store(0, Ordering::Rel` |
| U5 | 407 | `let kern = unsafe { syscall(SYS_PEEK, 0xffff_ffff_8000_0000, 0) }; SLOTS.peek_kernel.store(kern, Ordering::Rel` |
| U5 | 413 | `let unmapped = unsafe { syscall(SYS_PEEK, guard, 0) }; SLOTS.peek_unmapped.store(unmapped, Ordering::Relaxed);` |
| U5 | 425 | `let n = unsafe { syscall(SYS_POKE_BUF, ptr, BUF_LEN) }; SLOTS.buf_n.store(n, Ordering::Relaxed); let mut ok: u` |
| U5 | 431 | `let v = unsafe { core::ptr::read_volatile((ptr + j) as *const u8) }; if v != poke_pattern(j) { ok = 0x1000 + j` |
| U5 | 448 | `unsafe { core::ptr::write_volatile((ptr + j) as *mut u8, write_pattern(j)) }; j += 1; }` |
| U5 | 451 | `let sum = unsafe { syscall(SYS_PEEK_BUF, ptr, BUF_LEN) }; SLOTS.buf_sum.store(sum, Ordering::Relaxed); // 3) 故` |
| U5 | 457 | `let err = unsafe { syscall(SYS_PEEK_BUF, ptr, COPY_MAX + 1) }; SLOTS.buf_err.store(err, Ordering::Relaxed); }` |
| U5 | 463 | `let word = unsafe { syscall(SYS_ABI_INFO, 0, 0) }; SLOTS.abi_word.store(word, Ordering::Relaxed); if word & F_` |
| U5 | 466 | `let n = unsafe { syscall_fast(SYS_PING, 0, 0) }; SLOTS.fast_ping.store(n, Ordering::Relaxed); SLOTS.fast_cs.st` |
| U5 | 472 | `let _ = unsafe { syscall_fast(SYS_PING, k, 0) }; k += 1; }` |
| U5 | 485 | `let n = unsafe { syscall3(SYS_FILE_READ, h, ptr, 4) }; let magic = if n == 4 { // SAFETY: `ptr` 指向本任务栈上这 4 个字节` |
| U5 | 488 | `(unsafe { core::ptr::read_volatile(ptr as *const u32) }) as u64 } else { 0xdead_0000 \| (n & 0xffff)` |
| U5 | 494 | `let _ = unsafe { syscall(SYS_HANDLE_CLOSE, h, 0) }; // 最后一个写：内核等这一格非 0 才读上面三格 SLOTS.h_done.store(HANDLE_DONE, ` |
| U5 | 504 | `unsafe { core::ptr::write_volatile(p, 0xdead) }; // 写成功了 = 隔离没生效。这里不猜结论：把"居然成功了"这件事写回槽位， // 由内核侧的判据去红（红得有数字，而不` |
| U5 | 510 | `let _ = unsafe { syscall(SYS_EXIT, 0, 0) }; // 正常不会回到这里：内核标了 Free 并把 CPU 换给别人了。 // 万一回来了（退出请求被吞掉），就停在自跳转里，等旁观者` |
| U1 | 516 | `unsafe { core::arch::asm!("2: jmp 2b", options(nomem, nostack, noreturn)) }; } }` |
| U1 | 525 | `unsafe { core::arch::asm!("2: jmp 2b", options(nomem, nostack, noreturn)) }; } }` |

### user/probe

| 类别 | 行 | 形状 |
|---|---|---|
| U1 | 141 | `unsafe { core::arch::asm!("lea {}, [rip + {sym}]", out(reg) b, sym = sym SLOTS, options(nomem, nostack, preser` |
| U1 | 152 | `unsafe { core::arch::asm!("lea {}, [rip + {sym}]", out(reg) b, sym = sym SRC, options(nomem, nostack, preserve` |
| U5 | 162 | `unsafe { let p = (slots_base() + off) as *const AtomicU64; (*p).store(v, Ordering::Release);` |
| U1 | 169 | `unsafe fn sys4(nr: u64, a1: u64, a2: u64, a3: u64, a4: u64) -> u64 { let ret: u64; // SAFETY: 只有内核能处理这条中断；号走 r` |
| U1 | 173 | `unsafe { core::arch::asm!( "int 0x80",` |
| U1 | 192 | `unsafe { core::arch::asm!("2: jmp 2b", options(nomem, nostack, noreturn)) }; } }` |
| U5 | 227 | `unsafe { let proc_h = sys4(SYS_PROCESS_CREATE, job_h, 0, 0, 0); put(OFF_PROC_H, proc_h);` |
| U5 | 304 | `unsafe { let abi = sys4(SYS_ABI_INFO, 0, 0, 0, 0); put(OFF_ABI, abi);` |
| U5 | 324 | `if unsafe { core::ptr::read_volatile(p.add(i)) } != PATTERN[i] { ok = 0; }` |
| U5 | 359 | `if unsafe { core::ptr::read_volatile(p.add(i)) } != PATTERN[i] { x_read = 0; }` |
| U5 | 377 | `let v = unsafe { core::ptr::read_volatile(mailbox as *const u64) }; if v != 0 { job_h = v;` |
| U1 | 396 | `unsafe { core::arch::asm!("2: jmp 2b", options(nomem, nostack, noreturn)) }; } }` |

### user/runtime

| 类别 | 行 | 形状 |
|---|---|---|
| U5 | 397 | `let ret = unsafe { syscall_abi(SYS_GETCWD, buf.as_mut_ptr() as u64, buf.len() as u64, 0, 0) };` |
| U5 | 410 | `let ret = unsafe { syscall_abi(SYS_CHDIR, path.as_ptr() as u64, path.len() as u64, 0, 0) };` |
| U1 | 321 | `unsafe fn syscall_abi(nr: u64, a1: u64, a2: u64, a3: u64, a4: u64) -> i64 { let ret: i64; // SAFETY: 只有内核能处理这条中断；号走 ra` |
| U1 | 327 | `unsafe { core::arch::asm!( "int 0x80",` |
| U5 | 350 | `let ret = unsafe { syscall_abi(SYS_PING, 0, 0, 0, 0) }; if ret < 0 { // 1 号今天的分派不会回负数（user.rs:1803）；真出现说明 ABI 漂了，回 0 让` |
| U5 | 366 | `let _ = unsafe { syscall_abi(SYS_EXIT, code, 0, 0, 0) }; loop { core::hint::spin_loop();` |
| U5 | 378 | `let ret = unsafe { syscall_abi(SYS_ABI_INFO, 0, 0, 0, 0) }; ret as u64 }` |
| U5 | 389 | `let ret = unsafe { syscall_abi(SYS_HANDLE_CLOSE, h, 0, 0, 0) }; ret_zero(ret) }` |
| U5 | 397 | `let ret = unsafe { syscall_abi(SYS_HANDLE_DUP, h, rights as u64, 0, 0) }; if ret < 0 { Err(RTError(ret))` |
| U5 | 422 | `let ret = unsafe { syscall_abi(SYS_FILE_READ, h, buf.as_mut_ptr() as u64, buf.len() as u64, 0) }; ret_len(ret) }` |
| U5 | 440 | `let ret = unsafe { syscall_abi(SYS_FILE_OPEN, path.as_ptr() as u64, path.len() as u64, flags, 0) }; if ret < 0 { Err(R` |
| U1 | 480 | `unsafe fn si_page(si_va: u64) -> &'static [u8] { // SAFETY: 见上；长度固定一页，与内核映射的长度一致（ADR-130 决策 1）。 unsafe { core::slice::` |
| U5 | 482 | `unsafe { core::slice::from_raw_parts(si_va as *const u8, SI_PAGE_BYTES) } }` |
| U1 | 522 | `pub unsafe fn handle_of_role(si_va: u64, role: u32) -> Option<Handle> { // SAFETY: 由调用方保证（见上）；si_lookup 之后全是带界的安全切片读。 ` |
| U5 | 524 | `si_lookup(unsafe { si_page(si_va) }, role) }` |
| U1 | 533 | `pub unsafe fn args_at(si_va: u64) -> Option<&'static [u8]> { // SAFETY: 同 `handle_of_role`——那一页由内核映射好且只读。 let page = u` |
| U5 | 535 | `let page = unsafe { si_page(si_va) }; if si_word(page, SI_OFF_MAGIC)? != SI_MAGIC { return None;` |
| U5 | 559 | `let ret = unsafe { syscall_abi(SYS_VMO_CREATE, pages as u64, 0, 0, 0) }; if ret < 0 { Err(RTError(ret))` |
| U5 | 574 | `let ret = unsafe { syscall_abi(SYS_VMO_WRITE, h, off, buf.as_ptr() as u64, buf.len() as u64) }; if ret < 0 { Err(RTErr` |
| U5 | 587 | `let ret = unsafe { syscall_abi(SYS_ASPACE_MAP, vmo, flags, proc, va) }; if ret < 0 { Err(RTError(ret))` |
| U5 | 650 | `let ret = unsafe { syscall_abi( SYS_PROC_ENUM,` |
| U5 | 690 | `let ret = unsafe { syscall_abi(SYS_PROC_STAT, proc, buf.as_mut_ptr() as u64, buf.len() as u64, 0) };` |
| U5 | 736 | `let ret = unsafe { syscall_abi(SYS_FILE_SEEK, h, offset as u64, whence.0 as u64, 0) }; if ret < 0 { Err(RTError(ret))` |
| U5 | 777 | `let ret = unsafe { syscall_abi(SYS_FILE_STAT, h, rec.bytes.as_mut_ptr() as u64, rec.bytes.len() as u64, 0) };` |
| U5 | 797 | `let ret = unsafe { syscall_abi(SYS_DIR_READ, h, buf.as_mut_ptr() as u64, buf.len() as u64, 0) }; ret_len(ret) }` |
| U5 | 955 | `let ret = unsafe { syscall_abi(SYS_CONSOLE_WRITE, h, buf.as_ptr() as u64, buf.len() as u64, 0) }; ret_len(ret) }` |
| U5 | 972 | `let ret = unsafe { syscall_abi(SYS_CONSOLE_READ, h, buf.as_mut_ptr() as u64, buf.len() as u64, 0) }; ret_len(ret) }` |
| U5 | 984 | `let ret = unsafe { syscall_abi(SYS_PROCESS_CREATE, job, 0, 0, 0) }; if ret < 0 { Err(RTError(ret))` |
| U5 | 1001 | `let ret = unsafe { syscall_abi(SYS_THREAD_CREATE, proc_h, entry, stack_top, arg) }; if ret < 0 { Err(RTError(ret))` |
| U5 | 1010 | `let ret = unsafe { syscall_abi(SYS_THREAD_START, thread, arg, 0, 0) }; ret_zero(ret) }` |
| U5 | 1025 | `let ret = unsafe { syscall_abi(SYS_PROCESS_START, proc_h, thread, si_vmo, si_va) }; ret_zero(ret) }` |
| U5 | 1061 | `let ret = unsafe { syscall_abi(SYS_PROCESS_WAIT, proc_h, timeout_ms, 0, 0) }; decode_wait(ret) }` |
| U5 | 1070 | `let ret = unsafe { syscall_abi(SYS_PROCESS_KILL, proc_h, 0, 0, 0) }; if ret < 0 { Err(RTError(ret))` |
| U5 | 1083 | `let ret = unsafe { syscall_abi(SYS_PROC_KILL_BY_PID, u64::from(pid), 0, 0, 0) }; if ret < 0 { Err(RTError(ret))` |
| U5 | 1103 | `let ret = unsafe { syscall_abi(SYS_PROC_REAP, proc_h, 0, 0, 0) }; if ret < 0 { Err(RTError(ret))` |
| U5 | 1116 | `let ret = unsafe { syscall_abi(SYS_SIGACTION, u64::from(signo), h, 0, 0) }; if ret < 0 { Err(RTError(ret)) } else { Ok` |
| U1 | 1124 | `pub unsafe fn sigaction_addr(signo: u32, handler: u64) -> Result<u64, RTError> { if signo == 0 \|\| signo > 32 { retur` |
| U5 | 1127 | `let ret = unsafe { syscall_abi(SYS_SIGACTION, u64::from(signo), handler, 0, 0) }; if ret < 0 { Err(RTError(ret)) } els` |
| U5 | 1134 | `let ret = unsafe { syscall_abi(SYS_SIGRETURN, 0, 0, 0, 0) }; ret_zero(ret) }` |
| U5 | 1141 | `let ret = unsafe { syscall_abi(SYS_FD_LOOKUP, u64::from(fd), 0, 0, 0) }; if ret < 0 { Err(RTError(ret)) } else { Ok(re` |
| U5 | 1148 | `let ret = unsafe { syscall_abi(SYS_FD_CLOSE, u64::from(fd), 0, 0, 0) }; ret_zero(ret) }` |
| U5 | 1156 | `let ret = unsafe { syscall_abi(SYS_FD_READ, u64::from(fd), buf.as_mut_ptr() as u64, buf.len() as u64, 0) }; ret_len(re` |
| U5 | 1164 | `let ret = unsafe { syscall_abi(SYS_FD_WRITE, u64::from(fd), buf.as_ptr() as u64, buf.len() as u64, 0) }; ret_len(ret) ` |
| U5 | 1173 | `let ret = unsafe { syscall_abi(SYS_PIPE2, u64::from(flags), fds.as_mut_ptr() as u64, 0, 0) }; ret_zero(ret)?; Ok(fds)` |
| U5 | 1181 | `let ret = unsafe { syscall_abi(SYS_DUP2, u64::from(oldfd), u64::from(newfd), 0, 0) }; if ret < 0 { Err(RTError(ret)) }` |
| U5 | 1188 | `let ret = unsafe { syscall_abi(SYS_FCNTL, u64::from(fd), u64::from(cmd), u64::from(arg), 0) }; if ret < 0 { Err(RTErro` |
| U5 | 1203 | `let ret = unsafe { syscall_abi(SYS_LOG_READ, buf.as_mut_ptr() as u64, buf.len() as u64, 0, 0) };` |
| U5 | 1224 | `let ret = unsafe { syscall_abi(SYS_PCI_ENUM, buf.as_mut_ptr() as u64, cursor, 0, buf.len() as u64) };` |
| U5 | 1238 | `let ret = unsafe { syscall_abi(SYS_CLOCK_UPTIME, 0, 0, 0, 0) }; if ret < 0 { Err(RTError(ret))` |
| U5 | 1263 | `let ret = unsafe { syscall_abi(SYS_OBJECT_WAIT, h, signals, timeout_ms, 0) }; decode_wait(ret) }` |
| U1 | 1306 | `pub unsafe fn find_console(si_va: u64) -> Option<Handle> { // SAFETY: 契约与 find_role 相同；角色号是 ROLE_LOG。 unsafe { find_ro` |
| U5 | 1308 | `unsafe { find_role(si_va, ROLE_LOG) } }` |
| U1 | 1316 | `pub unsafe fn find_role(si_va: u64, wanted_role: u32) -> Option<Handle> { // SAFETY: 由调用方保证（见上）；与 `handle_of_role` 是同一` |
| U5 | 1318 | `si_lookup(unsafe { si_page(si_va) }, wanted_role) }` |
| U5 | 1341 | `let ret = unsafe { syscall_abi( SYS_DNS_RESOLVE,` |
| U5 | 1375 | `let ret = unsafe { syscall_abi(SYS_FILE_WRITE, h, buf.as_ptr() as u64, buf.len() as u64, 0) } as i64;` |
| U5 | 1398 | `let ret = unsafe { syscall_abi(SYS_SYSINFO, blk.as_mut_ptr() as u64, blk.len() as u64, 0, 0) } as i64;` |
| U5 | 1418 | `let ret = unsafe { syscall_abi( SYS_FB_TEXT,` |
| U5 | 1437 | `let ret = unsafe { syscall_abi(SYS_FB_CLEAR, 0, 0, 0, 0) } as i64; ret > 0 }` |
| U5 | 1453 | `let ret = unsafe { syscall_abi( SYS_PART_ENUM,` |
| U5 | 1473 | `let ret = unsafe { syscall_abi(SYS_PART_INFO, blk.as_mut_ptr() as u64, u64::from(port), 0, 0) } as i64;` |
| U5 | 1505 | `let ret = unsafe { syscall_abi(SYS_CRED_SELF, blk.as_mut_ptr() as u64, 0, 0, 0) } as i64; if ret < 0 { Err(RTError(ret` |
| U5 | 1515 | `let ret = unsafe { syscall_abi(SYS_CRED_LIST, u64::from(cursor), buf.len() as u64, 0, buf.as_mut_ptr() as u64) };` |
| U5 | 1527 | `let ret = unsafe { syscall_abi(SYS_CRED_ALLOWS, u64::from(cap), 0, 0, 0) } as i64; if ret < 0 { Err(RTError(ret)) } el` |
| U5 | 1535 | `let ret = unsafe { syscall_abi(SYS_CRED_STATS, blk.as_mut_ptr() as u64, 0, 0, 0) } as i64; if ret < 0 { Err(RTError(re` |
| U5 | 1548 | `let ret = unsafe { syscall_abi(SYS_NET_ARP_LEN, 0, 0, 0, 0) } as i64; if ret < 0 { Err(RTError(ret)) } else { Ok(ret a` |
| U5 | 1558 | `let ret = unsafe { syscall_abi(SYS_NET_ARP_ENUM, u64::from(cursor), buf.len() as u64, buf.len() as u64, buf.as_mut_ptr` |
| U5 | 1571 | `let ret = unsafe { syscall_abi(SYS_NET_SEND, frame.as_ptr() as u64, frame.len() as u64, 0, 0) }; if ret == 0 { Ok(()) ` |
| U5 | 1581 | `let ret = unsafe { syscall_abi(SYS_NET_RECV, buf.as_mut_ptr() as u64, buf.len() as u64, timeout_ms, 0) }; Ok(ret as us` |
| U5 | 1590 | `let ret = unsafe { syscall_abi(SYS_NET_INFO, blk.as_mut_ptr() as u64, 0, 0, 0) } as i64; if ret < 0 { Err(RTError(ret)` |
| U5 | 1668 | `let ret = unsafe { syscall_abi(SYS_FS_CREATE, path.as_ptr() as u64, path.len() as u64, 0, 0) }; if ret < 0 { Err(RTErr` |
| U5 | 1675 | `let ret = unsafe { syscall_abi(SYS_FS_UNLINK, path.as_ptr() as u64, path.len() as u64, 0, 0) }; if ret < 0 { Err(RTErr` |
| U5 | 1686 | `let ret = unsafe { syscall_abi(SYS_FILE_APPEND, path.as_ptr() as u64, path.len() as u64, data.as_ptr() as u64, data.le` |
| U5 | 1832 | `unsafe { syscall_abi(nr, a1, a2, a3, 0) } }` |
| U5 | 1888 | `let r = unsafe { syscall_abi(SYS_MMAP, len as u64, 0, 0, 0) }; if (r as i64) < 0 { return Err(RTError::FAULT);` |
| U5 | 1897 | `let r = unsafe { syscall_abi(SYS_MUNMAP, addr as u64, len as u64, 0, 0) }; if (r as i64) < 0 { return Err(RTError::FAU` |
| U5 | 1521 | `let ret = unsafe { syscall_abi( SYS_BLK_ENUM, u64::from(cursor), buf.len() as u64, buf.as_mut_ptr() as u64, 0 ) };` |
| U5 | 1543 | `let ret = unsafe { syscall_abi( SYS_BLK_READ, u64::from(port), lba, buf.len() as u64, buf.as_mut_ptr() as u64 ) };` |
| U5 | 1565 | `let ret = unsafe { syscall_abi( SYS_BLK_WRITE, u64::from(port), lba, buf.len() as u64, buf.as_ptr() as u64 ) };` |
| U5 | 1584 | `let ret = unsafe { syscall_abi(SYS_BLK_FLUSH, u64::from(port), 0, 0, 0) } as i64;` |
| U1 | 1951 | `pub unsafe fn alloc(&mut self, size: usize, align: usize) -> *mut u8 { if size == 0 { return core::ptr::null_mut();` |

### user/runtime/exec

| 类别 | 行 | 形状 |
|---|---|---|
| U1 | 48 | `unsafe { core::arch::asm!( "lea {}, [rip + {sym}]",` |

### user/sdkdemo

| 类别 | 行 | 形状 |
|---|---|---|
| U1 | 58 | `unsafe { core::arch::asm!( "lea {0}, [rip + {1}]",` |
| U5 | 73 | `let s = unsafe { core::slice::from_raw_parts(msgs_base().add(off), len) }; let _ = rt::console_write(h, s); }` |
| U5 | 81 | `unsafe { core::ptr::write(buf.as_mut_ptr(), b'0') }; return 1; }` |
| U5 | 89 | `unsafe { core::ptr::write(tmp.as_mut_ptr().add(n), b'0' + d) }; v /= 10; n += 1;` |
| U5 | 96 | `let src = unsafe { core::ptr::read(tmp.as_ptr().add(n - 1 - k)) }; unsafe { core::ptr::write(buf.as_mut_ptr().` |
| U5 | 97 | `unsafe { core::ptr::write(buf.as_mut_ptr().add(k), src) }; k += 1; }` |
| U5 | 149 | `unsafe { rt::find_console(si_va) } }; ` |
| U5 | 162 | `u32::from(unsafe { core::ptr::read_unaligned(rec.as_ptr().add(off)) }) }; let u = rd(5) \| (rd(6) << 8) \| (rd` |
| U5 | 180 | `unsafe { let p = core::ptr::addr_of!(SLOTS) as *mut u64; core::ptr::write_volatile(p.add(1), u64::from(uid));` |
| U5 | 205 | `let _ = rt::console_write(handle, unsafe { core::slice::from_raw_parts(num.as_ptr(), n) });` |
| U5 | 210 | `let _ = rt::console_write(handle, unsafe { core::slice::from_raw_parts(num.as_ptr(), n) });` |
| U5 | 215 | `let _ = rt::console_write(handle, unsafe { core::slice::from_raw_parts(num.as_ptr(), n) });` |

### user/shell

| 类别 | 行 | 形状 |
|---|---|---|
| U1 | 208 | `unsafe { core::arch::asm!("lea {}, [rip + {sym}]", out(reg) b, sym = sym MSGS, options(nomem, nostack, preserv` |
| U5 | 219 | `unsafe { core::slice::from_raw_parts((msgs_base() + m.0 as u64) as *const u8, m.1) } } ` |
| U1 | 375 | `unsafe { core::arch::asm!( "lea {}, [rip + {sym}]", out(reg) b, sym = sym MSGS2,` |
| U5 | 386 | `unsafe { core::slice::from_raw_parts((msgs2_base() + m.0 as u64) as *const u8, m.1) } } ` |
| U1 | 229 | `unsafe { core::arch::asm!("2: jmp 2b", options(nomem, nostack, noreturn)) }; } }` |
| U1 | 339 | `unsafe { core::arch::asm!( "lea {0}, [rip + {1}]",` |
| U5 | 354 | `unsafe { SINK_LEN = 0; SINK_TRUNC = false;` |
| U5 | 366 | `unsafe { SINK_ON = false; let base = sink_base() as *const u8;` |
| U5 | 376 | `unsafe { if !SINK_ON { return None;` |
| U5 | 474 | `let console = match unsafe { rt::find_console(si_va) } { Some(h) => h, None => {` |
| U5 | 489 | `if let Some(argv) = unsafe { rt::args_at(si_va) } { let line = argv.split(\|&b\| b == 0).next().unwrap_or(&[])` |
| U1 | 366 | `unsafe { core::arch::asm!("lea {}, [rip + {sym}]", out(reg) b, sym = sym RMSGS,` |
| U5 | 371 | `let m = unsafe { core::slice::from_raw_parts((b + off as u64) as *const u8, len) };` |
| U5 | 422 | `let dst = unsafe { core::slice::from_raw_parts_mut(in_base(), IN_CAP) };` |
| U5 | 426 | `let data: &'static [u8] = unsafe { core::slice::from_raw_parts(in_base() as *const u8, n) };` |
| U5 | 383 | `let Some(job) = (unsafe { rt::handle_of_role(si_va, rt::ROLE_JOB) }) else {` |

### user/shell/notify

| 类别 | 行 | 形状 |
|---|---|---|
| U5 | 20 | `unsafe { core::ptr::read_unaligned(bytes.as_ptr().add(offset) as *const u32) }` |
| U5 | 25 | `unsafe { core::ptr::read_unaligned(bytes.as_ptr().add(offset) as *const u64) }` |
| U1 | 38 | `unsafe fn run(si_va: u64) -> u32 {` |
| U5 | 40 | `let Some(args) = (unsafe { rt::args_at(si_va) }) else { return 2 };` |
| U5 | 52 | `let Some(self_thread) = (unsafe { rt::find_role(si_va, rt::ROLE_SELF_THREAD) }) else { return 2 };` |
| U5 | 56 | `unsafe { core::ptr::copy_nonoverlapping(base, header.as_mut_ptr(), RING_HEADER) };` |
| U5 | 65 | `let producer = unsafe { &*((ring_va + OFF_PRODUCER as u64) as *const AtomicU64) };` |
| U5 | 66 | `let consumed = unsafe { &*((ring_va + OFF_CONSUMED as u64) as *mut AtomicU64) };` |
| U5 | 75 | `unsafe { core::ptr::copy_nonoverlapping(base.add(offset), record.as_mut_ptr(), RING_RECORD) };` |
| U1 | 82 | `unsafe { core::arch::asm!("lea {0}, [rip + {sym}]"` |
| U5 | 99 | `let code = unsafe { run(si_va) };` |

### user/shell/registry

| 类别 | 行 | 形状 |
|---|---|---|
| U5 | 75 | `unsafe { STDIN = s }; } ` |
| U5 | 81 | `unsafe { STDIN } } ` |
| U5 | 388 | `let job = match unsafe { rt::handle_of_role(c.si_va, rt::ROLE_JOB) } { Some(h) => h, None => {` |
| U5 | 418 | `match unsafe { rt::handle_of_role(c.si_va, rt::ROLE_JOB) } { Some(h) => Some(h), None => {` |
| U5 | 700 | `let sleep_h = match unsafe { rt::handle_of_role(c.si_va, rt::ROLE_SELF_PROC) } { Some(h) => h, None => {` |
| U5 | 933 | `let h = match unsafe { rt::handle_of_role(c.si_va, rt::ROLE_SELF_PROC) } { Some(h) => h, None => {` |
| U5 | 347 | `let Some(job) = (unsafe { rt::handle_of_role(c.si_va, rt::ROLE_JOB) }) else {` |

### capture

ADR-247 主内核捕获交接与共享 ABI：U1 5（`unsafe extern "C"` 的三个入口声明、`mov rsp` 取旧栈；
原来的 4 处 `cli`/`cli_hlt` 已换 `instructions::`，见第二十三刀）、U2 10、U4 8。
第四十二片：`SNAPSHOTS`/`REGIONS`/`BOOT_INFO` 三个 static 各补 `snap_words`/`regions_mut`/
`boot_info`/`boot_info_mut` 访问器（4 处），替掉 7 处调用点的裸解引用；`STACKS[cpu]` 那句
`unsafe { &*addr_of!(STACKS[cpu]) }` 整个消失 —— 它只为拿 `bytes` 字段的地址，`UnsafeCell::get`
本就安全，这句 unsafe 一直在为"取字段"付账。26 → 23。ABI 一个字节没动（`snapshots_phys`/
`regions_phys` 仍指向 offset 0 的定长数组，与第二内核的解释方式一致）。
原文：U1 9（CLI/RSP/RBP、栈切换与第二内核跳转），U2 11（8 MiB 固定 capture 区、HHDM 拷贝、静态物理地址翻译），U4 10（每 CPU UnsafeCell 栈/快照与 BootInfo 单写者）。所有 AP 停车前只写自身槽；旧栈 `Site`/`TrapFrame` 在切栈后复制，捕获终点不返回。

### capture/ahci

U2 5：首 4 GiB HHDM 内的 AHCI MMIO 与 256 KiB DMA 别名；范围、页对齐、32 位 ABAR 边界先验，volatile 访问，单 leader，AP 已停车。

### capture/paging

U1 2（CR3 写/读），U2 2（capture `.bss` 内静态页表与 HHDM/UC 叶子）：表项在切 CR3 前单线程发布，镜像 VA/PA 差固定，切后不再修改。

### capture/serial

U1 3：16550 与 isa-debug-exit 端口 I/O；无内存解引用，IF 已关，THRE 等待有界。

### diag/exit

U1 1：启动期安装的 `extern "C"` 函数指针经 `transmute` 取出；U2 2：调用 capture 入口与停止循环。安装发生在 capture 初始化成功后，失败路径不调用空指针。

### user/init

| 类别 | 行 | 形状 |
|---|---|---|
| U1 | 18 | `msgs_base` 的 RIP 相对 `lea`，只取自家 MSGS 地址 |
| U1 | 26 | `stress_base` 的 RIP 相对 `lea`，只取自家 STRESS_MSG 地址 |
| U1 | 34 | `counters_base` 的 RIP 相对 `lea`，只取自家 COUNTERS_MSG 地址 |
| U5 | 40 | `msg` 按常量偏移/长度从 MSGS 构造只读切片 |
| U5 | 45 | `stress_msg` 按常量偏移/长度从 STRESS_MSG 构造只读切片 |
| U5 | 50 | `counters_msg` 按常量偏移/长度从 COUNTERS_MSG 构造只读切片 |
| U1 | 62 | `is_stress` 的 RIP 相对 `lea`，只取自家 STRESS_EXE 地址 |
| U5 | 64 | 按 11 字节常量从 STRESS_EXE 构造只读切片 |
| U1 | 72 | `slash` 的 RIP 相对 `lea`，只取自家 SLASH 地址 |
| U5 | 74 | 按 1 字节常量从 SLASH 构造只读切片 |
| U1 | 81 | `unit_buf` 的 RIP 相对 `lea`，只取自家 UNIT_BUF 地址 |
| U5 | 83 | `unit_buf` 按 512 字节常量构造独占可变切片 |
| U5 | 124 | 从内核校验过的 StartupInfo 读 ROLE_LOG |
| U5 | 126 | 从内核校验过的 StartupInfo 读 ROLE_SELF_PROC |
| U5 | 128 | 从内核校验过的 StartupInfo 读 ROLE_JOB |
| U5 | 131 | 从内核校验过的 StartupInfo 读 argv 区 |

### user/init/bin/p2init

| 类别 | 行 | 形状 |
|---|---|---|
| U1 | 31 | 本地 98 号 fsync 的 `int 0x80`（句柄走 rdi，无用户指针） |
| U5 | 158 | 从内核映射的只读 StartupInfo 读 ROLE_JOB 句柄（带界切片读） |
| U5 | 160 | 从内核映射的只读 StartupInfo 读 ROLE_LOG 句柄（带界切片读） |

### user/init/bin/dynprobe

| 类别 | 行 | 形状 |
|---|---|---|
| U5 | 25 | 从内核映射的只读 StartupInfo 读 ROLE_JOB 句柄（带界切片读，ADR-893） |
| U5 | 26 | 从内核映射的只读 StartupInfo 读 ROLE_LOG 句柄（带界切片读，ADR-893） |

### user/init/bin/muslprobe

| 类别 | 行 | 形状 |
|---|---|---|
| U5 | 23 | 从内核映射的只读 StartupInfo 读 ROLE_JOB 句柄（带界切片读，ADR-894） |
| U5 | 24 | 从内核映射的只读 StartupInfo 读 ROLE_LOG 句柄（带界切片读，ADR-894） |

### user/svcprobe

| 类别 | 行 | 形状 |
|---|---|---|
| U1 | 12 | `msg_base` 的 RIP 相对 `lea`，只取自家 MSG 地址 |
| U5 | 19 | 从内核校验过的 StartupInfo 读 argv 区 |
| U5 | 24 | 从内核校验过的 StartupInfo 读 ROLE_SELF_PROC |
| U5 | 26 | 从内核校验过的 StartupInfo 读 ROLE_STDOUT，失败回退 ROLE_LOG |
| U5 | 27 | 从内核校验过的 StartupInfo 读 ROLE_LOG |
| U5 | 30 | 按 9 字节常量从 MSG 构造只读切片 |
| U5 | 36 | 按 1 字节常量从 MSG 构造只读切片 |
| U5 | 25 | 按固定 9 字节范围从 MSG 构造只读切片 |

### user/pipeprobe

| 类别 | 行 | 形状 |
|---|---|---|
| U1 | 31 | `msg` 的 RIP 相对 `lea`，只取自家 MSG 地址 |
| U5 | 33 | `msg` 按常量偏移/长度构造只读切片 |
| U1 | 39 | `a` 的 RIP 相对 `lea`，只取自家 A 地址 |
| U5 | 41 | `a` 按 4096 字节构造独占可变切片 |
| U1 | 47 | `b` 的 RIP 相对 `lea`，只取自家 B 地址 |
| U5 | 49 | `b` 按 4096 字节构造独占可变切片 |
| U5 | 72 | 从内核校验过的 StartupInfo 读 ROLE_LOG |
| U1 | 97 | RIP 相对取得自家 `aurora_pipe_handler` 地址 |
| U5 | 99 | 以有效用户态 handler 地址调用 `sigaction_addr(13, handler)` |

**filesystem/initramfs —— 已清零（第二十三刀）**

`static mut ROOT: Option<Initramfs<'static>>` → `static ROOT: Once<Initramfs<'static>>`。
两处 unsafe（写一次、借一次）一起消失。ADR-337 原本在这里写着"没有锁、没有并发窗口"——
那是一句**论证**，`Once` 把它变成了一个**类型**。重复挂载现在保留第一次而不是覆盖，
这条语义变化写进了源代码的注释（实际路径上 `stage_initrd` 只调一次）。 |

### user/runtime/sigrt

| 类别 | 行 | 形状 |
|---|---|---|
| U1 | 203 | `unsafe { core::arch::asm!("lea {}, [rip + aurora_rt_sig_rest` |
| U5 | 222 | `unsafe { syscall_abi(SYS_RT_SIGACTION, signo, p, q, sigsetsi` |
| U5 | 251 | `unsafe { syscall_abi(SYS_RT_SIGPROCMASK, how, p, q, sigsetsi` |
| U5 | 269 | `unsafe { syscall_abi(SYS_SIGALTSTACK, p, q, 0, 0) } } ` |
| U5 | 276 | `unsafe { syscall_abi(SYS_RT_SIGPROCMASK, how, set_ptr, old_p` |

### user/sigprobe

| 类别 | 行 | 形状 |
|---|---|---|
| U1 | 173 | `unsafe { core::arch::asm!("lea {}, [rip + child_helper_entry` |
| U1 | 186 | `unsafe { core::arch::asm!("lea {}, [rip + {sym}]", out(reg) ` |
| U5 | 236 | `let (signo, saved_r12, gregs_ptr) = unsafe { ((*si).signo(),` |
| U5 | 243 | `unsafe { (*gregs_ptr)[gregs::G_R12] = 0x5E5E_5E5E_5E5E_5E5E;` |
| U1 | 253 | `unsafe { core::arch::asm!("mov {}, rsp", out(reg) rsp_now, o` |
| U5 | 265 | `let interrupted_sp = unsafe { (*uc).uc_mcontext.gregs[15] };` |
| U1 | 294 | `unsafe { core::arch::asm!("mov {}, rsp", out(reg) rsp_now, o` |
| U5 | 316 | `let (pid, code, status, signo) = unsafe { ((*si).pid(), (*si` |
| U1 | 405 | `unsafe { core::arch::asm!("lea {}, [rip + {sym}]", out(reg) ` |
| U1 | 427 | `unsafe { sig11_target_fn() }; if FAULT_CNT.load(Ordering::Se` |
| U5 | 558 | `unsafe { let _ = core::ptr::read_volatile(0x1000_0000usize a` |

> ADR-880 C12 补记：`user/sigprobe` 现计 U1=9、U5=8（较 C11 初版增加 `st_cnt` RIP 相对取址与压力 handler `rsp` 读取各若干处；安全论证同本节：固定符号基址、固定字段偏移、计数全部走 `AtomicU64`）。

### user/aurora-tools/bin/mkfs_aurora

| 类别 | 行 | 形状 |
|---|---|---|
| U5 | 11 | `let console = match unsafe { rt::find_console(si_va) } {` |
| U5 | 16 | `let blob = match unsafe { rt::args_at(si_va) } {` |

### user/aurora-tools/bin/parttool

| 类别 | 行 | 形状 |
|---|---|---|
| U5 | 11 | `let console = match unsafe { rt::find_console(si_va) } {` |
| U5 | 16 | `let blob = match unsafe { rt::args_at(si_va) } {` |

### user/aurora-tools/bin/aurora_install

| 类别 | 行 | 形状 |
|---|---|---|
| U5 | 11 | `let console = match unsafe { rt::find_console(si_va) } {` |
| U5 | 16 | `let blob = match unsafe { rt::args_at(si_va) } {` |

### user/installprobe

| 类别 | 行 | 形状 |
|---|---|---|
| U5 | 93 | `unsafe { core::ptr::read_volatile(base.add(index)) }` |
| U5 | 102 | `unsafe { core::ptr::write_volatile(base.add(index), value) }` |

### user/aurora-tools/bin/aurora_store

| 类别 | 行 | 形状 |
|---|---|---|
| U5 | 11 | `let console = match unsafe { rt::find_console(si_va) } {` |
| U5 | 16 | `let blob = match unsafe { rt::args_at(si_va) } {` |

### user/storeprobe

| 类别 | 行 | 形状 |
|---|---|---|
| U5 | 33 | `unsafe { core::ptr::write_volatile(base.add(i), value) }` |

> AI生成
