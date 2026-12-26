# ADR-866：阶段 B 第五片——`BootTable`/`BootSlice` 独立宿主单测

状态：提议（草案，2026-12-27；阶段 B 第五片 B5 已实施并实测，阶段 B 余项仅剩大对象分配/内核堆扩展）

关联：ADR-858（阶段 B 定义）、ADR-860（动态表框架首版）、ADR-861（dyntable 提升叶模块 + BootSlice）、ADR-863（等待队列表去静态）、ADR-864（per-CPU 页帧缓存）、ADR-044（环内边棘轮）、ADR-760（`once`/`percpu`/`scratch` 的宿主影子模式）、`docs/GAP-ANALYSIS-2026-12-26.md`、`docs/architecture/crates.toml`、`docs/architecture/module-interfaces.toml`、`BACKLOG.md`

---

## 背景

阶段 B 前三片把 `BootTable`/`BootSlice<T>` 落成了 `kernel/src/dyntable.rs`（启动期分配一段 `MOD_BOOT` 连续页，`adopt` 清零后发布；`u32s`/`u64s`/`plain::<T>` 提供对齐受检的原子的/带类型切片视图），但当时只有内核 ktest 与 QEMU 启动路径在过这段代码，**没有独立宿主单测**：

- `dyntable` 里集中了 `core::ptr::write_bytes`、`slice::from_raw_parts`、`slice::from_raw_parts_mut`、`&*slice` 四处 `unsafe`（`dyntable:U2` 登记），宿主单测可以用真实可写内存把这些边界逐条钉住；
- 阶段 B 的退出判据明确要求「新框架/新分配器宿主单测 + 变异证红」；B4 已为 `memory/pcp.rs` 建了 `host-pcp`，本片补上 `dyntable` 的宿主影子；
- 现有内核侧只有 `sched`/`time`/`sync` 三个真实调用者的常规路径，未覆盖重复 `adopt` 不清零、未对齐/越界/长度溢出一律空视图、ZST 拒绝、`BootSlice::get` 越界、发布前清零的 Release/Acquire 可见性等负样本。

## 决策

### 1. 新增独立 crate `crates/host-dyntable`（0 处 unsafe）

- `src/lib.rs` 以 `#[path = "../../../kernel/src/dyntable.rs"]` **直接引入内核源码**，不做第二份实现；`dyntable.rs` 本身只依赖 `core`，因此宿主与内核跑的是同一份代码、同一批 `unsafe`。
- crate 头 `#![cfg_attr(not(test), no_std)]`，无任何 `unsafe`，不参与内核构建、不被内核依赖；沿用 `host-once`/`host-percpu`/`host-scratch`/`host-pcp` 的宿主影子模式。

### 2. 测试用真实可写页内存（`Box<Page>`）而非 mock 指针

- `#[repr(C, align(4096))] struct Page([u8; 4096])`；测试里 `Box::new(Page([0; 4096]))`，把 `&mut Page as *mut Page as u64` 作为 `adopt` 的 `va`；`Box` 在测试作用域内保持存活，模拟内核里「MOD_BOOT 启动期连续页永不归还」的生命周期。
- 通过 `&mut` 派生裸指针再转 `u64`，避免从共享引用派生后裸写造成的别名冲突；Reader/Writers 线程用 `std::thread::scope` 共享 `&BootTable`，靠 `base()`/`u64s()` 的 Acquire 与 `adopt` 的 Release 建立发布序。

### 3. 8 条用例（`tests/dyntable.rs`）

