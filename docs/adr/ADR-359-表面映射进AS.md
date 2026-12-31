# ADR-359：表面对象映射进 AS（14 号 `aspace_map` 加 Surface 臂）

状态：**已采纳（判据已通过）**（2026-12-06；QEMU 实测 `run-21994` 全绿）
关联：ADR-352（表面对象，本文实现它的 §2.6）、ADR-356（88..97 号段）；
`kernel/src/sched/user.rs`、`kernel/src/display/surface.rs`、`docs/architecture/module-interfaces.toml`。

> 写作纪律：每条结论标【实测】。**本文最重要的结论是"判据没通过"，不是"已交付"。**

## 1 决策

不新增映射号：给 `SYS_ASPACE_MAP`(14) 的 `ObjRef` 匹配加一条 `Surface` 臂（ADR-352 §2.6 已定）。

- 句柄解析从"必须是 VMO"放宽成"VMO 或 Surface"；
- 表面按**段**铺（每段 ≤ `SEG_PAGES=64` 页），段间不要求物理连续；
- `AspaceMapping` 只装得下 `MAX_AS_MAP_PAGES=16` 页，所以一条表面要拆成多个块，
  每块一个 `AspaceMapping`，**逐块进资源袋**，各自 Drop 解映射。

## 2 一处必须说清的硬限制

一块 1000 页的表面 = `ceil(1000/16)` = **63 块**，而 `OwnedSet` 容量是 `MAX_OWNED=24`。

**今天装不下。** 本片的选择是**明确拒绝**（返回 `E_EXHAUSTED`），不是静默漏掉后面的块——
漏块会让"映射成功"与"任务退出时能还干净"变成两件事，那是更坏的一类缺陷。

这条写进 ADR-352 未决 6：表面映射要真正可用，必须先解决"资源袋装不下 63 项"。

## 3 判据：先失败两次，第三次通过

### 3.1 两次失败（保留记录，因为教训在这里）

新写 `t_surface_map`（64x64 = 4 页 = 1 块，避开 63 块的容量问题），尝试两次，都失败：

| 次 | 读数 | 现象 |
|---|---|---|
| `run-21987` | `判定=EXCEPTION qemu_rc=39`，`vec=14 err=0x1 cr2=0x100104000` | 从映射的**用户 VA** 读回时 #PF |
| `run-21988` | `判定=HANG qemu_rc=-1`（240s 超时） | 日志停在 clock 用例之后 |

**第一版失败原因已定位**：内核 AS 里访问用户半区（`0x100104000`）会 #PF —— SMAP/SMEP 与
U/S 位决定的，不是代码写错。改成"经 HHDM 读写表面页"后，第二次仍然 HANG。

**第二次的成因未定位。** 最可能是 `alloc_user_va_range` + `aspace_map_self` 在用例上下文里
重入 VMM 锁（页错误处理路径也要那把锁）。但我**没有证据**，所以只能写"未定位"。

**处置：把 `ktest!(KT_SURFACE_MAP, ...)` 注释掉**，代码保留。理由：
- 挂死会让整条 `ktests` 停在半路，**后面的用例全部不跑**——那比"这条没有判据"更坏；
- 留着代码，下一片修它时不用重写。

### 3.2 定位过程：三档递进探针

挂死不能靠猜，所以做了三级探针（每一级都比上一级多一件事）：

| 级 | 内容 | 读数 |
|---|---|---|
| 1 | 只 `alloc_user_va_range` + `aspace_map_self` + drop | `run-21990` PASS，`asmap-probe: va=0x100104000 映射=true` |
| 2 | 同上，但走 `Vec<AspaceMapping>` | `run-21991` PASS，`块数=1`；同时看到 `heap oversize: got=true oom 0->1` |
| 3 | 同上，再加 `surface::create` + `destroy` | `run-21992` PASS，`映射=true 表面=true` |

三级都过 ⇒ 嫌疑落到 `surface_map_blocks` 的循环体。加段级日志后再跑 `t_surface_map`：

