# ADR-863：阶段 B 第三片——等待队列表去静态（256 队列动态表 + 每任务等待槽）

状态：提议（草案，2026-12-26；阶段 B 第三片 B3 已实施并实测，阶段 B 余项未做）

关联：ADR-858（阶段 B 定义）、ADR-860（`BootTable` 与信号表去静态）、ADR-861（`dyntable` 提升叶模块 + `BootSlice` + 定时器表去静态）、ADR-053（等待队列协议）、ADR-058（等待超时）、ADR-047（锁序等级）、ADR-044（环内边棘轮）、ADR-179（运行时数组）、ADR-760（锁与共享状态）、`docs/GAP-ANALYSIS-2026-12-26.md`、`docs/architecture/capacity-baseline.toml`、`docs/architecture/module-interfaces.toml`、`docs/architecture/lock-order.md`、`docs/security/unsafe-whitelist.toml`、`BACKLOG.md`

---

## 背景

ADR-858 阶段 B 把动态表第一优先级列为信号表、定时器表与等待队列表。前两片已交付：

- **B1（ADR-860）**：`BootTable` 动态表框架 + 信号表去静态（容量 = `sched::MAX_TASKS_TOTAL = 2048`）。
- **B2（ADR-861）**：`dyntable` 提升为 crate 根环外叶模块、新增 `BootSlice<T>` + 定时器表去静态（容量 = 2048，49,152 B = 12 页）。

等待队列表仍是 `.bss` 里的静态数组（`kernel/src/sync/mod.rs`）：

```rust
pub const MAX_WAIT_QUEUES: usize = 16;
pub const MAX_WAITERS: usize = 16;
static WAIT_QUEUES: [WaitQueue; MAX_WAIT_QUEUES] = [const { WaitQueue::new() }; MAX_WAIT_QUEUES];
struct WaitInner { slots: [Waiter; MAX_WAITERS], head: u16, seq: u64, ... }
```

两条接缝：

1. **队列数**：`wait_queue(id: u8)` 的编号域是 0..=255，但静态表只给 16 个槽；`id >= 16` 静默取不到队列（实际调用方只用 8/9/10，但 ktests 与将来的设备等待队列会撞）。
2. **每队列等待者数**：16 个槽，而全局任务槽上界是 `MAX_TASKS_TOTAL = 2048`；17 个任务同时阻塞在同一队列（如 pipe 读队列）时第 17 个直接 `WaitError::NoCapacity`，调用方只能退化成轮询。

同时，等待队列不是纯原子数组：每个队列是一把 `IrqSpinLock<WaitInner>`（`RANK_WAITQ(5)`），不能直接用 B2 的 `BootSlice<T>` 作为锁保护的普通结构体槽数组——动态锁数组需要额外构造/生命周期证明。

## 决策

### 1. 等待者槽按**任务下标**索引：每任务一格（不在每队列里开定长数组）

关键事实：**一个任务同一时刻至多阻塞在一个等待队列上**——`wait_while` 在持 WAITQ 锁内入队、放锁后才 `yield_now`，被唤醒后先在 `remove_task` 摘链才返回；同一任务的第二次等待只能发生在第一次返回之后。因此等待者节点可以直接用任务全局下标 `me` 做槽号，容量 = 启动期传入的 `sched::MAX_TASKS_TOTAL = 2048`：

- 不需要全局空闲链表/分配锁：第 `me` 格只属于第 `me` 个任务。
- 两个任务在不同队列上同时阻塞时，各自只访问自己的两个 `AtomicU64` 字（不同下标），不同队列锁不会形成共享 `&mut` 别名；同一任务格的写/清都在该任务所在队列的 WAITQ 锁内完成。
- 每格 2 个 `AtomicU64`（`dyntable::BootTable::u64s` 视图，无新增 unsafe）：
  - 字 0：`seq`（`WaitToken.seq`）；
  - 字 1：`queue: u8`（bit 0..8）| `next: u16`（bit 8..24，`NO_NEXT = u16::MAX`）| `used: bool`（bit 24）。
- `used` 位在入队前检查：若当前任务格仍为 used（说明任务重入等待或旧链未摘净），返回 `WaitError::NoCapacity`，不覆盖旧节点。
- `wake_one`/`wake_all`/`remove_task` 在 WAITQ 锁内读取 meta、改 `prev.next`（保留其 `queue`/`used` 位）、清当前格并递减 `waiting` 计数；`stats` 的第 4 项改用 `WaitInner.waiting`，不再扫描 16 格数组。
- 队列锁等级、锁序与回调顺序**不变**：`WAITQ(5) → TIMER(6)`、`WAITQ(5) → RUNQ(8)`；不新增锁，不改 `lock-order.md` 的等级表（只更新 `RANK_WAITQ` 行说明）。

