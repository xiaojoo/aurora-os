# ADR-867：阶段 B 第六片——大对象页粒度页槽分配与内核堆扩展

状态：提议（草案，2026-12-27；阶段 B 第六片 B6 已实施并实测，阶段 B 六片全部完成）

关联：ADR-858（阶段 B 定义）、ADR-860（动态表框架）、ADR-861（dyntable 提升叶模块 + `BootSlice`）、ADR-863（等待队列表去静态）、ADR-864（per-CPU order-0 页帧缓存）、ADR-866（`BootTable`/`BootSlice` 独立宿主单测）、ADR-018（内核堆 OOM 出口，决策 2 的 `> LARGE_MAX` 边界由本片修订）、ADR-026（堆上限与按段开缓冲禁令）、ADR-064（KBuf 大块走 HHDM，不经本堆）、ADR-081（`HEAP(10)` 内不得等 VMM，补映射先取 `GROW(4)`）、`docs/GAP-ANALYSIS-2026-12-26.md`、`docs/architecture/module-interfaces.toml`、`docs/architecture/lock-order.md`、`BACKLOG.md`

---

## 背景

阶段 B 前五片分别交付了启动期动态表（B1）、`dyntable` 叶模块与定时器表去静态（B2）、等待队列表去静态（B3）、每 CPU order-0 页帧缓存（B4）以及 `BootTable`/`BootSlice` 独立宿主单测（B5）。`kernel/src/memory/heap.rs` 的分配器自 ADR-018 起有一条明确硬边界：

- 小对象只有 8 档 `CLASSES = [16, 32, 64, 128, 256, 512, 1024, 2048]`，`LARGE_MAX = 2048`；
- `layout.size() > LARGE_MAX` 或 `layout.align() > 16` 的请求直接 `None` 并让 OOM 计数 +1，经 `GlobalAlloc`/`handle_alloc_error` 升 L4；
- 原因写在旧注释里：大对象若做成每次 `mm::map` 的独立映射，需要长期持有 `mm::Mapping`（它拥有物理页），而 `GlobalAlloc` 接口里没有任何地方能安放这个所有权，另建全局表又要先有分配器。

这条边界让所有 `> 2 KiB` 的内核对象（更大的 `Vec`、文件/网络缓冲、大结构体数组）都无堆可用。阶段 B 的退出判据要求「分配器独立宿主单测 + 新负样本 + `check-capacity-baseline` 双向对账绿 + ktests 过」，B6 是阶段 B 最后一项。另有两个既有判据必须同步修订：

1. `t_heap_rejects_oversize` 过去拿 `LARGE_MAX + 1` 当失败边界；
2. `fault-heap-oom` 过去注入 `Vec::with_capacity(LARGE_MAX + 1)`，要求 `GlobalAlloc` 返回 null 后走 panic → 退出 39。

## 决策

### 1. 小对象 8 档不变，`> LARGE_MAX` 走同一堆窗口的页粒度大槽

- `CLASSES` 与 `LARGE_MAX = 2048` 保留原语义：`<= 2048` 且 `align <= 16` 仍走原 8 档自由链表，不做任何改动。
- 新增 `LARGE_PAGES_MAX = WINDOW / PAGE - 1 = 1023`（4 MiB 窗口减首部永不映射的 guard 页），并公开
  `pub const LARGE_ALLOC_MAX: usize = LARGE_PAGES_MAX * PAGE = 4,190,208` 字节作为单次大对象请求上限。
- 大对象**不调用 `mm::map`、不新建 `Mapping` 所有权对象**：它直接切在既有堆窗口 `[base, end)` 里。
  这些页本来就在 `grow_core` 中以 `Mapping::forget` 长期占用，所有权归 `HEAP` 窗口本身，因此
  `GlobalAlloc` 不需要额外安放 `Mapping` 的地方。
- 大槽按 4 KiB 页向上取整，只保证页对齐（`align <= PAGE`）；`align > PAGE`、`size == 0` 或页数
  超过 `LARGE_PAGES_MAX` 仍返回 `None` 且 OOM 计数 +1（不悄悄放宽对齐契约）。
