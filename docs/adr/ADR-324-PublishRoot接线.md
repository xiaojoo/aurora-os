# ADR-324：`PublishRoot` 接线（AuroraFS 写入跨重启可见）

状态：**已采纳（2026-12-02）**。关联：ADR-321/322/323（顺序表、执行者、B 树插入）、ADR-280（A/B 双槽）；BACKLOG §620。

## 1. ADR-323 留下的最后一步

ADR-323 之后写入**在同一次运行内**可见，但 `PublishRoot` 是空的 —— 新根只在内存里，
**重启后查不到**。本片补上这一步。

## 2. 先说清楚：机制早就有，缺的是调用

和 ADR-323 一样的教训又出现了一次：

`crates/host-aurorafs/src/lib.rs` 里 `pub fn publish_root<S: Store>` **早就实现了**，
内核 `kernel/src/filesystem/aurorafs.rs` 只是转发它：

```rust
pub fn publish_root(store: &BlockStore<'_>, current: &Selection, next: &Superblock)
    -> Result<Selection, StoreError<BlockError>> {
    host_aurorafs::publish_root(store, current, next)
}
```

它的语义就是 A/B 双槽的原子切换：**写非活动槽 → flush → 返回新 Selection**。

**所以「PublishRoot 没做」这句话同样不准确 —— 缺的是执行者不调用它。**
这已经是第三次同类：ADR-318（virtio 多扇区）、ADR-323（B 树插入）、本片（publish_root）。

## 3. 执行者里的实现

```rust
Step::PublishRoot => {
    let next = Superblock {
        generation: selection.superblock.generation + 1,
        root_lba: *root,
        root_generation: selection.superblock.root_generation + 1,
        ..selection.superblock
    };
    let sel = publish_root(store, &selection, &next)?;
    *selection = sel;
}
```

**为什么这里是唯一的原子点**：前面任何一步失败，旧槽仍然有效；这一步之后失败
（比如 flush 没做完），新槽已经是「更新的一代」，下次挂载会选它 ——
要么旧、要么新，**不会半新半旧**。

## 4. 读数：两条旧断言自己变红

接上 `publish_root` 后，两条断言红了，**两条都是正确的新事实**：

| 断言 | 原值 | 新值 | 为什么 |
|---|---|---|---|
| 写次数 | 5 | 6 | `publish_root` 要写一个 superblock 槽 |
| flush 次数 | 2 | **3** | `publish_root` 内部自己 flush 一次 |

flush 那条尤其值得记：`WRITE_STEPS` 有 `FlushBeforePublish` 与 `FlushAfterPublish` 两次，
而 `publish_root` 内部**又** flush 一次 —— 所以是 3。
这不是冗余：`publish_root` 的 flush 保证「槽写完」，
`FlushAfterPublish` 是第二道（防止某个实现的 flush 只刷了一部分）。

## 5. 负样本（三条，全部精确变红，`ran: true`）

| 变异 | 红掉的测试 |
|---|---|
| M12 发布时 generation 不前进 | 6 条（含 `publish_alternates_slots_...`） |
| M13 发布后不更新内存里的 `selection` | `publish_alternates_slots_so_old_superblock_survives` |
| M14 `root_lba` 发布成旧值 | `publish_makes_the_write_visible_after_a_restart` |

### 5.1 变异检测器这次修对了

ADR-323 §5.1 记的坑是：用 `'error:' not in txt` 判「编译成功」，
而 cargo 测试失败时**也打印** `error: test failed`，于是把「测试红了」误判成「编译失败」。

本片改成判 `ran = 有 'test result' 行`。三条变异全部 `ran: true` —— **检测器现在可信了**。

## 6. 两条核心判据

- `publish_makes_the_write_visible_after_a_restart`：写完「重启」，
  用 `read_latest` **从盘上重新选槽**（不碰内存里的 sel/root），必须能查回刚写的条目。
  这是 `PublishRoot` 存在的唯一理由。
- `publish_alternates_slots_so_old_superblock_survives`：发布必须切到**另一个**槽，
  旧槽不被覆盖 —— 这是「新一代写坏了还能退回旧的一代」的来路。

## 7. 本片**没有**做的

- **`/aurora` 仍 `writable: false`** —— 挂载点没改。执行者已经能跑完整条链，但产品路径还没接。
- 没有页缓存、并发挂载、多级目录创建、truncate/rename/unlink、B 树删除；
- **没有跑 QEMU**，全部宿主测试。

## 8. 未决

1. `/aurora` 可写：改 `MOUNTS` 表 + 引入 `aurorafs-rw` 特性（避免改无关档的 `-C metadata`，见 ADR-298）。
2. 执行者接进内核 `filesystem/aurorafs.rs`，替换现在那条只读 `open()`。
3. **分配器记录（`AllocatorRecord`）的发布：现在只发了 superblock，没发 allocator 位图。**
   本片专门写了一条测试 `allocator_state_is_not_published_yet_so_restart_loses_it` 记录这个缺陷，
   而不是让它埋在代码里。它断言的是「重启后 `used == 0`」——一旦有人把 allocator 发布补上，
   这条会红，那时把它改成「重启后 used 不丢」即可。
   那意味着**重启后分配器会认为所有块都空闲**，会把已用的块再分一次 —— 这是真 bug，必须先修再开可写。
