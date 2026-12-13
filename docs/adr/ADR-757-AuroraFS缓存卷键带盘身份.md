# ADR-757：AuroraFS 页缓存卷键必须带盘身份

状态：**已采纳**（2026-12-13 裁决：决策 1/2/3 全部采纳，备选一保留未决；正向 `run-25845` 行 PASS、N1/N2/N3 精确红、`check 56/56`；整链读数见 §实测结果）
关联：ADR-218（页缓存决策 1「不带卷指纹就会串」）、ADR-431（接缓存失败已回退）、ADR-432（`direct()`）、ADR-433（已采纳，恢复缓存分支）、ADR-297（产品挂载）、ADR-221（指纹不得读盘）

> 写作纪律：每条结论标【实测】或【推断】。已采纳 ADR 与有测试证据的事实优先于本文目标设计。

## 背景

**欠的是什么**：ADR-433 恢复了 `BlockStore::read_data` 的缓存分支，但传给
`cached_read` 的卷键是 `self.slot_a`（`kernel/src/filesystem/aurorafs.rs:146`），
而 `SLOT_A = 0`（`aurorafs.rs:329`）是**格式常量**——任何盘、任何 AuroraFS 卷、
任何合成 TestDisk 上都是同一个值。页缓存命中判据是 `(vol, lba)`
（`vfs_ro.rs:2620`），**不带盘身份**。

ADR-218 决策 1 原文：「与 dentry / inode / superblock 同一条教训：**不带卷指纹就会串**」。
FAT 侧遵守了它（`volume_fingerprint` = disk_key tag + BPB 几何，`vfs_ro.rs:710`）；
AuroraFS 适配层传的 `slot_a` 恰恰不是指纹。ADR-431 的草案代码里原本写的是
`self.vol`（每卷字段），ADR-433 恢复分支时落成了 `self.slot_a`，卷身份在这一步丢失。

**为什么现在才发现**【实测】：ADR-433 的验收变体是 `handles,aurorafs-rw`
（ADR-433 §6.1，198/198）。`aurorafs-rw` 不蕴含 `aurorafs-ro`
（`kernel/Cargo.toml:107`），而 `t_aurorafs_mount` / `t_aurorafs_product`
是 `#[cfg(feature = "aurorafs-ro")]`——**它们在那次验收里根本没有编译**。
`fs-open,aurorafs-ro` 矩阵行自此确定性红【推断，未二分；机制与下述实测完全吻合】。

**隔离复现三轮实证**（本会话，`fs-open,aurorafs-ro` 档，临时诊断均已还原）：

| 跑 | ELF sha256 前 12 位 | 干预 | 读数 |
|---|---|---|---|
| run-25840 | `b58d2f33059e` | 观察：打 port/data_lba，payload_lba 缓存读 vs `direct()` 直读 | `port=2 data_lba=24 root_lba=4 gen=8`；LBA25 `cached16=[0,1,…,15]` `direct16=[0;16]`；LBA33 `direct16=[65,…,80]` |
| run-25841 | `8ada5e5dc0be` | product open 前 `cache_clear()` | `data_lba=32`，缓存读=直读=字母，**product 十格全真 ⇒ true**；mount 仍红 |
| run-25843 | `d9cc19a25323` | mount 裸注入后 `cache_invalidate()` | **mount 十一格全真 ⇒ true**；product 签名不变仍红 |
| run-25842 | `74747c6e8695` | 全部还原 | 失败签名与诊断前 run-25839 逐格一致；`check 56/56` |

**机制**【实测+推断】：mount 用例的合成 TestDisk 镜像与产品 mkfs 镜像在
LBA 4/5（manifest）、10/11（inode）等关键位置重叠，且共享缓存键 `(vol=0, lba)`。
24 槽 LRU 保留了合成扇区；产品 open 依次命中合成 manifest → 合成 B 树 →
合成 inode（`data_lba=24`，`ktests/storage/aurorafs.rs:791`；真值 32，
`crates/host-aurorafs/examples/mkfs.rs:133`）→ 合成数据头（gen=8 恰与真 superblock
一致，CRC 是斜坡的）→ 斜坡 payload（`i%251`，`ktests/storage/aurorafs.rs:826`）。
**整链自洽**，所以 stat/seek/dup/close/写拒绝全绿、凡读数据内容的格全红
（readdir 红是因为合成树 6 条目与真树 2 条目首项不同）。
superblock 走 `read_slot` 直读不经缓存（`aurorafs.rs:71-75`），故 root_lba/gen 是真值。

**mount 自身的 损坏原子/seek原子 红是另一个独立 facet**【实测】：注入用
`disk.bytes.borrow_mut()` 裸改（`ktests/storage/aurorafs.rs:959/975`），绕过
BlockStore ⇒ 不触发 `cache_invalidate`；缓存里的健康副本掩盖了损坏。
root漂移格破坏的是 LBA1（superblock，直读不经缓存）所以仍绿——图案自洽。
run-25843 证明：注入后失效缓存，两格转真。

