# ADR-177：syscall 号段 64–71 的裁决与 ADR-118 号位勘误

状态：**已采纳**（2026-11-21，使用者裁决「直接加新号，上一步的也一起加了」；实现分四片落地，本文关于新行为的句子均为推断）

关联：ADR-165 决策 4（48–63 预留，64+ 重新裁决）、ADR-118（创建/删除/截断号段）、
ADR-106（号段与错误码扩展）、ADR-132（27/28 被进程观测占走）、ADR-135（30）、ADR-143（33/34/35）、
ADR-063（页帧引用计数，COW 的前提）、ADR-067（demand-zero）、ADR-176（E_NOSYS）

> 写作纪律：已采纳 ADR 与有测试证据的事实优先于本文的目标设计；发现冲突先记差异，
> 不要为了让文档一致去改已经验证的结论。每条结论标「实测」或「推断」。

## 背景

### 1. 为什么要开 64+

**实测（源码为证）**：1..47 连续占满（2 号是算术探针、**不是空洞**），48–63 已被 ADR-165 一次预留：

    48-55  socket 族（8 个，今天全是 E_NOSYS 空壳，ADR-176）
    56-59  输入事件族（4 个，同上）
    60-61  音频族（2 个，同上）
    62-63  保留（SYS_RESERVED_FIRST/LAST，**不分配**）

ADR-165 决策 4 明写：「**64 及以上**：超出预留段时**重新裁决**，不自动延续。」
本文就是那次裁决。

**下一轮要落地的三族共需 8 个号**：内存映射族 3 个（mmap/munmap/mprotect）、
信号族 3 个（sigaction/sigreturn/sigmask）、文件族 2 个（create/unlink）。
62/63 只有 2 个且源码注释明写「定义了就等于暗示『已经想好给谁』」——征用它们等于
把「留给下一个未预见的族」这句话作废，所以**不动 62/63**。

### 2. ADR-118 的号位已经不可用（勘误）

**实测（2026-11-21 逐条比对源码）**：ADR-118（采纳于 2026-11-18）给
`create`/`unlink`/`truncate` 分配的号，**全部已被实现且上线**：

| 号 | ADR-118 想给它 | 代码实际是 | 出处 |
|---|---|---|---|
| 30 | `truncate(h, new_len)` | **`SYS_LOG_READ`** | ADR-135（2026-11-18） |
| 34 | `create(path) -> handle` | **`SYS_NET_RECV`** | ADR-143（2026-11-18） |
| 35 | `unlink(path)` | **`SYS_NET_INFO`** | ADR-143（2026-11-18） |

**成因（推断，但有强证据）**：ADR-118、ADR-135、ADR-136、ADR-137、ADR-143 **全部是
2026-11-18 同一天写的**，而 ADR-118 引用的是 ADR-106（2026-11-15）的号段**建议表**，
那张表在当时就已经过时——ADR-132（2026-11-17）已经把 27/28 批给进程观测，ADR-118 自己
在「勘误记录」里承认了这一点，但**只勘了 27/28，没勘 30/34/35**。

**这不是笔误，是同日多 ADR 的号位竞态。** 修法只能是换号：
`SYS_NET_SEND`(33) 是判定表第 32/33 行帧对账用的（ADR-143），动它等于炸掉已上线的网络路径。

### 3. COW 需要 mmap 才不是空转

**实测**：`fork` 在 `kernel/src` 命中 **0**；完整化方案 D1 明确建议 capability-native
「**不要 fork**」。也就是说今天**没有任何东西会触发 COW**。

COW 是 `fork` 的实现技术，不是目的。若在没有 `fork` 的情况下单独落 COW，
它就是一个**没有真实调用者**的机制（违反 AGENTS.md 硬约束 2），而且会让下一次盘点
把它算成「已完成」，实际没有任何程序因此能跑。

**`mmap` 是 COW 的第一个真实消费者**：匿名映射 + `mprotect` 只读 + 写入触发复制，
这条链自己就能证 COW 是活的，不需要 `fork` 存在。所以号段里**内存族必须排在信号族之前**。

## 决策

### 1. 号段 64–71，按族分段，族内不跳号

