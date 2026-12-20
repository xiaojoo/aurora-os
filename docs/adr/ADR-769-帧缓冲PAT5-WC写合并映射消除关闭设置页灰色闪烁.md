# ADR-769：帧缓冲 PAT5=WC 写合并映射，消除关闭设置页的灰色撕裂闪

状态：已采纳（2026-12-21；QEMU KVM 的 WC 映射、用例与 QMP 交互通过；VMware Workstation Pro 串口证实 PAT5=WC 生效并进入桌面，目视/帧序列未验证）
日期：2026-12-21
关联：ADR-768（新增会话/关闭设置页逻辑帧序修复）、ADR-767（beta live ISO）

## 1. 现象与根因

ADR-768 已保证逻辑帧序上关闭设置页只 `present()` 一次终态终端：QMP `screendump` 抓到的帧哈希
只有「设置页（灰底）→ 终端（深色底）」，没有中间逻辑灰帧。但用户在 VMware Workstation Pro
中仍然反馈“关闭设置界面的时候还是会闪过灰色”，说明问题不在绘制顺序，而在**把整屏 4 MiB 从
灰底改写成深色终端时的物理显存写入过程**。

排查确认：

- VMware 下帧缓冲来自 Limine 的 SVGA BAR VRAM（`pci 0000:07.7 dev=0x0740`，`memmap` 段
  `0xf0000000` 长度 `0x3e8000`），`display/frame.rs` 通过 `hw::MmioRegion` 映射。
- 原映射用 `PageFlags::DEVICE`（`PCD=1`，PAT2=UC-），每次普通内存写都直接发到设备；
  4 MiB 整屏拷贝在 UC- 带宽下跨越多个显示器扫描周期，扫描端会吃到半更新帧：设置页灰底与
  正在写入的深色终端像素同屏，主观就是“闪过灰色/灰带”。
- ADR-768 的 1 KiB 分块 `write_slice` memcpy 只是减少了逐像素函数调用，底层仍是 UC- 写；
  逻辑帧序修复无法消除硬件层的拷贝时间窗。

## 2. 决策

按 Linux framebuffer 的标准做法，对**仅帧缓冲窗口**启用写合并（Write-Combining）映射：

1. **PAT 表**（`arch/x86_64/cpu.rs`）：新增 `MSR_IA32_PAT = 0x277` 与标准页属性表
   `PAT_TABLE_WC = 0x0007_0106_0007_0406`（PA0=WB, PA1=WT, PA2=UC-, PA3=UC,
   PA4=WB, PA5=WC, PA6=UC-, PA7=UC）。复位默认 PAT5 是 WT 不是 WC，必须显式写 IA32_PAT。
   `cpu::init_pat()` 先查 CPUID.1:EDX bit16（PAT 支持），写入后读回逐位比较；PAT2 保持 UC-，
   所有既有设备寄存器映射语义不变。BSP 在 `stage_cpu_protections()` 调用并把结果交给
   `mm::set_pat_wc()`；AP 在 `smp.rs` 的 `aurora_ap_main` 入口各自写一次（每 CPU 独立 MSR）。
2. **页标志与映射**（`memory/mm.rs`）：`PageFlags` 新增私有位 `wc`；`MMIO_WC` 在 4 KiB 叶子
   设置 `P_PAT` 与 `P_PWT`（PAT 索引 5 = (PAT=1, PCD=0, PWT=1)），不可执行、不给用户态。
   只有 `WC_PAT_READY` 置位时 `mm::map_mmio_mode(pa, pages, write_combine=true)` 才使用
   `MMIO_WC`；否则或 `write_combine=false` 退回 `PageFlags::DEVICE`（UC-），不猜测 PAT 表。
3. **帧缓冲窗口**（`bus/hw.rs`）：`framebuffer_window` 走 `MmioRegion::map_framebuffer` →
   `mm::map_mmio_mode(..., true)`；普通 `MmioRegion::map` 仍走 UC-。为避免增加既有的
   `pci->memory` 环内边站点棘轮（9），把对齐/页数/映射收进 `map_kind`，只保留原来的
   `mm::` 引用行，不绕过门禁。
4. **上屏与栅栏**（`display/frame.rs`，`#![forbid(unsafe_code)]`）：`write_row` 改为
   `MmioWindow::write_each` 直接逐像素写显存，去掉 1 KiB 栈缓冲与 memcpy 中间层（顺序
   32 位写由 WC 缓冲合并成整行/整块突发）；`present()` 搬完脏行、直写模式 `draw_test_pattern`
   结尾、以及 `get()`/`read_vram()` 读回前加 `core::sync::atomic::fence(SeqCst)`（x86_64
   编译为 mfence，强于 sfence），确保 WC 缓冲落显存后再让扫描端/读回看到完整帧。
