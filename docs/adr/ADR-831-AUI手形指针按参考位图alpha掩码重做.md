# ADR-831: AUI 手形指针按参考位图逐像素反解 alpha 掩码

状态：已采纳（2026-12-24，用户再次实拍反馈“这个还是不行”）

## 背景

ADR-827 用 6 个多边形重做 `CursorShape::Hand`，单测与 10× 预览可过，但用户在 30×38 实际界面截图中仍看到“白色方块插梳子”的观感：短指顶是平头，指缝是纯黑直条，拇指是一枚小尖楔，手掌底部有折线感。对照用户给的标准 Windows 手形参考图（47×54，蓝底）可见，问题不在多边形数量，而在 1× 下需要真正像素级的圆指尖、三根短指逐级错落、圆钝拇指与圆底手掌。

## 决策

1. **放弃手写多边形/胶囊逼近，改为参考图逐像素反解 20×26 alpha 掩码**（`crates/aui-desktop/src/paint.rs` 的 `HAND_MASK: [[u8; 20]; 26]`）：
   - 取参考图区域 x=15..34、y=15..40（20×26），热点对齐食指白芯顶；掩码第 0 列对应热点 `x-8`、第 0 行对应热点 `y-3`，覆盖 `x-8..x+12`、`y-3..y+23`。
   - 固定参考图实测底色 `(55,103,208)`、深色描边 `(7,16,44)`、白芯 `(255,255,255)`，对每格做非负最小二乘拟合得到外轮廓覆盖率 `o` 与白芯覆盖率 `w`；按 `b-r` 剔除参考图蓝色光晕，按阈值清掉极低覆盖率噪声，量化成每字节高 4 位外轮廓覆盖率、低 4 位白芯覆盖率（共 520 字节常量，不依赖蓝底，无浮点、无堆、无 unsafe）。
2. **新增专用位图合成路径 `draw_hand_cursor`**：
   - 遍历 `HAND_MASK`，按 `outer=(v>>4)*17`、`white=(v&0x0F)*17` 还原 0..255 覆盖率；先用既有 `blend_cov` 以 `C_BG0` 合成外轮廓（含描边过渡），若 `white>0` 再按 `wf=((white*255+outer/2)/outer).min(255)` 叠一层 `C_WHITE` 白芯；越界像素逐格裁剪。
   - `draw_cursor_shape` 对 `CursorShape::Hand` 提前分派到位图路径；`cursor_shape_inside` 的 `Hand` 分支返回 0（仅保留方向/形状轮廓测试用途，手形不再走 8×8 亚像素采样）。其它箭头与四向拉伸保持原路径。
   - 移除 `HAND_INDEX/MIDDLE/RING/PINKY/PALM/THUMB`、`HAND_FINGERS`、`cursor_union_inside`、`cursor_in_round_rect`、`cursor_in_capsule`、`cursor_hand_inside` 等旧矢量手形实现，不留死代码。
   - 热点仍在食指指尖白芯顶部；`Desktop::cursor_rect` 与 `draw_cursor_shape` 的 `x-12..x+16、y-12..y+25` 清扫范围完全包住掩码范围，未改清扫契约。
3. **测试改为像素级对账**（`paint.rs::tests::cursor_hand_and_resize_arrows_keep_expected_directions`）：在 80×80 缓冲上直接光栅化 `Hand`，断言食指白芯高出中指、中指上方留空且圆指尖先出现描边、无名指/小指逐级降低、三处 1px 指缝非白、拇指白芯与下缘描边、圆底手掌描边到 `y+21` 且 `y+22` 外不溢出、`cursor_rect` 左侧外无像素；四向拉伸箭头断言保持不变。未新增/删除用例数。

## 验证

- 宿主测试：`cargo test -p aui-desktop --lib cursor_hand_and_resize_arrows_keep_expected_directions` **1 passed**；`cargo test -p aui-desktop --lib` **133 passed / 0 failed**（2026-12-24 共享工作树实测）。
- 内核与镜像：`cargo build --target x86_64-unknown-none -p aurora-kernel --features live-iso,desktop-ui` 成功；ELF `aurora-kernel` 49,342,992 B sha256 `2153dc88150a9289314cbd6297e3347b61618baf0b1d2d5ad10efd6256426186`；`.scratch/iso810-desktop.sh` 重打 ISO `Aurora-OS-beta-20261223-desktop-ui.iso` 53,307,392 B sha256 `b03fa4acb42c7e070cb9b2555ec07faa25c3c3fb6a324526d680a95200f37fdf`。
- QEMU/OVMF（1280×800，`.scratch/verify_cursor_shapes.py`）：`ready 4.0s`，13 张实拍全部非黑（约 226–237 KB）；下拉框悬停实拍裁剪 10× 为 `.scratch/hand831-current-10x.png`（对照参考图 `hand825-ref.png`），可见食指长竖、其余三指逐级错落且只露短指节、圆指尖、1px 深色指缝、圆底手掌与左侧圆钝拇指，形状与参考图一致；其余箭头/四向拉伸/按住拖拽正常。
- 启动栈说明：本轮共享树同时并入 ADR-829 的 64 行任务监视器，`Desktop` 增大到 30,760 B，debug 构建下 `desktop_ui_loop` 与 `Desktop::new` 两份返回槽叠加越过原 64 KiB 启动栈并触发 `#DF`；随树把带 guard 启动栈调整为 32 页（128 KiB）后启动正常，本片未改其它 mm/中断/TLB 语义。
- 静态门禁与基线：收尾运行 `tools/aurora.py check` 与 `tools/gen_baseline_snapshot.py --check`，结果记入 `BACKLOG.md`。

## 未做与边界

- 只替换 `CursorShape::Hand` 的渲染与对应单测；默认箭头（ADR-825 斜尾）、四向拉伸箭头、点击手形命中与清扫逻辑均未改。
- 掩码为 1× 固定分辨率，未做高 DPI/缩放重采样；参考图的蓝色光晕已按规则剔除，暗色主题下描边使用 `C_BG0`。
- 未新增 syscall、unsafe、堆、浮点或驱动/锁序改动；Miri、fuzz、全量判定表与真机 M7 本轮未复跑/未验证；未提交（共享工作区含并行会话改动）。
- AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。