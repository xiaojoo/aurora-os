## Design review — Aurora AUI 桌面（任务监视器 / 设置 / 编辑器）

### Summary

任务监视器的职责是让用户一眼看清 CPU、内存、磁盘、网络、GPU 与进程，并在一屏内完成右键操作；它的设计主张是「深色仪表台 + 高密度进程表 + 右侧本机配置卡」，签名元素是顶部五联指标条与侧栏同色系的硬件卡片。评审前评为 **Critical issues**：深色三级文字、强调色小字与编辑器浅色语法 token 在真实背景上低于 WCAG AA 4.5:1；修复后评为 **Good**，无开放 Critical，仍有 2 项 High（Terminal/Editor 紧凑三点命中区 12×12、缺少系统读屏语义与完整键盘遍历）与若干 Medium 待办。所有对比度数字来自对主题 token 的 Python WCAG 计算与宿主断言，界面状态来自 QEMU/OVMF r12 实拍（1280×800），不是对截图颜色的目测。

### Critical

**1. 深色主题次级/三级文字与强调色文字对比度不足 — `[已修复]`**

- **What**：修复前 `T_TX3=#6B7686` 在 `T_BG0 #070A11` 仅 4.30:1、在 `T_BG2 #121722` 3.89:1、在 `T_BG3 #1B2230` 3.46:1、在 `T_BTN_HOVER #2C3547` 仅 2.67:1；强调色 `#3D5AFE` 直接当小字时在 `T_BG2` 3.49:1、在 `T_BTN #232B3A` 2.77:1；强调色填充配近黑字 `#0A0A0A` 在 `#3D5AFE` 上仅 3.86:1。
- **Why**：`accessibility.md › Vision` 给出 WCAG Level AA 对照（17 pt 及以下文本 4.5:1）并写道 "Use recommended defaults for custom type sizes."；`dark-mode.md › Dark Mode colors` 要求 "Aim for sufficient color contrast in all appearances."，并建议小字争取 "strive for a contrast ratio of 7:1, especially in small text"；`color.md › Best practices` 提醒 "Avoid using the same color to mean different things."，强调色同时承担文字与填充底会让语义和可读性一起失守。
- **Fix**：`lib.rs` 将 `T_TX2` 从 `#A5B0C3` 提亮为 `#AEB9CC`（8 个深色表面 6.22–10.01:1），`T_TX3` 从 `#6B7686` 提亮为 `#96A1B3`（4.71–7.59:1，最低为 `T_BTN_HOVER` 的 4.71:1）；新增 `accent_ink(accent)` 返回 `[#91AAFF, #60A5FA, #F5A524, #A78BFA]` 专供深色表面上的文字/图标（最低 4.52:1，最高 8.78:1）；新增/修正 `on_accent(accent)` 专供强调色填充底上的文字、图标与选中态（`#3D5AFE` 配白 5.13:1，`#60A5FA/#F5A524/#A78BFA` 配近黑 7.79/9.70/7.27:1）；`ACCENT_DARKS[0]` 改为 `#2F49D8`，四档深强调色配 `on_accent` 为 6.85/8.66/8.54/5.35:1。`paint.rs` 与 `paint/settings_pages.rs` 的强调色文字/图标统一切到 `accent_ink`，强调底上的字/图标统一切到 `on_accent`，`C_WHITE` 只保留在壁纸图与滑块白芯等非文字场景。新增 `dark_theme_text_and_accent_contrast_meet_wcag_aa` 对 3 档文字 × 8 个表面、4 档强调色 × 8 个表面及 8 个填充底逐一断言 ≥4.5:1。

**2. 编辑器浅色主题小字与语法色低于 4.5:1 — `[已修复]`**

