# ADR-884：裸状态区 ESP 宿主绑定与可写卷 `/w` 统一目标

状态：已采纳（2026-12-28 立项，代码实现中；实测读数以文末补记为准）
关联：ADR-078（GPT 只读解析与裸保留 LBA 约定）、ADR-111（FAT 写方向与 `fs-rw`）、ADR-114（VFS 挂载表 `/w`）、ADR-883（统一块源视图与 `root=PARTUUID/UUID` 根挂载）

路线归属：`build/design/Aurora-OS-长期架构演进方案.md` 阶段 P0 出口收口（S0.2/S0.3/S0.4）

## 一、背景与实测证据（为什么要做）

ADR-882 与 ADR-883 解决了 VMware 30 端口 AHCI 拒认与按 `PARTUUID`/`UUID` 挂载 GPT 分区根，但 P0 出口判据还剩两条未闭环：

1. **裸状态区把「第一块带 `EFI PART` 的 SATA 盘」误当引导盘，往用户数据盘的固定裸 LBA 读/写。**
   - 现状：`state_store` 的 `scan`/`read_body`/`write_slot`/`write_crash`/`write_log`/`wipe` 共 6 处全部取 `ahci::boot_port()`，固定读写 `STATE_START_LBA = 264_192` 起 8 个槽（扇区）。`boot_port()` 只检查「LBA1 头 8 字节是 `EFI PART`」，**不区分该分区是不是 EFI System Partition（type GUID `C12A7328-F81F-11D2-BA4B-00A0C93EC93B`），也不校验状态窗口是否落在未分配空隙或物理盘容量内**。
   - 真 VMware Workstation Pro 26 实测（证据 `build/evidence-adr883/vmware-partuuid-port1-serial.log`）：Limine 从光驱 ISO 引导时，AHCI 磁盘列表里没有光驱，于是 `boot_port()` 选中挂在口 1 的 GPT 数据盘 `sata1-gpt.vmdk`（`EBD0A0A2-...` 基本数据分区，根挂在它的分区 1 `base=2048 last=69111`）。串口原样记录：
     - `state: 种类 1 没有有效记录（8 个槽不可用），按最坏情况处理`
     - `boot: 状态区读不到 NoValidSlot`
     - `boot: 模式=Safe 读到的连续失败=3 阈值=3 读不到=true`
     - `boot: 落盘 区LBA=264192 槽=0 ... failed=4` —— **往一块用户数据盘的 LBA 264192 写入了 512 字节状态记录**（该盘当次该 LBA 恰好落在 GPT 未分配空隙才没毁文件；换成自定义分区布局，LBA 264192 落在 FAT 数据区里就会被直接踩坏）。
   - ADR-883 实施期还实测过更早的 64 MiB GPT 盘（仅 131,072 扇区）挂在低口：LBA 264192 超出物理盘容量，越界读触发 AHCI `recover` 重试预算耗尽，健康数据盘被置为 `Quarantined`（`计数写不回盘 Io(Quarantined)`），随后 `root=` 因只扫 `State::Running` 口而漏掉根盘。
2. **可写挂载 `/w` 的「读」与「写」目标不同源，且写路径硬编码口 4 整盘。**
   - `fs_open::open`/`open_node_product` 解析 `/w` 走 `MOUNTS` 表项的 `m.port`（`part` 恒为 `None`）；而 `user.rs` 的 `sys_fs_create`（70）、`sys_fs_unlink`（71）、`sys_file_append`（80）以及 `main.rs` 桌面/coredump 写路径直接调用 `fs_rw::mount()` 与 `fs_rw::disk()`。
   - `fs_rw::disk()` 返回的是写死的 `static DISK: AhciDisk = AhciDisk { port: 4 }`。即便把 `/w` 指向 GPT 分区，`create_in_dir`/`unlink_in_dir`/`append_in_dir` 若拿整盘 `AhciDisk` 写相对 LBA，就会**把分区内偏移直接当成整盘 LBA 写穿到分区外**。
   - 用户在 VMware 里如果把可写 FAT 卷挂在 `sata0:4` 以外的常规位置，不改源码重编就无法使用 `/w`。

## 二、裁决（主流模型）

### 决策 1：裸状态区宿主只绑「含 ESP 分区的 GPT 盘 + 未分配窗口」，无合法宿主则禁读写

