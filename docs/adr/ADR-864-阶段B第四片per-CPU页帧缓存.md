# ADR-864：阶段 B 第四片——per-CPU order-0 页帧缓存

状态：提议（草案，2026-12-26；阶段 B 第四片 B4 已实施并实测，阶段 B 余项未做）

关联：ADR-858（阶段 B 定义）、ADR-863（等待队列表去静态）、ADR-063（FrameInfo/refcnt 分配器）、ADR-179（运行时数组与容量基线）、ADR-044（环内边棘轮）、ADR-047（锁序等级）、ADR-760（锁与共享状态）、`docs/GAP-ANALYSIS-2026-12-26.md`、`docs/architecture/module-interfaces.toml`、`docs/architecture/lock-order.md`、`docs/security/unsafe-whitelist.toml`、`BACKLOG.md`

---

## 背景

ADR-858 阶段 B 的剩余项里，物理页分配热路径仍是`phys_alloc_locked` 从低地址逐帧扫描 `FrameInfo.refcnt >= 1` 的 first-fit：

- 每次 order-0 分配/释放都要走全局扫描与 `fi_set_used`，刚释放的帧下一次分配往往还要重新扫回来；
- 没有 per-CPU 页帧缓存（Linux 的 per-CPU pageset 对应物），与 `docs/GAP-ANALYSIS-2026-12-26.md` 的「无 per-CPU 缓存/空闲链表」差距行对应；
- 本片只做 **per-CPU order-0 页帧缓存（LIFO）**，不碰内核堆/`GlobalAlloc`（`LARGE_MAX=2048` 留待后续），也不新增锁——缓存与既有 `PMM_LOCK`（`RANK_PMM = 30`）在同一临界区，`free_frames`、毒化、台账与 `OwnedFrames` 语义逐字不变。

## 决策

### 1. 新增纯数据结构模块 `kernel/src/memory/pcp.rs`（0 处 unsafe）

- `FrameCache<const N: usize>` 是固定深度 LIFO 页帧号栈：`frames: [u64; N]` + `len: usize`。
- 提供 `new` / `capacity` / `len` / `is_empty` / `contains` / `push` / `pop` / `clear` / `as_slice`；只依赖 `core`，无任何指针、锁或 `unsafe`。
- `push` 在满或重复时返回 `Err(frame)` 且**不改变缓存内容**；`pop` 是 LIFO；`clear` 返回清出的帧数。
- `kernel/src/memory/mod.rs` 增加 `pub(crate) mod pcp;`。

### 2. 每 CPU 一份缓存，深度 32，位于 `State.pcp`

- `const PCP_CAP: usize = 32;`（32 页 × `MAX_CPUS=8` 上限 256 页 = 1 MiB 缓存，只是缓存上限，不是可用内存容量）。
- `mm::State` 新增 `pcp: [FrameCache<PCP_CAP>; MEM_CPU_SLOTS]` 并零初始化；`MEM_CPU_SLOTS` 是 `mm.rs` 内统一 CPU 槽常量（等于 `arch::x86_64::cpu::MAX_CPUS`），State/初始化/循环共用它，同时把既有 `SD_ACKS`/`SD_INVLPG` 两行静态数组也改为 `MEM_CPU_SLOTS`——`memory->arch` 环内边站点数因此保持棘轮登记值 61（精确抵消新增 2 行引用），不改棘轮。
- 缓存操作全部在既有 `PMM_LOCK`（rank 30）内；**不新增锁、不改锁序等级**，`lock-order.md` 的 `RANK_PMM` 行只补保护范围说明（位图/`free_frames` 计数 + 每 CPU order-0 页帧缓存）。

### 3. `FI_CACHED` 位与扫描器语义

- `FrameInfo.flags` 新增 `FI_CACHED: u8 = 8`（与 `FI_FREE=0`、`FI_USED=1`、`FI_PINNED=2`、`FI_SEALED=4` 同位；`fi_set_used` 重写 flags 会同时清掉它）。
- 缓存帧的状态是：**refcnt = 0、已毒化、已记 `free_frames` 与台账，并额外带 `FI_CACHED`**；它不属于任何调用方，但全局扫描器必须视为「占用」。
- 新增 `fi_set_cached(f, cached)` / `fi_cached(f)`（2 处 U2，均持 PMM 锁，先检查 `frame_info` 已接管且 `f < frame_info_frames` 才访问 HHDM 元数组）。
- `frame_taken_for_scan(f, active)` 统一扫描判据：`active` 时看 `fi_refcnt(f) >= 1 || fi_cached(f)`，否则仍看位图；`phys_alloc_above` / `phys_alloc_contig` / `phys_alloc_locked` 的全局扫描都改用它。
- 防假 OOM：全局扫描首次失败且元数据已接管时，调用 `pcp_flush_all_locked()` 清掉全部 CPU 缓存的 `FI_CACHED` 位（只清位，不改 refcnt/free_frames/台账）后重试一次；缓存帧由此回到全局空闲池。

