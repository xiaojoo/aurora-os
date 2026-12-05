# ADR-355：显示提交（DISPLAY_INFO / PRESENT / ACQUIRE / RELEASE）

状态：**提案（提议稿，待阶段 B 一次性裁决）**（2026-12-06；证据来源：HEAD `5a79308` 源码实测 + AUI 方案 §3.5 / §3.6）
关联：AUI 方案 §3.5（显示 syscall 与共存红线）/ §3.6（FROZEN 单向闩）/ §3.2（事件循环四约束）/ §4.7（永不黑屏）；
ADR-356（94..97 号已预留）；**ADR-352**（PRESENT 收的是表面句柄）；**ADR-353**（句柄通道）；
**ADR-354**（ACQUIRE/RELEASE 的配对通知）；ADR-170（显示域的 QMP 第二台仪器）；
ADR-083（S6b 冻结契约）；BACKLOG §312（S9o：整帧搬 MMIO 是卡顿主因）。

> 写作纪律：每条结论标【实测】（给文件与行号）或【推断】/【提案】。行号以 HEAD `5a79308` 为准
> （工作区的 `kernel/src/sched/user.rs` 正被阶段 B 改动），复核方式与读数见 §5.0。

**依赖顺序**：352（表面）→ 353（句柄）→ 354（事件）→ 355（显示提交）。
本文是**第四份，也是唯一收口的一份**：PRESENT 收 352 的表面、走 353 的通道、用 354 的计数做节流；
它前面三份任何一份不成立，本文都实现不了。

## 1 背景

### 1.1 要决策的是什么

合成器把合成结果交给内核写进帧缓冲，并且**在它接管屏幕期间，内核的文本控制台不能同时在写**。
本文决定四个号的形状，以及"fbcon 与新栈互斥"这条红线的落地方式。

### 1.2 今天有什么（全部实测，HEAD `5a79308`）

| 事实 | 出处 |
|---|---|
| 帧缓冲是 `PageFlags::DEVICE`（UC-、不缓存、不可执行、**不给用户态**）的 MMIO 映射 | `kernel/src/display/frame.rs:5-6` |
| 双缓冲开关 `enable_double_buffer()` | `frame.rs:115` |
| `present()` **只搬脏行**（`ROW_DIRTY`） | `frame.rs:128`；脏行数组 `:75` |
| back buffer 是静态数组 `BACK: [u32; 1280*800]`（3.9 MiB） | `frame.rs:71-72` |
| `fbcon::freeze_band()` 会 `FROZEN.store(true)` | `kernel/src/display/fbcon.rs:4747`，store 在 `:4763` |
| **全文件只有这一处 store**，没有复位点 | `fbcon.rs:2164`（`static FROZEN`）、`:3705`（`frozen()` 只读） |
| 一旦冻结，`put_char` / `print_line` / `scroll_up` / `print_scrolled` 全是 no-op | `fbcon.rs:3728` / `:4639` / `:4712` / `:4736` |
| `freeze_band` 的唯一调用点是测试图案阶段 | `kernel/src/main.rs:419`（在 `fbcon_test_pattern` 里，`:391`） |
| `fbcon-live` 档**已经**跳过测试图案与冻结闸门 | `main.rs:385-386`（`#[cfg(not(feature = "fbcon-live"))]`） |
| 已实现的显示号只有 44 / 45 | 常量 `user.rs:157/159`，臂 `:5519/5521`，实现 `:2949/2980` |

**S9o 的教训（必须写进设计，不能只写在 BACKLOG）**：`present()` 每 tick 整帧 4 MiB
`copy` 进 MMIO，在 QEMU TCG 下点击卡顿；改成只搬脏行后开销降一个量级
（BACKLOG §312，`BACKLOG.md:13297`）。所以 PRESENT **必须收脏矩形**，不接受"整帧"。

### 1.3 为什么现在必须决定

94..97 号已由 ADR-356 预留、臂是 `=> nosys()`（`user.rs:424-430`，臂在 `:5700-5703`）。
"谁能 PRESENT""ACQUIRE 之后 fbcon 怎么办""FROZEN 怎么排除"这三件事一旦实现就写进产品语义，
而其中 FROZEN 那条**一旦搞错就是"CLI 回退得到一块永远黑着的屏，而串口日志一切正常"**。

