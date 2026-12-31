# ADR-910：桌面共用显示输出，宿主按设备回执推进交互

状态：已起草（2026-12-30，G5/G6，关联 ADR-364、497、799、810）

## 背景与决策

当前工作树在启动 CPU 上由 `display::output::start` 选择持久的 VirtIO 扫描输出或帧缓冲。
鼠标和桌面共用选定的几何。显示层独占扫描资源，借出期间并发请求立即失败，
设备操作在释放锁后完成。桌面和用户态提交都通过 `Frame` 的矩形损伤集合输出，
保留持有者、句柄和整批预检。光标队列失效时尝试隐藏硬件指针并补绘软件指针。
本次沿用上述接口、内核串口和系统调用约定，在宿主侧补充验收。

同一内核的 TCG 实测 `run-007/008` 中，QMP 已确认左键和拖动命令，
但在前四个移动包被读完之前没有左键按下包。直到松开时，PS/2 才以
`bs 0x8` 发出累计的 48 px 位移。固定延时无法保证桌面或设备已处理输入。

## 证据与边界

只在显式选择显卡的常驻桌面验证中开 QEMU trace。每次输入只看本次指令发出前
划定边界之后的完整事件。PS/2 设备读数用于控制排队，硬件光标档还需观察对应的
光标队列坐标。标题栏按下不保证重画，拖动到达还要用同一显示头的截图验证新旧位置。
标准 VGA 走软件光标，仍要求实际窗口变化。每轮有总时限，证据缺失时判失败。
QEMU 的设备事件不能证明物理显示时序。回滚可单独撤销宿主取证变更，保留内核接口。

## G6 光标分配失败的对照实验

只给 `run --features desktop-ui,virtio-gpu --gpu virtio-vga` 增加可选的
`--gpu-cursor-oom`。QEMU 的 `max_hostmem` 设为 4,100,000 字节，容得下
1280×800×4 的 4,096,000 字节扫描资源，余下 4,000 字节不足以创建 64×64×4
的光标。三组实验共用内核，限额只作用于宿主 QEMU。

- 故障档仍须选择 VirtIO 输出。串口在桌面启动和 ready 之间只允许一次指定的
  `Queue(Protocol(ResponseError(OutOfMemory)))`，隐藏失败、提交失败或其他 GPU 错误均失败。
- 在首次输入前检查扫描图的中心箭头。故障档须看到软件箭头，硬件档须看不到。
  故障档还要在越界移动后分别看到左上角和右下角的箭头，中心和另一角不能残留完整箭头。
  独立检查右键菜单和 Esc、文件窗口上移 48 像素、启动器、计算器、设置和任务监视器。
- QEMU 退出后检查完整 trace。须依次看到资源 2 的 64×64 创建请求、资源 0 的隐藏指令和
  资源 1 的后续传输。创建请求后拒绝重建、绑定或上传光标资源，拒绝额外光标指令。
  `manifest.json` 记录截图和输入，最终判定还取决于完整串口、trace、quit 应答和进程退出码。
- 普通档继续要求光标资源绑定、上传、初始位置和移动回执。仅手动限制显存时必须判失败。

在独立构建目录中逐条执行。第二条是负样本，预期命令退出 1 并报告 `CONTENT-MISMATCH`。

```bash
export PYTHONIOENCODING=utf-8 PYTHONUTF8=1
desktop=(python3 tools/aurora.py run --features desktop-ui,virtio-gpu --gpu virtio-vga --accel kvm --timeout 240)
"${desktop[@]}" --gpu-cursor-oom
AURORA_QEMU_EXTRA='-global virtio-vga.max_hostmem=4100000' "${desktop[@]}"
"${desktop[@]}"
```

本实验覆盖启动时分配失败。运行中光标队列超时、设备复位、整屏无残影及物理显示时序需另行验证。

## G6 纯指针移动的零重传检查

只在硬件光标档显式加 `--gpu-cursor-motion`，与 `--gpu-cursor-oom` 互斥。
在首次右键前验证 1280×800 默认桌面，随后返回中心并继续原有交互检查。