| 号 | 名字 | 族 | 语义（寄存器约定见实现时的 ABI 文档） |
|---|---|---|---|
| 64 | `SYS_MMAP` | 内存 | `rdi`=VMO 句柄或 0（匿名）、`rsi`=长度、`rdx`=flags、`r10`=建议 VA → 返回 VA |
| 65 | `SYS_MUNMAP` | 内存 | `rdi`=VA、`rsi`=长度 → 0 |
| 66 | `SYS_MPROTECT` | 内存 | `rdi`=VA、`rsi`=长度、`rdx`=新 flags → 0 |
| 67 | `SYS_SIGACTION` | 信号 | `rdi`=signo、`rsi`=handler、`rdx`=flags → 旧 handler |
| 68 | `SYS_SIGRETURN` | 信号 | 无参数 → 从信号帧返回 |
| 69 | `SYS_SIGMASK` | 信号 | `rdi`=how、`rsi`=掩码 → 旧掩码 |
| 70 | `SYS_FS_CREATE` | 文件 | `rdi`=路径、`rsi`=路径长、`rdx`=flags → 句柄 |
| 71 | `SYS_FS_UNLINK` | 文件 | `rdi`=路径、`rsi`=路径长 → 0 |

**族内顺序固定**（上表顺序就是号序），**不许跳号**——跳号会让「下一个可用号」
又变成需要查表的问题（ADR-165 同一条规则）。

**72 及以上**：超出本段时**重新裁决**，不自动延续。

### 2. ADR-118 号位勘误（不改 ADR-118 正文，只加补记）

`create`/`unlink` 的号从 ADR-118 的 34/35 **改到 70/71**。
ADR-118 的正文保留原样（它是历史记录），由本文承担勘误责任；
ADR-118 会加一条指向本文的补记。

**`truncate` 不在本段**：它要改 `write_at` 的「只覆盖已有区间」语义，
风险高于 `create`/`unlink`，留到下一轮单独裁决。

### 3. 与 48–63 的关系

- 48–61 今天全是 `E_NOSYS` 空壳（ADR-176），**本文不动它们**；
- 62/63 保持「保留，不分配」；
- **socket 族（48–55）与文件族（70/71）不是同一件事**：前者有连接状态，
  后者是路径型文件操作。ADR-165 已经为这两族分过前缀，本文沿用。

### 4. 错误码：本段不新增

三族用到的错误码全部已存在：`E_INVALID`(-1)、`E_FAULT`(-2)、`E_DENIED`(-4)、
`E_BAD_HANDLE`(-5)、`E_EXHAUSTED`(-6)、`E_IO`(-7)、`E_NOT_FOUND`(-8)、
`E_NOT_SUPPORTED`(-15)、`E_NOSYS`(-18)。

ADR-118 提议的 `-16 EBUSY` / `-17 EEXIST` **本文不启用**：今天没有真实分支会返回它们，
预先编号只有两种下场——真做的时候撞上已占用的数字，或者留下一堆「看起来公开过却没人走过」的码
（ADR-106 的原话）。`create` 打到已存在的名字上，**先用 `E_NOT_SUPPORTED`(-15) 还是
`E_INVALID`(-1)** 由实现切片裁决，届时若确需 `EEXIST` 再单独开号。

## 备选方案

| 方案 | 不选它的理由 |
|---|---|
| 征用 62/63 给 `create`/`unlink` | 源码注释明写「保留，不分配，留给下一个未预见的族」；征用等于把这句话作废，且只够 2 个号，内存族与信号族仍然没号 |
| 复用 48–61 的 `E_NOSYS` 空壳号 | 那 14 个号已经按族分配（socket/输入/音频），语义已定。往里塞 mmap 等于两族合并，正是 ADR-165 命名改过一次要避免的形状 |
| 按 ADR-118 用 34/35 | 已实测与 `SYS_NET_RECV`/`SYS_NET_INFO` 撞车且已上线，改号等于破坏兼容 |
| 一次开到 127 | 号段是 ABI 承诺，预留太宽会锁死未来布局（ADR-165 的原话） |
| 先做 COW 不开号 | COW 没有消费者，会变成一个没人用的机制（AGENTS.md 硬约束 2） |

## 影响

**正面**：

- 内存族、信号族、文件族三族各有号，下一轮可以独立推进；
- COW 有了 `mmap` 这个真实消费者，不再是为做而做；
- ADR-118 的号位竞态被显式记录，不会再有第四份 ADR 引用那张过时的表。

