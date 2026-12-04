# ADR-338：AuroraFS 用户态 23 号写打通 —— 五个真缺陷与五条判据

状态：提议（2026-12-04，AuroraFS 可写切片 D 续；BACKLOG 本轮条）
关联：ADR-111（写方向取票）、ADR-334（用户态连续写缺口与设计）、ADR-335（写缓冲表）、
ADR-336（连续写接线）、ADR-329（产品路径写）、ADR-044（环内边棘轮）；判定表 124 行；`check` 28 道。

> 写作纪律：已采纳 ADR 与有测试证据的事实优先于本文的目标设计。每条结论标「实测」或「推断」。

## 背景

ADR-336 把写管道接通了（`AuroraWrite` 票、`write_slot`、`close` 提交），
并且在自己的 §3 里如实写着三条欠账：**没有 `write` 的 ktest**、**`sys_file_write` 仍只开
`fs-rw`（`aurorafs-rw` 档下 23 号不可用）**、**没有 `E_TOO_LONG`/`E_FAULT` 负样本**。

这一片把这三条一起关掉。**实测发现的是五个真缺陷，而不是"接线已完成、只差测试"**：

1. **`begin_write` 的 Aurora 分支从未编译过**（实测）。
   `begin_write`/`write_chunk` 整体挂在 `#[cfg(feature = "fs-rw")]` 下，而
   `aurorafs-rw = ["fs-open", "aurorafs"]` **不含 `fs-rw`**。把 cfg 临时放宽成
   `any(fs-rw, aurorafs-rw)` 后第一次编译就报三条错：
   `cannot find value `path` in this scope`（用了不存在的变量，应为 `name`）、
   `cannot find `aurorafs_writebuf` in `capability`` ×2（真实位置是
   `crate::filesystem::aurorafs_writebuf`）。**这三条是"写下来之后没人编译过"的形状**：
   代码在文件里躺着、看着像实现、实际一行都没进过编译器。

2. **`write_slot` 从未被写回表项**（实测）。`ObjRef::AuroraFile` 有 `write_slot` 字段、
   `close` 里也有 `take_aurora_wslot` 读它，但**没有任何地方给它赋 `Some`**
   （`grep write_slot` 的 6 处全是读或声明）。后果：`close` 永远拿到 `None`，
   缓冲既不提交也不释放 —— 用户以为写成功了、盘上什么都没有，且槽永久泄漏。
   这是 ADR-334 那句「半成品比没有更坏」的另一种形状：**能 write、close 静默丢弃**。

3. **锁序反转**（实测）。`begin_write` 在 `RANK_HANDLE(35)` 锁内调
   `aurorafs_writebuf::open`，而那是 `RANK_WRITEBUF(18)`。原注释写着
   "18 < HANDLE(35)，方向正确"——**方向反了**：锁序要求后取的比先取的深。
   实测 `run-21623`：`L4 sync: 锁序违规，外层 rank=35 本次 rank=18` ⇒ EXCEPTION(39)。
   `docs/architecture/lock-order.md` 里 ADR-335 那一行本来就写着"18 < HANDLE(35)，
   `close` 在**放锁之后**才提交（绝不在 HANDLE 锁内写盘）"——**代码违背了自己引用的裁决**。

4. **`fs_open` 的写分支无条件建占位条目**（实测）。`write_file` 的语义是"新建"，
   路径已存在就回 `ExecError::Check(AlreadyExists)`。于是**第二次写打开同一个文件必然失败**：
   `run-21624` 的 `aurorafs-write: 校验失败 AlreadyExists` →
   `fs-open: aurora 建占位条目失败` → 23 号拿不到句柄。那是"写一次就再也写不开"的形状。