- **锁序不变**：大对象命中 `HEAP(10)` 内的自由表或直接切 `bump`；需要补映射时走新增
  `grow_and_alloc_large`，仍是先 `GROW(4)` 再 `HEAP(10)`，且等 VMM 前先放掉 `HEAP`（ADR-081
  决策 1 条件 2）。不新增锁、不新增 rank，`lock-order.md` 不变。

### 2. 同页数大槽自由表（LIFO，页对齐槽位复用）

- `Heap` 新增 `free_large: [usize; LARGE_PAGES_MAX + 1]`，下标是页数（1..=1023），存该页数
  空闲槽的页对齐首址（空为 0）。这本质上是**按页数分桶的侵入式自由链表**：释放时把
  `next` 指针写进槽位首字，`try_alloc_large` 命中时读出 `next` 后把首址返回给调用方。
- 复用与记账口径：
  - `try_alloc_large` 先查 `free_large[pages]`，命中不再推进 `bump`，`window_used` 不增；
  - 未命中按 `large::align_up(bump, PAGE)` 切页对齐槽；若 `map_next < aligned + len` 调
    `grow_and_alloc_large` 补映射（一次性补齐到 `aligned + len`，继续走 `grow_core`）；
  - 成功分配 `bump_counters(len)`，`len = pages * PAGE`（不是请求的原始 `size`，保证与释放
    `dealloc_large` 的 `len` 对称）；
  - `dealloc_large` 先 `slot_plan(size, align, PAGE, LARGE_PAGES_MAX)` 复核同页数计划，拒绝
    ISR、越界或未页对齐指针（走既有 `fatal_dealloc` 并先放锁），成功把槽挂回同页数表并递减
    `LIVE_BYTES`/`LIVE_COUNT`；`window_used` 与小对象一样保留 bump 峰值记账，不回退；
  - `stats().free_slots` 同时统计小类非空链与非空大槽页数桶数量。
- **不合并、不跨页数拆分**：大槽只有同页数复用；小对象与大对象之间也不互转。碎片由
  `window_used`/`live_bytes` 暴露并记入 BACKLOG，不在本片做 buddy/coalesce。

### 3. 纯策略模块 `kernel/src/memory/large.rs` + 宿主影子 `crates/host-large`

- 新增 `kernel/src/memory/large.rs`（`memory` 内 `pub(crate) mod large`，0 处 unsafe）：
  - `slot_plan(size, align, page, max_pages) -> Option<(usize, usize)>`：校验 `size>0`、`page`
    为 2 的幂且非零、`align` 为 2 的幂且 `<= page`、`max_pages>0`、`pages = size.div_ceil(page)`
    不超界且 `pages * page` 不溢出；
  - `align_up(value, align) -> Option<usize>`：2 的幂对齐 + `checked_add` 溢出返回 `None`。
- `heap.rs` 的大对象路径只调用这两个纯函数，不在内核里复制边界判断。
- 新增独立宿主测试台 `crates/host-large`（`#[path = "../../../kernel/src/memory/large.rs"]`
  直引内核源码，0 unsafe），8 条用例覆盖：页数向上取整（1/2048/2049/4096/4097/8192/8193）、
  `MAX_PAGES=1023` 的恰好最大页与 +1 越界、`size=0`/`page=0`/非 2 的幂页、`align` 为 0/非 2 的幂/
  `PAGE+1`/`2*PAGE` 拒绝、`align_up` 边界与溢出、以及 `size` 扫掠不变量（`bytes >= size` 且浪费
  `< PAGE`）。

### 4. ktest 与故障注入边界同步修订

- `kernel/src/ktests/memory/heap.rs` 的 `t_heap_rejects_oversize`（保留原名与 ktest 总数 173）改为：
  - `LARGE_MAX + 1` 分配成功，首尾字节所在页都已映射（`mm::is_mapped`），写 `0x5a`/`0xa5` 回读一致；
  - 释放后再分配同 `Layout` 复用同一指针、`window_used` 不增；
  - 释放后 `live_bytes`/`live_count` 回到基线；
  - `LARGE_ALLOC_MAX + 1` 与 `align = PAGE * 2` 的请求均返回 `None` 且 OOM 各 +1。
