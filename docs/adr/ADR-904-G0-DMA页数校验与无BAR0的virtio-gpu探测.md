# ADR-904：G0——DMA 页数 2 的幂硬校验、无 BAR0 的 virtio-gpu-pci 探测与 QEMU 测试档

状态：已采纳并验证本片（2026-12-30）
关联：ADR-169（DMA 页数按 2 的幂分配）、ADR-239/ADR-240（`display/gpu.rs` 设备层与真探测）、ADR-760（`DriverCtx` 无 `unsafe`）、`plan.md` 修订版 M1（G0 测试基线）。

## 一、背景

修订后的 GPU 分片计划把 **G0 测试基线**列为第一片，原因是后续 G1/G2（VirtIO-GPU 控制队列）没有可靠测试台就无从证明。侦察源码后确认三个已知缺口：

1. `DriverCtx::alloc_dma()` 注释写着「页数必须是 2 的幂」，但代码只检查 `len == 0 || len % PAGE != 0`，随后直接 `(len / PAGE).ilog2()` —— 向下取整。传 `1000 * PAGE` 会只分配 512 页，却仍按原 `len` 填 `MmioWindow`/`DmaEntry.len`；传 3 页会静默变成 1 页。
2. `display/gpu.rs::probe_device()` 对所有显示设备硬要求 BAR0 是内存型，否则回 `NoMmio`。但 QEMU 的 `virtio-gpu-pci`（`1af4:1050`，class `0380`）**没有 BAR0**：QMP `query-pci` 实测内存 BAR 只有 BAR1（4 KiB，32 位）与 BAR4（16 KiB，64 位）。
3. `tools/aurora.py` 没有任何 GPU 测试档，默认 QEMU 也不挂 `virtio-gpu-pci`；宿主机没有独立仪器核对三套显示配置的 PCI ID / Class / BAR 布局。

本片只做 G0：**不映射 MMIO、不写寄存器、不协商 VirtIO 特性、不发起命令队列、不做 2D 扫描/截图**。这些属于后续片（G1–G4）。

## 二、决策与改动

### 1. 内核：把 DMA 页数不变量提成纯函数并硬拒绝

- `kernel/src/driver/mod.rs`：
  - 新增模块级 `pub(crate) fn dma_order_for_len(len: usize) -> Result<u8, DriverError>`：
    - `len == 0 || len % PAGE != 0` → `DriverError::Denied("长度必须是整页的非零倍数")`；
    - `pages = len / PAGE` 非 2 的幂 → `DriverError::Denied("页数必须是 2 的幂")`；
    - 通过后取 `pages.trailing_zeros()` 转 `u8`。
  - `alloc_dma()` 保留先查 `apic::in_isr()`（`WrongContext` 优先），再调用该纯函数；在碰 `phys_alloc` / VA 保留 / 句柄表之前拒绝坏形状。
- 不新增 `MAX_*`、锁、`unsafe`、syscall、crate；`module-interfaces.toml` / `capacity-baseline.toml` / `lock-order.md` / `unsafe-whitelist.toml` 均未改。

### 2. 内核测试：`t_driver_ctx` 增 DMA 坏形状负样本（不增用例条数）

- `kernel/src/ktests/driver/driver.rs` 的 `t_driver_ctx`：
  - 撤销 DMA 之后（三本账回到基线）追加 `alloc_dma(1000 * PAGE)`、`alloc_dma(3 * PAGE)`、`alloc_dma(PAGE + 1)`，要求三者都回 `DriverError::Denied(_)`；
  - 同时断言拒绝后 `resource::live_of(MOD_TEST)`、`driver::occupancy()`、`mm::reservation_count()` 与基线全等（无泄漏/无半分配）；
  - 新增日志行 `ctx: DMA 坏形状拒 1000页=... 3页=... 非整页=... 拒绝后台账不变=...`；判据并入原 `ok`。
  - 未新增 `ktest!` 注册，默认档仍为 **118 条**。

### 3. 显示层：允许无 BAR0 的 virtio-gpu-pci，同时保留 BAR0 语义

