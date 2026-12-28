# ADR-885：AuroraFS 共享写缓存、`fsync` 提交、命名空间 `*at` 与可写根

状态：已采纳（2026-12-28 用户三项决策门已裁决；代码实现与实测读数见文末补记，未验证项如实列出）
关联：ADR-280（AuroraFS 双 superblock）、ADR-326（`aurorafs-rw` 写路径）、ADR-329（`/aurora` 可写挂载表）、ADR-335/403/429（写缓冲槽链与同路径排他）、ADR-336（`close` 提交写缓冲）、ADR-338（写失败判据）、ADR-388/389/402/430（B 树删除与命名空间事务）、ADR-752（`fsync` 98 号）、ADR-258（VFS `i_op`/`f_op`）、ADR-259（锁序与 AHCI rank 约束）、ADR-883/884（块源视图、`root=`/`w=` 选卷）

## 一、目标与磁盘格式选型（先回答「为什么不用 FAT32 也不用 ext4」）

本轮 P1 的目标是让自研 **AuroraFS** 成为可承担系统盘的**原生可写根 `/`**，同时保留 **FAT32** 作为引导 ESP 与外部兼容卷，两者在 VFS 层并存（按 `rootfstype=` 或卷格式识别，不做非此即彼）。

关于主磁盘格式选型，经与用户核对事实后由用户裁决「**继续 AuroraFS 原生根 + 兼容 FAT32**」，不另起 ext4 驱动：

- **主流 Linux 没有 `ext6`**：ext 家族正式主线止于 **ext4**（另有 btrfs、XFS）。
- **AuroraFS 的定位本就更接近 btrfs/ZFS 而非 ext4**：它是 COW（写时复制）+ 双 superblock 原子代切换 + 全链 CRC32C + 快照引用计数 + scrub 自修复；掉电天然回退上一完整提交代，不依赖 ext4 的 JBD2 日志回放。
- **不搬运 Linux 代码的许可证边界**：Linux ext4 是 GPL-2.0，仓库为 MIT，只可独立按公开规范重写；而 `host-aurorafs` 的事务层（写/覆盖、unlink、rename、truncate、COW 分配器、B+ 树 delete/insert）已在本仓库自研落地。继续完成 AuroraFS P1 的投入产出与架构自洽性显著优于另写 ext4。
- **兼容性承诺**：FAT32 后端与现有 `root=PARTUUID/UUID`（FAT）、`w=` 可写 FAT 卷全部保留，既有 FAT 判据一个字不删。

## 二、代码实况核对（纠正旧文档三处过期描述，全部以源码行号为准）

起草前按 AGENTS「先搜 ADR、搜 ktests、搜源码与日志」纪律核对了 `kernel/src` 与 `crates/host-aurorafs/src`：

1. **`open` 写 1 字节占位仍在产品路径上**：`kernel/src/filesystem/fs_open.rs:318` 在 `open_node_product` 的 `/aurora` `OPEN_WRITE` 分支中仍执行 `write_file(&disk, sub, b"\0")`（不存在时写入 1 字节占位文件，存在时吃 `AlreadyExists` 分支后照旧打开旧 `cursor`）。`docs/KNOWN-LIMITATIONS.md` §5.3 标「open 占位已解」指的是 ADR-388 引入 `write_file` 一次调用不做「先 open 探测再写」两步竞态，**并不是去掉占位写本身**。本 ADR 以源码 318 行为准把「去占位」列为必做项，并在实施后同步修正 `KNOWN-LIMITATIONS` 表述。
2. **写缓冲是按句柄独占、只 append、读不叠加**：`aurorafs_writebuf.rs` 的 `TABLE`（`RANK_WRITEBUF = LockRank(18)`）为 16 个 4096B 槽组成的链（单链上限 `16*4096 = 64 KiB`）；`open(path)` 同路径排他返回 `Busy`（ADR-429）；`handle::begin_write` 首次占槽、`write_chunk` 只往链尾 `append_write_buffer`；读路径（`handle.rs` `begin_read`/`read_chunk` 的 `Aurora` 分支）直接拿句柄 `cursor` 从盘读，**不查写缓冲**；`close`（`handle.rs:2646`）调 `commit_write_buffer` 整份覆盖落盘并释放槽，`fsync`（98 号）调 `fsync_write_buffer` 提交但保留槽中旧字节（下次再 `write` 是**接在已提交旧字节后追加**，位置语义混乱）。
3. **内核没有 `openat`/`dirfd`/`mkdir`/`rename`/`truncate` syscall，`host-aurorafs` 有 4 个 COW 事务但缺 `mkdir`**：
   - 全仓 grep 确认内核无 `openat`、`AT_FDCWD`、`dirfd`、`SYS_MKDIR`、`SYS_RENAME`（方案里「`openat` 已有/扩展」不成立）。
   - `host-aurorafs/src/write.rs` 的 `execute`（`:266`）、`execute_unlink`（`:566`）、`execute_rename`（`:685`）、`execute_truncate`（`:817`）内部均调用 `publish_data_object_transaction`（`:488/:631/:780/:885`）完成含 flush 的 COW 事务与根发布，可直接在内核复用；`namespace.rs` 已定义 `EntryKind::Dir` 且约束 `Dir` inode 的 `data_lba == 0 && size_bytes == 0`（`:194`），**但 `write.rs` 没有 `execute_mkdir` 事务函数**，需在本片补齐（含宿主测试）。
