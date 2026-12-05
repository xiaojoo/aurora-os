# ADR-352：表面对象（SURFACE_CREATE）——可共享的大块像素内存

状态：**提案（提议稿，待阶段 B 一次性裁决）**（2026-12-06；证据来源：HEAD `5a79308` 源码实测 + AUI 方案 §2.2）
关联：AUI 方案 §2.2 / §2.5 / §3.3（`docs/design/AUI方案-图形栈与界面框架详细文档-整理稿.md`）；
ADR-356（88/89 号已预留，本文只定语义、不改号值）；ADR-350/351（容量基线扫描范围与显式名单）；
ADR-179（"栈数组不许跟容量走"）；ADR-074（VMO 与句柄的所有权形状）；ADR-067（惰性区间容量）；
**ADR-353**（表面句柄要能被 send/recv 才算"可共享"）；**ADR-354**（frame_done 的节流依赖事件计数）；
ADR-355（显示提交收的就是本文的表面句柄）。
本文是四份地基 ADR 的**第一份**：352（表面）→ 353（句柄）→ 354（事件）→ 355（显示提交）。

> 写作纪律：每条结论标【实测】（给文件与行号）或【推断】/【提案】。本文引用的每个行号都在
> HEAD `5a79308` 上复核过一遍（复核方式与读数见 §5.0）；工作区里 `kernel/src/sched/user.rs`
> 正被阶段 B 改动，所以行号一律以 HEAD 为准，不用工作区。

> **2026-12-06 补记（本 ADR 写作期间并行发生）**：工作区里阶段 B 已经**开始实现**本文的一部分 ——
> 新增了 `kernel/src/display/surface.rs`（未跟踪），其中 `MAX_SURFACES = 20`、
> `MAX_SURFACE_PAGES = 1000`、`MAX_SURFACE_SEGS = 16` 三个常量**恰好等于本文 §2.3 的提案值**。
> 本轮**实测**：`check_capacity_baseline()` 因此报三条
> `源码有但未登记: MAX_SURFACES = 20（kernel/src/display/surface.rs）`（另两条同形）。
>
> 这条读数同时证两件事：① **本文 §2.7 那条硬约束是对的**（`MAX_*: usize = 字面量` 的写法确实会被扫到、
> 漏登记确实会红）；② **本文仍是提案**——本 ADR 只定语义，登记由阶段 B 做（`docs/architecture/capacity-baseline.toml`
> 不在本任务的授权范围内）。
>
> **本文收尾时的复测**：阶段 B 随后在同一轮里补了 `[[const]]` 登记（**工作区未提交**的
> `capacity-baseline.toml:686/695/704`，HEAD 里还没有这三块——HEAD 那份只有 679 行），
> 三个值分别 20 / 1000 / 16，与本文 §2.3 一致，于是 `check_capacity_baseline()` **回到 `[]`（绿）**。
> 这条"红 → 补登记 → 绿"的往返，本身就是 §2.7 那条判据的**正样本**：
> 同一个常量，登记前红、登记后绿，中间只改了一处 `[[const]]`。

## 1 背景

### 1.1 要决策的是什么

一次 Wayland 式提交最少要六步（AUI §2.1）：客户端分配一块像素内存 → 映射进自己 → 把
"同一块物理内存"的句柄交给合成器 → 合成器只读映射 → 合成器提交给内核 → 内核通知"这一帧用完了"。
本文只解决**第一步**：Aurora 今天**没有任何原语能给出一块 1280×800×4 的像素内存**。

### 1.2 今天有什么（全部实测，HEAD `5a79308`）