**负面 / 代价**：

- 64–71 一旦写进 ABI 文档就是承诺，**改号等于破坏兼容**；
- 8 个号要在四片实现里逐个落地，每片都要配 ktest、负样本、判定表行（ADR-106 §1 的四件事）；
- ADR-118 的 34/35 作废，已按那份 ADR 写过代码或文档的地方要跟着改（实测：**没有**
  任何代码用了 34/35 做 create/unlink，所以实际影响为 0）。

## 验收与负样本

| 变更 | 判据 | 负样本（变异证红） |
|---|---|---|
| 号段不撞车 | `check-syscall-abi-arms` 规则 3（ADR-176）：每个声明的 `SYS_X` 有臂 | 把 64 的臂删掉 ⇒ 门禁红 |
| 号段唯一 | 新门禁或 ktest：64–71 的号值两两不同、且不与 1–63 重合 | 把 65 也写成 64 ⇒ 必须红 |
| 未实现的号必须回 -18 | 各族的 ktest 打一次，断言 `E_NOSYS` 且 `nosys_nr` 涨 | 去掉某条臂 ⇒ 落到 `_` 回 -1 ⇒ 红 |
| COW 有消费者 | `mmap` + `mprotect` 只读 + 写入触发复制，读回原值不变、新值可见 | 去掉 COW 分支 ⇒ 写入失败或原页被改 ⇒ 红 |

**第二台仪器**：COW 的「原值不变」必须由宿主机侧独立读回（用户在 ring3 写、内核侧
用物理地址读同一帧），不能只靠内核自己报。

## 迁移与回滚

- **纯增量**：不改任何已实现号的语义，64–71 是全新号。
- **回滚**：移除 64–71 的常量与臂即可，已发出的新号回落到 `_` 回 -1（与 ADR-176 之前同形）。
- **ADR-118 的 34/35 作废不可回滚**：本文一旦采纳，34/35 永远属于 `SYS_NET_RECV`/`SYS_NET_INFO`。

## 未决

1. `create` 打到已存在名字上返回什么（-15 还是新开 `EEXIST`）——实现切片裁决。
2. `mmap` 的 flags 位定义（是否沿用 14 号的 bit0 可写 / bit1 可执行）——实现切片定。
3. `sigreturn` 的信号帧布局（用户态栈上还是内核中转页）——信号切片定。
4. `truncate` 的号与语义——下一轮单独裁决。
5. 64–71 的 ABI 文档登记（`docs/design/user-abi-capability.md` §4.1、手册 §10.2）
   随各实现切片落地，不在本文一次性写死。

---

## 补记一（2026-11-21）：64–66 与 70–71 的实现落地

### 64/65/66 内存映射族（切片 2b）

复用 ADR-067 的惰性区间，**不引入新机制**：`mmap` 用 `lazy_new` 发 VA，缺页时 `demand_zero_try` 补页。
新增四个公开入口：`lazy_find` / `lazy_free_at` / `lazy_protect` / `lazy_leaf_writable`。

**决策细化（本文未写死的三点，实现时定了）**：

1. `mmap` 超 `MAX_LAZY_PAGES`(16) 回 **`-6 EEXHAUSTED` 而不是 `-1`**——
   调用方看到 -1 会去查自己的长度，而真相是这张表就这么大。
2. `mmap` 收非 0 建议 VA 回 **`-15 ENOTSUP`**，不静默忽略（同 14 号「要么原样拿到、要么明确拒绝」）。
3. `mprotect` **只改已填充页**，返回改到的页数。映射两页但只填了一页时返回 1 而不是 2——
   返回 2 意味着它假装改了不存在的页。

**`mprotect` 是 COW 的第一个真实消费者**：降权后写入会落进 `cow_try`，
引用计数为 1 时原地恢复可写、不分配新帧。

### 70/71 文件族（切片 2c）

**决策细化（本文决策 2 说「`create` 打到已存在名字上返回什么由实现切片裁决」，现裁决如下）**：

1. **返回 0，不返回句柄**。ADR-118 原意是「返回带 RIGHT_READ|RIGHT_WRITE 的句柄」，
   但调用方下一步必然是 `open`，给它句柄等于让它多占一格**全局 16 格表**却不用它
   （AGENTS.md 已把那 16 格列为脆性）。少一个句柄，少一处泄漏可能。
