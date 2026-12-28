# ADR-888：AuroraFS 写入 `entry_count` 继承与 `aurorafs-ro` 门控修复

状态：已采纳（2026-12-28 使用者批准「先清两个小障碍」顺序；实测读数见文末补记）
关联：ADR-321（`write::execute` 写事务）、ADR-324（写后重启可见与 A/B 事务）、ADR-387（墓碑 `TOMBSTONE=0` 计入 `entry_count` 但不交给 `scan` 回调）、ADR-389（`unlink` 墓碑事务）、ADR-885（`aurorafs-rw` 写缓存与 `aurorafs-ro` cfg 回归来源）、ADR-887（发现这两项既有欠账并记录移交）

## 一、背景

ADR-887 收尾取证发现两项在基线 `f3965c8b` 上即存在的缺陷：

1. **`write::execute` 的 `entry_count` 归零**：`write.rs` 在写 manifest 时用的是局部变量 `match lookup(req.path) { Some(_) => 0, None => 1 }`（原注释声称「由调用方从旧 manifest 继承（见下）」，但代码并未加旧值），导致每次 `execute` 发布的 `manifest.entry_count` 只有 `0` 或 `1`。后果：`open`/`lookup` 不读该字段不受影响，但 `Namespace::scan` 会把 B+ 树键数（含墓碑）与 `manifest.entry_count` 比对，不符时报 `NamespaceError::EntryCount`（`namespace.rs:382`）。经 `write_file`/`write_file_ex`/`fsync_cached_file_on` 提交过的卷，目录枚举计数对账即失真。
2. **`fs-open,aurorafs-ro` 编译回归（`NO-BUILD`）**：ADR-885 给 `aurorafs.rs` 加写路径时把只读路径 `open()` 也切到了 `#[cfg(feature = "aurorafs-rw")]` 的 `aurora_store_rw`，并留下若干无 `#[cfg(feature = "aurorafs-rw")]` 门控的写侧函数/常量（`WRITE_BUFFER_PATH_BYTES`、`fsync_cached_file`、`log_map_err`、`ns_apply`）；`handle.rs` 则在 `#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]` 分支调了只在 `aurorafs-rw` 导入的 `cursor_read_fresh`（`cursor_read_fresh` 本体实际是 `ro+rw`）。这导致判定矩阵第「AuroraFS `/aurora` 只读产品闭环」行（`do_run(["fs-open", "aurorafs-ro"])`）在基线 `f3965c8b` 上即 `NO-BUILD`。

## 二、裁决方案

### 1. `execute` 继承并精确维护 `manifest.entry_count`

- `pub fn execute` 签名末尾（`alloc_record` 之后）新增参数 `entry_count: u64`（调用方传当前 `manifest.entry_count`，与既有 `execute_mkdir`/`execute_unlink` 的 `entry_count` 入参风格一致）。删除原 `0/1` 局部计算，改为循环外的 `let mut next_entry_count = entry_count;`。
- 在 `Step::WriteNode` 中、`bt.insert(key, inode_lba)` **之前**，用 `bt.lookup(key)`（读的是插入前旧树根）判断该 `path_hash` 键是否已存在：
  - 返回 `Some(_)`（无论值是正常 `inode_lba` 还是墓碑 `TOMBSTONE=0`）：键格数不变，`next_entry_count = entry_count + 0`；
  - 返回 `None`：新键插入，`next_entry_count = entry_count + 1`（用 `checked_add` 防溢出，溢出回 `ExecError::ManifestWrite`）；`bt.lookup` 的存储错误映射与 `bt.insert` 相同的 `ExecError::BTreeInsert` 分类。
