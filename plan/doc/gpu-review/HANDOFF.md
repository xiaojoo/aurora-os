# A 线 G1 正式恢复 2/2（2026-12-31，Windows 离线收尾）

## 1. 当前总目标与验收标准

H:/plan，本线 e2cfdf4b-78f5-4cc7-85d8-68d2e106899f。复核 Net 最短 6 字节 DEVICE_CFG 和部分可选字段、notify 两字节写入的地址上界。首交及两轮正式恢复的本线工作完成，交父窗串行验收。无本线在跑任务或独占资源。

## 2. 已完成改动清单

以下均相对 aurora-os/kernel/src/driver，保留原 CRLF。另前置本交接。

- virtio.rs（8c5a81c121e1）由 init_net 调用 Transport::read_net_config，保留原 Net 字段及打印契约。
- virtio/transport.rs（dda32b0a6980）将原 Net 读取路径提取为宿主和内核共用的 read_net_config，检查可选字的末端加法。pci_net_reads_only_complete_optional_fields 覆盖长度 6..=17，逐项断言原始字节、缺失值、宽度证人和实际 DriverCtx 访问顺序。替身按宽度返回 1/2/4，故完整字段的宽度对账故意为 false，未齐则 pairs_width_ok 为 None。
- virtio/queue.rs（e6de575ea312）notify_offset 经 doorbell_at 同时检查起点和两字节排他末端的 usize 加法。doorbell_requires_a_representable_two_byte_span 覆盖末端溢出、起点溢出、零倍数短窗、非法倍数、乘法溢出和 64 位可表达的 4 GiB 偏移。

## 3. 已运行验证与真实结果

父窗回报正式恢复 1/2 版 PCI 10/10，撤去映射前槽位复核得到 None 对 Some(BadBar(2))、退出 101，还原通过。早先 notify 路由、off_in 宽度两种源码变异分别 0/101/0。

本轮 Windows Python 3.12 UTF-8、python -B，临时 AURORA_BUILD，check_driver_no_raw、check_net_pattern、check_virtio_pattern 通过。独立复算 6..17 访问集合、对齐和 32/64 位指针上界通过，四个 Net 偏移常量内核与宿主相符。根目录 python -B doc/gpu-review/test_pci_fixture.py 参数 1 和 2 分别注入退出 1、还原 0、原字节一致。子仓 git -c core.whitespace=cr-at-eol diff --check -- kernel/src/driver/virtio.rs 通过。新增 Rust 用例由父窗执行。

## 4. 未完成事项与下一步第一条指令

1. 父窗同步上述三文件。子仓 rustc --edition=2021 --test tools/gpu_host_tests.rs -o ./gpu_host_tests，运行 ./gpu_host_tests transport::tests::pci_ 预期 11 项。分别 --exact transport::tests::pci_net_reads_only_complete_optional_fields 与 --exact queue::tests::doorbell_requires_a_representable_two_byte_span，另跑完整宿主集（在 46 项旧版基础上两轮各加 2 项，其他文件无变化时共 50）。
2. 隔离副本 read_net_config 内将可选字的 <= cfg_len as usize 改为 <，预期长度 8 时 link 左值 65535、右值 2。还原后另在 doorbell_at 只去掉 at.checked_add(2)?;，预期第二条断言 Some(usize::MAX - 1) 对 None。每次重编、归还原字节、再编复绿。
3. 生产编译与 Net、Block、GPU 集成及日志由父窗收取。Net 长度 6/7 跳过 STATUS，8/9 只读 STATUS，10/11 再读 MAX_PAIRS，12 起可读 MTU 和完整的第二宽度证人，原始诊断最多取 16 字节。未完整字段仅留可用的原始字节，缺位填 0xff。

## 5. 关键约束与已排雷结论

现有 x86-64 的 u32 基址及 u32 窗口和可以超过 4 GiB，按 usize 和实测 BAR 判断，勿按 u32 回绕。父窗独占 WSL、Rust、QEMU、计划、基线、集成与归档。本线未运行构建，未扫描 build。AOCI MCP 不可用，索引未更新。已用约 157K，本线完成即结束；有新工作请按根 AGENTS 的 160K 规则由父窗接续。

---

# A 线 G1 正式恢复 1/2（2026-12-31，Windows 离线复核完成）

## 1. 当前总目标与验收标准