2. **不启用 `-16 EBUSY` / `-17 EEXIST`**（本文决策 4 的原话）。今天：
   重名 ⇒ `-1`；名字不合 8.3 ⇒ `-1`；目录满 ⇒ `-6`；卷满 ⇒ `-6`；只读卷 ⇒ `-15`。
   实测**没有任何真实分支**需要 EBUSY/EEXIST 才能表达，预先编号只会留下没人走过的码。
3. **只建空文件**（size 0、first_cluster 0）。FAT32 允许这个形状，多分配一簇就是泄漏。
   扩展（写越 EOF 分配簇）仍属「另一刀」，与 ADR-118 原文一致。
4. **`unlink` 只删文件不删目录**，且不校验打开中的句柄（句柄层在 `capability`，
   `vfs_ro` 看不到它）。`-16 EBUSY` 那条语义要等句柄层给出查询入口。

### 实测读数

    mmap族: 拒绝格(0长/超限/可执行/建议VA 四格全 true) A/B/C 全 true ⇒ true
    fs族:   A建=true B重名拒=true C空文件(size=0 簇=0) D删=true E已消失=true F删不存在=true G长名拒=true ⇒ true

`check` 19/19；`ktests`（fs-rw 档）111/111 PASS(33)。

### 顺带落地的两个实现约束

1. **`fat_set_disk` 两份 FAT 都写**。只改一份，另一份就是坏的——某些工具与 Windows 的
   chkdsk 读第二份，本仓的宿主机对账（`fat32_host_volume`）也读它。
   FAT32 写项时**只改低 28 位**（高 4 位是保留位），否则两份 FAT 会在保留位上分叉。
2. **`unlink` 目录项先落盘、再放簇链**。反过来的话中途掉电会留下「指向已释放簇的目录项」，
   那是比泄漏更糟的形状——读它会读到别人的数据。

### 仍未做

- 67–69 信号族（`sigaction`/`sigreturn`/`sigmask`）全部未做
- `truncate`、`mkdir`、`rename`、长名创建、扩展、FSInfo 计数
- 判定表整链未跑
- 没有宿主机侧第二台仪器
### 67/68/69 信号族（切片 2d）

**这一刀改了 `trap.rs` 的返回路径**，所以单独记一节。

#### 状态放哪：独立表，不放 `Task`

`Task` 有 6 处字面量（`EMPTY_TASK` + 5 处 spawn 路径），加字段要全改；
而信号是「一任务一位图 + 一张 handler 表」这种按任务索引的形状，
与 `EXIT_CODES: [AtomicU32; MAX_TASKS_TOTAL]` 同一手法。
独立成表还带来一个好处：`terminate_task` 只需清一格（`signal::clear_task`），不用碰 `Task` 构造。

#### 投递点的三个位置约束（每一个都是必须的）

1. 在 `Action::Resume` **之后** —— Exit/Kill 的任务不该再收到信号；
2. 在 `preempt_point` **之前** —— 投递会改 `frame.rip/rsp`，而 `preempt_point` 把这个 frame
   当续跑点存下来。**反过来（先存再改）会让被换出的任务按旧 rip 恢复，信号等于没投递，
   而且没有任何东西会红**；
3. 只在 ring3 —— 内核任务没有信号。

#### 信号帧与魔数

用户栈上压「整份 `TrapFrame`（184 字节）+ 魔数 `0x5149474652414D45`」，魔数在**最高地址**。

**为什么必须有魔数**：`sigreturn` 要从用户给的 rsp 读回一份 184 字节的上下文，而用户可以把 rsp
指到任何地方。魔数让「这看起来像一份信号帧」变成一个**可判**的事。没有它，一个野 rsp 会让内核
按垃圾值 `iretq`——那是把用户态的错误变成内核的任意跳转。

#### `sigreturn` 不覆盖的两个字段

`vector` / `error_code` **不恢复**：那是「这次陷进内核的原因」，由硬件决定；
用户给的副本里这两个字段可能是上次的值。

#### 今天**不做**的（如实写）

