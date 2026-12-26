# ADR-877：阶段 C 第八片——信号嵌套与 sigaltstack 的 ABI 与栈切换设计

状态：提议（草案，2026-12-27；阶段 C 第八片 C8 已实施并实测，阶段 C 其余余项未做）

关联：ADR-858（阶段 C 路线：信号嵌套/`sigaltstack` 余项）、ADR-177（信号族 67/68/69，号段 72+ 重新裁决、信号帧布局未决 3）、ADR-263（78/79 作废保持空闲）、ADR-858/869/872/873/874/875/876（C1–C7 已落地的默认动作、EINTR、SIGCHLD、SIGKILL、超时、Stop/Continue）、ADR-044（环内边站点棘轮）、`docs/design/user-abi-capability.md`、`docs/Aurora OS 开发手册（企业级）V1.2.md`、`BACKLOG.md`

---

## 背景

C7（ADR-876）之后，阶段 C 信号语义余项中「信号嵌套 / `sigaltstack`」仍完全缺位，实测代码现状是：

1. `user::deliver` 在投递普通信号前有 `if signal::active_of(task) != 0 { return false; }` 早退——handler 一次只能有一个，任何外层 handler 执行期间新到的普通信号（包括不同号）都只能在 pending 里等 `sigreturn` 之后才投递，不能嵌套；
2. `signal::active` 只存一个 `u32` 信号号，不保存外层 active；`signal::mask` 在 handler 运行期间不会自动屏蔽当前信号，`sigreturn` 也不恢复进入 handler 前的 mask；
3. `sys_sigaction` 的 `flags` 只接受 `0`，非零一律回 `-15`；没有按信号保存 `SA_ONSTACK` / `SA_NODEFER` 的地方；
4. 没有 `sigaltstack` 系统调用、没有 `stack_t{ss_sp,ss_flags,ss_size}` ABI、没有备用信号栈配置、查询或栈切换；信号帧只有 `TrapFrame`(184 B) + `SIG_MAGIC`，`sigreturn` 只恢复寄存器上下文，不恢复 mask/active；
5. 信号表布局只有 `pending`/`active`/`mask` 三个 `cap × u32` 头 + `handlers` `cap × NSIG × u64`（`cap=2048` 时 548,864 B / 134 页），没有备用栈字段或 per-signal flags 字段。

本 ADR 先裁决 ABI 与栈切换规则，再按它实施代码、ktest（O 段）与变异证红。范围只用**信号帧内嵌元数据**实现嵌套与栈切换，不引入内核栈递归、不新增锁/rank/unsafe、不把 `sigaction` 扩成 Linux 的 `struct sigaction`/`siginfo_t`/`ucontext_t` 全量 ABI。

## 决策

### 1. 新 syscall：`SYS_SIGALTSTACK = 100`，Linux x86-64 `stack_t` 形状

- `kernel/src/sched/user.rs` 顶层常量新增 `pub const SYS_SIGALTSTACK: u64 = 100;`，参数按 Linux x86-64 顺序：`rdi = const stack_t *ss`（可空）、`rsi = stack_t *old_ss`（可空）；成功返回 `0`，失败返回既有负错误码。
- 号位裁决：78/79 保持**空闲不占用**（ADR-263 明确「不要占用，避免日后误以为被裁撤的 futex 号」）；99 是 `SYS_NOT_A_NUMBER` 未知号负样本；100 是 99 之后第一个可用号，按 ADR-106「不预留大段」原则只分配这一个号。
- 用户态 `stack_t` 按 Linux x86-64 布局取 **24 字节**，内核按字节偏移解析，不依赖 `repr(C)` 填充：
  - `ss_sp: u64` @ 偏移 0
  - `ss_flags: u32` @ 偏移 8
  - 偏移 12..16 为 4 字节填充（读入忽略、写出置 0）
  - `ss_size: u64` @ 偏移 16
