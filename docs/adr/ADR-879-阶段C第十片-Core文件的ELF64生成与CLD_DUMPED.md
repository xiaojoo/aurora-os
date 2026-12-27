# ADR-879：阶段 C 第十片（C10）Core 文件的 ELF64 生成、写卷与 CLD_DUMPED

状态：已采纳（2026-12-27，C10 Core 计划 / ADR-879）
- 基线：`origin/main` `f8d8d00d`（ADR-878 已交付 SIGCHLD siginfo 打包记录与父线程选择）
- 相关：ADR-869（默认动作表）、ADR-878（SIGCHLD `SigInfo`）、ADR-018/026（`LARGE_MAX=2048` 堆上限）、ADR-280 族（可写 FAT32 与 FSW 锁）

## 1. 背景与拍板边界

内核已有 32 号 `Action::Core` 默认动作分类（`sigdefault::default_action`），但 `user::deliver` 把它和 `Terminate` 合并成同一条 `128+signo` 退出路径：既不产生 core 文件，也不能区分「普通信号杀死」（`CLD_KILLED`）与「按 core 类信号默认动作终止」（`CLD_DUMPED`）。本片补齐这两件事。

**硬边界：**

1. 不新增 syscall 号，不改 `core_pattern` 的用户态配置接口，不拆 crate，不改 `trap`/`mm`/`sched` 已实测的任务回收、映射释放与线程计数语义。
2. `Action::Core != Action::Terminate`：默认终止但**不产生 core** 的信号走原 `Terminate` 路径；默认 core 的信号在无 handler（`handler_of == 0`）时才在 `deliver` 里触发 core dump。**handler 捕获后不 dump**（与 Linux 一致：core 是默认动作的属性，不是投递信号的属性）。
3. `Action::Ignore`（含默认忽略类与 `SIGCHLD` 默认忽略）、`Action::Stop`、`SIGCONT` 均**不写 core**。9（`SIGKILL`）是 `Terminate`，**永不写 core**。
4. dump 失败**不挂死、不分配、不吞错**：任务仍按 `128+signo` 收工、仍向父进程报 `CLD_DUMPED`，映射释放仍交给既有的 `park_fields` → 标 Done → 下一次抢占点 `reap`/`release_owned` 路径。绝不为了写 core 当场 unmap 自己的栈/代码。

## 2. core 文件位置、命名、`core_pattern` 缺位策略

| 项 | 本片裁决 | 理由 |
|---|---|---|
| 目标卷 | `fs_rw` 的读写 FAT32 卷（AHCI 第 5 块盘，QEMU 端口 4） | 仓库唯一已接 `create_in_dir`/`append_in_dir` 且由 `make_fat32_rw.py` 预造、宿主机可独立解析的卷 |
| 固定路径 | 卷根目录 **`/CORE.DMP`**（8.3 短名，11 字节 `"CORE    DMP"` 大写短名项） | FAT32 短名写路径已验证，不依赖 LFN 长文件名链 |
| 已有同名文件 | 先 `unlink_in_dir`（`NotFound` 视为成功），再 `create_in_dir`，再 `append_in_dir` 全量写入；`unlink`/`create` 其他错误或短写返回失败 | 与 `main.rs` 既有覆盖写配方一致，避免旧簇泄漏与大小残留 |
| `core_pattern` / 启动配置缺位 | **内核不存在 `core_pattern` sysctl 或启动配置项**，也没有读 `/proc/sys/kernel/core_pattern` 的支持。ADR 明确：配置缺位时采用**内建默认策略 = 写到读写 FAT32 根目录 `/CORE.DMP`**。若产品要求「禁用 core」，本片不提供配置开关，只提供信号 handler 捕获（handler != 0 不触发默认 Core）与无 `fs-rw`/`fs-open`/`handles` 特性时写盘返回失败 | 不用假 `core_pattern` 变量冒充 Linux `/proc` 语义；失败关闭时语义写在明处 |
| 多核/并发同时 dump | `CORE_BUF` 放进静态 `Scratch<[u8; CORE_BUF_BYTES]>`（`try-borrow` 原子占用，**不是锁、不阻塞**）；占用冲突直接返回失败计入 `coredump::failed`，另一个 dump 不等待、不串数据 | Scratch 文档明确闭包内可取锁/读盘；FSW 锁负责写盘互斥 |
| 写盘锁纪律 | `user_pages` 与 `copy_from_user*` 各自短时取放 VMM 锁；`build_core` 不持 VMM 锁拷用户页（逐页调用 `copy_from_user*`）；写盘时**不持 VMM、RUNQ、信号表任何锁**，只经 `fsw_lock`（带 `MAX_YIELDS` 上界，超时返回 `None`）与 FSW/I/O 锁 | 满足「锁外写盘」与故障路径不等待可能已损坏的无界锁 |

