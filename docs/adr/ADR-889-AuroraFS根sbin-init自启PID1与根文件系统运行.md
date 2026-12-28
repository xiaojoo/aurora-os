# ADR-889：AuroraFS 根 `/sbin/init` 自启 PID1 与根文件系统运行（P2 出口判据）

状态：已采纳并验证（2026-12-28 使用者批准「按顺序执行」的第二步主线；实测读数见文末补记）
关联：ADR-131（ring3 装载与 16 号 `SYS_PROCESS_START`）、ADR-885（`rootfstype=aurorafs` 可写根与 R1 白名单判据）、ADR-886（AuroraFS 文件静态 ELF 执行与 `exec_gate_aurora`、P2 出口判据定义）、ADR-887（分配器位图 2048 块与默认卷生成）、ADR-888（`entry_count` 继承修复与 `aurorafs-ro` 恢复）、ADR-115（16 号签名覆盖执行闸）

## 一、目标与出口判据

P2 出口判据：「从真实磁盘 AuroraFS 根启动 PID1 `/sbin/init`、不经内核内嵌用户程序」。本片打通这一主线并做到可机器复核的强证据：

1. `/sbin/init` 的 ELF 字节**只存在磁盘卷上**，不由 `include_bytes!` 嵌进内核镜像；内核 ELF 二进制中不含该 ELF 文件字节序列（第二仪器断言 `kernel_elf.find(init_elf_bytes) == -1`）。
2. 卷上同时预置 `/bin/busybox`（308,848 B 静态 musl BusyBox）与 `/etc/MOTD.TXT`，构成多文件 AuroraFS rootfs。
3. boot 在该模式下从 AuroraFS 根卷读取 `/sbin/init` → `user::load_into` 映射进新进程 AS → 既有 16 号 `SYS_PROCESS_START` 启动（传 `argv[0]` 使 `exec_gate` 覆盖语义照常生效）→ PID1 在 ring3 中：
   - 从根文件系统读 `/etc/MOTD.TXT` 并逐字节核对预置内容；
   - 在根目录写 `/P2INIT.TXT`（22/23 号写路径）并经 98 号 `fsync` 落 COW 盘事务，关闭后重新打开读回逐字节一致；
   - 用 `rt::exec::load("/bin/busybox")`（经根命名空间 10/22 号读盘）+ `rt::exec::spawn` 启动 BusyBox 子进程，argv 为 `["/bin/busybox", "echo", "P2_BUSYBOX_FROM_DISK_OK"]`，等待并回收子进程，断言退出码为 **0**（子进程串口输出 `P2_BUSYBOX_FROM_DISK_OK`）；
   - 打印 `p2-init: VERDICT PASS` 并 `exit(0)`。
4. 内核在出 `verdict` 前等 PID1 收工并读取退出码：`clean` 判定条件并入「该模式请求时 PID1 必须以退出码 0 收工」，失败令 `clean=false`。**读盘失败、文件不存在、装载失败、启动失败或超时一律失败关闭，绝不静默回退内嵌 shell/hello。**

## 二、方案与改动面

### 1. `/sbin/init` 用户程序（`user/init/src/bin/p2init.rs`，非新 crate、非内嵌夹具）

- 放在既有 `aurora-user-init` 包的 `src/bin/p2init.rs`，`Cargo.toml` 声明 `[[bin]] name = "p2init" required-features = ["p2init-bin"]` 与默认关闭的 `p2init-bin` feature：不新增 workspace 成员（`crates.toml`、SBOM 包列表、workspace 包数均不变），不进 `kernel/fixtures/`（不碰 `check-assembly-fresh` 的 15 组夹具），不影响默认 `user/init` 的 `main.rs` 构建（原构建不传 `--features p2init-bin`，该 bin 不参与编译）。
- 构建命令（`tools/aurora.py` `ensure_aurorafs_pid1_image`）：`cargo build --target x86_64-unknown-none -p aurora-user-init --bin p2init --features p2init-bin`，`RUSTFLAGS = SHELL_RUSTFLAGS`（PIC + `user/shell/link.ld`），独立 `CARGO_TARGET_DIR = build/p2init-cargo-target`。产物复制为 `build/p2-sbin-init.elf`，宿主侧校验 `e_type == ET_EXEC(2)` 且无 `PT_INTERP`。
- **`user/runtime/src/lib.rs` 零改动**：`fsync(98)` 用本文件内联汇编 `int 0x80` 直接发起（句柄走 `rdi`），这样不会改动 runtime 库源码而触发 ADR-670 `check-assembly-fresh` 的 15 组内嵌 fixture ELF sha 漂移。PID1 内 `rt::exec` 代码链接进本 ELF，不占用 `user/init` 原有测试语义。
- `unsafe` 共 3 处（U1×1：`int 0x80` fsync；U5×2：从内核映射的只读 SI 页 `rt::handle_of_role` 读 Job/Log 句柄），按 AGENTS 纪律在 `docs/security/unsafe-whitelist.toml` 新增模块段 `user/init/bin/p2init`（U1=1、U5=2），同步 `unsafe-census.md` 汇总行与同名 `###` 章节。