H:/plan，本线 e2cfdf4b-78f5-4cc7-85d8-68d2e106899f。复核实际 Transport::map 和 Windows::map_one 的多 BAR、共享 BAR、64 位高半槽及回收。首交后主窗已确认旧宿主 46/46。以下新增结果待主窗串行收取，无本线在跑任务。

## 2. 已完成改动清单

- aurora-os/kernel/src/driver/virtio/transport.rs，SHA256 3437bcde12867262e07446771519bc77271aaffdaec746312cfc22cd7ca2f24e，970 CRLF。提取 memory_bar_base，read_caps 与首次映射前的 Windows::map_one 都调用。原映射端只看 mem_bar 单槽解码和对齐，若现场前一槽已改成 64 位，作为高半部的 0x2000 也会被当作独立 BAR 探测。现在重走槽位表，再经 DriverCtx 映射。
- 同文件新增 pci_high_word_is_not_a_bar_even_when_page_aligned 与 pci_reused_bar_checks_every_range_and_releases_once。前者核对相同低地址、不同高地址，拒绝页对齐的高半槽，模拟解析后 BAR1 变宽，要求 BadBar(2) 和仅 Map(4)、Release(14)。后者让 BAR5 成为独立低槽，NOTIFY 和 DEVICE 共用 BAR3，核对不同偏移、真实读地址和共享映射复用。再次使用 BAR3 时测一字节越界，必须回收全部三个句柄且各一次。仅另改本交接。

## 3. 已运行验证与真实结果

Windows Python 3.12 UTF-8，临时 AURORA_BUILD，check_driver_no_raw、check_net_pattern、check_virtio_pattern 均通过。独立 Python 读取新 Rust 夹具，验证 0x4000 和 0x400000004000 两个物理地址、BAR5 高半排除、BAR2 原单槽可接受而整表只能选 1/3/4。混合路径 5/3/1/3，预期释放 11/13/15，DEVICE 末端 4096 与 4097。根目录 python -B doc/gpu-review/test_pci_fixture.py 1 及参数 2 复跑，均注入退出 1、还原退出 0、字节一致。仅复跑，保留原日志。新增 Rust 断言未在分线运行。

## 4. 未完成事项与下一步第一条指令

1. 主窗同步上述 SHA 到隔离副本，按原命令重编 tools/gpu_host_tests.rs。预期 transport::tests::pci_ 10 项，原宿主基线上增加 2 项。把唯一 windows.handle(notify) 改为 windows.handle(common) 时，pci_routes_each_capability_to_its_own_bar 应见 (14,256,4) 对 (12,256,4)，新增混合用例亦应见 (15,64) 对 (13,64)。还原重编复绿。
2. 独立反例可在隔离副本将 map_one 中 memory_bar_base(&ctx.device(), cap.bar) 临时换成 ctx.device().mem_bar(u32::from(cap.bar)).map(|pair| pair.0)，重编运行 --exact transport::tests::pci_high_word_is_not_a_bar_even_when_page_aligned，预期 None 对 Some(BadBar(2))。原字节还原、重编复绿。
3. 待父窗同线正式恢复 2/2，建议独立复核能力内部访问的末字节和实际调用宽度。

## 5. 关键约束与已排雷结论

DriverCtx::map_mmio 会先测量 BAR，故需在调用前验证槽位；重新读取不能保证硬件配置原子性。父窗独占 Rust、Cargo、WSL、QEMU 与计划和集成记录。未扫 build，未动暂停范围。AOCI MCP 不可用，索引未更新。当前用量已接近 147K，下次先查 used、控制输出，预计触及 160K 或 70 轮按根约定回报父窗接续。

---

# A 线 G1 PCI 能力与多 BAR 已验收（2026-12-31）

## 1. 当前总目标与验收标准

完成 doc/plan.md G1 前三项，覆盖 PCI Capability 解析、不同 BAR 独立定位、偏移/范围/宽度检查及映射失败回收。首交后完成两次实质复核，每次都要求故障注入先证红、还原后复绿。

## 2. 已完成改动清单

- aurora-os/kernel/src/driver/virtio.rs 完成 common、ISR、容量、Net 可选字段的访问宽度和声明长度校验。
- aurora-os/kernel/src/driver/virtio/transport.rs 完成共用能力链解析、独立 BAR 映射、共享 BAR 复用、重叠与别名拒绝、边界访问和失败回收，并内置 8 个 PCI 宿主用例。
- doc/gpu-review/test_pci_fixture.py 与 g1-pci-review-1.log、g1-pci-review-2.log 保留两轮离线变异和逐字节还原证据。

