# ADR-458：HDA A-2 —— MMIO 映射与寄存器读数（**含一个未解冲突**）

状态：**已采纳**（2026-12-08；`check 41/41`、默认档 161/161；**`hda` 档有 1 条既有用例失败**）
关联：ADR-457（A-1 认领）、ADR-163（A-2）、ADR-044（棘轮）。

> 写作纪律：每条结论标【实测】。

## 1 本片做什么

**A-2 的第一半：把 MMIO 映射起来，读三个寄存器。**

| 寄存器 | 偏移 | 宽度 |
|---|---|---|
| `GCAP` | 0x00 | 16 |
| `GCTL` | 0x08 | 32 |
| `STATESTS` | 0x0E | 16 |

**本片不做 Codec 解析**（那需要 CORB/RIRB，是 A-2 后半）。

## 2 **正向：三个判据全绿**

```
hda-a2: GCAP=0x4401 GCTL=0x1 STATESTS=0x1 CRST=true
hda-a1: A1-1=true A1-2=true A1-3=true ⇒ true
```

| # | 判据 | 实测 |
|---|---|---|
| **A2-1** | **`GCAP.OSS`或`ISS` 至少一个为 1** | ✅ `GCAP=0x4401` |
| **A2-2** | **`GCTL.CRST` 为 1** | ✅ `GCTL=0x1` |
| **A2-3** | **`STATESTS` codec 位非空** | ✅ `STATESTS=0x1` |

**A1-2/A1-3 从「未验证」变「已验证」。**

## 3 **两个实测发现**

### 3.1 不复位时 `GCTL=0x0`、`CRST=false`

第一版只读不写：`GCAP=0x4401 GCTL=0x0 STATESTS=0x0`。

**所以本片加了复位序列**（HDA 规范 §3.3.1：置 `CRST=0`，再置 `CRST=1`）。

### 3.2 **`hda-duplex` 后端是必需的**

只挂 `ich9-intel-hda` 时 `STATESTS=0x0`（没有 codec）。
挂上 `hda-duplex` 后 `STATESTS=0x1`。

**这是真实的硬件形状：控制器本身不含 codec，必须有一个 codec 后端。**

## 4 **负样本：没变红（必须如实记）**

去掉整个复位序列：
```
hda-a2: GCAP=0x4401 GCTL=0x0 STATESTS=0x1 CRST=false
hda-a1: A1-1=true A1-2=true A1-3=true ⇒ true
判定=PASS  ktests: total=162 passed=162
```

**`CRST=false` 但 `STATESTS=0x1` 仍然读到 codec ⇒ 判据全绿。**

**说明：QEMU 的 codec 无需复位就能枚举，复位序列只让 `CRST` 读到 1。**

| 项 | 状态 |
|---|---|
| 复位序列的**代码正确性** | ✅ 符合 HDA 规范 |
| 复位序列的**必要性** | ⚠️ **未被负样本证明**（QEMU 容忍）|

**与 ADR-455 同一条纪律**：负样本没变红就如实记，不装作它有效。

## 5 **一个未解冲突（必须写清）**

`handles,hda` 档下 **`t_l0_l1_mlp` 必失败**（可复现，非偶发）：
```
[fatal] mlprobe: A 槽读不到（base=0x1000e2000）
[FAIL] t_l0_l1_mlp -> failed
ktests: total=162 passed=161 failed=1
```

**根因**：`mlprobe` 的 `.slots` 段读不到 —— `base=0x1000e2000` 处的页表链没走完。

**推断**：`hda` 特性多了一个 PCI 设备，**改变了内存布局**，
而 `mlprobe` 的载入地址假设了旧布局。**本片未验证这个推断。**

**这是两个特性的冲突，不是本片的回归** —— 默认档 161/161 全绿。

**但它意味着 `handles,hda` 目前不是一个可用的验证环境**。

## 6 读数

| 项 | 前 | 后 |
|---|---|---|
| `check` | 41/41 | **41/41** |
| `ktests`（`handles`）| 161/161 | **161/161** |
| `ktests`（`handles,hda`）| 162/162 | **161/162**（`t_l0_l1_mlp` 失败）|
| HDA 寄存器 | ❌ 未读 | **✅ `GCAP=0x4401 GCTL=0x1 STATESTS=0x1`** |

## 7 未决

1. **`t_l0_l1_mlp` 在 `hda` 档下失败** —— 未解，推断是内存布局变化。
2. **复位序列的必要性** —— 负样本未变红（QEMU 容忍）。
3. **Codec 解析** —— 需 CORB/RIRB，A-2 后半。
4. 真机 0/51。

## 8 收尾实测（本片完成后补记）

### 8.1 `check` 与默认档

```
check: 41/41
ktests（handles）: 161/161
```

### 8.2 **一个量具坑（必须记）**

第一次跑 `check` 报 `check-module-interfaces` 红：
```
public_api 漏登记：mod::task_wait_health（被 network/ndp 在产品路径上引用）
```

**但 `kernel/src/network/ndp.rs` 里根本没有 `task_wait_health` 的引用**，
而 `task_wait_health` 在 HEAD 里就存在（既有代码）。

**真正原因**：`kernel/fixtures/*.elf` 被构建改动了（十个 ELF），
而那些夹具是 `check-module-interfaces` 的输入之一。
**`git checkout -- kernel/fixtures/` 后 `41/41` 绿。**

**这是 ADR-450 第四条纪律的又一个实例**：
门禁报的「漏登记」是假的，**真相是夹具被改了**。

### 8.3 读数总表

| 项 | 前 | 后 |
|---|---|---|
| `check` | 41/41 | **41/41** |
| `ktests`（`handles`）| 161/161 | **161/161** |
| `ktests`（`handles,hda`）| 162/162 | **161/162**（`t_l0_l1_mlp`）|
| HDA 寄存器 | ❌ 未读 | **✅ `GCAP=0x4401 GCTL=0x1 STATESTS=0x1`** |

## 9 **ADR-459 对本节 §719d 的更正**

本节 §719d 断言「`handles,hda` 档下 `t_l0_l1_mlp` **必失败**」，
并推断「`hda` 多了 PCI 设备改了内存布局」。

**两条都错**（ADR-459 实测）：

| 运行 | 档位 | 结果 |
|---|---|---|
| `run-22343/22344/22345` | **hda** | **ok** |
| `run-22346/22348` | hda | fail |
| `run-22347` | 默认 | ok |

**hda 档三次通过、两次失败 ⇒ 偶发，不是必失败。**
**且失败与通过的 `base=0x1000e2000` 完全相同 ⇒ 内存布局没变。**

**真根因**：`sched/mod.rs:796` 的回收器会收掉 `Done` 任务并 `release_owned`，
而 A 先跑完、先变 `Done`，在等 B 的窗口里被收掉 ⇒ `.slots` 段已解映射。

**修复未成功**（两次尝试都已回退）。详见 ADR-459。
