# ADR-822: AUI 四向拉伸指针与可点击控件手形指针

状态：已采纳（2026-12-24，ADR-821 后窗口/控件指针反馈）

## 背景

ADR-821 让窗口边缘/四角可以拖拽调整大小，但指针只有固定的 Windows 箭头，用户无法从指针判断当前可拉伸方向；同时设置页按钮、开关、下拉框、分段控件、侧栏项、图片查看器工具栏与 Dock 槽位等可点击控件也没有手形指针反馈。

## 决策

1. **指针形状枚举**（`crates/aui-desktop/src/lib.rs`）：新增 `CursorShape { Arrow, Hand, ResizeH, ResizeV, ResizeNwse, ResizeNesw }` 与 `cursor_shape_for_edges(RESIZE_* 位掩码)`：单边左右→水平双箭头、单边上下→垂直双箭头；左上/右下→NW-SE 斜向双箭头；右上/左下→NE-SW 斜向双箭头；无掩码→箭头。
2. **形状判定优先级**：`Desktop::cursor_shape()` 先看正在拖拽的 `resize/resize_edges`（按住后指针离开边缘仍保持该方向），再看当前顶层窗口的 `win_resize_edges`（悬停边缘/四角立即显示对应方向），最后看本帧绘制期间登记的 `hover_clickable`（手形）或回退箭头。弹层（启动器/控制中心/右键菜单/下拉）打开时窗口命中不登记，下拉项与 Dock 自带命中不受影响。
3. **可点击命中登记**：新增 `Desktop::hover_clickable: Cell<bool>`、`note_clickable`、`note_window_clickable`（限最顶层窗口且无弹层遮挡）、`note_settings_clickable`（把 `ScrollTarget` 虚拟坐标 y 减去 `settings_scroll` 换算到屏幕，并限主内容区/最顶层 Settings）。`Desktop::render` 每帧开始清空，由控件绘制函数在指针落入矩形时置位；`paint::render` 末尾 `draw_cursor_shape(..., d.cursor_shape())` 直接使用本帧结果。
4. **登记范围**：设置页所有 `link_btn` 按钮（含恢复默认壁纸/设备/网络/管理用户/默认项/软件中心/取消保存/防火墙/添加规则/阻止允许/添加/完成/恢复预设/添加磁盘/快照/卸载权限/检测/查看/新建编辑删除等）、`draw_row_ctl` 的 Toggle/Select/Seg、显示页壁纸与强调色色块、输入框清除 ×、设置搜索清除 ×、侧栏 12 个导航项、面包屑返回、二级页面按钮、展开的下拉浮层每一项；窗口标题栏三键（圆点/三键）；Dock 槽位与 Windows 任务栏 8 个槽位；图片查看器工具栏 8 键、预览左右箭头、可见缩略图。输入框本体与滑块保持箭头（与主流桌面一致）。
5. **脏区与形状刷新**：`cursor_rect` 扩为热点外接范围 `x-12..x+16、y-12..y+22`（箭头仍从热点向右下展开；手形拇指向左、拉伸箭头以热点居中）。`merge_cursor_move` 在指针位置未变时也推当前 `cursor_rect`，保证点击改变控件/弹层状态或进入/退出拖拽后，下一帧重画指针区并重新登记命中；位移时仍合并新旧矩形一次重画。
6. **矢量绘制**（`crates/aui-desktop/src/paint.rs`）：沿用 8×8 子采样 + 白色剪影/外侧 1px 黑描边解析多边形。拉伸箭头为 18×8px 单多边形双头箭头（水平后旋转/镜像 45° 得四向）；手形为食指、中指、无名指、小指、手掌、拇指 6 个多边形并集（指间留 0.8px 缝形成黑分隔线），热点在食指指尖中心。保持零浮点、零堆、零 `unsafe`。
7. **测试**：`tests.rs` 新增 `cursor_shape_tracks_resize_edges_and_clickable_hover`（8 种掩码、Dock 槽位手形、设置侧栏手形、页头空白箭头、四边/四角形状、按下拖离边缘 60px 仍保持水平双箭头）；`paint.rs` 新增 `cursor_hand_and_resize_arrows_keep_expected_directions`（手形五指/指缝、四向箭头朝向与反向透明采样、光栅化包络与光标矩形边界）。

## 验证

- 宿主机：本轮落地时 `cargo test -p aui-desktop --lib` **119 passed / 0 failed**（新增 2 条）；收尾时并行会话又并入 3 条，同一命令 **122 passed / 0 failed**。
- 内核与镜像：`cargo build --target x86_64-unknown-none -p aurora-kernel --features live-iso,desktop-ui` 成功，ELF 48,980,592 B sha256 `2e0802e3c59e47797c5402d1ec16b5fbb745aa2553f893b1b618f68b9eee6cd2`；重打 ISO 52,944,896 B sha256 `f0031bee457c5747cb12ec9126d1766b1948c67a0c58f277021dbebc6831d62e`。`aurora.py check` 56/56 ok。
- QEMU/OVMF/KVM（1280×800，`.scratch/verify_cursor_shapes.py` + 5× 裁剪拼图 `.scratch/desk822-cursor-contact.png`）：箭头/下拉/分段/开关/侧栏/标题栏红点显示手形；右/左边缘水平双箭头、上边缘垂直双箭头、右下 NW-SE、左下 NE-SW；真实按住右边缘向内拖 60px 与按住右下角斜向内拖时指针保持对应双箭头。
- 基线：本轮 `aui-desktop` 宿主测试 117→119（+2）；收尾时并行会话同期也在加用例，仓库 `host_tests` 基线最终对齐实际 **1447**，`tools/gen_baseline_snapshot.py --write` 重生 `tests=1447 fuzz=6 checks=56`。

## 未做与边界

- 文件列表行、编辑器菜单/工具栏按钮、启动器磁贴、控制中心磁贴、任务栏托盘按钮、桌面图标与右键菜单项未登记手形；输入框文本区与滑块保持箭头。
- 系统没有真实指针形状协议，形状由桌面自绘光标决定；仅覆盖 `aui-desktop` 桌面环境，不涉及真机 USB 鼠标/其他系统。
- 手形为 1× 像素等价解析矢量，未按高 DPI/缩放因子重采样；斜向拉伸箭头为 18px 轮廓，未做平台级指针主题。
- 真机 M7、全量判定表、Miri、fuzz 本轮未复跑；未新增 syscall/堆/`unsafe`，未改锁序与驱动语义；AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。