4. **并发 COW 事务缺卷级互斥与静态缓冲保护**：
   - `commit_write_buffer_ex`（`aurorafs.rs:1081`）使用 64 KiB `commit_scratch()`（`static mut BUF`），注释明写「单核提交路径；不并发」；SMP 下并发 `fsync`/`close` 会互相覆盖缓冲。
   - 更严重的是两个写者同时基于同一 `read_transaction` 的旧分配器做 COW 分配与根发布时，后发布者会覆盖先发布者的分配器位图与新目录树，造成静默丢写。必须由卷级事务互斥锁串行化 `read_transaction → execute_* → publish_data_object_transaction` 全程。
   - **AHCI 入口拒绝外层 `rank >= 4` 的调用（ADR-248，`lock-order.md` 记载 `XFER` 要求外层 rank<4 且 rank<6 可开窗等待中断）**：因此事务互斥锁若用 `IrqSpinLock` 必须 `rank < 4`；`RANK_WRITEBUF(18)` 与 `RANK_HANDLE(35)` 锁内**严禁**直接做块 I/O。

## 三、已裁决的三项核心决策（2026-12-28 用户拍板）

### 决策 1（S1.1）：共享写缓存 + `fsync` 落盘（类 Linux page-cache 可见性模型）

采用用户选定的 **「共享写缓存 + fsync 落盘」** 模型，而非每次 write 同步落盘：

- **`write` 写入按 `(port, path)` 共享的写缓存**，写入后**同挂载点任意进程/句柄的后续 `read` 立即可见**（读缓存叠加视图，不查句柄私有槽）。
- **`close` 只释放句柄与引用计数，不再承担提交职责，也不丢弃未落盘的缓存数据**：进程崩溃或关闭全部句柄后，未 `fsync` 的数据仍在内核写缓存里，其它进程后续打开读取仍能看到；**只有显式 `fsync`（syscall 98）把脏缓存通过 COW 事务发布到盘**。
- **掉电语义**：未 `fsync` 的脏数据在断电后不保证持久（回退到上一个成功 COW 提交的根代，旧代完整可读）；已 `fsync` 成功的数据持久。本片**不实现内核后台定时 writeback 线程**（内核无后台线程保障，不硬造），持久化时机显式以 `fsync` 为准，写入用户文档与 `KNOWN-LIMITATIONS` §4.1（该条「提交点只能在 close」的旧描述将被关闭更新）。
- **支持按句柄游标位置覆盖写而非只能链尾 append**：写缓存支持在指定偏移 `pos` 写入并推进游标到 `pos + n`，文件缓存大小更新为 `max(old_size, pos + n)`；越旧 EOF 的未写空洞读回为 0（稀疏零填充语义）。

#### 写缓存数据结构与容量（固定 16×4 KiB 稀疏页槽池，不扩容量基线上限、零堆分配）

- **容量边界**：复用现有静态槽池规模——`MAX_WRITEBUF = 16` 槽 × `BUF_BYTES = 4096` = **64 KiB** 总数据缓冲上限（`capacity-baseline.toml` 既有 `MAX_WRITEBUF` 值不变）；`PATH_BYTES = 128` 不变；可缓存提交的单文件大小上限定为 **`MAX_CACHED_FILE_BYTES = 64 KiB`**（`is_tradeoff = true` 入 `capacity-baseline.toml` 并写明 Linux page cache 分片对象后续扩展理由，栈/静态区不随 `MAX_*` 盲目放大）。
- **稀疏页槽**：每个 4 KiB 缓冲槽记录 `{ owner_entry: u8, page_index: u16, valid: bool }`。文件逻辑上第 `page_index` 页若在池中能找到对应槽，则用槽内完整 4 KiB 字节；没有槽则该页未缓存。
  - **首次脏页装入（写时读页）**：要写某页的部分字节时，先在**锁外**从盘上原文件读出该页对应区间字节填进槽（越原 EOF 部分补 0），再覆盖写入新字节——保证槽内始终是**整页最新完整字节**，局部写不会把同页未写邻居抹成 0。并发两段式装入下若另一线程已先插入同 `(entry, page_index)` 槽，则复用现有槽并归还多余槽，不重复写槽。
  - **读叠加**：`pos >= cache.size` 返回 0（EOF）；否则按 4 KiB 页逐段读——页有缓存槽则拷槽字节、页无缓存槽且该区间在盘上原 inode 范围内则从盘读原 inode 对应字节、超出原盘文件大小但在新 `cache.size` 内的部分补 0。
  - 写后新 `size` 若超过 `MAX_CACHED_FILE_BYTES`（64 KiB）或池内空闲槽不足且本文件已占槽无法满足：返回 `E_TOO_BIG`/`E_NO_SPACE`（见错误码节），**拒绝本次写且不截断已缓冲旧内容**，绝不先部分写一半再报错（单次 `write` 对槽分配检查原子预检：先算本次写涉及的页集合并确认槽位够分配才落笔，不够则整个 write 拒绝——保证 `write` 失败不留下半截修改）。