## 3. 大小上限与内存预算

- `CORE_PAGE_CAP = 16`：单个 core 最多转储 **16 个 4 KiB 可读用户页（64 KiB 用户数据）**。
- `CORE_SCAN_CAP = 256`：页表扫描最多收集 256 个候选用户映射页（更多则 `truncated=true` 并提前停止扫描，不在大映射上耗尽时间）。
- 页选择优先级：当前 `frame.rsp` 所在页（若在候选集中）排第一，其余按虚拟地址升序补足到 `CORE_PAGE_CAP`。
- `DATA_OFF = 4096`：ELF header + program headers + `PT_NOTE` 全部固定在前 **4096 字节**内；放不下直接返回 `None`（不写半份文件）。
- `CORE_BUF_BYTES = DATA_OFF + CORE_PAGE_CAP * 4096 = 69632` 字节（**68 KiB 固定静态缓冲**），文件实际长度 = `4096 + loads * 4096 ≤ 69632`。**零堆分配**，不触碰 `LARGE_MAX=2048` 堆上限。

## 4. 何时 dump、退出码与 `CLD_DUMPED` 产生条件

1. 触发点：`user::deliver` 选中无 handler 信号且 `default_action(signo) == Some(Action::Core)`。在 `park_fields_ex`（拆任务资源、`kill_current_code`）**之前**同步执行 `coredump::dump_current(frame, signo)` —— 此刻任务仍是 current，地址空间、用户栈与 FPU 现场完好。
2. 退出码：与 `Terminate` 一样，`exit_code = sigdefault::exit_code(signo) = 128 + signo`；`proc` 的 `SIG_TERMINATED` 编码与 `wait`/`reap` 读到的退出码**不变**。
3. **`CLD_DUMPED` 产生条件**：仅当子进程最后一个退出的线程走了上述 `Action::Core` 默认终止路径（`kill_current_dumped_code` → `proc_thread_exited_ex(..., dumped=true)` → `ChildExit.dumped=true`）时，`stash_child_exit_ex` 生成的 `SigInfo` 满足：
   - `si_signo = SIGCHLD (17)`，`si_code = CLD_DUMPED (3)`，`si_pid = child_pid`，`si_status = exit_code - 128 = signo`（信号号，与 Linux `CLD_DUMPED` 的 `si_status` 一致）。
   - 对照：普通信号杀死（含 `Terminate`）`si_code = CLD_KILLED (2)`、`si_status = signo`；正常 `exit(code)` `si_code = CLD_EXITED (1)`、`si_status = code`。
   - **core 文件写盘成功与 `CLD_DUMPED` 解耦**：Linux 的 `CLD_DUMPED` 取决于信号处置是否是 core 类终止，而非 core 文件是否落盘成功。因此即使 `/CORE.DMP` 写失败，`si_code` 仍为 `CLD_DUMPED`，写失败单独由 `coredump::failed()` 与 `core: dump failed` 串口行举证（硬约束 6/7：失败不静默，也不把文件未落盘说成已落盘）。