### 2. 离线预置多文件（`crates/host-aurorafs/examples/mkfs.rs`）

- 不传新参数时**行为与输出逐字节不变**（`preseed_adds` 在 `adds.is_empty()` 时立即 `return Ok(())`，不打开命名空间、不做任何额外写盘；Python 默认严格校验器判据不变）。
- 新增可选重复参数 `--add <宿主文件> <卷内绝对路径>`：
  - 用包装 `CowAllocator<BITMAP_BLOCKS>`（2048 块）的 `CowNode`（实现 `NodeAllocator`）从初始已提交事务 `read_transaction` 的 `allocator` 记录 `restore_record` 恢复分配器（位图钉住元数据扇区，COW 绝不覆盖 superblock/record/树与数据块）；
  - 对每个文件的各级父目录（`/sbin`、`/bin`、`/etc`），若 `Namespace::mount` 后 `lookup` 不存在则用 `write::execute_mkdir` 建目录；随后用 `write::execute` 写入文件（自动继承 ADR-888 修复后的 `entry_count` 逻辑）；
  - 每次 COW 事务推进后重新 `Namespace::mount` 并 `ns.scan` 核对 `count == entry_count`、目标文件大小与源文件一致；任何一步失败非零退出，不产出不完整卷。
- `tools/aurorafs_image_verify.py` 增加可选开关 `--allow-extra`：独立 `allow_extra` 分支——活动槽允许 A 或 B（COW 交替后不再固定为 B）、根 `entry_count` 等于 B+ 树实际键数、`{/, /AURORA.TXT}` 存在，并对每个文件按其**真实数据头 generation** 校验 CRC32C、`payload_bytes == size_bytes`、数据扇区（含数据头扇区）在位图中全部置位，保留 `/AURORA.TXT` 600 B 内容核对及两槽 sb/record 配对与 popcount 检查。不带 `--allow-extra` 时原严格断言（槽 B、gen 8、固定 LBA）逐字未动。
- `tools/aurora.py` 的 `ensure_aurorafs_image()`：当 `AURORA_EXTRA_CMDLINE` 同时含 `rootfstype=aurorafs` 与 `init=` 时调用 `ensure_aurorafs_pid1_image()`（构建 `p2init`、生成 MOTD `AuroraFS rootfs MOTD: P2 disk init\n`、带 3 组 `--add` 调宿主卷生成器、跑 `--allow-extra` 校验）；其余情况走原默认逻辑不变。`tools/aurora.py` 行尾按仓库实测（`git ls-files --eol`）保持 **LF**。

### 3. 内核 boot 自启盘根 PID1（`kernel/src/main.rs` 的 `stage_init_user` 与 `verdict_and_exit`）

