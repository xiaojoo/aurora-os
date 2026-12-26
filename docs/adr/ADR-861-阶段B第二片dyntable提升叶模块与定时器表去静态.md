# ADR-861：阶段 B 第二片——dyntable 提升环外叶模块与定时器表去静态

状态：提议（草案，2026-12-26；阶段 B 第二片 B2 已实施并实测，阶段 B 余项未做）

关联：ADR-858（阶段 B 定义）、ADR-860（阶段 B 首片：`BootTable` 与信号表去静态）、ADR-201（定时器子系统）、ADR-044（`check-module-interfaces` 环内边站点棘轮）、ADR-760（锁与共享状态）、ADR-179（句柄槽数组运行时分配）、`docs/GAP-ANALYSIS-2026-12-26.md`、`docs/architecture/capacity-baseline.toml`、`docs/architecture/module-interfaces.toml`、`docs/security/unsafe-whitelist.toml`、`BACKLOG.md`

---

## 背景

ADR-858 阶段 B 把「内存基座」列为：per-CPU 页帧缓存/空闲链表、大对象分配、动态表框架；并把信号表（`MAX_SIG_TASKS=96`）、定时器表（`MAX_TIMERS=128`）、等待队列表（`MAX_WAIT_QUEUES=16 × MAX_WAITERS=16`）去静态列为第一优先。

ADR-860（B1）交付了 `memory/dyntable.rs` 的 `BootTable`（原子数组视图 `u32s`/`u64s`）与信号表去静态，但留了两个明确的尾巴：

1. **框架只覆盖原子数组**：定时器表与等待队列表是 `IrqSpinLock` 保护的**普通结构体槽**（`Slot`/`WaitInner`），不是 `AtomicU32/U64`，原框架无视图可用（ADR-860 §决策 1 写明「等它们迁移时再加视图」）。
2. **框架位置会撞环**：`dyntable` 首版放在 `memory` 下，唯一使用者 `sched/signal` 靠 `use crate::memory::dyntable as dt` 别名才没有把 `sched->memory` 环内站点从 265 顶到 266。第二个使用者 `time/timer` 与 `memory` 同在第一个 SCC 里——若继续放在 `memory` 下，`time -> memory` 会成为一条**新的环内边**（ADR-044 棘轮：环内引用只许减不许增）。

定时器表本身也有一条硬接缝：`MAX_TIMERS = 128` 写死；等待路径 `wait_while_until` 每个阻塞任务最多挂一条定时器，而 `MAX_TASKS_TOTAL = 2048`——第 129 个等待任务起 `timer::add` 返回 `None`，超时唤醒静默失效（`add` 回 `None` 不静默丢，但调用方没有可用的回退）。另外 `on_tick` 原来按 `MAX_TIMERS` 开栈数组 `[Token; 128]`，容量一改就会触发 AGENTS「栈数组不许跟容量走」。

## 决策

### 1. 把 `dyntable` 提升为 crate 根环外叶模块（ADR-044）

- `kernel/src/memory/dyntable.rs` → `kernel/src/dyntable.rs`；`main.rs` 声明 `mod dyntable;`；`memory/mod.rs` 移除 `pub(crate) mod dyntable;` 并改模块头为 `mm`/`heap`/`vmo`/`sysinfo` 四个成员。
- 与 `once` / `percpu` / `scratch` 同律：只依赖 `core`，不在任何强连通分量里。`sched -> dyntable`、`time -> dyntable` 都是环外单向边，不新增/不扩大任何 SCC 环内边。
- `sched/signal.rs` 导入改为 `use crate::dyntable as dt;`；注释更新为 ADR-861。
- `module-interfaces.toml`：新增 `[modules."dyntable"]`（`owner = "memory"`、`layer = "core"`、`source_modules = ["dyntable"]`、`public_api = ["dyntable::BootTable", "dyntable::BootSlice"]`、`allowed_callers = ["sched", "time"]`、`dependencies = []`、`unsafe_scope = ["dyntable:U2"]`、`status = "部分落地"`）；`memory` 的 `source_modules`/`public_api`/`unsafe_scope` 去掉 dyntable 三项；`sched.dependencies` 与 `time.dependencies` 各加 `"dyntable"`；`time.public_api` 加 `timer::table_bytes`/`timer::init`/`timer::capacity`。
- **棘轮实测**：把别名行改为 `use crate::dyntable as dt;` 后，`check-module-interfaces` 实测 `sched->memory` 仍为 **265**（`use` 行不计站点；别名挡住的是信号正文里的 `dyntable::` 短名）。首版按「去掉一行应降到 264」登记，门禁实测 `265 > 登记 264` 红，改回 265 并写清原因——**不编造棘轮收紧**。

