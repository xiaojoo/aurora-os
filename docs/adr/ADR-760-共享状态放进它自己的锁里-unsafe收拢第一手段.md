# ADR-760：**把共享状态放进它自己的锁里** —— unsafe 收拢的第一手段，与分期边界

状态：**已采纳**（2026-12-14；`check 56/56`；四片已落地：`block_notify` 2→0、`vfs_ro` 30→0、`time/timer` 14→0、`block_io` 14→0，全 workspace 933 → 873）
关联：AGENTS 硬约束 1（不重写 mm/sched/trap）、`docs/security/unsafe-whitelist.toml`、
`docs/security/unsafe-census.md`、`docs/architecture/module-interfaces.toml`、ADR-259（通知账本）。

> 写作纪律：每条结论标「实测」。数字全部由 `tools/aurora.py` 的 `unsafe_sites()` 重算得到
> （与 `check-unsafe` 同一套规则），不是手数。

## 1 背景：三套口径先分清

同一天里"unsafe 有多少处"有四个数在流传，它们**不是一回事**（实测）：

| 口径 | 数 | 来源 |
|---|---|---|
| 全 workspace（38 个包，含 `user/*`） | **933**（本片后 931） | `unsafe_census()` 求和，`check-unsafe` 用它 |
| 仅 `kernel/src`（门禁同规则） | **595** = 产品路径 532 + `ktests` 63 | 同一函数按 `path` 前缀过滤 |
| 仅 `kernel/src`（纯文本 `unsafe` 声明） | **591** | 行级正则，含注释外的四种形状 |
| 历史中间态 | 531 / 784 | ADR-175（530→531）、ADR-310 那一轮 |

**所以"内核约 591 处"与"普查文档登记 933"都对，只是量的不是同一件事。**
`unsafe-census.md` 文件头此前同时写着 933 与 784（一段坏掉的旧表，缺 U6、两个总计），
本片一并修掉，并写明口径。

### 1.1 分布（实测，产品路径 532）

| 模块前缀 | 处数 | | 单文件 top | 处数 |
|---|---|---|---|---|
| memory | 118 | | `memory/mm` | 105 |
| arch | 69 | | `filesystem/vfs_ro` | 30 |
| sched | 61 | | `sched/mod` | 30 |
| driver | 51 | | `sched/user` | 28 |
| filesystem | 51 | | `arch/x86_64/trap` | 27 |
| bus | 30 | | `driver/mod` | 26 |
| capture | 25 | | `capture` | 25 |
| boot | 23 | | `boot/limine` | 23 |
| display | 18 | | `arch/x86_64/smp` | 17 |

### 1.2 真正的病：同一形状重复几百次

`kernel/src` 里 **55 个 `unsafe impl Sync`**（产品路径），逐个看过去几乎都是同一个模板：

```rust
struct XxxCell(core::cell::UnsafeCell<T>);
unsafe impl Sync for XxxCell {}
static XXX: XxxCell = XxxCell(core::cell::UnsafeCell::new(INIT));
static XXX_LOCK: IrqSpinLock<()> = IrqSpinLock::new(RANK_XXX, ());
// 每次访问：let _g = XXX_LOCK.lock(); let t = unsafe { &mut *XXX.0.get() };
```

实测清单（前若干）：`arch/hooks.rs:55`、`arch/x86_64/apic.rs:298`、`smp.rs:47/560/729`、
`trap.rs:229/635/1293`、`bus/acpi.rs:251/1351`、`bus/pci.rs:51/58`、`capture.rs:26/40/49/56`、
`driver/ahci.rs:459/1017`、`driver/mod.rs:137/663`、`driver/nvme.rs:212`、`driver/virtio.rs:592/1390`、
`driver/xhci.rs:939`、`filesystem/block_io.rs:433` ……

**问题不是"这些地方非得 unsafe"，而是"这块数据必须在持锁时访问"这条规则只写在注释里。**
编译器看不见它，于是每读一次就要一次 `unsafe`，每个包装类型还要一个 `unsafe impl Sync`。
`unsafe-census.md` 里大量条目的 justification 就是一句"访问都在 `RANK_xx` 锁内"——
那句话本来该由类型系统保证。

## 2 决策

**采用"数据放进锁里"作为 unsafe 收拢的第一手段**：`IrqSpinLock<T>` / `OpenSpinLock<T>`
已经支持 `const fn new(rank, v)` 与 `IrqGuard::get() -> &mut T`（`sync/mod.rs:761/618`，实测），
所以迁移是这个形状：

```rust
static STATE: IrqSpinLock<State> = IrqSpinLock::new(RANK_NOTIFY, EMPTY_STATE);
let mut g = STATE.lock_checked().ok_or(NotifyError::Locked)?;
body(g.get())
```

锁等级、关中断行为、`lock_checked` 的失败路径、ISR 拒绝规则**全部不变**；
变的只有"数据归谁"，以及 `unsafe impl Sync` 与 `UnsafeCell::get` 一起消失。

### 2.1 已落地的三十一片（含一片宿主补齐）

**第一片 `filesystem/block_notify`（U4 2 → 0）**

- 改前：`Cell(UnsafeCell<State>)` + `unsafe impl Sync` + `static STATE` +
  `static NOTIFY_LOCK: IrqSpinLock<()>` + 一处 `unsafe { &mut *STATE.0.get() }`（U4 = 2）。
- 改后：`static STATE: IrqSpinLock<State>`，`with_state` 拿 `guard.get()`，**零 unsafe**。

**第二片 `filesystem/vfs_ro`（U4 30 → 0，本系列最大的一块单文件）**

- 四个同型包装一起拆掉：`DentryCell` / `InodeCell` / `SbCell` / `PageCacheCell`，
  各带一个 `unsafe impl Sync`；四把锁原本就在（`DENTRY_LOCK` / `INODE_LOCK` / `SB_LOCK` /
  `CACHE_LOCK`），全部是 `IrqSpinLock<()>`，只"守"不"装"。
- 改法是完全机械的：`static X: IrqSpinLock<Table> = IrqSpinLock::new(RANK, Table{...})`，
  访问点 `let _g = X_LOCK.lock(); let t = unsafe { &mut *X.0.get() };` →
  `let mut g = X.lock(); let t = g.get();`。**26 个访问点、4 个 `unsafe impl Sync` 一并对消。**
- 四个表的等级分工没动：dentry / inode / superblock 同为 `RANK_DENTRY(38)`，
  页缓存为 `RANK_GROW(4)`——**所以"页缓存不能在 dentry 锁内取"这条锁序纪律原样保留**，
  只是现在由 `IrqGuard` 的 rank 检查守，不是靠注释。
- 对账：`total 931 → 901`、`U4 256 → 226`；`unsafe-census.md` 与 `unsafe-whitelist.toml`
  的该模块段删除；`module-interfaces.toml` 的 `storage.unsafe_scope` 保持 `[]` 并加注。

**第三片 `time/timer`（U4 14 → 0）**

- 两个包装（`TableCell` / `BottomCell`）+ 两把只"守"不"装"的锁（`TABLE_LOCK` / `BOTTOM_LOCK`）
  合并成 `static TABLE: IrqSpinLock<Table>` / `static BOTTOM: IrqSpinLock<Bottom>`。
- **这一片有个不能弄错的细节**：这两把锁原来是 `IrqSpinLock::new_isr_taken(RANK_TIMER, ())`，
  不是 `new(...)`。ADR-081 决策 2 写明 `RANK_TIMER(6)` 会在中断上下文里取，标成"从不在中断里取"
  会在等锁时开窗口，而等它的可能正是中断 ⇒ 自死锁。合并时**必须保留 `new_isr_taken`**，
  本片照原样保留了，并在 static 上方把原因重新写了一遍。
- 对账：`total 901 → 887`、`U4 226 → 212`。

**第四片 `filesystem/block_io`（U4 14 → 0）**

- 两个包装（`QueueCell` / `KeyedQueueCell`）**本来就共用同一把 `QUEUE_LOCK`**（`RANK_BLOCK`）。
- 这里做了一个与前三片不同的选择：**不拆成两把锁**，而是把两个池并进一个结构
  `BlockQueues { q: Queue, k: KeyedQueue }`，`static QUEUES: IrqSpinLock<BlockQueues>`。
  理由：拆成两把同 rank 的锁，会让"某处同时看两池"变成**同级嵌套**——那正是锁序自检该报的形状；
  合并成一个结构则锁粒度与语义**一个字都没改**，只是数据从 `UnsafeCell` 挪进了锁里。
- 教训记下：形状是"多个静态量共用一把锁"时，正确解是**把它们并成一个结构进同一把锁**，
  而不是一人一把锁。这决定了这一片是 14 处全消、且没有引入任何新的锁序风险。
- 对账：`total 887 → 873`、`U4 212 → 198`。

**第五片 `network/socket` 的重传载荷池（U4 6 → 3）**

- `RETX_POOL` 是 ADR-753 的 274 KiB 载荷池（`[[u8; 1460]; 192]`，16 连接 × 12 段），
  形状与前四片完全同款：`struct RetxPool(UnsafeCell<...>)` + `unsafe impl Sync` +
  旁边一把 `RETX_BUF_LOCK: IrqSpinLock<()>`。所有访问（存、取）本来就在这把锁里。
- 改成 `static RETX_POOL: IrqSpinLock<[[u8; TCP_PAYLOAD_MAX]; RETX_POOL_SLOTS]>`，
  `RANK_NET=36` 不变；连"大数组放静态 .bss"这一点也没变（`IrqSpinLock<T>` 是纯结构体，
  非堆分配）。`RETX_POOL_LEN` 那组 `AtomicU32` 本来就在锁外，保持不动。
- 这一片没有新东西可学，价值在于**验证第四片的判据能复用**：只要"锁已在、数据在锁外"，
  无论载荷是 8 字节的记账还是 274 KiB 的缓冲，收敛方式完全一样。
- 对账：`total 873 → 870`、`U4 198 → 195`。

**同一模块里没跟着消的 3 处，以及为什么**

`SocketTcp`（`UnsafeCell<Option<ConnState>>` + `Sync` + `get`/`with`）的 SAFETY 说"读写都在
`TABLE` 锁内"，而 `TABLE` 确实已经是 `IrqSpinLock<SocketTable>`——看上去该零成本消掉。
但它的入口签名是 `&self`：`s.tcp.get()` 从一个 `&Socket` 上取，而 `&Socket` 常常来自
`g.get()` 的共享借用链。要消掉必须把 `get`/`with` 改成 `&mut self` 并改全部调用点，
这是 **API 形状变更**（和 `driver/mod::mmio_of` 同一类），不是迁移。留作单独一片。

**顺带修掉的一处漏登记**

`module-interfaces.toml` 的 `network` 段原本写着 `unsafe_scope = []`——因为本域 `status`
还是"目标设计"，从没对过账。实测是 `network/arp_table:U4`（6）与 `network/socket:U2,U4`（4），
已按事实补登记。这说明 `check-module-interfaces` 只抓"登记了但源码算不出来"（虚报），
**抓不到漏登记**——反向对账还得靠 `check-unsafe` 的模块数与 census 表逐段比。

**第六片 `sync::Once<T>` + `bus/acpi` + `bus/pci`（新抽象，U4 13 → 0，抽象自身 +3）**

这一片和前面五片性质不同：不是"把数据放进已有的锁"，而是**先写一个抽象再迁**。
`bus/acpi` 的摘要（`SumCellSync` + 一个手写的 `SUMMARY: AtomicU64` 哨兵）与表登记表
（`RefsCell`），`bus/pci` 的 ECAM（`EcamCell`）与设备表（`TableCell`），四块都是
**启动期写一次、之后只读**。给它们配 `IrqSpinLock` 是错的：读侧出现在 probe、syscall、
日志里，每次读都 `cli` + 自旋，代价与语义都不对。

`Once<T>` 的形状：

```text
state: AtomicU8       // 0 空 → 1 正在写 → 2 就绪
v:     UnsafeCell<MaybeUninit<T>>
```

- `init(v)`：CAS `EMPTY→BUSY` 抢唯一写者 → `write` → `Release` 置 `READY`。
  **已就绪返回 `Err(v)`**，不静默丢弃——"重复初始化"在启动编排里是值得看见的事实
  （与 `driver::register` 回 `false` 同律）。若别人正在写，自旋等它落地再回 `Err`。
- `get()`：一次 `Acquire` 读，`READY` 才构造 `&T`。**无锁、不关中断**，
  所以可以出现在 ISR 里（这与 `irq/mod` 那种"ISR 无锁读"不冲突：那里是无锁读写同一张表，
  这里是无锁读 + 单次发布）。
- 不实现 `Drop`、永不重置：`T` 随 static 活到关机。给了个 `#[cfg(ktests)] reset_for_test`
  供用例之间清槽。

**它第一次被写进了 `sync/mod.rs`，然后被门禁打回**：`check-module-interfaces` 报
`环内新边 pci->sync（站点 5）未登记棘轮`——`pci` 与 `sync` 本来就在同一个强连通分量里
（`baseline.known_scc` 的第一项），所以 `pci` 用 `sync::Once` 等于给这个环加一条边，
而 ADR-044 的棘轮写着"环内引用只许减不许增"。

修法有两條，选的是第二条：
1. 放开棘轮，登记 `"pci->sync" = 5`。**不选**：那条棘轮是"消环进度"的唯一守门人，
   为一个 90 行的类型破例，下一次就会为别的破例。`display` 段早就写过同样的判断
   （"挂进 pci 会让那条边多出 pci->boot，并把 pci->memory 的棘轮从 9 顶到 12"）。
2. `Once` 独立成顶层模块 `crate::once`：只依赖 `core`、不在任何环里，
   `pci -> once` 是**环外单向边**（门禁明写"环外的一条向边不套棘轮"）。

落地：
- `bus/acpi`：`static SUMMARY: Once<Summary>`（那个 `AtomicU64` 哨兵整个删掉，哨兵由
  `Once` 自己带）；`#[repr(C, align(64))] AlignedRefs(Once<[Option<TableRef>; MAX_TABLES]>)`
  ——外层包装只为保住原来的 64 字节对齐。登记表改成**整份** `init(refs)`（`refs` 是 `Copy`，
  之后遍历用副本），不再逐个下标写。
- `bus/pci`：`static TABLE: Once<(Info, [Dev; MAX_DEVICES])>`、`static ECAM: Once<MmioRegion>`。
  读侧 `TABLE.get().map(|(i, _)| *i)` 与 `ECAM.get().map(|r| r.base())`，零 unsafe。
  这里有一个必须写下来的细节：`MmioRegion` **drop 即解映射**，所以重复 `init` 时
  `Once` 归还的 `Err(r)` 会被 drop——那只解除**本次新建**的映射，旧的那份仍在，安全。
  已按此在代码里加了注释与 `log_warn`，因为下一个人很容易以为"Err 丢掉就没事"。
- 对账：`total 870 → 860`、`U4 195 → 183`、`U2 217 → 219`。
  **计数上升的 3 处是有意的**：`Once` 自身 1 处 `Sync` 断言 + 2 处 `MaybeUninit` 访问
  （census 把它们归 U2，因为形状是"从指针写/取一个已确定地址的对象"）。
  用 3 处**有单一判据**的 unsafe 换掉 13 处**每处都要人肉论证**的 unsafe，这是净收益，
  也正是 ADR-760 开头那句"目标不是数字本身，而是缩小审计范围"。

**第七片（不是迁移，是给第六片的 `Once<T>` 补并发证据）`crates/host-once`**

第六片落地时 `Once` 只有行为覆盖（`t_pci_*` / `t_acpi_*` 读的是发布后的值），
一句"内存序正确"没有任何机器证据。这一片把它搬到宿主上让 miri 跑。

- **不另写一份实现**：`crates/host-once/src/lib.rs` 用
  `#[path = "../../../kernel/src/once.rs"] pub mod once_impl;` 引**同一个源文件**。
  两份实现会漂移，这里不存在第二份。代价是这个 crate 的依赖面必须极窄——
  `once.rs` 只 `use core::…`，所以搬得动；未来若它开始引 `crate::sync`，这条搬法就断了，
  届时要么拆依赖、要么放弃宿主验证，**不能**改成"复制一份再同步"。
- 七条用例：`empty_then_init_then_get`、`second_init_returns_value_unchanged`、
  `failed_inits_leave_slot_usable`、`published_value_is_complete`（32×u64 大结构防半写）、
  `concurrent_init_has_exactly_one_winner`（16 线程 `Barrier` 同抢）、
  `concurrent_reads_all_see_published_value`、`reader_in_spin_sees_complete_value`。
- `cargo test -p host-once` 7/7；`cargo +nightly miri test -p host-once` 7/7
  （`MIRIFLAGS=-Zmiri-strict-provenance`）。

**这一片真正的收获是那条负样本，不是"miri 全绿"**。第一次把
`self.state.store(ONCE_READY, Ordering::Release)` 改成 `Relaxed`，miri **仍然 6/6 全绿**。
原因：那六条里凡是要读 `get()` 的，读者之前都 `join` 过写线程，而 `join` 本身就是一次
happens-before，会把 `v` 的写一起带过来——**用例测的是 join，不是发布序**。
补了 `reader_in_spin_sees_complete_value`（读者先 `Barrier` 汇合、然后在 `get()` 上自旋，
写者错开一点再 `init`，两边不 join 直接靠 `state` 同步）后再跑同一个 `Relaxed` 版本：

```text
error: Undefined Behavior: Data race detected between (1) retag write on thread
`reader_in_spin_sees_complete_value` and (2) retag read of type
`std::mem::MaybeUninit<u64>` on thread `unnamed-2`
```

这才是证据：发布序一旦写弱，读者会看到"就绪"而读不到值。恢复 `Release` 后 7/7 复绿。
教训写在这里，因为"miri 通过"这句话本身不值钱——**没有配套的负样本，就不知道它到底测住了什么**。

本地跑 miri 的一个坑：`cargo miri setup` 在默认缓存目录报
`concurrent sysroot build with different settings`（目录里已有一份不同 settings 的 sysroot）。
修法是显式 `MIRI_SYSROOT=H:/aurora-os/target/miri-sysroot` 先 setup 再 test，
不要删别人的全局缓存。

**第八片（不是迁移，是给"清零"装上编译器闸）四个文件加 `#![forbid(unsafe_code)]`**

`block_notify` / `vfs_ro` / `block_io` / `time/timer` 四个文件已被前几片清到 0。但"清到 0"
本身不防回涨：精确对账挡住"悄悄加"，挡不住"加了顺手在白名单补一行"。这一片把规则从文档
搬进编译器。

- 四个文件各加 `#![forbid(unsafe_code)]`。**位置有讲究**：inner attribute 必须在 `//!` 文档块
  之后、第一个 item 之前。插在文件第一行会打断文档注释，插太晚则不是 inner attribute。
- `unsafe-whitelist.toml` 新增 `[forbid] files = [...]` 清单；`check_unsafe_registry` 多核三件事：
  文件必须存在、必须含那个属性、该文件在普查里必须是 0 处（三者任一不成立就红）。
- 为什么用 `forbid` 而不是 `deny`：`forbid` **连模块内部的 `allow(unsafe_code)` 都不吃**。
  清零的文件里如果有人想局部破例，`deny` 会被 `allow` 顶掉，`forbid` 不会。
- 只登记这四个，不是全库 464 个零 unsafe 文件：清单的意义是"这里曾经有过、现在被清干净了"。
  给天生无 unsafe 的文件加属性是另一件事（覆盖面可以扩，但那时它证明的是别的命题）。

三个负样本，都实测：

1. 删掉 `timer.rs` 的 `#![forbid(unsafe_code)]`（清单不动）⇒
   `kernel/src/time/timer.rs 在 [forbid] 清单里，但文件里没有 #![forbid(unsafe_code)]`；
2. 往同一个文件（属性在）追加 `fn probe(){ let _ = unsafe { core::ptr::read(1 as *const u8) }; }`
   ⇒ `cargo check` **rc=101**，`error: usage of an `unsafe` block`。这是"编译器真的挡住"的唯一证据；
3. 四个文件加完属性后 `cargo check -p aurora-kernel --target x86_64-unknown-none` 通过
   （说明它们确实是干净的，不是靠放宽 lint 过的）。

unsafe 计数不变（860 / U4 183）：属性不改变普查口径，改的是"以后还能不能回来"。

**第九片 `network/socket` U4 3 + U2 1 → 0，整个文件进 `[forbid]`**

这是第五片留下的最后 4 处。两条路都**不是**"把 `&self` 改成 `&mut self`"——那条路要动
全部调用点，而且"表锁在保护它"这件事仍然只写在注释里。

- `SocketTcp(UnsafeCell<Option<ConnState>>)` → `SocketTcp(Cell<Option<ConnState>>)`。
  `ConnState` 是 `#[derive(Clone, Copy)]` 的纯数值，所以在**持 `TABLE` 锁**的前提下
  "读副本 → 改副本 → 写回"与"`&mut` 原地改"得到的最终状态完全相同（锁内没有第二个访问者）。
  `Cell` 是 `!Sync`，但 `SocketTable` 只被放进 `IrqSpinLock<SocketTable>`——`Sync` 由锁给，
  元素只需要 `Send`——所以 `unsafe impl Sync for SocketTcp` 直接删掉即可。
  这是本系列第一次用"不安全的东西**换一种**安全容器"而不是"把数据放进锁"。
- `MAC_OF`：原来是 `AtomicU64` 存函数指针地址、读回 `transmute` 成 `fn`。换成
  `Once<fn([u8; 4]) -> Option<[u8; 6]>>`，`fn` 指针本身就是 `Copy` 值，没有整数中转。
  `install_mac_of` 回 `bool`（重复安装回 `false`，与 `driver::register` 同律）。
- 顺带修一个静默死代码：`once::reset_for_test` 的 cfg 写的是 `feature = "ktests"`，
  而 kernel 的 features 里**从来没有** `ktests`（判据档叫 `handles`）——那个函数一次都没被
  编译过。改成 `feature = "handles"` 后，判据才真能造出"未装"状态。

**这一片踩到了一个第八片漏掉的坑，必须记下来**：给 `block_io.rs` 加的
`#![forbid(unsafe_code)]` 在 `--features handles` 下**编译失败**——

```text
error: usage of the unsafe `link_section` attribute
   --> kernel\src\testing\ktest.rs:22:11
    ::: kernel\src\filesystem\block_io.rs:604:1
604 | crate::ktest!(KT_BLOCK_MERGE_OVERFLOW, t_block_merge_overflow);
```

原因：`crate::ktest!` 展开出 `#[link_section = ".ktests"]`，而 `link_section` 是 unsafe
attribute，`forbid(unsafe_code)` **连宏内部的 `allow` 都不吃**——于是"注册一条用例"被算成
"这个文件用了 unsafe"。默认档看不出来，因为默认档不展开 ktest 表。

修法不是撤掉属性，而是分成两档：

- `ktest!` / `ktest_late!` 的 static 上各加一行 `#[allow(unsafe_code)]`，
  把"注册"与"使用 unsafe"分开（注释写在宏里，下一个人改宏时会看到）；
- `block_io.rs` 退一档用 `#![deny(unsafe_code)]`——`deny` 能被上面那行 `allow` 覆盖；
- 白名单拆成 `[forbid]` 与 `[deny]` 两段，`check_unsafe_registry` 两段都校验
  （文件存在、属性在位、普查为 0）；
- 强度差别只有一句：`forbid` 不能被 `allow` 覆盖，`deny` 能。对"挡住新增真实 unsafe"，
  两者一样——绕 `deny` 必须显式写 `#[allow(unsafe_code)]`，那是个能被 grep 到的动作。

**第八片当时只跑了默认档的 `cargo check` 与 `check` 56/56，没跑 handles 档**，所以
"四个文件都能 forbid"这个结论在判据档是不成立的。这是"只验一条路径"的典型代价，
补跑后修正，并把他写成下面的规则：**任何加文件级 lint 属性的切片，必须同时跑默认档与
至少一个 ktest 档的编译**（`--features handles` 是最小的那个）。

**第十片 `display/frame` U2 15 → 7：这一片不是"把数据放进锁里"，是"不用锁"**

`frame` 里有四个 `static mut`：`BACK`（双缓冲整屏像素，`[u32; BACK_MAX]`）、
`ROW_DIRTY`（逐行脏位）、`DIRTY_LO` / `DIRTY_HI`（脏行区间）。它们**不能**进 `IrqSpinLock`：

- 写入是**逐像素**的。滚动一屏是百万次 `put`，每次 `cli` + CAS + `sti` 会把 ADR-525 标的
  0.285 ms/帧直接毁掉；
- 它们也不需要锁——每像素只被一个核写，读的一方（`present`）读的是上一帧，
  语义允许撕裂一帧，**不允许的是数据竞争**（那是 UB，与"画面撕了"不是一回事）。

所以改成原子类型，一律 `Relaxed`：x86 上 `Relaxed` load/store 就是普通 `mov`，
无栅栏、无 `lock` 前缀，编译器既不合并也不重排它。`BACK: [AtomicU32; BACK_MAX]`
用 `[const { AtomicU32::new(0) }; BACK_MAX]` 初始化——`AtomicU32` 不是 `Copy`，
常量重复初始化是 `static` 里造这种数组的唯一写法。

`present` 的 32bpp 快路径原本 `copy_nonoverlapping` 一次搬一行，原子类型不能这么搬，
改成 `write_row` 里逐像素 `write_volatile`。这一处**是变慢了**（每像素一次调用 vs 一次 memcpy），
但目标本来就是 MMIO 显存写，`volatile` 分散写与 memcpy 的差距有限；`t_fb_pattern`
（采样 4 处全对、离屏标志真）与 `t_fbcon_clear_covers_screen` 都过。

**顺手修了一个真 bug**：`mark_row` 自 ADR-525（commit `23715f3`）起，函数体第一行是
`Self::mark_row(y)`——调用自己，而不是 `ROW_DIRTY[y] = true`。只要 `db == true`
（开双缓冲）画下第一个像素就无限递归爆栈。启动图案与像素对账用例都不开双缓冲，
所以这个判据一直没碰到它；活终端一开双缓冲就炸。现在改成
`ROW_DIRTY[y].store(true, Relaxed)`，脏行区间用 `fetch_min` / `fetch_max` 无锁更新。

读数：`display/frame` **15 → 7**（剩 7 处全是 MMIO `volatile`），全 workspace
**856 → 848**、U2 **218 → 210**、内核 src 口径 **591 → 583**。

**第十一片 `bus/hw` 拆出 `MmioWindow`，`display/frame` 7 → 0 并进 `[forbid]`**

第十片收掉 frame 的 8 处 `static mut` 之后，剩 7 处全是 MMIO `volatile`，看上去"只能等
方案 2 的 `Mmio<T>`"。但真正的问题不是"MMIO 没有安全抽象"——`bus/hw.rs` 里的
`MmioRegion` 早就有（`read8/16/32` 判对齐与区间，`write_slice` 判长度）。问题是 frame
**拿不到它**：

- `MmioRegion` 内含 `mm::MmioMapping`，有 `impl Drop`（drop 即解映射）；
- `Frame::init` 被调 8 处，而 `MmioRegion::map` 每次要建约 1000 个页表项（18 ms），
  所以窗口必须缓存（ADR-526）；
- 缓存一个 `MmioRegion` 就得让它"drop 时不真的 drop"，ADR-526 的做法是
  `mem::forget(region)` 然后**只缓存 base/len 两个 `u64`**——安全抽象正是在这一步丢的：
  剩下的代码只能自己算地址、自己写 `unsafe`。

第十一片把"检查 + volatile"从 `MmioRegion` 里提出一层：

```rust
pub struct MmioWindow { base: u64, len: usize }   // Copy，无 Drop
impl MmioRegion { pub fn view(&self) -> MmioWindow }
```

`MmioWindow` 是"只有基址与长度的视图"，访问器全在它身上；存活契约写在类型文档里
（"`base..base+len` 必须在整个存活期保持映射"），**唯一的安全构造路径是
`MmioRegion::view()`**。

"只映射一次"这件事落成了 `hw::framebuffer_window(pa, len)`：`static FRAMEBUFFER: Once<MmioWindow>`
+ `mem::forget(region)`。**这一句的位置是两次踩坑换来的**：

1. 第一版把缓存写成 `static MAPPED: IrqSpinLock<Option<MmioWindow>>`（rank `RANK_VMM`），
   放在 frame 里。`fbcon-live` 档当场红：
   `L4 sync: 锁序违规，外层 rank=20(VMM) 本次 rank=20(VMM)`。
   `Frame::init` 会在已持有同 rank 锁的上下文里被调——**"加锁"这件事本身就有 rank 代价**，
   而这份缓存本来就不需要锁（启动期写一次、之后只读）。
2. 第二版改成 `static MAPPED: Once<MmioWindow>`，`check-module-interfaces` 立刻红：
   `display.dependencies 不符：源码多 ['once']`，且 `once.forbidden_dependencies`
   里明写着 `display`——**display 不许依赖 once**。所以缓存的**位置**搬到了
   `bus/hw.rs`（`pci` 本来就依赖 `once`），frame 只调 `hw::framebuffer_window()`。

两次都不是代码写错，是**层间约束**在起作用：一次是锁序，一次是模块边。它们比"编译通过"
更值钱——如果没有这两道闸，`fbcon-live` 会在真机上以"莫名重启"的形式暴露第 1 条。

六个标量方法（`read8/16/32`、`write8/16/32`）由 `mmio_scalar!` 一个宏展开：
**宏体就是这六个方法唯一的 unsafe 来源**，展开多少次都只有那两行要审。为什么不写泛型：
`read_volatile` / `write_volatile` 没有泛型版本，用 trait 分派得写六个 `unsafe fn`，
审计面从 2 处变 6 处——这一片的目标是缩小审计面，不是缩小行数。

新增 `write_each(off, n, f)`：源是 `AtomicU32` 数组（第十片的 `BACK`），原子类型不能当
普通内存块 `copy_nonoverlapping`，只能逐字 `f(i)` 取出来写。与 `write_slice` 同口径：
**要么整段写，要么一个都不写**。

读数：`bus/hw` U2 **7 → 4**、`display/frame` **7 → 0**（整个文件进 `[forbid]`），
全 workspace **848 → 838**、U2 **210 → 200**、内核 src 口径 **583 → 573**。

**这一片暴露一个门禁缺口（记下来，没修）**：`display` 段的 `unsafe_scope` 是 `[]`，
但 `display/ramfb`（U2 1）与 `display/submit`（U2 2）确实还有 3 处——门禁只抓
"登记了但源码没有"（虚报），不抓"源码有但没登记"（漏报）。今天它不影响任何判据
（`check-unsafe` 的全量对账是双向的），但 `module-interfaces.toml` 的 `unsafe_scope`
目前是**单向**的：不能当"这个模块还剩几处"来读。

**第十二片 `unsafe_scope` 从单向改成双向（工具片，不动内核）**

第十一片末尾发现一个缺口：`display.unsafe_scope` 是 `[]`，而 `display/ramfb` 与
`display/submit` 各有 U2。门禁只查"登记了但源码没有"（虚报），**不查反方向**。
把整张表按双向口径重算，20 个逻辑模块里 **10 条漏登记**：

| 模块 | 路径 | 漏的类别 |
|---|---|---|
| arch | arch/x86_64/fpu | U1, U2 |
| display | display/ramfb | U2 |
| display | display/submit | U2 |
| driver | driver/nvme | U2（U4 已登记） |
| driver | driver/xhci | U4 |
| storage | filesystem/aurorafs | U2 |
| storage | filesystem/fs_open | U2 |
| storage | filesystem/initramfs | U2 |
| security | security/cred | U4 |
| integration | update_gate | U4 |

**没有一条是"多登记"**——这张表整体是**低估**的，不是高估。这和综述里那些
"某模块零 unsafe"的说法对得上：它们就是按这张表读出来的。

**这类门禁形状本身值得记**：单向对账（"登记的必须存在"）看起来在防虚报，实际上等于
允许无限漏报；而漏报的表现不是红，是**数字变小**——一个只朝"好看"方向出错的度量。
第十一片之前没人发现，正是因为少报不会让任何判据失败。

口径：对本逻辑模块的每个 `source_module`，重算出的 `(路径, 类别)` 集合必须与
`unsafe_scope` 里该路径的类别集合**精确相等**。`source_modules` 的 `x` 按 `x` 或
`x/mod` 解析（与 `resolve()` 同一口径）。

两条负样本（实测）：
- 删掉 `display/ramfb:U2` ⇒ `display.unsafe_scope: display/ramfb 与重算不符（漏登记 U2）`；
- 给 `bus/hw` 塞一个不存在的 `U6` ⇒ `pci.unsafe_scope: bus/hw 的重算里没有 U6（登记虚报）`
  与 `pci.unsafe_scope: bus/hw 与重算不符（多登记 U6）`——旧的单向校验与新的双向校验
  各报一条，说明前者没有被后者取代。

这一片没有改任何内核源码，unsafe 计数不变（**838**）。

**第十三片 DMA 的 volatile 访问改走 `MmioWindow`，`ahci::RING` 进 `Once`**

`driver/mod` 的 26 处里，9 处是 U3：`dma_read8/16/32`、`dma_write8/16/32`、`dma_copy_in`、
`dma_fill`、`dma_copy_out`。它们的形状和 `bus/hw` 第十一片刚收好的 `MmioWindow` **完全同构**
——「偏移检查 → 裸地址 → `read_volatile`/`write_volatile`」，连对齐规则都一样（u16 要 2、
u32 要 4）。区别只是这段内存来自 `dma_alloc` 而不是 `mmio_map`。

所以不是"再造一个抽象"，是**把已有的那个接上去**：

- `bus/hw` 加 `pub(crate) fn MmioWindow::of_mapped(base, len)`，`MmioRegion::view()` 改成调它
  ——一个构造点，两条来源（MMIO 映射 / DMA 映射）共用同一份实现；
- `DmaEntry` 加一个 `win: MmioWindow` 字段，`map` 退成纯"存活"角色（drop 解映射、还页框）；
- 9 个访问器各自那 3 到 6 行（算地址、查对齐、`unsafe {}`）全部换成一行 `e.win.*(off)`。
  `at()` 留成薄壳：它还在做"整段窗口检查"，只是不再返回裸地址。

**差点漏掉的语义退化（本片唯一的坑）**：`dma_copy_in` / `dma_fill` / `dma_copy_out` 原来是
**循环外**调一次 `at(e, off, len)`——越界时一个字节都不写、`out` 保持原样。第一版改写把
`at()` 删了、逐字节调 `write8`（`write8` 自己会查），于是"要么整段、要么不写"退化成
"写到越界处为止"：一次半张图、一次半个描述符环。函数签名没变、返回的 `Err` 也没变，
**没有任何测试会红**。修法是把 `at()` 调用加回循环前面——检查变成两次（一次整段、一次
逐字节），但只有这样才能保住原来那条原子性。

**第二个坑是测试抓到的，不是我想到的**：第一版把 `at()` 从 6 个标量访问器里也删了，
越界于是报 `DriverError::Access(HwError::OutOfRange)` 而不是原来的
`DriverError::Denied("偏移落在缓冲区外")`。函数签名没变、返回值都是 `Err`，
连"拒绝"这件事本身也还在——**但错误变体是契约**：`t_driver_ctx` 的
`dma_oob = matches!(ctx.dma_read8(d, dma_len), Err(DriverError::Denied(_)))`
当场红了一条（`run-26288.log`，107/108）。修法同前：`at()` 留在每个访问器最前面，
窗口只负责 volatile 那一下。