```bash
export PYTHONIOENCODING=utf-8 PYTHONUTF8=1
for gpu in virtio-vga virtio-gpu-pci; do
    python3 tools/aurora.py run --features desktop-ui,virtio-gpu --gpu "$gpu" \
        --accel kvm --timeout 240 --gpu-cursor-motion || break
done
```

1. 先停在 (640,24)，排除离开原控件引起的悬停重绘。只接收停车后的新事件。
   等到任务栏和两块小组件的三对资源 1 传输与刷新，依次为
   `1280×36@(0,764)`、`262×128@(1000,16)`、`262×168@(1000,154)`。
   这一步同时验证两种 trace 都已生效。缺少完整周期时超时判失败。
2. 从最后一条刷新之后连续读取同一份 trace。保持 y=24，x 依次为
   736、832、736、640。每步等待独立的 PS/2 包读完和资源 2 的 `MOVE_CURSOR` 坐标回执。
3. 内核先同步指针，再调用 `present_checked`。多移动到 (608,24)，等到下一拍的
   MOVE 才结束计数，覆盖第四步的提交和 QMP 指令间隙。不计结束标记对应的后续提交。
4. 要求四个坐标严格按序、零 `TRANSFER_TO_HOST_2D`、零 `RESOURCE_FLUSH`，
   也拒绝形状重传、重复移动和缺失的结束标记。成功的 `manifest.json` 在
   `pure_motion` 中记录起点、四步、结束标记和计数。仍须核对最终命令退出码。

若区间跨过下一次时钟更新，原样计入全部传输并判失败。仅凭这次失败不能归因于指针。
普通交互档不受此性能条件约束。若默认桌面布局或刷新矩形改变，先用真实 trace 重新核对校准序列。
本项只测设备侧 2D 传输与刷新，不测 CPU 绘制开销、垂直同步或物理显示时延。

## G6 静止区间与周期刷新的独立测量

`--gpu-idle` 只适用于下列两个硬件光标桌面，与两项光标探针互斥。各档在同一隔离副本中串行运行。

```bash
export PYTHONIOENCODING=utf-8 PYTHONUTF8=1
for gpu in virtio-vga virtio-gpu-pci; do
    python3 -Bu tools/aurora.py run --features desktop-ui,virtio-gpu --gpu "$gpu" \
        --accel kvm --timeout 240 --gpu-idle || exit 1
done
python3 -Bu tools/aurora.py run --features desktop-ui,virtio-gpu --gpu virtio-vga \
    --accel tcg --timeout 300 --gpu-idle
```

1. 首次右键之前，确认默认文件窗口和硬件指针。移到空白处 (640,24)，
   从停车前的文件偏移重读到该次 MOVE，防止丢掉与回执同时到达的事件。
   停车后不发键鼠输入。先收齐一轮三对 XFER、FLUSH，再连续测三轮。
   每轮严格按上节三个矩形核对资源 1，拒绝漏报、额外事件、错序、输入及光标活动。
   最后一轮结束后，下一条必须是返回中心的首个相对位移事件。随后照常验证窗口交互和退出。
2. 仅此档打开 QEMU 的 `-msg timestamp=on`。实测 10.2.1 在每条 trace 前写入 UTC 微秒时间。
   静止区间从上一轮末次 FLUSH 到本轮首次 XFER。相邻两轮末次 FLUSH 的时间差是刷新周期，
   包含本轮上传耗时。缺少时间、时间倒退或中途超时均失败。宿主在读取两端事件时另取单调时钟，
   两种静止时长均须达到 100 ms，差值不超过 50 ms（读取轮询间隔 10 ms）。
   这是取证阈值，用于拒绝挤在一起的刷新和批量到达的旧事件。时间戳来自宿主，不能推断显示器时序。
3. `build/run-NNN-gpu/manifest.json` 的 `idle` 保存校准结束时间、每轮的边界、静止时长、
   上传与刷新计数、矩形和速率。平均速率为三轮载荷除以三轮实际总时长，校准轮不计入分子。
   仅在三段静止区间内要求零上传和零刷新。跨秒仍按实记录，不能将全程说成零上传。

