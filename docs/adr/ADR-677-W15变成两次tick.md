# ADR-677: **W15 变成两次 tick** —— 现在它验循环的两半

状态：**已采纳**（2026-12-09；`check 51/51`、**W1–W15 全绿**、**变异证红**）
关联：**ADR-676（第一次 tick）**、ADR-675。

> 写作纪律：每条结论标【实测】。

## 1 上一片的 W15 只验了一半

**ADR-676 用 `NoInput`，判据是 `inputs=0, presented=1, deferred=0, fired=1`。**

**它只证明「无输入 ⇒ 合成一次」。而循环的另一半是「有输入 ⇒ 先不合成」。**

## 2 新的输入源

```rust
/// 第一次 `poll` 返回 1 个按键事件，之后永远返回 0。
pub struct OneShotInput {
    pending: bool,
}

impl aui_app::InputSource for OneShotInput {
    fn poll(&mut self, out: &mut [aui_app::InputEvent]) -> usize {
        if !self.pending || out.is_empty() { return 0; }
        out[0] = aui_app::InputEvent::Button { code: 1, pressed: true };
        self.pending = false;
        1
    }
}
```

## 3 两次 tick

```rust
let mut lp = aui_app::Loop::new();      // dirty = true
let tr1 = lp.tick(&mut src, &mut evbuf, || { fired += 1; });   // 有输入
let tr2 = lp.tick(&mut src, &mut evbuf, || { fired += 1; });   // 无输入
```

| tick | 期望 | 为什么 |
|---|---|---|
| **1** | `inputs=1, deferred=1, presented=0` | **有输入 ⇒ 推迟合成** |
| **2** | `presented=1, fired=1` | 无输入且仍脏 ⇒ 合成一次 |

## 4 判据

```rust
let w15 = loop_inputs == 1      // tick1 取到 1 个输入
       && loop_deferred == 1    // tick1 推迟了
       && loop_presented == 1   // tick2 合成了
       && loop_fired == 10;     // fired*10 + tr1.presented = 1*10 + 0
```

**`fired == 10` 是 `1*10 + tr1.presented` —— 它同时编码「闭包只调了 1 次」**
**与「tick1 没有合成」。一个数验两件事。**

## 5 **实测：它通过了**

```
[info] auicalc: loop tick1 inputs=1 deferred=1 tick2 presented=1 fired*10+tr1.presented=10
[info] auicalc: V1=true … W15=true ⇒ true
```

## 6 **变异证红**【实测】

**把 `tick` 里的输入优先提前返回删掉：**

```rust
if n > 0 {
    res.deferred = true;
    res.dirty = self.dirty;
    // MUTANT: no early return
}
```

**实测：**

```
[info] auicalc: loop tick1 inputs=1 deferred=1 tick2 **presented=0** fired*10+tr1.presented=**11**
[fatal] auicalc: loop tick 形状不对 —— 应为 1/1/1/10
[info] auicalc: … W14=true **W15=false** ⇒ false
```

**`tr1.presented=1` ⇒ 第一次就合成了 ⇒ 正是「点在旧画面上」那个 bug。**

**W15 精确变红，W1–W14 全绿。还原后复绿。**

## 7 两个档都过

| 档 | `t_auicalc_container` | `t_auicalc_executes` |
|---|---|---|
| 默认 | ✅ ok | ✅ ok |
| **`framebuffer`** | ✅ ok | ✅ **ok（W1–W15）** |

## 8 读数

```
check: 51/51
framebuffer: V1..V4 全 true，W1..W15 全 true
auicalc.elf: 1 774 960 字节
crates/aui-app: 零残留改动（git diff 空）
```

## 9 **§3.2 现在验的是完整形状**

| 约束 | 谁来验 |
|---|---|
| ① 单线程不阻塞 | `tick()` 实现 + 11 个宿主测试 |
| ② **输入优先** | **W15 的 tick1**（本轮补上）|
| ③ 脏区驱动 | W15 的 tick2 + `e3_dirty_without_input_presents_once` |
| ④ 不依赖立刻唤醒 | `tick()` 由调用方驱动 |

## 10 **诚实边界**

| 项 | 状态 |
|---|---|
| **W15 现在验两次 tick** | ✅ **已实测** |
| **输入优先会被验（变异证红）** | ✅ **已实测** |
| **两个档都通过** | ✅ **已实测** |
| **`check`** | ✅ 51/51 |
| **输入源是真的设备事件吗** | ❌ **不是 —— `OneShotInput` 是一个合成事件** |
| **循环是持续的吗** | ❌ **不是 —— 只有两次 tick** |
| **帧时钟** | ❌ **未实现** |

## 11 **一个必须说清楚的事**

**`OneShotInput` 不是真实输入源。它是一个**可预测的**事件，用来验循环语义。**

| 它证明 | 它不证明 |
|---|---|
| 循环在**有输入**时推迟合成 | 输入从**设备**来 |
| 循环在**无输入**时合成一次 | 循环**持续**运行 |

**而这两件事正好是「判据」与「产品」的分界。**

## 12 一个方法论

**「一个判据只验一半」是比「判据缺失」更隐蔽的缺口 —— 因为它看起来是绿的。**

| 状态 | 看起来 | 实际 |
|---|---|---|
| ADR-676 的 W15 | 绿 | **只验了无输入那一半** |
| **ADR-677 的 W15** | 绿 | ✅ **验了两半** |

**而区分它们的唯一办法是问：如果我把那条逻辑删掉，它会红吗？**

## 13 **下一片该怎么做**

| # | 做法 | 为什么 |
|---|---|---|
| 1 | **把 `OneShotInput` 换成真实设备事件** | 循环才有产品意义 |
| 2 | **让循环持续（多次 tick）** | 单次 tick 不是循环 |
| 3 | **补帧时钟** | 动画需求 |

## 14 未决

1. **输入源是合成的，不是设备事件**。
2. **只有两次 tick，不是持续循环**。
3. **帧时钟未实现**。
4. **W1–W14 抖动：形状变了（`slots` 正确但 verdict false），未定位**。
5. **真屏未人眼验证**。
6. **G8 的「三棵树未跑」**（ADR-651）。
7. **`ExecStats.pixels` 仍无读取者**（ADR-648）。
8. **`t_heapprobe_heap` / `t_elf_load_run` FAIL**（既有）。
9. **`wrap` 与 `for_each_line` 仍两套**（ADR-522/604）。
10. **真机 0/51**。
