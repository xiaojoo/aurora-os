# ADR-271：stdio 预置状态挂到 `ProcEntry`（修 `STDIO_DONE[64]` 的 pid 上限与槽复用误判）

状态：**已采纳并验证**（2026-11-28）。关联：ADR-187（惰性预置 stdio）、ADR-180（fd 表）、ADR-270（`proc_reap`）、ADR-265（FSW 锁的"让出重试"先例）。

## 1. 缺陷（有源码依据）
`kernel/src/sched/user.rs` 原有 `static STDIO_DONE: [AtomicBool; 64]`，`ensure_stdio(pid, ..)` 以 **pid 作下标**：
* `pid >= 64` ⇒ 直接 `return`，该进程**永远没有 0/1/2**（`MAX_PROCESSES = 32768`，所以这是绝大多数槽）。
* `pid < 64` 的槽被 `proc_reap`/`proc_discard` 回收再复用 ⇒ 旧标记仍为 `true` ⇒ 新进程被误判"已预置"，**同样没有 stdio**。
S5 的"崩溃重启 1000 次"会不断创建/回收进程，正好踩中第二条。

## 2. 决策
把状态放进进程表条目：`ProcEntry::stdio_state: AtomicU8`，取值 `NONE(0) → BUSY(1) → DONE(2)`。
* **随槽复位不写任何清除代码**：`proc_reap`/`proc_discard` 现有的 `*p = PROC_EMPTY; p.gen = gen;` 把它写回 `NONE`；`PROC_EMPTY` 里初值为 `STDIO_NONE`。
* **没有 64 的上限**：直接用槽号定位，不再有并行数组。
* **认领不取 VMM 锁，也不再校验世代**（2026-11-28 修订，见 §2.1）：只对原子字段 `used`/`stdio_state` 操作。
* 新增 `proc::proc_stdio_claim` / `proc::proc_stdio_finish` / `proc::StdioClaim`（已登记 `module-interfaces.toml`）；删除 `user.rs` 的 `STDIO_DONE`。
**没有新增 syscall、没有新增锁、没有新增 unsafe、没有改锁序。** `stdio_state` 字段/常量/初始化与相关 API 按 `handles` 门控，非 handles 档的 `ProcEntry` 保持原布局；`proc_finish_empty` 强制内联，避免改变非 handles 档代码形状（首轮 `ahci-scratch` 布局回归的收口，见 ADR-274 §3.1）。

### 2.1 修订：为什么去掉了世代校验（**这是放弃一层防护，不是等价改写**）
首版在 VMM 内校验 `(used, gen)`。`check-module-interfaces` 随即红：
`环内边 sched->memory 站点数 223 > 登记 221（ADR-044 棘轮：环内引用只许减不许增）`。该棘轮按**行**数 `mm::` 引用站点，我新增的两个函数各一行 `mm::with_vmm_lock`。
* 先尝试把 claim/finish 合并成一个取锁入口：站点 +2 → +1，仍超。
* 不能改登记数放过（那是绕过门禁，违背"只许减不许增"）。
* `gen` 是**非原子**字段，`st_atomic()` 的契约写明"只允许碰原子字段"，所以不能在锁外读它。
**最终做法**：`stdio_op` 走 `st_atomic()`，只读 `used`、只对 `stdio_state` 做原子 `compare_exchange`/`swap`；站点净增 **0**（按 `check` 同一规则复算：`proc.rs` 27→27，`user.rs` 150→150）。
**依据与代价**：唯一的生产调用点 `ensure_stdio` 的 `(pid, gen)` 来自 `current_proc()`——**调用线程自己所在的进程**，`gen` 在调用前刚由 `proc_gen(pid)` 实时读出。调用线程还活着 ⇒ 该进程不可能已被 `proc_reap`（只收已终止进程，终止要等全部线程退出）⇒ 槽不可能已被复用 ⇒ 校验冗余。
**代价**：`proc_stdio_claim/finish` 不再能挡住"拿旧 `(pid, gen)` 去翻新进程的位"的**误用**；它们的 `gen` 参数现在被忽略（形参保留为 `_gen`，以免改调用点与接口表）。任何**新增调用点**必须保证调用者就是目标进程内的线程，否则会静默翻错对象。这条约束只存在于注释与本文，**没有门禁强制**。
**ktest 同步**：原第④格"旧 gen ⇒ `Gone`"撤掉（它测的正是被放弃的防护，保留就是假红）；改为"空槽 ⇒ `Gone`"。