4. 多线程口径：沿用 `kill_current_code` 既有的 `proc_thread_exited` 递减与「最后一条线程」事件规则（本片不改任务/线程组回收语义，硬约束 1）。

## 5. ELF64 `ET_CORE` 精确布局（经 WSL Linux 头 + gcc 实测对账）

Linux 实测（`sys/procfs.h`、`sys/user.h`、`elf.h`、`ucontext.h` gcc 输出）：`elf_prstatus_t size=336, pr_cursig@12, pr_pid@32, pr_reg@112`；`elf_prpsinfo_t size=136, pr_pid@24, pr_ppid@28, pr_fname@40, pr_psargs@56`；`elf_fpregset_t size=512`；`NT_PRSTATUS=1, NT_FPREGSET=2, NT_PRPSINFO=3, NT_AUXV=6, NT_FILE=0x46494C65(1179208773)`。`user_regs_struct` 27 个 `u64` 索引：`r15=0, r14=1, r13=2, r12=3, rbp=4, rbx=5, r11=6, r10=7, r9=8, r8=9, rax=10, rcx=11, rdx=12, rsi=13, rdi=14, orig_rax=15, rip=16, cs=17, eflags=18, rsp=19, ss=20, fs_base=21, gs_base=22, ds=23, es=24, fs=25, gs=26`。

### ELF 头与 Program Header

- `Ehdr` 64B：`e_ident = 7F 45 4C 46 02 01 01 00...`（ELFCLASS64=2、ELFDATA2LSB=1）、`e_type=4 (ET_CORE)`、`e_machine=62 (EM_X86_64)`、`e_version=1`、`e_entry=0`、`e_phoff=64`、`e_shoff=0`、`e_flags=0`、`e_ehsize=64`、`e_phentsize=56`、`e_phnum = 1 + loads`、`e_shentsize=0, e_shnum=0, e_shstrndx=0`。
- `phdr[0]`：`PT_NOTE (p_type=4)`，`p_flags=4 (PF_R)`，`p_offset = 64 + 56*(1+loads)`（恒 4B 对齐），`p_filesz = p_memsz = notes_len`，`p_align=4`。
- `phdr[1..]`（每个成功读满 4096B 的用户页一条，**读失败的页不产出 PT_LOAD、不占空槽**，在数据区前部压实）：`p_type=1 (PT_LOAD)`，`p_flags = 4 | (writable ? 2 : 0) | (executable ? 1 : 0)`，`p_offset = 4096 + i*4096`，`p_vaddr = va`，`p_paddr = 0`，`p_filesz = p_memsz = 4096`，`p_align = 4096`。因 `p_offset ≡ p_vaddr ≡ 0 (mod 4096)`，满足 ELF 加载对齐恒等式。`notes_end..4096` 填充零。

### `PT_NOTE` 内 5 条 note

每条格式：`n_namesz=5 (u32)`、`n_descsz (u32)`、`n_type (u32)`，随后 `b"CORE\0"` 补齐到 8B（`namesz=5` 对齐 4 → 占 8 字节），再是 `desc` 补齐到 4B 倍数。所有 note 的 `n_type` 顺序固定为 **PRSTATUS → PRPSINFO → AUXV → FPREGSET → NT_FILE**，便于解析器与断言按序对账。

