# ADR-401：`aurorafs-rw` 产品档首跑（补 ADR-388 未决 3）

状态：**已采纳**（2026-12-07；**判定 PASS**，`ktests 193/193`）
关联：ADR-388（WP-5 ⑤）、ADR-386/387/389（⑥⑦）；`kernel/src/filesystem/fs_open.rs`。

> 写作纪律：每条结论标【实测】。

## 1 补的是哪条欠账

ADR-388 §5 未决 3 原文：

> 本片的判据是**文本判据 + 代码结构**，没有跑 QEMU 产品档（那要 `aurorafs-rw` 档跑通）。
> **如实记**：A1/A2 是结构层面的，产品档实测未在本片重跑。

另外 BACKLOG §650 的表格里 ⑤ 标的是「✅ 本片达成（结构层面；**产品档未跑**）」。

## 2 本片做了什么

只做一件事：**跑 `--features aurorafs-rw`**。

```
判定=PASS qemu_rc=33 用时=20.1s 启动产物=aurorafs-rw/elf cc53788ab5c5
ktests: total=193 passed=193 failed=0 table_invalid=false
```

**没有代码改动。** 这一片的产物是「证据」，不是「改动」。

## 3 关键读数（`run-22169`）

写路径真的走通了：

```text
aurorafs-write: data_lba=46 inode_lba=48 used=49→54 世代=12→13 写入=true 可读=true ⇒ true
```

`used 49→54`（分配了 5 个块）、`世代 12→13`（发布了一代）、`写入=true 可读=true`
—— 这三条合起来才叫「写了并且能读回来」。

分配器每轮都恢复：

```text
aurorafs-write: 分配器已恢复 used=29 空闲=99
aurorafs-write: 分配器已恢复 used=34 空闲=94
aurorafs-write: 分配器已恢复 used=39 空闲=89
aurorafs-write: 分配器已恢复 used=44 空闲=84
aurorafs-write: 分配器已恢复 used=49 空闲=79
```

**每轮递增 5**（一次写事务的块数），且 `used + 空闲` 恒为 128 —— 账是闭合的。

## 4 一个**必须说清**的读数：「校验失败 AlreadyExists」

日志里有这一行，看着像失败：

```text
aurorafs-write: 校验失败 AlreadyExists
```

**它不是失败。** ADR-388 的 A3 正是把它定义成**正常情况**：

> `write_file` 本来就支持 `expect_inode`：`AlreadyExists` 表示「已经有了」，
> 那是**正常情况**（覆盖语义由 close 的提交负责），不是失败。

而 `fs_open` 里对应的分支是 `WriteOutcome::Check(WriteError::AlreadyExists) => {}` —— 空操作。
**日志说「校验失败」，代码当作正常放行** —— 这两个说法不一致，是**日志措辞的问题**。

**本片不动它**（改日志措辞会牵动按中文锚点匹配的判定行），但记在这里免得下一个人误读。

## 5 仍未达成的

`aurorafs-rw` 档跑通**不等于** ⑤ 的产品闭环完整：

| 项 | 状态 |
|---|---|
| `fs_open` 写打开 | ✅ 本档实测 |
| `write_file` 落盘 | ✅ 本档实测（`used 49→54`、`世代 12→13`）|
| **`close` 提交**（写缓冲） | ✅ `aurorafs-writeback: 暂存=true 入队=true pump=true 失败重试=true` |
| **>4096 字节**（⑦） | ❌ 内核 `BUF_BYTES` 仍是 4096（ADR-386 未决 1）|
| **rename/truncate 完整事务**（⑥） | ❌ 只有判定函数（ADR-387/389）|

**所以 ⑤ 可以说「产品档实测通过」，⑥⑦ 不能。**

## 6 读数

| 项 | 前 | 后 |
|---|---|---|
| `aurorafs-rw` 产品档 | **未跑** | **PASS**（`ktests 193/193`）|
| `check` | 36/36 | **36/36** |

## 7 未决

1. **⑦ 的内核侧 `BUF_BYTES` 仍是 4096**（ADR-386 未决 1）。抬它要改成「追加到 VMO」，
   而 `peek` 的签名是 `&mut [u8; BUF_BYTES]`（调用方在栈上）—— **那是独立的一片**。
2. **⑥ 的 rename/truncate 完整事务没做**（ADR-387 只交付判定函数）。
3. **真机 0/51**。