## 2 决策

### 2.1 四个号的形状

| 号 | 常量 | 入参 | 返回 | 语义 |
|---|---|---|---|---|
| 94 | `SYS_DISPLAY_INFO` | `rdi` = 用户缓冲指针 | 写入字节数（= 32） | 只读查询，写 `DisplayInfoV1` |
| 95 | `SYS_DISPLAY_PRESENT` | `rdi` = 表面句柄、`rsi` = 脏矩形数组指针、`rdx` = 条数 | 实际搬运字节数 | 把表面的脏矩形拷到帧缓冲并 `present()` |
| 96 | `SYS_DISPLAY_ACQUIRE` | 无 | 0 | 合成器独占显示；**fbcon 停止向帧缓冲写文本** |
| 97 | `SYS_DISPLAY_RELEASE` | 无 | 0 | 归还显示；fbcon 恢复 |

```text
DisplayInfoV1 {                  // 32 字节，固定布局
  magic:   u32 = 0x4453_504C    // 'DSPL'
  version: u16 = 1
  width:   u16                  // 像素（1280）
  height:  u16                  // 像素（800）
  stride:  u16                  // 字节/行
  format:  u16                  // 与 ADR-352 同一套白名单
  flags:   u32                  // bit0 = 双缓冲可用, bit1 = 已被 ACQUIRE
  reserved:[u32; 4]             // 必须全 0
}
DirtyRectV1 { w: u32, h: u32, x: u32, y: u32 }   // 16 字节，左闭右开
```

**PRESENT 一次最多 32 个矩形**（`MAX_DIRTY_RECTS = 32`）；超过 ⇒ `E_TOO_LONG`(-3)，
不截断（截断会让"少画一块"看起来像"画完了"）。矩形越界（`x + w > width` 等）⇒
`E_INVALID`(-1)，**整批拒**（不部分应用）。

### 2.2 只有持显示权限的进程能 PRESENT

判据是**两道**，都要过：

1. **句柄**：表面句柄要带 `RIGHT_READ`（内核按段把它映射进**调用者自己的 AS** 只读读取，
   或走既有的 `copy_from_user` 路径），且 `ObjRef` 必须是 `Surface`；
2. **权限**：调用者必须是**当前的显示持有者**——即最近一次成功的 96 号 `ACQUIRE` 的进程。
   不是持有者 ⇒ `E_DENIED`(-4)，**画面一个字节都不动**。

**为什么不用凭据位（`CAP_DISPLAY`）**：`kernel/src/security/cred.rs:50-65` 今天只有
六位（`CAP_READ` / `CAP_WRITE` / `CAP_KILL` / `CAP_LOG` / `CAP_DEV` / `CAP_ADMIN`），
加第七位是**改凭据 ABI**，要单独 ADR；而"谁是显示持有者"本来就是一个**运行时状态**
（合成器崩了要换人），不是编译期的身份属性。所以首期用"ACQUIRE 的持有者"这一条，
它天然满足"合成器崩溃 ⇒ init 重启 ⇒ 新进程 ACQUIRE"这条回退路径（AUI §4.7）。

**不 ACQUIRE 直接 PRESENT** ⇒ `E_DENIED`，画面不变（这是 G1 的负样本之一）。

### 2.3 fbcon 与新栈互斥（ACQUIRE 后停写、RELEASE 后恢复）

```text
DISPLAY_OWNER: AtomicU8   // 0 = fbcon（默认）, 1 = 图形栈
```

- **96 号 ACQUIRE**：CAS `0 → 1` 成功才返回 0；已经是 1 ⇒ `E_DENIED`(-4)（不是 -16：
  `E_BUSY` 在 `user.rs` 里**没有常量**，见 ADR-354 §5.2 的同一类不一致）。
  成功后**立刻**把 `DISPLAY_OWNER` 置 1，fbcon 的所有写入口（`put_char` / `print_line` /
  `scroll_up` / `print_scrolled` / `caret` / `freeze_band`）在入口处检查它，
  为 1 时直接返回"没画"（与今天 `frozen()` 的返回形状**逐字相同**：`put_char` 回 `false`、
  `print_line` 回 0、`scroll_up` 回 `false`）。**不改任何既有函数的签名与返回类型**。