UEFI/主流 OS 的共识是：**固件与引导器的持久元数据属于引导介质（ESP 所在盘），不属于碰巧排在最前的数据盘**。裸保留扇区只有在「不属于任何分区、且在 GPT 声明的可用未分配区间与物理容量之内」时才允许写入。

1. 在 `fs_open.rs` 提供纯函数 `state_window_free(first_usable, last_usable, window_start, window_sectors, overlaps_partition) -> bool`：
   - `window_sectors == 0` 或 `overlaps_partition` ⇒ `false`；
   - `window_start >= first_usable`；
   - `window_start.checked_add(window_sectors)` 不溢出，且末端扇区 `end_excl - 1 <= last_usable`。
   - 因为 GPT 头的 `last_usable` 已经小于备份 GPT 头 `alternate_lba` 且在物理盘尾之内，满足以上条件即同时证明「在物理容量内」和「在 GPT 未分配可用空隙里」，不会发越界 I/O，也不会踩任何分区数据或备份 GPT。
2. 在 `fs_open.rs` 提供 `find_state_host_port(online_ports: &[u8]) -> Option<u8>`：按 `online_ports` 顺序扫 `gpt::scan` 成功的 GPT 盘，仅当该盘至少有一个非空 **ESP type GUID** 条目，且状态窗口满足 `state_window_free`（`gpt::scan` 回调中直接检查每个非空条目是否与 `[STATE_START_LBA, STATE_START_LBA + STATE_SECTORS)` 相交，不分配条目表、不扩大栈缓冲）时返回该口。否则返回 `None`。
3. `state_store` 新增三态绑定（两个 `AtomicU8`/`AtomicU32`，单写者 boot 期绑定，**不新增锁**）：
   - 未绑定（默认 0）：回退 `ahci::boot_port()`，保留早期/ktest 兼容行为；
   - 已绑定指定口（1）：所有 6 处块 I/O 统一走 `target_port()` 返回的绑定口（产品路径与 ktest 写同一宿主口，不分叉）；
   - 确认无合法状态宿主（2）：所有 6 处块 I/O **不发任何 AHCI 命令**，直接返回 `Err(StoreError::NoValidSlot)`。
4. `main.rs` 的 `stage_storage_guard_crash` 在 `ahci::init()` 之后、`boot_guard::decide()` **之前**执行宿主解析：找到则 `state_store::bind_host(port)`，找不到则 `state_store::disable_host()` 并打一条独立诊断行 `state: 无 ESP 未占用状态窗口宿主，禁读写裸状态区`。
5. **不改 §9.4 `boot_guard` 既定语义**：无合法状态宿主时 `read` 仍返回 `Err(NoValidSlot)`，`boot_guard` 仍按手册 §9.4「读不到就是最坏情况」进入 Safe 模式（与当前 VMware 实测模式一致，不翻转任何已裁决阈值/安全模式语义），区别是**零字节写入数据盘、零越界 I/O、不会把数据盘打进 Quarantine**。安装器落地（S3.1）后，硬盘 ESP 引导的盘天然满足条件，状态区正常持久计数。

### 决策 2：`w=PARTUUID=` / `w=UUID=` 选可写卷，缺省行为逐字不变，失败一律失败关闭到空区间

1. `root_arg.rs` 新增纯函数 `parse_w(cmdline) -> Result<RootSelector, RootArgError>`，识别 `w=PARTUUID=` 与 `w=UUID=`，复用既有 `RootSelector` 类型与格式错误分类；规则与 `parse` 完全对称（未出现 `w=` 返回 `Ok(RootSelector::Default)`，多次 `w=` 后写覆盖前写、末次非法返回 `Err`）。`root_arg.rs` 再新增纯函数 `ranges_overlap(a_first: u64, a_last: u64, b_first: u64, b_last: u64) -> bool`（闭区间相交，空区间 `a_last < a_first` 不相交）。
2. `fs_rw.rs` 保留 `pub const PORT: u8 = 4;`（`check-fat32-ports` 与全部默认夹具不变），增加运行期 `w_port()`/`w_part()`/`set_w_target(port, part)`（原子存区间，与 `fs_open` 的 `ROOT_PORT`/`root_part` 同一单写者契约）。
3. `fs_rw.rs` 新增零字段视图 `pub struct RwViewDisk;` 实现 `Block`：每次 I/O 按当前 `w_port()`/`w_part()` 构造局部 `AhciDisk`（`w_part=None`）或局部 `PartitionView`（`Some(pt)`）并完整转发 `read_sectors`、`write_sectors`、`flush`、`read_modify_write`（带 `fs-rw`/`fs-ro` cfg）、`ensure_readable`、`disk_key`、`volume_cache_salt`。`fs_rw::mount()` 改为 `ReadOnlyFs::mount(&W_DISK)`、`fs_rw::disk()` 返回 `&W_DISK`（`static W_DISK: RwViewDisk`）。
   - 效果：`user.rs` 三个写 syscall、`write_root_file`、coredump、`main.rs` 所有既有 `fs_rw::mount()`/`fs_rw::disk()` 调用**一行都不用改**就自动落到同一个 `w` 目标与分区边界；`w_part=None` 且 `w_port=4` 时与旧静态 `AhciDisk` 行为逐位等价（`volume_cache_salt` 仍为 0）。句柄写路径通过 `fs_open` 的 `/w` `part` 传参同步走 `PartitionView`。