1. `empty_table_views_are_empty_and_invalid_adopt_rejected`：空表 `base/bytes=0`、三类视图全空；`adopt(0, 64)` 与 `adopt(va, 0)` 返回 `false` 且状态不变。
2. `adopt_zeroes_bytes_and_publishes_base_and_size`：先填 `0xA5`，`adopt(va, 256)` 后前 256 字节全零、之后保持 `0xA5`、`base==va`/`bytes==256`，三类视图非空且初值为 0。
3. `second_adopt_is_rejected_without_touching_state_or_memory`：第二次 `adopt` 返回 `false`，`base`/`bytes` 不变，第二段内存仍为 `0x3C`（拒绝路径不写）。
4. `u32s_honors_alignment_bounds_and_zero_length`：写入/读回、`byte_off=4`/尾部 `124,1` 合法；`len=0`、`byte_off=2`（未 4 对齐）、越界、起点等于末尾、`len*4` 溢出、`byte_off+len*4` 溢出全部空切片。
5. `u64s_honors_alignment_bounds_and_overflow`：同上的 8 字节对齐/边界/溢出格，含尾部 `120,1` 与 `120,2` 越界。
6. `plain_typed_view_mut_and_shared_access`：`plain::<Slot>(16, 2)` 的 `as_mut_slice` 写入、`get(0/1)` 读回同一份内存、`get(2)=None`，再取 1 槽视图看到同一首元素。
7. `plain_rejects_zst_misalignment_overflow_and_bounds`：`0,8` 恰好到末尾合法；`byte_off=4` 未按 `Slot` 对齐、`Zst`、`len=0`、越界、起点等于末尾、`len*size` 与 `offset+len*size` 溢出全部空视图；`BootSlice::empty()` 的 `len/get/as_mut_slice` 全空。
8. `reader_sees_region_after_adopt_release`：读者自旋等 `base()!=0`，看到 `bytes==128` 且两枚 `u64` 为 0 后写回 `0x55AA`；主线程 `adopt` 后等读者完成并读回 `0x55AA`，覆盖 Release/Acquire 发布序。

### 4. 登记（不改内核源码、不新增 unsafe/ktest）

- `Cargo.toml` workspace member 末尾加 `crates/host-dyntable`；`Cargo.lock` 增 `host-dyntable 0.1.0`；`docs/architecture/crates.toml` 增 `crate.host-dyntable = "host-dyntable"`（ADR-866 注释）。
- `tools/gen_baseline_snapshot.py` 的 `PACKAGES` 在 `host-pcp` 后加 `"host-dyntable"`；`.github/workflows/s1.yml` 的宿主测试行与 Miri 行各加 `-p host-dyntable`。
- `docs/BASELINE.md` 与 `docs/baseline-snapshot.json` 的**本片提交树**口径：30 个包 / 1593 条宿主测试（HEAD `61b7031` 的 1585 条 + `host-dyntable` 8 条；不含并行会话尚未提交的编辑器主题 +1 条）、workspace members 47、Miri packages 30；SBOM 三格式同步 `workspace_packages=47`。
- `docs/security/unsafe-whitelist.toml` / `unsafe-census.md`、`capacity-baseline.toml`、`module-interfaces.toml`、`lock-order.md` 不变（`dyntable` 源文件未改，宿主测试 crate 无 unsafe 且不新增依赖边）；内核 ktest 总数仍 173。

## 备选方案

1. **把 `#[cfg(test)] mod tests` 直接写进 `kernel/src/dyntable.rs`**：内核是 `no_std` 二进制，带自己的 `#[panic_handler]`，`cargo test -p aurora-kernel` 跑不起来；宿主影子 crate 是既有 `host-once`/`host-pcp` 已证明可行的做法。拒绝。
2. **在 `crates/host-dyntable` 复制一份 `dyntable` 实现再测**：测的是第二份代码，内核里那份改坏也不会红；必须 `#[path]` 直引源码。拒绝。
3. **用伪造整数地址或 `Vec<u128>` 当内存**：伪造地址会在 `adopt` 清零与切片构造处触发真写/真读；未对齐的 `Vec` 也无法验证页级清零范围。改用页对齐 `Box<Page>`。拒绝。
4. **只测常规路径，不做并发发布用例**：`adopt` 的核心契约是「清零完成后再 Release 发布 `base`/`bytes`」，只做单线程读回抓不到发布序写弱（先发布后清零）。保留读者/主线程用例。拒绝。
5. **把宿主测试名塞进 `module-interfaces.toml` 的 `test_targets`**：该字段登记的是内核 ktest 目标，宿主 crate 的登记走 `PACKAGES` + `crates.toml` 通道，混写会造成两套台账互相冒充。拒绝。

## 影响