- `kernel/src/display/gpu.rs`：
  - 新增 `pub struct MemBar { index: u8, base: u64, len: u64, is_64: bool }`；
  - `GpuReading` 增加 `pub first_mem_bar: Option<MemBar>`，保留 `bar0`/`bar0_len`/`bar0_64`（BAR0 缺失时为 `0/0/false`）；
  - `probe_device()` 分两条路：
    - `GpuKind::VirtioGpu`：从 BAR0 扫到 BAR5，跳过配置空间全 0/全 1 与 IO BAR，跳过 64 位 BAR 占用的高半槽位；对每块存在内存 BAR 调 `size_mem_bar()`，尺寸不成形状回 `BadBar`；首个有效内存 BAR 填进 `first_mem_bar`；一块都没有才回 `NoMmio`；
    - 其余显示型号：保持原语义，必须 BAR0 内存型且尺寸为 2 的幂，`first_mem_bar` 填为 BAR0。
  - 仍不映射 MMIO、不读寄存器、不设模式。
- `kernel/src/ktests/display/gpu.rs` 的 `t_gpu_probe`：
  - 断言 `first_mem_bar` 存在、索引 `<= 5`、长度非 0 且为 2 的幂；
  - 非 `VirtioGpu` 仍要求 `bar0_len` 非 0 且为 2 的幂；`VirtioGpu` 允许 `bar0_len == 0`，并要求 ID 为 `1af4:1050`；
  - 日志增打 `首个内存BAR=<index>(<base>/<len>/<64>)`；非显示设备负样本保持不变。

### 4. 工具：`virtio-gpu` QEMU 档与宿主机第二仪器

- `kernel/Cargo.toml`：新增空特性 `virtio-gpu = []`（默认关）。
- `tools/aurora.py`：
  - 新增 `GPU_FEATURES = {"virtio-gpu"}`；
  - 仅当特性开启时向 QEMU 追加 `-vga none -device virtio-gpu-pci,xres=1280,yres=800`（`-vga none` 取消默认 std VGA，否则 `probe_first()` 会先撞到 `1234:1111`）；
  - 默认档的 QEMU 启动参数逐字不变；不新增门禁，不新增判定表行。
- `tools/gpu_probe.py`（新增，宿主机第二仪器）：
  - 用 QMP `query-pci` 对三套配置核对 PCI ID、Class、内存 BAR 编号/尺寸/64 位标记，**不写死物理地址**：
    - `VGA`：`1234:1111` class `0300`，内存 BAR 0(16 MiB)/2(4 KiB)/6(64 KiB)；
    - `virtio-vga`：`1af4:1050` class `0300`，内存 BAR 0(8 MiB)/2(16 KiB/64 位)/4(4 KiB)/6(64 KiB)；
    - `virtio-gpu-pci`：`1af4:1050` class `0380`，**无 BAR0**，内存 BAR 1(4 KiB)/4(16 KiB/64 位)。
  - `--self-test` 用合成 `query-pci` 记录做正向三配置 + 6 条变异（vendor/device/class/多出 BAR0/BAR1 尺寸错/缺 BAR4），每条变异必须被检查器拒绝。

### 5. 文档

- 同步 `docs/design/AUI方案-图形栈与界面框架详细文档-整理稿.md` 与 `docs/design/AUI方案-Slint可行性验证与自研轻量UI-草案.md` 中的 `gpu.rs` 行数 `269 → 336`（`check-doc-counts` 要求实测行数；本片 `wc -l kernel/src/display/gpu.rs` = 336）。

## 三、验证读数（实测）

验证树：WSL Ubuntu `/root/adr904-verify`（由工作树整体复制，保留 LF 的 `sbom.json` 等文件；源码改动另以 sha256 与 `H:\aurora-os` 对齐）。内核构建/运行用 WSL 的 `cargo 1.99.1` 与 QEMU **10.2.1**；宿主机第二仪器另用 Windows 打包 QEMU **11.1.0** 复核。Python 入口均带 `PYTHONIOENCODING=utf-8 PYTHONUTF8=1`。

1. **默认构建**：`python3 tools/aurora.py build` 通过（`build/adr904-build-default-final.log`）。
2. **默认 QEMU 跑默认 ktests**（串口 `build/run-007.log`，`build/adr904-run-default-restored2.log`）：
   - `verdict: PASS`，`qemu_rc=33`，`ktests: total=118 passed=118 failed=0 table_invalid=false`；
   - `ctx: DMA 坏形状拒 1000页=true 3页=true 非整页=true 拒绝后台账不变=true`；
   - `gpu-probe: 找到=true 型号=bochs vendor=0x1234 device=0x1111 class=0x03/0x00 bar0=0x80000000 len=0x1000000 64=false 首个内存BAR=0(0x80000000/0x1000000/false) 自洽=true 一致=true 非显示拒=true ⇒ true`；
   - `t_gpu_mode` 亦通过（含 `from_ids(0x1AF4,0x1050,0x03)==VirtioGpu` 断言）。
