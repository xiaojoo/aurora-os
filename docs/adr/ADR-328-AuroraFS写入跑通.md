# ADR-328：AuroraFS 写入在 QEMU 里跑通（第六片，收口）

状态：**已采纳（2026-12-02）**。关联：ADR-326/327（前两片）、ADR-280/289（事务协议）；BACKLOG §624。

## 1. 结果

```
aurorafs-write: data_lba=19 inode_lba=20 used=29→33 世代=8→9 写入=true 可读=true ⇒ true
判定=PASS qemu_rc=33
```

**AuroraFS 的写入在 QEMU 里完整跑通，且跨重启可见。**

## 2. 根因：`record()` 与 `record_for_publish()` 差一次换边

ADR-327 留下的 `发布失败 分类=记录槽未换边`，根因是：

| 方法 | 返回什么 | 谁要它 |
|---|---|---|
| `CowAllocator::record()` | `slot = self.active`（**刚写完的**槽） | 诊断、快照 |
| `CowAllocator::record_for_publish()` | `slot = active 的对面`（**下一个要写的**槽） | `transaction_target` |

`transaction_target` 要求 `record.slot == current.root.slot 的对面`。
而分配 N 次后 `active` 是「刚写完的」，发布要的是「下一个」—— **差一次换边**。

QEMU 日志（加逐次分配日志后）：

```
aurorafs-alloc: ok start=19 gen 8→9  active B→A used=30
aurorafs-alloc: ok start=20 gen 9→10 active A→B used=31
aurorafs-alloc: ok start=21 gen 10→11 active B→A used=32
aurorafs-alloc: ok start=22 gen 11→12 active A→B used=33
```

**分配器本身完全正常**（世代 8→12，每次换边）。问题只在「发布时用哪个槽」。

## 3. 新增 `record_for_publish()`

```rust
pub const fn record_for_publish(&self) -> AllocatorRecord {
    let state = self.state(self.active);
    let target = match self.active { Slot::A => Slot::B, Slot::B => Slot::A };
    AllocatorRecord { slot: target, generation: state.generation, used: state.used, bitmap: state.bitmap }
}
```

世代与位图沿用 `active` 的（那是最新状态），只把 `slot` 换成对面。

`NodeAllocator` 加了一个默认退回 `record()` 的 `record_for_publish()`，所以既有实现不受影响。

## 4. 一次**宿主测试测不出来**的修复

修好之后我照例跑变异 M17（把 `record_for_publish` 退回 `record`）—— **它绿了**。

原因：测试用的 `SeqAlloc` 没实现 `record_for_publish`（默认退回 `record()` → `None`），
执行者于是用调用方传的那份，那份的 `slot` 恒为 `B`，**恰好与 `initial_txn()` 的 `target=A` 不冲突**。

**这是「合成环境比真实环境宽容」的又一例** —— 与前面几轮的夹具空转、量具把转义符当分隔符、
编译失败误判成测试失败是同一族。

补了一条 `publish_must_use_record_for_publish_not_record`：
用一个 `active` 语义明确的 `SlotAware` 分配器把「发布用对面槽」钉死。M17 现在精确变红。

**这条测试写了两版才对**：第一版把 `active` 初始化成 A，结果测试自己红了 ——
那正好暴露我对「`active` 是刚写完的还是下一个要写的」理解有偏差。用测试反推语义，
比读代码猜更可靠。

## 5. 读数

- `cargo test -p host-aurorafs`：**144 passed**（143 + 新增的槽位语义测试）。
- `run --features aurorafs-rw`：**判定=PASS**，`ktests 180`，写入与可读双 true。
- `check` **28/28**。
- 变异 M17 精确变红。

## 6. 仍未做的

- **`/aurora` 仍 `writable: false`** —— 执行者跑通了，但产品挂载点没改；
- 页缓存、并发挂载、多级目录创建、truncate/rename/unlink、B 树删除；
- 真实断电注入（当前只有宿主建模）；
- 真机未验证。

## 7. 下一步

接产品路径：改 `MOUNTS` 表的 `writable`、让 `fs_open` 的写路径调 `write_file`。
那是「开可写」的最后一步，也是第一次让用户态程序真的写 AuroraFS。
