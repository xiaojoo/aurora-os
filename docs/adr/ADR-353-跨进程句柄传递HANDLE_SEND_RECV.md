# ADR-353：跨进程句柄传递（HANDLE_SEND / HANDLE_RECV）

状态：**提案（提议稿，待阶段 B 一次性裁决）**（2026-12-06；证据来源：HEAD `5a79308` 源码实测 + AUI 方案 §2.3）
关联：AUI 方案 §2.3 / §2.5 / §3.3；ADR-356（90/91 号已预留）；
**ADR-352**（本文传的就是它定义的表面句柄）；**ADR-354**（frame_done 要经本文的通道送达）；
ADR-355（显示提交要收表面句柄，依赖本文）；ADR-075 决策 4（`transfer` 的所有权语义）；
ADR-191（`owner_proc`：同进程的线程共享句柄）；ADR-279（pipe 与 `E_AGAIN`）；ADR-181（socket 句柄）。

> 写作纪律：每条结论标【实测】（给文件与行号）或【推断】/【提案】。行号以 HEAD `5a79308` 为准
> （工作区的 `kernel/src/sched/user.rs` 正被阶段 B 改动），复核方式与读数见 §5.0。

**依赖顺序**：352（表面）→ 353（句柄）→ 354（事件）→ 355（显示提交）。
本文是**第二份**：它传的对象由 352 定义，它送达的通知由 354 消费。

## 1 背景

### 1.1 要决策的是什么

AUI §2.1 的第 ③ 步是"客户端把**同一块物理内存**的句柄交给合成器"。今天 Aurora 没有这条通道。

### 1.2 今天有什么（全部实测，HEAD `5a79308`）

| 事实 | 出处 |
|---|---|
| `handle::transfer(h, from, to)` 存在，语义是"改 owner 两格 + bump 世代" | `kernel/src/capability/handle.rs:1920`；doc 注释在 `:1912-1919` |
| 它要 `RIGHT_TRANSFER`（位 4，值 16） | `handle.rs:109`，校验在 `:1926` |
| **发送方的旧句柄当场 `Stale`**（世代号在 `check` 里比不过） | `handle.rs:1936-1937`；`check` 在 `:1068` |
| 返回**新句柄值**（含新世代） | `handle.rs:1942` |
| 目标进程已有 `MAX_HANDLES_PER_PROC = 1024` 个句柄时拒 | `handle.rs:1929`（常量在 `:57`） |
| **唯一的产品调用者是 16 号 `SYS_PROCESS_START` 的 StartupInfo 回填** | `kernel/src/sched/user.rs:2113`（常量 `SYS_PROCESS_START` 在 `:310`） |
| 一次性最多 `MAX_STARTUP_TRANSFERS = 13`（= 16 - 3 个内核自授的 SELF_*） | `user.rs:330` / `:332` |
| 72/73 号（`SYS_FD_INSTALL` / `SYS_FD_LOOKUP`）只在**同一个进程**的 fd 表里装/查 | 常量 `user.rs:274/276`，handler `:3315` / `:3340` |

**结论**：运行期"客户端把 buffer 句柄交给合成器"**没有通道**。启动期预授只能覆盖"spawn 时就知道
要传哪几块"，覆盖不了"运行中新建窗口""把窗口交给另一个进程"，而且每个客户端要吃掉 13 个份额里的若干个
（AUI §2.3 的"为什么不用启动期预授"）。

### 1.3 为什么现在必须决定

90/91 号已由 ADR-356 预留、臂是 `=> nosys()`（`user.rs:416/418`，臂在 `:5696/5697`）。
队列上限（裁决值 **8**）、三个错误码的分工、"发送方原句柄当场失效"这三件事一旦实现就写进 ABI，
必须在动手前定死。

## 2 决策

### 2.1 形状

```text
handle_send(channel, handle)          // rdi = channel 句柄, rsi = 要传的句柄 → 0
handle_recv(channel, &out)            // rdi = channel 句柄, rsi = 用户 u64 指针 → 0（out 写新句柄）
```

