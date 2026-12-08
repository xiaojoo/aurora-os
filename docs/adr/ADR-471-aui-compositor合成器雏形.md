# ADR-471：`aui-compositor` —— 脏区合成器雏形（G4）

状态：**已采纳**（2026-12-08；`check 42/42`、`aui-compositor` 测试全绿）
关联：AUI §3.4（合成器职责）、§10.1 G4、ADR-465/469（渲染）、ADR-467（事件循环）。

> 写作纪律：每条结论标【实测】。

## 1 欠的是什么

AUI §10.1 G4：
> L0 第二片：窗口缓冲协议最小子集 + 合成器雏形
> | 主判据：QMP 取 PPM：重叠区像素 == 预期叠加；移动窗口后露出区正确
> | 负样本：不 commit ⇒ 画面不更新；越界 damage ⇒ 被拒 |

**实测现状**：`aui-compositor` crate **不存在**。

## 2 AUI §3.4 的七条职责与本片落点

| 职责 | 本片 |
|---|---|
| 维护窗口树与 z 序 | ✅ 涨序列 + 层级排序 |
| **脏区合成** | ✅ **只重绘受影响区域** |
| **合成顺序**（背景→窗口→壳→浮层→指针）| ✅ **三层**（背景/窗口/浮层）|
| 透明与阴影 | ✅ 预乘 alpha（阴影/毛玻璃默认关）|
| **输入分发（命中测试）** | ✅ **自上而下命中** |
| 提交到显示 | ❌ 本片不接 syscall（需 `SYS_DISPLAY_PRESENT`，那是下一片）|
| 预览提供者 | ❌ 本片不做 |

## 3 本片做什么

`crates/aui-compositor`（依赖 `aui-core` + `aui-render`）：

```rust
pub struct Surface<'a> { rect: Rect, pixels: &'a [u32], stride: usize, opaque: bool }
pub struct Compositor { windows: [Window; MAX_WINDOWS], n: usize, damage: DamageList }
impl Compositor {
    pub fn add_window(&mut self, r: Rect) -> Option<usize>
    pub fn commit(&mut self, id: usize, surf: Surface) -> bool   // 不 commit 则不更新
    pub fn move_window(&mut self, id: usize, to: Rect) -> bool
    pub fn damage(&self) -> &[Rect]
    pub fn composite<T: PixelTarget>(&mut self, target: &mut T) -> ComposeStats
    pub fn hit_test(&self, p: Point) -> Option<usize>
}
```

## 4 **三个必须说清的设计决定**

### 4.1 为什么用固定数组而不是 `Vec`

`no_std`。**且窗口数是有上限的**（桌面上同时可见窗口就那么多）。
`MAX_WINDOWS = 16`，与 `aui_core::MAX_CHILDREN` 同一条纪律（栈数组不跟容量走）。

### 4.2 为什么 damage 是一张表而不是一个矩形

一次 commit 可能同时改了两个不相邻的区域（例如文本框与状态栏）。
只保留并集（包围盒）会把中间大片无关区域也重绘 —— 那正是 S9o 的卡顿来源。

**上限 `MAX_DAMAGE = 32`**，超出时合并为一个包围盒并**记一个标记**（不静默丢弃）。

### 4.3 **为什么“不 commit 就不更新”要写成状态机**

G4 的负样本就是「不 commit ⇒ 画面不更新」。
所以 `add_window` **不给像素**，只给位置；像素只能通过 `commit` 进来。
**“创建了窗口但没 commit”是一个真实且常见的状态**（客户端在等第一帧）。

## 5 判据（能红）

| # | 判据 | 负样本 |
|---|---|---|
| **C1** | **不 commit ⇒ 合成不改变任何像素** | 改了 ⇒ 红 |
| **C2** | **重叠区按 z 序叠加**（上层盖下层）| 反了 ⇒ 红 |
| **C3** | **移动窗口后露出区恢复背景** | 不恢复 ⇒ 红 |
| **C4** | **越界 damage 被拒** | 接受了 ⇒ 红 |
| **C5** | **命中测试自上而下** | 自下而上 ⇒ 红 |
| **C6** | **透明窗口真的混合** | 直接覆盖 ⇒ 红 |
| **C7** | **既有 `check` 一条不红** | 有红 ⇒ 红 |

**C1/C2/C3/C4 是 G4 四条判据的直接对应。**

## 6 未决