- **缓存项表**：`MAX_WRITEBUF`（16）个缓存项，键为 `(port, normalized_path)`；每项含 `path`、`size: u64`、`disk_size: u64`（盘上 inode 大小或新建未落盘标记）、`dirty: bool`、`refs: u16`、`exists_on_disk: bool`。缓存项在 `refs == 0 && !dirty` 时才可被回收复用；`dirty` 项即使所有句柄关闭也**不回收、不清除**。
- **`fsync`（syscall 98）落盘流程**：
  1. 取 `RANK_FS_TXN(2)` 事务互斥锁（见决策 3 锁序）。
  2. 短暂取 `RANK_WRITEBUF(18)`，把目标 `(port, path)` 缓存项按 `cache.size` 组装进受锁 2 独占保护的静态提交缓冲（总大小 ≤ 64 KiB）并记录 `dirty` 状态，**放掉锁 18**（绝不持锁 18 做块 I/O）。
  3. 持锁 2 做 `write_file_ex` COW 事务（`data → flush → record → flush → root → flush` 既有安全顺序由 `host-aurorafs` 保证）发布到盘；发布失败时保留缓存项 `dirty = true` 与原字节，向上返回 `EIO`/`ENOSPC`（**失败绝不吞错、绝不丢用户未持久数据**）。
  4. 发布成功后重新取锁 18，确认缓存内容自步骤 2 后未被并发写改脏（以缓存项 `write_seq` 比对：若 `write_seq` 未变则置 `dirty = false` 并回收干净槽；若期间又有新 write 则保持 `dirty = true` 但磁盘已有上一版本安全落盘），释放锁 2。全程禁止 `35 → 18` 反向嵌套（`close`/`fsync` 都在句柄表锁外做缓存锁与事务锁操作，沿用 ADR-336 已修的纪律）。

#### 去除 `open` 写 1B 占位与 `ObjRef::AuroraFile` 表示

- `fs_open::open_node_product` 的 `/aurora` `OPEN_WRITE` 分支**删除 `write_file(&disk, sub, b"\0")` 调用**：
  - 盘上已存在文件：按现有 `aurorafs::open` 正常返回文件游标与 stat（只读打开旧内容）。
  - 盘上不存在文件：不再返回 `NotFound` 也不建 1B 占位，而是返回一个**待创建文件句柄状态**（`ObjRef::AuroraFile` 增 `pending: bool` 字段，`cursor` 使用空路径零游标或 `data_lba = 0` 无效标记仅在 `pending=true` 时不发盘读；句柄打开时在共享写缓存表里**建立 `dirty = false`、`exists_on_disk = false`、`size = 0` 的空缓存项**——注意 `dirty=false` 避免空开未写产生空文件提交，首次 `write` 把该项标 `dirty = true`）。
  - 读 `pending` 且尚无缓存写数据的句柄立即返回 EOF（0 字节），不触碰无效 `data_lba`。首次 `write` 使该项变为脏并赋大小，后续同路径读（包括其它进程）直接走缓存叠加视图读到新字节；`fsync` 时以 `expect_inode = 0` 新建发布，已存在则用当前 `data_lba` 覆盖发布。
- `ObjRef::AuroraFile` 的所有构造/解构点同步更新（`handle.rs`、`user.rs`、相关 ktests 中 `AuroraFile { ... }` 匹配补 `pending` 或 `..`），新增字段同步 `module-interfaces.toml` 的 `public_api`（若句柄公开 API 文本门禁检查）。

#### ADR-429（同路径 `Busy`）与 ADR-338（写失败判据）的同步演进

- **ADR-429 `Busy` 排他写打开**：共享写缓存消除了「两个句柄各占私有缓冲、close 后写者覆盖先写者」的根因。改为：**同路径多个写句柄共享同一 `(port, path)` 缓存视图**（多写者写不同偏移各自保留；同一偏移后写覆盖先写符合内存顺序语义，与 POSIX 非原子覆盖一致）。原断言「第二写者必须 `Busy`/`E_AGAIN`」的测试改写为正向判据「两个写句柄先后写不同区间，另一进程不 close 写句柄即可读回两段合并内容」，并保留「写缓存池满/超 64 KiB 返回 `E_EXHAUSTED`/`E_TOO_BIG` 不丢旧数据」新负样本。在 ADR-885 中显式记录这是对 ADR-429 判据的替代裁决。
- **ADR-338 / `KNOWN-LIMITATIONS` §4.1**：`close` 不再落盘，因此旧判据中「close 后盘上必有缓冲内容」改为「`fsync` 后盘上必有缓存内容且 `close` 未执行也能跨句柄读回；`fsync` 失败或掉电模拟（不发 fsync 重启/重读 superblock）盘上保持上一次成功提交代」。`fsync` 提交失败（如注入 `fault-aurorafs-store-skip-flush` 或构造坏校验）必须保留 `dirty` 数据在缓存并返回非零错误码。

### 决策 2（S1.2）：命名空间 `*at` syscall 号位与 AuroraFS 优先后端

用户选定号位 **104–109**（当前 `SYS_*` 已占用至 103，`62/63` 为 `SYS_RESERVED_FIRST/LAST`，`99` 为 `SYS_NOT_A_NUMBER` 负样本哨兵，全部避开；不零散占用 78/79 而是按连续新号顺延）：