### 2. `dyntable` 新增锁保护普通结构体槽视图 `BootSlice<T>`

- `BootTable::plain<T>(byte_off, len) -> BootSlice<T>`：校验已发布区域、`byte_off % align_of::<T>() == 0`、`size_of::<T>() != 0`、`len != 0`、`len * size_of::<T>() + byte_off` checked 且在 `bytes` 内；任何一条不满足返回空视图（不 panic、不越界）。
- `BootSlice<T>` 只存 `base: usize`、`len: usize`、`PhantomData<fn(T)>`（自动 `Send + Sync`，满足 `IrqSpinLock<T>: T: Send` 边界，不写 `unsafe impl`）；提供 `empty()/len()/is_empty()/as_mut_slice(&mut self) -> &mut [T]`。
- 独占性靠 `&mut self`：`BootSlice` 本身不含锁，锁在持有它的 `IrqSpinLock<Table>` 里；守卫给出 `&mut Table` 后才能拿 `&mut [T]`。模块头不变量第 4 条写明：**每个区域 `adopt` 后只调用一次 `plain::<T>`**，返回值存进唯一保护该区域的锁结构；多次调用属调用方违约。
- 全零位型合法由调用方 `T` 保证：`adopt` 只清零；定时器 `Slot` 的 `bool=false`、`Kind` 0 号变体、`token/deadline_us=0` 均为合法值。
- **unsafe 面**：新增 1 处 U2（`dyntable.rs:210` `BootSlice::as_mut_slice` 的 `from_raw_parts_mut`），`dyntable` U2 3→4；unsafe 普查 674→675、U2 162→163。`time/timer.rs` 保持 `#![forbid(unsafe_code)]`、0 处 unsafe，未新增到 `memory` 的依赖。

### 3. 定时器表去静态：`MAX_TIMERS=128` → 启动期动态表（容量 = `MAX_TASKS_TOTAL`）

- `time/timer.rs` 删除 `pub const MAX_TIMERS: usize = 128;` 与静态 `[Slot; 128]`；`capacity-baseline.toml` 删除 `[[const]] kernel_const = "MAX_TIMERS"` 整块（value=128、`is_tradeoff=true`、cost=`Slot x 128`）。
- `Table` 改持 `crate::dyntable::BootSlice<Slot>`；新增 `static STORAGE: BootTable` 做引导期发布器；`static TABLE: IrqSpinLock<Table>` 形状与 rank（`RANK_TIMER`、`new_isr_taken`）不变——**不动锁序、不改已有 API 语义**。
- 新公开函数：
  - `table_bytes(cap) -> Option<usize>`：`cap * size_of::<Slot>()`，checked；`cap==0` 返回 `None`。实测 `size_of::<Slot>() = 24`，`2048 × 24 = 49,152 B = 12 页`（不是拍脑袋的 64 KiB / 16 页）。
  - `init(cap, va) -> bool`：`cap` 必须在 `1..=65536`（槽号返回 `u16`）；`STORAGE.adopt(va, bytes)`（沿用「先 `write_bytes` 清零、再 `bytes(Relaxed)` + `base(Release)` 发布」）；`STORAGE.plain::<Slot>(0, cap)` 长度必须等于 `cap`；锁内只允许初始化一次；成功后打一行 `timer: 动态表 槽={} 字节={} 页={} base={:#x}`（页数按固定 4 KiB 算，注释写明**不引用 `memory::PAGE` 以免新增 `time->memory` 环内边**）。
  - `capacity() -> usize`：锁内读 `slots.len()`（判据用；未初始化时 0）。
- 容量取 `sched::MAX_TASKS_TOTAL = 2048`：等待路径每个阻塞任务至多占 1 条，容量下界就是任务槽上界（与信号表同一数字来源）；TCP/USB/块超时共用同表，满时仍回 `None` 并累加 `refused`（不静默丢弃）。
- 所有读写路径（`add/cancel/advance/expire/pending/clear`）改为 `t.slots.as_mut_slice()` 后操作；锁内不分配，不新增日志契约（只增引导期一行动态表事实）。
- **`on_tick` 栈数组**：不再开 `[Token; MAX_TIMERS]`，改为固定 16 条一批循环 `expire` 直到取空（`got == 0` 或 `got < 16` 停）；`advance` 返回 0 时早退；返回值仍为成功投递到下半部的条数，满了由 `post` 记 `dropped`，不重复计数。满足 AGENTS「栈数组不许跟容量走」。