| 原语 | 上限 | 出处 | 1000 页需要多少 |
|---|---|---|---|
| VMO 单对象 | 16 页 = 64 KiB | `kernel/src/memory/vmo.rs:37` `MAX_VMO_PAGES = 16` | **63 个 VMO**（`ceil(1000/16)`） |
| VMO 表（全系统） | 16 个对象 ≈ 1 MiB | `kernel/src/memory/vmo.rs:36` `MAX_VMOS = 16` | 全表只够 256 页 ⇒ **一块都凑不出来** |
| `mmap` 单区间 | 64 页 = 256 KiB | `kernel/src/memory/mm.rs:2753` `MAX_LAZY_PAGES = 64` | 差 **16 倍** |
| `aspace_map` 单次铺页 | 16 页 | `kernel/src/memory/mm.rs:2408` `MAX_AS_MAP_PAGES = 16` | 要调用 **63 次** |

一块 1280×800×4 = **4 096 000 字节 = 1000 页**（`PAGE = 4096`，`kernel/src/memory/mm.rs:25`）。
上表四个原语**一块都给不出来**——不是"要得多"，是"结构上装不下"：VMO 的页号是定长数组
`frames: [u64; MAX_VMO_PAGES]`（`vmo.rs:72`），单条 128 字节；表 16 条 ⇒ 整张 VMO 表
**全系统总容量 1 MiB**，还不够半块缓冲。

### 1.3 为什么现在必须决定

AUI 方案 §2.5 把"大块像素内存"列为 G1 之后全部里程碑的硬前置（G0.5）。而 88/89 号
（`SYS_SURFACE_CREATE` / `SYS_SURFACE_DESTROY`）已经由 ADR-356 预留、分派臂全是
`=> nosys()`（`kernel/src/sched/user.rs:412` / `:414`，臂在 `:5694` / `:5695`）。**号在、语义不在**，
阶段 B 之后每填一片都要重跑一遍全量门禁；语义必须在动手前定下来。

### 1.4 一处顺带发现的文档漂移（不是本文要改的东西）

`kernel/src/sched/user.rs:597` 的注释写"惰性区间表是 `MAX_LAZY_REGIONS = 8` 格"，
而源码 `kernel/src/memory/mm.rs:2752` 是 `MAX_LAZY_REGIONS = 4096`。
【实测】这是**注释过期**，不是容量变了。本文不改它（`user.rs` 归阶段 B 独占），
只记在这里：**引用容量时只认源码常量，不认注释**。

## 2 决策

### 2.1 对象形状

表面是一个**内核持有的页集合 + 元数据**，句柄可 dup / 可传 / 可 close：

```text
SurfaceInfoV1 {                 // 32 字节，固定布局，用户侧独立声明同一组偏移
  magic:   u32 = 0x5355_5246    // 'SURF'
  version: u16 = 1
  format:  u16                  // 白名单，见 2.2
  width:   u32                  // 像素
  height:  u32                  // 像素
  stride:  u32                  // 字节/行，必须 >= width * 4 且 4 字节对齐
  pages:   u32                  // 实际持有页数 = ceil(stride*height / 4096)
  flags:   u32                  // bit0 = 已清零；其余位必须 0
  reserved:[u32; 4]             // 必须全 0（形状检查，不静默忽略）
}
```

创建入参：`surface_create(width, height, format)`（`rdi/rsi/rdx`），**不接受客户端自报 stride**：
stride 由内核算成 `width * 4`（首期只有 32bpp，天然 4 字节对齐）。
理由：让客户端自选 stride 就要在映射路径上逐行校验，而"客户端说它是 ARGB8888"与
"它真的是"是两件事（AUI §2.2 的原话）。

### 2.2 格式白名单由内核校验，不信客户端自述

| 值 | 名字 | 每像素 | 首期 |
|---|---|---|---|
| `0x01` | `XRGB8888` | 4 | **收** |
| `0x02` | `ARGB8888` | 4 | **收**（预乘 alpha 由合成器保证，内核不管） |
| 其它 | — | — | **`E_INVALID`(-1)**，并记一次 `bad_format` 计数 |