## 3. 已运行验证与真实结果

Windows Python 两轮夹具均为变异退出 1、还原退出 0。WSL rustc --edition=2021 --test tools/gpu_host_tests.rs 编译并运行通过 46/46，其中 transport::tests::pci_ 8 项全部通过。两轮注入分别验证 COMMON BAR 错选和 DEVICE 末端越界，日志中还原后的句柄和释放顺序均通过。生产包 cargo check --locked --offline -p aurora-kernel 通过。

## 4. 未完成事项与下一步第一条指令

本线目标已完成，没有待收结果或未回滚变异。后续继续 G1 时先从 doc/plan.md 下一条未勾选项开始，并保持 rustc 宿主测试和 cargo check 两条验证入口。

## 5. 关键约束与已排雷结论

离线夹具证明判据能识别错选 BAR 和跨界长度。真实 Rust 宿主替身已核对 Transport::map、Windows::map_one 和 Windows::release 的句柄事件。cargo test -p aurora-kernel 不适用于这个 no_std 二进制包，不能替代 cargo check 和独立宿主测试。AOCI MCP 不可用，索引未更新。
---

# A 线 G1 前三项首交（2026-12-31，Windows 离线核对）

## 1. 当前总目标与验收标准

在 H:/plan 只处理 doc/plan.md 的 G1 前三项。GPU、Block、Net 共用 PCI 能力链，分别定位各 BAR，拒绝非法布局和越界访问，部分映射失败需释放已取得的句柄。本线 e2cfdf4b-78f5-4cc7-85d8-68d2e106899f 首交，父窗 6e8e0b90-ab2c-4c0b-a106-0a8141921aa3 收取并串行验证。无运行命令或独占资源。

## 2. 已完成改动清单

- aurora-os/kernel/src/driver/virtio/transport.rs（SHA-256 前缀 21ff3170ec7b，898 CRLF）。在原有 read_caps、Windows 基础上检查 Type 0、Status、链内重叠、BAR 槽位、选中能力的声明范围和字段布局。Transport::map 集中解析、映射和取句柄，保留 PCI_CFG 间接窗口、首个支持的 MMIO、共享门铃和同 BAR 合并，检查不同 BAR 的物理别名。off_in 和 config_read8/16/32、config_write32 做宽度校验。内置 8 个 pci_ 宿主用例，以配置镜像和 DriverCtx 替身运行生产解析、映射、访问和回收逻辑。
- aurora-os/kernel/src/driver/virtio.rs（ab3f60104441，2237 CRLF）。probe_registers 的 common、ISR、容量读写按宽度校验，init_net 按声明长度取 MAC 和可选字段，缺失字节以 0xff 表示。保留既有在途内容。本文件前置五节，原文保留。

## 3. 已运行验证与真实结果

- 子仓 Windows Python 3.12.10，PYTHONUTF8=1、PYTHONIOENCODING=utf-8、python -B，临时 AURORA_BUILD。tools/aurora.py 的 check_driver_no_raw、check_virtio_pattern、check_net_pattern 均返回空列表。用固定虚拟盘 131072 扇区的替身调用 check_virtio_capacity，131072 通过，131071 报差 -1。Python 独立提取 33 个 common 调用，宽度均匹配，解析 Rust 夹具得 common/notify/ISR/device 分别 BAR4/2/1/3，12 字节跨界与宽度算例符合预期。仅为离线核对，尚未运行 Rust 用例。
- git -c core.whitespace=cr-at-eol diff --check -- kernel/src/driver/virtio.rs 通过。普通 diff --check 把既有 CRLF 当行尾空白。check_module_interfaces 经 unsafe_census 尝试调用 cargo metadata 时启动失败 FileNotFoundError: [WinError 2] 系统找不到指定的文件。正式检查交父窗。已读已知 tab-g0-CIolrDaV/default/run-001.log 中 t_gpu_probe 通过记录，ADR-765 的 build/run-274807.log 不在原路径。AOCI MCP 不可用，索引未更新。

## 4. 未完成事项与下一步第一条指令

