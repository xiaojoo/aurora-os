# ADR-763：Linux ABI 子集 —— 复刻 Linux syscall 语义，目标未修改静态二进制

状态：已采纳（方向裁决 2026-12-18：使用者在阶段 2 开工澄清中选定「复刻 Linux syscall 语义」；L0-L4 实施计划为草案，代码未实现）
关联：路线表阶段 2（v0.9.0-rc）「Linux ABI 范围」裁决点（`docs/外部评估核实与执行记录-20261214.md` §六/§二十四/§三十五）；ADR-762（syzkaller P1 依赖本 ADR）；REQ-501（packetdrill，Linux 适配后解锁）

> 写作纪律：本文除引用既有实测外全部为**计划**。「BusyBox musl 静态版跑通」是既有
> 前置（重编译适配自有 ABI），**不是**本 ADR 的验收证据；未修改二进制目前无证据（§二十四实测）。

## 背景

- 现状（实测）：Aurora 自有 syscall 号表在 `kernel/src/sched/user.rs`（如 `SYS_EXIT=3`、`SYS_MMAP=64`），与 Linux x86_64 号表（read=0/write=1/mmap=9/exit=60）不同；错误码也自有约定。现有用户程序全部按自有 ABI 编译（musl 静态重编译）。
- 路线表把「Linux ABI 范围：现状路线 vs 复刻 Linux 语义」列为使用者一句话裁决点。**裁决（2026-12-18）：复刻 Linux syscall 语义，以未修改的 Linux 静态二进制能跑为目标。**

## 决策（方向 + 分期草案）

1. **双 ABI 并存，按进程标记分派**：进程/任务携带 ABI personality（Aurora / Linux）。SYSCALL 入口按 personality 查各自号表；Aurora 自有 ABI 与其全部既有判据**一字不动**（127 行判定链是回归底线）。
2. **Linux 号表与语义翻译层**：新增独立模块（不重写既有 `sched/user.rs` 分派），Linux 号 → 既有内核原语；返回值翻译为 Linux 约定（成功≥0 / 失败 -errno）；结构体布局（stat/utsname/iovec 等）按 Linux x86_64 ABI 逐字段对账，配宿主机第二仪器（与既有 check-* 同纪律）。
3. **装载与初始栈**：ELF 装载器识别 Linux 静态二进制（判定规则届时实测裁决：候选为 `.note.ABI-tag` / 显式装载旗标），初始栈按 Linux 约定铺 argc/argv/envp/**auxv**（musl 启动必需 AT_PAGESZ/AT_RANDOM/AT_PHDR 等）；`arch_prctl(SET_FS)`、`set_tid_address`、`brk` 等 musl 启动路径优先。
4. **切片顺序（每片独立过门禁 + 负样本）**：
   - L0：personality 分派骨架 + write/exit/exit_group（未修改静态 hello 跑通，串口对账）；
   - L1：brk/mmap/munmap/arch_prctl/set_tid_address/uname（musl 启动全路径）；
   - L2：openat/close/fstat/newfstatat/lseek/readv/writev（BusyBox echo/ls 子集）；
   - L3：ioctl(TCGETS)/getpid/getuid 族/rt_sigaction 最小面（BusyBox sh 交互）；
   - L4：futex/clone/epoll 等并发面（syzkaller executor 需要，届时另裁决）。
5. **新增 syscall 号一律先在本 ADR 补记再实现**（AGENTS 工作协议：新增 syscall 号须裁决）。

## 备选方案

- **维持自有 ABI + musl 重编译**（现状路线）：工作量最小，但「未修改二进制」目标作废，syzkaller 也得走 executor 移植；使用者已否。
- **用户态翻译层（LD_PRELOAD 式）**：静态二进制无装载器可介入，不成立。

## 影响

- 正面：未修改 Linux 静态程序生态、syzkaller 现成 executor、packetdrill 前置解锁。
- 负面/代价：双号表长期共存的对账负担；Linux 语义细节（errno、边界行为）逐条实测的工作量大；L4 并发面与既有 sched 语义的冲突需逐个裁决，不得为 Linux 语义改已实测的 Aurora 语义。
- 对既有 ADR/测试：127 行判定链与自有 ABI 判据不变；新增 Linux 档用例与判定行（进 grind 连跑口径）。

## 验收与负样本

- L0：未修改 `x86_64-linux-musl-gcc -static` hello 的 sha256 入档，QEMU 串口输出逐字节对账；同二进制在 Aurora ABI 档必须拒载（负样本）。
- 每片：返回值/结构体布局与宿主 Linux 实测对账（第二仪器）；翻译表改错一个号必须红。
- 本文写作时 L0-L4 全部**未实现/未验证**。