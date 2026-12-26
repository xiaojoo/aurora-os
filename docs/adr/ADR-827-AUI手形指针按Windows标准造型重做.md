# ADR-827: AUI 手形指针按 Windows 标准手形重做

状态：已采纳（2026-12-24，用户要求“手 改成 第二张图这样”）

## 背景

ADR-822 的手形指针由 6 个多边形拼出，但比例偏离 Windows 标准手形：四根手指都偏细长（食指 11px、中指 9px、无名指 8.5px、小指 7.5px），三根短指顶部阶梯过大，手掌只有 8px 高且偏扁，整体在 1× 下像一个“四指同高的小方块”。用户对比标准 Windows 手形指针（食指明显长、其余三指只露出短指节、圆底手掌+左侧拇指）后要求按参考图重做。

## 决策

1. **按参考像素比例重定白芯多边形**（`crates/aui-desktop/src/paint.rs`，单位 1/16px，热点仍在食指指尖中心 `(0,0)`）：
   - 四指统一宽 2px、指缝 1px，由 1px 外描边自然形成黑色分隔线：食指 `HAND_INDEX` `x=-1..1, y=0..12`（白芯高 12px 并伸入手掌）；中指/无名指 `x=2..4, 5..7, y=5..12`；小指 `x=8..10, y=6..12`。
   - 食指比中指/无名指高 5px、比小指高 6px；其余三指只在手掌上方露出 3..4px，视觉上不再与食指等高。
   - 手掌 `HAND_PALM` 改为 17 顶点圆底形：顶部 `y=9` 宽 `x=-1..10`，右侧到 `y=15.5` 后逐级收窄，底部在 `(2..4, 21)` 圆收；保持白芯宽 11px、总高 21px。
   - 拇指 `HAND_THUMB` 改为 7 顶点圆钝拨片，从手掌左侧 `x≈-5.2` 伸出（参考图拇指位），与手掌重叠并集连接。
2. **光标清扫范围随高度扩展**：手形外接包络变为相对热点 `x=-7..10, y=-1..21`（实测光栅），底部超过原先 `y+22` 上限；`Desktop::cursor_rect`（`lib.rs`）与 `draw_cursor_shape`（`paint.rs`）统一由 `y-12..y+22` 扩为 `y-12..y+25`，保证手形底部描边纳入脏区与重绘；其它指针形状位置不变。
3. **测试更新**（`paint.rs`）：`cursor_hand_and_resize_arrows_keep_expected_directions` 改为断言食指 `y=1px` 仍为白芯而中指同高度为透明、四指中心白芯、三处 1px 指缝为黑描边、拇指/手掌/圆底位置，以及底部 `y+21` 描边存在、`y+22` 之外不溢出；四向拉伸箭头断言保持不变。未新增/删除用例数。

## 验证

- 宿主测试：`cargo test -p aui-desktop --lib` 本轮 **126 passed / 0 failed**（并行会话 ADR-826 已并入，用例总数不变）；收尾期间并行会话又并入 3 条测试，同一命令最终 **129 passed / 0 failed**。
- 内核与镜像：`cargo build --target x86_64-unknown-none -p aurora-kernel --features live-iso,desktop-ui` 成功；ELF 49,088,744 B sha256 `201ff3b74c12c28c339b5cad6a81e687e286ef27db9274b149b97bdf7b035338`；`.scratch/iso810-desktop.sh` 重打 ISO 53,053,440 B sha256 `c1a4e128d4287c48651919f393fd162b066cf644ab7344b55ce9a917d33d785e`。
- QEMU/OVMF（1280×800，`.scratch/verify_cursor_shapes.py`）：13 张实拍全部成功；下拉框悬停手形裁剪 10× 为 `.scratch/desk826-hand-10x.png`，食指长竖、三短指、1px 黑指缝、圆底手掌和左侧拇指均与参考图一致；其余手形/四向拉伸/按住拖拽保持正常。
- 静态门禁与基线：收尾重跑 `tools/aurora.py check`、`tools/gen_baseline_snapshot.py --check`，结果记入 `BACKLOG.md`；收尾时并行会话新增用例使仓库 `host_tests` 由 1451 更新为实际 **1454**。

## 未做与边界

- 只重做 `CursorShape::Hand` 几何与光标清扫高度；箭头（ADR-825 斜尾）、四向拉伸箭头、点击登记与命中逻辑均未改。
- 仍为 1× 解析矢量等价物，参考图的抗锯齿圆角在各平台主题下的高 DPI 重采样未做；真机 M7 未验证。
- 未新增 syscall、unsafe、堆、浮点或驱动/锁序改动；Miri、fuzz 与全量判定表本轮未复跑；未提交（共享工作区并行会话改动）。
- AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。