# 三线并行:服务器化 / Shell / GUI —— 可行性裁决与开工计划

> 状态:**计划(草案)**,2026-12-05。依据仓库 HEAD `52a4205` 实测编写。
> 关联:`docs/design/服务器版完整化开发文档-整理稿.md`、`docs/design/Shell企业级现代化专项方案-整理稿.md`、
> `docs/design/AUI方案-图形栈与界面框架详细文档-整理稿.md`、`docs/design/AUI方案-待裁决清单.md`、
> `docs/adr/ADR-345提案稿-引入LVGL评估.md`、AGENTS.md、`docs/architecture/capacity-baseline.toml`、
> `docs/architecture/module-interfaces.toml`、`docs/architecture/lock-order.md`、`docs/security/unsafe-whitelist.toml`。
> 写作纪律:每条结论标【实测】(给文件/行号/读数)或【推断】;未验证一律写"未验证"。

---

## 0 一句话结论

**可以三线并行,但不能"今天同时开工"**。

- **Shell 线:立即可开工**,它与另外两条线**零文件重叠**(只在 `user/shell/**`,不碰内核)。
- **服务器线与 GUI 线:必须共享同一批"地基文件"**,直接同时开工会在这几个文件上互相踩:
  `kernel/src/sched/user.rs`(syscall 号与分派表)、`docs/architecture/capacity-baseline.toml`、
  `docs/security/unsafe-whitelist.toml`、`docs/architecture/module-interfaces.toml`、
  `user/runtime/**`(用户态堆与同步原语)。
- 正确的形状是 **"1 条立即开工 + 1 个地基片串行 → 2 条并行"**:Shell 先走;
  服务器与 GUI 先共用一个 **G0 地基片**(用户态堆 + 号段预留 + 容量/白名单/接口表登记),
  地基片收口后再真正并行。

**理由不是"资源不够",是"改动会撞在同一个文件上"**【实测,见 §2 的冲突矩阵】。

---

## 1 三条线各自到底要动什么(实测口径)

### 1.1 服务器线(来自《服务器版完整化开发文档》)

| WP | 主要落点(文件/目录) | 与别人重叠? |
|---|---|---|
| WP-1 FPU/SSE 上下文 | `kernel/src/arch/x86_64/trap.rs`、`kernel/src/sched/mod.rs`(Task)、新增 `fpu.rs`、`tools/aurora.py` 的 `check-nofloat` | **独占**(GUI 与 Shell 都不碰 trap/sched) |
| WP-2 内存扩展 | `kernel/src/memory/mm.rs`(`MAX_PHYS_COVER`、大页、只读文件 mmap) | 与 GUI 的表面对象**部分重叠**(都在 mm 的映射路径上) |
| WP-3 网络接线 | `kernel/src/network/socket.rs`、`tcp_conn.rs` | **独占** |
| WP-4 远程管理面 | 新 crate `crates/host-ssh`(或 TLS 方案)、`user/` 新服务 | 与 GUI 竞争 **`user/runtime`** 与**用户态堆** |
| WP-5 文件系统可写 | `kernel/src/filesystem/aurorafs*`、`user.rs` 分派臂 | 与 GUI 竞争 **`user.rs`**。**注**：①②③④ 已交付（ADR-338，`ktests 183/183`），剩 ⑤⑥⑦ 是补口，不是从零开始 |
| WP-6 运行库 + AI PoC | `user/runtime`、musl/C++ 工具链 | 与 GUI 竞争 **`user/runtime` + 用户态堆** |
| WP-7 服务运维 | `crates/host-svc`、`user/runtime/src/supervise.rs`、新日志服务 | 与 GUI 竞争 **`user/runtime`** |

### 1.2 Shell 线(来自《Shell 企业级现代化专项方案》)

**只动 `user/shell/src/`**(main.rs 890 行、registry.rs 2 557 行、parser.rs 242 行、redir.rs 115 行、notify.rs)【实测,`wc -l`】。