这两处合起来说明一件事：**"换个抽象、行为不变"里的"行为"包含错误变体与失败时的
副作用范围，而这两样都不写在签名里**。`t_driver_ctx` 的两条断言（越界是 `Denied`、
`dma_fill` 越界一个字节都不写）恰好各守一头。

`driver/ahci` 的 9 处里 5 处是 `RING: UnsafeCell<Option<Ring>>` + `unsafe impl Sync` +
三个 `(*RING.0.get()).as_ref()` + 一处赋值。注释写的是"只有 BSP 在 ktest 序列里写一次，
之后并发只读"——**这正是 `Once<T>` 的契约**，只是第六片之前没有这个原语。`Ring` 的四个
字段（`DriverCtx`/`MmioHandle`/`DmaHandle`/`Info`）全是 Copy 值，`Once<Ring>: Sync` 自动成立。

剩下 4 处是 `ARM: UnsafeCell<Option<IrqHandle>>`，**没动**：`disarm` 要把值置回 `None`、
`irq_handle()` 在 ISR 里读，`Once` 的"写一次、之后只读"装不下"会清空"的槽。要收它得先有
`OnceLock` 那类带 `take` 的类型（未决 §7 第 2 条）。

层间约束这一片只碰了一次：`driver -> once` 是**新边**（`once.allowed_callers` 补 `driver`、
`driver.dependencies` 补 `once`）。`once.dependencies` 是空的，所以不进 SCC、不触发环内棘轮
——和第十一片 `display` 那次不同（那次 `once.forbidden_dependencies` 明写 `display`，
只能把缓存搬到 `bus/hw`）。

读数：**838 → 824**（−9 U3、−5 U4）、U3 13 → 4、U4 180 → 175、内核 src 口径 573 → 559。
`driver/mod` 的 17 处全是 `TABLE`/`REGISTRY` 两座无锁 `UnsafeCell`（属决策，见 §7 第 1 条）。

**第十四片 `driver/virtio` 清零（8 → 0），`driver` 下第一个进 `[forbid]` 的文件**

第十三片收完 DMA 之后，`driver` 里下一个形状最熟的是 virtio：`DEVS: [DevCell; 4]` 与
`NET_DEV: NetCell`，都是 `UnsafeCell<Option<T>>` + `unsafe impl Sync` + 一处读一处写。
和 `ahci::RING`（第十三片）是同一族，连注释都是一个模子：**"槽在 bind 后不再换 `Bound`"**、
**"只有 BSP 在驱动路径上取用"**——两句都不是在描述"怎么让它安全"，而是在描述 `Once` 的契约。

写成 `Once` 之后，两个文件里最省事的一点是数组也能直接 const 初始化：
`static DEVS: [Once<Bound>; 4] = [const { Once::new() }; 4];`（`Once::new()` 是 `const fn`）。
不用为"静态数组里放 `Once`"再写一个 `Lazy` 包装。

**一处只能标"推断"的行为差别**：原来的 `*DEVS[slot].0.get() = Some(bound)` 在槽已占时
会**覆盖**旧值（drop 旧的 `Bound`）；`Once::init` 在槽已占时把新的还回来、我们 drop 新的
（旧的留着）。表里始终只有一份，但"留哪一份"反了。这条差别不可观测的前提是
`bind()` 不会被对同一槽调两次——`bind_all()` 从 `dev_count()` 之后开始编号，且
`bind_net()` 开头有 `NET_DEV.get().is_some()` 的幂等检查。也就是说这个前提**成立但靠的是
调用方的自律，不是类型**。要把它变成硬的，`StrictOnce` 更合适；这里先记账。

文件本身在清零后加了 `#![forbid(unsafe_code)]`（`driver` 下第一个），两条负样本实测：
- 删掉属性但留在 `[forbid]` 清单里 ⇒ `check-unsafe` 报
  "在 `[forbid]` 清单里，但文件里没有 `#![forbid(unsafe_code)]`"；
- 塞一行 `const _NEG: usize = unsafe { 1 };` ⇒ `cargo check` 报
  `error: usage of an unsafe block`、rc=101。

**这一片暴露了验证方法本身的一个盲区，比代码改动更重要**：我先按惯例跑了
默认 / `handles` / `fbcon-live` 三档，全绿；但默认档的日志里**一个 virtio 字样都没有**
——`t_virtio_*` 是在 `--features virtio-blk` 下才注册的，`bind_net()` 也只在
`--features virtio-net` 下被调。也就是说：**三档默认组合对 virtio 是瞎的，改了等于没验**。
补跑 `virtio-blk`（115/115，`t_virtio_io`/`t_virtio_async`/`t_virtio_block`/`t_virtio_probe`
四条都真跑到了，`vblk: 判据 多扇区读=true 写读回=true`）与 `virtio-net`
（114/114，`net: 判据 enable读回=1 队列深=256 …` 两帧哈希不同）之后才算验过。

规矩就此定下（写进本 ADR，后续切片照办）：**改哪个模块，就跑那个模块的 feature 档**，
默认三档只证明"没把别处弄坏"。这条对 `driver/*` 尤其要紧——`ahci`/`nvme`/`xhci`/`virtio`
各有自己的门，默认档里它们全是"没设备、早退"。

读数：**824 → 816**（U4 175 → 167）、内核 src 口径 559 → 551。
`driver` 现在剩 29 处（`/mod` 17、`ahci` 4、`nvme` 5 = U4 4 + U2 1、`xhci` 3、`virtio` 0）。

**第十五片 `driver/nvme` 清零（5 → 0）：锁与它保护的数据分家，把数据搬进去**

前面几片收的都是"整块 `Option<T>` 读一次"，`Once` 就够了。nvme 不是：它的形状是
**锁在旁边守着**——

```rust
struct State { io_lock: OpenSpinLock<AsyncIoState>, inner: InnerState }   // inner 在锁外
fn with_io(..) {
    let st = ...&State...;                        // 共享引用
    let p = &raw const st.inner as *mut InnerState;   // 绕开借用检查
    let mut io = st.io_lock.lock_checked()?;      // 拿锁
    let inner = unsafe { &mut *p };               // 注释:"此刻持有 io_lock"
    body(inner, io.get())
}
```

这段的形状说明了一件 Rust 层面的事：**从 `&State` 拿不到 `&mut st.inner`**（`State` 没有
内部可变性），所以只能先取裸地址、再靠"我已经持锁了"这句注释把它转回引用。锁把 `inner`
保护得很好，但**这件事编译器不知道**——它只知道有人在做裸指针解引用。

修法不是加新原语，是**把 `inner` 搬进锁里**：

```rust
struct IoPair { inner: InnerState, io: AsyncIoState }
static STATE: Once<OpenSpinLock<IoPair>> = Once::new();
// with_io:
let lock = STATE.get().ok_or(NvmeError::NoDevice)?;
let mut g = lock.lock_checked().ok_or(NvmeError::AsyncBusy)?;
let IoPair { inner, io } = g.get();     // 两个 &mut 从同一个 guard 里拆出来，借用检查器认
Ok(body(inner, io))
```

`Api` 一点没变：闭包仍是 `FnOnce(&mut InnerState, &mut AsyncIoState) -> R`，所有调用点不动。
锁等级仍是 `RANK_GROW`，`lock_checked()` 的 rank 前置检查照旧（`DriverCtx::in_isr()` 那段
也留着）。变的是"谁拥有数据"：现在 `inner` 只能从 guard 里出来，**不拿锁就拿不到**。

`init()` 里那一段反而更简单了：`device` 是局部变量，`let mut st = &mut device.inner;`
仍然直接可用（还没进 `Once`），最后一次 `STATE.init(OpenSpinLock::new(RANK_GROW, device))`
发布。`State` 这个结构体就只剩一个字段，直接删掉。

5 处一次清完（4 处 U4 + 1 处 U2——那处 U2 就是 `&mut *inner_ptr`，裸指针解引用）。
文件加 `#![forbid(unsafe_code)]`（`driver` 下第二个）。负样本：塞一行
`const _NEG: usize = unsafe { 1 };` ⇒ `cargo check` 报 `error: usage of an unsafe block`。

**这一片值得单独记的原因**：它是 ADR-760 里第一个"不是把 `UnsafeCell` 换成锁，而是把
**散在锁旁边的数据**收进锁"的切片。§1 里说的 37 个静态量里，有一部分就是这种形状
（`VMM_LOCK`、`PMM_LOCK` 那类 `IrqSpinLock<()>` 也在内），这一片给了可复制的改法。

读数：**816 → 811**（U2 200 → 199、U4 167 → 163）、内核 src 口径 551 → 546。

**第十六片 `driver/xhci` 清零（3 → 0）：§1 里那 37 个的标准形状，一次最干净的合体**

这一处是 §1 统计里「`UnsafeCell` 包装 + 另一把锁」的教科书样本：

```rust
struct StateCell(UnsafeCell<Option<State>>);
unsafe impl Sync for StateCell {}
static STATE: StateCell = StateCell(UnsafeCell::new(None));
static STATE_LOCK: IrqSpinLock<()> = IrqSpinLock::new_isr_taken(RANK_GROW, ());
// 两处访问，各写一遍：
let _g = STATE_LOCK.lock();
let slot = unsafe { &mut *STATE.0.get() };
```

改完只有两行：

```rust
static STATE: IrqSpinLock<Option<State>> = IrqSpinLock::new_isr_taken(RANK_GROW, None);
let mut g = STATE.lock();
let slot = g.get();
```

`IrqSpinLock<T>` 的 `new_isr_taken` 本来就是 `const fn`，所以「数据进锁」这一步在
`static` 上不需要任何额外机制——这是它能一片收完的原因。整片 diff 13 行。

**锁序那两条注释一个字没动**，因为它们记的是实测事故：第一版用 `RANK_BLOCK(37)`，
而 `bring_up` 在持锁时调 `alloc_dma`（取 `RANK_VMM(20)`）⇒
`L4 sync: 锁序违规，外层 rank=37 本次 rank=20` ⇒ 整机 39。这一片只改「谁拥有数据」，
不改 rank、不改 `new_isr_taken`。

顺带一个操作细节：`xhci.rs` 的行尾是**混合的**（198 行 CRLF、其余 LF，历史编辑留下的）。
直接整体读写会翻动 1300 行。这一片用了一个自适应替换：先按 LF 匹配，不中再按 CRLF 匹配，
各自按原样写回——最终 diff 是 9 加 13 减，没有行尾噪声。以后在这个仓库里改文件，
**先探行尾再落笔**是必须的（第十四片在 `virtio.rs` 上就是因为没做这步白跑了一遍五档）。

3 处清完（1 处 `unsafe impl Sync` + 2 处 `&mut *STATE.0.get()`）。文件加
`#![forbid(unsafe_code)]`（`driver` 下第三个）。

读数：**811 → 808**（U4 163 → 160）、内核 src 口径 546 → 543。
`driver` 现在只剩 `driver/mod` 的 17 处——两座无锁 `TABLE`/`REGISTRY`，属决策（§7 第 1 条）。

**第十七片 `irq/mod` 清零（9 → 0）：第一张"ISR 里也要读"的表，锁第一次伸进中断上下文**

前十六片收的全是**任务上下文**的静态量。这一张不一样：`dispatch` 跑在中断上下文，
它必须能在"任何持锁任务被打断"的情况下拿到表。所以 `driver.rs::TABLE` 那句理由
（"写表只在 BSP 初始化，中断上下文在门口被 `WrongContext` 挡住"）在这里**不成立**——
挡住的是 `request`/`release`，挡不住 `dispatch` 的读。

原形状与第十六片同源：

```rust
struct TableCell(UnsafeCell<Table>);
unsafe impl Sync for TableCell {}
static TABLE: TableCell = TableCell(UnsafeCell::new(Table::empty()));
// 8 处访问，每处一个 unsafe
let t = unsafe { &mut *TABLE.0.get() };
```

改成 `static TABLE: IrqSpinLock<Table> = IrqSpinLock::new_isr_taken(RANK_IRQ, Table::empty());`
之后 9 处（1 处 `unsafe impl Sync` + 8 处引用）一次清零。但"换个类型"不够，三处要多想一步：

**① 新等级 `RANK_IRQ = 70`，必须比所有锁都大。** 判据是 `rank <= 外层 ⇒ 违规`。
ISR 可以打断持任何锁的任务，所以"ISR 里能取的锁"必须比**所有**可能在开中断状态下被持有的锁更大——
包括 `RANK_TEST(60)`。写 60 或 50 都会在"ktest 持 TEST 锁时来一发中断"这条路上报违规。
反过来，本锁临界区只有"读/写一格表"，不调用任何会取别的锁的函数，所以放最深处不产生
"持 70 去取别人"的路径。这条新等级同时改了 `docs/architecture/lock-order.md` 与
`sync::lock_name` 的诊断名表。

**② `dispatch` 的锁只包住"复制一个函数指针"。** `fn() -> bool` 是 `Copy`，所以可以
`let handler = { let mut g = TABLE.lock(); g.get().slots[i].as_ref().map(|e| e.handler) };`
——guard 在这一行的分号处就 drop 了，handler 在锁外调用。
这不是优化，是**正确性**：`IrqSpinLock` 不可重入，处理函数里若调 `request`/`release`
（撤销自己、或补一发），持锁调用就是自死锁，而且当场升 L4——不是"阻塞一下"。

**③ 计数从 `Entry` 搬进 `CALLS`/`HITS` 两个平行原子数组。** 这是 ② 的直接后果：
计数若还在 `Entry` 里，`dispatch` 就必须在调用 handler 期间一直持锁（`Entry` 的引用借用自
`Table`，锁一放引用就没了）。搬出来之后 `dispatch` 的临界区是"复制一个指针"，
handler 与两次 `fetch_add` 全在锁外。

代价是一条新的不变式：**"格子"和"计数"不再原子地一起消失**。所以 `release` 与 `request`
都必须把这两格清零，否则下一个主人会从上一个主人的计数往上加。
这条不变式今天只写在注释里（`CALLS` 的 doc），没有类型保证——如果以后要变硬，
形状是 `struct Slot { entry: Option<Entry>, calls: AtomicUsize, hits: AtomicUsize }`
（计数进锁、但 `dispatch` 仍需在锁外调 handler，所以计数得先取出来，又回到 ③）。

读数：**808 → 799**（U4 160 → 151）。文件加 `#![forbid(unsafe_code)]`（`[forbid]` 第 9 个）。

> 口径订正：这一片同时发现 `unsafe-census.md` 里"内核 src 543（产品 480 + ktests 63）"
> 的分项与包级读数对不上——799 − 321（user）− 63（ktests）= 415，不是 480。
> 差 56 是历史中间态留下的。按"能对上包级读数"的方式重算：内核 src 478（415 + 63）。
> 这就是第十二片"双向对账"想防的那类偏差：**分项加起来不等于总数时，通常两个都不可信**。

**第十八片 `driver/mod` 清零（17 → 0）：两座"没有锁但声明了 Sync"的表**

`TABLE`（MMIO/DMA 句柄表）与 `REGISTRY`（驱动注册表）是 §1 里最典型的两座：

```rust
struct TableCell(UnsafeCell<Table>);
// SAFETY: 只在 BSP 的驱动初始化与 ktest 序列里写；中断上下文在建表/撤表门口被 WrongContext 挡住
unsafe impl Sync for TableCell {}
```

**那句 SAFETY 只挡写，不挡读。** `dma_read8`/`dma_read32` 这些访问器会被驱动自己的
ISR 调用，那时 BSP 完全可能在任务上下文里跑 `alloc_dma`。所以这张表要的不是
"没有并发写者"，是"读侧也要排他"——原来那句话混了两件事。

但直接换类型不够，三处结构要动：

**① `mmio_of` 不能返回 `&MmioEntry`。** 它的签名是 `fn mmio_of<'a>(...) -> Result<&'a MmioEntry>`
—— 生命周期抹平到 `'a`，锁一加引用就出不来。而 `MmioRegion` 里有一个 `Mapping`（有 `Drop`），
所以它不能 `Copy`。改成闭包：

```rust
fn mmio_do<R>(h: MmioHandle, owner: ModuleId, f: impl FnOnce(&MmioEntry) -> R) -> Result<R, DriverError>
// 调用侧
Self::mmio_do(h, self.owner, |e| e.region.read32(off).map_err(DriverError::Access))?
```

临界区里只有一次 volatile 读写，没有等待链。

**② DMA 侧反过来不需要闭包。** `DmaEntry` 里真正要用的只有 `win`（`MmioWindow`，`Copy`）
与 `len`；那个 `Mapping` 只负责 drop 时解映射，从不参与访问。所以 `dma_win` 把这两个字段
复制出来就放锁，之后的 `dma_copy_in` 填 512 字节全在锁外——批量写不该占着表锁。

**③ `probe_device` 必须先快照再出锁。** 它在锁内调 `(e.probe)(dev)`，而 probe 会调
`alloc_mmio` → 取 `TABLE`。两张表**同 rank(45)**，同 rank 嵌套当场就是锁序违规。
`DriverEntry` 是 `Copy`，8 个槽整个复制进栈只是一个 memcpy：

```rust
let mut buf: [Option<DriverEntry>; MAX_DRIVERS] = [None; MAX_DRIVERS];
let n = { let mut g = REGISTRY.lock(); let r = g.get(); buf = r.entries; r.n };
for e in buf[..n].iter().flatten() { ... (e.probe)(dev) ... }
```

`RANK_DRIVER_TABLE = 45` 的取值：它要能被已经持着 `BLOCK(37)`/`DENTRY(38)`/`NOTIFY(39)`
的路径调用（`ahci::transfer` 持 `RANK_BLOCK` 时调 `dma_write*` 是真实路径）。放在 37 以下
就会在那条路上报违规。

**这一片没能加 `#![forbid(unsafe_code)]`，原因值得单独记。** `driver/mod.rs` 是模块根，
它顶部的 inner attribute 作用于**整个 `driver` 模块树**——加上之后 `ahci.rs` 剩下的 4 处
`ARM` 一起被判死（实测 4 条 `usage of an unsafe block` + 2 条 `implementation of an unsafe trait`）。
前十七片的 forbid 全加在叶子文件上，从没暴露过这条规则。属性要等 ahci 清零。

读数：**799 → 782**（U4 151 → 134）。`driver` 只剩 `ahci` 的 4 处 `ARM`
（`UnsafeCell<Option<IrqHandle>>`，要 `disarm` 置回 `None`，`Once` 装不下）。

**第十九片 `driver/ahci` 清零（4 → 0）：一个整数句柄，`AtomicU64` 就够了**

```rust
struct ArmCell(UnsafeCell<Option<IrqHandle>>);
// SAFETY: 只有 BSP 在 ktest 序列里写（arm_irq），读方是任务上下文与顶半——
// 顶半只读句柄里的向量号，而写发生在没有中断可来之前（enable 位还没置上）
unsafe impl Sync for ArmCell {}
static ARM: ArmCell = ArmCell(UnsafeCell::new(None));
```

这个形状 `Once` 装不下：`disarm_irq_for_test` 要把值**抹掉**，而 `Once` 的契约是"写一次、
之后只读"。按 §2.2 的分流表它该归哪一类？哪一类都不归——它不需要锁，也不需要 `Once`。

`IrqHandle` 只有三个整数（`slot: u16`、`gen: u32`、`vector: u8`），所以整件事可以退化成
**一个 `AtomicU64` 的打包/解包**：

```
[63:32] gen | [31:8] slot | [7:0] vector
```

`0` 作 `None` 的哨兵，依据是 `irq::Table::fresh_gen` 从 1 起、永不为 0
（`if g + 1 == 0 { 1 }`）——这条前提原本只是那张表的一个实现细节，现在被这里依赖了，
所以两处注释互相指了一下。写用 `Release`、读用 `Acquire`：顶半读到的必须是一整份句柄，
不能是"新 slot 配旧 gen"那种半新半旧。

**这一片真正解掉的是第十八片那个死结。** `driver/mod.rs` 的 `#![forbid(unsafe_code)]`
管整棵模块树，第十八片时加不上就是因为这 4 处。现在加上了：

```rust
// 第十九片：这条属性管的是整个 driver 模块树，不是这一个文件。
// 第十八片时它加不上——ahci.rs 还有 4 处 ARM。
#![forbid(unsafe_code)]
```

`mod/ahci/virtio/nvme/xhci` 五个文件一起被这条属性守着。这是 ADR-760 里
**第一个"整棵子树"级的 forbid**，前十八片全是单文件——这条属性放在 `mod.rs` 上
比放在五个叶子文件上多一层保证：**新增一个 `driver/xxx.rs` 子模块，它自动被管住**。

读数：**782 → 778**（U4 134 → 130）。`driver` 整棵树 0 处。

**第二十片 `PerCpu<T, N>` 落地，`arch/x86_64/smp` 17 → 11**

§2.2 的表格里"每 CPU 一份"一直写着"还没写"。这一片补上，并且是先写类型、再改一个真实调用点。

`PerCpu<T, N>` 的形状很窄：一个 `[Slot<T>; N]`，`Slot` 是 `#[repr(C, align(64))]` 的
`UnsafeCell<MaybeUninit<T>>`，对外只有 `get(cpu)`、`try_get(cpu)`、`set(cpu, v)`、
`slot_ptr(cpu)`、`cpus()` 五个方法。它**不是同步原语**：不给内存序、不做排他，
跨 CPU 的可见性仍由交接协议自己那一次 release/acquire 负责（`AP_ARGS` 是
`limine::release_mp_cpu` 的 release 语义）。

为什么不用 `[UnsafeCell<T>; N]`：`UnsafeCell` 不是 `Copy`（标准库故意），
`const fn` 里的数组重复表达式需要元素可复制。所以里面装 `MaybeUninit<T>`，
`new` 先用 `[const { ..uninit.. }; N]` 搭骨架、再用 const 循环逐槽写 `init`——
`get` 里的一次 `assume_init_ref` 由"唯一构造路径是 `new`"兜住。

宿主可验的那一半写进了 `crates/host-percpu`（`#[path]` 引内核那一份，9 条用例），
miri 干净。**验不了的那一半也写清楚了**：`get(cpu)` 里的 `cpu` 是不是"当前 CPU"——
内核里没有 per-CPU 段，"当前 CPU"是 arch 概念，宿主没有对应物。这条只能靠调用点自律。
把它写明，比让它继续藏在注释里强。

`AP_ARGS` 是这一片的目标：

```rust
// 之前
struct ApBootCell(UnsafeCell<ApBoot>);
unsafe impl Sync for ApBootCell {}
static AP_ARGS: [ApBootCell; MAX_CPUS] = [const { ApBootCell(UnsafeCell::new(..)) }; MAX_CPUS];
// 之后
static AP_ARGS: PerCpu<ApBoot, { cpu::MAX_CPUS }> = PerCpu::new(ApBoot { .. });
```

同一个文件里还有 `AP_ROLE`，它不是每 CPU 一份，但形状相同（`UnsafeCell` + `unsafe impl Sync`
+ 注释论证不重叠）。它是"可重写的单槽句柄"，`Once` 装不下（要能抹掉）、也不该配锁
（AP 在热路径里读）。它只有一个函数指针那么大，于是照第十九片 `ARM` 的招式：
一个 `AtomicUsize`，`0` 作 `None`，写 `Release` / 读 `Acquire`。

读数：**778 → 775**（U2 199 → 203、U4 130 → 123），`arch/x86_64/smp` 17 → 11。
净减只有 3——因为抽象自身占了 3 处（`Sync` impl、`try_get`、`set`）。

**第二十一片 指令包成安全函数，`apic` 9 → 2、`smp` 11 → 7**

方案 3 的第一条在这里落地：新建 `arch/x86_64/instructions.rs`，四件事——

```rust
pub fn cli()     { unsafe { asm!("cli",  options(nomem, nostack)) } }
pub fn sti()     { unsafe { asm!("sti",  options(nomem, nostack)) } }
pub fn hlt()     { unsafe { asm!("hlt",  options(nomem, nostack)) } }
pub fn cli_hlt() { unsafe { asm!("cli", "hlt", options(nomem, nostack)) } }
```

**为什么不写成 `unsafe fn`**，这是这一片唯一值得争的决定。直觉是"特权指令当然 unsafe"，
但 `unsafe fn` 的含义是"调用方必须满足本函数写在 `# Safety` 里的前提"。
这三条指令的前提是什么？不读不写调用方内存、不动栈、不碰任何指针——它们没有任何
**内存安全**前提。真正危险的是"在错误的地方 `cli`"（例如持锁期间把中断打开，
或者关中断的时间超出预算），那是**时序契约**，不是内存契约；`unsafe fn` 一点也
防不住它，只会让 8 个调用点各带一个 `unsafe` 块，让评审在多看 8 处的同时
对 `unsafe` 这个词更麻木。

这是本 ADR 第一次**把 unsafe 的数量往上加**（新文件 4 处）换掉 8 处，
净减只有 4。但它买到的东西不是数字：**这 8 处从此只在一个 40 行的文件里被审计**，
而那个文件没有状态、没有锁、没有指针。方案 5 说的"缩小审计范围"，这一片是第一个
真正兑现它的——不是靠减少处数，是靠把同一种指令收进唯一来源。

`cli_hlt` 单独一条而不是让调用点写两行：`cli(); hlt();` 和 `cli; hlt` 在语义上一样，
但前者多一个"两条指令之间可以插入什么"的问题。函数名把"关中断然后停"变成一件事。

**没有收进来的**：`invlpg`（改页表缓存）、CR 寄存器、MSR、`xsetbv`——它们改全局状态，
"何时调、参数对不对"决定正确性，继续留 `unsafe fn`，继续留在各自的文件里。

同片还做了一件形状完全不同的事：`apic` 的 `STATE_COPY`。原来是三样东西——
`UnsafeCell<Option<State>>`、`unsafe impl Sync`、一个 `AtomicU64` 当"初始化了没有"的哨兵：

```rust
// 之前
struct StateCell(UnsafeCell<Option<State>>);
unsafe impl Sync for StateCell {}
static STATE_COPY: StateCell = StateCell(UnsafeCell::new(None));
static STATE: AtomicU64 = AtomicU64::new(0);   // 0 = 未初始化
// 之后
static STATE_COPY: Once<State> = Once::new();
```

三样东西说的是同一件事"写一次、之后只读、能问出写没写"。`Once` 内部已经有
`EMPTY/BUSY/READY` 三态原子，那个额外的 `AtomicU64` 是在 `Once` 之外又实现了一遍
`is_ready`——**这是本 ADR 反复出现的病的一个变体**：不是"数据在锁外面"，
而是"同一个事实有两个来源"。两个来源迟早会不一致，而且不一致时没有任何断言会红。

读数：**775 → 768**（U1 159 → 155、U4 123 → 120），`apic` 9 → 2、`smp` 11 → 7、
`instructions` 新 4。内核 src 454 → 447（产品 391 → 384）。

**第二十二片 `boot/limine` 的 `unsafe fn` 改回安全函数，19 → 11**

这一片换的是另一类形状，前二十一片一处没碰过：**`unsafe fn` 本身**。

`response<T>()` 与 `memmap_slice()` 的 `# Safety` 段写的是什么？"指针由 bootloader
在移交控制权之前写入……响应一旦提供即在内核生命周期内稳定"。

读两遍就能看出来：**那不是调用方的义务**。调用方是 `MMAP.get()` / `MP.get()`，
它们手里只有一个 `&AtomicPtr<T>`，拿不出任何额外信息来"满足"这条前提——它们能做
的只有把同一句注释抄一遍，然后写一个 `unsafe` 块。六个调用点，六份抄写。

所以改法很直接：把契约写进函数体一次，`fn` 前面的 `unsafe` 去掉，六个调用点
回到纯安全代码。**判据没有变**：函数体里那一处 `p.load(..).cast_const().as_ref()`
仍然依赖"非空即指向协议结构"，只是这句话现在只在一处出现。

顺手还修了一个更实际的问题。`memmap_slice` 作为 `unsafe fn` 时，"base 非空、
条目数在界内"这两条前提由两个调用点各自把关（`collect` 判 `entry_count == 0 ||
> 4096`，`framebuffer_memmap` 又判一遍）。这在 `unsafe fn` 的形状下是**正确的**
——前提归调用方。但改安全函数之后，前提必须回到函数体里，于是那两条检查被
搬了进去。结果一模一样（调用方仍然各自判一次，判据是它自己的错误分支），
但"协议没兑现"这条路径从 UB 变成了空切片。

这是**安全函数与 `unsafe fn` 的真实差别**，比"调用点少一个词"重要得多：
`unsafe fn` 允许把检查留在外面，安全函数强迫把它收进来。收进来的代价是
函数体多两行，收益是**任何未来的调用方都不会漏判**。

读数：**768 → 760**（U2 203 → 195），`boot/limine` 19 → 11（另 4 处 U3 未动）。
内核 src 447 → 439（产品 384 → 376）。

**第二十三片 崩溃路径也能用 `instructions`，`initramfs` 清零**

两件不相干的事合在一片，因为它们都只有个位数，而且各自都是一条**判断的修正**。

第一件：`capture` 的 4 处 `cli`/`cli_hlt`。第二十一片建 `instructions` 时我把它们
留在了原处，理由是"崩溃路径故意无锁"。**那条理由管错了对象**——"故意无锁"说的是
`UnsafeCell` 与锁的关系（崩溃现场不能拿锁，否则可能死锁在自己刚崩的地方），
而调一条 `cli`/`hlt` 不拿锁、不分配、不调用任何别人的代码。它在崩溃上下文里
和任务上下文里是同一件事：关中断、停机。所以它们该和第二十一片那 8 处一样被收掉。

这条值得记的原因是**它不是我漏了，是我当初给了一个听起来对的理由**。
"某个模块是特殊上下文"这种判断，如果不落到具体的约束（能不能拿锁？能不能分配？
能不能碰别人的内存？），就会变成一句能套在任何地方的话。

第二件：`filesystem/initramfs` 的 `static mut ROOT`。

```rust
// 之前
static mut ROOT: Option<Initramfs<'static>> = None;
unsafe { ROOT = Some(fs) };   // 写
unsafe { ROOT.as_ref() }      // 读
// 之后
static ROOT: Once<Initramfs<'static>> = Once::new();
let _ = ROOT.init(fs);
ROOT.get()
```

`static mut` 是 Rust 2024 里最该消失的东西：它连"这块内存有人同时在读"这件事
都不能表达。ADR-337 在那边写着"没有锁、没有并发窗口、只写一次"——那是一句**论证**，
`Once` 把它变成了一个**类型**。

语义上有一处变化，写进了源码注释：重复挂载现在保留第一次而不是覆盖。实际路径上
`stage_initrd` 只调一次，所以不可观测；但"不可观测"不等于"可以不说"。

读数：**760 → 754**（U1 155 → 151、U2 195 → 193），`filesystem/initramfs` 2 → 0
（整段登记删除）、`capture` 30 → 26。内核 src 439 → 433（产品 376 → 370）。

**第二十四片 两块根本不需要锁的静态量**

这一片没有引入锁，也没有把数据搬进锁——它收掉的是**两处被写成了"需要 unsafe"、
但根本不存在并发问题**的静态量。放在 `IrqSpinLock` 之后做，是因为它们落在同一个判据的另一侧：
"这块数据能不能被编译器管住"和"它需不需要一把锁"，是两个问题。

第一处 `arch/hooks`（3 处）：`HooksCell(UnsafeCell<SchedHooks>)` + `unsafe impl Sync` + 读写各一。
形状是"装一次、之后只读"，但它比典型的 `Once` 多一条要求：
**装之前也要能返回一份有效表**（`sched()` 返回 `&'static SchedHooks`，不是 `Option`）。
两条要求合起来是 `Once<SchedHooks>` + 一份 `static DEFAULTS: SchedHooks`（全是空实现），
`sched()` 写成 `HOOKS.get().unwrap_or(&DEFAULTS)`。**调用方一行没改**，整文件进 `[forbid]`。

值得记的是那第三条路：`Once` 的常规用法是"要么返回 `Option`、要么调用方保证已装"。
当"没装时有一份可用的默认实现"是真实语义时（这个接缝的一整套 `no_*` 桩就是），
`DEFAULTS` 比分流到 `Option` 便宜得多——后者要动每个调用点，而且会把"未装 `sched`"
从一份可用的桩退化成一条 `unwrap`。

第二处 `filesystem/fs_open`（2 处）：`static mut ROOT_PORT: u8` 上的 `read_volatile`/`write_volatile`。
`volatile` 想说的是"别优化掉"，它同时把"这块内存有人写"变成了一件需要 `unsafe` 的事。
而这里要的东西只是一个原子字节：`AtomicU8` 的 `load`/`store` 既不会被优化掉，
也不允许被 `&mut` 别名。`0` 作"没设置"的哨兵照旧。

读数：**754 → 749**（U2 193 → 191、U4 120 → 117），`arch/hooks` 3 → 0、`filesystem/fs_open` 2 → 0。
内核 src 433 → 428（产品 370 → 365）。

**第二十五片 两处"函数之间的搬家成本"**

这一片的两处都不在"数据与锁"这条轴上，而是**两个声明之间的空隙**。

第一处 `memory/heap` 的 `pub unsafe fn dealloc_small`。它有 3 处 unsafe：`unsafe fn` 声明、
内部那次链表写、以及唯一调用点的 `unsafe` 块。它唯一的调用者就在同一个文件里——
`GlobalAlloc::dealloc` 的最后一行。

抽一个 `FreeList` 类型不解决问题：`push` 无论怎么写都得收一个裸指针，所以它仍然得是
`unsafe fn`（声明 1 + 内部 1 + 调用 1 = 3，与现在一模一样）。**能减的只有"声明 + 调用"这一对**
——把逻辑并进 `dealloc`，它本来就要承担同一条契约（`ptr` 来自同一次 `alloc`、已无人持有），
内部那次链表写不需要再多一层证明。7 → 5。

合并唯一的结构变化在**失败路径**：从"返回 `false` 交给调用方 fatal"变成"就地 fatal"，
于是每个失败点都要自己保证"报错时不持锁"——原来每个 `return false` 都顺手 drop 了 guard。
窗口检查那一处因此先 `drop(g)`，并把 `base`/`bump` 复制到局部变量（`st` 是 guard 的借用，
`drop(g)` 之后就不能再用了）。**这条差别不写在任何签名里**，和第十三片"错误变体与失败时的
副作用范围都是契约"是同一条纪律。

这里踩到 ADR-044 的棘轮：三条失败原因如果各写一条 `log_fatal!`，
`memory -> diagnostics` 的环内站点数会从 9 涨到 11。做法是三条路径共用一个同模块内的
`#[cold] fn fatal_dealloc(reason, ptr, size) -> !`——站点数不变，而每条路径仍然有自己的措辞。
**顺带修了一句旧错**：以前"ISR 里释放"也被报成"参数无法归入任何大小类"。

第二处 `main` 的 `MP_SNAP`（3 处）。形状是"启动期写一次、之后只读"，本 ADR 第四次遇到；
但它比前几次多一个前提：`Once<T>` 要求 `T: Send + Sync`。`Mp` 里全是指标量与定长数组，
`cpu_ptrs` 特意存成 `[u64; N]` 而不是指针数组（源码注释："存成整数就没有'看起来像个
合法引用'的错觉"），所以 `Send + Sync` 成立，不需要退成"只快照几个数值字段"。7 → 2。