4. `fs_open.rs` 的 `open` 与 `open_node_product` 对 `/w` 挂载点的 `port`/`part` 改为取 `fs_rw::w_port()`/`fs_rw::w_part()`（其余前缀逻辑不变），消除「读打开走表项、写创建走 `fs_rw`」的双份答案。
5. `apply_w_selector` / `boot_w_cmdline`（`fs_open.rs`）：
   - `Default`：保持口 4 整盘，不改任何原子值（或显式重置为默认）。
   - `PartUuid`：在 `online_ports` 扫 GPT 匹配唯一 `unique_guid`；`FatVolId`：复用 `fat_volid_match` 扫整盘与前 8 个非空 GPT 分区，唯一命中。候选必须与当前 `/` 根区间不重叠：若候选口等于根 `port()` 且其 LBA 区间与根区间（根 `part=None` 视为 `0..=u64::MAX`）经 `ranges_overlap` 相交，则拒绝（防止 `/w` 可写挂载绕过只读根边界或自写自读串卷）。
   - 候选分区（或整盘）必须能通过 `ReadOnlyFs::mount` 挂载为 FAT32（防止把非 FAT 分区挂上 `/w` 后被格式化写坏）。
   - **失败关闭**：显式 `w=` 解析失败、找不到、多命中（歧义）、与根重叠或非 FAT32 时，调用 `fail_closed_w(reason)` 把 `w` 目标设为 `(原口, Some(Partition { base: 1, last: 0 }))` 空区间并打 `w-resolve: FAILED reason=... fail-closed`，使 `/w` 的所有读/写/RMW 在 `PartitionView` 层以 `BeyondPartition` 拒绝，**绝不回退写到口 4 可写卷**。成功时打 `w-resolve: ok kind=... port=... has_part=... base=...`。

## 三、明确不做（边界声明）

- 不修改 `state_store` 的 `STATE_START_LBA`/`SLOT_BYTES`/`N_SLOTS` 常量与记录编码格式；不改 `boot_guard` 阈值、Safe 模式判定与恢复语义；不改 `ahci::boot_port()` 全局语义（避免波及签名包/TUF 既有判据）。
- 不开放 NVMe/virtio 的状态区裸写；`root=`/`w=` 本片仍只扫 `online_running_ports()` 给出的 AHCI 口（NVMe/virtio GPT 扫描与 `/aurora` 可写根留后续 ADR）。
- 不新增 syscall 号、不新增锁、不改锁序、不拆新 crate（`root_arg.rs` 宿主测试复用已有 `crates/host-blocksrc`）。
- 不在本片解决「光驱引导时状态区不可持久导致每次进 Safe 模式」——该行为符合 §9.4「无状态区即按最坏情况」裁决；解决它的正路是 S3.1 硬盘 ESP 引导部署。

## 四、测试、门禁与变异证红计划

1. **宿主测试（`crates/host-blocksrc`）**：`parse_w` 缺省/`PARTUUID`/`UUID`/多次后写覆盖/末次畸形报错/非 `w=` token 忽略；`ranges_overlap` 空区间、端点相接、包含与不相交边界。
2. **内核 ktest**：
   - 默认档新增纯判据用例：覆盖 `state_window_free`（容量内未占用、越界超 `last_usable`、低于 `first_usable`、与分区相交、算术溢出、0 扇区）与 `state_store` 绑定模式切换（`bind_host`/`disable_host` 后 `target_port` 行为，测后恢复原绑定）。
   - `fs-open`/`fs-rw` 相关档新增用例：`w=` 绑定分区后 `fs_rw::mount()`/`fs_rw::disk()`/`fs_open::open("/w/...")` 读到同一分区内已知文件，且写越出分区边界返回 `BeyondPartition`；与 `/` 根重叠时 `w` 失败关闭且原口 4 卷未被写入；测后恢复原 `w` 目标。
