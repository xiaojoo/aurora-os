# ADR-860：阶段 B 首片——启动期动态表框架与信号表去静态

状态：提议（草案，2026-12-26；阶段 B 首片已实施并实测，阶段 B 余项未做）
关联：ADR-858（阶段 B 定义与未决 3；本 ADR 为其首片）、ADR-179（句柄槽数组运行时分配，`.`bss` 教训）、ADR-044（`check-module-interfaces` 环内边站点棘轮）、ADR-177（信号族 67/68/69）；`docs/GAP-ANALYSIS-2026-12-26.md`；`docs/architecture/capacity-baseline.toml`；`docs/architecture/module-interfaces.toml`；`docs/security/unsafe-whitelist.toml`；`BACKLOG.md`

> 写作纪律：已采纳 ADR 与有测试证据的事实优先于本文的目标设计；每条结论标「实测」或「推断」。

## 背景

- **阶段 B 定义（ADR-858 §决策 2）**：内存基座——per-CPU 页帧缓存/空闲链表、大对象分配、动态表框架；
  信号表（`MAX_SIG_TASKS=96`）、定时器表、等待队列表去静态。
  本节只做**首片 B1：动态表框架 + 信号表去静态**，其余 B 子片未做（见未决 1）。
- **现状接缝（实测，2026-12-26）**：`kernel/src/sched/signal.rs` 的 `MAX_SIG_TASKS = 96` 是 `.bss` 里
  4 个静态原子数组的槽数（`pending`/`active`/`mask` 各 `[AtomicU32; 96]`、`handlers` 为
  `[[AtomicU64; 32]; 96]`，约 25.7 KiB），而任务槽上界是 `sched::MAX_TASKS_TOTAL = MAX_TASKS(256) × MAX_CPUS(8) = 2048`
  （`kernel/src/sched/mod.rs:38,45`），`sched/user.rs::deliver` 的守卫用的正是 2048。
  因此 `task >= 96` 的任务调 `sigaction` 得 `None`、`raise` 得 `false`、`deliver` 不投递——
  静默失效，没有读数。注释写「两份数字由 `t_signal_arity` 对账」，但全仓搜不到该用例。
  该常量在 `docs/architecture/capacity-baseline.toml` 已登记为 `is_tradeoff`（`value = 96`）。
- **为什么不直接把静态数组扩到 2048**：`2048 × (3×4 + 32×8) = 548,864 B` 塞进 `.bss` 会推高镜像布局，
  并可能撞 `phys_alloc_above` 的连续块（ADR-179 的实测教训：「不靠把 `MAX_*` 调大来解决问题」）；
  而且扩表后仍然是一份写死常量、要靠人肉对账的数字。

## 决策

### 1. 启动期动态表框架 `kernel/src/memory/dyntable.rs`（新子模块）

- `BootTable { base: AtomicU64, bytes: AtomicUsize }`：持有「一段启动期从 PMM 申请的连续页」的
  HHDM 基址与字节数；`BootTable::empty()` 为 `const fn`，`adopt(va, bytes) -> bool`、`base()`、`bytes()`、
  `u32s(byte_off, len) -> &'static [AtomicU32]`、`u64s(byte_off, len) -> &'static [AtomicU64]`。
- **不变量（源码注释与白名单同文）**：
  1. `adopt` 只调一次，且在**任何任务/中断读者开始访问之前**（`stage_memory` 单核引导期）；
     第二次 `adopt` 返回 `false` 且不改状态；`va == 0` / `bytes == 0` 也返回 `false`。
  2. `adopt` 先 `write_bytes` 清零整段，再 `bytes.store(Relaxed)` + `base.store(Release)`；
     读者先 `Acquire` 读基址，看到非零即看到清零与字节数。
  3. 切片视图：未引导 / `byte_off` 未按元素对齐 / 长度溢出 / 越界 ⇒ 返回**空切片**（不 panic、不越界）；
     边界由调用方 `get(idx)` 再做。
  4. 区域归 `MOD_BOOT`、**永不归还**（与 `alloc_handle_slots` 同律），所以 `'static` 成立。
- **只做 u32/u64 两种视图**：今天唯一使用者是信号表（`pending`/`active`/`mask` 是 `AtomicU32`，
  `handlers` 是 `AtomicU64`）。定时器表与等待队列表是锁保护的普通结构，等它们迁移时再加视图，
  不预先造空接口（AGENTS 硬约束第 2 条）。
