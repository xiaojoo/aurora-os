# ADR-808：AUI Windows 风格指针光标（取代 ADR-807 对称轮廓）

状态：已采纳（2026-12-23；用户上传标准 Windows 指针参考图并明确“做成这样啊”，取代 ADR-807 的对角线对称箭头；`aui-desktop` **45 passed / 0 failed**、clippy 零告警、`aurora.py check` **57/57 ok**，内核与桌面 ISO 重建，OVMF/KVM QMP 9 张截图与 10× 光标裁剪复验；未改 syscall ABI、锁序、`mm`/`sched`/`trap`，未引入新依赖/堆/`unsafe`/浮点）

> 修订：指针造型与描边方式已由 ADR-809 修订（白色剪影 + 外侧描边、竖直对称尾柄）；本页保留 ADR-808 当时的记录。

- 范围：修改 `crates/aui-desktop/src/paint.rs`、`crates/aui-desktop/src/lib.rs`；文档 `docs/adr/INDEX.md`、`BACKLOG.md`、`docs/design/AUI方案-图形栈与界面框架详细文档-整理稿.md`
- 关联：ADR-801（SDF 图标/软阴影）、ADR-805（圆角/圆形解析 AA 与头像）、ADR-806（任务栏矢量图标与光标重做）、ADR-807（被本 ADR 取代的对角线对称箭头光标）

## 背景

ADR-806 曾把光标改成竖直向上、关于 x 轴对称的箭头；用户澄清“与 Windows 一样，只是尾巴和箭头对称”后，ADR-807 又改成关于 45° 对角线 `y=x` 对称的箭头。用户随后直接上传标准 Windows 指针截图（12×19 像素：尖在左上、左缘竖直且带黑描边、右缘斜切、右下斜尾巴、底边平切，白芯外包 1px 黑描边）并说“做成这样啊”。因此需要放弃“对角线对称”的造型，按标准 Windows 指针轮廓重做。

## 决策

1. **Windows 指针轮廓**（`paint.rs::CURSOR_OUTER` / `cursor_point_in_poly`）：
   - 坐标为 1/16 像素定点，原点在热点（左上尖角）。7 个顶点的凹多边形：
     `(0,0) → (0,264) → (64,200) → (108,304) → (170,288) → (112,208) → (192,208)`。
   - 左缘从 `(0,0)` 竖直落到 16.5px；右缘从尖端斜切到右翼底端 `(12px,13px)`；右翼底边水平向左到凹口 `(7px,13px)`；尾巴从该凹口向右下延伸到 `(10.625px,18px)` 与 `(6.75px,19px)`；翼与尾之间在 `(4px,12.5px)` 形成第二个凹口。
   - 点内判定用整数 winding number（`i32` 叉积），无浮点、无分配；凹多边形正确排除两个缺口。
2. **1px 黑色描边与白色内芯**（`paint.rs::cursor_inside`）：
   - 外轮廓直接由多边形给出（黑 `C_BG0`）；白色内芯要求点位于多边形内，且到每条边的距离都不小于 1px（16 个定点单位）。
   - 线段距离用 `i64` 精确比较：`num < 256 * len2`，`num = |v|²·len2 − 2·t·(v·d) + t²`，`t = clamp(v·d, 0, len2)`；无需开方，无浮点，值域 `< 2e10` 远低于 `i64` 上限。
   - `draw_cursor` 保持 8×8 子采样：先按外覆盖率混 `C_BG0`，再按 `white/outer` 混 `C_WHITE`，保留斜边、尖端、凹口与尾端的解析抗锯齿。
3. **绘制与脏区**：
   - `draw_cursor` 扫描 `x..x+15`、`y..y+21`（轮廓 12×19px，右侧留 3px、底部留 2px 抗锯齿余量）。
   - `Desktop::cursor_rect` 同步为 `x..x+15`、`y..y+21`，热点仍在左上尖端，点击命中不偏移。