| syscall | 常量 | 号 | 参数（x86-64 syscall 寄存器） | 语义与后端 |
|---|---|---|---|---|
| `openat` | `SYS_OPENAT` | 104 | `rdi=dirfd`, `rsi=path_ptr`, `rdx=path_len`, `r10=flags` | 复用现有 `sys_file_open` 的 `flags` 语义（`OPEN_READ_ONLY`/`OPEN_WRITE`）与 `copy_from_user` 长度安全模型。`dirfd == AT_FDCWD`（`(-100i64) as u64`）时接受 `/` 开头绝对路径或相对当前默认目录；`dirfd` 为 Aurora 目录句柄时支持相对路径拼接（绝对路径忽略 `dirfd`，同 Linux）；FAT 目录句柄作非 `AT_FDCWD` dirfd 回 `E_NOT_SUPPORTED`。内部直接调统一后端 `fs_open::open_node_product` 并按 `OPEN_WRITE` 授予 `RIGHT_READ\|RIGHT_WRITE`。 |
| `mkdirat` | `SYS_MKDIRAT` | 105 | `rdi=dirfd`, `rsi=path_ptr`, `rdx=path_len` | 仅接 AuroraFS：调用在 `host-aurorafs::write` 新增的 `execute_mkdir` COW 事务。父目录必须存在且为 `EntryKind::Dir`，目标不存在，路径过 `validate_path`；新建 `EntryKind::Dir` inode（`data_lba=0, size_bytes=0`），分配 inode 元数据扇区、B+ 树插入并发布事务。目标已存在返回 `E_EXISTS`（新 errno）。FAT 路径回 `E_NOT_SUPPORTED`。 |
| `renameat` | `SYS_RENAMEAT` | 106 | `rdi=olddirfd`, `rsi=old_ptr`, `rdx=old_len`, `r10=newdirfd`, `r8=new_ptr`, `r9=new_len` | 仅接 AuroraFS：调用 `execute_rename` COW 事务。6 参数依次取 `TrapFrame.rdi/rsi/rdx/r10/r8/r9`。跨挂载或跨后端返回 `E_CROSS_DEV`；禁止把目录 rename 到自身或其后代子目录。FAT 路径回 `E_NOT_SUPPORTED`。 |
| `unlinkat` | `SYS_UNLINKAT` | 107 | `rdi=dirfd`, `rsi=path_ptr`, `rdx=path_len`, `r10=flags` | 仅接 AuroraFS：调用 `execute_unlink` COW 事务（目录是否允许由 flags 或目标 kind 按 host 校验函数裁决，不绕 host 检查）。FAT 保持既有 71 号 `SYS_FS_UNLINK` 不走本片新语义。 |
| `truncate` | `SYS_TRUNCATE` | 108 | `rdi=path_ptr`, `rsi=path_len`, `rdx=len` | 仅接 AuroraFS 绝对路径：调用 `execute_truncate` COW 事务；成功落盘后同步失效该路径写缓存旧项（若存在干净旧缓存则丢弃，脏缓存与盘上并发 truncate 冲突拒绝返回 `E_BUSY`/`E_AGAIN` 防覆盖）。 |
| `ftruncate` | `SYS_FTRUNCATE` | 109 | `rdi=fd`, `rsi=len` | 仅接 Aurora 文件句柄（句柄内已存路径，无需路径解析）：调同一 `execute_truncate`；若句柄有未落盘脏写缓存，先取事务锁在事务内提交或拒绝？**裁决**：先 `fsync` 落盘该文件脏缓存再执行 `execute_truncate`，保证不丢写且 truncate 语义明确；无写权限句柄回 `E_DENIED`。 |

**6 参数 syscall 寄存器 ABI（与 `TrapFrame` 字段一一对应）**：第 1..6 参数依次为 `frame.rdi`、`frame.rsi`、`frame.rdx`、`frame.r10`、`frame.r8`、`frame.r9`（x86-64 `syscall` 第 4 参由 ABI 放在 `r10`）。因此 `openat` 的 `flags` 读 `frame.r10`，`unlinkat` 的 `flags` 读 `frame.r10`，`truncate` 的 `len` 读 `frame.rdx`。

- **dirfd 相对路径解析**：`ObjRef::AuroraDir` 的 `stat`（`AuroraEntry`）含 `path` 字节数组与 `path_len`（目录打开时已有完整路径，无需像 FAT 那样反推父簇链），解析函数为纯函数：`resolve_at_path(dirfd, raw_path) -> Result<ResolvedPath, AtError>`（纯路径拼接与归一化独立成纯函数模块或置于现有纯模块，便于 `host-*` 宿主测试与变异证红）。规则：
  - `raw_path` 以 `/` 开头 ⇒ 直接用 `raw_path`（即使 `dirfd` 非法也忽略，同 Linux）。
  - `raw_path` 相对且 `dirfd == AT_FDCWD` ⇒ 在挂载命名空间内解析为相对当前默认根挂载点路径（本片要求显式绝对路径或以 `/aurora/` 开头的绝对路径为主；`AT_FDCWD` 下非 `/` 开头的相对路径本片回 `E_INVALID`，避免引入未建的进程 cwd 概念——**不假装实现 cwd**）。
  - `raw_path` 相对且 `dirfd` 为有效 Aurora 目录句柄 ⇒ `concat(dir_path, raw_path)`（`dir_path` 为 `/` 时直接拼 `"/" + raw_path`，否则 `dir_path + "/" + raw_path`）；非目录句柄回 `E_NOT_DIR`，坏句柄回 `E_BAD_HANDLE`。
- **路径上限与组件数**：沿用 `vfs_ro::PATH_MAX` 缓冲上限与 `namespace::validate_path`（或 `MAX_COMPONENTS` 既有常量，`capacity-baseline.toml` 双向相等门禁必须满足）；防目录成环：`rename` 目录到自身或其后代子目录（`new_path` 以 `old_path + "/"` 为前缀）在纯路径层直接拒绝（回 `E_LOOP` 或 `E_INVALID`），同时交给 host `rename_target_ok` 复核，不重复发明两套规则。
- **跨挂载/跨后端 rename**：`old` 与 `new` 解析后若属于不同挂载点或不同 `backend`（例如一个 `/aurora/...` 一个 `/w/...`）**明确返回 `E_CROSS_DEV`（新 `EXDEV` 负码）**，禁止静默拷贝+删除跨盘文件。
- **errno 纪律（遵守 ADR-106/118/872「新码只在 `AbiError` 末尾追加」）**：`AbiError` 现有最大判别值 `Interrupted = 19`（`err_ret` 输出 `-19`）。需要的新增用户可见负码在 `AbiError` 末尾顺延：
  - `NoSpace = 20`（`E_NOSPACE = -20`：写缓存槽/磁盘块空间不足）、
  - `Exists = 21`（`E_EXISTS = -21`：mkdir/rename 目标已存在）、
  - `CrossDevice = 22`（`E_CROSS_DEV = -22`：跨挂载 rename）、
  - `TooBig = 23`（`E_TOO_BIG = -23`：文件或写请求超过缓存单文件 64 KiB 上限）。
  同步更新 `AbiError::describe` 的 match（**穷尽 match 必须补全否则编译报错**）与所有引用 `AbiError` 判别值的测试/SBOM/文档；禁止把新码插到中间改变 1–19 的数值。坏指针/参数形状仍用现有 `E_FAULT(-2)`/`E_INVALID(-1)`，目标不存在用 `E_NOT_FOUND(-8)`，权限不足用 `E_DENIED(-4)`，未支持后端用 `E_NOT_SUPPORTED(-15)`，并发占用需要稍后重试沿用 `E_AGAIN`（`-17`，既有常量值不动）。