3. **变异证红（每条新判据至少一条）**：
   - 宿主：`parse_w` 忽略末次非法错误（退回 Default）→ `cargo test` 变红（rc=101）后还原；
   - 内核纯判据：`state_window_free` 删掉 `overlaps_partition` 拒绝条件 → 内核 ktest 变红（FAIL 35）后还原；
   - 状态宿主端到端/运行期：注入「无 ESP 宿主时仍回退 `ahci::boot_port()` 写数据盘」变异（临时改 `disable_host` 不置禁用模式）→ 验证数据盘裸 LBA 被写或状态禁写断言变红后还原；
   - `/w` 分区隔离：临时让 `RwViewDisk::write_sectors` 绕过 `PartitionView` 直接写 `AhciDisk` 整盘（或 `apply_w_selector` 去掉根重叠拒绝）→ 新 ktest/边界判据变红后还原。
4. **门禁与矩阵**：WSL 独立 LF 副本跑 `do_build` + `aurora.do_check(elf)` 保持 56/56；默认与 `fs-open`/`fs-rw` 相关档 QEMU `run`/`ktests` 全绿；合入后在最新 `main` 冻结源码树、无并行负载下独跑完整 `python3 -u tools/aurora.py test --accel kvm --timeout 300`（S0.4），偏差项按同 ELF 单跑复核。

## 实施与实测补记

> 实施归属修正（编码期按既有 feature 门与模块 DAG 校准）：`gpt` 纯解析模块改为无条件编译，`state_window_free`/`find_state_host_port` 落在 `filesystem/gpt.rs`（`storage` 模块内，避免新增 `diagnostics -> storage` 依赖边），默认档同样启用状态宿主保护；`w` 目标原子状态放在 `fs_open.rs`（因 `fs-rw` 蕴含 `fs-open`），由 `fs_rw::RwViewDisk` 转发读取；状态区宿主绑定在所有档 `boot_guard::decide()` 前执行。

## 实施与实测补记（2026-12-28）

### A. 实施归属与门禁对账（按代码实况校准，语义不变）

- `gpt` 纯解析模块（零 unsafe、零分配）改为无条件 `pub mod gpt;`；纯函数 `state_window_free` 与选口函数 `find_state_host_port` 放在 `filesystem/gpt.rs`（`storage` 模块内），`state_store`（`diagnostics` 模块）只保留三态绑定与 `target_port()`（6 处块 I/O 入口统一改走 `target_port()`），避免新增 `diagnostics -> storage` 模块依赖边。窗口参数（`STATE_START_LBA` 与槽字节换算扇区数）由 `main.rs` 从 `state_store` 常量原样传入，`fs_open`/`gpt` 均不反向依赖 `diagnostics`。
- `w` 目标原子状态（`w_port()`/`w_part()`/`set_w_target()`）放在 `fs_open.rs`（因 `fs-rw` 蕴含 `fs-open`，单向依赖干净），`fs_rw::RwViewDisk` 每次操作读取并构造局部 `PartitionView` 转发全部块方法（含 RMW 与缓存盐）；`fs_rw::mount()`/`disk()` 统一返回 `W_DISK`/`mount(&W_DISK)`，因此 `user.rs` 三个写 syscall、`write_root_file` 与桌面路径**零改动**自动同源。`open`/`open_node_product` 的 `/w` 分支改读 `w_port()/w_part()`，句柄层拿到同一 `part`。
- 实测踩出的一个时序细节：`ahci::init()` 只初始化 HBA，各口 `start_port` 在随后的 `enumerate()`/`boot_port()` 内完成。若在 `boot_guard::decide()` 前直接调只筛 `State::Running` 的 `online_running_ports()`，会拿到空列表误禁状态区，进而触发 Safe 模式只起口 0、连带口 5 测试失败。修法：绑定前先调 `let _ = ahci::boot_port();` 预热端口枚举（与下一步 `decide()` 本来就会调的是同一函数），再取在线口列表。另用 Python tar 增量同步 WSL 时曾因 `TarInfo.mtime` 默认 0 导致 Cargo 复用旧 ELF，验证脚本一律显式设当前 mtime/`touch`。
- 门禁对账：`host-blocksrc` 由 13 增到 17（`parse_w` 3 条 + `ranges_overlap` 1 条），`host_tests` **1767→1771**（`BASELINE.md` 与 `baseline-snapshot.json` 已用生成器 `--write`/`--check` 对账）；`module-interfaces.toml` 同步新增 `public_api`/`test_targets`，环内棘轮 `"diagnostics->driver"` 由 **15 收紧到 10**（`state_store` 内 6 处 `ahci::boot_port()` 收口到 `target_port` 减少了 `ahci::` 行）；`check-module-interfaces`/`check-interface-change`/`check-doc-numbers` 及全部 **56 道门禁绿（rc=0）**。
- 新增可复现脚本 `tools/verify_writable_root_w.py`（W1–W4 四场景 + 宿主机 sha256/裸扇区第二仪器）。内核 ktest 同步修正一处既有不同源写法：`t_fs_rw_write` 原先 `fs = fs_rw::mount()` 而 `disk = AhciDisk { port: fs_rw::PORT }` 写死口 4，已改为 `disk = fs_rw::disk()`，期望 RMW 盘内 LBA 补上 `w_part().base`（默认口 4 整盘时数值逐位不变），并在 `t_fs_open_w_target_part` 增加 `RwViewDisk` 越界写必须返回 `BeyondPartition` 断言。

