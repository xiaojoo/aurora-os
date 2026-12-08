# ADR-495：**fw_cfg 目录是大端** —— `ramfb 不可用` 的真因

状态：**已采纳**（2026-12-08；`check 42/42`、**G8 全部判据通过**）
关联：ADR-494（内核读不到 fw_cfg 目录）、ADR-364（ramfb）。

> 写作纪律：每条结论标【实测】。

## 1 **一个字节序错误**

ADR-494 定位到：内核读不到 fw_cfg 目录（`BadCount`）。

本片加了一个探针把 `count` 打出来：

```
[info] fw_cfg: FILE_DIR count=234881024 max=256
```

**`234881024` = `0x0E000000`。**

**而 QEMU 实际只有 14 个条目 —— `0x0000000E`。**

**两者恰好字节倒序 ⇒ 字段是大端，而 `read_u32` 按小端组装。**

### 1.1 修法

```rust
let count = read_u32().swap_bytes();
```

同理 entry 内的 `size`（u32）与 `select`（u16）也要 swap。

### 1.2 修前 / 修后

| | 错误 | 含义 |
|---|---|---|
| 修前 | `NoDevice(BadCount)` | 目录条目数荒谬（实为 `0x0E000000`）|
| **修后** | **`NoDevice(NotFound)`** | **目录读到了（14 条），只是没有 `etc/ramfb`** |

**从 `BadCount` 变成 `NotFound` 是进步 —— 它证明目录读取修对了。**

## 2 **但加上 ramfb 仍然 NOBOOT**

既然 `NotFound` 说明只差设备，本片把 `-device ramfb` 加进了 `aurora.py`。实测：

```
判定=NOBOOT qemu_rc=-1 用时=200.0s
```

`build/run-22552.log` 只有 **3098 字节**，末尾是 `Limine: Loading...`。

**内核根本没启动 —— 卡在 Limine。** 这与 ADR-491 实测到的形状一致。

**所以 `ramfb` 这条路在本平台上仍然走不通，但原因已不在 fw_cfg 了。**

## 3 **一个被门禁抓住的超额**

本片一度在 `select()` 里加了一次 `hw::inw(FW_CFG_SELECTOR)` 作为 IO 屏障。

`check-module-interfaces` 当场报红：

```
环内边 driver->pci 站点数 36 > 登记 35（ADR-044 棘轮：环内引用只许减不许增）
```

**那个屏障本来就没起作用（加了之后 `count` 仍然是 0），已撤。**
门禁在这里起了它该起的作用：拦住一个无效且破坏棘轮的改动。

## 4 **一个重复踩了四次的坑**

`git checkout -- kernel/fixtures/` 把 `auicalc.elf` **回滚成上一个提交的版本**，
而源码已经改过 ⇒ fixture（34688）与构建产物（33608）不一致 ⇒ **`W3=false`**。

**这个坑本会话已经踩过四次。**
每次都是：回滚了 fixtures 目录 ⇒ fixture 变旧 ⇒ 判据变红 ⇒ 我以为代码坏了。

**规矩**：`git checkout -- kernel/fixtures/` **之后必须重建 fixture 并触发内核重编译**
（`(Get-Item 'kernel/src/ktests/common.rs').LastWriteTime = Get-Date`），否则 `include_bytes!` 不会重读。

## 5 读数

```
check: 42/42
判定=FAIL qemu_rc=35  （handles,framebuffer）—— 唯一 FAIL 是既有的 t_mm_huge_2m
判定=PASS qemu_rc=33  （handles）
auicalc: info_ret=32 screen=1280x800 surface=1310720 early=-4 acq=0 present=16384
          va=0x100106000 pxA=0xff00ff00 pxB=0xffff0000 prog=35 done=0x1
auicalc: V1=true V2=true V3=true V4=true W1=true W2=true W3=true ⇒ true
```

## 6 **诚实边界**

| 项 | 状态 |
|---|---|
| **fw_cfg 目录是大端** | ✅ **已实测（`count=0x0E000000` ⇒ 14）** |
| **目录读取已修** | ✅ **错误从 `BadCount` 变成 `NotFound`** |
| **G8 七条判据** | ✅ **全部通过** |
| **`check`** | ✅ **42/42** |
| **加 ramfb 后 Limine 卡住** | ❌ **未解决** |
| **截图全黑** | ❌ **未修** |
| **像素真正上屏并被截到** | ❌ **未达成** |

**fw_cfg 修好了，但 ramfb 这条路还是堵的。两件事要分开记。**

## 7 未决

1. **加 ramfb 后 Limine 卡住的机制未查清** —— 下一片主线。
2. **截图全黑未修**。
3. **计算器界面未画**。
4. **`t_mm_huge_2m` 既有失败**。
5. 真机 0/51。