`Desktop::tick` 跨秒申请 84×36 的时钟区域，`expand_glass_clip` 将其扩至整条任务栏。
系统快照和时钟更新也会影响小组件。QEMU 只在 FLUSH 上给出矩形，
按 `backing.rs` 向 transfer 和 flush 传入同一矩形的实现，按每像素 4 B 折算逻辑载荷。
任务栏 184,320 B、日期与天气 134,144 B、系统 176,064 B，合计 494,528 B。
此数不能单独归因于时钟字形，也不代表总线字节、实际变化的像素数或宿主 GPU 硬件加速。

### 静止测量的复核记录（2026-12-30）

以下编号对应本机 `build/gpu-verify/idle-81d28701fcc0/`。四次成功运行使用同一桌面 ELF
`81d28701fcc0`，均为 `DESKTOP-OK`，QEMU 退出 0。行号从 1 起，含停车 MOVE 和最后一条 FLUSH。

| 运行 | 加速与设备 | 原始 trace 行号 | 三段静止时长（ms） | 三周期总时长（µs） | 逻辑载荷（B/s） |
|---|---|---:|---|---:|---:|
| run-002 | KVM virtio-vga | 73–97 | 923.664、926.972、983.072 | 2,844,919 | 521,485.50 |
| run-003 | KVM virtio-gpu-pci | 640–664 | 1,209.032、569.010、956.864 | 2,745,028 | 540,462.25 |
| run-005 | KVM virtio-vga 还原后 | 73–97 | 976.437、934.714、1,199.057 | 3,124,207 | 474,867.38 |
| run-009 | TCG virtio-vga | 91–115 | 1,976.860、1,861.025、1,918.134 | 5,774,238 | 256,931.56 |

复核时从 `run-NNN-trace.log` 直接截取上述连续 25 行，与 `run-NNN-window.txt` 逐行比较。
停车后恰好 24 条事件，按每六条一组分为校准和三轮实测。原始日志的下一条为返回中心的
`input_event_rel`。对每轮从 UTC 时间戳重算静止时长和完整周期，按 FLUSH 矩形独立累计面积，
用三轮总计 1,483,584 B 除以实测秒数。12 段均为 0 XFER、0 FLUSH，周期内各有 3 XFER、3 FLUSH。
复算结果与 `run-NNN.json` 的 `idle` 一致。宿主单调时钟仅保存在 `intervals[].host_quiet_us`，
与 UTC 时长最大相差 5,907 µs（run-003 第三段），无法从 trace 单独还原单调时钟。

**负样本与还原。** 在隔离副本的 `desktop_ui_loop` 中，停车后首次有三个脏矩形时安排一次延时，
访客 uptime 再过 300 ms 后在首个空闲拍补画 16×16@(400,16)。run-004（ELF `4a44401c0f85`）
的 `run-004-trace.log` 第 79～81 行显示，校准末次 FLUSH 后 263.181 ms 出现 XFER，
紧随的 FLUSH 为 16×16，首轮应为 1280×36。故障由矩形不符触发，静止时长本身超过 100 ms。
`run-004.json` 的 `errors` 与 `idle-extra.log` 记录此次失败，判定为 `CONTENT-MISMATCH`，
QEMU 退出 0，工具退出 1。还原后 `run-005.sha256` 与 `run-002.sha256` 一致，见 `idle-restored.log`。

**归档范围。** 在证据目录执行 `sha256sum -c SHA256SUMS`，覆盖 run-001～009 的九份清单和九份原始
trace，18/18 相符。窗口摘录、`run-times.tsv`、各次 ELF 摘要和下列回归日志另行核对。
run-010 为默认内核（ELF `19e6b8774986`），`idle-ktests.log` 注册 118 项，
`run-010-verdict.txt` 与 `idle-default.log` 确认 118/118、PASS(33)。
`idle-check-before.log` 中的 `check-doc-counts` 与 `check-doc-numbers` 分别报告合成器
测试数 59→61、宿主测试总数 1,878→1,890。同步文档与快照后 `idle-check.log` 为 56/56。
这些计数是基线信息，本轮实际执行的宿主测试范围见 `BACKLOG.md` 的 G6 静止测量记录。

## G6 拖窗的局部提交与逐像素核对（2026-12-30）