### B. 测试与 5 组变异证红（WSL2 KVM，实测）

- 宿主：`host-blocksrc` **17/17** PASS。
- QEMU 三档（私有 LF 副本）：
  - 默认档 **PASS(33)**，`t_state_host_window_binding -> ok`，串口 `state: 状态区宿主绑定 ESP 口0`、`boot: 模式=Normal`、健康清零落盘正常；
  - `fs-open` 档 **PASS(33)**，`t_fs_open_part_root` 与 `t_fs_open_w_target_part` 均 `-> ok`，`模式=Normal`；
  - `fs-rw` 档 **PASS(33)**（220 个 ktest 输出 ok、0 失败），`模式=Normal`。
- 5 组变异（全部变红后按原字节 sha256 核对还原并复绿，日志存 `build/evidence-adr884/`）：
  1. M1（宿主）：`parse_w` 吞掉末次非法错误回退 Default → `cargo test` 非零退出（rc=101），`w_last_bad_value_is_error_not_default` 精确 FAIL。
  2. M2（状态窗口）：`state_window_free` 去掉 `overlaps_partition` 拒绝 → 默认档 QEMU `FAIL(35)`，`t_state_host_window_binding` 红。
  3. M3（状态宿主禁用）：`disable_host` 只置模式 0 假禁用（回退 `boot_port`）→ 默认档 QEMU `FAIL(35)`，`t_state_host_window_binding` 的 `NoValidSlot` 断言精确咬住。
  4. M4（根重叠拒绝）：`w_overlaps_root` 恒 false → `fs-open` 档 QEMU `FAIL(35)`，`t_fs_open_w_target_part` 红。
  5. M5（`RwViewDisk` 分区边界）：`with_view` 忽略 `w_part` 直接用整盘 `AhciDisk` 转发 → `fs-rw` 档 QEMU `FAIL(35)`，`t_fs_open_w_target_part` 的 `BeyondPartition` 越界写断言红。

### C. `/w` 端到端四场景（`tools/verify_writable_root_w.py`，QEMU 官方 `fs-rw` 盘拓扑 + 口 1 加挂双分区 GPT 盘）

- **W1**（`w=PARTUUID` 指口 1 GPT 分区 2，分区 2 与口 4 标准可写卷同夹具形状）：`w-resolve: ok kind=PARTUUID port=1 has_part=true base=69632`；`t_fs_rw_write -> ok`；GPT 分区 2 字节发生真实写入变化（`p2_sha_changed=True`），而**口 4 官方可写卷 sha256 跑前跑后逐字节未变**、GPT 分区 1 sha256 未变、GPT 盘裸 LBA 264192 扇区仍全 0，状态区绑定口 0 ESP 引导盘。
  - 已知测试夹具限制：在 `fs-rw` 档注入 `cmdline:` 后，ISO `/limine.conf` 与内核 `include_bytes!` 参考 `limine.conf` 必然相差该行，`t_vfs_ro_esp` 的 `字节同` 比对因此失败（与 `/w` 功能无关）；W1 判据明确要求**除 `t_vfs_ro_esp` 外失败用例数为 0**。