- **97 号 RELEASE**：CAS `1 → 0`；不是持有者 ⇒ `E_DENIED`。成功后 fbcon **恢复**，
  并**立刻重画一次整屏**（`clear_viewport` + 最后 N 行），否则屏幕上留着合成器的最后一帧。
- **持有者进程退出**：`revoke_task`（`handle.rs:2711`）不覆盖"显示持有者"这个全局状态 ⇒
  必须在进程退出路径上**显式**把 `DISPLAY_OWNER` 清回 0（否则一次崩溃就把屏幕永久锁死）。

**为什么必须互斥**：不互斥的话，内核的文本与合成器的像素会**交替覆盖**同一块显存，
而两者的判据各自都对（文本判据看文本在不在，像素判据看颜色对不对），**没有一条判据会红**。
这正是"两台仪器各自绿、产品是坏的"那种形状。

**S6b 冻结契约与 QMP 对账为什么不受影响**：只要**不 ACQUIRE**，`DISPLAY_OWNER` 恒为 0，
fbcon 的行为与今天**逐字节相同** ⇒ 既有判定行（QMP 取 PPM 对账，`tools/aurora.py:4104`）
一个字节都不变。ACQUIRE 是**新增的开关**，不是改既有路径。

### 2.4 FROZEN 单向闩必须在 ACQUIRE 之前显式排除（红线）

【实测】`FROZEN` 在 `fbcon.rs:2164` 定义，**全文件只有 `:4763` 一处 `store`**，
`frozen()`（`:3705`）只读、没有复位点。⇒ 一旦 `freeze_band` 被调用过，
**所有** `print_line` / `put_char` 都是 no-op，且**没有任何 API 能把它打开**。

后果（AUI §3.6 的原话）：如果 gui 路径或它的测试触发过 `freeze_band`，
那么 RELEASE 之后 fbcon 再也画不出字——**cli 回退会得到一块永远黑着的屏幕，而串口日志一切正常**。
这正是"永不黑屏"要防的事，却由一条既有实现细节造成。

**决策（三选一里的 A + B，C 明确不选）**：

- **A. 红线（硬约束）**：**gui 启动路径禁止调用 `freeze_band`**。它是"取一张确定静止画面"
  的测试证人闸门，与产品显示无关。它的唯一调用点今天在 `main.rs:419`，且被
  `#[cfg(not(feature = "fbcon-live"))]` 挡着（`main.rs:385-386`）——**已经**不会在
  终端档触发。gui 档要沿用同一条门控。
- **B. 加一个 `thaw()`**：只在 `ACQUIRE/RELEASE` 配对里、且只在 gui 特性档可用，
  配负样本："不 thaw 就 RELEASE ⇒ 文本不回 ⇒ 判据红"。
- **C. 把 `FROZEN` 改成"ACQUIRE 进入即忽略"：不选**——它会掩盖真实的冻结用例
  （S6b 的像素判据依赖"冻结后写无效"这条现场自证，`main.rs:426-428`）。

**96 号 ACQUIRE 的第四条前置**：`fbcon::frozen()` 为 `true` ⇒ **拒**（`E_DENIED`），
并 `log_warn` 点名"屏幕已被冻结，先修调用点"。**为什么拒而不是继续**：继续就等于
"接管了一块永远回不去的屏"，而 RELEASE 之后 CLI 回退是黑的——这正是 §2.4 要防的。
这条判据是**红线的机器版本**：它让"gui 路径误调 `freeze_band`"从"上线后才发现"
变成"ACQUIRE 当场失败并点名"。

### 2.5 PRESENT 必须走脏矩形（S9o 的教训）

`present()` 本身已经是"只搬脏行"（`frame.rs:128-155`），但那是**内核内部**的脏行数组；
用户态提交的脏矩形是**另一层**。两层都要：

1. 用户态给 `DirtyRectV1` 列表 ⇒ 内核只读表面的这些矩形（不是整块 4 MiB）；
2. 内核把这些矩形并进 `ROW_DIRTY` ⇒ `present()` 仍只搬脏行。