`mp_store` 的唯一调用点是 `if let Some(m) = info.mp` 里的一次，所以 `init().is_err()`
那条 fatal 分支不可达——它把"第二次写会静默覆盖"变成显式报错，代价为零。

**这一片还确认了一条边界**：`main` 降到 2 之后仍然**不能**写 `#![forbid(unsafe_code)]`。
`main.rs` 是 crate 根，模块级内部属性在这里会禁掉整个内核 crate。所以它是全 ADR 唯一一个
"降到 0 也锁不住"的模块——拦着它长回来的只有 check-unsafe 的计数棘轮。剩下那 2 处
（`enter_capture` 的调用、s2-initrd 的 `from_raw_parts`）也只能挪不能消：挪进
`capture`/`limine` 只是把它们从 main 搬到别处，总数不变。

读数：**749 → 744**（U2 191 → 189、U4 117 → 114），`memory/heap` 7 → 5、`main` 7 → 2。
内核 src 428 → 423（产品 365 → 360）。

**第二十六片 `Scratch<T>`：不是所有静态量都该进锁，但"只借一会儿"这件事应该有个类型**

前二十五片处理的都是"数据与它的锁是同一个值"。这一片处理的是反面：三块缓冲区
**既不能进锁、也不该进锁**——101 KiB（TUF 链区 198 扇区）、113 扇区（签名包）、32 KiB（ktest ELF）。
它们远超 `LARGE_MAX = 2048`，也远超 16 KiB 内核栈，只能放静态区；而它们的使用方式是
"启动期整段读进来、用完就走"，没有第二个读者，加锁只是给一个不存在的问题付代价。

原来的三份写法一字不差地重复了四遍（`main` 的 `BootPkgCell`、`update_gate` 的 `TufRegionCell`、
`ktests/security/sign` 的 `PkgScratch`、`ktests/syscall/elf` 的 `ElfScratch`）：

```rust
struct X(UnsafeCell<[u8; N]>);
// SAFETY: 只有一个访问者；借用不出本次调用
unsafe impl Sync for X {}
static BUF: X = X(UnsafeCell::new([0u8; N]));
```

三处 unsafe（`impl Sync` + `UnsafeCell::get` 那次 `&mut *`，加上调用点的 `unsafe` 块），
而"只有一个访问者"这句话**只有 grep 能核**。第二十四片对 `static mut` 的那条判断在这里同样成立：
一段注释表达不了"同一时刻至多一个借用者"。

新建顶层模块 `kernel/src/scratch.rs`：

```rust
pub struct Scratch<T> { busy: AtomicBool, buf: UnsafeCell<T> }
pub fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> Option<R>
```

`with` 先 CAS 把 `busy` 从 `false` 翻成 `true`（`Acquire`），成功才给出 `&mut T`；闭包返回后
`Release` 复位。CAS 失败返回 `None`，**不自旋**。四条不变量由类型和 `compare_exchange` 表达：
`with` 是唯一访问路径 · 借用活不过闭包 · 同刻至多一个 `&mut T` · 占用必返回 `None`。

三条设计判断：

- **`T: Send` 而不是 `T: Send + Sync`**。`Scratch` 永远只把 `&mut T` 交给一个人，从不共享 `&T`，
  所以元素只需要能跨线程搬。这条约束是实质的：带裸指针的 `T` 过不了。
- **`None` 而不自旋**。占用时的正确动作取决于调用方——启动期是 bug（fatal），ktest 是这条用例
  自己失效（返回 false），库猜不出来。这也让它**可以在 ISR 里被调**：只会返回 `None`，不会死锁。
- **它不是锁**。不关中断、不抢 `RANK_*`、不制造顺序依赖。所以 `with` 的闭包里可以取锁、可以读盘
  ——`update_gate` 的 TUF 区在那次借用里读 25 次盘（`ahci::read_bytes`），
  而 `ahci` 内部要拿 `RANK_BLOCK_DRIVER`。如果 `Scratch` 是一把锁，这里就是一个新的锁序约束；
  它不是一个锁，所以这里什么也没有发生。

四处迁移，每处的接口缝都不一样：

- `main` 的 `BOOT_PKG_BUF`：`stage_signature_check` 从"取 `&mut`"改成整段包进 `with`，
  读包 + 验签 + 十二条判据全在闭包里。缓冲被重入时 `log_fatal!` + `exit::boot_invalid`。
  **这里踩了一个 cfg 坑**：原本想用 `update_gate::reject` 收尾，但那个模块在 `sig-check` 档下
  被 cfg 掉了，于是 `else` 分支不 diverge、`let...else` 编译失败。改用 `exit::boot_invalid`
  才对——**一个必须在所有 feature 组合下都存在的分支，不能依赖只在某一档存在的符号**。
- `update_gate` 的 `TUF_REGION`：`verify_tuf_chain` 缩成"取 port + `with(|region| verify_region(..))`"，
  把原来 45 行原地逻辑抽成 `fn verify_region(port, region, floors)`。`TufError` 新增 `Busy` 变体
  ——"缓冲被占用"在这一层是一个真实错误，而不是 `Option` 能表达的东西。
- `ktests/security/sign` 的 `PKG_BUF`：这一处最能看出闭包的代价。原来十二条篡改各写一个
  `return false`，进闭包后全部变成"闭包返回 false"，外层 `let Some(ok) = ... else { ... }` 再接一次。
  **`return` 不能穿透闭包**——这是 `with` 形状的真实成本，不是可以绕过的小事。
- `ktests/syscall/elf` 的 `ELF_BUF`：`with_elf_copy` 本来返回 `Option<R>`，"缓冲不够"与"已被占用"
  在 `Option` 上合成一条路，调用方一个字没改。这是唯一一处迁移后**签名完全不变**的。

**没迁的一处**：`ktests/storage/fs` 的 `ELF_DISK`（1 处 U4）。`t_fat32_exec` 是一整个大函数，
迁 `Scratch` 要把后半段连同嵌套闭包整体包进去，改动面与收益不成比例。**记在这里是为了让下一个人
知道它被看过，而不是漏了。**

一处**不做**的加固：外部评估建议在 `validate_free` 加一条 `p % cls == 0`（挡住"释放时传错 size、
槽位被放进错的大小类"）。这条挡的是违反 `GlobalAlloc` 契约的调用方 UB，既不减少 unsafe 数量，
也不属于本 ADR 的形状问题，记为未决（见 §7）。

读数：**744 → 738**（U2 189 → 190、U4 114 → 107），`main` 的 U4 2 → 0、`update_gate` 2 → 0、
`ktests/security/sign` 2 → 0、`ktests/syscall/elf` 2 → 0，`scratch` 自身 2 处（U2 1 + U4 1）。
内核 src 423 → 417（产品 360 → 358；ktests 63 → 59）。

**宿主证据（同片补齐，不改任何计数）**：新建 `crates/host-scratch`，与 `host-once`/`host-percpu`
同一个形状——`#[path]` 直接引 `kernel/src/scratch.rs`，不写第二份实现，8 条用例在宿主与
miri 下各跑一遍（3 个影子 crate 里它最依赖 miri，见 §5）。

两件事是这次补测才看清的：

- **重入是本类型唯一的实质断言**，而它在单线程启动路径上永远不会被触发。
  `nested_with_returns_none_and_outer_write_survives` 用它来区分"类型"和"注释"：
  改前那种 `UnsafeCell` 写法在这里会安静地给出第二份 `&mut T`，没有任何东西会红。
- **`panic` 之后 `busy` 停在 `true`**。`with` 里刻意没有 drop guard，理由写在内核注释里
  （`panic = "abort"`，进程直接结束）。宿主是 unwind，于是这个状态看得见——
  `panic_leaves_it_busy_after_unwind` 把它钉成一条**事实记录**而不是期望。
  这条用例的价值不在断言，而在它让"要不要加 drop guard"这个问题以后有一个可执行的起点。

**负样本有实测抓错能力**：把 `with` 里 CAS 的 `Acquire` 改成 `Relaxed`（`store` 的 `Release` 不动），
`reader_sees_payload_written_by_another_thread` 在 miri 下当场报
`Undefined Behavior: Data race detected between (1) non-atomic write on thread ... and
(2) retag write of type u64`，其余 7 条仍然全绿——**只有那条"不 join 写线程"的用例抓得住它**，
这与第七片 `Once` 的负样本是同一个道理：没有那条用例，`Relaxed` 在本机 x86 上照样全绿。

**第二十七片 `boot/limine` 15 → 9：把"指针数组"变成类型，顺带推翻片 22 的一条判断**

这一片的起点是**第二十二片自己写在 census 里的一句话**。当时剩下的 11 处 U2 里，
有三处形状完全一样（modules 表、cpus 表各一处，加上更早的 framebuffer 一处）：

```rust
let p = unsafe { base.add(i).read() };   // 取第 i 个指针
if p.is_null() { continue; }
let f = unsafe { &*p };                  // 再解引用
```

片 22 的结论是："它们能合成 1 处（`from_raw_parts` 整表借成切片），但那样 `&*p` 会变成
循环里的 `as_ref()`——处数不变，只是换了位置。**没有收益就不动**。"

**这个判断只对了一半。** 对单个消费者来说确实收不动：把两行 unsafe 挪进一个函数，
函数内还是两行。但三个消费者共用同一个**类型**时，情况不一样了——`unsafe` 从"每个消费者
各写一遍"变成"类型内部写一次"：

```rust
struct PtrArray<T> { base: *const *const T, len: usize }

fn new(base: *const *const T, len: usize) -> Self   // 安全函数：只存值，不解引用
fn get(&self, i: usize) -> Option<&'static T>       // 唯一一处 unsafe
fn iter(&self) -> impl Iterator<Item = &'static T>  // 安全
```

三处消费者（modules 2 处 + cpus 2 处 + framebuffers 1 处 = 5 处）变成 0 处，
加上类型自身 1 处，**净 −4**。片 22 错在把"处数不变"当成了"结构不变"。

`new` 是安全函数这一点顺带解决了另一件事：**空 `base` 直接退化成空数组**。
于是"响应里指针是 NULL"在消费者那边表现为"没有元素"，而不是一次 `null.add(i)`。
这一个决定替掉了三处 `is_null()` 早退，以及 `read_mp` 里那句"上一步已排除空指针"的注释
——**取消一个必须靠注释维持的分支，比消掉一行 unsafe 更值**。

另外两处：

- `bootloader_name` 的逐字节读 + `from_raw_parts` 收进 `read_printable_bytes`（2 → 1 处块）。
  它的三条边界（空指针、读满未见 NUL、遇到不可打印字节）在同一个 `unsafe` 块里一次交代完。
- `release_mp_cpu` 的两个不安全块合成一个（3 → 2）。写 `extra_argument` 与用 release 语义
  发布入口是同一件事的两半，拆成两块只是多一个声明点。

**两处不动，各有硬理由**：

- `path_is_initrd` **不能**并进 `read_printable_bytes`：那条路径要允许非 ASCII 字节经过
  （limine.conf 的路径前缀可以是中文），而 `read_printable_bytes` 只收可打印 ASCII。
  看着是同一个形状，语义不等价——**"看着像"是最容易搞错的一类合并**。
- `mmap` 那两张表（`read_initrd` 的包含判定、`framebuffer_memmap`）动不了：类型是
  `&[*const MemmapEntry]`，经 `BootInfo::mmap_entries` 交给 `mm`，而 `mm` 是禁改区。
  `PtrArray` 因此不是"全部指针数组的替代品"，只是"能改的那三张表的替代品"。

`release_mp_cpu` 的声明也留着：签名收 `*mut MpInfo` 是在**表达前提**（调用方必须来自 MP
响应的 `cpus` 数组）。改收 `u64` 能让这处声明消失，但前提也从签名里消失了——
而 `Mp::cpu_ptrs` 存整数**正是为了避免**"看起来像个合法引用"的错觉。不能一手做一手拆。

读数：**738 → 732**（U2 190 → 186、U3 4 → 2），`boot/limine` 15 → 9。
内核 src 417 → 411（产品 358 → 352）。


**第二十八片 `instructions` 下沉到 crate 根：sync 12 → 10，把"指令"从"架构层"里拆出来**

这一片不是消数，是解结。

第二十一片把 `cli`/`sti`/`hlt` 包成安全函数时，放在 `arch/x86_64/instructions.rs`，
理由直白得不需要解释：它描述的是机器指令，机器层就是 `arch`。但那个位置留下一个结：

```text
sync 的 open_window_raw / close_window_raw 需要裸 sti / cli
        ↓ 但
sync -> arch 是环内边（known_scc 第一项）
        ↓ 所以
加一处站点就撞 ADR-044 的棘轮
        ↓ 于是
全项目最底层的模块之一只好自己写 asm!("sti")
        ↓ 结果
"这三条指令不该让人写 unsafe"这条结论，对最需要它的那个模块整个不适用。
```

`sync/mod.rs` 里那句注释（"走 apic 会新增 sync→arch 环内站点、撞 ADR-044 棘轮"）
其实已经把这个结写在纸面上了，只是当时的结论是"那就别走，自己写 asm 吧"。

**修法是把位置换掉，不是把内容换掉。** `instructions` 只依赖 `core`——没有 `arch`、
没有 `sync`、没有任何模块。一个什么都不依赖的模块，在任何环里都不可能是使环成立的那条边。
所以：

```text
kernel/src/arch/x86_64/instructions.rs  →  kernel/src/instructions.rs
```

四个 `pub fn` 一字未改；`arch` 的 `apic`/`smp` 与 `integration` 的 `capture` 只是把
`use crate::arch::x86_64::instructions` 换成 `use crate::instructions`。真正变化的只有一条边：

```text
改前：sync --(环内, 不允许加)--> arch
改后：sync --(环外, 可以加)--> instructions
```

于是 `open_window_raw` / `close_window_raw` 两处 `asm!` 变成：

```rust
fn open_window_raw()  { instructions::sti(); }
fn close_window_raw() { instructions::cli(); }
```

**剩两处 U1 明确不动，各有一条不能换的理由**：

- `save_and_cli` 要"读 EFLAGS 再清 IF"在**一次** `asm!` 里完成（`pushfq; pop {r}; cli`）。
  拆成 `save_flags() + cli()` 能在语法上做到，但会在两者之间留一个插入点：
  中断服务程序会恢复 EFLAGS，所以**功能上**没问题，可"我们保存的是哪一刻的标志"
  就不再能一眼看出。这不是性能或正确性问题，是**可读性换来的一个不必付的代价**。
- `restore_flags` 是 `push {r}; popfq`——一次写回整份 EFLAGS，本来就是一次原子恢复，
  没有可以拆出去的指令。

所以这一片的账是 −2，不是 −3。

**这一片在 census 上有一种容易被忽略的形状**：`instructions` 的 4 处 U1 从
`arch/x86_64/instructions` 挪到 `instructions`，**总数一点没变**。如果只看 total，
这片像是白干。但收益不在数字上：

1. `sync` 从 12 降到 10，而 `sync` 是**唯一一个"自己的实现需要裸指令"的底层模块**——
   它降下来之后，凡是以后想在自己自旋窗口里开中断的模块，都不必再写 `asm!`。
2. 解掉一条结构性锁：以后 `sched` 或 `irq` 若出现同类需求（自旋窗口的 `sti`），
   直接调 `instructions` 就行，不必每次重新论证"能不能碰 `arch`"。
3. 层序判断从此多一条可复用的公式：**"它属于哪一层"和"它能不能垫在谁之下"是两个问题，
   后者优先。** 这与第六片 `Once` 从 `sync` 里搬出来、第二十片 `PerCpu` 不进 `sync`
   是同一条判断的第三次应用——只不过前两次是"别往环里塞新类型"，这次是"把已有的东西
   从环里挪出去"。

读数：**732 → 730**（U1 151 → 149），`sync/mod` 12 → 10、`instructions` 4（换名，总数不变）。
内核 src 411 → 409（产品 352 → 350）。


**第二十九片 `crate::port`：端口 I/O 合一，顺带撞出一条门禁事实**

上一片把 `instructions` 挪到 crate 根之后，同一个形状立刻在别处冒出来：**端口 I/O 写了两份**。

```text
bus/hw.rs     outb / inb / outw / inw / outl / inl   ← 6 处 asm
diag/serial.rs out8 / out16 / in8                    ← 3 处 asm
```

九处 `in`/`out`，两套命名（b/w/l 后缀 vs 位宽），两份互相独立的注释在解释同一件事。
`bus/hw` 的注释甚至写着"PCI 的 CAM 回退路径要 in/out；除此之外内核只用它访问 isa-debug-exit"
——而 `diag/serial` 就在旁边用着同样的指令。

**论证与 `instructions` 同源，但多一层。** 这些指令不访问内存、不动栈、不改标志位
（`options(nomem, nostack, preserves_flags)`）。它们**确实**有副作用：写错端口会改设备状态。
但那不是 UB——设备状态不在 Rust 的内存模型里。`unsafe` 在这里保护不了任何东西，
它只会让人以为"写了 `unsafe` 就等于审过了端口号"。真正的判据只有一条：
**端口号是对的**，那只能由调用点回答。

比 `cli`/`sti` 多出来的那一层是：`sti` 的影响止于本 CPU，端口 I/O 通过芯片组到设备，
而且**读端口可能清掉设备里的状态**（读 LSR 清错误位、读 data 端口取走一个字节）。
所以每个读函数都必须是"有来历的一次读"，不存在探一下看看的用法——这条写进了模块文档，
因为它同样不在签名里。

**为什么还是不能进 `arch`**：`arch` 已依赖 `pci`（CAM 回退）与 `diagnostics`，端口 I/O
搬进去就是给环内边加站点。`port` 只依赖 `core`，`bus -> port` 与 `diagnostics -> port`
都是环外单向边。这是上一片那条公式的第二次应用。

**本片真正的新知识在门禁上。**

第一版为了"调用点一个字不改"，把两个文件里的端口函数换成重导出：

```rust
pub use crate::port::{in16 as inw, in32 as inl, in8 as inb, out16 as outw, out32 as outl, out8 as outb};
```

编译过了，`check-unsafe` 也过了。然后 `check-module-interfaces` 一次报出九条：

```text
pci.public_api: bus/hw 没有 pub 符号 inl
pci.public_api: bus/hw 没有 pub 符号 outl
...
diagnostics.public_api: diag/serial 没有 pub 符号 in8
```

**`public_api` 的扫描只认 `pub fn`，不认 `pub use`。** 这不是门禁的缺陷——
登记表要对应的是"这个模块自己声明了什么接口"，重导出属于另一层事实。
但它的后果很具体：想同时做到"接口不变"和"实现只有一份"，`pub use` 不行，只能写薄壳：

```rust
/// 8 位端口写。实现见 `crate::port::out8`。
#[inline]
pub fn outb(port: u16, v: u8) { crate::port::out8(port, v) }
```

九行转发，零 `unsafe`。**这是本仓库的登记模型逼出来的形状，不是设计偏好**——
记在这里，因为下次遇到"搬实现但不想动接口"时会先想到 `pub use`，而它会被拒。

顺带一条测量：`hw::inw` 与 `serial::out16` **没有调用者**，但两个名字都在 `public_api` 里。
按"本片只搬实现"的边界，薄壳留着；删名是接口变动，得单独一片。

**`diag/serial` 因此进了 `[forbid]`。** 它原来 3 处，全在端口函数里；搬走之后 0 处，
于是 `#![forbid(unsafe_code)]` 加得上。这条的分量不在数量而在位置：串口是
"其他一切结论都从它读出来"的那条通道，它自己进 forbid 之后，
**"日志代码里不会有让人怀疑的行"变成编译期事实**，而不再是一句承诺。

读数：**730 → 727**（U1 149 → 146），`bus/hw` U1 6 → 0（剩 4 处 U2 是 MMIO）、
`diag/serial` 3 → 0（整段登记删除，进 `[forbid]`）、`port` 自身 6 处。
内核 src 409 → 406（产品 350 → 347）。

### 2.1.1 第三十、三十二、三十三片是量测片，不是收拢片

第二十九片把 `#DF(8)` 定位到「16 KiB 任务栈被用到 58,232 字节」之后，下一步只有两条路：
改栈页数、或者压那条链的峰值。两条路都要先知道「平时到底用了多少」，而从崩溃现场反推的
数字只反映**最后一次**踩穿量。所以第三十片先造读数（`0xA5` 哨兵 + 撤映射前扫），再决定改哪。

读数出来之后，问题比原来大：**默认档就有三条栈把 16 KiB 用光**（task 2 / 9 / 10），
三个用例全 PASS。也就是说这条溢出一直在发生，只是下面九页恰好可写。细节与三档表见 §5。

**但同一天就把这个结论推翻了**：那三条 `100%` 是量具假象（哨兵只填了一条 spawn 路径）。
把两条路径都补齐后，4 页栈的真实峰值是 15,032 / 16,384 = **91.7%**——不是"用光"，
是"只剩 8.3% 余量"。第三十一片据此把 `STACK_PAGES` 定到 8 页。见 §5 第三十一片。

### 2.2 三条必须分流的形状（不是所有静态量都适合进锁）

| 访问模式 | 用什么 | 为什么不是 `IrqSpinLock<T>` |
|---|---|---|
| 启动期写一次、之后只读（Limine 响应、ACPI 引用、PCI ECAM、钩子表） | `Once<T>`（内部 3 处 unsafe，**已落地**：第六片） | 之后每次读都关中断取锁，代价与语义都不对 |
| 每 CPU 一份（sched/smp/apic 状态） | `PerCpu<T, N>`（内部 3 处 unsafe，**已落地**：第二十片） | 一把锁会把并行读变成串行 |
| 崩溃现场、capture 内核（故意不拿锁） | 保留，归 U6 | 拿锁就可能死锁在崩溃路径上 |

### 2.3 边界：这一系列不许碰的三块

AGENTS 硬约束 1 写着"不重写 mm/sched/trap"。所以：

- `memory/mm`（105 处）、`sched/*`（61 处）、`arch/x86_64/trap`（27 处）**不在首批**，
  要动先单独开 ADR 并逐批跑完整 ktests + 判定矩阵；
- 首批范围限 `filesystem` / `driver` / `bus` / `irq` / `time` / `network` / `display`，
  这些都是"锁已经在了、只是数据没放进去"的机械迁移，不改任何调度或页表语义。

## 3 备选方案

- **只做 `#![forbid(unsafe_code)]` 的模块级加锁**：不选为第一步。它只能挡住"新增"，
  存量 532 处一处也不会少；应当作为**每个模块清零之后的收尾动作**。
- **直接上 `zerocopy`/`bytemuck` 处理字节结构**：本片不选。引入第一个解析依赖前要先裁
  "TCB 内依赖要双人评审 + vendoring"（ADR-033 的先例），属独立决策。
- **先改 `memory/mm`（最大头）**：不选。它同时撞硬约束 1 与页表语义，风险和收益不匹配；
  先把"机械可迁移"的 200 余处收掉，再谈 mm。
- **只改文档不改代码**（把"访问都在锁内"写成更强的话）：不选。那正是现状的问题。

## 4 影响

- **正面**：这一类模块的 unsafe 会成片消失，且消失的是**规则本来就不该由人记**的那部分；
  `unsafe impl Sync` 这个"我得自己保证线程安全"的断言随数据入锁一起消失。
- **代价**：`IrqSpinLock<T>` 的 `T` 必须是 `Send`；大对象（如 101 KB 的 TUF 区）放进锁里
  会让 `static` 尺寸不变但**首次构造走 const**，要确认 `EMPTY` 常量确实 `const` 可构造。
- **对 `check-unsafe` 的影响**：每次迁移都要同步 `unsafe-whitelist.toml`（模块段 + `total` +
  类别合计）、`unsafe-census.md`（汇总行 + `###` 章节）、`module-interfaces.toml`
  （`unsafe_scope`）。**漏一处就红**，这是好事。
- **对接口门禁的影响**：改 `module-interfaces.toml` 会触发 `check-interface-change`
  要求"先有 ADR"——本文件就是那条 ADR 的依据。

## 5 验收与负样本

- **正向**：`python tools/aurora.py check` → **56/56，rc=0**
  （`build/check-notify2-20261214.log`），含 `check-unsafe`（双向对账）、
  `check-module-interfaces`、`check-interface-change`。
- **编译**：`cargo check -p aurora-kernel --target x86_64-unknown-none` 通过（仅既有 warning）。
- **负样本（本片已实测一次，非构造）**：第一次跑 `check` 时 `check-module-interfaces` 当场红——
  `storage.unsafe_scope: filesystem/block_notify 的重算里没有 U4（登记虚报）`。
  这正是"漏改一处登记"的负样本，证明对账不是空转。
- **负样本二（第五片实测，比上面那条更阴）**：`network/socket` 改成
  `IrqSpinLock<[[u8; …]; 192]>` 时，我把 `static` 的定义折成了两行
  （类型一行、`IrqSpinLock::new(...)` 一行），`check-module-interfaces` 立刻红：
  `环内边 network->sync 站点数 6 > 登记 5（ADR-044 棘轮：环内引用只许减不许增）`。
  原因：那个棘轮**按行计**（`site_n` 每匹配一行算一个站点），多折一行就多一个站点。
  修法不是放宽登记，而是**合并回一行**——棘轮在这里起到了它该起的作用。
  教训：`network`↔`sync` 在同一个强连通分量里，**在这个域里改任何一行带 `sync::` 的代码
  都要顺手数行**，排版会直接变成门禁读数。
- **ktests（本片已实测，不是"编译通过"就算）**：
  - `run --features block-notify` ⇒ `判定=PASS`，`ktests: total=171 passed=171 failed=0`，
    串口 `build/run-26262.log`；该模块五条用例逐条 `-> ok`：
    `t_block_notify_core` / `t_block_notify_page` / `t_block_notify_wire` /
    `t_block_notify_ring3` / `t_block_notify_partial`。
  - 默认档 `run` ⇒ `判定=PASS`，`ktests: total=108 passed=108 failed=0`（`build/run-26261.log`）。
  - **一次构建失败要记下来**：首次跑 `block-notify` 档时 rustc 在写 `pre-lto.bc` 时报
    `另一个程序正在使用此文件 (os error 32)` ⇒ `NO-BUILD`。**不是代码问题**，
    是 incremental 目录被并发占用；`CARGO_INCREMENTAL=0` 重跑即过（19.3s）。
    下一个人遇到"ICE / NO-BUILD"先看这句，别去改代码。
  - **反过来，`CARGO_INCREMENTAL=0` 不能拿来跑正式 `build`**：本片试过一次，
    16 个用户态夹具的 ELF 当场全变（debug info 里带增量信息）⇒ `check-rw-manifest` /
    `check-pkg-manifest` 双双红。修法是 `git checkout -- kernel/fixtures` 后用**默认环境**
    重建（关增量的产物与仓库基线不是同一种字节）。这条已写进本 ADR，因为它是这一片真实踩的坑，
    与"夹具必须与当前工具链产物逐字节一致"是同一件事的两面。
- **六片合计的读数（2026-12-14 收口）**：
  - `aurora.py check` → **56/56、rc=0**（`build/check-once2-20261214.log`；第一次跑时
    `check-module-interfaces` 红在"环内新边 pci->sync"，见下面第六片那条弯路）；
  - `run --features handles` → `判定=PASS`、`ktests: total=166 passed=166 failed=0`，
    串口 `build/run-26272.log`；`t_pci_config` 与五条 `t_acpi_*` 全 ok
    （这一片改的正是它们读的那四个静态量）；第五片的重传池三条也仍在其中；
  - `run`（默认档）→ `判定=PASS`、`ktests: total=108 passed=108 failed=0`（`build/run-26273.log`）；
  - 口径：全 workspace unsafe **933 → 860**、U4 **258 → 183**、U2 **217 → 219**
    （六片合计 −73 / −75 / +2）。U2 的 +2 是 `Once` 自己的 `MaybeUninit` 存取，见第六片。

- **负样本三（第六片，与结构有关而不是计数）**：新原语放进 `sync` 看起来天经地义，
  但 `pci` 与 `sync` 同在一个 SCC，`pci -> sync` 直接撞 ADR-044 棘轮。修法是**把原语搬到
  环外**（`crate::once`），不是放宽棘轮。这条已写进 `once.rs` 的文件头——
  下一个人想"顺手放进 sync"时会先看到它。

- **第七片（宿主 miri）**：`cargo test -p host-once` **7/7**；
  `cargo +nightly miri test -p host-once` **7/7**（`-Zmiri-strict-provenance`，用时 6.8s）。
  负样本：`Release → Relaxed` 后 `reader_in_spin_sees_complete_value` 报
  `Undefined Behavior: Data race …`（原文见 §2.1），恢复后复绿。
  unsafe 计数**不变**（860 / U4 183）：这一片没有动内核源码，只加了宿主侧的证据。
  登记面同步：`Cargo.toml` members（38 → 39）、`docs/architecture/crates.toml`、
  `s1.yml` 的 `cargo test` 行与 miri 行、`gen_baseline_snapshot.py` 的 `PACKAGES`、
  `docs/BASELINE.md`（host_tests 1242 → 1249）、`baseline-snapshot.json` 重写。
  顺手改掉一处会反复咬人的口径：`BASELINE.md` 原来把 6 个包名写死在正文里（实际 21 个），
  现在写成"以 `PACKAGES` 为唯一来源"，并明说加包要同时改三处。

- **第八片（forbid 闸）**：`aurora.py check` **56/56、rc=0**（`build/check-forbid-20261214.log`）；
  三个负样本见 §2.1（删属性 ⇒ 门禁红；塞 `unsafe {}` ⇒ `cargo rc=101`）；
  `cargo check` 通过说明四个文件确实是干净的。

- **第九片（socket 清零）**：`cargo check` 默认档与 `--features handles` 都过；
  `aurora.py run` 默认 ⇒ **108/108、PASS**（`build/run-26276.log`）；
  `run --features handles` ⇒ **166/166、PASS**（`build/run-26275.log`）；
  `check` 56/56、rc=0（`build/check-socket-20261214.log`）。
  对账：**860 → 856**、U4 183 → 180、U2 219 → 218、内核 src 口径 595 → 591。

- **第十片（display/frame 原子化）**：`cargo check` 默认档与 `--features handles` 都过
  （`frame` 只在 `framebuffer` 档编译，所以默认档 ELF sha 不变是正常的，不是假绿）；
  默认 `run` ⇒ **108/108、PASS**（`build/run-26279.log`）；
  `run --features handles` ⇒ **166/166、PASS**（`build/run-26280.log`）；
  `run --features fbcon-live` ⇒ **181/182**（`build/run-26277.log`），
  唯一 FAIL 是 `t_kbd_inject`（"窗口内没收到按键"，stats 前后不变），
  同样用例在 `--features ps2-kbd` 档单独跑也 HANG（`build/run-26278.log`，等满 120 s）——
  宿主 `sendkey` 注入通路的既有问题，与本片无关，未开 ADR。
  对账：**856 → 848**、U2 218 → 210、内核 src 口径 591 → 583。

- **第十一片（`MmioWindow` + frame 清零）**：`cargo check` 三档都过——默认档
  （验证 `bus/hw.rs`）、`--features fbcon-live`（验证 frame，含新加的 `forbid`）、
  `--features handles`（ktest 宏那条线）。
  `aurora.unsafe_census()` ⇒ **838**；`display/frame` 从 `unsafe_sites()` 里消失；
  `bus/hw` 剩 10（4 处 U2 + 6 处 U1 端口 I/O）。
  实测四档：默认 `run` ⇒ **108/108、PASS**（`build/run-26285.log`）；
  `run --features fbcon-live` ⇒ **181/182**（`build/run-26286.log`），
  唯一 FAIL 仍是 `t_kbd_inject`（宿主 `sendkey` 注入通路的既有问题，第十片已单独立证）；
  `run --features handles` ⇒ **166/166、PASS**（`build/run-26287.log`）；
  `aurora.py check` ⇒ **56/56、rc=0**（`build/check-window-20261214b.log`）。
  对账：**848 → 838**、U2 210 → 200、内核 src 口径 583 → 573。
  负样本三条：`check-interface-change`（`module-interfaces.toml` 有改动但工作树没有 ADR
  改动 ⇒ 红，补本节后复绿）、`display.dependencies`（源码多 `once` ⇒ 红，缓存搬进 `hw`
  后复绿）、`check-doc-counts`（frame.rs 529 → 513 行 ⇒ 红，改文档后复绿）。

- **第十二片（双向 unsafe_scope）**：`check-module-interfaces` 单测通过（10 条补齐后）；
  `check-interface-change` 因 `module-interfaces.toml` 有改动而要求同轮 ADR 改动，
  本节即依据。两条负样本见 §2.1。unsafe 计数不变（838）。
- **第十三片（DMA 走窗口 + `RING` 进 `Once`）**：默认档 **108/108**（`run-26289.log`，
  elf `581a3b444bc4`）、`handles` **166/166**（`run-26290.log`，elf `7ba0b7722c4b`）、
  `fbcon-live` **181/182**（`run-26291.log`，唯一 FAIL 是既有的 `t_kbd_inject`，
  elf `40d98d82af11`）、`aurora.py check` **56/56、rc=0**（`build/check-driver-20261214.log`）。
  `check-module-interfaces` 报过一次 `driver.dependencies 不符：源码多 ['once']` —— 补
  `allowed_callers` 与 `dependencies` 后复绿，这就是 §2.1 里那条新边的门禁依据。
  `t_driver_ctx` 红过一次（`run-26288.log`，107/108）：DMA 越界从 `Denied` 变成了
  `Access(OutOfRange)`，见 §2.1 第二个坑。对账：**838 → 824**、U3 13 → 4、U4 180 → 175。
- **第十四片（virtio 清零）**：默认 **108/108**（`run-26299.log`，elf `6966f25eddf2`）、
  `handles` **166/166**（`run-26300.log`，elf `b33f0755f1e8`）、`fbcon-live` **181/182**
  （`run-26301.log`，唯一 FAIL 是既有的 `t_kbd_inject`，elf `81b34687ecfe`）、
  **`virtio-blk` 115/115**（`run-26297.log`，elf `fc6aba8a0466`，本片真正的判据档）、
  **`virtio-net` 114/114**（`run-26298.log`，elf `fa21b8a9db47`）、
  `aurora.py check` **56/56、rc=0**（`build/check-virtio3-20261214.log`）。
  两条负样本见 §2.1。对账：**824 → 816**、U4 175 → 167。
- **第十五片（nvme 清零）**：**`--features nvme` 115/115**（`run-26302.log`，elf
  `de56c643fa17`，本片判据档——`t_nvme_async`/`t_nvme_multi`/`t_nvme_drain_recover` 都真跑到，
  `with_io` 被反复进出）；默认 **108/108**（`run-26303.log`，elf `6966f25eddf2`）、
  `handles` **166/166**（`run-26304.log`，elf `b33f0755f1e8`）、`fbcon-live` **181/182**
  （`run-26305.log`，唯一 FAIL 是既有的 `t_kbd_inject`，elf `81b34687ecfe`）、
  `aurora.py check` **56/56、rc=0**（`build/check-nvme-20261214.log`）。一条负样本见 §2.1。
  对账：**816 → 811**、U2 200 → 199、U4 167 → 163。
