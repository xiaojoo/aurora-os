# ADR-809：AUI Windows 指针修订——外侧描边与竖直对称尾柄

状态：已采纳（2026-12-23；用户放大尾柄区域反馈“还是不行啊，现在这部分能做成对称吗”，据此修订 ADR-808 的指针造型；`aui-desktop` **45 passed / 0 failed**、clippy 零告警、`aurora.py check` **57/57 ok**，内核与桌面 ISO 重建，OVMF/KVM QMP 9 张截图与 10× 光标裁剪复验；未改 syscall ABI、锁序、`mm`/`sched`/`trap`，未引入新依赖/堆/`unsafe`/浮点）

- 范围：修改 `crates/aui-desktop/src/paint.rs`；文档 `docs/adr/ADR-808-AUI-Windows风格指针光标.md`（加修订指引）、`docs/adr/INDEX.md`、`BACKLOG.md`、`docs/design/AUI方案-图形栈与界面框架详细文档-整理稿.md`
- 关联：ADR-801、ADR-805、ADR-806、ADR-807、ADR-808（本 ADR 修订其指针轮廓与描边方式）

## 背景

ADR-808 先用 7 顶点**外轮廓**多边形，再把内芯定义为“到各边距离 ≥1px”的内缩区域，即黑描边画在轮廓内侧。用户放大尾柄区域后指出仍不行、询问这部分能否做成对称。根因有两点：

1. 内侧描边把本来只有约 3px 宽的手工尾柄再各吃掉 1px，白芯只剩约 1px，且左右黑边宽度不等，低分辨率下呈现歪斜、阶梯状的单像素白芯；
2. 尾柄四边形两条侧边不平行、底边也不垂直于轴线，本身就不是对称形状，无论怎么抗锯齿都会显得扭曲。

## 决策

1. **白色剪影 + 外侧 1px 黑描边**（`paint.rs`）：
   - `CURSOR_HEAD_WHITE`（1/16px，原点为热点）：`(16,16)→(16,256)→(104,200)→(112,192)→(176,192)`，即白芯尖角 `(1px,1px)`、左缘竖直至 `(1px,16px)`、斜底边到 `(7px,12px)`、右翼水平底边到 `(11px,12px)`。
   - `CURSOR_TAIL_WHITE`：矩形 `(112,200)→(144,200)→(144,288)→(112,288)`，即白芯 `x=7..9px`、`y=12.5..18px`；**关于 `x=8px` 严格左右对称**，底端水平。
   - 黑描边画在白色剪影**外侧**：`cursor_near_edge` 用 `i64` 精确比较采样点到多边形各边距离是否 `<1px`（`num < 256 * len2`，`t=clamp(v·d,0,len2)`），无浮点/开方/堆分配。尾柄因此获得 2px 白芯 + 左右各 1px 等宽黑边 + 底端 1px 黑边（外轮廓 `x=6..10px`、底端 `y=19px`）。
   - `cursor_inside` 返回 `0=透明 / 1=黑描边 / 2=白芯`；`draw_cursor` 8×8 子采样统计 `outer_n`（描边+白芯）与 `white_n`（白芯），先按 `outer_n` 混 `C_BG0` 再按 `white_n/outer_n` 混 `C_WHITE`，白色边界与描边外缘都保持抗锯齿。
2. **绘制与脏区不变**：`draw_cursor` 仍扫 `x..x+15`、`y..y+21`（实际外轮廓 12×19px，右侧/底部保留 AA 余量）；`Desktop::cursor_rect` 仍为 15×21，热点仍在左上尖端，点击命中不偏移。
3. **测试**（`paint::tests`）：`cursor_is_windows_arrow_antialiased_with_white_core_and_negative_sample` 重写为 `cursor_is_windows_arrow_with_symmetric_tail_outward_stroke_and_negative_sample`：
   - 断言箭头不关于 `y=x` 对称、左缘竖直黑描边+白芯、右斜边外侧与右翼外背景、左翼白芯延伸到第 12 行、尾柄两列白芯 `(7px,16px)/(8px,16px)`、左右黑边逐像素相等、底端黑边与尾底外背景；
   - 逐像素断言尾柄区域（第 15..19 行、第 5..10 列）关于 `x=8px` 镜像；
   - 负样本 1：单侧多一列黑边的歪尾柄会被镜像判据拒绝；负样本 2：外接矩形整块填白的实心方块会被右上缺口与左缘描边判据拒绝。