5. **`AllocData` 只分配 1 块，而载荷写在 `data_lba + 1`**（实测）。
   紧接着的 `AllocInode` 是下一次单块分配，**正好拿到那一块**，把载荷覆盖成 inode 记录。
   `run-21628`：`提交成功 slot=0 字节=100 data_lba=23 inode_lba=24`，随后读回
   `verifier update fail lba=23 pos=0 size=100 n=100 err=Padding` —— 载荷扇区里躺着的是
   inode 记录。**既有 `t_aurorafs_write_product` 抓不到**：它只查「命名空间里查得到这个
   inode」，不验内容；载荷被覆盖它照样绿。这是"判据比缺陷弱"的典型。

另外还有第六处（同一片修）：**`commit_write_buffer` 固定用 `expect_inode: 0`（新建）**，
而 `close` 提交的是**覆盖**，必然撞 `AlreadyExists`（`run-21624/21625`）。

## 决策

1. **23 号在 `aurorafs-rw` 档可用**。`begin_write`/`write_chunk`/`sys_file_write`/
   `file_write_h` 与分派表那一条，cfg 统一放宽为
   `any(feature = "fs-rw", feature = "aurorafs-rw")`；其中 **FAT 的 `Vfs` 写臂单独
   保留 `#[cfg(feature = "fs-rw")]`**（`ReadCursor::write` 本身就是那个档的产物，
   `aurorafs-rw` 档不经过它）。

2. **两段式取票（修锁序）**：`begin_write` 在 HANDLE 锁内**只读表项**，把路径拷进
   `[0u8; PATH_BYTES]`（128 字节，栈上，不是 `LARGE_MAX` 那种按容量开的缓冲）
   并记下 `(port, stat, cursor, write_slot, slot, gen)`；**放锁之后**才取
   `RANK_WRITEBUF(18)` 占槽，再重取 HANDLE 锁回写槽号并**复核世代**
   （世代不符就释放刚占的槽并回 `HErr::Stale`，否则又漏一个）。

3. **`write_slot` 必须写回表项**，这是 `close` 的提交点。语义定死：
   **第一次 `write` 占槽，后续 `write` 复用同一个槽继续 append，直到 `close` 提交并释放**。
   不在每次 `write` 重新 open（那会清零 `len`，两段写只剩最后一段 —— `run-21629` 实测
   `提交成功 字节=100` 而期望 200）。

4. **`fs_open` 的写分支只在"查不到"时建占位**：先 open 探一次，存在就跳过。
   占位仍是 1 字节（`encode_header` 拒绝空载荷）。覆盖语义由 `close` 的提交负责。

5. **`AllocData` 一次连续分配 1 + payload_sectors 块**，且**必须走
   `NodeAllocator::allocate_run`**，不能循环调 `allocate()` —— `CowAllocator` 每调一次
   换一次边，循环 N 次在 N 为偶数时回到原槽，发布报 `记录槽未换边`
   （`host-aurorafs` 的 `publish_must_use_record_for_publish_not_record` 当场抓到）。
   `allocate_run` 的默认实现按单块循环（给只会单块分配的测试分配器用），
   `CowNodeAllocator` **覆写**它直接转 `CowAllocator::allocate(count)`。

6. **新增 `write_file_ex(disk, path, data, expect_inode)`**；`write_file` 转调它并传 0。
   `commit_write_buffer` 先用 open 查目标当前的 `data_lba` 当 `expect_inode`
   （`InodeRecord` 没有独立 id，身份就是它指向的数据块 —— `write.rs:35-38`），
   查不到才退回新建。**为什么不用 `AuroraCursor::data_lba`**：`commit_write_buffer`
   只拿得到槽号，句柄早不在手上（票是临时的）。

7. **路径常量与三个缓冲 API 收敛到 `aurorafs`**（`WRITE_BUFFER_PATH_BYTES`、
   `open_write_buffer`、`release_write_buffer`），`handle` 只依赖 `aurorafs`。
   这不是审美：`capability -> storage` 是环内边，ADR-044 棘轮只许减不许增。

## 备选方案