**store 的 ⇒ false 是纯传播**【实测】：聚合器把 `mount_ok`/`product_ok` 折进
总判据（`ktests/storage/aurorafs.rs:1225-1233`）但打印行不含这两项，
造成「打印格全真却总判 false」的隐藏传播。store 自身无独立失败。

## 决策

1. **卷键带盘身份**：`BlockStore::read_data` 传给 `cached_read` 的 `vol` 改为
   由 `disk_key()` 派生的卷指纹（Ahci(port)/Virtio/Nvme/Mem/Unknown tag），
   混入 AuroraFS 域分隔常量，**不得与 FAT `volume_fingerprint` 的值域碰撞**
   （同档内 FAT deep 卷与 AuroraFS 卷共用同一个缓存）。
   指纹计算**不得做块 I/O**（ADR-221：读盘算指纹曾撞 AHCI XFER 锁序整机 HANG）。
   不改 `Block` trait、不改 `CachePage` 结构、不改缓存容量与 LRU。
2. **ktest 带外注入纪律**：任何绕过 BlockStore 的裸盘写（`borrow_mut` 直改、
   直调 `TestDisk.write_sectors`）在下一次缓存读之前必须 `cache_invalidate()`。
   这是对产品写路径既有失效语义（ADR-431 W1）的**建模**，不是「清缓存凑绿」——
   **产品正向用例不得 `cache_clear`**（那会掩盖决策 1 的缺陷，run-25841 只是判别实验）。
3. **聚合器透明**：`t_aurorafs_store` 的判定行必须打印 mount/product 两项，
   消除隐藏传播。

## 备选方案

- **A：Block trait 加每实例 nonce**（彻底区分两块 Mem 盘）。 touches 全部驱动与
  module-interfaces，代价重；当前套件 Mem 盘串行使用、每个用例首次 store 写即全局
  失效，决策 1+2 已覆盖实测缺陷。留作未决，未来用例打破前提时升级。
- **B：回退 ADR-433 缓存分支**（AuroraFS 全直读）。丢掉已采纳的性能改进，
  且治标不治本（FAT 侧指纹纪律仍在，AuroraFS 侧永远绕着走）。不选。
- **C：产品用例前 `cache_clear`**。掩盖跨盘身份缺陷，违反测量纪律。不选。

## 影响

- 正面：产品线转绿；ADR-218「不串」纪律真正覆盖 AuroraFS；隐藏传播可见。
- 代价：一个指纹 helper + 一处调用点；mount 两处注入失效；store 一行打印。
- 负面/局限：两块不同 Mem TestDisk 仍共享指纹（决策 1 只区分到 disk_key 级），
  跨用例隔离依赖写失效纪律；这是显式接受的边界，不是已证的完备隔离。
- **过程教训**：ADR-433 验收没跑受影响 gated 用例编译的变体。此后凡触及
  feature-gated 读路径的 ADR，验收必须包含那些用例编译的变体。

## 验收与负样本

- 正向：`fs-open,aurorafs-ro` 单跑 mount ⇒ true、product ⇒ true
  （data_lba=32、字母）、store ⇒ true，整行 PASS；`check 56/56`。
- 负样本 1：vol 还原为 `slot_a` ⇒ **盘隔离格红**（实测修正：原预测「product
  读/尾/并发/seek冲突/readdir 红」在决策 2 落地后**不成立**——注入失效使 mount
  不再留残留，product 行对卷键失去区分力，ADR-432 同形。区分力由盘隔离判据承担，
  见 §实测结果 N1）。
- 负样本 2：去掉注入失效 ⇒ mount 损坏原子/seek原子 红（复现 run-25839 签名）。
- 负样本 3（新判据，防域碰撞与空洞绿）：盘隔离格 = 跨盘不串（两块 `disk_key`
  不同的盘同 LBA 不同内容）+ 同盘复读必须命中（防「指纹让缓存永 miss」）。
  混合卷场景（FAT deep + AuroraFS 同档）由整行 PASS 做活体证人。
- 第二台仪器：宿主机 `tools/aurorafs_image_verify.py` 已独立验盘上字节
  （33/34 为字母）；核内 `store.direct()` 直读是第二条路径
  （run-25840 实测 direct16 ≠ cached16，判别力已证）。

## 迁移与回滚

单点 vol 替换 + 测试失效 + 打印行，无格式/锁/unsafe/syscall 变更。
回滚 = 还原 `slot_a`，但产品线回到确定性红；回滚不恢复任何正确性。

## 未决