- **第十六片（xhci 清零）**：**`--features xhci` 108/108**（`run-26306.log`，elf
  `a073fe7013f9`，`t_xhci_init` 真跑到，直接走 `bring_up` 的 `STATE` 路径）、
  **`xhci-slot` 108/108**（`run-26307.log`，elf `f2a47245ee13`）、默认 **108/108**
  （`run-26308.log`，elf `6db17034a834`）、`handles` **166/166**（`run-26309.log`，elf
  `1b4b7274ea2a`）、`fbcon-live` **181/182**（`run-26310.log`，唯一 FAIL 是既有的
  `t_kbd_inject`，elf `f38b9b57648c`）、`aurora.py check` **56/56、rc=0**
  （`build/check-xhci-20261214.log`）。对账：**811 → 808**、U4 163 → 160。
- **第十七片（irq/mod 清零）**：**`--features irq-affinity-probe` 109/109**（`run-26314.log`，
  elf `c6a0a2a6e9cd`，本片判据档——`set_affinity`/`dest`/`message` 三处改写的重活都真跑到）、
  默认 **108/108**（`run-26311.log`，elf `e32660e29797`，`t_irq_ahci`/`t_irq_probe`/
  `t_irq_affinity` 都在这档）、`handles` **166/166**（`run-26312.log`，elf `c35a6f98bf03`）、
  `fbcon-live` **181/182**（`run-26313.log`，唯一 FAIL 是既有的 `t_kbd_inject`，
  elf `291f3c8e8634`）、`aurora.py check` **56/56、rc=0**。
  这一片**没有负样本**：它改的是"数据归谁"，不是判据；`IrqSpinLock` 的正确性由前十六片累积的
  `t_lock_*` 覆盖。真正的风险（ISR 里取锁 ⇒ 锁序违规）由 `RANK_IRQ=70` 的推导消掉，
  若推导错，默认档的 `t_irq_*` 会在第一发中断上就报 `L4 sync: 锁序违规`。
  对账：**808 → 799**、U4 160 → 151。
- **第十八片（driver/mod 清零）**：这是公共层，所有驱动档都得跑。默认 **108/108**
  （`run-26315.log`，elf `03c6f7ab9aa5`）、`handles` **166/166**（`run-26316.log`，elf
  `c56869b8d267`）、`fbcon-live` **181/182**（`run-26317.log`，唯一 FAIL 是既有的
  `t_kbd_inject`，elf `f15c77434c6b`）、**`virtio-blk` 115/115**（`run-26318.log`，elf
  `dede6f53714a`）、**`nvme` 115/115**（`run-26319.log`，elf `1234e0724d49`）、
  **`xhci` 108/108**（`run-26320.log`，elf `e8807fd93822`）、**`ahci-scratch` 117/117**
  （`run-26321.log`，elf `06f64a2277e5`）、`aurora.py check` **56/56、rc=0**。
  这一片的负样本不是"写错代码"，是**一次实测的编译错误**：在 `mod.rs` 顶部加
  `#![forbid(unsafe_code)]` 之后 `cargo check` 直接报 4 条 `usage of an unsafe block`
  + 2 条 `implementation of an unsafe trait` —— 全部来自子模块 `ahci.rs` 的 4 处 `ARM`。
  它把"inner attribute 管整棵模块树"这条规则从文档里的一句话变成了当场可见的红。
  对账：**799 → 782**、U4 151 → 134。

  与第十五片正好相反的一条对照：`nvme.rs` 只在 `--features nvme` 下编译，改它默认 ELF
  不变；**`xhci.rs` 默认档也编译**，默认 ELF 从 `6966f25eddf2` 变成了 `6db17034a834`。
  所以"改动隔离"这件事要按模块逐个确认，不能一概而论——判据是 `display/mod.rs` 那种
  `#[cfg(feature = ...)] mod x;` 在不在。

  一条可当对照的实测：非 `nvme` 三档的 **ELF sha 与第十四片完全相同**
  （`6966f25eddf2` / `b33f0755f1e8` / `81b34687ecfe`）——`nvme.rs` 只在 `--features nvme`
  下编译，改它对默认产物零影响。这既是改动隔离性的证据，也说明这一类切片的回归风险
  只在它自己的档里，`fbcon-live` 那 51 秒其实可以省。

  补一条过程事实：这一片第一次跑完五档时 `virtio.rs` 还停在 LF（原文件是 CRLF），
  `git diff --numstat` 显示整文件 1852 行翻动。改回 CRLF 后内核 ELF 从 `cc36f40d69dd`
  变成 `6966f25eddf2`——**行尾进得了二进制**（debug info 里带源文件），所以五个 sha
  全部重跑了一遍。上面写的是 CRLF 版的读数。

**第十九片 `driver/ahci` 清零（4 → 0）：`forbid` 从"加不上"变成"管整棵树"**

4 处 `ARM` 改成一个 `AtomicU64` 的打包/解包（形状见 §2.1）。这一片真正要验的不是那三行
位段运算，是**第十八片那句"加不上"的注释终于可以换成属性本身**：

```rust
#![forbid(unsafe_code)]   // 在 driver/mod.rs 上，管 mod/ahci/virtio/nvme/xhci
```

加之前先单独试过：只把 `ahci.rs` 的 4 处清零、不碰 `mod.rs`，`driver` 树就是干净的；
但**属性的价值不在"今天干净"，在"明天不会脏"**。所以这一片的验收标准是
"在 `mod.rs` 上加 `forbid` 后八档全绿"，而不是"census 少了 4"。

八档实测（`driver` 五文件全 0、`forbid` 在位）：

| 档 | 结果 | ELF |
| --- | --- | --- |
| 默认 | 108/108 | `b2b6a0fbbcf1` |
| `--features handles` | 166/166 | `7ec3d0f23ab0` |
| `--features ahci-scratch` | 117/117 | `bd44f6f1d051` |
| `--features irq-affinity-probe` | 109/109 | `116524b575a1` |
| `--features fbcon-live` | 181/182 | `42c91974198f` |
| `--features virtio-blk` | 115/115 | `a14385685fe0` |
| `--features nvme` | 115/115 | `54d72a0414f3` |
| `--features xhci` | 108/108 | `598b63325723` |

`fbcon-live` 的唯一 FAIL 仍是 `t_kbd_inject`（宿主 `sendkey` 注入通路的既有问题，无 ADR），
与第十八片同一条，不是这一片引入的。

**为什么默认档的 ELF 也变了**（`03c6f7ab9aa5` → `b2b6a0fbbcf1`）：`ahci.rs` 是默认档
就编译的文件，`forbid` 属性本身不生成代码，但源码文本进了 debug info。这和第十四片
"行尾进得了二进制"是同一条机理——**判"改动隔离"要看 `#[cfg(feature)] mod x;` 在不在，
不能看改动大小**。

一条值得记的结构差异：`forbid` 放在 `mod.rs` 上，与放在五个叶子上，今天的效果一样，
**明天的效果不一样**。新增 `driver/foo.rs` 时，前者自动被管住，后者默认没人管。
这是 §3 方案 5（分 crate + 服务层 `forbid`）在本仓的第一个预演——
它证明"属性放在模块根上"这件事本身就能当棘轮用。

对账：**782 → 778**、U4 134 → 130。内核 src 461 → 457（产品 398 → 394）。

**第二十片 `PerCpu<T, N>`（778 → 775）：抽象 + 一个真实调用点**

这一片的证据分两层，因为"能验的"和"验不了的"被明确切开了。

宿主（`crates/host-percpu`，`cargo test` 9/9、miri 9/9）：

- **布局**：`size_of::<PerCpu<u8, 8>>() == 512`，相邻槽偏移是 64 的整数倍；
- **互不干扰**：`set` 只动自己那个槽；`Trio { a, b, c }` 整体覆盖不会"新 a 配旧 b"；
- **并发**：8 线程各写各槽、一个读者反复读槽 0 而其余线程写 1..3，miri 无 race。

两条负样本（本片实测，不是构造）：

1. 把 `#[repr(C, align(64))]` 从 `Slot` 上去掉 → `slots_are_cache_line_separated` 当场红：
   `slot 1 的偏移是 1，不是 64 的整数倍`。
2. 把 `set` 里的 `self.slots[cpu]` 改成 `self.slots[0]` → `set_touches_only_its_own_slot` 红：
   `left: 57005, right: 0`（`0xdead` 写到了槽 0）。

内核（四档）：

| 档 | 结果 | ELF |
| --- | --- | --- |
| 默认 | 108/108 | `3e58d67f38ff` |
| `--features handles` | 166/166 | `8f8b95e99b79` |
| `--features irq-affinity-probe` | 109/109 | `02f535839937` |
| `--features fbcon-live` | 181/182 | `fd7da53cb0b3` |

`fbcon-live` 的唯一 FAIL 仍是 `t_kbd_inject`，与第十八、十九片同一条。
默认档里 `t_ap_boot_abi -> ok`——那条用例用 `size_of`/`offset_of` 把 `ApBoot` 的三字段布局
钉住，说明换了容器之后 asm 侧的偏移没变；`smp: ap_stages=[2,2,2,0]` 说明三个 AP 都起来了，
读到的 `ApBoot` 是完整的三份。

一条过程事实，比这一片任何一行代码都值得记：负样本二做完之后 `Copy-Item` 把源码恢复回去，
`cargo test` **仍然 4 条红**。原因是 `Copy-Item` 保留原 mtime，cargo 认为源码没变，
跑的是注入 bug 的旧二进制。`(Get-Item p).LastWriteTime = Get-Date` 之后才重编全绿。
**验证工具本身也会骗人**：恢复文件之后要确认"跑的是新代码"，不能只看"文件内容对了"。

对账：**778 → 775**、U2 199 → 203、U4 130 → 123。内核 src 457 → 454（产品 394 → 391）。

**第二十一片 `instructions` + `Once<State>`（775 → 768）：这一片的证据要能证明"换了写法没换行为"**

这一片没有任何新类型，全是"等价的另一种写法"——所以判据不是"新抽象对不对"，
而是"换掉之后，同一批用例的结论有没有变"。

| 档 | 结果 | ELF | 为什么跑它 |
| --- | --- | --- | --- |
| 默认 | 108/108 | `9f1e11878d00` | `smp` 的 `hlt`/`cli` 在 AP 引导路径上 |
| `--features handles` | 166/166 | `e81751027e4a` | 覆盖面最大的一档 |
| `--features irq-affinity-probe` | 109/109 | `e64324fc5881` | `apic` 的 `sti`/`cli` 就是这片改的 |
| `--features fbcon-live` | 181/182 | `0b83edba1fcc` | 唯一的 FAIL 是 `t_kbd_inject`，与第十八～二十片同一条 |

三条要看的读数，都在默认档：

- `t_ap_boot_abi -> ok`——`PerCpu` 装 `ApBoot` 的布局没变（本片没碰它，但 `smp` 改了 4 行，要确认没顺手碰坏）；
- `smp: ap_stages=[2, 2, 2, 0]`——三个 AP 都起来了。这个数字是 `apic::open_cpu_window` /
  `close_cpu_window` 的调用点走的路径，也就是说 `instructions::sti()` / `cli()`
  在**真实的 AP 上下文**里跑过，不只是被编译过；
- `t_if_belongs_to_cpu -> ok`——这条判据专门查"`CPU_IF` 记录的中断开关状态和真实
  `EFLAGS.IF` 是否一致"。`CPU_IF` 是 `apic` 里跟着 `sti`/`cli` 一起更新的平行数组，
  改动最可能在这里错位（比如开了中断却忘了置 `CPU_IF[slot]`）。

`fbcon-live` 的 `t_kbd_inject` 依旧是既有问题（宿主 `sendkey` 注入通路收不到按键），
本片既没有让它变好也没有让它变坏：FAIL 的位置、`stats` 九元组、`窗口内没收到按键`
的措辞与前几片一字不差。

对账：**775 → 768**、U1 159 → 155、U4 123 → 120。内核 src 454 → 447（产品 391 → 384）。
`apic` 9 → 2、`smp` 11 → 7、`instructions` 0 → 4（新增）。

**第二十二片 `boot/limine`（768 → 760）：改的是启动路径，所以档位要挑**

`boot/limine` 的每一行都在"内核还没起来"的时候跑。编译通过在这里几乎没有说服力
——`response()` 和 `memmap_slice()` 要是返回值错了，串口上只会少几行日志，或者整个
系统不进 ktest。所以四档的选择是按**那条路径在哪个 feature 下才会被执行**来的：

| 档 | 结果 | ELF | 覆盖的是哪条路 |
| --- | --- | --- | --- |
| 默认 | 108/108 | `ec40a74841aa` | `memmap_slice`（memmap 表）、`response`（所有请求项）、`read_mp` 的 cpus 表 |
| `--features handles` | 166/166 | `8250bf559f45` | 同上，KTEST 面最大 |
| `--features fbcon-live` | 181/182 | `0fb528e3676c` | `framebuffer()` 的两处并一处 |
| `--features s2-initrd` | 198/198 | `909be0fe16a2` | `read_initrd` 的 modules 表 + `path_is_initrd` |

默认档有三条读数直接对着改动：

```
limine: negotiated base revision = 5
memmap entries = 39
bootloader = Limine
limine: mp present cpus=4 bsp_lapic=0 x2apic=false all_goto_null=true ids=[0, 1, 2, 3]
```

- `memmap entries = 39` —— `memmap_slice` 返回的 slice 长度非 0 且与协议一致。
  这是本片最该盯的一行：函数里新加的 `n == 0 → 空切片` 兜底如果判错，这里会是 0。
- `bootloader = Limine` —— `collect()` 里那段"限 32 字节 + 只认 ASCII 可打印"的
  扫描仍然读到非空字符串。它走的就是 `response<T>()` 的返回值。
- `mp present cpus=4 … all_goto_null=true` —— `read_mp` 的 cpus 表读全了 4 个 CPU，
  且每个 `goto_address` 都是 0（本片没动那两处，但要确认没被 `memmap_slice` 的
  改动带坏——它们共用 `collect()` 的返回值）。

`fbcon-live` 的 `fb: 几何 宽=1280 高=800 步长=5120 bpp=3` 说明 `(*base).as_ref()`
那一次解引用拿到的 `Framebuffer` 字段全对；`s2-initrd` 的
`root=ro entries=6 init_size=161592 init_sha=b6be0747323c43ea` 说明 modules 表遍历
与 basename 判定都没变（`init_sha` 与上一片一字不差）。

`fbcon-live` 的唯一 FAIL 仍是 `t_kbd_inject`，与第十八～二十一片同一条。

对账：**768 → 760**、U2 203 → 195。内核 src 447 → 439（产品 384 → 376）。
`boot/limine` 19 → 11（U3 那 4 处未动）。

**第二十三片（760 → 754）：两个改动各在一个 feature 后面**

`capture` 只在 `kdump` 下编，`initramfs` 的挂载只在 `s2-initrd` 下有镜像可挂。
默认档这两条路都不会被执行，所以四档是按 feature 挑的，不是按覆盖面挑的：

| 档 | 结果 | ELF | 覆盖的是哪条路 |
| --- | --- | --- | --- |
| 默认 | 108/108 | `c9a180fcb6b5` | 两处都不在这条路上（对照组） |
| `--features kdump` | 109/109 | `d8da397434f9` | `capture` 的 4 处 `cli`/`cli_hlt` |
| `--features s2-initrd` | 198/198 | `517cb01789d1` | `initramfs` 的 `Once` 挂载与 `root()` |
| `--features handles` | 166/166 | `8ba7603f2243` | ktest 面最大 |

`kdump` 档的三条读数：

```
kdump: capture reserved phys=0x1a000000 bytes=8388608 payload=82000
kdump: capture AHCI ready abar=0x81084000 port=1 dma=0x1a7c0000 bytes=262144
t_ahci_capture_quarantine -> ok
```

第一条说明 `capture::init` 走完了 `static_phys` + `map_capture` + HHDM 拷贝；
第二条说明第二内核起来了、找到了 AHCI；第三条说明捕获路径的隔离判据仍然成立。
`enter_capture` 与 `aurora_capture_main` 里那 4 处 `cli` 都是在这条路上执行的
——**如果 `instructions::cli()` 与原来的 `asm!("cli")` 有任何差别，这里会是 park 超时
或者三核不同步，不会是"少一条日志"**。

`s2-initrd` 档的 `root=ro entries=6 init_size=161592 init_sha=b6be0747323c43ea`
说明 `ROOT.get()` 拿到的还是同一份镜像（sha 与第二十二片一字不差）。

对账：**760 → 754**、U1 155 → 151、U2 195 → 193。内核 src 439 → 433（产品 376 → 370）。

**第二十四片（754 → 749）：改动在每一次 tick 上**

这一片的两个改动都不藏在某个 feature 后面——`arch/hooks` 是每一次 tick、每一次 syscall、
每一个抢占点都要过的一张表；`fs_open::port()` 在每次解析 `/` 下的路径时都读。
所以档位不是按 feature 挑的，而是按"哪些用例真的走这两条路"挑的，另加档确认别处没走坏：

| 档 | 结果 | ELF | 覆盖的是哪条路 |
| --- | --- | --- | --- |
| 默认 | 108/108 | `18828baf580e` | `arch/hooks` 的全部字段（tick/syscall/trap 每档都过） |
| `--features handles` | 166/166 | `89354f367c14` | ktest 面最宽的一组 |
| `--features fs-open` | 198/198 | `fa57c6b4c044` | `port()`/`set_port()` 的真实挂载与多级路径 |
| `--features kdump` | 109/109 | `3fbb3290b3ab` | `current_id_snapshot`——崩溃路径专用的那个字段 |
| `--features s2-initrd` | 198/198 | `15b858ba60d4` | 另一条 `port()` 路径 |

`fs-open` 档的 `readback: clusters=66000 ... 长名='AuroraLongDocument.txt' lfn=2条 校验和=0x8d`
与 `s2-initrd` 的 `root=ro entries=6 init_size=161592 init_sha=b6be0747323c43ea`
都和上一片一字不差。`kdump` 档的 `capture reserved`/`capture AHCI ready` 两条照旧，
说明钩子表在崩溃路径上仍然取得到实现——`Once` 的 `Acquire` 读在那条路上不该有可见差别，
而"不该有"是靠这五档跑出来的，不是靠读代码读出来的。

对账：**754 → 749**、U2 193 → 191、U4 120 → 117。内核 src 433 → 428（产品 370 → 365）。

**第二十五片（749 → 744）：两条路都在每一次分配和每一次启动上**

`dealloc` 是所有 `Vec`/`String` 的归还路径，`MP_SNAP` 是 AP 启动的前提。所以这一片不挑档，
五个档全跑：

| 档 | 结果 | ELF | 覆盖的是哪条路 |
| --- | --- | --- | --- |
| 默认 | 108/108 | `901f737dae31` | `dealloc` 的全部调用者 + AP 启动（默认档就起 4 个核） |
| `--features handles` | 166/166 | `a2d3535a650f` | ktest 面最宽的一组 |
| `--features fs-open` | 198/198 | `8b543f008276` | FAT32 多级路径上的分配与归还是最密集的 |
| `--features s2-initrd` | 198/198 | `8d046047818d` | `limine: mp present cpus=4` + initrd 镜像 |
| `--features kdump` | 109/109 | `029e5206a949` | 崩溃路径 |

`ktests/memory/heap` 的两条用例改成经 `AuroraGlobal.dealloc` 归还，实测输出与上一片逐字一致：
`heap reuse: reused=true window_used 1024 -> 1024`、
`heap slots: 120 held, window used=131712 mapped=135168`。第二条尤其值得看——它就是把
120 个槽位全部归还的那条路，正是新合并进来的代码。

`s2-initrd` 档的 `limine: mp present cpus=4 bsp_lapic=0 x2apic=false all_goto_null=true
ids=[0, 1, 2, 3]` 说明 `MP_SNAP` 存进了 `Once`；默认档的 `t_ap_boot_abi` 走通说明它读得出来
（`smp.rs:235` 是 `mp_snapshot()` 的唯一产品调用点）。

对账：**749 → 744**、U2 191 → 189、U4 117 → 114。内核 src 428 → 423（产品 365 → 360）。

**第二十六片（744 → 738）：档位从五档加到七档，因为两处新代码在 feature 后面**

`Scratch` 本身是纯类型，任何档都会编进去；但两处迁移的现场是门控的：
`t_sig_package` 只在 `sig-check` 下存在，TUF 区读盘只在 `tuf-chain-gate` 下走。
这两档必须单列，否则"编译通过"会被误当成"跑过了"。

| 档 | 结果 | ELF | 覆盖的是哪条路 |
| --- | --- | --- | --- |
| 默认 | 108/108 | `a620a89680a3` | `t_elf_load_run`（`ELF_BUF` 的真实借用）+ 无签名的启动路径 |
| `--features handles` | 166/166 | `37b8badef5c1` | ktest 面最宽的一组 |
| `--features fs-open` | 198/198 | `b44ccdd1d48e` | FAT32 多级路径 |
| `--features s2-initrd` | 198/198 | `b4ef96a66f5f` | `limine: mp present cpus=4` |
| `--features kdump` | 109/109 | `b97cfb9176ce` | 崩溃路径 |
| `--features sig-check` | 110/110 | `8b412f081ea3` | **`t_sig_package`：十二条篡改全在 `PKG_BUF.with` 闭包里** |
| `--features tuf-chain-gate` | 108/108 | `1ca1044de128` | **`verify_region`：在 `with` 的闭包里读 25 次盘** |

`sig-check` 档最值得看的是它**没有变化**：那条用例原来靠 `unsafe { &mut *PKG_BUF.0.get() }`
拿缓冲，现在靠 `with`，十二条篡改与十二条判据的措辞一字未改，结果仍是 `passed`。
`tuf-chain-gate` 档同理——`verify_tuf_chain` 的 `TufError::Busy` 分支没被触发过，
因为"同一时刻只有一个借用者"这条现在由 CAS 保证，而不是由调用顺序保证。

七个产品 ELF 全部与上一片不同，这是预期的：`Scratch` 是第一次进入编译单元的
静态值来源，`update_gate` 与两份 ktest 的源码文本也进了 debug info。夹具侧一个字节没动
——`check-rw-manifest` / `check-pkg-manifest` 两道核的就是那 16 个 ELF 的 sha，
它们与其余 54 道一起在改动后全绿。

对账：**744 → 738**、U2 189 → 190、U4 114 → 107。内核 src 423 → 417（产品 360 → 358）。

**第二十六片的宿主证据：`crates/host-scratch` 的 8 条，两个 runner 各一遍**

这一片没有新增内核判据，新增的是**宿主侧**证据——所以它不进 ktest 表，进 `cargo test` 与 miri：

| runner | 结果 | 说明 |
| --- | --- | --- |
| `cargo test -p host-scratch` | 8/8 | 宿主真线程，覆盖重入、并发不重叠、交接可见性 |
| `cargo +nightly miri test -p host-scratch` | 8/8（1.86s） | `-Zmiri-strict-provenance`，与 `host-once` 同参数 |

**负样本一次**：把 `kernel/src/scratch.rs` 里 CAS 的 `Acquire` 改成 `Relaxed`（`store` 的
`Release` 保持不动），miri 报 `Data race detected between (1) non-atomic write on thread
`unnamed-16` and (2) retag write of type `u64` on thread
`reader_sees_payload_written_by_another_thread``，其余 7 条仍全绿。改回后 8/8 恢复。

**顺带修了两处既有漏**（都是"跑了但没进基线"这一形状，与 ADR-390/ADR-435 同型）：

- `host-percpu` 的 9 条用例一直在跑，但从没进 `.github/workflows/s1.yml` 的两条命令行
  （`cargo test` 那组与 `miri` 那组）。补上。
- `crates.toml` 与 `gen_baseline_snapshot.py` 的 `PACKAGES` 都登记了新 crate；
  `docs/BASELINE.md` 的 `host_tests` 1259 → 1267，`baseline-snapshot.json` 重生成
  （tests=1267 fuzz=6 checks=56）。

**第二十七片（738 → 732）：六档，因为三张表的分工不同**

`PtrArray` 触到的三条路在启动的不同阶段各走一次，没有任何一档能把三条都覆盖：

| 档 | 结果 | ELF | 覆盖的是哪条路 |
| --- | --- | --- | --- |
| 默认 | 108/108 | `878191b3861e` | `read_mp`：`limine: mp present cpus=4 ... ids=[0, 1, 2, 3]` |
| `--features handles` | 166/166 | `4af6ace2afc3` | ktest 面最宽的一组 |
| `--features fs-open` | 198/198 | `c1fca0836211` | FAT32 多级路径 |
| `--features s2-initrd` | 198/198 | `28e32b816285` | **modules 表**：`init_size=161592 init_sha=b6be0747323c43ea` |
| `--features kdump` | 109/109 | `2b0ec02a9d36` | 崩溃路径 |
| `--features framebuffer` | 177/177 | `59f766d1466b` | **framebuffers 表**：`fb: 几何 宽=1280 高=800 步长=5120 bpp=3` |

三条实证值得单列，因为它们分别盯住 `PtrArray` 的一个前提：

- `ids=[0, 1, 2, 3]` 与 `all_goto_null=true`：`read_mp` 改完之后，"数组里有空指针"这件事
  变成了 `seen != count` 的**计数对账**，而不再是逐个 `is_null()` 分支。四个 LAPIC id 全部
  读出来、且 `all_goto_null` 仍为 true，说明计数对账与原来的分支等价。
- `init_sha=b6be0747323c43ea` 与第二十五、二十六片**一字不差**：`path_is_initrd` 一个字没改
  （它是本片唯一"看着像但不能合"的那处），modules 表换 `PtrArray` 之后读到的还是同一份包。
- `fb: 几何 宽=1280 高=800 步长=5120 bpp=3`：`framebuffers` 表从 `(*base).as_ref()` 换成
  `fbs.get(0)` 之后几何不变。这一处原来有两个分支（`is_null()` 早退 + `as_ref()` 的 `None`），
  现在只剩 `get(0)` 的 `None`——**两条失败路合成一条，而结果没变**。

对账：**738 → 732**、U2 190 → 186、U3 4 → 2。内核 src 417 → 411（产品 358 → 352）。

**第二十八片（732 → 730）：三档，且要说清这三档证明了什么**

`sync` 那两处 `asm!` 不是同一时刻被调用的：

* `close_window_raw` 在每次 `OpenSpinLock` 的 CAS 成功之后都走——**每次开锁一条**，
  默认档跑一遍就经过上百次；
* `open_window_raw` 只在**真正发生自旋**（竞争或被抢占）时才走。它在单 BSP 的启动路径上
  未必触发，所以"三档全 PASS"**不能**说明这条指令被走通过。

这一点必须写清楚，因为本片改的是**同一条指令的同一个 `asm!`**——`instructions::sti()`
体内就是 `asm!("sti", options(nomem, nostack))`，与改前的字节完全一致（编译后指令序列相同）。
所以严格的结论是：

> 这三档证明的是"挪位置没有改变行为、没有引入新的编译期/链接期问题"，
> **不是**"`open_window_raw` 那条路被覆盖到了"。后者需要一次真实的锁竞争，
> 现有的 ktest 面里没有专门构造它的用例。

| 档 | 结果 | ELF | 覆盖的是哪条路 |
| --- | --- | --- | --- |
| 默认 | 108/108 | `443879e9bb81` | `close_window_raw`（每次开锁）+ 启动全路径 |
| `--features handles` | 166/166 | `9a23eefc287d` | ktest 面最宽的一组，含大量短临界区 |
| `--features framebuffer` | 177/177 | `1938c57c9908` | 显示路径：`fb: 几何 宽=1280 高=800 步长=5120 bpp=3` 与片 27 一致 |

三条 ELF 摘要与第二十七片**都不同**（`878191b3861e` / `4af6ace2afc3` / `59f766d1466b`），
这一点是预期的：`instructions` 换了模块路径，符号名与 debug info 跟着变，
即使生成的机器指令序列一模一样。`check-rw-manifest` 与 `check-pkg-manifest` 全绿，
说明**夹具 ELF 没有变**——变的只是内核自身。

对账：**732 → 730**、U1 151 → 149。内核 src 411 → 409（产品 352 → 350）。

**第二十九片（730 → 727）：这一片有一件所有档位共享的证据，以及一次必须记下来的崩溃**

端口 I/O 与前面各片不同：它不是"某条路径上的一个类型"，而是**所有路径都要经过的一层**。
串口写、PCI 的 CAM 回退、ACPI 的 PM1_CNT、键盘的 0x60/0x64——任何一处端口号或位宽写错，
最先坏的是日志本身。所以本片有一条**不需要额外用例**的验证：

> 只要有任何一档打印出了 ktest 汇总行，`port::out8` 这条最窄的路就是对的。
> 如果它写错了，那一档连一行 `ktests: total=` 都到不了。

| 档 | 结果 | 覆盖的是哪些端口消费者 |
| --- | --- | --- |
| 默认 | 108/108 | 串口（`out8`/`in8`，全程）+ ACPI（`out16`/PM1_CNT）+ 键盘 |
| `--features handles` | 166/166 | 同上 + ktest 面最宽的一组 |
| `--features framebuffer` | 177/177（**第三次才拿到**，见下） | 同上 + 显示路径；`fb: 几何 宽=1280 高=800 步长=5120 bpp=3` 与片 27 一致 |

`bus/pci` 的 CAM 回退（`outl`/`inl`）在 QEMU 上走的是 ECAM 而非 CAM，所以这一档
**不覆盖**它——与第二十七片 `open_window_raw` 同一类诚实边界：32 位端口那两条只被编译过，
没有被执行过。

**那次崩溃必须单独写。**

`--features framebuffer` 第一跑 `判定=EXCEPTION qemu_rc=39`，日志末尾是：

```text
[warn] va: 保留 0x100100000(+8192B) 第 1 页仍已映射，不放手（本次来自 0x100101000）
[fatal] unexpected vector=8 err=0x0 rip=0xffffffff800c0fb2
[cpu] vec=8 err=0x0 rip=... cs=0x8 rflags=0x86 rsp=0xffff80003084ac90 ss=0x10
[cpu] cr2=0xffff80003084ac88 ... rsp0=0xffff800030858ff0 ... pf_stale_hits=0
```

把 `rip` 对着同一份 ELF 的符号表查出来，落在 **`time::timer::on_tick + 0x12`**——
函数序言附近，也就是某条 `push` 上。`cr2` 比 `rsp` 小 8，`vec=8` 是 double fault：
一次取指/入栈缺页在中断上下文里没能补上。`cr2` 与 `rsp0` 之间差 `0xE368`（58,216 字节），
说明栈的**中间**某一页不可用，而不是越过了栈底。

**这是不是本片引入的？三条证据说不是，但也说不能排除"被本片暴露"**：

1. 崩溃点 `on_tick` 里没有任何端口 I/O——本片改的是 `bus/hw` 与 `diag/serial` 的实现位置，
   两者都不在定时器路径上。
2. **同一份 ELF**（`537045a8469c`）随后两跑都是 177/177 PASS（`run-26376`、`run-26377`）。
   非确定性 ⇒ 不是编译产物里的确定性错误。
3. 但代码布局确实变了（`port` 让 `hw`/`serial` 各多一层 `#[inline]` 薄壳，模块路径也变了），
   所以"本片让 `on_tick` 的栈帧位置挪动、把一个既有边界顶破"这条**排除不掉**。

按纪律，这是一条**新观察，不是本片修的**：滚进 §7 未决，需要单独一片去查
"中断上下文里内核栈缺页为什么没被兜住"。它比本片任何一处收拢都重要——
`vec=8` 意味着一次崩溃现场什么都没留下（`crash: 摘要写不进盘 Io(Ctx(WrongContext))`）。

对账：**730 → 727**、U1 149 → 146。内核 src 409 → 406（产品 350 → 347）。
`diag/serial.rs` 进入 `[forbid]` 清单（第 12 项）。

**第三十片（727 → 729）：量测，不是收拢——栈水位哨兵**

这是二十九片以来**唯一一次把 unsafe 数字往上记**的一片，所以理由要写在前头：上一片把
`--features framebuffer` 的 `#DF(8)` 定位到「16 KiB 任务栈被用到 58,232 字节」，但那个
数字是从 `cr2` 反推的**最后一次**踩穿量，回答不了「平时够不够」。`STACK_PAGES = 4` 该不该动、
动了会碰坏哪条判据（`sched/mod.rs:54-56` 说会），都得先有一个**每跑都能读**的数才谈得上。

做法只有两处，都在 `sched/mod.rs`：

1. `spawn_inner` 在 `mm::map` 之后、**写首次运行帧之前**，把 `[map_lo, stack_hi)` 填成 `0xA5`；
2. `release_owned_checked` 在 `drop(bag)`（= 撤映射）之前，从低往高找第一个不等于 `0xA5` 的
   字节，`stack_hi − 它` 就是这条栈历史上最深的一次用量。

由此得到一条比"精确水位"更要紧的判据：**扫到 `used == cap` 就是栈满**，也就是已经溢出，
崩不崩只看下面还有没有洞。另外只在用掉七成以上时打一行 `stack: task=N used=X/Y (Z%)`，
其余静默（串口吞吐本身是要盯的量，理由同 `SPAWN_TRACE`）；`stack_watermarks()` 给出
`(最近, 最高, 最高那次的任务 id, 全满次数, 样本数)`。

三档读数（2026-12-14，同一份代码、同一次验证）：

| 档 | 判定 | 打到 75% 的栈 | 其中 100%（用光） |
|---|---|---|---|
| 默认 | 108/108 | 3 | 3（task 2 / 9 / 10）|
| handles | 166/166 | 2 | 1（task 35）|
| framebuffer | 177/177 | 1 | 0（task 9，87%）|

**这张表是本片唯一的结论，也是它值得 +2 的全部理由**：默认档三条栈**把 16 KiB 一字节不剩
地吃光**，三个用例照样 PASS。也就是「栈不够」不是 framebuffer 档的特例，而是**一直在发生的
常态**——下面那九页恰好是可写的邻居，所以没人发现。framebuffer 档三跑一崩，是这条常态
第一次撞到洞。

能定位到人的三处：task 9 出现在 `t_user_roundtrip`（ring3 陷入那条链）、task 10 出现在
`t_auicalc`（用户程序）、task 2 在 `copy` 那组用例里。前两者与 `sched/mod.rs:49-52` 记的
`fs-open` 档 16,760 字节是**同一条链**——那条注释当时只盯了 `fs-open` 档，而默认档其实一样满。

顺带纠正上一片的一个方向：framebuffer 档这次 177/177 全过、最深的栈只有 87%，比默认档还松。
把它记成「framebuffer 特有」是反的——**framebuffer 档的 VA 布局只是让那条早已溢出的栈更容易
撞到洞**，溢出本身与 feature 无关。

记账：**+2**（`sched/mod` U2 8 → 10，total 727 → 729，内核 src 406 → 408，产品 347 → 349）。
**`STACK_PAGES` 定稿后这两处连同哨兵一起删**，欠账记在 §7 第 −1 条。

> **追记（同日，见第三十一片）**：上面那张表里的三条 `100%` 是**量具假象**，不是事实。
> `stack_fill` 只加在 `spawn_inner`，用户任务走的 `spawn_user_inner` 没有填哨兵，
> 于是那条栈里全是旧内容，`stack_used` 从 `lo` 读到的第一个字节必然不是 `0xA5` ⇒ `used == cap`。
> 量具补全后的真实读数在第三十一片。

**第三十一片（727 → 729，不给数字加账）：校准量具，`STACK_PAGES` 4 → 8**