4. **测试**（`paint::tests`）：
   - `cursor_is_diagonal_symmetric_antialiased_and_has_white_core` 重写为 `cursor_is_windows_arrow_antialiased_with_white_core_and_negative_sample`：
     断言不再关于 `y=x` 对称；左缘竖直描边与白芯、右斜边外侧背景、尾柄白芯连通到 `(7px,16px)`、尾端下方背景；白芯与 AA 中间色计数；15×21 足迹外保持背景。
   - 负样本：把 15×21 外接矩形整块填白的“实心方块”会破坏右上缺口与左缘深色描边判据，证明断言能咬住错误造型。

## 判据与读数（2026-12-23）

- **宿主测试**：`cargo test -p aui-desktop` **45 passed / 0 failed**（替换 1 条测试，总数不变）；`cargo clippy -p aui-desktop --all-targets --no-deps` 对 `aui-desktop` 零告警（`aui-text`/`aui-calc` 既有依赖告警保留）；`cargo fmt -p aui-desktop` 已执行。
- **静态门禁**：`aurora.py check` **57/57 ok、0 FAIL**（`.scratch/check808.log`）；host_tests 总数维持 **1321**（替换 1 条测试，未增数量），因测试函数改名重新生成 `docs/baseline-snapshot.json`（`tests=1321 fuzz=6 checks=57`，`names_sha256` 更新）。
- **内核与镜像**：`cargo build --target x86_64-unknown-none -p aurora-kernel --features live-iso,desktop-ui` 成功，ELF **43,469,952 B** sha256 `d892a7914fe2405eee9d6dedca7108a1c239f40df857a26744a2d539dc1b94a9`；`xorriso` 打包 `build/release/Aurora-OS-beta-20261223-desktop-ui.iso` **47,433,728 B** sha256 `26d8b04e4d6578e5a9e0b3c1717ec4cd02b297c1a53afaae6cb5d2632ccf53b2`（覆盖同路径 ADR-807 旧版）。
- **QEMU / QMP 实测**（WSL，q35 / OVMF / KVM / 4 核 / 2 GiB，`.scratch/qmp803_desk.py` + `.scratch/run803_interact.py`）：`READY 3.003 s`，四条串口锚点齐全，无 panic；9 张 `.scratch/desk803-01..09.png` 覆盖更新。
  - `.scratch/cursor_qemu808.png`（QEMU 实机 10× 裁剪）：左上斜向 Windows 指针，左缘竖直、右斜边、水平右翼底边、右下斜尾巴与 1px 黑描边/白芯，边缘 AA 平滑。
  - 注：QMP `screendump` 直接读帧缓冲、不含宿主光标；若在 QEMU/VNC 窗口看到别的光标，需抓取鼠标隐藏宿主光标或在 VNC 客户端关闭本地光标。

## 产物

- 新增：`docs/adr/ADR-808-AUI-Windows风格指针光标.md`、`.scratch/check808.log`、`.scratch/cursor_qemu808.png`、`.scratch/preview_win_cursor.py`、`.scratch/dump_win_cursor.py`。
- 修改：`crates/aui-desktop/src/paint.rs`、`crates/aui-desktop/src/lib.rs`、`docs/baseline-snapshot.json`、`docs/adr/INDEX.md`、`BACKLOG.md`、`docs/design/AUI方案-图形栈与界面框架详细文档-整理稿.md`。
- 重建产物：`target/x86_64-unknown-none/debug/aurora-kernel`、`build/release/Aurora-OS-beta-20261223-desktop-ui.iso`；QMP 截图 `.scratch/desk803-01..09.png`。

## 未做 / 诚实边界

- 仍是 1280×800 @1× CPU 整数光栅、无 GPU/合成器；光标为自研解析多边形 + 距离场描边，造型对齐用户提供的 Windows 指针参考图，不是 Windows 光标主题文件，也不宣称与 Windows 光标逐像素相同。
- 仅重做光标；ADR-806 的托盘图标、任务栏与其他 AUI 控件不变。
- 默认档 ktests、全量 QEMU 判定矩阵、Miri/CI、VMware、真机 M7（0/51）、ISO 签名均未复跑；AOCI 索引未更新（本会话 MCP 不可用）。