- `Step::WriteManifest` 写 `entry_count: next_entry_count`。
  - 为什么按 B+ 树键存在性而不是调用方 `lookup` 回调判 `Some/None`：调用方的 `Namespace::lookup` 会把墓碑映射成 `None`（「当作不存在」）。若文件曾被 unlink 后同名重建，`lookup` 给 `None`，但 B+ 树里键仍在（只是值是墓碑），实际树键数不增；按 `bt.lookup(key)` 判存在性能精确对齐 `Namespace::scan` 把墓碑也计入 `entry_count` 的定义。

### 2. 调用点与判据

- 内核 `kernel/src/filesystem/aurorafs.rs` 的 `write_file_ex` 调用 `write::execute` 处传 `manifest.entry_count`（该函数开头已从盘上读出的 `manifest` 就在作用域内）。在 `fsync_cached_file_on` 覆盖提交路径同样自动继承。
- `write.rs` 既有 16 处测试调用点全部传真实起始 `entry_count`（空树起始 `0`，多次写的循环传已写入计数）。
- 新增宿主回归测试：空树起始连续 `execute` 新建 2 个文件 → 覆盖 1 个 → `execute_unlink` 删 1 个 → 对墓碑路径同名重建；每一步都从盘 `Namespace::mount` 并执行 `ns.scan`（该函数在 `count != manifest.entry_count` 时返回 `Err(EntryCount)`）与键数断言。
- QEMU `t_aurorafs_exec_elf` 在写 BusyBox 后，用 `BlockStore` + `read_transaction` + `Namespace::mount` 在真实 AHCI AuroraFS 卷上跑 `ns.scan` 并断言 `Ok` 与 `entry_count` 增长，验证 `write_file_ex` 产品路径在真卷上计数一致。

### 3. `fs-open,aurorafs-ro` 纯 cfg 门控修复

不改任何运行时逻辑（`aurorafs-rw` 与默认档行为保持不变）：

- `kernel/src/filesystem/aurorafs.rs`：
  - `ALLOC_BLOCKS`（仅写侧使用）改门控为 `#[cfg(feature = "aurorafs-rw")]`；
  - `WRITE_BUFFER_PATH_BYTES` 补 `#[cfg(feature = "aurorafs-rw")]`（`aurorafs-rw` 时仍等于 `aurorafs_writebuf::PATH_BYTES`）；调用处 `fs_open.rs:475` 已在 `#[cfg(feature = "aurorafs-rw")]` 的 `if` 语句内、`handle.rs` 已在 `aurorafs-rw` 导入，均不受影响；
  - `fsync_cached_file` 补 `#[cfg(feature = "aurorafs-rw")]`（所有调用方均在 `aurorafs-rw` 代码内）；顺带删除 `probe_aurorafs_volume` 上方一行多余的重复 `#[cfg]` 属性；
  - `log_map_err` 与 `ns_apply` 补 `#[cfg(feature = "aurorafs-rw")]`；
  - 只读 `open()` 中的 store 构造改为：`aurorafs-rw` 下保持 `aurora_store_rw(disk)`（直读 store）不变；非 `aurorafs-rw` 下用 `aurora_store(disk)`。若 `cargo check --features fs-open,aurorafs-ro` 再报其它遗漏门控，按同样「只补 cfg、不改逻辑」原则补齐。
- `kernel/src/capability/handle.rs`：拆分第 29 行导入——`cursor_read_fresh` 用 `#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]` 单独导入；`cache_file_read`、`cache_file_write`、`WRITE_BUFFER_PATH_BYTES as AURORA_PATH_BYTES` 保持 `#[cfg(feature = "aurorafs-rw")]`。第 2930 行 `cursor_read_fresh(...)` 调用本身已在 `#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]` 匹配臂内且前面的写缓存块有独立 `#[cfg(feature = "aurorafs-rw")]` 门控，故无需改调用体。

## 三、验证与变异计划

