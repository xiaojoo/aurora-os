# ADR-886：AuroraFS 根静态 ELF 执行与签名覆盖执行校验（P2 首片 S2.0）


状态：已采纳（使用者于 P2 规划裁决 P2 首片先打通「从 AuroraFS 盘根执行 ELF」，2026-12-28）
关联：ADR-115（签名覆盖执行闸）、ADR-131（ring3 用户态装载 `rt::exec`）、ADR-885（P1 AuroraFS 共享写缓存与 `rootfstype=aurorafs` 整盘可写根，当时把 AuroraFS 根 `exec` 留作 P2）

## 一、背景与裁决

P1 交付了 AuroraFS 可写根（`rootfstype=aurorafs`）与文件读写，但 16 号 `sys_process_start` 里的签名覆盖闸 `exec_gate` 对被签名包覆盖的 AuroraFS 路径一律回 `exec_deny("Aurora执行未支持")`；长期演进方案 P2 出口判据要求「从真实磁盘 AuroraFS 根启动 PID1 `/sbin/init`、不经内核内嵌用户程序」。本片打通 **AuroraFS 文件上的静态 `ET_EXEC` ELF 执行**这一 P2 前置主干，并附带裁决 P2 S2.2 的 `mount` 权限方向。

使用者裁决的两项方向：
1. P2 首片先做「盘根 exec ELF」，不先绕去做 S2.1 `/proc`/`/dev`；
2. 未来 S2.2 的 `mount` 权限**参考 Linux**：不采用「永远不开放 mount syscall」的封闭模型；普通进程默认无挂载权，挂载以 **capability 授权（挂载特权句柄）** 为主，后续可叠加**挂载点路径白名单**（方便使用者自行挂载数据盘/U 盘而无需全局放开）。本片不实现 mount syscall，只把该约束记入 S2.2 设计输入。

## 二、本片契约与边界

1. **执行格式**：仅支持现有 `ET_EXEC` 且段页对齐的静态 ELF（与 `user/runtime/src/elf.rs` 及内核 `elf.rs` 当前受理集合一致）。`PT_INTERP`、`ET_DYN` PIE、共享库重定位均**不在本片**（归 S2.5 动态链接切片，届时另立 ADR 修改 `elf.rs` 类型契约）。
2. **ring3 装载路径不变**：用户态装载复用既有 `rt::exec` 模型（经 22 号 `SYS_FILE_OPEN`、25 号 `SYS_FILE_STAT`、10 号 `SYS_FILE_READ` 分块读盘，逐段建 VMO/映射，再经 11/15/16 号启动）。本片不修改 `mm`、不改锁序、不新增 syscall 号、不改 `LARGE_MAX=2048` 堆上限。
3. **`exec_gate` 对 AuroraFS 文件的覆盖校验**：当 `argv[0]` 被已验签签名包覆盖（`COVER_VERIFIED` 且名字字段匹配）时，`Opened::AuroraFile` 不再直接拒绝，而是走与 FAT 分支**同构且同等强度**的校验：大小等于 `cov.pay_len`、流式读盘算 SHA-256 与 `cov.pay_digest` 一致、按 `exec_segments` 逐块比对子 AS 段映射字节（`exec_binding_chunk`）、封存可执行帧（`seal_exec_frames`）。任一不符 `exec_deny` 返回 `E_INVALID` 拒启。签名包未覆盖的名字仍沿用既有 `EXEC_UNSIGNED` 放行计数策略（本片不擅自改变「未覆盖是否拒启」的全局策略）。
4. **AuroraCursor 连续读**：`read_chunk` 由「每次最多返回单扇区一段（≤512B）」改为「单次调用跨扇区读满 `dst` 或逻辑 EOF」，一次调用只做一次根/数据头校验；中途失败不推进游标和校验器状态。已打开游标仍绑定打开时根代（并发 `fsync` 换代后旧游标按既有 `check_root` 语义拒绝并触发 `cursor_read_fresh` 回退，未 fsync 前行为不变）。
5. **安全与容量约束**：`exec_gate_aurora` 栈缓冲 512 字节；不在内核侧为大 ELF 分配小堆或大栈数组。本片只支持已验证权限/句柄链能打开的 AuroraFS 文件，根目录块视图通过 `port` 读取。

## 三、测试与变异计划

- ktest（`aurorafs-rw` 档，自足）：向 AuroraFS 写入 `chello.elf`（musl 静态 C hello，无 stdout 时 musl `write` 得 `EBADF` 而 `main` 返回 **111**）并 `fsync` 落盘，再验证：
  1. 经 22/25/10 号从 AuroraFS 读回完整字节与内嵌夹具逐字节一致（含 `busybox.elf` 309 KiB 级大文件读全量验证连续读）；
  2. `COVER_ABSENT`（未覆盖）与 `COVER_VERIFIED`（签名覆盖正向：真实摘要匹配）两种状态下，子 AS 装载后经真实 16 号 `SYS_PROCESS_START` 启动到 ring3 并退出，退出码均为 111；
  3. 篡改 `cov.pay_digest`（负样本）时 16 号必须拒绝且拒绝计数增加，子进程未运行；测试结束恢复原 `sign::cover()`。
- 变异证红：
  - `exec_gate_aurora` 中跳过摘要比对（`if false && d != cov.pay_digest`）→ 篡改负样本不再被拒，ktest 必须变红；
  - `read_chunk` 读盘数据直接替换成固定字节/内嵌字节（不读真盘）→ 22/10 号读回比对或执行结果判据变红；
  - 全部还原后 `host` 测试、`do_check` 56/56、QEMU `aurorafs-rw` 与默认档 PASS。

