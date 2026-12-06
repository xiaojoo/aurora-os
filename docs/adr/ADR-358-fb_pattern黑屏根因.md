# ADR-358：`t_fb_pattern` 的宿主机对账为什么永远黑屏 —— OVMF GOP 缓冲 ≠ QEMU vga.vram

> **⚠ 本文已被 ADR-364 推翻。** 2026-12-06 复测发现：
>
> 1. **地址其实一致** —— `-vga std` 下 `vga.vram` 就在 `0x80000000`（QMP `info mtree` / `info pci` 双证），
>    与 Limine 报的同一块。本文测到的 `0xfd000000` 是**没加 `-vga std`** 的默认设备。
> 2. **全黑的真因是截屏时机** —— `qmp_inject_and_shoot` 固定 2.5 秒截屏，而 `t_fb_pattern` 要跑到约 10 秒。
> 3. 按图案就绪锚点截屏后，宿主机拍到 上左黑 / 下左红 / 下中绿 / 下右蓝，`check_fb_pattern BAD: NONE`。
>
> **保留本文的用途**：它是「一个能解释现象、但没被独立验证的假设」如何被写进 ADR 的样本。
> 缺的那一步是：验证两个读数是在同一次实验条件下测的——它们不是。


状态：**已取代**（被 ADR-364 推翻；原为已采纳，2026-12-06） —— 本文的地址不同结论是错的，
真正原因是**截屏时机**（固定 2.5 秒 vs 内核约 10 秒才画完）。
实测：`-vga std` 下 `vga.vram` 就在 `0x80000000`，与 Limine 报的**同一块**；
按锚点截屏后 `check_fb_pattern BAD: NONE`。**保留本文作为错误记录的样本。**
关联：ADR-088（取样变体）、ADR-170（显示/输入第二台仪器）、ADR-344 补记 2/3（同一类"只修被点名那处"）；
`kernel/src/ktests/display/mod.rs`、`kernel/src/display/frame.rs`、`boot/limine.conf`、`tools/aurora.py`。

> 写作纪律：每条结论标【实测】并给读数。本文的结论是**"这是环境限制，不是内核 bug"**——
> 但在到达那个结论之前，我先把三个真实缺陷修掉了（下面 §3）。

## 1 症状

`--features framebuffer` 档：`ktests` 全绿（`采样=4 全对=true`），但宿主机
`check_fb_pattern` 从 QMP `screendump` 拍到的 1280x800 PPM **一个非黑像素都没有**
（1024000 个全 0）。

而判定表那一行 `fb_verdict = fbv if fbv != "PASS" else ("PASS" if not fb_bad else "CONTENT-MISMATCH")`
——`fbv` 是 QEMU 退出码判定的结果，**内核侧 PASS 就短路了**，宿主机对账的失败被吃掉了。
所以这一行长期显示 PASS 而实际内容全黑。

## 2 证据链（按排除顺序）

### 2.1 不是"擦黑擦掉了证人"

`t_fb_pattern` 的擦黑段落**注释写着"只在这一档擦"**，但代码是**无条件**的：

```rust
let mut clear_bad = 0usize;
if let Err(e) = f.fill(0x00_00_00) { ... }   // 没有 cfg
```

**注释与代码不符，而注释读起来是对的，所以三次修补都没人回头看它。**
已修：`must_erase` 按 `fbcon-live` 门控。

### 2.2 不是"离屏隔离判据判错了"

同一条用例还无条件要求"画之前与画之后的显存指纹一致"（`isolated`），
而 `framebuffer` 档的图案**本来就该留在显存里**——它是宿主机的被测物。
在那一档要求"不碰显存"，等于要求证人把自己的证词擦掉。已修：`isolated_required` 按档门控。

### 2.3 不是"像素偏移算错了"

`put`/`get`/`read_vram` 都写 `x * 4`。日志里 `bpp=3` 曾让我以为这是 bug
（24bpp 时每像素 3 字节），**但那个 `bpp=3` 是日志标签写错了**：

```rust
crate::log_info!("fb: 几何 宽={} 高={} 步长={} bpp={}", w, h, pitch, f.masks().len());
//                                                          ^^^^^^^^^^^^^^ 掩码数量，不是 bpp
```

真实 bpp 是 32（`pitch=5120 = 1280*4` 印证）。**我据此改了偏移公式，改完等价、无效果**——
改对了形状、诊断了错方向。偏移公式仍按 `bpp/8` 写（对 16/24/32 都对），但**它不是这次的原因**。

### 2.4 不是"映射没生效"

加了一条诊断，同坐标同时用 `get()`（走 Frame 的 region）与 `read_vram()`（绕过 back buffer）：

```text
fb: 诊断 上左黑 (213,200) get=Some(0)        read_vram=Some(0)        一致=true
fb: 诊断 下左红 (213,600) get=Some(16711680) read_vram=Some(16711680) 一致=true
fb: 诊断 下中绿 (640,600) get=Some(65280)    read_vram=Some(65280)    一致=true
fb: 诊断 下右蓝 (1067,600) get=Some(255)     read_vram=Some(255)      一致=true
```

**内核真的把图案写进了它映射的那块物理内存，而且读得回来。** 映射没问题。

### 2.5 真相：两个不同的物理地址