先把上一片的错写在最前面。`stack_fill` 当时只加在 `spawn_inner` 里，而用户态任务走的是
另一条 `spawn_user_inner`（它的 `kstack_lo` 在 2352 行附近自己赋 `map_lo`），那条路径**没有
填哨兵**。于是用户任务的栈里是上一轮留下的内容，`stack_used` 从 `lo` 起找第一个非 `0xA5`
字节，几乎必然在 `i = 0` 命中 ⇒ `used == cap`。**「三条栈把 16 KiB 用光」不是事实，是量具的
盲区**——这也正是为什么 8 页时读数会"正好"变成 32768/32768、16 页时又"正好"变成
65536/65536：cap 变了，假读数跟着变。

补全两条路径、把阈值临时放到 `used > 0` 重跑，4 页栈的真实读数（样本 46 / 143 / 143 条）：

| 档 | 样本 | 最深一条 | 占比 |
|---|---|---|---|
| 默认 | 46 | 8,872 / 16,384 | 54.2% |
| handles | 143 | **15,032 / 16,384** | **91.7%** |
| framebuffer | 143 | 14,320 / 16,384 | 87.4% |

结论有两层：

1. **4 页不是"用光"，是"只剩 8.3% 余量"**——1,352 字节。对一条会随 feature、随调用链深浅
   变化的栈来说，这个余量太薄，足以解释 `--features framebuffer` 的三跑一崩：任何一条路径
   多压几帧就踩穿 guard。`cr2` 比 `stack_hi` 低 58 KiB 那件事仍然不解释（见 §7 第 −1 条），
   但"为什么会开始踩"有了答案。
2. 于是 `STACK_PAGES` 4 → 8（32 KiB），同时**作废 `USER_KSTACK_PAGES` 注释里那条
   「不能把 `STACK_PAGES` 整体改成 8」**：实测 `t_q2_workload_slots` 的回基线照样成立
   （`free105620->105620 va21->21`，7 条全成功、收尸 4、回滚 0），BACKLOG §335 那条
   「改成 8 会少一格」的读数没有再现。

8 页三档复跑：默认 108/108、handles 166/166、framebuffer 177/177，且**没有一条栈打到
75%**（阈值位保留在 75%，全量读数只在量测时临时调低）。

这一片真正的产出是**先修量具再下结论**：若按第三十片那张表直接把 `STACK_PAGES` 提到 16，
会白花四倍物理页，而真实峰值从未超过 15 KiB。unsafe 账不动（`+2` 仍是第三十片那两处）。

### 第三十二片：用例级栈量具（`stack_case_mark`，729 → 731）

**这一片不减 unsafe，涨 2 处，是纯量具。** 起因是上一片留下的一个误判。

§5 第三十一片那张表把 `handles` 档的 **15,032 / 16,384（91.7%）** 记成"4 页栈的真实峰值"，
并据此把 `STACK_PAGES` 从 4 提到 8。但那条读数的**归属**是错的：它来自
`release_owned_checked`，而那个函数量的是**任务从建栈到收尸**的最深一次写入。
`t_syncprobe` 收尾时报 15,032，可它的函数体只有 45 行、最大局部变量是 `[u64; 16]`
（128 字节）—— 那 15 KB 不是它用的，是它之前跑过的某个用例留下的。

**做法**：`sched::stack_case_mark(cpu)`，在 `main` 的 ktest `checkpoint` 里调，位置
**必须在 `finish_sweep()` 之前**（sweep 自己要走很深一段，排在它后面会把 sweep 的栈
算进这条用例）。它做两件事：读一次"最深到哪"，再把**空档**（`[lo, rsp-512)`）重填哨兵。
重填之后，下一个用例读到的就是它自己的深度，而不是从建栈那一刻起的累计。

只填 `rsp - 512` 以下：`rsp` 以上是正在用的帧，写它当场就炸。这条缝也修正了
`STACK_SENTINEL` 那段注释里"运行期间一个字节都不碰"的说法 —— 现在只在确定的空档里碰。

**两个坑，都是实测打回来的**：

1. 第一版跑出 `t_copy_user 65536/65536 = 100%`。boot 任务用的是 **64 KiB 启动栈**，
   它从来没被 `stack_fill` 填过，`stack_used` 在 `lo` 处就撞到旧数据 ⇒ `used == cap`。
   加了一条**基线判据**：低端 64 字节全是 `0xA5` 才算有基线，没有就先建、这一次报 None。
   这和片 30 那个"用户任务没填哨兵 ⇒ 100%"是同一个坑的第二次出现 —— **量具自己也需要判据**。
2. 第一版在 `stack_case_mark` 里调 `crate::arch::x86_64::cpu::self_slot()`，
   `check-module-interfaces` 立刻报 `环内边 sched->arch 站点数 555 > 登记 552`。
   改成 `cpu` 入参、由 `main` 侧取 —— 那条边不受棘轮管。

**读数（默认档，108/108 全过）**：

| 用例 | used / cap | 占比 |
|---|---|---|
| `t_task_exit` | 42,112 / 65,536 | 64.3% |
| `t_demand_zero` | 38,856 / 65,536 | 59.3% |
| `t_user_pointer_checks` | 30,960 / 65,536 | 47.2% |
| `t_elf_load_run` | 30,912 / 65,536 | 47.2% |
| `t_auicalc_executes` | 30,160 / 65,536 | 46.0% |
| `t_syscall_fastpath` | 29,848 / 65,536 | 45.5% |
| （最小那条） | 13,512 / 65,536 | 20.6% |

72 条用例读到了数；其余在同一轮里第一次调用，只建基线、报 None。

另外两档（`handles` 166/166、`framebuffer` 177/177）复跑同一天同一量具：最深仍是
`t_task_exit`，**39,440 / 65,536**，三档差在 3 KB 以内 —— 说明 42 KB 那条不是默认档的
偶然，而是这条调用链的稳定深度。

**三条结论**：

1. **ktest 全部跑在 boot 任务的 64 KiB 栈上，不是 32 KiB 的产品栈。** 所以上一片把
   15,032 当成"产品路径的栈压力"是误判 —— 它连产品栈都没碰过。
2. **任务级读数这一跑是 0 条**（阈值 75%，没有任何任务触发）。也就是说**没有一条产品栈
   压过 24 KiB** ⇒ `STACK_PAGES = 8`（32 KiB）有实证余量，不是拍的。
3. **但 `t_task_exit` 到 42 KB 这件事要记住**：它走的是 mm/sched 的产品代码，只是碰巧
   站在 boot 的 64 KiB 栈上。哪天这些用例被搬进产品任务去跑，32 KiB 会当场溢出。
   这条写在这里，是给"把 ktest 挪进产品任务"这个未来动作留的闸。

### 第三十三片：`#DF` 认栈溢出，以及 42 KB 到底是谁吃的（731 → 733）

两件事，一件是**判据**，一件是**量具**。都按主流形状做，都不是新机制。

#### 一、`#DF` 里认栈溢出（Linux `exc_double_fault` 的第一条判断）

第三十二片量出 `t_task_exit` 42 KB 之后，遗留的问题是：真踩穿栈的时候，
串口上留下的是什么？答案是 `unexpected vector=8 err=0x0 rip=...`——
**分不出"栈溢出"和"别的原因导致的二次故障"**。而这两件事的处置完全不同。

Linux 的 `DEFINE_IDTENTRY_DF` 进来第一件事就是判这个：
`!user_mode(regs) && regs->sp < task_stack_page(tsk)` ⇒ 报 `kernel stack overflow`。
本片照抄这个形状，只换数据的来源：

- **快照**：`trap.rs` 加两个 `AtomicU64` 数组 `KSTACK_LO` / `KSTACK_HI`，
  `set_kstack_range(slot, lo, hi)` 写、`kstack_range_of(slot)` 读。
  **一处 unsafe 都没加** —— 全部是原子量，形状照抄同一文件里既有的
  `EX_GUARD/EX_LO/EX_HI`（例外是它们服务 `#DF` 栈，这两个服务"当前任务的栈"）。
- **写入点**：`sched` 的唯一换人点（`preempt_point` 里写 `TSS.rsp0` 那一段）。
  **必须在锁内**，与 `kstack_lo/hi` 的其余写入同源；出了锁就分不清这一份属于换入前
  还是换入后的任务。
- **判据**：`!from_user(frame) && lo != 0 && frame.rsp < lo`。
  三个条件缺一不可：`from_user` 是因为 ring3→ring0 换栈之前出事时 `frame.rsp`
  是**用户栈**，天然低于内核栈底，只看 rsp 会把每一次用户态故障都误报成内核栈溢出；
  `lo != 0` 是因为这个槽位可能还没换过人（那时应该"不知道"，不是"溢出"）。

日志出口**只留一个** `serial::line`：`arch -> diagnostics` 是一条有棘轮的环内边，
为了让两种判定各占一行而多写一次调用，就要在 module-interfaces 上多认站点。
判定在参数里选，出口一个：

```
kernel stack overflow rip=... err=... cr2=... rsp=... 栈=... .. ... 低于栈底=N
unexpected #DF        rip=... err=... cr2=... rsp=... 栈=... .. ... 低于栈底=0
```

这一条仍然让 `arch->diagnostics` 从 19 涨到 20 —— 值。说清理由再涨，
比"为了账好看把判据挤进别的日志"强。

#### 二、42 KB 的诊断：`t_task_exit` 自己只吃 4.7 KB

三个新量具（都在 `sched`，共用一次 `mov {}, rsp`）：

| 函数 | 回答什么 |
|---|---|
| `stack_depth(cpu)` | **此刻** rsp 距栈底多少 |
| `stack_case_low(cpu)` | 到**此刻为止**这一轮踩到的最低点（不重填哨兵） |
| `stack_where(cpu)` | `(rsp, 栈底)` 的原值 —— 当"差多少"不可信时，只有绝对值能判 |

`stack_case_low` 是关键：探针只能打在调用的前后，打不进中间。
`现在` 与 `到此最深` 的差，才是"刚刚返回的那一段在内部又往下挖了多少"。

**读数（默认档，108/108）**，`t_task_exit` 内部八个点：

| 点 | 现在 | 到此最深 | 这一段 |
|---|---|---|---|
| `entry` | 32,712 | 32,992 | 进入时已经在 32,712 |
| `tramp` | 32,712 | 33,128 | +136（落脚页） |
| `load1` | 32,712 | **38,400** | **+5,272（第一次 `user::load`）** |
| `spawn1` | 32,600 | 38,400 | 0（`spawn_user` 反而浅了 112） |
| `wait1` | 32,600 | 38,400 | 0 |
| `term1` | 32,600 | **41,400** | **+3,000（`terminate_task`）** |
| `reload1` | 32,600 | 41,400 | 0 |
| `end` | 32,600 | **42,160** | **+760（收尾）** |

**所以 42,160 的构成是：32,712（进来时就在）+ 5,272 + 3,000 + 760。**
`t_task_exit` 自己的帧在 ELF 里是 **4,745 字节**（符号 size）—— 它本身不是问题。

**那 32,712 是什么？** 把 `mm: switching` 那行读出来就对上了：

```
stack_top = 0xffffffff81197010  ⇒  boot_stack = 0xffffffff81187020 .. 0xffffffff81197020
run_ktests_and_finish 入口 rsp = 0xffffffff81193f18   距栈顶 12,552
t_task_exit  entry   rsp = 0xffffffff8118efd8   距栈顶 32,824
```

两点结论：

1. **`boot_stack` 确实是 64 KiB，`after_switch` 确实从它顶部开始跑**（`mm_relocate`
   就一句 `mov rsp, rsi`）。所以这些读数是真值，不是栈底记错。
2. **`t_task_exit` 跑在 64 KiB 的启动栈上，不是 32 KiB 的产品栈** —— 第三十二片
   的那条判断在这一片被独立复算了一遍，结论不变。

**一处没有归因的数**：`run_ktests_and_finish` 入口距栈底 52,984，`t_task_exit`
入口 32,712，差 **20,272**。而这两个函数的帧分别是 4,096 与 4,745（ELF 符号 size），
`run_all` 只有 30 行。**中间那 11,000 多字节没有找到持有者**，`after_switch` 只有
68 字节代码、`push rbp` 之后再无 `sub rsp`。记在这里备查，不猜；下一片若继续追，
从 `run_all` 的 `for t in tests` 这条迭代路径和 `serial::line` 的内部缓冲下手。

#### 三、记账：第三次上升

| 项 | 前 | 后 | 理由 |
|---|---|---|---|
| `sched/mod` U1 | 5 | 7 | `stack_depth` / `stack_where` 各一次 `mov {}, rsp` |
| `total` | 731 | 733 | 同上 |
| `sched->arch` 环内边 | 552 | 553 | 换人点必须调 `trap::set_kstack_range`；没有第二处能放 |
| `arch->diagnostics` 环内边 | 19 | 20 | `#DF` 那一条独立日志（见上） |

**`#DF` 认栈溢出那半边零 unsafe** —— 快照全用 `AtomicU64`。这一片之所以涨两处，
涨的全是"量具读栈指针"，不是"判据"。

#### 四、这一片**没有**做的事

`boot_stack` 是 `.bss` 里的 `[u8; 64 * 1024]`，`guarded: false` —— **它下面没有
guard page**。踩穿它会静默踩进相邻静态量，而不是触发 `#PF`。给启动栈也配上 guard
（换到 `alloc_va_range` + `map` 出来的一条带 guard 的栈）是"和产品栈同等保护"的
正解，但它是**改启动路径**、不是机械收拢，需要单独一片。`#DF` 认栈溢出这一片
只能保证"踩穿之后能认出来"，不能保证"踩穿时立刻停"。

### 第三十四片：给启动栈配 guard page（733 → 735）

第三十三片 §5 第四节留了一条「没做的事」：`boot_stack` 是 `.bss` 里一条
`[u8; 64 * 1024]`、`guarded: false`，**下面没有 guard page**，踩穿会静默踩进相邻静态量。
本片把它补上。这也是整条栈线上最后一块「量出来了但没拦住」的缺口。

#### 一、为什么不是在 `take_over` 里换

最省事的做法是改 `take_over` 那句 `stack_top`，让它指向一条新分配、带 guard 的栈。
**做不到**：那一刻 `st.ready` 还是 false、空闲帧表还没建，`alloc_va_range` 与
`phys_alloc` 都跑不起来。换栈必须发生在 `mm` 就绪之后。

于是换栈点定在 `after_switch` 里 `stage_memory()` **返回之后**。位置是被两条约束夹出来的：

- 早于 `stage_memory`：`bootstrap_va_res()` 还没跑，`va_res_ptr == 0`，
  `va_res_slice()` 返回**空切片**，`register_va` 里 `va_res_slice()[w * 64 + b] = ...`
  当场 `panic_bounds_check` —— 第一次实现就踩了这条，报 `kernel panic at mm.rs:821`。
  这是本片唯一一次返工，记在这里是因为它解释了「为什么不能更早」。
- 晚于 `stage_memory`：那时候 `init_allocator` / `bootstrap_va_res` / `handle::init`
  都已就绪，`alloc_va_range` 与 `phys_alloc(4, MOD_BOOT)` 都能用。

`after_switch` 本身**一个字没改**，只在 `stage_memory();` 后面多一行
`mm::relocate_to_guarded_stack(after_stack_relocated)`，把后半段编排原样搬进
`after_stack_relocated`。

#### 二、形状：三层，每层一件事

```
kmain → take_over → mm_relocate → after_switch
                                     ├─ install_* 与 stage_memory()
                                     └─ relocate_to_guarded_stack → after_stack_relocated
```

`relocate_to_guarded_stack(cont)` 在 `mm` 里，做四件事：

1. `alloc_va_range(17)` —— 17 页 VA：第一页 guard，后 16 页数据。
2. `phys_alloc(4, MOD_BOOT)` —— 16 连续页 = 64 KiB，与 `.bss` 那条同量。
3. `map(map_lo, frames, PageFlags::RW)` —— 只映射后 16 页；`core::mem::forget(m)`
   让这块栈与内核同寿命，不走 `Mapping::drop`。
4. 记 `BOOT_STACK_LO` / `BOOT_STACK_HI` 两个 `AtomicU64`（**写顺序 hi 后 lo**，
   与 `trap` 那对 `KSTACK_*` 同一条理由），然后用**既有的** `mm_relocate`
   换栈尾跳 —— 零新增 asm 骨架，只多两处内联汇编（读 CR3、`call mm_relocate`）。

顺序与 `sched::spawn_inner` 完全一致（那边是全仓唯一的另一处建栈）：
`alloc_va_range` → `phys_alloc` → `map`，第一页留 guard。

**失败不致命**：`build_guarded_boot_stack` 返回 `None` 就打一行
`log_warn!("boot stack: 分配失败，继续用 .bss 那条（**没有** guard page）")`，
然后 `cont(0)` 走原路。启动路径上宁可少一层保护，也不能因为一条加固措施起不来。

#### 三、自证：guard 页真的没映射

换栈那一行日志带两个探针，是本片唯一的直接证据：

```
boot stack: 换到带 guard 的栈 pages=16 数据区=[0xffff80002041d000..0xffff80002042d000)
            guard=[0xffff80002041c000..0xffff80002041d000) guard_mapped=false body_mapped=true
```

- `guard_mapped=false` —— guard 页没进页表。按分页硬件的保证，踩到它必然 `#PF`，
  所以**不需要真去踩一次**来验证；踩了只会得到一个 `#DF` 现场。
- `body_mapped=true` —— 反证。只看前者会被「整段都没映射」蒙过去。

`boot_stack_range()` 改成优先读 `BOOT_STACK_LO`，返回的区间**不含 guard 页**
（`lo` 就是数据区起点）。这一点必须对：`stack_fill(lo, hi)` 会往整个区间写哨兵，
若 `lo` 落在 guard 页上，量具自己会当场 `#PF`。

`sched::init_boot_task` 的 `guarded: false` 改成 `mm::boot_stack_guarded()` ——
**如实反映现场**，而不是写死 `true`：分配失败退回 `.bss` 时它必须还是 `false`。

#### 四、读数

三档全过：

| 档 | 用例 | 换栈日志 | 最深用例栈 |
|---|---|---|---|
| 默认 | 108/108 | `guard_mapped=false body_mapped=true` | `t_task_exit` 42,208 / 65,536（64.4%） |
| `handles` | 166/166 | 同上 | — |
| `framebuffer` | 177/177 | 同上 | — |

**一条意外的对账**：换栈之后 `frame: run_ktests_and_finish 入口 rsp=0xffff800020429ef8
lo=0xffff80002041d000 差=52984` —— 与换栈前 `.bss` 栈上那个 **52,984 一模一样**。
第三十三片把它记成「未归因 20,272 字节」。现在它在一条全新的、物理上不相邻的栈上
**逐字节重演**，说明那 20,272 不是栈上的脏数据残留，而是**确定性的调用链深度**。
结论从「备查不猜」升级为「已归因为链深，具体持有者仍未定位」。

`t_task_exit` 用例级读数也在新栈上重演：`entry` 32,712 / 到此最深 32,992，
与旧栈上 32,712 / 32,992 一致 —— 量具是稳的，读数可以跨栈比较。

#### 五、记账（第四次上升）

| 口径 | 前 | 后 |
|---|---|---|
| total | 733 | **735** |
| U1 | 149 | **151** |
| `memory/mm` | 105（U1 6 · U2 90 · U4 9） | **107（U1 8 · U2 90 · U4 9）** |

新增两处都是 U1：`relocate_to_guarded_stack` 里读 CR3 与 `call mm_relocate` 的
内联汇编。为什么不能消掉：这一刻还没有可调度的任务，`sched` 的换栈路径依赖它自己
那套 `Task` 结构；两处都是单指令级、无外部指针、目标地址是本函数刚建的映射。

`sched/mod` 仍是 36 处（`guarded` 那一格改的是表达式，不新增 unsafe）；
`trap` 27 处未变；`main` 2 处未变。

另两条棘轮：`sched->memory` 264 → 265（`init_boot_task` 多调一次
`mm::boot_stack_guarded()`）。

#### 六、仍然没做的事

- **`#PF` 没有 IST**。踩 guard 会先在坏栈上压一帧，二次 `#PF` 才转 `#DF`。
  第三十三片那条 `#DF` 判据能认出来，但报出来的 `rsp` 已经是二次故障滑过之后的。
  §7 已记：`#PF` 挂 IST 在原理上站不住（IST 栈不能嵌套，而 `#PF` 是唯一会嵌套的异常）。
- ~~**AP 的栈仍然没有 guard page**~~ —— **这条写错了，第三十六片核实后更正**：
  `smp::alloc_ap_stack` 早就是 `alloc_va_range(AP_STACK_PAGES + 1)`、第一页留空、
  `map_lo = win.0 + PAGE`，`smp.rs` 里注释写着「`rsp` 指向 `alloc_ap_stack` 建的那条
  带 guard 的栈」。**整个仓库只有启动栈这一个栈是没 guard 的**，本片已补。
  写这条时的错误来源：只看到 `init_idle_task` 的 `guarded` 参数（那是给调度器记账用的
  标志，不是"建栈时有没有留 guard"），没有回到 `smp` 去看真正的建栈代码。
- `t_task_exit` 那 42 KB 的真实持有者仍未定位。本片只保证它**踩穿会被抓住**，
  没有让它变小。

### 第三十五片：42 KB 里那 12 KB 是脚手架（735 → 735）

第三十四片把「未归因 20,272 字节」升级成「已归因为链深，持有者未定位」。
这一片把它逐字节闭合，并**削掉其中最大的一块**。

#### 一、先修量具：`stack_depth` 是距栈底，不是距栈顶

前两片我一直把 `stack_depth` 的返回值当成「距栈顶多少」在算，于是每次对账都对不平。
它的实现是 `rsp.wrapping_sub(lo)` —— **距栈底**。`stack_used` 则是
`n - i`（`i` = 从 `lo` 往上第一个非哨兵），语义是**从栈顶往下用了多少**。
两个量方向相反，混着用就会得出「最深比现在浅」这种自相矛盾的读数。

这不是代码错，是读表错。记在这里是因为它解释了为什么前两片的账总是差 12 KB 左右 ——
`65,536 - 52,984 = 12,552` 恰好盖住了真正要找的那个数。

#### 二、`run_ktests_and_finish` 的帧是 12,376，不是 4,096

反汇编它的序言（`48 81 EC` / `48 83 EC` 逐条扫）：

```
push rbp; mov rbp, rsp; push r15 r14 r13 r12 rbx   ; 48 字节
sub rsp, 4096 ; mov qword [rsp], 0                 ; stack probe
sub rsp, 4096 ; mov qword [rsp], 0
sub rsp, 4096 ; mov qword [rsp], 0
sub rsp, 88
```

**三个 `sub rsp, 4096` + 88 = 12,376。** 前两片我只数到第一个，把帧记成 4,096 ——
差的 8,280 就是「未归因」的主体。Rust 在帧超过 4 KiB 时会分段触栈（每段一页），
所以大帧在反汇编里**看起来像三条独立的 `sub`**，只数第一条必然低估。

#### 三、整条链的账，闭合到 42,160

| 段 | 字节 | 来源 |
|---|---|---|
| `after_stack_relocated` → 各 stage → `run_ktests_and_finish` 入口 | 248 | 实测（`hi` 距 264，减 16 初始偏移） |
| `run_ktests_and_finish` 自己的帧 | 12,376 | 反汇编（三个 4,096 + 88） |
| `ktest::run_all` | 120 | 反汇编 |
| `t_task_exit` 的序言 | 约 7,560 | 实测 32,696 − 25,136 |
| `t_task_exit` 内部子调用（`load1` +5,272 / `term1` +3,000 / `end` +760 等） | 约 9,448 | 第三十三片八点探针 |
| 合计 | **约 42,160** | 与实测 42,208 差 48（对齐） |

「未归因 20,272」的构成：`run_ktests_and_finish` 帧少算 8,280 + `t_task_exit`
序言整段没算 7,560 + `run_all` 120 + 对齐 ≈ 20,160。**没有神秘持有者，
是两个函数各自的大帧。**

#### 四、把脚手架帧从用例链上摘掉

`run_ktests_and_finish` 是个 2000 行的巨函数：前半段建 idle、跑 `run_all`，
后半段全是判定 —— `apic::counts()` 的 `irq` 数组、各 `*_stats()` 的返回结构、
几十个 `format_args!` 实参、`stage_init_user`、`park_until_init_exits`。

**这些局部量在跑用例时一个都还没用上，却整段压在用例头顶。** 于是按
「`run_all` 返回之后的一切」切开：

```
fn run_ktests_and_finish() -> ! {   // 帧 12,376 → 120
    init_boot_task();
    frame: 日志
    init_idle();
    let s = ktest::run_all(|name| { ... });
    ktests: total= 日志
    verdict_and_exit(s)             // ← 尾巴整体搬走
}

fn verdict_and_exit(s: ktest::Summary) -> ! {   // 帧 12,344，但它不在用例路径上
    ... 原来的判定段，一字未改 ...
}
```

拆出来的那一半照样可以很深 —— 但它跑在 `run_all` **返回之后**，不再叠在用例的
深栈上，所以对「用例会不会踩穿」零贡献。

**这不是省内存，是省「叠加」。** 同一条栈上，两个互不重叠的深段不该相加；
让编译器把它们的帧合在一个函数里，等于强制相加。

#### 五、读数

| 档 | 用例 | 最深用例 | 占比 |
|---|---|---|---|
| 默认 | 108/108 | `t_task_exit` 29,920 / 65,536 | 45.6% |
| `handles` | 166/166 | 29,920 | 45.6% |
| `framebuffer` | 177/177 | 29,920 | 45.6% |

换栈前是 42,208（64.4%）⇒ **净降 12,288，正好等于拆出去的帧**
（12,376 − 88 的对齐差）。余量从 22 KB 回到 35 KB。

三档第二名也跟着降：`t_two_containers` 29,224、`t_demand_zero` 26,664。
全部 108 条**没有一条超过 46%**。

两个量具在新读数上互证：`exit: probe end 到此最深=29920` 与
`stack: case=t_task_exit used=29920` 完全相等 —— 探针（`stack_case_low`）
与用例级量具（`stack_case_mark`）走的是两条不同路径，读数一致说明都对。

#### 六、记账：**零变化**

`total` 735、U1 151、`memory/mm` 107、`sched/mod` 36、`main` 2 ——
一个数都没动。这一片是**纯重排**：把已有的代码从一个函数搬到另一个函数，
没有新增也没有删除任何 `unsafe`。这是收拢线里少见的「不涨也不降但确实变好」的一刀。

唯一的登记变化：`ktest::Summary` 进 `[modules."testing"].public_api` ——
它现在出现在 `main` 的产品路径签名上（`verdict_and_exit(s: ktest::Summary)`），
`check-module-interfaces` 立刻报了出来。

#### 七、剩下什么

- `t_task_exit` 自己的序言仍约 7,560（4 个 4,096 的 probe 段里只有部分在正常路径上
  执行），内部子调用再约 9,448。这两块都是**真实的调用深度**，不是脚手架，
  要削只能改用例本身。
- `verdict_and_exit` 的 12,344 帧仍在。它踩不到栈底是因为它跑在更浅的位置，
  但若将来有人把它挪回用例路径，会立刻复现这一片修掉的问题。
- 哨兵与八点探针仍在产品路径上。第三十三片说「`STACK_PAGES` 定稿后与哨兵一起删」，
  `STACK_PAGES` 已定 8，但探针还有用（这一片就是靠它定位的），暂留。

### 第三十六片：产品栈水位第一次出数，以及两处更正（735 → 735）

这一片不写新机制，只做三件事：把上一片剩下那 9,448 归因干净、更正上一片 ADR 里
写错的一条、把一个**从第三十片起就一直在采却从没人读**的量具接上。

#### 一、`load1` 的 5,272 是局部量，不是调用深度

上一片把 `t_task_exit` 内部的约 9,448 留作「真实调用深度」。逐段核完之后要改口：
**其中最大的一块根本不是深度。**

`t_task_exit` 的八点读数里，`load1` 相对 `tramp` 涨 5,272，而 `reload1` 相对 `term1`
涨 **0**。两次都调 `user::load(HELLO_ELF)`，唯一差别是**返回值的寿命**：

```rust
let l1 = match user::load(HELLO_ELF) { ... };   // l1 活到 spawn_user
let entry_page = l1.entry;
d("load1");                                     // ← 此刻 l1 整个结构体还在栈上
...
let t1 = sched::spawn_user(l1.entry, l1.stack_top, 0, l1.owned);   // owned 在这里才移走

let reload1 = user::load(HELLO_ELF).is_ok();    // 返回值立刻 drop
d("reload1");                                   // ← 帧已恢复，差 0
```

`Loaded` 里带一个 `OwnedSet`，而 `OwnedSet` 是
`items: [Option<OwnedItem>; MAX_OWNED]`（`MAX_OWNED = 24`）+ `n`。
`OwnedItem` 三臂里最宽的是 `AspaceMapping`。24 × ~219 ≈ 5,256 —— 与实测 5,272 对得上。

**所以这 5,272 是「一个 24 槽的内联所有权数组正压在栈上」，不是"谁调用得深"。**
`d(...)` 读的是 `rsp`，它只能看见栈指针走到哪，看不见"这段是帧还是深度"。
这条区分很重要：**同一个读数，一个能靠改调用结构削掉，另一个只能靠改数据布局。**

结论修正：`t_task_exit` 的 29,920 里，
约 7,560 是用例自己的序言、约 5,272 是 `Loaded` 局部量、约 3,000 是
`terminate_task` 那条路径、其余是子调用的真实深度。
**没有一块是"泄漏"，也没有一块能靠再来一刀函数拆分消掉。**

#### 二、更正：AP 的栈一直有 guard

第三十四片 §6 写了「AP 的栈仍然没有 guard page（`init_idle_task` 传 `guarded`，
但 AP 启动路径没接 `alloc_va_range`）」。**这句是错的。**

`smp::alloc_ap_stack` 的真身：

```rust
let win = mm::alloc_va_range(AP_STACK_VA_PAGES)...;   // AP_STACK_PAGES + 1
let frames = mm::phys_alloc(AP_STACK_PAGES.trailing_zeros() as u8, MOD_STACK_AP)?;
// map 从 win.0 + PAGE 起，第一页留空
AP_STACK_LO[slot].store(map_lo, Ordering::Release);
```

`smp.rs` 里还有一行注释直接写着「`rsp` 指向 `alloc_ap_stack` 建的那条**带 guard 的栈**」。

**整个仓库只有启动栈那一个是没 guard 的**，第三十四片补的就是它，补完之后
没有剩下同类缺口。

错误来源记在这里：我只看到 `init_idle_task(stack_lo, stack_hi, guarded)` 的
`guarded` 参数就下了判断，而那个参数是**给调度器记账用的标志**（"这条栈下面有没有
一页不可写"），不是"建栈时有没有留 guard"。真正建 AP 栈的代码在 `smp`，没回去看。

**教训：`guarded: bool` 这种参数是**结论**，不是**证据**。判"有没有 guard"要看
`alloc_va_range` 的页数与 `map` 的起点，不能看标志位。**

#### 三、`stack_watermarks()` 从第三十片起就没有调用者

`STACK_USED_LAST / MAX / MAX_ID / FULL / SAMPLES` 五个量从第三十片起就在
`reap_slot` 里采（任务收尸时、映射还活着、正好能安全扫哨兵），
`stack_watermarks()` 也写好了 —— **但全仓没有任何一处调用它。**

后果很具体：`stack: task=` 那行只在 `used * 4 >= cap * 3`（75%）时才打，
所以**低于 75% 的真实峰值一直是黑箱**。想知道"产品栈最深到过多少"，
只能等它先超过 75%。这是「量具存在但不出数」，比没有量具更坏 ——
它让人以为已经在测了。

接法：在 `verdict_and_exit` 里打一行：

```
stack: 任务栈水位 样本={} 最深={} 最深任务={} 全满次数={} 最近={}
```

`最深` 是**绝对字节数**，不是百分比 —— 这正是原设计缺的那一格。

#### 四、三档读数

| 档 | 样本 | 最深 | 占比（32 KiB） | 最深任务 | 全满 |
|---|---|---|---|---|---|
| 默认 | 46 | **8,968** | 27.4% | 50 | 0 |
| `handles` | 143 | **14,352** | 43.8% | 50 | 0 |
| `framebuffer` | 143 | **14,416** | **44.0%** | 9 | 0 |

**这是全仓第一次知道产品栈的真实峰值。**

**顺带证实了第三十一片的 4 → 8 页决策是对的**：如果把这三个数按 4 页（16 KiB）算，
`handles` 档是 `14,352 / 16,384 = 87.6%` —— 只剩 2 KB。片 31 当时量到
15,032 / 16,384（91.7%）并据此改成 8 页，现在这个数是 14,352（87.6%），
同量级、略低，**说明当时那次量具修正之后的读数基本可信，不是又一次假读数。**

现在的余量：`44.0%` ⇒ 还有 18.3 KB。**8 页不用再涨，也不该退回 4 页。**

#### 五、记账：零变化

`total` 735、`main` 2 —— 一个数都没动。这一片加的全是日志与文档：
`verdict_and_exit` 里一个新块（读五个 `AtomicUsize`，零 unsafe），
以及 ADR 里的一条更正。

#### 六、剩下什么

- `#PF` 没有 IST 这条仍然成立，且仍然不该改（IST 栈不能嵌套，而 `#PF` 是唯一会嵌套的
  异常）。踩 guard 会先压一帧、二次 `#PF` 才转 `#DF`；第三十三片那条判据能认出来，
  但报的 `rsp` 是二次故障滑过之后的。
- `t_task_exit` 的 29,920 里没有可继续拆的脚手架了。要再降只能动 `OwnedSet` 的
  内联布局（把 `MAX_OWNED = 24` 的数组挪出栈），那是产品数据结构决策，不是收拢。
- 水位只覆盖**被回收的任务**。常驻任务（idle、启动上下文）的栈不会被 `reap_slot` 扫到，
  所以它们不在 `最深` 里。启动上下文那条栈由 `stack: case=` 单独覆盖。

### 第三十七片：`WAIT_OPS` 是漏掉的那一张（735 → 732）

栈那条线收官之后回到收拢主线。第一刀挑了 `sync/mod` —— 它是所有锁的家，
10 处 unsafe 在自己的地盘上算多的。

#### 一、分诊

| 处 | 是什么 | 能消吗 |
|---|---|---|
| U1 × 2 | `save_and_cli` 的 `pushfq/pop/cli`、`restore_flags` 的 `push/popfq` | **不能**。各自要在一个 `asm!` 里完成两件事，拆开就是两条指令之间的窗口 |
| U4 × 2 | `unsafe impl Sync for IrqSpinLock/OpenSpinLock` | **不能**。这是"`locked` 是原子量、`data` 只在持锁时碰"这一论证的唯一表达处 |
| U4 × 3 | `WAIT_OPS` 的 `OpsCell` + 两处 `&*`/`&mut *` | **能** ← 这一片 |
| U4 × 3 | 两把锁的 `get_mut` 形态 + `OpenSpinLock::drop` 的 store | 需要重设计 API，不在本片 |

#### 二、`WAIT_OPS` 与 `Once<T>` 是同一个形态

`wait_ops` 是六个函数指针：`current` / `block` / `wake` / `yield_now` / `timer_add` /
`timer_del`。它由 `sched::install_wait_ops` 在 `after_switch` 开头装一次，
之后被 `sync` 内部各处读 —— **启动期写一次、之后只读**，一秒都不差。

