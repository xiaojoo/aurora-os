# ADR-333：`/aurora` 真正可写（世代固定是最后一块拼图）

状态：**已采纳（2026-12-02）**。取代 ADR-329/330/331 的未收敛状态；BACKLOG §629。

## 1. 结果

```
aurorafs-prodwrite: 挂载可写=true 产品写=true 写后可读=true ⇒ true
判定=PASS qemu_rc=33   ktests: total=181 passed=181 failed=0
```

**产品路径的写跑通了。** `/aurora` 从「挂载表说可写」变成「真的能写、写后能读」。

## 2. 根因：数据头与根世代的来源不同

逐行插桩后一行日志定位：

```
aurorafs-open: 世代/大小不符 path=/PRODWR.TXT hdr_gen=9 root_gen=12 hdr_bytes=18 stat_size=18
```

`hdr_bytes == stat_size`，只有世代不符：**数据头是 9，根是 12**。

原因：

| 时刻 | 已分配块数 | 分配器世代 |
|---|---|---|
| `WriteData`（写数据头） | 1 | **9** |
| `PublishRoot`（写根世代） | 4 | **12** |

数据头在**第一次分配后**就写了，而 `root_generation` 取的是**所有分配完成后**的快照。
两者差 3 个分配。

## 3. 修法：把世代钉在数据头那一刻

```rust
// WriteData 里
let data_generation = allocator.record_for_publish().map(|r| r.generation).unwrap_or(...);
pinned_generation = data_generation;

// PublishRoot 里
let mut record = allocator.record_for_publish().unwrap_or(alloc_record);
if pinned_generation != 0 { record.generation = pinned_generation; }
```

**为什么钉在数据头那个世代**：数据头是**第一个**写下去的东西，后面所有分配都发生在它之后。
用它做整次写入的世代标记是自洽的 —— 而不是「拿最后一次分配的世代去追认前面写的东西」。

## 4. 一条被撤回的错误结论

ADR-331 说「AHCI 口 2 持续设备错误」，依据是 `tfd=0x0050`。

**那是错的**：驱动里 `tfd` 低字节是 status、高字节才是 error，`0x50 & 0x01 == 0` —— 没有 ERR 位。
`0x50` 是 `DRDY|DSC`，正常就绪状态。762 行 `取证` 是驱动在正常记录每次传输。

ADR-332 撤回了它。**教训：判断寄存器位含义之前先读驱动的位定义，不要凭印象。**

## 5. 方法论：这次为什么找到了

ADR-330 我在**三处关键点**插桩，全没打 —— 因为失败在第四处（日志之外）。
ADR-332 §4 写「需要逐行插桩」，照做之后**一次就定位**。

三次插桩的对比：

| 轮次 | 插桩位置 | 结果 |
|---|---|---|
| ADR-330 | 3 处关键点 | 全没打，误判成「代码没执行」 |
| ADR-331 | 加 AHCI 观察 | 误读 `tfd` 位含义，得错结论 |
| ADR-333 | **`open` 里每一处 `?` 都插** | 一次定位到 `hdr_gen=9 root_gen=12` |

**插桩密度不够时，「没打日志」会被误读成「没执行」；够密之后，日志直接说出答案。**

## 6. 读数

- `cargo test -p host-aurorafs`：**144 passed**。
- `run --features aurorafs-rw`：**判定=PASS**，`ktests 181 / 181`，产品写三条判据全真。
- `check` **28/28**。

## 7. 仍未做的

- **用户态 `write` 连续落盘**：当前是「打开即写」，数据内容是内核固定的探针串，不是调用方给的；
- 页缓存、并发挂载、多级目录创建、truncate/rename/unlink、B 树删除；
- 真实断电注入、真机。

## 8. 下一步

让 `write` 系统调用真的把用户数据写进 AuroraFS —— 那需要文件游标与增量写，
是 `/aurora` 从「能写」到「可用」的最后一层。