- **channel 复用已有的 socket 或 pipe 句柄，不新造 IPC 原语**（AUI §2.3 的裁决）：
  `ObjRef::Socket { slot, gen }`（`handle.rs:271`）与
  `ObjRef::Pipe { id, end }`（`handle.rs:274`，pipe 常量 `kernel/src/capability/pipe.rs:6-7`）。
  不新造 IPC 的理由是硬的：pipe 已有 4 KiB 有界缓冲、等待队列、`O_NONBLOCK` 与 `E_AGAIN`
  （`user.rs:535`），再造一套等于把"有界 + 可等待 + 可归因"三件事重做一遍。
- **队列上限 8**（裁决值）：`MAX_HANDLE_QUEUE = 8`。它是**每通道**的"在途句柄数"，
  与 pipe 的 4 KiB 字节容量**无关**（句柄不占 pipe 的字节缓冲，见 §2.5）。
- 队列满 ⇒ `E_EXHAUSTED`(-6)，**不丢消息、不覆盖**（与 `block_notify` 的"满队列拒绝"同律）。
- 队列空且非阻塞 ⇒ `E_AGAIN`；阻塞时走 `sync::wait_queue`（`kernel/src/sync/mod.rs:431`）。

### 2.2 三个错误码必须分开

| 码 | 值 | 触发 | 为什么不能合并 |
|---|---|---|---|
| `E_DENIED` | -4 | 句柄存在、是主人，但**没有 `RIGHT_TRANSFER`** | 处置是"去要权限"（重新 open / 让父进程给），不是"这个句柄坏了" |
| `E_BAD_HANDLE` | -5 | 槽不存在 / 世代不符 / 已被传走（`Stale`） | 处置是"这个句柄不能用了，去要一个新的" |
| `E_EXHAUSTED` | -6 | 队列已满 8 条 | 处置是"等接收方取走再来"，与上面两个都不同 |

映射表照抄既有那张（`user.rs:544-565` 的 `handle_err`）：
`HErr::Denied` / `NotOwner` → `E_DENIED`，`HErr::NoSuch` / `Stale` → `E_BAD_HANDLE`，
`HErr::Exhausted` → `E_EXHAUSTED`。**不许**把三个都映成 -4：
"缺权限"与"句柄死了"在用户侧的下一步动作完全相反（ADR-106 §5.1 的那条纪律）。

### 2.3 接收方拿新句柄、发送方原句柄当场失效

**与 16 号同一口径**（`handle.rs:1912-1919` 的注释）：`transfer` 做的是
"改 `owner_gidx/owner_id/owner_proc` 三格 + `gen = next_gen(gen)`"（`:1936-1940`），
于是**同一个槽只有一个主人**，发送方手里的旧句柄因为世代号不匹配立刻 `Stale`。

为什么必须是"失效"而不是"复制"（`dup` 那样两边都能用）：**避免两个主人**。
两个主人意味着"谁负责 close""谁负责保证合成器不再读"都没有唯一答案，而表面对象
（ADR-352 §2.5）的页归还依赖"最后一个名字关掉"。copy 语义会让"客户端崩了但合成器还拿着"
变成一条正常路径，那正是 ADR-352 要防的悬垂映射（AUI §11.1 风险表那条）。

**与 `dup` 的分工**（`handle.rs:2075`）：`dup` 是"同一个进程内多一个名字"（需要
`RIGHT_DUP`，且新权限必须是旧权限的子集，`:2081` 硬判），跨进程一律走 `transfer`。

### 2.4 队列的生命周期

```text
HandleQueue {                      // 每通道一份，挂在 channel 对象上
  slots: [QueuedHandle; 8],        // QueuedHandle { h: u64, gen: u32 } —— 存的是**已转移**的句柄
  head: u8, len: u8,
}
```

