# ADR-279：有界内核 Pipe 与 `dup2`/`fcntl` ABI

状态：**已采纳**（2026-11-29）。依据：ADR-278 的 R5 裁决；不恢复 futex，不把 shell 的单进程内存 sink 当作进程间管道。

## 1. 对象与容量

1. 新增 `capability/pipe.rs` 与 `ObjRef::Pipe { slot, gen, end }`，`KIND_PIPE=10`。每个 Pipe 是 4 KiB 环形缓冲，`MAX_PIPES=16`，容量记入 `capacity-baseline.toml`。
2. 读端与写端各有引用计数；`dup` 共享同一 open-file-description 的端身份与游标。每个 fd 保存独立 Pipe 句柄名，`fd_close` 消费该名字并 unref。
3. 最后写端关闭后，读者先读完缓冲再返回 EOF；最后读端关闭后，写者返回 `EPIPE`。默认投递 SIGPIPE 并终止当前任务；有 handler 时投递 13 号信号并仍返回 `EPIPE`。
4. 写长度 `≤ PIPE_BUF` 时全有或全无；默认阻塞，`O_NONBLOCK` 下空读/满写返回 `EAGAIN`。进程终止/撤销时按 owner 清理 Pipe 名并 unref。

## 2. 锁与等待

1. 新增 `RANK_PIPE=19` 叶锁，保护 Pipe 表、缓冲、游标与端计数；锁内不分配、不做设备 I/O、不调用句柄释放、不唤醒。
2. 继续使用现有 `HANDLE(35)` 保护 fd 表，不新增 fd 锁。所有 Pipe 操作按“HANDLE 取名并放锁 → PIPE 操作 → 必要时 HANDLE 提交”执行，禁止 `35→19`。
3. 使用现有等待队列 8（读）与 9（写）。条件只读原子 epoch/端计数，不在 WAITQ(5) 内取 PIPE(19)；状态变化后先放 PIPE，再 `wake_all`（5→8 合法）。
4. 用户拷贝在 PIPE 锁外完成；若需要内核暂存，使用固定小块并按两次拷贝校验，不分配、不持锁睡眠。故障路径不等待可能损坏的锁。

## 3. ABI

号只追加不复用；为避开主树在途 S2 的 84 号，本 ADR 从 85 起：

- **85 `pipe2(flags, int[2]* ) -> 0`**：只接受 `O_NONBLOCK=0x800`，写回读/写两个 fd。
- **86 `dup2(oldfd, newfd) -> newfd`**：`oldfd==newfd` 先验有效；否则原子替换目标，旧目标按 `close` 语义消费。
- **87 `fcntl(fd, cmd, arg)`**：`F_GETFL=3`、`F_SETFL=4`，只支持 `O_NONBLOCK`。

`ABI_MINOR` 在本分支从 17 升到 18，`F_PIPE=16384`；与主树 S2 合并时必须重新对账次版本与特性位，不能覆盖对方已分配的 84 号。

错误：`EAGAIN=-17`、`EPIPE=-32`；参数/指针/容量沿用 `E_INVALID=-1`、`E_FAULT=-2`、`E_EXHAUSTED=-6`。

## 4. 文件与验证

- 改 `capability/handle.rs`、`sched/user.rs`、`sync/mod.rs`、`sched/proc.rs`、`docs/architecture/{module-interfaces,lock-order,capacity-baseline}.toml`。
- 新增内核 ktest 与 ring3 `pipeprobe`：FIFO、回绕、PIPE_BUF、非阻塞、EOF、EPIPE/SIGPIPE、dup2、读写唤醒、杀阻塞任务、退出回收、槽复用。
- shell 只有把内存 sink 替换为真实 Pipe fd 后，才允许宣称 `a | b | c` 通过；直接调用 Pipe 的判定行与 shell 管道行分开。
- 每个新判据配变异证红：丢唤醒、提前 EOF、漏 ref、持 PIPE 唤醒、持 HANDLE 等待分别必须红。

## 5. 边界

- 不提供 `splice`、`tee`、多缓冲零拷贝、优先级继承或 futex requeue。
- 非阻塞是避免永久 wedged 的边界；默认阻塞依赖现有任务等待与终止清理。
- 真机未验证。

## 6. 实现补记（2026-11-29）

1. `object_wait(signals=0)` 使用 `sched::sleep_until` 定时；`process_start` 先保存 stdio 角色下标再转移，`preset_std` 只填空 fd 槽。变异 `sleep-no-timer` 回 29、`stdio-clobber` 使 pipeprobe 红。
2. 用户装载器把大 PT_LOAD 拆成 ≤16 页映射；`MAX_OWNED` 按 BusyBox 实测从 16 提到 **24**。32 的试验态出现 `t_user_roundtrip` 同 ELF wedge，未保留；24 连续三跑产品 PASS，根因仍记“不归因”。
3. `proc_reap` 在清 Proc 前抄下 mapped pages，销毁 AS 后显式退 Job 页额度；14 号在 Proc 句柄路径直接取所属 Job，不再按 AS 槽猜 Job。BusyBox 71 页镜像与 10000 spawn 均不再撞页额度。
4. musl 1.2.5、NDK r26c/Clang 17.0.2、BusyBox 1.36.1、Argon2 `670229c…` 的来源、SHA-256、许可证、补丁与构建脚本入库 `tools/s5/`，SBOM 增 `source_packages`。BusyBox 证明档用 128 KiB 有界静态分配器，未伪造 Linux `brk`。
5. 登录 prompt 的宿主注入只认完整用户行；临时 shell 诊断标记已删除。登录正误各一次通过；32 KiB Argon2 参数仅测试口径。
6. 产品证据：`run-132/133/134` 同 ELF `43d1ae57843d…` 3/3 PASS；长压力 `run-138` **252.9 s PASS**，1000 次服务启动、10000 spawn、1000 kill、进程 2/2、页框 119326/119326。`check 22/22`、宿主 332/332。完整 108 行矩阵与真机未验证。
7. `tools/s5/build.sh` 已从固定源码干净重建五份 C 夹具并通过 ELF 审计。首轮完整矩阵 104/108：三行由宿主 S5 挂盘子集判据修正，S5 行另修 init 收尾 20 ms 确认；`t_user_roundtrip` 的两条测试 `spawn_user` 改在开中断窗口内执行，新 ELF `902ea22c636f…` 连续 5/5 PASS。最终整链当轮 107/108，唯一高 LBA 行为既有 AHCI `IssueStuck(0)`，同 ELF `4d67d84ff176…` 单跑 PASS，清除后 108/108 符合；未做 QMP 指令级根因归因，真机未验证。