| Note | `n_type` | `descsz` | 内容与字段 |
|---|---|---|---|
| `NT_PRSTATUS` | 1 | 336 | `elf_siginfo` 三字段 `si_signo@0 = signo`、`si_code@4 = 0x80 (SI_KERNEL)`、`si_errno@8 = 0`；`pr_cursig@12 (i16) = signo`、`pr_sigpend/pr_sighold = 0`、`pr_pid@32 = pid`、`pr_ppid@36 = ppid`；上面 27 格 `pr_reg@112` 来自当前 `TrapFrame`（`orig_rax=0`，段基址寄存器内核未持久化按 0 记并在 ADR 声明）；`pr_fpvalid@328 = 1` |
| `NT_PRPSINFO` | 3 | 136 | `pr_state@0 = 0`、`pr_sname@1 = 'R'`、`pr_pid@24`、`pr_ppid@28`（真实 `parent_pid`，经 `proc::parent_pid_of` 读）、`pr_uid/pr_gid = 0`、`pr_fname@40 = "aurora"`（`Proc` 无 `comm` 字符串字段，固定名，不伪造文件名）、`pr_psargs@56 = "aurora core"` |
| `NT_AUXV` | 6 | 32 | 两对 `(type, val)`：`(AT_PAGESZ=6, 4096)`、`(AT_NULL=0, 0)`。内核不持久化进程 auxv 向量，显式声明只写页大小与终止对 |
| `NT_FPREGSET` | 2 | 512 | 当前 CPU 实时 `FXSAVE` 512B（x87 + SSE + MXCSR，**不声称含 AVX**；`fpu::available() == false` 时填全零并记此事实） |
| `NT_FILE` | `0x46494C65` | 16 | `count=0 (u64)`、`page_size=4096 (u64)`。内核 `mmap` 均为匿名/VMO 映射、无文件路径 VMA 表，故写合法的空映射表头，**不伪造文件映射项** |

可读用户映射判据：页表存在（`P_PRESENT`）且有效 U/S 位为 1（x86-64 U=1 的页用户可读；不区分 soft-dirty）；`writable = eff.W` → `PF_W`，`nx_any == 0` → `PF_X`。

## 6. 计数器、日志锚点与验证

- 计数器：`coredump::dumped()`（成功写 `/CORE.DMP` 次数）、`coredump::failed()`（生成失败/卷不可用/写盘失败/Scratch 占用次数）、`coredump::truncated()`（发生页数截断的 dump 次数）。
- 串口行（每次 `dump_current` 一条，供矩阵行与日志独立核对）：
  - 成功：`core: dump ok path=/CORE.DMP signo=<n> pid=<pid> ppid=<ppid> loads=<k> bytes=<len> truncated=<0|1>`
  - 失败：`core: dump failed signo=<n> pid=<pid> reason=<...>`（不声称文件存在）。
- 纯构图器放在 `kernel/src/sched/corefmt.rs`（零 `crate::` 依赖、纯字节写入），宿主影子 crate `crates/host-sigcore` 用 `#[path]` 直引，配**独立编写的 ELF64 解析器**（不复用构图器的写偏移常量）测试：
  - 5 个 note 类型、`desc` 长度与对齐、字段值、PT_LOAD 数量/顺序/VA/flags/字节内容、截断计数、0 页也可出合法 `PT_NOTE` core。
- 内核 ktest（隔离特性 `core-probe = ["fs-rw"]`，**不改变** `handles` 173/177 与 `pipe` 177/177 的用例数）：
  - `t_core_fmt_independent`：纯构图器经内核侧独立字节解析核对。
  - `t_core_default_actions_e2e`：在真读写 FAT32 卷上，用真 ring3 用户 ELF（`user/sigprobe` 的 `CORE_WAIT` 模式）分别验证：
    - `Terminate` 信号（如 15）与 `Ignore` 信号（默认忽略的 17）→ **零 core 文件新增/改动**，`dumped()` 不涨，父进程收到 `CLD_KILLED`（Terminate）或默认忽略计数。
    - `Core` 信号（11）→ `dumped()` +1，`/CORE.DMP` 可读回且 ELF 解析出 `si_signo=11`、`pr_pid` 匹配、`PT_LOAD` 里含预置哨兵页字节；子进程退出码 `139`，父进程 SIGCHLD 记录 `si_code=CLD_DUMPED`、`si_status=11`、`si_pid=child`。
    - 注入写盘失败（`Scratch` 占用或写盘目标不可用负样本）→ `failed()` +1，子进程仍按 `139` 收工、父进程仍收到 `CLD_DUMPED`、不挂死。