- `send` 成功 = 句柄已经 `transfer` 到"通道队列"这个中间所有者名下 ⇒ 发送方当场失效。
- `recv` 成功 = 再 `transfer` 一次，从队列转到接收方 ⇒ 队列里那份也失效。
- **通道销毁时队列里剩的句柄必须逐个 `close`**（走 `handle.rs:1988` 的显式路径，
  让 VMO/表面的引用计数正常减一），否则每崩一个客户端就漏 8 个句柄。
  这条要在 `revoke_task`（`handle.rs:2711`）之外**单独**做，因为队列不是"任务持有的句柄"。

### 2.5 为什么队列不占 pipe 的字节容量

pipe 的容量是 `PIPE_CAPACITY = 4096` 字节（`pipe.rs:7`），且它是**字节流**
（`pipe::read/write` 在 `pipe.rs:203/228`）。若把句柄序列化进字节流：
① 一次传 8 字节，8 个句柄占 64 字节，看起来不多；② 但**接收方无法区分"半个句柄"与"完整句柄"**
（字节流没有消息边界），而 `ReadOutcome` 只有 `Data/Eof/Empty`（`pipe.rs:32`）——
没有"这条消息还差几个字节"的状态。所以队列是**挂在 channel 对象上的独立结构**，
pipe 的字节缓冲一个字节都不动。

### 2.6 等待与唤醒

- `handle_recv` 在队列空时：`O_NONBLOCK` ⇒ `E_AGAIN`；否则在
  `sync::wait_queue(qid)` 上 `wait_while_until`（`sync/mod.rs:316`），
  超时用 `WAIT_MAX_MS = 60_000`（`user.rs:2281`）。
- **qid 要新分配一个**：今天 0..9 已被占用（实测：0..5 在 `ktests/sched/sched.rs`，
  6 在 `ktests/sched/prockill.rs`，7 在 `ktests/sched/proc_reap.rs`，
  8/9 在 `capability/pipe.rs` 与 `user.rs:3149/3165`），
  空闲的是 **10..15**（`MAX_WAIT_QUEUES = 16`，`sync/mod.rs:166`）。提案取 **10**。
- **每队列 16 个等待者**（`MAX_WAITERS = 16`，`sync/mod.rs:167`），第 17 个返回
  `WaitError::NoCapacity`（`sync/mod.rs:171`）⇒ 对用户是 `E_EXHAUSTED`。
  **这是真实上限**：8 个在途句柄 + 16 个等待者，超过就是"起不来像卡住"。

### 2.7 锁序

`handle_recv` 要"取队列 → 转移句柄"，而转移要取 `RANK_HANDLE(35)`
（`docs/architecture/lock-order.md:21`）。两条硬约束：

1. **队列锁必须在 35 之前**（等级 < 35）。提案把队列状态做成原子量 + 一把 `RANK_PIPE(19)`
   同级的叶子锁（`lock-order.md:18`），**锁内只做队列指针移动，转移在锁外做**；
2. **绝不在 35 之内等队列**——那会让"等接收方"堵住全局句柄表（`lock-order.md:59-62` 记过
   同形的 6 ms 堵表事故）。

新增锁必须同时改 `lock-order.md`、代码 rank、用例与负样本（AGENTS.md 硬约束 4）。

## 3 备选方案

| 方案 | 为什么不选 |
|---|---|
| **A. 启动期预授**（把 buffer 全塞进 16 号的 13 个份额） | 运行中新建窗口、把窗口交给另一个进程都做不到；且每客户端吃掉若干份额（AUI §2.3 明确否掉） |
| **B. 新造一个 IPC 原语**（channel 对象） | 与"不创建没有真实调用者的空模块"冲突；pipe/socket 已经具备有界缓冲、等待队列、非阻塞与可归因错误码 |
| **C. 把句柄序列化进 pipe 字节流** | 字节流没有消息边界，`ReadOutcome` 表达不了"半个句柄"（§2.5） |
| **D. `dup` 进目标进程**（两边都能用） | 两个主人 ⇒ 谁 close、谁保证合成器不再读，没有唯一答案（§2.3） |
| **E.（采纳）队列挂在 channel 上 + 两次 `transfer`** | 见 §2 |

## 4 影响