### 4. 分配与释放路径

- 释放：`frame_put` 的 refcnt 1→0 路径与 `phys_free` 的 active 路径，在 `fi_final_free`（毒化 + 台账 + `free_frames += 1`）之后调用 `pcp_put_locked(f)`：把 order-0 帧压入当前 CPU 缓存并置 `FI_CACHED`；满或重复时 `push` 返回 `Err`，不置位，帧留在全局空闲池。
- 分配：`phys_alloc_locked` 对 order-0 且 `frame_info_active()` 先尝试 `pcp_take_locked()`；命中时弹出帧、`fi_set_used(f, true, owner)`（同时清 `FI_CACHED`）、`free_frames -= 1`、`ledger_alloc(owner, 1)`，返回与全局扫描成功路径同口径的 `OwnedFrames`；未命中才走全局扫描。order>0 分配不走缓存。
- 对账/测试入口：新增公开 `pcp_cached() -> usize`（取 PMM 锁统计所有 CPU 缓存长度）与 `pcp_flush() -> usize`（取 PMM 锁清空全部缓存并返回清出数）。两者已登记到 `module-interfaces.toml` 的 `memory.public_api`。
- `pcp_cpu()` 读 `crate::arch::x86_64::cpu::self_slot()`，越界兜底回 0（防索引越界）。

### 5. 宿主测试台 `crates/host-pcp`（8 条）

- 新建独立 crate（`#![cfg_attr(not(test), no_std)]`，无 unsafe），用 `#[path = "../../../kernel/src/memory/pcp.rs"]` 引内核源文件，不抄第二份实现。
- 8 条测试覆盖：空缓存 `pop` 为 `None`、LIFO 顺序、满时拒绝且不驱逐、重复 `push` 被拒绝、`clear` 计数、零容量缓存、每 CPU 槽隔离、模型化往返保持 LIFO 与容量。
- 登记：`Cargo.toml` workspace member、`Cargo.lock`、`crates.toml`、`tools/gen_baseline_snapshot.py` 的 `PACKAGES`、`.github/workflows/s1.yml` 的宿主测试与 Miri 行、`docs/BASELINE.md`（29 个包 / 1585 条 = 已提交的并行 `aui-calendar` 28 条 + 本片 `host-pcp` 8 条；不含并行尚未提交的主题测试）、SBOM 三格式与 `docs/baseline-snapshot.json`。

### 6. 内核 ktest（不新增 ktest 行，总数仍 173）

在 `kernel/src/ktests/memory/mm.rs` 的 `t_alloc_free_returns_frames` 前加 `pcp_policy_check()`，并在该用例日志追加 `pcp=` 字段。检查内容：

1. `pcp_flush()` 清缓存并记 `base = free_frames()`、`live0 = resource::live_of(MOD_TEST)`；
2. 分配 `a`、`drop(a)` 后 `pcp_cached() >= 1`；
3. 再分配 `b` 必须 LIFO 拿回同一物理地址（`reuse`）；
4. `drop(b)` 后从 `a` 的页号起调用 `phys_alloc_contig(1, MOD_TEST, a_addr)`，扫描必须跳过缓存帧（`skip_ok`，返回不同地址）；
5. `pcp_cached()` 仍 >=1，`pcp_flush()` 清出 >=1，`free_frames` 回 `base`，`resource::live_of(MOD_TEST)` 回 `live0`。

## 备选方案

