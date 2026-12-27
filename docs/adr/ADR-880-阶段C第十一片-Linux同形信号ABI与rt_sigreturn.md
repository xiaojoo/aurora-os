# ADR-880: Linux 同形 rt 信号 ABI（rt_sigaction=101/rt_sigprocmask=102/rt_sigreturn=103）与 rt_sigframe

状态：已采纳（2026-12-27，阶段 C 路线 C11 / 使用者计划拍板 101/102/103）

## 1. 背景与裁决

C9/ADR-878 与 ADR-877 已交付 handler-returning 的旧信号族（67 `sigaction`、68 `sigreturn`、
69 `sigmask`、100 `sigaltstack`）：67 注册返回旧 handler 值，69 只收 `how=0` 且直接按 rsi 存
32 位掩码（保留历史 ktest 对 9 号位原样存取的断言），投递在 `rsp` 处压 224 B v2 帧
（184 B TrapFrame + 40 B 元数据），handler 内 `mov eax,68; int 0x80` 或内核直调 68 恢复。

本片把 Aurora 补成 Linux x86-64 同形的完整信号 ABI，**不偷换旧 ABI 的形状**：

- **保留** 67/68/69/100 原号原语义（旧 v2 帧仍只由 68 恢复）。
- **新增** Linux x86-64 同号三个 syscall：
  - `101 SYS_RT_SIGACTION`：`rt_sigaction(int signum, const struct sigaction *act, struct sigaction *oldact, size_t sigsetsize)`
  - `102 SYS_RT_SIGPROCMASK`：`rt_sigprocmask(int how, const sigset_t *set, sigset_t *oldset, size_t sigsetsize)`
  - `103 SYS_RT_SIGRETURN`：`rt_sigreturn()`（无参数，从 `rsp-8` 找 rt_sigframe）
- 101/102 的第四参 `sigsetsize` 取 `frame.r10`（Aurora 第四参既有约定与 Linux syscall ABI 相同），**必须等于 8**。
- 系统调用层函数原型与 Linux 完全同形；差异（Aurora 内部帧 trailer、`sigset_t` 内核宽度 32 位、`SIG_IGN=1` 不作为地址接受）在下文逐项写明，且全部由 ktest 与真实 ring3 `sigprobe.elf` 覆盖。

## 2. Linux x86-64 常量与结构体偏移对账表（WSL gcc 实测）

| 项 | Linux x86-64 实测值 | Aurora 采用值 | 备注 |
|---|---|---|---|
| `SIG_BLOCK` / `SIG_UNBLOCK` / `SIG_SETMASK` | `0 / 1 / 2` | 同左 | 其它 `how` 回 `-1` |
| `SA_SIGINFO` | `0x0000_0004` | `0x0000_0004` | 三参数投递标志；101 帧总是写好 rsi/rdx |
| `SA_RESTORER` | `0x0400_0000` | `0x0400_0000` | 非 DFL handler 强制要求该位且 `sa_restorer != 0` |
| `SA_ONSTACK` | `0x0800_0000` | `0x0800_0000` | 启用备用栈且当前不在备用栈上时换栈 |
| `SA_NODEFER` | `0x4000_0000` | `0x4000_0000` | 置位时不自动屏蔽自身，`sa_mask` 仍屏蔽 |
| `SA_RESTART` | `0x1000_0000` | 拒绝（`-15`） | 未实现重启语义，明确拒绝不假装支持 |
| `SA_RESETHAND` | `0x8000_0000` | 拒绝（`-15`） | 同上 |
| `ALLOWED_RT_FLAGS` | 上列四位的或 | `0x4800_0004` | `SA_SIGINFO\|SA_RESTORER\|SA_ONSTACK\|SA_NODEFER` |
| `SIGKILL` / `SIGSTOP` | `9 / 19` | 同左（bit 8 / bit 18） | 永不进入有效 mask；101 不允许改 9/19 handler |
| `NSIG` | 64（Linux 用户头） | **32** | Aurora 既有 `NSIG=32`；102 mask 高 32 位非 0 拒 `-1` |
| 内核 `sigset_t` | 8 B（syscall ABI） | **8 B** | glibc 用户态 `sigset_t` 128 B 不是 syscall ABI |
| `struct sigaction`（内核 ABI） | 32 B | 32 B | `sa_handler@0, sa_flags@8, sa_restorer@16, sa_mask@24` |
| `stack_t` | 24 B | 24 B | `ss_sp@0, ss_flags@8, 4B pad, ss_size@16` |
| `MINSIGSTKSZ` / `SS_ONSTACK` / `SS_DISABLE` | `2048 / 1 / 2` | 同左 | 沿用 ADR-877 |
| `mcontext_t` | 256 B | 256 B | `gregs[23]@0, fpregs 指针@184, reserved1[8]@192` |
| `ucontext_t` 内核前缀 | 304 B | 304 B | `uc_flags@0, uc_link@8, uc_stack@16, uc_mcontext@40, uc_sigmask@296`（glibc 另带内嵌 `__fpregs_mem` 到 968 B，syscall ABI 只看前 304 B） |
| `siginfo_t` | 128 B | 128 B | `si_signo@0(u32), si_errno@4(u32), si_code@8(i32), si_pid@16(u32), si_status@24(i32)` |
| gregs 下标 | `G_R8=0..G_R15=7, G_RDI=8, G_RSI=9, G_RBP=10, G_RBX=11, G_RDX=12, G_RAX=13, G_RCX=14, G_RSP=15, G_RIP=16, G_EFL=17, G_CSGSFS=18, G_ERR=19, G_TRAPNO=20, G_OLDMASK=21, G_CR2=22` | 同左 | `cs` 在 `gregs[18]` 低 16 位，`ss` 在 bit 48..63（`pack_csgsfs`） |
| `SI_USER` / `SI_KERNEL` / `CLD_EXITED` / `CLD_KILLED` / `CLD_DUMPED` | `0 / 0x80 / 1 / 2 / 3` | 同左 | SIGCHLD 携带真实 `si_pid/si_code/si_status` |
| `rt_sigframe` 大小 | 内核实现定义（无 C 类型） | **1040 B** | Aurora 固定布局见 §3 |