内核在 `surface_create` 里做五件校验，任一不过就拒（**不降级、不猜**）：
`format` 不在白名单、`width == 0 || height == 0`、`width > MAX_SURFACE_W`（1280）、
`height > MAX_SURFACE_H`（800）、`stride * height` 溢出或超 `MAX_SURFACE_PAGES`。
**为什么由内核校验而不是合成器**：合成器信任客户端自述的格式，等于把"通道错位"
（画面出来了但颜色不对、几何全对、任何判据都不会红——`kernel/src/display/frame.rs:21-28`
记过同一个坑）搬进产品路径。

### 2.3 容量预算（必须登记进 capacity-baseline）

| 常量 | 提案值 | 依据 |
|---|---|---|
| `MAX_SURFACES` | **20** | 10 窗口 × 双缓冲（AUI §2.2 裁决：窗口数上限 10） |
| `MAX_SURFACE_PAGES` | **1000** | 1280×800×4 = 4 096 000 B / 4096 = 1000 页 |
| `MAX_SURFACE_W` / `MAX_SURFACE_H` | 1280 / 800 | 目标分辨率；超了拒，不缩放 |
| `MAX_SURFACE_SEGS` | **16** | 页集合按段记，段长 64 页（`ceil(1000/64) = 16`） |

总预算：20 × 1000 页 = **20 000 页 = 81 920 000 B = 78.125 MiB**，
占 `target_min_ram_mib = 1024`（`docs/architecture/capacity-baseline.toml:36`）的 **7.63%**。
这两个数【实测】用 Python 独立算过一遍：`4_096_000 * 20 / 1024 / 1024 = 78.125`、
`81_920_000 / (1024*1024) / 1024 = 0.0763`。

**注意**：`MAX_SURFACES` 现在是 20 而不是 AUI 里那个"10"。10 是**窗口数**上限；
双缓冲是每个窗口两块表面，所以表长必须是 20。若使用者要求"内核管双缓冲"（一个对象里两块），
表长可以回到 10 而内存不变——见 §3 备选 B。

### 2.4 超限行为：拒绝，不静默失败

| 情形 | 返回 | 为什么不是别的 |
|---|---|---|
| 表满（20 个表面都在用） | `E_EXHAUSTED`(-6) | 与 `vmo_create` 的 `TableFull`、`mmap` 超上限同口径：**"表就这么大"不是"参数错"**（`user.rs:612-616` 记过这条） |
| 单表面超 1000 页 | `E_TOO_LONG`(-3) | 长度类失败；调用方处置是"换个尺寸再来"，与 `E_EXHAUSTED` 的"关点东西再来"方向不同 |
| 格式不在白名单 / w 或 h 为 0 / reserved 非 0 | `E_INVALID`(-1) | 形状非法，调用方该改自己的参数 |
| 物理页拿不到 | `E_EXHAUSTED`(-6) 并 `log_warn` 点名页数 | **禁止**返回一块"部分清零"的表面 |
| 非所有者调用 `surface_destroy` | `E_DENIED`(-4) | 与 `handle::close` 同口径 |

**"拒绝"必须带名字**：每种拒绝各有一个计数（`bad_format` / `too_big` / `no_pages` / `table_full`），
否则"起不来"会看起来像"卡住"——AUI §11.1 风险表里那条。

### 2.5 与 VMO 的关系：复用句柄与世代机制，不复用页存储

**句柄层复用（照抄，不新造）**：表面在句柄表里存 `ObjRef::Surface { slot: u16, gen: u32 }`，
与 `ObjRef::Socket`（`kernel/src/capability/handle.rs:271`）**同一形状**——槽号 + 世代号，
本体住自己的表。于是 8 号 close、9 号 dup、16 号 transfer、`revoke_task`
（`handle.rs:2711`）**零改动**就能用，且"close 撤的是名字、销毁走各自显式路径"这条
（`handle.rs:257-263` 的注释）原样成立。

**页存储不复用**：`VmoEntry.frames: [u64; 16]`（`vmo.rs:72`）装不下 1000 页，
而把它改成 `[u64; 1000]` 就是 `8 KiB × 20 = 160 KiB` 静态表 + 一次 1000 项的线性清零——
ADR-179 记过同形的坑（`[0u8; MAX_HANDLES]` 打穿内核栈）。所以表面自己的表用**分段**：