### 4. 引导接线与 ktest

- `main.rs::stage_memory` 在信号表块之后新增定时器块：`timer_cap = sched::MAX_TASKS_TOTAL`、`timer_bytes = timer::table_bytes(cap).unwrap_or(0)`、`timer_pages = bytes.div_ceil(mm::PAGE)`、`timer_min = image_phys_end().unwrap_or_else(|| max_phys()/2)`、`alloc_boot_contig(timer_pages, timer_min)` → `timer::init(cap, va)`；失败 `log_fatal!` + `exit::boot_invalid("timer table init failed")`。分配在 integration 侧、清零发布在 `timer::init`（与信号表同分工）。
- `t_timer`（`ktests/syscall/user.rs`）：第 ⑦ 格改为 `let cap = timer::capacity(); let cap_ok = cap == crate::sched::MAX_TASKS_TOTAL;`，按 `0..cap` 装表并要求 `filled == cap`、`added == cap as u32`、溢出 `None`、`refused >= 1`；日志追加 `容量={}` 字段（A 格与其余字段不变）。文档注释补第 9 格说明。

## 备选方案

1. **保留 `memory/dyntable`，在 `module-interfaces.toml` 登记新边 `time->memory = 1`**：改动最小，但会在第一个 SCC 内新增一条环内边，违背 ADR-044「环内引用只许减不许增」的意图。拒绝。
2. **在 `time/timer.rs` 里自己写 `usize as *mut Slot` + `from_raw_parts_mut`**：不用动模块图，但把 raw-memory unsafe 散回业务模块、删掉 `timer.rs` 的 `#![forbid(unsafe_code)]`，与 ADR-860「unsafe 收进 dyntable 一种形状」相反。拒绝。
3. **把定时器槽塞进 `AtomicU64` 手工位编码（借 `u64s` 视图）**：能复用现有视图、0 新 unsafe，但锁内普通结构体被拆成位域，非主流写法且易错。拒绝。
4. **定时器容量继续写死常量、只把数组挪到静态外部**：没有解决 `MAX_TASKS_TOTAL=2048` 下等待任务超 128 的接缝。拒绝。
5. **本片一并做等待队列表去静态或 per-CPU 页帧缓存**：等待队列是锁数组（`IrqSpinLock<WaitInner> × N`），需要另一套「动态锁数组」构造与 rank 讨论；per-CPU 页帧缓存要改分配器热路径与账目。按「小步、一次一片」留待后续。拒绝合片。

## 影响

- **代码**：`kernel/src/dyntable.rs`（新位置，+BootSlice/`plain`，4 处 U2）、`kernel/src/memory/dyntable.rs`（删除）、`kernel/src/memory/mod.rs`、`kernel/src/sched/signal.rs`（导入与注释）、`kernel/src/time/timer.rs`（动态表 + 有界分批 `on_tick`）、`kernel/src/main.rs`（`mod dyntable;` + 定时器接线）、`kernel/src/ktests/syscall/user.rs`（t_timer 容量格）。
- **登记**：`capacity-baseline.toml` 删 `MAX_TIMERS`；`module-interfaces.toml` 新增 `dyntable` 叶模块、memory 去 dyntable 三项、sched/time 依赖 + dyntable、time.public_api + 三个 timer 函数；`unsafe-whitelist.toml` 模块键 `memory/dyntable` → `dyntable`、U2 3→4、total 674→675、U2 162→163；`unsafe-census.md` 顶部说明+汇总+`### dyntable` 明细（行号 85/109/127/210）。
- **不变**：定时器锁 rank（`RANK_TIMER`、`new_isr_taken`）、已有 API 语义、信号表行为、日志契约（只增引导期事实行与 t_timer 追加字段）、`memory/mm.rs` 分配器热路径。
- **代价**：`MOD_BOOT` 多占 49,152 B（12 页），换来 2048 个定时器槽；引导期多一次 `write_bytes`（49 KiB）。

## 验收与证据（2026-12-26 实测）

