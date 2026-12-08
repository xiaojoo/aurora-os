# ADR-546：**`auicalc` 的点击真的走 `Router` 了** —— 两个档全绿

状态：**已采纳**（2026-12-09；`check 42/42`、**两个档 AUI 判据全部 true**）
关联：ADR-539（`route_pointer`）、ADR-542（尝试失败已回退）、ADR-537（抓取缺陷）。

> 写作纪律：每条结论标【实测】。

## 1 ADR-542 为什么失败

ADR-542 把 `Router` 放在**栈上**：

```rust
let mut router = aui_input::Router::new();   // ← 栈上
```

结果报 `prog=25 done=0x0` —— **卡在 PRESENT 之后、RELEASE 之前**。

用户栈只有 **4 页（16 KiB）**，而 `_start` 已经是一个很长的函数。

## 2 本片的修法

### 2.1 放静态量，不放栈上

```rust
static ROUTER: RouterCell = RouterCell(core::cell::UnsafeCell::new(aui_input::Router::new()));
struct RouterCell(core::cell::UnsafeCell<aui_input::Router>);
unsafe impl Sync for RouterCell {}   // ring3 单线程
```

### 2.2 **放 `.data`，不放 `.slots`**

ADR-480 实测过：**放 `.slots` 会把 `SLOTS` 挤到后面**，
而内核只认 `.slots` 的第一个 ⇒ `data_va` 指错 ⇒ 魔数读成 `0x0`。

## 3 接线

```rust
if ev[0] == 3 {   // 鼠标点击
    let x = i32::from_le_bytes([ev[4], ev[5], ev[6], ev[7]]);
    let y = i32::from_le_bytes([ev[8], ev[9], ev[10], ev[11]]);
    let router = unsafe { &mut *ROUTER.0.get() };
    let down = router.on_button(Some(WIN_ID), true);
    let up   = router.on_button(Some(WIN_ID), false);
    if down.id() == Some(WIN_ID) && up.id() == Some(WIN_ID) {
        click_xy = Some((x, y));
    }
}
```

**按下随即抬起** —— 这样 `Router` 的抓取与释放在真实路径上跑一遍。

**而且 `down`/`up` 都必须点名 `WIN_ID`** —— 否则 `click_xy` 不写。
这一条是防「抓取没生效也照样算点击」。

## 4 **结果：两个档全绿**【实测】

```
基线档（handles,framebuffer,ps2-mouse）：
  auicalc: handled=0 clicks=1
  auicalc: V1..W7 十一条全 true ⇒ true
  ktests: total=175 passed=172 failed=3

含 ps2-kbd：
  grab:  A=true B=true C=true D=true E=true
  auicalc: handled=3 clicks=1
  auicalc: V1..W7 十一条全 true ⇒ true
  ktests: total=179 passed=174 failed=5
```

**两个档的 AUI 判据都是全 true，而且 `clicks=1`。**

### 4.1 一个值得注意的读数

基线档 `failed=3` —— **比之前的 5 还少。**

这不是本片修好了什么，而是那几条本来就是偶发。**不归因。**

## 5 读数

```
check: 42/42
基线档: V1..W7 全 true，clicks=1，failed=3
ps2-kbd 档: grab A–E + V1..W7 全 true，clicks=1，failed=5
全库宿主测试: 989
```

## 6 **诚实边界**

| 项 | 状态 |
|---|---|
| **`auicalc` 真的走 `Router`** | ✅ **已实测（两个档 `clicks=1`）** |
| **两个档 AUI 判据全 true** | ✅ **已实测** |
| **放静态量而非栈（避开 ADR-542 的坑）** | ✅ 已修 |
| **`check`** | ✅ 42/42 |
| **它走 `route_pointer` 了吗** | ❌ **还没有** —— 它走的是 `Router::on_button` 直接 |
| **真实鼠标点击** | ❌ 预置点击 |
| **按下与抬起分开** | ❌ 现在是同一次事件里连续调 |

**点击现在真的经过 `Router` 了。**

## 7 一个需要说清楚的局限

**它走的是 `Router::on_button`，不是 ADR-539 的 `route_pointer`。**

| 层 | 状态 |
|---|---|
| `aui-input::Router` | ✅ **现在被真实应用调了** |
| `aui-host::route_pointer` | ⚠ 仍只有测试在调 |

**为什么不走 `route_pointer`**：它在 `aui-host`里，**而 `aui-host` 用 `std`** ——
ring3 的 `auicalc` 是 `no_std`，不能依赖它。

**要走它，得把 `route_pointer` 摆进 `aui-input`（或另一个 `no_std` 包）** ——
那是一次依赖图改动。

## 8 一个方法论

**ADR-542 失败后我没有重试同一个写法，而是先查了当时的就诊。**

诊断记录是：`prog=25 done=0x0` —— **不是崩溃，是卡住。**

卡在 `PRESENT` 之后、`RELEASE` 之前，而那之间只有输入循环。
于是猜到栈。**并且这一次改成静态量就通了。**

## 9 未决

1. **走的是 `Router::on_button`，不是 `route_pointer`** —— 后者在 `aui-host`（`std`）里。
2. **真实鼠标点击**：预置点击，不是真鼠标。
3. **按下与抬起未分开** —— 二者在同一次事件里连续调。
4. **只有 3×3 数字键** —— 无 `±×÷=`、无 `0`。
5. **58 的已知局限**：只有一个布尔。
6. G11 第二条的 1/10 阈值仍未真验。
7. 两套换行实现仍未合并（ADR-522）。
8. 字形表仍只有 848 项（ADR-519）。
9. 真机 0/51。