```text
SurfaceEntry {
  used: bool, gen: u32,
  width/height/stride/format: u32,
  pages: u32, refs: u16,
  segs: [SegRef; 16]        // SegRef { base_page: u64, n: u16 }，n <= 64
}
```

每段 64 页（256 KiB）连续，段之间不要求连续。静态开销 16 × 16 B ≈ 256 B/表面 ⇒ 20 表面 ≈ 5 KiB。
**代价**：一块 1000 页的表面最多 16 段；而每次 `aspace_map_slot` 仍受
`MAX_AS_MAP_PAGES = 16` 限制（`mm.rs:2628` 硬判），所以整块映射要
`ceil(1000/16) = 63` 次调用。这条代价写进 §4 负面，不藏。

**为什么不用 `phys_alloc_contig` 一次拿 1000 页连续块**：`mm.rs:3728` 是线性扫描找连续块，
1000 页 = 3.9 MiB 连续；1 GiB 机器刚启动时大概率能找到，**跑一会儿之后不保证**，
失败时只能整块放弃。分段是"退化而不是失败"。

### 2.6 映射路径（14 号加一条臂，不加新号）

表面句柄要能被映射进自己的 AS。**不新增映射号**：给 `SYS_ASPACE_MAP`(14)
（`kernel/src/sched/user.rs:1162`）的 `ObjRef` 匹配加一条 `Surface` 臂，
内部按段调 `mm::aspace_map_slot`（`mm.rs:2601`）。校验与 VMO 路径逐条对齐：
要 `RIGHT_MAP`、只许用户半区、W^X 由 `PageFlags::new` 在构造期拒、冲突整段先查
（`mm.rs:2640-2650`）。

### 2.7 新增常量必须落在 `MAX_` 扫描范围内，且必须用门禁认得的写法

这是本文**最容易出错的一节**，因为它不是"记得登记"就能解决的。

`check-capacity-baseline`（`tools/aurora.py:7098`）的扫描正则是
`^\s*(?:pub )?const (MAX_[A-Z0-9_]+): usize = (\d+);`（`tools/aurora.py:7193`）。
【实测】我在一份**拷贝的真实树**上注入四种写法，读数如下（还原后返回 `[]`）：

| 写法 | 门禁 |
|---|---|
| `pub const MAX_SURFACES: usize = 10;` | **红**：`源码有但未登记: MAX_SURFACES = 10（kernel/src/zzz_probe.rs）` |
| `pub const MAX_SURFACES: usize = 10 * 2;` | **静默通过**（表达式不匹配 `(\d+)`） |
| `pub const MAX_SURFACES: u32 = 10;` | **静默通过**（类型必须是 `usize`） |
| `pub const SURFACE_MAX: usize = 10;` | **静默通过**（前缀不是 `MAX_`，且不在 `non_max_capacities` 名单） |

结论写成硬约束：

1. 四个新容量一律 `pub const MAX_…: usize = <十进制字面量>;`，**不写表达式、不写别的整数类型**；
2. 一律住在 `kernel/src/**`（`scan_roots` 覆盖它，`capacity-baseline.toml:42`），
   **不许藏到 `user/` 或 `crates/` 去绕开扫描**；
3. 每个 `[[const]]` 必须有 `linux_source`；对 Linux 做取舍的标 `is_tradeoff` + `reason`
   （`tools/aurora.py:7163-7166` 是硬判据）。表面对象在 Linux 无等价物（dma-buf 是 GPU 缓冲），
   所以 `linux_source` 写"Linux 用 shmem/tmpfs inode 承载，无表面对象"，并标 `is_tradeoff`。
4. 若将来要加非 `MAX_` 前缀的容量，必须同时进 `[meta] non_max_capacities`（`capacity-baseline.toml:47`），
   否则漏登记不会红（ADR-351 的原话）。