### 锁序裁决（用户已选）：新增 `RANK_FS_TXN = LockRank(2)`

- 新锁常量：`pub const RANK_FS_TXN: LockRank = LockRank(2);`（`crates`/`kernel/src/sync` 或锁定义处同步导出）。
- **位置与理由**：`RANK_BLOCK_DRIVER(1)` 之下不加锁，选 **rank 2**（`1 < 2 < RANK_GROW(4)`）：满足 `lock-order.md` 对 AHCI `XFER` 的硬要求「外层 `INNERMOST` rank 必须 `< 4`」，且 `rank < 6` 允许持锁期间开中断等待块完成中断。它是**最外层文件系统写事务锁**，主要叶子依赖为 AHCI/块层锁（rank 4 等）与页缓存锁（rank 4）。
- **允许的嵌套方向**：只允许 `RANK_FS_TXN(2) → RANK_WRITEBUF(18)`（纯内存快照拷贝阶段，2→18 严格递增；**进入块 I/O 发布前必须已放掉 18**）以及 `RANK_FS_TXN(2) → 块/驱动内部锁（rank 4）`。禁止任何路径持有 `RANK_WRITEBUF(18)` 或 `RANK_HANDLE(35)` 再取 `RANK_FS_TXN(2)`（18→2 与 35→2 都是反向嵌套，运行期 `IrqSpinLock` 会直接触发 L4 `EXCEPTION(39)`——这正是我们用于测试它「会咬人」的机制）。禁止在 `RANK_FS_TXN(2)` 内调用任何会去碰 `aurorafs_writebuf::TABLE` 的辅助函数；`fsync` 发布函数改为纯 COW I/O 函数，不反向读写写缓冲锁。
- **提交工作缓冲保护**：`commit_scratch()` 的 64 KiB `static mut BUF`（及其 `&mut` 别名问题）改为**封装在受 `RANK_FS_TXN(2)` 保护的临界区内使用的静态缓冲区访问器**（消除多核同时 `&mut` 数据竞争 UB——把缓冲作为状态放进受 `RANK_FS_TXN` 锁保护的 struct 字段，或用 `UnsafeCell` 且仅在该锁内访问并在 `lock-order` 登记，用后者改动小且不变量明确，配 `unsafe` 白名单登记更新）。
- **硬约束 4 全套配套**：同步修改 `docs/architecture/lock-order.md`（新增 `RANK_FS_TXN` 行含 rank 2、允许内层集合、持有期禁止项、ISR 禁取、测试证据），代码加编译期 `_LOCK_ORDER_GUARD`（`assert!(RANK_BLOCK_DRIVER.0 < RANK_FS_TXN.0 && RANK_FS_TXN.0 < 4)`），新增锁序 ktest 正样本（`RANK_FS_TXN(2)` 外层可取 rank 4 或纯内存段，并在临界区验证 `INNERMOST` < 4 满足 AHCI 外层检查）与**负样本证红**（临时故意在持 `RANK_WRITEBUF(18)` 时获取 `RANK_FS_TXN(2)` 验证 L4 `锁序违规` 触发 EXCEPTION(39)，或在 ktest 负样本子用例内用预期捕获机制验证——按仓库既有 `t_lock_order` 负样本写法，绝不把测试进程崩死误伤整链）。

## 四、S1.3 可写根挂载与产品闭环（`rootfstype=aurorafs`）

- 默认特性档与未指定参数时行为逐字不变：`/aurora` 挂载表项在 `aurorafs-rw` 档保持可写（ADR-329 既有行为）、`aurorafs-ro` 档保持只读（ADR-297/298 隔离门不变），默认 `root=` 仍是 FAT 根。
- 新增命令行可选键 `rootfstype=aurorafs`（在 `root_arg.rs` 纯函数中扩展解析——向后兼容只解析 `root=` 的旧调用，新增 `parse_root_fstype(cmdline) -> Option<RootFsType>` 或扩 `RootSelector` 解析结构而不改既有 `parse()` 返回签名以免 17 个宿主测试大面积破坏；建议新增独立纯函数 `parse_root_fstype` 并加宿主测试）。仅当 `rootfstype=aurorafs` 显式给出且 `aurorafs-rw`（或可写根能力编译）特性开启时才允许把根切到 AuroraFS 后端：
  - `fs_open::open` / `open_node_product` 的 `"/"` 前缀路由增加对运行期根后端 `RootBackend::{Fat, Aurora}` 的判断（默认 `Fat` 逐位不变）：当 `RootBackend::Aurora` 时把 `/` 路径转发到 AuroraFS 块源（`root=` 指定的 `(port, part)` 或 AuroraFS 默认口 `aurorafs::PORT` 的整盘/分区视图）。
  - `sys_file_open` 与句柄读路径：`user.rs` `exec_gate` 目前对 `AuroraFile` 明确 `exec_deny("Aurora执行未支持")`（源码 3014 行）——本片**可写根支持文件读/写/创建/目录遍历，不宣称支持从 AuroraFS 根执行 ELF**（执行需接页映射/装载器对 AuroraFS 分片数据的连续读取，作为 P2 明确边界保留，文档不夸大）。
  - 根目录权限与 capability：根句柄授权沿用 `user.rs` 现有 Job+Console/VFS 授权路径，不为 Aurora 根开后门。