- `t_heap_slots_are_mapped` 的分配类别加入 `heap::LARGE_MAX + 1`（每类 40 次），让大对象
  `grow_and_alloc_large` 的补映射路径真正越过 64 KiB 预映射区被走到；总持有槽位数由 120 增到 160。
- `kernel/src/main.rs` 的 `fault-heap-oom` 注入请求改为 `Vec::with_capacity(heap::LARGE_ALLOC_MAX + 1)`，
  保持「超过分配器上限 → `GlobalAlloc` 返回 null → `handle_alloc_error` → panic → 退出 39」契约。
- `docs/adr/ADR-018-内核堆OOM出口.md` 末尾加补记：决策 2 中「`> LARGE_MAX` 返回 None」的阈值
  改由 `LARGE_ALLOC_MAX + 1` / `align > PAGE` 承担，小对象 8 档上界 `LARGE_MAX=2048` 不变。

### 5. unsafe 与门禁登记

- `memory/heap` 新增 2 处 U2：`try_alloc_large` 读大槽自由表 `next`、`dealloc_large` 写 `next`。
  槽位在堆窗口内、页对齐且至少 1 页（≥ 8 字节），读写都在 `HEAP(10)` 锁内；释放前用
  `slot_plan` 同页数校验长度并拒绝 ISR/越界/未页对齐。`memory/heap` U2 5→7。
- `ktests/memory/heap` 因新 ktest 的写入、回读与两次释放共新增 4 个 `unsafe` 块，U6 6→10。
- 总计 unsafe：678 → **684**（U2 166→168、U6 51→55）；`unsafe-whitelist.toml` 与
  `unsafe-census.md` 同步。
- `module-interfaces.toml`：`memory.source_modules` 加 `memory/large`；`public_api` 加
  `heap::LARGE_ALLOC_MAX`；`resource_ownership` 写明大小槽共用窗口与锁序；`error_policy` 写明
  `LARGE_ALLOC_MAX`/`align>PAGE` 的 OOM/None 口径；`unsafe_scope` 仍为 `memory/heap:U2`（类别不变）。
- 宿主基线登记：`Cargo.toml`、`Cargo.lock`、`docs/architecture/crates.toml` 增 `host-large`；
  `tools/gen_baseline_snapshot.py` `PACKAGES` 增 `"host-large"`；`.github/workflows/s1.yml` 宿主
  测试行与 Miri 行各加 `-p host-large`；本片提交树基线为 31 个包 / 1601 条宿主测试、workspace
  members 48、Miri packages 31；SBOM 三格式同步 `workspace_packages=48`。
- `capacity-baseline.toml`：`LARGE_ALLOC_MAX` 不是 `MAX_*: usize` 命名，容量基线门禁不强制登记；
  未新增 `MAX_*` 常量。

## 备选方案

1. **每次大对象单独 `mm::map` + 全局 `Mapping` 表**：回到 ADR-018 指出的所有权难题；全局表本身
   要分配，且每次 alloc/dealloc 进入 VMM 锁与 shootdown 路径，成本与递归风险都更高。拒绝。
2. **另开一段独立大对象 VA 窗口并加新锁**：需要新 VA 保留、新锁与 `lock-order.md` rank，且与小
   对象窗口分裂出两套前沿；本片目标是最小改动闭合 `LARGE_MAX` 边界。拒绝。
3. **用固定数组保存大槽空闲地址（不写侵入式 next）**：静态数组要么按容量占内存，要么满时静默
   泄露窗口；侵入式自由链表与现有小类写法同形，只多两处已登记 unsafe。拒绝。
4. **要求 `align > PAGE` 的大对象也成功（向上取整到 `align`）**：会改变页槽大小与页数计划，且
   调用方几乎都只需要 `<= PAGE` 对齐；先显式拒绝并计 OOM，等真实调用者出现再单独立 ADR。拒绝。
5. **允许不同页数桶之间拆分/合并（buddy 式）**：复杂度和负样本数量远超本片；先交付同页数
   复用与明确碎片记账，buddy/coalesce 记 BACKLOG。拒绝。