**并行实现已经踩到第 1 条的反面**：工作区的 `kernel/src/display/surface.rs:36/38/46`（**未跟踪，HEAD 里没有这个文件**）三个常量
都写成了 `pub const MAX_…: usize = <字面量>;`（**符合**第 1 条），所以门禁**扫到了**它们并报
"源码有但未登记"。而同一文件的 `MAX_SURFACE_W` / `MAX_SURFACE_H` 是 `u32`（`:40/42`），
按第 1 条它们**不受门禁管**——两个维度上限因此是"登记了也核不到、漏了也不会红"的容量。
这不是 bug，是**扫描规则的边界**；本文记下它，建议阶段 B 把这两个值要么改成 `usize`，
要么显式写进 `non_max_capacities`（见 §7 未决 5）。

## 3 备选方案

| 方案 | 为什么不选 |
|---|---|
| **A. 只扩容量**（`MAX_VMO_PAGES` 16→1024、`MAX_VMOS` 16→64） | `VmoEntry.frames` 变 8 KiB/条 × 64 = **512 KiB 静态表**，且每次创建要线性清 1000 项；与 ADR-179 同形的风险。且它把"像素"和"通用内存"合成一个对象，格式白名单无处安放 |
| **B. 一个对象里管双缓冲**（`MAX_SURFACES = 10`，每对象两块） | 内存不变，但内核要维护 front/back 状态机与"何时翻转"，而翻转时机只有合成器知道。多一份内核状态就多一份"两边理解不一致"的 bug |
| **C. 合成器直写帧缓冲的物理页** | 最省内存，但把"合成器崩溃不黑屏"变成不可能（AUI §2.2 明确不选） |
| **D. 用 `mmap` 拼**（16 次 mmap 拼 1000 页） | 匿名区间不可跨进程、不连续、没有句柄 ⇒ 第 ③ 步（把同一块内存交给合成器）根本做不到 |
| **E.（采纳）表面对象 + 句柄机制复用 VMO 形状** | 见 §2 |

## 4 影响

**正面**
- G0.5 有了可执行的对象形状：一块 1280×800×4 能被创建、被两个进程映射；
- 句柄层零改动（close/dup/transfer/revoke 全复用），所以 353 号 ADR 的"传表面"天然成立；
- 格式由内核校验，"通道错位"这类**不会让任何判据变红**的错被挡在入口。

**负面 / 代价**
- 静态表 20 × 256 B ≈ 5 KiB（可接受）；但**映射一块表面最多 63 次 `aspace_map_slot` 调用**，
  每次取 VMM(20) ⇒ 首次提交有可测的固定开销，必须实测（**未验证**）；
- 78.125 MiB 是**硬预算**：`target_min_ram_mib = 1024` 下占 7.63%，但它与 AuroraFS 写缓冲、
  pipe 4 KiB×16（`MAX_PIPES`，`kernel/src/capability/pipe.rs:6`）、socket 表
  （`MAX_SOCKETS = 256`，`kernel/src/network/socket.rs:23`）**共享**同一台机器；
- 新增 `ObjRef::Surface` 会改 `kind_of`（`user.rs:1395`）与 `KIND_*` 表（`:351-363`）⇒
  `docs/architecture/module-interfaces.toml` 的 `display`/`memory` 段要同步；
- 清零 1000 页（4 MiB）在创建路径上是**同步**的，QEMU TCG 下会占掉一帧预算以上（**未验证**）。

**对既有判据**：`check-capacity-baseline` 从"绿"变"红直到登记"——这是设计意图；
`check-syscall-abi-arms` 不受影响（号已有臂，只是臂从 `nosys()` 换成真 handler）。

## 5 验收与负样本

### 5.0 引用书写约定与行号复核

**书写约定**：四份 ADR 里首次出现的引用给**全路径**，之后同一文件用 **basename:行号**。
basename 与全路径的对应是固定的，没有二义：