- **代码**：新增 `crates/host-dyntable/{Cargo.toml,src/lib.rs,tests/dyntable.rs}`；无内核源码改动。
- **登记**：`Cargo.toml`、`Cargo.lock`、`docs/architecture/crates.toml`、`tools/gen_baseline_snapshot.py`、`.github/workflows/s1.yml`、`docs/BASELINE.md`、`docs/baseline-snapshot.json`、`docs/release/sbom.{json,spdx.json,cdx.json}`；新增 ADR-866、ADR-858 补记、GAP 分析同步、BACKLOG 段、`docs/adr/INDEX.md`。
- **不变**：内核镜像、syscall ABI、日志契约、unsafe 计数 678（U2 166）、`memory->arch` 棘轮 61、锁序、ktest 总数 173 全部不变；`dyntable` 内核行为未改。

## 验收与证据（2026-12-27 实测）

- **宿主测试**：`cargo test -p host-dyntable --offline` → **8 passed / 0 failed**（`build/test-host-dyntable-b5.log`）。
- **变异一（`adopt` 少清零最后 1 字节）**：把 `write_bytes(..., bytes)` 临时改为 `write_bytes(..., bytes.saturating_sub(1))` → `dyntable.rs` sha256 `b042457a…`，`cargo test -p host-dyntable` rc=101，**7 passed / 1 failed**，`adopt_zeroes_bytes_and_publishes_base_and_size ... FAILED`（`build/test-host-dyntable-b5-mut1.log`）。
- **变异二（`plain::<T>` 不再拒绝 ZST）**：把 `if elem == 0 || len == 0 || byte_off % align != 0` 去掉 `elem == 0` → sha256 `82db7b57…`，rc=101，**7 passed / 1 failed**，`plain_rejects_zst_misalignment_overflow_and_bounds ... FAILED`（`build/test-host-dyntable-b5-mut2.log`）。
- **还原复绿**：恢复 `dyntable.rs` 原字节（sha256 `edc73fd37f36ef116e9867e1f77430c18f0c9635b980fd0c5d2daa0e98b6ac10`）并刷新 mtime 后，8 passed / 0 failed（`build/test-host-dyntable-b5-after.log`）。
- **默认档构建**：`python tools/aurora.py build` rc=0（`build/build-866-b.log`，内核 25,637,744 字节）。
- **handles 档 QEMU**：`run --features handles --timeout 300` → **PASS(33)**，ELF `9f03802cdfbdc03cdca74d6230e8c1e853b4dbed2ee79c6e403e0903691977f5`（`build/run-866-b.log`，串口 `build/run-275442.log`）：
  `pcp(ADR-864): … LIFO同帧=true 扫描跳过缓存=true 清出=2 回基线=true 台账回基线=true`、`alloc/free: pcp=true`、`ktests: total=173 passed=173 failed=0 table_invalid=false`。

- **静态门禁**：`python tools/aurora.py check` **56/56、退出 0**（本片提交树在独立 worktree 复核，`build/check-866-b5-worktree.log`；独立检出沿用仓内 LF SBOM 行尾并把内核 ELF 放到 `target/x86_64-unknown-none/debug/aurora-kernel` 以过 `check-sbom-formats` / `check-nofloat`）。

## 迁移与回滚

- 迁移：无调用方改动；`host-dyntable` 只进宿主测试基线，不参与内核/用户程序构建。
- 回滚：删除 `crates/host-dyntable`，从 `Cargo.toml`/`Cargo.lock`/`crates.toml`/`gen_baseline_snapshot.py`/`s1.yml` 移除该包登记，还原 `docs/BASELINE.md`/基线快照/SBOM、ADR-866/858/GAP/BACKLOG/INDEX；无盘上格式或 ABI 影响。

## 未决

1. **阶段 B 余项**：大对象分配/内核堆扩展（`LARGE_MAX=2048`）尚未完成；阶段 B 退出判据尚未达成。
2. **Miri 实测**：本机未重跑 nightly Miri（CI 的 Miri 行已加入 `-p host-dyntable`）；宿主测试的 `Box<Page>` 转 `u64` 路径需在 CI Miri/strict-provenance 下确认（未验证）。
3. **内核侧覆盖**：宿主测试不验证 `adopt` 的 `va` 来自 `alloc_boot_contig` 的 PMM 连续页语义；该段仍由既有 handles 档 QEMU 启动与 ktests 覆盖。