- **What**：保持用户指定的 IntelliJ Light（ADR-814 §8）时，原 token 在纯白 `ED_ISLAND` 上：`ED_FG_SUBTLE #A4A9B3` 2.36:1、`ED_GUTTER #9AA0AA` 2.63:1、`ED_RUN_GREEN #59A869` 2.90:1、`TOK_COMMENT #8C8C8C` 3.36:1、`TOK_ANNOTATION #9E880D` 3.51:1、`TOK_DOC #628A65` 3.93:1、`ED_CLI_MUTED #7A7E85` 4.08:1、`ED_ACCENT #3574F0` 4.28:1；仅 `ED_FG_MUTED #6B7280`（4.83:1）达标。
- **Why**：`accessibility.md › Vision` 的 4.5:1 下限同样适用于内容区的小号语法文字；`typography.md › Ensuring legibility` 要求 "Test legibility in different contexts."；`color.md › Inclusive color` 提醒 "Avoid relying solely on color to differentiate between objects"，低对比度语法色会让颜色成为唯一区分手段。
- **Fix**：在不改变 IntelliJ Light 白底观感的前提下压深 token：`ED_FG_MUTED=#525B68`、`ED_FG_SUBTLE=#606875`、`ED_GUTTER=#606975`、`ED_ACCENT=#295FCE`、`ED_RUN_GREEN=#37824C`、`ED_CLI_MUTED=#888C94`；`ed_syn_color` 的 `TOK_COMMENT=#667079`、`TOK_DOC=#4D764F`、`TOK_ANNOTATION=#7A6800`；`ed_lang_color` 的 JavaScript=`#7A6800`、Plain=`#6A7380`。纯白岛上对应读数提升为：`FG_MUTED` 6.87、`FG_SUBTLE` 5.62、`GUTTER` 5.56、`ACCENT` 5.80、`RUN_GREEN` 4.71、`COMMENT` 5.05、`DOC` 5.22、`ANNOTATION/JS` 5.52、`PLAIN` 4.80、`FG2` 7.56。新增 `paint::tests::editor_light_tokens_meet_wcag_aa` 守住白底编辑岛下限。

### Improvements

**1. 监视器服务 / 启动 / 连接 0 行时只剩表头，没有空状态引导 — `[已修复]` · High**

- **What**：修复前三个列表页在 0 行时只有表头与一大片空白（r11 ISO 的连接页实拍为 0 行空表），用户不知道是「尚未加载」「没有数据」还是「加载失败」。
- **Why**：`writing.md › Best practices` 要求 "Provide clear next steps on any blank screens."，并建议空状态说明下一步而不是只留空白。
- **Fix**：新增 `paint_monitor_empty_state`：列表区中心画 48px `C_BG3` 圆底、24px `accent_ink` 图标、居中标题（`C_TX`）与提示（`C_TX3`）。服务页 `Icon::Gear`「暂无服务 / 系统启动服务后会显示在这里」；启动页 `Icon::Power`「暂无启动项 / 检测到启动项后会显示在这里」；连接页 `Icon::Globe`「暂无连接 / 当前没有活动连接，建立网络连接后会显示在这里」。宿主 `monitor_empty_lists_show_hig_empty_state` 逐页断言图标、圆底、标题与提示像素；QEMU r12 实拍 `iso846-mon-conns-empty.png` 验证 live 连接页 0 行空状态。

**2. 标准窗口左上三点命中区 12×12，低于 macOS 最小 20×20 — `[已修复]` · High**

- **What**：`caption_btn_rect` 在默认窗口按钮样式下原本返回与视觉圆点相同的 12×12 命中区；圆点 20px 步长放置，点与点之间的 8px 空隙完全不可点，手抖或触控用户很容易点空。
- **Why**：`accessibility.md › Mobility` 写道 "Offer sufficiently sized controls."，并给出 macOS 默认 28×28 pt、最小 20×20 pt；该页还强调控件间距与尺寸同样重要。
- **Fix**：新增 `WINDOW_DOT_HIT_W=20`、`WINDOW_DOT_HIT_H=24`，标准窗口三点以视觉圆点中心为基准把命中区扩到 20×24（视觉圆点仍 12px、中心不变、相邻 20px 步长首尾相接不重叠）；命中判定统一走 `caption_btn_rect`，无需改绘制。宿主 `window_dot_hit_area_meets_hig_minimum_without_moving_visuals` 校验三点中心与 ≥20×20，并点击视觉圆点外 `+9/+11` 成功关闭文件窗口；QEMU r12 中点击 monitor 视觉圆点外、扩展命中区内的 `(137,90)` 成功关闭监视器（`iso846-monitor-closed-by-hit.png`）。

**3. Terminal / Editor 紧凑三点仍为 10px 视觉、12×12 命中 — `[待办]` · High**