- **信号嵌套**：`active != 0` 时不投递。嵌套要在栈上叠多份帧，今天没有调用方需要；
- **`SIGKILL`/`SIGSTOP` 不可捕获**：kill 走 18/29 号的直接杀路径，**不经过信号**。
  把 kill 改成发信号要改已采纳 ADR 的语义，属于另一刀；
- **`EINTR`**：阻塞等待（17/19 号）不看信号，所以没有「被打断」的语义；
- **信号屏蔽字只存不用**：`sigmask` 记下来并返回旧值，但投递路径不查它。
  这一点在 ABI 文档里明写，不假装它生效。

#### 实测读数

    signal: A注册=true 旧值=true B投递=true 跳转=true 计数=true C恢复=true
            D野rsp拒=true rip未动=true E(0号=true flags=true mask=true) ⇒ true

**`C恢复=true` 是全部价值所在**：只证 B 等于证了「跳得出去」，没证「回得来」。
回不来就是比没有信号更糟——那是一个只能进不能出的陷阱。

`ktests`（handles 档）99/99 PASS(33)；`check` 19/19。

### 补记（2026-12-26，ADR-858）

「信号屏蔽字只存不用」已不再成立：ADR-858 首片把屏蔽字接入投递路径——
`signal::take_pending` 只在未被 `sigmask` 屏蔽的待处理位里取最低位（`SIGKILL`/`SIGSTOP` 位按 Linux 口径
不看屏蔽字）；被屏蔽的信号留在 `pending`，解除屏蔽后的下一次投递再取，不是丢弃。
`how` 仍只收 0；`EINTR`、默认动作、嵌套、kill 走信号仍未做（另立 ADR，见 ADR-858 未决 4）。
判据是 `t_signal_roundtrip` 的 F/G 两格（`build/run-275421.log`，handles 档 173/173 PASS(33)；
变异 `build/run-275420.log` 让 F 格「挡住」变红）。

### 补记（2026-12-27，ADR-869，阶段 C 第一片）

ADR-869 修订本 ADR 中「无 handler 直接丢弃」「`SIGKILL`/`SIGSTOP` 不可捕获只在文档」「默认动作未做」三条：
`sched/sigdefault.rs` 提供 Linux x86-64 1..=32 默认动作表；`sigaction`/`handler_of` 对 9/19 拒绝或恒 0；
`raise` 对无 handler 信号按表分流（Ignore 立即消费计 `IGNORED`、Stop/Continue 丢弃计 `DROPPED`、
Terminate/Core 置 pending），`deliver` 在 ring3 返回点按 `128+signo` 终止任务并计 `DEFAULT_TERMINATED`；
断管写统一 `raise(13)` 后返回 `E_PIPE`；任务槽在 spawn 复用、`terminate_task` 置 Free 前与 `reap` 回收置 Free 前清信号状态。
**仍不做**：18/29 `kill` 走信号、`EINTR`、`SIGCHLD`/wait、信号嵌套、`sigaltstack`、真实作业控制
（SIGSTOP/SIGCONT 仅分类后丢弃）、Core 文件。判据是 `t_signal_roundtrip` 的 G/I/J 三格（handles 档
173/173 PASS(33)，`build/run-869-after2.log` / 串口 `build/run-013.log`，`J(槽清=true 回收清=true 默认终止=true)`；
四条内核变异 `build/run-008.log`/`run-010.log`/`run-011.log`/`run-012.log` 均 FAIL(35)），详见 ADR-869。

### 补记（2026-12-27，ADR-870，阶段 C 第二片）

18/29 `kill` 不再走直接杀路径：对 `is_user` 任务统一 `signal::raise(9)` 并唤醒阻塞目标（`sched::wake_blocked_task`；`signal::kill_pending` + `block_current` 拒二次入睡），目标在 ring3 返回点由 ADR-869 默认动作按 `128+9=137` 终止；`kill_process_threads` 等待到 `Free`/槽换住户保持 18 号「真收掉线程数」ABI，无 ring3 返回点的内部内核线程仍同步 `terminate_task_if(gi,id)`（带快照 id 防 ABA）。**仍不做**：`EINTR`、`SIGCHLD`/wait、真实作业控制（SIGSTOP/SIGCONT 仅分类后丢弃）、信号嵌套/`sigaltstack`、Core 文件；handler-active 时 SIGKILL 走 3 秒超时兜底（退出码 1）未实现。判据是 `t_proc_kill` ⑥ 与 `t_signal_roundtrip` G 段 `阻塞拒=true`（handles 档 173/173 PASS(33)、ELF `0ec40d24…`，`build/run-870-final3.log` / 串口 `build/run-026.log`；三条最终源码变异均 FAIL(35)），详见 ADR-870。