## 五、安全与不变量检查清单

1. **故障路径**：COW `fsync` 发布失败不丢脏缓存、不释放槽；不写半截数据；不使用 `unwrap_or_default` 掩盖失败。
2. **块层安全**：缓存路径与 `fsync` 写块受 `PartitionView` 边界约束（若根在 GPT 分区，AuroraFS 块设备必须挂 `PartitionView` 而非整盘 `AhciDisk`！现有 `commit_write_buffer_ex` 用 `AhciDisk { port: PORT }` 整盘——本片把根/可写卷的 AuroraFS 块视图统一经 `with_block(port, part, ...)` 传 `&dyn Block`，杜绝 `w=`/`root=` 分区场景下写穿到整盘其它分区）。
3. **LRU/容量错误显式化**：写缓存满、单文件 > 64 KiB 都明确返回 errno，不静默丢旧数据、不截断写。
4. **栈与小堆约束**：单函数栈缓冲 ≤ 4 KiB（页拷贝缓冲用静态锁保护缓冲或单槽缓冲，绝不开 64 KiB 栈数组）；不在小堆分配对象缓冲。
5. **不碰红线**：不改写 `mm`/`sched`/`trap` 核心算法，不碰 `mm` 页故障钩子（本模型是文件系统层稀疏页缓存，不是 VMM 映射页缓存）；不改中断、TLB、任务回收、驱动资源语义。

## 六、测试与门禁计划（实现阶段逐片过门）

1. **S1.1 先行独立小步（不含新 syscall，过 `check-syscall-abi-arms` 无变化）**：
   - `host-aurorafs` 或复用宿主测试测缓存纯逻辑（稀疏页映射、覆盖写不抹邻字节、越 EOF 补零、原子容量预检失败不改旧缓存）。
   - 内核 ktest（`aurorafs-rw` 档，独立隔离，不冲击默认档与 `aurorafs-ro` 档链接布局）：
     - 写后**不 close 也不 fsync**，同进程另一句柄 read 立即可读（跨句柄可见）；
     - 写者句柄 `close` 后数据仍在缓存可读；`fsync` 后宿主机第二仪器（或重挂载 `open`）读到已提交 COW 新代；
     - `open(OPEN_WRITE)` 新路径后盘上立即查不到占位文件（inode 数未增），首次 `write` 才建脏缓存；
     - 并发两线程同时 `fsync` 两个不同文件不丢分配器位图（`RANK_FS_TXN(2)` 串行化证明）。
   - 变异证红：① 读叠加跳过缓存查盘（应读回旧字节 → 判据红）；② `close` 仍触发提交/丢弃脏缓存（「close 后读回未 fsync 数据」判据红）；③ 去掉 `fsync` 失败保留 dirty（注入写失败看脏缓存被误清判据红）；④ 锁序负样本 `18 → 2` 故意嵌套触发 L4（在可隔离的锁序测试机制中验证门禁锁序检查函数，不炸整链）。还原均按 sha256 核对后复绿。
2. **S1.2 第二步（新增 104–109 号 + `host-aurorafs::execute_mkdir`）**：
   - `host-aurorafs` 为 `execute_mkdir` 补宿主测试（成功建目录并 lookup 为 `EntryKind::Dir`、父不存在拒绝、父非目录拒绝、重复 mkdir 拒绝 `AlreadyExists`、路径不合法拒绝、事务发布后重挂载可见）。
   - 内核新增 `pub const SYS_*` 104–109 并加分派臂（`aurorafs-rw` 下实装，其余档按仓库惯例 `=> E_NOSYS` 或编译隔离档 `nosys()`，过 `check-syscall-abi-arms` 判据 3）；`python3 tools/gen_syzkaller_numbers.py` 重生成 `tools/syzkaller/aurora_numbers.txt`；`module-interfaces`、锁序文档/表、`capacity-baseline.toml`（`MAX_CACHED_FILE_BYTES` 等新增 `MAX_*` 常量）全部同步后 `do_check` 56/56。
   - ktest 覆盖：`openat`（AT_FDCWD、Aurora 目录 dirfd 相对路径、坏 dirfd）、`mkdirat`/`renameat`/`unlinkat`/`truncate`/`ftruncate` 正向 + `E_EXISTS`/`E_CROSS_DEV`（跨 `/aurora` 与 `/w` 或 FAT 前缀）/目录成环拒绝/只读权限拒绝。
3. **S1.3 第三步（`rootfstype=aurorafs` 可写根）**：默认档无参回归零变化；`rootfstype=aurorafs` 显式档在 QEMU 挂 AuroraFS 盘验证根 `/` 读写、FAT `/w` 并存、误配非 AuroraFS 卷时明确报错不静默挂坏盘。全部完成后合入 `main` 并回填 BACKLOG、ADR-885 补记与 `docs/KNOWN-LIMITATIONS.md`。

## 七、明确不做与排期纪律（诚实声明）