`--gpu-drag` 用于 1280×800 的 VirtIO 硬件光标桌面，与显存不足、纯移动、静止三项互斥。
在同一隔离副本中串行复跑，分别保留各次的截图、trace 和内核摘要。

```bash
export PYTHONIOENCODING=utf-8 PYTHONUTF8=1
for gpu in virtio-vga virtio-gpu-pci; do
    python3 -Bu tools/aurora.py run --features desktop-ui,virtio-gpu --gpu "$gpu" \
        --accel kvm --timeout 240 --gpu-drag || exit 1
    python3 -Bu tools/aurora.py run --features desktop-ui,virtio-gpu --gpu "$gpu" \
        --accel tcg --timeout 300 --gpu-drag || exit 1
done
```

在文件窗口标题栏 (262,89) 等一轮任务栏与两块小组件刷新，在同一显示头保存
`before-drag.ppm`。按住左键，依次移到 (262,41)、(262,25)、(262,41)，再松开。
后两步各等一个完整周期再移动。按设备回执检查光标资源 2 的 MOVE、扫描资源 1 的 XFER
和紧邻的 FLUSH。周期刷新单列在清单的 `drag.periodic_refreshes`，所有像素仍参加比较。

| 截图 | 窗顶 y | 期望 FLUSH | 与全量重绘比对的像素 | 与前一帧比对的区外像素 |
|---|---:|---|---:|---:|
| drag | 22 | 1280×800@(0,0) | 798,412 | 225,588 |
| drag-up | 6 | 1160×652@(102,0) | 714,592 | 309,408 |
| drag-back | 22 | 1160×652@(102,0) | 714,592 | 309,408 |

从文件窗口新旧位置及阴影计算允许变化的区域。横向为 [102,1198)，纵向首步为 [0,700)，
后两步为 [0,652)。第一步的旧阴影触及玻璃 Dock，另取
[351,929) × [684,754) 的并集。即使设备刷新整屏，区外仍须与前帧完全一致。
例如后两步的 x=1198…1261 虽在 FLUSH 内，仍受区外判据约束。

在两个窗顶位置分别打开启动器，把指针移回标题栏，再按 Esc 触发全量重绘。须在按键后看见
资源 1 的全屏传输与刷新，并确认启动器已消失。第一、三步共用 `reference.ppm`，第二步用
`reference-up.ppm`。独立的 Rust 宿主测试
`hardware_cursor_files_drag_matches_full_render_and_preserves_outside_damage`
冻结时钟，逐像素比较增量帧与全量帧，并检查松手后画面不变。

### 取证结果与负样本

本机归档为 `build/gpu-verify/drag-2QmBX4TP/`，QEMU 10.2.1，桌面 ELF `72dce9bfba4c`。
KVM virtio-vga run-011、virtio-gpu-pci run-012 和恢复后 run-015 均为 DESKTOP-OK。
三步实际变化依次为 362,458、216,798、216,798 像素。每步核对 1,024,000 像素，均无差异。

**旧版 TCG 未通过。** virtio-vga run-009、010 的第二步均为整屏。run-010-trace.log 第 287–292 行
为完整刷新周期，第 298–300 行为 MOVE、XFER 和 1280×800@(0,0) FLUSH，期望 1160×652@(102,0)。
探针在取第二张拖动图前即报 CONTENT-MISMATCH。此项只证明提交范围不符，无法判断该帧残影或根因。

**退出码复测。** 原 run-013、014 留有失败判定。独立目录 `cli/drag-rc.On0tBqlB/` 另存进程退出码，
下表编号仅在该目录有效。`cli/inject.py` 在 QMP 写完 PPM 后保留 `*.original.ppm`，
仅修改宿主读取的截图。原始与注入帧逐字节核对，每项仅一个 RGB 像素变化。未修改访客显存。

| 运行 | 注入方式 | 命令行诊断 | CLI / QEMU 退出码 |
|---|---|---|---|
| run-001 | 把拖前旧窗像素写回 drag | `drag: full repaint mismatch at (500,600): #171d29 expected #2e7e7e` | 1 / 0 |
| run-002 | 翻转 drag-back 区外第一行红通道最低位 | `drag-back: outside damage mismatch at (500,652): #3eadae expected #3fadae` | 1 / 0 |
| run-003 | 直接运行原命令 | DESKTOP-OK | 0 / 0 |