- **What**：终端与编辑器的三点并入 tab 栏/menu bar 左端，`TERM_DOT=10`、`TERM_DOT_PITCH=13`，命中区仍按 `hit=12` 返回；两处都低于 20×20，且 13px 点距无法在不移动视觉圆点的前提下容纳 20px 宽且互不重叠的命中区。
- **Why**：同 `accessibility.md › Mobility` 的 "Offer sufficiently sized controls." 与 macOS 最小 20×20 pt。
- **Fix**：后续需要把两处点距放大到 ≥20px（或把三点移入独立的 20×24 命中槽），同步更新 ADR-814/827 固定的 tab 栏与菜单栏几何、像素测试与截图；本轮保留现有紧凑视觉，不破坏用户已确认的编辑器顶栏布局，并把该 trade-off 记入 ADR-846。

**4. 平台层无读屏语义、完整键盘遍历与文字缩放 — `[待办]` · High**

- **What**：AUI 是自研 no_std Rust 像素绘制界面，没有辅助功能树/读屏桥接、没有统一的可见键盘焦点环与全量键盘遍历验证，也没有用户可调文字缩放。本次 QEMU 验证只覆盖鼠标点击与截图，不能据此宣称键盘可完成全部任务。
- **Why**：`accessibility.md › Vision` 要求 "Support larger text sizes." 并为 VoiceOver 描述界面；`accessibility.md › Speech` 要求 "Let people use the keyboard alone to navigate and interact with your app."；`cross-platform.md › Conventions to check` 也把菜单栏、标准快捷键、hover/pointer 反馈列为桌面必查项。
- **Fix**：另立 ADR 在 AUI 核心层定义焦点顺序、可见焦点环和控件 `role/label` 元数据，提供 UI 字号缩放 token，再进行键盘-only 与读屏等价性验证；在此之前报告只对颜色、空状态与标准窗口命中区给出已验证结论。

**5. 编辑器浅色 token 在选中/激活的非纯白底上仍有低于 4.5:1 的项 — `[待办]` · Medium**

- **What**：纯白 `ED_ISLAND` 已全部 ≥4.5:1，但在活动工具窗底 `ED_TOOLACT #D6E4FF` 上 `ED_FG_SUBTLE #606875` 4.39:1、`ED_GUTTER #606975` 4.34:1、`TOK_COMMENT #667079` 3.94:1、`TOK_DOC #4D764F` 4.08:1、`TOK_ANNOTATION/JS #7A6800` 4.31:1；在树选中底 `ED_TREESEL #E8F0FE` 上 `TOK_COMMENT` 4.23:1、`TOK_DOC` 4.38:1。
- **Why**：`accessibility.md › Vision` 的 4.5:1 适用于文本实际所在背景；`color.md › Inclusive color` 提示低对比度会让内容难以辨认。
- **Fix**：为选中/激活底引入更深的 token 变体，或在这些底上不使用 muted 语法色；本轮为保留用户指定的 IntelliJ Light 调色板未再压深，列为后续 Medium。

**6. 监视器右键菜单把不可用项置灰而不是隐藏 — `[待办]` · Low**

- **What**：Argus 13 项主菜单与二级 flyout 在无子节点、无对应能力时仍显示条目并置灰（ADR-845 行为）。
- **Why**：`context-menus.md › Best practices` 写道 "Hide unavailable menu items, don’t dim them."（macOS 仅对剪切/拷贝/粘贴例外）。
- **Fix**：这是有意的平台取舍——用户明确要求保留 Argus 13 项与禁用置灰语义；若后续以 Apple HIG 优先，可在 live/无能力场景隐藏不可用项，仅保留演示模式完整菜单。

**7. 底部状态栏承载动作反馈与提示 — `[待办]` · Low**

- **What**：复制 PID、优先级未提供接口等反馈写在监视器底部状态栏；窗口被移动时底边可能移出屏幕。
- **Why**：`layout.md › Platform considerations` 提醒 "Avoid placing controls or critical information at the bottom of a window."；`feedback.md › Best practices` 建议 "Consider integrating status feedback into your interface."，让反馈贴近触发项。
- **Fix**：底栏继续只放计数等次要状态；动作结果同时在右键菜单附近或选中行上给一个短暂可见反馈，避免关键提示只出现在底边。

### Craft notes