1. 父窗在隔离子仓以 rustc --edition=2021 --test tools/gpu_host_tests.rs -o <临时测试程序> 编译，运行 <临时测试程序> transport::tests::pci_，预期 8 项，另跑全宿主集和三类设备集成。构建和运行结果待收。
2. 第一次恢复本线时，在隔离副本 kernel/src/driver/virtio/transport.rs 的 Transport::map 中仅将 windows.handle(notify) 换为 windows.handle(common)。重编后单跑 --exact transport::tests::pci_routes_each_capability_to_its_own_bar，预期 (14, 256, 4) 对 (12, 256, 4) 失败。原字节还原、重编、复绿。
3. 第二次恢复时，在同文件 off_in 仅将 inner.checked_add(width).ok_or(bad)? > cap.length as usize 换为 inner > cap.length as usize。重编后单跑 --exact transport::tests::pci_config_access_stops_at_the_capability_end，预期偏移 12 得 Ok(4) 对 Err(BadLen(12)) 失败。还原重编复绿，记录逐轮实测。两项均为待执行预期。

## 5. 关键约束与已排雷结论

现有 GPU 通过 Transport::open/open_with_features、Block/Net 通过 Transport::bind 到同一映射入口，块探针另用 Windows::map，显示识别 common_bar 保持只读。Windows 内先登记映射再查长度，释放逐一尝试。父窗独占 Rust/Cargo、WSL、QEMU、集成、基线、BACKLOG、根交接、归档清理。只在同一分线等待父窗两次 send_message，不嵌套派发。禁扫 build，不提交推送。G0 帧稳定与硬件、P2 持续写、VirGL 和完整矩阵暂缓。按实际 200K、预计 160K 或 70 轮交接。

---

# 主窗集成与归档已完成（2026-12-31）

WSL QEMU 10.2.1，从 Git 提交 `ecee4d84` 取出启动器原始字节，在私有挂载中仅替换 `tools/aurora.py`。与本组工作树启动器共用同一内核 ELF `32db1e17b720`、固件和工作目录。用 `/proc` 读取实际 QEMU 子进程的参数，保留程序路径，只统一各次运行的 `ovmf-vars.fd`、`aurora.img` 和 `serial.log` 所在目录。裸 `run` 的 24 项、显式 `--accel kvm` 的 26 项按位置完全一致。四次均由 Bochs `1234:1111` 通过 `t_gpu_probe`，118/118，PASS(33)。逐项篡改和增删、调序共 56 个反例均被拒绝。 WSL 历史回放 7/7，测试 3/3，GPU 104/104。

本机证据位于 `aurora-os/build/gpu-verify/argv-editor-TrUu6kjp/`，可运行 `python3.12 -B verify_archive.py` 复核。 下方分线记录中的待执行步骤已由主窗验收，WSL 临时副本已清理。

---

# A 线 G0 · 默认 QEMU 参数历史对照（2026-12-31，离线通过）

## 1. 当前总目标与验收标准

从 `H:/plan` 的子仓固定 GPU 改造前基线，核对省略 `--gpu` 时新旧 CLI 传给 QEMU 的每个 argv 元素、顺序和数量，变异必须报到具体下标。A 线工作结束，无独占资源和在跑命令。集成与归档交父窗 `db5c7838-ef1f-4332-867b-f66194b06218`。

## 2. 已完成改动清单

- `aurora-os/tools/test_gpu_qemu.py` 新增 `capture_argv`、`DefaultQemuTests`。空临时工作目录内固定工具、OVMF、输出路径及 PID，禁用套接字，替代 `ensure_image`，在实际 `main → do_run` 的 `Popen` 调用处取完整列表。常规回归可在无 Git 的副本执行。
- `doc/gpu-review/audit_default_qemu.py` 从浅克隆 `ecee4d84d3e2ee825898037ee9712b59fea37b51` 用 `git --no-replace-objects cat-file blob` 读取 `tools/aurora.py` 和 `kernel/Cargo.toml`。两者 SHA-256 前缀 `4c342dc36405`、`482782272bda`，脚本校验全长。此提交的驱动没有 `--gpu`，特性表没有 `virtio-gpu`，树中没有 `tools/gpu_matrix.py`。当前两文件为 `3074f4a6c4bf`、`7f30e489cc21`。默认链符合历史，缺项是回归证据。原 `GpuRunTests.invoke` 总会传 `--gpu`。
- `doc/gpu-review/test_audit_default_qemu.py` 变异临时副本，同时验证错误来源、提前退出与其他进程拒绝。`doc/plan.md` 勾选仅此一项并补参数表。本交接前置五节。原 `aurora.py` 17,149 处 CRLF 和既有在途改动均保留。

## 3. 已运行验证与真实结果