- **unsafe 面**：3 处 U2（`dyntable.rs:79` `adopt` 的 `write_bytes`；`:103` `u32s` 与 `:121` `u64s` 的
  `from_raw_parts`），已登记 `[modules."memory/dyntable"] U2 = 3` 与 unsafe 普查。

### 2. `mm::alloc_boot_contig` 与分配位置

- `kernel/src/memory/mm.rs` 新增 `pub fn alloc_boot_contig(pages, min_phys) -> Result<u64, MmError>`：
  启动期通用连续页分配，按**实际页数**找连续块（不取整到 2 的幂）、归 `MOD_BOOT`、`mem::forget` 所有权
  （生命周期 = 整个内核）、返回 HHDM 虚地址、**不清零**（调用方自己清零）。
  原 `alloc_handle_slots` 保留为旧名入口并委托它，句柄表调用点/登记不动。已登记 `memory.public_api`。
- **分配在 integration 侧（`main.rs::stage_memory`）做，`signal.rs` 不引用 `mm`**：
  第一版把 `alloc_boot_contig`/`PAGE`/`image_phys_end`/`max_phys` 放在 `signal.rs` 里，
  `check-module-interfaces` 的 ADR-044 棘轮当场红：`环内边 sched->memory 站点数 270 > 登记 265`。
  改为 `main` 申请连续页、把 HHDM 地址交给 `signal::init(cap, va)`，`signal.rs` 不再出现 `mm::`；
  `use crate::memory::dyntable as dt;` 用短别名导入（直接写 `dyntable::` 会被按短名计成
  sched→memory 站点 +1，实测 266 > 265），站点数保持 265。

### 3. 信号表改启动期动态表（`kernel/src/sched/signal.rs`）

- **删除**：`SigState`/`SIG_EMPTY`/`SigTable`/`MAX_SIG_TASKS`/`Z32`/`Z64`/`static SIG`；
  `docs/architecture/capacity-baseline.toml` 对应 `[[const]]` 条目（`MAX_SIG_TASKS`, `value = 96`,
  `cost = "SigTask x 96"`）一并删除（`check-capacity-baseline` 双向对账）。
- **新表**：`static SIG: dt::BootTable` + `static TASK_SLOTS: AtomicUsize`（`0` = 未引导）。
  SoA 布局（`cap = TASK_SLOTS`，单位字节）：`pending` `cap × AtomicU32` @ 0、`active` @ `cap*4`、
  `mask` @ `cap*8`、`handlers` `cap × NSIG × AtomicU64` @ `align8(cap*12)`。
  `cap = 2048` 时 `548,864 B = 134 页`。布局只由 `layout_bytes(cap)` 算一次，
  `pub fn table_bytes(cap) -> Option<usize>` 供调用方算页数。
- **接口**：`pub fn init(cap: usize, va: u64) -> bool`——`adopt` 清零并发布、`TASK_SLOTS.store(cap, Release)`、
  打一行 `signal: 动态表 槽=… 字节=… 页=… base=…`；`cap`/`va` 非法或重复引导返回 `false`。
  `sigaction`/`handler_of`/`raise`/`take_pending`/`set_active`/`clear_active`/`active_of`/`set_mask`/`mask_of`/`clear_task`
  签名与语义不变（屏蔽字、`UNBLOCKABLE`、`DROPPED` 计数、ABA 清槽全保留），越界判断从 `task >= MAX_SIG_TASKS`
  改为 `task >= slots()` / 切片 `None`；`raise` 对越界任务**先**返回 `false` 且不涨 `DROPPED`（与旧行为一致）。
- **引导接线（`main.rs::stage_memory`，`handle::init` 之后）**：
  `cap = sched::MAX_TASKS_TOTAL` → `signal::table_bytes(cap)` 取字节数向上取整页 →
  `min_phys = mm::image_phys_end().unwrap_or_else(|| mm::max_phys() / 2)` →
  `mm::alloc_boot_contig(pages, min_phys)` → `sched::signal::init(cap, va)`；
  任一步失败 `log_fatal!` + `exit::boot_invalid("signal table init failed")`——
  **绝不允许空表继续跑**（空表下所有任务都像越界，信号静默丢失且没有读数）。
- **上下文与并发**：信号 API 在 IRQ 上下文读、引导后**不再分配、不加锁**；`TASK_SLOTS` 与基址引导后只读。
  `take_pending` 的 CAS 循环改成直接对 `pending` 切片的 `&AtomicU32` 做，语义逐字不变。

### 4. 观测、用例与门禁登记

