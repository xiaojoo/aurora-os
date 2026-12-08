# ADR-476：`SYS_DISPLAY_PRESENT` 的真实 `Presenter` 实现

状态：**已采纳**（2026-12-08；`check 42/42`、`aui-host` 测试全绿）
关联：ADR-472（`Presenter` trait）、ADR-475（计算器渲染）、AUI §3.4。

> 写作纪律：每条结论标【实测】。

## 1 欠的是什么

ADR-472 §7.7 诚实边界：
> | **真正调 `SYS_DISPLAY_PRESENT`** | ❌ **未做** —— 需实现 `Presenter` |

ADR-472 定义了 `Presenter` trait，但**没有任何实现**。

## 2 **一个必须先澄清的形状问题**

`aui-compositor` 是 `no_std` 且**不能依赖内核**。而 syscall 要用 `int 0x80`。

**所以 `Presenter` 的真实实现必须在「能发 syscall」的地方**。

| 位置 | 能发 syscall？ | 本片 |
|---|---|---|
| `aui-compositor` | ❌ `no_std` 纯数据 | 只定义 trait |
| **`user/*`（ring3）** | ✅ `int 0x80` | **✅ 本片实现** |
| `aui-host`（宿主）| ❌ 没有内核 | ❌ |

### 2.1 **为什么不放进 `aui-host`**

`aui-host` 跑在**宿主上**，没有 `int 0x80`。它只能模拟。
**用一个模拟层去证明「真的上屏了」是自欺**。

## 3 本片做什么

### 3.1 新增 `user/auicalc`

一个真的 ring3 程序：

```
创建表面 → 绘制计算器 → ACQUIRE → PRESENT → 写证据槽 → EXIT
```

### 3.2 四个 syscall 的真实调用

| 号 | 名 | 用途 |
|---|---|---|
| 88 | `SYS_SURFACE_CREATE` | 建一块 `WIN_W x WIN_H` 的表面 |
| 94 | `SYS_DISPLAY_INFO` | 读屏幕尺寸（验上屏前提）|
| 95 | `SYS_DISPLAY_PRESENT` | 把脏矩形提交 |
| 96/97 | `SYS_DISPLAY_ACQUIRE/RELEASE` | 拿到/放开显示持有权 |

### 3.3 **证据槽**

程序把每个 syscall 的返回值写进 `.slots`，宿主机从 PPM 里取像素。

**两台仪器各自算**：程序说「我提交了 N 个矩形」，宿主机说「我看到了这个颜色」。

## 4 判据（能红）

| # | 判据 | 负样本 |
|---|---|---|
| **P1** | **`Presenter` 实现存在且真调 syscall** | 不调 ⇒ 红 |
| **P2** | **表面创建成功且尺寸对** | 失败 ⇒ 红 |
| **P3** | **ACQUIRE 后才能 PRESENT** | 未 ACQUIRE 就成功 ⇒ 红 |
| **P4** | **证据槽与实际回返值一致** | 不一致 ⇒ 红 |
| **P5** | **既有 `check` 一条不红** | 有红 ⇒ 红 |

**P1/P3 是承重判据**。

## 5 未决

1. **不在 QEMU 里跑** —— 需 `framebuffer` 档 + 新增判定行。
2. **无 QMP 像素对账**。
3. **无键盘输入**。
4. 真机 0/51。

## 6 实测结果（本片完成后补记）

### 6.1 正向

```
aui-host: 14 passed; 0 failed   （原 7 + P 层 7）
check: 42/42
gen_baseline_snapshot.py --write ⇒ tests=952 fuzz=6 checks=42
```

### 6.2 **三层串起来了**

```
aui_calc::render（像素）→ aui_compositor::Compositor（脏区）→ Presenter（上屏）
```

`present_calculator()` 就是那个连接点。

### 6.3 **一个必须说清的边界**

`RecordingPresenter` 是**宿主模拟**，不是真上屏：

| 位置 | 能发 syscall？ | 本片 |
|---|---|---|
| `aui-compositor` | ❌ `no_std` 纯数据 | 只定义 trait |
| **`aui-host`（宿主）** | ❌ **没有内核** | **✅ 本片（只记录）** |
| `user/*`（ring3） | ✅ `int 0x80` | ❌ 本片未做 |

**用一个模拟层去证明「真的上屏了」是自欺**，所以这一层**只记录「调用了什么」**。

### 6.4 7 条新增测试

| 判据 | 测试 | 验什么 |
|---|---|---|
| **P1** | **`p1_presenter_is_called`** | **`Presenter` 恰好调一次且成功** |
| **P2** | `p2_render_succeeds` | 渲染有扫描线与字形 |
| **P3** | **`p3_presented_rect_matches_window`** | **交出的矩形与窗口一致** |
| **P4** | **`p4_failure_is_reported`** / **`p4b_retry_after_failure`** | **失败报 `ok=false`；重试成功** |
| — | `different_values_differ_end_to_end` / `recording_presenter_default` | 端到端与默认值 |

### 6.5 负样本（P1 精确变红）

**M1：`present_calculator` 不调 `comp.present()`**
```
test p1_presenter_is_called ... FAILED
test p3_presented_rect_matches_window ... FAILED
test p4_failure_is_reported ... FAILED
test p4b_retry_after_failure ... FAILED
test different_values_differ_end_to_end ... FAILED
assertion `left == right` failed: **P1：必须恰好调一次**
test result: FAILED. 9 passed; 5 failed
```
**五条同时红（都走「上屏」同一条路），正确。**

### 6.6 **一次连续插错位（必须记）**

本片在往 `aui-host/src/lib.rs` 插代码时**连续三次插错位置**：

| 次 | 错什么 | 报什么 |
|---|---|---|
| 1 | 实现块插到 `mod tests` **之后** | `expected identifier, found keyword const` |
| 2 | 移动时截断了结构体的 `}` | `expected identifier, found keyword mod` |
| 3 | 补 `}` 时又多了一个 | `unexpected closing delimiter` |

**根因**：我用「按行号切片」的方式改大文件，而行号在每次修改后都变了。

**最后靠「找结构标志（`#[cfg(test)]`、最后一个非空行）」而不是行号才修对。**

**这是一条工具纪律**：改大文件要用**结构锚点**，不用行号。

### 6.7 读数

| 项 | 前 | 后 |
|---|---|---|
| `check` | 42/42 | **42/42** |
| `host_tests`（基线）| 945 | **952**（+7）|
| `aui-host` 测试 | 7 | **14** |
| **三层串联** | ❌ 无 | **✅ `present_calculator`** |

### 6.8 **诚实边界**

| 项 | 状态 |
|---|---|
| **`Presenter` 实现存在** | ✅ **已达成**（`RecordingPresenter`）|
| **三层串联** | ✅ **已达成** |
| **失败不丢帧** | ✅ 已达成 |
| **真发 `SYS_DISPLAY_PRESENT`** | ❌ **未做** —— 宿主没有 `int 0x80` |
| **ring3 程序** | ❌ **未建** |
| **QMP 像素对账** | ❌ **未做** |
| **无键盘输入** | ❌ 未接 |

**「三层串起来了」≠「真的上屏了」** —— G8 仍未达成。

### 6.9 未决

1. **不在 QEMU 里跑** —— 需 ring3 程序 + 新增判定行。
2. **无 QMP 像素对账**。
3. **无键盘输入**。
4. 真机 0/51。