Windows Python 3.12.10，`PYTHONUTF8=1`、`PYTHONIOENCODING=utf-8`，根目录运行前三条。GPU 汇总在子仓用临时 `AURORA_BUILD` 隔离模块导入时的旧日志序号查找。

- `python -B doc/gpu-review/audit_default_qemu.py` 连续两次输出相同，7/7、182/182 个元素相同。裸跑、显式 kvm/tcg/whpx、framebuffer、wm、framebuffer+ps2-kbd 加自定机型/内存/VGA/QMP 分别为 24、26、26、26、26、24、30 项。路径含空格，驱动器重复项按位置比较。
- `python -B doc/gpu-review/test_audit_default_qemu.py -v` 3/3。八次单点改动的比较均返回 1。改显示、加 `-vga none`、删 monitor、调序、重复只读固件盘、KVM 改 max、删除直接 framebuffer 的 VNC、给间接启用的 wm 加 VNC，分别命中 argv[20/24/22/21/12/08/24/24]。另拒历史字节错误、直接返回、提前退出 0 和非 QEMU 进程。
- `python -B aurora-os/tools/test_gpu_qemu.py -v` 5/5。`python -B -m unittest discover -s tools -p 'test_gpu*.py'` 同等 discovery 参数改前 99/99、改后 104/104。已核旧归档 `aurora-os/build/gpu-verify/tab-g0-CIolrDaV/` 的 `logs/default.log` 与 `default/run-001.log`，旧 KVM ELF `af29f9589751`，Bochs 1234:1111、118/118、PASS(33)。旧日志仅列部分接线。本轮新设备实测待父窗。

## 4. 未完成事项与下一步第一条指令

1. 父窗在新隔离副本 `aurora-os` 同步 `tools/test_gpu_qemu.py`，沿用私有挂载、离线 Rust 1.99.1 与 UTF-8。运行 `python3.12 -B tools/test_gpu_qemu.py -v` 应为 5/5。历史脚本在有固定提交的 Windows 工作区重放。
2. 父窗独占串行，沿用本组默认构建，清空特性和 `AURORA_MACHINE`、`AURORA_MEM`、`AURORA_QEMU_EXTRA`、`AURORA_QEMU_QMP`、`AURORA_EXTRA_CMDLINE` 覆盖。分别用全新 `AURORA_BUILD` 跑 `python3.12 -Bu tools/aurora.py run --timeout 300` 与 `python3.12 -Bu tools/aurora.py run --accel kvm --timeout 180`。首条省略加速器，均省略 `--gpu`。验收 CLI 0、`PASS qemu_rc=33 rc来源=qemu`、默认注册数全过、`t_gpu_probe -> ok` 与 Bochs 1234:1111、串口退出 33。异常如实记录。
3. 保留 CLI、串口、ELF 摘要和计时，父窗核对集成结果后更新根交接与 BACKLOG、归档和清理。无本线待收取结果。

## 5. 关键约束与已排雷结论

本项只核命令构造，程序定位、真实固件、设备及整体验收由父窗掌握。裸跑省略 `-accel`，显式 KVM 才取 host CPU。ADR-497 的 VNC 条件是直接传入 framebuffer。ADR-910 的显式 GPU 桌面 trace 另走分支。未执行 WSL、编译、Rust、QEMU、宿主排查、完整矩阵、P2 持续写入、VirGL 或清理。禁扫 build、提交和推送。AOCI MCP 不可用，索引未更新。项目实际 API 200K，预计 160K 或 70 轮前按根约定续接。下方均为历史。

---

# 主窗集成实测已完成（2026-12-31）

WSL KVM，virtio-vga 和 virtio-gpu-pci 同一 ELF 166d1537cdfe，均 119/119 PASS(33)。显示头 0 两帧 fence 4006→4008。资源 1 先刷新全屏，再刷新 (1001,701) 的 32×32 区域。跨卡同帧字节相同，逐卡仅 1,024 个像素转黑，区外 1,022,976 个像素零差。改宽为 33 或在末尾多加一次传输都被拒绝。fault-gpu-skip-transfer 仅两次 FLUSH，fence 4005→4006，内核仍为 119/119，宿主在两帧 (0,0) 均发现黑色应为红色，CONTENT-MISMATCH，CLI 1。

本机取证目录 `aurora-os/build/gpu-verify/tab-g0-CIolrDaV/`。历史 WSL 目录已清理，`history/probes.tar.gz` 按原目录名保存上轮日志、脚本与截图。 以下分线的待验状态和待执行命令均为历史。

