# ADR-322：`WRITE_STEPS` 的执行者（AuroraFS 写路径第二片）

状态：**已采纳（2026-12-02）**。关联：ADR-321（顺序表与准入校验）、ADR-266（同样的「纯函数进 crate、宿主测试共用」手法）；BACKLOG §618。

## 1. ADR-321 留下的洞

ADR-321 把写事务的顺序提成了一张表 `WRITE_STEPS`，但**没有执行者** ——
它是一张规格表，谁都不按它走。本片补上。

## 2. 为什么不写进 `kernel/src/filesystem/aurorafs.rs`

两个理由：

1. 那个文件已经 1000+ 行，且它的 `BlockStore` 绑死了 `AhciDisk`；
2. **宿主测试与内核要共用同一份执行逻辑** —— 这是 ADR-266 对 TCP 用过的同一招
   （`crates/host-tcp` 同时被内核与 `cargo test` 使用）。

所以执行者放 `crates/host-aurorafs/src/write.rs`，通过两个 trait 抽象外部依赖。

## 3. 抽象：`WriteTarget` + `BlockStore`

```rust
pub trait BlockStore {
    type Error;
    fn read_block(&self, lba: u64, out: &mut [u8]) -> Result<(), Self::Error>;
    fn write_block(&self, lba: u64, bytes: &[u8]) -> Result<(), Self::Error>;
    fn flush_blocks(&self) -> Result<(), Self::Error>;
}
pub trait WriteTarget {
    type Error;
    fn store(&self) -> &dyn BlockStore<Error = Self::Error>;
    fn allocator(&mut self) -> &mut dyn NodeAllocator<Error = Self::Error>;
}
```

**为什么另开 `BlockStore` 而不直接用 `Store`**：`Store` 的关联类型 `Error` 来自超 trait `BlockData`，
所以 `dyn Store<Error = E>` 写不出来（`E0437`）。第一版就是这么撞的。
薄包装把「按 LBA 读写 + flush」三件事单独暴露，绕开这个语言限制。

## 4. 执行结果带 `steps_done`

```rust
pub struct Executed { pub steps_done: usize, pub data_lba: u64, pub inode_lba: u64 }
```

**「走到第几步」比「成没成」更能定位问题。** 一个 bool 只能告诉调用方失败了，
而 `steps_done` 能告诉它失败在分配、写数据、还是 flush。

## 5. 失败时不回滚 —— 这是 COW 的设计

- `PublishRoot` **之前**失败 ⇒ 旧 root 仍然有效，盘上多出来的孤儿块由分配器 GC 处理；
- `PublishRoot` **之后**失败 ⇒ 新 root 已生效，只是 flush 没做完（下次挂载会看到它）。

本片**没有实现 `PublishRoot`** —— 那需要 manifest 与 root 槽选择逻辑，属于内核侧。
执行者走到那一步**什么都不做**，由调用方决定。

## 6. 两个实测踩到的坑（都值得记）

### 6.1 `encode_header` 要求 payload 是扇区整数倍且零填充

第一版直接传裸数据，`StepMismatch(1)`。看 `data.rs` 才发现：

```rust
if payload.is_empty() || payload.len() % SLOT_BYTES != 0 { return Err(DataError::Length); }
```

它按**扇区**算 CRC 与计数，不按字节。改成补零到扇区边界后通过。

### 6.2 一条**空转**的测试

`allocator_exhaustion_stops_at_the_failing_step` 第一版是绿的，但它是空转的：
测试用的 `SeqAlloc` **完全忽略 `limit` 字段**，永远返回 `Ok`，
而测试断言 `NoSpace` —— 它**本该红**。

修好后加了一条「分配失败时不许写盘」的断言。

**这条比变异证红更值得记**：变异证红能发现「判据删掉后不变红」，
但发现不了「判据从来没被触发过」。两者是不同的漏洞。

## 7. 读数

- `cargo test -p host-aurorafs`：**137 passed**（ADR-321 的 125 + 执行者 4 + 修测试带来的其他）。
- 三条执行者变异精确变红：

| 变异 | 红掉的测试 |
|---|---|
| M6 校验失败后仍写盘 | `check_failure_never_touches_disk` |
| M7 inode 里写错 `data_lba` | `written_data_header_and_inode_roundtrip` |
| M8 发布前 flush 变空操作 | `execute_walks_every_step_and_writes_data_before_inode` |

- M8 第一版**编译失败**（match 少了 `FlushBeforePublish` 分支）—— 与 ADR-321 §3.1 同一个坑，
  又一次踩到。**变异脚本必须区分编译失败与测试失败。**

## 8. 本片**没有**做的

- **没有实现 `PublishRoot`** —— 执行者走到那步什么都不做；
- **没有 B 树插入** —— `AllocNode` 只分配不插，`WriteNode` 是空的。这意味着写进去的 inode
  **在命名空间里查不到**（没有 path_hash → inode_lba 的映射）；
- **没有把 `/aurora` 改成可写**（仍 `writable: false`）；
- 没有页缓存、并发挂载、多级目录、truncate/rename/unlink；
- **没有跑 QEMU**，全部宿主测试。

## 9. 未决

1. B 树插入（COW 路径复制）—— 这是让写入**可见**的前提，格式层已有 `btree` 的读侧与 `insert`，
   但执行者还没接。
2. `PublishRoot` 的调用方与 root 槽选择策略。
3. `/aurora` 可写是否用独立特性 `aurorafs-rw`。