这正是第六片给 `bus/pci` 的 ECAM、`bus/acpi` 的摘要建 `Once<T>` 时说的那句话：
给这种数据配 `IrqSpinLock` 等于**每次读都关中断取锁**，代价与语义都不对。
那两处第六片就迁了，**这一张表漏了** —— 它留在 `OpsCell(UnsafeCell<WaitOps>)` +
`unsafe impl Sync` + 两处裸 `get()` 的形态里，一直没被扫到。
原因大概是它住在 `sync` 自己家里：迁移的时候是按"哪些模块的静态量需要 `Once`"扫的，
`sync` 作为提供方不在被扫的名单上。

#### 三、改法与行为等价

```rust
// 之前
struct OpsCell(UnsafeCell<WaitOps>);
unsafe impl Sync for OpsCell {}
static WAIT_OPS: OpsCell = OpsCell(UnsafeCell::new(WaitOps { /* 默认桩 */ }));
pub fn install_wait_ops(o: WaitOps) { unsafe { *WAIT_OPS.0.get() = o; } }
fn wait_ops() -> &'static WaitOps { unsafe { &*WAIT_OPS.0.get() } }

// 之后
static DEFAULT_WAIT_OPS: WaitOps = WaitOps { /* 同一份默认桩，一字未改 */ };
static WAIT_OPS: crate::once::Once<WaitOps> = crate::once::Once::new();
pub fn install_wait_ops(o: WaitOps) {
    if WAIT_OPS.init(o).is_err() { crate::log_fatal!("wait ops 被装了第二次"); }
}
fn wait_ops() -> &'static WaitOps { WAIT_OPS.get().unwrap_or(&DEFAULT_WAIT_OPS) }
```

两点值得写下来：

1. **`DEFAULT_WAIT_OPS` 是必须的**，不是顺手。`Once::get()` 返回 `Option<&T>`，
   而 `wait_ops()` 的签名是 `&'static WaitOps`（几十个调用点都直接 `(wait_ops().block)(...)`）。
   要么改所有调用点去处理 `None`，要么留一份"安装前的默认桩"。
   后者的语义与原来的 `static` 初值**完全一致**（原初值就是这几个 `no_*` 函数），
   所以行为一格没动 —— 三档水位读数与迁移前逐字节相同，就是这条的证据。
2. **重复安装从静默变成显式**。原来 `*WAIT_OPS.0.get() = o` 第二次会直接覆盖；
   现在 `init` 返回 `Err(v)` 就 `log_fatal!`。这不是新约束 —— 启动编排本来就只装一次，
   只是"错了会静默"变成"错了会喊"。与第二十五片 `mp_store` 那次同一条理由。

#### 四、`sync -> once` 不成环

`Once<T>` 之所以独立成顶层模块而不是留在 `sync`，是因为 `pci -> sync` 是环内边
（`pci` 与 `sync` 同在 `baseline.known_scc` 的第一个分量）。那反过来 ——
**`sync -> once` 呢？**

`once` 的 `dependencies = []`，只依赖 `core`，不在任何 SCC 里。所以 `sync -> once`
是一条**环外单向边**，不触发 ADR-044 的棘轮。门禁第一次跑报的是登记不全
（`sync.dependencies 不符：源码多 ['once']`、`once.allowed_callers 不符：源码多 ['sync']`），
补齐两处登记即过，**没有出现任何"环内边站点数"的报错** —— 这与第六片
`pci -> sync` 被当场拒绝形成对照，说明"独立模块"那个决定在这里又兑现了一次。

一处可以记下的不对称：`once.owner = "sync"`（它是 `sync` 名下的一节），
而今 `sync` 又依赖 `once`。登记字段上的"归属"与依赖图上的"方向"不是一回事，
今天两者不冲突（`owner` 只影响文档分组），但若将来有人拿 `owner` 去推依赖，
会推出一个环。

#### 五、记账

| 口径 | 前 | 后 |
|---|---|---|
| total | 735 | **732** |
| U4 | 107 | **104** |
| `sync/mod` | 10（U1 2 · U4 8） | **7（U1 2 · U4 5）** |

对账：`735 - 3 = 732`、`U4 107 - 3 = 104`。登记表两处、census 汇总两行、
`sync/mod` 逐行表按当前文件重生（7 行）。

三档全过：108/108、166/166、177/177。**任务栈水位与迁移前逐字节相同**
（8,968 / 14,352 / 14,416），说明这 3 处在运行时确实没有可观察的行为。

#### 六、`sync/mod` 剩下的 5 处为什么不继续动

- 两个 `unsafe impl Sync`：这是"原子量管状态、`UnsafeCell` 管数据"这一设计的
  唯一落点。想消掉它只能换掉整个锁的实现（比如用 `AtomicPtr` 指向堆上的盒），
  那是拿安全性换计数，方向反了。
- 两个 `get_mut` 形态 + `drop` 里那次 `store`：都要求调用方已经持有独占，
  签名上没有能力表达"我持有锁"，所以只能 unsafe。要消掉得让 `guard` 类型带上
  生命周期并把数据访问全部走它 —— 那是 API 重设计，不是收拢。

**门禁 56 ok / 0 FAIL。**

### 第三十八片：`memory/mm` 的页表链簇 —— 给「已经走到的叶子」一个类型（107 → 84）

`memory/mm` 是全仓 unsafe 最密的一块（107 处，占总数的 14.6%），但它的形状和前三十七片
遇到的全都不一样：**没有一张表、没有一把锁、没有一个大静态量**。107 处摊在约 50 个函数上，
最大单点只有 7 处。ADR-760 的四种分流（`Once` / `PerCpu` / `Scratch` / 故意无锁）
在这里一个都用不上 —— 因为这里的问题是**每个函数都在自己搬物理地址**。

#### 一、先做哪一簇

按「能不能用一条统一入口收掉」筛，只有两个候选：

| 簇 | 处数 | 有没有统一入口 |
|---|---|---|
| 页表链（`walk_leaf_in` / `set_leaf_in` / `clear_leaf` / 叶子读写） | 19 个调用点 + 13 内部 | **有**：全部经过 `walk_leaf` / `walk_leaf_in` |
| COW（`cow_try_for_root` 7 + `cow_try` 5 + `split_huge` 4 + `mark_cow` 2 + `mark_cow_in` 2） | 20 | 没有：五条路径各写各的 |

先做页表链。它有一个**单点证明**：所有叶子访问都从 `walk_leaf_in` 出来，只要在那里把
「这个指针有效」证明一次，下游就不必各证一次。

#### 二、那 32 处到底在证什么

读源码后，19 个调用点的形态高度一致：

```rust
let leaf = unsafe { walk_leaf_in(root, None, va, false, false, true) }?;
// SAFETY: 有效表项指针
let v = unsafe { *leaf };                       // ← 这一条在证什么？
```

`walk_leaf_in` 一路走完 PML4 → PDPT → PD → PT 四级链，每一步都验证过表项存在、
物理地址经 HHDM 可达、`idx(va, level)` 落在 512 项之内。**它返回时，那个指针一定有效。**
于是外面这条 `unsafe { *leaf }` 的 SAFETY 注释永远只能写同一句话 ——「上一行返回的是
有效表项指针」。**一条只能重复别人的证明的 unsafe，就是该被收进类型的 unsafe。**

#### 三、`Leaf`：把证明搬进类型，代价 4 处

```rust
pub struct Leaf { p: *mut u64 }

impl Leaf {
    pub fn get(&self) -> u64            { unsafe { *self.p } }
    pub fn set(&mut self, v: u64)       { unsafe { *self.p = v } }
    pub fn update(&mut self, f: impl FnOnce(u64) -> u64) { let v = f(self.get()); self.set(v); }
    pub fn present(&self) -> bool       { self.get() & P_PRESENT != 0 }
}
```

`walk_leaf_in` 的返回类型从 `Option<*mut u64>` 改成 `Option<Leaf>`，内部把
`&mut (*table).0[idx(va, level)] as *mut u64` 那一处取址包成 `Leaf { p: ... }`。
**十九个调用点从此只写一条 `unsafe`（调 `walk_leaf_in`），读、写、判 `P_PRESENT`
全是安全方法。**

**为什么没有生命周期参数。** 最先想写 `Leaf<'a> { p: *mut u64, _m: PhantomData<&'a mut u64> }`，
但 `walk_leaf_in` 的签名里没有任何 `&'a` 参数可以推出 `'a` —— 它拿的是 `root: u64` 和一个
虚拟地址。硬要加就得把页表本身变成 Rust 对象（`&'a mut Page`），那是重写整个 mm。
所以这个类型的诚实写法是**不带生命周期**：它指向的是一张页表页里的槽位，不是 Rust 对象，
存活期由「持 VMM 锁」保证 —— 而这件事**没法用类型表达**，只能留在 `walk_leaf_in`
的 SAFETY 里。**类型能管住"这个指针是怎么来的"，管不住"你什么时候还持有锁"。**

#### 四、`walk_leaf_in` 为什么仍然是 `unsafe fn`

这一条决定了收益上限。它有三个前提：`root` 是有效 PML4、`va` 是规范地址、**调用方持 VMM 锁**。
前两个可以用 `debug_assert` 表达，第三个不行 —— 它要求调用方**已经**持锁，而 Rust 的类型系统
没有能力表达「我持有这把锁」。把它改成安全函数，等于让「忘了持锁」变成静默竞态。

于是划一条线：**能搬进类型的是「指针有效」，搬不进去的是「你持锁」。** 前者从 19 个调用点
收进 4 处，后者保留在 19 个 `unsafe { walk_leaf_in(...) }` 上。这就是为什么 107 只降到 84
而不是 80 以下 —— **剩下的每一条都还在证「持锁」这件事。**

#### 五、合并写的几处

有几处原来是「读一次、判、写一次」，写两次：

```rust
let v = *leaf;
*leaf = (v & !ADDR_MASK) | (np | P_WRITE);
*leaf &= !P_COW;                       // 第二次写
```

现在合并成一次 `leaf.set(((v & !ADDR_MASK) | (np | P_WRITE)) & !P_COW)`。
**等价性靠的是中间没有别的东西读它** —— 两次写之间只有 `tlb_invalidate` 之外的空操作，
而 `tlb_invalidate` 不读表项值。`cow_try_for_root` 的 7 → 2 就是这么来的。

#### 六、记账

| 口径 | 前 | 后 |
|---|---|---|
| total | 732 | **709** |
| U2 | 189 | **166** |
| `memory/mm` | 107（U1 8 · U2 90 · U4 9） | **84（U1 8 · U2 67 · U4 9）** |

对账：`732 - 23 = 709`、`U2 189 - 23 = 166`。分解：19 个调用点各 −1 = −19；
`walk_leaf_in` 6 → 1 = −5；`walk_leaf` 2 → 1 = −1；`set_leaf_in` 3 → 0 = −3；
`clear_leaf` 2 → 1 = −1；新增 `Leaf::get` / `Leaf::set` = +2；净 −23。

三档全过：108/108、166/166、177/177。**任务栈水位与迁移前逐字节相同**
（8,968 / 14,352 / 14,416），`t_task_exit` 仍是 29,920/65,536。页表这条路径每一次
映射与撤销都在用例覆盖内，水位一字不差说明 `Leaf` 的 `#[inline]` 确实被内联成了
和原来一样的单条 `mov`。

#### 七、下一刀

`memory/mm` 还剩 84 处，主体是 `map_shared`（4）、`aspace_map_huge`（4）、`take_over`（5）、
`frame_put`（3）这些**自己就在搬物理地址**的地方。它们的共同点是「从 `PhysAddr` 拿一个
HHDM 别名，然后按页读写」—— 这与 COW 簇的 20 处是同一个形状。

下一刀应该给「HHDM 别名」也做一个类型（`Hhdm<T>` 或 `Paddr` 的新方法），
把 `(pa + hhdm) as *mut T` 这个动作收成一处。它和 `Leaf` 是同一律：
**地址运算本身不是 unsafe，把算出来的数当指针才是。**

### 第三十九片：量具先准 —— 水位漏掉了最深的那条栈（709 → 709）

上一片按"能不能用一条统一入口收掉"挑出了页表链簇。这一片本打算接着做「HHDM 别名类型」，
但真去看那 73 行 `hhdm` 时先发现两件事，两件都比收拢更要紧。

#### 一、先否掉上一片 §7 写的"下一刀"

上一片说"下一刀给 HHDM 别名做一个类型"。看完实际用法，这个方案**不省计数**：
那些手写遍历（`huge_block_of_in` / `huge_block_of` / `is_mapped` / `effective_flags_in` /
`phys_of_in` / `leaf_value`）各自把整段遍历包在**一个** `unsafe {}` 块里，所以在 census 里
每个函数只算 **1 处**。抽 `Table` 类型能把块内三条危险操作收成三条，但每个调用点仍要一条
`unsafe { Table::at(root) }` —— **净变化 0**。收拢的前提是"一个函数里有好几处重复的证明"，
而这几个函数本来就只有一处。方案撤回，理由记在这里，免得下次再想一遍。

#### 二、真正的发现：那行读数少报了 3.3 倍

第三十六片接上的 `stack: 任务栈水位` 一行，读数一直是 `最深=8968`。而同一份日志里
`stack: case=t_task_exit used=29920/65536` 明明白白写着 29,920。**两个数差 3.3 倍，
而它们本该是同一件事的两个视角。**

根因在采样点：`STACK_USED_*` 只在 `reap_slot` 里采。**只有会结束的任务才会被回收**，
而启动上下文（跑完 108 条用例的那条栈）与每个 CPU 的 idle 从不结束 —— 于是它们
永远不在样本里。样本 46 条全是用例 spawn 出来的子任务，最深自然只有 8,968。
读这行的人只会得出"栈很宽裕"。

这不是数字算错，是**覆盖漏了**。第二条件下，漏掉的那一条恰恰是全场最深的一条。

#### 三、改法：口径收进一个函数，覆盖补到"仍在场的"

三件事：

1. **`fold_watermark(tid, used, cap)`** —— 原来"存 LAST、加 SAMPLES、判 FULL、`fetch_max`"
   这四行写在 `reap_slot` 里。现在抽成一个函数，`reap_slot` 与 `stack_case_mark` 都调它。
   口径只有一份，才不会有"两个数都对、但量的不是一件事"。
2. **`stack_case_mark` 也折算** —— 它每跑完一条用例就量一次启动栈。108 次折算进了同一个
   水位，`最深` 于是从 8,968 变成 **29,920**，`最深任务` 变成 0（启动上下文）。
3. **`stack_sample_resident(cpu)`** —— 末日读数之前，把**本 CPU 当前的**任务再量一次，
   并数出"其余还牵着栈的槽位"（今天就是每 CPU 的 idle）。返回 `(已覆盖, 未覆盖)`，
   打印时两格都写出来。

`未覆盖` 那一格是**故意留白**：idle 栈没有哨兵基线（`init_idle_task` 不填），量出来
要么 0 要么旧数据。与其假装量到了，不如把空白写在读数里 —— 这与第三十五片
"先修读数错误"是同一条纪律。

#### 四、`样本` 改名 `观测`

折算来源从一种变成两种（每个结束的任务 + 每条用例），`样本` 这个词会让人以为它是
"任务数"。改成 `观测`：它数的是**观测次数**，不是任务个数。

#### 五、没读到的用例必须喊一声

`stack_case_mark` 返回 `None` 时原来什么都不打。加了 `stack: case=<name> 无读数`。
第一次跑就发现 108 条里有 **1** 条无读数 —— 正是第一条：它要给启动栈建基线，
这一次本来就报不出数。**这一条是应该的**，但"应该"要能被看见，而不是靠读的人知道内情。

#### 六、一次失败的尝试（记在这里，免得重犯）

想用一个显式字段 `Task::filled` 替掉"读栈底 64 字节看是不是 0xA5"这个探针 ——
内存内容只能证明"填过"，证明不了"没填过"，而字段两个方向都能表达。改完编译通过，
跑起来却少了 16 条读数，**恰好包含 `t_task_exit`**，于是 `最深` 掉回 17,080。

现场探针显示：`lo/hi/tid` 都对（启动栈、tid=0），`rsp` 在栈顶附近，`filled` 读出来是
`false` —— 而那次调用自己又把它置成了 `true`。也就是说，槽位上的 `Task` 在两次
用例之间被**重建**过（重建时 `filled` 回到初值），而我没能在一轮里定位到是谁重建的。

判断：这条线索值一次专门排查，但不值得在这一片里带着走。回退到探针（8 片以来一直可靠），
字段方案留作待办 —— 它要成立，得先回答"`tasks[0]` 在换人路径上被谁重写"。

#### 七、读数

| 档 | 观测 | 最深 | 最深任务 | 常驻覆盖 | 未覆盖 |
|---|---|---|---|---|---|
| 默认 | 154 | **29,920** | 0 | 1 | 1 |
| handles | 309 | **29,920** | 0 | 1 | 1 |
| framebuffer | 320 | **29,936** | 0 | 1 | 1 |

`29,920` 与 `stack: case=t_task_exit used=29920/65536` **两个独立通道给出同一个数**，
这是这版量具自洽的证据。framebuffer 档多 16 字节（29,936），与该档多一层 `fbcon`
提交路径相符。

#### 八、记账：709 → 709，零变化

新增的采样全部走既有安全函数（`stack_used`、`rq`），一处 `unsafe` 都没加；
探针回退后 `stack_case_mark` 的计数也与迁移前一致。`sched/mod` 仍是 36（U1 7 · U2 11 · U4 18）。

**这一片不降数字，只让上一片和上上片的数字变得可信。**

### 第四十片：`Task::filled` —— 关于这条栈的历史，必须跟着栈走（709 → 708）

#### 一、上一片那条待办的根因

片 39 用字段 `Task::filled` 替掉 64 字节探针，编译过了，但 16 条「换人」的用例读到 `false`，
`最深` 从 29,920 掉回 17,080。当时判断是"字段方案本身有问题"，回退成探针 —— 判断错了，
真因在别处。这一片把它找出来。

追「谁在重写 `tasks[0]`」得到三件事：

- `init_idle()` 只写 slot ≥ 1，且幂等，与 slot 0 无关。
- `init_idle_task()` **全仓零调用者**，是死代码。
- `init_boot_task()` 有 **78 处调用**：`ktests/memory/mm` 9 处、`ktests/sched/sched` 11 处、
  `ktests/storage/*` 十几处、`ktests/syscall/user` 6 处、`capability/handle` 3 处……

这 78 处里的绝大多数由「每条要换人的用例在结束时把启动上下文重新登记一遍」带来。而
`init_boot_task` 里那句是**整体覆盖**：

```rust
s.tasks[0] = Task { .. };      // 字面量，每一格都重新给值
```

于是「关于这条栈的历史」——今天就是 `filled`——被清回初值。**栈还是同一条栈**
（`mm::boot_stack_range()` 在第三十四片换栈之后就是常量），但关于它的记忆丢了。
16 条用例把基线标志清掉，后面每一处 `stack_case_mark` 都以为"这条栈没填过"、
于是重新填一遍并报"无读数"——读数就这么少了 12,840 字节。

这不是"字段方案有问题"，是"覆盖式重新登记"与"增量维护的历史"天然冲突。换成任何
别的字段都会踩同一坑，所以修法不是退回探针，而是**让历史显式跟着栈走**。

#### 二、为什么"读内存"这条路两个方向都不成立

片 30 的探针是：读栈最低 64 字节，全等于 `0xA5` 就认定"有基线"。它只在**一个方向**上
是证据：

| 判据 | "填过" | "没填过" |
|---|---|---|
| 64 字节全等于 `0xA5` | 大概率成立（随机数据满足概率 2⁻⁵¹²） | **可能误判**：一段碰巧全是 `0xA5` 的旧数据 |
| 不全是 `0xA5` | **可能误判**：栈被踩穿到最低 64 字节，哨兵全没了 | 成立 |

第二行才是要命的那一行：**踩得越狠越像"没基线"**。而"踩得狠"正是这条量具存在的理由。
也就是说这个探针恰好在最该报数的那一次选择不报。片 30 到片 39 没暴露，是因为
`STACK_PAGES` 从 4 提到 8 之后没有任何用例踩到最低 64 字节；一旦真踩到，量具会静默失效。

字段没有这个问题：`filled` 是"我们填过没有"这件事本身，不是它的痕迹。

#### 三、改法：三处赋值，覆盖三条到达路径

`Task` 加一个 `pub filled: bool`（放在 `guarded` 之后，两者是一对：`guarded` 说"这条栈
下面有 guard page"，`filled` 说"这条栈里的哨兵是有效的"）。全仓 8 个 `Task` 字面量：

- `EMPTY_TASK`：`false`
- `init_boot_task`：**从旧值带过来**（下一节）
- `init_idle`：`false`（`guarded: false` 的同一条理由 —— 这两条栈也没有哨兵基线）
- `init_idle_task`：`false`（死代码，但保持同一口径，免得将来复活时埋雷）
- `spawn_inner` / `spawn_user_inner`：`true` —— 字面量上面几行就是
  `stack_fill(map_lo, stack_hi)` / `stack_fill(map_lo, kstack_hi)`，刚填过

判据的消费方两处：

- `stack_case_mark`：解构元组从 `(lo, hi, tid)` 扩成 `(lo, hi, tid, filled)`；`!filled` 时
  填一段、把 `filled` 置 `true`、返回 `None`（这一次报不出数，与原来"先建基线"的语义一致）。
- `stack_sample_resident`：同理解构，`lo == 0 || hi <= lo || !filled` 都计入"未覆盖"。

`uncovered` 的口径不变：仍是"其余有栈的槽位"，因为它们确实没被这次读数覆盖到
（idle 栈永远在里面）。

#### 四、为什么 `init_boot_task` 必须把这一格带过来

一句话：**它是唯一一个"整体覆盖一条已有栈"的写者。**

其余写者要么写一条全新栈（`spawn_*`：新栈新历史，`true` 是对的），要么写一条从未
填过的栈（idle：`false` 是对的）。只有 `init_boot_task` 是在一条**已经存在、可能已经
填过一遍**的栈上重新登记 —— 而它的字面量把历史一起抹掉。

所以它覆盖前先取一次：

```rust
let filled = s.tasks[0].filled;
s.tasks[0] = Task { .., filled, .. };
```

这不是"打补丁"，而是这条路径的语义要求：**重新登记一个任务，不该重置关于它栈的记忆**。
换一个角度看，如果将来 `Task` 再加别的"随栈走"的字段（比如栈的高水位缓存），
同一个位置也要带过来 —— 而位置只有这一个。

#### 五、读数：三档与本片之前逐字节相同

| 档 | 观测 | 最深 | 最深任务 | 常驻覆盖 | 未覆盖 |
|---|---|---|---|---|---|
| 默认 | 154 | **29,920** | 0 | 1 | 1 |
| handles | 309 | **29,920** | 0 | 1 | 1 |
| framebuffer | 320 | **29,936** | 0 | 1 | 1 |

与片 39 的读数表一致 —— 这正是要的结果：片 39 的数字是**对的**，只是当时靠探针侥幸
对（因为没人踩到最低 64 字节）。现在靠的是字段，不再依赖"没人踩到底"这个前提。

`stack: case=... 无读数` 仍只有 1 条（`t_csprng_contract`，全场第一条，建基线），
107 条有读数 —— 与片 39 相同，说明 78 处重新登记不再打断基线。

#### 六、记账：709 → 708

删掉 `stack_case_mark` 里那处 `from_raw_parts`（`unsafe {}` 块 + `all(|b| b == 0xA5)`），
其余全是安全代码。`sched/mod` U2 11 → 10（35 处：U1 7 · U2 10 · U4 18），
total 709 → 708，U2 166 → 165。

这一片真正的产出不是这 1 处，而是**一条会静默失效的量具被换成了不会静默失效的量具**，
以及"重新登记 ≠ 重置历史"这条以后每次加字段都要过一遍的规矩。

顺带记一笔待清理：`init_idle_task()` 全仓零调用者，是一片死代码。本片没删它
（与本片主题无关，且它可能被将来的 AP 启动路径捡起来），但已在 BACKLOG 记下。

### 第四十一片：`sched/user` 里两个"又写了一遍"的形状（708 → 699）

#### 一、为什么挑这一块

`sched/user` 28 处，在内存模块之外排第二（`memory/mm` 84、`sched/mod` 35 之后）。逐点看下来，
它不是"指针太多"，而是**两个已经在别处解决过的形状，在这个文件里又手写了一遍**：

| 形状 | 本文件的写法 | 仓库里已有的类型 |
|---|---|---|
| 启动期写一次、之后只读 | `PROG: AtomicU64` 标志 + `ProgCell(UnsafeCell<Option<UserProg>>)` | `Once<T>`（第六片） |
| 大块一次性借用缓冲 | `Scratch(UnsafeCell<[u8; COPY_MAX]>)` + `unsafe impl Sync` | `Scratch<T>`（第二十六片） |

这正是本 ADR 一开始要治的病：不是"unsafe 太多"，是**同一件事被反复手写**，于是每一份都要
各自论证一次"只有一个写者/只有一个借用者"，而论证写在注释里、编译器不看。

#### 二、`PROG`：标志 + cell → `Once<UserProg>`

原来的写法是两半：`AtomicU64` 表示"建好没有"，`UnsafeCell<Option<UserProg>>` 装结构体。
两句"SAFETY: 见 ProgCell"分别落在读侧和写侧，而 `ProgCell` 的论证只有一句：

> `init` 只在启动期由 BSP 调一次（与 `apic::StateCell` 同一条前提），之后只读。

这句话是对的，但它管不住"某个未来的调用点提前读了一格"。`Once<T>` 把同一件事变成 CAS：
`init` 只有一次能成功，`get` 只在 `ONCE_READY`（Acquire）之后才给 `&T`。

一个编译前要确认的点：`Once<T>` 的 `Sync` 要求 `T: Send + Sync`。`UserProg` 是五个 `u64`
（`code_va`/`data_va`/`stack_va`/`stack_top`/`entry`），两个 bound 都自动成立 —— 不需要像
`ahci::Ring` 那样退回"只快照几个 Copy 字段"。

`init()` 的幂等语义保住了：先 `PROG.get()`，有就返回；没有才建。真正的"第二次 init"只可能
是两条初始化路径同时跑（各自建一套 VA 窗口与物理帧），这时**停机**比带着两套镜像继续跑好：

```rust
if PROG.init(p).is_err() {
    crate::log_fatal!("sched/user::init: 用户镜像被初始化了第二次");
    crate::exit::boot_invalid("user prog twice");
}
```

#### 三、`SCRATCH`：第五份 `Scratch`，也是最后一份

`crate::scratch::Scratch` 在第二十六片就存在了，`main` 的 `BOOT_PKG_BUF`、`update_gate` 的
`TUF_REGION`、ktest 的两份夹具缓冲都迁过去了 —— 唯独这个文件没动，因为它自己那份叫
`Scratch`，肉眼看不出是重复（名字一样、形状一样、注释也一样）。

迁过来之后 `&mut` 只能从 `with` 的闭包里拿到，"借用不出本次调用"从注释变成编译器检查。

#### 四、重入怎么停：不是 `log_fatal!` + `exit::finish`，是 `expect`

三个调用点整段都在 `with_vmm_lock` 里，跨 CPU 已由那把锁串行化；剩下唯一可能是本文件
自己重入了自己。这时**不能**编一个 `PtrError` 返回：那一档枚举的语义是"用户传错了"，
而这里是"内核写错了"，混进同一个返回通道会让用例的负样本判据失真（`PtrError` 的每个
变体都被 `t_ucopy_*` 断言过）。所以它必须停机。

第一版写的是本仓库的惯用停机式：`crate::log_fatal!(...)` + `crate::exit::finish(ExceptionFatal)`。
`check-module-interfaces` 当场红：

```
环内边 sched->diagnostics 站点数 14 > 登记 11（ADR-044 棘轮：环内引用只许减不许增）
```

三行新引用（`init` 里两个 `boot_invalid`、`with_scratch` 里一个 `finish`）把这条环内边
喂胖了 3 站。棘轮的意义正是这个——**"停机"也是个依赖**，而 `sched -> diagnostics` 是一条
正在消的环内边。

所以改走 `expect`：`panic = "abort"` 下 panic 走本 crate 的 panic 处理器（`main.rs` 的
`on_panic`），同样打一行 `fatal: kernel panic at <file>:<line>` 并以 39 退出——停机语义
一点没变，但那条边一站不涨。代价是丢掉了自定义文案，只剩 `文件:行号`；对这个类型的
两处调用来说够用，因为它的 `None` 只可能来自一个地方。

`init` 里同理：`PROG.init(p)` 之后用 `debug_assert!(published.is_ok(), ...)`，最后
`PROG.get().expect(...)`。三档 ktest 跑的是 debug 构建，所以"真有人开第二条初始化路径"
会被当场咬住；release 下退化成"用先到的那份镜像"。

顺带说明为什么**没有**把这个 helper 放进 `scratch.rs`：`Scratch` 的 `None` 是否致命，
取决于调用点是否已经在别的串行化之下 —— `main`、`update_gate` 那两处也是"不可能重入"，
但它们的处理是打一行 `reject(...)` 然后返回（那是启动闸门，还有别的路径可走）。放进类型里
就会把"怎么处理"写死成一种。

#### 五、层间约束：`sched -> once` / `sched -> scratch` 是新边，但不进 SCC

这一片在登记表上动了三处（按纪律，同轮必须有 ADR 改动）：

- `sched.dependencies` 补 `once`、`scratch`；
- `once.allowed_callers` 补 `sched`（第十一片 `display` 那次是反例：`once` 明禁 `display`，
  只能把缓存搬到 `bus/hw`；这次 `sched.forbidden_dependencies` 是空的，所以边是合法的新边）；
- `scratch.allowed_callers` 补 `sched`。

两条边都安全，因为两个类型的 `dependencies` 都是空的：`sched -> once` 不会绕回来，
不进强连通分量，环内棘轮不受影响。真正被棘轮咬住的是第四段那条 `sched -> diagnostics`。

`sched.unsafe_scope` 里 `sched/user` 的类别串同步去掉 `U4`（这一块现在没有 `unsafe impl Sync`）。

#### 六、一次真实的抖动（不是本片引入的）

handles 档第一次跑 **HANG**：日志停在第 683 行 `next t_user_sse`，之后一行都没有。

- 同一份 ELF（`31132d8e283b`）接着连跑三次**全 PASS**，读数逐字节相同；
- 停的位置与 BACKLOG 记的 ADR-735 那条一致：`t_user_sse` 卡在它自己的 `load`/`wait_for_task`
  之前，形如"VMM 锁被上一轮残留持有"；
- 本片没有触及 `load` 路径、也没有触及 VMM 锁，`PROG`/`SCRATCH` 都不在那条路上。

结论按实测写：**这是既有抖动，本片不改它、也不掩盖它**。1/4 的复发率记进 BACKLOG，
免得下次又被当成新回归。真要治它，入口在"谁是 VMM 锁上一个持有者"，不在这一片。

#### 七、读数与记账

三档读数与片 39/40 逐字节相同：

| 档 | 观测 | 最深 | 最深任务 | 未覆盖 |
|---|---|---|---|---|
| 默认 | 154 | **29,920** | 0 | 1 |
| handles | 309 | **29,920** | 0 | 1 |
| framebuffer | 320 | **29,936** | 0 | 1 |

`sched/user` 28 → **19**（U1 1 · U2 13 · U5 5，**U4 归零**），total 708 → **699**，
U4 104 → 96、U5 235 → 234。U2 与 U1 一处没动：剩下的是真正的用户内存拷贝（`ucopy_from`/
`ucopy_to` 的 STAC/CLAC 窗口）、HHDM 别名读写与段装载，它们不是"被重复手写"，而是这条路径
本身就在搬地址。

### 第四十二片：per-CPU 槽的访问器 —— 把"这是哪个槽"的论证收进函数（699 → 690）

这一片的入口本来在 `capture`：那个文件有 **4 个** `unsafe impl Sync`（`SnapshotCell` /
`CaptureStack` / `RegionCell` / `BootInfoCell`），看上去和第二十六片的 `Scratch`、第四十一片的
`PROG` 是同一类"包装类型 + 一个 Sync"，摘掉就是 −4。逐点普查之后否掉了，理由写在下面第一节；
真正做成的，是同一批 static 上**另一种**重复：**每次访问都重写一遍"`slot`/`cpu` 是谁、
为什么它是合法的"**。这一片不改任何数据结构、不改任何运行期行为，只把那份论证从 11 个调用点
搬进 7 个私有函数。

#### 一、为什么不能把 capture 的四个 `Sync` 换成 `Once`/`PerCpu`

三条独立的硬约束，任何一条都足以否掉：

1. **ABI 钉死了布局。** `SNAPSHOTS` 与 `REGIONS` 的**物理地址**被写进
   `CaptureBootInfo.snapshots_phys` / `regions_phys` 交给第二内核，那边按
   `[CaptureCpu; N]` / `[CaptureRegion; N]` **直接在 offset 0 上解释**。`Once<T>` 前面带一个
   `AtomicU8` 头，换成它等于把数组整体挪后一字节 —— 破 ABI，不是重构。
2. **`PerCpu::new` 要求 `T: Copy`。** `CaptureStack` 是 16 KiB 的 `UnsafeCell<[u8; N]>`，
   `Tables` 里也有大数组，两者都不 `Copy`，构造期这一关就过不去。
3. **`PerCpu` 明确拒绝 `get_mut`。** 第二十片的原文：「只提供整体覆盖而不提供 `get_mut`：
   后者会把 `&mut T` 交出去，两个 CPU 同时拿到同一个槽的 `&mut` 就是 UB」。而 `TABLES` /
   `FAST_AREAS` / `SNAPSHOTS` 全都是**在槽里就地把字段一个个填**的场景，需要的恰恰是这个
   `get_mut`。

于是换刀口：**锁和布局都不动，动"怎么拿到它"**。这仍然是本 ADR 的主线——把
"我知道我在干什么"从调用点收进类型/函数，只不过这一片收的不是 `Sync`，是**槽位归属**。

#### 二、`arch/x86_64/trap`：27 → 21

`TABLES`/`FAST_AREAS` 是 `[const { TablesSlot(UnsafeCell::new(..)) }; MAX_CPUS]` 这种
"用 inline const 重复一个非 `Copy` 值"的构造（这个手法本身值得留着），代价是**每次访问都要
自己解一层 `UnsafeCell`**：`(*TABLES[slot].0.get())` 在文件里出现 5 次，
`(*FAST_AREAS[slot].0.get())` 5 次。每一处的 SAFETY 都只能写"见 `TablesSlot`"——
一条注释在 10 个地方被抄了 10 遍，就等于**没有一处真的论证过**。

改成四个私有访问器：

```rust
fn tables(slot: usize) -> &'static Tables          // 读：判据可跨槽观测
fn tables_mut(slot: usize) -> &'static mut Tables  // 写：只在本 CPU、IF=0 的窗口里
fn fast_area(slot: usize) -> &'static FastArea
fn fast_area_mut(slot: usize) -> &'static mut FastArea
```

两个设计选择值得记下来：

* **`_mut` 返回 `&'static mut` 而不是闭包。** 第二十六片的 `Scratch::with` 用闭包，是因为
  那里"借用不能带出去"要靠**运行时独占**（CAS）来保证，闭包是那个保证的载体。这里不一样：
  独占由"只有槽主人写自己的槽"这条**约定**给出，编译器管不了，闭包也就多不出任何保证——
  只会把 `init_cpu_tables` 那 80 行（`addr_of_mut!(t.tss)`、`t.df_stack.as_ptr()`、
  两次 `write_unaligned`、`t.idt[v] = idt_gate(..)`、`size_of_val(&t.gdt)` 全在同一个 `t` 上）
  整体再缩进一层。文档里写死"不要把返回值存起来跨过一次中断"，和 `PerCpu::get` 同级。
