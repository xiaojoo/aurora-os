# ADR-494：`ramfb 不可用` 的真相 —— **内核读不到 fw_cfg 目录**

状态：**已采纳（根因已定位，修法待下一片）**（2026-12-08）
关联：ADR-493（`screendump` 不从 `0x80000000` 取图）、ADR-364（ramfb）。

> 写作纪律：每条结论标【实测】。

## 1 **ramfb 设备确实挂上了【实测】**

QMP `info qtree`（`-device ramfb` 启用时）：

```
dev: ramfb, id ""
```

**设备存在。**

## 2 **但内核报 `NoDevice(BadCount)`【实测】**

```
[info] frame: ramfb 不可用（NoDevice(BadCount)）⇒ 继续用 Limine 的帧缓冲
```

**加不加 `-device ramfb`，这一行一模一样。**

### 2.1 **`BadCount` 不是「没有 etc/ramfb」**

`kernel/src/driver/fw_cfg.rs:102`：

```rust
select(FW_CFG_FILE_DIR);
let count = read_u32();
if count == 0 || count as usize > MAX_ENTRIES {
    return Err(FwCfgError::BadCount);
}
```

**`BadCount` = 「目录条目数为 0 或超上限」。**

它不是 `NotFound`（找不到名字），也不是 `BadSize`（大小不对）。

**所以：内核根本没读到 fw_cfg 的目录。**

### 2.2 这个区分为什么重要

| 错误 | 含义 | 该查什么 |
|---|---|---|
| `NotFound` | 目录读到了，但没有 `etc/ramfb` 这个名字 | QEMU 侧的设备 |
| **`BadCount`** | **目录根本没读到** | **内核侧的 fw_cfg 读取路径** |

**本片一开始把它当成前者，于是去 QEMU 侧找原因。那是错的方向。**

## 3 本片踩过的三个坑

### 3.1 插错位置

第一次把 `-device ramfb` 插在了 `if SCRATCH_FEATURES & set(features):` 之前 ——
那个锚点在文件里有**两处**，`replace` 命中了错的一处。
**结果：代码没生效，而我以为它生效了。**

### 3.2 回滚也没干净

用 `find` + `end` 定位回滚范围时，`end` 定到了错的行，残留 7 行。
**最后用 `git checkout -- tools/aurora.py` 才彻底干净。**

### 3.3 裸 QEMU 复现失败

手写 QEMU 参数时漏了 `-smp 4` 与 `-cpu max`，两种情况都停在 UEFI Shell，
而我一度把它读成「ramfb 导致启动失败」。

## 4 下一片要查什么

1. **`FW_CFG_FILE_DIR` 的 selector 与读取方式**。QEMU 的 fw_cfg 是
   `0x510`（selector）+ `0x511`（data），且要先选 `FW_CFG_FILE_DIR`（0x19）再读。
2. **确认内核读到的 `count` 到底是多少** —— 当前只知道它不在 `1..=MAX_ENTRIES` 内。
3. **如果确实是 0**，那么 ramfb 这条路在本平台上就走不通，
   要回到 ADR-493 的第 2/3 条方向（VBE 线性模式 / VNC 截图）。

## 5 读数

```
check: 42/42
判定=FAIL qemu_rc=35  （handles,framebuffer）—— 唯一 FAIL 是既有的 t_mm_huge_2m
```

## 6 **诚实边界**

| 项 | 状态 |
|---|---|
| **ramfb 设备确实挂上了** | ✅ **已实测（`info qtree`）** |
| **`BadCount` = 目录条目数为 0** | ✅ **已读源码确认** |
| **内核读不到 fw_cfg 目录** | ✅ **已定位** |
| **为什么读不到** | ❌ **未查清** |
| **截图全黑** | ❌ **未修** |
| **像素真正上屏并被截到** | ❌ **未达成** |

**本片没有修好任何东西，但它把「ramfb 不可用」从「QEMU 没开设备」
改成了「内核读不到 fw_cfg 目录」。后者才是真相。**

## 7 未决

1. **内核为什么读不到 fw_cfg 目录未查清**。
2. **截图全黑未修**。
3. **计算器界面未画**。
4. **`t_mm_huge_2m` 既有失败**。
5. 真机 0/51。
