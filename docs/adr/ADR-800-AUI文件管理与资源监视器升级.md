# ADR-800：AUI 文件管理与资源监视器升级——固定容量可写文件树、进程/性能双页与 host-ui 样式对齐

状态：已采纳（2026-12-23；`aui-desktop` 宿主测试 **36 passed / 0 failed**、`aui-render` **61 passed / 0 failed**，`aui-desktop` clippy 零告警，`aurora.py check` **57/57 ok**，`live-iso,desktop-ui` 内核与桌面 ISO 重建，OVMF/KVM QMP 19 张截图复验通过；未改 syscall ABI、锁序、`mm`/`sched`/`trap`，未引入新依赖/堆/`unsafe`）

- 范围：新增 `crates/aui-desktop/src/apps/files.rs`、`crates/aui-desktop/src/apps/monitor.rs`；修改 `crates/aui-desktop/src/{apps.rs,lib.rs,paint.rs,tests.rs}`、`docs/BASELINE.md`、`docs/baseline-snapshot.json`、`docs/design/AUI方案-图形栈与界面框架详细文档-整理稿.md`、`docs/adr/ADR-800-*.md`、`BACKLOG.md`
- 关联：ADR-796（desktop-ui）、ADR-797（脏区/栈/悬停）、ADR-799（按 host-ui 重写渲染与 8 位 alpha）；外部参考只做交互与产品能力调研，不复制代码、不引入依赖：<https://github.com/Koimsurai/Arke>、<https://github.com/HuhDept/WinRust>

## 背景

用户要求“继续吧 文件管理系统 资源管理系统 优化下，参考这两个项目”。上一轮（ADR-799）AUI 已按 host-ui 样式对齐外壳与 9 个内置应用，但 Files 仍是 4 个静态目录 + 只读演示列表，Monitor 仍是 3 张静态卡片，缺少 host-ui 已有的多选、回收站、复制粘贴、重命名、右键菜单与进程/性能双页。本轮在 `no_std`、零 `unsafe`、零堆与固定容量数组边界内补齐文件管理与资源监视器，并保持与 `crates/host-ui/ui/apps/{files-app,monitor-app}.slint` 及 `crates/host-ui/src/{files,monitor}.rs` 的视觉 token / 几何一致。

## 决策

1. **Files 升级为固定容量可写文件树模型**（`apps/files.rs`）：
   - 容量与类型：`FILE_NAME_CAP=32`、`SEARCH_CAP=24`、`PATH_CAP=56`、`NOTICE_CAP=56`、`DIR_ENTRY_CAP=8`、`DIR_POOL=16`、`BASE_DIRS=13`、`TRASH_CAP=6`、`CLIP_CAP=4`、`HIST_CAP=12`；`FileDir::{Root,Home,Aurora,Desktop,Documents,Downloads,Pictures,Music,Projects,KernelDocs,Design,Usb,Trash,Dynamic(u8)}`；`FileEntry` 固定字段 `name/kind/size_kb/date/child`。
   - 初始树对齐 host-ui 原型：Documents 6 项（内核文档、设计稿、开发文档.docx、桌面截图.png、main.rs、README.md）、Downloads 2 项、内核文档/设计稿/图片/音乐/项目资料/U 盘等基础目录、回收站初始 5 项并记录 origin；默认打开 Documents。
   - 能力：侧栏导航 + 历史返回/前进/上级 + 路径编辑（校验/失败红框/Esc 取消）；搜索（大小写不敏感、清除/焦点）；隐藏项/扩展名/分隔线/复选框四开关；多选/全选/行激活；排序名称/大小/日期（日期档升序=最新在前，目录恒在前）；缩放 0–100（图标 16–48 px，行高 40–72 px）；新建文件夹/新建文本；重命名（ASCII 追加、UTF-8 前缀保持完整、空名/含 `/`/同名拒绝）；复制/剪切/粘贴（内部剪贴板最多 4 项，目录克隆、跨目录移动、防自身子树、容量预检，支持基础目录子项移动）；删除到回收站、还原、永久删除、清空；底部通知。
   - 菜单常量：普通右键 10 项 `["刷新","打开","打开方式","新建文件夹","新建文本文档","重命名","复制","剪切","粘贴","删除"]`（188×319），回收站 4 项 `["刷新","还原","永久删除","清空回收站"]`（188×133），更多 4 项（210×140）。
2. **Monitor 升级为进程/性能双页资源管理器**（`apps/monitor.rs`）：
   - 7 个初始进程（PID1 `aurora-kernel` / PID52 `aurora-desktop` 受保护，另有 AuroraFS 服务、网络服务、终端、文件管理、索引服务），`PROC_MAX=12`；40 格 CPU/内存/磁盘/网络历史、4 核利用率、确定性 LCG 每秒刷新。
   - 进程页：排序（名称/CPU/内存/PID，CPU 默认降序、名称默认升序）、选中 PID、结束进程（受保护 PID 拒绝并提示、普通进程移出列表并提示“已结束 <名>”）；性能页：2×2 CPU/内存/磁盘/网络卡片，展示当前值、CPU 4 核迷你条、历史柱状图与 25/50/75% 参考线；磁盘 412/512 GB、内存合计 16 GB。
   - 通知只由下一次显式操作（切页签/排序/选择/结束）清除，不再被每秒 `tick` 吞掉，保证用户能看到“受保护进程不能结束/已结束 …”。