## 判据与读数（2026-12-23）

- **宿主测试**：`cargo test -p aui-desktop` **45 passed / 0 failed**（替换 1 条测试，总数不变）；`cargo clippy -p aui-desktop --all-targets --no-deps` 对 `aui-desktop` 零告警（`aui-text`/`aui-calc` 既有依赖告警保留）；`cargo fmt -p aui-desktop` 已执行。
- **静态门禁**：`aurora.py check` **57/57 ok、0 FAIL**（`.scratch/check809.log`）；host_tests 总数维持 **1321**（替换 1 条测试），因测试改名重新生成 `docs/baseline-snapshot.json`（`tests=1321 fuzz=6 checks=57`，`names_sha256` 更新）。
- **内核与镜像**：`cargo build --target x86_64-unknown-none -p aurora-kernel --features live-iso,desktop-ui` 成功，ELF **43,471,664 B** sha256 `6f210164048bd52b3ccbdd1b4e0b595e8700073ca1b43dc893f0a7a26dbc4576`；`xorriso` 打包 `build/release/Aurora-OS-beta-20261223-desktop-ui.iso` **47,435,776 B** sha256 `5c10ac85d04151e3d17b122184336fe594d8102bb25306495a7881164eae9d62`（覆盖同路径 ADR-808 旧版）。
- **QEMU / QMP 实测**（WSL，q35 / OVMF / KVM / 4 核 / 2 GiB，`.scratch/qmp803_desk.py` + `.scratch/run803_interact.py`）：`READY 3.603 s`，四条串口锚点齐全，无 panic；9 张 `.scratch/desk803-01..09.png` 覆盖更新。
  - `.scratch/cursor_qemu809.png`（QEMU 实机 10× 裁剪）：白色箭头剪影 + 外侧黑描边，尾柄为竖直矩形，白芯 2px、左右黑边各 1px 等宽、底端水平黑边，关于 `x=8px` 对称，边缘 AA 平滑。
  - 注：QMP `screendump` 直接读帧缓冲、不含宿主光标。

## 产物

- 新增：`docs/adr/ADR-809-AUI-Windows指针外侧描边与对称尾柄.md`、`.scratch/check809.log`、`.scratch/cursor_qemu809.png`、`.scratch/preview_cursor808b.py`。
- 修改：`crates/aui-desktop/src/paint.rs`、`docs/adr/ADR-808-AUI-Windows风格指针光标.md`、`docs/baseline-snapshot.json`、`docs/adr/INDEX.md`、`BACKLOG.md`、`docs/design/AUI方案-图形栈与界面框架详细文档-整理稿.md`。
- 重建产物：`target/x86_64-unknown-none/debug/aurora-kernel`、`build/release/Aurora-OS-beta-20261223-desktop-ui.iso`；QMP 截图 `.scratch/desk803-01..09.png`。

## 未做 / 诚实边界

- 仍是 1280×800 @1× CPU 整数光栅、无 GPU/合成器；光标为自研解析多边形剪影 + 外侧距离场描边，不是 Windows 光标主题文件，不宣称与 Windows 光标逐像素相同。
- 仅重做光标；ADR-806 的托盘图标、任务栏与其他 AUI 控件不变。
- 默认档 ktests、全量 QEMU 判定矩阵、Miri/CI、VMware、真机 M7（0/51）、ISO 签名均未复跑；AOCI 索引未更新（本会话 MCP 不可用）。