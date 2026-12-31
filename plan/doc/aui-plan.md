# Aurora OS 自研 AUI 与主流图形框架的差距及改进方案

**评审基线**　`aurora-os` 的 `ecee4d84`　·　**显示进展对照**　另一份本地主仓的 `edb973ce`　·　**交付范围**　分析、可复现样例和实施计划

## 实施进度（2026-12-31）

**[P2 保留客户进程，只重启窗口服务](#p2-保留客户进程只重启窗口服务2026-12-31)** 的 43 帧归档已通过复核。两个客户保留原进程和四张源表面，在服务换代后各拒绝两张旧确认和两张旧释放，双缓冲的两个槽都成功重画。三轮 KVM 采集各 189/189，43 张回放图和 3 张设备图逐字节相同。**[持续写入问题已登记，暂停测试](#p2-持续写入与拼接帧风险)**。后续先推进键鼠交互、映射容量与统一输出。

| 工作包 | 状态 | 已验证的范围与证据 |
|---|---|---|
| P0-1 编辑器内容保护 | 宿主回归通过 | [剪切、撤销与保存点](aui-review/p0-1.md)覆盖 511/512/513 字节、跨汉字边界、2,048/2,049 字节和重做分支。超限拒绝时保留原内容与历史。见[独立复测](aui-review/results-p0-1.txt)。 |
| P0-2 字形与回退 | 核心验证通过 | [13 个应用标题](aui-review/results-verified.txt#L17)和 1,030 个可见码点均覆盖两种字重。[替代框与命中测试](../aurora-os/build/aui-align/kfCOm4xb/desktop.log#L446)通过。内存副本移除“浏”后，[检查器](../aurora-os/tools/gen_aui_ui_font.py#L121)准确报告文案位置及两个缺失字重。 |
| P0-3 包装目标与混色 | 核心验证通过 | [计数和裁剪的两种嵌套顺序](aui-review/results-verified.txt#L27)保持像素一致。[非对称色向量](aui-review/probe.rs#L374)覆盖 alpha 为 0、1、127、128、254、255 的情况。 |
| P0-4 提交、调度与溢出 | 核心验证通过 | [错误、零提交与短提交](aui-review/results-verified.txt#L33)均保留待提交批次。带时钟的 `tick_at` 在连续输入 1,000 轮中提交 58 次。第 17 条命令触发[溢出标记](aui-review/results-verified.txt#L30)。 |
| P1-1 编辑器保存 | 同步另存验收通过 | 在 `/w` 新建副本，从文件管理器重开，退出后独立读盘一致。[保存验收](aui-review/p1-1.md)覆盖只读、短写与过期回执。后台异步写盘、原地替换和掉电恢复未验证。 |
| P1-2 辅助功能设置页 | 试点验证通过 | [13 项 × 3 档缩放](../aurora-os/build/aui-align/kfCOm4xb/desktop.log#L643)覆盖命中、焦点和语义动作。[三张基准图](../aurora-os/build/aui-align/kfCOm4xb/golden.log#L415)比对通过，开关圆点平移 1 像素的[反例](../aurora-os/build/aui-golden/toggle/first.txt)检出 36 个差异像素。 |
| P1-3 字素与输入法 | 编辑器核心与普通 Live 通过 | [统一输入与回放](aui-review/HANDOFF.md)覆盖布局切换、候选、独立撤销与重开。 [组合字符、旗帜与连字表情](aui-review/results-verified.txt#L8)可整簇删除。[编辑器和查找框测试](../aurora-os/build/aui-align/kfCOm4xb/desktop.log#L580)覆盖候选定位、连续确认 100 次、单次撤销和取消。 |
| P1-4 任务栏玻璃缓存 | 宿主预热场景通过 | [322 步回放](../aurora-os/build/aui-appendix/eeLive3S/glass.log)前后台与参考帧均无差异。预热后模糊采样降至 0，P95 从 10.646 降至 8.684 ms。每步强制失效时 P95 上升。 |
| P2 双客户合成 | **部分通过** | 内核代行服务的 25 帧回归包括[中断五帧](aui-review/p2-abort.png)、[丢回执六帧](aui-review/p2-loss.png)、[连续拒绝六帧](aui-review/p2-retry.png)和[原八帧](aui-review/p2-composite.png)。 |
| P2 单窗服务 | **专项通过** | [服务三帧](aui-review/p2-service.png)与原 25 帧同次启动采集。还原和复跑同版各 189/189。[12 份记录](aui-review/p2-service.txt)含 5 个有效负样本、1 个排除轮和普通 framebuffer 对照。 |
| P2 独立服务合成双窗 | **专项通过** | [双窗六帧](aui-review/p2-live.png)覆盖服务中断与两客户显式重连。[八次票据故障](aui-review/p2-interface.md#单项故障与预期阶段)均按客户、操作和帧阶段单独检出。 |
| P2 原客户存活 | **专项通过** | [换代七帧](aui-review/p2-stay.png)覆盖服务重启前后旧屏、四槽回收与两次实画复用。[十次启动](aui-review/p2-stay.txt)含五项预期故障。 |

表中“通过”限于所列场景。第 1–5 节保留原评审的故障样例和设计依据，第 6 节按版本记录 P2 试验。[第 7 节](#7-建议实施顺序与工作量)的人日为原始估算。复跑当前工作区时使用[附录](#附录如何复核本报告)的 `--verify` 模式。

## 原评审基线与优先级

原评审时，AUI 已能支撑自研桌面和一组内置应用。评审重点是**同一种操作在不同路径下能否得到可靠、一致、可验证的结果**。例如，原版编辑器对较长的选区执行撤销时可能误删保留字符，原版渲染库给目标加上写入计数后会改变混色结果。这两个问题已有回归验证。

建议保留现有 Rust 软件绘制和局部重绘，在三个位置投入第一批开发资源。

1. **阻止用户内容丢失。** 同时修复超限剪切、超限编辑的撤销、分支保存标记。真实写入得到确认之前，草稿不能提示“已保存”。
2. **让图形和文字结果可检验。** 补上界面实际缺少的字形，规定不同像素格式如何转换，保证计数、裁剪和提交重试不改变帧内容。
3. **用一页设置验证框架能力。** 用同一组控件标识与布局结果驱动绘制、点击、键盘和辅助技术。成功后再迁移文件列表和编辑器。GPU 输出和用户态合成可以独立推进。

| 证据层级 | 原评审结果 | 可得出的结论 |
|---|---|---|
| 宿主库测试 | 18 个库共 990 项通过，0 失败，0 忽略，编译有警告 | 现有用例通过。下文的组合操作仍可复现异常 |
| 桌面公开入口 | 1280 × 800，5 步指针移动、5 步拖动、1 次打开浏览器 | 11 步中局部重绘与独立全屏重绘的差异像素均为 0 |
| 独立库探针 | 对照编辑、字形、颜色、合成、帧提交与事件循环 | 可以明确触发条件，不能外推为所有桌面应用都出现同一故障 |
| 内核与设备 | 登记默认配置 118 个内核用例。原评审未运行 QEMU、真机和完整内核矩阵 | 下述设备验证来自指定版本的仓库记录，无本轮帧率或硬件加速结论 |

[宿主测试汇总](aui-review/host-tests.txt) · [探针输出](aui-review/results.txt) · [探针源码](aui-review/probe.rs) · [运行入口](aui-review/run.py)

## 1. 两条显示路径决定改动应落在哪里

| 路径 | 原评审时的工作方式 | 评审边界 |
|---|---|---|
| 系统桌面 `desktop-ui` | 内核轮询键鼠和时钟 → `Desktop` 修改状态 → `Update` 生成局部矩形 → `paint::render` 绘制到 `FrameTarget` → `Frame::present` | 已有真实桌面、窗口、主题、模糊、编辑器和内置应用。应用拆为库不等于独立进程 |
| 用户程序 `auicalc` | 单个用户进程在 240 × 320 表面内使用控件树、路由、窗口合成，再自行提交表面矩形 | 已证明用户态可运行一段完整路径。尚不能据此认定系统桌面由独立多客户合成服务管理 |
| 独立能力库 | `aui-core` 提供树、布局、差分和绘制契约，`aui-app` 提供事件循环，`aui-compositor` 管理窗口和脏区，`aui-host` 提供宿主目标与记录器 | 单个库可用、示例调用、整个系统采用，三者要分开验收 |

代码入口见 [内核桌面](../aurora-os/kernel/src/main.rs#L4427)、[桌面更新](../aurora-os/crates/aui-desktop/src/lib.rs#L427)、[绘制](../aurora-os/crates/aui-desktop/src/paint.rs#L3005)、[用户态程序](../aurora-os/user/auicalc/src/main.rs#L418) 和 [宿主示例](../aurora-os/crates/aui-host/src/lib.rs#L214)。后文中 `aui-名称/文件` 简写对应 `crates/aui-名称/src/文件`。

### GPU 进度应按版本区分

- **工作区 `ecee4d84`** 的桌面由 CPU 绘制。`Frame` 优先使用 ramfb，也可走 Limine 帧缓冲。双缓冲路径按脏行搬运整行，另有直接写入路径。矩形面积不能直接当作显示传输字节数。见 [frame.rs](../aurora-os/kernel/src/display/frame.rs#L153)。
- **本地主仓 `edb973ce`** 比上述版本多 7 个 GPU 提交。两版本之间 `crates/aui-*` 和 `user/auicalc` 的 Git 差异为空，内核显示代码有变化。主仓 `BACKLOG.md` 的 ADR-910 至 ADR-909 记录了 VirtIO-GPU 2D 资源、scanout 绑定、桌面静态截图、提交矩形合并，以及一万次 1 × 1 提交前后资源计数不变。该记录没有覆盖一万帧复杂桌面动画。
- **3D 验证边界**　主仓已加入 VirGL 特性协商与部分 3D 命令编码。真实 3D 命令执行、GPU 绘制 AUI、动态交互逐帧对账、异步背压及真机性能均需另验。对接时复用主仓 `kernel/src/display/output.rs`、`frame.rs` 与 `submit.rs`，不要依据较早的 [GPU 计划](plan.md) 重做已落地的 2D 工作。

## 2. 与主流框架逐层比较

比较范围是公开接口和可观察行为。未做跨框架同机跑分，也没有依据把 AUI 的成熟度折算成百分比。

| 维度 | 主流方案提供的能力 | AUI 原评审时的差距 | 建议采用的最小改动 |
|---|---|---|---|
| 布局与复用 | [Flutter 渲染树](https://docs.flutter.dev/resources/architectural-overview) 分离布局与绘制。[Slint 布局](https://docs.slint.dev/latest/docs/slint/guide/language/coding/positioning-and-layouts/) 支持嵌套、伸缩和网格 | 有 `ViewTree`、按稳定标识差分、行列、网格和滚动布局。桌面设置仍分别维护绘制行和点击行 | 每项只有一份描述，布局一次，绘制、命中和语义共用矩形 |
| 缩放 | [Qt High DPI](https://doc.qt.io/qt-6/highdpi.html) 区分逻辑坐标与设备像素 | 100%、125%、150% 选项和系统设置快照已有。未发现选项贯穿全部布局、文字与命中转换 | 在窗口边界统一转换逻辑坐标和像素，按相邻边界取整，覆盖鼠标反算 |
| 键盘与焦点 | [Qt 焦点域](https://doc.qt.io/qt-6/qtquick-input-focus.html) 和 [WinUI 键盘交互](https://learn.microsoft.com/en-us/windows/apps/design/input/keyboard-interactions) 区分控件间遍历、组内移动与激活 | 有窗口级焦点、指针抓取和部分文本框焦点。桌面按应用分派按键，缺少可供每页使用的统一遍历和弹层恢复规则 | 设置页先支持 Tab、反向 Tab、方向键、Space、Esc 及可见焦点环 |
| 可访问性 | [Flutter Semantics](https://api.flutter.dev/flutter/widgets/Semantics-class.html)、[Qt Accessible](https://doc.qt.io/qt-6/qml-qtquick-accessible.html)、[WinUI 自动化接口](https://learn.microsoft.com/en-us/windows/apps/design/accessibility/custom-automation-peers) 对外提供节点状态与动作 | 47 个控件名称均能查到角色。静态标签、角色覆盖尚无法让外部消费者获知当前焦点、开关值、层级和可执行动作 | 从真实界面导出节点快照，先接自动化客户端，再接朗读消费者 |
| 文本与输入法 | [Unicode UAX #29](https://www.unicode.org/reports/tr29/tr29-47.html) 定义扩展字素簇。[Qt 输入法事件](https://doc.qt.io/qt-6/qinputmethodevent.html) 区分预编辑与正式提交 | 编辑器按 Unicode 标量处理部分操作。输入法已有候选和组合缓冲，示例词典仅 10 个键，未贯穿桌面输入框 | 统一边界和光标定位，预编辑独立显示，正式提交才入文档和历史 |
| 绘制与性能 | [Qt Quick 场景图](https://doc.qt.io/qt-6/qtquick-visualcanvas-scenegraph.html) 保留图元并合批。[Slint 软件渲染器](https://docs.rs/slint/latest/slint/platform/software_renderer/struct.SoftwareRenderer.html) 支持局部与逐行绘制 | AUI 已有软件目标、绘制命令与局部更新。半透明、包装目标与缓冲格式的行为仍有分歧 | 先用软件结果建立像素标准，再试验缓存、合批和 GPU 后端 |
| 帧生命周期 | [Wayland 核心协议](https://wayland.freedesktop.org/docs/html/apa.html) 分开处理状态提交、帧节流和缓冲释放 | 用户态库的绘制与提交共用脏区列表，实际示例另行提交，缺少多客户缓冲复用协议 | 区分待绘、待提交、已确认、可复用。借鉴各步骤的语义，无需先移植整套协议 |
| 回归与调试 | [Flutter 基准图匹配](https://api.flutter.dev/flutter/flutter_test/matchesGoldenFile.html) 与 [Qt 性能分析方法](https://doc.qt.io/qt-6/qtquick-performance.html) 将画面与耗时分开验证 | 有宿主测试和检查脚本，47 份控件规格中对应基准图均标为待建 | 先做开关、进度条、设置页的固定输入回放，输出首个差异、命中节点与实际图 |

**技术选型建议**　继续以自研 AUI 为默认桌面实现。Slint 的约束布局和软件绘制最适合作为近期参照，Qt Quick 和 Flutter 用于校准复杂控件、输入和测试行为，WinUI 用于校准键盘与辅助技术，Wayland 用于划分窗口系统职责。若考虑更换工具包，先用同一设置页比较二进制增量、峰值内存、字体、输入和后端适配成本。当前没有足够数据支持整体迁移。

## 3. 优先级最高的用户问题

以下是原版复现步骤。剪切、撤销与保存的后续结果见 [P0-1](aui-review/p0-1.md) 和 [P1-1](aui-review/p1-1.md)。字形与输入法的[综合复测](aui-review/results-verified.txt#L17)区分了未消费的旧缓冲和每次确认后取走文本的路径。

### 3.1 剪切可能丢内容，普通删除也能破坏撤销

测试使用合成文本和全新的编辑器对象。下表的粘贴、撤销分别从同一初始内容独立执行。所有剪切操作都返回成功，选区全部删除，操作结束时都没有截断提示。

| 全选内容 | 剪贴板实际字节 | 粘贴后与原文相同 | 单次撤销完整恢复 |
|---|---:|---|---|
| 512 个 `x` | 512 | 是 | 是 |
| 513 个 `x` | 512 | 否 | 是 |
| 511 个 `x` 加一个“中”，共 514 字节 | 511 | 否 | 是 |
| 2,048 个 `x` | 512 | 否 | 是 |
| 2,049 个 `x` | 512 | 否 | 否 |

中文样例保住了 UTF-8 编码边界，却仍然漏掉最后一个字。原因可定位到 [剪贴板](../aurora-os/crates/aui-editor/src/clipboard.rs#L27) 和 [复制与剪切](../aurora-os/crates/aui-editor/src/editor.rs#L1250)。复制在容量不足时截短并设置提示，剪切继续删除整段，[替换操作](../aurora-os/crates/aui-editor/src/editor.rs#L799) 又清掉提示。

**独立验证撤销路径**　用 2,048 个 `x` 加 `Z` 建立文档，在开头插入 `A`，再选中前 2,049 字节，只留下末尾的 `Z`。分别执行剪切和普通向前删除，再撤销一次。

| 操作 | 编辑后 | 撤销返回 | 撤销后 | 未保存标记 |
|---|---|---|---|---|
| 对照组，选中 2,048 字节，保留末尾 `Z` | `Z` | 成功 | 恢复到插入 A 之后，2,049 字节 | 有 |
| 选中 2,049 字节后剪切 | `Z` | 成功 | 空文档，连未选中的 `Z` 也消失 | 无 |
| 选中 2,049 字节后直接删除 | `Z` | 成功 | 同样为空 | 无 |

对照组的初始文本少一个 `x`，两组都保留相同的末尾字符。[历史记录](../aurora-os/crates/aui-editor/src/history.rs#L212) 有 2,048 字节的记录容量限制。超限时记录失败，替换路径仍推进文档和修订号，[撤销](../aurora-os/crates/aui-editor/src/editor.rs#L1303) 还能取到先前插入 A 的记录并应用到现有文本。因此单独增大剪贴板或只拒绝超限剪切，都无法修复普通删除。

**先做最小安全修复。** 写入文档前，先检查操作对应的剪贴板、文档和撤销空间。无法完整提交时，保留原文、选区、光标、旧剪贴板、历史与未保存状态，只返回明确提示。将“按键已处理”和“内容已修改”区分开。需要支持更大编辑时，再实现按组预留、分块记录与整组回滚，不能让用户撤销到半个操作。覆盖快捷键、菜单和右键入口。

### 3.2 保存状态可能与实际内容不符

- **分支冲突已复现。** 输入 A → 标记已保存 → 撤销 → 输入 B。此时正文是 B，`is_dirty()` 却为假。原因是撤销退回修订号，再输入会复用旧保存点的数值。见 [历史状态](../aurora-os/crates/aui-editor/src/history.rs#L96) 和 [编辑版本更新](../aurora-os/crates/aui-editor/src/editor.rs#L820)。
- **保存反馈已复现。** 对无文件的草稿输入 `note` 后按 Ctrl+S，状态从已修改变为未修改，出现“已保存”。该样例中没有任何文件写入方。桌面有[真实文件打开和分页](../aurora-os/crates/aui-desktop/src/lib.rs#L12299)，现有的[副本保存路径](../aurora-os/crates/aui-desktop/src/editor_save.rs#L119)由宿主处理。`/w` 可写、编辑器可打开文件、编辑器能可靠持久化是三项独立能力。
- **改进顺序。** 先让无保存目标的草稿进入另存为或明确提示暂不可保存，保留未保存状态。分开管理“下一唯一修订号”和“当前历史位置”，新分支不得复用保存点。再接入带文档身份、快照版本与请求号的保存请求。仅当前版本完整写入且得到成功回执时清除标记，延迟回执不能覆盖新编辑。
- **验收。** 对照成功、短写、空间不足、只读、保存中继续编辑、切换文档及乱序回执。独立重开文件核对字节。参照 [Qt QSaveFile](https://doc.qt.io/qt-6/qsavefile.html) 的临时写入和最终提交语义，先确认目标卷真实支持的同步与替换能力。若缺少可靠替换，先开放另存新文件，不能宣称断电原子性。

### 3.3 桌面能看到哪些现象

![上方为剪切前后从第 514 列变到第 513 列的编辑器状态栏，下方为浏览器标题中缺失的浏字](aui-review/editor-and-title.png)

图中为公开 `Desktop` 入口生成的内存帧，按整数倍放大并加框。输入 512 个 `x` 后追加 `Z`，全选、剪切、粘贴，结果帧与仅输入 512 个 `x` 的对照帧逐像素一致。与操作前相比，67 个差异像素全部位于状态栏最后一位数字。**截图只能证明显示结果有变化，原文是否完整由 3.1 节的字节比对判断。**

检查 13 个应用标题，Regular 与 SemiBold 两种字重都找不到“浏”（U+6D4F）。打开浏览器后，“研、浏、览”三个连续字格分别有 16、1、15 种颜色。中间 14 × 16 像素区域只有底色，符合[字形查找](../aurora-os/crates/aui-desktop/src/paint.rs#L755)和[文字绘制路径](../aurora-os/crates/aui-desktop/src/paint.rs#L917)的行为。这个样本不代表完整中文覆盖率。

**低成本修复**　从标题、菜单、设置和错误提示提取实际字符，给[字库生成器](../aurora-os/tools/gen_aui_ui_font.py)补充输入。构建时校验两种字重的可见字形，排除空白字符，记录来源与授权。对外部文件中的未知字符绘制可辨认的替代框，统一测量、绘制、选区及光标进宽。删除“浏”的映射后，测试须准确报告字符、文案和字重。

### 3.4 国际化要同时处理输入与编辑

| 单次退格前 | 退格后剩余 Unicode 标量数 | 应验证的编辑行为 |
|---|---:|---|
| 中 | 0 | 普通单字保持现有行为 |
| e 加组合重音 U+0301 | 1 | 按默认扩展字素簇移动、删除和选择 |
| 🇨🇳 | 1 | 不留下半个旗帜组合 |
| 👩‍💻 | 2 | 不留下断裂的零宽连接符序列 |

建议在 [doc.rs](../aurora-os/crates/aui-editor/src/doc.rs#L186) 上增加共用的字素边界查询，仍用 UTF-8 字节偏移存储。使用同版本 Unicode 分段测试数据，统一左右移动、退格、Delete、鼠标命中与选区。字素分段、复杂文字字形塑造、双向排版是不同任务，后两项需要另外选型和验证。

[输入法库](../aurora-os/crates/aui-ime/src/lib.rs#L158) 已有候选、取消与提交。在同一对象上连续输入并提交 `shi`，前 21 次成功，共 63 字节，第 22 次拒绝，组合串仍为 `shi`。这是未消费的 64 字节累计缓冲行为。先让编辑器确认并取走一次提交，明确拒绝、取消、失焦与候选位置。用连续 100 次已确认提交验证无截断、无重复，并要求一次撤销只退回一次正式提交。扩充词库应放在这条路径可用之后。

## 4. 绘制、合成和上屏的具体差距

第 4.1–4.3 节记录原版故障。[修复后的探针](aui-review/results-verified.txt#L27)同时保留了无时钟的 `tick` 对照组和带截止时间的 `tick_at`。连续输入下的提交进展只在后者验证。

### 4.1 计数与裁剪必须保持原始画面

以下为独立库用例。先在蓝色底图上画半透明红，再向旁边的像素拷贝一段图像。比较同一内存目标及其两种包装方式。

| 调用方式 | 半透明混合后的 32 位值 | 拷贝位置的 32 位值 | 解释 |
|---|---|---|---|
| 直接写 `MemoryTarget` | `FF80007F` | `00FF00FF` | 本例的直接路径 |
| 外包 `CountingTarget` | `FFFF0000` | `FF0000FF` | 半透明变为不透明，拷贝点仍为原底色 |
| 外包覆盖两像素的 `ClipTarget` | `FF80007F` | `FF0000FF` | 混色一致，裁剪范围内的图像拷贝未生效 |

[PixelTarget](../aurora-os/crates/aui-core/src/lib.rs#L1816) 为简易目标提供退化实现。[计数包装](../aurora-os/crates/aui-core/src/lib.rs#L1914)和[裁剪包装](../aurora-os/crates/aui-desktop/src/lib.rs#L607)没有转发所有能力，实际触发了默认行为。另一次越界行写入没有落到内存，计数仍增加 2。不能据此判断正在运行的系统桌面整体混色失效，内核 [FrameTarget](../aurora-os/kernel/src/main.rs#L1602) 实现了自己的读回与混色。

**接口修复**　分别转发填充、混色、读回和位图操作。裁掉左边时同步推进源图起点。分开统计请求像素、裁剪后可写像素和后端真实提交字节，无法获得实际写入量时明确标注。用非零源偏移、跨边界、短步长、空交集以及两种嵌套顺序验证。对每个样例，计数开关前后要求输出像素逐个相同。

### 4.2 半透明窗口需要统一的颜色约定

[AUI 渲染库](../aurora-os/crates/aui-render/src/lib.rs#L141) 的预乘 RGBA8888 以最低字节表示 alpha，桌面 `blend_span` 接受最高字节为 alpha 的 ARGB。[合成器的表面说明](../aurora-os/crates/aui-compositor/src/lib.rs#L32)约定预乘 RGBA，但[窗口拷贝](../aurora-os/crates/aui-compositor/src/lib.rs#L708)检查高字节，并对本例中的非零半透明像素直接写入。源码也标明这一段采用简化合成。

把 50% 红色预乘后得到 `80000080`，蓝底为 `0000FFFF`。同库 `blend_over` 得到 `80007FFF`，`Compositor::composite` 得到 `80000080`，与源像素完全相同。这个向量证明两条路径在该样本上不等价。仅凭它不能独立定位所有通道顺序错误。

建议让窗口缓冲显式携带格式、步长单位和预乘状态。绘制命令仍使用预乘 RGBA，桌面 ARGB 在边界转换，最终扫描输出由后端转换。先用 CPU 完成可复核的源覆盖混合。增加 R、G、B、A 互不相等的样本及 alpha 为 0、1、127、128、254、255 的分层测试，验证透明层不改变底图，不透明层完全覆盖。若有后端暂不支持混色，就在接收表面时明确拒绝该格式。

### 4.3 提交失败、输入持续和容量耗尽

| 触发条件 | 原版观察 | 建议的行为与负样本 |
|---|---|---|
| 单个脏矩形，先 `composite` 再 `present` | 合成消费 1 个脏区，随后没有调用提交者。再次加脏区才调用 | 合成产生独立的待提交批次。移除批次传递后，测试应捕获该帧丢失 |
| 对一个待提交矩形返回错误，再返回 `Ok(0)` | 错误后保留 1 个，成功返回零时却清空 | 完整确认才移除。错误、零提交、短提交可重试，重试不能覆盖期间新生成的脏区 |
| 每轮都有一条移动事件，连续 1,000 轮 | `aui-app::Loop` 提交 0 次，仍为脏状态。空闲一轮后才提交 1 次 | 保留短时输入优先，给连续输入设置截止时间。用假时钟验证每次到期且后端可用时均有进展 |
| 向空的 `Rendered` 连续追加 17 个带填充矩形 | 最终保留 16 条命令和 16 个矩形 | 固定容量可保留，溢出应可观察。第 17 条须触发明确错误、分批执行或可验证的降级 |

证据见 [合成](../aurora-os/crates/aui-compositor/src/lib.rs#L661)、[提交](../aurora-os/crates/aui-compositor/src/lib.rs#L901)、[事件循环](../aurora-os/crates/aui-app/src/lib.rs#L226) 和 [命令容量](../aurora-os/crates/aui-widgets/src/lib.rs#L68)。持续输入测试针对库内已有的输入优先策略。系统桌面有自己的轮询与提交逻辑，不能由这个样例推算其真实帧率。

**先实现同步状态转换，再考虑异步。** 将本轮待绘集合冻结为一批，绘制后交给待提交集合，下一轮新损伤单独累积。现有 [Presenter](../aurora-os/crates/aui-compositor/src/lib.rs#L853) 返回矩形数，[内核提交](../aurora-os/kernel/src/display/submit.rs#L169)返回搬运字节数。适配器应校验同一批次在后端合并后的预期字节，不能直接把字节当矩形数。若协议不能确定已完成的子集，保守重试整批不可变内容。未来引入异步后，再区分提交已接受、可请求下一帧、旧缓冲已释放。

### 4.4 局部重绘正确，玻璃面板会扩大工作量

![同一桌面上三次独立的单像素请求。黄色点为请求，框为非零输出覆盖区域](aui-review/glass-coverage.png)

在全零缓冲上，每次只请求一个像素。图中叠加了三次独立测量，亮区为实际覆盖范围，暗区仅作定位。覆盖区域内的颜色均与全屏参考帧一致。

| 初始桌面请求位置 | 覆盖范围 | 非零像素 | 占全屏比例 |
|---|---:|---:|---:|
| 桌面背景 (0, 0) 或 (512, 320) | 1 × 1 | 1 | 小于 0.001% |
| A　右上面板 (1050, 42) | 262 × 128 | 33,536 | 3.28% |
| B　Dock (640, 720) | 578 × 70 | 40,460 | 3.95% |
| C　任务栏 (640, 785) | 1,280 × 36 | 46,080 | 4.50% |

[expand_glass_clip](../aurora-os/crates/aui-desktop/src/paint.rs#L2945) 会把请求扩至相交的玻璃面板，保证[背景模糊](../aurora-os/crates/aui-desktop/src/paint.rs#L1446)能读到新鲜底图。这里统计的是不同输出位置，重复写入、模糊采样、显存搬运和耗时均未计入。直接取消扩区可能产生残影。

另用两份独立桌面状态输入相同事件，每一步比较局部更新累积帧与全屏参考帧。原评审中一次拖动的更新矩形面积和为 453,696，实际改变 326,490 个像素。文件管理器对齐调整后，同一步改变 [326,502 个像素](aui-review/results-verified.txt#L42)，面积和不变。两版的 11 步局部更新均与各自全屏参考帧完全相同。按住不动时仍请求 1,036 像素而画面改变为 0。计数变化见[宿主复核](#当前工作区的宿主回归)。

**原定优化试验顺序**

1. 在不改变像素的前提下，记录输入时间、布局耗时、绘制耗时、模糊耗时、提交耗时、覆盖并集、实际搬运字节和峰值内存。将虚拟机设备等待与应用绘制时间分开。
2. 区分面板背景与前景。光标或文字单独变化时复用可证明有效的背景。背景、位置、主题、缩放或模糊半径改变时使对应缓存失效。缓存无效或空间不足时回到现有完整面板重绘。
3. 先试任务栏一处。按 4 字节每像素，一张 1,280 × 36 的缓存为 184,320 字节。应使用已有预留表面、受限分块或其他经审查的存储，避免给内核小对象分配器增加大块请求。
4. 固定构建配置、分辨率、设备后端和输入轨迹，分冷启动与预热后分别记录中位数、P95、P99。建议首轮目标为前景单独变化时模糊采样量下降至少 50%，全部参考像素一致，且 P95 帧耗时不恶化。若不达标，保留现有绘制路径。

### P1-4 宿主回放

[任务栏缓存](../aurora-os/crates/aui-desktop/src/paint/taskbar.rs#L57)已用于紧密排列的宿主 ARGB 帧。实现保存两张 1,280 × 36 背板，共 **368,640 字节**。空间不足时回退到原有模糊路径。[回放程序](../aurora-os/crates/aui-host/examples/glass.rs#L264)在宿主内存间复制更新行，计时不含设备 I/O、QEMU 等待和参考帧绘制。

**仅前景变化时，预热后的任务栏模糊采样减少 100%，P95 降低 18.4%。** [同一份 release 构建](../aurora-os/build/aui-appendix/eeLive3S/glass-elf.sha256)在 WSL 上回放 1280 × 800 桌面，指针在任务栏内两点间交替移动。下表每行 64 步。冷缓存指每步主动使缓存失效，预热指先画过整屏。采样量为任务栏模糊算法的累计像素读取次数，四组各向前台复制 11,796,480 字节。

| 场景 | 缓存 | 命中 | 模糊采样量 | 中位数 ms | P95 ms | P99 ms |
|---|---|---:|---:|---:|---:|---:|
| 冷缓存 | 关 | 0 | 25,445,952 | 9.172 | 10.392 | 11.587 |
| 冷缓存 | 开 | 0 | 25,445,952 | 9.480 | 11.673 | 14.925 |
| 预热 | 关 | 0 | 25,445,952 | 8.967 | 10.646 | 11.387 |
| 预热 | 开 | 64 | 0 | 7.500 | 8.684 | 10.554 |

[本轮原始读数](../aurora-os/build/aui-appendix/eeLive3S/glass.log)中，冷缓存和设置切换的 P95 均上升。只对预热后前景变化的首轮目标判通过。进程峰值 `VmHWM` 为 20,564 kB，包含两种模式与参考绘制，不能分摊为单档内存增量。缓存的两块背板额外需要 368,640 字节。

开关缓存各 161 步，包含冷缓存和预热各 64 步、单像素裁剪 5 步、原指针与拖窗 11 步、设置遮挡及解除、主题和缩放等 17 步。每步前后台均与独立全屏参考帧一致。[负样本](../aurora-os/build/aui-appendix/eeLive3S/negative/first.txt)翻转预热命中首步前台 (640,785) 的最低位，程序退出 1。[复核器](aui-review/audit_glass.py)重算预热采样和 P95 门槛，逐字节核对[预期图](../aurora-os/build/aui-appendix/eeLive3S/negative/expected.ppm)、[实际图](../aurora-os/build/aui-appendix/eeLive3S/negative/actual.ppm)与[差异图](../aurora-os/build/aui-appendix/eeLive3S/negative/diff.ppm)。[复跑命令](#p1-4-性能回放)保留每次自己的读数。

## 5. 以辅助功能设置页验证框架可复用性

原评审时，辅助功能页的 13 项设置按 5、3、5 分组，绘制和点击处理分别维护顺序与行几何，新增一行就可能出现画面和命中错位。试点已将这一页的控件标识、布局、[语义节点和动作](../aurora-os/crates/aui-desktop/src/settings_access.rs#L272)集中管理。[设置页测试](../aurora-os/crates/aui-desktop/src/tests_settings_access.rs#L57)逐一遍历三档缩放和 13 项设置。

**试点验收标准。** 在保留现有设置存储和视觉样式的前提下，绘制、命中测试、键盘焦点和辅助技术应共用同一次布局结果。下表列出试点目标与反例，已通过的范围见文首进度表。

| 交付物 | 具体实现 | 验收与反例 |
|---|---|---|
| 共享布局 | 复用 [SLayout](../aurora-os/crates/aui-desktop/src/settings_layout.rs#L20) 和现有布局函数，输出可见边界、裁剪边界、交互区域 | 100%、125%、150% 下都能滚动到 13 项，检查中心和相邻边界。插入一行后，其余控件仍命中原标识 |
| 焦点与动作 | 每个窗口有活动焦点域，弹层保存并恢复原焦点。指针、键盘和自动化都调用同一动作 | Tab 与反向 Tab 可往返，禁用或隐藏项跳过，弹层禁止焦点穿透。Space 一次只切换一次，Esc 恢复原焦点 |
| 动态语义 | 在 [A11y](../aurora-os/crates/aui-core/src/lib.rs#L521) 的角色、标签和值之上补充节点身份、父子关系、实时状态、可用动作与屏幕边界 | 自动化客户端仅通过语义节点读取并操作开关，核对界面、模型和状态通知。故意保留旧值后测试须失败 |
| 基准图和诊断 | 复用 [TestTarget 与 RecordingPresenter](../aurora-os/crates/aui-host/src/lib.rs#L115)，冻结时钟、字体、主题、分辨率及输入序列 | 先覆盖开关、进度条、设置页。故意平移开关圆点 1 像素，应生成预期图、实际图、差异图及首个错误坐标 |

**试点范围。** [基准图目录](../aurora-os/docs/ui/golden/)已有开关、进度条和辅助功能设置页三张图。[回放程序](../aurora-os/crates/aui-host/examples/golden.rs#L201)核对像素与提交，开关反例的首个差异坐标为 (96,11)。[47 个控件的角色映射](aui-review/results-verified.txt#L19)是另一项静态检查。其他页面的缩放、控件全集的基准图及实际朗读服务仍需单独验证。

**第二个页面：文件列表（2026-12-31，宿主专项通过）**　[导航实现](../aurora-os/crates/aui-desktop/src/files_navigation.rs)按可见顺序处理 ↑/↓、Home/End、PageUp/PageDown，同步选择和滚动。Enter 只激活视口内的单选项，沿用原有目录和文件打开路径。搜索、路径、重命名和弹层保留原按键归属。[入口测试](../aurora-os/crates/aui-desktop/src/tests_files_navigation.rs)接入前 6 项全部失败，接入后 6/6，桌面库 275/275 → 281/281。复跑：在 `aurora-os` 下执行 `cargo test --offline --locked -p aui-desktop --lib tests_files_navigation::`。局部重绘与全屏对账已从 3 键扩至全部 6 键。隔离副本只丢弃 PageDown 的重绘请求，测试报 `left: 0, right: 1`，还原后通过。宿主用例基线 1899→1905；扣除这 6 个名字后，余下用例名摘要与原快照一致。

**本机归档**　本机取证目录 `aurora-os/build/gpu-verify/tab-g0-CIolrDaV/`。历史 WSL 目录已清理，`history/probes.tar.gz` 按原目录名保存上轮日志、脚本与截图。

**普通 Live 键盘复验（2026-12-31）**　WSL KVM、virtio-vga、1280×800，`live-iso,desktop-ui,virtio-gpu`，ELF `294817ce550a`，DESKTOP-OK，QEMU 0。在隔离盘沿用 [保存探针](aui-review/save_qemu.py) 建立两个不同正文的文件，改用分拍的 QMP 按键重开，逐拍等到唯一选中框出现在预期行。Home、↓、↑、End、PageUp、PageDown、↑ 的零基行号依次为 0、1、0、5、0、5、4。Enter 重开 `NOTE0001.TXT`，返回后仍为 4，↓ 到 5，Enter 重开 `NOTE0002.TXT`。两份正文首行分别匹配保存前截图，关机后 FAT32 读回 `note` 和 `notex`；交换前两张图的反例被拒。证据：WSL `/var/tmp/ab-repro.g3fApgvL/` 下的 `review/files_nav_live.py`、`live1/run-001-gpu/`、`replay_keys.py`。本轮不证明同拍多键、独立语义节点、Tab 焦点域、P2 双客户或真机输入。

**渲染复测边界（2026-12-31）**　六键与普通 Live 的专项证据不变。原 `run.py --verify` 本轮单次通过，但原生 Windows 拖窗循环在逻辑处理器 13 的 `start` 差 23 像素；不链接 Aurora 的整数混色程序也出现偏差。见 [G0 绿色通道隔离](plan.md#L672)。默认全屏仍未稳定，尚未运行本轮完整 KVM 矩阵。

**文件列表焦点与语义动作（2026-12-31，宿主专项通过）**　[文件列表](../aurora-os/crates/aui-desktop/src/files_navigation.rs)以主选项为焦点，Tab / Shift+Tab 按过滤后顺序循环；`files_nodes` 只枚举视口内的行，返回完整名称、选择与焦点、剔除复选框和滚动条的操作边界。`files_action` 重新校验当前条目和可用动作，`Focus` 只单选，`Activate` 要求当前单选且可打开。弹层、文字输入和失焦时不提供动作。语义、按键和鼠标三条路径均只打开过滤后的 `b.txt` 一次。

WSL Rust 1.99.1，`cargo test --locked --offline -p aui-desktop --lib tests_files_access::` [5/5](../aurora-os/crates/aui-desktop/src/tests_files_access.rs)，`tests_files_navigation::` 6/6，桌面全库 286/286。隔离副本将节点代号固定为 0、忽略滚动条、移除输入框焦点保护，各自只失败 1 项，分别命中旧标识复用、边界穿透和动作未禁用，恢复后 5/5。宿主登记 1905→1910，移除新增 5 个名字后与旧摘要一致。18 个 AUI 库 1080 项、4 个示例共 11 项均通过。证据：`/var/tmp/aurora-g0-access.uX5M9OOu/` 的 `access.log`、`red-{gen,rail,focus}.log`、`restore-access.log` 和 `evidence.sha256`。仅限本桌面文件视口，不代表已验证 Live 的 Tab 投递、读屏服务或全局焦点框架。

**普通 Live 文件列表 Tab 分拍取证（2026-12-31，编译与设备实测通过）**　PS/2 将实体 Tab 的 set-1 扫描码 `0x0f` 映射为字符 `0x09`，原上档转换会丢掉 Shift。宿主测试直接送入的反向键值为 `0x99`。[键盘字符环](../aurora-os/kernel/src/input/kbd.rs#L421)在桌面档随字符保存实体 Tab 按下时的修饰位，[桌面循环](../aurora-os/kernel/src/main.rs#L4688)按入环顺序将文件窗口的组合键交给 `Desktop::on_ui_key`。普通 Tab 仍由 `on_key` 处理，Ctrl+Tab 应保持原选项。修饰位在按下时入环，桌面读环前松键也能保留这次组合键的方向。

[保存探针](aui-review/save_qemu.py#L98)增加 `--files-tab`，在创建两份正文后插入 [15 拍取证](aui-review/files_tab.py)，随后继续鼠标重开和关机读盘。行号从 0 开始。预期 `/w` 初始无选择，Tab → 0，Shift+Tab → 5，Tab → 0，再 Tab → 1。两次在第 1 行开右键菜单，分别输入正向和反向 Tab，菜单应保持打开且选中行不动。各自 Esc 后应恢复第 1 行，下一键分别到 2 和 0。复核逐拍检查窗口、卷、唯一选中框、菜单背景、键盘回执及 RGB 摘要，再用本次截图互换三对画面验证判据。

Windows Python 3.12.10 合成回放 [11/11](aui-review/test_files_tab.py)、原保存探针 7/7。WSL KVM 普通 Live，virtio-vga，最终版和还原版 ELF 8b8da5384ee2 均为 DESKTOP-OK，QEMU 0。15 拍、34 个按键边沿，正反向循环 0→5→0，Ctrl+Tab 保持 1。两次打开右键菜单均在第 1 行拦住导航，Esc 后分别移到 2 和 0。三对截图双向互换均拒绝。鼠标重开和关机后 FAT32 读回 note、notex 一致。仅在隔离副本把 TAB_MODS 写为 0，reverse-wrap 实选 1、预期 5，CONTENT-MISMATCH，CLI 1。[复核记录](aui-review/HANDOFF.md)

**普通 Live 编辑器统一文本输入（2026-12-31，Rust 与普通 Live 实测通过）**　普通 Live 由 [桌面循环](../aurora-os/kernel/src/main.rs#L4688) 将 PS/2 字符交给 Desktop::on_key。默认美式布局，可在设置 → 输入与设备 → 键盘布局选择中文拼音。复用现有 Ime 的组合串、候选面板和 commit_with 回执。普通可打印键、鼠标与键盘选词、回车确认原拼音都在 [Editor::input_text](../aurora-os/crates/aui-editor/src/editor.rs#L867) 依据焦点写入正文、查询或替换字段。连续键入仍合并，每次确认独立入历史。仅预编辑、取消或字段输入时正文历史不动。预编辑超过 16 字节提示上限，退格、取消或失焦后清除该提示。字段按 64 个 UTF-8 字节整次验收，拒绝时保留选词和现有内容，仍请求重绘错误提示。正文和历史沿用 8192 与 2048 字节约束。

[核心测试](../aurora-os/crates/aui-editor/src/tests.rs) 和 [桌面测试](../aurora-os/crates/aui-desktop/src/tests_editor_ime.rs) 新增 7 项，包含按普通 Live 坐标切换布局、单字母原拼音的独立撤销、超限重试和重做分支保护。[保存探针](aui-review/save_qemu.py) 增加 --editor-ime，沿用普通 Live 的首份 note 和关机读盘，切换布局后检查 shi 预编辑、Esc、重新选词、撤销与重做，再分别回车确认 x 和 y，撤销 y 后第二份应为 note是x。[分拍复核](aui-review/editor_ime.py) 同时比较按键读取、光标和字形、候选格、保存与重开画面。Windows Python 3.12.10 合成回放 9/9、原文件列表 11/11、保存 7/7。

WSL Rust 1.99.1，编辑器库 59/59、桌面库 290/290、输入法库 15/15。普通 Live 经设置页切换中文拼音，KVM、virtio-vga、1280×800。正向与还原版 ELF `5ecc689f66ea` 均为 DESKTOP-OK，QEMU 0。16 拍、36 个按键边沿，`shi` 显示 5 格候选，Esc 保留 `note`，再次输入并确认得到 `note是`。撤销、重做后分别确认 `x` 和 `y`，只撤销 `y`。4 对截图双向互换均被拒绝。鼠标重开和关机后项目读盘器、`mtype` 均读到 `note` 和 `note是x`。仅在隔离挂载把桌面原拼音确认从 `commit_text` 改为 `insert_str`，宿主撤销多删了 `x`，Live 在第 16 拍 `undo-y` 光标为 424，预期 431，CONTENT-MISMATCH，CLI 1。 查找、替换与容量拒绝由宿主用例覆盖。本机证据位于 `aurora-os/build/gpu-verify/argv-editor-TrUu6kjp/`，可运行 `python3.12 -B verify_archive.py` 复核。

**应用开发与控件回放（2026-12-31，首交）**　[应用开发文档](../aurora-os/docs/ui/application.md)与 [controls 宿主示例](../aurora-os/crates/aui-host/examples/controls.rs)复用 `layout_column`、`Router`、`link_button`、`file_row`、`search_box`、`confirm_dialog` 和 `TestTarget`。在 `aurora-os` 执行 `cargo run --offline --locked -p aui-host --example controls`，换用 `build` 或 `test` 可单独构建或运行 [8 项用例](../aurora-os/crates/aui-host/examples/controls/tests.rs)。按下和抬起必须命中同一对象，列表只占一个 Tab 位置，文本按 UTF-8 字节整段验收，弹层拦截底层操作并恢复原焦点。绘制与命中共享物理矩形，检查三档缩放、32 个布局项和 16 条绘制命令的边界。示例的 6 字节文本限制用于演示拒绝和重试。所有动作在应用内分派。

Windows Python 3.12.10 [独立复核脚本](aui-review/verify_controls.py)核对文档预期三档 3/3，[离线测试](aui-review/test_verify_controls.py) 5/5。8 组错误输出均遭拒绝。第 1 轮在合成样本中将 125% 行高向下取整，第二项 y=75，预期 77。第 2 轮在校验器副本中按字符计数，误判 8 字节的 `A中B文` 可放进 6 字节字段，三行样本保留原文 `A中`。两轮都先退出 1，逐字节还原后退出 0、3/3。实际 Rust 构建、运行与源码变异待主窗串行验证。[离线日志](aui-review/controls-replay.log) · [本线交接](aui-review/HANDOFF.md)

## 6. 从单进程示例走向多应用桌面

建议先建立一个小规模用户态试点，再决定如何迁移桌面。把显示设备所有权、窗口管理和应用绘制分开。系统策略仍由内核执行，窗口服务持有显示输出权限，各应用持有各自受约束的表面。每个客户提交窗口标识、缓冲版本与局部区域，服务按层级合成并单独通知缓冲何时可复用。窗口关闭、客户异常退出、缩放切换和提交失败都要释放对应资源。

**P2 映射容量实测（2026-12-30）**　[双客户内核用例](../aurora-os/kernel/src/ktests/display/surface_pair.rs)在两张客户端页表各写入 75 页、5 块，合成端只读共享两张表面，共 150 页、10 块。服务端第 65 页冲突时，底层帮助函数把前 4 个映射柄交还调用方，清理后服务端从 139 页回到 75 页。这一步只检查页表。下文另列双进程读写和清退结果。

[14 号调用回归](../aurora-os/kernel/src/ktests/display/surface_pair/capacity.rs)通过真实句柄和内核分派，目标进程保留一页已有映射和一页 Job 用量。[任务容量](../aurora-os/kernel/src/sched/mod.rs#L486)仍为 48 项。[提交路径](../aurora-os/kernel/src/sched/user.rs#L2658)只在整批登记成功后记录会话地址。KVM framebuffer 的 run-007 在第 1072–1080 行记录以下结果。

| 请求 | 返回值 | 本次铺页 / 撤页 | 结果 |
|---|---|---:|---|
| 第五块遇到已有映射 | −6 | 64 / 64 | 已有页保留 |
| 44 项再申请 5 项 | −6 | 75 / 75 | 仍为 44 项，Job 仍用 1 页 |
| 43 项，Job 仅余 74 页 | −6 | 75 / 75 | 仍为 43 项，额度仍用 927 页 |
| 归还额度后同址重试 | 原请求地址 | 75 / 0 | 恰好 48 项，含已有页共 76 页，会话记 1 条 |
| 1,280 × 800 × 4 字节 | −6 | 0 / 0 | 1,000 页需要 63 块，铺页前拒绝 |

四次拒绝均为 `E_EXHAUSTED`，全局地址保留维持 26 条，会话没有新增记录。恢复旧逐块登记的 run-003 第 1074 行，任务从 44 项增至 48 项，映射和 Job 用量从 1 页增至 65 页。该轮修复版内核 189/189 通过，宿主双客户回放 6/6 通过。当时计算器表面外 (640,600) 为绿色，G8 未通过。后续截图复核见下文。尚未验证该拒绝发生时真实桌面能否继续交互。

### P2 双进程启动失败与同址重试（2026-12-30）

[两个 Ring 3 绘图客户](../aurora-os/kernel/src/ktests/display/surface_pair/clients.rs)共用一个上限 156 页、2 个进程的 Job。每个客户占 78 页、8 个映射项，其中表面占 75 页、5 项，代码、栈和启动信息各占 1 页、1 项。B 先画一帧并持续运行。下表记录整个 Job 的已用页数，清理 A 后应只剩 B 的 78 页。旧版在两个独立副本中各测一次，修复版让同一个 B 经历两次拒绝。

| A 的拒绝点 | 拒绝时父任务持有的 A 映射 | 旧版 18 号后 → 83 号后 | 漏退 | 修复后 18 号后 → 83 号后 |
|---|---|---:|---:|---:|
| 14 号映射表面，第 65 页冲突，返回 −6 | 3 项、3 页，前 64 个表面页已撤回 | 81 → 81 | 3 页 | 78 → 78 |
| 16 号收到可写的启动信息地址，返回 −1 | 8 项、78 页，线程尚未运行 | 156 → 156 | 78 页 | 78 → 78 |

[18 号清理路径](../aurora-os/kernel/src/sched/mod.rs#L3455)在释放运行队列锁后，按每个摘出的映射退账再撤页。83 号仍只退销毁地址空间时剩余的映射。第二种拒绝中，停驻线程先进入共享跳板，随后按 SIGKILL 退出 137，避免从已撤销的入口页取指。第一种拒绝没有线程，退出码为 1。

两次清退后 B 都能更新。A 在新进程的原表面地址 `0x100083000` 重试，Job 恰好用满 156 页。A 绘制后停止更新，B 仍能换色。A 被终止后，服务端仍可读回 A 的最后一帧。B 共画六帧，正常退出后 Job 用量为 0。该轮每个客户只有一张表面，内核从只读服务页表检查每页首尾像素。

在 `aurora-os/` 执行 `python3 -Bu tools/aurora.py run --features framebuffer --accel kvm --timeout 180`。该轮 ELF `35b56c6a9109` 的 run-006 和 run-007 均通过 189/189，详见[复跑读数](../aurora-os/BACKLOG.md)和本机[串口摘要](../aurora-os/build/verify-p2-baseline/job-i8whfUiC/final.txt)。

### P2 双缓冲重连与迟到回执（2026-12-30）

**服务换下旧帧后，客户还须收到匹配的释放回执，才能重写该槽。** [内核试验](../aurora-os/kernel/src/ktests/display/surface_pair/clients/release.rs)让旧 A 换帧，暂扣首帧的释放回执，关闭后再启动新 A。两次进程号、槽 0 和序号 1 都相同，连接标识随进程代次从 `0x1100000001` 变为 `0x1200000001`。新 A 拒绝旧确认和旧释放，两个槽的抽样像素保持原值。A 等待期间 B 连续换帧。A 收到正确回执后复用槽 0，序号升至 3，此时再送序号 1 仍被拒绝。重连后的 A 共画五帧，B 共画三帧。

每个客户映射两张 240 × 320 表面，加上代码、栈和启动信息，共 **153 页、13 个映射项**。服务端只读映射同一批表面。下表的两列页数分别表示 Job 记账和服务页表映射，不能相加当作物理内存消耗。

| 存活客户 | Job 已用页 | 服务端映射页 |
|---|---:|---:|
| B 单独运行，含旧 A 关闭后和新 A 退出后 | 153 | 150 |
| B 与旧 A 或新 A 同时运行 | 306 | 300 |
| 两者都退出 | 0 | 0 |

在 KVM 的 `framebuffer` 配置下，双缓冲检查沿用 `t_surface_map`。同一 ELF `8015d33c49be` 的 [run-003](../aurora-os/build/verify-p2-baseline/release-dI703HTE/run-003.txt) 和 [run-004](../aurora-os/build/verify-p2-baseline/release-dI703HTE/run-004.txt) 连续两次 **189/189，PASS(33)**。两份串口第 1103–1105 行记录重连、清退和用例结果。三个[独立负样本](../aurora-os/build/verify-p2-baseline/release-dI703HTE/mutants.log)均只有 `t_surface_map` 失败，各 **188/189，FAIL(35)**。

| 单独削弱的检查 | 触发的诊断 | 负样本 ELF |
|---|---|---|
| 释放时只核对进程号，忽略代次 | 旧连接释放新缓冲 | `b2b517add21d` |
| 非空槽只比序号奇偶，忽略完整序号 | 旧序号释放新缓冲 | `7dbb0d8a6b03` |
| 取消对当前帧的释放保护 | 释放当前帧 | `5290d1864e86` |

**证据范围。** 该版[静态检查](../aurora-os/build/verify-p2-baseline/release-dI703HTE/check-final.log) 56/56，[相关宿主包](../aurora-os/build/verify-p2-baseline/release-dI703HTE/packages.log) 143/143（含双客户示例 7/7），[GPU 工具](../aurora-os/build/verify-p2-baseline/release-dI703HTE/gpu-tests.log) 71/71。宿主检查焦点和指针路由，并逐像素核对交叠、拖动和关闭后的内存画面。内核试验中两个 Ring 3 客户自行判断回执，内核代行服务，只抽查每页首尾像素。确认只表示服务已读回，尚未验证独立窗口服务、设备显示完成或真实双窗交互。完整系统矩阵尚无最终判定，真机未测。详见[接口与复核步骤](aui-review/p2-interface.md)和[五轮串口结果](aui-review/p2-release.txt)。

**单独复核 G8。** 两次运行的 QMP 截图均通过图案、D2、D4 和计算器 G8 检查。普通 `framebuffer` 在[启动计算器前准备黑底](../aurora-os/kernel/src/ktests/diag/auicalc.rs#L108)。表面外 (300,100) 和 (640,600) 均为黑色，在截图副本中逐点改为绿色均能[报出对应坐标](../aurora-os/build/verify-p2-baseline/release-dI703HTE/final-004/anchors.txt)。这些截图没有展示双客户画面。

### P2 双进程合成与双窗回放（2026-12-31）

**A 等待释放时，B 仍能独立更新。** 在 `framebuffer,aui-pair` 配置下，两个 Ring 3 客户各自画两张 240 × 320 缓冲。[内核试验](../aurora-os/kernel/src/ktests/display/surface_pair/clients/release/composite.rs)代行窗口服务，从只读映射把新帧复制到每窗独立的快照。[合成器](../aurora-os/crates/aui-compositor/src/lib.rs)只在本次合成期间借用快照，按稳定句柄取图，写入同一个 520 × 400 目标。服务按损伤矩形提交，成功后才确认新帧。客户须等旧帧被换下并收到相符的释放回执，才能复用旧槽。

![第 2 轮实拍。上排依次为交叠、A 等待释放、B 更新、双窗恢复，下排为 A 置顶、拖动、关闭 A、关闭 B](aui-review/p2-composite.png)

上图来自同一轮 QMP 截图的左上角。第三帧 B 从蓝色变为绿色，A 保持金色。第五帧按下 A 后，重叠处由 A 遮住 B。拖动时指针经过只命中 B 的位置，移动和抬起仍交给 A。抬起后解除抓取，关 A 后焦点回到 B，关 B 后只剩背景。两窗同时存在时 Job 用量和服务端映射分别为 306、300 页，关 A 后为 153、150，关 B 后均归零。快照和合成目标另占内核内存。

| 同一 ELF `37103ef4edcb` | 双窗与图案、D2、D4、G8 | 跨核等待慢轮数（每轮 200 次） | 整轮 |
|---|---|---|---|
| [第 2 轮](../aurora-os/build/verify-p2-baseline/composite-gHahl8r6/shots-2/serial.log) | 通过 | 1 | 189/189，PASS(33) |
| [第 3 轮](../aurora-os/build/verify-p2-baseline/composite-gHahl8r6/shots-3/serial.log) | 通过 | 29，超过上限 20 | **188/189，FAIL(35)**，仅 `t_cross_cpu_wait` |
| [第 4 轮](../aurora-os/build/verify-p2-baseline/composite-gHahl8r6/shots-4/serial.log)、[第 5 轮](../aurora-os/build/verify-p2-baseline/composite-gHahl8r6/shots-5/serial.log)、[第 6 轮](../aurora-os/build/verify-p2-baseline/composite-gHahl8r6/shots-6/serial.log) | 均通过 | 0、1、0 | 连续三轮 189/189，PASS(33) |

内核读回与宿主截图每帧分别检查 208,000 个像素。五轮共核对 **8,320,000 个目标像素**。第 1 轮镜像和运行记录的 ELF 摘要冲突，已排除。第 3 轮的跨核等待偏差未归因，后续通过没有改变该轮判定。

故意给错焦点、拖动绕过抓取、快照固定读取槽 0 时，各取得一轮仅 `t_surface_map` 失败的结果。错槽在第二帧 (20,20) 首次读出旧红色 `#ce343a`，期望金色 `#eebe42`。首次抓取变异多出一次信号测试失败，首次错槽变异则提前停在进程回收，两次均单独保留。详见[原始结果复核](aui-review/p2-composite.txt)与[接口、负样本和复跑方法](aui-review/p2-interface.md#双窗回放与取证2026-12-31)。

**范围。** 这次验证了合作式客户、脚本化输入路由与 QEMU framebuffer 显示内容。输入由内核试验直接调用路由器。独立用户态窗口服务、真实鼠标键盘投递、失控客户写保护、异步设备完成及真机显示仍待验证。

### P2 快照中断、抓取清退与重连（2026-12-31）

**A 的第二帧只复制了 64 页，屏幕上仍是完整的第一帧。** [快照实现](../aurora-os/kernel/src/ktests/display/surface_pair/clients/release/composite.rs)开窗时预分配已发布和暂存两块缓冲。客户只写共享表面。服务依次复制 64 页和 11 页，检查客户仍存活后才交换两块缓冲。[异常回放](../aurora-os/kernel/src/ktests/display/surface_pair/clients/release/composite/abort.rs)在两段之间终止正在抓取指针的 A。复制期间堆分配调用数和物理页累计分配数均未增加，退出码为 137。

![第 3 轮实拍。A 抓取、B 更新且 A 保留旧帧、B 单独更新、A 重连、全部清退](aui-review/p2-abort.png)

关掉旧 A 的进程并撤销服务映射后，先核对显存未变，再让 B 从蓝变绿，并强制用旧快照重画整个 A。此时即使只把第 64 页最后一个像素 (35,293) 改成新帧金色，读回也会报错。恢复输入前关闭旧窗口，原重叠点 (180,80) 交给 B。B 再换回蓝色，A 原位置露出背景。

重连前后进程号均为 1，连接从 `0xa00000001` 变为 `0xb00000001`。客户在相同槽 1、序号 2 等待确认和等待释放两个时点分别拒绝旧票据。两窗、仅 B、重连、全部关闭时，Job 页数依次为 **306 → 153 → 306 → 0**，服务映射为 **300 → 150 → 300 → 0**。上述计数不含内核快照。每块快照有效载荷 75 页，按 [KBuf](../aurora-os/kernel/src/memory/mm.rs#L5197) 的容量取整规则占 128 页。两窗共四块，占 2 MiB。

同一 ELF `ed2bce40633b` 的[第 3 轮](../aurora-os/build/verify-p2-baseline/exit-TFNjg1p7/shots-3/serial.log#L733)和[第 4 轮](../aurora-os/build/verify-p2-baseline/exit-TFNjg1p7/shots-4/serial.log#L733)均为 **189/189，PASS(33)**。各轮 13 张双窗截图逐像素通过，图案、D2、D4、G8 同时通过。异常阶段销毁桌面并交还显示权后，原八帧仍从窗口句柄 1、2 开始。前一版首轮出现性能标定错误，未计入通过。见[离线复核脚本](aui-review/p2_abort.py#L58)和[中断场景负样本](../aurora-os/build/verify-p2-baseline/exit-TFNjg1p7/partial-results.txt)。

### P2 释放回执永久丢失与重连（2026-12-31）

**A 的旧连接始终没有收到释放回执。** [试验](../aurora-os/kernel/src/ktests/display/surface_pair/clients/release/composite/loss.rs)让槽 0 等待释放，槽 1 保留金色的当前帧。A 三次尝试绘制均被拒绝，两个槽的占用序号保持为 1 和 2。B 在 A 下方从蓝变绿，再变回蓝色。A 关闭后，B 又完成一次换帧。

![第 3 轮实拍。A 停更期间 B 连续换帧，随后 A 关闭、重连，两窗清退](aui-review/p2-loss.png)

- [x] A 的待发释放票据为 **1/1**。B 的两次换帧均核对显示目标全部 208,000 个像素，A 的可见区域始终是上次完整提交的金色。
- [x] 显式关闭 A 后取消待发项并解除抓取，重叠点 (180,80) 和键盘焦点都归 B。Job、服务只读映射、内核快照分别从 **306 / 300 / 512 页**回到 B 单独运行时的 **153 / 150 / 256 页**。
- [x] PID 1 重用，连接从 `0xc00000001` 变为 `0xd00000001`。保持槽 0、序号 1 不变，分别在新首帧待确认和退役待释放时拒绝旧票据。新连接合法释放后可在槽 0 绘制第 3 帧。两窗关闭后，待发项和三类页账均归零。

**取证按构建分组。** [第 3 轮](../aurora-os/build/verify-p2-baseline/loss-bsrmQOEJ/shots-3/serial.log#L754)、[第 4 轮](../aurora-os/build/verify-p2-baseline/loss-bsrmQOEJ/shots-4/serial.log#L754)和[还原复验](../aurora-os/build/verify-p2-baseline/loss-bsrmQOEJ/restored/serial.log#L754)的 ELF 均为 `ab14b96c68ff`，各 **189/189，PASS(33)**。每轮 19 帧及图案、D2、D4、G8 均通过。第 1 轮使用较早版本，随后按 ADR-395 将 B 单独运行时的全局空闲帧比较改成模块活页比较。第 2 轮的 [ESP 镜像记录](../aurora-os/build/verify-p2-baseline/loss-bsrmQOEJ/shots-2/image-info.txt)与[运行摘要](../aurora-os/build/verify-p2-baseline/loss-bsrmQOEJ/shots-2/run-001.sha256)不一致，即使内核报告通过也**排除**。七组变异各自仅 `t_surface_map` 失败，见[逐项判据](aui-review/p2-interface.md#负样本与复核)和[各轮摘要](aui-review/p2-loss.txt)。

**ELF 留档修复。** 第 2 轮磁盘中 `/boot/aurora.bin` 的摘要为 `ab14b96c68ff`，运行结束后留档的 `a13f0cd804c2` [匹配默认配置](../aurora-os/build/verify-p2-baseline/loss-bsrmQOEJ/runner/shots-2-origin.log)。不同的 `AURORA_BUILD` 目录可共用同一个 Cargo 产物路径。旧运行器在 QEMU 退出后才从该路径读 ELF。[修复后的运行器](../aurora-os/tools/aurora.py)在构建后读取一次内核字节，装盘或核对缓存、运行摘要和失败留档均使用这一份。

独立副本的[并发切换验证](../aurora-os/build/verify-p2-baseline/loss-bsrmQOEJ/runner/race-digests.log)在运行中切到默认内核 `06bcfc898046`，磁盘和运行记录仍与[串行对照](../aurora-os/build/verify-p2-baseline/loss-bsrmQOEJ/runner/serial-digests.log)同为 `04c396bf6005`，两轮各 189/189。[缓存命中的失败样本](../aurora-os/build/verify-p2-baseline/loss-bsrmQOEJ/runner/cached/digests.log)只触发预设的 `t_negative_probe_must_fail`，磁盘内核、运行摘要和崩溃 ELF 同为 `0446b75a1c7d`。这项修复使运行器在 QEMU 运行期间多保留一份 ELF 字节。验证只覆盖读取后的替换，常规取证仍应隔离工程并串行构建。

[静态检查](../aurora-os/build/verify-p2-baseline/loss-bsrmQOEJ/runner/check.log) 56/56，[Rust 宿主](../aurora-os/build/verify-p2-baseline/loss-bsrmQOEJ/runner/host.log) 144/144，[GPU 工具](../aurora-os/build/verify-p2-baseline/loss-bsrmQOEJ/runner/gpu.log) 83/83（含新增的并发替换测试）。Windows 与 WSL 各通过工具目录 unittest 107 项，其中包含 GPU 的 83 项。另有评审脚本 41 项。完整系统矩阵仍待验收。

### P2 连续拒绝显示提交（2026-12-31）

**两次连续拒绝各持续四次提交。** [试验](../aurora-os/kernel/src/ktests/display/surface_pair/clients/release/composite/retry.rs)用错误的显示持有者代次调用 [`present_rects`](../aurora-os/kernel/src/display/submit.rs#L169)，每次都返回 `Denied`。显示权始终属于原桌面。验证范围是 KVM 下的同步帧缓冲输出，未模拟 GPU 接收请求后超时或真机故障。

![上排依次为初始画面、连续拒绝后、恢复原批。下排为移窗生效、放弃重试、关闭两窗。](aui-review/p2-retry.png)

- **拒绝期间**，合成器只保留一批、两个矩形。A、B 各有一张当前帧和一张排队帧，不能提前释放或复用。每次拒绝后，内核分别核对旧显存与待提交目标各 208,000 个像素，成功提交数和搬运字节增量均为零。
- **恢复输出**时，首次拒绝后产生的移窗损伤仍在下一批。先提交原位置的金 A 和绿 B，再将 A 从 (20,20) 移至 (260,10)。两批各成功一次，各搬运 614,400 字节，重叠部分按矩形重复计入。
- **放弃重试**时，待提交的红 A 和蓝 B 始终没有上屏。关 A 后只剩 B，Job、服务只读映射、快照分别从 306 / 300 / 512 页回到 153 / 150 / 256 页。两窗关闭后三项归零。[`detached`](../aurora-os/kernel/src/ktests/display/surface_pair/clients/release/composite/retry.rs#L172) 在归还显示权前核对显存，仍是最后成功的金 A 和绿 B。随后归还显示权并销毁桌面，[串口](../aurora-os/build/verify-p2-baseline/retry-apG3sgCa/restored/serial.log#L792)确认资源回收和 `owner=none`。没有归还后的独立截图。

**按构建分组。** [原对照](../aurora-os/build/verify-p2-baseline/retry-apG3sgCa/before-run.log)为 19 帧。[首轮](../aurora-os/build/verify-p2-baseline/retry-apG3sgCa/shots-1/serial.log#L777)为 25 帧，ELF `658668100a4c`。五个变异还原后，[还原轮](../aurora-os/build/verify-p2-baseline/retry-apG3sgCa/restored/serial.log#L777)与[复跑轮](../aurora-os/build/verify-p2-baseline/retry-apG3sgCa/shots-2/serial.log#L777)同为 `8043d6f794d8`，各 **189/189，PASS(33)**，各 25 帧及图案、D2、D4、G8 均通过。[原盘字节比较](../aurora-os/build/verify-p2-baseline/retry-apG3sgCa/elf-compare.log)显示首轮与还原轮只有非装载的 `.strtab` 相差 234 字节，三个装载段完全一致。首轮单列。

[五项变异](aui-review/p2-interface.md#连续拒绝时的负样本)各 **188/189，FAIL(35)**，仅 `t_surface_map` 失败，十项资源计数均与各自入口相同。[九次运行](aui-review/p2-retry.txt)的启动盘、运行摘要及五份故障 ELF 逐一相符。[还原后静态检查](../aurora-os/build/verify-p2-baseline/retry-apG3sgCa/restored-check.log) 56/56，[相关 Rust 宿主测试](../aurora-os/build/verify-p2-baseline/retry-apG3sgCa/restored-host.log) 144/144。Windows 和 WSL 各通过工具测试 107/107、评审测试 53/53。独立 G6 系统矩阵未计入本专项。

### P2 单窗服务中断与重启（2026-12-31）

**一名客户和一个独立窗口服务各自在 Ring 3 运行。** [服务程序](../aurora-os/kernel/src/ktests/display/surface_pair/clients/service.rs)只读共享源，将 75 页复制到客户没有映射的目标，再用 95 号调用提交。每代复制完成后，客户在提交前故意改写全部源像素。内核核对源、目标与显存，QMP 独立核对每张图左上角的 76,800 个像素。

![第一代提交红帧，蓝帧待提交时屏幕仍红。第二代提交金帧。下方标注客户源缓冲与服务目标的颜色。](aui-review/p2-service.png)

- **中断前**，第一代显示红帧。客户将源改成蓝色，服务再次复制后停在提交前。此时屏幕仍红，累计提交仍为 1 次、307,200 字节。父任务终止服务，退出码 137，显示权归还，Job 从 231 页、2 个进程回到客户的 78 页、1 个进程。
- **重启后**，客户仍在运行。服务复用 PID 1 和任务槽 3，任务 ID 从 73 变为 74。重放旧任务清退后，新服务仍能显示金帧，此时客户已将源改成绿色。累计 2 次、614,400 字节。服务主动归还显示权并退出，客户退出后 Job 页数和进程数均为零。见[同轮串口](../aurora-os/build/verify-p2-baseline/service-jP9ZVHHE/shots-2/serial.log#L715)。

**正常轮按完整 ELF 分组。** [25 帧对照、28 帧试跑、首轮、还原及复跑](aui-review/p2-service.txt)各 189/189，PASS(33)，每轮图案、D2、D4 和 G8 均通过。[还原](../aurora-os/build/verify-p2-baseline/service-jP9ZVHHE/restored/serial.log#L715)与[复跑](../aurora-os/build/verify-p2-baseline/service-jP9ZVHHE/shots-2-verify.txt)同为 `5b9acf217faf`。首轮 `0891296fec8a` 与还原轮的[三个装载段](../aurora-os/build/verify-p2-baseline/service-jP9ZVHHE/elf-compare.log)逐字节相同，符号表与字符串表有差异。普通 `framebuffer` 单独通过 189/189，未运行服务回放。

**故障轮逐条复核。** [五项有效故障](aui-review/p2-interface.md#单窗服务故障复核)均为 188/189，FAIL(35)，只有 `t_surface_map` 失败，十项资源各自回到入口值。首次 `reap` 在用例汇总后另报[性能标定失败](../aurora-os/build/verify-p2-baseline/service-jP9ZVHHE/negative/reap/serial.log#L2059)，标为 `EXCLUDED`。用原盘和同一故障 ELF [单独复跑](../aurora-os/build/verify-p2-baseline/service-jP9ZVHHE/negative/reap-repeat/serial.log#L718)后仅有指定错误。初次静态检查因缺少内核镜像路径为 54/56，构建后[复查](../aurora-os/build/verify-p2-baseline/service-jP9ZVHHE/gates-check.log) 56/56。[宿主三包](../aurora-os/build/verify-p2-baseline/service-jP9ZVHHE/host.log) 144/144。Windows 和 WSL 各通过评审测试 74/74、工具测试 107/107。

### P2 双窗服务重连与旧票据（2026-12-31）

**重连后，旧票据不能推进新连接的帧，也不能解锁新缓冲。** [两个客户和独立服务](../aurora-os/kernel/src/ktests/display/surface_pair/clients/release/duo.rs)分别运行在三个 Ring 3 进程中。服务合成红、蓝两窗并提交。第二批金、绿两窗已合成但尚未提交时，父任务终止服务。两客户各有一张当前帧和一张排队帧，提前释放和复用均失败。原客户退出后，三个进程分别复用原 PID 并更换代次。新服务首次提交前，显存与 QMP 截图仍是原来的红、蓝两窗。

![同一轮的六张 QMP 截图。中断、重启时仍显示旧画面，重连后三次提交分别核对确认和释放。](aui-review/p2-live.png)

[两代进程的串口](../aurora-os/build/verify-p2-baseline/live-zHMpuhnK/shots-1/serial.log#L735)记录了 4 次提交、1,228,800 字节。每代 Job 占用均为 **684 → 306 → 0 页**。服务映射四张源表面和一张私有目标，含启动页共 378 页。两个客户各占 153 页。父任务负责屏障和票据转送，独立服务负责合成与 95 号提交。

| 旧票重放 | 应在何时拒绝 | 随后同槽同序号的新票 |
|---|---|---|
| A、B 确认 1 | `duo-first` 后，首帧待确认 | 确认槽 0、序号 1 |
| A、B 确认 2 | `duo-second` 后，第二帧待确认 | 确认槽 1、序号 2，首帧退役 |
| A、B 释放 1 | `duo-second` 后，首帧待释放 | 释放槽 0，实画序号 3 |
| A、B 释放 2 | `duo-reuse` 后，第二帧待释放 | 释放槽 1，核对成功应答后退出 |

**单窗另测了两次复制中改写。** [服务](../aurora-os/kernel/src/ktests/display/surface_pair/clients/service.rs#L266)分别在复制 65,536 个像素和 1 个像素后暂停，客户整帧改写，服务继续复制余下部分。两次均先验证目标确实混入两帧，再由服务与稳定源比较并拒绝提交。屏幕仍红，累计提交仍为 1 次。重新完整复制后拒绝标志清零。[验收边界](aui-review/p2-interface.md#复制中改写与双窗服务重连)限于这两种受控交错。

**[13 项独立故障](aui-review/p2-interface.md#单项故障与预期阶段)均按预期检出。** 每次只在专用副本引入一处故障。八次票据试验逐一将旧票重放的参数换为对应的新票，客户接受后必须立即触发该项检查。另五项分别改变复制切口、跳过后缀、误交拼接帧、错读前景和提前提交。有效样本均为 188/189，FAIL(35)，只有 `t_surface_map` 失败，十项资源均回到该轮入口值。

**两轮单列排除。** 试跑只有六次旧票检查。首次误交拼接帧还出现 [`t_signal_roundtrip` 失败](../aurora-os/build/verify-p2-baseline/live-zHMpuhnK/negative/leak/serial.log#L1926)，187/189。用同一 ELF `7657d9cecade` 和原盘副本[单独复跑](../aurora-os/build/verify-p2-baseline/live-zHMpuhnK/negative/leak-repeat/serial.log#L717)仅检出误提交。信号偏差未重现，原因未确定。

**正常轮和构建检查。** [首轮、还原、复跑](aui-review/p2-live.txt)均为 189/189，每轮 36 帧及图案、D2、D4、G8 全部通过。首轮与还原轮的 ELF 摘要不同，[节内容差异](../aurora-os/build/verify-p2-baseline/live-zHMpuhnK/elf-compare.log)出现在 `.strtab` 和 `.symtab`，三个装载段的头和文件内容均相同。还原与复跑的完整 ELF 一致。普通 framebuffer 对照另跑 189/189。原版[首次静态检查](../aurora-os/build/verify-p2-baseline/live-zHMpuhnK/check-before.log#L69)为 55/56，只有 `check-sbom-formats` 拒绝了两份派生清单。Windows 的 CRLF 与 WSL 的 LF [统一后，三份 SBOM 摘要相同](../aurora-os/build/verify-p2-baseline/live-zHMpuhnK/sbom-lines.log)。隔离副本[复查](../aurora-os/build/verify-p2-baseline/live-zHMpuhnK/check.log#L68)为 56/56，[Rust 宿主测试](../aurora-os/build/verify-p2-baseline/live-zHMpuhnK/host.log)为 144/144。

**采集脚本复验。** [六版串口回放](#p2-采集脚本兼容性)覆盖 129 个截图时点。将串口换行转为 CRLF 并在 CR 后暂停时，原脚本会提前触发截图。[修复](aui-review/capture_p2_composite.py#L52)保留原始换行，等到 LF 才取帧。修复后另用 KVM [实采一轮](../aurora-os/build/aui-appendix/capture-zHMpuhnK/kvm/verify.log)，189/189，[静态检查](../aurora-os/build/aui-appendix/capture-zHMpuhnK/kvm/check.log) 56/56。启动分区内核与原 `shots-2` 同为 `cb4a4033bc16`，36 张回放图和 3 张设备图[逐字节一致](../aurora-os/build/aui-appendix/capture-zHMpuhnK/windows-kvm.log)。这轮独立留档，未计入原 19 条记录。

### P2 保留客户进程，只重启窗口服务（2026-12-31）

**原客户的 PID、进程代次、地址空间和双缓冲映射均保持不变。** [双窗试验](../aurora-os/kernel/src/ktests/display/surface_pair/clients/release/duo.rs#L475)先保留原有的显式重连回放，再让同一对客户经历一次服务中断。新试验开始时映射九次，重启时只为服务映射五次。[串口](../aurora-os/build/verify-p2-baseline/stay-MQzgJbUl/shots-1/serial.log#L764)记录服务 PID 2 从第 5 代换到第 6 代，Job 页数依次为 **684 → 306 → 684 → 306 → 0**。

![七张 QMP 实拍。前三张保持红、蓝，换代后按槽 0、1、0、1 提交四帧。](aui-review/p2-stay.png)

服务在第二批合成后、提交前退出 137。两个客户仍占满四槽，服务退出本身不会解锁它们。新服务取得显示权时，显存和 QMP 仍为红、蓝，累计提交仍为 1 次。父任务确认旧服务清退后授权[换代](aui-review/p2-interface.md#保留客户进程只重启服务)。两个客户拒绝同代绑定和过期请求，接受合法换代并清空槽状态。随后八张旧票均被拒绝，同槽同序号的新票均生效。槽 0 和槽 1 分别重新画出序号 3、4。最终累计提交 5 次、1,536,000 字节，显示权、页数和进程全部清退。

**[五项故障](aui-review/p2-interface.md#存活客户的五项故障)均只触发 `t_surface_map`，每轮 188/189、FAIL(35)，十项资源回到入口值。** 同代绑定、漏清槽 1 和过期换代均在 `stay-resume` 后报错。A 的旧确认 1 换成新票后在 `stay-first` 报错，B 的旧释放 2 换成新票后在 `stay-reuse` 报错。

[十次启动](aui-review/p2-stay.txt)中，改动前的 36 帧基线、三轮 43 帧回放和普通 framebuffer 对照均为 189/189、PASS(33)。三轮的图案、D2、D4、G8 均通过。首轮 ELF `2082d3913b34` 与还原版 `c9572835fb92` 的节内容差异出现在 `.strtab` 和 `.symtab`。[入口、程序头和三个装载段的文件字节相同](../aurora-os/build/verify-p2-baseline/stay-MQzgJbUl/elf-compare.log)，还原与复跑的完整 ELF 相同。

[最初的静态检查](../aurora-os/build/verify-p2-baseline/stay-MQzgJbUl/check-before.log)通过 18 项后在 `check-fat32-ports` 中断，GPT 夹具指纹与预期不符。[三次重算](../aurora-os/build/verify-p2-baseline/stay-MQzgJbUl/gpt-recheck.log)均与预期相符，原因未确定。改动前复查、普通 framebuffer 和 [43 帧复跑后的检查](../aurora-os/build/verify-p2-baseline/stay-MQzgJbUl/check-pair.log)各 56/56。[Rust 宿主三包](../aurora-os/build/verify-p2-baseline/stay-MQzgJbUl/host-repeat.log)共 144/144。Windows、WSL 评审各 129/129，工具各 107/107。

### P2 持续写入与拼接帧风险

**已登记，暂停测试，未判定。** [单窗服务](../aurora-os/kernel/src/ktests/display/surface_pair/clients/service.rs)在复制期间改写过源，进入逐像素比较时源已稳定。如果客户在比较指针经过后再改写前缀，逐段相等仍可能漏掉变化。[双窗服务](../aurora-os/kernel/src/ktests/display/surface_pair/clients/release/duo.rs)合成期间，A、B 的源也可能分别变化。源发生过变化、目标含有拼接像素、拼接帧实际提交是三个不同的结论。现有证据不能认定已经误交。

[六帧校验草稿](aui-review/p2_write.py)与[配套审计草稿](aui-review/audit_p2_write.py)分别列出单窗比较、双窗 A、双窗 B 的保持与恢复画面。内核尚无对应受控写入试验。仅比较像素能否误交、合作写者的写入序号能否拒绝写入中或跨版本的快照、稳定后能否恢复，均未验证。六帧不计入 [43 帧归档](aui-review/p2-stay.txt)，保留旧回放和草稿，后续工作不依赖补跑此项。

### P2 后续验收

[接口待决事项](aui-review/p2-interface.md#接入独立窗口服务前待决)列出多窗口服务的损伤坐标和缩放换缓冲规则。独立服务试验仍由内核父任务安排映射、同步和回收。另有 25 帧旧回放使用内核合成。

- [x] 让显示提交连续被拒，检查在途帧数量、旧帧保护、失败清退与恢复后的画面。已验证两组各四次同步拒绝。
- [x] 单窗独立服务复制完成后，客户覆盖源不能改写本次输出。终止待提交的服务，核对显示权、资源回收和同槽重启。
- [x] 单窗复制中在两个切口改写源，确认拼接帧未显示。独立用户态服务合成两个窗口，中断后核对在途帧、旧票据及两客户显式重连。
- [x] 让原客户进程在服务重启期间保持存活，验证同 PID 服务换代、旧票隔离和双缓冲回收。
- [ ] **暂停**　[持续写入与拼接帧风险](#p2-持续写入与拼接帧风险)已登记，保留为开放问题。
- [ ] 用真实键鼠投递复跑交叠、切焦、抓取、拖动和关闭，核对路由与最终像素。
- [ ] 扩大分辨率，比较分块、按表面聚合登记和受控映射三种方案。计入应用、服务、双缓冲及快照的占用，验证额度耗尽时完整回滚且原桌面仍可交互。
- [ ] 接入统一 GPU 输出，先提交软件合成结果，再对照相同参考帧验证 GPU 绘制。交叉核对宿主、QEMU 截图和提交统计，验证异步完成与设备不可用时的软件回退。
- [ ] 补齐完整系统测试矩阵的最终判定，另行记录真机显示与交互验证结果。

涉及新系统调用号、锁序、已采纳 ADR 语义、拆库或日志契约时，按仓库约定先提设计并确认。

## 7. 建议实施顺序与工作量

下表保留立项时的工作量和验收标准，包含开发、评审与测试。已验证的工作也计入原估算。后续排期可根据 [P1-4 宿主回放](#p1-4-宿主回放) 和 [P2 后续验收](#p2-后续验收) 重新估算。

| 顺序 | 工作包及主要改动位置 | 估计人日 | 必须拿到的验收证据 |
|---|---|---:|---|
| P0-1 | `aui-editor` 的剪切、替换、历史、保存点和桌面提示 | 3–5 | 511/512/513、2,048/2,049、跨汉字边界、旧历史和新分支全部通过，失败不改内容 |
| P0-2 | `aui-text`、字体生成器、桌面字形回退 | 1–2 | 两种字重的 13 个标题及静态文案覆盖，缺字负样本报出准确位置 |
| P0-3 | `aui-core`、`aui-render`、`aui-desktop`、`aui-compositor` 的包装目标和混色 | 3–5 | 不同包装顺序逐像素一致，透明与非对称色向量通过 |
| P0-4 | `aui-compositor`、`aui-app`、`aui-widgets` 的提交、调度和溢出 | 3–5 | 错误与短提交保留待办，持续输入下能提交，第 17 条命令无静默丢弃 |
| P1-1 | 编辑器真实保存与宿主回执 | 4–8 | 可写卷重新打开与独立读取一致，只读、短写和迟到回执均保留未保存标记 |
| P1-2 | 设置页试点、统一缩放和语义、首批基准图 | 7–12 | 13 项 × 3 档缩放，鼠标、键盘及自动化动作一致，故意平移 1 像素能被发现 |
| P1-3 | 字素边界、输入法和文本框接入 | 6–10 | 组合文本移动和删除一致，输入法连续 100 次提交可消费，取消不改正文 |
| P1-4 | 分阶段计时、玻璃区域缓存、回放 | 4–7 | 覆盖所有原有轨迹并增加遮挡和缩放，交付优化前后同配置读数与差异图 |
| P2 | 双客户试点、映射容量实验、设备交互验证 | 先用 3–5 人日验证可行性 | 先提交占用数据、失败回滚记录和接口草案，再估算全面迁移 |

**首批 P0 原估算合计 10–17 人日。** 原定的第一项编辑器修复已有[回归记录](aui-review/p0-1.md#宿主验证)。P2 的 3–5 人日只覆盖可行性试验，完整桌面迁移、全语言排版和真实 3D 后端尚无工期估算。

## 附录（如何复核本报告）

以下各段均从含 `aurora-os/` 与 `doc/` 的工作区根目录运行。[本轮环境](../aurora-os/build/aui-appendix/eeLive3S/environment.log)为 WSL Ubuntu、Bash 和 Python 3.14.4。P2 复核使用 Python 标准库 `tomllib`。只核对历史证据时，可以直接运行 [P1-4 归档复核](#p1-4-归档复核)和 [P2 离线复核](#p2-离线复核)，无需重新构建或启动 QEMU。归档位于本机 `aurora-os/build/`，仅有 Git 提交无法复原这些文件。

**此前附录实跑结果。** 单窗服务复核加入前，从下文提取五段 Bash 命令，各自在工作区根目录执行，[五段退出码均为 0](../aurora-os/build/aui-appendix/eeLive3S-recheck/steps.log)。[第二次计时](../aurora-os/build/aui-appendix/eeLive3S-recheck/02.log)的预热 P95 从 9.362 降至 8.273 ms，与第 4 节首轮分别记录。第二次的临时目录在 WSL 会话结束后已不可用，保留了[复跑日志和退出码](../aurora-os/build/aui-appendix/eeLive3S-recheck/SHA256SUMS)。逐像素复核使用首轮归档的三张图。每轮测试结束后，将需要留存的证据转存到工作区，核对后清除该轮 WSL 临时文件。

### 当前工作区的宿主回归

本机使用仓库固定的 Rust 与 Cargo 1.99.1，依赖已缓存。工作区包含未提交改动，`git rev-parse HEAD` 只标识基础提交。本轮 [18 个库](../aurora-os/build/aui-appendix/eeLive3S/lib.log)共 1,069 项、[两个示例](../aurora-os/build/aui-appendix/eeLive3S/examples.log)共 4 项通过。[`ktests`](../aurora-os/build/aui-appendix/eeLive3S/ktests.log) 只列出已有默认 ELF 的 118 个登记项，和 P2 归档中实际执行的 189 项分开计算。

综合探针对照 [results-verified.txt](aui-review/results-verified.txt)。与[文件管理器对齐前](aui-review/results-pre-alignment.txt)相比，[唯一变化](../aurora-os/build/aui-appendix/eeLive3S/drag/initial.diff)为第 42 行拖窗时相邻帧间改变的像素数。隔离副本仅撤回文件管理器的对齐改动，计数恢复为 326,490。按坐标[对比变化位置](../aurora-os/build/aui-appendix/eeLive3S/drag/comparison.log)，现版新增 49 处、减少 37 处，净增 12 处，局部绘制偏差仍为 0。保留[原版](aui-review/results.txt)和[仅修复编辑器内容保护的版本](aui-review/results-p0-1.txt)。

```bash
set -euo pipefail
export PYTHONIOENCODING=utf-8 PYTHONUTF8=1
out=$(mktemp -d)
echo "$out"
(
  cd aurora-os || exit 1
  git rev-parse HEAD
  export CARGO_TARGET_DIR="$out/target"
  cargo test --offline --locked -p 'aui-*' --lib
  cargo test --offline --locked -p aui-host --example golden --example glass
  if test -f target/x86_64-unknown-none/debug/aurora-kernel ||
     test -f target/x86_64-unknown-none/release/aurora-kernel; then
    python3 -B tools/aurora.py ktests
  else
    echo "未构建内核，跳过登记项列表" >&2
  fi
)
python3 -B doc/aui-review/run.py --repo aurora-os --verify \
  --ppm "$out/browser.ppm" --samples "$out/frames" > "$out/results.txt"
diff -u --strip-trailing-cr doc/aui-review/results-verified.txt "$out/results.txt"
```

- [run.py](aui-review/run.py) 只引用本地库，在临时目录生成 Cargo 工程。`--verify` 先检查字形覆盖，再启用探针断言。省略该选项只输出历史观察项。`ktests` 在这里仅列出登记项。产品代码变更仍需按仓库要求执行构建、静态检查、内核用例、系统测试和负样本验证。
- [probe.rs](aui-review/probe.rs) 中 `editor` 与 `history_boundaries` 比较原文和撤销状态，`desktop_editor` 复现桌面快捷键，`text_input` 检查字形与候选，`pixels`、`layers`、`scheduling` 检查绘制和提交，`drag` 与 `desktop` 比较局部和全屏帧。固定点击位置仅适用于当前默认布局。升级布局后应优先改为按稳定控件标识定位。
- 图 1 来自 `original.ppm`、`pasted.ppm` 的状态栏及 `browser.ppm` 的标题。图 2 以 `initial.ppm` 为底，叠加三个 `clip-*.ppm` 的非零区域，另加测量标注。双状态比对在 Rust 中按 32 位像素完成，PPM 只保留可见 RGB。
- 源码链接指向工作区当前实现，原版故障以 [results.txt](aui-review/results.txt) 为准。指向 `aurora-os/build/` 的日志和图片需要保留对应的本机归档。若另一份本地主仓有两个提交，可运行 `git diff --stat ecee4d84 edb973ce -- 'crates/aui-*' user/auicalc kernel/src/display kernel/src/main.rs` 核对差异。较新的设备记录仅作进度对照。
- 对外部框架的说明以第 2 节及保存小节所链官方资料为准。原评审使用工作区已保存的官方页面文本核对对应行为，未在线确认各框架最新版本。

### P1-4 性能回放

从工作区根目录运行。首次运行记录正常回放，第二次运行故意翻转一个像素。[回放程序](../aurora-os/crates/aui-host/examples/glass.rs#L242)只打印 P95 比较结果，最后一步另行检查采样下降至少 50%、预热 P95 不恶化及负样本。计时随宿主负载波动，无需与历史纳秒数相等。

```bash
(
set -euo pipefail
export PYTHONIOENCODING=utf-8 PYTHONUTF8=1
cd aurora-os
out=$(mktemp -d)
echo "$out"
export CARGO_TARGET_DIR="$out/target"
cargo run --release --locked --offline -p aui-host --example glass | tee "$out/glass.log"
if cargo run --release --locked --offline -p aui-host --example glass -- \
  --negative --diff-dir "$out/negative" > "$out/negative.log" 2>&1; then
  echo "未检出注入的错误像素" >&2
  exit 1
else
  echo "$?" > "$out/negative.exit"
fi
python3 -B ../doc/aui-review/audit_glass.py "$out"
)
```

### P1-4 归档复核

[本轮清单](../aurora-os/build/aui-appendix/eeLive3S/SHA256SUMS)覆盖 58 个文件，包括宿主探针、任务栏和 P2 复核输出。库和示例日志保留测试结果与编译警告汇总。两个外部文件清单另核对当前 8 个构建输入与 6 个评审文件，未覆盖整个仓库。

```bash
(
set -euo pipefail
export PYTHONIOENCODING=utf-8 PYTHONUTF8=1
cd aurora-os
out=build/aui-appendix/eeLive3S
review=../doc/aui-review
(cd "$out" && sha256sum -c SHA256SUMS)
python3 -B "$review/audit_glass.py" "$out" | diff -u "$out/glass-audit.log" -
diff -u --strip-trailing-cr "$review/results-verified.txt" "$out/results.txt"
sha256sum -c "$out/source.sha256"
(cd "$review" && sha256sum -c "../../aurora-os/$out/review.sha256")
)
```

### P2 离线复核

**[六组命令](../aurora-os/build/aui-appendix/stay-MQzgJbUl/run.txt)在 WSL 均退出 0。** 下方十条新记录和 67 条历史记录均与各自的逐轮结果一致，计数保留预期故障和排除轮。

**保留客户进程。** [本机归档](../aurora-os/build/verify-p2-baseline/stay-MQzgJbUl/SHA256SUMS)含十份启动盘、五份故障 ELF、177 张截图和每轮串口。`--verify` 只复核指定采集轮。完整复核按时间顺序检查基线、首轮、五项变异、还原、普通 framebuffer、复跑，并将结果与[逐轮记录](aui-review/p2-stay.txt)对照。`prior/` 留存上版的 11 个源码文件，`prior/review/` 留存修复采集时机后的 35 个评审文件。

```bash
(
set -euo pipefail
export PYTHONIOENCODING=utf-8 PYTHONUTF8=1
cd aurora-os
review=../doc/aui-review
base=build/verify-p2-baseline
trial=$base/stay-MQzgJbUl
(cd "$trial" && sha256sum --quiet -c SHA256SUMS)
(cd "$trial/prior" && sha256sum --quiet -c ../prior.sha256)
(cd "$trial/prior/review" && sha256sum --quiet -c ../../../../aui-appendix/capture-zHMpuhnK/review.sha256)
(cd "$review" && sha256sum --quiet -c "../../aurora-os/$trial/review.sha256")
sha256sum --quiet -c "$trial/source.sha256"
python3 -B "$review/p2_stay.py" "$trial/shots-2" --verify
python3 -B "$review/audit_p2_stay.py" "$trial" | diff -u "$review/p2-stay.txt" -
python3 -B "$trial/compare.py" | diff -u "$trial/elf-compare.log" -
python3 -B "$review/replay_p2_capture.py" "$base" --stay | diff -u "$trial/windows-replay-all.log" -
)
```

**历史版本。** [四组原命令](../aurora-os/build/aui-appendix/live-recheck-7grr6fni/run.txt)和[修复后的五组命令](../aurora-os/build/aui-appendix/capture-zHMpuhnK/appendix/run.txt)均退出 0。Windows 与 WSL 核对下表 55 条记录，再加最早八帧版的 [12 条记录](aui-review/p2-composite.txt)，共 67 条逐行一致。计数包括预期故障和排除轮。双窗服务当时的 33 个评审文件另存于 `capture-zHMpuhnK/original/`，原清单保持不变。

| 证据 | 记录数 | 归档清单 | 这次读回的启动盘及故障 ELF |
|---|---:|---:|---|
| [双窗服务](aui-review/p2-live.txt) | 19 | 327/327 | ZIP 内 19 份启动盘、14 份故障 ELF |
| [单窗服务](aui-review/p2-service.txt) | 12 | 267/267 | ZIP 内 12 份启动盘、6 份故障 ELF |
| [连续拒绝](aui-review/p2-retry.txt) | 9 | 185/185 | [WSL 原盘 9 份、故障 ELF 5 份](../aurora-os/build/aui-appendix/live-recheck-7grr6fni/03.log) |
| [永久丢回执](aui-review/p2-loss.txt) | 15 | 283/283 | [WSL 原盘 15 份](../aurora-os/build/aui-appendix/live-recheck-7grr6fni/04.log)，第 2 轮仍排除 |

**双窗服务与复制中改写。** [本机归档](../aurora-os/build/verify-p2-baseline/live-zHMpuhnK/SHA256SUMS)与[逐轮结果](aui-review/p2-live.txt)配套。单轮 `--verify` 核对 36 帧和设备截图。完整复核另查启动分区内核、故障 ELF、预期错误、各阶段映射、八份票据变更及两轮排除条件。装载段比较日志原为 CRLF，仅对这份文本忽略行末 CR。最后一条命令用改动前的副本核对当时的 11 个源码文件。

```bash
(
set -euo pipefail
export PYTHONIOENCODING=utf-8 PYTHONUTF8=1
cd aurora-os
review=../doc/aui-review
trial=build/verify-p2-baseline/live-zHMpuhnK
capture=build/aui-appendix/capture-zHMpuhnK
(cd "$trial" && sha256sum --quiet -c SHA256SUMS)
(cd "$capture/original" && sha256sum --quiet -c ../../../verify-p2-baseline/live-zHMpuhnK/review.sha256)
(cd "$review" && sha256sum --quiet -c ../../aurora-os/build/verify-p2-baseline/stay-MQzgJbUl/review.sha256)
python3 -B "$review/p2_live.py" "$trial/shots-2" --verify
python3 -B "$review/audit_p2_live.py" "$trial" | diff -u "$review/p2-live.txt" -
python3 -B "$trial/compare.py" | diff -u --strip-trailing-cr "$trial/elf-compare.log" -
(cd build/verify-p2-baseline/stay-MQzgJbUl/prior && sha256sum --quiet -c ../../live-zHMpuhnK/source.sha256)
)
```

**单窗服务。** [旧版归档](../aurora-os/build/verify-p2-baseline/service-jP9ZVHHE/SHA256SUMS)含 12 次启动的日志、152 张截图和 `images.zip`。脚本读回包内每个 `/boot/aurora.bin` 与故障 ELF，缺盘即失败。旧版 `source.sha256` 中的 `surface_pair.rs`、`clients.rs` 和 `service.rs` 已更新。以下三组均按现版清单核对采集器，单窗版还按现版核对新增双窗记录的 `p2-interface.md`。其余文件按各自旧清单核对。

```bash
(
set -euo pipefail
export PYTHONIOENCODING=utf-8 PYTHONUTF8=1
cd aurora-os
review=../doc/aui-review
trial=build/verify-p2-baseline/service-jP9ZVHHE
(cd "$trial" && sha256sum --quiet -c SHA256SUMS)
(cd "$review" && sha256sum --quiet -c <(grep -Ev '  (capture_p2_composite\.py|p2-interface\.md)$' "../../aurora-os/$trial/review.sha256") &&
  sha256sum --quiet -c ../../aurora-os/build/verify-p2-baseline/stay-MQzgJbUl/review.sha256)
python3 -B "$review/audit_p2_service.py" "$trial" | diff -u "$review/p2-service.txt" -
)
```

[连续拒绝的九份记录](aui-review/p2-retry.txt)含 19 帧对照、25 帧首轮、五个负样本、还原和复跑。脚本成功表示正常轮和预期失败轮都符合对应判据。复核时[归档清单](../aurora-os/build/aui-appendix/eeLive3S/retry-archive.log) 185/185、评审文件 18/18、选定源码 9/9 相符。清单未收录同目录的 `scroll/`。原始启动盘和五份故障 ELF 另存于 WSL，只有执行 `--images` 才会读回。下方两组命令会明确报告原盘缺失。

```bash
(
set -euo pipefail
export PYTHONIOENCODING=utf-8 PYTHONUTF8=1
cd aurora-os
review=../doc/aui-review
trial=build/verify-p2-baseline/retry-apG3sgCa
(cd "$trial" && sha256sum -c SHA256SUMS)
(cd "$review" && sha256sum -c <(grep -v '  capture_p2_composite\.py$' "../../aurora-os/$trial/review.sha256") &&
  sha256sum --quiet -c ../../aurora-os/build/verify-p2-baseline/stay-MQzgJbUl/review.sha256)
python3 -B -m unittest discover -s "$review" -p 'test*.py'
python3 -B "$review/audit_p2_retry.py" "$trial" | diff -u "$review/p2-retry.txt" -
# 若需读原盘，先把本机 history/retry.tar.gz 解至新目录并设置 AURORA_HISTORY 为该目录的绝对路径。
# 本机归档 build/gpu-verify/tab-g0-CIolrDaV/history/retry.tar.gz，解压后可用 AURORA_HISTORY 指定解压根目录。
images="${AURORA_HISTORY:-/var/tmp}/aui-p2-retry.apG3sgCa/build"
if test -d "$images"; then
  python3 -B "$review/audit_p2_retry.py" "$trial" --images "$images" | diff -u "$review/p2-retry.txt" -
  python3 -B "$review/compare_p2_retry.py" "$trial" --images "$images" | diff -u "$trial/elf-compare.log" -
  echo "已读回 9 份启动盘和 5 份故障 ELF，首轮与还原轮差异符合归档"
else
  echo "原盘目录缺失，未验证盘内内核、故障 ELF 和装载段" >&2
fi
# 独立检查当前工作区与当时选定的 9 个源码文件是否一致。
sha256sum -c "$trial/source.sha256"
)
```

上一个版本的 [15 份丢回执记录](aui-review/p2-loss.txt)包含早期版本、排除轮、原版两轮及还原轮、七组负样本和运行器修复后三轮。[复核日志](../aurora-os/build/aui-appendix/eeLive3S-recheck/05.log)中归档 283/283、评审文件 12/12 相符，15 份原盘读回一致，另两轮中断试验各 189/189。归档根目录的 `source.sha256` 对应原版，`runner/` 下的清单对应运行器修复版。旧清单用于核对当时的副本，当前双窗试验源码已更新。

```bash
(
set -euo pipefail
export PYTHONIOENCODING=utf-8 PYTHONUTF8=1
cd aurora-os
review=../doc/aui-review
trial=build/verify-p2-baseline/loss-bsrmQOEJ
(cd "$trial" && sha256sum -c SHA256SUMS)
(cd "$review" && sha256sum -c <(grep -v '  capture_p2_composite\.py$' "../../aurora-os/$trial/runner/review.sha256") &&
  sha256sum --quiet -c ../../aurora-os/build/verify-p2-baseline/stay-MQzgJbUl/review.sha256)
python3 -B "$review/audit_p2_loss.py" "$trial" | diff -u "$review/p2-loss.txt" -
# 本机归档 build/gpu-verify/tab-g0-CIolrDaV/history/loss.tar.gz，解压后可用 AURORA_HISTORY 指定解压根目录。
images="${AURORA_HISTORY:-/var/tmp}/aui-p2-loss.bsrmQOEJ/build"
if test -d "$images"; then
  python3 -B "$review/audit_p2_loss.py" "$trial" --images "$images" | diff -u "$review/p2-loss.txt" -
  echo "已读回 15 份启动盘，原第 2 轮仍排除"
else
  echo "原盘目录缺失，未验证丢回执试验的盘内内核" >&2
fi
for run in 3 4; do
  python3 -B "$review/p2_abort.py" \
    "build/verify-p2-baseline/exit-TFNjg1p7/shots-$run" --verify
done
)
```

### P2 采集脚本兼容性

`--stay` 在下方六版基础上加入首轮、还原和复跑三份 43 帧串口。[全部九份记录](../aurora-os/build/verify-p2-baseline/stay-MQzgJbUl/windows-replay-all.log)的原始帧行和分段 CRLF 各核对 258 个时点。18 个缺帧或换序反例均在预期位置被拒，其中新增的六个都命中 `stay-resume`。未加参数时仍复核原六版。

[分段回放脚本](aui-review/replay_p2_capture.py)分别选用 8、13、19、25、28、36 帧的六份真实串口记录。每条帧标记先写到 LF 之前，再补齐 LF。脚本调用现场采集函数，用文件名和触发字节位置代替 QMP 截图，另与已有 PPM 文件清单核对。每份串口再转换为 CRLF 重放。两种格式各 [129 个时点通过](../aurora-os/build/aui-appendix/capture-zHMpuhnK/windows-replay.log)。六份记录各删一帧、交换两帧，12 项反例均在预期帧被拒，双窗版命中 `split64`。这些反例只改临时副本。

[修复前后对照](../aurora-os/build/aui-appendix/capture-zHMpuhnK/crlf-control.log)中，旧版在 CR 后就触发了 `overlap` 和 `sealed`。原始帧标记均以 LF 结束，提前截图只在分段送入 CRLF 时重现。[Windows](../aurora-os/build/aui-appendix/capture-zHMpuhnK/windows-review.log) 与 [WSL](../aurora-os/build/aui-appendix/capture-zHMpuhnK/appendix/03.log) 的评审测试从 105 项增至 110 项，全部通过。两端工具测试各 107 项通过。下方另核对最早八帧版的 12 条记录及修复后的实采轮。

```bash
(
set -euo pipefail
export PYTHONIOENCODING=utf-8 PYTHONUTF8=1
cd aurora-os
review=../doc/aui-review
capture=build/aui-appendix/capture-zHMpuhnK
base=build/verify-p2-baseline
(cd "$review" && sha256sum --quiet -c ../../aurora-os/build/verify-p2-baseline/stay-MQzgJbUl/review.sha256)
(cd "$capture/kvm" && sha256sum --quiet -c SHA256SUMS)
(cd "$base/composite-gHahl8r6" && sha256sum --quiet -c SHA256SUMS)
python3 -B "$review/audit_p2_composite.py" "$base/composite-gHahl8r6" | diff -u "$review/p2-composite.txt" -
python3 -B "$review/replay_p2_capture.py" "$base" | diff -u "$capture/windows-replay.log" -
python3 -B "$review/p2_live.py" "$capture/kvm" --verify | diff -u "$capture/kvm/verify.log" -
for shot in "$capture/kvm/"*.ppm; do
  cmp "$shot" "$base/live-zHMpuhnK/shots-2/$(basename "$shot")"
done
)
```