3. **事件层与绘制对齐 host-ui 视觉**（`lib.rs` / `paint.rs`）：
   - `Desktop` 新增 `monitor: MonitorState`、`files_zoom_drag`；补全 Files 控件几何（工具按钮、列头、行、缩放滑块、重命名栏、搜索框/清除、更多/右键菜单项、回收站/普通菜单高度）与 Monitor 页签/表头/行/结束按钮/性能卡几何。
   - 点击/悬停/右键/滚轮/键盘/tick 全接通：Files 弹层优先消费；标题栏搜索框聚焦/清除；内容区右键按行建立菜单并夹紧；Esc 逐层关弹层或取消输入；滑块拖动缩放；列表/进程滚轮滚动；tick 仅当 Monitor 可见且未最小化时推脏区。
   - `paint_files` 重写为侧栏卡片、面包屑/搜索、重命名栏、工具条（返回/前进/上级按可用性置灰、回收站切还原/清空）、路径栏、列头排序箭头、真实行（复选框/类型图标/权限/大小/日期/剪切变暗/悬停选中/空态/滚动条）与底栏（选择摘要/通知/剪贴板）；`paint_monitor` 重写为页签 + 摘要、进程表（状态点/盾牌/CPU 一位小数/内存/状态/PID/排序箭头/滚动条）与性能 2×2 历史卡；移除旧 `stat_card`/`file_date` 静态实现。
   - 桌面右键“新建文件夹/新建文本文档”和文件激活/桌面图标“回收站”接入新模型；文件激活按扩展名切 Editor/Photos/Browser/Terminal。
4. **测试与质量收口**：新增 3 条宿主测试（文件模型写操作/回收站/剪切移动/排序/搜索/路径；Files 菜单/右键/重命名/搜索/路径/缩放/排序/回收站 UI；Monitor 页签/排序/受保护/结束/局部脏区/tick 确定性与小屏渲染），并加 `size_of::<FilesState>() <= 8192`、`size_of::<MonitorState>() <= 4096` 栈预算护栏；公共项补文档并由 clippy 清掉 aui-desktop 告警。测试直接抓到两个问题：`rename_push` 原逻辑会截断 UTF-8 尾部导致“名称不是有效文本”，改为行尾直接追加 ASCII；QMP 实测发现 `tick` 每秒清空 Monitor 通知，删除该清除并加回归断言。

## 判据与读数（2026-12-23）

- **宿主测试**：`cargo test -p aui-desktop` **36 passed / 0 failed**（33→36）；`cargo test -p aui-render` **61 passed / 0 failed**；`cargo clippy -p aui-desktop --all-targets --no-deps` 对 `aui-desktop` 零告警（`aui-text` 3 条、`aui-calc` 1 条既有依赖告警未动）；`cargo build --target x86_64-unknown-none -p aurora-kernel --features live-iso,desktop-ui` 成功。
- **静态门禁 / 基线**：`docs/BASELINE.md` host_tests 1306→**1309**，`gen_baseline_snapshot.py --write` 重生 `docs/baseline-snapshot.json`（aui-desktop 33→36，总 1306→1309）；`PYTHONIOENCODING=utf-8 PYTHONUTF8=1 python3 tools/aurora.py check` **57/57 ok、0 FAIL**（`.scratch/check800.log`）。
- **变异 / 负样本**：
  - 新文件测试首次跑在 `rename_commit` 红：`notice=名称不是有效文本 rename_len=11`，根因是把 UTF-8 字符只剥到续字节起始而留下残缺 lead byte；改为行尾追加后绿，名称“内核文档”→”内核文档z”在宿主与 QMP 均可见。
  - `paint.rs` 的 `unused variable name_r`、`file_kind_label` 死代码与 129+40 个 `missing_docs` 全部补齐/清除；clippy 的 `manual_range_contains`、`manual_case_insensitive_ascii`、`collapsible_if`、`let...else`、`is_multiple_of` 逐项修正。
  - 受保护进程结束保持 7 项且给出警告；普通进程结束 7→6、选中清空、通知“已结束 AuroraFS 服务”跨 tick 保留（QMP 19）。