| 简写 | 全路径 |
|---|---|
| `user.rs` | `kernel/src/sched/user.rs` |
| `vmo.rs` / `mm.rs` | `kernel/src/memory/vmo.rs` / `kernel/src/memory/mm.rs` |
| `handle.rs` / `pipe.rs` | `kernel/src/capability/handle.rs` / `kernel/src/capability/pipe.rs` |
| `frame.rs` / `fbcon.rs` | `kernel/src/display/frame.rs` / `kernel/src/display/fbcon.rs` |
| `main.rs` / `socket.rs` / `cred.rs` | `kernel/src/main.rs` / `kernel/src/network/socket.rs` / `kernel/src/security/cred.rs` |
| `sync/mod.rs` | `kernel/src/sync/mod.rs` |
| `lock-order.md` | `docs/architecture/lock-order.md` |
| `capacity-baseline.toml` | `docs/architecture/capacity-baseline.toml` |

**行号怎么复核的**

写了一份临时对账器（`%TEMP%\gui-adr-claims\cite_check.py`，不入库）：把每个
"文件:行号"用 `git show HEAD:<path>` 取出来，断言那一行**含有**预期锚点。
**103 条断言，BAD=0**。另有一份**抽取式**版本（`extract_cites2.py`）把四份 ADR 正文里
**每一个** `路径:行号` 抽出来、按上表展开、打印 HEAD 里那一行的实际内容：
**四份合计 136 条（134 条在 HEAD 上、2 条在未提交的工作区里，逐条标注），BAD=0**。它当场抓出三处问题并已修：一条 typo 路径（少写了 `runtime/` 一层）、
一条把 44 号注释区当成 `Frame::init` 引用的错位、一条把 `wait_on_proc` 的 doc 当成返回形状的错位
（见 §5.2）。再拿它做四条变异：

| 变异 | 读数 |
|---|---|
| M0 基线：`user.rs:2113` 找 `handle::transfer` | ok |
| M1 换成 ADR-356 之前的旧行号 `2081` | **不成立**（正确：那一行现在是 `undo_transfers`） |
| M2 行号对、锚点错（`vmo.rs:36` 找 `MAX_VMO_PAGES`） | **不成立** |
| M3 还原（`vmo.rs:36` 找 `MAX_VMOS`） | ok |

### 5.1 判据表

| # | 判据 | 在哪一跑 / 哪一行 | 怎么造这个错（负样本） |
|---|---|---|---|
| S1 | 一块 1280×800×4 能创建成功，`SurfaceInfoV1.pages == 1000` | ktest 新增 `t_surface_create`，串口 `surface: 1280x800 pages=1000 格式=1 ⇒ true` | 把 `MAX_SURFACE_PAGES` 改成 999 ⇒ 创建回 `-3`，判据红 |
| S2 | 同一块能被**两个进程**映射，且两边读到同一像素 | 产品档：客户端写 0xDEADBEEF，合成器读回 | 映射时按段只铺第一段（跳过 `segs[1..]`）⇒ 第二段起读到 0 ⇒ 红 |
| S3 | 发送方 close 后接收方句柄仍可用；发送方再用回 `-5` | ktest `t_surface_transfer` | 让 `close` 顺手 `surface_destroy` ⇒ 接收方拿到 `-5` ⇒ 红 |
| S4 | 非白名单格式被拒，且 `bad_format` 计数 +1 | ktest 真调 `surface_create(1280,800,0x03)` | 把校验改成"未知格式按 XRGB 处理" ⇒ 返回 0 ⇒ 红 |
| S5 | 表满返回 `-6` 而不是 `-1` | ktest 连开 21 个 | 把 `TableFull` 映射成 `E_INVALID` ⇒ 红（归因方向错） |
| S6 | `check-capacity-baseline` 对四个新常量全绿 | `python tools/aurora.py check` | **删掉一条 `[[const]]`** ⇒ 红：`源码有但未登记: MAX_SURFACES = 20`（同形变异实测过，读数见 §2.7） |
| S7 | 映射后像素与预期逐点相等 | QMP `screendump` 取 PPM（第二台仪器，`tools/aurora.py:3708`），按 `check_fb_pattern`（`:4104`）取样 | 内核把 BGR 当 RGB 写 ⇒ PPM 采样色通道互换 ⇒ 红 |