- **给 `aurorafs-rw` 加 `fs-rw` 依赖**：不选。那会把 FAT 的写方向整包拖进 Aurora 档，
  而两者语义不同（前者覆盖游标、后者内存缓冲 + close 提交）。而且 `fs-rw` 会让 `Vfs` 写臂
  在 Aurora 档也编译，多一条没人走的路径。
- **`begin_write` 保持锁内占槽，改 `RANK_WRITEBUF` 为 > 35**：不选。
  那是改已采纳的锁序裁决（ADR-335 明写 18），而且 `close` 提交已经在锁外 ——
  真正的修法是把 open 也挪出去，不是把内层锁抬到外层上面。
- **`AllocData` 循环调 `allocate()` 并接受"不连续就换更大的段"**：不选。
  载荷按 `data_lba + 1 + i` 寻址，不连续就得改寻址方式（改格式）。
- **让 `t_aurorafs_write_product` 顺便验内容**：不选（本片）。
  那条用例的职责是"命名空间可见性"，加内容校验会把它变成两件事。**新开一条专验内容**
  （新用例的 ①②），比把旧用例改宽更诚实。
- **`fs_open` 写分支改成"总是删了重建"**：不选。删除不在这一刀（ADR-118 明写），
  且会丢旧内容——那是更坏的语义。

## 影响

**正面**：23 号在 `aurorafs-rw` 档真正可用；五个缺陷各有一条机器判据钉住；
`capability -> storage` 环内边从 **44 降到 40**（棘轮收紧，不是放宽）；
`host-aurorafs` 144/144（新增 `allocate_run` 后仍全过）。

**负面 / 代价（必须写）**：
- **`write_file` 的调用者语义变了一次**：新增 `write_file_ex` 之后，
  `write_file` 仍是"新建"，但 `close` 的提交改用"覆盖"。这两条语义**在同一条路径上并存** ——
  `commit_write_buffer` 查得到就覆盖、查不到就新建。这个二义性靠"先 open 探一次"消解，
  但它**不是原子的**：探到存在之后、提交之前被别的写删掉，会退回新建而不是报错。
  单用户单进程环境下无影响，**多进程下是一个未关闭的窗口**（见未决）。
- **`AllocData` 一次要连续 N 块**，碎片化时更容易 `NoSpace`。旧实现只要 1 块。
  实测 `used=29 → 41`（每次写 3 块：头 + 载荷 + inode），128 块的卷上仍宽裕，
  但**连续段的要求是新增的失败模式**。
- **`fs_open` 写分支多一次 open 探测**（每个写打开多一次 B 树查找）。
- `begin_write` 的 Aurora 分支从"锁内 8 行"变成"两段共约 90 行含注释"，
  可读性靠注释维持；**状态在两次加锁之间被搬运，这是新的不变量面**（世代复核是唯一守卫）。

**对已有 ADR / 测试 / 基线**：ADR-044 的 `ring_edge_sites` 基线 `capability->storage`
44 → **40**（收紧，附理由）；`module-interfaces.toml` 新增 3 个 `aurorafs::` 公开符号
（`write_file_ex`、`release_write_buffer`、`WRITE_BUFFER_PATH_BYTES`）。
ADR-336 §3 的三条欠账由本片关闭，应在该文件补记。

## 验收与负样本

**五条判据**（`kernel/src/ktests/storage/aurorafs.rs` 的 `t_aurorafs_user_write`，
`aurorafs-rw` 档，与 ADR-334 §4 一一对应）：

| # | 判据 | 期望 |
|---|---|---|
| ① | 写 100 → close → 重开 → 读回 | 100 字节且**逐字节相等** |
| ② | 同一句柄写两段各 100 → close → 读回 | 200 字节、顺序 a..z 然后 A..Z |
| ③ | 写 4097 → `E_TOO_LONG`；close 后重开 | 盘上停在**上一次成功提交的内容**（200） |
| ④ | 坏指针 → `E_FAULT`；close 后重开 | 同上（200） |
| ⑤ | 只读句柄 write | `E_DENIED`（-4，与 FAT 侧 `t_fs_rw_syscall23` 同口径） |