### 2. 队列槽覆盖 `u8` 编号域：256 个 `WaitQueue` 动态构造

- 删除 `MAX_WAIT_QUEUES = 16`、`MAX_WAITERS = 16` 与静态 `[WaitQueue; 16]`；`capacity-baseline.toml` 删除两块 `[[const]]`（`MAX_WAITERS`、`MAX_WAIT_QUEUES` 的 value=16 / `is_tradeoff=true` 条目）。
- 队列槽数 `WAIT_QUEUE_SLOTS = 1 << 8 = 256`：等于 `wait_queue(id: u8)` 的完整编号域，不是新的拍脑袋接缝；任何 `u8` 编号在引导后都能取到队列（未引导仍返回 `None`）。
- 队列槽与等待者字放在**同一段** `BootTable` 连续页里：
  - 前 `waiter_cap * 16` 字节：`2 * waiter_cap` 个 `AtomicU64`（2048 槽 → 32,768 B）；
  - 后 `256 * size_of::<WaitQueue>()` 字节：`WaitQueue::new()` 的槽区（实测 `size_of::<WaitQueue>() = 72` → 18,432 B）；
  - 合计 `51,200 B = 13 页`（4 KiB 页），由 `MOD_BOOT` 一次性分配并永不归还。
- 初始化顺序（单核引导期、尚无任务）：`WAIT_STORAGE.adopt(va, bytes)`（清零并发布）→ 核对 `u64s(0, waiter_cap*2)` 长度 → `plain::<WaitQueue>(queue_off, 256)` 长度核对 → 逐槽写入 `WaitQueue::new()` → `WAIT_QUEUES.init(WaitQueues { view })`（`Once` 发布）→ `WAITER_CAP.store(waiter_cap, Release)` → 打一行引导事实日志。
- 共享读取用 `dyntable::BootSlice<T>` 新增的 `get(&self, idx) -> Option<&T> where T: Sync`（见决策 3）；`Once<WaitQueues>` 发布后只以 `&self` 访问，不再取可变切片。
- 队列槽 `wait_queue(id)` 改为 `WAIT_QUEUES.get()?.view.get(id as usize)`；未引导返回 `None`，引导后 0..=255 全有效。

### 3. `dyntable` 新增只读共享视图 `BootSlice::get`

- 现有 `BootSlice` 只有 `as_mut_slice(&mut self)`，适合锁保护的普通结构体槽（定时器）；等待队列表是「启动期写一次、之后只读共享」，需要从 `&self` 取单个元素引用。
- 新增：
  ```rust
  pub fn get(&self, idx: usize) -> Option<&T> where T: Sync {
      if idx >= self.len() { return None; }
      Some(unsafe { &*((self.base as *const T).add(idx)) })
  }
  ```
- 核对：`idx < len`；`plain::<T>` 已核 `T` 对齐/长度/区域越界且区域归 `MOD_BOOT` 永不归还；`Once` 不暴露 `&mut`，发布后不可能再调用 `as_mut_slice`；`T: Sync` 由编译器核对（`WaitQueue` 含 `IrqSpinLock<WaitInner>`，`IrqSpinLock<T>` 的 `Sync` 边界是 `T: Send`）。
- unsafe 台账：`dyntable` U2 4→5（新增 `BootSlice::get`），总计 675→676、U2 163→164；`sync` 仍 0 处 unsafe（`sync/mod.rs` 无新增 unsafe 块，等待格字段全用 `AtomicU64` 访问）。
- 模块登记：`dyntable.allowed_callers` 加 `"sync"`；`sync.dependencies` 加 `"dyntable"`；`sync.public_api` 加 `sync::wait_table_bytes`、`sync::init_wait_tables`。`dyntable` 仍是只依赖 `core` 的 crate 根环外叶模块，`sync -> dyntable` 是环外单向边，不新增/不扩大任何 SCC 环内边（`dyntable.forbidden_dependencies` 禁止反向 `dyntable -> sync`）。

### 4. 公开接口与 main 接线

`sync` 新增两个公开函数（`sync/mod.rs`）：

- `pub fn wait_table_bytes(waiter_cap: usize) -> Option<usize>`：`waiter_cap` 必须在 `1..=NO_NEXT`（避免 `NO_NEXT` 哨兵与槽号冲突）、checked 计算 `waiter_cap*16 + 256*size_of::<WaitQueue>()`。
- `pub fn init_wait_tables(waiter_cap: usize, va: u64) -> bool`：`adopt` → 视图核对 → 逐槽 `WaitQueue::new()` → `Once` 发布 → `WAITER_CAP`；重复初始化/非法参数返回 `false` 且不改已有队列；成功后打一行：
  `wait: 动态表 队列=256 等待者槽=2048 字节=51200 页=13 base=...`（页数按固定 4096 算，不引用 `memory::PAGE`，`sync` 不新增到 `memory` 的依赖边）。