- 本片 AuroraFS 可写根**不执行 ELF 二进制**（`exec` 对 AuroraFS 仍拒绝，归 P2）；不实现页映射 mmap 直接映射 AuroraFS 缓存页（内存文件接口走 read/write）；不实现后台定时 writeback 线程；不把写缓存单文件上限抬到 1 MiB（64 KiB 上限显式登记并测试越界拒绝）；不接 NVMe/virtio 的 AuroraFS 分区自动扫描；不在 FAT32 上接本片 `mkdirat`/`renameat`/`truncate` 新 syscall（FAT 保持原 syscall 号行为）。
- **S0.4 完整判定矩阵独跑纪律**：ADR-885 定稿期间，冻结 `main`（`088d8219`）的完整判定矩阵正在独立 WSL 目录安静独跑。ADR-885 文本与代码编写只放在独立 worktree `feat/adr-885-p1` 分支，**不在矩阵独跑期间执行任何 cargo build / QEMU / VMware 测试任务**；待矩阵跑完、核对冻结哈希与偏差复核后，再编译验证本片代码并合入 `main`。

## 实施与实测补记

### 实测完成声明（2026-12-28，WSL2 隔离验证目录编译/QEMU 实测）

S1.1（共享写缓存与 fsync）、S1.2（`*at` 104–109 与命名空间事务）与 S1.3（`rootfstype=aurorafs` 整盘可写根）均已完成编码并实测通过。`host_tests` 基线由工具实测更新为 **1780**（`docs/baseline-snapshot.json` 同步），`do_check` **56/56（rc=0）**、`gen_baseline_snapshot.py --check` 绿。

### 实测读数与证据

1. **宿主测试**：
   - `host-aurorafs`：**191/191** 通过（含 `execute_mkdir` 宿主测试与新增跨代快照 manifest 回归测试 `manifest_payload_sector_never_reallocated_across_writes`）；
   - `host-blocksrc` `root_arg`：**23/23** 通过（新增 3 条 `parse_root_fstype` 测试：缺省/显式/覆盖次序、未知值与空值 fail-closed、末次合法覆盖前值且不影响 `root=`）；
   - 全量 `host_tests`：**1780**（基线 1771 → 1780）。
2. **静态门禁**：`check` **56/56 全绿**。`check_fs_open_atomic` 已按 ADR-885 修订判据（防吞 `Io` 错：必须精确匹配 `NotFound` 与 `Err(error)` 透传臂；禁止 `write_file` 占位写；保留 `OPEN_WRITE` 与 `has_entry` 条件），两种变异（`Err(_)` 吞错、去掉 `has_entry`）均精确变红并还原复绿；`doc-counts`（`SYS_*` 100→106）经 107 变异证红复绿。`public_api`、`RANK_FS_TXN` 锁序表、`MAX_CACHED_FILE_BYTES` 容量基线、unsafe 白名单/census 全部对账通过。
3. **QEMU 内核 ktest**：
   - `aurorafs-rw` 档（TCG，无 `rootfstype` cmdline）：**PASS(33)**（`*at` 行 `mkdir=true openat_dirfd=true rename=true cross_exdev=true truncate=true`；`aurorafs-userwrite` ①–⑤ 全 true；`aurorafs-prodwrite` 无占位 open=true、未 fsync 可读=true、落盘前盘无项=true、fsync 后盘读=true）；`t_aurorafs_root_fstype` 验证默认根未被切走；
   - 默认档（无 `aurorafs-rw`）：**PASS(33)**，根行为逐字不变。
4. **S1.3 专项端到端脚本 `tools/verify_aurora_root.py`（四场景全部通过，`SUMMARY failures=[]`，退出码 0）**：
   - **R1 正样本**（`cmdline: rootfstype=aurorafs`）：`rootfstype: aurora root active port=2` 出现，`t_aurorafs_root_fstype -> ok` 且产品判据 `root_aurora=true dir=true w=24 n_unsync=24 read_unsync=true fsync=0 n_sync=24 read_sync=true fat_intact=true fat_not_afs=true ⇒ true`；宿主机第二仪器核对口 5 FAT 根卷 sha256 跑前跑后逐字节不变、口 2 AuroraFS 卷 sha256 确实变化；白名单之外失败用例为 0。
   - **R2 对照**：无 `rootfstype` 时官方 `do_run(["aurorafs-rw"])` 整跑 PASS(33)。
   - **R3 负样本**：口 2 换挂非 AuroraFS 的 FAT32 卷 + `rootfstype=aurorafs` → 串口精确出现 `rootfstype: port=2 非有效 AuroraFS 卷，fail-closed 不回退 FAT` 与 `reason=NotAuroraFs fail-closed`，无 `aurora root active`，口 2 FAT 盘 sha256 跑前跑后逐字节不变。
   - **R4 负样本**：`rootfstype=ext4` → `参数解析失败 err=BadRootFsType` + `reason=BadArgument fail-closed`，无 `aurora root active`。
   - 另在 `fs-rw`（含 `fs-open` 但非 `aurorafs-rw`）档注入 `rootfstype=aurorafs`：同样精确打印 `需要 aurorafs-rw 特性档，fail-closed` 与 `BadArgument`。
   - 脚本内建 4 个判据变异（改根用例为 failed、删根激活日志、注入白名单外失败用例、口 5 sha 变化）全部判红。
