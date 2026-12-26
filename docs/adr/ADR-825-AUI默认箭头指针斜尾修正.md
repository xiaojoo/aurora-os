# ADR-825: AUI 默认箭头指针斜尾修正

状态：已采纳（2026-12-24，用户反馈 ADR-822 的默认箭头“尾巴歪了”）

## 背景

ADR-822 补上了四向拉伸指针与手形指针，但默认 `CursorShape::Arrow` 仍沿用 ADR-808 的几何：箭头本体（`CURSOR_HEAD_WHITE`）与竖直尾柄（`CURSOR_TAIL_WHITE`）拆成两个多边形。尾柄白芯固定在 x=7..8px、y=12.5..18px，却挂在右翼下方并与左翼内凹脚（x=1..5px、y=12px）之间隔着 1px 黑缺口。像素实拍确认尾柄白芯严格竖直但整体偏右，在 1× 下看起来像拐向右侧的短桩，与真实 Windows 10/11 默认箭头“从两翼凹口自然向右下伸出的斜尾柄”不一致。

## 决策

1. **单一 7 顶点凹多边形**（`crates/aui-desktop/src/paint.rs`）：删除 `CURSOR_HEAD_WHITE` / `CURSOR_TAIL_WHITE` 两个多边形，改为单个 `CURSOR_ARROW_WHITE: [(i32, i32); 7]`，单位为 1/16 像素、原点在左上外描边尖角：
   `(16,16) → (16,240) → (70,194) → (110,298) → (162,290) → (122,186) → (173,176)`。
   对应白芯：尖端 `(1,1)`、左翼底端 `(1,15)`、左翼/尾柄凹口 `(4.375,12.125)`、尾柄左下 `(6.875,18.625)`、尾柄右下 `(10.125,18.125)`、尾柄右上 `(7.625,11.625)`、右翼尖端 `(10.8125,11)`，再斜向回到尖端。
2. **尾柄几何**：两侧边向量均为 `(40,104)`，严格平行；顶边（凹口→尾柄右上）与底边（尾柄左下→尾柄右下）向量均为 `(52,-8)`，构成向右下倾斜的平行四边形。尾柄从两翼之间的凹口自然伸出，白芯宽约 3.2px、垂直延伸约 6.9px，底部外侧仍在 `cursor_rect` 的 `y-12..y+22` 范围内。
3. **描边与光栅化复用**：`cursor_arrow_inside` 直接调用 `cursor_poly_inside(&CURSOR_ARROW_WHITE, rx, ry)`，沿用现有 8×8 子采样、白色剪影与外侧 1px 黑描边解析覆盖；不改手形、四向拉伸箭头、点击登记、脏区刷新或任何非 Arrow 指针行为。
4. **单测重写与负样本**（`paint.rs`）：原 `cursor_is_windows_arrow_with_symmetric_tail_outward_stroke_and_negative_sample`（断言竖直对称尾柄）改为 `cursor_is_windows_arrow_with_slanted_tail_outward_stroke_and_negative_sample`：
   - 断言第 13 行与第 16 行白芯列区间都向右移动、尾柄白芯至少 2 个纯白像素宽；
   - 断言多边形两腰向量相等、顶/底边向量相等，且尾柄确实向下延伸并向右倾斜；
   - 负样本 1：旧竖直尾柄在第 13/16 行白芯区间相同（零倾斜），被右移判据拒绝；
   - 负样本 2：把外接矩形填白的实心方块破坏右上缺口与左缘描边，被既有断言拒绝；
   - 保留白芯/抗锯齿覆盖率与扫描足迹外背景检查。

## 验证

- 宿主测试：`cargo test -p aui-desktop --lib` 本轮落地 **124 passed / 0 failed**（替换原箭头用例，新增判定不增用例数）；收尾期间并行会话又并入 2 条测试，最终同一命令 **126 passed / 0 failed**。
- 内核与镜像：`cargo build --target x86_64-unknown-none -p aurora-kernel --features live-iso,desktop-ui` 成功；ELF 49,088,320 B sha256 `812c90028dadedb4ca10aabe6cadfa3e879fad4f2862ed77d1edcd02f50ea664`；`.scratch/iso810-desktop.sh` 重打 ISO 53,051,392 B sha256 `5abe04c5009e6dc7183db4051fa3380d7c96693a8452c463f6d6c803e4040f00`。
- QEMU/OVMF（1280×800，`.scratch/verify_cursor_shapes.py`）：13 张实拍全部成功；箭头指针截图裁剪 12× 为 `.scratch/desk825-arrow-12x.png`，可见尾柄从两翼凹口向右下连续倾斜、与左翼不再脱节；四向拉伸双箭头、按住拖拽保持、手形指针其余 12 张仍正常。
- 静态门禁：收尾重跑 `tools/aurora.py check` 与基线快照重生，结果写入 `BACKLOG.md`。
- 基线：`docs/BASELINE.md` 的 `host_tests` 由 1449 更新为实际 **1451**（含并行会话新增用例），`tools/gen_baseline_snapshot.py --write` 重生 `docs/baseline-snapshot.json`（`tests=1451`），`--check` 通过。

## 未做与边界

- 只调整默认 Arrow 的白色剪影几何；手形与四向拉伸箭头几何、热点与命中区域均未改动。
- 还是 1× 解析矢量等价物，未按高 DPI/平台指针主题重采样或接入系统指针协议；真机 M7 未验证。
- 未新增 syscall、unsafe、堆、浮点或驱动/锁序改动；Miri、fuzz 与全量判定表本轮未复跑。
- AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。