`main.rs::stage_memory` 在定时器表块之后新增等待队列表块：`wait_cap = sched::MAX_TASKS_TOTAL`、`wait_table_bytes(cap).unwrap_or(0)`、`alloc_boot_contig(wait_pages, image_phys_end().unwrap_or(max_phys()/2))` → `sync::init_wait_tables(cap, va)`；失败 `log_fatal!` + `exit::boot_invalid("wait tables init failed")`。

### 5. `WaitQueue` 行为保持与 ktest 容量格

- `WaitError`、`WaitOutcome`、`WaitOps`、`WaitToken` 公开类型与语义不变；`wait_while`/`wait_while_until` 的「查条件与入队同锁、放锁后才切走、醒来先摘链再取消定时器」协议逐行保留，只把「扫描 `slots[..16]` 找空位」换成「检查任务下标 `me < waiter_cap` 且 used=false」。
- `t_waitqueue` 追加容量格（同一个 ktest，不新增 ktest 行、不改 `ktests` 总数 173）：在 `qid = 200`（旧 `MAX_WAIT_QUEUES=16` 取不到）上同时 spawn **24** 个工人阻塞（旧 `MAX_WAITERS=16` 容不下），要求：
  `spawn=24 链上=24 唤醒=24 完成=24 残留=0 通过=true`；日志保留原 `waitqueue(ADR-053)` 行并追加 `容量={}` 字段。收尾对每个工人 `remove_task` + `terminate_task`，不把残留留给后面的用例。

## 备选方案

1. **每队列各分配 `MAX_TASKS_TOTAL` 个等待槽**：256 队列 × 2048 × 16 B ≈ 8 MiB 连续物理页，既浪费又想要求引导期大块连续分配。拒绝。
2. **全局空闲槽池 + 新锁 `RANK_WAITQ_POOL`**：多一把锁、多一层 `WAITQ → POOL` 嵌套，要新增锁序文档与重入负样本（硬约束 4），并把所有队列的入队/唤醒串到同一把池锁上。按任务下标索引不需要池锁与空闲链表，拒绝。
3. **每队列仍保留小定长槽（如 64）**：只是把 `16` 换成另一个接缝，未与任务槽上界对齐；大于 16 但少于 2048 的负载仍会失败。拒绝。
4. **把等待者节点内嵌进任务结构体、由 `WaitOps` 回调存取**：会改 `sched`/`sync` 的接口边界并让 `sync` 依赖任务布局；与依赖反转表的设计相反。拒绝。
5. **本片合并 per-CPU 页帧缓存或大对象分配**：前者动 `mm.rs` 分配热路径、`free_frames`/`refcnt`/台账/毒化语义与锁序；后者要改 `heap.rs`/ADR-018/ADR-064 的 GlobalAlloc 边界。按「小步、一次一片」留待后续。拒绝合片。

## 影响

- **代码**：`kernel/src/dyntable.rs`（+`BootSlice::get` 与文档，5 处 U2）、`kernel/src/sync/mod.rs`（等待队列表动态化；删除 `MAX_WAIT_QUEUES`/`MAX_WAITERS`/静态数组/`slots: [Waiter;16]`；新增 `wait_table_bytes`/`init_wait_tables`）、`kernel/src/main.rs`（等待队列表引导块）、`kernel/src/ktests/sched/sched.rs`（`t_waitqueue` 容量格）。
- **登记**：`capacity-baseline.toml` 删 `MAX_WAITERS`、`MAX_WAIT_QUEUES` 两块；`module-interfaces.toml` 更新 `dyntable` 调用方/资源说明、`sync` 依赖与 `public_api`；`unsafe-whitelist.toml` `dyntable` U2 4→5、total 675→676、U2 163→164；`unsafe-census.md` 顶部说明/汇总/`### dyntable` 明细（行号 86/110/128/211/229）；`lock-order.md` `RANK_WAITQ` 行说明更新。
- **不变**：所有现有等待队列编号 0..=15 的行为与 `wait_queue` 调用点签名不变；锁 rank/嵌套方向不变；`WaitOps` 协议、`WaitToken` 布局、定时器/信号表实现不变；syscall ABI 不变；未新增日志契约（仅引导期一行事实 + ktest 追加字段）。
- **代价**：`MOD_BOOT` 多占 51,200 B（13 页），换来 256 个队列槽与 2048 个等待者槽（每队列可用等待者不再限于 16，受全局任务槽上界约束）。

## 验收与证据（2026-12-26 实测）