- 常量（Linux x86-64 数值）：`SS_ONSTACK = 1`、`SS_DISABLE = 2`、`MINSIGSTKSZ = 2048`。
- 语义：
  - **查询**（`ss == 0`）：`old_ss` 非空时写回当前状态并返回 0；`old_ss` 为空时返回 0。禁用时写 `ss_sp=0, ss_size=0, ss_flags=SS_DISABLE`；启用时写 `ss_sp/ss_size`，若调用时当前用户 `rsp` 落在备用栈区间内则 `ss_flags=SS_ONSTACK`，否则 0。
  - **设置启用**（`ss != 0, ss_flags == 0`）：要求 `ss_sp != 0`、`ss_size >= MINSIGSTKSZ`、`ss_sp + ss_size` 不溢出；不满足回 `-1`（`E_INVALID`）。**设置时不检查映射存在/可写**（与 Linux `do_sigaltstack` 同口径：允许先设栈再映射）；若投递时备用栈不可写，按既有「压栈失败 ⇒ `note_dropped()`、frame 原样不动」处理。
  - **设置禁用**（`ss != 0, ss_flags == SS_DISABLE`）：忽略 `ss_sp/ss_size`，清为禁用。其它 flags 值（含输入 `SS_ONSTACK=1` 或未知位）回 `-1`。
  - **当前正跑在备用栈上时**（按当前用户 `rsp` 落在已启用备用栈 `[ss_sp, ss_sp+ss_size)` 判定）：任何修改请求（启用或禁用）回 `-1`；数值上等同 Linux 的 `-EPERM`（Aurora 现有 `E_INVALID = -1` 不新增错误码）。
  - **出错原子性**：先完整校验请求与 `old_ss` 写出；若 `ss != 0` 且 `old_ss != 0`，`old_ss` 用 `copy_to_user` 写 24 字节，写失败回 `-2` 且**不修改**当前配置。请求指针 `ss` 读 24 字节失败回 `-2`。
  - 每次成功调用（含纯查询）递增 `user::sigaltstack_calls()` 计数（新增 `SIGALTSTACK_CALLS` 原子计数并纳入 `clear_counters`）。
- 备用栈配置**按任务**保存在信号表（非进程共享）：
  - 头区扩为 4 个 `cap × AtomicU32`：`pending`@0、`active`@`cap*4`、`mask`@`cap*8`、`alt_flags`@`cap*12`（0=启用，`SS_DISABLE=2`=禁用）；
  - `sig_flags`：`cap × NSIG × AtomicU32` @ `cap*16`（per-signal `sigaction` flags）；
  - `alt_sp` / `alt_size`：各 `cap × AtomicU64` @ `align8(cap*16 + cap*NSIG*4)` 与随后 `cap*8`；
  - `handlers`：`cap × NSIG × AtomicU64` @ 备用栈两数组之后。
  - `cap=2048, NSIG=32` 时总布局为 32,768 + 262,144 + 16,384 + 16,384 + 524,288 = **851,968 B / 208 页**（旧表 548,864 B / 134 页）；`table_bytes(cap)` 仍由同一函数算，`main.rs` 仍按它申请连续页，不新增 `MAX_*`。`clear_task` 必须一并清空 `alt_flags/alt_sp/alt_size` 与 `sig_flags` 行，防止槽复用继承死者的备用栈或 flags。

### 2. `sigaction` flags：只接受 `SA_ONSTACK` 与 `SA_NODEFER`，其余明确拒

- 在 `sched/signal.rs` 定义 Linux x86-64 数值常量：
  - `SA_ONSTACK = 0x0800_0000`
  - `SA_NODEFER = 0x4000_0000`