- 触发条件：`sid == 0`（`#[cfg(feature = "aurorafs-rw")]` 下取 `aurora_pid1_cmdline_path()`，非该特性或无 `init=` 时为 `None`），且 Limine cmdline 含合法 `init=<绝对路径>` 参数。不带 `init=` 时 `stage_init_user` 与 `stage_init_image()` 行为完全不变。
- 镜像读取：在 crate root（`main.rs`）新增私有函数 `aurora_pid1_read_kbuf(disk: &AhciDisk, path: &str, max_bytes: usize) -> Option<mm::KBuf>`（复用既有 `aurorafs::open` + `cursor.read_chunk` 读满 `stat.size` 字节到 `mm::KBuf::new(size, mm::MOD_BOOT)`；非堆分配、不受 `LARGE_MAX` 限制、RAII 在 `load_into` 同步拷完段后自动归还物理帧；`size == 0 || size > max_bytes` 返回 `None` 失败关闭）。`kernel/src/filesystem/aurorafs.rs` **零改动**——初版把该函数放 `aurorafs.rs` 会被 `check-module-interfaces` 抓到未登记的 `storage -> memory` 新依赖边（返回类型含 `memory::mm::KBuf`），移至 `main` 模块后消除该跨模块依赖边、不触碰架构依赖棘轮。内核**零新增 `unsafe` 块**。
- 调用处用局部 `pid1_kbuf: mm::KBuf` 持有连续物理页缓冲（块表达式内赋值后取 `as_slice()`），`load_into` 在 `begin_session_load` / `end_session_load` 作用域内同步完成。磁盘 PID1 模式下给 SI 写 `args_off=280`、`args_len=len+1` 的路径作 `argv[0]`，使 16 号 `exec_gate` 照常判签名覆盖。
- `started == 0` 后磁盘 PID1 模式下用 `sched::wait_for_proc(pid, ...)`（开中断有界等待，30 s 窗口）等收工，再调内核 `proc::proc_reap(pid)` 收尸归还槽位与额度；按 `code == Some(0)` 设置原子 `P2_PID1_OK` 并打印 `p2-pid1:` 结构化见证行（`P2_PID1_OK` 初值 `true`，仅本模式改写）。
- `verdict_and_exit` 的 `clean` 条件追加 `&& P2_PID1_OK`：本模式请求过但 PID1 未以 0 退出时，`clean=false` → `verdict: FAIL`（rc=35）。内核 ELF 不含 `p2init` ELF 字节（无 `include_bytes!` 内嵌）。

### 4. 会话 Job 额度与可写根 R1 判据（取证中发现并实测定因）

- **Job 页额度根因**：盘根 PID1 模式下，非 `pipe` 特性时 `main.rs` 会话 Job 原按 `s5_volume=false` 只给 `max_procs=2`、`max_pages=64`。实测 PID1 首跑 `busybox loaded bytes=308848` 后 `spawn` 返回 `err=-6`（`E_EXHAUSTED`）且内核无日志——定位到 `job_charge_pages` 超额静默返回 `E_EXHAUSTED`：BusyBox 三个 PT_LOAD 段（54 + 7 + 35 页）映射共需 **96 页**，超过 64 页额度。修复：当 `aurora_pid1_path.is_some()` 时 `wide_job=true`，会话 Job 给 `1024` 进程 / `4096` 页宽额度；`aurora_pid1_path` 为 `None` 时保持原 `s5_volume` 规则逐字不变。
- **R1 白名单判据**：`rootfstype=aurorafs` 把 `/` 切到口 2 AuroraFS 后，ADR-885 R1 已确认的 8 条假定 `/` 为 FAT 根的 ktest（`verify_aurora_root.R1_KNOWN_FAT_ROOT_FAILS`：`t_fs_open_ring3` / `t_fs_open_syscalls` / `t_fs_open_part_root` / `t_fs_open_node_syscall` / `t_fs_open_w_target_part` / `t_fs_open_node_lifecycle` / `t_fs_open_node_grant_failure` / `t_vfs_ro_esp`）预期失败，内核汇总 `verdict` 为 `FAIL`、qemu rc=35（ADR-885 `verify_aurora_root.py` 已确立同样结论）。因此正向脚本判据**不**误设 `verdict=PASS rc=33`，而是按 R1 同款纪律卡死：**失败集 ⊆ `R1_KNOWN_FAT_ROOT_FAILS`（零白名单外新增失败）+ `t_aurorafs_root_fstype -> ok` + `rootfstype: aurora root active port=2` + 无 panic/HANG + PID1 三判据全过**。内核 `P2_PID1_OK` 仍折入 `clean`（门控本身语义正确）。

## 三、验证矩阵与第二仪器（`tools/verify_p2_pid1.py` 可复跑）

统一用 `aurora.py` 的 `do_run(["aurorafs-rw"], timeout=300, accel="kvm")` 接线，`AURORA_EXTRA_CMDLINE` 按阶段设置。脚本 `finally` 中恢复默认 AuroraFS 卷，不泄漏预置卷给后续矩阵。支持 `--phase {pos,neg,regress,r1,m1,m2,m3,all}`。