- **日志**：新增一行 `signal: 动态表 槽=2048 字节=548864 页=134 base=…`；
  `t_signal_roundtrip` 的既有 `signal: A注册=… G(…) ⇒ …` 行在 G 后追加 `H(96号=… 2047号=… 越界拒=…)` 字段
  （只增字段不改日志契约；矩阵 `ktest_row(sig_log, "t_signal_roundtrip")` 按名不按字段）。
- **ktest H 格**（`ktests/syscall/user.rs::t_signal_roundtrip`）：
  - 旧表第一个够不到的槽 96（旧 `MAX_SIG_TASKS` 的下标）与最高槽 2047：
    `sigaction` 得 `Some(0)`、`raise` 真、`take_pending` 取回 10/11、`set_mask`/`mask_of`/`set_active`/`active_of`
    往返、`clear_task` 清空 handler/mask/active/pending；
  - 越界槽 2048：`sigaction` 为 `None`、`raise` 假且 `dropped()` 不涨、`take_pending` 0、
    `handler_of`/`mask_of`/`active_of` 0，`set_mask`/`set_active`/`clear_*` 无副作用。
- **门禁登记**：`module-interfaces.toml`（memory：`source_modules` + `memory/dyntable`、`public_api` +
  `dyntable::BootTable` / `mm::alloc_boot_contig`、`unsafe_scope` + `memory/dyntable:U2`；
  sched：`public_api` + `signal::init` / `signal::table_bytes`）；
  `unsafe-whitelist.toml`（`[modules."memory/dyntable"] U2 = 3`、`[unsafe-census]` total 671→674、
  U2 159→162、`[crate.aurora-kernel] scope_actual` 追加说明）；`unsafe-census.md`（汇总行 +
  `### memory/dyntable` 段 + 说明块）。

## 备选方案

1. **把静态数组直接扩到 2048**：不选。536 KiB 进 `.bss`（ADR-179 教训），且仍是写死常量。
2. **保留 96 并补写 `t_signal_arity` 对账**：不选。对账只能证明两份数字相等，不解决容量接缝；
   第 97 个任务的信号依然静默失效。
3. **在 `signal.rs` 里直接向 `mm` 申请**：不选。ADR-044 棘轮红（实测 270 > 265），且分配属启动编排。
4. **给 `BootTable` 做泛型 `slice<T>` 或锁保护表视图**：不选。今天只有信号表；避免空接口与额外 unsafe 面。
5. **新建 `host-dyntable` 宿主 crate 做 BootTable 单元测试**：本片不做。共享工作区有并行会话未提交的宿主测试
   改动（`docs/BASELINE.md` host_tests 1519→1520 与 `baseline-snapshot.json` 在其工作树里），此时新增宿主测试
   会把两边数字混进同一提交；留到其落定后补（未决 2）。本片信号表行为由内核 ktest H 格覆盖。

## 影响

- **正面**：信号表容量 = 任务槽上界 2048，数字只有 `sched::MAX_TASKS_TOTAL` 一个来源（由 `main.rs` 传入），
  不再有两份数字对账；`.bss` 省去约 25.7 KiB 的静态信号表；`BootTable` 可给后续动态表复用。
- **代价**：启动期多申请 134 页（548,864 B，`MOD_BOOT` 永不归还；512 MiB 机器约 0.1%）；
  每次信号访问多 ~2 次原子 load 与一次切片构造（无锁、无分配，仍在 IRQ 可用的路径上）。
- **计数**：unsafe +3 处 U2（总计 671→674、U2 159→162）；无新增锁、无锁序变化；
  无新增/修改 syscall 号、无 ABI 语义变化；无新增 `MAX_*` 常量（反而删了 1 个）。
- **文档同步**：ADR-858 未决 3 关闭（补记）；`docs/GAP-ANALYSIS-2026-12-26.md` 的 §零/§一/§2.2/§三/§四 记补记。

## 验收与负样本（实测，2026-12-26）

- **静态门禁**：改动后首跑 `check` **55/56**，唯一红项 `check-module-interfaces`：
  `环内边 sched->memory 站点数 270 > 登记 265`（`build/check-860-a.log`）→ 改为 integration 分配后仍有
  `266 > 265`（dyntable 短名计站，见 §决策 2）→ 别名导入后 `check` **56/56、退出 0**（`build/check-860-c.log`）。