---

# A 线 G0 · 同一显示头、颜色和局部刷新（2026-12-31）

## 1. 当前总目标与验收标准

同一启动的唯一 `aurora-gpu`、显示头 0 上，核对两次按键放行前的 1280×800 全图，次帧恰有 `32×32@(1001,701)` 由白变黑。普通独立 2D 档另查 QEMU 完整刷新记录。通道互换、错误回执、局部改全屏、遗漏传输均应失败。Windows 开发和离线验证已完成，新增设备验证归父窗。

## 2. 已完成改动清单

- `aurora-os/tools/gpu_screenshot.py` 的 `capture_frames` 统一指定并记录设备及整数头 0。原先省略 pattern 会截默认控制台。在线和 `--input` 都用单帧 P6 校验。沿用原来的 G0/D2 和 G4 全帧判据。
- `aurora-os/tools/aurora.py` 的 `qmp_screendump` 识别本次请求 ID 及空对象成功应答，`ppm_read(single_frame=True)` 校验分隔符、尺寸和确切载荷长度。显式选择两种 2D GPU 的独立双帧 `do_run` 新增 XFER/FLUSH 订阅与退出后验收。保留 CRLF。
- `aurora-os/tools/gpu_scanout.py` 的 `check_scanout_trace` 复用原压力判据，普通档要求整屏、局部各一对，跳传输反例只允许两条刷新，压力档仍要求 10,001 对。`check_stress_trace` 兼容原入口。仅接管前允许格式完整的资源 2 固件记录。
- `aurora-os/tools/test_gpu.py` 增 QMP 请求和回执、单帧 P6、三色带互换、脏区内外边界与普通 trace 测试，`aurora-os/tools/test_gpu_desktop.py` 用模拟的 `GpuRunTests` 核对 CLI 两种 2D 卡、旧 trace 和跳传输反例。`doc/plan.md` G0 勾选已有工具复用和图案，另更新本交接。

## 3. 已运行验证与真实结果

Windows Python 3.12，在 `aurora-os` 下设 `PYTHONUTF8=1` 和 `PYTHONIOENCODING=utf-8`。改前 `python -B tools/test_gpu.py` 22/22。加反例后旧代码有 15 个断言失败（含子例），另有 `AttributeError: module 'gpu_scanout' has no attribute 'check_scanout_trace'`。分派测试有 2 项失败，缺新 trace 时旧代码退出 0，跳传输档夹入 XFER 也未报警。修改后如下。

- `python -B tools/test_gpu.py` 27/27，`python -B tools/test_gpu_desktop.py GpuRunTests` 18/18，`python -B -m unittest discover -s tools -p 'test_gpu*.py'` 99/99，`python -B tools/gpu_screenshot.py --self-test` 通过。普通 `git diff --check` 将既有 CRLF 报作行尾空白，按 `git -c core.whitespace=cr-at-eol diff --check -- tools/aurora.py` 复核。
- `python -B build/gpu-verify/stress-g8WIljIS/audit.py` 对已知归档相对路径只读复算，清单 85/85、48/48，14 轮正反记录符合。另用 `python -B -` 内存复核根目录 002、005 及 final/001、002、003，重建 `PciDisplay` 校验设备，重放串口、单帧 PPM 与两份压力 trace。五组逐像素差集均为 x=1001..1032、y=701..732，交换红蓝后 10/10 在 (0,0) 拒绝。旧 `negative/run-001-trace.log` 和 `final/truncated/run-001-trace.log` 分别在 68 和 20,003 行拒绝。
- `python -B tools/gpu_screenshot.py --input build/gpu-verify/stress-g8WIljIS/final/run-003-gpu/g4/gpu-frame-000.ppm --pattern g4 --json` 成功，改为 `g4-initial` 报 `pixel (1001,701)=#000000, expected #ffffff`。原清单只在顶层记录设备、头号，普通档缺原始 trace，以上历史复核不覆盖新 QMP 交互。

## 4. 未完成事项与下一步第一条指令

父窗用新隔离副本和空输出目录，固定离线 Rust 1.99.1、UTF-8，清空压力命令行。以下均在副本 `aurora-os` 内独占串行执行，保留每轮 `run-NNN.log`、`run-NNN-trace.log`、`run-NNN-gpu/` 和 CLI 结果。