1. **正向 `pos`**：预置 `/sbin/init`、`/bin/busybox`、`/etc/MOTD.TXT`，cmdline `rootfstype=aurorafs init=/sbin/init`：
   - 存在 `p2-pid1:` 且 `ok=true` 且 `Some(0)` 行；串口含 `p2-init: VERDICT PASS` 与 `P2_BUSYBOX_FROM_DISK_OK`；
   - `failed_set ⊆ R1_KNOWN_FAT_ROOT_FAILS` 且 `t_aurorafs_root_fstype -> ok`、无 panic/HANG；
   - **宿主机第二仪器对账盘字节**：`aurorafs_verify.py` 独立 `select_transaction` 选最新已提交事务，解 B+ 树/inode/数据头/payload CRC32C 与 32 字分配器位图：
     - 卷上 `/sbin/init` 字节与 `build/p2-sbin-init.elf` sha256 一致，且内核 ELF 不含该 ELF 字节序列；
     - `/bin/busybox` 与 `kernel/fixtures/busybox.elf` 逐字节一致；
     - PID1 新写的 `/P2INIT.TXT` 存在、CRC32C 通过、内容与 `P2_INIT_WROTE_THIS_ON_DISK\n` 逐字节一致、其数据扇区在分配位图中全部置位、位图 popcount == `used`；
     - manifest `entry_count` 等于 B+ 树非墓碑键数。
   - 第二仪器以 `select_transaction` 选最新已提交事务为准（而非硬编码初始 gen=8 或初始 LBA），因为 ktests（`t_aurorafs_root_fstype`）与 PID1 写盘会把卷推进多个 COW 代次，检查最新根比检查旧槽覆盖更强。
2. **N1 负样本 `neg`**：默认卷（无 `/sbin/init`，临时替换 `aurora.ensure_aurorafs_image` 避免重造预置卷）配同 cmdline，跑**同一内核 ELF**。判据：`v == "FAIL"`、`rc == 35`、无 `p2-init: VERDICT PASS`、含「盘根读取失败 + 不回退内嵌」拒绝行。
3. **默认回归 `regress` 与 R1 对照 `r1`**：
   - `regress`（无 `AURORA_EXTRA_CMDLINE`）：`v == "PASS"`、`rc == 33`、`t_aurorafs_root_fstype -> ok` 且 `root_aurora=false`、无 `p2-pid1:` 行；
   - `r1`（仅 `rootfstype=aurorafs`，无 `init=`）：根切口 2 AuroraFS、`t_aurorafs_root_fstype -> ok`、失败集不越白名单、**无 `p2-pid1:` 行**（证明不触发盘根 PID1）。
4. **变异证红（每条自动写回原始字节并复绿）**：
   - **M1（盘根读盘路径变异）**：`main.rs` 中 `aurora_pid1_read_kbuf(&disk, p, ...)` 的路径实参强制改为 `"/AURORA.TXT"` → 正向 `pos` 判据变红（读到 600 B 文本导致 `load_into` 失败、`pid1_ok=False`）；还原 `main.rs` 后 `pos` 复绿；
   - **M2（静默回退内嵌变异）**：`main.rs` 强制 `aurora_pid1_path` 恒为 `None`（静默忽略 `init=`、回退内嵌 `stage_init_image()`）→ N1 判据变红（失去拒绝回退日志、不再失败关闭拒绝）；还原后 N1 复绿；
     - 注：最初设想的「短路 `clean` 中 P2 门控使 N1 变 PASS(33)」在本仓库被 R1 白名单 8 条用例遮蔽（R1 下 `clean` 本就为 false），故改为直接变异**失败关闭/回退语义**本身，证据更直接、不被遮蔽。
   - **M3（用户侧 BusyBox 子进程依赖变异）**：`p2init.rs` `BB_PATH` 改为 `"/NO_BB.ELF"` 重编预置卷（内核 ELF 不变）→ PID1 `busybox load failed`、退出非 0，`pos` 判据变红（`pid1_ok`/`init_pass`/`bb_out` 全 False）；还原后 `pos` 复绿。
5. **门禁与 unsafe**：`aurora.py check` 56/56（含 `check-unsafe` 白名单双向计数与 `###` 段集合对账、`check-module-interfaces`、`check-assembly-fresh`）。

## 四、未做与风险