5. **可观测性**（`main.rs`）：启动串口打印
   `pat: cpuid=true table=0x7010600070406 读回=0x7010600070406 wc_ready=true` 与
   `frame: 缓存模式=WC-写合并 leaf=0x800000008000008b`（通过 `mm::leaf_value` 核
   PTE 的 PWT/PAT=1、PCD=0）；PAT 不可用/读回不符时日志明确降级为 `UC-设备`。

## 3. 接口登记与门禁

- `docs/architecture/module-interfaces.toml` 新增 `mm::set_pat_wc`、`mm::map_mmio_mode`、
  `cpu::init_pat`、`cpu::MSR_IA32_PAT`、`cpu::PAT_TABLE_WC`；不新增 `unsafe` 白名单条目
  （复用已审计的安全 `wrmsr` 封装），不新增 syscall 号、不改锁序。
- 新增内核判据 `t_fb_map_wc`（`ktests/display/mod.rs`，`framebuffer` 档）：读 `Frame` 窗口
  VA 的 `mm::leaf_value` 与 `cpu::rdmsr(MSR_IA32_PAT)`，要求 `pte_wc && pat5_wc && pat2_uc_minus`。

## 4. 验证

- WSL `CARGO_INCREMENTAL=0 python3 tools/aurora.py build --features live-iso`：0 warning，
  内核 34,483,592 字节。
- 最终发布 ISO：`build/release/Aurora-OS-beta-20261220.iso`，38,459,392 字节，
  sha256 `6ff9e00f58ad31f2561ede7c9198c60b9ead6bdce685fb0aaf6aeb0931e4e0dd`。
- WSL `python3 tools/aurora.py check`：**57/57 全绿**（原 Windows 既有 `check-assembly-fresh`
  环境项在 WSL 统一工具链下通过；SBOM 两份格式文件已按生成器 LF 规范化）。
- QEMU q35/OVMF/KVM 启动 `live-iso` 串口：`pat: cpuid=true table=0x7010600070406
  读回=0x7010600070406 wc_ready=true`；`frame: 缓存模式=WC-写合并
  leaf=0x800000008000008b`。
- QMP 自动交互（`.scratch/qmp_settings_close_wc_test.py`，新 ISO）：打开设置页 → 指针移到
  右上 `×` → 按下后连拍 24 帧。帧像素 SHA-256 前 8 位：设置页 `8618d1e5`（连拍 0..2）；
  关闭按下/过渡帧 `8e357245`（3..13，已是终端画面，无整屏灰帧）；终态终端 `88f3f0fe`
  （14..23 及 `wcclose-3-after-close`）。目视 `wcclose-rapid-5.png` 与终态均为深色终端。
- VMware Workstation Pro 实测：复制原 VMware 测试机配置（4 vCPU / 4 GiB / EFI / e1000 /
  SVGA VRAM）挂新 ISO，用 `vmrun -T ws start ... nogui` 启动并从串口抓到
  `pat: cpuid=true table=0x7010600070406 读回=0x7010600070406 wc_ready=true`、
  `frame: 缓存模式=WC-写合并 leaf=0x80000000f000008b`、
  `live-iso: 会话已启动 主会话=Some(2) ⇒ 进入常驻桌面`（取证：`.scratch/vmware-wc-serial.log`）。
  这证明 PAT5=WC 在 VMware 的虚拟 CPU/SVGA 上确实被接受并启用，而不是静默退回 UC-。
- `ktests` 注册 220 条，新用例 `t_fb_map_wc` 在列表中。
- QEMU q35/KVM `run --features framebuffer --accel kvm`：`fbmap: leaf=0x80000000800000eb
  pte_wc=true pat=0x7010600070406 pat5_wc=true pat2_uc_minus=true ⇒ true`，
  `ktests: total=181 passed=181 failed=0`，整体 PASS（`run-203.log`）。
- 负样本（变异证红）：临时把 `PageFlags::bits()` 的 `b |= P_PAT | P_PWT` 去掉后重跑同档：
  `frame: 缓存模式=UC-设备 leaf=0x8000000080000003`、
  `fbmap: ... pte_wc=false ... ⇒ false`、`[FAIL] t_fb_map_wc`，
  `ktests: total=181 passed=180 failed=1`；还原源码后恢复 `181/181`。

## 5. 未验证与边界

- 已在 VMware Workstation Pro 串口证实 PAT5=WC 生效并进入桌面，但未做鼠标交互连拍/人工目视
  复测（`vmrun captureScreen` 在该环境匿名 guest 操作不可用）；不能仅凭串口日志写成
  “已目视证明 VMware 零闪烁”。
- 未重跑全量 `aurora.py test` 矩阵（判定表 100+ 行）、Miri、CI；`fbcon-live` 单独跑会因
  等不到宿主机 `t_kbd_inject` 按键而 FAIL（本轮用 `framebuffer` 档验证含新用例的 181 条）。
- AOCI MCP 本会话不可用，索引未更新。