3. **`--features virtio-gpu` QEMU 档**（串口 `build/run-008.log`，`build/adr904-run-gpu-restored2.log`）：
   - `verdict: PASS`，`qemu_rc=33`，`ktests: total=118 passed=118 failed=0 table_invalid=false`；
   - `gpu-probe: 找到=true 型号=virtio-gpu vendor=0x1af4 device=0x1050 class=0x03/0x80 bar0=0x0 len=0x0 64=false 首个内存BAR=1(0x800c5000/0x1000/false) 自洽=true 一致=true 非显示拒=true ⇒ true`；
   - 即认出 `1af4:1050` class `0380`、`bar0` 缺失时取 BAR1（4 KiB）为 `first_mem_bar`。
4. **宿主机第二仪器**：
   - `python tools/gpu_probe.py --self-test` → `PASS（三配置正向 + 6 条变异全部被拒）`；
   - Windows QEMU 11.1.0 与 WSL QEMU 10.2.1 上 `python tools/gpu_probe.py` 均三配置 PASS，实测摘要与上表一致（`virtio-gpu-pci` 仅 `BAR1:0x1000 BAR4:0x4000/64`，无 BAR0）。
5. **静态门禁**：`python3 tools/aurora.py check` **56/56 全绿**（`build/adr904-check-final.log`；含 `check-doc-counts`、`check-module-interfaces`、`check-interface-change`、`check-driver-ctx`、`check-unsafe`、`check-capacity-baseline`、`check-sbom-formats`、`check-nofloat`/`check-nofloat-exempt`）。

## 四、变异证红（每条规则都实测能红）

1. **去掉 DMA 2 的幂检查**：在验证树把 `alloc_dma` 改回旧写法（`(len / PAGE).ilog2()`，无整页/2 的幂前置检查），默认档跑 `build/run-003.log`：
   - `ctx: DMA 坏形状拒 1000页=false 3页=false 非整页=false 拒绝后台账不变=false`；
   - `[FAIL] t_driver_ctx -> failed`，`ktests: total=118 passed=117 failed=1`，`判定=FAIL qemu_rc=35`（`build/adr904-mut1-dma.log`）。
   - 还原后需 `touch` 源码（复制还原保留旧 mtime，Cargo 未重编会复用旧二进制——首次还原跑出 117/118 即此量具陷阱），重跑得到上面的 `run-007` 118/118 PASS。
2. **强制 `VirtioGpu` 走 BAR0 分支**：把 `if kind == GpuKind::VirtioGpu` 改成 `if false && kind == GpuKind::VirtioGpu`，`--features virtio-gpu` 跑 `build/run-004.log`：
   - `[fatal] gpu-probe: PCI 里没有可探测的显示设备`、`[FAIL] t_gpu_probe -> failed`、`ktests: total=118 passed=117 failed=1`、`判定=FAIL qemu_rc=35`（`build/adr904-mut2-bar0.log`）。
   - 还原并 `touch` 后重跑 `run-008` 返绿（见上）。

## 五、边界与未做（未验证不得冒充完成）

- **仅 G0**：本片没有任何 VirtIO-GPU 特性协商（`VIRTIO_F_VERSION_1` 等仍为 0，属于 G1/G2）、控制队列、资源/DMA backing（G3）、2D Scanout、QMP 截图（G4）或 3D/EDID（G5/G6）；`DRIVER_MODULES` 未新增，`driver/virtio_gpu/` 尚未创建。
- `virtio-gpu-pci` 的 `bar0_len == 0` 是既有字段语义的保留；后续片必须改用 `first_mem_bar`，不要假设 BAR0 存在。
- 内核只在 QEMU 10.2.1（TCG）上验证；`virtio-vga`/`VGA` 仅由宿主机 `gpu_probe.py` 在 QMP 层核对，内核 `t_gpu_probe` 只在默认 `VGA` 与 `virtio-gpu-pci` 两档跑过。真机（M7）仍全部未验证。
- 未跑完整判定矩阵（`test`）、Miri/fuzz、真机/VMware；本片无新锁、无新 `unsafe`、无新 syscall/ABI，故未重生成 ABI 清单。
- AOCI：MCP 工具不在本会话，索引未更新。