- 盘根 PID1 仅在显式 cmdline 请求 `rootfstype=aurorafs` + `init=<绝对路径>` 时启用，不改变默认 FAT 根产品行为，也不改变未指定 `init=` 时的 R1 行为。
- 预置 rootfs 目前是构建期离线写入最小三文件集（`/sbin/init`、`/bin/busybox`、`/etc/MOTD.TXT`），不是通用发行版打包器；通用根文件系统打包与更多用户态服务自启属后续切片。
- BusyBox 子进程的 fd 0/1/2 预置依赖内核 `preset_std_for` 的默认绑定（本片验证到子进程 stdout 串口输出与退出码 0）；交互式 shell 管道/作业控制接入 AuroraFS 根下的 `/bin/sh` 属后续切片。
- Miri、fuzz、多核并发压力、真机 M7 未在本片重跑或验证。

## 五、实测补记（2026-12-28）

### 1. 验证环境与门禁读数

- 开发在 Windows 隔离 worktree `H:\aurora-os-p2step`（分支 `feat/adr-889-sbin-init`，基线 `fd1c6c1e`）；编译与 QEMU 验证在 WSL2 **KVM**（`accel="kvm"`，`/dev/kvm`）副本 `/root/p2cap-verify` 执行。每轮取证/变异前后均核对 Windows 与 WSL 相关源码字节一致，变异后用备份原始字节写回还原。
- **`aurora.py check` 56/56（exit=0）**：含 `check-unsafe`、`check-module-interfaces`、`check-assembly-fresh`（15 组夹具零漂移）、`check-doc-numbers`（未改基线快照）、`check-capacity-baseline`、`check-syscall-abi-arms`。
  - 过程中发现的真实门禁拦截及处理：初版把读取辅助函数 `read_file_to_kbuf` 放在 `kernel/src/filesystem/aurorafs.rs` 并返回 `memory::mm::KBuf`，导致 `check-module-interfaces` 精确报红（`storage.dependencies` 多 `['memory']`、`memory.allowed_callers` 多 `['storage']`、环内新边 `storage->memory` 未登记棘轮）。按「不顺手改架构依赖边界」原则，将该函数作为私有函数 `aurora_pid1_read_kbuf` 移入 crate root（`main.rs`），`aurorafs.rs` 恢复 HEAD 零改动，随后 `check` 56/56 全绿。模块移动后已重跑正向 `pos` 与 M1 变异复验，全部通过。
- **`host-aurorafs` 宿主测试 195/195**（0 failed，与 ADR-888 基线持平；本片只改 example `mkfs.rs`，未改 lib 测试面，未改 `docs/BASELINE.md`）。
- 内核 `cargo build --features aurorafs-rw` 仅保留 2 条**既有**警告（`kernel/src/ktests/storage/aurorafs.rs:2146` `start_ret` 与 `:2327` `bb_lba` 未读赋值），本片新增代码**零新增 warning**；用户态 `aurora-user-init` 默认构建（不传 `--features p2init-bin`）通过，只编译原 `bin "init"`，`p2init` 的 `required-features` 隔离生效；`Cargo.lock` 未变化。

### 2. QEMU 七阶段结果（`tools/verify_p2_pid1.py`）

首轮 `--phase all`（`P2-PID1 ALL RESULTS: {'pos': True, 'neg': True, 'regress': True, 'r1': True, 'm1': True, 'm2': True, 'm3': True}`，`exit_code=0`，日志 `/root/p2cap-verify/build/verify-p2-pid1/all.log`）全部通过；随后因函数位置调整（`aurorafs.rs` → `main.rs` 私有函数）重跑 `--phase pos` 与 `--phase m1` 亦全部 PASS（`re-pos exit=0`、`re-m1 exit=0`），且还原后 ELF sha 与正向轮完全一致。

