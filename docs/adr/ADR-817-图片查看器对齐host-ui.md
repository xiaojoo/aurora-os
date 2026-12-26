# ADR-817: 图片查看器对齐 host-ui（8 张演示照片、工具栏/缩略图条/预览/信息栏、字体回退与滚轮修复）

状态：已采纳（2026-12-24，ADR-816 同日后继）

## 背景

AUI 桌面原先的「图片」只是 6 宫格占位。用户要求继续优化到与 `H:\host-ui-local\host-ui` 的图片查看器（`src/photos.rs` + `ui/apps/photos-app.slint`）一致：窗口 640×440 标题「图片」，工具栏、缩略图条、预览区、信息栏、键盘、滚轮与 180ms 动画。

## 决策

1. **状态模型**（`crates/aui-desktop/src/apps/photos.rs`）：新增 `PhotosState`（`index` / `zoom_q` / `rotation` / `show_info` / `show_strip` / `strip_scroll`）。8 张 `PHOTOS` 的名称、尺寸文案与三色逐项对齐 host-ui；缩放 Q10 定点，0.25×..=4×，步进 ×1.25 / ÷1.25；旋转 90°；上一张/下一张循环并复位视图；1:1 复位；切换信息栏；切换缩略图条（重新显示时滚动归零）；`scroll_by` 60px 一格，最大滚动 = 内容高 588 − 视口高。
2. **几何与输入**（`crates/aui-desktop/src/lib.rs`）：`PHOTOS_TOOL_X = [10, 42, 74, 118, 196, 228, 260]`，按钮 30×26 圆角 6，缩放 Label 44px @ 150，ⓘ 右缘 = 右 − 8；内容区 638×401、状态/信息/预览/缩略图/命中区矩形与 host-ui 对齐。缩略图 102×64 圆角 8、激活 2px 强调色描边；`photos_thumb_rect` 返回与视口 `photos_strip_view_rect()` 的可见交集（滚出视口为空矩形，既不可见也不可点），`photos_thumb_top` 供绘制使用带符号坐标。键盘 ←/→、`+`/`=`/`−`/`0`/`r`/`R`/`i`/`I` 仅在 Photos 聚焦时生效；点击工具栏、缩略图、左右 48px 切图命中区统一路由 `photos_action`。
3. **预览尺寸动画**（`lib.rs`）：`photos_target_size` 复刻 host-ui `min(w*0.78, h*1.248)` 与侧向 `min(h*0.78, w*0.4875)`，宽高比 1.6 / 0.625；`PhotoAnim` 180ms `Easing::EaseOut`，`tick` 运行中每拍推送内容区脏区，结束补最后一帧；隐藏缩略图条/展开信息栏改变可用区域时同样走该动画。
4. **绘制**（`crates/aui-desktop/src/paint.rs`）：重写 `paint_photos`：工具栏 bg1 + 1px line、圆角按钮/悬停/激活、ⓘ/缩放/张数计数；缩略图条 bg1 + 右侧 1px line，圆角 8 + 内缩 2 圆角 6 + 140° 渐变 + 底部白字名称，`OffsetClip` 以虚拟坐标→屏幕坐标平移裁剪滚出视口的缩略图；预览区 bg0、图片居中圆角 10、`#00000055` 底色、drop-shadow(blur 28 / offy 14 / `#00000066`) 与底部 `name · meta`，左右 28px ‹/›（悬停 tx，否则 tx3）；信息栏 168px bg1、padding 14、间距 10、无左分隔线。`photo_pixel` 的 glow 按 host-ui `max(0, 1 - 4*((x-0.72)^2 + (y-0.28)^2))` 修正（旧式 sq 未缩放导致半径仅 0.0078）；整数版与 host-ui 浮点版 7px 步长全网格对比，7 张最大通道差 ≤1，photo3/4 各 1 个 ridge 阈值边界点差 40/31，均值差 ≤0.03。
5. **字体**（`tools/gen_aui_ui_font.py`、`crates/aui-text`）：`EXTRA_SYMBOLS` 补齐 `° ‹ › ↻ ⓘ ▤`；U+21BB 在 NotoSansSC-VF 缺失，新增符号字体回退表，两档字重用同一图标；`aui-text` 增 `aui_ui_font_has_photo_viewer_symbols`。**补记（用户反馈 ↻ 变形）**：① 候选表最初把 Windows 上的 `DejaVuSansMono_0.ttf` 放在 matplotlib 自带比例体之前，等宽 `↻` 在 14px em 下只有 6px 宽，画出来像残缺小「U」；调整顺序为优先 `DejaVuSans.ttf`（系统 Linux 路径与 matplotlib 内置 `mpl-data/fonts/ttf/DejaVuSans.ttf`），Mono 仅作最后兜底，重生成后记录为 left=1 / width=10 / advance=12 的完整圆环箭头。资产仍为 3906 字形 / 1,038,632 B，`--check` 一致。② ADR-819 把工具栏改成 18px 矢量图标后，`PhotoIcon::Rotate` 的缺口圆环与箭头折线在 18px 下叠在一起，视觉仍像残缺圆环；按用户「和 host-ui 一样」的要求，旋转按钮（i=5）改回 host-ui `photos-app.slint` 同款文本 `↻` 字形（用上面修好的比例体 DejaVuSans 字形居中绘制），并从 `PhotoIcon` 去掉 `Rotate`；其余 6 个工具栏按钮保留 18px 矢量图标，1:1 仍为文字标签。
6. **滚轮对齐 host-ui**（QEMU 实拍发现并修复）：初版 `scroll_by` 用 `cur - delta.signum()*32` 立即跳变，方向与 host-ui 及设置页的内核约定相反（真实内核滚轮向下在顶部不动），步长也不及 host-ui。改为「正增量 = 向下滚」，每格 60 逻辑像素（`i-slint-backend-winit` `LineDelta * 60`），并由 `PhotoScrollAnim` 按 Slint `Flickable` 桌面端 `AndroidFlick::new_with_distance` 曲线 `1 - (1-t)^2.3582`（`r = log10(0.78)/log10(0.9)`，180ms，`PHOTO_SCROLL_CURVE` 1/32 定点表 + 线性插值）从当前视觉位置缓动到夹紧后的目标；`photos_scroll()` 返回插值，`tick` 运行中推送内容区脏区，隐藏缩略图条丢弃缓动；点击/可见矩形按当前视觉偏移计算。
7. **测试**（`crates/aui-desktop/src/tests.rs`）：新增状态、几何、点击命中、滚轮与夹紧、180ms 滚轮曲线与中途续滚、键盘聚焦门控、尺寸动画与脏区、整窗渲染、悬停/旋转/信息栏渲染等用例；本轮滚轮修复后更新旧断言并新增 `photos_viewer_wheel_scroll_matches_slint_flickable_animation`。
8. **预览区滚轮缩放**（2026-12-24 用户追加，host-ui 原型无此交互）：`on_wheel` 的 `App::Photos` 分支保持缩略图条视口内 60px/格滚动不变；指针位于预览区时把滚轮接到既有 `photos_action(ZoomIn/ZoomOut)`：向上（负增量）放大、向下缩小，每格 ×1.25 / ÷1.25，一次事件最多按 32 格处理，复用 Q10 0.25×..4× 夹紧、180ms ease-out 尺寸缓动与内容区脏区；夹紧到上下限后 `photos_action` 返回空更新并终止循环。隐藏缩略图条时原缩略图条区域并入预览区，同点滚轮改为缩放。新增 `photos_viewer_wheel_zooms_preview_while_strip_keeps_scrolling` 覆盖方向、125% 缓动、80% 缩小、缩略图条隔离、400%/25% 夹紧、隐藏条后的预览命中与无时间源立即落位。