- **W2**（缺省 `w=` 对照）：无 `w-resolve: ok`，全量 ktests `PASS(33)`。
- **W3**（不存在 `PARTUUID`）：`w-resolve: FAILED reason=NotFound fail-closed` 出现，无 `w-resolve: ok`，**口 4 标准可写卷 sha256 逐字节未变**（证明失败关闭绝不回退偷写口 4），无 panic/#DF。
- **W4**（`w=` 与 `root=` 指同一分区）：`w-resolve: FAILED reason=OverlapRoot fail-closed` 出现，GPT 分区 1 sha256 未变。

### D. 真 VMware Workstation Pro 26 实测

- **跨重启落盘与分区隔离（`fs-rw` 档临时测试 VM，`w=PARTUUID` 指口 2 GPT 分区 2，口 4 挂干扰可写卷）**：串口 `w-resolve: ok kind=PARTUUID port=2 has_part=true base=69632`，`t_fs_rw_write -> ok`；`state: 无 ESP 未占用状态窗口宿主，禁读写裸状态区`。硬关机后用 `qemu-img convert` 将 `.vmdk` 转 raw 并用内核外独立 FAT32 解析器 `aurora.fat32_host_volume` 读卷：分区 2 的 `LOG.TXT[8..12]` 由原始夹具字节 `4a6d90bb` 变为 **`deadbeef`**；再启动第二次、赶在 ktest 重写前硬关机后再次解析，分区 2 的 `deadbeef` 仍完整保留（跨两轮硬关机持久）。同时：分区 1 sha256 逐字节未变、GPT 数据盘裸 LBA 264192 全 0、口 4 干扰卷整卷 sha256 逐字节未变。（口 4 干扰卷最初拷贝自此前跑过测试的 `fat32-rw.img` 副本，其原始 `LOG.TXT[8:12]` 恰好已是 `deadbeef`，本次跑后整卷 sha256 未变，不受影响。）
- **桌面交付 VM（`desktop-ui,fs-rw` 内核，`sata0:1` 挂双分区 GPT 盘，`root=PARTUUID=<分区1>` + `w=PARTUUID=<分区2>`，口 4 另挂对照 FAT 卷）**：真 VMware UEFI 启动一次通过，`root-resolve: ok kind=PARTUUID port=1 base=2048 last=69111 ... vol_bytes=34336768`、`w-resolve: ok kind=PARTUUID port=1 has_part=true base=69632 vol_bytes=1082368`、桌面回填根 `总容量=34336768B 文件=18 目录=14 只读=true` 与 `文件管理器已接入 /w 可写卷 文件=3项 可写=true`，到达 `desktop-ui: ready`，`panic/#DF` 均为 0。交付目录：`build/release/vmware-adr884-p0/`（`AuroraOS-ADR884-P0.vmx`）。状态区因光驱引导且无 ESP 硬盘按 §9.4 进 `模式=Safe`，但数据盘零裸写、未触发任何 Quarantine。

### E. 未验证与明确边界（不夸大）

- 光驱引导且 AHCI 无 ESP 类型分区的拓扑下，状态区按 §9.4「读不到即最坏情况」仍进 `模式=Safe`（本轮未改该安全语义）；若在此拓扑硬跑**全量** `fs-rw` ktest 内核，依赖 TUF 状态 seed 持久化的 `t_tuf_seed_not_evicted` 会因状态区缺失触发内核 `panic` 停机——交付桌面档不跑 ktest 不受影响；要真正消除 Safe 与状态持久依赖，需按 S3.1 在硬盘上部署带 ESP 的引导盘。
- `root=` 与 `w=` 扫描仍只覆盖 AHCI 在线口（NVMe/virtio 块设备的分区扫描未在本片接入）；`w=PARTUUID` 仅匹配 GPT 分区（`w=UUID=` 支持整盘与前 8 个非空分区 VolID，与 `root` 对齐）。
- 完整判定矩阵（S0.4）在本片合入最新 `main` 后单独冻结源码树在安静环境独跑，读数回填 `BACKLOG.md`；Miri、600s fuzz、物理真机 M7 未跑。
- AOCI MCP 工具本会话未挂载，AOCI 索引未更新（未改受管 `mm.rs`）。