内核日志【实测，`run-21983`】：

```text
frame: 地址 memmap基址=0x80000000 长度=0x3e8000 limine=0xffff800080000000
```

QEMU 侧【实测，QMP `info mtree`】：

```text
00000000fd000000-00000000fdffffff (prio 1, ram): vga.vram
```

`0x80000000` ≠ `0xfd000000`。**内核往 GOP 缓冲写，QEMU 从 VGA 设备的 vram 显示。**

四个 VGA 模型的 vram 地址全部实测（都远离 `0x80000000`）：

| `-vga` | vram 区间 |
|---|---|
| `std`（默认） | `0xfd000000`–`0xfdffffff` |
| `cirrus` | `0xfc000000`–`0xfc3fffff` |
| `qxl` | `0xf4000000`–`0xf7ffffff` |
| `virtio-vga` | `0xfe000000`–`0xfe7fffff` |

## 3 本轮实际修掉的三个缺陷

| # | 缺陷 | 修法 |
|---|---|---|
| 1 | 擦黑无条件执行，与注释矛盾 | `must_erase` 按 `fbcon-live` 门控 |
| 2 | 离屏隔离判据套到取样档 | `isolated_required` 按档门控 |
| 3 | `vram_is_clean` 在取样档必红 | 取样档 `vram_ok = true`（"显存里是什么"交给宿主机判） |

外加：`boot/limine.conf` 显式写 `resolution: 1280x800x32`（原来是自动挑，几何不确定）。

修完 `ktests: total=151 passed=151 failed=0`、`判定=PASS`【实测 `run-21980`/`21982`】。

## 4 仍未解决的（如实写）

**宿主机 `screendump` 拍到的仍然是全黑。** 修完上面三条只是让内核侧不再假红，
**没有**让第二台仪器真的看到图案。原因是 §2.5 的地址不一致，而那是 OVMF GOP 的行为：
GOP 在 guest RAM 里分配一块软件缓冲（`0x80000000`），QEMU 的 `screendump` 读的是 VGA 设备的 vram
（`0xfd000000`）。**两者在 OVMF 下天生不是同一块内存。**

要让第二台仪器真的工作，有三条路（都**未验证**）：

1. **让 QEMU 把 GOP 输出直连 vram**：查 QEMU/OVMF 是否有这种配置。
   我没找到可靠选项，且这属于改环境不是改代码。
2. **不用 OVMF，改 legacy BIOS**：Limine 走 VBE，帧缓冲会落在 VGA vram 里，
   `screendump` 就能拍到。代价是丢掉 UEFI 路径的既有验证（那份验证是别的东西的判据）。
3. **换第二台仪器**：不从 QEMU 截屏，改从**内核侧导出**显存快照（例如把 24x24 网格
   指纹写进串口，宿主机按独立算的几何对账）。这条能绕过地址问题，但"内核自报"的
   独立性弱于"宿主机拍屏"——**这是降级，必须明说**。

## 5 一条元教训

这一片最贵的不是代码，是**判据被短路**：

```python
fb_verdict = fbv if fbv != "PASS" else ("PASS" if not fb_bad else "CONTENT-MISMATCH")
```

内核侧 PASS 时，宿主机对账的失败**根本不会让这一行变红**——它只是打印出来。
所以"内容全黑"这件事藏了很久，而每次看判定表都是 PASS。

**规则：第二台仪器的结论必须能独立让判定行变红，不能被第一台仪器的 PASS 短路。**
这一条已记进 BACKLOG，本轮**没有**改那行代码（改它会让整条判定表的语义变化，需要单独裁决）。

## 5.1 顺带修掉的第四个缺陷：档位判断没展开特性闭包

`tools/aurora.py` 里注入按键的判据是：

```python
_need_inject = bool({"ps2-kbd", "framebuffer"} & set(features))
```

而 `fbcon-live = ["framebuffer", "ps2-kbd"]`。只传 `["fbcon-live"]` 时 `set(features)` 里
**没有** `ps2-kbd` ⇒ 判 false ⇒ 不注入 ⇒ `t_kbd_inject` 窗口内收不到按键 ⇒ 那一档必红
【实测 `run-21984`】。已改用 `feature_closure(features)`。

**这是"档位判断用原始名字、编译判断用闭包"的分叉**：两边看到的是两套特性。

## 5.2 `t_kbd_inject` 是既有失败（与本轮无关）

修完闭包后 `fbcon-live` 仍红，于是去验基线：**`ps2-kbd` 档单跑也是红的**
【实测 `run-21986`：`kbd: 判据不成立 窗口内没收到按键 stats (0,1,0,...) -> (0,1,0,...)`，
`ktests: total=101 passed=100 failed=1`】。

所以 `t_kbd_inject` 是**既有失败**，QMP 注入的按键没有被内核收到（`派发=1 入环=0`）。
本轮**没有**修它（超出 `t_fb_pattern` 的范围），但它现在被单独点名了。

## 6 未决

1. 上面三条路选哪条，需要使用者裁决。**在选定之前，显示域的"第二台仪器"是失效的。**
2. 判定表那一行的短路（§5）要不要改，需要裁决——它影响 119 行里所有"双仪器"行的语义。
3. 真机 0/51。