**判据**：单次 PRESENT 搬进 MMIO 的字节数 **< 整帧的 1/10**（AUI §10.1 G11 的原话）。
这条是**可测的**：内核打印本次搬运字节数，宿主机对账。

### 2.6 锁序与上下文

- PRESENT 走 `Frame::init()`（`frame.rs:79`）→ 每次都重新映射帧缓冲（幂等，
  `user.rs:2942-2946` 的注释记过这个形状）。**不引入全局 `Frame` 单例**
  （那会让"帧缓冲只在测试图案阶段存在"这个既有事实变成新约束）。
- PRESENT 期间**不持任何锁**：它只读表面页、写 MMIO。表面的页集合读取走 VMM(20) 的短临界区
  （取页号清单，放锁后再搬）。**绝不在 VMM 里搬 4 MiB**（那会把 shootdown 的 6 ms 上界
  变成"每帧一次"，`lock-order.md:59-62` 记过同形的堵表事故）。
- `DISPLAY_OWNER` 用 `AtomicU8`，**不新增锁**（与 `FROZEN` 同一手法，
  S6b 的"闸门用原子量而不是锁 ⇒ 不新增锁、不动 `lock-order.md`"，`BACKLOG.md:10178`）。

## 3 备选方案

| 方案 | 为什么不选 |
|---|---|
| **A. 让合成器直接写帧缓冲物理页**（最省一次拷贝） | 把"合成器崩溃不黑屏"变成不可能（AUI §2.2/§2.3 明确不选） |
| **B. PRESENT 收整帧**（不传脏矩形） | 正是 S9o 的卡顿主因：整帧 4 MiB 搬 MMIO（`BACKLOG.md:13299-13303`） |
| **C. 用 `CAP_DISPLAY` 凭据位做权限** | 要改凭据 ABI（`cred.rs:50-65` 只有六位）；且"谁是持有者"是运行时状态，不是身份属性 |
| **D. ACQUIRE 时复位 `FROZEN`**（即 AUI §3.6 的 C） | 会掩盖真实冻结用例：S6b 的"冻结后写无效=true"这条现场自证（`main.rs:426-428`）会失去意义 |
| **E.（采纳）脏矩形 + 持有者判据 + `DISPLAY_OWNER` 互斥 + ACQUIRE 前拒 FROZEN** | 见 §2 |

## 4 影响

**正面**
- 显示提交有了可执行的形状，且"只有持有者能 PRESENT"把"谁能写屏"变成一条机器可判的事实；
- fbcon 与图形栈互斥 ⇒ 不会出现"两边各自判据都对、产品是坏的"；
- **FROZEN 在 ACQUIRE 前被显式排除** ⇒ "永不黑屏"从一句承诺变成一条会让 ACQUIRE 失败的判据；
- 不 ACQUIRE ⇒ 既有行为逐字节不变 ⇒ 现有判定行零影响。

**负面 / 代价**
- `DISPLAY_OWNER` 是**全局单例状态**，与 `Frame::init()` 每次重映射的风格不同；
  它必须在进程退出路径上被显式清（§2.3），这是最容易漏的一处；
- 新增 `MAX_DIRTY_RECTS = 32` 一个容量常量（写法必须是门禁认得的字面量，见 ADR-352 §2.7）；
- 每次 PRESENT 都 `Frame::init()` 重新映射一次（既有形状），高频提交下的固定开销**未验证**；
- RELEASE 之后要**整屏重画一次**，那一次是 O(整屏) 的（4 MiB 级），在 16 ms 帧预算里是可见的一次抖动；
- 若采用 §2.4 的 B（`thaw()`），就给 `fbcon.rs` 加了一个**新的写入口**，
  而那个文件是 S6b 冻结契约的载体——必须配"不 thaw 就 RELEASE ⇒ 红"的负样本，否则不许合。

**对既有判据**：不 ACQUIRE 时**零影响**；`check-syscall-abi-arms` 不受影响（94..97 已有臂）；
`check-fbcon-clear-presents`（`tools/aurora.py:7339`）判的是 `LiveTerm::open` 里
"clear 之后必须 present"，**与本文无关**，不受影响。

## 5 验收与负样本

### 5.0 行号复核

