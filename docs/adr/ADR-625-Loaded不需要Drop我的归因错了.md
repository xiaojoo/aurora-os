# ADR-625：**`Loaded` 不需要 `Drop`** —— 我的归因错了

状态：**已采纳（自我纠正）**（2026-12-09；`check 49/49`）
关联：**ADR-623/624（抖动调查）**、ADR-243（`OwnedSet`）。

> 写作纪律：每条结论标【实测】。

## 1 本片先否定了 TLB 假设【实测】

```
OK   | shootdown-logs=3
FAIL | shootdown-logs=3
OK   | shootdown-logs=3
OK   | shootdown-logs=3
```

**与结果无关 ⇒ TLB 假设否定。**

## 2 **然后我下了一个错误结论**

**我看到：**

```
$ grep "impl Drop for Loaded" kernel/src/sched/user.rs
（无）
$ grep "impl Drop" kernel/src/sched/mod.rs
（无）
```

**就写下：「`Loaded` 没有 `Drop` ⇒ 每次 `load()` 泄漏一整套页」。**

### 2.1 **这个推理是错的**【实测】

**三个字段类型都有 `Drop`：**

```
$ grep "impl Drop for" kernel/src/memory/mm.rs
mm.rs:291   impl Drop for Mapping
mm.rs:2634  impl Drop for AspaceMapping
mm.rs:3156  impl Drop for LazyHandle
```

**而 Rust 的 drop 是递归的：**

```text
Loaded 无 Drop impl
  ⇒ drop Loaded 会 drop 它的字段
  ⇒ owned: OwnedSet 被 drop
  ⇒ items: [Option<OwnedItem>; MAX_OWNED] 被 drop
  ⇒ Some(x) ⇒ OwnedItem 被 drop
  ⇒ OwnedItem::Map(m) ⇒ Mapping::drop 跑
  ⇒ 解映射 + 归还帧框 + 放手 VA 保留
```

**所以 `Loaded` 不需要 `Drop` —— 字段自带的 `Drop` 已经处理了。**

**而「没有 `impl Drop`」与「不会释放」是两件事。**

## 3 **为什么这个错误很容易犯**

| 查了什么 | 没查什么 |
|---|---|
| `impl Drop for Loaded` | **字段类型有没有 `Drop`** |
| `impl Drop` in `sched/mod.rs` | **`mm.rs` 里的 `Drop`** |

**而这个错误会导致一个很危险的动作：**
**给 `Loaded` 加 `Drop` ⇒ 双重释放 ⇒ use-after-free。**

## 4 **那 VA 保留 3→9 是什么**

```
[info] mm: VA reservations in force = 3
[info] exit: 判定 一轮=true 二轮=true 三轮=true 最终 reservations=9 live=1
```

**它来自 `t_va_reservation_split_drop` 自己的三轮循环（每轮三条），**
**而那个用例自己是 `ok` 的。**

**我把它当成泄漏读了 —— 而它是那个用例的预期行为。**

**又一次「看到一个读数就下结论」。**

## 5 读数

```
check: 49/49
t_auicalc_executes: 抖动（约 50-70%）
t_va_reservation_split_drop: ok（reservations=9 是它的预期值）
本片净交付: 0 行代码
```

## 6 **诚实边界**

| 项 | 状态 |
|---|---|
| **TLB 假设被否定** | ✅ **已实测** |
| **`Loaded` 不需要 `Drop`** | ✅ **已实测（三个字段类型都有 `Drop`）** |
| **我的归因错了** | ✅ **已纠正** |
| **VA 3→9 不是泄漏** | ✅ **已实测（那个用例的预期值）** |
| **`check`** | ✅ 49/49 |
| **抖动根因** | ❌ **仍未定位** |
| **本片净交付** | **0 行** |

## 7 **一个必须说清楚的事**

**本片差点给 `Loaded` 加 `Drop` —— 那会造成双重释放。**

| 假如我加了 | 后果 |
|---|---|
| `impl Drop for Loaded { drop(self.owned) }` | **`Mapping::drop` 跑两次 ⇒ use-after-free** |
| **没加（本片）** | ✅ **避开了** |

**而我之所以没加，是因为「28 处使用者」的风险感阻止了我 ——**
**那个阻止是对的，但理由是错的。**

## 8 一个方法论

**「某个类型没有 `impl Drop`」不等于「它不会释放资源」。**

| 查法 | 结论 |
|---|---|
| `grep "impl Drop for Loaded"` | **不足以下结论** |
| **查每个字段类型的 `Drop`** | ✅ **才能下结论** |

**而本会话已经因「看到一个读数就下结论」错了三次：**

| 次 | 看到 | 实际 |
|---|---|---|
| ADR-620 | 1 次 ok | 抖动 |
| ADR-622 | clean rebuild 后 fail | 不是缓存 |
| **ADR-625** | **无 `impl Drop`** | **字段有 `Drop`** |

## 9 **下一片该怎么做**

**四个假设被否定后，剩下的方向：**

| # | 假设 | 验证方法 |
|---|---|---|
| A | 程序算错了 `SLOTS` 地址 | **在程序里把 `&SLOTS` 存进一个槽，与 `data_va` 对账** |
| B | 内核算错了 `data_va` | 同上 |

**这个实验本片没做 —— 而它一直是最直接的那一个。**

## 10 未决

1. **`t_auicalc_executes` 抖动根因未定位**。
2. **A/B 对账实验未做**。
3. **`t_elf_load_run` FAIL**（稳定）。
4. **`t_heapprobe_heap` FAIL**（稳定）。
5. **三棵树进内核仍未做**（ADR-614）。
6. **`link.ld` 不在 cargo 依赖图里**。
7. **G11 两条无真实读数**。
8. **`wrap` 与 `for_each_line` 仍两套**（ADR-522/604）。
9. **Alt-Tab 仍未接**。
10. 真机 0/51。
