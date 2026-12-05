# ADR-356：GUI 地基号段一次性预留（88..=97）

状态：**已采纳**（2026-12-06 使用者裁决"按计划继续"；QEMU 实测十个号全为 ENOSYS，负样本精确变红）
关联：ADR-352/353/354/355（四份地基设计，本 ADR 只留号、不实现）；
ADR-176（"号在、功能不在"用 E_NOSYS 诚实表达）；ADR-263（78/79 已作废、不复用）；
`docs/design/三线并行-服务器-Shell-GUI-计划.md` §3.2 阶段 B 的 ②；
`kernel/src/sched/user.rs`、`kernel/src/ktests/syscall/user.rs`。

> 写作纪律：每条结论标「实测」或「推断」。本 ADR 的每条判据都有 **QEMU 串口读数**。

## 背景

AUI 方案 §2 的三块地基（表面对象 / 跨进程句柄 / 事件通知）与 §3.5 的显示提交**互相依赖**：
表面要能被句柄传、句柄传递要能挂在 socket/pipe 上、frame_done 要走事件、显示提交要认表面。

三线并行计划 §3.2 的阶段 B 因此要求**一次性预留号段**，而不是"用到了再加"。
理由在 §3.3：`check-syscall-abi-arms` 的三条判据（用户态名字有臂 / 53-54 不挂以太网 /
每个 `pub const` 有臂）会在每次加号时同时咬；分四次加就要重跑四遍全量门禁。

## 决策

从 **88** 起预留 **10 个号**，全部只留号、不实现：

| 号 | 常量 | 归属 | 形状（提案，未实现） |
|---|---|---|---|
| 88 | `SYS_SURFACE_CREATE` | ADR-352 | `surface_create(w, h, format)` → 表面句柄 |
| 89 | `SYS_SURFACE_DESTROY` | ADR-352 | `surface_destroy(h)` |
| 90 | `SYS_HANDLE_SEND` | ADR-353 | `handle_send(channel, handle)`（对齐 SCM_RIGHTS） |
| 91 | `SYS_HANDLE_RECV` | ADR-353 | `handle_recv(channel, &out)` |
| 92 | `SYS_EVENT_CREATE` | ADR-354 | `event_create(init)` → 事件句柄（对齐 eventfd） |
| 93 | `SYS_EVENT_WAIT` | ADR-354 | `event_wait(h, timeout_ms)` |
| 94 | `SYS_DISPLAY_INFO` | ADR-355 | `display_info(buf)` → DisplayInfoV1 |
| 95 | `SYS_DISPLAY_PRESENT` | ADR-355 | `display_present(surface, rect)` |
| 96 | `SYS_DISPLAY_ACQUIRE` | ADR-355 | `display_acquire()` |
| 97 | `SYS_DISPLAY_RELEASE` | ADR-355 | `display_release()` |

**为什么从 88 起**：87（`fcntl`）是当前最大号；78/79 已被 ADR-263 明确作废，
"作废"与"空闲"不是一回事——复用作废号会让旧日志里的 78/79 变得不可解释。

**每个号一条显式臂，全部 `=> nosys()`**，不是靠 `_ =>` 兜底：
`_ =>` 回的是 `E_INVALID`(-1)，而"号登记了但这份构建没实现它"是 `E_NOSYS`(-18)。
两者混同会让调用方去检查自己的参数，而真相是功能不在——这正是 ADR-176 的原话。

## 验收与负样本

判据在 `t_syscall_abi_arms`（`kernel/src/ktests/syscall/user.rs`）里**逐个真调十个号**，
每格要求**三个数同时成立**：`rax == E_NOSYS`、`nosys_nr` 涨 1、`unknown_nr` 不涨。

**为什么不抽样**（56/60 是抽样的）：这十个号今天**没有任何调用者**。
只声明不验证，就等于"号表里多十个数"——而 `check-syscall-abi-arms` 只对账"有没有臂"，
一条 `=> E_INVALID` 的错臂照样绿。

**正向实测**（`run-21975`，`--features handles`，`判定=PASS qemu_rc=33`）：

```text
abi-arms: 33已知=true 34已知=true 53已实现=true 54已实现=true 56未实现=true 60未实现=true \
  GUI十号=true(坏0) ⇒ unknown 1→1 nosys 0→12 判据=true
```

`nosys 0→12` = 56 + 60 + 十个 GUI 号，一个不差；`unknown 1→1` = 一个都没落进兜底。

**负样本（实测变红）**：把 88 号的 `=> nosys()` 改成 `=> E_INVALID`（`run-21976`）：

```text
[fatal] abi-arms: GUI 号 88 不是 号在功能不在（rax=0xffffffffffffffff）
[info]  abi-arms: ... GUI十号=false(坏1) ⇒ unknown 1→1 nosys 0→11 判据=false
[info]  ktests: total=149 passed=148 failed=1
判定=FAIL qemu_rc=35
```

三处同时点名：具体号（88）、计数（坏1）、`nosys` 少涨一次（11 而不是 12）。还原后复绿。

## 影响

- 正：阶段 B 的号段一次定死，后续四片各自填实现、不动号表；
  每个号今天就能被用户态调用并得到诚实的 `-18`（而不是 `-1`）。
- 负：`syscall_dispatch` 多 10 条臂（纯跳转，无状态）；号表从 85 个常量增至 95 个。
- 对既有判据：**零影响**——`check-syscall-abi-arms` 通过（判据 3 明写"空壳臂照样绿，那正是设计意图"）；
  完整 `check` **32/32**。

## 未决

1. **十个号全是空的**。这份 ADR 只证明"号在、功能不在"，不证明任何功能。
   四份设计 ADR（352~355）仍是**提案**，实现前要各自走采纳流程。
2. 号段的**语义**尚未冻结：形状列里的是提案，实现时可能改参数顺序/宽度。
   改形状不改号值——号一旦发出去就不再改（这是 ABI 承诺）。
3. 真机未验证（0/51）。