1. Mem-to-Mem 实例级隔离（备选 A）未做。
2. 指纹与 FAT 域隔离的具体混合常量实现时定，负样本 3 看守。
3. 真机 0/51。
4. ADR-433 验收缺口是否需要在其它 gated 读路径上复查（本片只查了 AuroraFS）。

## 实测结果（本片完成后补记）

### 实现落点

- `vfs_ro.rs`：从 `dentry_vol_id` 抽出 `disk_tag`（取值形状原样，FAT 侧字节等价），
  新增 `pub(crate) fn aurora_cache_vol = AURORA_DOMAIN(0x4155_524F_5F56_4F4C) ^ disk_tag`。
- `filesystem/aurorafs.rs`：`read_data` 缓存分支卷键 `self.slot_a` → `aurora_cache_vol(self.disk)`。
- `ktests/storage/aurorafs.rs`：mount 三格注入（corrupt/seek/drift，5 处裸写）后
  `cache_invalidate()`；store 判定行按 cfg 双臂补打 `挂载={}/产品={}`；
  pagecache 增「盘隔离」格（两块 `disk_key` 不同的 KeyedDisk 同 LBA 不同内容 +
  同盘复读命中守卫）。无新增 `ktest!` 登记（rw 档 207 条不变）。

### 正向与变异（全部 `fs-open,aurorafs-ro` 档，每轮独立构建）

| 跑 | ELF sha 前 12 位 | 状态 | 读数 |
|---|---|---|---|
| run-25845 | `53072316fc4d` | 正向 | 行 **PASS(33)**：mount ⇒ true、product 十格 ⇒ true、store 挂载=true 产品=true ⇒ true、盘隔离=true、direct B1-B4/direct-disc S1-S3 保持 |
| run-25846 | `a2299e1b083d` | N1：卷键还原 `slot_a` | **盘隔离=false**，其余全绿，FAIL(35)。**product 仍绿**——决策 2 的注入失效使 mount 不再留残留，product 行对卷键无区分力（ADR-432 同形教训第三次应验）；区分力在专格 |
| run-25847 | `4ce01ebf611f` | N2：去掉全部注入失效（卷键修复保留） | **mount 损坏原子=false seek原子=false**（run-25839 签名），**product 仍绿**（卷键隔离独立生效——基线状态下该条件 product 是红的），store 打印直示 挂载=false |
| run-25848 | `dfb7ec36c78c` | N3：卷键叠计数器（不确定化） | **盘隔离=false**（同盘命中守卫抓住「永 miss 空洞绿」），其余全绿 |

还原后重建 sha 与 run-25845 逐字节一致（`53072316fc4d`）；`check 56/56`；
default、bare `aurorafs`、`handles,aurorafs-rw` 三档编译通过。

### 两个不归因/老账（本片实测中新暴露，均非本片引入）

1. **run-25844 EXCEPTION(39)**：首跑在 `t_syncprobe` 双故障（vector=8，
   rip 符号化=`time::timer::on_tick+0x14`，cr2=rsp-0x10，栈底溢出形），
   发生在任何本片改动代码执行**之前**（用例顺序与基线逐行一致）；
   同 ELF（`53072316fc4d`）复跑 run-25845 即 PASS ⇒ 记「抖动已清除，不归因」。
2. **`handles,aurorafs-rw` 档 `t_q2_workload_slots` 确定性红**
   （`回滚不成立 va22->23(差 1) 收尸=4 回滚=0`）：同 ELF 复跑同红（run-25849/25850，
   `c905a32bf413`）；**stash 本片改动后 HEAD 基线同红**（run-25851，`a43992417750`）
   ⇒ 既有老账，该档不在判定表矩阵内故无人看守。aurorafs 全部判据在该档绿
   （store/pagecache 盘隔离/direct-disc/写路径）。**未修，另行立案。**

### 读数

| 项 | 前 | 后 |
|---|---|---|
| `fs-open,aurorafs-ro` 行 | FAIL(35)，mount/product/store 三红 | **PASS(33)**（run-25845）|
| product `data_lba` | 24（合成残留）| **32**（真 mkfs 值）|
| mount 损坏原子/seek原子 | false | **true** |
| store 隐藏传播 | 打印格全真却 ⇒ false | **挂载/产品显式打印** |
| 盘隔离判据 | 不存在 | **存在且 N1/N3 双向证红** |
| `check` | 56/56 | **56/56** |
| 整链 126 行 | 119 符合 / 7 不符合（12-11 老账，chain-755 轮） | **121 符合 / 5 不符合**：本行 `PASS(rc=33) 期望 PASS(rc=33) -> 符合`，零新增红行；余 5 条为老账原样（帧缓冲图案 / 用户通知broker（§239 签名逐字同）/ 按键注入 / 变体用时 / S5 init HANG 120.1s） |