## 3. 为什么是三态而不是布尔
同一进程可有多个线程（15 号可对同一进程多次调用）。若"认领即置位"，落败线程在认领者**还没预置完**时就继续往下走、读到空 fd 表而回 `E_BAD_FD`。
三态让落败者看到 `Busy` 时 `sched::yield_now()` 让出后重试，直到 `Done`。这与 ADR-265 的 FSW 锁同一手法（"礼貌的自旋"，仅在 syscall 入口、不持任何内核锁时调用）。
`ensure_stdio` 的三个调用点（`fd_io`/`sys_fd_lookup`/`sys_fd_list`）都满足该前提。

## 4. 已知风险（如实记，未解决）
1. **认领者被杀 ⇒ 状态永远 `BUSY`**：与 ADR-265 记的"持有者被 `terminate_task` 杀死守卫不展开"同形。缓解只有上限：`ensure_stdio` 在 `100_000` 轮后放弃等待并 `log_warn`，按"没有 stdio 但能跑"退出（ADR-187 决策 3）。
   **`100_000` 是我拍的数，没有依据**：每轮 `yield_now` 的开销未量，最坏等待时间未知。若同进程其它线程在此期间空转，是浪费而非错误。
   更干净的做法是检查认领者是否仍存活（像 FSW 的 `OWNER` 记 `(gidx,id)`），本次**没做**，因为要多存一份认领者身份。
2. **`finish` 在预置失败时也置 `DONE`**：与"预置失败不阻断启动"一致，但意味着一次内存不足的失败会让该进程**永久无 stdio**（不会重试）。旧实现同样（失败后也置位），行为未变。
3. **没有并发判据**：新增 ktest 只证状态机（见 §5）。"两个线程同时第一次碰 stdio，只有一个预置"没有测，因为需要同进程多线程的 ring3 场景，本环境无法写出并验证。

## 5. 判据（`ktests/sched/stdio_state.rs`，已运行）
五格（实际是四项语义 + 空槽）：① 首认领 `Mine`、二认领 `Busy`；② `finish` 后 `Done`；③ **槽复用复位**（旧实现的 bug 本身）；④ **空槽 ⇒ `Gone`**（原"旧 gen"一格已按 §2.1 撤掉）；⑤ 槽号 ≥ 64 也能认领，并带防空转证人（`high_seen > 0`）。
**运行证据**：`stdio: 判据=true 首认领Mine/二认领Busy=true finish后Done=true 槽复用复位=true(同槽复用=true) 空槽Gone=true/true/Done=true 无64上限=true(建了70 槽≥64有6) 清理=true`；`handles` 档 `143/143` PASS。
**⑤ 依赖 `proc_create` 取"第一个空槽"**：若某档测试启动时已占着大量低槽，建 70 个进程的槽号会更高，仍满足 ≥ 64；若 Job 额度或槽表不足 70 个，`n < 70` ⇒ 本格判红（不是静默绿）。

## 6. 验证边界

- 已编译并运行 `handles` 档：`143/143` ktests PASS，`check` 21/21 PASS。
- `module-interfaces.toml` 对账通过；`unsafe` 总数未增加。
- 没有新增 syscall、锁或锁序变化；`ProcEntry` 的字节增长未单独测量，不写容量结论。
- “两个线程同时第一次碰 stdio”的并发场景仍未验证；§4 的 BUSY 认领者被杀风险仍按原文保留。
