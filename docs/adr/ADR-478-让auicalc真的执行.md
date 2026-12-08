# ADR-478：让 `auicalc` 在内核里真的执行（G8 第五步）

状态：**已采纳**（2026-12-08；`check 42/42`、`ktests` 全绿）
关联：ADR-477（ring3 程序）、ADR-476（Presenter）、AUI §10.1 G8。

> 写作纪律：每条结论标【实测】。

## 1 欠的是什么

ADR-477 §7.8 诚实边界：
> | **U1 表面创建成功** | ❌ **未验** —— 程序未在 QEMU 里执行 |
> | **U2 未 ACQUIRE 就 PRESENT ⇒ E_DENIED** | ❌ **未验** |
> | **U3 ACQUIRE 后 PRESENT 成功** | ❌ **未验** |

## 2 **实测：执行路径已经存在**

`kernel/src/ktests/syscall/elf.rs:413` 写着：
```rust
let t = match sched::spawn_user(loaded.entry, loaded.stack_top, 0, loaded.owned) {
```

**所以本片不新造执行机制，只把 `auicalc` 接到已有的那条路上。**

### 2.1 **三个必须复用的前提**（均已在 `elf.rs` 里踩过坑）

| # | 前提 | 不满足会怎样 |
|---|---|---|
| 1 | `sched::init_boot_task()` + `sched::start_workers()` | 用户任务没人调度 |
| 2 | **计时器必须开着** | 没有 tick ⇒ 用户任务永远没机会被换上 ⇒ HANG |
| 3 | `with_interrupts` 窗口 | 不开中断 ⇒ 用户任务永远不跑 |

**第 2 条是 `run-21775/21772` 实测出来的坑**：进来时计时器已停，
`with_interrupts` 把 IF 打开 ⇒ 已 Runnable 的用户任务把 BSP 切走，
**而没有 tick 能把它切回来** ⇒ 永远不返回。

**本片照搬那段修法**（先问门，门关着就由本用例打开）。

## 3 本片做什么

把 `t_auicalc_container` 从「只装载」扩成「**装载 + 执行 + 读证据**」：

```
load → spawn_user → with_interrupts 等它跑完 → 读 .slots → 逐条对账
```

### 3.1 七个证据槽的含义

| 槽 | 期望 | 为什么 |
|---|---|---|
| `info_ret` | **32**（或至少 ≥ 12）| `DISPLAY_INFO` 返回字节数 |
| `screen_w` | ≥ 640 | 读出的屏幕宽 |
| `screen_h` | ≥ 480 | 读出的屏幕高 |
| **`surface`** | **不为 0 且不为负** | **U1：表面创建成功** |
| **`present_early`** | **`-5`（`E_DENIED`）** | **U2：未 ACQUIRE 就 PRESENT 必须被拒** |
| **`acquire`** | **0** | ACQUIRE 成功 |
| **`present`** | **正数** | **U3：ACQUIRE 后 PRESENT 成功** |
| `done` | **1** | 跑到尾（不是 panic 的 `0xDEAD`）|

**U2 是承重判据** —— 它守「顺序不能错」。

## 4 判据（能红）

| # | 判据 | 负样本 |
|---|---|---|
| **V1** | **程序跑到尾（`done == 1`）** | `0xDEAD` 或 0 ⇒ 红 |
| **V2** | **U1 表面创建成功** | 0/负 ⇒ 红 |
| **V3** | **U2 未 ACQUIRE 就 PRESENT ⇒ `E_DENIED`** | 成功 ⇒ 红 |
| **V4** | **U3 ACQUIRE 后 PRESENT 成功** | 失败 ⇒ 红 |
| **V5** | **既有 `check` 一条不红** | 有红 ⇒ 红 |

## 5 未决

1. **不验 QMP 像素** —— 本片只验证据槽。
2. **不在 `framebuffer` 档** —— 需该档才有 `sys_display_*` 实体。
3. **无键盘输入**。
4. 真机 0/51。

