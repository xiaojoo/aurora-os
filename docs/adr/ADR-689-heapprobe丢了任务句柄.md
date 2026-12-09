# ADR-689: **`t_heapprobe_heap` 丢了任务句柄** —— 修好后它自己也通了

状态：**已采纳**（2026-12-09；`check 51/51`、**残留 0、FAILS none**）
关联：**ADR-688（序依赖）**、ADR-686、ADR-685。

> 写作纪律：每条结论标【实测】。

## 1 根因

```rust
// 旧写法（display/mod.rs:1262）
if crate::sched::spawn_user(loaded.entry, loaded.stack_top, 0, loaded.owned).is_err() {
    crate::log_fatal!("heapprobe: spawn_user 失败");
    return false;
}
```

**`.is_err()` 把任务句柄丢掉了 —— 于是后面无法收尾。**

**而 heapprobe 程序在本机失败（`magic=0x0`）⇒ 任务没跑到尾也没人收**
**⇒ 每跑一次都留下一个残留任务 #2。**

## 2 一条完整的因果链【实测】

```
t_heapprobe_heap 丢句柄 ⇒ 残留任务 #2 占 VA
  ⇒ 后续用例报「用例收尾不变量破坏」（ADR-685）
  ⇒ t_sdkdemo 报「目标 VA 已被登记」（ADR-685）
  ⇒ 它自己的 magic 也读不到（因为它自己就是那个占 VA 的）
```

**而 ADR-685/686/687/688 四片追的都是这个链条的不同环节。**

## 3 修法

```rust
// 保存句柄
let hp_task = match crate::sched::spawn_user(…) {
    Ok(t) => t,
    Err(_) => { crate::log_fatal!("heapprobe: spawn_user 失败"); return false; }
};

// 三个提前返回都补上收尾
let _ = crate::sched::terminate_task(hp_task);
crate::sched::yield_now();
let _ = crate::ktests::common::drain_reap();
```

**收尾必须在读完所有槽之后 —— 与 `t_sdkdemo` 同一条纪律（sdkdemo.rs:97）。**

## 4 **实测：一个修复带来三个结果**【实测】

```
RESIDUE: 0
HEAPPROBE: [info] heapprobe: magic=0x48454150 heap=0x100106000 used=64 done=1
FAILS: none
```

| 项 | 修之前 | 修之后 |
|---|---|---|
| 残留任务破坏 | **16** | **0** |
| `heapprobe: magic` | **`0x0`** | ✅ **`0x48454150`** |
| `heapprobe: used` | **0** | ✅ **64** |
| `[FAIL]` 数 | 2 | ✅ **0** |

**而那个 `magic=0x0` 一直被当作「既有 FAIL」记在 ADR 里 ——**
**它根本不是独立缺陷，而是这个链条的一环。**

## 5 读数

```
check: 51/51
framebuffer,ps2-kbd: 残留 0，FAILS none
heapprobe: magic=0x48454150 heap=0x100106000 used=64 done=1
```

## 6 **诚实边界**

| 项 | 状态 |
|---|---|
| **句柄已保存且收尾** | ✅ **已实测** |
| **残留归零** | ✅ **已实测（16 → 0）** |
| **heapprobe 自己也通了** | ✅ **已实测** |
| **`check`** | ✅ 51/51 |
| **变异证红** | ❌ **未做**（它是修复，非新判据）|
| **完整 `test` 跑完了吗** | ❌ **仍未（NVMe 造盘）** |

## 7 **一个必须说清楚的事**

**「`magic=0x0`」一直被当作独立的既有失败 —— 而它是自身位置造成的。**

| 旧认知 | 真相 |
|---|---|
| `t_heapprobe_heap` 是一个独立的既有 FAIL | ✅ **它是残留任务的受害者** |

**而它自己就是那个残留任务的制造者 —— 一个自食其果的环。**

## 8 一个方法论

**「既有失败」不等于「独立失败」。**

| 判断 | 后果 |
|---|---|
| 把它当独立的 ⇒ 永远修不好 | **四片都在追旁边的症状** |
| **追到它自己的句柄丢了** | ✅ **一个修复带来三个结果** |

## 9 **下一片该怎么做**

| # | 做法 | 为什么 |
|---|---|---|
| 1 | **扫一遍其他 `spawn_user(...).is_err()` 写法** | 同一个漏洞可能不止一处 |
| 2 | **把残留检查改成差分**（ADR-688 同类）| 它仍对顺序敏感 |
| 3 | 解决 NVMe 造盘 | 否则判定表跑不完 |

## 10 未决

1. **其他 `.is_err()` 写法未扫**。
2. **残留检查仍序依赖**。
3. **完整 `test` 未跑完**（NVMe 造盘）。
4. **帧时钟未实现**。
5. **W1–W14 抖动未定位**。
6. **真屏未人眼验证**。
7. **G8 的「三棵树未跑」**（ADR-651）。
8. **`ExecStats.pixels` 仍无读取者**（ADR-648）。
9. **真机 0/51**。
10. **§4.9 T0–T6 本机不可完成**（ADR-647）。