**正面**
- 运行期句柄传递打通，ADR-352 的表面与 ADR-355 的显示提交才有连接点；
- 复用 `transfer` 意味着"发送方失效 + 世代号"这套语义**没有第二份实现**，不会两边不一致；
- 三个错误码分开 ⇒ 每一次失败都能归因到"要权限 / 要新句柄 / 等一等"。

**负面 / 代价**
- 新增 `MAX_HANDLE_QUEUE = 8` 一个容量常量（要进 `capacity-baseline.toml`，
  且必须写成 `pub const MAX_HANDLE_QUEUE: usize = 8;` 这种门禁认得的字面量形式，
  理由与实测见 ADR-352 §2.7）；
- 新增一把锁（或一组原子量 + 叶子锁）⇒ `lock-order.md` 要加一行；
- 队列里的句柄是"第三态主人"（既不属于发送方也不属于接收方）⇒ `revoke_task` 覆盖不到，
  通道销毁路径要单独写一遍回收（§2.4），这是最容易漏的一处；
- 8 条队列 × 每通道一份 ⇒ 若将来 socket 数到 256（`MAX_SOCKETS`，`socket.rs:23`），
  最坏 256 × 8 × 16 B = 32 KiB 静态开销（可接受，但要登记）。

**对既有判据**：16 号的 StartupInfo 路径**零改动**（它继续直接调 `transfer`，不走队列）；
`check-syscall-abi-arms` 不受影响（90/91 已有臂）。

## 5 验收与负样本

### 5.0 行号复核

引用书写约定（全路径 vs basename）与对账器同 **ADR-352 §5.0**：`git show HEAD:<path>` 逐条断言，
四份 ADR 合计 136 条（134 条在 HEAD 上、2 条在未提交的工作区里，逐条标注） BAD=0；对账器本身的四条变异（旧行号/锚点错/还原）各按预期红/绿。
本文额外确认了两件事（实测）：

- 全仓 `handle::transfer` 的产品调用者**只有一处**：`user.rs:2113`；
  其余命中是 `ktests/memory/mm.rs:2037` 的 `t_handle_transfer`（用例）、
  `handle.rs:3200` 的自测、以及 `ahci.rs` 里同名的**块传输**函数（不是句柄）。
- 空闲等待队列 id 是 **10..15**（0..9 全部被占）。

### 5.1 判据表

| # | 判据 | 在哪一跑 / 哪一行 | 怎么造这个错（负样本） |
|---|---|---|---|
| H1 | 客户端把表面句柄 send 给合成器，合成器 recv 到**不同的句柄值**，且能映射 | ktest `t_handle_send_recv`，串口 `hs: send=ok recv=h2≠h1 映射=true ⇒ true` | 让 `recv` 返回原句柄值（不 bump 世代）⇒ 发送方仍可用 ⇒ 红 |
| H2 | 发送方 send 成功后，用原句柄**任何**操作回 `-5` | 同一 ktest 紧接着调 14 号映射 | 把 `transfer` 里的 `e.gen = next`（`handle.rs:1937`）删掉 ⇒ 发送方仍能映射 ⇒ 红 |
| H3 | 缺 `RIGHT_TRANSFER` 的句柄 send 回 `-4`，**不是** `-5` | ktest 用一个只带 `RIGHT_READ` 的表面句柄 | 把 `HErr::Denied` 也映成 `E_BAD_HANDLE`（`user.rs:549` 那一行改掉）⇒ 红 |
| H4 | 队列满 8 条后第 9 次 send 回 `-6`，且前 8 条一条不丢 | ktest 连发 9 次、再 recv 8 次逐个比对 | 把队列改成"满了覆盖最旧" ⇒ 第 1 条丢 ⇒ 红 |
| H5 | 传一个已 close 的句柄回 `-5` | ktest | 把 `resolve` 的失败吞掉、返回 0 ⇒ 红 |
| H6 | 通道被销毁时队列里剩的句柄全部归还（表面引用计数回基线） | ktest：发 3 条不 recv，销毁通道，比 `vmo_refs`/表面 refs 回基线 | 跳过队列回收 ⇒ 引用计数少减 3 ⇒ 红 |
| H7 | 第 17 个等待者拿 `-6` 而不是永远挂着 | ktest 开 17 个线程阻塞 recv | 把 `NoCapacity` 改成"继续等" ⇒ HANG ⇒ 红（用超时判） |
| H8 | `check-capacity-baseline` 对 `MAX_HANDLE_QUEUE` 绿 | `check` | 删掉它的 `[[const]]` ⇒ 红（同形变异实测过，见 ADR-352 §2.7） |