- `sys_sigaction`（67）的 `rdx` 仍以 64 位传入，但只接受上述两个位的并集；其它位（包括既有负样本 `flags=1`）返回 `E_NOT_SUPPORTED = -15`，不静默丢弃也不假装实现。
- 保留既有 `signal::sigaction(task, signo, handler) -> Option<Handler>` 兼容入口（等价 `flags=0`）；新增 `signal::sigaction_ex(task, signo, handler, flags) -> Option<(Handler, u32)>` 存 handler 并保存该号 flags（`handler == 0` 时 flags 一并清 0），返回旧 `(handler, flags)`；新增 `signal::flags_of(task, signo) -> u32`。`sys_sigaction` 用 `sigaction_ex`，返回值仍是旧 handler（本片不加 `oldact` 指针，保持既有 ABI）。
- `SA_NODEFER` 语义：投递该信号进入 handler 时**不**把当前信号位自动加入 mask；没有该位时，投递时把当前信号位并入 mask（Linux 自动阻塞当前信号）。`sigreturn` 恢复进入 handler 前保存的 mask（handler 内部 `sigmask` 的临时修改在返回时被覆盖，与 Linux `ucontext` 恢复同口径）。
- `SA_ONSTACK` 语义：投递时若备用栈已启用且当前 `frame.rsp` 不在备用栈区间内，则把信号帧压到备用栈顶部；否则走既有普通用户栈路径。

### 3. 信号帧 v2（224 字节）：内嵌嵌套所需的 saved active / saved mask

当前帧是 `TrapFrame`(184 B) + `SIG_MAGIC`(8 B) @ `sp+184`，总 192 B。扩为 **224 字节**（224 = 14×16，保持 `sp` 16 字节对齐与 `rsp` 旧语义），布局固定在用户栈 `sp` 起：

| 偏移 | 大小 | 内容 |
| --- | --- | --- |
| 0..184 | 184 | `TrapFrame`（不变） |
| 184..192 | 8 | `SIG_MAGIC = 0x5149_4746_5241_4D45`（不变，野 rsp 第一道判据） |
| 192..200 | 8 | `SIG_META_MAGIC = 0x5149_4746_4D45_5441`（"QIGFMETA"） |
| 200..208 | 8 | `saved_active`：投递前的 `active_of` 信号号（0=外层无 handler） |
| 208..216 | 8 | `saved_mask`：投递前的 mask（低 32 位有效） |
| 216..224 | 8 | `frame_flags`：bit0 = `SIGFRAME_ON_ALT`（本帧压在备用栈上），其余位必须 0 |

- `deliver` 顺序改为：SIGKILL 优先消费（不变）→ `take_pending` 取最低未屏蔽信号 → 无 handler 走默认动作表（不变）→ 有 handler 时计算目标栈与 `sp` → **先在栈上写完 224 字节帧（失败则 `note_dropped()` 返回 false，不改 mask/active/frame）** → 若 handler 无 `SA_NODEFER` 则 `set_mask(old_mask | bit(signo))` → 改 `frame.rip/rsp/rdi` → `set_active(signo)` → `note_delivered()`。
- **移除** `active_of(task) != 0` 早退：允许在外层 handler 执行期间投递新的未屏蔽信号。嵌套深度不设独立内核栈数组，完全由用户栈/备用栈剩余空间自然限制：每层 224 B；空间不足时按既有「丢信号并计数」返回 false，不杀任务。
- `sys_sigreturn` 读取 224 字节：必须先验 `SIG_MAGIC` 与 `SIG_META_MAGIC`（任一不符回 `E_INVALID`，不恢复）；校验 `saved_active <= NSIG` 且 `frame_flags` 无 bit0 之外的位（否则 `E_INVALID`）；整份恢复 `TrapFrame`（仍不覆盖 `vector/error_code`），然后 `set_active(task, saved_active)`、`set_mask(task, saved_mask as u32)`、`note_returned()`。嵌套时内层 `sigreturn` 恢复到外层 handler 的 active/mask，最外层才回到 0。
- `active_of(task)` 继续表示**当前最内层 active handler 的信号号**（保持既有 A/B/C/E/F/H/L/M 段与 `set_active/clear_task` 语义兼容）；嵌套历史由每个信号帧里的 `saved_active` 链恢复，不扩成按位 active 位图。
- 帧格式只接受 v2（两个魔数都必须在）；旧的 192 字节帧（无 `SIG_META_MAGIC`）被 `sigreturn` 以 `E_INVALID` 拒绝，不做静默按旧尺寸恢复。