1. **每 CPU 空闲链表 + 新锁 `RANK_PCP`**：多一把锁、多一层与 `PMM_LOCK` 的锁序关系和重入/中断负样本；缓存只服务 order-0 且必须与 `FrameInfo`/`free_frames`/台账同临界区，新锁反而增加锁序负担。拒绝。
2. **改 `GlobalAlloc`/内核堆（`LARGE_MAX=2048`）**：属于阶段 B 下一项大对象分配，动 `heap.rs`/ADR-018/ADR-064，与本片独立；按「小步、一次一片」留待后续。拒绝合片。
3. **用全局位图/空闲链表替代逐帧扫描**：范围更大，牵动 `FrameInfo` 布局与所有 order 路径；本片先用固定 32 深度 per-CPU LIFO 验证热路径语义，保留全局扫描作为后备与防 OOM 重试。拒绝。
4. **缓存帧不置 `FI_CACHED`、只靠 refcnt==0 判断**：扫描会把缓存帧再次分出去（双重分配）；必须显式位（并由扫描+重试统一检查）。拒绝。
5. **在 `pcp_put_locked` 满时驱逐旧帧并覆盖缓存**：会造成同一帧在缓存里重复记录/释放路径账目错位；`FrameCache::push` 选择满/重复返回 `Err` 且不改缓存。拒绝。

## 影响

- **代码**：新建 `kernel/src/memory/pcp.rs`（纯 `FrameCache`）；`kernel/src/memory/mod.rs` 加 `pub(crate) mod pcp;`；`kernel/src/memory/mm.rs` 新增 `FI_CACHED`、`MEM_CPU_SLOTS`、`PCP_CAP`、`State.pcp`、`pcp_cpu`/`pcp_take_locked`/`pcp_put_locked`/`pcp_flush_all_locked`、`pcp_cached`/`pcp_flush`、`fi_set_cached`/`fi_cached`/`frame_taken_for_scan`，并接入 `frame_put`/`phys_free`/`phys_alloc_locked`/`phys_alloc_above`/`phys_alloc_contig` 的扫描与重试；`kernel/src/ktests/memory/mm.rs` 增加 `pcp_policy_check` 与 `pcp=` 日志字段。
- **登记**：`docs/security/unsafe-whitelist.toml` 的 `memory/mm` U2 63→65、total 676→678、U2 164→166；`docs/security/unsafe-census.md` 顶部说明/汇总/`### memory/mm` 行号重排为 82 行并补两处新 U2；`module-interfaces.toml` 的 memory `source_modules` 加 `memory/pcp`、`resource_ownership` 补每 CPU order-0 页帧缓存、`public_api` 加 `mm::pcp_cached`/`mm::pcp_flush`；`lock-order.md` 的 `RANK_PMM` 行补说明（rank 不变）；`capacity-baseline.toml` 无新增 `MAX_*`（`PCP_CAP` 是缓存深度上限，不是容量基线常量）。
- **不变**：`free_frames` 计数、毒化字节 `0xa5`、`resource` 台账、`OwnedFrames`/`SharedFrame`/`FrameInfo` 对调用方的语义；`phys_alloc` 系列签名；`memory->arch` 棘轮 61（通过 `MEM_CPU_SLOTS` 复用既有静态数组引用保持不增）；syscall ABI、日志契约（仅 ktest 追加 `pcp=` 字段与一条 `pcp(ADR-864)` 行）；无新锁、无新 rank、无新 syscall。

## 验收与证据（2026-12-26 实测）

- **宿主测试**：`cargo test -p host-pcp --offline` → **8 passed / 0 failed**（`build/test-host-pcp-b4-final.log`）。
- **默认档构建**：`python tools/aurora.py build` 成功（`build/build-864-b.log`，内核 25,637,784 字节）。
- **静态门禁**：`python tools/aurora.py check` **56/56、退出 0**（`build/check-864-b.log`，当时工作树含并行 `aui-calendar` 改动）；本片提交树在独立 worktree 复核 **56/56、退出 0**（`build/check-864-b4-worktree.log`）。
- **handles 档 QEMU**：`run --features handles --timeout 300` → **PASS(33)**，ELF `9f03802cdfbdc03cdca74d6230e8c1e853b4dbed2ee79c6e403e0903691977f5`（`build/run-864-b.log`，串口 `build/run-275438.log`；还原复跑 `build/run-864-after-b.log` 同 ELF，串口 `build/run-275441.log`）：
  - `alloc/free: base=99377 alloc=99376 free=99377 frame=0x2a5000`
  - `pcp(ADR-864): frame=0x216 释放后缓存=1 LIFO同帧=true 扫描跳过缓存=true 清空前缓存=2 清出=2 回基线=true 台账回基线=true`
  - `alloc/free: pcp=true`、`t_alloc_free_returns_frames -> ok`、`ktests: total=173 passed=173 failed=0 table_invalid=false`