**第二台仪器**：S7 的 PPM 与内核自报的像素值必须**各算各的**——ADR-170 定过这条
（`tools/aurora.py:4104` 那一段就是宿主机侧独立取样）。

### 5.2 对账器自己咬到的三处（本轮的实测读数）

写文档时最容易犯的错不是"数字编错"，是**行号指向了相邻的那一段**——它看起来对，
因为那一行确实存在、确实相关，只是不是你要引的那一句。抽取式对账器咬到的三处：

| # | 原引用 | HEAD 实际内容 | 改成 |
|---|---|---|---|
| C1 | 写成了 `user` 加 `src` 的路径，漏掉中间的 `runtime` 一层 | 文件不存在 | `user/runtime/src/sync.rs:11-12` |
| C2 | `user.rs:2910-2914`（想引"每帧重新 Frame::init"那段注释） | 分区枚举的代码 | `user.rs:2942-2946`（44 号的 doc 注释） |
| C3 | `user.rs:2258`（想引 19 号的返回形状） | `proc_enum_record` 的注释 | `user.rs:2271-2275`（19 号的 ABI 注释，明写"今天只支持 Proc 对象"） |

C3 最有教育意义：`user.rs:2258` 那一行**确实提到了 32 字节记录**，看着像"返回形状"，
但它是**进程枚举**的记录形状，与 19 号的返回值无关。**"那一行存在且相关"不等于"那一行是证据"。**

## 6 迁移与回滚

- **迁移**：88/89 号已存在且臂是 `nosys()`（`user.rs:5694/5695`）。实现时**只换臂**，
  号值一个字不改（ADR-356 的 ABI 承诺）。
- **回滚**：新对象是**新增**，不改任何既有对象的语义 ⇒ 把臂换回 `nosys()`、
  删掉 `ObjRef::Surface` 与四个常量、从 `capacity-baseline.toml` 摘掉四块，就回到今天。
  回滚**不需要**数据迁移（表面不持久化）。
- **不能回滚的部分**：一旦有产品客户端按 `SurfaceInfoV1` 的 32 字节布局写死，
  改布局就是 ABI 破坏；所以布局要在阶段 B 一次定死（见 §7）。

## 7 未决

**必须使用者裁决**

1. `MAX_SURFACES` 取 **20**（10 窗口 × 双缓冲）还是 **10**（内核管双缓冲，见备选 B）？
   两者内存相同，差在"内核要不要有 front/back 状态机"。
2. `MAX_SURFACE_PAGES` 取 **1000**（只够 1280×800）还是留余量？取 1000 意味着
   "换分辨率就要改容量基线"。
3. 是否允许**一个表面被多写者**（两个客户端同时画同一块）？本文默认**不限制**（内核不做写保护），
   但这意味着合成器可能读到撕裂帧；要禁止就得引入"提交时锁"或双缓冲轮换协议。
4. 是否需要独立的 `CAP_DISPLAY` 凭据位（与 ADR-355 §7 同一个问题）？本文不需要。

**实现时可定**

5. 段长（64 页）与 `MAX_SURFACE_SEGS`（16）——只要满足"段长 × 段数 ≥ `MAX_SURFACE_PAGES`"。
6. 清零策略：创建时全清（4 MiB 同步）还是首帧按需清零？后者要在映射路径上加"未初始化页"标记，
   风险更高，倾向全清。
7. `surface_destroy` 与 `close` 的关系：本文取"close 撤名字、destroy 显式销毁"（与 VMO 同律），
   实现时要保证"最后一个名字关掉后页归还"，这需要**每表面一个引用计数**（VMO 有 `refs`，
   表面也要有）。
8. **未验证**：63 次 `aspace_map_slot` 的实测耗时、4 MiB 清零耗时、1 GiB 机器上 20 块表面的
   真实分配成功率——阶段 B 要各取一个读数。