- **内核与镜像**：`cargo build --target x86_64-unknown-none -p aurora-kernel --features live-iso,desktop-ui` 产出 ELF **42,960,888 B**，sha256 `408570440020a0a0f60c93fe2434daad439615cc06c8949d6a5ed3d96bd5bb5a`；`xorriso` 打包 `build/release/Aurora-OS-beta-20261223-desktop-ui.iso` **46,923,776 B**，sha256 `1e5071f8cc47eb6b8cfbc445cde08cc9088db1dadff1fc624ef037284ca0e03c`。
- **QEMU / QMP 实测**（WSL，q35 / OVMF / KVM / 4 核 / 2 GiB，`-vnc :96`，脚本 `.scratch/qmp800_desk.py` + `.scratch/run800_interact.py`，19 张 `.scratch/desk800-01..19.png`）：
  - 约 **3.20 s** 出现 `desktop-ui: ready`，串口锚点 `desktop-ui: beta 产品档…`、`AUI 桌面启动 分辨率=1280x800 双缓冲=true`、`desktop-ui: ready 事件循环进入（PS/2 键鼠 + 脏矩形重绘）`、`首帧脏矩形提交 n=3` 齐全；无 panic。
  - Files：`02-files-more` 四开关菜单展开并显示勾选态；点击“显示复选框”后复选框列隐藏（`03`）；右键行菜单 188×319 在指针处展开且“重命名”悬停高亮（`04/05`）；点击重命名输入 `z` → 输入框“内核文档z”（`06`），回车提交后列表项改名并重排（`07`）；搜索 `readme` 过滤到 `README.md`（`08`），清除按钮恢复 6 项（`09`）；缩放滑块拉到 100 行高 72 且大图标（`10`），点回约 38%（`11`）；删除首项进回收站（`12`）；双击桌面“回收站”打开 `/home/aurora/.Trash`，显示 6 项（`13`）；回收站右键 188×133 菜单与 4 项（`14`）。初始桌面（`01`）`Files(150,70,1000×560)` 与 host-ui 样式一致，6 项与底栏/缩放条正常。
  - Monitor：Dock 第 4 槽打开 `任务监视器` 后 7 进程按 CPU 降序，含盾牌/状态点/一位小数 CPU/内存/PID 与底栏摘要（`15`）；切性能页显示 2×2 卡与 40 格柱状图，等待 2.2 s 后历史刷新（`16`）；选首行受保护 `aurora-kernel` 后按钮变红（`17`），点击后 7 项不变且橙色警告“受保护进程不能结束”跨 1.3 s 仍显示（`18`）；选第三行 `AuroraFS 服务` 结束后列表 6 项、按钮置灰、绿色通知“已结束 AuroraFS 服务”跨 tick 保留（`19`）。
  - 首轮 QMP（旧内核）曾捕获 `18-monitor-protected-notice` 底栏只剩摘要、通知被 `tick` 清空；删除 `tick` 清通知并加宿主断言后重跑，最终 18/19 均保留通知。

## 产物

- 新增：`crates/aui-desktop/src/apps/files.rs`、`crates/aui-desktop/src/apps/monitor.rs`、`docs/adr/ADR-800-*.md`、`.scratch/qmp800_desk.py`、`.scratch/run800_interact.py`、`.scratch/desk800-*.png`、`.scratch/desk800-serial.txt`。
- 修改：`crates/aui-desktop/src/{apps.rs,lib.rs,paint.rs,tests.rs}`、`docs/BASELINE.md`、`docs/baseline-snapshot.json`、`docs/design/AUI方案-图形栈与界面框架详细文档-整理稿.md`、`BACKLOG.md`。
- 重建产物：`target/x86_64-unknown-none/debug/aurora-kernel`（desktop-ui 档，42,960,888 B）、`build/release/Aurora-OS-beta-20261223-desktop-ui.iso`（46,923,776 B）。

## 未做 / 诚实边界

- Files 仍是**进程内固定容量演示文件树**，不接 VFS、不落盘、不跨重启持久化；`Dynamic` 目录与回收站条目都在内存里。Monitor 仍是**确定性演示数据**，未读取真实内核调度器/内存/磁盘/网络采样，结束进程只改演示列表，不调用真实 kill/syscall。
- 参考的 Arke / WinRust 只用于交互与能力对照（路径/排序/回收站/多选/详情/性能历史/进程表），未引入依赖、未复制源码，也未实现 Arke/WinRust 的完整功能（如树视图、缩略图预览、磁盘占用树图、网络连接表、真实进程控制）。
- 文件右键“打开方式”与更多菜单的子项仅提供菜单入口/开关，不弹出二级应用选择器；“永久删除”/“清空回收站”在演示树下不可恢复；基础目录跨目录剪切采用克隆后删除，动态目录槽上限（16）触发时只给通知。
- 文本仍为 4bit 位图字形、图标为自绘线性图标，非 host-ui SVG/矢量字体像素等价；玻璃无真实背景模糊；Monitor 性能曲线为 40 点环形历史而非真实采样。
- 仅验证 1280×800 QEMU/OVMF/KVM 稳定态截图；640×400 小屏仅宿主渲染测试不 panic；默认档 ktests、全量 QEMU 判定矩阵、Miri、真机 0/51、ISO 签名未验证；AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。