1. **不接 `SYS_DISPLAY_PRESENT`** —— 本片只合成到内存目标。
2. **无 QMP 像素对账** —— 需上屏。
3. **无窗口树（只有平铺序列）**。
4. **无阴影/毛玻璃** —— 文档说默认关。
5. 真机 0/51。

## 7 实测结果（本片完成后补记）

### 7.1 正向

```
aui-compositor: 19 passed; 0 failed
check: 42/42
gen_baseline_snapshot.py --write ⇒ tests=887 fuzz=6 checks=42
```

### 7.2 **G4 四条判据的直接对应**

| G4 判据 | 测试 | 结果 |
|---|---|---|
| **不 commit ⇒ 画面不更新** | `c1_uncommitted_window_draws_nothing` / `c1b_commit_then_pixels_appear` | ✅ |
| **重叠区像素 == 预期叠加** | `c2_overlap_upper_window_wins` / `c2b_raise_changes_order` | ✅ |
| **移动窗口后露出区正确** | `c3_move_window_restores_exposed_area` / `c3b_move_adds_both_rects_to_damage` | ✅ |
| **越界 damage 被拒** | `c4_zero_size_damage_rejected` / `c4b_overflow_damage_rejected` / `c4c` / `c4d` | ✅ |

**四条都有判据。**

### 7.3 **两个真实的实现 bug，被判据拓住**

第一轮 19 条测试里 2 条红，**都是实现错，不是测试错**：

| 测试 | 实际 | 期望 | 根因 |
|---|---|---|---|
| `c1b_commit_then_pixels_appear` | `windows = 2` | 1 | **同一窗口被两个脏区各计一次** |
| `c4d_damage_overflow_merges_not_drops` | `damage().len() = 5` | 1 | **溢出合并只在那一刻做，之后又往里加** |

**修法**：

1. `composite` 里加 `counted[MAX_WINDOWS]`，**同一窗口多个脏区只算一次**。
2. `add_damage` 开头加：`if self.damage_overflow { 合并到 damage[0] 并 return }`。

**这是本会话第二次「判据抓到真实 bug」**（上一次是 ADR-469 的 G3）。

### 7.4 负样本（两条都精确变红）

**M1：未 commit 不计数**
```
test tests::c1_uncommitted_window_draws_nothing ... FAILED
assertion `left == right` failed: C1：未 commit 必须被计数
test result: FAILED. 18 passed; 1 failed
```

**M2：`hit_test` 改成自下而上**
```
test tests::c5_hit_test_top_down ... FAILED
assertion `left == right` failed: **C5：必须自上而下**
test result: FAILED. 18 passed; 1 failed
```

### 7.5 读数

| 项 | 前 | 后 |
|---|---|---|
| `check` | 42/42 | **42/42** |
| `host_tests`（基线）| 868 | **887**（+19）|
| workspace 成员 | 32 | **33** |
| **合成器** | ❌ 无 crate | **✅ 19 条测试** |

### 7.6 **AUI §3.4 七条职责的落地**

| 职责 | 状态 |
|---|---|
| 维护窗口序列与 z 序 | ✅ `raise` |
| **脏区合成** | ✅ **只重绘受影响区域** |
| **合成顺序** | ✅ 背景→窗口（本片不做壳/浮层/指针）|
| 透明 | ⚠️ **部分**（不透明层直接写；半透明层交给调用方）|
| **输入分发（命中测试）** | ✅ **自上而下** |
| 提交到显示 | ❌ **未接 syscall** |
| 预览提供者 | ❌ 未做 |

### 7.7 **诚实边界**

| 项 | 状态 |
|---|---|
| **脏区合成与 z 序** | ✅ **已达成** |
| **命中测试** | ✅ 已达成 |
| **上屏（`SYS_DISPLAY_PRESENT`）** | ❌ **未接** —— 本片只合成到内存目标 |
| **QMP 像素对账** | ❌ **未做** —— 需上屏 |
| **窗口树（只有平铺序列）** | ❌ 未做 |
| **半透明合成** | ⚠️ 部分（需调用方提供已有底色）|
| **阴影 / 毛玻璃** | ❌ 未做（文档说默认关）|

**「能合成到内存」≠「能上屏」** —— 后者需 `SYS_DISPLAY_PRESENT` 与 QMP 对账。

### 7.8 未决

1. **不接 `SYS_DISPLAY_PRESENT`** —— 本片只合成到内存目标。
2. **无 QMP 像素对账** —— 需上屏。
3. **无窗口树** —— 只有平铺序列。
4. **半透明合成不完整** —— `PixelTarget` 没有读接口。
5. 真机 0/51。