### 补记（2026-12-27，ADR-872，阶段 C 第三片）

`EINTR` 与普通信号唤醒阻塞等待已由 ADR-872 C3 落地：`signal::interrupt_pending` 按 `mask & !UNBLOCKABLE` 判可投递 pending，`raise` 对任意可投递信号调 `sched::wake_blocked_task`；`sync::WaitError/WaitOutcome::Interrupted` 与 `WaitOps::interrupted` 让 `wait_while`/`wait_while_until` 返回 `Interrupted`（优先级 Condition > Interrupted > TimedOut），`block_current` 用同一判据拒睡；ABI 末尾追加 `AbiError::Interrupted=19`（`E_INTR=u64::MAX-18`，不复用 `Denied` 的 -4），`EVENT_WAIT`/pipe 阻塞读写/17/19 进程等待接入。判据是 `t_signal_roundtrip` K 段与 `t_wait_timeout` 场景 3/4（handles 173/173 PASS(33)、pipe 177/177 PASS(33)，四条最终源码变异均 FAIL(35)，`check` 56/56），详见 ADR-872。**仍不做**：`SIGCHLD`/wait、真实作业控制、信号嵌套/`sigaltstack`、Core 文件、handler-active SIGKILL；`sys_event_wait` 有限超时微秒/周期单位不一致疑似既有缺陷未修。

### 补记（2026-12-27，ADR-873，阶段 C 第四片）

`SIGCHLD`(17) 子进程收工通知由 ADR-873 C4 落地：子进程最后一条线程退出（含正常/被杀收工）或空进程经 18 号终止时，`proc_thread_exited`/`proc_terminate_empty` 返回父身份 `(parent_pid,parent_gen)`，调度层在放掉 RUNQ 后经 `notify_child_exit` 校验父槽世代并向父进程线程 `signal::raise(gi,17)`（优先注册了 17 handler 的线程，否则第一个活跃线程）；无 handler 按 C1 默认 Ignore 消费计 `IGNORED`，有 handler 进入 pending 走既有投递；17/19 既有等待语义不变。**仍不做**：真实作业控制、信号嵌套/`sigaltstack`、Core 文件、handler-active SIGKILL、`SIGCHLD` siginfo/子 pid/退出码；多线程父进程目标线程选择为近似实现。判据是 `t_signal_roundtrip` L 段四格与四条最终源码变异，详见 ADR-873。

### 补记（2026-12-27，ADR-874，阶段 C 第五片）

handler-active 时 `SIGKILL` 立即终止由 ADR-874 C5 落地：`signal::take_kill_pending(task)` 用 `fetch_and` 原子消费 9 号 pending 位且只摘 9 号位；`user::deliver` 在 `active_of` 早退与普通 `take_pending` 之前先消费它，命中即 `note_default_terminated()` + `park_fields(..., exit_code(9)=137)` 并返回 true，不再走 18/29 的 3 秒超时兜底，也不因低号普通信号 pending 而先嵌套投递；普通信号不嵌套语义不变。**仍不做**：真实作业控制（Stop/Continue 仍 `DROPPED`）、信号嵌套/`sigaltstack`、Core 文件、`SIGCHLD` siginfo/子 pid/退出码；`sys_event_wait` 有限超时单位不一致未修。判据是 `t_signal_roundtrip` M 段四格与两条最终源码变异，详见 ADR-874。

### 补记（2026-12-27，ADR-875，阶段 C 第六片）

`sys_event_wait`（93 号）有限超时微秒/周期单位不一致已由 ADR-875 C6 修复：`sched/user.rs` 私有 `event_wait_deadline(timeout_ms)` 复用既有 `wait_cycles`（唯一 `clock::hz()` 站点）向上取整换算成 TSC cycles 绝对截止点后交 `wait_while_until`；未标定仍立即返回 `0`，极大超时溢出按 `u64::MAX` 保持无限等待，`E_INTR`/`NoCapacity` 与等待优先级不变；`t_signal_roundtrip` K 段新增 K3 有限超时回归并证红旧微秒口径。阶段 C 余项（真实作业控制、信号嵌套/`sigaltstack`、Core 文件、`SIGCHLD` siginfo/子 pid/退出码、多线程父进程目标线程选择、18/29 超时兜底）仍未做。详见 ADR-875。