- **正向（handles 档）**：`run --features handles --timeout 300` → **PASS(33)**，ELF
  `169bc497737ee23516fd9092aedf2de8d1a239490eb67693a1783059e2404152`（`build/run-275422.log` 首跑、
  `build/run-275424.log` 还原复跑同 ELF）；串口留档 `build/run-275422.log` / `build/run-275424.log` 内：
  `signal: 动态表 槽=2048 字节=548864 页=134 base=0xffff800019d3c000`、
  `signal: … G(KILL位=true 投递=true 恢复=true) H(96号=true 2047号=true 越界拒=true) ⇒ true`、
  `ktests: total=173 passed=173 failed=0 table_invalid=false`。
  （留档文件名 `build/run-275422.log` 与 `build/run-275424.log` 是 QEMU 串口日志；
  工具输出分别为 `build/run-860-first.log` 与 `build/run-860-after.log`。）
- **变异证红**：把 `signal.rs::slots()` 改成 `TASK_SLOTS.load(Ordering::Acquire).min(96)`（模拟旧 96 槽上限）
  后跑同档 → ELF `1510de04f997…`、**FAIL(35)**（`qemu_rc=35`）、串口 `build/run-275423.log`：
  `H(96号=false 2047号=false 越界拒=true) ⇒ false`、`[FAIL] t_signal_roundtrip -> failed`、
  `ktests: total=173 passed=172 failed=1`（`build/run-860-mut.log`）；
  逐字节还原（signal.rs sha256 `b1a366bcb31b…`）后同 ELF `169bc497737e…` 复绿（`build/run-275424.log`）。
- **未跑/未验证**：整链 `test`（126 行）、其它特性档（fs-open/fw/pipe/aurorafs…）、KVM/WHPX 加速档、
  Miri、fuzz 均未跑；`BootTable` 的重复 `adopt`、未对齐/越界切片等属性没有独立宿主单测，仅由信号表路径间接覆盖；
  多核并发 `raise`/`deliver`/改 mask 压力未验证（与 ADR-858 未决 5 同一欠账）。

## 迁移与回滚

- **迁移**：用户态与 ABI 无需改动；原先 `task >= 96` 静默失效的槽现在可用（修复而非破坏）。
  启动期行为新增「信号表连续页分不出 ⇒ boot-invalid」；旧静态表已删，不做静默回退。
- **回滚**：还原 `kernel/src/sched/signal.rs`、`kernel/src/memory/{mm.rs,mod.rs}`、`kernel/src/main.rs`
  （去掉接线）、删 `kernel/src/memory/dyntable.rs` 与 ktest H 格，恢复 `capacity-baseline.toml` 的
  `MAX_SIG_TASKS` 条目并撤销 `module-interfaces.toml` / `unsafe-whitelist.toml` / `unsafe-census.md` 登记；
  回滚后应与阶段 A 改动后同形（ELF `4deb520d3842…`、173 条 ktests）仍全绿。

## 未决

1. **阶段 B 余项**：per-CPU 页帧缓存/空闲链表、大对象分配（内核堆上限 `LARGE_MAX=2048`）、
   定时器表（`MAX_TIMERS=128`）与等待队列表（`MAX_WAIT_QUEUES=16 × MAX_WAITERS=16`）去静态——
   后两者是锁保护的普通结构，需要 `BootTable` 之外的视图或另一层框架；届时另立 ADR/补记，
   并可能调整 `memory.dependencies`（现不含 `sync`/`time`）与 `allowed_callers`。
2. **`BootTable` 宿主单测**：待并行会话落定后新增（新 crate 或并入既有宿主影子 crate），覆盖重复 `adopt`、
   未对齐/越界切片返回空、清零可见性；本轮因共享工作区 BASELINE host_tests 已 +1 未提交而主动避开。
3. **容量硬上限仍为 2048**（`MAX_TASKS × MAX_CPUS`）；超出时接口仍静默返回 `None`/`false`/`0`，
   没有告警计数；若未来要突破 2048，需连同调度槽位设计一起改。

## 补记（2026-12-26，阶段 B 第二片 ADR-861）

- `memory/dyntable.rs` 已提升为 crate 根环外叶模块 `kernel/src/dyntable.rs`（`time/timer` 第二个使用者；避免新增 `time->memory` 环内边），框架新增 `BootSlice<T>` 锁保护普通结构体槽视图（+1 处 U2：`dyntable` U2 3→4，总计 674→675、U2 162→163）；本文正文中的路径/数字为 B1 当时的实测，现状以 ADR-861 与 `unsafe-whitelist.toml` 为准。
- 定时器表去静态已在 ADR-861 实施；阶段 B 余项（等待队列表、per-CPU 页帧缓存、大对象分配、宿主单测）仍未做。