两次故障均为 CONTENT-MISMATCH。核对 `status.tsv`、命令行摘录、清单和真实截图可在归档根目录执行
`python -B cli/verify.py cli/drag-rc.On0tBqlB`。在该子目录执行 `python -B audit.py 1 2 3`
可用 NumPy 独立复算区域和设备事件。run-003 的第二次参考图记录起点位于周期中途，
第 487–492 行完整覆盖三组刷新，第 493 行 Esc 按下，第 500–501 行才是参考图的全量提交。

### 跨秒拖窗与局部提交复验（2026-12-30）

以下证据在 `build/gpu-verify/tick-Jl4VhDtJ/`。各目录的运行号均为 001。
在独立的 TCG 诊断构建中同时记录输入、时钟与合并后的矩形数，对照 QEMU 的实际刷新范围。

| 第二步，指针 (262,25) | 输入 / tick / 合并后 | 扫描资源 1 的 FLUSH | 串口依据 |
|---|---|---|---|
| 修复前 `fa019e5937a7` | 1 / 3 / 2 | 1280×800@(0,0) | `diag/run-001.log` 1014–1017 行 |
| 修复后 `4928708359b0` | 1 / 2 / 1 | 1160×652@(102,0) | `diag-fixed/run-001.log` 1142–1143 行 |

修复前，时钟的 84×36 脏区经任务栏玻璃扩绘，前 10 行已使累计面积达到
`1160 × 652 + 1280 × 10 = 769120`。整屏阈值为 `1280 × 800 × 75% = 768000`。
`Desktop::on_pointer_move` 仅在窗口坐标改变时设置 `window_moved`。
`Desktop::tick` 每拍取走该标记，窗口移动且时分相同时省去时钟脏区。小组件仍逐秒刷新。
按住不动、跨分钟、时钟失去或恢复标定时均保留时钟重绘。
宿主测试 `hardware_cursor_drag_across_seconds_keeps_local_damage_and_clock_changes`
在旧实现的第 57 秒得到 3 个矩形，期望 2 个。修复后通过六步增量与全量图对比，见 `red.log` 和 `green.log`。

**同一构建的四组结果。** 同步后的桌面 ELF `633ad7e06204` 在 KVM 和 TCG 各跑两款设备，
均为 DESKTOP-OK。依据各自 `run-001.log` 的 CPU 签名、`run-001.sha256` 和
`run-001-gpu/manifest.json` 区分加速方式、构建和设备。每组三步实际变化依次为
362,458、216,798、216,798 像素。12 帧的区内、区外误差均为零。
在归档根目录运行以下命令可从原始 PPM 和 trace 复算，需安装 NumPy。

```bash
export PYTHONIOENCODING=utf-8 PYTHONUTF8=1
sha256sum -c drag-2x2-633ad7e06204/SHA256SUMS
python3 -B audit.py vga-final pci-final tcg-final tcg-pci-bPwjYPnQ
```

不带参数的 `audit.py` 复算的是同步前的 `tcg`、`vga`、`pci`（ELF `2f9a151f1ee7`）
和带诊断的 `diag-fixed`。这组结果保存在 `audit.txt`，与同步后的四组分开计数。

## G6 单扫描资源连续更新（2026-12-31）

在独立的 `virtio-gpu` 档给 Limine 传入一次 `aurora.gpu-stress=10000`。它沿用
`t_gpu_scanout` 的两次按键放行，分别用于抓取首帧和末帧。省略参数仍走普通双帧测试。
重复参数、错误次数、跳过传输的故障档、桌面和 framebuffer 组合档都不能作为压力测试。
`ensure_image` 同时检查 ELF 和 `limine.conf` 摘要，避免同一内核切换参数时复用旧启动盘。

在空闲的独立构建目录执行以下命令。只给单次 run 设置额外引导参数，避免影响其他测试。

