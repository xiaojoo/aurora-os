# ADR-833: AUI 箭头指针按像素参考图掩码重做

状态：已采纳（2026-12-25，用户给出箭头参考图要求“箭头也画成这样”）

## 背景

ADR-831 把 `CursorShape::Hand` 改为按参考图反解的 alpha 掩码后，用户发来 `arrow-152084_1440_2560.png`（实为 1440×1003 WebP，黑描边+透明底），要求箭头指针也按这张图重画。旧版箭头（ADR-825）是 7 顶点白芯多边形 + 外侧 1px 描边，斜边靠 8×8 亚像素采样平滑；参考图则是 12×19 像素格的阶梯状箭头：左竖边、右下斜边、宽箭头、短粗斜尾，描边格形成 1 格厚轮廓。

## 决策

1. **从参考图反解 12×19 像素格**：参考图左侧箭头外接框 x=0..545、y=76..943（546×868，分成 12×19 格，格距约 45.5×45.7px）。逐格取中心 alpha 阈值（>127 为描边 `#`），得到 12×19 轮廓；再把轮廓内未被 4 邻域外部泛洪到达的透明格判为白芯 `W`，得到 19 行预期掩码（见图/测试 `EXPECTED`）。
2. **新增 `ARROW_MASK: [[u8; 12]; 19]`**（`crates/aui-desktop/src/paint.rs`）：每格高 4 位为外轮廓覆盖率、低 4 位为白芯覆盖率（`0xF0` 描边、`0xFF` 白芯、`0x00` 透明）。第 0 列对齐热点 x、第 0 行对齐热点 y，覆盖 x..x+12、y..y+19；仍完全落在既有 `cursor_rect` 的 x-12..x+16、y-12..y+25 与 `draw_cursor_shape` 扫描范围内。
3. **新增 `draw_arrow_cursor`**：逐格用既有 `blend_cov` 先叠 `C_BG0` 外轮廓、再按 `white/outer` 覆盖率叠 `C_WHITE` 白芯，越界逐格裁剪；与 `draw_hand_cursor` 同一渲染范式。`draw_cursor_shape` 对 `Arrow` 提前分派到位图路径，`cursor_shape_inside` 的 `Arrow | Hand` 分支都返回 0；删除旧 `CURSOR_ARROW_WHITE` 与 `cursor_arrow_inside`。四向拉伸双箭头保持原多边形/8×8 采样路径。
4. 零浮点、零堆、零 unsafe，不新增 syscall、模块、锁序或驱动逻辑；`lib.rs` 的 `cursor_rect` 注释同步为箭头 x..x+12、y..y+19。

## 验证

- 测试：`cursor_is_windows_arrow_with_slanted_tail_outward_stroke_and_negative_sample` 替换为 `cursor_arrow_matches_reference_pixel_grid_and_rejects_block_negative_sample`，在 40×40 缓冲上逐格核对 12×19 掩码（`#`=C_BG0、`W`=C_WHITE、`.`=背景），并断言掩码右侧/底部不溢出与“12×19 整块填白”负样本会在第一行斜边外偏离。`cargo test -p aui-desktop --lib` **134 passed / 0 failed**；`gen_baseline_snapshot.py --write` 更新 `tests=1459 fuzz=6 checks=56`。
- 内核与镜像：`cargo build --target x86_64-unknown-none -p aurora-kernel --features live-iso,desktop-ui` 成功；ELF `aurora-kernel` 49,592,416 B sha256 `c2a8339794d3501558f090df2a8273fc8a02ad70e14c17b85ab23074cde94516`；`.scratch/iso810-desktop.sh` 重打 ISO `Aurora-OS-beta-20261223-desktop-ui.iso` 53,557,248 B sha256 `a3eca3f328b3bf7ba58dada88d2e7f604083852b0d48ba2f700407f0d67a64d9`。
- QEMU/OVMF（1280×800，`.scratch/verify_cursor_shapes.py`）：`ready 3.8s`，13 张实拍全部非黑（226–237 KB）；箭头实拍裁剪放大 `.scratch/arrow833-current-12x.png`，可见左竖边、阶梯斜边、宽箭头与短粗斜尾逐格对应参考图。手形、四向拉伸与按住拖拽截图不受影响。
- 静态门禁：`PYTHONIOENCODING=utf-8 PYTHONUTF8=1 python3 tools/aurora.py check` 收尾运行，结果记入 `BACKLOG.md`。

## 未做与边界

- 只替换 `CursorShape::Arrow` 的渲染与对应单测；手形（ADR-831）、四向拉伸、点击命中与清扫逻辑未改。
- 掩码是 1× 固定 12×19 像素格；参考图是透明底空心轮廓，白芯由轮廓内泛洪填充得到，不是参考图自带 RGB；暗色描边沿用手形同一个 `C_BG0`；未做高 DPI/缩放重采样。
- 未跑桌面档 ktests、全量判定表、Miri/fuzz；真机 M7 未验证。共享工作区含并行会话改动，未提交。AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。