### 4. 栈切换规则（`deliver`）

令 `FRAME_TOTAL = 224`、`need = FRAME_TOTAL`：

1. **是否用备用栈**：`flags_of(task, signo) & SA_ONSTACK != 0`、备用栈已启用（`alt_flags != SS_DISABLE` / `alt_size != 0`）、且当前 `frame.rsp` **不在** `[alt_sp, alt_sp+alt_size)` 区间内。任一不成立走普通栈；已在备用栈上再收 `SA_ONSTACK` 信号时，走当前 `rsp` 向下压栈（在备用栈上继续向低地址生长，保留外层帧，不回到备用栈顶覆盖外层 handler）。
2. **备用栈落点**：`top = align_down_16(alt_sp + alt_size)`；要求 `top.checked_sub(need)` 存在且 `sp = top - need >= alt_sp`；否则记 `note_dropped()` 返回 false。`frame_flags` 记 `SIGFRAME_ON_ALT`。
3. **普通栈落点**：沿用既有规则 `sp0 = frame.rsp & !0xF`，要求 `sp0 >= need + 64`，`sp = sp0 - need`；否则 `note_dropped()` 返回 false、frame 不变。`frame_flags` 为 0。
4. 进入 handler 后 `frame.rsp = sp` 指向帧首；`sys_sigaltstack` 查询的 `SS_ONSTACK` 通过「当前 `frame.rsp` 是否落在已启用备用栈区间」计算，不额外维护 per-task onstack 位。

### 5. 失败/清理与计数

- 所有压栈失败路径（普通栈低、备用栈低/溢出、`copy_to_user` 失败）都保持既有口径：信号已被 `take_pending` 消费、`note_dropped()` +1、frame 原样、不影响任务继续运行。
- `clear_task` 除清 pending/active/mask/handlers 外，清 `alt_flags`、`alt_sp`、`alt_size` 与 `sig_flags` 行；任务槽复用时不得继承死者的 `SA_ONSTACK`/`SA_NODEFER` 或备用栈指针。
- 新增 public API 需同步登记 `docs/architecture/module-interfaces.toml` 的 `sched` 模块 `public_api`：`signal::sigaction_ex`、`signal::flags_of`、`signal::altstack_of`、`signal::set_altstack`、`signal::SA_ONSTACK`、`signal::SA_NODEFER`、`signal::SS_ONSTACK`、`signal::SS_DISABLE`、`signal::MINSIGSTKSZ`、`user::sigaltstack_calls`，以及既有 `SYS_SIGALTSTACK` 常量随 `sched` 模块对账。
- 不新增 `unsafe`（信号表复用既有 `dyntable` 视图；`user.rs` 沿用既有 `copy_to_user/copy_from_user`），不新增锁/rank，不新增 `MAX_*`；`sched->memory/time/arch/sync` 环内站点不得增长（新校验只用纯算术与既有 `copy_*`；如实现需要映射检查，先证明不改环内计数）。

## 回归判据与 ktest（`t_signal_roundtrip` 新增 O 段，不增 ktest 行）

在 `kernel/src/ktests/syscall/user.rs` 的 `t_signal_roundtrip` 末尾新增 O 段与 `ok` 日志格（handles/pipe ktest 总行数保持本轮实测值，不新增 `ktest!`）：