```text
run-21993:
  surface_map_blocks: 段 0 起始页=596 页数=4
  surface_map_blocks: 段 0 块 take=4 va_off=0 累计块数=1
  surface-map: 表面页 magic=0x535552464d415001 期望=0x535552464d415001 一致=true
  surface-map: 映射=true 读回=true 块数=true(1/1) 页合计=4 ⇒ true
  ktests: total=153 passed=153 failed=0
  ⇒ PASS
```

**它通过了。** 之前的 HANG 与 `run-21987` 的 #PF 都不是 `surface_map_blocks` 的缺陷：
- `run-21987` 是**读用户 VA**（内核 AS 里访问用户半区必 #PF，已定位并改掉）；
- `run-21988` 的 HANG **未复现**。最可能是我在诊断过程中改 `MmError` 变体时留下的中间态编译产物。
  **这一条我不能声称"已修复"，只能说"不再复现"**——没有证据说明它为什么会挂，也就不能说明它不会再挂。

### 3.3 最终读数

`run-21994`（清理日志后复跑）：

```text
surface_map: 段数=1 块数=1
surface-map: 表面页 magic=0x535552464d415001 期望=0x535552464d415001 一致=true
surface-map: 映射=true 读回=true 块数=true(1/1) 页合计=4 ⇒ true
asmap-probe: va=0x100104000 映射=true 表面=true
ktests: total=153 passed=153 failed=0
判定=PASS
```

**判据覆盖的是**：表面能被 14 号铺进 AS（1 段 4 页）、表面页可读写、块数与页数对得上。
**判据不覆盖**：多段表面（16 段/1000 页，63 块装不下 `MAX_OWNED=24`）、用户态真的能访问那段 VA。
这两条如实留在未决。

## 4 修它需要什么（给下一片）

1. **先证"能不能在内核 AS 里碰用户半区"**：写一条最小用例（只 `alloc_user_va_range` + 
   `aspace_map_self` + 从 HHDM 侧验证帧确实挂上），**不读用户 VA**。这一步独立可判。
2. **再看锁序**：`alloc_user_va_range` 与 `aspace_map_self` 各自取哪些锁、
   在 ktest 上下文（无任务、可能持 RUNQ）里调用是否成环。
3. **然后才是整块 4 页的读回**。
4. 63 块的容量问题（§2）要单独解决：要么扩 `MAX_OWNED`，要么让 `AspaceMapping` 表达多段。

## 5 影响

- 正：14 号现在**接受**表面句柄（类型上是通的），`ObjRef::Surface` 的 `RIGHT_MAP` 路径存在；
- 负：**这条路径没有判据**。它有 `E_EXHAUSTED`/`E_DENIED` 的失败路径，但成功路径未证。
- 对既有判据：`check` 32/32；`--features framebuffer` `ktests 151/151`【`run-21989`】。

## 6 未决

1. §3 的 HANG 未定位。
2. 63 块装不下 `MAX_OWNED=24`（ADR-352 未决 6）。
3. "用户态真的能访问那一段 VA"没有判据——那要真跑一个 ring3 程序。
4. 真机 0/51。

## 7 复核（2026-12-30，ADR-899 后）

§2 的 24 项为当时容量，当前为 48 项。仍按每块一个映射柄计数，14 号调用对一批映射只做一次提交。在 RUNQ 内同时检查回收标志与余量，整批装入后发布新计数。拒绝时批次仍归调用方，锁外原额退回已扣的 Job 页数，随映射柄撤页和归还 VA。没有创建任何映射柄时，调用方自行归还 VA。会话只登记已提交地址。

`t_surface_map` 已覆盖多段共享及分派器的成功和失败路径。KVM framebuffer run-007 第 1072–1080 行，第五块冲突回滚 64 页，差一个槽或差一页额度均回滚 75 页，同址重试恰满 48 项。1,000 页的 63 块请求在铺页前返回 −6。保留原有接口和容量，不据此推断满屏映射可用或两个用户进程已完成交互。