**正向读数**（`run-21632` / `run-21637`，同一 ELF `f0bfa725c4a0`）：

    aurorafs-userwrite: ①写入读回=true ②两段顺序=true ③超限=0xfffffffffffffffd且占位=200
      ④坏指针=0xfffffffffffffffe且占位=200 ⑤只读拒=0xfffffffffffffffc ⇒ true
    ktests: total=183 passed=183 failed=0 table_invalid=false
    判定=PASS qemu_rc=33

**负样本（变异证红）—— 三条，全部实测**：

- **变异 A：禁用槽复用**（`match aurora_existing` → `match None::<u8>`）⇒
  `run-21634` ②两段顺序=**false**、`ktests 182/183`、**FAIL(35)**。还原后复绿（`run-21637`）。
- **变异 B：`AllocData` 只分配 1 块** ⇒ `run-21635` ①写入读回=**false**、
  ②两段顺序=**false**、**FAIL(35)**。还原后复绿。
- **变异 C：`fs_open` 无条件建占位**（`exists = false`）⇒ `run-21636`
  ②两段顺序=**false**、④坏指针=**0xffffffffffffffff**（`E_INVALID`）而非 `E_FAULT`、
  **FAIL(35)**。还原后复绿。

**锁序**：`run-21623` 是修复前的 EXCEPTION(39)，`L4 sync: 锁序违规，外层 rank=35 本次 rank=18`
—— 这条本身就是"锁序判据能咬"的实测证人，不需要另造变异。

**第二台仪器**：`host-aurorafs` 的宿主测试（144/144）独立跑同一份 `write_file` 逻辑；
`publish_must_use_record_for_publish_not_record` 抓住 `allocate_run` 的换边语义。
QEMU 侧看"写进去、读回来"，宿主侧看"步骤序列、槽位、事务"，两者口径不同。

**静态门禁**：`check` **28/28**。其中 `check-module-interfaces` 在本片改到一半时
**自己抓出两件事**：环内边 50 > 44、两个新公开符号漏登记 —— 门禁不是在放行，是在拦。

## 迁移与回滚

**迁移**：`aurorafs-rw` 档现在能调 23 号；先前在该档下 23 号回 `E_NOSYS`，
没有调用者依赖那个行为（产品路径此前根本没走通）。`write_file` 的签名与语义不变
（仍是"新建"），新增 `write_file_ex` 是纯增量。

**回滚条件**：若 `allocate_run` 的连续段要求在真实卷上频繁撞 `NoSpace`，
退回"单块 + 改寻址"需要改格式（新 ADR），**不能就地回滚**。
其余四处（锁序、槽复用、占位判断、`expect_inode`）都可单点回滚。

## 未决

- **"先探测再提交"不是原子的**（见影响）。多进程同路径写的窗口未关闭；
  修法要么给 `write_file_ex` 一个"必须存在"的模式并在冲突时报错，
  要么在提交路径上做 `expect_inode` 的重试 —— 需要单独一片。
- **`fs_open` 的占位写仍会覆盖旧内容**（open 即写 1 字节占位）。这是 ADR-336 §1.4
  的已知偏离，本片**没有改**它，只把"失败后盘上停在哪"钉成判据。
  真正的修法是"open 不写盘、由第一次 write 建条目"。
- **多扇区载荷**（> 4096 字节，即 `BUF_BYTES`）未通：写缓冲只有 4096 字节，
  ③号判据正是拿 4097 打它。放开要改缓冲容量与 `AllocData` 的段长策略。
- **真机 ATA 上的连续段分配**未验证（QEMU 上块号连续即可）。
- `t_aurorafs_product_write` 仍不验内容（本片刻意不动它，理由见备选方案）。
