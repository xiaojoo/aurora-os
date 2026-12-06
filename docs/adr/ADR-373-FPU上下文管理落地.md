# ADR-373：FPU 上下文管理落地（WP-1a）—— ADR-346 漏掉的两个 CR4 位

状态：**已采纳**（2026-12-06；`ktests 100/100`、五条判据全绿、负样本精确红）
关联：ADR-346（本文实现它的 WP-1a）、ADR-372（前置门禁）；
`kernel/src/arch/x86_64/fpu.rs`（新）、`kernel/src/sched/mod.rs`、`kernel/src/ktests/boot/fpu.rs`。

> 写作纪律：每条结论标【实测】。**本文最重要的部分是 §2：ADR-346 漏了两个 CR4 位。**

## 1 做成了什么

- 新模块 `arch/x86_64/fpu.rs`：`init` / `alloc_area` / `free_area` / `save` / `restore`；
- 每个用户任务一个 XSAVE 区（`Task` 里只存 `xsave_pa` + `xsave_pages`，**不嵌缓冲**）；
- 换人点 `preempt_point` 里 XSAVE/XRSTOR；任务回收时归还；
- 五条判据（F1–F5）全绿，负样本精确红。

## 2 **ADR-346 漏掉了 `CR4.OSFXSR`**（本文最重要的一条）

ADR-346 约束 1 只说「`CR4.OSXSAVE` 与 `XCR0` 必须来自 CPUID」。我照做了：
设 `OSXSAVE`、写 `XCR0 = 0x21f`（CPUID 报的）、清 `CR0.EM/TS`。

**然后 `movq xmm0, r64` 仍然把整机打成 EXCEPTION(39)。**

排查过程（每步都是实测）：

| 步 | 做法 | 结果 |
|---|---|---|
| 1 | 清 `CR0.EM`/`CR0.TS` | 仍崩 |
| 2 | 加 `CLTS` | 仍崩 |
| 3 | 读回 `XCR0` | `0x21f`，`XSETBV` 生效了 |
| 4 | 加 `CR4.OSFXSR`(bit9) + `OSXMMEXCPT`(bit10) | **好了** |

**根因**：`XSAVE` 指令只查 `CR4.OSXSAVE`，而 **SSE 指令（`movq xmm0`）还查 `CR4.OSFXSR`**。
这是两个独立的条件，ADR-346 只写了前一个。

```rust
// 三个位一起开（少一个 SSE 指令就会 #UD）
cr4 |= (1 << 9) | (1 << 10) | (1 << 18);   // OSFXSR | OSXMMEXCPT | OSXSAVE
```

**教训**：「OS 支持 XSAVE」和「OS 支持 SSE」是**两条独立的声明**。
ADR 里写「设 OSXSAVE」时，读者会以为 FPU 就通了 —— 而实际还差一位。

## 3 五条判据（`run-22108`）

```text
fpu: F1 init=true 可用=true 区字节=576
     F2 XCR0合法=0x21f 当前=0x21f
     F3 页对齐=true 页数=1
     F4 存恢=true(0x1111222233334444)
     F5 隔离=true(0x5555666677778888) ⇒ true
ktests: total=100 passed=100 failed=0   判定=PASS
```

| # | 判据 | 读数的意义 |
|---|---|---|
| F1 | `init` 成功、`size_bytes()` 来自 CPUID | **576** 不是硬编码的 2688 |
| F2 | `xcr0_valid` 来自 CPUID 且当前值相等 | `0x21f == 0x21f` ⇒ `XSETBV` 真生效 |
| F3 | 区页对齐、页数匹配、两块地址不同 | `0x24a000` vs `0x24e000` |
| F4 | 存 A → 改成 B → 恢复 A ⇒ 读回 A 的标记 | `0x1111...` 而不是 `0x5555...` |
| F5 | 两个区互不干扰 | A 恢复后是 A 的、B 恢复后是 B 的 |

**F4/F5 是真存真恢复**：不是「函数返回了」而是「寄存器里是那个值」。

## 4 负样本（精确变红）

把 `restore` 改成空操作（ELF `df60c4e7304f`）：

```text
fpu: F1 init=true 可用=true 区字节=576 F2 XCR0合法=0x21f 当前=0x21f
     F3 页对齐=true 页数=1
     F4 存恢=false(0x5555666677778888)    <- 期望 0x1111...，拿到 B 的值
     F5 隔离=false(0x5555666677778888) ⇒ false
ktests: total=100 passed=99 failed=1   判定=FAIL
```

**F4 读回了 B 的标记而不是 A 的** —— 正是「不 XRSTOR ⇒ 寄存器停在上次写的值」。
F1/F2/F3 仍为 true，说明判据只咬被改动的那一块。

## 5 ADR-372 的门禁真的救了这一片

FPU 判据需要 `movq xmm0` 四条，`check-nofloat` 因此红。
**如果 ADR-372 没先装好，这里唯一能过的办法是把 `check-nofloat` 删掉。**

实际做的是在 `nofloat-exempt.toml` 登记：

```toml
[[exempt]]
function = "_RNv...ktests4boot3fpu13t_fpu_context"
max_float_insns = 4
reason = "ADR-346 F4/F5 判据：往 xmm0 写标记再读回"
```

结果：`逐函数 869 个，浮点/向量命中 4，豁免 1 条`、`BAD: NONE`。
**上界正好 4，多一条就红** —— 豁免是有牙的。

同时把 `check_nofloat` 改成**委派**给 `check_nofloat_exempt`（ADR-372 §4 的落地）：
两条门禁分工而不是重叠，否则豁免表放行了、旧门禁还红。

## 6 未决

1. **性能没测**：每次用户任务切换多一次 XSAVE/XRSTOR，ADR-346 说要 bench 量化，本轮没做。
2. **惰性保存（WP-1b）没做**：现在不用向量的任务也付钱。
3. **真机 0/51**。
4. ADR-346 说「两条换人入口」，本仓库 `syscall_entry` 最后也 `call aurora_trap_entry`，
   所以只有一条 —— 约束 3 自动满足，但**满足的方式与 ADR 描述的不同**（已写进代码注释）。