5. **S1.1/S1.2 产品级变异证红（QEMU `aurorafs-rw`）**：
   - 读叠加跳过写缓存直接查盘：`写后可读未fsync=false`，`t_aurorafs_fsync`/`t_aurorafs_user_write`/`t_aurorafs_product_write` 全部 FAIL，`verdict: FAIL`；
   - `fsync` 假成功不落盘：`fsync=true fsync后盘读=false`，产品判据与用户写判据 FAIL，`verdict: FAIL`；
   - 命名空间路径入口拒绝（`*at` 执行器被拒）：`mkdir=false openat_dirfd=false ...`，`verdict: FAIL`；
   - 跨槽读内容比对补强后注入「第二段写错内容但字节数不变」：原测试只查字节数会漏放，补强 `back == big` 后精确 FAIL（`r1=2500 r2=2500` 但内容不符）；还原后同一 ELF sha256 复绿 PASS。
   - manifest `allocate_run(2)` → `allocate()` 宿主变异：旧代快照 manifest payload 扇区被后续数据覆盖，回归测试精确报 `old generation-1 manifest must stay intact (snapshot root): Manifest(Magic)` 变红（rc=101），还原全量复绿。
6. **数据安全修复与测试夹具修复（实现过程中实测定位）**：
   - `manifest` 经 `stage_data_object` 占 `manifest_lba`（数据头）与 `manifest_lba + 1`（`AURORAN` 清单）两扇区，只 `allocate()` 一块不会立刻弄坏新 root（新 root 指向新 manifest），但 `manifest_lba + 1` 仍为空位会被下一轮数据头/payload 覆盖，持有旧代 root 的读者（快照等）挂载旧 manifest 报 `Manifest(Magic)`。5 处 manifest 分配统一改 `allocate_run(2)`，并由宿主快照回读测试 + 变异证红坐实因果。
   - `aurorafs::open` 原假设「数据头 generation 必须等于 root_generation 且 payload_bytes == stat.size」，在 rename 复用旧数据块（头代早于新根代）和 truncate 缩小（stat.size 小于头载荷字节）时误拒。改为 `header.generation > generation || header.payload_bytes < stat.size` 拒绝，`read_chunk` 仅在读到数据头完整载荷末尾（`full_tail`）校验补零并 `verifier.finish()`，避免未读满头载荷时误判 CRC。
   - 原跨槽读测试（`③b`）两次 `SYS_FILE_READ` 目标 VA 都写 `BUF_OFF`（第二次覆盖第一次），且只比字节数不比内容、`back` 是死变量；改为每次读到同一已映射页内地址后立即 `get_user` 入各自半区（`BUF_OFF=512`，两次连续读同一缓冲再拼会避免跨页，同时修掉原先尝试 `BUF_OFF+2500` 越出单页触发 `E_FAULT(-2)` 的问题）并断言 `back == big`。

### 实现期对 ADR 细节的微调（已实测确认）

- `execute_mkdir` 的 `manifest.entry_count` 按 B 树键格语义 +1；`execute_rename` 目标已存在前置拒绝 `E_EXISTS`（非覆盖替换）；`truncate` 只支持缩小/不变。
- `*at` 参数 ABI 采用显式 `path_len`（非 C NUL 串），`renameat` 为 `rdi/rsi/rdx`（old）+ `r10/r8/r9`（new）；相对路径仅支持 Aurora 目录 `dirfd`（经 `join_at_path` 归一化、不越根），`AT_FDCWD` 下非 `/` 开头路径返回 `E_INVALID`（不引入进程 cwd）。`openat` 在未 `aurorafs-rw` 的档回 `E_NOSYS`（由分派臂承担）。
- 写缓存为固定静态表（16 个路径项 × 页槽，上限 `MAX_CACHED_FILE_BYTES=65536`），写路径三阶段（原子预检占位 `ready=false` → 锁外盘读页 → 锁内写置 dirty 递增 `write_seq`）保证容量不足时不改旧缓存；fsync 在 `RANK_FS_TXN(2)` 锁内快照提交（scratch 64 KiB 由同一锁保护、非栈数组），提交期间有新写则保留未提交后缀脏位。
- 根目录 `/` 不在 B 树键中：`AuroraDirState` 用 `inode_lba == u64::MAX` 哨兵表示根目录句柄，`open("/", ...)` 直接构造根目录 `AuroraOpened::Dir`。

### 明确未做 / 未验证（不夸大）

- `rootfstype=aurorafs` 只支持**整盘**根；`root=PARTUUID` 的 GPT 分区 AuroraFS 根**未支持**（`root_part()` 非空时 fail-closed `NotAuroraFs`）。
- `aurorafs-rw` 档静态 `MOUNTS` 只有 `/aurora` 与 `/`（无 `/w` 表项，未改表项避免触碰端口与挂载契约门禁），因此 R1 的「FAT 并存」证据是口 5 FAT 根卷未被改动且可独立挂载、字节 sha256 逐字节不变；显式 `rootfstype=aurorafs` 跑全量 ktest 时有 8 个假定 `/` 必为 FAT32 根的既有用例与 `t_vfs_ro_esp`（limine.conf 多 `cmdline` 行的已知夹具差异，ADR-884 已记录）预期失败，已在专项脚本中精确列入白名单，未改这 9 个既有用例判据。
- 从 AuroraFS 根执行 ELF（`exec`）、mmap 映射 AuroraFS 文件页、后台 writeback 线程、每次 write 即持久、并发多挂载者：均未实现（见 `KNOWN-LIMITATIONS.md` §4.1）。
- 本片**未重跑完整判定矩阵**（S0.4 的 6 项 TCG 可复现欠账与 `proc_kill` HANG 仍按 BACKLOG S0.4 条目挂账）；P1 改动未做 Miri、600s fuzz、真实掉电/更新中断、VMware 真盘和物理真机验证。GitHub 远端推送因早前 TLS 中断，在推送成功前远端分支状态以 `git ls-remote` 实测为准。AOCI MCP 工具在本会话不可用，索引未更新。