### 补记（2026-12-27，ADR-876，阶段 C 第七片）

信号族 67/68/69 的默认动作表在 ADR-876 C7 中补齐真实作业控制最小状态机：无 handler 的 Stop（19/20/21/22）在 `signal::raise` 进入 pending，`user::deliver` 在 ring3 返回点调 `sched::stop_current()` 把任务停进 `Blocked(STOP_TOKEN)`（保留队列号 253，不新增 `TaskState`/syscall/错误码）；`SIGCONT`(18) 在 `raise` 清掉 pending Stop 位并 `sched::continue_stopped` 唤醒停止态目标，默认 Continue 返回 false、计 `continued`，有 handler 时继续后仍挂 18 号 pending 交 handler；停止态目标只被默认致命动作（无 handler Terminate/Core，含 SIGKILL）或 SIGCONT 唤醒，普通可捕获信号只挂 pending。`t_signal_roundtrip` I 段改名 `STOP待处理` 并新增 N 段四格；handles 173/173、pipe 177/177、三条最终源码变异 FAIL(35)、`check` 56/56，详见 ADR-876。**仍不做**：信号嵌套/`sigaltstack`、Core 文件、`SIGCHLD` siginfo/子 pid/退出码、多线程父进程目标线程精确选择、用户态 `kill(pid,sig)` 与进程组作业控制、18/29 约 3 秒超时兜底。

### 补记（2026-12-27，ADR-877，阶段 C 第八片）

ADR-877 C8 新增第 100 号系统调用 `SYS_SIGALTSTACK`（`rdi=const stack_t *ss`、`rsi=stack_t *old_ss`，24 字节 Linux x86-64 `stack_t`：`ss_sp@0 u64/ss_flags@8 u32/ss_size@16 u64`；`SS_ONSTACK=1`、`SS_DISABLE=2`、`MINSIGSTKSZ=2048`；78/79 按 ADR-263 保持空闲，99 仍为 `SYS_NOT_A_NUMBER` 哨兵）。信号族 67/68/69 同步升级：`sigaction` flags 接受 `SA_ONSTACK=0x0800_0000`/`SA_NODEFER=0x4000_0000`（其余含旧 `flags=1` 仍回 `-15`）；信号帧由 192 B v1 扩为 224 B v2（`TrapFrame` 184 + `SIG_MAGIC` 8 + `SIG_META_MAGIC` 8 + saved_active 8 + saved_mask 8 + frame_flags 8），`deliver` 移除 `active_of != 0` 早退并支持 `SA_ONSTACK` 备用栈压帧与自动屏蔽当前信号，`sigreturn` 校验双魔数与元数据范围并恢复 active/mask（旧 192 B 帧被拒）。`t_signal_roundtrip` O 段六组（ABI/flags/备用栈/嵌套/NODEFER/回退/帧拒）全绿，handles 173/173、pipe 177/177、四条最终源码变异 FAIL(35)、`check` 56/56，详见 ADR-877。**仍不做**：完整 Linux `sigaction`/`siginfo_t`/`ucontext_t`/`SA_RESTORER`、Core 文件、`SIGCHLD` siginfo/子 pid/退出码、多线程父进程目标线程精确选择、18/29 约 3 秒超时兜底。

ADR-177 号段补记（2026-12-27，ADR-880 C11）：100 号 `SYS_SIGALTSTACK` 之后，按使用者计划拍板新增 Linux x86-64 同号 `SYS_RT_SIGACTION=101`、`SYS_RT_SIGPROCMASK=102`、`SYS_RT_SIGRETURN=103`（syscall 总数 100 个 `pub const SYS_`）；保留 67/68/69/100 旧 ABI 不改形状，78/79 仍按 ADR-263 保持空闲、99 仍为 `SYS_NOT_A_NUMBER` 哨兵。101 与 67 的区别（32 B 结构体含 flags/mask/restorer 与 oldact、第四参 `sigsetsize=8`）和 103 的 `rt_sigframe` 帧契约以 ADR-880 为准。
