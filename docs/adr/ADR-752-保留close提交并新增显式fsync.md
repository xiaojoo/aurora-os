# ADR-752：保留 `close` 提交 + 新增显式 `fsync`（号 98）—— AuroraFS 持久语义

状态：**已采纳（方向裁决 2026-12-12；代码未实现）**
关联：ADR-334 §3.3（提交点在 close）、ADR-335/336/338（写缓冲表/接线/23 号打通）、ADR-177（号位勘误）、ADR-176（声明号必有臂）、KNOWN-LIMITATIONS §4.1、RELEASE-CHECKLIST。

> 裁决来源：使用者 2026-12-12 明确「新增 fsync，建议号 98」。本 ADR 只钉语义与验收边界，实现另开切片。

## 1 缺口（实测）

- `capability/handle.rs:2091` 的 `close` 调 `commit_write_buffer(wslot)`；`write_chunk:2700` 只 `append_write_buffer`、不碰盘。
- POSIX「write 返回即持久」在 Aurora 上不成立：进程在 write 之后 close 之前崩溃，数据丢。报告 P1-3 与 KNOWN-LIMITATIONS §4.1 准确。
- 内核 fs 号只有 10/22/23/24/25/26/70/71/80，**没有 rename / truncate / mkdir**（另案；本 ADR 不处理）。

## 2 被否决的捷径

- **「每次 write 提交」（POSIX 语义）**：每次 write = 一次完整 11 步 COW 事务（两次 `FLUSH CACHE EXT`、唯一原子点 `PublishRoot`），依赖静态 64 KiB `commit_scratch` 串行（ADR-403），`LARGE_MAX=2048` 不许按段开缓冲，且提交搬进 `handle.rs` 会让 `capability→storage` 成环（+17）。判据锚点 `t_aurorafs_user_write` 的③④格断言「失败后盘上停在上一次成功提交的内容」——改提交点必须重写。**成本最大，明确否决。**
- **「fsync 号 31 已预留」不成立**（报告此说已纠正）：当前 `29=PROC_KILL_BY_PID`、`30=LOG_READ`、`31=PCI_ENUM`、`32=CLOCK_UPTIME`、`33=NET_SEND`；仅 62/63 哨兵、99 负样本、78/79 作废、88–97 GUI；98 及 100+ 空闲。ADR-118 的历史预留已被 ADR-177 勘误作废。
- **批量 / 阈值提交**：N×11 步且落盘时机不可预测，比固定 close 更难文档化，否决。
- **WAL 式追加**：ADR-334 §3.1 明确排除（COW 无追加语义，要新格式），否决。

## 3 决策

1. **保留 `close` 提交语义**，并把「close 即 durable、write 返回不持久」写进用户文档（ADR-334 §3.3 早已要求，本 ADR 落实文档欠账）。
2. **新增显式 `SYS_FSYNC = 98`**：`rdi` = 已打开的 Aurora 可写文件句柄（由 22/23 号获得的 `ObjRef::AuroraFile`），`rsi` = 保留 0。复用 `commit_write_buffer(wslot)`：**write 后立刻提交但不释放写槽**，后续 write 继续 append，`close` 只释放。
3. 语义：成功返回 0；无写槽 / 提交失败 → 负错误码（具体码值在实现切片按 ADR-106/118 既有号位选，不新造）。不改变 23 号 write 的返回语义。
4. `fsync` 只作用于 Aurora 可写文件句柄；其它句柄类型返回 `E_INVALID`（沿用现有错误码，不新增）。

## 4 判据（能红）与负样本

- 正向 ktest：write → fsync → `revoke`（不 close）→ 重开可读到已写内容；
- 负样本 1：write → **不 fsync** → revoke → 重开 ⇒ 读到上一次成功提交的内容（停在上次提交，非本次写入）——判据必须红；
- 负样本 2：非 Aurora 文件句柄调 fsync ⇒ `E_INVALID`；
- 负样本 3：把 fsync 的提交改成释放写槽（破坏「后续 write 继续 append」）⇒ 后续 write 判据必须红；
- 新号须过 `check-syscall-abi-arms` 三条判据：声明 `SYS_FSYNC` 必须有同名分派臂；不挂 raw 帧 handler；负样本 `SYS_NOT_A_NUMBER(99)` 仍返回 -1。

## 5 同步面（实现切片必须逐项做）

- `kernel/src/sched/user.rs`：新增 `pub const SYS_FSYNC: u64 = 98` + 分派臂 + `user/runtime` 声明 + `user/hello` 侧的 ABI 表（若引用）；
- `capability/handle.rs`：实现 fsync 复用 `commit_write_buffer` 但不释放槽（与 close 的差异写清）；
- `tools/aurora.py` 判定表新增 fsync 行、`check-doc-numbers` / `check-interface-change` 同步；
- `docs/architecture/module-interfaces.toml` 与 `docs/security/unsafe-whitelist.toml` 若触及；
- `docs/KNOWN-LIMITATIONS.md` §4.1 保持「提交点仍在 close」但补一行「另有显式 fsync@98 可按需要提前提交」。

## 6 未决

- 错误码取值、Aurora 文件句柄的识别方式、fsync 对并发写槽的语义（单线程 shell 场景不构成问题，但多任务要写明确）；
- 错误码沿用 ADR-106/118 既有号位，不新增错误码。
- 真机 0/51；packetdrill 与生产钥匙仍是 blocked-external。

## 接口变更登记（实施时同步）

- `capability/handle.rs` 新增 `pub fn aurora_wslot_of`（只读取 AuroraFile 写槽，fsync 用）；
- `sched/user.rs` 新增 `SYS_FSYNC=98` 分派臂（feature 门控）；
- `module-interfaces.toml` 环内边按实测收紧/更新：sched->arch 546→552、sched->capability 228→230、sched->storage 119→121；
- AUI 设计文档 SYS_* 计数 95→96（fsync@98）。
