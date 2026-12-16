# Changelog

本文件遵循 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/) 格式，
版本号遵循 [Semantic Versioning](https://semver.org/lang/zh-CN/)。

**当前没有任何已发布版本（0 个 tag）。** 首个计划标签为 `v0.1.0-alpha`，
退出条件见 `docs/外部评估核实与执行记录-20261214.md` 的路线图表。
逐轮施工细节与全部读数在 `BACKLOG.md`（追加式台账）与 `docs/adr/`，本文件只记里程碑级变化。

## [Unreleased]

### Added
- 许可证：**MIT**，工作区全部 38 个成员统一 `license = "MIT"`（`LICENSE` + 各 `Cargo.toml`）；
  第三方产物（BusyBox 派生物 GPL-2.0 / musl / Limine）保留上游许可证，见 `LICENSE` 与 SBOM。
- 仓库基础文件：`README.md`、`CHANGELOG.md`、`CONTRIBUTING.md`、`CODEOWNERS`。
- ADR 索引表 `docs/adr/INDEX.md`（由 `tools/gen_adr_index.py` 机械生成，含状态列）。
- CI `qemu-smoke` / `qemu-matrix`（Linux + KVM）、`static-gates-linux` 与
  `repro-build`/`repro-compare` 双 runner 可复现构建对账（REQ-101）。
- 内核 `fpu` 回归判据 F6：锁定 `size_bytes()` 与启用 XCR0 后的 CPUID 大小一致。
- 显式 `fsync`（syscall 98，ADR-752）：write 后可主动提交，close 仍提交并释放写槽。
- TCP 每连接重传队列（ADR-753）：`RetxQueue<12>` + 192 槽共享载荷池，替换全局单段 `RETX_BUF`。
- 第 56 道静态门禁 `check-fatal-in-pass`：同一跑出现 `[fatal]` 而判定 PASS 即红。
- CI 静态门禁步骤（windows-latest）与宿主测试 6 包 → 21 包（GitHub 上真跑仍未验证）。

### Fixed
- KVM 上 `t_auicalc_executes` 槽全 0 的真根因：`fpu::init()` 在写 `XCR0` 前查
  `CPUID.(0Dh,0).EBX`（只得到 576 字节），却在启用 AVX/AMX 后执行 11008 字节的 `XSAVE`，
  越界覆盖相邻物理页。改为先开 `CR4.OSXSAVE`、写 `XCR0`，再查启用后的 `EBX` 并分配 3 页；
  `t_fpu_context` 新增 F6 判据锁死。
- `t_user_roundtrip` 收尾时序（去掉多余 `with_interrupts` 包裹、单窗口等 `served>=3 && kills>=1`、
  同时终止 utask/bad）；S5 init 服务监督 1 页/重启泄漏、`t_fat32` 偶发、`t_sdkdemo` 竞态。
- CI `host-tests` doctest 路径分隔符、miri 超时（`tuf/lamport` 纯安全用例不走 miri）、
  KVM 共性的 uptime 对齐/trace 前缀/virtio 时间死线/OwnedSet 原子计数/AS 世代 ABA。
- 判定表亲和性行（`目的地由宿主…`）：`SP` 高位分不出"哪个核"（任务栈搬进 HHDM 后失效），
  判据改为"内核进门数 == QEMU 入口转储条数"的相等式 + 控制器 `dest` 的方向式下界。
- AuroraFS 页缓存卷键带盘身份（ADR-757）：`/aurora` 只读产品闭环整链转绿。
- 帧缓冲行证人（ADR-758）：废覆盖性重截、D2 绿块握手窗口、G8 重锚 W14 终态。
- auicalc 无显示档重绘补 `va>0` 守卫（ADR-759）：ps2-kbd 单档确定性崩溃修复。
- mlprobe/heapprobe 读槽竞态：握手范式（ADR-726 范式、ADR-751 落地），两族整链转绿。
- `t_user_sse` 族 HANG：用例自足起 timer（ADR-748）。

### Changed
- 内核默认档 `cargo check` 警告 1200 → 0（多 feature 死代码按 Linux 内核 Rust lint 指南统一
  `allow(dead_code)`，其余真实警告逐项清理）；`tools/aurora.py` 在 Linux 上按“内置优先、PATH 兜底”
  解析工具链，不再绑定 Windows `.tools/*.exe`。
- `KNOWN-LIMITATIONS.md` §4.2 按代码重写：每连接重传队列移入"已交付"节（§5.4），
  余下缺口改为多段在途的拥塞控制联动判据。
- `.gitignore` 收编本机 `.bak-*` 改前备份、`.tools` 下载标记、`.claude/`、`.qoder/`、`COORD.md`。

### Known issues（如实）
- 本地 `matrix-56`（2026-12-16，127 行）为 **123 符合 / 4 不符合**：3 条 `NO-BUILD` 是
  Windows 增量目录 ThinLTO 文件占用（清 incremental 后单跑全绿），1 条 `A2越界argv被校验拒`
  是已知偶发 HANG（单跑绿）；Linux CI 的完整 127 行 KVM 矩阵作为本次发布验证。
- 真机 0/51；19 条发布条件 blocked-external；无 KASLR/栈保护（ADR-314/315 裁决暂不实施）。