- **O1 `sigaltstack` ABI 与错误格**：初始查询返回 `SS_DISABLE`、`sp=0/size=0` 且计数 +1；设置 1 页备用栈后 `altstack_of` 生效；`flags=SS_ONSTACK(1)`、未知 flags、`size=2047`、`sp=0`、`sp+size` 溢出、坏 `ss`/坏 `old_ss` 指针分别回 `-1/-2`，且坏 `old_ss` 失败时配置不被修改；关闭后查询回 `SS_DISABLE`。
- **O2 `sigaction` flags**：`SA_ONSTACK` / `SA_NODEFER` 可注册并被 `flags_of` 读回；未知位（含 `flags=1`）仍回 `-15`；`handler=0` 清 flags；`SIGKILL/SIGSTOP` 仍拒绝。
- **O3 备用栈切换与 on-stack 语义**：注册 `SA_ONSTACK` handler，普通栈上投递后 `f.rsp` 落在备用栈 `[alt_sp, alt_sp+alt_size)` 内、`f.rip/rdi` 正确；handler 运行中查询 `sigaltstack` 返回 `SS_ONSTACK`，尝试禁用/改写备用栈回 `-1`；`sigreturn` 恢复原 `rsp/rip/active/mask`。
- **O4 嵌套 active/mask 链**：普通栈上投递 11 号（外层）后 active=11、mask 自动含 bit11；在外层 handler 中 `raise(10)`（`SA_ONSTACK`）并 `deliver`，应嵌套成功、active=10、mask=bit11|bit10、内层帧在备用栈；内层 `sigreturn` 后恢复外层 `rip/rsp`、active=11、mask 回到 bit11（证明 saved_mask/saved_active 生效）；外层 `sigreturn` 回到 0 与初始 mask/rsp/rip。
- **O5 禁用备用栈后的回归与清理**：离开备用栈后 `SS_DISABLE` 成功；再投递 `SA_ONSTACK` 信号应走普通栈（`f.rsp` 小于原普通栈顶且不在备用栈）；`clear_task` 后 flags/altstack/active/mask 全清。
- **O6 v2 帧负样本**：已映射页上构造旧 192 B 帧（无 `SIG_META_MAGIC`）、错元数据魔数、`saved_active > NSIG`、`saved_mask` 高 32 位非零、`frame_flags` 非法位，逐一调用 `sigreturn` 必须回 `E_INVALID`，frame/active/mask 不变且 `sigreturn` 计数不涨。
- 既有 A/B/C/E/F/H/I/J/K/L/M/N 段判据保持全绿：`active_of` 仍返回当前最内层信号号，`E` 段 `flags=1` 仍回 `-15`，`F` 段屏蔽字/解除路径不变，`H` 段动态表边界仍成立。
- 最终源码变异（四条，详见下方验收）：M1 把 `deliver` 的备用栈选择改回恒走普通栈 ⇒ O3/O4 备用栈断言红；M2 `sigreturn` 不恢复 `saved_active`（改回 `set_active(0)`）⇒ O4 内层返回 active=11 失败；M3 投递自动屏蔽条件取反 ⇒ 备用栈/嵌套/NODEFER/回退断言红；M4 去掉 `sigaltstack` 的 on-stack 拒绝守卫 ⇒ O3 on-stack 拒绝与 O5 回退断言红。

## 备选方案

1. **用内核固定嵌套栈数组（每任务 `MAX_DEPTH × ...`）**：不选。需要新增容量常量与 `capacity-baseline.toml` 登记、增加信号表/内核内存面，且仍要处理溢出；帧内嵌元数据只用用户栈，内核面零新增分配。
2. **把 `saved_mask/active` 放内核 `Task` 或全局栈表**：不选。`Task` 有 6 处字面量构造，且内核状态要跟 `sigreturn` 同步清理；帧内嵌与 Linux `ucontext` 同思路，天然随嵌套层恢复，失败路径也不留内核残留。
3. **仍保留 `active_of != 0` 早退，只实现 `sigaltstack`**：不选。用户明确要求「信号嵌套 / sigaltstack」整片，且不嵌套时备用栈只能用于第一层信号，无法证明嵌套栈切换；两件事共用同一份帧元数据与投递路径，分两片只会重复改帧格式。
4. **支持完整 Linux `SA_RESTORER` + `rt_sigframe/ucontext/siginfo` 信号帧**：不选。本片不提供 `siginfo_t`、`ucontext_t`、信号 trampoline；全量 ABI 会把 Core 文件/siginfo 余项一起拖进来。本片先做自洽的 v2 帧（`SIG_MAGIC` + `SIG_META_MAGIC`），不兼容旧 192 B 帧已如实说明。
5. **`sigaction` 仍只收 flags=0，备用栈由「只要配置了就自动用」**：不选。没有 `SA_ONSTACK` 就无法按信号选择栈，和 Linux 语义偏离，也会让普通 handler 在无预期时跑到备用栈；明确接受两个 flag 位、其余回 `-15` 才是「不假装支持」。
6. **把新 syscall 放 78/79**：不选。ADR-263 明确要求 78/79 保持空闲，避免与已裁撤的 futex 号混淆；100 在 99 负样本之后且不预留大段。