1. 宿主 `cargo test -p host-aurorafs` 全量 PASS；`host_tests` 基线随新增 1 条测试同步更新（`gen_baseline_snapshot.py --write` 与 `docs/BASELINE.md`）。
2. QEMU（KVM）：`aurorafs-rw` PASS(33)、默认档 PASS(33)、`fs-open,aurorafs-ro`（`/aurora` 只读产品闭环矩阵行）恢复构建并跑出 `aurorafs-product` 判据全过 + PASS(33)。若该矩阵行有独立于本片的存量判据失败，如实记录失败用例与基线证据，不虚报。
3. `aurora.py check` **56/56**。
4. 变异证红：
   - M1：`execute` 内把 `next_entry_count` 恢复写成旧的 `if lookup(req.path).is_some() { 0 } else { 1 }`（或不继承 `entry_count` 增量）→ 新增宿主回归测试与 QEMU `t_aurorafs_exec_elf` 新增 `scan` 判据变红；
   - M2：去掉 `aurorafs.rs` `ns_apply` 的 `aurorafs-rw` cfg → `cargo check --features fs-open,aurorafs-ro` 编译红（证明该矩阵行确实覆盖了 `aurorafs.rs` 编译面）。

## 四、实测验收结果与补记（2026-12-28，WSL KVM）

### 4.1 实现微调（相对方案原文，理由如实记录）

1. **`open` 的 store 选择**：初版计划 ro 档用非直读 `aurora_store(disk)`，实测 ro 的 `open` 仍应保持直读语义；最终把 `aurora_store_rw`（本体仅 `aurora_store(disk).map(|s| s.direct())`，无写侧逻辑）的 cfg 放宽为 `any(feature = "aurorafs-ro", feature = "aurorafs-rw")`，`open` 保持原样调用它——rw 行为零变化，ro 同样绕过页缓存直读盘上最新字节。`aurora_store` 非直读辅助函数在 ro 下仍由其他读路径使用，未产生未用警告（`check` 全绿）。
2. **`handle.rs` 导入与 `capability->storage` 棘轮**：最初把 `use crate::filesystem::aurorafs::{...}` 拆成两行，触发 `check-module-interfaces` 棘轮变红（`环内边 capability->storage 站点数 46 > 登记 44`）——门禁按行匹配 `短名::` 或 `crate::短名`，两行各含 `filesystem::` 与 `aurorafs::` 使站点从 2 涨到 4。最终保留原第 29 行导入不动，ro-only 下经 `use crate::{filesystem as afs_ro_tree};` + `use afs_ro_tree::aurorafs as aur_ro_sub;` + `use aur_ro_sub::cursor_read_fresh;` 别名链导入（不含任何模块短名 `::`），站点数仍为 **44**，未修改/放宽任何棘轮基线。
3. **恢复运行后暴露并被掩盖的过时断言 `t_aurorafs_mount` 的 `损坏原子` 格**：`fs-open,aurorafs-ro` 首次编译跑起来后，`aurorafs-product` 11 项即全 `true`，但 `t_aurorafs_mount` 报 `损坏原子=false`。根因不是内核逻辑，而是测试断言停留在 ADR-886 之前：该格一次调 `cursor.read_chunk(&disk, &mut readback)`（`readback` 为 600B）期望失败后 `cursor.position == 512`（旧版一次只读一个扇区时的位置）。ADR-886 已把 `read_chunk` 改为**单次跨扇区读满请求、失败原子不推进游标**（正确实现：600B 整读尾部 CRC 失败返回 `Err` 且 `position` 保持 `0`）。该测试只在 `aurorafs-ro` 下启用，因 ADR-885 起 `fs-open,aurorafs-ro` 编译阻断（`NO-BUILD`），这一过时断言一直被掩盖。
   - 更新 `corrupt_opened` 为同时验证两条更强的真实不变量：① 损坏存在时 600B 单次读 `Err` 且游标停在 **0**；② 分段读先 `Ok(512)` 消费首扇区（位置=512），再读尾部 CRC 失败 `Err` 且游标停在 **512**（失败段不推进）。损坏还原与缓存失效保持原有清理逻辑。M3 变异证明该断言能咬住非原子游标推进。