- **设计主张与签名元素**：它不是通用深色仪表盘模板——五联指标条复用同一组语义色，并把同色系圆角图标带入右侧「本机配置」卡片，形成一眼可辨的「Aurora 仪表台」节奏；设置页用大图标 + 分组卡片延续 host-ui 的侧栏语言，编辑器保持 IntelliJ Light 白底与淡蓝选中条，和深色外壳形成清晰的功能分区。这些是有理由的产品选择，不需要为了「更像 Apple」抹平。
- **层级与克制**：监视器把摘要指标放在最上方、表格占主区、操作提示靠右下，符合先扫读后操作的动线；`layout.md › Visual hierarchy` 也强调 "Align elements to make them easier to scan, and use indentation to convey hierarchy."。本轮修完对齐与对比度后，画面里没有需要再拿掉的多余装饰；「操作提示」卡是按用户此前截图要求保留并对齐的辅助信息，不再增加第二块同类提示。
- **仍需克制的地方**：设置页总览卡片信息密度较高，后续若增加新能力，优先放进已有分组而不是继续加卡片；编辑器顶栏已有搜索与运行胶囊，新增入口前先检查是否可并入右键或菜单。

### What works

- **窗口状态可辨**：主/键窗口三点为红黄绿，非键窗口自动转灰，和 `windows.md › Desktop (macOS)` 所述 "key window uses color in the title bar options" / "inactive windows and main windows that aren’t key use gray in these options" 一致；r12 实拍中关闭监视器后露出的编辑器即呈灰色三点，说明状态切换生效。`designing-for-macos.md › Best practices` 也要求让用户自由移动、缩放、隐藏窗口，现有自绘窗口保留拖拽缩放与最大化。
- **右键菜单结构与平台一致**：Argus 进程菜单的分隔条把 13 项分成不超过约三组，子菜单只有一层，复制/优先级飞出来自父项悬停或点击，符合 `context-menus.md › Best practices` 的 "keep them to one level"；复制、优先级、详情等动作后都有底部通知，对应 `feedback.md › Best practices` 的即时反馈。
- **语义色不再混用**：修复后强调色文字用 `accent_ink`、填充底上用 `on_accent`、普通文字用 `T_TX/T_TX2/T_TX3`，同一颜色不再同时承担「可点文字」和「装饰填充」的冲突角色；这是 `color.md › Best practices` 的核心意图。
- **空状态文案短而可行动**：三个列表页统一用「图标 + 标题 + 一句解释」，连接页实拍文案明确告诉用户建立网络连接后会出现，没有出现「出错了」「未知错误」这类无信息文案。
- **布局密度与信息层级**：顶部五联指标卡、进程表与右侧配置卡共享同一 12px 间距节奏；历史页统一 `C_BG2` 背景铺满卡片间隙（ADR-844）后不再出现「底板套底板」的层级噪音。

### Platform notes

- **框架映射**：Aurora AUI 不是 AppKit/SwiftUI/Electron 应用，而是自研 no_std Rust 像素绘制 UI，运行在 QEMU/OVMF 的 Aurora OS 桌面上。按 `cross-platform.md` 的映射，这里把「semantic colors」落成 `T_*`/`accent_ink`/`on_accent` token，把「window controls」落成自绘三点，把「context menus」落成自绘 `CtxMenu`；因此本报告是 HIG 设计原则审查，不是原生 Apple 平台合规声明。
- **外观模式取舍**：系统外壳固定深色、编辑器固定 IntelliJ Light（ADR-814 §8，用户明确要求）。这与 `dark-mode.md › Best practices` 的 "Avoid offering an app-specific appearance setting." 和 "Ensure that your app looks good in both appearance modes." 有张力；当前按用户偏好保留，若未来内核提供系统外观切换，需重新评估编辑器是否跟随。
- **字体与尺寸**：界面使用自绘位图字体，不是 SF Pro；`typography.md › Ensuring legibility` 给出的 macOS 默认 13 pt、最小 10 pt 无法直接按 pt 度量，当前只能从像素高度与截图可读性判断，属于未度量项；本轮未改字体渲染。
- **菜单禁用态**：保留 Argus/Windows 的「禁用置灰」而不是 HIG 的「隐藏不可用项」，这是用户要求的桌面产品语义，已在 Low 发现中记录。
- **验证与边界**：本报告只覆盖桌面外壳、监视器九页、设置页与编辑器浅色主题的静态视觉与基础点击；服务/启动空状态由宿主测试覆盖（live 盘有真实服务/启动项，QEMU 只实拍到连接页空状态）。未验证：真实显示器/高 DPI、系统外观切换、读屏与键盘-only 全流程、动态文字缩放、真机 M7、全量判定矩阵、Miri 与 fuzz（本轮未重跑）。