## 影响

- **代码**：修改 `kernel/src/sched/signal.rs`（表布局扩 4 个 u32 头 + `sig_flags` + `alt_sp/alt_size`，`sigaction_ex/flags_of/altstack_of/set_altstack`，flags/alt 常量，`clear_task` 清理）、`kernel/src/sched/user.rs`（`SYS_SIGALTSTACK=100`、`sys_sigaltstack`、`sys_sigaction` flags 校验、`deliver` 去嵌套早退+v2 帧+备用栈选择+自动屏蔽、`sys_sigreturn` v2 校验与 active/mask 恢复、`SIGALTSTACK_CALLS`）、`kernel/src/ktests/syscall/user.rs`（O 段；备用栈页映射与释放）、`docs/architecture/module-interfaces.toml`（新 public API 登记）、`docs/adr/INDEX.md`、`tools/syzkaller/aurora_numbers.txt`（新号）。
- **ABI**：新增 `SYS_SIGALTSTACK=100` 与 24 字节 `stack_t`；`sigaction` 的 `flags` 从只收 0 扩为接受 `SA_ONSTACK|SA_NODEFER`；信号帧从 192 B 变 224 B（双魔数）；`active_of` 语义保持当前最内层信号号；`how=0` 语义、错误码表不新增错误码（`sigaltstack` 复用 `-1/-2`）。`ABI_MINOR`/特性位本片不单独递增（如门禁另有要求按实测裁决）。
- **行为**： handler 内可嵌套投递未屏蔽信号；嵌套/单层 handler 自动屏蔽当前信号（有 `SA_NODEFER` 除外），`sigreturn` 恢复进入 handler 前的 mask/active；`SA_ONSTACK` 信号在备用栈上压帧；`clear_task` 清空备用栈与 flags；压栈失败仍是丢信号+计数、任务继续。
- **门禁/基线**：`signal: 动态表` 引导日志变为 `槽=2048 字节=851968 页=208`；`check-module-interfaces` 需登记新 pub 符号（违反则红）；`check-syscall-abi-arms` 需 100 号有臂；`check-interface-change` 因同轮有 ADR 满足；`check-assembly-fresh`/`check-doc-numbers`/`check-syzkaller-desc` 按实测刷新；不新增锁/rank/unsafe，`sched->memory` 等环内边站点不增长；ADR 索引 +1。
- **文档**：本 ADR 实施后补实测证据与状态；ADR-858/177/GAP/ABI/手册/BACKLOG/INDEX 同步；阶段 C 仍余 Core、`SIGCHLD` siginfo/子 pid/退出码、多线程父进程精确选择、18/29 约 3 秒兜底与真实进程组作业控制。

## 验收与证据（2026-12-27 实测）