6. **只扩大小对象档位而不是做页槽（例如加 4096/8192 档）**：仍然有上限，且「大于 2 KiB」的
   真实需求没有上界；还会破坏 8 档容量表与已有 `LARGE_MAX` 语义。拒绝。

## 影响

- **代码**：`kernel/src/memory/large.rs`（新）、`kernel/src/memory/mod.rs`（加 `large` 模块）、
  `kernel/src/memory/heap.rs`（`LARGE_ALLOC_MAX`/`LARGE_PAGES_MAX`/`free_large`/`try_alloc_large`/
  `grow_and_alloc_large`/`dealloc_large`/`try_alloc`/`dealloc`/`stats`）、
  `kernel/src/ktests/memory/heap.rs`、`kernel/src/main.rs`（`fault-heap-oom` 注入请求）、
  `crates/host-large/{Cargo.toml,src/lib.rs,tests/large.rs}`（新）。
- **行为**：`> 2048` 字节且 `align <= 4096`、`size <= 4,190,208` 的堆请求由必败变成可用页槽；
  `> 4,190,208` 或 `align > 4096` 仍失败并计 OOM；`fault-heap-oom` 的失败边界随之上移，退出码
  仍为 39；无 syscall/ABI/日志契约变化，无新锁/rank。
- **计数**：unsafe 678→684（U2 166→168、U6 51→55）；`memory->arch` 棘轮不变（61）；ktest 总数
  仍 173；宿主测试基线 1593→1601、包 30→31；workspace members 47→48；SBOM workspace_packages
  47→48。
- **仍不做**：跨页数合并/拆分、`align > PAGE`、超过 4 MiB 的单次分配、大对象 `mmap`/页缓存、
  NUMA/跨窗口、多核并发大对象压测。

## 验收与证据（2026-12-27 实测）

- **宿主测试**：`cargo test -p host-large` → **8 passed / 0 failed**（`build/test-host-large-b6.log`）。
  `large.rs` 原 sha256 `c6239b5052755e7aeb7fe6c141f48e6ecd20d64a41af7bed6b16071a62fd977a`。
- **宿主变异一（页数不再向上取整）**：`let pages = size.div_ceil(page);` 改为 `size / page` →
  sha256 `749827f417a82483246d4eb86ceed02244fed660ca0514b092a3006c21d10058`，rc=101，
  **3 passed / 5 failed**（`slot_plan_rounds_size_up_to_pages` 等 5 条红，
  `build/test-host-large-b6-mut1.log`）。
- **宿主变异二（放行 `align > PAGE`）**：去掉 `slot_plan` 中 `|| align > page` → sha256
  `83ef28484f2bb95ab9e71d9aa05fe0bdfe1eeec55bb8ee7ab775f3330081446d`，rc=101，
  **7 passed / 1 failed**（`slot_plan_requires_power_of_two_align_within_page` 红，
  `build/test-host-large-b6-mut2.log`）。
- **宿主还原复绿**：恢复 `large.rs` 原字节并刷新 mtime 后 8 passed / 0 failed
  （`build/test-host-large-b6-after.log`）。
- **默认档构建**：`python tools/aurora.py build` rc=0、零警告（`build/build-867-b.log`，内核
  **25,671,048 字节**；B5 的 25,637,744 字节为改动前读数，差 33,304 字节，包含 ktest 增量）。
- **handles 档 QEMU**：`python tools/aurora.py run --features handles` → **PASS(33)**，
  ELF `fffe4100590e9a125fbb6d029475dcba6412db006d44b46919840ccea9e694c2`（`build/run-867-b.log`，
  串口 `build/run-275445.log`；还原复跑 `build/run-867-after-b.log`，串口 `build/run-275448.log` 同 ELF）：
  - `heap large(ADR-867): mapped=true readback=true reused=true window_used 2048 -> 8192 live_bytes 128 -> 4224 -> 128 live_count 1 -> 2 -> 1`；
  - `heap oversize: got=true oom 0 -> 1; large_align_got=true oom 1 -> 2`；
  - `heap slots: 160 held, window used=303600 mapped=307200`（大对象补映射路径被走到）；
  - `ktests: total=173 passed=173 failed=0 table_invalid=false`、`verdict: PASS`、`qemu-exit=33`。