它**不新增 syscall**(P0/P1 全用现有号;只有 P2 作业控制第二步要新号),
**不碰内核**、**不碰 `user/runtime`**、**不碰容量基线**、**不碰 unsafe 白名单**
【实测:`user/shell` 只依赖 `aurora-user-runtime`;它自己的 unsafe 面已在白名单里单独登记 `[crate.aurora-user-shell]`】。

⇒ **这是唯一一条今天就能无条件开工的线。**

### 1.3 GUI 线(来自 AUI 方案 + 待裁决清单)

| 片 | 主要落点 | 与别人重叠? |
|---|---|---|
| G0.5 表面对象(`SYS_SURFACE_*`) | `kernel/src/sched/user.rs`(新号+分派)、新对象模块、`capacity-baseline.toml` | **与服务器 WP-5 抢 `user.rs`**;与 WP-2 抢 mm |
| G0.6 句柄传递(`SYS_HANDLE_SEND/RECV`) | `user.rs`、`capability/handle.rs` | **与服务器 WP-5 抢 `user.rs`** |
| G0.7 事件通知(`SYS_EVENT_*`) | `user.rs`、`sync` | **与服务器 WP-5 抢 `user.rs`** |
| G1 显示提交(`SYS_DISPLAY_*`) | `user.rs`、`display/frame.rs` | 抢 `user.rs` |
| G5 输入(56–59 落地) | `user.rs`(号已在,臂是 `nosys()`)、`input/kbd.rs`、`input/mouse.rs` | 抢 `user.rs` |
| 线 B 的 aui-* crate | 新目录 `crates/aui-*` | **独占** |
| 前置:用户态 alloc | `user/runtime` | **与服务器 WP-4/WP-6/WP-7 抢 `user/runtime`** |

---

## 2 冲突矩阵(这张表就是"能不能并行"的答案)

图例:**✗** = 同一文件,串行;**△** = 同一目录/同一门禁,要约定顺序;**✓** = 不重叠。

| 共享资源 | 服务器 | Shell | GUI | 结论 |
|---|---|---|---|---|
| `kernel/src/sched/user.rs`(号+分派) | WP-5 要碰 | — | 5 处都要碰 | **✗ 服务器 vs GUI** |
| `user/runtime/**`(堆、sync、exec、supervise) | WP-4/6/7 | — | 前置 | **✗ 服务器 vs GUI** |
| `kernel/src/memory/mm.rs` | WP-2 | — | 表面对象 | **△ 要按 mm 的锁序约定排** |
| `capacity-baseline.toml` | WP-2 会加 | — | G0.5 会加 | **△ 同一张表,append 冲突小但要一次改完** |
| `unsafe-whitelist.toml` | WP-1/2 加 | — | 新对象加 | **△ 同上** |
| `module-interfaces.toml` / `crates.toml` | 新 crate | — | 新 crate | **△ 同上** |
| `lock-order.md` | WP-2/5 | — | 新对象锁 | **△ 同上** |
| `tools/aurora.py`(门禁/判定表) | 新增门禁 4 道 | 0 道 | 门禁 1 道 | **△ 每次加行都要跑全量** |
| `user/shell/**` | — | 全部 | — | **✓** |
| `kernel/src/network/**` | WP-3 | — | — | **✓ 独占** |
| `kernel/src/arch/x86_64/trap.rs` + `sched/mod.rs` | WP-1 | — | — | **✓ 独占** |
| `kernel/src/display/**` | — | — | G1 | **✓ 独占** |

**读法**:Shell 与谁都 ✓ ⇒ 可以立刻开。服务器 vs GUI 在 `user.rs` 与 `user/runtime` 上 **✗**
⇒ 这两处必须**一个人写、另一个人等**,或者把共享部分抽成"地基片"先做完。

---

## 3 裁决:怎么并行

### 3.1 三条硬约束(先定规则再开工)

1. **一个文件同一时间只归一条线。** 谁先领到 `user.rs` 的号段,谁在本轮独占;
   另一条线这一轮**不改 `user.rs`**,需要新号的先写 ADR 排队。