- **最终源码**：`kernel/src/sched/signal.rs` sha256 `e5273d761bceed9be75b71c4aa616004f535dd164c71dcbe03d0b03215ad9d8b`；`kernel/src/sched/user.rs` `99e6afe371fd88f7a38f1e4f35dc79d215d3bfe714aeb4585457d7a1d4a48e86`；`kernel/src/ktests/syscall/user.rs` `e7f8b76fde3d3a7e16ecc678d0166ce1d0a94afbabfba827b49d604b3d087e8d`。
- **登记/清单**：`docs/architecture/module-interfaces.toml` 的 `sched` public_api 登记 9 个 `signal::*` 新符号（`SA_ONSTACK/SA_NODEFER/SS_ONSTACK/SS_DISABLE/MINSIGSTKSZ/sigaction_ex/flags_of/altstack_of/set_altstack`）与 `user::sigaltstack_calls`；`tools/syzkaller/aurora_numbers.txt` 重生成（`user.rs` 哈希刷新，96→97 条，新增 `SYS_SIGALTSTACK 100`）；`docs/design/AUI方案-图形栈与界面框架详细文档-整理稿.md` 的 syscall 总数 96→97；不新增锁/rank/unsafe，`sched->memory=265`、`sched->time=29`、`sched->arch=553`、`sched->sync=34` 不变（新 `sys_sigaltstack` 改为接 `(rdi,rsi,rsp)` 标量，避免 `sched->arch` 站点增加 3）。
- **默认档构建**：`python tools/aurora.py build` rc=0、零警告，内核 **26,065,536 字节**（`build/build-877-default-final.log`）。
- **handles 档最终正样本**：`python tools/aurora.py run --features handles --timeout 90` → **PASS(33)**，ELF sha256 `92ceea9eba2a0fed85bbbb3c8c64d5781ce77d86a462e4b3268771483c88943a`、**33,283,720 字节**，耗时 21.9s，`ktests: total=173 passed=173 failed=0 table_invalid=false`（`build/run-877-handles-final.log`，串口 `build/run-092.log`）：`signal: ... M(9号位=true handler活=true 终止=true 不投递=true) N(停止待处理=true 继续清=true 真停=true 真续=true) O(ABI=true flags=true 备用栈=true 嵌套=true NODEFER=true 关闭回退=true 帧拒=true) ⇒ true`。
- **pipe 档最终正样本**：`python tools/aurora.py run --features pipe --timeout 90` → **PASS(33)**，ELF sha256 `1f0df7361e7e510b71a804952f2d2e1e43d0b205a4319e803ec5d8235a562836`、**33,622,448 字节**，耗时 22.6s，`ktests: total=177 passed=177 failed=0 table_invalid=false`，O 六格（含 `帧拒=true`）全 true（`build/run-877-pipe-final.log`，串口 `build/run-093.log`）。
- **最终源码变异 M1（`deliver` 备用栈选择附加恒假条件 `alt_size == 0`）**：ELF `72e2cd1c134cf9567e3e1ac71fe8806926a937680ceaf9380d9a6b34b0f4a708`、33,282,440 字节、耗时 21.6s，`FAIL(35)`、`ktests 172/173`，O 段 `备用栈=false 嵌套=false 关闭回退=false`（`build/run-877-m1-alt-select.log` / 串口 `build/run-086.log`）。
- **最终源码变异 M2（`sys_sigreturn` 不恢复 `saved_active`，改 `set_active(task, 0)`）**：ELF `3e11f95e9c4805ab87cc3ff9e0c399e3e8b47e5db572e5ae7972b969540c2ab5`、33,283,720 字节、耗时 21.6s，`FAIL(35)`、`ktests 172/173`，O 段仅 `嵌套=false`（`build/run-877-m2-active-restore.log` / 串口 `build/run-087.log`）。
- **最终源码变异 M3（`deliver` 自动屏蔽条件由 `SA_NODEFER == 0` 取反为 `!= 0`）**：ELF `b327f26c5e04e2e85829fa683704b1bea4d1a914d46ba4a7eab2003de8a570bf`、33,283,584 字节、耗时 21.6s，`FAIL(35)`、`ktests 172/173`，O 段 `备用栈=false 嵌套=false NODEFER=false 关闭回退=false`（`build/run-877-m3-auto-mask.log` / 串口 `build/run-088.log`）。
- **最终源码变异 M4（`sys_sigaltstack` on-stack 守卫改 `if false && on_alt`）**：ELF `110eadbbf95423bc6b1b9032456419b70da08d3f2635be55a6caf63bb3827d27`、33,283,672 字节、耗时 21.9s，`FAIL(35)`、`ktests 172/173`，O 段 `备用栈=false 嵌套=false 关闭回退=false`（`build/run-877-m4-onstack-guard.log` / 串口 `build/run-089.log`）。
- **还原复绿**：四条变异逐字节从 `build/877-bak/user.rs` 还原（sha256 回到 `99e6afe371fd88f7…`）；首次还原后未刷新 mtime，`aurora.py run --features handles` 误复用 M4 的 ELF `110eadbbf954…` 得 FAIL(35)，刷新 `sched/user.rs` mtime 重编后 handles/pipe 均 PASS(33) 且 ELF 为最终哈希（`build/run-877-handles-final.log` / 串口 `build/run-092.log`；`build/run-877-pipe-final.log` / 串口 `build/run-093.log`）。
- **开发过程抓到的实现缺陷与修正**：① `clear_task` 误把 `layout_offsets` 第二项（`alt_sp_off`）当 `sig_flags` 偏移，导致 O5 `clear_task` 后 `flags_of(task,10)` 仍残留 `SA_ONSTACK`；改用第一项 `headers`（`sig_flags` 起点）后 O5 绿；② 初版 ktest 把备用栈页映射在 `stack_va + PAGE`，与普通栈顶 `basis_rsp = stack_va + PAGE` 区间起点重合，被 `on_alt` 判定命中导致 O3 连续失败；改为 `stack_va + 2*PAGE` 留出一页间隔；③ O2 未知 flags 拒绝不增 `sigaction_calls`，计数期望由 `+5` 修正为 `+4`。
- **静态门禁**：`python tools/aurora.py check` → **56/56、退出 0**（`build/check-877-final.log`；`check-module-interfaces`、`check-syzkaller-desc`、`check-interface-change`、`check-doc-counts`、`check-assembly-fresh` 均绿）。

