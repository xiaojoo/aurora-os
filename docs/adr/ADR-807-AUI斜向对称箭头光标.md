# ADR-807：AUI 斜向对称箭头光标（Windows 同向）

状态：已采纳（2026-12-23；用户明确补充“要的是和 windows 一样，只是尾巴和箭头对称”；`aui-desktop` **45 passed**、clippy 零告警、`aurora.py check` **57/57 ok**，内核与桌面 ISO 重建，OVMF/KVM QMP 9 张截图复验；未改 syscall ABI、锁序、`mm`/`sched`/`trap`，未引入新依赖/堆/`unsafe`/浮点）

- 范围：修改 `crates/aui-desktop/src/paint.rs`、`crates/aui-desktop/src/lib.rs`；文档 `docs/adr/INDEX.md`、`BACKLOG.md`、`docs/design/AUI方案-图形栈与界面框架详细文档-整理稿.md`
- 关联：ADR-801（SDF 图标/软阴影）、ADR-805（圆角/圆形解析 AA 与头像）、ADR-806（任务栏矢量图标与竖直对称光标）

## 背景

ADR-806 把旧右倾非对称光标改成“竖直向上、关于热点 x 左右对称”的箭头。用户随后澄清：要的是**与 Windows 指针同向的左上斜向箭头**，只是箭头本体和尾巴都做成对称——即整个光标关于 45° 对角线 `y=x` 轴对称，而不是竖直向上的箭头。

## 决策

1. **斜向对称轮廓**（`paint.rs::cursor_inside`）：
   - 坐标仍为 1/16 像素、原点在热点（左上尖端）；只用对角线坐标 `t = rx + ry` 与 `p = |rx - ry|`，天然保证关于 `y=x` 镜像。
   - 外轮廓：等腰三角形箭头（`t <= 336 && p*336 <= t*144`，底边端点 `(15px,6px)/(6px,15px)`）+ 居中斜柄（`|p| <= 72`，`184 <= t <= 544`，端面平切）。
   - 内轮廓：箭头三边整体内缩（`t <= 304 && p*336 + 8042 <= t*144`，`8042 ≈ 22*sqrt(336²+144²)`）+ 白色斜柄（`|p| <= 40`，`200 <= t <= 512`），与外轮廓留约 1.4px 黑色描边。
2. **绘制与脏区**：
   - `draw_cursor` 只从热点向右下扫 `x..x+21`、`y..y+21`（约 20×20px，留 1px 抗锯齿余量），8×8 子采样先按外覆盖率混黑 `C_BG0`，再按 `white/outer` 混白 `C_WHITE`，保持 AA。
   - `Desktop::cursor_rect` 同步改为 `x..x+21`、`y..y+21`；热点仍在左上尖端，点击命中不偏移。
3. **测试**（`paint::tests`）：
   - 将 `cursor_is_symmetric_antialiased_and_has_white_core` 重写为 `cursor_is_diagonal_symmetric_antialiased_and_has_white_core`：在 21×21 区域内断言关于 `y=x` 逐像素精确镜像，白芯/AA 中间色计数，白芯沿对角线铺到斜柄尾端、`(16,16)` 为黑色平切描边；负样本改为“左缘竖直、右缘斜切”的经典非对称 Windows 箭头，证明确实能咬住非对称形状。

## 判据与读数（2026-12-23）

- **宿主测试**：`cargo test -p aui-desktop` **45 passed / 0 failed**（替换 1 条测试，总数不变）；`cargo clippy -p aui-desktop --all-targets --no-deps` 对 `aui-desktop` 零告警（`aui-text`/`aui-calc` 既有依赖告警保留）；`cargo fmt -p aui-desktop` 已执行。
- **静态门禁**：`aurora.py check` **57/57 ok、0 FAIL**（`.scratch/check807.log`）；host_tests 总数维持 **1321**（替换 1 条测试，未增数量），并因测试函数改名重新生成 `docs/baseline-snapshot.json`（`tests=1321 fuzz=6 checks=57`，`names_sha256` 更新）。
- **内核与镜像**：`cargo build --target x86_64-unknown-none -p aurora-kernel --features live-iso,desktop-ui` 成功，ELF **43,466,032 B** sha256 `e0e6336cc154e8c611bd18ba1dd38650d73bd592fd2a949b0de44d169f0aa55e`；`xorriso` 打包 `build/release/Aurora-OS-beta-20261223-desktop-ui.iso` **47,429,632 B** sha256 `b286f2567450b2e5db6add6b8a1400e65fed019370acc149a2d14ba92ca048ab`（覆盖同路径 ADR-806 旧版）。
- **QEMU / QMP 实测**（WSL，q35 / OVMF / KVM / 4 核 / 2 GiB，`.scratch/qmp803_desk.py` + `.scratch/run803_interact.py`）：`READY 4.004 s`，四条串口锚点齐全，无 panic；9 张 `.scratch/desk803-01..09.png` 覆盖更新。
  - `.scratch/cursor_qemu807.png`（QEMU 实机 10× 裁剪）：左上斜向箭头、箭头与居中斜柄关于 45° 对角线对称，白芯 + 黑描边 + 边缘 AA，平切尾端清晰。
  - 注：QMP `screendump` 直接读帧缓冲、不含宿主光标；若在 QEMU/VNC 窗口看到别的斜箭头，需抓取鼠标隐藏宿主光标或在 VNC 客户端关闭本地光标。

## 产物

- 新增：`docs/adr/ADR-807-AUI斜向对称箭头光标.md`、`.scratch/check807.log`、`.scratch/cursor_qemu807.png`。
- 修改：`crates/aui-desktop/src/paint.rs`、`crates/aui-desktop/src/lib.rs`、`docs/baseline-snapshot.json`、`docs/adr/INDEX.md`、`BACKLOG.md`、`docs/design/AUI方案-图形栈与界面框架详细文档-整理稿.md`。
- 重建产物：`target/x86_64-unknown-none/debug/aurora-kernel`、`build/release/Aurora-OS-beta-20261223-desktop-ui.iso`；QMP 截图 `.scratch/desk803-01..09.png`。

## 未做 / 诚实边界

- 仍是 1280×800 @1× CPU 整数光栅、无 GPU/合成器；光标为自研解析 SDF 对称箭头，不是 Windows 光标主题文件，也不宣称与 Windows 光标逐像素相同。
- 仅重做光标；ADR-806 的托盘图标与其他 AUI 控件不变。
- 默认档 ktests、全量 QEMU 判定矩阵、Miri/CI、VMware、真机 M7（0/51）、ISO 签名均未复跑；AOCI 索引未更新（本会话 MCP 不可用）。