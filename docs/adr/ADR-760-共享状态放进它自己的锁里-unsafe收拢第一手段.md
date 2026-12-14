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

### 2.1 已落地的五片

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

### 2.2 三条必须分流的形状（不是所有静态量都适合进锁）

| 访问模式 | 用什么 | 为什么不是 `IrqSpinLock<T>` |
|---|---|---|
| 启动期写一次、之后只读（Limine 响应、ACPI 引用、PCI ECAM、钩子表） | `Once<T>`（内部留 1 处 unsafe） | 之后每次读都关中断取锁，代价与语义都不对 |
| 每 CPU 一份（sched/smp/apic 状态） | `PerCpu<T>` / `cpu_local!` | 一把锁会把并行读变成串行 |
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
- **五片合计的读数（2026-12-14 收口）**：
  - `aurora.py check` → **56/56、rc=0**（`build/check-retxpool2-20261214.log`）；
  - `run --features handles` → `判定=PASS`、`ktests: total=166 passed=166 failed=0`，
    串口 `build/run-26268.log`；重传池三条用例逐条 ok：
    `t_tcp_retx` / `t_retx_payload` / `t_tcp_retx_queue`（`t_retx_payload` 的第 3 格就是
    "长度不符必须拿不到数据"的负样本，正好覆盖本次改造的存/取两侧）；
  - `run`（默认档）→ `判定=PASS`、`ktests: total=108 passed=108 failed=0`（`build/run-26269.log`）；
  - 口径：全 workspace unsafe **933 → 870**、U4 **258 → 195**（五片合计 −63 / −63，
    其中 U4 占全部降幅）。

## 6 迁移与回滚

迁移是机械的：包装类型 + `unsafe impl Sync` + 独立锁 → `IrqSpinLock<T>`，调用点
`unsafe { &mut *X.0.get() }` → `guard.get()`。回滚 = `git revert` 单个切片，
不涉及盘上格式、不涉及 ABI。

## 7 未决

1. **首批剩余模块**：`filesystem/vfs_ro`（0，已清）、`time/timer`（0，已清）、
   `filesystem/block_io`（0，已清）、`filesystem/block_notify`（0，已清）之后，
   实测**"锁已在、数据在锁外"这一类已经用尽**。剩下的都是有别的形状：
   - `driver/mod`（U4 17）：`DriverCtx::mmio_of` 返回抹平生命周期的 `&'a MmioEntry`，
     锁一加引用就出不来 ⇒ 需要返回快照，属 API 形状变更；
   - `irq/mod`（9）：SAFETY 明写"读表方 `dispatch` 在 ISR 里只读函数指针并原子自增"，
     强行加锁会与任务上下文的 request/revoke 互等；
   - `network/arp_table`（6）、`security/cred`（7）：**当前完全无锁**（"单核初期内核、
     调用点都在内核串行上下文"），改它们等于给无锁表加锁并新增锁序风险，是决策不是迁移；
   - `display/frame`（15）：`static mut` + volatile 双缓冲，形状不同；
   - `bus/pci`（7）、`bus/acpi`（6）：等 `Once<T>`（第 2 条）。
   也就是说：**下一片必须先有 `Once<T>` 或先做一次 API 形状决策，纯机械的没有了。**
2. **`Once<T>` / `PerCpu<T>` 两个抽象还没有**：它们要新写，且应放进 host crate 让既有 miri job
   直接检查（本片只解决了"有锁"的那一类）。
3. **MMIO 类型化（`Mmio<T>`）、字节结构 `FromBytes`、`arch/instructions.rs` 集中包装**：
   都还没做，各自需要独立 ADR/切片；`memory/mm` 的 105 处要等这些前置。
4. **`check-unsafe` 还没有"只许减少"的棘轮**：现在是双向精确对账（增一处也红），
   但**降下来之后没有机制防止回涨**——因为精确对账本身就防了回涨，这一点已成立；
   真正缺的是"模块清零后自动加 `#![forbid(unsafe_code)]`"的收尾脚本。
5. **591（文本口径）与 595（门禁口径）差 4**：原因是 4 个 `extern` 声明在文本正则里
   与门禁的 `UNSITE` 归类不同，未逐个对齐；不影响任何判据，但两套数字并存容易误读，
   下一个人要么统一口径，要么在文档里固定写明两套。