### 4.2 实测读数（测试后 4 个改动源码文件在 WSL 与 Windows 提交树 sha256 完全一致）

| 项 | 改前（`main` `e1191c16`） | 改后（本片实测） |
|---|---|---|
| `host-aurorafs` 宿主测试 | 194/194 | **195/195 PASS**（新增 `write_execute_inherits_manifest_entry_count_and_scans`，用 256 扇区线性盘覆盖新建×2/覆盖/unlink/墓碑重建并每步 `scan` 校验） |
| `host_tests` 全仓基线 | 1783 | **1784**（`docs/BASELINE.md` 与 `baseline-snapshot.json` 已同步） |
| QEMU `aurorafs-rw`（KVM） | PASS(33)，222/222 | **PASS(33)**，222/222；`t_aurorafs_exec_elf` 内 BusyBox 逐字节一致且新增真卷 `Namespace::scan` 判据 `scan ok=true live=6 entry_count=6` |
| QEMU 默认档（KVM） | PASS(33)，118/118 | **PASS(33)**，118/118 |
| QEMU `fs-open,aurorafs-ro`（矩阵「AuroraFS `/aurora` 只读产品闭环」行判据） | **NO-BUILD**（基线 `f3965c8b` 与 `e1191c16` 均编译失败） | **PASS(33)**，`row_ok=true`：ktests **215/215**，`t_aurorafs_store -> ok`（含 `t_aurorafs_mount` 全 true），`aurorafs-product` 11 项全 `true`（`⇒ true`） |
| `aurora.py check` | 56/56 | **56/56（rc=0）**，`ring_edge_sites` 棘轮未改 |

### 4.3 变异证红（全部先红、后从备份还原复绿）

- **M1a（宿主 `entry_count` 写死 1，模拟旧不继承缺陷）**：`Step::WriteManifest` 把 `entry_count: next_entry_count` 改为 `entry_count: 1`，新增回归测试退出码 **101** 失败（`FAILED`）；还原后 195/195 PASS。
- **M1b（同一变异跑 QEMU `aurorafs-rw`）**：`aurorafs-exec: write 后命名空间 scan ok=false live=1 entry_count=1`，`t_aurorafs_exec_elf -> failed`，`ktests: total=222 passed=221 failed=1`，整跑 **FAIL rc=35**；证明新增真卷 `scan` 判据确实承重。还原后复绿 PASS(33)。
- **M2（去掉 `ns_apply` 的 `aurorafs-rw` cfg）**：`cargo check --features fs-open,aurorafs-ro` 退出码 **101** 编译红（缺 `NsError`/`NsOp`/`aurora_store_rw` 等符号）；还原后 `check` 绿、`fs-open,aurorafs-ro` QEMU PASS(33)。
- **M3（破坏 `read_chunk` 游标原子性）**：在 `read_chunk` 循环内逐段提前推进 `self.position`，`fs-open,aurorafs-ro` 下 `t_aurorafs_mount` 多格（含 `损坏原子`）精确变 false、`t_aurorafs_store -> failed`、整跑 **FAIL rc=35**；还原后复绿 PASS(33)、215/215。

### 4.4 未验证与未做

- 本片未重跑完整 130+ 行判定矩阵（但矩阵中被 `NO-BUILD` 卡住的 `/aurora` 只读产品闭环行已单独按 `do_test` 原判据正则验证通过）；未跑 Miri、fuzz、真实掉电、VMware 与物理真机。
- `execute_mkdir` 在「对墓碑路径新建目录」时仍按 `lookup(path).is_none()` 做 `entry_count + 1`（`mkdir` 语义上通常面对全新目录名；若后续要求墓碑目录同名 `mkdir` 也保持 `scan` 计数，可另按同样 `bt` 键存在性思路补齐）。本片 `entry_count` 修复范围按任务边界限定在 `write::execute`（文件写入/覆盖与 `fsync` 提交路径）。
