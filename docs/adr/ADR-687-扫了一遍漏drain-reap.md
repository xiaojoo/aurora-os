# ADR-687: **扫了一遍「漏 `drain_reap`」** —— 只有那一个；但 1024 帧的线索更硬

状态：**已采纳**（2026-12-09；`check 51/51`）
关联：**ADR-686（修的那个）**、ADR-685。

> 写作纪律：每条结论标【实测】。

## 1 扫描：只有两个候选，而两个都不是错【实测】

**条件：文件里有 `sched::spawn(` 或 `proc_attach_thread`，但没有 `drain_reap`。**

```
files spawning but never draining: 2
  kernel/src/ktests/storage/fs_append.rs  spawn=3 attach=0
  kernel/src/ktests/syscall/pipe.rs       spawn=1 attach=0
```

### 1.1 它们都有别的收尾手段

| 文件 | 收尾手段 |
|---|---|
| `fs_append.rs` | `yield_now` x6 + **`terminate_task` x3** |
| `pipe.rs` | **`wait_for_task`** + `yield_now` x2 |

### 1.2 **实测：残留任务破坏 = 0**【实测】

```
residue breaks now: 0
```

**所以它们不需要 `drain_reap` —— 而那一步扫描把「一类错」变成了「一个错」。**

## 2 **但 1024 帧的线索更硬**【实测】

**把两个档的台账按模块对比：**

```
mod    framebuffer    ps2-kbd        delta
3      live=0         live=1024      d=+1024     ← **最大一块**
10     live=16        live=33        d=+17
12     live=0         live=12        d=+12
14     live=0         live=12        d=+12
20     live=6         live=17        d=+11
1      live=6281      live=6287      d=+6
16     live=1         live=8         d=+7
15     live=0         live=4         d=+4
13     live=1         live=4         d=+3
```

**`module 3` = `MOD_TEST`，而 `t_resource_ledger_balanced` 的判据正是 `test_live == 0`。**

**所以那条红行的根因就是那 1024 帧。**

## 3 **已排除的两个候选**【实测】

| 候选 | 为什么排除 |
|---|---|
| `main.rs:1053` 的 `phys_alloc(0, MOD_TEST)` | 它在 `#[cfg(feature = "fault-resource-leak")]` 里，而 `ps2-kbd` 档不含该特性 |
| `kbd.rs` 分配帧 | **它零次 `phys_alloc`、零次 `Vec`** |

## 4 读数

```
check: 51/51（被 check-assembly-fresh 拦了一次，已重建）
残留任务破坏: 0
待查: MOD_TEST 1024 帧（仅 ps2-kbd 档）
```

## 5 **诚实边界**

| 项 | 状态 |
|---|---|
| **扫描已做** | ✅ **已实测（只 2 个候选，且都有别的收尾）** |
| **残留任务 = 0** | ✅ **已实测** |
| **1024 帧的根因** | ❌ **未定位**（只知道它记在 MOD_TEST）|
| **`check`** | ✅ 51/51 |

## 6 **一个必须说清楚的事**

**扫描结果是「只有一个真错」 —— 而那是好消息，也是坏消息。**

| 好 | 坏 |
|---|---|
| 那类错没有蔓延 | **但 1024 帧的泄漏另有来源** |

**而 `module 3` 的 `live=1024` 是一个整数 —— 那很可能是一次大块分配没还。**

## 7 一个方法论

**「扫一类错」的价值不只在于找到更多 —— 它还在于把范围锁死。**

| 做法 | 得到 |
|---|---|
| 修一个 | 「还有别的吗」无法回答 |
| **扫一遍** | ✅ **「只有这一个，其余都有别的收尾手段」** |

## 8 **下一片该怎么做**

| # | 做法 | 为什么 |
|---|---|---|
| 1 | **查 `MOD_TEST` 的 1024 帧是谁分配的** | 它是那条红行的唯一根因 |
| 2 | **用台账的 `calls` 对比定位** | 它比 `live` 更能指向调用点 |
| 3 | 解决 NVMe 造盘 | 否则判定表跑不完 |

## 9 未决

1. **`MOD_TEST` 1024 帧未定位**。
2. **完整 `test` 未跑完**（NVMe 造盘）。
3. **帧时钟未实现**。
4. **W1–W14 抖动未定位**。
5. **真屏未人眼验证**。
6. **G8 的「三棵树未跑」**（ADR-651）。
7. **`ExecStats.pixels` 仍无读取者**（ADR-648）。
8. **`t_heapprobe_heap` / `t_elf_load_run` FAIL**（既有）。
9. **真机 0/51**。
10. **§4.9 T0–T6 本机不可完成**（ADR-647）。