引用书写约定（全路径 vs basename）与对账器同 **ADR-352 §5.0**：`git show HEAD:<path>` 逐条断言，
四份 ADR 合计 136 条（134 条在 HEAD 上、2 条在未提交的工作区里，逐条标注） BAD=0；对账器本身的四条变异（旧行号/锚点错/还原）各按预期红/绿。
本文额外实测确认三件事：

- `fbcon.rs` 全文 `FROZEN.store` **恰好 1 处**（`:4763`）；
- `freeze_band` 全仓**唯一调用点**是 `main.rs:419`，且在 `fbcon_test_pattern` 里被
  `#[cfg(not(feature = "fbcon-live"))]` 门控（`main.rs:385-386`）；
- `frozen()` 的读点有 6 处（`fbcon.rs:3728 / 3812 / 4639 / 4666 / 4712 / 4736`）。

### 5.1 判据表

| # | 判据 | 在哪一跑 / 哪一行 | 怎么造这个错（负样本） |
|---|---|---|---|
| D1 | 不 ACQUIRE 直接 PRESENT ⇒ `-4`，且 QMP 画面**一个像素都不变** | 产品档 + QMP PPM 前后哈希 | 把持有者判据删掉 ⇒ PRESENT 成功、画面变 ⇒ 红（两处同时红） |
| D2 | ACQUIRE 后 PRESENT 的矩形像素 == 预期色 | QMP PPM 取样（第二台仪器，`tools/aurora.py:3708`） | 内核把 BGR 当 RGB 写 ⇒ 采样色通道互换 ⇒ 红 |
| D3 | ACQUIRE 后 fbcon 的 `print_line` **不写屏** | 串口打一行 + QMP 取 PPM：该行文本不出现 | 去掉 `DISPLAY_OWNER` 检查 ⇒ 文本出现 ⇒ 红 |
| D4 | RELEASE 后 fbcon **恢复**，文本重新出现 | 同 D3 反序 | 让 RELEASE 只清标志、不重画 ⇒ 屏幕留着合成器最后一帧 ⇒ 红 |
| D5 | **ACQUIRE 之前 `frozen()` 为真 ⇒ ACQUIRE 回 `-4` 并点名** | 测试档：先调 `freeze_band` 再 ACQUIRE | 去掉这条前置 ⇒ ACQUIRE 成功 ⇒ RELEASE 后文本永不回来 ⇒ 红（**这条就是"永不黑屏"的机器版本**） |
| D6 | 单次 PRESENT 搬进 MMIO 的字节数 **< 整帧 1/10** | 内核打印 `present: 搬={} B 整帧={} B`，宿主机判 | 把脏矩形换成整帧 ⇒ 搬 4 096 000 B ⇒ 红（S9o 的形状） |
| D7 | 越界矩形 ⇒ `-1`，且**一个矩形都不应用** | ktest 传 `x+w > width` | 改成"裁剪到边界" ⇒ 部分应用 ⇒ 红（"少画一块"会被读成"画完了"） |
| D8 | 非持有者 ACQUIRE ⇒ `-4`；持有者进程崩溃后 ACQUIRE 能成功 | 产品档：起两个客户端 | 不在进程退出路径清 `DISPLAY_OWNER` ⇒ 第二个永远 ACQUIRE 不了 ⇒ 红（"起不来像卡住"） |
| D9 | `check-capacity-baseline` 对 `MAX_DIRTY_RECTS` 绿 | `check` | 删掉它的 `[[const]]` ⇒ 红（同形变异实测过，见 ADR-352 §2.7） |

**第二台仪器**：D1/D2/D3/D4 全部以 **QMP `screendump` 的 PPM** 为准
（`tools/aurora.py:3708`），**不信内核自报的像素值**。ADR-170 定过这条：
"内核画图案、宿主机从 QMP 独立取样"（`tools/aurora.py:4104`、`:12915`）。

### 5.2 这条红线怎么被"证红"（不是靠自觉）

AUI §3.6 的处理是"红线：gui 路径禁止调用 `freeze_band`"。**光写红线不算判据**——
D5 把它变成一条会让 ACQUIRE 失败的机器判据。另外建议（**未做，属阶段 B**）：
一条静态门禁，扫 gui 特性档的启动路径里有没有 `freeze_band` 调用，与
`check-fbcon-clear-presents`（`tools/aurora.py:7339`）同一手法。
本文**不**加这道门禁（那是阶段 B 的活），只把它写进 §7。