1. `python3.12 -Bu tools/aurora.py run --features virtio-gpu --gpu virtio-vga --accel kvm --timeout 180`，接着仅将卡换为 `virtio-gpu-pci`。预期 CLI 0、PASS(33)，两帧 `device=aurora-gpu, head=0`、零错误，fence 差 2、两次 key 放行、资源回收完成。资源 1 依次 XFER、FLUSH 1280×800@(0,0)、XFER、FLUSH 32×32@(1001,701)。
2. `python3.12 -Bu tools/aurora.py run --features fault-gpu-skip-transfer --gpu virtio-vga --accel kvm --timeout 180`。预期内核 33、CLI 1、CONTENT-MISMATCH，fence 差 1，资源 1 仅两次上述 FLUSH，双帧各有像素错误。连接错误、错头、缺截图、超时或 trace 错误不得当成像素反例通过。
3. 父窗核对结果后更新根 HANDOFF、BACKLOG 和集成记录。五组历史图已核对，无需重跑旧压力流程。

## 5. 关键约束与已排雷结论

本线限 Windows Python，QEMU、WSL、构建、历史清理及集成均归父窗。原证据只读，禁止扫描 build、完整矩阵、宿主硬件排查、P2 持续写入、VirGL、提交和推送。QEMU 的 XFER 只给出资源号，只有 FLUSH 提供刷新矩形。离线 PPM 无法证明采集设备。保留原帧时和稳定性失败记录。AOCI MCP 不可用，索引未更新。API 限额 200000，160000 或 70 轮先落盘交接。以下为上一项的历史，已由父窗收口。

---

# A 线 G0 · q35 暂停态三卡 QMP 取证（2026-12-31，已完成）

主窗口恢复执行后已按下列范围验证。Windows 11.1.0 与 WSL 10.2.1 的三卡 ID/class/BAR 匹配，重复卡拒绝；探针 9/9、GPU 工具两端各 92/92，五个单点变异均检出，恢复通过。`aurora-os/build/gpu-verify/pci-g0-y2rzdhbp/` 及 WSL `/var/tmp/aurora-g0-access.uX5M9OOu/` 为本轮证据。以根 `HANDOFF.md` 及 `doc/plan.md` G0 为准。下文为阻塞时留档，勿重跑旧指令。

## 1. 当前总目标与验收标准

在本机独占、串行、无盘、暂停的 q35 上，用原始 `query-pci` 对账 `std-vga`、`virtio-vga`、`virtio-gpu-pci` 的 ID、class、BAR 编号/尺寸/未分配值，修复由负样本证实的探针漏拒，保留合法桥下设备、未分配地址和可选窗口。枚举不算引导、显示、渲染或整项 G0 通过。

## 2. 已完成改动清单

- `aurora-os/tools/test_gpu.py`：`ProbeTests.probe_reply` 只替换 QMP 连接，送入 JSON 文本，走真实 `probe_gpu → query_pci → parse_query_pci` 和配置校验，断言发送的命令和关闭连接各一次。新增 `test_qmp_bar_numbers_are_not_python_numeric_aliases`（BAR1 被 `true`/`1.0` 代替、4096.0 字节、地址 false，整数 0 正对照）、`test_qmp_malformed_bridge_cannot_hide_behind_a_valid_card`（有效卡后跟 null/数组桥，或桥内 devices 为对象/null，要求明确报错且不泄漏半份结果）、`test_qmp_bridge_and_optional_windows`（可省略 devices、桥下标准卡、-1、BAR0/2、合成可选 ROM BAR6）。这些是单测夹具，不是本机读数。
- `aurora-os/tools/gpu_probe.py`：`parse_query_pci` 在 BAR 入字典前要求精确 int，桥对象须为 dict，子设备若给出须为 list，缺省仍按空处理。结构错走既有 ValueError 和 `probe_gpu` 错误报告，不扩大捕获异常。`validate_gpu` 对必需 MMIO 窗口的 size 和 address 要求精确 int；缺失 size 时短路，不下标取缺失键。未改变必需窗口清单、额外窗口策略、-1、地址对齐规则、PCI ID/class、qdev、HMP、公共 QMP 会话或日志契约。未据推测增加 BAR 编号上限或强制标准卡 BAR2/ROM。
- 仅另改本交接，未改 `doc/plan.md` 或勾选验收。已读两级 AGENTS、根交接最新约束、`doc/plan.md:423–443,638–712`、子仓 ADR-240/904、`BACKLOG.md:24891,38208,44444–44450` 相关命中和 `gpu_matrix.py`、`aurora.py::QmpSession`。

