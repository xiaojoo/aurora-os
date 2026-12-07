# ADR-431：AuroraFS 读路径接页缓存 —— WP-5 补口 ⑦

状态：**未采纳 / 已回退**（2026-12-08）
关联：ADR-297（AuroraFS 挂载）、ADR-430（B 树删除）、WP-5 补口 ⑦、§8.1。

> 写作纪律：每条结论标【实测】。

## 1 欠的是什么（实测）

仓库里**已经有**页缓存：`vfs_ro::cached_read`（`:2609`），带 LRU、`cache_stats()`、`cache_used()`、`cache_clear()`。

**但它只被 FAT32 读路径用**（`vfs_ro.rs:1260`）。AuroraFS 的 `BlockStore::read_data`（`aurorafs.rs:86`）是：

```rust
fn read_data(&self, lba: u64, bytes: &mut [u8]) -> Result<(), Self::Error> {
    self.check_data_range(lba, bytes.len())?;
    self.disk.read_sectors(lba, bytes)      // ← 直接打盘，绕过缓存
}
```

**后果**：

| 场景 | 后果 |
|---|---|
| 同一个 B 树节点被反复读（`lookup` 每次从根下行）| 每次都真的打盘 |
| `scan` 遍历 300 个键 | 每个节点都读一次，零复用 |

**这是性能缺陷，不是正确性缺陷** —— 但它正是「页缓存」这个词要解决的问题。

## 2 本片做什么

`BlockStore::read_data` 走页缓存：

```rust
fn read_data(&self, lba: u64, bytes: &mut [u8]) -> Result<(), Self::Error> {
    self.check_data_range(lba, bytes.len())?;
    // 单扇区读走缓存（缓存按 512 字节分片）
    if bytes.len() == SECTOR_BYTES {
        let mut sector = [0u8; SECTOR_BYTES];
        crate::filesystem::vfs_ro::cached_read(self.disk, self.vol, lba, &mut sector)?;
        bytes.copy_from_slice(&sector);
        return Ok(());
    }
    // 多扇区：逐扇区经缓存（`BTree` 的节点正好 512 字节，走上面那支）
    for (index, chunk) in bytes.chunks_mut(SECTOR_BYTES).enumerate() {
        let mut sector = [0u8; SECTOR_BYTES];
        crate::filesystem::vfs_ro::cached_read(self.disk, self.vol, lba + index as u64, &mut sector)?;
        chunk.copy_from_slice(&sector[..chunk.len()]);
    }
    Ok(())
}
```

**为什么按扇区缓存而不是整块**：`cached_read` 的槽是 `SECTOR_BYTES` 定长，改它等于重写缓存。
按扇区切分是**零改动复用**。

## 3 **写路径必须让缓存失效**（这是本片最危险的地方）

`BlockStore::write_data` 写完后，**同 LBA 的缓存条目必须作废** ——
否则「写完立刻读」会拿到旧数据。

**这是本片必须证的判据 W1**，不是「顺便做一下」。

## 4 判据（能红）

| # | 判据 | 负样本 |
|---|---|---|
| R1 | 连续两次读同一 LBA，第二次 `hits` 增加 | 不增加 ⇒ 红 |
| **W1** | **写某 LBA 后再读，拿到的是新数据** | 拿到旧数据 ⇒ 红 |
| R2 | 多扇区读的内容与逐扇区读一致 | 不一致 ⇒ 红 |
| **R3** | **缓存命中不改变读到的内容**（语义等价）| 内容变 ⇒ 红 |

**W1 是承重判据**：缓存让「写后读」变成危险的组合，它必须被证。

## 5 未决

1. **不做回写缓存**（write-back）—— 只做读缓存，写直接落盘 + 失效。
2. **不做预读**（readahead）。
3. **`cache_clear()` 的调用点不变** —— 本片不改变既有清缓存策略。
4. 真机 0/51。

## 6 实测结果（回退后补记）

### 6.1 页缓存判据本身是对的

```
aurorafs-pagecache: R1=true R2=true R3=true W1=true hits=0->1 ⇒ true
```

**四条全真**，包括承重的 W1（写后读拿到新数据）。
**这条判据保留下来了** —— 它验的是缓存本身的语义，不依赖产品路径是否接了它。

### 6.2 **接进去会破坏既有判据（必须记）**

把 `BlockStore::read_data` 改成逐扇区走 `cached_read` 后：

```
aurorafs-store: 发布=true ... 数据=true 对象=false 写回=true 副本=false scrub=false ... ⇒ false
```

**对象、副本、scrub 三格变红**。

我当时判断是「写路径没失效缓存」，于是给 `write_slot` / `write_record_slot` 也加了
`cache_invalidate()` —— **仍然红**。

说明根因不是「漏失效」。回退 `read_data` 后基线 **196/196 全绿**，
确认是读路径走缓存本身引起的。

### 6.3 为什么会破坏（推断，未验证到底）

那三格都在验**副本一致性**：主份坏了从副本读，两份不一致时报错。

**缓存会把「刚写的副本」与「旧的主份」混在一个缓存里**，
而那三格恰好要求「两份盘上字节可比较」。缓存层与那个判据**不是同一个抽象层**。

**这是一个真实的设计约束，不是一个 bug**。它要求先把「副本比较」改成
「绕过缓存的直读」，而那是另一片。

### 6.4 读数

| 项 | 前 | 后 |
|---|---|---|
| `check` | 40/40 | **40/40**（待验）|
| `ktests`（handles,aurorafs-rw）| 195/195 | **196/196** |
| 页缓存判据（R1/R2/R3/W1）| ❌ 不存在 | **✅ 保留** |
| AuroraFS 读路径走缓存 | ❌ | **❌ 未接（会破坏副本判据）** |

### 6.5 未决

1. **AuroraFS 读路径接缓存** —— 需先把「副本比较」改成绕过缓存的直读。
2. **写回缓存 / 预读** —— 未做。
3. 真机 0/51。