* **`tables()` 不带"只能读自己那一槽"的限制。** `tss_offsets` / `gdt_entry` 按 `slot` 指名，
  今天的调用图里它们读的就是调用方自己那一槽（`BSP_SLOT` 或 `self_slot()`）；把签名收成
  "只能读自己的"会让这两个判据没法表达"按槽查"。契约因此写成"只有主人**写**"。
  （下面附记一改正了这一段的初稿：初稿说"判据就是读别人的槽，那是观测"——**今天并不存在
  跨槽读，而那也不是"观测"**。）

**`isr` 那五个更值。** `init_cpu_tables` 的建表循环里，`handler` 的选择被 `cfg` 分叉成两段，
两段里各有一份 `unsafe { isr_shootdown_gate[0] }` 和 `unsafe { isr_table[v] }`，`kdump` 那支
还多一个 `unsafe { isr_nmi_gate[0] }` —— 同一句"下标落在 `0..IDT_ENTRIES`"的论证写了 5 遍，
`handler_count_distinct` 里又写第 6 遍。收成 `isr_addr(v)` / `shootdown_gate_addr()` /
`nmi_gate_addr()`（后者仍带 `#[cfg(feature = "kdump")]`），**全文件读这三个链接期符号的
`unsafe` 只剩 3 处**，论证只有一份。

**有一处没能省，值得单独记：`tss_offsets` 的 L126。** 那行原本是
`unsafe { let base = addr_of_mut!((*TABLES[slot].0.get()).tss) as *const u8; ... }`，
看起来是 5 处裸解引用之一。但它的 `unsafe` 里还有三次 `read_unaligned` —— 换掉取址方式之后
`unsafe` 还得留着给那三次读用，**站点数不变**。这就是"按形状数出来的 5 处"和"真正能减的处数"
之间的差：`unsafe` 块的边界不等于可消点的边界。最终 `TABLES` 侧只减了 2 处，不是 3 处。

#### 三、`capture`：26 → 23

`SNAPSHOTS` / `REGIONS` / `BOOT_INFO` 三个 static 补 `snap_words(cpu)` / `regions_mut()` /
`boot_info()` / `boot_info_mut()`。收益来自两处很不一样的形状：

* **`init` 里那个 40 行的 `unsafe {}` 整块消失。** 它同时包着 `let regions = &mut *REGIONS
  .0.get();` 和 `let boot = &mut *BOOT_INFO.0.get();` 两件事，于是**任何一处要加一行，都得
  在那个大块里加**。两个访问器进来之后，块里再没有一条需要 `unsafe` 的语句，整个块被拆掉
  （连带 4 个空格的缩进），40 行代码回到普通缩进层级。
* **`STACKS[cpu]` 那句是纯粹的账簿错误。** 原文是
  `let stack = unsafe { &*core::ptr::addr_of!(STACKS[cpu]) };`，然后**只取了一个字段的地址**
  去算栈顶。`UnsafeCell::get` 本身就是安全操作，`&STACKS[cpu].bytes` 也是安全的——
  这句 `unsafe` 一直在为"取字段"付账，一分钱的解引用都没有。改成 `stack_top_of(cpu)` 之后
  **连访问器都不用加**（里面没有一条 `unsafe`），站点直接 −1。写在这里是因为它不容易被
  下一次普查看见：形状上是"取静态数组元素的地址"，和真正的裸指针解引用长得一模一样。

#### 四、记账、门禁与读数

`arch/x86_64/trap` 27 → **21**（U1 18 → 12，U4 9 不动），`capture` 26 → **23**
（U2 11 → 10，U4 10 → 8），total 699 → **690**，U1 151 → 145、U2 165 → 164、U4 96 → 94，
U3/U5/U6 一处没动。新增的 7 个访问器里，`stack_top_of` 是零 `unsafe`，其余 6 个各 1 处。

**门禁咬了一次，咬在"汇总有两份"上。** 改完 `total` 与各模块的格子，`check-unsafe` 报
`U1=151，源码算出 145`：登记表里除了 `[modules."*"]` 的逐格，还有一段
`[unsafe-census]` 存着**全局分类汇总**（`total` / `U1`..`U6`），而它离 `[modules]` 段有一千多行。
只改 `total` 而漏改那三行，门禁能看见。这不是麻烦，恰恰是"两份汇总必然分家"的那条老经验：
**同一个数存两处，就得两处一起改，否则第二处会先烂在没人的地方。**

三档读数与上一片**逐字节相同**（默认 154 / 29,920 · handles 309 / 29,920 ·
framebuffer 320 / 29,936，`无读数` 各 1 条），门禁 56 ok / 0 FAIL。这一片从头到尾没有一行
执行语义变化——`init_cpu_tables` 写的还是同一批字节，`enter_capture` 算出的还是同一个栈顶。
**读数不动在这里是正面证据**，不是"改了没用"。

#### 五、还剩下什么（需要裁决）

`PerCpu<T, N>` 目前的接口是 `get` / `try_get` / `set` / `slot_ptr`，第二十片拒绝 `get_mut` 的
理由（会交出 `&mut T`）是对的，但这一片已经证明：**同样的 `&mut` 在"只有主人写"这条约定下
是可以安全交出去的**——`tables_mut` 就是这么写的。若给 `PerCpu` 加一个 `with_mut(slot, f)`
闭包版（不返回 `&mut`、不破坏它现有的任何保证），`TABLES`（6 处）、`FAST_AREAS`（4 处）、
`SNAPSHOTS`（3 处）可以并进来，预计再 −10 左右，而且能把这七个私有访问器收敛成一个。
代价是**改第二十片已定的接口语义**，按本仓库纪律要先裁决，所以这一片没有动它。

### 第四十三片：竞争用例的计数器 —— 丢更新来自"没有 RMW"，不来自"没有原子量"（690 → 686）

这一片去核 `arch/x86_64/smp` 的 7 处。逐点过完之后，能动的只有一簇 4 处，而那一簇恰好是全仓
唯一一处**注释里写着"故意"的地方**：`RACE` 故意制造数据竞争，用来证明 `CONTENTION_LOCK` 真的
在挡东西。通常"故意"意味着不该动；这一次相反——**故意的是一种 UB**。

#### 一、7 处的逐点结论

| 行 | 形状 | 结论 |
| --- | --- | --- |
| 201 | `unsafe { ap_entry_gate[0] }` 读汇编符号 | 保留。改成 `fn ap_entry as usize` 能消掉它，但要推翻本文件"不依赖 fn 指针表示"那条注释，属单独裁决 |
| 285 | `limine::release_mp_cpu(..)` | 保留。FFI 写协议结构，没有替代品 |
| 561 / 637 / 859 / 877 | `RaceCell` 的 `unsafe impl Sync` + volatile 写 0 + 读 + 清 | **改**，见下 |
| 780 | `transmute::<usize, fn()>` | 保留。第二十片已把写侧做成 `AtomicUsize`，读侧要动相位协议才能消 |

#### 二、`volatile` 不是同步原语，数据竞争是 UB

C++/Rust 的内存模型里，两个线程对同一对象至少一个是写、且它们之间没有 happens-before，
就是 **data race**，而 data race 是 UB。`volatile` 只保证"这次访问不被省掉"，不建立
happens-before（`core::ptr::read_volatile` 的文档明确写着这不是同步原语）。

于是这段代码的处境是：**这件仪器只有靠 UB 才能工作**。而 UB 允许任何行为——优化器不但可以删
整个循环，还可以把"读—写"两次访问合成一次加法。那恰好是它最想做的变换，也恰好会把
`unlocked_lost` 变成 0，让"锁挡住了竞争"这句话失去证据。原注释写"必须 volatile，否则会被
折成一次 add"，说明作者知道这个风险；但 volatile 只能保住"这一处访问不被删"，保不住"两个
访问之间的关系"——何况 UB 一旦发生，整段程序已经没有语义可谈了。

反过来说也要诚实：**实践中它一直工作**。所以这不是"现在有 bug"，而是"这条判据的成立依赖
编译器不去利用 UB"。这类事只有两条路：修掉，或在文档里记成欠账。修掉更便宜。

#### 三、改法：`load` + `store(Relaxed)`

关键的一句：**丢更新来自"没有读改写"，不来自"没有原子量"。**

* `fetch_add` 是 RMW，丢不了 —— 原注释"换成原子量就丢不了"说的只是这一种。
* `load` + 一段 `tsc::spin` + `store` 是两次**独立**访问：两个 CPU 照样读到同一个旧值、
  各自写回同一个新值，丢得和以前一模一样。

内存序：这里**不需要** happens-before，要的正是"没有同步"。而"清零时没有人在里面""读数时
所有回执都到了"这两件事，由**已有的相位协议**保证（`PHASE` 的 Release/Acquire + `ENTERED` /
`DONE` 回执），这一片一个字没动。所以也不存在"把内存序降级"这回事：volatile 原来同样不提供
同步，现在只是把"每次访问都有定义"补上。

`#[repr(C, align(64))]` 保留：不占一条自己的 cache line，量到的会是 cache line ping-pong
而不是锁竞争。新增的 `fn race() -> &'static AtomicU64` **零 unsafe**（内部可变性由原子类型
自己提供，这正是它比 `UnsafeCell` 省事的地方），`bump` 与 `run_phase` 的四处调用点全部变成
安全代码。`smp` 7 → **3**，`U4` 归零。

#### 四、判据会自己证伪

`t_cross_cpu_lock_contention` 的返回式是
`unlocked_lost > 0 && locked_lost == 0 && wait_events > 0 && ack_timeouts == 0 && ...`。
所以"原子量会不会把丢数弄没"不靠我论证，三档 QEMU 直接给答案。本次三档（参与者 4，每 CPU
4000 轮，合计 16000）：

| 档 | 无锁丢数 | 有锁丢数 | waits | 上一片同档无锁丢数 |
| --- | --- | --- | --- | --- |
| 默认 | 3581 / 16000 | 0 | 1972 | 3467 |
| handles | 10375 / 16000 | 0 | 4127 | 3302 |
| framebuffer | 7341 / 16000 | 0 | 2176 | 7139 |

**丢数比例本身是噪声，不能当结论**：同一份代码在 handles 档上一片是 20.6%、这一片是 64.8%，
而代码路径一模一样（`mov` + `mov`）。相位对齐、AP 的 tick 相位、代码对齐都会挪这个数。
判据只用 `> 0`，这里也只把"三档都远大于 0、有锁都是 0"当证据。

栈水位三档与上一片逐字节相同（154 / 29,920 · 309 / 29,920 · 320 / 29,936）。

#### 五、记账

`arch/x86_64/smp` 7 → **3**（U4 4 → 0，U1/U2 不动），total 690 → **686**，U4 94 → 90。
`check-module-interfaces` 咬了一次：`arch.unsafe_scope` 里还写着 `arch/x86_64/smp:U1,U2,U4`，
重算已经没有 U4 —— 这正是它该做的事（"登记虚报"）。三处登记按老规矩同步：白名单的逐模块格与
`[unsafe-census]` 的全局汇总、审计表的汇总行与 `### arch/x86_64/smp` 整节、`unsafe_scope`。

**这一片对"主流"的答案**：在 C++/Rust 里要复现丢失更新，主流写法就是两个 `Relaxed` 的
`load`/`store`（或者更严格地说：任何"非 RMW"的一对访问），而不是靠 `volatile` 去制造一场
数据竞争。前者是定义好的行为，后者是 UB——两者在 x86 上生成的机器码一模一样，区别只在于
"编译器被允许做什么"。

### 附记一：`safe fn` 什么时候可以承载一个查不了的后置条件

第四十二、四十三片在收尾自查里发现一件事：这两片新写的 13 个函数中，有 5 个是
`safe fn` 返回 `&'static mut`（`tables_mut` / `fast_area_mut` / `snap_words` /
`regions_mut` / `boot_info_mut`），而它们的后置条件——"你传的必须是**你自己**那一槽"——
在类型上查不了，只能靠文档。这与本 ADR 在 `memory/heap` 里拒绝 `swap_link(p, v)` 的理由
（"安全函数接收任意地址并写进去属于 unsound"）看起来直接冲突。**冲突是真的**，`slot`
参数让它看起来像受控的，但没有改变"类型看不出调用者是不是主人"。

所以这一节把判据写死，以后照这三条判，不再凭感觉：

1. **后置条件能在调用图内一句话说清，并且有协议/时序在兜。** "只有槽主人写自己的槽"满足：
   写者只有 `init_cpu_tables`（本 CPU、IF=0）、`install_exception_stack`（同）、`set_rsp0`
   （上下文切换，必然在本 CPU）、`snap_words`（捕获入口，参数就是 `self_slot()`）、
   `regions_mut`/`boot_info_mut`（启动期单核 / AP 全停车之后）。
2. **违反它的后果必须是"静默数据损坏"而不是"当场崩"。** 这一条决定了**要不要加断言**：
   能当场崩的地方加断言（`set_rsp0` 加了），崩溃路径与最早期的引导路径**不加**——
   在捕获/NMI 里断言失败会把"抓不到现场"升级成"抓现场时机器直接死"，那不是加固是减分。
3. **换成 `unsafe fn` 或 guard 的代价明显大于收益。** 这里 5 处变 `unsafe fn` 是 +5 计数；
   guard 要重排 8 个调用点，而且在 `IF=0` 的建表窗口里比 `&mut` 更难写对。

三条都满足 → 允许 `safe fn` + 文档约定，**并且必须在 ADR 里点名**（就是这一节）。
任何一条不满足 → 老实写 `unsafe fn`，让调用点付那 1 个计数。`swap_link` 卡在第 1 条：
它没有任何"归属"可陈述，只有"本模块自用"；一个安全函数接收**任意**地址并写进去，
调用图里兜不住。

同一次自查还改了两处**不该那样写**的地方：

* **`isr_addr` 补上边界检查**：`unsafe { isr_table[v] }` 是"安全的 fn + 越界即 UB"，
  而它唯一的依据是"两个调用点都写成 `0..IDT_ENTRIES` / `0..32`"，这条依据写在注释里，
  编译器看不见。改成先 `assert!(v < IDT_ENTRIES)` 再读，`unsafe` 仍是 1 处，
  越界从 UB 变成一次带文件:行号的 panic（`IDT_ENTRIES` 是编译期常量，越界只可能是循环写错）。
  **这是唯一一处"白得的"加固**：总数与分类都不动，语义更严。
  （第一版写的是 `let table: &'static [u64; IDT_ENTRIES] = unsafe { &isr_table }; table.get(v)`，
  更短也更 Rust 味，但普查把它从 U1 挪到 U2 —— 分类规则认的是 `isr_table[` 这个形状，
  而不是"在不在读符号表"。总数不变、类别变了，对棘轮来说等于一次没必要的记账抖动。
  改用 assert，形状和类别都留原样。）
* **"那是观测"这句话删掉**：`tables()` / `fast_area()` 的初稿注释说跨槽读是"观测"。
  按模型它不是观测，是**非原子的读与写并发**；`Tables` 的字段是普通 `u64`/`u16`，
  TSS 布局由硬件钉死、做不成原子量，所以这一族只能按 Linux `READ_ONCE` 那类
  "声明接受的 data race"对待，不能写成合法读。今天的调用图里没有跨槽读，但注释必须先说对，
  否则下一个人会拿它当依据。

### 片 44：`#DF` 认栈溢出改用 CR2 作主判据（686 → 686）

第三十三片把 Linux `exc_double_fault` 的第一条判断照抄过来时，抄的对象是
`!user_mode(regs) && regs->sp < stack_base`。这次复核发现**抄错了读数**：
Linux 判栈溢出看的是 `get_stack_guard_info(cr2)` —— 谁被踩，不是 `sp` 掉到哪。
差别不在风格，在能回答什么：

| 读数 | 回答 | 局限 |
|---|---|---|
| `rsp < lo` | 栈指针越过了栈底 | 只说"越了"，不说踩到第几字节；而且情况 B 下这个 rsp 是**桩的** rsp，不是原现场 |
| `cr2` 落在 `[lo-PAGE, lo)` | guard 页被访问到了 | 依赖 CR2 是这一次故障写的 |

#### 一、判据

```rust
let guard = if lo == 0 { 0 } else { lo.wrapping_sub(PAGE as u64) };   // PAGE 是本文件常量（L12）
let guard_hit = guard != 0 && frame.cr2 >= guard && frame.cr2 < lo;
let overflow = !ring3 && guard_hit && frame.rsp < lo;
```

三条各自挡一类误判，一条都省不掉：

* **`!ring3`**：ring3→ring0 换栈之前出事时 `frame.rsp` 是用户栈，天然低于内核栈底。
  这条是第三十三片就有的，不动。
* **`guard_hit`**：CR2 直接指到踩的位置。SDM 写明 #PF 投递过程中再出一次 #PF 时
  CR2 会被新地址覆盖（即使结果升级成 #DF），所以这里读到的一定是最后碰到的那个地址。
* **`rsp < lo`**：**CR2 是粘滞的**。它只跟着 #PF 走；`#DF` 由 GDT/IDT 损坏、`#GP`
  升级、IST 栈自身出事等原因引起时，CR2 根本不会被更新，可能还留着很久以前一次
  用户态 guard #PF 的地址。只看 `guard_hit` 会把这类故障误报成溢出。两条同时成立，
  误报面比任何一条单独用小 —— 这是 Aurora 比 Linux 多出来的一道，理由是我们没有
  Linux 那套"整段 VA 只放栈"的保证。

`guard != 0` 只表示"这个槽位已经知道栈底了"（`KSTACK_LO` 是 0 时是"不知道"，
不是"没踩"），**不表示这条栈有真的 guard 页**：`guarded=false` 的槽位
（`.bss` 启动栈、idle 的静态数组）下面那一页可能落在别的静态量里。那种槽位本来
就不会因为踩穿而 #DF（邻居可写，只会静默改坏数据），所以 `guard_hit` 命中不了；
真命中且 `rsp < lo` 时，越界本身已经成立，判成溢出仍然是对的。

#### 二、日志：`低于栈底=` 改名 `漂移=`，并补 `guard=`

```
kernel stack overflow rip=... err=... cr2=... rsp=... 栈=... .. ... guard=... 漂移=N
```

改名是因为原来那个字段名会被读成"踩穿深度"。它不是：它只是 `lo - rsp`，
情况 B 下 `rsp` 是桩踩穿那一刻的 rsp，`漂移` 只能读成"越过了多少"；
**踩到哪要看 `cr2`**。补 `guard=` 是为了让"cr2 落在 guard 页"这句话在串口上
能人工复核 —— 否则读数里只有 `lo..hi`，判定依据看不见。

日志调用仍然只有一条：判据和字段都在同一次 `serial::line` 里改，
`arch -> diagnostics` 的环内边站点不增。

#### 三、顺带结掉的一条疑：stack probe 是开的

复核时把 `aurora-kernel` 反汇编了一遍（`llvm-objdump -d`，1500 万字符）：

* 全二进制 **52 个 4096 字节帧**，形态是 `subq $0x1000,%rsp` / `movq $0x0,(%rsp)`
  逐页重复，最后再 `subq $0x1d8` —— 这就是 LLVM 的 inline probe 循环。
* **产品路径最大静态帧恰好 4096**（`sched::user::load_into`），不超过一页。
* `sub rsp, reg` 形式的动态帧 **0 条**（Rust 没有 VLA，这里确认没有别的手写降栈）。

⇒ "一次性跳过 guard 页"在当前构建里不可能发生。这条挂了三片的疑可以结了。它的
意义不在现在，而在**将来**：真出现大于一页的帧时，探测循环会先踩到 guard 页，上面
那套判据才有机会开口；没有探测，栈会直接跳进邻居映射里静默改数据，判据再准也看不见。

**试过用配置钉，钉不上。** 在 `.cargo/config.toml` 里加 `"-C", "probe-stack=inline"`
之后 cargo 直接失败：

```
error: unknown codegen option: `probe-stack`
```

查 `rustc 1.99.1` 的 `-C help`，与栈相关的只剩 `-C no-stack-check`（标着 removed），
`-Z help` 里也没有 stack 项。也就是说这个 toolchain **没有可配的探测开关**：探测是
编译器的固定行为，不以"默认值"的形式暴露出来，所以既钉不住、也不会被谁改掉默认值
悄悄关掉。配置已撤回，重编后 ELF 摘要回到 `eadfe2d5`（与三档 PASS 那次逐字节相同）。

于是这条保证只剩两层：**本节这份二进制实测**，以及（可选）一道静态门禁。门禁的形状
与 Linux `objtool` 的 stack validation 同族：扫 ELF，禁止单条 `sub rsp, imm > PAGE`、
禁止 `sub rsp, reg`。代价是 `AGENTS.md` / `CONTRIBUTING.md` / `README.md` 里"56 道
门禁"要一起改成 57 —— 那是一条已登记的事实，先不擅自改，记进 `## 7 未决` 第 6 条。

#### 四、不做：从情况 B 复原第一次故障的 rip/rsp

情况 B（`#PF` 硬件帧压成功了，是桩保存寄存器时踩进 guard 页）下，第一次故障的
硬件帧确实还在已映射栈上，理论上能读回来。不做，三条理由：

1. **形状要先更正**：内核态 `#PF` 的硬件帧是 **4 个字**（`err`、`rip`、`cs`、`rflags`），
   不是 6 个。`SS`/`RSP` 只在特权级切换时压，内核栈上出的事没有换栈。
2. **"按 `#DF.rip` 落在 `isr_stub_14` 范围内算固定偏移"不可行**：踩穿可能发生在
   15 次 GPR push 的任何一次，成功了几次无从得知，偏移不定。唯一确定的做法是扫描，
   而扫描是启发式（栈上可能残留上一次栈用留下的同形字），结论只能是"疑似"。
3. **Linux 不做这件事**。`exc_double_fault` 打印 guard 地址与范围就收工。按本 ADR
   一贯的"用主流方式"，这里不发明新机制。真要做，前提是先有一条 ktest 锁住桩的
   压栈布局，否则以后改桩会静默失效。

#### 五、验证：判据打表、帧布局、新旧对照

判据抽成了纯函数 `trap::df_verdict(ring3, lo, cr2, rsp) -> DfVerdict { guard, guard_hit, overflow }`
—— 抽出来只为一件事：**能打表**。真踩穿一次就得停机；而"CR2 陈旧"那一格根本造不出来
（要先有一次与栈无关的 #PF 并被恢复，CR2 才会停在别处）。

用例 `t_df_stack_overflow_verdict`（`ktests/sched/sched.rs`）打六格 + 一组布局常量，
三档读数逐字一致：

```
df-verdict: 情况B=true 旧判据=true CR2陈旧新=false CR2陈旧旧=true guard命中未越界=false
            ring3=false 未发布=false 左边界=true 右边界=false 布局=true
            lo=0xffff80002041d000 guard=0xffff80002041c000 hi=0xffff80002042d000
```

| 格 | 输入 | 期望 | 说明 |
|---|---|---|---|
| ① 情况 B | `cr2=rsp=lo-8` | 真 / 旧也真 | 真踩穿，两套判据一致 |
| ② CR2 陈旧 | `cr2=0x4000_0000`, `rsp=lo-8` | **假 / 旧真** | 本片改判据的唯一理由，运行时能看到两者分道 |
| ③ guard 命中但没漂 | `cr2=lo-1`, `rsp=lo+64` | 假 | 只踩了 guard 页，帧没越界 |
| ④ ring3 | `cr2=rsp=lo-8`，`ring3=true` | 假 | 用户栈天然低于内核栈底 |
| ⑤ 栈底未发布 | 全 0 | 假且 `guard=0` | "不知道"不是"没踩" |
| ⑥ 边界 | `cr2=guard` / `cr2=lo` | 真 / 假 | 左闭右开 |

`lo`/`guard` 那两个数与启动日志 `boot stack: 数据区=[0xffff80002041d000..) guard=[0xffff80002041c000..)`
逐位相同 —— 判据读的那条栈就是它自己脚下这条。

**帧布局**一并钉住（`TRAP_FRAME_BYTES == 184`、`cr2@0`、`vector@128`、`rip@144`、
`cs@152`、`rsp@168`）：`isr_common` 按固定顺序压栈，`TrapFrame` 的字段顺序就是它的镜像。
改字段顺序而没改桩，判据会读到错位的 `cr2`/`rsp`，症状是"溢出认不出来"——这条断言让
那种改动当场变红。

**仍然没覆盖的**：那个 `serial::line("fatal", ...)` 出口本身。任何在通过的用例里打
`[fatal]` 的写法都会被第 56 道门禁（`check-fatal-in-pass`）判红，所以"打印这一行"的
端到端验证只能用"预期停机"的负样本档来做，那是另一件事。

#### 六、账

686 → 686。`arch/x86_64/trap` 仍是 U1 12 / U4 9，`[unsafe-census]` 两份汇总都不动；
第一版判据写的是 `crate::mm::PAGE`，被 `check-module-interfaces` 当场咬住
（`环内边 arch->memory 站点数 32 > 登记 31`）—— 一行代码就是一处新站点。改用本文件
L12 已有的 `PAGE`，值相同、站点为 0，棘轮不用动。这也是这条棘轮值钱的地方：
它管的是"依赖形状"，不是"改动看起来有多小"；
`unsafe-census.md` 里 `### arch/x86_64/trap` 的 21 行行号跟着这次插入刷新了一遍
（那张表的行号本来就已经落后源码 6~16 行，这次一并对齐）。
三档水位 29,952 / 29,952 / 29,968（上一轮 29,936 / 29,936 / 29,952）：各 +16，来自
`dispatch` 里多的一次 `df_verdict` 调用与它的返回值，帧上限再抬 16 字节（实测，未逐个归因）。
新增用例不含任何 `unsafe`，`ktests/sched` 的计数不动。

### 片 45：`fault-stack-overflow` —— 让 `[fatal]` 那个出口第一次被执行（686 → 686）

片 44 收尾时留了一条明账：`df_verdict` 有用例了，但 `serial::line("fatal", ...)` 这个**出口本身**
从未被任何一次运行执行过。原因不是缺用例，而是形状冲突 —— 通过的用例里一旦打出 `[fatal]`，
第 56 道门禁 `check-fatal-in-pass` 就把整档判红。所以这件事只能做成"预期停机"的负样本档：
一条新特性、一次真注入、一行新矩阵。

#### 一、注入形状：让它真的踩穿，而不是"看起来会踩穿"

`kernel/src/ktests/sched/sched.rs` 新增两样东西，都在 `#[cfg(feature = "fault-stack-overflow")]` 下：

- `eat_stack(n)`：`#[inline(never)]`，每层 `[0u8; 4096]`，**把 4096 字节真写一遍**
  （循环写满 + `black_box`），返回 `head.wrapping_add(eat_stack(n - 1))` 让递归不能变成尾调用。
- `t_stack_overflow_must_escalate()`：先 `log_warn!` 声明"这条用例按设计要停机"，再 `eat_stack(24)`；
  万一真返回了，`log_fatal!("竟然没踩穿")` 并 `false` —— 注入失效必须红，不能静默通过。

两个"看起来对、其实不成立"的写法被排除：只写 `buf[0]` 会被 LLVM 折成标量、把 4 KiB 帧消掉；
`#[inline(never)]` 但返回 `()` 的递归会被 LLVM 改成循环，栈一点都不长。启动栈 16 页
（`pages=16`，数据区 64 KiB），24 层 × 约 4.1 KiB ≈ 99 KiB，必然踩穿。

#### 二、这次走的是"情况 A"，不是片 44 推论里的 B

片 44 区分过两种形状：A 是压栈直接踩进 guard（`#PF` 帧压不进去 → 升级 `#DF`）；B 是 `#PF`
帧压成功了、桩保存寄存器时再踩穿。这次是 A：`sub rsp, 4096` 之后探测的第一条写指令就落在
guard 里，rsp 已经在 guard 内，硬件压帧失败。所以它验的是主判据那一条 —— "`#DF` 时 `CR2`
已指向 guard 页、`rsp` 也在 guard 内"，而不是需要复原首帧的 B 路径。

#### 三、矩阵接线（以及门禁第二次咬人）

`tools/aurora.py` 的 `cmd_test` 里加三处：一块注入、`rows` 一行、`logs` 一条。

- 注入：`ksv, ksrc, kslog = do_run(["fault-stack-overflow"], timeout)`，判定
  `ks_ok = ksv == "EXCEPTION" and "kernel stack overflow" in kslog and "guard=" in kslog and "漂移=" in kslog`。
- 行：`("内核栈踩穿点名guard页", ksv if ks_ok else "CONTENT-MISMATCH", ksrc, "EXCEPTION", 39)`。
  红了但没点名 ⇒ `CONTENT-MISMATCH`，这样"停机停错了"和"停机停对了但没说清为什么"分得开。
- `logs`：`"内核栈踩穿点名guard页": kslog` —— `check_matrix_wiring` 要求每行各拿自己那一跑的日志。

门禁咬的地方值得记一笔：`ks_ok` 最初写成括号折行，第一行是 `ksv == "EXCEPTION"`，而
`check_matrix_wiring` 的赋值正则 `^\s*(\w+...)\s*=\s*(.*)$` 把 `==` 前面的那个 `=` 当成了赋值，
报"`ksv` 接住 `do_run` 之后又被别的语句覆盖"。判定写法改成一行后即 ok。门禁本身没错 ——
它抓的是"判定变量被别人重算"，只是 `==` 和 `=` 在正则眼里同形；改判定写法比改门禁划算。

#### 四、实测读数

`aurora.py run --features fault-stack-overflow --timeout 240`，`判定=EXCEPTION qemu_rc=39`，
ELF 摘要 `41ce30aa06c8`，串口 `build/run-26569.log`：

```
[ktest] next t_stack_overflow_must_escalate
[warn] fault-stack-overflow: 这条用例按设计把启动栈踩穿（预期停机 39）
[fatal] kernel stack overflow rip=0xffffffff8008ea90 err=0x0 cr2=0xffff80002041cb78         rsp=0xffff80002041cb80 栈=0xffff80002041d000..0xffff80002042d000         guard=0xffff80002041c000 漂移=1152
[exit] qemu-exit=39
```

`cr2 = 0x...41cb78` 落在 `guard=[0x...41c000..0x...41d000)` 内，`rsp = 0x...41cb80` 也在里面，
`漂移 = lo - rsp = 0x480 = 1152` —— 与判据、与日志三处自洽。cr2 比 rsp 低 8，是探测写
（`sub rsp,4096` 之后那条 `mov`）落在 `rsp` 下方一个槽位造成的，不是异常。

三档回归：默认 109/109、handles 167/167、framebuffer 178/178，水位 29,952 / 29,952 / 29,968，
与片 44 逐字相同（新特性不在三档里，`cfg` 掉以后产物字节不变）。

#### 五、这次注入顺带暴露的：4 KiB 异常栈装不下这条致命路径

`kernel stack overflow` 那行打出来之后，串口上紧接着还有第二个 `#DF`：

```
[fatal] unexpected #DF rip=0xffffffff8005d690 err=0x0 cr2=0xffff80002042dff8         rsp=0xffff80002042e000 栈=0xffff80002041d000..0xffff80002042d000         guard=0xffff80002041c000 漂移=0
```

`rsp=0x...42e000` 正是启动日志里异常栈的底（`exstack bsp: guard=0x...42d000
stack=[0x...42e000..0x...42f000)`，1 页 4 KiB），而 `cr2=0x...42dff8` 落在异常栈自己的 guard 里。
也就是说：`#DF` 的处理路径（打两遍 `[cpu]` 诊断 + 崩溃记录）自己把 4 KiB 的异常栈踩穿了，
嵌套出第二个 `#DF`。结果仍然对（关键那行已打出、rc=39、`qemu-exit=39`），但这条路径
**本来不该有第二跳**；真正要命的话，丢掉的是 `crash:` 摘要（这次也确实没写进盘，不过那是
另一条既有的锁序告警：`Io(Denied("外层锁 rank 高于 XFER`))。

两个候选修法都没做，因为都会碰到既有契约，等裁决：
1. 异常栈从 1 页加到 4 页（4 → 16 KiB），与任务栈同款 guard 语义 —— 会改启动日志
   `exstack bsp: stack=[...)` 的区间，属日志契约；
2. 把致命路径里重复打两遍的 `[cpu]` 块去掉一半 —— 会改致命现场的行数，也属日志契约。

#### 六、账

686 → 686。新增的用例与注入函数不含 `unsafe`，`ktests/sched` 计数不动；`kernel/Cargo.toml`
多一条空特性 `fault-stack-overflow = []`；`tools/aurora.py` 多一块注入、一行 `rows`、一条 `logs`。
三档水位不变（29,952 / 29,952 / 29,968），说明这条注入完全没有进入产品路径的栈上限。

#### 七、补记：先去掉重复的那一半（片 45b）

裁决是"先做 2"：把致命路径上重复打两遍的 `[cpu]` 块去掉一半。改动只有一处 ——
`dispatch` 里 `#DF` 分支末尾那句 `dump_frame(frame)` 删掉，现场改由**致命出口**
（`main::exit_fatal_from_exception`）打一次。理由是分工：`dispatch` 只判定、只打那一条
`[fatal]`；打现场归出口。这也让 P3 的"终止路径延迟"回到文档写的样子 ——
`p3_record_fatal` 在出口里位于 `dump_frame` 之前，测的确实是"判定到可以停机"，不含打现场。

实测（`41ce30aa` → `20984f0e5e4f`，串口 `build/run-26573.log`）：每跳致命只留一组三行
`[cpu]`，顺序与内容不变。

**但嵌套没消掉。** 关键那行打出、一组 `[cpu]` 打完，仍然来了第二个 `#DF`：

```
[fatal] unexpected #DF rip=0xffffffff8005d6b0 cr2=0xffff80002042dff8 rsp=0xffff80002042e000
```

把这个 rip 拿反汇编对回去（`build/crash-20984f0e5e4f.elf`）：

```
ffffffff8005d6b0: callq 0xffffffff80002e10 <IrqSpinLock<driver::Table>::lock>
函数: DriverCtx::dma_do<...closure...>
```

吃穿 4 KiB 异常栈的不是诊断打印，是**崩溃记录写盘**那条路（`crash::dump_site` → 块设备
DMA → 取 `driver::Table` 锁），而且这条路最后还被锁序拒了
（`Io(Denied("外层锁 rank 高于 XFER"))`）—— 在 4 KiB 的 IST 栈上跑一趟注定失败的写盘，
这就是第二跳的全部来源。去掉一半诊断只是把入水点挪了几百字节，够不着。

结论：**选项 2 单独不成立**。它把冗余去掉了（该做），嵌套还得靠选项 1（异常栈加到 4 页）
或者把写盘从 IST 路径上挪走。见 `## 7 未决` 第 7 条。

三档回归：109/109、167/167、178/178，水位 29,952 / 29,952 / 29,968，与改前逐字相同
（这条路径不在任何通过用例的执行路径上）。686 → 686，`arch/x86_64/trap` 的站点数不变
（删掉的是一个调用，不是 `unsafe`）。

#### 八、补记：`#DF` 不落盘（片 45c）