- **默认档构建**：`python tools/aurora.py build` 成功（`build/build-863-b.log`）。
- **静态门禁**：`python tools/aurora.py check` **56/56、退出 0**（`build/check-863-c.log`）。
- **handles 档 QEMU**：`run --features handles --timeout 300` → **PASS(33)**，ELF `32b5e0e3d4fd6ec3b4cb72af2cd8390e1a276df7ae4d6625de55b118ef610d43`；串口 `build/run-275429.log`（还原复跑 `build/run-275432.log` 同 ELF 同读数）：
  - `wait: 动态表 队列=256 等待者槽=2048 字节=51200 页=13 base=0xffff800019dce000`
  - `waitqueue 容量(ADR-863): qid=200 spawn=24 链上=24 唤醒=24 完成=24 残留=0 通过=true`
  - `waitqueue(ADR-053): rounds=24 done=24 blocks=24 wakes=24 empty_wakes=0 仍在链上=0 卡住=0 容量=true`
  - `[test] t_waitqueue -> ok`，`ktests: total=173 passed=173 failed=0 table_invalid=false`
- **变异一（队列槽截回 16）**：在 `wait_queue` 开头临时加 `if (id as usize) >= 16 { return None; }` → ELF `eeaef6b0c54c270e19d96932db1a469d55782a6e09bcaae6231d39a45132b491`、**FAIL(35)**（`qemu_rc=35`，`build/run-863-mutq.log` / 串口 `build/run-275430.log`）：
  `waitqueue 容量(ADR-863): qid=200 spawn=0 链上=0 唤醒=0 完成=0 残留=0 通过=false`、`[FAIL] t_waitqueue -> failed`、`ktests: total=173 passed=172 failed=1`。
- **变异二（单队列等待者截回 16）**：在 `wait_while` 入队前临时加 `if inner.waiting >= 16 { return Err(WaitError::NoCapacity); }` → ELF `115b35578b57670c65c9fb4291636d31fc46a69865f2cd2179f3be3cf9685f7a`、**FAIL(35)**（`build/run-863-mutw.log` / 串口 `build/run-275431.log`）：
  `waitqueue 容量(ADR-863): qid=200 spawn=24 链上=16 唤醒=16 完成=24 残留=0 通过=false`、`[FAIL] t_waitqueue -> failed`、`ktests: total=173 passed=172 failed=1`。
- **还原复绿**：`kernel/src/sync/mod.rs` 恢复备份（sha256 `0c3a614955e790a310b2865e9580b755ff27eb93ec3c53df7a6d44e080a0bc4f`）并刷新 `LastWriteTime` → 编译出与首跑相同的 ELF `32b5e0e3d4fd…`，**PASS(33)**、173/173（`build/run-863-after.log` / 串口 `build/run-275432.log`）。

## 迁移与回滚

- 迁移：现有调用方（`capability/pipe.rs` 的 8/9、`sched/user.rs` 的 `EVENT_QID`、`sched/mod.rs` 的定时器回调、ktests 的 0/1/5/6/7 等）无需改代码；`wait_queue(id)` 签名不变，引导后返回 `Some` 的范围扩大到全部 `u8`。`WaitQueue::new()` 仍是 `pub const fn`，但外部没有调用方。
- 回滚：恢复 `sync/mod.rs` 的静态 `[WaitQueue; 16]` 与 `slots: [Waiter; 16]`、删除 main 等待表块、还原 `dyntable::BootSlice::get` 与 unsafe 台账（5→4、676→675、U2 164→163）、恢复 `capacity-baseline.toml` 两块、还原 `module-interfaces.toml`/`lock-order.md`/ktest 容量格；无盘上格式或 ABI 影响，回滚后 173/173 仍应全绿。

## 未决

1. **阶段 B 余项**：per-CPU 页帧缓存/空闲链表、大对象分配/内核堆扩展（`LARGE_MAX=2048`）、新分配器宿主单测；`BootTable`/`BootSlice` 独立宿主单测待并行会话的 `BASELINE.host_tests` 落定后补。阶段 B 退出判据尚未达成。
2. **等待表容量语义**：等待者槽按任务下标共享（容量 = `MAX_TASKS_TOTAL`），单队列最多 2048 个等待者；若同一任务重入等待（`used` 位仍置位）返回 `NoCapacity`。是否需要在任务槽扩容时同步放大（由 `main` 传参自动跟随）与多队列并发压力下的 `AtomicU64` 观测，留待后续压力用例。
3. **未验证面**：整链 `test`（126 行）、其它特性档、Miri/fuzz、多核并发等待队列压力、真机均未跑/未验证；ADR-858 路线 B–G 整体裁决仍待使用者确认。
4. **AOCI 索引**：本会话 AOCI MCP 不可用，未更新。