- **变异一（旁路缓存命中）**：`pcp_take_locked` 的 `if !frame_info_active()` 临时改为 `if true || !frame_info_active()` → ELF `c0d185b3fff2011ebadccfd4d21f05c06d88c323821662589a3739da91ca314b`、**FAIL(35)**（`build/run-864-mut1-b.log`，串口 `build/run-275439.log`）：
  `pcp(ADR-864): frame=0x216 释放后缓存=1 LIFO同帧=false 扫描跳过缓存=true 清空前缓存=3 清出=3 回基线=true 台账回基线=true`、`alloc/free: pcp=false`、`[FAIL] t_alloc_free_returns_frames -> failed`、`ktests: total=173 passed=172 failed=1`。
- **变异二（连续帧扫描忽略缓存位）**：`phys_alloc_contig` 的扫描判据临时改为 `if active { fi_refcnt(f + k) >= 1 } else { bit_get(f + k) }`（跳过 `fi_cached`）→ ELF `271d9019a7be0b5e743b560081f29266eb6a6a5e843079cc012fe4eb0cb16ddb`、**EXCEPTION(39)**（`build/run-864-mut2-b.log`，串口 `build/run-275440.log`，崩溃现场 `build/crash-271d9019a7be.log`）：
  `pcp(ADR-864): frame=0x216 释放后缓存=1 LIFO同帧=true 扫描跳过缓存=false 清空前缓存=1 清出=1 回基线=true 台账回基线=true`、`alloc/free: pcp=false`、`[FAIL] t_alloc_free_returns_frames -> failed`；随后测试链在后段触发 `L4 integrity: DoubleFree base=0x216000 owner=16`。该变异让连续帧扫描把仍在 per-CPU 缓存里的帧再次分出去，目标用例先精确报 `扫描跳过缓存=false`，后续重复分配/释放把系统推到完整性失败，证明扫描必须把 `FI_CACHED` 当占用。
- **还原复绿**：`mm.rs` 恢复 B4 最终字节（sha256 `8a4a675681fbef0ee33c736896a59a835748e3169f8a373015ef0392603d7ccb`）并刷新 mtime 后，与首跑相同 ELF `9f03802cdfbd…`、**PASS(33)**、173/173（`build/run-864-after-b.log` / 串口 `build/run-275441.log`）。

## 迁移与回滚

- 迁移：调用方无需改动；`phys_alloc_(0)` 命中缓存时返回同一 `OwnedFrames` 形态，order>0 分配、`frame_get` 共享帧、毒化检查与台账对账口径不变。新增的 `FI_CACHED` 位只在 `FrameInfo.flags` 内部使用，不改变已公开的 flags 语义（`FI_USED`/`FI_PINNED`/`FI_SEALED` 值不变）。
- 回滚：恢复 `mm.rs` 到 B4 前版本、删除 `memory/pcp.rs` 与 `crates/host-pcp`、移除 `mod pcp` 与 `t_alloc_free_returns_frames` 的 `pcp_policy_check`，并还原 `unsafe-whitelist.toml`（memory/mm U2 65→63、total 678→676、U2 166→164）、`unsafe-census.md`、`module-interfaces.toml`、`lock-order.md`、`crates.toml`、`Cargo.toml`/`Cargo.lock`、`tools/gen_baseline_snapshot.py`、`.github/workflows/s1.yml`、`docs/BASELINE.md`、基线快照与 SBOM；无盘上格式或 syscall ABI 变化。

## 未决

1. **阶段 B 余项**：大对象分配/内核堆扩展（`LARGE_MAX=2048`）、`BootTable`/`BootSlice` 独立宿主单测尚未完成；阶段 B 退出判据尚未达成。
2. **缓存策略**：当前为固定深度 32 的每 CPU LIFO，无高水位批量回收/批量返还（Linux pageset 的 high/batch 语义）与 NUMA/跨 CPU 迁移回收；order>0 仍走全局扫描；缓存命中统计/水位观测接口未公开。
3. **并发压力**：handles 档为单 BSP 测试路径；多核并行 `phys_alloc(0)`/`phys_free` 的 per-CPU 隔离、AP 启动/任务回收下的缓存对账与高负载 OOM 重试未实测。
4. **未验证面**：整链 `test`（126 行）、其它特性档、Miri/fuzz、真机均未跑/未验证；`pcp.rs` 的宿主测试只覆盖纯数据结构，不等于内核接线已在多核下证明。
5. **AOCI 索引**：本会话 AOCI MCP 不可用，未更新。