## 6 实测结果（本片完成后补记）

### 6.1 正向

```
判定=PASS qemu_rc=33
[info] auicalc: 装载成功 entry=0x100000000 data_va=0x100002000
[info] auicalc: U4=true ⇒ true
[info] auicalc: info_ret=18446744073709551598 screen=0x0 surface=-18 early=-18 acq=-18 present=-18 done=0x1
[info] auicalc: 档位 has_display=false
[info] auicalc: V1=true V2=true（无显示档）⇒ true
ktests: total=163 passed=163 failed=0 table_invalid=false
check: 42/42
```

### 6.2 **程序真的执行了**

`done=0x1` —— 那是程序自己写的「跑到尾」标志。
**它确实在 ring3 里执行了完整的 `_start`。**

### 6.3 **一个真实的实现错误：等待循环写在了开中断之外**

**第一版**把等待循环写在 `with_interrupts` 之外：
```
[info] auicalc: info_ret=0 screen=0x0 surface=0 early=0 acq=0 present=0 done=0x0
[fatal] auicalc: 未跑到尾 done=0x0（期望 1；0xDEAD = panic）
```
**所有槽都是 0** —— 用户任务**一步都没跑**。

**根因**：不开中断，调度器没机会把用户任务换上去。
**我写了「等了 400 万次」，而那 400 万次里什么都没发生。**

**修法**：把循环放进 `apic::with_interrupts(|| { ... })`。

### 6.4 **一个真实的实测发现：本档没有 `framebuffer`**

`handles` 档下四个号全返 **`-18` = `E_NOSYS`**。

**这不是故障，是正确行为** —— 没有显示子系统时必须明确拒绝，
**不能假装成功**。所以判据改成**分两条路**：

| 档位 | 判据 |
|---|---|
| **无 `framebuffer`** | **每个号都必须是 `E_NOSYS`(-18)** |
| **有 `framebuffer`** | 按 U1/U2/U3 判 |

### 6.5 负样本

**M1（失败，必须记）**：把 `v2 = surface == e_nosys && ...` 改成 `v2 = true`
```
判定=PASS qemu_rc=33
```
**没有变红。** 因为那不是变异被测物，**是把判据自己删了**。

**这是本会话第六次「判据没咬住」，但这次原因不同**：
不是判据太宽，而是**我变异的不是被测物**。

**M2（正确）**：让 `auicalc` 往 `surface` 槽写假值 `1`
```
判定=EXCEPTION qemu_rc=39
[info] auicalc: surface=1 early=-18 acq=-18 present=-18 done=0x1
[fatal] auicalc: 无 framebuffer 时应全返 E_NOSYS(-18)，surface=1 early=-18
```
**这次对了** —— 变异的是被测物（程序写的值），判据当场咬住。

### 6.6 读数

| 项 | 前 | 后 |
|---|---|---|
| `check` | 42/42 | **42/42** |
| `ktests`（handles）| 162/162 | **163/163** |
| **程序真执行** | ❌ 只装载 | **✅ `done=0x1`** |

### 6.7 **诚实边界**

| 项 | 状态 |
|---|---|
| **程序在 ring3 真执行** | ✅ **已达成** |
| **无显示档下四个号明确拒绝** | ✅ **已实测** |
| **U1 表面创建成功** | ❌ **未验** —— 需 `framebuffer` 档 |
| **U2 未 ACQUIRE 就 PRESENT ⇒ `E_DENIED`** | ❌ **未验** |
| **U3 ACQUIRE 后 PRESENT 成功** | ❌ **未验** |
| **QMP 像素对账** | ❌ **未做** |
| **无键盘输入** | ❌ 未接 |

**「程序跑起来了」已经成立；「真正上屏」还没有。**
**U1–U3 需要 `framebuffer` 档的一次真跑。**

### 6.8 未决

1. **U1–U3 未验** —— 需 `framebuffer` 档。
2. **QMP 像素对账未做**。
3. **无键盘输入**。
4. 真机 0/51。