- 宿主机第二台仪器：`tools/aurora.py` 用既有 `fat32_host_volume` 独立 FAT32 解析器直接从 `build` 的 `fat32-rw.img` 读 `CORE.DMP`，解析 ELF64 `Ehdr/phdr/PT_NOTE` 五类 note 与 `PT_LOAD` 哨兵字节。
- 变异证伪（临时改源码、跑完精确红后 `git checkout` 还原复绿，不进产品树）：note 偏移错、`PT_LOAD` 截断、magic/class 错、漏写/错写 signo/pid、把 `Terminate` 也写 core、`CLD_DUMPED` 误发成 `CLD_KILLED`、写盘失败却报 ok。

## 7. 未覆盖边界（明确写清，不夸大）

- 无 `core_pattern` 管道/自定义路径配置接口；固定 `/CORE.DMP` 覆盖写，不做多实例轮转。
- 不做 AVX/XSAVE 扩展区转储（`NT_FPREGSET` 只含 512B FXSAVE）；不含内核态栈回溯、`NT_PRXREG` 等扩展 note。
- 文件后备 VMA 表不存在，`NT_FILE` 为空表；多线程进程非末线程 Core 退出的组级语义沿用既有单线程终止模型。
- 内核硬件异常 `trap.rs::park_current`（exit_code=1）不在本片改成 SIGSEGV 投递——本片只覆盖 `user::deliver` 的默认 `Action::Core` 路径，未验证内核异常信号化。

## 实测补记（2026-12-27 收口）

- 交付：`sched/corefmt.rs`、`sched/coredump.rs`、`fs_rw` 写盘支持、`ktests/storage/core_dump.rs`（2 ktest）、`core-probe` 档与判定表行 `C10 Core文件与CLD_DUMPED`；真实 ring3 程序复用 `user/sigprobe`（mode 1）与 `kernel/fixtures/sigprobe.elf`。
- 真实 ring3 四格结果：ignore17 `alive=true no_core=true`；terminate15 `exit=143 no_core=true si_code=2 si_status=15`；core-busy6（Scratch 占用）`exit=134 failed_inc=true si_code=3 si_status=6`；core11 `exit=139 d_inc=true parsed_ok=true si_code=3 si_status=11`。宿主 `check_core_image` 对 QEMU 跑后 FAT32 卷独立解出 `/CORE.DMP` 复核无报错（QEMU 退出码 33）。
- 变异：宿主解析器 7 项、`corefmt` 魔数、内核 Terminate 误写 core 等变异均证红并还原复绿。
- 容量与安全：Core `PT_LOAD` 数据硬上限 64 KiB（超出置截断标志）；固定 Scratch 缓冲、锁外写盘、零新增 syscall/锁/rank；最终 unsafe 普查白名单同步。C12 追加压力代码后 `sigprobe.elf` 最终 sha256 `78b86b3b6a1e…` 下 `core-probe` 继续通过。
## C12 最终冻结矩阵复核（2026-12-27）

- 两轮完整 `aurora.py test`（各 **130 行**判定表）中 `C10 Core文件与CLD_DUMPED` 均为 `PASS(rc=33)` 符合（独立跑 `core-probe` 与宿主 FAT32/ELF 解析器 `check_core_image`）。最终 `sigprobe.elf`（57824 B）sha256 为 `78b86b3b6a1ede92fd7b507a5005d6a790fe37220234f19c463df4cae6fb58ce`，与 `check-assembly-fresh` 一致。
- 整链总结果与未清除的 S5 TCG 残留详见 `BACKLOG.md`「阶段 C C12 冻结验证收口与 C10/C11 最终对账（2026-12-27）」；该项残留与本 ADR Core 路径无关（两轮 C10 行均绿），不冒充整链 130/130。