错误码沿用内核 `AbiError` 常量：参数/范围/`sigsetsize` 错误 `-1`（`E_INVALID`）、用户指针读写失败 `-2`（`E_FAULT`）、未实现的 flags 位 `-15`（`E_NOT_SUPPORTED`）、无 capability 上下文 `-5`（`E_BAD_HANDLE`）。无 `handles` 特性档 101/102/103 显式挂 `=> nosys()`（`-18`），满足 `check-syscall-abi-arms` 双向对账。

## 3. Aurora `rt_sigframe` 精确布局（1040 B）

`struct rt_sigframe` 是 Linux 内核私有布局，Aurora 使用以下固定字节偏移（`sigabi.rs` 为唯一真值源，`offset_of!` 宿主测试锁定）：

| 偏移 | 字段 | 大小 | 值/约束 |
|---|---|---|---|
| `0` | `pretcode` | 8 B | = `sa_restorer`（`0` 或 `>= 0x8000_0000_0000` 拒收帧） |
| `8` | `uc`（`ucontext_t`） | 304 B | `uc_flags=0, uc_link=0`；`uc_stack` 填当前 altstack 配置；`uc_mcontext.gregs` 为被中断现场；`mcontext.fpregs`（帧内 `8+40+184=232`）固定指向 `frame_va + 528` 自指针；`uc_sigmask` 为投递前旧 mask（低 32 位有效且不含 9/19） |
| `312` | `info`（`siginfo_t`） | 128 B | 来自信号表持久化的完整 128 B 记录（SIGCHLD 为 `CLD_*` 与 `si_pid/si_status`；其余信号 `si_code=SI_KERNEL` 或保存记录） |
| `440` | `magic1` | 8 B | `0xA0C0_11C7_0000_0001` |
| `448` | `magic2` | 8 B | `0xA0C0_11C7_0000_0002` |
| `456` | `frame_bytes` | 8 B | `1040` |
| `464` | `ucontext_bytes` | 8 B | `304` |
| `472` | `siginfo_bytes` | 8 B | `128` |
| `480` | `siginfo_off` | 8 B | `312` |
| `488` | `uc_off` | 8 B | `8` |
| `496` | `restorer` | 8 B | 等于 `pretcode` 且非零、canonical |
| `504` | `saved_active` | 8 B | `<=32`（Aurora 标量 active 模型） |
| `512` | `frame_flags` | 8 B | 只允许 bit0 `ONALT`（`0x1`） |
| `520` | `reserved0` | 8 B | 必须为 `0` |
| `528` | `fpregs`（FXSAVE 区） | 512 B | `fxsave` 512 B 原样拷贝；`mxcsr` 不超出 `mxcsr_mask`（mask 为 0 时按 `0xFFFF`） |