- **正向 `pos`**：
  - PID1 三判据全真：`pid1_ok=True`、`init_pass=True`（`p2-init: VERDICT PASS`）、`bb_out=True`（子进程输出 `P2_BUSYBOX_FROM_DISK_OK` 且退出码 0）；`extra_fails=[]`。
  - 内核 ktest 失败集恰好等于 `R1_KNOWN_FAT_ROOT_FAILS` 8 项（`t_fs_open_ring3`、`t_fs_open_syscalls`、`t_fs_open_part_root`、`t_fs_open_node_syscall`、`t_fs_open_w_target_part`、`t_fs_open_node_lifecycle`、`t_fs_open_node_grant_failure`、`t_vfs_ro_esp`），内核汇总 `verdict=FAIL`、QEMU `rc=35`（与 ADR-885 R1 形态一致，`clean` 受 R1 影响，但 `P2_PID1_OK=true` 已单独断言）。
  - 最终正向内核 ELF sha256（私有函数移入 `main.rs` 后）：**`2cc5f583b908c87113460db436946b062574d5cf44212be3b6d9d2a897d8d483`**（首轮函数在 `aurorafs.rs` 版本为 `cbf7f69afe25497b24e37c41c127490f392abb4a779ec7dddb07a14937fb31ab`）。
  - 盘根 `/sbin/init` ELF：**25,176 B**，sha256 **`712e0e0f92a4ee72630d46963f75b0ea89207144e4362524da101aaf90a62905`**，与 `build/p2-sbin-init.elf` 完全一致，且内核 ELF 中不含该字节序列；`/bin/busybox` 与 fixture 逐字节一致。
  - 宿主机第二仪器（独立解最新已提交事务）：`/P2INIT.TXT` 内容与 `P2_INIT_WROTE_THIS_ON_DISK\n` 一致、CRC32C 与数据扇区位图全过、位图 popcount 与 `used` 一致；manifest `entry_count` 与非墓碑树键数一致（留档样本 `gen=27`、`total_keys=18`、`marker_lba=1405`；不同轮次 gen 随 COW 事务推进而定，第二仪器按最新选中事务核对，不写死 gen）。
- **N1 负样本 `neg`**：默认卷（无 `/sbin/init`）+ `init=/sbin/init`，同一内核 ELF 跑出 `v=FAIL, rc=35`，无 `p2-init: VERDICT PASS`，有「盘根读取失败 / 不回退内嵌」拒绝行（`no_fallback=True, refused_log=True`）。
- **`regress` 与 `r1`**：`regress`（`aurorafs-rw` 无 cmdline）`PASS(33)` 且 `root_aurora=false`、无盘根 PID1；`r1`（仅 `rootfstype=aurorafs`）`t_aurorafs_root_fstype -> ok`、`extra_fails=[]`、无 `p2-pid1:` 行；此外补测默认**无特性档** `do_run([], accel="kvm")`：`PASS(33)`、ktests **118/118**。
- **离线生成器兼容性实测**：不带 `--add` 时，ADR-889 版生成器与真 HEAD（`fd1c6c1e`）原版生成器产物**逐字节一致**（1,048,576 B，sha256 **`43aaff35883f983ea2f0f9beaaf4e3b6feb63dcf90e4e6d2e507c54893e134da`**）。

### 3. 变异证红汇总

- **M1（读盘路径改向 `/AURORA.TXT`）**：初轮与函数搬迁后重验均精确变红。最终重验读数：变异体内核 ELF sha `28f331920f6dc5c92b133c2b91b53ec2b92736c83305ecefe39c06b254ec353f`，`pid1_ok=False, init_pass=False, bb_out=False`（`red_on_mutant=True`）；写回原始字节还原后重编内核 ELF sha 恢复为 `2cc5f583b908c87113460db436946b062574d5cf44212be3b6d9d2a897d8d483` 并复绿 `pid1_ok=True`（`green_after_restore=True`）。
- **M2（强制 `aurora_pid1_path=None` 静默回退内嵌 `stage_init_image()`）**：N1 负样本判据变红（`refused_log=False`，失去失败关闭拒绝行为）；还原后 N1 复绿（`no_fallback=True, refused_log=True`）。
- **M3（`p2init.rs` `BB_PATH` 改为 `"/NO_BB.ELF"` 重编预置卷）**：PID1 打印 `load failed`/`spawn` 失败诊断，退出非 0，`init_pass=False, bb_out=False` 使 `pos` 判据变红；还原 `p2init.rs` 后 `pos` 复绿。

### 4. 未验证与边界

- 未重跑官方默认 TCG 完整判定矩阵（仓库已知 S0.4 `proc_kill` HANG、PIT latch 等未关闭欠账原样保留，本片未触碰 `sched` 与中断/计时逻辑）；未跑 `fs-open,aurorafs-ro` 矩阵行回归（本轮未改 `aurorafs.rs`/`handle.rs` 代码面，`check` 门禁全绿）。
- 未跑 Miri / fuzz、多核并发信号压力、真实掉电、VMware 与物理真机 M7。
- AOCI 索引收尾在合入 `main` 后执行并如实记录结果。
