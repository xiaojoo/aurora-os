# ADR-620：**`done=0x0` 的根因找到了** —— 回读在守卫外面

状态：**已采纳**（2026-12-09；`check 49/49`、**`t_auicalc_executes` FAIL → ok**）
关联：**ADR-619（发现 done=0x0）**、ADR-618（加载修复）。

> 写作纪律：每条结论标【实测】。

## 1 **实测：一个块范围错位**【实测】

**用花括号深度扫了 `main.rs`：**

```
276 | depth= 0 | if (va as i64) > 0 {
383 | depth= 1 | let a = unsafe { base.add(1 * 240 + 1).read_volatile() };
384 | depth= 1 | let b = unsafe { base.add(88 * 240 + 40).read_volatile() };
**509 | depth= 0 | let a = unsafe { base.add(2 * 64 + 2).read_volatile() };**
**510 | depth= 0 | let b = unsafe { base.add(2 * 64 + 12).read_volatile() };**
```

**第 383-384 行在守卫内（depth=1），而第 509-510 行在守卫外（depth=0）。**

### 1.1 为什么那就是崩溃点

```rust
let va = unsafe { sys4(SYS_ASPACE_MAP, surf, 0b01, 0, 0) };
let base = va as *mut u32;
```

**无 `framebuffer` 档下 `surf=0`（无效句柄）⇒ `SYS_ASPACE_MAP` 返错误码（负数）**
**⇒ `base = va as *mut u32` 是个无效指针 ⇒ 第 509-510 行解引用必崩。**

**而崩在 `done.store(1)` 之前 ⇒ `done=0x0`。**

## 2 修正

```rust
if (va as i64) > 0 {
    let a = unsafe { base.add(2 * 64 + 2).read_volatile() };
    let b = unsafe { base.add(2 * 64 + 12).read_volatile() };
    SLOTS.px_a.store(a as u64, Ordering::Relaxed);
    SLOTS.px_b.store(b as u64, Ordering::Relaxed);
}
```

## 3 **修正后用例通过**【实测】

```
[info] auicalc: 档位 has_display=false
[info] auicalc: V1=true V2=true（无显示档）⇒ true
[test] t_auicalc_executes -> ok
```

**`V1=true` —— `done == 1` 成立了。**

## 4 **整体失败数从 3 降到 2**【实测】

| 状态 | `[FAIL]` 行 |
|---|---|
| **HEAD** | `t_heapprobe_heap`、**`t_auicalc_executes`**、`t_elf_load_run` |
| **本片** | `t_heapprobe_heap`、`t_elf_load_run` |

**`t_auicalc_executes` 从 FAIL 变成 ok。**

### 4.1 剩下两个都是既有的

| 失败 | 原因 |
|---|---|
| `t_heapprobe_heap` | `heapprobe: magic=0x0 heap=0x0 used=0 done=0` |
| `t_elf_load_run` | `目标 VA 已被登记或已映射`（被 `t_auicalc_executes` 占用）|

**`git stash` 对照 HEAD：两个都在 HEAD 上失败。**

## 5 **一个中途的严重事故**【实测】

**我用 `git stash` 做对照后，`git stash pop` 把我的修正覆盖了。**

```
$ git diff --stat user/auicalc/src/main.rs
（空）—— **修正丢了**
```

**而 `do_build_auicalc` 报「与夹具一致（sha256=c013f55c9869）」—— 它比的是旧代码的产物。**

**重新应用后：**

```
$ git diff --stat user/auicalc/src/main.rs
 user/auicalc/src/main.rs | 15 +++++++++++++--
 1 file changed, 13 insertions(+), 2 deletions(-)
```

**教训：`git stash` / `git stash pop` 在修改未提交时会丢失工作。**
**要做对照，应该用 `git stash push -m` 并在 pop 后立即核对 diff。**

## 6 读数

```
check: 49/49
t_auicalc_executes: FAIL → **ok**
t_heapprobe_heap: FAIL（既有）
t_elf_load_run: FAIL（既有）
auicalc.elf: 1 658 408 字节（sha256=be4e2048888e）
```

## 7 **诚实边界**

| 项 | 状态 |
|---|---|
| **`done=0x0` 根因已找到** | ✅ **已实测（块范围错位）** |
| **`t_auicalc_executes` 通过** | ✅ **已实测** |
| **失败数 3 → 2** | ✅ **已实测** |
| **`check`** | ✅ 49/49 |
| **整体 ktests** | ❌ **仍 FAIL** —— 两个既有 |
| **`t_heapprobe_heap`** | ❌ **既有（`heap=0x0`）** |
| **`t_elf_load_run`** | ❌ **既有（VA 已被占）** |

## 8 **一个必须说清楚的事**

**这个缺陷从 ADR-480 时期就在 —— 而它的注释里写着「实测 `done=0x0`」。**

```rust
// main.rs:271-272
// **第一版我传了 `0b10`（= executable），拿到一页可执行不可写的映射**，
// 一写就 #PF，程序崩在填像素那一步（实测 `done=0x0`）。
```

**当时把 `done=0x0` 归因到了权限位（`0b10`）。**

**而真正的原因是另一个：回读在守卫外。**

**两个不同的缺陷都表现为 `done=0x0` —— 一个读数对应多个原因。**

## 9 一个方法论

**「花括号深度扫描」是定位这类错的有效手段。**

```python
depth = 0
for i, line in enumerate(lines):
    if "read_volatile" in line:
        print(i+1, "depth=", depth, line.strip()[:70])
    depth += line.count("{") - line.count("}")
```

**它一眼就显示：同样的 `read_volatile`，一个在 depth=1，一个在 depth=0。**

**而「看代码」很难发现它 —— 因为两处代码长得一模一样。**

## 10 未决

1. **`t_heapprobe_heap` 既有失败**（`heap=0x0`）。
2. **`t_elf_load_run` 既有失败**（VA 已被占）。
3. **整体 ktests 仍 FAIL**。
4. **三棵树进内核仍未做**（ADR-614）。
5. **`link.ld` 不在 cargo 依赖图里**。
6. **G11 两条无真实读数**。
7. **`wrap` 与 `for_each_line` 仍两套**（ADR-522/604）。
8. **Alt-Tab 仍未接**。
9. **字库只有 10 个键**。
10. 真机 0/51。