## 4. 投递、返回与 mask 规则

1. **投递帧选择**：101 注册的非零 handler 标 `rt_abi` 位（per-task bitset）；经 101 注册的信号投递 rt_sigframe（**无论是否带 `SA_SIGINFO` 都走 rt 帧**，无 `SA_SIGINFO` 只是不依赖 rsi/rdx 语义，内核仍把 `rsi=frame_va+312`、`rdx=frame_va+8` 写好）。经 67 注册的信号（含覆盖同号旧注册）清 `rt_abi` 位，仍走原 v2 帧与 68 恢复。
2. **栈顶放置**：`use_alt = (flags & SA_ONSTACK != 0) && alt_enabled && !on_alt_now`；否则用 `frame.rsp`。`sp = (top - 1040) & !0xF`，普通栈拒绝 `sp < top` 下溢或 `top < 1040+64`；备用栈拒绝 `sp < alt_sp`。`pretcode = restorer` 写在 `sp+0`，`frame.rip = handler`、`frame.rsp = sp`。
3. **返回链**：handler 直接 `ret` → 从 `sp` 弹出 `pretcode` 跳到 `restorer`，此时 `rsp = sp+8`；restorer（runtime 提供：`mov rax,103; int 0x80; ud2`）执行 103，`sys_rt_sigreturn` 以 **`frame.rsp - 8`** 为 `frame_va` 读回整 1040 B。
4. **整份校验、原子恢复**：`sys_rt_sigreturn` 顺序为：① `rsp-8` 整帧 `copy_from_user` 满 1040 B（否则 `-2`）→ ② `sigabi::validate_rt_frame` 纯校验双魔数、全部尺寸/偏移字段、pretcode==restorer、cs/ss 与当前 frame 选择子相等、`fpregs` 自指针、`rip/rsp` canonical 非零、`mxcsr` 合法（任一不过回 `-1`）→ ③ `fpu::restore_fx` 恢复 FPU/SSE（失败回 `-15`，此时不动任何 GPR/mask/frame）→ ④ 整份写回通用寄存器、`rip/cs/rflags/rsp/ss`（不动 `vector/error_code`），恢复 `saved_active` 与 `saved_mask`（剥 9/19）并 `note_returned()`。成功返回时 `syscall_dispatch` **跳过给 `frame.rax` 赋 0**（与 68 相同；失败 `ret != 0` 则写回 `frame.rax` 供 handler 内 syscall 读到错误码）。
5. **101 语义与错误顺序**：`sigsetsize != 8` 或 `signo` 为 0、`>32`、9、19 回 `-1`；flags 超出 `ALLOWED_RT_FLAGS` 回 `-15`；`sa_handler == 1`（`SIG_IGN` 伪地址）回 `-1`；非零 `sa_handler` 要求 `SA_RESTORER` 且 `restorer/handler` 为 `< 0x8000_0000_0000` 的规范低半地址，否则 `-1`。先读完 `act` 并组装 `oldact` 字节，**先写 `oldact` 成功后才改表**（坏 `oldact` 回 `-2` 不改状态）；返回 `0`（Linux 语义；`rsi==0` 为纯查询）。`handler==0`（DFL）清 flags/restorer/mask 与 `rt_abi` 位。
6. **102 与 mask 语义**：`how` 取 `SIG_BLOCK(0)` 按位或、`SIG_UNBLOCK(1)` 按位与非、`SIG_SETMASK(2)` 替换，经 `sigabi::apply_mask_op` 计算并强制剥掉 9/19 位；102 返回的 `oldset` 为改前有效掩码（剥 9/19），**先写 `oldset` 再改 mask**。68/旧 69 的旧路径保留原样（旧 ktest 断言兼容），rt 路径的 `set_mask` 自动屏蔽始终剥 9/19。解除屏蔽后 pending 位立即对下一次 trap 出口 `take_pending` 可见。
7. **128 B `siginfo` 表存储**：每任务 `info` 区从 1 个 `AtomicU64` 改为 `17` 个 `AtomicU64`（`word[0]` 为 seqlock 序号，偶数稳定奇数写入中，`word[1..17]` 保存 32 个 u32 字段配成的 16 个 u64），读写带 32 次有界自旋上限（失败回 false / 返回零值，不在故障路径死等）。不新增 `IrqSpinLock`，无新锁 rank。
8. **不写 `SA_RESTART` 等的承诺**：本片只实现上表允许的四个 flags 位；`SIG_IGN` 显式指针注册、`sigtimedwait` 等不在本片范围。