## 3. 已运行验证与真实结果

- **仅静态核对，未执行 Python。** `tools/gpu_{scanout,pair,ring3,desktop}.py` 及 `gpu_probe.py::main` 仍取原报告的 `devices`/`errors`；`query_pci` 的 finally 在解析失败时仍关闭连接。CLI 仅指定 expected_id 时仍只做设备身份校验，不套用配置尺寸。`doc/gpu-review/virgl_probe.py` 直接传 `json.loads` 的 query-pci 返回值；`audit_desktop.py` 与 `soak_pixels.py` 从清单恢复 int 键和 PciDisplay 后直调 `validate_gpu`，不经过原始桥/编号解析。新解析约束不替代回放清单完整性审计。旧 `ProbeTests.validate` 在顶层使用元组，本改动仅检查桥内数组；原桥下和重复卡样例使用 list。JSON 字段顺序保留，测试按单一精确错误比对，未把其他异常当作预期拒绝。
- 初次 Bash 预检与 `PYTHONUTF8=1 PYTHONIOENCODING=utf-8 python -B aurora-os/tools/test_gpu.py` 均在执行前被自动审批拦截；各按提示原样重试一次仍为 `The request to https-api-pirten-com/gpt-6.3-astra failed with HTTP 400, so auto mode cannot determine the safety of Bash.` 不是测试失败，无修改前基线。主窗口随后要求本轮只用文件工具，不重试、不绕行、不重复投递；此后没有 Bash 操作。
- 只读 Glob 指向 `H:/plan/aurora-os/.tools/qemu` 返回目录不存在；未验证 PATH、显式配置或 WSL 位置。一次根目录 `*.py` 文件名匹配意外递归列出 build 路径，未打开或修改其中的文件，不再做根目录匹配。未启动 QEMU，未采证、未跑变异、未跑 Cargo/构建/系统矩阵。AOCI MCP 不可用，索引未更新。

## 4. 未完成事项与下一步第一条指令

1. **仅在恢复审批并允许执行后**，从 H:/plan 首先执行 `PYTHONUTF8=1 PYTHONIOENCODING=utf-8 python -B aurora-os/tools/test_gpu.py ProbeTests -v`；再执行 `PYTHONUTF8=1 PYTHONIOENCODING=utf-8 python -B aurora-os/tools/test_gpu.py`。此为改后待验，不是改前基线。核对新反例的准确错误、合法桥、重复卡及旧 HMP 测试。按路径检查工作树和行尾，未知改动先核对来源。
2. 若获准实测，在隔离副本中只逐项撤去本线新增检查验证反例能变红，保留真实输出；不要从 HEAD 取代工作树或将变异结果称为改前实测。核实 QEMU 位置（`gpu_matrix.find_qemu()`，必要时本机 WSL）及独占权。
3. 新建独立 `doc/gpu-review/` 下 G0 证据子目录。`-machine q35 -S -nodefaults -display none -monitor none -serial none -net none` + `gpu_matrix.qemu_extra(name)`，仅本机 QMP，确认 `query-status` 非运行态，原样保留 `query-pci`，循环串行 quit 并检查退出码；能做则另加重复卡。对照标准卡 BAR2 与 ROM 实值，记录复跑命令、单测前后和反例，更新 `doc/plan.md` §5.1 与 G0 对应项（保留历史）。

## 5. 关键约束与已排雷结论

本线仅改 `aurora-os/tools/gpu_probe.py`、`aurora-os/tools/test_gpu.py`、`doc/gpu-review/` 下 G0 专用文件、`doc/plan.md` 对应记录。根 HANDOFF、BACKLOG、综合回归交主窗口；B 独占 Cargo。禁止工作流/子会话、扫描 build、覆盖旧证据、启动内核、构建、系统矩阵、修改宿主/核心、动其他进程、暂存/提交/重置/推送。Python 均用 UTF-8 双环境变量和 `-B`。本轮不查宿主稳定性，不改 56/56 或像素结论。API 实际 200K，按 `get_session({}).context_usage.used` 而非百分比，自 150K 或 62 轮起收尾，170K 或 72 轮前结束。未完仅写本交接并向父窗报 CONTINUE-A；完成报 DONE-A、命令、结果、证据、未验和 BACKLOG 要点。