```bash
export PYTHONIOENCODING=utf-8 PYTHONUTF8=1 CARGO_NET_OFFLINE=true
for gpu in virtio-vga virtio-gpu-pci; do
    AURORA_EXTRA_CMDLINE=aurora.gpu-stress=10000 python3 -Bu tools/aurora.py run \
        --features virtio-gpu --gpu "$gpu" --accel kvm --timeout 240
done
python3 -Bu tools/aurora.py run --features virtio-gpu --gpu virtio-vga --accel kvm --timeout 180
```

### 三项独立判据

1. **内核资源与完成序号。** 先做 1,000 轮小资源创建、旧句柄拒绝和回收。1280×800 首帧绑定后，
   每次局部更新的 fence 必须增加 2。每次检查 MMIO 和 DMA 占用槽数、VirtIO 在账页框数和
   VA 保留项数，均须与首帧放行后的基线一致。退役与设备关闭后再与打开前比较。任何检查失败都保留
   内核失败判定。只看最后一次资源计数会漏掉中途偏差。
2. **设备顺序与刷新范围。** 首帧整屏，随后进行 5,000 轮两步更新。第 `i` 轮从 0 计，
   先画 16×16 紫块，坐标为 `(1001 + i % 17, 701)`，再清黑 `32×32@(1001,701)`。
   QEMU 的 XFER 只报告资源号，矩形由紧随其后的 FLUSH 提供。资源 1 必须恰有 10,001 对事件。
   只在第一对之前容许格式完整的资源 2 固件绘制。压力档只订阅这两类事件。
   `check_stress_trace` 检查退出后的整份记录，支持时间前缀，拒绝插入、漏项、截断和尾随事件。
3. **输出像素与串口。** 在同一设备的显示头 0 对两张 PPM 各核对 1,024,000 个像素。
   `check_scanout_log` 要求两次放行和清退完成，压力档 fence 差为 20,000，正常双帧档为 2。
   中间 9,999 次更新只核对命令与资源。物理显示时序、桌面合成器持续运行和异步缓冲复用另行验证。

### 运行证据

以下路径相对本机 `build/gpu-verify/stress-g8WIljIS/`。每个子目录单独编号。
在仓库根目录执行 `python -B build/gpu-verify/stress-g8WIljIS/audit.py` 可复算。

| 路径与 ELF 前缀 | 结果 |
|---|---|
| 根目录 002–005，`844edd0b25d6` | KVM 普通 VGA → 压力 VGA → 压力 PCI → 普通 PCI。四轮各 119/119。首尾引导摘要一致，两次压力引导摘要一致且与普通档不同。 |
| `negative/001`，`86a457220f67` | 16 个横坐标循环代替 17 个，首个偏差在更新 33，x=1001，期望 1017。内核 119/119，宿主 CONTENT-MISMATCH。 |
| `negative/002、004`，`814b990c346b` | 资源计数负样本均在首次局部更新后报 InvalidResource。设备关闭成功，前后均为 `((1, 1), 0, 22)`。首次另有 `t_wake_preempt` 失败，117/119。相同 ELF 复跑仅 `t_gpu_scanout` 失败，118/119。两次 QEMU 均退出 35。 |
| `negative/003、005`，`9150b32b92a4` | 恢复后各 119/119，QEMU 退出 33。 |
| `final/001、002、003`，`e7ae8106fd33` | KVM 压力 VGA、压力 PCI、普通 VGA 各 119/119，CLI 均退出 0。 |
| `final/truncated/001、002`，`e7ae8106fd33` | QEMU 退出后，`inject.py` 保留 `clean.trace`，再向宿主文件末尾追加半条 XFER。第 20,003 行报错，CLI 退出 1。还原后退出 0。两轮内核均 119/119。 |

首次注入演练因输出重定向提前占用了空目录，在启动前退出，见 `final/first-setup.log`。表中采用新目录的两次实际运行。
复做注入时在隔离源码副本中把 `AURORA_BUILD` 指向空的 `$PWD/build/cut-trace`，把上述第一条
压力命令的 `tools/aurora.py` 换为归档中 `inject.py` 的绝对路径。使用 virtio-vga，将输出写在测试目录之外。
第二轮恢复原命令，核对两轮 `run-NNN.sha256` 和 CLI 诊断。截图清单本身不包含退出后的 trace 判定。