裁决"继续"之后做的是选项 1 的替代形态 —— **不在 IST 上做块 I/O**。落点选在
`crash::dump_site` 入口：`site.vector == 8`（`DF_VECTOR`）就立起 `DUMPED` 旗、打一行
warn、返回 `Err(StoreError::SkippedIst)`，**不推进** `STAGE_DUMPSITE_ENTER`。

三个细节值得写下来：

- **旗子先立**。`exit::finish(ExceptionFatal)` 会走 `ensure_dumped`；不先立旗，它就拿
  `vector = 0` 再跑一趟完整 `dump`，把这里省下来的栈原样花掉 —— 等于没改。
- **`#DF` 是唯一挂在 IST1 上的向量**（`trap` 侧 `v == 8 ⇒ ist 1`，NMI 走 IST2）。把判据
  放进"落盘"这个动作里，而不是放进出口：判据与它保护的动作在同一个函数，以后谁改这条路径
  都绕不开它。
- **不推进 stage=2**。那一格的定义是"进了 `dump_site`，在走栈、取日志环、写盘之前"，
  我们没进那一段。表里留下来的是 stage=1（致命入口，带向量 8 / rip / cr2 / rsp）与
  stage=4（出口），中间两格本来就是"没走"。

主流对照：Linux 的 `exc_double_fault` 只打印 + `die()`，pstore/ramoops 落的是**保留内存**，
不是块设备 —— 我们的"保留内存跨重启"那一半在 M7（ADR-079 也记了 QEMU 量不出来）。所以这一步
的净效果是明确的取舍：**`#DF` 放弃盘上那条记录**，换取"一跳收 + 两处证据"（串口一行 +
无锁现场表）。

实测（`build/run-26577.log`，ELF `e6e35d7f72fc`）：

```
[fatal] kernel stack overflow rip=0xffffffff8008ebc0 cr2=0xffff80002041cb78 rsp=0xffff80002041cb80 ... 漂移=1152
[cpu] vec=8 ... / [cpu] cr2=... / [cpu] rsp0=...          ← 一组，三行
[warn] crash: #DF 现场不落盘（IST 栈 4 KiB，块 I/O 路径实测 2 KiB+），只留串口这一行与无锁现场表
[exit] qemu-exit=39
```

第二跳 `unexpected #DF` 消失，停机形状回到"一跳一出口"。而且这条判据已经**进了矩阵**：
`内核栈踩穿点名guard页` 那一行现在多一条 `"unexpected #DF" not in kslog` ——
片 45 的发现从此是被断言盯着的，不是被记着的。

代价与残余（都写进 `## 7 未决` 第 7 条）：`#DF` 的 `crash:` 摘要与日志尾从此不落盘；
要把它补回来只有三条路 —— IST 加到 16 KiB（改启动日志区间）、切专用崩溃栈（动汇编，
禁改区）、保留内存延后落盘（M7）。

三档回归 109/109、167/167、178/178，水位 29,952 / 29,952 / 29,968，与片 45b 逐字相同；
ktests 用例数与 `arch/x86_64/trap` 的 unsafe 计数都不动（新增的是 `StoreError` 一个变体与一条早退）。

### 片 46：`boot/limine` 的 memmap 两张表收进 `PtrArray`（686 → 684）

先把这 9 处普查了一遍，逐条问"有没有主流写法能收"。结论是**只有两张 memmap 表能收**，
其余 7 处是"契约本身"，收不动也不该收。

#### 一、9 → 7：能收的那两处

`read_initrd` 的包含判定（`unsafe { &*e }`）与 `framebuffer_memmap`（`e.as_ref()`）原来各有
一处解引用，第二十七片的记录里给的理由是"`mmap` 的类型是 `&[*const MemmapEntry]`，经
`BootInfo::mmap_entries` 交给 `mm`（禁改区），这张表动不了形状"。

这条理由只对了一半：**形状动不了，不等于解引用动不了**。禁改区定死的是"交给 `mm` 的必须是
`&[*const MemmapEntry]`"，不是"每个消费者都得自己 `unsafe` 一次"。第二十七片那个
`PtrArray<T>` 就是为这个形状写的，它只存 `base`/`len`、不解引用，构造是安全函数：

```rust
let contained = PtrArray::new(mmap.as_ptr(), mmap.len()).iter().any(|e| { ... });
for e in PtrArray::new(entries.as_ptr(), entries.len()).iter() { ... }
```

两条前提（元素是指针、长度由响应给出、内存在内核生命周期内稳定）从此只在那一个类型里交代一次，
两处 SAFETY 说明各归一处，两处 `unsafe` 消失。

#### 二、剩下 7 处为什么不改

| 处 | 形状 | 为什么不收 |
|---|---|---|
| 166 | `path.add(n).read_volatile()` | **不能**并进 `read_printable_bytes`：那条路径要允许非 ASCII（limine.conf 的路径前缀可以是中文），只收 ASCII 就不等价 |
| 311 | `response<T>()` 的 `as_ref` | 每个响应访问的**唯一**入口，已经是最小 |
| 347 | `PtrArray::get` 的 `(*base.add(i)).as_ref` | 五张表共用，就是上面那条"只交代一次"的落点 |
| 369 | `read_printable_bytes` 的读 + 造切片 | 同一个块，拆开只是多一个声明点 |
| 552/557 | `release_mp_cpu` 的 `unsafe fn` 与"写字段 + release 发布" | 签名收 `*mut MpInfo` 是在**表达前提**；改收 `u64` 能让声明消失，但前提也从签名里消失了（而 `Mp::cpu_ptrs` 存整数正是为了避免"看起来像合法引用"的错觉） |
| 638 | `memmap_slice` 的 `from_raw_parts` | 边界（非空、1..=4096）已经判在同一个函数里，已是最小 |

换句话说：这一片之后，`boot/limine` 里每一处 `unsafe` 都是**加载器边界本身**，
而不是"同一个前提被五个消费者各写一遍"。

#### 三、验证

四档都跑（新增一档 `s2-initrd`，因为 `read_initrd` 只在它里面编进来）：

| 档 | 用例 | 判定 | ELF |
|---|---|---|---|
| 默认 | 109/109 | PASS(33) | `47f3bec2fd6a` |
| handles | 167/167 | PASS(33) | `a47a1ba3e6b9` |
| framebuffer | 178/178 | PASS(33) | `16d2dbf9e348` |
| s2-initrd | 199/199 | PASS(33) | `e8be0e84d340` |

- 默认/handles/fb 的 `memmap entries = 39` 与上片逐字相同，帧缓冲档的
  `frame: 地址 memmap基址=0x80000000 ...` 照常。
- `s2-initrd` 档动了 `read_initrd`：`s2-initrd: root=ro entries=6 init_size=161592
  init_sha=b6be0747323c43ea ... ⇒ true` —— 模块是按新路径找到的（找不到就 `None`，
  那行不会出现）。
- 水位 29,952 / 29,952 / 29,968、s2-initrd 31,456，全部与上一片逐字相同。

#### 四、账

686 → 684，`U2 164 → 162`；`boot/limine` 9 → 7（U2 5 · U3 2）。两份账
（`unsafe-census.md` 与 `unsafe-whitelist.toml`）同步，`check-unsafe` 双向对账通过。

### 片 47：`sched/mod` 的 18 处结构性 unsafe 与 `user/runtime` 的 SI 页读者（684 → 675）

两件事：把 `sched/mod` 的 35 处逐点判完（**一行没改**），再收 `user/runtime` 里唯一可收的那一簇。

#### 一、`sched/mod` 35 处：U4 那 18 处全是结构性的

| 组 | 处数 | 行 | 为什么不改 |
|---|---|---|---|
| `QueueCell` 三件套 | 3 | 1362 `impl Sync`、1383 `Deref`、1390 `DerefMut` | `IrqSpinLock<()>` 保写权、`UnsafeCell<RunQueue>` 保"跨核弱读不取锁"。换成 `IrqSpinLock<RunQueue>` 就没有弱读了——下面 14 处诊断读得全去等锁 |
| 跨 CPU 弱读 | 14 | 1607 / 1966 / 1986 / 3235 / 3244 / 3261 / 3273 / 3306 / 3318 / 3367 / 3410 / 3421 / 3434 / 3442 | 每处只读一个 `Copy` 字段（`u32`/`u64`/`bool`），是 ADR-047 写明的弱读；读的时候写者可能正持锁 |
| `IdleStackCell` | 1 | 2107 `impl Sync` | 每 CPU 一块静态栈，`init_idle` 在跑 |

U1 那 7 处是三支 `mov {}, rsp` 探针、`int VEC_RESCHED`、`hlt` 这一类裸指令；U2 那 10 处是栈填充/扫描（必须写字节）、合成帧写入（帧还没有类型的时候写 `u64`）、`read_volatile` 取 rflags。两者都没有"主流且不降保证"的收法。

**被否的三种改法**（都不要重试）：

1. 14 处弱读收成一个返回 `&'static RunQueue` 的访问器——把"单字段弱读"升级成"整结构引用与写者 `&mut` 并存"，是更强的 UB 声明，拿更弱的保证换计数；
2. 用 `IrqSpinLock::try_lock` 取快照——诊断读恰恰发生在"别人（可能就是本 CPU 的 ISR）正在持锁"时，`try_lock` 会在最需要它的那一刻失败；
3. 字段全改原子量——属主侧就得跟着全原子化，热路径变慢，换来的只是计数。

#### 二、`init_idle_task` 不是死代码（BACKLOG 那条记错了）

`BACKLOG.md` 有一条"**死代码待清**：`init_idle_task()` 全仓零调用者"。核查后**不成立**：它挂在 `SchedHooks` 表上（`sched/mod.rs:3744` 装表、`arch/hooks.rs:25` 是字段、`hooks.rs:102` 是默认桩），真正的调用点是 `arch/x86_64/smp.rs:427` 的 AP 启动第 5 步——**函数指针调用**，所以 `grep 'init_idle_task('` 搜不到。删了它，AP 就不登记空闲上下文，那条 CPU 永远不换人。`git log -S` 显示装表与调用都是 ADR-161 时期就在的，不是后来接上的。

#### 三、`user/runtime`：SI 页读者 15 → 1

`handle_of_role`、`args_at`、`find_role` 原来各自 `read_unaligned` 逐字段读 StartupInfo 页（5 + 4 + 6 = 15 处），而且前两个是同一段代码的两个副本（一个把 `nhandles` 夹到字面量 16、一个夹到 `MAX_STARTUP_HANDLES`，值相同）。

改法：一处 `unsafe fn si_page(si_va) -> &'static [u8]` 拿整页切片，之后全走 `si_word`（`page.get(off..off+4)?` + `u32::from_le_bytes`）与 `si_lookup`（两个入口的共同实现）。字节切片没有对齐要求，原来"描述记录 16 字节对不齐、只能 `read_unaligned`"这条理由随之消失；越界从"靠内核背书"变成"切片自己回 `None`"。

契约没动：三个 `pub unsafe fn` 的签名与 `# Safety` 一字不改——"`si_va` 是内核映射好的那一页"仍由调用方担保。

#### 四、没改的那 61 处 `unsafe { syscall_abi(…) }`

`syscall_abi` 是 `unsafe fn`（`int 0x80` 传输层），每个系统调用一个 safe 封装，封装里那个 `unsafe` 块各自带着本地事实（"`buf` 是真实切片派生的指针"）。**没有收**：唯一能收的写法是把它降成 safe 或加一层 safe 包装，而包装层拿到的是 5 个 `u64`，查不了"指针必须指向本任务可访问的用户内存"——那样这条前提就变成没人担的空话。rustix/libc 也是这个形状：传输层 unsafe、类型层 safe。

#### 五、验证与账

- 四档：默认 109/109、handles 167/167、fb 178/178、s2-initrd 199/199，全 `PASS(33)`；水位 29,952 / 29,952 / 29,968 / 31,456，与上一片逐字相同。
- `user/runtime` 被 echo 链进去，`echoargs.elf` 从 742,272 长到 742,384（`b4fa3749…`），按 ADR-717 的三点对账重钉：`docs/pkg/commands.json`（`bytes` + `elf_sha256`）、`FAT_RW_EXPECT`（卷长 1,082,368 不变，sha → `1c8015e9…`）。
- 账：`user/runtime` U1 8 → 9、U5 76 → 66；总计 684 → 675（U1 145 → 146、U5 234 → 224）。`unsafe-census.md` 的 `### user/runtime` 逐处表按新行号重排。56 道门禁全 `ok`。

### 片 48：`auicalc` 的七个静态宿主收成一个 `SingleThreaded<T>`（675 → 671）

#### 一、形状：七份一模一样的论证

`user/auicalc/src/main.rs` 里七个缓冲（脏矩形、输入路由、合成器、64×64 合成缓冲、两个 32×32 表面、三棵树）各写一遍
`struct XCell(UnsafeCell<T>)` + `unsafe impl Sync for XCell {}` + `// SAFETY: 单线程…`，合计 7 处 impl + 9 处 `&mut *X.0.get()`。

它们必须放静态量（`_start` 的用户栈只有 16 KiB，ADR-480/629/654/655 各有撞穿实测），而 `static` 要求 `Sync`；
`Sync` 唯一的依据就是同一句话："ring3 不开线程，程序只有 `_start` 一个执行流"。七份论证里没有一份说了别的事。

#### 二、改法：一个类型、一句论证

`struct SingleThreaded<T>(UnsafeCell<T>)` + 一个 `unsafe impl<T> Sync` + 一个 `unsafe fn get(&self) -> &mut T`；
七个类型变成别名（`type RectCell = SingleThreaded<DirtyRect>` 等），九个取用点从 `unsafe { &mut *X.0.get() }` 变成 `unsafe { X.get() }`。

`get` 仍是 `unsafe fn`：它返回 `&mut`，而"别把上一次取到的引用留到下一次取用之后"这条在函数体内查不了，只能由调用点写 `unsafe` 担。
没有降成 safe —— 附记一那条纪律（safe fn 不能承载查不了的后置条件）。

#### 三、一处形状变化：`RECT` 的 volatile 读写

原来 `RECT.0.get()` 直接是 `*mut DirtyRect`，`.write_volatile/.read_volatile` 是裸指针方法；现在 `get()` 给 `&mut DirtyRect`，
这两行改成 `core::ptr::write_volatile(RECT.get(), …)` / `core::ptr::read_volatile(RECT.get())`。语义不变（volatile 访问 + ADR-480 的静态位置）。

#### 四、账

U4 16 → 3（七个 impl 收成一个，九个取用点换了类别）；U5 41 → 50 是同一批块从"裸解引用"变成"调用块"，不是新增 unsafe。
`user/auicalc` 63 → 59，总计 675 → 671（U4 90 → 77、U5 224 → 233）。

#### 五、验证

默认 109/109、handles 167/167；`t_auicalc_container`、`t_auicalc_executes` 逐条 ok（这两条在每一档都编进来——`diag/mod.rs` 里没有 cfg，所以默认档就是端到端）；
水位 29,952 / 29,952 与上一片相同；56 道门禁全 ok。`kernel/fixtures/auicalc.elf` 随构建刷新。

## 6 迁移与回滚

迁移是机械的：包装类型 + `unsafe impl Sync` + 独立锁 → `IrqSpinLock<T>`，调用点
`unsafe { &mut *X.0.get() }` → `guard.get()`。回滚 = `git revert` 单个切片，
不涉及盘上格式、不涉及 ABI。

## 7 未决

-1. **内核任务栈（`STACK_PAGES = 4` 页）装不下 `SYS_PROCESS_START` 那条链**
   （第二十九片发现，未修，涉及禁改区）：

   `--features framebuffer` 三跑一崩，`vec=8`。把 `rip` 对同一份 ELF 的 `.symtab` 查出来是
   `time::timer::on_tick + 0x12`（函数序言），`cr2 = rsp - 8`、`err=0x0`、`pf_stale_hits=0`。
   崩溃日志给的几个数拼起来就够了：

   * `rsp0 = 0xffff8000_30858ff0` ⇒ 该任务 `stack_hi = 0x...859000`，
     `win.0 = stack_hi - 5*4096 = 0x...854000`（`spawn_inner`：`map_lo = win.0 + PAGE`，
     第一页留 guard；`STACK_VA_PAGES = STACK_PAGES + 1`）；
   * 栈页 = `[0x...855000, 0x...859000)` = **16 KiB**（4 页）；guard = `[0x...854000, 0x...855000)`；
   * `cr2 = 0xffff8000_3084ac88` 比 guard 起点还低 `0x9378`（37,752 字节，约 9.2 页）。

   也就是**这条栈被用掉了 `0x859000 − 0x84ac88 = 0xE378` = 58,232 字节 = 14.2 页**，
   而它只有 4 页。越过的九页多是别的任务栈（已映射、可写）⇒ **静默写坏**；
   再往下撞到未映射页才 fault，而 PF 在一条已经坏掉的 `rsp` 上二次压栈 ⇒ `#DF(8)`。
   `QEMU_MEM=512M`、HHDM 只覆盖到 `0xffff8000_20000000`，所以 `0x...84ac88` 不是 HHDM 别名，
   而是 `alloc_va_range` 的内核 VA 区（起点 = `align_up(hhdm + max_phys)`）。

   **是哪条链**：`t_syncprobe` 的 `sync_worker`（`sched::spawn`，4 页栈）里调
   `syscall_dispatch(SYS_PROCESS_START)`，那条链走 ELF 加载。同族的读数早就写在
   `sched/mod.rs:49-52` 上：`fs-open` 档 ring3 打 `sys_file_open` 那条链用到 **16,760 字节**，
   已越过 4 页（16,384）——当时的修法是把 **ring3 陷入用的栈**（`USER_KSTACK_PAGES`）提到 8 页，
   **内核任务栈 `STACK_PAGES` 一个字没动**，注释明写"不能整体改成 8：
   会让 `t_q2_workload_slots` 的回基线从相等变成少一格（BACKLOG §335 实测）"。

   所以这不是"偶发崩溃"，而是**一条一直在溢出、只是没每次都撞到洞的栈**：
   `--features framebuffer` 的 VA 布局让它这次撞上了。默认档与 handles 档那两跑
   很可能同样溢出了 58 KiB，只是写坏的那几页没人在用——**这一点比崩溃本身更值得担心**。

   **为什么本片不修**：涉及 `sched`（栈页数）与 `mm`（VA 分配），都在硬约束 1 的禁改区；
   而"把 `STACK_PAGES` 改成 8"这条路已被 `t_q2_workload_slots` 的实测堵住。
   真正该做的是把那几帧的峰值压回去（`sched/mod.rs` 注释自己写着"记为欠账"），
   那是独立一片的量。

   **栈余量已修（第三十一片）**：4 页栈的真实峰值是 15,032 / 16,384 = 91.7%（handles 档），
   余量只剩 1,352 字节；`STACK_PAGES` 已提到 8 页（32 KiB），三档复跑全过且没有一条打到 75%。
   所以「为什么会开始踩」有了答案：**余量太薄**。
   **仍未解释的是踩穿之后那 58 KiB**：从 guard 页往下九页多是别人的映射，为什么持续可写、
   为什么 `cr2` 会落到 `stack_hi - 58,232`。

   **2026-12-14 用 `-d int` 追了一次，结论是「当前代码上不可复现」**。把 `STACK_PAGES` 临时改回
   4 页、`--features framebuffer` 连跑 12 次（6 次带哨兵填充，6 次把 `stack_fill` 改成空操作），
   **12 次全部 177/177 PASS**。所以「哨兵填充把崩溃掩盖了」这个假设也被否证——不填也不崩。

   手段与判据留在这里，将来复现时可直接用：

   * 挂 trace：`$env:AURORA_QEMU_EXTRA="-d int -D H:/aurora-os/build/int.log"`，再跑
     `aurora.py run --features framebuffer`。**它几乎不改时序**（33.4s → 33.7s），
     但一跑 56 MB / 894k 行，跑完要立刻解析，别在磁盘上堆。
   * 解析：`v=0e` 是 `#PF`、`v=08` 是 `#DF`；每发带 `err`/`cpl`/`IP`/`SP`，**不带 `cr2`**
     （`cr2` 只能从内核自己的 `[fatal] unexpected vector=8 ...` 那行读）。
   * 那一跑的向量分布：`v=80` 32,484、`v=f1..f3` 7,957、`v=20` 1,698、`v=0e` **15**、`v=21` 5。
     15 次 `#PF` 全是用例故意触发的（`err=0x4/0x6/0x14/0x15` 带 `cpl=3`，`err=0x0/0x1` 是内核探测），
     `SP` 全在 `0xffffffff81e6xxxx` 或用户栈，**没有一次落在守卫页附近**。

   结论：**这条崩溃与代码布局绑定**。片 29 那次是 `537045a8469c`，之后 `sched/mod.rs` 又动了几十行，
   现场已经没了（那份 ELF 也被覆盖）。所以给 `aurora.py` 补了一条**崩溃现场留存**：
   判定非 PASS 时把当次 ELF 与串口日志拷成 `build/crash-<sha12>.elf/.log`——下次再现时
   符号化要用的 `.symtab` 就在那里，不会再被下一次重编译覆盖。

   **机制找到了（同日下午，读 `trap.rs` 得到）：`#PF` 没有独立栈。**
   `trap.rs:370` 只有一行 `let ist = if v == 8 { 1 } else { 0 };` —— 只有 `#DF`(8) 挂在 IST1 上，
   `#PF`(14) 的 `ist = 0`，也就是**沿用当前的 rsp**。于是整条链是闭合的：

   1. 任务栈踩到 guard 页 → `#PF`；
   2. CPU 要在**已经落在 guard 页里的 rsp** 上压异常帧 → 又一次访问未映射页 → 二次 `#PF`；
   3. 二次故障期间 CPU 转 `#DF`(8)，而 `#DF` 走 IST1（独立 4 KiB 栈）⇒ 这时才报得出来；
   4. 所以崩溃日志里 `pf_stale_hits=0`（PF 那套逻辑一次都没跑到），而 `rsp/rsp0/cr2` 差出好几页
      —— **那个 58 KiB 不是「一次踩穿多远」，而是二次故障期间 PF 入口在坏栈上又滑了多远**。

   这也把两件事分清了：§5 第三十一片量到的「栈余量只剩 1,352 字节」是**真问题**；
   「踩穿 58 KiB」是**假问题**（它是二次故障的漂移量）。只要踩到 guard 一次，就必然升级成 `#DF`，
   中间没有任何人有机会报一句「栈溢出」。

   **修法方向（未动，`trap` 属硬约束 1 的禁改区，需裁决）**，两条：

   * 把 `#PF` 也挂 IST（`v == 8 || v == 14` 共用一个槽）——字面上只改一行，但 `TrapFrame`
     从此不落在任务栈上，`t_user_roundtrip` 那条「帧必须在内核栈上」的检查
     （`frame >= kstack_lo`）与 `context_load` 的续跑点都会跟着变，代价远大于一行；
   * 保留 IDT 现状，在 PF 汇编桩的**头几条指令**里把 rsp 换到 IST1 栈顶、再把原 rsp 存进帧。
     这是 Linux 那种「异常栈」的形状，但要在汇编桩里动，属于 `trap` 的核心路径。

   两条都不是「顺手改」的量。当前的处理是：`STACK_PAGES` 已从 4 提到 8，把踩到 guard 的概率
   从「余量 8.3%」压到「两倍以上」，但**这不是根治**——根治要等上面两条之一。

   **方案二试过了，被实测否决（2026-12-14 晚，已回退）。** 按"Linux 的 sync_regs 形状"落了
   一版：`#PF` 的门挂 IST1（`let ist = if v == 8 || v == 14 { 1 } else { 0 };`），再写一条
   专用桩 `isr_stub_14`，入口把 96 字节（5 个 GPR 暂存 + 7 个帧字）搬到 `fault_rsp - 96`，
   搬完 `rsp` 正好停在 vec 那一格，`isr_common` 再压 16 个字就还原成"不用 IST 时逐字节同一位置"。
   编译过，跑起来 `判定=EXCEPTION qemu_rc=39 用时=3.9s`，崩在 `t__user_pointer_checks` 之后。

   现场（这次是 `aurora.py` 新加的崩溃留存第一次真派上用场，`build/crash-ac22405f89e8.*`）：

   ```
   #PF 帧搬回任务栈失败：目标地址不可写 rsp=0xffff80002041df90 cr2=0x100101f78 err=0x3
   ```

   **先证明 IST 本身是好的**：临时加一行打印读回来是
   `idt14_low=0x80048e010008e289 ist_bits=1 tss_ist0=0xffff80002041dff0` —— 门的 IST 位是 1，
   TSS.IST1 也是有效地址，CPU **确实切了栈**（`rip` 落在 `isr_stub_14+0x2e`，正好是 `rep movsq`
   那一条）。所以错的不是 IDT，是**搬家的目标**。

   **错在哪**：`fault_rsp` 不一定是内核栈。这一次 `cr2=0x100101f78`、`err=0x3`（页存在、写、用户），
   是**用户程序写自己的栈页**——于是 `fault_rsp=0x100101fd8` 是**用户栈**，`- 96` 还是用户页，
   `rep movsq` 当场二次故障。Linux 的 `sync_regs` 搬到的是 `task_top_of_stack`（**任务内核栈顶**），
   不是"故障 rsp 下方"，这一点是我上一轮看漏的。

   **更要紧的是三条契约冲突**，它们说明"给 `#PF` 挂 IST"不是一片能收的量：

   1. **iretq 不恢复 rsp**：IST 门压了 SS:RSP，但对 ring0→ring0，`iretq` 只弹 3 个字，
      弹完 `rsp` 仍停在异常栈上 —— 内核会带着一条每 CPU 共享的栈继续跑，下一次异常就覆盖它。
      要么搬帧，要么在出口手工改 rsp，两条都得动 `isr_common`；
   2. **`preempt_point` 会丢弃抢占**：它在 `sched/mod.rs:3345` 用
      `frame >= t.kstack_lo && frame < t.kstack_hi` 认"帧是不是在本任务栈上"，
      帧一旦留在异常栈上，这一条必然 false ⇒ 本次抢占被丢掉（`need` 还会被顺手清掉）；
   3. **`park_current` / `exit_park` 依赖帧的位置**：它们改 `frame.rip/cs/rsp` 让 `iretq`
      落到内核落脚页，前提是帧本身就在任务栈上。

   搬帧能解 1，但解不了 2 和 3；而搬帧在 ring3 故障上必须搬到"内核栈顶"，那个值在 `sched` 手里
   （`tasks[slot].kstack_hi`），`arch` 拿不到 —— 除非再开一条 hook，那又是一片。

   **所以这一版整体回退，`trap.rs` 与 HEAD 逐字节一致。** 结论不是"IST 不行"，而是
   **"PF 挂 IST 要先回答 `preempt_point`/`park_current` 的帧语义，那是一个决策不是一次机械收拢"**。
   下一片如果还要碰这条线，入口应该是先定"异常帧在异常栈上时，抢占与收尸怎么办"。

   顺带两条这次学到的、与 IST 无关的事实：

   * `#PF` 挂 IST 之后，`frame.rsp` 从"ring0 故障时的栈上残留"变成**真实故障 rsp**（CPU 用 IST 必压
     SS:RSP）。这是净收益，只是这一版没用上；
   * `frame.ss` 在日志里读出来是 `0x0` 而不是预期的 `0x10` —— 这一条**没有解释**，记在这里备查，
     它是下一次动这条线时的第一个要量的数。

0. **`validate_free` 要不要加 `p % cls == 0`（第二十六片带来的外部建议，暂不做）**：
   槽位是按大小类对齐切出来的，如果 `dealloc` 的调用方传错了 `size`，槽位会被放进错的大小类，
   而现有的范围检查（`[base, bump)`）查不出这件事。加上取模检查能当场拦进 L4。
   **不做的理由**：它挡的是违反 `GlobalAlloc` 契约的调用方 UB——`dealloc` 的签名已经把
   "`layout` 必须与 `alloc` 时相同"写进契约，再验一次是把编译器该管的事搬到运行时；
   而且它一处 unsafe 都不减，与本 ADR 的形状无关。如果以后出现真实的"传错 size"故障，
   这条会重新变成"值"，那时再加。


1. **剩下那些模块的形状已经枚举完，且都不属于"机械迁移"**：
   - ~~`driver/mod`（U4 17）：`DriverCtx::mmio_of` 返回抹平生命周期的 `&'a MmioEntry`，
     锁一加引用就出不来 ⇒ 需要返回快照，属 API 形状变更~~ —— **第十八片做掉了**。
     "返回快照"不用改公开 API：`mmio_do` 是私有闭包入口，公开方法返回的全是标量。
     真正的成本只有一处：`probe_device` 必须把 8 个 `Copy` 表项快照到栈上再出锁。
   - ~~`irq/mod`（9）：SAFETY 明写"读表方 `dispatch` 在 ISR 里只读函数指针并原子自增"，
     强行加锁会与任务上下文的 request/revoke 互等~~ —— **第十七片推翻了这条判断**。
     它不是"不能加锁"，而是"当时的锁形状不允许在锁内调 handler"。把计数搬出 `Entry`、
     锁内只复制一个 `fn` 指针，ISR 取锁就没有任何互等面。**这条经验可以复用**：
     判断一张表能不能进锁，看的不是"读方在哪个上下文"，而是"临界区里会不会调到别人的代码"。
   - `network/arp_table`（6）、`security/cred`（7）：**当前完全无锁**（"单核初期内核、
     调用点都在内核串行上下文"），改它们等于给无锁表加锁并新增锁序风险，是决策不是迁移；

   - `sched/mod`、`memory/mm`、`arch/trap`：硬约束 1 禁改。
   已清的：`filesystem/*`（五块全 0，第五块 `fs_open` 是第二十四片）、`arch/hooks`（第二十四片，
   3 → 0，整文件 forbid）、`time/timer`、`network/socket`（U4 0，整文件 forbid）、
    `bus/acpi`（U4 0）、`bus/pci`（U4 0）、`irq/mod`（第十七片，9 → 0）、`display/frame`（15 → 7，剩 7 处 MMIO volatile，
   归方案 2 的 `Mmio<T>`，见下面第 3 条）、**`driver/*` 整棵树**（第十八片 `mod` 17 → 0、
   第十九片 `ahci` 4 → 0；`driver/mod.rs` 上有 `#![forbid(unsafe_code)]`，管五个文件，
   新增子模块自动被管——这是本 ADR 唯一一处"子树级"清零）。
2. **`Once<T>`（第七片）与 `PerCpu<T>`（第二十片）都已落地**：`arch/x86_64/smp` 的
   `AP_ARGS` 已经换过去（17 → 11）。两者的宿主证据分别是 `crates/host-once` 的七条与
   `crates/host-percpu` 的九条，都在 miri 下跑。`PerCpu<T>` 当初卡在"搬不进宿主"——
   它要读 `cpu_slot`，那是内核态概念——最后选的就是"可注入当前 CPU 编号"那条路：
   `cpu` 由调用方给，类型本身不知道"当前 CPU"，于是它能被宿主完整引用。
   **代价写明了**：`get(cpu)` 里"这个 cpu 是不是当前 CPU"验不了，只能靠调用点自律。
   下一步能用它的地方：`arch/x86_64/apic` 的每 CPU 状态；sched 的每 CPU 运行队列在禁改区。
   第二十一片又给 `Once<T>` 添了一个调用点：`arch/x86_64/apic` 的 `STATE_COPY`
   （`UnsafeCell<Option<State>>` + `unsafe impl Sync` + `AtomicU64` 哨兵 → 一个 `Once<State>`）。
   那个哨兵是这条经验的第三个例证：**"同一个事实有两个来源"比"数据在锁外面"更难发现**，
   因为两边单独看都对，只有它们不一致时才有问题，而没有断言会红。
   `Once<T>` 自身还缺两件：`get_or_init(closure)`（当前调用点都是启动期一次性写，用不上）与
   `Drop`（全是 `static`，掩盖了"泛化到栈上会泄漏 `T`"这件事）；两者都还没做，也还没被需要。
3. **MMIO 类型化**：第十一片落地了它的**底座** `MmioWindow`（带检查的窗口视图，
   六个标量方法 + 两个批量写）。还缺的是"寄存器位域"那层——`ReadWrite<u32, AhciPortReg::Register>`
   这种按寄存器拆类型、自带保留位检查的写法，要等第一个真需要它的驱动（`driver/ahci` 现在
   走的是 `MmioRegion::read32` + 自己的 `const` 偏移，够用但没类型保护）。
   字节结构 `FromBytes`、`arch/instructions.rs` 集中包装都还没做，各自要独立切片；
   `memory/mm` 的 105 处要等这些前置。
4. **`check-unsafe` 现在有三层**：双向精确对账（增一处也红）、`[forbid]` 清单、`[deny]` 清单
   （后两者都核"文件存在 + 属性在位 + 普查为 0"）。第十二片把
   `module-interfaces.toml` 的 `unsafe_scope` 也改成了双向（原来只抓虚报、不抓漏报）。
   还缺的是**自动化**："某文件在普查里降到 0 时自动把它加进 `[forbid]`"目前靠人记，
   漏了不会有人发现（门禁只保证"加了的不许回来"，不保证"清了的必须加"）。
   这条与第十二片是同一个病：**门禁只朝一个方向严**。
   另外 `[deny]` 那档只覆盖了 `block_io` 一个文件，原因是 `crate::ktest!` 的 `link_section`；
   如果以后有更多带 ktest 注册的文件清零，它们都会落进 `[deny]`，这是可接受的——
   但要记住它比 `forbid` 少一层"连 allow 都不吃"的保证，审计时不要当成同一种。
5. **591（文本口径）与 595（门禁口径）差 4**：原因是 4 个 `extern` 声明在文本正则里
   与门禁的 `UNSITE` 归类不同，未逐个对齐；不影响任何判据，但两套数字并存容易误读，
   下一个人要么统一口径，要么在文档里固定写明两套。
6. **stack probe 的硬保证没有入口**：`rustc 1.99.1` 已移除 `-C probe-stack`
   （`-C help` 里只剩 `-C no-stack-check` 且标着 removed；写进 `.cargo/config.toml`
   直接 `unknown codegen option: probe-stack`，配置已撤回）。今天只有"实测二进制里
   有逐页探测循环"这一层证据，**没有配置能把默认值钉住**——好在也没有默认值可被改。
   要硬保证就得加第 57 道静态门禁 `check-stack-probe`（扫 ELF：禁止单条
   `sub rsp, imm > PAGE`、禁止 `sub rsp, reg`），代价是 `AGENTS.md` /
   `CONTRIBUTING.md` / `README.md` 里的"56 道"要改成 57。
7. **异常栈只有 1 页（4 KiB），`#DF` 的致命路径装不下**：片 45 的注入实测嵌套了第二个
   `#DF`（`cr2` 落在异常栈自己的 guard 里）。片 45b 去掉重复的 `[cpu]` 块**没消掉嵌套**
   （反汇编把那一跳对回 `DriverCtx::dma_do → IrqSpinLock<driver::Table>::lock`，吃栈的是
   崩溃记录写盘，且最后被锁序拒了）；片 45c 让 `#DF` **不落盘**之后，嵌套消失、判据进矩阵。
   **残余**：`#DF` 从此没有盘上记录（串口 + 无锁现场表仍在）。补回来的三条路：IST 加到
   16 KiB（改 `exstack bsp: stack=[...)` 的区间）、切专用崩溃栈（动汇编，禁改区）、
   保留内存延后落盘（M7）。另一条同族未查：NMI 走 IST2，如果它那一路被判致命，
   同样会在小栈上落盘 —— 今天没有用例走到那里。