## 实测补记（2026-12-27 收口）

- 号表与基线：`pub const SYS_` 100 个（101/102/103 新增），`aurora_numbers.txt` 100 条，`check-syscall-abi-arms` 绿；`module-interfaces.toml` 登记 `sched/sigabi` 源模块与新增公开符号，`check-module-interfaces` 返回 `[]`；unsafe 普查总计 713（U1 160 / U2 172 / U3 2 / U4 77 / U5 247 / U6 55）与白名单/`unsafe-census.md` 一致，`check` **56/56**。
- 测试读数：`sig-rt-probe` 3/3（含 ring3 `sigprobe` 四阶段 `rt103_delta=7 v268_delta=0`）；预冻结回归默认 ktests `PASS(33)`、`handles` 173/173 `PASS(33)`、`pipe` 177/177 `PASS(33)`、`core-probe` 2/2、C12 新 `sig-stress-probe` 1/1。
- 多核并发压力（SMP=4 QEMU）：新增 `sig-stress-probe` 档（1 ktest `t_sig_stress_smp_concurrent` + 判定表行 `C12 SMP并发信号压力对账`）：8 个独立 proc 的 ring3 worker 在各自运行时 `mmap` 的 altstack 上收 10 号 `SA_ONSTACK` handler，主循环做 102 `SIG_BLOCK`/`SIG_UNBLOCK` 压力；BSP 并发 raise 10 与拉真实子进程 `exit(7)` 发 SIGCHLD。判据：全部 worker `done_mask=0xff`、到达 `Done|Free`、`err=0`、`alt_ok==hits`（全部 10 handler 都在各自 altstack 内执行）、`chld_ok>0`、子进程真实回收 `>=4`、**`rt_sigreturn_calls` 增量精确等于 `hits+chld_ok` 且 68 调用增量为 0**。预冻结同一 ELF `a9c9139bb258…` 连跑 **10/10 PASS(rc=33)**、零 panic、零 ktest 失败。
- 开发中捕获并已修的环境/测试陷阱（非内核 C11 逻辑缺陷）：① 压力 worker 未注册 handler 即被 raise 10 风暴按默认 Terminate 以 138 收工 → 增加 `ST.ready` 原子握手后再开风暴；② 静态 `STRESS_ALTS` 256 KiB `.bss` 增加 `sigprobe` 可读页候选导致 Core 栈哨兵被 64 KiB 上限截断 → 改为 stress worker 运行时 `mmap(4096)` 4 KiB altstack（每个 handler 实测约 1 KiB 栈足够），不动 ADR-879 的 64 KiB 上限；③ 后台回收器将 Done 任务转 `Free` 导致只认 `Done` 的测试谓词误报 → 以 `done_mask==0xff` + `Done|Free` 判定。
- 9 条规则变异证据：详见 BACKLOG 阶段 C 第十一片（M1–M8 在 `fa39f0a2e930…` 全红并还原同 ELF 复绿，M9 在 `handles` `b85886ca17d879…` 红于 `t_signal_roundtrip` 并还原复绿）。
- AOCI 说明：本会话未挂载 `aoci` MCP 工具（worktree 无 `.mcp.json`；主仓 `.mcp.json` 绑定 `--repo H:/aurora-os` 不可指向本 worktree 执行）。显式用本地 `H:/TestProject/aoci-code/build/aoci.exe --repo H:/aurora-os-sig` 尝试只读 `status --deep`，返回 `config` 错误「该命令或兼容写入路径不支持修改Volumes v1正式认知」。故 AOCI 索引未更新（不虚构 signal 条目、不动 Volumes v1 账本）。
## C12 最终冻结矩阵复核（2026-12-27）

- 两轮完整 `aurora.py test`（各 **130 行**判定表）中 `C11 rt信号ABI与ring3 sigprobe对账` 与 `C12 SMP并发信号压力对账` 均为 `PASS(rc=33)` 符合；`sig-stress-probe` 预冻结连跑 10/10 同一 ELF PASS。Miri 新增 `host-sigcore` 4/4 通过；fuzz 6 目标各 600s 全 `rc=0`。
- 整链总结果（原始 127/130；2 项同 ELF 单跑清除记不归因；1 项 S5 长压力 TCG 未清除）详见 `BACKLOG.md` 同名 C12 收口段，未写成 130/130。