### 5.3 FROZEN 三件事的实测读数（§2.4 红线的依据）

| # | 事实 | 怎么测的 | 读数 |
|---|---|---|---|
| F1 | `FROZEN.store` 全文件**恰好 1 处** | 正则数 `fbcon.rs` 里 `FROZEN\.` 的全部命中 | 只有 `:3706` 的 `load`（`frozen()` 里）与 `:4763` 的 `store(true)`；`store(false)` **零处** |
| F2 | `freeze_band` 全仓**唯一调用点**在测试图案里 | 全仓 grep `freeze_band` | 声明 `fbcon.rs:4747`、调用 `main.rs:419`（在 `fbcon_test_pattern` 里，`main.rs:391`），且被 `#[cfg(not(feature = "fbcon-live"))]` 门控（`main.rs:385-386`） |
| F3 | `frozen()` 的读点有 6 处 | 正则数 `Self::frozen()` | `fbcon.rs:3728 / 3812 / 4639 / 4666 / 4712 / 4736` |

F1 是"单向闩"这个词的**机器证据**：不是"没有复位点的注释"，是"全文没有一处 `store(false)`"。
F3 是 §2.3 说"fbcon 的所有写入口都要查 `DISPLAY_OWNER`"的清单——
**六个读点就是六个要加检查的地方**，漏一个就会出现"ACQUIRE 之后还有一条路在写屏"。

## 6 迁移与回滚

- **迁移**：94..97 号已存在、臂是 `nosys()`。实现时只换臂；
  44/45 号（`SYS_FB_TEXT` / `SYS_FB_CLEAR`，`user.rs:5519/5521`）**不动**——
  它们是 CLI 形态的文本通道，与本文的像素通道并存。
- **回滚**：臂换回 `nosys()`、删掉 `DISPLAY_OWNER` 与 `MAX_DIRTY_RECTS`、
  撤掉 fbcon 入口的检查。**不 ACQUIRE 时行为逐字节不变** ⇒ 回滚对既有判据零影响。
- **不能回滚的部分**：一旦有客户端按 `DisplayInfoV1` 的 32 字节布局与 `DirtyRectV1` 的
  16 字节布局写死，改布局就是 ABI 破坏。

## 7 未决

**必须使用者裁决**

1. **§2.4 要不要做 B（`thaw()`）**？只做 A（红线 + ACQUIRE 前拒 FROZEN）不需要碰 `fbcon.rs`；
   做 B 要往 S6b 冻结契约的载体里加一个新写入口，风险更高。本文**倾向只做 A**，
   但 A 的代价是"gui 路径一旦误调 freeze_band，ACQUIRE 会失败"——那是**可见的失败**，
   比"RELEASE 后黑屏"好，但不是零成本。
2. **RELEASE 之后整屏重画**是不是必须？可以只重画"最后 N 行 + 清屏"，也可以让 init 重新打一遍。
   前者要动 fbcon，后者要动 init。
3. 显示持有者用"ACQUIRE 的进程"（本文）还是新加 `CAP_DISPLAY` 凭据位？后者要改凭据 ABI。
4. `MAX_DIRTY_RECTS` 取 **32** 是否够？一个窗口一帧可能产生几十个小矩形
   （文字、光标、边框），32 是按"典型界面"拍的，**没有实测**。

**实现时可定**

5. `DISPLAY_OWNER` 用 `AtomicU8`（本文）还是并入某个既有的全局状态。
6. PRESENT 的返回"实际搬运字节数"是否够用，还是要额外返回"应用的矩形数"。
7. 44/45 号在 ACQUIRE 期间的行为：本文取"照旧写（但 fbcon 写不进去）"，
   即 44 号返回 0 而不是报错——**这条要复核**，因为它让"用户态以为写了、其实没写"。
8. **未验证**：单次 PRESENT 的真实耗时、脏矩形 32 条的合并开销、RELEASE 整屏重画的耗时、
   QEMU TCG 下 30 fps 是否可行——全部未验证，阶段 B 各取一个读数。