- **默认档构建**：`python tools/aurora.py build` 成功（`build/build-861-a.log`）。
- **静态门禁**：`python tools/aurora.py check` **56/56、退出 0**（`build/check-861-c.log`），本轮相关门禁全部绿：`check-unsafe`、`check-module-interfaces`、`check-capacity-baseline`、`check-ktest-anchors`、`check-kernel-build`、`check-sbom-formats` 等。中间日志 `build/check-861-b.log` 曾有 4 项红（`check-crates`、`check-sbom`、`check-baseline-packages`、`check-doc-numbers`），**全部来自并行会话当时未落定的 `aui-store`/`BASELINE` 改动**（`aui-store 不在 PACKAGES`、`host_tests=1520 vs 1525` 等），并行会话补齐后复跑转绿，与本片无关。首跑另一红 `sched->memory 265 > 登记 264` 是本轮误收紧基线，已改回 265 复绿。
- **handles 档 QEMU**：`run --features handles --timeout 300` → **PASS(33)**，ELF `f9a00de939b478a8d87edae2e33e89ad9ac7be4054858e34ac2c4a3d38305bb0`；串口 `build/run-275425.log`：
  - `signal: 动态表 槽=2048 字节=548864 页=134 base=0xffff800019d3c000`
  - `timer: 动态表 槽=2048 字节=49152 页=12 base=0xffff800019dc2000`
  - `timer: 登记=true 未到点=true 到点=true 不重复=true expire=true cancel=true 分类=true 表满=true 部分=true 容量=true ⇒ true`
  - `[test] t_timer -> ok`，`ktests: total=173 passed=173 failed=0 table_invalid=false`
- **变异证红**：备份 `timer.rs`（sha256 `F3E8889965430475F3200C08BDF40F77ED5FAC2F16A8CED5CB17BA6A5FF79A41`），把 `add` 的可用槽截成 `slots[..len.min(128)]`（模拟旧 `MAX_TIMERS=128` 静态上限）→ ELF `985c69e3a4f09ad221dd015d36d9da85e76177f03fe5157e9efd1642250052ff`、**FAIL(35)**（`qemu_rc=35`），串口 `build/run-275426.log`：`表满=false 部分=true 容量=true ⇒ false`、`[FAIL] t_timer -> failed`、`ktests total=173 passed=172 failed=1`。逐字节还原（sha256 与备份一致）→ 复跑 **PASS(33)**、ELF 与首跑同为 `f9a00de939b4…`、173/173（`build/run-275428.log`）。
- **量具自证**：还原后首次复跑出现 `FAIL` 且 ELF 仍是变异体 `985c69e3a4f0…`——`Copy-Item` 保留备份时间戳，cargo 认为源文件没变、复用旧 ELF；刷新 `timer.rs` 的 `LastWriteTime` 后重编回 `f9a00de939b4…` 并 PASS。记在此处防止后来人把「还原后红」误判为代码问题。

## 迁移与回滚

- 迁移：本片是纯新增/替换，无外部调用方；定时器公开 API（`add/cancel/advance/expire/pending/stats/clear/on_tick/...`）签名不变，删除的只有 `MAX_TIMERS` 常量（唯一引用在 `t_timer`，已改 `capacity()`）。回滚 = 恢复 `memory/dyntable.rs` 与 `timer.rs` 静态表、撤掉 main 定时器块与登记（不恢复 `MAX_TIMERS` 则回滚不完整）。
- `dyntable` 提升是文件移动 + 登记改名；回滚时 `module-interfaces` 的 `dyntable` 段、unsafe 台账键名、`sched/time` 依赖与 `sched->memory` 站点都要一起改回。

## 未决

1. **阶段 B 余项**：per-CPU 页帧缓存/空闲链表、大对象分配/内核堆扩展、等待队列表（`MAX_WAIT_QUEUES=16 × MAX_WAITERS=16`）去静态、新分配器宿主单测；`BootTable`/`BootSlice` 独立宿主单测待并行会话的 `BASELINE.host_tests` 落定后补。
2. **定时器容量语义**：2048 是「等待任务」下界，TCP/USB/块超时与等待任务共用同表；满时 `add` 回 `None` 并计 `refused`。是否需要为不同 `Kind` 预留配额或扩到独立上限（会新增容量常量、需再裁决）未决。
3. **未验证面**：整链 `test`（126 行）、其它特性档、Miri/fuzz、多核并发定时器/信号压力、真机均未跑/未验证；ADR-860 仍为草案，路线 B–G 仍待使用者裁决。
4. **AOCI 索引**：本会话 AOCI MCP 不可用，未更新。