2. **共享登记表(`capacity-baseline.toml` / `unsafe-whitelist.toml` / `module-interfaces.toml` /
   `crates.toml` / `lock-order.md`)按"一次改动一次提交"合并**,不允许两条线各自 append 后互覆盖。
3. **每条线自己跑 `check` 全量 + 自己那几档 `ktests`**,贴前后读数;跨线只认"合并后整链"的读数。
   【依据 AGENTS.md:每条新判据配负样本;小步前进,每步都能独立通过门禁】

### 3.2 推荐排期(不是时间表,是"谁能和谁同时动")

~~~text
阶段 A(现在,可三线同时):
  ├─ 线 1  Shell P0        ── 只动 user/shell/**            [✓ 无冲突]
  ├─ 线 2  服务器 WP-1 FPU ── 只动 trap.rs / sched/mod.rs    [✓ 无冲突]
  └─ 线 3  GUI 线 B 骨架   ── 只建 crates/aui-core|render|host(纯用户态,不碰内核)
                              + 同时写 4 份 ADR 草案(表面/句柄/事件/显示),但不合入号

阶段 B(地基片,串行 —— 这是关键):
  └─ G0 地基片(一个人做,独占 user/runtime + user.rs 号段):
       ① 用户态堆(global_allocator)—— 服务器 WP-4/6/7 与 GUI 全都等它
       ② 号段一次性预留:SURFACE_* / HANDLE_SEND,RECV / EVENT_* / DISPLAY_*
          (只留号 + => E_NOSYS 空壳臂,符合 AGENTS.md "号在、功能不在" 的既有做法)
       ③ 容量/白名单/接口表/锁序一次性登记
     收口判据:check 全绿 + cargo build --target x86_64-unknown-none 通过 + ktests 不掉数

阶段 C(两条线真正并行,各占各的文件):
  ├─ 服务器:WP-5 剩余补口（⑤⑥⑦）→ WP-2 内存 → WP-3 网络
  ├─ GUI   :G0.5 表面 → G0.6 句柄 → G0.7 事件 → G1 显示提交
  └─ Shell:继续 P1/P2(仍然只动 user/shell)
~~~

### 3.3 为什么阶段 B 必须串行(而不是"两个人小心点就行")

- `user.rs` 的 `pub const SYS_*` 实测 **85 个**(HEAD 实测)。两条线各加 3~5 个号,
  不是一个"小心"能解决的:号值必须唯一、分派臂顺序、`check-syscall-abi-arms` 的
  三条判据(用户态名字有臂 / 53-54 不挂以太网 / 每个 `pub const` 有臂)都会同时咬。
- `capacity-baseline.toml` 的 `check-capacity-baseline` 是**双向**对账:
  少登记红,多登记也红。两条线各加一个 `MAX_*`,谁后合并谁就要重跑。
- 用户态堆**只能有一个** `global_allocator`(Rust 语言限制)。服务器 WP-6 和 GUI 都要它,
  **两线各写一个必然编译失败**——这不是协调问题,是编译器不让。

### 3.4 不建议的三种"并行"

| 做法 | 为什么不行 |
|---|---|
| 三线同时改 `user.rs` 各加号 | 号值撞车、分派臂互相覆盖、`check-syscall-abi-arms` 一次红三处 |
| 服务器 WP-6 与 GUI 各写一个用户态分配器 | `global_allocator` 只能有一个,直接编译失败 |
| GUI 的 G0.5~G0.7 与服务器 WP-5 同时改 `filesystem/` 与 `user.rs` | WP-5 要动 `fs_open` 的探测→提交路径与 `filesystem/`,GUI 要加新号;两者都会碰 `user.rs` 的分派匹配与 `syscall_abi` |

---

## 4 每条线的最小可交付切片(都自带正/负判据)

### 4.1 Shell 线(立即)

| 切片 | 判据(能红) | 负样本 |
|---|---|---|
| S-A 退出码 `$?` | 成功=0、失败≠0、`;` 分段各自独立 | 故意忘写错误分支 ⇒ `$?` 停在上次 0 |
| S-B 环境变量 | `export FOO=bar` 后 `echo $FOO`=bar | 不做替换 ⇒ 输出字面 `$FOO` |
| S-C 命令历史 | 上/下箭头回填与游标一致 | 不重绘 ⇒ 屏幕与游标不一致 |
| S-D 别名 | `alias ll='ls'` 后 `ll` 等效 | 不展开 ⇒ unknown command |

**注**:Shell 目前**没有宿主测试**(它是 `no_std` 二进制),所以这四个切片的判据只能靠
产品档 + 串口日志。**先把纯逻辑抽成可 `cargo test` 的小 crate 是值得的前置**——
不然每条判据都要起一次 QEMU,成本高、也测不细。【推断】

### 4.2 服务器线(阶段 A 只做 WP-1 的"设计 + 宿主验证")

WP-1 现在**没有 ADR**——`docs/adr` 里 `XSAVE|XRSTOR|OSXSAVE` **零命中**【实测】。
所以阶段 A 的 WP-1 只能做:**写 ADR 草案 + 在宿主机写一个独立的用户态程序验证 XSAVE/XRSTOR 字节序列**。
但本机**没有 C 编译器**【实测,只有 CMake】,宿主验证也做不了 ⇒ 只能写 ADR + 代码框架,
真正的验证要在有 C 工具链的机器上跑。

### 4.3 GUI 线(阶段 A 只做"不碰内核"的部分)

- `crates/aui-core` / `aui-render` / `aui-host`:纯用户态 + 宿主 `cargo test`,
  与内核零耦合。**这条路可以先走**,因为它不依赖任何新 syscall。
- 同时把 4 份 ADR(表面对象 / 句柄传递 / 事件通知 / 显示提交)写成"待裁决"草案,
  **但不合并号**——等阶段 B 一次预留。

---

## 5 合并顺序与验收

~~~text
1. Shell S-A..S-D            ── 独立提交,check 全绿
2. 服务器 WP-1 ADR 草案      ── 只加 docs/,不动代码
3. GUI 4 份 ADR 草案         ── 同上
4. G0 地基片(一个人做)       ── 独占 user.rs + user/runtime;check 全绿 + ktests 不掉数
5. 服务器 WP-5/2/3 与 GUI G0.5..G1 分别开发
   ── 每片自带负样本,合并后跑一次整链
~~~

**合并后的唯一验收口径**:整链 `ktests` 通过数**不低于**合并前
(当前登记值 **183/183**,ADR-338;【实测】`BACKLOG`)+ `check` **32/32** + 每片负样本实测变红。

---

## 6 风险与不承诺

| 风险 | 说明 |
|---|---|
| 本机工具链不足 | 无 clang/gcc/cc/make;FPU 的宿主验证与 LVGL 可行性验证**都做不了**。这不是排期问题,是环境问题 |
| 本机 `cargo test` 跑不通 | `cargo test -p host-tcp` 实测**失败**在 `num-traits` 的 build script(`autocfg` 找不到外部程序)。所以"宿主测试 512"是**登记值**,不是本轮读数 |
| 真机 0/51 | 三线任何结论都只在 QEMU 上成立;AGENTS.md 要求进入 beta 前有真机 |
| GUI 的规模 | AUI 的 G0.5~G11 是**十几片**,不是"一个 GUI 任务";并行只能按"片"分,不能按"线"分 |
| 工作量数字 | 三份文档里的"X 人月"全是**估计**,没有一条是读数 |

**不承诺**:本文不排日期、不排人力。AGENTS.md 的纪律是"不编团队规模造时间表"。

---

## 7 结论(直接回答"三个并行可以吗")

1. **可以,但分三档**:Shell 现在就能并行;服务器与 GUI 在地基片(用户态堆 + 号段一次预留)之后才能并行。
2. **真正并行的是"片",不是"线"**。GUI 一条线里有 12+ 片,服务器一条线里有 7 个 WP,
   它们的文件重叠处(`user.rs`、`user/runtime`)必须由一个 owner 独占。
3. **先做地基片是省时间的**,不是拖时间:三处共享文件(号段/容量/白名单)每被两条线各改一次,
   就要多跑两轮全量门禁;一次做完只跑一轮。
