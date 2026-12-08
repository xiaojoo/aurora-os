# ADR-473：`aui-input` —— 按窗口的焦点与指针抓取（G5）

状态：**已采纳**（2026-12-08；`check 42/42`、`aui-input` 测试全绿）
关联：AUI §10.1 G5、§3.7（输入事件模型）、ADR-471（命中测试）、ADR-392（输入事件族）。

> 写作纪律：每条结论标【实测】。

## 1 欠的是什么

AUI §10.1 G5：
> L0 第三片：输入—— 56–59 真实实现、滚轮、焦点、指针抓取
> | 主判据：点 A 只让 A 收到；拖动期间锁定 A；输入延迟实测读数
> | 负样本：点空白 ⇒ 无窗口收到；抓取中切走 ⇒ 抬起仍回 A；不实现 59 ⇒ 键永远被独占 ⇒ 红

### 1.1 **按纪律先搜（三次踩坑后写死的第一步）**

实测结果：

| 项 | 状态 |
|---|---|
| `SYS_INPUT_READ/POLL/GRAB/RELEASE`（56–59） | ✅ **全部已实现**（`user.rs:6201-6204`）|
| `t_input_events` ktest | ✅ 已存在（I1–I4）|
| `Event` 编码（16 字节）| ✅ 已实现 |

**所以「56–59 真实实现」这一条已经不是欠账。**

### 1.2 **但 `sys_input_grab` 不是 AUI 要的那个抓取**

实测 `user.rs:7442`：
```rust
fn sys_input_grab(_frame: &TrapFrame) -> u64 {
    #[cfg(feature = "ps2-kbd")]
    crate::input::kbd::set_ui_capture(true);
    0
}
```

**它是全局键盘捕获，不区分窗口。** 而 G5 要的是：

| G5 判据 | 需要什么 |
|---|---|
| 点 A 只让 A 收到 | **按坐标命中到窗口** |
| 拖动期间锁定 A | **按窗口的指针抓取** |
| 点空白 ⇒ 无窗口收到 | 命中失败时不投递 |

**这三条都是合成器/客户端层的职责，不是 syscall 层的。**

所以本片建 `aui-input`。

## 2 本片做什么

```rust
pub struct Router {
    focus: Option<usize>,        // 键盘焦点
    pointer_grab: Option<usize>, // 指针抓取者（拖动期间）
    hot: Option<usize>,          // 指针当前所在窗口
    last_button: Option<usize>,  // 按下时的窗口
}
impl Router {
    pub fn on_pointer_move(&mut self, hit: Option<usize>) -> Route
    pub fn on_button(&mut self, hit: Option<usize>, pressed: bool) -> Route
    pub fn on_key(&mut self) -> Option<usize>
    pub fn set_focus(&mut self, id: Option<usize>)
}
```

### 2.1 **三个状态必须分开**

| 状态 | 含义 | 为什么不能合并 |
|---|---|---|
| `focus` | 键盘去哪 | 与指针无关（可以按键时指针在别处）|
| `pointer_grab` | 拖动锁定 | **抬起前不能变**，否则拖到窗口外就断 |
| `hot` | 指针在哪 | 每次移动都变，与焦点无关 |

**把它们合并成一个 `current` 是最容易犯的错** —— 那会让「拖到窗口外」断开。

## 3 判据（能红）

| # | 判据 | 负样本 |
|---|---|---|
| **F1** | **点 A 只让 A 收到** | B 也收到 ⇒ 红 |
| **F2** | **点空白 ⇒ 无窗口收到** | 有人收到 ⇒ 红 |
| **F3** | **拖动中移出 A → 抬起仍回 A** | 回到别人 ⇒ 红 |
| **F4** | **抬起后抓取释放** | 不释放 ⇒ 红 |
| **F5** | **键盘只去焦点** | 去了别处 ⇒ 红 |
| **F6** | **既有 `check` 一条不红** | 有红 ⇒ 红 |

**F3 是承重判据** —— 它就是 G5 的「拖动期间锁定 A」。

## 4 未决

1. **输入延迟实测读数未做** —— G5 要求实测，需 QEMU 注入 + 时钟。
2. **滚轮未做** —— `Event` 里没有滚轮类型。
3. **本片不调 syscall** —— 只做路由决策。
4. 真机 0/51。

## 5 实测结果（本片完成后补记）

### 5.1 正向

```
aui-input: 15 passed; 0 failed
check: 42/42
gen_baseline_snapshot.py --write ⇒ tests=913 fuzz=6 checks=42
```