## 未决与未验证

1. **不做完整 Linux `sigaction`/`siginfo_t`/`ucontext_t`**：`sigaction` 仍只返回旧 handler、无 `oldact` 结构；信号 handler 仍只收 `rdi=signo`，不传 `siginfo`/`ucontext`；`SA_RESTART` 等其它 flags 明确回 `-15`。
2. **`MINSIGSTKSZ` 固定 2048**：不做 glibc 的动态 `sysconf(_SC_MINSIGSTKSZ)` 查询；备用栈上限不设独立常量，但 `ss_sp+ss_size` 溢出与设置时大小下限受检。
3. **`sigaltstack` 是任务粒度**：按任务槽保存，不随线程组共享；用户态 `clone`/线程语义未定义（与当前按任务信号语义一致，未做线程组对齐）。
4. **不检查备用栈映射**：设置时只校验形状/大小/溢出，不验证可写；投递到不可写备用栈时按既有压栈失败丢信号并计数，不杀任务；`mprotect`/`munmap` 与投递竞争未做专门用户态测试。
5. **嵌套深度与真实 ring3**：嵌套深度只受用户栈/备用栈空间限制，无 soft limit；O 段与既有 C1–C7 一样用合成 `TrapFrame` 与内核映射页验证，未经过真实 ring3 异常出口/真实 ELF 信号 handler；真实 `iretq` 嵌套、信号并发、多核压力未验证。
6. **Core 文件与阶段 C 其余余项未做**：`Action::Core` 仍只终止不写 core；`SIGCHLD` 无 siginfo/子 pid/退出码、多线程父进程目标线程近似选择、18/29 约 3 秒超时兜底仍保留给无法返回 ring3 的异常路径。
7. **工程状态**：本片在隔离 worktree `H:\aurora-os-c1` 实施；AOCI MCP 在本会话不可用，仓库认知索引未更新。