## 四、实施与实测补记

### 实测读数（2026-12-28，WSL2 隔离目录 `/root/p2-verify`）

1. **编译与静态门禁**：`do_check` **56/56（rc=0）**（`module-interfaces` 通过 `crate::{filesystem as ...}`/`crate::{sign as ...}` 大括号别名保持 `sched->security`、`sched->storage` 环内站点零增长，未改棘轮；`gen_syzkaller_numbers.py` 已同步）；零新增 `unsafe`、零新锁、零新 syscall 号。
2. **QEMU 正向（TCG）**：
   - 默认档（无特性）：整跑 **PASS(33)**；
   - `aurorafs-rw` 档（默认 FAT 根）：整跑 **PASS(33)**，`t_aurorafs_exec_elf -> ok`：
     - `prep cwrite=15456 cfsync=true root_aurora=false read_chello=true`（musl `chello.elf` 15,456 B 经共享写缓存 + `fsync` 落盘后，22/25/10 号跨扇区一次读满 4096 B 多块读回逐字节一致）；
     - 未覆盖（`COVER_ABSENT`）：16 号 `SYS_PROCESS_START` 返回 `0`，子进程退出码 `Some(0)`，串口输出 `hello from real musl 1.2.5 via Aurora int 0x80`；
     - 签名覆盖正向（`COVER_VERIFIED` + 真 SHA-256）：`exec-verify: 判=通过 名=/aurora/sbin/chello.elf 字节=15456`，子进程退出码 `Some(0)`（证明 `exec_gate_aurora` 的流式摘要 + 段绑定 + 帧封存全链路真实通过）；
     - 签名覆盖篡改负样本（摘要翻转 1 bit）：`exec-verify: 判=拒 原因=摘要不符`，16 号返回 `E_INVALID(-1)`，子进程未运行；测试后恢复原 `sign::cover()`，收尾句柄/任务/进程/Job 零泄漏（收尾不变量全绿）。
   - `aurorafs-rw` + `cmdline: rootfstype=aurorafs`（AuroraFS 可写根）：`t_aurorafs_exec_elf -> ok`（`root_aurora=true`，根相对路径 `/sbin/chello.elf` 读回与三种 `exec_gate` 场景全部通过）。该模式下整跑为 `FAIL(35)`，仅由 P1 已记录的 8 个 FAT 根假设用例 + `t_vfs_ro_esp` 夹具差异（limine.conf 多 `cmdline` 行）所致，无新增失败用例，与 P1 边界一致。
3. **变异证红**（还原均按原始文件内容恢复）：
   - M1 `exec_gate_aurora` 跳过摘要比对（`false && d != cov.pay_digest`）：篡改负样本不再被拒（`篡改拒启ret=0`），`t_aurorafs_exec_elf` 精确 FAIL，整跑 `verdict: FAIL (rc=35)`；
   - M2 `read_chunk` 读盘数据填固定 `0xAA`（不拷真盘字节）：`read_chello=false` 且签名覆盖分支因盘头不符拒启，测试精确 FAIL，整跑 `verdict: FAIL (rc=35)`；
   - 还原后同一验证树复跑 **PASS(33)**。

### 实测中修正的实现与测试细节

- 原 `AuroraCursor::read_chunk` 每次只返回一个扇区内的部分（≤512B），ring3 按 4 KiB 块读文件时每 512B 都会重复做一次 superblock/root/header 校验；现改为单次调用循环跨扇区读满 `want`（局部推进 verifier，全部成功才写回游标），`t_aurorafs_user_write` 等既有读测试同步保持 PASS。
- ktest 的 SI 页 `args_off` 必须 >= `SI_OFF_HANDLES + 16*SI_DESC_BYTES = 280`（与 `rt::exec` 一致）：测试早期设成 96 会落入描述表空槽区间被 16 号按「空槽非零」正确拒绝；未启动成功的子进程已建线程，清理需走 18 号 `SYS_PROCESS_KILL` + 回收而非仅 `proc_discard`。实测 `chello` 的 musl `write(1)` 默认写串口成功，`main` 退出码为 **0**。

### 新发现与明确未做 / 未验证

- **新发现的底层容量瓶颈（重要，影响 P2 后续 S2.3/S2.4）**：`aurorafs.rs` 的 `ALLOC_BLOCKS = 128`，且 `host-aurorafs` 的 `CowAllocator<BLOCKS>` 位图上限为 `BLOCKS <= 256`（4×u64 位图）——卷可分配块最多 256 扇区（约 128 KiB，且含元数据）；实测往卷写 309 KiB 的 `busybox.elf`（约需 605 块）失败（`NoSpace` 导致 `write_bbox_ok=false`）。15.5 KiB 的 `chello` 可正常写入执行。**要让 BusyBox 全量与多文件 rootfs 真正落到 AuroraFS 盘上，必须先立 ADR 扩展分配器位图格式（如支持 2048–8192 块）并扩大 mkfs 镜像容量**；本片不混入磁盘格式变更，已登记 BACKLOG 与 `KNOWN-LIMITATIONS.md`。
- **未做**：boot 产品启动路径默认从 AuroraFS `/sbin/init` 自动起 PID1（当前 `main.rs` 的自启 PID1 仍用内嵌夹具，本片已证明 `/sbin/...` 路径读写与装载执行可行，boot 自启接线留作 P2 下一小步）；`PT_INTERP` / `ET_DYN` 动态链接（S2.5）；AuroraFS GPT `PARTUUID` 分区根（P1 已声明未支持）。
- **未验证**：完整 130 行判定矩阵未重跑；Miri、600s fuzz、真实掉电、VMware 与物理真机未验证。