### 5.2 **三步搜索的结果（与预期不同）**

按 AGENTS 的纪律先搜，结果是：

| 项 | 实测 |
|---|---|
| `SYS_INPUT_READ/POLL/GRAB/RELEASE` | ✅ **全部已实现**（`user.rs:6201-6204`）|
| `t_input_events` ktest | ✅ 已存在（I1–I4）|
| `Event` 编码 | ✅ 16 字节已实现 |

**所以「56–59 真实实现」这一条已经不是欠账。**

**但 `sys_input_grab`（`user.rs:7442`）是全局键盘捕获，不区分窗口：**
```rust
fn sys_input_grab(_frame: &TrapFrame) -> u64 {
    #[cfg(feature = "ps2-kbd")]
    crate::input::kbd::set_ui_capture(true);
    0
}
```

**G5 要的三条都是按窗口的，那是合成器/客户端层的职责。**

### 5.3 **三个状态必须分开**

| 状态 | 含义 | 为什么不能合并 |
|---|---|---|
| `focus` | 键盘去哪 | 与指针无关 |
| `pointer_grab` | 拖动锁定 | **抬起前不能变** |
| `hot` | 指针在哪 | 每次移动都变 |

**把它们合并成一个 `current` 是最容易犯的错** —— 那会让「拖到窗口外」断开。

### 5.4 15 条测试

| 判据 | 测试 | 验什么 |
|---|---|---|
| **F1** | **`f1_click_goes_only_to_hit_window`** / `f1b` | **点 A 只让 A 收到** |
| **F2** | **`f2_click_on_empty_goes_nowhere`** / `f2b` | **点空白 ⇒ 无人收到** |
| **F3** | **`f3_drag_outside_still_returns_to_origin`** | **拖出/拖到别人上，抬起仍回 A** |
| **F4** | `f4_release_after_button_up` / `f4b` / `f4c` | 抬起后释放抓取 |
| **F5** | `f5_key_goes_only_to_focus` / `f5b` / `f5c` | 键盘只去焦点 |
| — | `hot_tracks_pointer_even_while_grabbed` / `release_grab_forcibly_unlocks` / `last_button_tracks_press` / `route_helpers` | 状态与形状 |

### 5.5 负样本（两条承重判据都精确变红）

**M1：按下时去 `hot` 而不是 `hit`**
```
test tests::f1_click_goes_only_to_hit_window ... FAILED
assertion `left == right` failed: **F1：只能给命中的那个**
test result: FAILED. 12 passed; 3 failed
```

**M2：移动时不看抓取**
```
test tests::f3_drag_outside_still_returns_to_origin ... FAILED
assertion `left == right` failed: **F3：拖出后仍去 A**
test result: FAILED. 14 passed; 1 failed
```

### 5.6 读数

| 项 | 前 | 后 |
|---|---|---|
| `check` | 42/42 | **42/42** |
| `host_tests`（基线）| 898 | **913**（+15）|
| workspace 成员 | 33 | **34** |
| **按窗口的输入路由** | ❌ 无 crate | **✅ 15 条测试** |

### 5.7 **G5 三条判据的落地**

| G5 判据 | 状态 |
|---|---|
| **点 A 只让 A 收到** | ✅ **F1 实测** |
| **拖动期间锁定 A** | ✅ **F3 实测** |
| **点空白 ⇒ 无窗口收到** | ✅ **F2 实测** |
| **输入延迟实测读数** | ❌ **未做** —— 需 QEMU 注入 + 时钟 |

**四条里三条有判据，第四条需真实设备。**

### 5.8 **诚实边界**

| 项 | 状态 |
|---|---|
| **按窗口的焦点** | ✅ **已达成** |
| **按窗口的指针抓取** | ✅ **已达成** |
| **命中失败不投递** | ✅ 已达成 |
| **输入延迟实测** | ❌ **未做** |
| **滚轮** | ❌ **未做** —— `Event` 里没有滚轮类型 |
| **与 `SYS_INPUT_*` 实际接线** | ❌ **未做** —— 本片只做路由决策 |

**「路由决策对了」≠「真的收到了输入」** —— 后者需接 syscall。

### 5.9 未决

1. **输入延迟实测读数未做** —— G5 要求实测。
2. **滚轮未做** —— `Event` 里没有滚轮类型。
3. **本片不调 syscall** —— 只做路由决策。
4. 真机 0/51。