## 验证

- 宿主机：`cargo test -p aui-desktop` **123 passed / 0 failed**（本轮改后为 122，收尾并行会话再增 1 条后同树 123；只改 `paint.rs` 旋转按钮绘制与字体资产，未新增测试）；`cargo test -p aui-text` **68 passed / 0 failed**；`python tools/gen_aui_ui_font.py --check` 资产一致（3906 字形、1,038,632 B）。
- 基线：与并行会话合并后 `docs/BASELINE.md` host_tests **1448**、fuzz 6、checks 56；`docs/baseline-snapshot.json` 已对齐（`gen_baseline_snapshot.py --write` / `--check`）。
- 内核与镜像：`cargo build --target x86_64-unknown-none -p aurora-kernel --features live-iso,desktop-ui` 成功；最新桌面内核 ELF **48,980,592 B** sha256 `2e0802e3c59e47797c5402d1ec16b5fbb745aa2553f893b1b618f68b9eee6cd2`，`.scratch/iso810-desktop.sh` 重打 ISO **52,944,896 B** sha256 `f0031bee457c5747cb12ec9126d1766b1948c67a0c58f277021dbebc6831d62e`（含本轮 ↻ 文本字形修正；此前滚轮修复版 ELF 47,726,816 B sha `ce4ea33d…` / ISO 51,691,520 B sha `dc577268…`，矢量图标中间版 ELF 48,870,976 B / ISO 52,834,304 B sha `0a7db724…`）。
- QEMU/OVMF/KVM（1280×800，`.scratch/verify_photos_behavior.py`）实拍 12 张 `desk803-photos-*.png`：`default` / `select3` / `zoom125` / `rot90` / `info` / `key-equal` / `key-rot` / `key-right` / `scrolled` / `select-night` / `nostrip` / `hover-next`，`has_ready True panic False`。滚轮向下 14 格后 `photos-scrolled` 显示最大滚动（原型/晨光/深海/森林/夜空），点击 (292,450) 后 `photos-select-night` 选中夜空并显示 8/8 与底部「夜空 · 2880×1800 · JPG · 2.7 MB」，确认方向、60px 步进与视口裁剪生效；工具栏、键盘、悬停箭头、信息栏、旋转、缩放、隐藏缩略图条逐张核对通过。↻ 图标修正后用 `.scratch/shot_photo_icon.py` 重拍 `desk803-photos-icon-fix.png`（`ready 4.00s`、`panic False`）：旋转按钮内为完整圆环箭头字形（`↻`，与 host-ui `photos-app.slint:113` 的 14px 文本一致），与其它工具栏按钮 26px 高按钮内垂直居中，无残缺小「U」或矢量糊团。
- 静态门禁：`PYTHONIOENCODING=utf-8 PYTHONUTF8=1 python tools/aurora.py check` **56/56 ok**，0 FAIL。
- 滚轮缩放追加后：`cargo test -p aui-desktop` **124 passed / 0 failed**；内核 `--features live-iso,desktop-ui` 重建 ELF **49,052,528 B** sha256 `5719f26a96fb81d7274d43edd609cd3b8e0cbdb21a6286c52a60ec0a621b427e`，`.scratch/iso810-desktop.sh` 重打 ISO **53,016,576 B** sha256 `9aa204cdaf69808d0e0fc6f1a6de20635d4be4dd5fe3a28452cf07be48bd36de`。QEMU/OVMF/KVM `.scratch/verify_photos_wheel.py`（`ready 3.80s`、`panic False`）实拍 5 张：`desk803-wheel-100`（100%）→ 预览区滚轮向上 1 格 `desk803-wheel-125`（工具栏 **125%**，图片等比放大）→ 再 1 格 `desk803-wheel-156`（156%）→ 向下 2 格 `desk803-wheel-100-back`（回到 100%）→ 指针移到缩略图条滚轮向下 4 格 `desk803-wheel-strip-scroll`（缩略图滚到 原型/晨光/深海/森林/夜空，工具栏仍 **100%**，确认条内滚动与预览缩放的区域隔离）。

## 未做与边界

- 未实现 Slint Flickable 的拖动滚动、惯性/回弹与触控板多相滚动（桌面端非 iOS 默认不启用 bounce；本轮只做滚轮、180ms 缓动与硬夹紧）。内核在一次桌面循环里累计的多格滚轮按总增量 ×60 起算，Slint 则逐事件从当前视觉位置续滚；正常逐格触发时两者一致，快速连滚会有细微差别。
- 8 张图是 host-ui 同款程序生成渐变演示图，未读取真实文件系统图片，也未做缩放缓存/真实图片解码；未做高 DPI 或多窗口尺寸（窗口可缩放时的非标准宽高仅由公式兜底，未实拍）。
- 真机 M7、全量判定表、Miri/fuzz 本轮未复跑；AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。