**第二台仪器**：H6 的"引用计数回基线"要用**两个独立读数**对账——内核自己的
`vmo::counters()`（`kernel/src/memory/vmo.rs:106`）与 ktest 打印的 refs 值；
只信一个就是自己给自己作证。

### 5.2 本文额外实测的两件事

| # | 事实 | 怎么测的 | 读数 |
|---|---|---|---|
| A | `handle::transfer` 的**产品**调用者只有一处 | 全仓 grep `handle::transfer` / `transfer(`，逐条看上下文 | 产品只有 `user.rs:2113`；其余是 `ktests/memory/mm.rs:2037` 的用例、`handle.rs:3200` 的自测、以及 `ahci.rs` 里同名的**块传输**函数（不是句柄） |
| B | 空闲等待队列 id 是 **10..15** | 逐个源文件正则抓 `*_QID: u8 = N` 与 `wait_queue(N)` | 0..5 在 `ktests/sched/sched.rs`，6 在 `prockill.rs`，7 在 `proc_reap.rs`，8/9 在 `pipe.rs` 与 `user.rs:3149/3165`；空闲 **10..15**（`MAX_WAIT_QUEUES = 16`，`sync/mod.rs:166`） |

A 是"为什么本文敢改 transfer 的用法"的依据：**只有一个产品调用者**，所以
"send 走 transfer、recv 再 transfer 一次"不会与第二个调用者的假设打架。
B 是 §2.6 取 qid 10 的依据：撞号会让两个不相关的等待者互相唤醒，
而**这种错不会让任何判据变红**（唤醒是"可能发生"不是"必然发生"）。

## 6 迁移与回滚

- **迁移**：90/91 号已存在、臂是 `nosys()`。实现时只换臂；16 号那条路径**不动**。
- **回滚**：把臂换回 `nosys()`、删掉队列结构与 `MAX_HANDLE_QUEUE`、从锁序表摘掉那一行。
  队列不持久化 ⇒ 无数据迁移。
- **不能回滚的部分**：一旦有客户端按"send 后原句柄失效"写死，改成 copy 语义就是 ABI 破坏。
  这条与 16 号同一个承诺（`handle.rs:1915` 的原话），改它要重开 ADR。

## 7 未决

**必须使用者裁决**

1. 队列上限**每通道 8** 还是**全局 8**？本文取每通道 8（裁决值的字面读法）；
   全局 8 会让"两个客户端同时传"互相饿死。
2. `handle_recv` 阻塞时是否允许"一次取多条"（批量 recv）？本文取**一次一条**——
   批量会让"部分成功"的返回语义变复杂，而首期只有 8 条上限。
3. 队列里的句柄若**接收方进程已死**，send 是否要提前失败？本文取"不提前判"（与 pipe 的
   `Broken` 不同），因为判活要取 `proc_live`（`kernel/src/sched/proc.rs:746`），
   而那会把 `capability → sched` 的反向边造出来（`handle.rs:60-64` 记过这条门禁）。

**实现时可定**

4. 队列用一把叶子锁还是纯原子量（影响 `lock-order.md` 加不加行）。
5. qid 取 10 还是 11..15 中另一个（只要不撞已占的 0..9）。
6. 通道是 socket 时，"队列"挂在 socket 槽还是句柄槽上——挂句柄槽更简单，但同一 socket 的
   两个句柄（dup 出来的）会各自有队列，语义上要写清。
7. **未验证**：8 条队列的真实压力读数、17 等待者的实际行为、通道销毁时回收的实测覆盖率——
   全部未验证，阶段 B 各取一个读数。