- **内核变异一（旁路大对象自由表复用）**：`try_alloc_large` 的 `if st.free_large[pages] != 0`
  改为 `if false && st.free_large[pages] != 0` → `heap.rs` sha256
  `5da40e6c8ac19bacf4720c4b4ce45fd7e34486b1a49857ca5a42882670b849fa`，QEMU **FAIL(35)**，
  `heap large ... reused=false`、`ktests: total=173 passed=172 failed=1`（`build/run-867-mut1-b.log`，
  串口 `build/run-275446.log`）。
- **内核变异二（大对象补映射判据漏掉 `<` 边界）**：`if st.map_next < aligned + len` 改为
  `if st.map_next == aligned + len` → sha256
  `9faf71b5af47ebebc1461c34a97dbfb6c1409da9c35ebb97828ad18445cb7e9d`，QEMU **FAIL(35)**，
  `fatal ... heap slot 0xffff800020034000..0xffff800020034800 lands on unmapped page`、
  `ktests: total=173 passed=172 failed=1`（`build/run-867-mut2-b.log`，串口 `build/run-275447.log`）。
- **内核还原复绿**：恢复 `heap.rs` 原字节（sha256 `c0ceb5bba7db5f4f83b59a762f8cd527d4db08c428b3406fe9647ae75cc7e948`）
  并刷新 mtime 后，handles 档同 ELF `fffe4100…` PASS(33)（`build/run-867-after-b.log`，串口
  `build/run-275448.log`）。
- **静态门禁**：`python tools/aurora.py check` 在本片提交树独立 worktree 复核 **56/56、退出 0**
  （`build/check-867-b6-worktree.log`；独立检出按 B5 同样口径统一 SBOM 三文件 LF 行尾并把内核
  ELF 放到 worktree 的 `target/x86_64-unknown-none/debug/aurora-kernel`）。

## 迁移与回滚

- 迁移：调用方无需改代码；原先 `> LARGE_MAX` 必败的调用现在可能成功，原先拿该失败当 OOM 演练
  的注入点（仅 `fault-heap-oom`）已随本片改到 `LARGE_ALLOC_MAX + 1`。无盘上格式/ABI 变化。
- 回滚：删除 `kernel/src/memory/large.rs`、`crates/host-large` 及 `mod.rs` 的 `large` 模块；
  还原 `heap.rs`/`ktests/memory/heap.rs`/`main.rs` 到 B5 提交 `b8f8a87`；移除 `module-interfaces.toml`
  的 `LARGE_ALLOC_MAX`/`memory/large` 与 unsafe 台账增量；从 `Cargo.toml`/`Cargo.lock`/`crates.toml`/
  `gen_baseline_snapshot.py`/`s1.yml` 移除 `host-large`；还原基线/SBOM、ADR-867/858/018/GAP/BACKLOG/INDEX。

## 未决与未验证

1. **未验证**：宿主 Miri（`cargo +nightly miri test -p host-large`）本机未跑；整链 `test` 126 行、
   其余特性档（`fs-open`、`fault-heap-oom`、`aurorafs` 等）、fuzz、多核并发大对象分配/释放压力、
   真机 M7 均未验证。`fault-heap-oom` 的矩阵行本片未重跑，仅改了请求边界并保持代码路径与 39 契约。
2. **设计边界**：大槽不跨页数合并/拆分，也不与小对象互转；`align > PAGE` 与单次 `> LARGE_ALLOC_MAX`
   仍返回 `None` 计 OOM；`window_used` 按 bump 峰值不回退，碎片诊断仍靠 `live_bytes`/`window_used`。
3. **阶段 B 状态**：六片（B1–B6）均已实施并实测；本片完成后阶段 B 退出判据已满足（分配器宿主
   单测、变异证红、ktests 173/173、handles 档 PASS、`check` 56/56）。后续阶段 C（信号/阻塞语义）
   按 ADR-858 另立 ADR 推进，不在本片范围。
4. **并行会话**：工作树仍有并行未提交的 `aui-desktop`/`aui-qalc`/`ADR-814` 等改动；本片提交继续
   按 B4/B5 方式隔离，不携带也不回滚这些文件。