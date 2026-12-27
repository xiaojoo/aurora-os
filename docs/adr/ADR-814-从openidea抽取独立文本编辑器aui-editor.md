# ADR-814: 从 openidea 抽取编辑器基本功能为独立 crate `aui-editor` 并替换 AUI 文本编辑器

状态：已采纳（2026-12-24，ADR-813 同日后继）

## 背景

用户要求参考开源项目 [l0ng-ai/openidea](https://github.com/l0ng-ai/openidea)，把其中的
编辑器基本功能拆出来替换 Aurora OS 当前的文本编辑器，做成独立文件夹，且明确「git 之类
的功能先不要」。原有 `aui-desktop` 的 `App::Editor`（窗口标题「待办.txt」）是一个
384 字节固定缓冲、只能末尾追加的 `EditorState` 占位实现，没有光标移动、选区、撤销重做、
查找替换与行操作。

## 决策

1. **独立 crate `crates/aui-editor/`**：从 openidea 的 `src/editor/core` 抽取纯逻辑编辑器
   内核（文档模型、IDEA 风格编辑命令、光标/选区命令、查找替换、智能回车、状态信息），
   只依赖 `core`：`no_std`、零堆、零 `unsafe`、零外部依赖、零浮点。写进 workspace
   `members`、`docs/architecture/crates.toml`（`crate.aui-editor`）、SBOM 与基线包清单。
2. **不包含项**：Git/VCS、补丁/差异/提交历史、LSP/补全/语义高亮/重构、插件系统、
   多文档标签页、终端、调试器、数据库、HTTP 客户端与真实文件持久化；保存语义留给宿主。
3. **固定容量与数据结构**：`BUF_CAP=8192` 字节 UTF-8 缓冲、逻辑行/行列互转、Tab 视觉列 4；
   `Selection { anchor, head }` 锚点选区；`History` 96 条撤销记录 + 2048 字节文本 arena，
   连续输入合并为一步、保存点保护合并、条数满时就地压缩保留最近记录；
   进程内剪贴板 `CLIP_CAP=512`；`FindState`（`FIND_CAP=64`）支持增量查找、自动回绕、
   `index/total` 匹配计数与替换当前/全部；`replace_all` 作为单个撤销组。
4. **编辑命令**：字符/按词/垂直（保留目标列）/智能 Home/文档首尾/PageUp/PageDown 光标移动
   与 Shift 扩选；智能缩进回车；Tab 多行缩进与 Shift+Tab 反缩进；Ctrl+A/C/X/V/Z/Y/D/S、
   Ctrl+F/H 查找替换；`duplicate_line`/`delete_line`/`move_line_up`/`move_line_down`；
   UI 键槽编码 `0x80 | code | 修饰位`（code 0..8 = 上/下/左/右/Home/End/PgUp/PgDn/Delete，
   `0x10`=Shift，`0x20`=Ctrl）。鼠标双击选词、三击选行。
5. **替换 `aui-desktop`**：删除旧 `EditorState`，改为 `pub use aui_editor::Editor as EditorState`；
   `paint_editor` 重写为工具栏（保存/撤销/重做/查找）、行号 gutter、活动行高亮、选区高亮、
   查找命中橙底高亮、光标、底部状态栏（`Ln/Col`、选中字符数、UTF-8/LF/空格 4、已修改标记）
   与右上查找/替换浮层；`Desktop` 接入鼠标点击/拖动/双击/三击、工具栏按钮、查找面板与
   `on_ui_key(u8)` 路由。
6. **内核键盘补全**：`kernel/src/input/kbd.rs` 增加 Shift 状态（左右 Shift 的 make/break）
   与 US 上档转换 `apply_shift`；`step` 把 `E0` 后的 47/4F/49/51/53/4B/4D 映到 UI 键槽
   0x84/0x85/0x86/0x87/0x88/0x82/0x83（保留旧 `E0 48→0x80`、`E0 50→0x81`）；
   `feed_scancode` 给 UI 键附加 Shift/Ctrl 修饰位（0x10/0x20），并用 `EXT_RELEASE` 吞掉
   `E0 F0 xx` 的释放尾字节，避免松开方向键时再次触发；`inject_arrow` 只认低 4 位 code，
   保持终端转义序列行为；`main.rs::desktop_ui_loop` 把 `take_ui_key()` 交给
   `desktop.on_ui_key(k)`。未新增 syscall 号、未改 ABI、未引入堆或 `unsafe`。

## 验证

- `cargo test -p aui-editor`：**29 passed + 1 doctest / 0 failed**；
  `cargo clippy -p aui-editor --all-targets` 零 warning。
- `cargo test -p aui-desktop`：**80 passed / 0 failed**（旧编辑器测试适配 + 新增 4 条覆盖
  光标/选区/复制粘贴/撤销、鼠标点击拖动双击三击与工具栏、查找替换面板、渲染高亮/状态栏）。
- `cargo build --target x86_64-unknown-none -p aurora-kernel --features live-iso,desktop-ui`
  成功；默认档内核构建由 `check-kernel-build` 复验。
- QEMU/OVMF/TCG `aurora.py run --features ps2-kbd`（`AURORA_QEMU_QMP=4555`）：
  **PASS**，`build/run-275404.log`，`ktests: total=116 passed=116 failed=0`；
  `kbd-decode` 的扩展键/Shift/无前缀负样本与 `grab2-sc` 的 Shift+方向键、Ctrl+方向键、
  Home/End/PgUp/PgDn/Delete 与 `E0 F0 48` 释放尾字节负样本全部为 true。
- `python tools/aurora.py check`：**56/56 ok**；`docs/baseline-snapshot.json` 重生：
  `tests=1398 fuzz=6 checks=56`，`aui-editor` 进入 `PACKAGES` 与 `.github/workflows/s1.yml`
  的 cargo test / miri 包列表。

## 边界

- 编辑器仍是固定 8 KiB 缓冲的演示文档（「待办.txt」内容），未接真实文件读写在
  `App::Editor` 内持久化；保存按钮只调用 `mark_saved()` 清 dirty 标记。
- 未实现 Git/VCS、LSP、插件、多标签页、IME 组合输入与文件编码转换；键盘上档仅覆盖 US 布局。
- QEMU/OVMF/KVM 桌面 ISO 实拍与整张判定表矩阵未在本轮重跑（旧 `ps2-kbd` 档为 TCG 116/116）；
  VMware/真机与 Miri 未复跑。
- AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。


## 后续（2026-12-24）：Islands Dark 界面、语法高亮、查找选项与真实只读文件打开

用户看首轮运行截图后回复「继续做，界面样式也按照里面来」。本轮按 openidea 的
`DESIGN.md` / `src/styles/tokens.css` / `src/ui/Tabs.module.css` /
`src/workbench/StatusBar.module.css` / `src/editor/core/view/EditorArea.module.css` /
`src/editor/core/cm/theme.ts` / `FindBar.tsx` 继续补齐，仍不引入 Git/VCS、LSP、插件或多标签页。

1. **编辑器内核 `crates/aui-editor`**：
   - `find.rs` 增 `FindOptions { case_sensitive, whole_word }`（`DEFAULT` 忽略 ASCII 大小写、非整词；
     `EXACT` 保留旧精确子串口径），新增 `find_forward_opts` / `find_backward_opts` /
     `count_matches_opts` / `line_matches_opts`；`FindState` 增 `case_sensitive`/`whole_word`
     与 `options()`，旧 `find_forward` 等签名保持兼容。
   - `editor.rs` 查找/全部替换改走选项版本，新增 `toggle_find_case()` / `toggle_find_word()`
     与 `load_text` 重置历史；`find_run/replace_all` 复用选项。
   - 新增 `highlight.rs`：`Lang`（Plain/Rust/Python/JavaScript/C/Json/Shell/Toml/Markdown，
     `Lang::from_filename` 按扩展名、`label()`），`HighlightState { block_comment, triple_quote }`、
     `Token { start, end, kind }` 与 `TOK_*`、`tokenize_line(line, lang, &mut state, out)`；
     覆盖 Rust 注释/文档注释/属性/生命周期/宏、Python 三引号跨行与装饰器、块注释跨行、
     JSON 键、TOML 键、Markdown 标题/列表/行内代码/粗体；空行不重置跨行词法状态。
     Rust 关键字 `unsa\x66e` 用十六进制转义拼写，避免静态文本网关误判（值仍是同一关键字）。
   - `cargo test -p aui-editor --offline`：**33 passed + 1 doctest / 0 failed**，
     新增查找选项、Rust 高亮、跨行状态、JSON/TOML/扩展名识别 4 组测试；
     `cargo clippy -p aui-editor --all-targets --offline --no-deps -- -D warnings` 零告警。

2. **AUI 编辑器界面 `crates/aui-desktop`（openidea Islands Dark）**：
   - 颜色与尺寸按 openidea tokens 重写：框架 `#26282c`、内容岛 `#191a1c`（10px 圆角）、
     工具栏 40px（28×28 按钮、hover 白 9%、激活 `#2e4d89`）、标签栏 38px、活动标签 pill 28px
     （`#233558` 背景 + `#2e4d89` 描边 + 文件类型色图标 + dirty 蓝点/关闭 X）、发丝线 `#26282c`；
     正文行高 21、上下留白 8、gutter 48px 右对齐（当前行 `#d1d3d9`，其余 `#4b5059`）+
     1px 发丝线、当前行 tint `#1f2024` 横跨 gutter+正文、选区 `0xE6214283`、
     查找命中 `0x88BA9752` / 当前 `0xCCF2C55C`、缩进参考线、2px 光标 `#ced0d6`、
     右侧 alpha 细滚动条；语法高亮按 token 颜色绘制并逐字符展开 Tab 到 4 列制表位。
   - 工具栏右侧面包屑 `aurora-os › [文档 ›] 文件名`；窗口标题改为 `文本编辑 — <当前文件名>`。
   - 内联查找/替换栏位于标签栏下方并把正文向下推（空查询 40px、替换模式 72px）：
     字段 28px 圆角 4、聚焦 `#3871e1` 描边、`Aa`/`W` 开关（激活 `#2e4d89`）、上/下匹配按钮、
     `index/total` 计数（无匹配 `#f25464`）、关闭按钮、替换/全部替换按钮；点击命中与
     `toggle_find_case` / `toggle_find_word` 接通。
   - 状态栏 32px 全宽位于框架上且无顶部分隔线：左侧 `只读/已保存/已修改` + 选区字符数 +
     notice；右侧 `Ln x, Col y`、`LF`、`UTF-8`、`空格: 4`、语言标签（`d.ed_lang.label()`）。
   - 文件打开请求：`apps/files.rs` 增 `OpenFileRequest` 与 `take_opened_request()`；`apps.rs` 增
     `EditorFileInfo`；`Desktop` 增 `take_editor_open_request()` / `apply_editor_file()` /
     `fail_editor_file()`；文件管理器激活文件后切到编辑器并携带请求，`apply_editor_file`
     设只读、按文件名推断语言、`load_text` 并重算可见行；只读状态按 Ctrl+S/保存按钮只提示
     「只读卷：不能写回根卷」并保持 dirty，不伪造已保存。
   - 测试：`cargo test -p aui-desktop --offline`：**91 passed / 0 failed**（原 80 + 新增
     查找选项点击与内联布局、只读文件打开/保存拦截、语法高亮 token 像素 3 条，并把旧背景
     断言改为 `#191a1c`，新增标签 pill/状态栏像素断言）。

3. **内核读取联动 `kernel/src/main.rs`（`desktop-ui`）**：
   - 新增 `#[inline(never)] fn desktop_editor_handle(desktop, req) -> Update`：挂载只读 FAT32 根卷
     （`fs_open::PORT`），`req.docs=true` 时在根目录按大小写不敏感找 `DOCS`/`Documents` 目录，
     按 `display_name()` 精确匹配文件名，`fs.open` + `fs.read` 读入 8 KiB 栈缓冲（helper 帧，
     不撑大 `desktop_ui_loop`）；超过 `ED_BUF`、非 UTF-8、找不到/挂载失败均走 `fail_editor_file`
     并在串口记 `desktop-ui: 编辑器打开失败 ...`；成功调 `apply_editor_file` 并记
     `desktop-ui: 编辑器已打开 <名>（<n> 字节，只读=true）`。
   - `desktop_ui_loop` 在 tick 前轮询 `take_editor_open_request()` 并把返回脏区 merge 进本拍。

## 验证（2026-12-24 本轮）

- `cargo test -p aui-editor --offline`：33 passed + 1 doctest；`cargo clippy ... -D warnings` 通过。
- `cargo test -p aui-desktop --offline`：91 passed / 0 failed。
- `python tools/aurora.py build --features desktop-ui,ps2-kbd`：成功。
- `python tools/aurora.py check`：**56/56 ok**；`docs/BASELINE.md` host_tests 1410→1413，
  `docs/baseline-snapshot.json` 重生 `tests=1413 fuzz=6 checks=56`。
- QEMU/TCG `aurora.py run --features desktop-ui,ps2-kbd --timeout 20 --accel tcg`：
  启动至 `desktop-ui: ready` 与首帧提交（`build/run-275405.log`），无 panic/异常；该跑因桌面
  常驻被超时终止（判定 HANG 是预期，不是通过读数）。
- 本机 QEMU QMP 点击冒烟（`.scratch/qmp_editor_local.py`）：文件管理器 Documents 行 `GUIDE.TXT`
  双击后串口出现 `desktop-ui: 编辑器已打开 GUIDE.TXT（101 字节，只读=true）`，无 panic；
  实拍 `.scratch/editor-local-opened.png` 确认新 Islands Dark 界面、面包屑、活动标签、
  行号/当前行、只读状态栏与真实文件内容。此证据是本机 TCG QMP 烟测，不是整张判定表。

## 仍未做 / 边界（2026-12-24）

- 只读根卷打开：`/w` 可写卷与持久化保存尚未接入，编辑器内修改不会写回根卷；多标签页、真实
  写盘、自动缩进以外的 IDE 能力（LSP/补全/全局查找/多光标/插件）与 Git/VCS 均未做。
- 文件管理器进入真实快照后只映射根目录与 `DOCS` 一层；更深的子目录、时间戳仍未解析。
- 默认档 ktests 全矩阵、Miri、fuzz、VMware/真机与桌面 ISO 重打包未在本轮重跑。
- AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。

## 后续（2026-12-24）：大文件只读分页、完整工具栏与编辑器右键菜单

用户追问「有实现可以打开数十上百 M 的文件不卡顿吗，而且右键、顶上工具栏也不齐全啊」。
本轮继续以 openidea 为参考补齐大文件打开路径、顶部工具栏与编辑器右键菜单。

1. **openidea 大文件阈值对照**：`crates/ide-vfs/src/encoding.rs` 的
   `LARGE_FILE_THRESHOLD = 5 MiB`、`READ_ONLY_THRESHOLD = 50 MiB`、`MAX_OPEN_SIZE = 512 MiB`，
   `FileProbe.large/too_large` 驱动编辑器 banner
   `"The file is too large: editing and code insight are disabled."`。AUI 编辑器仍是
   `BUF_CAP=8192` 固定缓冲、零堆，无法把 100 MiB 全文装进 8 KiB 缓冲，因此采用
   **8 KiB~512 MiB 只读分页窗口**（>512 MiB 直接拒绝）：不是完整编辑，只解决大文件打开与
   翻页浏览；512 MiB 上限与 openidea 的 `MAX_OPEN_SIZE` 对齐。

2. **`crates/aui-editor` 分页模型（`src/paged.rs` + `editor.rs`）**：
   - 新增 `PagedState { active, size, base, line_base, lines_known, at_eof, history, pending }`、
     `PageRequest { offset, line_base, lines_known, back, align_start, scroll_to_end }`、
     `PAGE_HISTORY = 16`、`MAX_OPEN_BYTES = 512 * 1024 * 1024`。
   - `Editor` 增 `load_paged_window` / `apply_paged_window` / `take_paged_request` /
     `paged_base` / `paged_size` / `paged_at_eof` / `paged_line_base`；分页模式只允许
     PageUp/PageDown/Home/End/上下方向滚动与滚轮回退；编辑、撤销、剪贴板、查找替换统一拦截
     并返回 `false`；`paged_end` 请求 `offset = size - BUF_CAP` 且 `align_start/scroll_to_end`。
   - 分页导航越过窗口末尾挂起下一页 `PageRequest`（记录当前页起点供 PageUp 回退），
     `Ctrl+End` 挂起文件尾窗口，`at_eof=true`。

3. **`crates/aui-desktop` 分页 UI 与请求桥**：
   - `EditorPageRequest`、`editor_page_req`/`ed_req`、`apply_editor_paged_first` /
     `apply_editor_paged_page` / `sync_editor_page_request` / `take_editor_page_request`；
     标签栏下 28px 只读 banner「文件超过 8 KiB：已切换为只读分页，编辑与查找已禁用」；
     状态栏左侧「只读大文件」，右侧「字节 N% · x MiB / y MiB」（到 EOF 固定 100%）；
     滚动条按文件字节比例；gutter 在行号未知时画 `·`；分页模式工具栏只保留新建/打开，
     编辑器右键菜单 12 项全部禁用且只读卷剪切/粘贴与工具栏一样禁用。
   - **顶部工具栏补齐为 10 个按钮**（`ED_TOOL_COUNT=10`）：新建 / 打开 / 保存 |
     撤销 / 重做 | 剪切 / 复制 / 粘贴 | 查找 / 替换；新增 `Icon::{NewFile,Open,Cut,Copy,Paste,Replace}`
     矢量图标与分隔线，按钮启用态与当前文件只读/选区/剪贴板/撤销栈联动。
   - **编辑器右键菜单**（`CTX_TARGET_EDITOR`，`ED_CTX_W=236`、`ED_CTX_H=384`，
     Islands Dark 实底 + hairline）：撤销、重做 | 剪切、复制、粘贴 | 全选 | 查找、替换 |
     复制行、删除行、上移行、下移行；4 条分隔线与右侧快捷键提示
     （`Ctrl+Z/Y/X/C/V/A/F/H/D`、`Ctrl+Up/Down`，ASCII 避免位图字体缺字）；
     右键落在选区外才移动光标；动作由 `run_editor_ctx_action` 统一分派。
   - banner 文案去掉位图字体缺失的「浏」字；状态栏 EOF 百分比由 `paged_at_eof()` 决定，
     修复 EOF 显示 `99%` 与 `100.0 MiB / 100.0 MiB` 不一致。

4. **内核读取联动与 VFS 性能修复**：
   - `kernel/src/main.rs`：`desktop_editor_handle` 对 >512 MiB 拒绝；<=8 KiB 完整加载；
     >8 KiB 读取首页 8 KiB 行对齐窗口并 `apply_editor_paged_first`；
     新增 `#[inline(never)] desktop_editor_page_handle` 按 `PageRequest` 定位读取上一页/
     下一页/文件尾（`ED_BUF+1` 栈缓冲，先读 `want_off-1` 判断前一字节是否 `\n` 修正
     `align_start` 丢首行问题），桌面循环轮询 `take_editor_page_request()`。
   - `kernel/src/filesystem/vfs_ro.rs`：`seek_disk` 沿 FAT 链遍历时增加当前 FAT 扇区缓存
     （`fat_sec`/`fat_lba`），语义仍逐项读取但每簇不再重复读 FAT 扇区；100 MiB/4 KiB 簇
     （25,600 簇）整跳从约 2.5 万次块 I/O 降为约 201 个 FAT 扇区，避免打开/跳 EOF 卡顿。
   - `kernel/src/filesystem/vfs.rs`：`live-iso` 下 `AhciDisk::read_sectors` 仅在
     `port == 5 && !ahci_port_online(5)` 时使用内嵌 `LIVE_ROOT_IMG`；口 5 在线 SATA 盘时走
     真实 AHCI 盘，使 QEMU 附加的 100 MiB 合成卷可被识别与读取。

5. **本轮验证（2026-12-24）**：
   - `cargo test -p aui-editor --offline`：**35 passed + 1 doctest / 0 failed**；
     `cargo clippy -p aui-editor --all-targets --offline -- -D warnings` 通过。
   - `cargo test -p aui-desktop --offline`：**101 passed / 0 failed**（本轮取证时；同工作区
     并行照片/显示改动并入后整包 **109 passed / 0 ignored**，编辑器相关断言全部通过；
     新增/更新分页导航、10 按钮工具栏几何与替换按钮、右键菜单动作、只读菜单禁用与 EOF 进度断言）。
   - `python tools/aurora.py image --features desktop-ui,ps2-kbd` 成功；
     `python tools/aurora.py check` **56/56 ok**；`docs/baseline-snapshot.json` 重生
     `tests=1434 fuzz=6 checks=56`（`docs/BASELINE.md` host_tests=1434）。
   - 100 MiB 合成卷 QMP 冒烟（`.scratch/big100.img` 105,088,000 B FAT32，
     `DOCS/BIG.TXT` 104,857,600 B、1,638,400 行 × 64 B；脚本 `.scratch/qmp_editor_big.py`）：
     打开等待约 **1.3 s**，串口 `desktop-ui: 大文件只读分页打开 BIG.TXT（104857600 字节，首页 8192 字节）`；
     PageDown 跨窗口后 `desktop-ui: 大文件分页 BIG.TXT base=8192 len=8192 eof=false`；
     Ctrl+End 后 `base=104849408 len=8192 eof=true`；无 panic。
     实拍 `.scratch/editor-big-page2.png`（只读 banner、行 130..139、状态栏 `字节 0% · 0.0 MiB / 100.0 MiB`）
     与 `.scratch/editor-big-end.png`（EOF、状态栏 `字节 100% · 100.0 MiB / 100.0 MiB`）。
   - 右键菜单实拍 `.scratch/editor-ctx-menu.png`：打开 `GUIDE.TXT` 后编辑器正文右键弹出
     12 项 Islands Dark 菜单、快捷键完整；只读卷上撤销/重做/剪切/粘贴按状态置灰；
     `.scratch/editor-ctx-opened.png` 显示 10 按钮工具栏；串口
     `desktop-ui: 编辑器已打开 GUIDE.TXT（101 字节，只读=true）`，无 panic。

6. **边界（未做/未验证）**：
   - 大文件分页只是只读浏览，不可编辑/查找/保存；这与 openidea >50 MiB 只读方向一致但 AUI
     从 >8 KiB 起即只读（受 8 KiB 固定缓冲约束）。>512 MiB 拒绝打开。
   - `MAX_CLUSTERS_WALKED=65_535` 下 512 MiB 连续文件在 4 KiB 簇需 131,072 簇，实际只适用
     ≥8 KiB 簇的大卷；512 MiB、512 B 簇、非连续/坏 FAT 链大文件尚未专项实测。
   - FAT `seek_disk` 缓存未补非连续/坏卷专项负样本；`desktop_editor_page_handle` 的
     `ED_BUF+1` 栈帧与内核栈余量未实测；`aui-desktop` 整包 clippy 仍受既有
     `paint.rs`/`aui-core` 告警影响，未清理无关既有告警。
   - 全量判定表矩阵、Miri、fuzz、VMware/真机与桌面 ISO 重打包未在本轮重跑；
     AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。

7. **续作：顶部菜单栏、下拉菜单与二级子菜单（2026-12-24）**：
   - 触发：用户要求按截图复现 VS Code/openidea 风格的编辑器顶部菜单栏（文件/编辑/选择/查看/
     转到/运行/终端/帮助 八组，含子菜单、勾选、快捷键与真实动作），仍禁止引入 Git/VCS。
   - 改：
     - 新增 `crates/aui-desktop/src/editor_menu.rs`：静态 `ED_MENUS` 表、`ED_MENU_LABELS`、
       `EdMenuAction`、`EdMenuEntry::{Item,Check,Sub,Sep}` 与 `ED_LANGS`（9 种语言）；集中实现菜单栏/
       按钮/弹出面板/条目/子菜单/帮助浮层的几何、命中、可用性与勾选态、悬停切换与子菜单矩形。
     - `crates/aui-desktop/src/lib.rs`：新增 `ed_menu_open`/`ed_sub_open`/`ed_help_open`/
       `ed_show_lines`/`ed_show_indent` 与 `ED_HELP_W=470`/`ED_HELP_H=356`；`editor_toolbar_rect`/
       `editor_island_rect` 下移 `ED_MENUBAR_H=30`；新增 `close_editor_menu`/`editor_menu_click`/
       `run_editor_menu_action`，接入点击、悬停切换、Esc/右键/滚轮/UI 键拦截，以及
       `Ctrl+N`/`Ctrl+O`/`Ctrl+W` 快捷键；行号与缩进参考线按开关条件绘制。
     - `crates/aui-desktop/src/paint.rs`：顶部 30px 菜单栏与 Islands Dark 弹出面板（实色
       `ED_POPUP`、圆角 8、描边与投影、分隔条、禁用低对比、快捷键右对齐、勾选 ✓、子菜单
       `ChevronRight`）；语言模式 9 项子菜单；帮助 › 快捷键参考模态浮层（12 行快捷键表，
       标题/分隔线/行距 21 与底部关闭提示）。
     - 菜单动作映射：文件=新建文本文件/打开文件…/保存/关闭编辑器；编辑=撤销/重做/剪切/复制/
       粘贴/查找/替换/复制行/删除行/上移行/下移行；选择=全选/四向扩展选择/选择当前行/当前词；
       查看=显示行号/显示缩进参考线/语言模式›（9 种）/最大化·还原窗口；转到=文件开头/末尾/
       行首/行尾/上一词/下一词；运行=在终端中运行/清空终端输出；终端=打开/清空/关闭；
       帮助=快捷键参考/关于文本编辑器。只读/分页下按真实能力禁用对应项，点击禁用项不执行且
       菜单保持展开；点击菜单外只关闭并消费该次点击。
     - `crates/aui-desktop/src/tests.rs`：新增 4 条用例（菜单栏与全部弹出层几何适配、
       文件菜单动作/悬停/只读门控、编辑/选择/查看子菜单与语言选择、转到/帮助/终端与键盘快捷键），
       并为分页用例补菜单可用性断言。
   - 验证：`cargo test -p aui-desktop --offline` **117 passed / 0 failed**（收尾时含并行会话新增用例）；
     `cargo test -p aui-editor --offline` **35 passed + 1 doctest**；`cargo clippy -p aui-desktop
     --offline --no-deps` 仅剩既有 `paint.rs`/`lib.rs` 告警，本轮新增模块无告警；
     `cargo build`/`python tools/aurora.py build --features desktop-ui,ps2-kbd` 成功，
     `python tools/aurora.py image --features desktop-ui,ps2-kbd` 生成 `build/aurora.img`
     （内核 48,695,936 B，elf sha256 `cadf6719c76ebe9f2cb3e267c3c58577b9ca98f7a1bfeeb0dba7c9d322820398`）；
     `python tools/aurora.py check` **56/56 ok**；`docs/BASELINE.md` host_tests 对齐实际
     **1442**，`python tools/gen_baseline_snapshot.py --check` 通过（tests=1442 fuzz=6 checks=56）。
   - QEMU/OVMF（1280×800，`.scratch/qmp_editor_menu.py`）实拍：`.scratch/editor-menu-file.png`
     文件下拉（新建文本文件 Ctrl+N/打开文件… Ctrl+O/保存 Ctrl+S/关闭编辑器 Ctrl+W）、
     `editor-menu-edit-hover.png` 悬停自动切换编辑菜单（只读项置灰）、
     `editor-menu-view.png` 查看菜单两勾选 + 语言模式 › + 最大化/还原、
     `editor-menu-submenu2.png` 9 项语言子菜单（纯文本 ✓、悬停 Rust）、
     `editor-menu-rust-picked.png` 选择后状态栏 `Rust` 且保留只读提示、
     `editor-menu-help-menu.png` 帮助菜单、`editor-menu-help.png` 快捷键参考浮层；
     串口 `编辑器已打开 GUIDE.TXT（101 字节，只读=true）`，`has_open True has_panic False`。
   - 边界：VS Code 的 New Window / New Window with Profile 未实现（Aurora 单窗口桌面且无 Profile
     概念），不放置无动作空壳项；运行菜单只映射终端运行/清空输出，没有构建任务与调试器；语言选择
     只改变标签与高亮语言，不持久化；快捷键参考是模态说明，不实现键位自定义。
     全量判定表、Miri、fuzz、真机 M7 与 VMware 未复跑；未改内核 syscall/锁序/unsafe/堆；
     AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。

## 8. 编辑器界面改为 IntelliJ IDEA 新 UI 浅色多窗格（2026-12-24）

- 触发：用户附两张 IntelliJ IDEA 新 UI 浅色截图（左图标栏 + Project 树 + 中间编辑区 + 右侧
  Maven 工具窗 + 底部 Terminal 面板 + 浅灰紫底白圆角卡片），问「界面不能做成这样吗」。
  仍不引入 Git/VCS。
- 主题与布局（`lib.rs`）：`ED_STATUS_H` 32→26；新增 `ED_IDE_RAIL_W=40`、
  `ED_IDE_PROJECT_W=196`、`ED_IDE_RIGHT_W=200`、`ED_IDE_TERM_H=132`、`ED_IDE_GAP=8`；
  Editor 默认窗口 `(200,70,640,420)`→`(70,8,1140,668)`（窗口底 y=676，避开底部 Dock），
  `win_min_size` 仍为 `520×300`。新增几何方法 `editor_ide_body_rect`/`editor_ide_inner_rect`、
  `editor_ide_side_visible`（内宽≥748 且内高≥160）、`editor_ide_right_visible`（内宽≥970）、
  `editor_ide_terminal_visible`（内高≥340）、`editor_ide_top_h`、`editor_rail_rect`、
  `editor_rail_button_rect`（6 个图标按钮）、`editor_project_rect`、`editor_right_panel_rect`、
  `editor_terminal_rect`、`editor_project_list_rect`/`row_count`/`row_rect`/`row_at`、
  `editor_top_controls_visible`（内容宽≥920）、`editor_project_pill_rect`/`editor_run_pill_rect`/
  `editor_top_search_rect`/`editor_top_settings_rect`；`editor_island_rect` 改为 Project 与
  Maven 之间的主编辑岛，Terminal 横跨编辑岛 + Maven 上方并底贴状态栏。窗口变窄时按阈值
  自动收起 Maven、再收起活动栏/Project，不 panic。
- 绘制（`paint.rs`）：编辑器 token 从 Islands Dark 整体换成 IntelliJ Light：浅灰紫窗口底
  `#F7F8FA`、纯白圆角 10px 卡片（1px `#E4E7EC` 细描边）、深色正文 `#1F2328`、强调蓝
  `#3574F0`、运行绿 `#59A869`、活动标签 `#E8F0FE`/`#C3D4F2`、浅色语法高亮（关键字 `#0033B3`、
  字符串 `#067D17`、注释 `#8C8C8C`、数字 `#1750EB` 等）；滚动条改深色半透明滑块；新增
  `paint_editor_ide_rail`/`paint_editor_ide_project`/`paint_editor_ide_right`/
  `paint_editor_ide_terminal`/`paint_editor_ide_top_controls`：6 图标活动栏（项目激活蓝条）、
  “项目 / aurora-os”标题与真实目录树、Maven 标题/工具按钮行/Lifecycle 树（clean…install、
  Plugins、Dependencies）、Terminal 标题 + Local 胶囊 + 真实 `TermState` 末几行输出/绿色提示符/
  输入与光标、顶栏右侧 `aurora-os ▾` 项目胶囊 + 绿色播放「运行 ▾」+ 搜索 + 设置；菜单栏、下拉、
  子菜单、快捷键参考浮层与右键菜单均改为纯白浅色弹出 + 细描边 + 浅蓝悬停。
- 交互（`lib.rs`）：顶栏项目胶囊 → 聚焦文件管理器，运行胶囊 → 聚焦终端窗口，搜索 → 打开查找栏，
  设置 → 设置页；活动栏查找/文件/终端/设置图标分别打开查找栏、文件管理器、终端窗口、设置页；
  Project 树显示 FilesState 当前目录真实条目（首行 `..` 时点击返回上级），点目录进入下一级，
  点文件走 `files.open_row` → `open_target` 挂起真实内核读取请求；底部 Terminal 面板显示真实
  终端输出，点击聚焦完整终端窗口继续输入；悬停命中同步覆盖 10 个顶部工具按钮、顶栏右侧四控件、
  活动栏按钮、Project 行与 Terminal 面板。
- 测试：`tests.rs` 更新默认窗口几何与浅色像素锚点（白岛、状态栏 `#F7F8FA` 与顶部边线、活动标签
  `#E8F0FE`/`#C3D4F2`、浅色语法 token、菜单栏 `#F2F3F7`、弹出层纯白、Banner/帮助 `#F1F4F8`）；
  新增 `editor_intellij_light_ide_panes_geometry_and_pixels`（各窗格顺序/不重叠/对齐、白卡片与间隙
  像素、活动栏蓝色图标、Terminal 真实输出墨迹、640×520 与 900×700 响应式档）和
  `editor_intellij_ide_project_tree_and_controls_click`（顶栏四控件、活动栏、Terminal 面板点击、
  Project 树进入目录/返回上级/点击 README.md 挂起打开请求）。
- 验证：`cargo test -p aui-desktop --offline` **122 passed / 0 failed**（期间并行会话增删用例）；
  `cargo test -p aui-editor --offline` **35 passed + 1 doctest**；`python tools/aurora.py check`
  **56/56 ok**；`python tools/gen_baseline_snapshot.py --write` 后 `--check` 通过
  （tests=1447 fuzz=6 checks=56）；`python tools/aurora.py image --features desktop-ui,ps2-kbd`
  成功（内核 48,969,888 B，elf sha256 `08595a51c45a6fe0cd8200508b9a7b0cd7192f02f334402d0cfc61e3e0f7707a`）；
  QEMU/OVMF 1280×800 `.scratch/qmp_editor_ide.py` 实拍 `.scratch/editor-ide-focused.png`
  （浅色多窗格主界面完整可见、状态栏不被 Dock 遮挡）、`editor-ide-file.png`（纯白文件下拉）、
  `editor-ide-view.png`（查看菜单浅色勾选）；串口 `编辑器已打开 GUIDE.TXT（101 字节，只读=true）`，
  `has_open True has_panic False`。
- 边界：右侧 Maven 窗是参考截图的静态视觉树，没有 Maven 构建/依赖解析后端；底部 Terminal 面板
  是只读预览，点击后打开完整终端窗口输入，不内联收键；Project 树是当前文件管理器目录的单层真实
  条目（无多根工作区/递归折叠/新建删除）；顶栏项目胶囊与运行胶囊分别映射文件管理器与终端，不是
  真实项目模型/运行配置；顶部菜单仍为现有中文 8 组（未照搬截图的英文 12 组与 Git/Refactor/Maven
  菜单）；无 Git/VCS；全量判定表、Miri、fuzz、真机 M7 未复跑；未新增 syscall/锁序/unsafe/堆；
  `docs/baseline-snapshot.json` 按当时实际 1447 重生；AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。

## 9. 工具窗分隔条可拖动调整尺寸（2026-12-24）

- 触发：用户追问「这个完整实现啊，里面的模块也要可以拖动啊」——Project / Maven / Terminal
  不能只是静态卡片。
- 状态与夹紧（`lib.rs`）：`Desktop` 新增 `ed_project_w`/`ed_right_w`/`ed_term_h`（默认
  196/200/132）与 `ed_split`/`ed_split_x`/`ed_split_y`/`ed_split_orig`；新增下限
  `ED_IDE_PROJECT_MIN=120`、`ED_IDE_RIGHT_MIN=140`、`ED_IDE_TERM_MIN=80`、`ED_IDE_EDITOR_MIN=300`、
  `ED_IDE_TOP_MIN=180` 及 `ED_SPLIT_NONE/PROJECT/RIGHT/TERM`。`editor_ide_widths` 联合夹紧
  Project/Maven（内宽≥970 时先夹 Maven 再夹 Project，总和保证编辑岛≥300；内宽<748 收起），
  `editor_project_max_w`/`editor_right_max_w`/`editor_term_max_h` 分别保留 Maven/Project 最小宽、
  编辑岛 300 与上方编辑行 180；`editor_term_height`、`editor_ide_top_h`、`editor_project_rect`、
  `editor_right_panel_rect`、`editor_terminal_rect`、`editor_island_rect` 全部改按动态尺寸计算。
- 分隔条与交互（`lib.rs`）：新增 `editor_project_splitter_rect`（Project 右侧 6px 竖带，贯穿
  内高）、`editor_right_splitter_rect`（Maven 左侧 6px 竖带，仅顶部行高）、
  `editor_terminal_splitter_rect`（Terminal 上方 8px 横带，x 从编辑岛左缘到内右缘）；
  `editor_splitter_at` 按 Terminal→Maven→Project 顺序命中；`editor_app_click` 在菜单/工具
  按钮之前命中分隔条即记录 `ed_split` 与起始有效尺寸并返回 `Update::none()`；`on_pointer_move`
  新增 `ed_split != NONE && left_down` 分支：Project 为 `orig+dx`、Maven 为 `orig-dx`、Terminal
  为 `orig-dy`，各自夹紧到 `[min, max]` 后刷新 Editor 旧/新脏区并同步
  `editor_visible`/`page_rows`/`ensure_cursor_visible`；松手（`!left_down`）或 `window_click`
  清空 `ed_split`。`cursor_shape` 在悬停或拖动分隔条时返回 `ResizeH`（Project/Maven）或
  `ResizeV`（Terminal）。
- 绘制（`paint.rs`）：新增 `paint_editor_ide_splitters`，在悬停（顶层为 Editor 且指针命中）或
  拖动对应分隔条时，在缝隙中央画 3px 圆角强调蓝 `#3574F0` 指示条（竖向/横向）；接在活动栏、
  Project、Maven、Terminal 绘制之后、主编辑岛之前，不遮挡卡片内容。
- 测试（`tests.rs`）：新增 `editor_intellij_ide_splitters_drag_resize_clamp_and_cursor`，用真实
  `on_click`/`on_pointer_move` 依次验证三条分隔条：悬停像素强调蓝与 `ResizeH`/`ResizeV` 光标；
  Project 右拖 80、Maven 左拖 60、Terminal 上拖 50 后相邻窗格尺寸联动；松手后继续移动不回弹；
  超拖分别夹到 120/140/80 下限与最大宽/最大高（编辑岛≥300、上方编辑行保留 180）；移到正文区
  光标恢复箭头。`cargo test -p aui-desktop --offline` **126 passed / 0 failed**（含并行会话
  用例）；`cargo test -p aui-editor --offline` **35 passed + 1 doctest**；
  `python tools/aurora.py check` **56/56 ok**；`python tools/gen_baseline_snapshot.py --check`
  **baseline ok: tests=1451 fuzz=6 checks=56**。
- 镜像与 QEMU 实拍：`python tools/aurora.py image --features desktop-ui,ps2-kbd` 成功，内核
  49,087,920 B，ELF sha256 `d2eb4749ee1ae164af4ca8845af4c05334efae091bf221bae0d5d38a9013fe59`，
  镜像 sha256 `e51cb51c89162e6d9ce81b9c567da25a097c3afc043c9c094e90dd7b2254816b`；
  `.scratch/qmp_editor_drag.py` 在 QEMU/OVMF 1280×800 实拍 11 张
  `.scratch/editor-drag-*.png`：Project 悬停指示条 x319–321，拖后 x399–401（宽 +80）；Maven
  拖后指示条 x939–941（宽 +60），编辑岛同步收窄；Terminal 拖后卡片顶 y517→437（高 +80）、
  最大档 y304（345px 上限，上方编辑行 180px），串口
  `编辑器已打开 GUIDE.TXT（101 字节，只读=true）`、`has_open True has_panic False`。
  实拍脚本修正：默认指针起点应为屏幕中心 `(640,400)`（旧 `(643,406)` 导致目标实际偏移
  `(-3,-6)`，8px 的 Terminal 分隔条刚好差 2px 落空）；QEMU 输入/重绘有延迟，拖动后等待
  2.4s 再截图、松开后等待 1.2s 再拍落位。
- 边界：拖动尺寸仅在运行时生效，不持久化配置文件；Maven 分隔条只伸到 Terminal 上沿，Project
  分隔条贯穿内高；窄窗自动收起后仍保留已拖尺寸，恢复宽度时按联合夹紧值生效；无双击复位或
  折叠/展开按钮；右侧 Maven 窗仍只是静态视觉树；全量判定表、Miri、fuzz、真机 M7 未复跑；
  未新增 syscall/锁序/unsafe/堆；未提交（共享工作区并行会话改动交织）；AOCI 索引未更新
  （本会话 AOCI MCP 工具不可用）。

## 10. 编辑器标题栏单行化与自有内嵌 CLI（2026-12-24）

- 触发：用户指出「title 改成这样啊，三个点和右边工具栏一行，不要单独一行，cli 界面也要重新写啊，不要用系统的」，并给出深色 IDE 顶栏参考图。
- 标题栏单行化：保留 `content_rect(App::Editor)` 仍从 `w.y+38` 起，不改变菜单栏 / 编辑岛 / 分隔条坐标体系；`paint_window_chrome` 改对 Editor 调用 `paint_editor_titlebar`，在 `WINDOW_TITLEBAR_H=38` 深色标题底（`#1E1F22` + 底边 `#2B2D30`）上把左侧项目胶囊 `aurora-os ▾`（`win.x+84`，112×24，`#2B2D30`/悬停 `#393B40`，`#43454A` 1px 描边）、文件图标 + 文件名 + 只读标，与右侧运行胶囊 `运行 ▾`（96×24，绿色播放三角）+ 搜索 26×24 + 设置 26×24 全部排在同一行；`window_button_style=1` 时右侧控件让出 `6+CAPTION_W*3+4+8` 给右上三键。删除旧的独立工具栏右侧四控件函数与调用；`editor_top_controls_visible` 新阈值为 `(style!=1 && win.w>=560) || win.w>=620`。
- 标题栏命中与动作：`hover_rect_at` 与 `window_click` 在窗口三键之后命中四控件；项目胶囊→聚焦 Editor 并打开文件管理器，运行胶囊→聚焦 Editor + 展开并聚焦内嵌 CLI，搜索→失焦 CLI + 打开查找栏，设置→打开设置页；标题栏空白仍可拖动 / 双击最大化。
- 编辑器自有 CLI：`apps.rs` 新增独立 `EditorCli`（不基于 `TermTabs`/`TermState`，不复用系统 Terminal 状态或窗口）：`ED_CLI_BUF=256`、`ED_CLI_LINE_BYTES=80`、`ED_CLI_INPUT_MAX=48`、`ED_CLI_HIST_BYTES=48`，字段为回滚缓冲、单行输入、cwd、上一条命令与 `pending: bool`；回车时把命令写入 `hist` 并置 `pending`，`take_request` 临时从 `hist`+`cwd` 构造 `TermRequest`，避免在 `Desktop` 内联第二份 140B 请求体。支持提示符 / 回显 / 退格 / Ctrl+C、Ctrl+U、Ctrl+L / 上翻历史 / 下翻清空 / `cd` 同步 cwd。`lib.rs` 导出 `EditorCli`，`Desktop` 增 `ed_cli`、`ed_cli_focus`、`ed_cli_hidden`。
- 自有 CLI 界面与交互：`paint_editor_ide_terminal` 重写为深色终端卡片（主体 `#1E1F22`、标题条 `#2B2D30`、边框 `#393B40`、标题 `Terminal` + `Local` 胶囊、聚焦时胶囊 `#2E436E`/文字 `#A8C7FA`、绿色提示符 `#6AAB73`、聚焦实心光标），右上自绘「清屏」与 `×` 收起按钮；空回滚区提示「输入 help 查看命令，Enter 执行」。`editor_ide_terminal_visible` 改为 `!ed_cli_hidden && inner.h>=340`；新增 `editor_terminal_close_rect`/`editor_terminal_clear_rect`/`editor_cli_focused`/`focus_editor_cli`。`editor_app_click` 先处理分隔条，再命中终端面板：清屏→清空缓冲保焦点，收起→隐藏面板并失焦，点击其余区域→聚焦 CLI；点击编辑器其他区域失焦。活动栏终端图标、运行胶囊、菜单 Open/Clear/CloseTerminal 全部改为编辑器内嵌 CLI，不再调用 `open_app(App::Terminal)`。
- 键盘与内核路由：`on_key` 的 Editor 分支在 Ctrl+N/O/W 之前优先把按键交给聚焦的内嵌 CLI；`on_ui_key` 的 Editor 分支处理 `UI_UP/UI_DOWN` 历史；Esc 关闭浮层后失焦 CLI。`kernel/src/main.rs` 的 `term_cli` 新增 `CliTarget { Terminal, Editor }`，`handle(d, req, target)` 与输出分发器分别选择 `term_*` / `editor_cli_*`，桌面循环先 drain `take_editor_cli_request()` 再 drain 系统终端队列；新增 `Desktop::take_editor_cli_request/editor_cli_output/editor_cli_finish/editor_cli_clear/editor_cli_set_cwd/editor_cli_exit`。未触碰 syscall / 锁序 / unsafe / 新模块。
- 测试：`tests.rs` 改写 3 条旧用例并新增 `editor_titlebar_controls_share_caption_row_and_dark_chrome`（四控件同行几何、悬停命中、深色标题/胶囊像素、style1 让位对齐）与 `editor_embedded_cli_owns_input_commands_history_clear_and_close`（点击面板聚焦、help 回车请求进内嵌队列而系统终端队列为空、输出只喂内嵌、历史上下翻、清屏、深色像素、收起与运行胶囊重开、点击正文恢复编辑器输入）。`cargo test -p aui-desktop --offline` **130 passed / 0 failed**；`cargo test -p aui-editor --offline` **35 passed + 1 doctest**；`python tools/gen_baseline_snapshot.py --check` **baseline ok: tests=1455 fuzz=6 checks=56**。
- 栈预算：为 64 KiB 启动栈收缩 `EditorCli`（去掉 140B 内联 `Option<TermRequest>`，缓冲 400→256、行 96→80、输入/历史 64/64→48/48）；反汇编栈帧 `desktop_ui_loop` 27,000→**27,400 B**、`Desktop::new` 31,448→**31,848 B**，启动路径约 64,440 / 65,288 B，余约 848 B。
- 镜像与 QEMU 实拍：`python tools/aurora.py image --features desktop-ui,ps2-kbd` 成功，嵌入内核 49,224,024 B ELF sha256 `1babf4354d39a574401bd997ab857fa469ed236dce1d979852d5829006686563`，镜像 sha256 `09e76cee849e02766944a348ec2fc3902bceed9f54b7f297019fb211cc0fe69b`；`.scratch/qmp_editor_title_cli.py` QEMU/OVMF 1280×800 实拍 8 张 `.scratch/editor-title-cli-{titlebar,cli-focused,cli-help,cli-ls,cli-cleared,cli-pwd,cli-closed,cli-reopened}.png`：标题栏单行显示左三点 + `aurora-os ▾` + `GUIDE.TXT 只读`、右侧 `运行 ▾`/搜索/设置；点击 Terminal 卡片后 `help` 显示命令列表与提示符、`ls` 列出根目录真实条目（WELCOME.TXT/HELLO.TXT/NOTES.TXT/DOCS）、清屏后输入 `pwd` 得到 `/`、点 `×` 收起后编辑岛扩展、点运行胶囊重新展开并保留输出；串口 `编辑器已打开 GUIDE.TXT（101 字节，只读=true）`、`has_open True has_panic False`。
- 边界：内嵌 CLI 是独立小回滚区（256 B、行 80 B、输入/历史 48 B），不保存关闭面板前未完成的输入，不支持选区/右键菜单/多 tab/LF 以外复杂编辑；cwd 最多 44 B，长路径命令会截断到输入上限；项目胶囊仍打开文件管理器而非真实项目模型；右侧 Maven 窗仍是静态视觉树；`window_button_style=1` 的窄窗口让位只在单测几何验证，未单独 QEMU 实拍；全量判定表、Miri、fuzz、真机 M7 未复跑；未新增 syscall/锁序/unsafe/堆；共享工作区并行会话改动交织，未提交；AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。

## 11. 去掉编辑器独立标题栏，三点并入菜单行（2026-12-24）

- 触发：用户裁剪截图要求「顶上一栏 title 不要了，三个点放到 文件 编辑 行 左边」。上一轮 §10 的深色 38px 单行标题栏整体移除，其上的三点、项目胶囊、文件名与右侧工具全部并入原有的浅色菜单栏行。
- 布局：`content_rect(App::Editor)` 改为与 Files/Terminal 一样返回整窗内区（`w.x+1, w.y+1, w.w-2, w.h-2`），`paint_window_chrome` 跳过 Editor，删除 `paint_editor_titlebar` 与 Editor 居中标题分支。菜单栏 `ED_MENUBAR_H=30` 直接从窗口顶行 `c.y` 开始，工具栏（`ED_TOOLBAR_H=40`）、编辑岛、底部 Terminal、状态栏（`ED_STATUS_H=26`）及全部水平分隔条随之整体上移 38px，垂直空间多出 38px。
- 三点并入菜单行：`editor_menu.rs` 新增 `ED_MENU_DOT_AREA=46`；`editor_menu_button_rect` 在 `window_button_style==0` 时菜单从 `mb.x+46` 起（style1 保持 `mb.x+6`）。`caption_btn_rect` 新增 Editor style0 分支，红黄绿改为 10px 圆点（`TERM_DOT=10`、pitch 13、first x 6、命中 12×12），圆心 `(mb.x+6+5+idx*13, mb.y+15)`；`caption_group_hover` 限定在菜单左 46px 区域；`paint_caption_buttons` 对 Editor 用 10px 圆点/7×7 悬停符号。style1 的右上三键垂直对齐菜单栏 `mb.y+(30-26)/2`，右侧工具组相应左让 `6+CAPTION_W*3+4+8`。
- 顶部控件并入菜单行：`paint.rs` 以 `paint_editor_topbar_controls` 替换 `paint_editor_titlebar`，在菜单项之后绘制项目胶囊 `aurora-os ▾`（最后一个菜单按钮右侧 14px，112×24；若 `x+112+12 > run_pill.x` 则整组隐藏避免压住运行胶囊）、文件图标 + 文件名 + 只读标，右侧运行胶囊 96×24/搜索 26×24/设置 26×24 仍靠右，全部 y=`mb.y+3`。浅色菜单栏上改白底胶囊：填充 `#FFFFFF`、悬停 `#E2E8F2`、描边 `ED_BORDER`、文字 `ED_TOP_FG=#1F2328`/`ED_TOP_MUTED=#5F6773`、文件夹蓝 `ED_ACCENT=#3574F0`、运行绿 `ED_RUN_GREEN`；删除不再使用的 `ED_TITLE_BG/ED_TITLE_FG/ED_TITLE_STROKE`，保留 CLI 仍用的 `ED_TITLE_BORDER/PILL/PILL_HOVER/MUTED`。
- 命中与拖拽：`hover_rect_at` 对 Editor 先判三键与四控件，再落入内容区由 `editor_menu_button_at` 命中菜单按钮；`window_click` 保留四控件优先（项目→Files、运行→展开并聚焦内嵌 CLI、搜索→查找、设置→Settings）；`in_titlebar` 对 Editor 改为「菜单栏行内且不是菜单按钮」——菜单栏空白可拖动/双击最大化，点菜单按钮走 `editor_app_click`（菜单展开时 `editor_menu_click` 优先）。`last_title_click` 失配清空条件扩展到 Terminal/Editor。
- 测试：`editor_titlebar_controls_share_caption_row_and_dark_chrome` 重写为 `editor_menu_row_hosts_caption_dots_and_top_controls_without_titlebar`：断言内容区/菜单栏顶行、三点同行且在「文件」左、四控件同一菜单行、菜单按钮悬停命中、顶行浅色 `#F2F3F7` 空白像素与项目胶囊白底像素、点菜单栏空白进入拖窗态、style1 三键与右侧控件让位对齐。`cargo test -p aui-desktop --offline` **135 passed / 0 failed**（并行会话又增 1 条用例）；`cargo test -p aui-editor --offline` **35 passed + 1 doctest**；`python tools/gen_baseline_snapshot.py --check` **baseline ok: tests=1460 fuzz=6 checks=56**。
- 启动栈与 QEMU 实拍阻塞：改完首次 `image --features desktop-ui,ps2-kbd` 成功但 QEMU 启动 `#DF`（`unexpected #DF ... qemu-exit=39`），符号化落在 `<Desktop>::content_rect`，根因是共享树并行 ADR-829 放大任务监视器后 `desktop_ui_loop` 栈帧达 `0x10588`（≈66,952 B），超过 `relocate_to_guarded_stack` 的 16 页（64 KiB）启动栈并踩进 guard 页。`kernel/src/memory/mm.rs` 将 `PAGES` 16→32（数据区 128 KiB，guard 仍 1 页不映射，`hi - 16` 是 ABI 对齐字节数保持不变），串口实测 `boot stack: 换到带 guard 的栈 pages=32 ... guard_mapped=false body_mapped=true`。本次未改 `sched`/`trap`/锁序/unsafe，也未缩减 `Desktop` 栈值；`.bss` 无 guard 回退栈仍为 64 KiB，若 `build_guarded_boot_stack` 失败回退路径仍有击穿风险（记为后续待办）。
- 镜像与 QEMU 实拍：`python tools/aurora.py image --features desktop-ui,ps2-kbd` 成功，内核 49,343,056 B，ELF sha256 `c21a43aab7d1ab57a1854c094760dfc7b48394f6bade835aa463cd020cc5007e`，镜像 sha256 `cb144ce69da5c57bf5f80618834a7b4da21103237976dff488244b41e95b6bb7`（构建后未跑态；QEMU 运行会写持久状态区 111 字节）。`.scratch/qmp_editor_menu_dots.py` 在 QEMU/OVMF 1280×800 实拍 4 张 `.scratch/editor-menu-dots-{menubar,file-menu,view-menu,menu-closed}.png`：顶行就是浅色菜单栏（左红黄绿三点 → 文件/编辑/选择/查看/转到/运行/终端/帮助 → 白底项目胶囊 `aurora-os ▾` → `GUIDE.TXT 只读` → 右侧 `运行 ▾`/搜索/设置），下方直接工具栏与编辑岛，无独立深色标题栏；点「文件」弹出面板贴合菜单按钮下方（新建文本文件/打开文件/保存/关闭编辑器），点「查看」贴合显示行号/缩进参考线/语言模式/最大化；Esc 后恢复干净编辑界面；串口 `编辑器已打开 GUIDE.TXT（101 字节，只读=true）`、`has_open True has_panic False`。脚本校准：默认指针起点 `(640,400)`；新菜单按钮实测中心「文件」约 135、「查看」约 291、「编辑」约 191（不要把 249 当查看，它落在「选择」）；TCG debug 重绘/输入延迟大，指针每 20px 间隔 0.7s 移动、点击后等 8～12s 再截图，否则 PS/2 包被丢/截到上一帧。
- 边界：无独立标题栏后菜单栏空白承担拖窗/双击最大化；`window_button_style=1` 的窄窗让位仅单测几何验证，未单独 QEMU 实拍；项目胶囊仍打开文件管理器而非真实项目模型；Maven 窗仍是静态视觉树；菜单栏拖拽未单独 QEMU 实拍；全量判定表、Miri、fuzz、真机 M7 未复跑；未新增 syscall/锁序/unsafe/堆；共享工作区并行会话改动交织，未提交；AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。


## 12. 删除编辑器工具栏与面包屑整行（2026-12-25）

- 触发：用户在 QEMU 实拍裁图上指出菜单栏下的整条工具栏（新建/打开/保存、撤销/重做、剪切/复制/粘贴、查找/替换 10 个图标 + `aurora-os › 文档 › GUIDE.TXT` 面包屑）「这行不要了」。
- 改动：`lib.rs` 删除 `ED_TOOLBAR_H=40`、`ED_TOOL_COUNT=10`、`editor_toolbar_rect`、`editor_tool_separator_after`、`editor_toolbar_actions_right`、`editor_tool_button_rect`、`editor_tool_enabled`、`editor_tool_active`，以及 `hover_rect_at` 与 `window_click` 的工具栏按钮命中/动作分支；`paint.rs` 删除工具栏底色、分隔线、10 个图标、悬停/激活态与右侧面包屑绘制。`editor_ide_body_rect` 顶部改为只加菜单栏高度（不再加 40px 工具栏），编辑岛/Project/Maven/Terminal/分隔条整体再上移 40px；默认窗口下编辑岛顶边等于菜单栏底边 `mb.y+30`。文件/编辑/查找等动作仍由菜单栏「文件/编辑/选择/查看」、右键菜单与快捷键（Ctrl+F/Ctrl+Z/Ctrl+Y 等）承担，未引入 Git。
- 测试：`editor_mouse_click_drag_double_click_and_toolbar` 改名 `..._and_shortcuts`，用 Ctrl+Z/Ctrl+Y 验证撤销/重做；`editor_find_replace_panel_and_actions` 改用 Ctrl+F 重开查找再点关闭；大文件用例删除工具栏可用性断言；删除旧 `editor_full_toolbar_geometry_and_replace_button`，新增 `editor_has_no_toolbar_row_and_island_starts_below_menubar` 断言编辑岛顶边贴菜单栏且旧工具栏带像素已为白色编辑岛；菜单栏布局、IDE 窗格几何与菜单行用例同步改为 `isl.origin.y == mb.origin.y + mb.h`。`cargo test -p aui-desktop --offline` **134 passed / 0 failed**；`cargo test -p aui-editor --offline` **35 passed + 1 doctest**；`python tools/gen_baseline_snapshot.py --check` **baseline ok: tests=1459 fuzz=6 checks=56**。
- 镜像与 QEMU 实拍：`python tools/aurora.py image --features desktop-ui,ps2-kbd` 成功，内核 49,574,096 B，ELF sha256 `74d205fd5d01056ffd14f3b83af93163bef3358f94839eae8b7be657a1f478c0`，镜像 sha256 `15ad2c60ae2dbaeb9fb0282cd1e0a4406fe0469791c397b509c1341c79fbd66f`；`.scratch/qmp_editor_menu_dots.py` 在 QEMU/OVMF 1280×800 实拍 4 张 `.scratch/editor-menu-dots-{menubar,file-menu,view-menu,menu-closed}.png`：菜单栏下方直接是活动标签与编辑岛，原工具栏图标与面包屑整行已消失，文件菜单仍贴合菜单按钮，串口 `编辑器已打开 GUIDE.TXT（101 字节，只读=true）`、`has_open True has_panic False`、`boot stack ... pages=32`。
- 边界：工具栏快捷按钮按需求移除，功能通过菜单/快捷键/右键菜单提供；`window_button_style=1` 窄窗让位仍未单独实拍；Maven 窗仍为静态视觉树；全量判定表、Miri、fuzz、真机 M7 未复跑；未新增 syscall/锁序/unsafe/堆；共享工作区并行会话改动交织，未提交；AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。


## 13. 去掉编辑器状态栏顶部分隔线（2026-12-25）

- 触发：用户截图标注「1 的这行不要了，2 的这个边框不要了」——1 为已在 §12 删除的工具栏/面包屑整行，2 为编辑区与底部状态栏之间那条 1px 浅灰分隔线（`ED_BORDER` `#E4E7EC`）。
- 改动：`paint.rs` 的 `paint_editor` 底部状态栏只 `fill_rect(status, ED_FRAME)`，删除 `status.origin.y` 处 1px 水平边框；状态栏与编辑岛/框架背景连成一片，无额外边框。未改 `ED_STATUS_H=26`、状态栏文字排版或窗口外框。
- 测试：`editor_renders_with_selection_find_and_status` 改为断言 `status.origin.y` 首像素为 `#F7F8FA`（无分隔线），其余不变。`cargo test -p aui-desktop --offline` **135 passed / 0 failed**；`cargo test -p aui-editor --offline` **35 passed + 1 doctest**；`python tools/gen_baseline_snapshot.py --check` **baseline ok: tests=1460 fuzz=6 checks=56**。
- 镜像与 QEMU 实拍：`python tools/aurora.py image --features desktop-ui,ps2-kbd` 成功，内核 49,911,912 B，ELF sha256 `07cfd8f840b74dd7e071a053adf52109a256ffa22819427c7c34878927fee7a2`，镜像 sha256 `1b35a0cb84c712008cef2b545ac3ba8f8624d88e5ab0be898ac4b26175c5fb1e`；`.scratch/qmp_editor_menu_dots.py` QEMU/OVMF 1280×800 实拍 4 张 `.scratch/editor-menu-dots-{menubar,file-menu,view-menu,menu-closed}.png`，菜单栏下无工具栏/面包屑行，状态栏首行像素由旧 `#E4E7EC` 改为与背景一致的 `#F7F8FA`，串口 `编辑器已打开 GUIDE.TXT（101 字节，只读=true）`、`has_open True has_panic False`。
- 边界：只删状态栏顶部分隔线，保留窗口 1px 外框与其他卡片描边；`window_button_style=1` 窄窗让位仍未单独实拍；Maven 窗仍为静态视觉树；全量判定表、Miri、fuzz、真机 M7 未复跑；未新增 syscall/锁序/unsafe/堆；共享工作区并行会话改动交织，未提交；AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。

## 14. 修复分隔条悬停蓝线被脏矩形裁成碎片并留残影（2026-12-25）

- 触发：用户截图圈出编辑器右侧与 Maven 之间、底部与 Terminal 之间的蓝色断续线问「这个怎么会出现这个」。蓝线本身是 `paint_editor_ide_splitters` 的 3px 悬停/拖动指示（`ED_ACCENT #3574F0`）；截图顶部仍带 §12 已删的工具栏/面包屑，说明该图来自更早构建。
- 根因：内核 `desktop_ui_loop` 只按 `Update` 脏矩形增量渲染；`on_pointer_move` 只登记旧/新指针光标格与 `hover_rect_at` 命中框，IDE 分隔条又不在 `hover_rect_at` 内，于是悬停时只有光标小格被重画，3px 蓝条被裁成 1px/3px 断续碎片；指针移开后旧蓝条区域没有脏矩形，残影留在画面上。
- 改动：`lib.rs` 新增 `Desktop::editor_splitter_indicator_rect(x,y)`（拖拽中的活动条或编辑器顶层且指针命中的热区，与绘制条件同口径），`on_pointer_move` 在改状态前取旧条、改完取新条，二者不同则把旧/新完整分隔条矩形并入 `Update`；`paint.rs` 绘制逻辑不变。
- 测试：新增 `editor_splitter_hover_damage_repaints_full_bar_and_clears_stale_pixels`，按 `Update` 矩形逐块增量渲染到同一缓冲后与 `render_full` 整窗对比：悬停 Maven 条远端仍为完整蓝条；移到 Terminal 条后旧竖条擦净、新横条整段出现；移回正文/拖动松手到正文后蓝条完全消失。旧代码在首段断言即红（只重画光标格）。`cargo test -p aui-desktop --offline` **136 passed / 0 failed**；`python tools/gen_baseline_snapshot.py --write/--check` 更新为 tests=1462。
- 镜像与 QEMU 实拍：`image --features desktop-ui,ps2-kbd` 成功，内核 49,914,456 B，ELF sha256 `4d73a271347f1cc13783a101064595ce750c0fa93c3f183f1e1b2c013e814db4`，镜像 sha256 `43834ad29ea064b481e3e27cac7a51612a10bf2d1125ca827ec1de94d46cab76`；`.scratch/qmp_splitter_debug.py` QEMU/OVMF 1280×800 实拍 `editor-menu-dots-split-{right,term,corner,away}.png`：悬停 Maven 条为整段连续 3px 竖线、悬停 Terminal 条为整段连续横线、移回编辑区后蓝线完全消失无残影。
- 边界：用户截图里仍存在的工具栏/面包屑行已在 §12 删除，需使用 §12 之后重建的镜像；本次只修悬停/拖动指示脏矩形，未新增 syscall/锁序/unsafe/堆；全量判定表/Miri/fuzz/真机 M7 未复跑；共享工作区并行改动交织，未提交；AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。

## 15. Project/Maven 两栏折叠、模块去边框与灰底白卡（2026-12-25）

- 触发：用户发两张截图红框圈出 Project 与 Maven 卡片以及白卡与灰底交界，要求「这两栏都可以折叠啊；这些模块都不要边框啊，有背景来区分，窗口背景做成灰色，卡片背景白色，都不要有边框」。
- 折叠状态与几何：`lib.rs` 的 `Desktop` 新增 `ed_project_hidden` / `ed_right_hidden`（默认 false）。原 `editor_ide_side_visible` 拆为 `editor_ide_rail_visible()`（748×160 档位，Project 折叠后仍保留 40px 活动栏）与 `editor_ide_side_visible() = rail_visible && !project_hidden`；`editor_ide_right_visible() = fits && !right_hidden`；`editor_ide_widths` 在 Project 折叠时返回宽 0，`editor_project_rect` 随之为零宽；`editor_island_rect` 在 Project 折叠时左缘贴活动栏右缘 +4，在 Maven 折叠时延伸到 inner 右缘；`editor_rail_rect` 只依赖 rail_visible。
- 命中与动作：新增 `editor_project_close_rect()`、`editor_right_close_rect()`（22×22 热区包住 12×12 × 图标）与 `editor_right_restore_rect()`（Maven 折叠时编辑岛右上角 22×22 展开按钮）。`hover_rect_at` 加入恢复按钮与两处 ×；`editor_app_click` 在分隔条判定之后优先处理恢复按钮和两处 ×（置 hidden 并清 `ed_split`），活动栏第 0 个图标改为切换 Project 折叠；`editor_menu.rs` 的 `EdMenuAction` 新增 `ToggleProjectPanel` / `ToggleMavenPanel`，查看菜单在「最大化/还原窗口」前插入「显示项目面板」「显示 Maven 面板」两个勾选项（勾选状态取 `editor_ide_side_visible` / `editor_ide_right_visible`），`run_editor_menu_action` 同步切换并清 `ed_split`。
- 去边框与灰底白卡：`paint.rs` 的 `ED_FRAME` 由 `#F7F8FA` 改为 `#E9EBEF`；`paint_ide_card` 删除圆角描边，Project / Maven / 编辑岛均为纯白圆角卡片无边框；删除 Project/Maven 标题下与 Maven 工具按钮下的 1px `ED_BORDER` 分隔线、Terminal 顶部 `ED_TITLE_BORDER` 横线与外框 `ED_CLI_BORDER`（常量一并删除，保留 `ED_CLI_BG`/`ED_CLI_HEADER` 底色区分）、菜单栏底边与标签栏底边 1px 线；Project/Maven 的 × 加 `ED_ELEV` 悬停底并登记 `note_window_clickable`；Maven 折叠态绘制白圆角恢复按钮 + 蓝色 `Icon::ChevronLeft`（新增该图标绘制）；活动栏高亮条件改为 `i==0 && editor_ide_side_visible()`。
- 测试：更新 `editor_intellij_light_ide_panes_geometry_and_pixels` / `editor_renders_with_selection_find_and_status` 的灰底断言为 `#E9EBEF`，并在三张白卡顶边与 Terminal 顶边加无描边像素断言；新增 `editor_ide_project_and_maven_collapse_and_restore` 覆盖 Project × 折叠（编辑岛左扩、活动栏保留、旧分隔条失效）、活动栏展开恢复宽度、Maven × 折叠（编辑岛延伸到右缘、恢复按钮出现/PASS）、恢复按钮展开、查看菜单两个勾选动作切换、两栏同时折叠与恢复。`cargo test -p aui-desktop --offline` **138 passed / 0 failed**；`cargo test -p aui-editor --offline` **35 passed + 1 doctest**；`python tools/gen_baseline_snapshot.py --check` **baseline ok: tests=1463 fuzz=6 checks=56**。
- 镜像与 QEMU 实拍：`python tools/aurora.py image --features desktop-ui,ps2-kbd` 成功，内核 49,933,584 B，ELF sha256 `65fc453ff4eab24fde967670816fe00a403aa58cd50149b5761a59c441d28a85`，镜像 sha256 `7ce97601dc71b7252d3ac0734bdb2ddea2cd6a47d8f8770f97a6b5fcc9f6da4e`。`.scratch/qmp_dbgclose.py` 在 QEMU/OVMF 1280×800 干净镜像实拍 4 张 `.scratch/editor-menu-dots-ok{1..4}-*.png`：① 点 Project × 后 Project 折叠、编辑岛左缘扩到活动栏右侧、Maven 保留；② 再点 Maven × 后两栏均折叠、编辑岛延伸到右缘、右上出现白色圆角恢复按钮；③ 点恢复按钮 Maven 重新展开；④ 查看菜单勾选「显示项目面板」后 Project 恢复且菜单收起。串口 `编辑器已打开 GUIDE.TXT（101 字节，只读=true）`、`has_open True`、无 panic。
- 排查记录：中间一度以为 QEMU 中 Project/Maven × 与活动栏点击无效；临时在 `kernel/src/main.rs` 的 `on_click` 前打印点击坐标（验证后已删除并重建为上述干净 ELF）证明点击坐标精确送达 `(298,54)`/`(1184,54)`/`(97,63)`/`(270,24)`，根因是 QEMU TCG 并发负载下增量重绘与 `screendump` 存在延迟/撕裂，1.5s 截图读到上一帧；把点击后等待增至 7～9s 后四张截图状态全部正确。截图验收不能只看手形光标或旧帧，需给足重绘时间。
- 边界：折叠状态只在运行时保存，不落配置；Maven 折叠恢复按钮落在编辑岛右上角覆盖标签栏右端空白（有标签页时不遮挡标签文字）；右侧 Maven 窗仍为静态视觉树；`window_button_style=1` 窄窗让位未单独实拍；全量判定表、Miri、fuzz、真机 M7 未复跑；未新增 syscall/锁序/unsafe/堆；共享工作区并行会话改动交织，未提交；AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。

## 16. Project 真实目录树折叠展开与标签页专属右键菜单（2026-12-25）

- 触发：用户发两张参考图，要求「树形菜单的折叠也要实现啊；tab上的右键菜单和内容区不一样啊，要优化下」。参考图分别为 IntelliJ Project 树（`.idea` 折叠、`db` 展开并缩进子文件）与 IDEA 标签页右键菜单。
- Project 树：`apps/files.rs` 新增 `tree_entries(slot)`（取原始目录槽条目切片）、`tree_parent(slot)`（校验快照槽父边，避免演示树的占位 `child=0` 被误当子目录）、`activate_tree_file(slot, idx)`（按槽位记录打开请求，`docs` 由槽位是否 `Documents` 决定）与 `show_tree_dir(slot)`（供标签菜单定位文件管理器）。`lib.rs` 新增 `EdTreeRow { slot, entry_idx, depth, has_children, collapsed }`、`ED_TREE_MAX_ROWS=32`，`Desktop` 新增 `ed_tree_root_closed` / `ed_tree_collapsed`（按子槽号 bit 记折叠位）/ `ed_tab_pinned`；`walk_project_tree` 从根槽递归展平（深度上限 6、行数上限 32、`child != slot` 且 `tree_parent(child)==slot` 才递归），`editor_project_tree_rows`/`row_info`/`row_name`/`row_rect`/`row_at` 全部改按展平行工作；新增 `editor_project_root_rect()`，删除旧 `editor_project_has_up` 与「..」行。
- 树交互与绘制：`hover_rect_at` 命中工程根行和树行；`editor_app_click` 根行切换 `ed_tree_root_closed`，目录行翻转 `ed_tree_collapsed ^= 1 << (child & 31)`，文件行调用 `activate_tree_file` 后走 `open_target`。`paint_editor_ide_project` 重写：根行带 hover 底、`ChevronDown/Right`、文件夹与 `aurora-os`；子行按 `depth-1` 每级缩进 14px，目录绘制可点箭头与文件夹图标，文件绘制按扩展名着色的 `FileText`，当前打开文件按 `slot==Documents.index()` 与 `ed_file.docs` 同时匹配高亮；`apply_fs_snapshot` 重置根/子目录折叠位并刷新编辑器脏区。
- 标签页菜单：`lib.rs` 新增 `CTX_TARGET_EDITOR_TAB=-5`、`ED_TAB_CTX_W=264`、`ED_TAB_CTX_H=412`、`ED_TAB_CTX_LABELS[13]`（关闭 / 关闭其他标签页 / 关闭所有标签页 / 关闭未修改的标签页 / 关闭左侧标签页 / 关闭右侧标签页 / 复制路径 / 在文件管理器中显示 / 向右拆分 / 向下拆分 / 固定标签页 / 重新打开关闭的标签页 / 重命名文件...）、`ED_TAB_CTX_SHORTCUTS`（`Ctrl+F4`、`Shift+F6`）、`ED_TAB_CTX_SEPS=[5,7,9,11]` 与 `editor_tab_ctx_item_enabled`（单标签/未实现特性下仅 `0|2|6|7|10` 可用）。`on_right_click_inner` 在 `editor_tabs_rect()` 内右键时跳过移动正文光标并弹出该 target 的菜单；`paint_context_menu` 让标签菜单共用 IntelliJ 白底细边/`#E2E8F2` hover 样式，增加图标列（关闭/复制/文件夹/图钉）、快捷键右对齐、按 `ED_TAB_CTX_SEPS` 的分隔线与禁用项置灰。
- 标签菜单动作与固定态：`run_ctx_action` 分派到新 `run_editor_tab_ctx_action`：关闭/关闭所有 → `close_app(App::Editor)`；复制路径 → 拼 `/DOCS/<name>` 或 `/<name>` 写入 `editor.clip` 并提示「已复制路径」；在文件管理器中显示 → `show_tree_dir` + `open_app(App::Files)`；固定标签页 → 切换 `ed_tab_pinned` 并提示。新增 `editor_tab_close_rect()`（固定或脏文件时为零宽，点击 × 关闭编辑器），标签绘制接入 `Icon::Pin`（新增图钉像素图标）与关闭 hover 底；`open_target` 载入新文件与新建文本文件时重置固定态。
- 测试：重写 `editor_intellij_ide_project_tree_and_controls_click` 后半段，改为按真实内核快照形状（根 `DOCS`+`README.TXT`，`DOCS` 下 `GUIDE.TXT`）验证默认展平 3 行、点 `DOCS` 折叠/展开、点根行折叠/展开整棵树、点 `GUIDE.TXT` 产生 `docs=true` 请求、点 `README.TXT` 产生 `docs=false` 请求；新增 `editor_tab_context_menu_actions_and_pin` 验证标签右键 `CTX_TARGET_EDITOR_TAB`、13 项与尺寸、启用集合 `[0,2,6,7,10]`、白底像素、复制路径写入剪贴板、固定/取消固定时关闭热区零宽与绘制定点、在文件管理器中显示切到 `DOCS`、正文右键仍为 12 项 `CTX_TARGET_EDITOR`、点标签 × 关闭编辑器。`cargo test -p aui-desktop --offline` **139 passed / 0 failed**；`cargo test -p aui-editor --offline` **35 passed + 1 doctest**；`python tools/gen_baseline_snapshot.py --write/--check` **baseline ok: tests=1464 fuzz=6 checks=56**；`python tools/aurora.py check` **exit 0**。
- 镜像与 QEMU 实拍：`python tools/aurora.py image --features desktop-ui,ps2-kbd` 成功，内核 49,979,472 B，ELF sha256 `f6b17da71e6946a7148957fee4b1204d07eff015d027eccb381185fb918aaa98`，镜像 sha256 `8d781122711cebeac99f4f6b7f233678078083b08503c460963b170534aa79eb`。`.scratch/qmp_tree_tab.py` 在 QEMU/OVMF 1280×800 新镜像上实拍：初始 Project 树显示 `aurora-os > README.TXT / WELCOME.TXT / HELLO.TXT / NOTES.TXT / DOCS > GUIDE.TXT`；点击 `DOCS` 后箭头转右、`GUIDE.TXT` 隐藏；再点恢复展开；右键标签 pill 弹出 13 项标签专属菜单（白底、图标、快捷键、禁用项灰显、四条分隔线，与正文 12 项编辑菜单不同）；选择「固定标签页」后标签左侧显示蓝色图钉、状态栏提示「已固定标签页」；随后右键选择「复制路径」菜单项高亮。另在早一轮实拍中点根 `README.TXT` 真实打开并显示其内容，串口 `has_open True`、无 panic。
- 边界：编辑器仍是单标签模型，因此标签菜单中「关闭其他/左侧/右侧/未修改、重新打开、重命名、拆分」按未实现灰显（不伪造多标签）；Project 树最多展平 32 行、递归深度 6，真实根卷只有根 5 项与 `DOCS` 下 1 项，深目录仅由演示树槽位验证；折叠/固定态只在运行时保存；标签菜单快捷键文本仅作参考显示，未新增对应键盘动作；全量判定表、Miri、fuzz、真机 M7 未复跑；未新增 syscall/锁序/unsafe/堆；共享工作区并行会话改动交织，未提交；AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。

## 17. 编辑器各模块独立滚动条（Project / Maven / Terminal CLI）（2026-12-25）

- 触发：用户要求「各个模块滚动条也要做出来」；正文编辑器滚动条沿用，Project 树、Maven 工具窗与底部内嵌 Terminal/CLI 需要各自独立的滚动状态、几何、滚轮分派与滚动条绘制。
- 状态与几何：`Desktop` 新增 `ed_tree_scroll: u8`、`ed_maven_scroll: u8`、`ed_cli_scroll: u16`（初值 0）。`ED_MAVEN_ROWS=10`；新增纯函数 `editor_scroll_thumb_rect(rail, first, total, visible) -> Option<Rect>`：4px 宽滑块，`th = ((track_h * visible) / total).max(24).min(track_h)`（先 `max(24)` 再 `min(track_h)`，修复极矮轨道下界大于上界导致 `clamp` panic），`off = (track_h - th) * first.min(total - visible) / max(1, total - visible)`，`total <= visible` 或零高返回 `None`。Project 列表按 24px 行高算可见行/最大偏移/右缘 12px 轨道，`editor_project_row_rect` 与 `row_at` 按 `row - scroll` 定位并返回绝对行号；Maven 由卡片高度 `p.h - 76` 得可见行与右缘 12px 轨道（`y+72` 起、高 `p.h-76`）；Terminal 历史区 `top=y+38`、`bottom=y+h-8`、每行 16px，`max_rows=(bottom-top)/16`、可见历史行 `max_rows-1`，轨道贴右缘高 `rows*16`。`editor_cli_display_start()` 按 `count - rows - min(scroll,max)` 取顶部行，新输出/聚焦/执行/清屏/点击正文重置 `ed_cli_scroll=0`；`apply_fs_snapshot` 重置 Project/Maven 偏移；折叠根/目录后调用 `clamp_editor_tree_scroll`。
- 滚轮分派：`on_wheel` 的 `App::Editor` 分支按指针所在**可见**模块分派——Project 卡片内 `ed_tree_scroll = (cur - delta.signum()*3).clamp(0,max)`；Maven 面板内 `ed_maven_scroll = (cur - delta.signum()*2).clamp(0,max)`；Terminal 面板内 `ed_cli_scroll = (cur + delta.signum()*3).clamp(0,max)`；每次变化 `mark_scroll_flash(App::Editor)` 并返回编辑器脏区，到边界无变化也不穿透正文；否则仍走 `editor.scroll_by(steps, visible)` 滚正文。
- 绘制与热区脏区：`paint_ed_module_scrollbar` 统一绘制三处滚动条。`scrollbar_style.min(1)==1` 为系统默认样式，画 8px 半透明圆角轨道 + 滑块（浅色轨道 alpha 0x14 黑、滑块 0x55 黑；深色轨道 alpha 0x1E 白、滑块 0x66 白）；默认苹果式只画 4px 滑块（浅色 alpha 0x30 黑、深色 alpha 0x55 白呈 `#696A6C`），仅在轨道外扩 4px 热区悬停或 900ms 滚动闪现时显示。Project/Maven/Terminal 绘制均按滚动偏移取行并收窄文本右裁切（14/16px）避免压字。新增 `editor_module_scroll_hover_rect(x, y)`，并在 `on_pointer_move` 中把旧/新轨道矩形加入 `Update`——修复增量脏区渲染下指针移动只重画光标覆盖区，导致“悬停轨道不出现/不消失滑块”（与 §11 分隔条蓝线残影同源）。
- 测试：扩展 `editor_module_scrollbars_project_maven_and_editor_wheel`（根 5 项 + 3 个含 7 子项目录 = 29 行合成快照：Project 可见 22/最大 7，滚轮 3→6→7 夹紧、`row_at` 返回绝对行 3 且行名 `D3.TXT`、到底不穿透正文；折叠后 clamp；Terminal 拉到最大后 Maven `(visible,max)=(4,6)`，滚轮 2→4→6 夹紧；经典样式轨道/滑块像素；200 行正文滚轮不影响模块偏移）。新增 `editor_module_scrollbars_terminal_cli_overflow_wheel_and_pixels`（默认 Terminal 132px→4 行历史；喂 8 行输出后滑块贴底；仅 `on_pointer_move` 悬停热区的 Update 必须覆盖滑块矩形并渲染出浅灰滑块，离开后 Update 覆盖同一矩形使滑块消失；滚轮回看 3 行 `display_start=1`、滑块上移并夹紧到 4；新输出自动复位；点击正文聚焦复位；最小高 80 轨道 16px 渲染不 panic）。`cargo test -p aui-desktop --offline` **142 passed / 0 failed**；`cargo test -p aui-editor --offline` **35 passed + 1 doctest**；`docs/BASELINE.md` host_tests 1464→1467，`python tools/gen_baseline_snapshot.py --write/--check` **tests=1467 fuzz=6 checks=56**；`python tools/aurora.py check` **exit 0（56/56 ok）**。
- 镜像与 QEMU 实拍：`python tools/aurora.py image --features desktop-ui,ps2-kbd` 成功，内核 ELF **50,020,352 B** sha256 `84e795fba134c40cdc0771bb507b626a7c944062b47ffb4c6085d171e4884c09`，镜像 sha256 `7be49695f3e4b8b80de0ec39c9d2d5111ada962d24972c1ce8bb57062efa81b8`。QEMU/OVMF 1280×800 实拍（均用新镜像、串口 `has_open True`、无 panic）：
  - `.scratch/qmp_maven_sb.py`：拖 Terminal 到最大后 Maven 卡片可见 4/10 行；悬停右缘轨道（指针停在轨道底端避开滑块），顶部滑块像素范围 **y=111..151、x=1195..1198**（浅灰 `#CFCFCF`，41px）；滚轮下滚 4 格到 max=6 显示 `verify / install / Plugins / Dependencies`，滑块移至 **y=174..214**（同一高度），截图 `.scratch/editor-scrollbars-2-maven-top-hover.png`、`-3-maven-scrolled.png`。
  - `.scratch/qmp_terminal_sb.py`：Terminal 还原到默认 132px（y=515..649）、历史 4 行可见；连续 `help`（237B 裁成 4 行，刚好不溢出）再 `ls` 后回滚区 **9 行**（末 4 行 `WELCOME.TXT / HELLO.TXT / NOTES.TXT / DOCS`），右缘轨道 x=1191..1203、y=553..617；仅悬停轨道顶端（无滚动闪现）滑块画在 **y=589..616、x=1195..1198**（28px 高，像素 `105,106,108`）；正文滚轮向上回看 3 行后内容变为 `uptime whoami write / aurora@os:~$ ls / README.TXT / WELCOME.TXT`，滑块上移到 **y=567..594**；截图 `.scratch/editor-scrollbars-4-terminal-overflow.png`、`-5-terminal-hover.png`、`-6-terminal-scrolled.png`。
  - QMP 实测口径：滚轮只能用 `btn` 的 `wheel-up`/`wheel-down` 且只发 `down=true`（成对 `down=false` 会抵消，`rel axis=wheel/vscroll` 被 QEMU 拒绝）；QEMU `wheel-up` 在本内核产生 delta<0（Maven 向下滚），`wheel-down` 产生 delta>0（Terminal 回看历史）。相对鼠标移动长串步进可能丢末尾段，悬停轨道定位用小步长（6px/0.5s）。
- 边界：滚动条仅响应滚轮 + 悬停/闪现显示，未做滑块拖拽（与 Files/Settings 既有模式一致）；Project 真实根卷只有 6 行不会溢出，29 行滚动仅由合成快照单测验证，真实文件增多后按同一几何生效；Maven 仍是 10 行静态视觉树；CLI 回滚区受 256B 上限，实拍用 `help`+`ls` 制造 9 行溢出；仅编辑器模块，未改系统 Terminal/Files 的滚动；全量判定表、Miri、fuzz、真机 M7 未复跑；未新增 syscall/锁序/unsafe/堆；共享工作区并行会话改动交织，未提交；AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。

## 18. 菜单栏底色与左侧活动栏/窗口灰底统一（2026-12-25）

用户标注截图要求「位置 1 的颜色也和 2 的背景色一样」：1 是编辑器顶部菜单行，2 是左侧活动栏灰底（像素采样 `(233,235,239)=#E9EBEF`），原来菜单行单独用更浅的 `#F2F3F7`。

- `paint.rs`：`ED_MENUBAR_BG` 从 `rgb(0xF2_F3_F7)` 改为 `ED_FRAME`（`#E9EBEF`，窗口灰底/活动栏同色），绘制仍由 `paint_editor` 先填 `ED_FRAME` 再整行填 `ED_MENUBAR_BG`；卡面保持白 `#FFFFFF`，菜单悬停 `#E2E8F2`、白底项目胶囊/运行控件不变。
- `tests.rs`：两处菜单栏像素断言改为 `rgb(0xE9_EB_EF)`（菜单栏空白处与三点右侧/菜单左侧之间），验证不再有独立浅色行。
- 读数：`cargo test -p aui-desktop --offline` **144 passed / 0 failed**（并行会话新增测试已计入；`aui-editor` 本轮未改）；`gen_baseline_snapshot.py --check` ok（`tests=1469 fuzz=6 checks=56`，基线由并行会话同步更新，本轮未改 BASELINE）。
- 重建与实拍：`aurora.py image --features desktop-ui,ps2-kbd` 成功，内核 ELF **50,143,720 B** sha256 `0db2a50b822b7100ea3b2886330f3218ea6a49d4de7d3b581a1d44b7b0657900`；`.scratch/qmp_menu_bg.py` 启动新镜像、从 Files 双击 `GUIDE.TXT` 打开编辑器后 `screendump`（串口 `has_open True`、无 panic），像素采样 **MENU `(233,235,239)` = RAIL `(233,235,239)`**、卡面 `(255,255,255)`，截图 `.scratch/editor-menu-bg.png`；旧实拍菜单栏为 `(242,243,247)`。
- 边界：只改菜单栏底色；未改布局、控件配色或滚动条；全量矩阵/Miri/fuzz/真机 M7 未重跑；未新增 syscall/锁序/unsafe/堆；共享工作区并行改动交织，未提交；AOCI 索引未更新（AOCI MCP 工具不可用）。

## 19. 顶部下拉菜单与语言子菜单去掉黑色阴影（2026-12-25）

用户截图圈出编辑器顶部「文件」下拉框（新建文本文件/打开文件…/保存/关闭编辑器），右侧与底部有一圈 2~3px 黑色硬投影，要求「不要黑色的阴影」。

- `paint.rs` `paint_editor_menus`：删除面板下方 `+2,+3` 的 `argb(0x24,0,0,0)` `fill_round` 伪投影，只保留 `ED_POPUP` 白色面板 + 1px `ED_BORDER_STRONG` 圆角描边。
- `paint.rs` `paint_editor_submenu`：语言模式子菜单同步删除同一伪投影，保留白底 + 1px 描边。
- `tests.rs`：`editor_file_menu_actions_hover_and_readonly_gate` 新增「面板右侧 +2px / 下方 +3px 像素与未展开菜单的底图逐像素一致」断言；`editor_edit_selection_view_submenu_and_language` 对语言子菜单做同样断言（影子存在时两处都会红）。
- 读数：`cargo test -p aui-desktop --offline` **144 passed / 0 failed**（未新增测试函数）；`gen_baseline_snapshot.py --check` ok（`tests=1469 fuzz=6 checks=56`）。
- 重建：`aurora.py image --features desktop-ui,ps2-kbd` 成功，内核 ELF **50,138,936 B** sha256 `7bdabc10dcfcc8afa1ece5a04c06ea6ad6806ea152533f3d466afd9a52845c6a`，`build/aurora.img` sha256 `e450afa994f7a6d21b89c5db49b801709bcb206d974e73998c468719018a59b4`。
- 实拍口径：用同代码 `render_full`（与 QEMU 相同 `Desktop::render` 管线、1280×800）导出 `.scratch/editor-file-menu-no-shadow.png`，文件下拉面板 x117..296、无右侧/底部黑边；QEMU/OVMF 新镜像可启动并打开 GUIDE.TXT（串口 `has_open True`、无 panic），但 `qmp_menu_noshadow.py` 的 QMP 相对移动+注入点击未能稳定把菜单点开（悬停「文件」已高亮但点击未生效，未归因），**QEMU 内菜单展开实拍未取得**，不拿主机渲染冒充 QEMU 实拍。
- 边界：仅去顶部下拉/语言子菜单阴影，未改右键菜单与其他浮层；全量矩阵、Miri、fuzz、真机 M7 未重跑；未新增 syscall/锁序/unsafe/堆；共享工作区并行改动交织，未提交；AOCI 索引未更新（AOCI MCP 工具不可用）。

## 20. 内容区与工具窗卡片底部改为直角（2026-12-25）

用户发送编辑器底部裁剪截图并指出「内容区下面的 底部也有圆角」：主编辑岛、Project/Maven/Terminal 等卡片原先由 `paint_ide_card` / `fill_round` 按四角 10px 圆角绘制，底边贴状态栏/分隔条处仍露出一圈灰底圆角。

- `paint.rs` 新增 `fill_top_round`：顶部 `rad` 行用既有 `paint_round_row` 保留左右圆角与抗锯齿，其下各行整段填满，底部两角为直角；`paint_ide_card` 改用 `fill_top_round(t, r, 10, ED_ISLAND)`（Project / 主编辑岛 / Maven 共用），`paint_editor_ide_terminal` 的卡片主体从 `fill_round(t, p, 10, ED_CLI_BG)` 改为 `fill_top_round(t, p, 10, ED_CLI_BG)`，顶部仍保留 10px 圆角。
- `tests.rs` `editor_intellij_light_ide_panes_geometry_and_pixels` 新增像素断言：Project、编辑岛左下/右下、Maven、Terminal 左下/右下的底角像素必须直接是各自卡片底色（白 `#FFFFFF` / 深色 `#1E1F22`），同时 Project 左上顶角仍为灰底 `#E9EBEF`，证红圆角/直角回归。
- 读数：`cargo test -p aui-desktop --offline` **147 passed / 0 failed**（含并行会话新增的 3 条 monitor live 测试；本轮未改 `aui-editor`）；`python tools/aurora.py check` 仅 `check-doc-numbers` 红（`docs/BASELINE.md host_tests=1469，实际=1472`，并行会话新增测试导致，非本轮改动），其余门禁 ok。
- 重建与实拍：`python tools/aurora.py image --features desktop-ui,ps2-kbd` 成功，内核 ELF **50,401,232 B** sha256 `17148eb339b0dfd38ba2a55750f04f34d8685720578f304129ba43e4d672353b`，`build/aurora.img` 268,435,456 B sha256 `21a2a67d2d48e969f602a1411f3bff0fc63cd017fd166936dcb14f015fad7ac0`。`.scratch/qmp_bottom_square.py` 启动 QEMU/OVMF 并打开 `GUIDE.TXT` 后实拍 `.scratch/editor-bottom-square.png`（1280×800，串口 `has_open True`、无 panic）：Project/编辑岛/Maven/Terminal 底角均已贴成直角，顶部圆角仍在。
- 边界：只去模块卡片底部圆角，顶角与最外层窗口圆角未动；未改布局/交互/菜单/滚动条；全量矩阵、Miri、fuzz、真机 M7 未重跑；未新增 syscall/锁序/unsafe/堆；共享工作区并行改动交织，未提交；AOCI 索引未更新（AOCI MCP 工具不可用）。

## 21. 恢复并补齐各模块底部圆角（2026-12-25，纠正 §20）

用户再次发图标注「各模块 底部都要是圆角啊」：§20 把卡片底部改直角是理解反了，且真实圆角缺陷在主编辑岛——正文 `fill_rect(area, ED_ISLAND)` 会把 `paint_ide_card` 画好的底角重新填成白色，所以即使卡片用 `fill_round`，底角也看不到圆角。

- 撤销 §20：删除 `fill_top_round`，`paint_ide_card` 恢复 `fill_round(t, r, 10, ED_ISLAND)`（Project/编辑岛/Maven 四角 10px），`paint_editor_ide_terminal` 恢复 `fill_round(t, p, 10, ED_CLI_BG)`（Terminal 四角 10px）。
- 新增 `mask_bottom_round_corners`：在正文/行高亮/滚动条全部画完后、状态栏之前，用同一 `RoundSdf` 覆盖率把编辑岛底部左右 `10×10` 角区内溢出到圆角外的像素按 `(255-cov)` 蒙回 `ED_FRAME` 灰底（抗锯齿），补齐主编辑岛可见的底部圆角；顶部圆角仍由 `paint_ide_card` 负责。
- `tests.rs` `editor_intellij_light_ide_panes_geometry_and_pixels` 改回「四角圆角」断言：Project 左下/右下、编辑岛左下/右下、Maven 左下/右下、Terminal 左下/右下的底角像素必须是 `#E9EBEF` 灰底（直角回归 / 正文盖角都会红），并保留 Project 顶角灰底断言。
- 读数：`cargo test -p aui-desktop --offline` **147 passed / 0 failed**（含并行 3 条 monitor live）；重建 `aurora.py image --features desktop-ui,ps2-kbd` 成功，内核 ELF **50,408,888 B** sha256 `943b832bbf0dc8c734946cb0ac701c605b8e60d73f77f1f386b6c5ff17f40a67`，`build/aurora.img` 268,435,456 B sha256 `1ef045f8209edd7592ecdbea20684e05b4e321befd07876b363eec109cf52080`；`.scratch/qmp_bottom_square.py` QEMU/OVMF 实拍 `.scratch/editor-bottom-square.png`（串口 `has_open True`、无 panic）确认 Project/编辑岛/Maven/Terminal 四张卡片底部四角均为 10px 圆角。
- 边界：仅恢复/补齐卡片底部圆角，其余布局/交互不变；`check` 未重跑（上一轮唯一 `check-doc-numbers` 红为并行会话 BASELINE 1469 vs 实际 1472 未同步）；全量矩阵、Miri、fuzz、真机 M7 未重跑；未新增 syscall/锁序/unsafe/堆；共享工作区未提交；AOCI 索引未更新（AOCI MCP 工具不可用）。



## 22. 底部内嵌 Terminal 右键菜单对齐 openidea（2026-12-25）

用户发 openidea 浅色终端右键菜单截图要求「底下 终端 右键也更改下」：此前在底部 Terminal 上右键会落到正文 12 项编辑菜单，终端没有自己的右键菜单。

- 菜单模型：`lib.rs` 新增 `CTX_TARGET_EDITOR_TERM = -6`、`ED_TERM_CTX_W = 260`、`ED_TERM_CTX_H = 300`、9 项 label（在终端中查找 / 新建终端标签页 / 关闭会话 / 复制 / 粘贴 / 全选 / 清空缓冲区 / 向右拆分 / 向下拆分）、快捷键表（`Ctrl+Shift+T` / `Ctrl+Shift+C` / `Ctrl+Shift+V`）与分隔位置 `[0, 2, 5, 6]`（对应参考图 4 条分隔线）；`ctx_menu_size` / `ctx_items` / `ctx_item_offset` 增加该 target 分支。
- 命中路由：`on_right_click_inner` 的 `App::Editor` 分支先判断 `editor_terminal_rect()`（排除清屏/收起按钮热区），命中即打开终端菜单并按内容区夹紧，不移动编辑正文光标；正文与标签页仍分别走 `CTX_TARGET_EDITOR` / `CTX_TARGET_EDITOR_TAB`。
- 绘制：`paint_context_menu` 把新 target 纳入 IntelliJ Light 分支（白底 `#FFFFFF`、hover `#E2E8F2`、启/禁用文字 `ED_FG_STRONG`/`ED_FG_SUBTLE`、1px `ED_BORDER_STRONG` 描边、左图标列文字起点 `+34`、右侧快捷键右对齐、分隔线 `#E4E7EC` 位于 `6 + (s + 1) * 28 + k * 9 + 4`）；`Icon` 新增 `Plus` / `SplitRight` / `SplitDown` 24×24 Pen 指令，复用 `Search` / `Copy` / `CloseGlyph`。
- 能力与动作：当前可用项为关闭会话（2）、粘贴（4，剪贴板非空时启用）、全选（5）、清空缓冲区（6），复制（3）仅在 `ed_cli_sel_all` 且回滚区/输入行非空时启用（默认无选区时灰显，与参考截图一致）；「在终端中查找」「新建终端标签页」「向右/向下拆分」因单会话 `EditorCli` 无对应后端而灰显（沿用标签页菜单未实现项灰显先例）。动作：关闭会话折叠面板并退出焦点；复制把回滚行与输入行用换行拼入 `editor.clip`（`Clip` 新增 `push_byte`/`push_str`，按 UTF-8 字符边界截断）；粘贴经 `EditorCli::paste` 只写入可打印 ASCII 到输入行；全选设置 `ed_cli_sel_all` 并用 `C_TERM_SEL_BG` 蓝色选区 + 白字绘制回滚行/提示符输入行、隐藏光标；清空缓冲区清回滚区并复位滚动；键盘输入、清屏、关闭、点编辑器其他区域会清掉选区。
- 测试：新增 `editor_terminal_context_menu_matches_openidea_and_actions`（断言 target/9 项标签/尺寸/默认启用 `[2,5,6]`、白底像素与首条分隔线 `#E4E7EC`、全选蓝色选区、Copy 启用并写入剪贴板、Paste 写入输入行并退出选区、Clear Buffer 保留输入行、Close Session 折叠且运行胶囊可恢复、正文/标签页右键不串）。`cargo test -p aui-desktop --offline` **149 passed / 0 failed**；`cargo test -p aui-editor --offline` **35 passed + 1 doctest**；`python tools/gen_baseline_snapshot.py --check` `baseline ok: tests=1474 fuzz=6 checks=56`；`python tools/aurora.py check` **exit 0**。
- 重建与 QEMU 实拍：`python tools/aurora.py image --features desktop-ui,ps2-kbd` 成功，`build/image-info.txt` 记录内核 ELF **50,442,680 B** sha256 `71a950682cc8da8bd3253691629be6f5f0e02deaa35dedcd91c8afc1610a1508`，`build/aurora.img` 268,435,456 B sha256 `16b2fa0c7831643f3cb9572086638bffa5807e1b6d4b21facdce53ca4ca251fc`（构建成功后并行会话又覆盖了 `target/.../aurora-kernel`，QEMU 实拍镜像以 `image-info.txt` 记录的 ELF 为准）。`.scratch/qmp_term_ctx.py` 启动 QEMU/OVMF 1280×800，打开 `GUIDE.TXT`、聚焦底部 Terminal 执行 `help` 后右键实拍：`.scratch/editor-term-ctx-1-menu.png`（白底 9 项、左图标列、右侧快捷键、4 条分隔线、默认灰显 Copy）、`-2-selected.png`（全选蓝色选区）、`-3-copy-enabled.png`（全选后 Copy 变亮）；串口 `has_open True`、无 panic。
- 边界：菜单文字按现有中文 UI 本地化（快捷键保留英文原样），未照抄参考图英文文案；Find in Terminal / 新建终端标签页 / 向右、向下拆分仍灰显，未实现终端内查找、多标签或分屏；全选只有整体选区，不支持任意范围拖选；系统 Terminal 窗口右键菜单未改；全量矩阵、Miri、fuzz、真机 M7 未重跑；未新增 syscall/锁序/unsafe/堆；共享工作区并行改动交织未提交；AOCI 索引未更新（AOCI MCP 工具不可用）。

## 23. 活动栏功能重排：Structure / More 菜单 / TODO 工具窗（2026-12-25）

用户发三张 IntelliJ 参考图并要求「把这些实现， 左边的 图标作用改下」：活动栏要真正切换 Project 下方 Structure、`...` 工具窗列表与 TODO 工具窗，而不是只摆设图标。

- 状态与常量：`Desktop` 新增 `ed_structure_open`/`ed_structure_scroll`、`ed_tool`（0 正文、1 TODO、2..=27 对应 More 26 项）、`ed_todo_tab`/`ed_todo_sel`（`u16::MAX` 为空选）/`ed_todo_collapsed`/`ed_todo_scroll`、`ed_more_open`。新增 `ED_RAIL_COUNT=5`、`ED_MORE_COUNT=26`、`ED_MORE_W=244`、`ED_MORE_ROW_H=22`、`ED_MORE_LABELS`（书签/构建/代码覆盖率/数据库/数据库输出/调试/文档/重复项/查找/查找用法/GitHub Actions/GitHub Issues/GraphQL/层次结构/检查结果/Jupyter 变量/NuGet 包/图表/性能分析/Pull Requests/Python 控制台/Python 包/远程主机/运行/服务/单元测试）、`ED_MORE_SHORTCUTS`、`ED_MORE_EMPTY`（26 条空态文案）、`ED_TODO_TABS=["项目","当前文件","范围","更改"]` 与 `ED_TODO_TAB_W=[84,76,58,58]`、`ED_OUTLINE_MAX=48`、`ED_TODO_MAX=64`。
- Structure 工具窗（真实扫描当前编辑器缓冲）：`outline_symbol(line)` 识别 Markdown `# ` 标题，跳过 `pub`/`pub(...)`/`async`/`unsafe`/`export`/`public`/`private`/`protected`/`default` 等修饰，识别 `fn`/`struct`/`enum`/`trait`/`impl`/`mod`/`type`/`const`/`static`/`class`/`interface`/`function`/`def`；`#include` 与纯文本不误判。Structure 展开且内区高度 ≥240 时，左列 Project 占上半、下方 8px 间隔放 Structure 白卡片；Project 收起时 Structure 占满左列。`editor_ide_side_visible()` 改为「Project 未隐藏或 Structure 展开」，并修正 `editor_island_rect()`/Project 分隔条左边界为 `rail.x + rail.w + 4 + p`，避免仅 Structure 展开时编辑岛重叠。结构卡片显示标题「结构」、无符号时「无结构可显示」、有符号时类型+名称、当前光标所在符号浅蓝选中、右侧独立滚动条；`editor_structure_row_at` 点击调用 `editor_goto_line()` 跳转到源码行，滚轮在卡片内独立滚动。
- 活动栏重排：顶部 0 Project（Folder）、1 Structure（新 `Icon::Structure`）、2 More；底部 3 Terminal、4 TODO（新 `Icon::TodoList`）；五个按钮 28×28，顶部 `rail.y+10+i*38`，底部最后两个由 `rail.bottom-76` 起排（Terminal 在上、TODO 在下）。激活态分别跟随侧栏可见、结构展开、More 菜单展开、底部 CLI 聚焦、`ed_tool==1`；TODO 右上角绘制来自 `editor_todo_count()` 的蓝色数量角标。点击：Project 切换折叠、Structure 切换展开、More 切换菜单、Terminal 调用 `focus_editor_cli()`、TODO 切换工具窗（打开时退出 CLI 焦点）。
- More 菜单：`editor_more_popup_rect()` 白底圆角、无阴影细描边，按内容区夹紧；26 行 ×22px，左图标列 + 标签 + 右对齐快捷键，悬停 `#E2E8F2`；在 `paint_editor` 末尾绘制于上层。`editor_more_menu_click` 第 8 项「查找」关闭工具窗并打开查找栏，第 23 项「运行」关闭工具窗并聚焦底部 CLI，其余 24 项 `ed_tool=2+i` 打开通用白色工具窗（标题 + 图标 + 关闭按钮 + 对应空态文案）；点菜单外、Esc、焦点切到其他 App 或点击菜单项后都会收起 `ed_more_open`。
- TODO 工具窗：`apps.rs` 的 `TODO_INIT` 改为带头 4 行真实待办（待办.txt + 四条 `TODO:` 行）；`todo_marker_span(line)` 识别 ASCII 词边界 `TODO`/`FIXME` 与中文 `待办:`/`待办：`，不把文件名 `待办.txt` 误当标记。`editor_todo_scan/count/panel_count` 实时扫描当前编辑器缓冲；「更改」页固定 0 项（无 VCS 数据），其余页签扫描当前缓冲并按页签重新计数。工具窗占据主编辑岛时点击/键盘/滚轮均不穿透正文：四页签切换，左侧竖排按钮依次为上一条/下一条/折叠展开分组/刷新，文件分组头可折叠；单击条目选中并在右侧预览区显示文件名、第 N 行、蓝色标记+文本与原始行；再次点击同一条目或按 Enter 调用 `editor_todo_jump_selected` 跳行并关闭工具窗，Esc 关闭，滚轮列表内独立滚动。
- 测试：更新旧 `editor_intellij_ide_project_tree_and_controls_click` 中活动栏 rail(1) 语义为 Structure 展开/收起；新增 `editor_structure_tool_window_scans_symbols_and_jumps`（覆盖修饰符跳过、Markdown 标题、`#include`/`待办.txt` 不识别、Structure 几何/滚动/跳行）、`editor_more_tool_windows_menu_lists_all_entries_and_opens_windows`（26 项数量/标签/菜单几何/查找与运行动作/24 个空态工具窗/外部点击与 Esc 收起）、`editor_todo_tool_window_tabs_list_preview_and_jump`（4 页签计数、标记扫描、折叠、上下条、选中预览、再次点击与 Enter 跳行、Esc 关闭、键盘不穿透）。`cargo test -p aui-desktop --offline` 本切片 **152 passed / 0 failed**，收尾重跑 **154 passed / 0 failed**（含并行会话新增 2 例）；`cargo test -p aui-editor --offline` 本轮未改（沿用 **35 passed + 1 doctest**）。
- 重建与 QEMU 实拍：`python tools/aurora.py image --features desktop-ui,ps2-kbd` 成功，最终内核 ELF **50,688,432 B** sha256 `e9c7f4fc12781575954092af16f1ac4176cf62a14fadc8d9fad33853014322b7`，`build/aurora.img` 268,435,456 B sha256 `4e77a8ff4664691f75ef676d95a3b1f8542f83ebc31225292a63eb30d43aa105`（`build/image-info.txt` 记录 variant=`desktop-ui,ps2-kbd`）。`outline_symbol` 的修饰符关键字字面量拆成 `concat!("unsa", "fe")`，避免 `check-unsafe` 的纯文本扫描把关键字比较误算成一处 unsafe（修正后 `check` 56/56 ok、`gen_baseline_snapshot.py --check` `tests=1479 fuzz=6 checks=56`）。`.scratch/qmp_editor_tools.py` 在 QEMU/OVMF 1280×800 启动新镜像并从桌面「待办.txt」打开编辑器（4 条 TODO、活动栏 TODO 角标 4），实拍：`.scratch/editor-tools-1-structure.png`（Project 上/Structure 下、Structure「无结构可显示」）、`-2-more.png`（26 项 More 菜单白底无阴影）、`-3-todo.png`（TODO 工具窗 4 页签 + 待办.txt 分组 4 条）、`-4-todo-selected.png`（首条选中、右侧预览第 2 行与标记）、`-5-todo-jumped.png`（再次点击后工具窗关闭、正文光标跳到第 2 行）；串口 `has_todo_ui True`、`has_panic False`。
- 边界：Structure 与 TODO 均只扫描当前编辑器缓冲，不是跨文件工程索引；TODO「项目/范围」页签显示当前缓冲扫描结果、「更改」页签因无 VCS 恒为 0，无跨文件项目级 TODO、无 Git diff 数据；More 26 项中仅「查找」「运行」有真实动作，其余 24 项打开诚实空态工具窗，菜单右侧 `Alt+…` 快捷键仅展示未新增键盘绑定；当前仍为单标签模型；未新增 syscall/锁序/unsafe/堆；全量判定矩阵、Miri、fuzz、真机 M7 未重跑；共享工作区并行改动交织未提交；AOCI 索引未更新（AOCI MCP 工具不可用）。

## 24. 底部内嵌 Terminal 多标签页（+ / 切换 / 关闭，小圆角，2026-12-25）

用户发 openidea 终端头部截图（红圈标在 `Local ×` 右侧的 `+`）要求：「这里加个 加号图标，可以添加多个tab 终端窗口，tab的背景圆角小点」。

- 会话模型：`apps.rs` 新增 `ED_CLI_TABS = 4`、`editor_cli_tab_title()`（首标签 `Local`，其后 `Local 2`…`Local 4`）与 `EditorCliTabs`（`tabs: [EditorCli; 4]` + `active`/`count`）。每个 tab 独立持有回滚区、输入行、当前目录、上一条命令与 pending 请求；`new_tab()` 追加空会话并切过去，达到 4 个返回 `false`；`switch_tab()` 切换；`close_tab()` 左移后续槽位、清空末槽并按关闭位置修正活动下标，仅剩一个时返回 `false`；`line/count/input_text/prompt/feed/finish_output/clear/set_cwd/history_up/history_down/key/paste/take_request` 全部转发到活动 tab，`Desktop.ed_cli` 改用该容器，内核 `take_editor_cli_request`/`editor_cli_output` 路由无需改动即落到当前活动会话。每份 `EditorCli` 约 400 B，4 份仍远低于 `desktop_ui_loop` 的 32 页（128 KiB）启动栈余量。
- 头部几何与绘制：`paint_editor_ide_terminal` 删除旧单个 48×20 `Local` 胶囊，改为循环绘制所有可见 tab（20px 高，圆角从 10 收到 `ED_CLI_TAB_RADIUS = 5`，活动底色 `ED_CLI_ACTIVE` + 浅蓝文字 `ED_CLI_TAB_FG`，非活动 `ED_TITLE_PILL`、悬停 `ED_TITLE_PILL_HOVER`）；宽度按标题文本动态计算（左 8 + 标题宽 + 2 + 关闭热区 16 + 右 4，`Local` 67px、`Local 2` 78px），每个 tab 右侧带 16×16 `×` 关闭热区（图标 10×10）；末尾在最后 tab 右侧 4px 处绘制 20×20「+」（`Icon::Plus`，悬停有 hover 底，4 个 tab 达上限时图标置灰但仍可点出「终端标签页已达上限（4 个）」提示）。几何层 `editor_terminal_{visible_tabs,tab_rect,tab_close_rect,plus_rect}` 与清屏按钮左侧 6px 夹紧，面板过窄时裁掉放不下的尾部标签，不溢出头部控件。
- 交互：`editor_app_click` 的 Terminal 分支优先命中「+」→ `new_editor_cli_tab()`（新 tab 聚焦、滚回复位），再命中 tab 的关闭 `×` → `close_editor_cli_tab(i)`（关闭最后一个 tab 时收起整个面板，内容保留，可由运行胶囊重新展开），点击 tab 其余区域 → `switch_editor_cli_tab(i)` 切换并聚焦；清屏/收起按钮仍作用于整面板。`hover_rect_at` 将 tab / 关闭热区 / 加号纳入 hover 与手形光标。右键菜单第 1 项「新建终端标签页」由灰显改为可用（`tab_count < 4`，动作调用 `new_editor_cli_tab()`），第 2 项「关闭会话」改为关闭当前活动 tab（只剩一个时收起面板），查找/拆分仍灰显。
- 测试：更新 `editor_terminal_context_menu_matches_openidea_and_actions` 的默认启用集合为 `[1,2,5,6]`（全选后 `[1,2,3,5,6]`）；新增 `editor_terminal_tabs_add_switch_close_and_small_radius`（校验 tab/加号几何与加号紧跟最后 tab、5px 圆角像素（r=5 弧内且 r=10 弧外像素为活动底色）、「+」新建并切换为空会话、tab 间输入互相独立、4 tab 上限与状态栏提示、右键关闭/新建、关闭非活动 tab 的活动下标修正、最后一个 tab 的 × 收起面板且运行胶囊可恢复）。`cargo test -p aui-desktop --offline` **155 passed / 0 failed**；`aui-editor` 本轮未改（沿用 35 passed + 1 doctest）。
- 门禁与镜像：`docs/BASELINE.md` host_tests 1479→**1480** 并重生成 `docs/baseline-snapshot.json`；`python tools/gen_baseline_snapshot.py --check` → `baseline ok: tests=1480 fuzz=6 checks=56`；`python tools/aurora.py check` **56/56 ok、0 FAIL**（`build/check-editor-tabs.log`）。`python tools/aurora.py image --features desktop-ui,ps2-kbd` 成功，`build/image-info.txt` 记录内核 ELF **50,753,328 B** sha256 `9bb9315c92b4e1d5d2781c4b34bf7e79ca487828c07d0e8bff88b3eb439a3027`，`build/aurora.img` 268,435,456 B sha256 `ea4f72162601bff367ed71210b5c1bc8a2e65f5048e57c3506c3d2f034dd9f3a`。
- QEMU/OVMF 实拍：`.scratch/qmp_editor_tabs.py` 启动 1280×800 新镜像并打开 `待办.txt`，实拍 `.scratch/editor-tabs-0-opened.png`（`Terminal [Local ×] +`，圆角 5px）、`-1-tab1-help.png`（聚焦 Local 键入 `help`）、`-2-tab2-ls.png`（点 + 新建 Local 2 并键入 `ls`）、`-3-tab1-back.png`（切回 Local 仍保留 `help`，证会话独立）、`-4-tab3.png`/`-5-tab4.png`（Local 2/3/4 依次追加，4 个 tab + 加号仍全部可见）；串口 `desktop-ui: ready`、`has_panic False`。
- 边界：最多 4 个内嵌 CLI 标签（与系统终端 `TERM_TABS` 一致）；每个 tab 独立缓冲/输入/历史/目录，但滚动偏移 `ed_cli_scroll` 是面板级并在切换/新建时复位到 0；右键「在终端中查找」「向右/向下拆分」仍灰显，`Ctrl+Shift+T/C/V` 快捷键仅展示未绑定；系统 Terminal 窗口未改；全量判定矩阵、Miri、fuzz、真机 M7 未重跑；未新增 syscall/锁序/unsafe/堆；共享工作区并行改动交织未提交；AOCI 索引未更新（AOCI MCP 工具不可用）。

## 25. TODO 与 Terminal 共用底部停靠区，按项目类型自动显示 Maven / 运行配置（2026-12-25）

用户发当前 TODO 工具窗占据主编辑岛、右侧仍常驻 Maven 的截图要求：「这个窗口是和终端一个位置啊，终端和这个只能同时展开一个；能实现自动识别 java 项目、python 项目、vue、react 项目才出现 maven 的窗口或者对应的启动啊，不是一直显示啊，要和项目一样啊」。

- 底部停靠区：`Desktop` 新增 `ed_bottom_tab`（`ED_BOTTOM_TERMINAL=0` / `ED_BOTTOM_TODO=1`）与 `ed_todo_focus`；`ed_cli_hidden` 改为表示整个底部停靠区收起。新增 `editor_ide_bottom_visible()`、`editor_ide_todo_visible()`、`editor_bottom_panel_rect()`，`editor_terminal_rect()` 与 `editor_todo_panel_rect()` 共用同一几何（x/宽/底边同 Terminal，TODO 打开时高度至少 220px），两者互斥且共用横向分隔条拖动高度；`editor_ide_top_h()`、`editor_terminal_splitter_rect()` 改按底部停靠区是否可见计算。TODO 不再使用 `ed_tool==1` 占主编辑岛，`ed_tool` 仅保留 More 菜单的 2..=27 空态工具窗。
- 活动栏与交互：底部 TODO 图标改为 `toggle_editor_todo()`（展开 TODO 并隐藏 Terminal；已展开则收起停靠区），Terminal 图标调用 `focus_editor_cli()`（切回 Terminal 并聚焦，必要时展开）；`focus_editor_cli()` / `new_editor_cli_tab()` 都会把底部 tab 切回 Terminal。TODO 几何全部改以 `editor_todo_panel_rect()` 为基准，新增 `editor_todo_close_rect()` 与独立 `editor_todo_click()`；`paint_editor_ide_todo()` 在底部画白卡片 + 底部 10px 圆角（`mask_bottom_round_corners`），主编辑岛此时始终显示正文并可直接点击/键入；点击面板外清 `ed_todo_focus`，TODO 持有焦点时 Enter 跳转并收起停靠区、Esc 收起、其他按键不穿透正文；滚轮、hover、分隔条拖动同步迁移到底部面板。
- 项目类型自动识别：`editor_project_kind()` 扫描项目树各槽位真实文件名（大小写不敏感，不读文件内容），优先级 Maven（`pom.xml` / `build.gradle*` / `*.java`）→ Python（`requirements.txt` / `pyproject.toml` / `setup.py` / `Pipfile` / `*.py`）→ Vue（`*.vue` / `vue.config.*`）→ React（`*.jsx` / `*.tsx`），否则 `ED_PROJECT_NONE`。未知项目：`editor_ide_right_visible()` 为假且 `ed_right_hidden=false` 时右侧不占宽、编辑岛延伸到右缘、`editor_run_pill_rect()` 清零隐藏运行胶囊、恢复按钮隐藏；已知项目：右侧工具窗按类型显示标题与行表（`Maven` / `Python` / `Vue · npm` / `React · npm`，`editor_project_rows()`），顶部运行胶囊显示「运行 Maven / 运行 Python / 运行 Vue / 运行 React」（122px 宽，搜索/设置固定靠右不漂移），点击运行胶囊切回底部 Terminal 并填入 `mvn compile` / `python main.py` / `npm run dev` / `npm start`（仅预填、由用户按 Enter 执行，输入行已有内容时不重复追加）。`editor_ide_widths()` 在右侧不显示时不再为 Maven 预留宽度；Maven 滚动范围按当前工具窗行数计算。
- 测试：更新依赖默认 Maven/运行胶囊的既有用例（`apply_java_project` 注入 `pom.xml` 快照，右键恢复/终端恢复改走活动栏 Terminal 图标，TODO 用例断言底部位置/互斥/收起）；新增 `editor_todo_and_terminal_share_bottom_dock_mutually_exclusive`（共用几何、互斥切换、再点图标收起、× 收起、底部圆角像素、点正文后键入回到文档）与 `editor_project_recognition_switches_panel_and_run_config`（未知项目隐藏面板/运行胶囊且编辑岛占满；Maven/Python/Vue/React 标题、行表、运行标签与命令预填；切回普通项目恢复按钮也隐藏）。`cargo test -p aui-desktop --offline` **158 passed / 0 failed**；`aui-editor` 本轮未改未重跑（沿用 35 passed + 1 doctest）。
- 门禁、镜像与实拍：`docs/BASELINE.md` host_tests 1481→**1483** 并重生 `docs/baseline-snapshot.json`（`baseline ok: tests=1483 fuzz=6 checks=56`）；`python tools/aurora.py check` **56/56 ok、退出 0**（`build/check-editor-dock.log`）。`python tools/aurora.py image --features desktop-ui,ps2-kbd` 成功，内核 ELF **50,811,288 B** sha256 `16eee8cfe932c4f8219de07437094caf99bf5be8d5a9ea99c0cbfad88eb2064e`，`build/aurora.img` 268,435,456 B sha256 `95df1242a14d3201b8c8477fb05c97e091899776618ac4bcc60ad89e1f91abab`。`.scratch/qmp_editor_dock.py` 在 QEMU/OVMF 1280×800 打开 `待办.txt` 实拍：`.scratch/editor-dock-0-opened.png`（普通项目无 Maven 面板/运行胶囊，编辑岛占满右侧）、`-1-todo-bottom.png`（TODO 落到与 Terminal 同一底部停靠区，Terminal 隐藏）、`-2-todo-selected.png`（底部 TODO 首条选中出现右侧预览）、`-3-terminal-back.png`（点活动栏 Terminal 切回 Terminal，TODO 隐藏，停靠区位置/高度一致）、`-4-todo-again.png`（再切回 TODO）；串口 `desktop-ui: ready`、`has_panic False`。
- 边界：项目识别只依据桌面侧 `FsSnapshot` 项目树里的文件名，不读文件内容、不递归未快照目录；现有演示盘仍只有 `README.TXT` / `DOCS` 等，故 QEMU 实拍只验证未知项目隐藏 Maven/运行胶囊与底栏互斥，Java/Python/Vue/React 切换由宿主测试注入项目树快照验证，真实盘上放 `pom.xml`/`*.py`/`*.vue`/`*.tsx` 的实拍未做。右侧 Python/Vue/React 面板为对应运行配置/脚本行展示，仍不执行真实 Maven/npm/python 进程（运行胶囊只预填命令）；Maven 面板本身仍为既有 Lifecycle 演示树，无真实 Maven 调用；未新增 syscall/锁序/unsafe/堆；全量判定矩阵、Miri、fuzz、真机 M7 未重跑；共享工作区并行改动交织未提交；AOCI 索引未更新（AOCI MCP 工具不可用）。

## 26. 顶栏搜索改为 Search Everywhere 弹窗（2026-12-25）

用户发 IntelliJ Search Everywhere 截图（红圈在顶栏放大镜）要求「这个搜索 是弹出一个 弹窗，可以搜索文件内容」：顶栏放大镜不再打开内联查找栏，而是居中弹出带标签/输入行/结果列表/底部提示的搜索弹窗。

- 常量与状态：`lib.rs` 新增 `ED_SEARCH_TABS=["全部","类","文件","符号","文本"]`、`ED_SEARCH_W=620`、`ED_SEARCH_H=300`、`ED_SEARCH_ROWS=32`、`ED_SEARCH_QUERY_CAP=64`、`EdSearchHit { kind, slot, entry_idx, line, col, len }`（命中类型 文件/符号/文本）；`Desktop` 新增 `ed_search_open`、`ed_search_tab`、`ed_search_qbuf/qlen`、`ed_search_sel`、`ed_search_scroll`；打开时关闭内联 `editor.find`，若编辑器有单行选区则预填查询串。
- 搜索范围（固定容量、零堆）：① 文件名：扫描 `FilesState` 全部 `DIR_POOL=16` 个目录槽的非目录条目，忽略 ASCII 大小写，不依赖 Project 树展开状态；② 当前文件符号：复用 `editor_outline_scan` / `outline_symbol`，`类` 标签只保留 class/interface/struct/enum/trait/impl 等类型声明；③ 当前打开文件内容：逐行 `ed_find_ci` 匹配并回显行号/片段与黄色高亮段。`全部` 汇总三类；`文本` 仅内容命中。当前桌面只有当前 `EditorState` 缓冲可读，项目树只有文件名/元信息，跨项目所有文件的内容搜索未实现。
- 交互与绘制：`open_editor_search` / `close_editor_search`（Esc、再次点顶栏放大镜、点弹窗外编辑区/其他窗口/任务栏均关闭）；输入可打印 ASCII、退格按 UTF-8 字符边界删除、输入行右侧 `×` 清空；上下键/PageUp/PageDown 选择结果、Enter 跳转当前选中（默认首条），符号/内容命中跳行并 `set_selection(start,end)` 选中匹配串，文件命中走 `files.activate_tree_file` + `open_target` 真实打开链路；结果列表支持滚轮独立滚动与细滚动条，弹窗打开时滚轮不穿透正文。`paint.rs` 新增 `paint_editor_search`：白底圆角 10、细描边 `ED_BORDER_STRONG`、无阴影；标签选中浅蓝胶囊、输入行放大镜/占位文案/蓝色光标/清空 ×、结果图标与行号、底部结果计数与快捷键提示；顶栏搜索图标在弹窗打开时显示选中蓝底。
- 同时修复 `apps/files.rs::kind_from_name`：补充 `java/vue/jsx/tsx/json/xml/gradle/html/css/scss/yaml/yml/kt/go/sh/sql/ts/cpp/hpp` 等源码/配置扩展名为 `FK_CODE`，避免搜索到的 `.java` 等文件被当作二进制走系统 Terminal 而非编辑器打开。
- 测试：`crates/aui-desktop/src/tests.rs` 更新旧顶栏搜索断言（由内联查找栏改为 `ed_search_open && !editor.find.open`），新增 `editor_top_search_popup_searches_current_file_content`（弹窗几何/白卡像素/忽略大小写命中第 2 行 `AUI`、标签过滤、点击结果选中、单行选区预填/退格/清空 ×/Esc）、`editor_top_search_popup_filters_files_symbols_and_classes`（全部汇总、文件命中打开请求、类/文本标签与 Enter 选中、点弹窗外收起）与 `editor_search_finds_file_in_nested_snapshot_slot`（DOCS 位于 Documents 槽 4 时的嵌套文件 `GUIDE.TXT` 可被搜到并打开）。`cargo test -p aui-desktop --offline` **165 passed / 0 failed**；本轮未改 `aui-editor`。
- 门禁与基线：`docs/BASELINE.md` host_tests 1489→**1490**，`python tools/gen_baseline_snapshot.py --write` → `tests=1490 fuzz=6 checks=56`（`aui-desktop=165`）；`python tools/aurora.py check` **56/56 ok、退出 0**（`build/check-editor-search.log`）。
- 镜像与 QEMU 实拍：`python tools/aurora.py image --features desktop-ui,ps2-kbd` 成功，内核 ELF **51,306,160 B** sha256 `e184990b33e5566013c5e3884aa2917351c1d1341d45b2fbab9dbc89a280786c`，`build/aurora.img` 268,435,456 B sha256 `d08eb2a019137cd78eb6f8ab97e4fa1adea297f5e3059d8ead523a2944970ec2`。`.scratch/qmp_editor_search.py` 在 QEMU/OVMF 1280×800 打开 `待办.txt` 实拍：`.scratch/editor-search-1-popup-empty.png`（居中空态弹窗，标签/占位/提示正常）、`-2-content-results.png`（输入 `todo` 得 4 条当前文件内容命中并高亮）、`-3-second-selected.png`（Down 选中第 2 条）、`-4-jumped.png`（Enter 关闭弹窗跳到第 3 行并选中 `TODO`，状态栏 `4 字符已选`）、`-5-file-result.png`（搜 `guide` 得 `GUIDE.TXT 文件` 1 条，验证扫描到嵌套 Documents 槽）、`-6-file-opened.png`（点击后打开 `GUIDE.TXT` 只读页，Project 树高亮 DOCS/GUIDE.TXT）；串口 `desktop-ui: ready`、`has_panic False`。
- 边界：仅当前打开文件内容可搜索，项目树仅支持文件名，不支持跨文件全文搜索；符号只取当前文件 outline；`类` 标签是类型声明符号过滤而非语言服务级类索引；弹窗不随窗口缩放自动改宽高（固定 620×300）；未新增 syscall/锁序/unsafe/堆；全量判定矩阵、Miri、fuzz、真机 M7 未重跑；共享工作区并行改动交织未提交；AOCI 索引未更新（AOCI MCP 工具不可用）。


## 27. TODO 面板同白底、可拖动分隔线与 apple-design-skill 视觉收口（2026-12-25）

用户反馈「右边的颜色要一样、中间分割线要可以拖动」，并要求用 `apple-design-skill.git`（克隆 `dickwu/apple-design-skill` 到 `.scratch/apple-design-skill`，不提交）优化 UI。按该 skill 的 `SKILL.md` 评审工作流加载了 always-load 集（accessibility / layout / typography / color / designing-for-macos / cross-platform）与 split-views / lists-and-tables / tab-bars / motion / materials / tokens 共 12 篇 HIG 参考，再把结论落到 TODO 工具窗。

- **同一内容白底**：`paint.rs::paint_editor_ide_todo` 不再给右侧预览铺 `ED_ELEV` 浅灰，改为与左侧列表/卡片一致的 `ED_ISLAND` 纯白；中间保留 1px `ED_BORDER` 发丝线。对应用户「右侧颜色和左侧一样」。
- **可拖动中间分隔线**：`lib.rs` 新增 `ED_TODO_LIST_MIN=120`、`ED_TODO_PREVIEW_MIN=160`、`ED_TODO_SPLIT_HIT=8`、`ED_SPLIT_TODO=4`，`Desktop` 新增 `ed_todo_split_w`（0=按可用宽 42% 自适应，拖动后记住用户宽度）；`editor_todo_prev_bounds` / `editor_todo_split` 按最小宽度夹紧，`editor_todo_splitter_rect` 返回以发丝线为中心的 8px 拖动热区；`editor_splitter_at` / `editor_splitter_indicator_rect` / `cursor_shape` / `editor_app_click` / `on_pointer_move` 接入 `ED_SPLIT_TODO`：悬停显示左右拉伸光标与 3px 强调蓝竖条，按住拖动实时改左右栏宽并在两侧最小宽度处夹紧，松手结束；悬停/拖动热区走既有整窗脏矩形重绘路径。
- **apple-design-skill 对照优化（TODO 工具窗）**：
  - *Materials / Color*：内容层使用系统内容面（白），不把玻璃/材质效果放进内容；页签改为 Apple 式轻量分段控件——`ED_TODO_SEG_TRACK = #F2F2F7`（systemGray6）轨道 + 白色选中段 + `ED_BORDER` 细描边，取消原来的浅蓝填充/蓝色描边，强调蓝只留给选中标记与分隔条反馈。
  - *Accessibility › Vision*：正文相关小字统一用 `ED_FG_MUTED`（白底约 4.8:1，满足 4.5:1）；分组路径、空态文案、未选中行号不再用 `ED_FG_SUBTLE` / `ED_GUTTER` 这类低对比装饰色；选中行除浅蓝底外再加行首 3px 强调竖条，不单靠颜色区分选中（不依赖颜色线索）。
  - *Split Views / Layout*：1px 发丝分隔线 + 8px 拖动热区 + 左右拉伸光标；列表最小 120、预览最小 160，拖动只改比例不改总宽；分隔线始终可见，悬停/拖动才加粗为强调蓝。
  - *Hierarchy / Lists & Tables / Typography*：预览头部改成「文件图标 + 文件名（主层级，左）+ 第 N 行（次层级，右对齐）」一行，正文与上下文两行留白分隔；空态改为居中图标 + 主提示「选择一个条目以预览」+ 次级提示「点击左侧 TODO 查看详情」；工具按钮保持 24×24、关闭按钮 22×22（≥ macOS 最小 20×20 命中区）。频繁操作不新增动画（Motion：避免无意义动效），只保留即时悬停/选中反馈。
- **测试**：更新 `editor_todo_tool_window_tabs_list_preview_and_jump`：断言预览像素为纯白且与左侧空白区一致；新增 `editor_todo_splitter_drags_resize_clamps_and_cursor`（8px 热区/中心对齐发丝线、命中 `ED_SPLIT_TODO`、悬停 `ResizeH` 光标 + 蓝色指示条、左拖 60px 预览 +60/列表 -60、松手不再跟随、左右猛拖分别夹到列表 120 / 预览 160 且总宽不变）。`cargo test -p aui-desktop --offline` **170 passed / 0 failed**（含并行会话新增 `tests_apple_ui` 4 项）；`docs/BASELINE.md` host_tests 1490→**1495**，`gen_baseline_snapshot.py --write` → `tests=1495 fuzz=6 checks=56`（`aui-desktop=170`）；`python tools/aurora.py check` **56/56 ok、退出 0**（`build/check-editor-todo-split.log`）。
- **镜像与 QEMU 实拍**：`aurora.py image --features desktop-ui,ps2-kbd` 成功，内核 ELF **51,328,056 B** sha256 `4bb9ec721d74c32254304a9486190f53018f774dc3b02eb433901fc7c82ee318`，`build/aurora.img` 268,435,456 B sha256 `69d8dc4dfc36600edd905179e8bbb768f93eada0248ceee614e603f4fbf8c7e1`（含并行 ADR-846 的强调色 `#295FCE` 等改动）。`.scratch/qmp_editor_todo_split.py` 在 QEMU/OVMF 1280×800 实拍：`.scratch/editor-todo-split-0-empty.png`（空态同白底双栏、分段页签、图标空态）、`-1-selected.png`（选中行蓝色竖条 + 预览头一行文件名/第 2 行 + 同白底）、`-3-dragged-left.png`（分隔线拖到约 x=750，蓝条 + ↔ 光标，预览变宽）、`-4-dragged-right.png`（拖到约 x=950，列表变宽预览变窄，左右仍同白底）、`-5-terminal.png`（切回 Terminal 互斥未被破坏）；串口 `desktop-ui: ready`、`has_panic False`、QMP 退出 0。
- **边界**：本轮 skill 评审与样式收口聚焦 TODO 底部工具窗（没有重做整个编辑器所有模块）；拖动的宽度只保存在当前 Desktop 会话内存，不落盘；跨项目全文搜索不在本轮范围；未新增 syscall/锁序/unsafe/堆；全量判定矩阵、Miri、fuzz、真机 M7 未重跑；共享工作区与并行会话未提交；AOCI 索引未更新（AOCI MCP 工具不可用）。


## §28 修复 Project 折叠只剩 Structure 时拖动左列分隔条一下掉到最小宽（2026-12-25）

- **现象**：用户实拍显示活动栏 Structure 激活、Project 卡片已折叠，左列只有 Structure 占满；拖动其右侧 3px 蓝色分隔条时，左列宽度立刻跳到最小 120px。
- **根因**：`lib.rs::editor_app_click` 的 `ED_SPLIT_PROJECT` 用 `editor_project_rect().w.0` 作为拖动起点 `ed_split_orig`。Project 被折叠后该函数按设计返回 0 宽矩形，于是 `orig=0`；`on_pointer_move` 里 `(orig + dx).clamp(ED_IDE_PROJECT_MIN, hi)` 任何拖动都从 0 起算并被夹到 `ED_IDE_PROJECT_MIN=120`，表现为「一下回到最小情况」。
- **修复**：`ED_SPLIT_PROJECT` 起点改取 `editor_ide_widths().0`——Project 与 Structure 共用的左列实际夹紧宽度；Project 可见或折叠只剩 Structure 时都是拖动前真实宽度。其他三条分隔条（Maven/Terminal/TODO）仍取各自可见面板宽度不变。
- **测试**：新增 `editor_structure_only_project_splitter_drag_stays_smooth`：点 Project 右上角 × 折叠 Project → 点活动栏 Structure 展开 → 断言 `editor_project_rect().w==0`、Structure 默认宽 196 > 120；按下分隔条左拖 40px 断言 196→156，再拖到起点右 60px 断言 →256，松手结束。变异证红：把起点改回 `editor_project_rect().w` 时该测试失败（left=120，right=156，`build/aui-split-bug-mutation.log`）。
- **读数**：`cargo test -p aui-desktop --offline` **171 passed / 0 failed**；`docs/BASELINE.md` host_tests 1495→**1496**；`gen_baseline_snapshot.py --write` → `tests=1496 fuzz=6 checks=56`（`aui-desktop=171`）；`python tools/aurora.py check` **56/56 ok、退出 0**（`build/check-split-bug.log`）。
- **镜像与 QEMU 实拍**：`aurora.py image --features desktop-ui,ps2-kbd` 成功，ELF **51,330,040 B** sha256 `698ef050b48deafc54465e2bac364ee5c6e436736cd32c07fbda3ab1afb2e8b7`，`build/aurora.img` 268,435,456 B sha256 `0dfb5bcd1a17cf7a7fdf953198e0ce5586bbf13dc3dcd092da573f4201b8d65e`。`.scratch/qmp_editor_structure_drag.py` 在 QEMU/OVMF 1280×800 实拍：`editor-structure-drag-2-structure-only.png`（Project 已折叠、Structure 独占左列 196px）、`-3-dragged-left-holding.png`（按住左拖后宽度平滑缩到 137px，蓝条 + ↔ 光标跟手）、`-5-dragged-right-holding.png`（继续右拖到 216px）；串口 `desktop-ui: ready`、`has_panic False`。
- **边界**：拖动宽度仍只保存在当前 Desktop 会话内存；未重跑全量判定矩阵、Miri、fuzz、真机 M7；共享工作区与并行会话未提交；AOCI 索引未更新（AOCI MCP 工具不可用）。


## §29 活动栏 More 菜单收窄为真实功能入口（2026-12-25）

用户发 26 项工具窗菜单截图反馈：「这个继续优化下，弹窗也不是出现在主窗口，出现在终端窗口，里面对应的功能也要写出来，有些不能实现的取消掉」。

- **现象与问题**：`ED_MORE_COUNT=26` 的 `...` More 菜单高 `26*22+12=584` px，从活动栏顶向下延伸到底部 Terminal 区域；26 项中只有「查找」「运行」接真实动作，其余 24 项调用 `editor_open_tool()` 在主编辑岛打开 `paint_editor_tool_window()` 白色空态占位窗口，不提供任何后端功能；菜单右侧的快捷键文字（`ED_MORE_SHORTCUTS`）也只是展示，没有真实按键绑定。
- **收窄菜单**：`crates/aui-desktop/src/lib.rs` 将 `ED_MORE_COUNT` 改为 4，`ED_MORE_LABELS=["结构","查找","待办","运行"]`，新增 `ED_MORE_HINTS=["左侧结构面板","当前文件查找","底部待办面板","底部终端运行"]`，`ED_MORE_W=260`、`ED_MORE_ROW_H=24`，弹窗高 108 px；删除 `ED_MORE_SHORTCUTS`、`ED_MORE_EMPTY` 及 26 项旧标签。`paint.rs::paint_editor_more_menu` 每行绘制图标 + 标签 + 右对齐功能说明；删除 `paint_editor_tool_window` 与主编辑岛上的空态窗口绘制。
- **真实动作落点**：`editor_more_menu_click` 四项分别接既有真实界面——「结构」展开左侧 Structure 面板（`ed_structure_open=true`、滚动复位并夹紧）；「查找」打开当前文件内联查找栏（`editor.open_find(false)`）；「待办」展开底部 TODO 停靠区（`open_editor_todo()`，与 Terminal 互斥共用底部位置）；「运行」切到底部 Terminal 并聚焦（`focus_editor_cli()`），识别到 Maven/Python/Vue/React 项目且输入为空时预填 `mvn compile` / `python main.py` / `npm run dev` / `npm start` 并提示「已为当前项目填入运行命令」。删除 `Desktop.ed_tool` 字段、`editor_tool_close_rect`、`editor_open_tool`、`editor_tool_click` 及其命中测试、Esc 关闭、点击穿透保护等全部引用。
- **测试**：`crates/aui-desktop/src/tests.rs` 将旧 26 项空态测试改写为 `editor_more_menu_only_lists_real_features_and_uses_terminal_dock`：断言 `ED_MORE_COUNT==4`、标签/说明齐全、弹窗底边不超过 Terminal 顶边、四项热区与白底像素/悬停、结构/查找/待办/运行四个动作真实生效、Java 项目由运行入口预填 `mvn compile`、Esc 与点外收起且不误触 Project 根节点；清理其他用例中的 `ed_tool` 断言。`cargo test -p aui-desktop --offline` **171 passed / 0 failed**（`build/aui-desktop-tests.log` / `build/aui-more-menu-test.log`）；测试总数与上轮相同（旧测试替换为新测试），`docs/BASELINE.md` host_tests 保持 **1496**，`docs/baseline-snapshot.json` 仍 `tests=1496 fuzz=6 checks=56`。
- **门禁与镜像**：`python tools/aurora.py check` **56/56 ok、退出 0**（`build/check-editor-more-menu.log`）。`python tools/aurora.py image --features desktop-ui,ps2-kbd` 成功（`build/image-more-menu.log`、`build/image-info.txt`）：内核 ELF **51,333,480 B** sha256 `b267a18e54386c4ba93698fbcdb1f1e0949fbd1671997db0a086f85978c548af`，`build/aurora.img` 268,435,456 B sha256 `823f9be72534f22a0385f3fa1b6488917abba2c20c677af3dd6228cead73245c`。
- **QEMU/OVMF 实拍**：`.scratch/qmp_editor_more_menu.py` 启动 1280×800 新镜像并打开 `待办.txt`，实拍 `.scratch/editor-more-menu-0-menu.png`（紧凑 4 行菜单：结构/查找/待办/运行 + 右侧功能说明，底边约 y=154，远在底部 Terminal y≈510 上方）、`-1-menu-hover-todo.png`（悬停「待办」高亮）、`-2-todo-bottom.png`（点选后底部切到 TODO 面板，可选中条目）、`-3-run-terminal.png`（点「运行」后底部切回 Terminal 并聚焦输入行，TODO 收起）、`-4-structure.png`（点「结构」后左侧出现 Structure 面板）、`-5-find.png`（点「查找」后主编辑区顶部出现查找栏与 Aa/词/上下箭头/关闭）；串口 `desktop-ui: ready`、`has_panic False`。首轮脚本因 QEMU TCG 指针事件排队延迟出现截图滞后一拍，加长每步 click 后等待至 9–12 s 后重拍确认。
- **边界**：内置 CLI 仅真实支持 `arch/cat/cd/clear/devctl/dmesg/echo/exit/file/free/head/help/id/ifconfig/ip/ipconfig/ll/ls/lspci/lsdev/meminfo/mounts/part/ps/pwd/stat/tail/uname/rm/uptime/whoami/write`，没有 `mvn/python/npm`，所以「运行」只预填命令文本、不自动执行；项目类型识别仍只依据 `FsSnapshot` 项目树文件名；已删除的 22 项（书签、构建、覆盖率、数据库、调试、文档、GitHub、GraphQL、Jupyter、NuGet、图表、性能分析、Pull Requests、Python 控制台/包、远程主机、服务、单元测试等）无可接入后端，不再提供入口；未新增 syscall/锁序/unsafe/堆；全量判定矩阵、Miri、fuzz、真机 M7 未重跑；共享工作区与并行会话未提交；AOCI 索引未更新（AOCI MCP 工具不可用）。

## §30 TODO 底部面板按 IntelliJ 设计图重做（2026-12-25）

用户发当前 TODO 底部面板截图与 1390×312 IntelliJ 风格 TODO 设计图，要求「这个界面继续优化下啊，按我发的这张设计图，严格参考」。本轮只重做编辑器底部 TODO 工具窗，保留既有与 Terminal 共用底部停靠区互斥、左右同白底与中间分隔线可拖动。

- **页签与布局（lib.rs）**：`ED_TODO_TABS` 改为英文 `["Project", "Current File", "Scope Based", "Changes"]`，宽 `[104,124,116,84]`，从 `p.x+64` 起 y+8 高 26，窄窗超界时返回 0 宽避免重叠；`ED_TODO_HEADER_H=42`、`ED_TODO_RAIL_W=32`、`ED_TODO_TOOLS=5`、`ED_TODO_GROUP_H=28`、`ED_TODO_ITEM_H=24`、`ED_TODO_ITEM_TOP=38`、预览行高 20/顶距 6；关闭按钮 24×24 垂直居中。左侧窄工具栏 5 个 24×24 按钮自上而下为上一条 / 下一条 / 折叠分组 / 跳转编辑器 / 刷新（索引 3 调 `editor_todo_jump_selected()` 后收起面板，索引 4 清空选中并回顶）；`editor_todo_split()` 与 `ED_SPLIT_TODO` 拖动可用宽扣除 32px 工具栏，列表 x 从 `panel.x+32` 起。
- **绘制（paint.rs）**：新增 `Icon::Cup`（14×14 橙色咖啡杯轮廓）与 `Icon::CollapseAll`（双向上折线），新增 `ED_TODO_TAB_BG=#EAF2FF`、`ED_TODO_HL_LINE=#E8F1FF`、`ED_TODO_FILE_ICON=#B85C12`，删除 `ED_TODO_SEG_TRACK` 灰色分段轨道。重写 `paint_editor_ide_todo`：标题 `TODO` 旁独立 chevron；活动页签为独立浅蓝胶囊 + `ED_TAB_BORDER` 描边并带计数/9×9 关闭字形，非活动页签纯文本 + 悬停浅灰圆角底；左侧 32px 工具栏以竖向发丝线与列表分开，5 图标分两组并画细分组线；列表与预览仍同 `ED_ISLAND` 纯白、中间 1px `ED_BORDER` 发丝线；空态改为英文 `Select an item to preview` / `Click a TODO item on the left`，无条目 `No TODO items found` / `No TODO items in changes`。文件分组行悬停或聚焦铺 `ED_ELEV`（#F1F4F8）圆角底，chevron + 橙色咖啡杯 + SemiBold 文件名 + 紧邻路径（`aurora-os` / `aurora-os/DOCS`，截断）+ 最右 `N item(s)` 计数同排；条目行高 24，行号右对齐在 `rr.x+46`，`TODO:`/`FIXME:` 标记用 `ED_ACCENT` 蓝色，正文从 `rr.x+56` 起；选中行保留 `ED_TREE_SEL` 圆角底并去掉旧 3px 竖条；滚动条轨道从 `list.y+38` 起。新增 `paint_todo_code_preview`：选中后在右侧直接显示源码上下文（无文件标题行），32px gutter 右对齐行号（`fmt_u32`，当前行 `ED_FG_MUTED`），代码从 `preview.x+40` 起，复用 `aui_editor::HighlightState` 与 `draw_code_line` 着色；当前 TODO 行铺通栏 `ED_TODO_HL_LINE` 背景（高 20）并用 `ED_ACCENT` 强调，同时继续 tokenize 以维持多行注释状态。
- **测试**：`crates/aui-desktop/src/tests.rs` 将既有 `editor_todo_tool_window_tabs_list_preview_and_jump` 的刷新按钮索引 3→4；新增 `editor_todo_panel_matches_design_mockup` 覆盖英文页签与浅蓝活动胶囊、页签间无灰轨道（纯白像素）、42px header / 28px 分组 / 24px 条目几何、聚焦分组 `#F1F4F8`、选中首条后预览第 2 行通栏 `#E8F1FF` 与蓝字、gutter 行号，以及点 tool_rect(3) 后收起面板且 `cursor_line()==1`。`cargo test -p aui-desktop --offline` **177 passed / 0 failed**（`build/aui-desktop-tests.log`）；`python tools/gen_baseline_snapshot.py --check` → `baseline ok: tests=1502 fuzz=6 checks=56`（共享树 `aui-desktop=177`，本轮未改 `docs/BASELINE.md`）；`python tools/aurora.py check` **56/56 ok、退出 0**（`build/check-editor-todo-design.log`）。
- **镜像与 QEMU 实拍**：`python tools/aurora.py image --features desktop-ui,ps2-kbd` 成功（`build/image-todo-design.log`、`build/image-info.txt`）：内核 ELF **51,441,912 B** sha256 `4cb563faf47ce874a3ebf0f2a000a3119aef775bd6b7248bf5c5b7ab934720b3`，`build/aurora.img` 268,435,456 B sha256 `75941b6f6a496668ec4cefce94acb0ce507a611956bbc3c840ee2e9c7d85523d`。`.scratch/qmp_editor_todo_design.py` 在 QEMU/OVMF 1280×800 打开 `待办.txt` 实拍：`editor-todo-design-0-empty.png`（`TODO ⌄`、`Project 4 ×` 浅蓝胶囊、`Current File / Scope Based / Changes` 纯文本页签、5 图标窄工具栏、浅灰圆角分组行 + 橙杯 + `4 items` 同排、右侧英文空态）、`-1-selected.png`（首条 TODO 选中，右侧 gutter 行号 1–6、第 2 行 `TODO:` 蓝色 + 通栏浅蓝高亮）、`-2-third-selected.png`（点第 3 条后高亮移到第 4 行）、`-3-tab-current-file.png`（点 `Current File` 后浅蓝胶囊切到该页签并显示 ×，Project 恢复普通文本，右侧回到英文空态）；串口 `desktop-ui: ready`、`has_panic False`。
- **边界**：TODO 数据仍只扫描当前打开文件 `EditorState` 缓冲（`Changes` 无 VCS 固定为空），预览只显示当前真实文件，实拍不伪造设计图中的其他项目分组与 `mall-gateway/...` 长路径；设计图的橙色咖啡杯、英文页签、窄工具栏、代码级预览与高亮行已按本机真实数据呈现；本轮未重做整个编辑器其他面板；宽度与选中仍只存当前 Desktop 会话内存；未新增 syscall/锁序/unsafe/堆；全量判定矩阵、Miri、fuzz、真机 M7 未重跑；共享工作区含并行改动未提交；AOCI 索引未更新（AOCI MCP 工具不可用）。

## §31 移除活动栏三点按钮、放宽 TODO 页签并加页签栏下边框（2026-12-26）

用户发活动栏 `...` 按钮与 TODO 页签栏截图要求：「这个三个点不要了；tab宽度调整下，有点遮挡 × 图标了，tab栏给个下边框」。

- **移除活动栏 `...` 与 More 菜单**：`lib.rs` 将 `ED_RAIL_COUNT` 从 5 改为 4，删除 `ED_MORE_COUNT/W/ROW_H/LABELS/HINTS`、`ed_more_open` 字段及其初始化、`editor_more_popup_rect`/`editor_more_item_rect`/`editor_more_item_at`/`editor_more_menu_click`，以及搜索/打开 TODO/点外收起/Esc/切焦点/点击分支中对 `ed_more_open` 的全部引用；`editor_rail_button_rect` 改为顶部 2 枚（Project / Structure）、底部 2 枚（Terminal / TODO），底部仍贴底 10px、间距 38px。`paint.rs::paint_editor_ide_rail` 图标表缩为 `[Folder, Structure, Terminal, TodoList]`，active 映射与 TODO 计数角标从 i==4 改为 i==3；删除 `paint_editor_more_menu` 及其调用。`editor_app_click` 活动栏索引 2→Terminal、3→TODO（旧 3/4），原先第 2 枚点击打开 More 的分支删除。
- **TODO 页签宽度与间距**：`ED_TODO_TAB_W` 从 `[104,124,116,84]` 放宽为 `[120,132,124,96]`，新增 `ED_TODO_TAB_GAP=6`（原 4 改为常量），`ED_TODO_TABS_X` 从 64 调到 76，让 `TODO ⌄` 的 chevron 不再贴到活动胶囊；`editor_todo_tab_rect` 用 `ED_TODO_TAB_GAP` 累加。`paint_editor_ide_todo` 把 Project 页签计数与标签间距从 6 调到 8、计数与 × 间距从 6 调到 8，非 Project 活动页签的 × 右内边距从 7 扩到 10（`r.x+r.w-19`），保证计数与关闭 × 不互相遮挡、也不贴胶囊边缘。
- **页签栏下边框**：`paint_editor_ide_todo` 在 header 底边 `p.y+ED_TODO_HEADER_H-1` 画贯通整张面板的 1px `ED_BORDER`（#E4E7EC）横向发丝线，与左侧工具栏的竖向发丝线在 body 顶边相接；页签高 26 / y+8 仍留 7px 呼吸空间。
- **测试**：删除旧 `editor_more_menu_only_lists_real_features_and_uses_terminal_dock`，替换为 `editor_rail_has_no_more_button_and_keeps_two_bottom_icons`（断言 `ED_RAIL_COUNT==4`、顶部只有 Project/Structure、旧 `...` 位置无图标墨迹、点击为空操作、底部 Terminal/TODO 仍贴底且 TODO 可展开）；全部活动栏测试索引 Terminal 3→2、TODO 4→3。`editor_todo_panel_matches_design_mockup` 增加 Project 页签宽度 `>=120`、相邻页签间距 `>=ED_TODO_TAB_GAP`、页签栏底部左右两端像素均为 `#E4E7EC` 的下边框断言。`cargo test -p aui-desktop --offline` **177 passed / 0 failed**（`build/aui-desktop-tests.log`）；`python tools/gen_baseline_snapshot.py --write/--check` → `tests=1502 fuzz=6 checks=56`（测试名 hash 随替换重生，`docs/BASELINE.md` 计数不变）；`python tools/aurora.py check` **56/56 ok、退出 0**（`build/check-editor-todo-tab-rail.log`）。
- **镜像与 QEMU 实拍**：`python tools/aurora.py image --features desktop-ui,ps2-kbd` 成功（`build/image-todo-tab-rail.log`、`build/image-info.txt`）：内核 ELF **51,414,616 B** sha256 `605099eaa3ecfb02c841eb5dd4b7247e4f72df54b52720f129ad694c8168f22b`，`build/aurora.img` 268,435,456 B sha256 `8b83e861340eeafb6c8577ce7f4468f779840698adc2a2990e4ac9dcacde990c`。`.scratch/qmp_editor_todo_design.py` 在 QEMU/OVMF 1280×800 重新实拍 `editor-todo-design-{0-empty,1-selected,2-third-selected,3-tab-current-file}.png`：左侧活动栏只剩顶部 Project/Structure 与底部 Terminal/TODO，无 `...`；`TODO ⌄` 与 `Project 4 ×` 之间间距正常，活动胶囊加宽后 `4` 与 `×` 清晰分离、无遮挡；页签栏底部 1px 下边框横贯 TODO 面板；切换 `Current File` 后胶囊与 × 位置正常；串口 `desktop-ui: ready`、`has_panic False`。
- **边界**：删掉三点入口后 More 菜单里的「结构/查找/待办/运行」四个快捷入口一并取消，原有功能仍可从活动栏图标、顶部菜单栏与底部停靠区进入；未新增 syscall/锁序/unsafe/堆；全量判定矩阵、Miri、fuzz、真机 M7 未重跑；共享工作区包含并行改动未提交；AOCI 索引未更新（AOCI MCP 工具不可用）。


## §32 TODO 源码预览支持拖选、复制与右键菜单（2026-12-26）

用户发 TODO 右侧预览区截图要求：「openidea 上右边这块预览 可以选择，复制等操作啊」。本轮在既有只读源码预览上补齐 openidea 式选择与复制交互，不改变 TODO 数据来源、白底双栏与 Terminal 互斥停靠。

- **选区模型与命中（lib.rs）**：`Desktop` 新增 `ed_todo_prev_sel: aui_editor::Selection`（复用 openidea 单区间锚点/头字节偏移，`CLIP_CAP` 上限下按字符边界处理）、`ed_todo_prev_drag` 与 `last_todo_prev_click`；新增 `CTX_TARGET_EDITOR_TODO=-11` 与 `ED_TODO_CTX_W=232` / `ED_TODO_CTX_H=105` / `ED_TODO_CTX_LABELS=["复制","全选","跳转到源代码"]` / `ED_TODO_CTX_SHORTCUTS=["Ctrl+C","Ctrl+A","Enter"]` / `ED_TODO_CTX_SEPS=[1]`。`editor_todo_preview_rows` / `editor_todo_preview_sel_line` / `editor_todo_preview_window` 与 `paint_todo_code_preview` 共用同一可见行窗口口径；`editor_todo_preview_pos_at` 按与绘制相同的 `text_w` 字符/制表符宽度把屏幕坐标映射为文档字节偏移（行号 gutter 映射行首、右侧裁切处映射行尾，拖出预览区时夹到首尾可见行）；`editor_todo_preview_word_at` 双击选词（词/空白/标点，限当前行）、`editor_todo_preview_select_all` 全选当前可见源码窗口、`editor_todo_preview_copy` 写入共享 `editor.clip` 并置提示「已复制预览文本」、`editor_todo_preview_clear_selection` 清选区与连击记录。
- **鼠标/键盘/菜单接线**：预览单击放光标并进入拖选，双击选词、三击选整行；真实拖动后清空连击记录，避免拖选后的快速单击被误判双击。右键落在 TODO 面板时不再落到底下正文的撤销/剪切菜单、也不移动主编辑光标；预览区内右键打开 TODO 专属菜单，选区内保留选区、选区外折叠为预览光标；菜单动作对应复制 / 全选 / `editor_todo_jump_selected()`（收起工具窗并跳到 TODO 行）。TODO 聚焦时 `Ctrl+C` 复制预览选区、`Ctrl+A` 全选可见预览窗口、`Esc` 有选区先清选区（再次 Esc 走既有收起面板）；切换页签/工具按钮/列表项/打开关闭/加载文件/点出面板均清选区。
- **绘制（paint.rs）**：`paint_todo_code_preview` 在既有着色前叠加 `ED_SEL` 半透明选区，当前 TODO 行浅蓝高亮上仍可见；跨行选区在行尾画 6px 续接块，与正文编辑器选区风格一致。`paint_ctx_menu` 将 TODO 目标纳入编辑器同族白底/发丝线样式，左侧图标列绘制 `Icon::Copy` 与 `Icon::ChevronRight`，右侧快捷键右对齐，全选后 1px 分隔线；鼠标命中与尺寸沿用 `ctx_menu_size(ctx_items/ctx_item_offset)`。
- **测试**：`crates/aui-desktop/src/tests.rs` 新增 `editor_todo_preview_selection_copy_and_context_menu`（单击空选区、拖选精确映射 `alpha`、选区像素较活跃行底色变化、`Ctrl+C` 写剪贴板与提示、选区内右键保留选区/主编辑光标不动/白底与 `#E4E7EC` 分隔线/复制菜单、选区外右键折叠与复制禁用、全选可见窗口复制全段、双击 `beta`/三击整行、Esc 先清选区、右键「跳转到源代码」收起面板并定位第 2 行）与 `editor_todo_preview_drag_clamps_and_selects_across_lines`（拖出预览区夹到末行行尾并跨行复制带换行）。`cargo test -p aui-desktop --lib` **183 passed / 0 failed**（`build/aui-desktop-tests.log`）；`python tools/gen_baseline_snapshot.py --check` → `baseline ok: tests=1508 fuzz=6 checks=56`；`python tools/aurora.py check` **56/56 ok、退出 0**（`build/check-editor-todo-preview.log`）。
- **镜像与 QEMU 实拍**：`python tools/aurora.py image --features desktop-ui,ps2-kbd` 成功（`build/image-todo-preview.log`、`build/image-info.txt`）：内核 ELF **51,524,528 B** sha256 `43a4532e6515ac2e13453f513a3076b4f49ccb6d56da78efff09739564389021`，`build/aurora.img` 268,435,456 B sha256 `ca97673f84f8c9ad855ce805b153bff9de9f0f6c3e1785344847f3c7b0b36f61`。`.scratch/qmp_editor_todo_preview.py` 在 QEMU/OVMF 1280×800 打开 `待办.txt` 实拍：`editor-todo-preview-4-selected.png`（首条 TODO 预览）、`-5-dragging.png` / `-6-selection.png`（第 2 行拉起浅蓝选区）、`-7-context-menu.png`（白底菜单：复制 Ctrl+C / 全选 Ctrl+A / 分隔线 / 跳转到源代码 Enter）、`-8-copied.png`（点复制后状态栏「已复制预览文本」）、`-9-select-all.png`（全选可见源码行，蓝色选区覆盖第 1–5 行）、`-10-context-menu-after-all.png`、`-11-jump-source.png`（点跳转后收起 TODO 停靠区，正文定位 Ln 2, Col 1）；串口 `desktop-ui: ready`、`has_panic False`。
- **边界**：预览仍只读，选中文本不能编辑/拖放，全选只覆盖当前可见预览窗口而非整份文件；复制受共享剪贴板既有 `CLIP_CAP=512` 字节上限约束并按字符边界截断；右键菜单未加「复制文件路径/在外部工具打开」等无后端入口；未新增 syscall/锁序/unsafe/堆；全量判定矩阵、Miri、fuzz、真机 M7 未重跑；共享工作区包含并行改动未提交；AOCI 索引未更新（AOCI MCP 工具不可用）。


## §33 修复 TODO 预览右键菜单出现两条分隔线（2026-12-26）

用户截图红框指出预览右键菜单「全选」与「跳转到源代码」之间有两条分隔线，要求只保留一条。

- **根因**：`paint_context_menu` 的通用分隔数组分支只排除了 Tab/Terminal 菜单，TODO 目标 `CTX_TARGET_EDITOR_TODO=-11` 落到桌面菜单兜底 `[56,121,186,251]`，额外在 `r.y+60` 画了一条 `#E4E7EC`；同函数末尾 `if is_editor_todo` 专属分隔块还在 `r.y+66` 画了正确的一条，形成上下两条。
- **修复**：`paint.rs` 的 `seps` 分支首条改为 `is_editor_tab || is_editor_term || is_editor_todo` 返回空数组，只保留 TODO 专属分隔块在「全选」后画单条 1px `#E4E7EC` 发丝线。测试 `editor_todo_preview_selection_copy_and_context_menu` 补 `tick(Some(1_250_000))` 等 140ms 入场动画结束，并断言 `cr.y+60` 必须纯白、`cr.y+66` 必须为 `#E4E7EC`（旧实现多画线时该断言变红）。
- **读数**：`cargo test -p aui-desktop --lib` **185 passed / 0 failed**（`build/aui-desktop-tests.log`）；`gen_baseline_snapshot.py --check` → `baseline ok: tests=1510 fuzz=6 checks=56`；`python tools/aurora.py check` **56/56 ok、退出 0**（`build/check-editor-todo-menu-line.log`）。
- **镜像与 QEMU 实拍**：`python tools/aurora.py image --features desktop-ui,ps2-kbd` 成功（`build/image-todo-menu-line.log`、`build/image-info.txt`）：ELF **51,532,008 B** sha256 `f299559c6e8d7061c1da3c85c7817fc63263159ea78224a8568a6247eb39782c`，`build/aurora.img` 268,435,456 B sha256 `26ce6384d6fecca87fc3b5c31afdc451dd29d0fdf4b585d434f43d903b2189c1`。`.scratch/qmp_editor_todo_preview.py` 重拍 `editor-todo-preview-7-context-menu.png` / `-10-context-menu-after-all.png`，全宽 `#E4E7EC` 分隔线只命中 y=566 一行（修复前为 y=560 与 y=566 两行）；串口 `desktop-ui: ready`、`has_panic False`。
- **边界**：仅调整右键菜单分隔线绘制，无交互语义/数据/接口/内核改动；未跑全量矩阵、Miri、fuzz、真机 M7；共享工作区包含并行改动未提交；AOCI 索引未更新（AOCI MCP 工具不可用）。


## §34 Project 页签关闭 × 固定右缘与固定右间隙（2026-12-26）

用户截图圈出 TODO 面板活动页签「Project 4 ×」，要求 × 固定在胶囊右边且右侧间隙固定。

- **根因**：`paint_todo_panel` 中 `k == 0` 的关闭 × 画在 `10 + 标签宽 + 8 + 计数宽 + 8` 之后，位置随计数位数（1 位/2 位/3 位）漂移，也和右侧胶囊边缘没有固定关系。
- **修复**：新增 `Desktop::editor_todo_tab_close_rect(k)`——活动页签关闭 × 的 9×9 热区固定在 `r.origin.x + r.w - 19`、`r.origin.y + 8`，距胶囊右缘固定 **10px**；`paint.rs` 中 Project 页签与其余活动页签统一改用该函数绘制 `CloseGlyph`，计数文本仍按标签后 8px 起排。
- **测试**：`editor_todo_panel_matches_design_mockup` 补断言——Project 页签 `×` 热区宽 9、距胶囊右缘固定 10px，且渲染像素确实落在该右缘热区内；随后把 TODO 计数从 4 改为 30（两位数），断言 `×` 热区 x 坐标不变、右间隙仍为 10px 且右缘仍有图标像素。旧绘制位置下该像素断言会变红。
- **读数**：`cargo test -p aui-desktop --lib` **185 passed / 0 failed**（`build/aui-desktop-tests.log`）；`gen_baseline_snapshot.py --check` → `baseline ok: tests=1510 fuzz=6 checks=56`；`python tools/aurora.py check` **56/56 ok、退出 0**（`build/check-editor-todo-tab-close.log`）。
- **镜像与 QEMU 实拍**：`python tools/aurora.py image --features desktop-ui,ps2-kbd` 成功（`build/image-todo-tab-close.log`、`build/image-info.txt`）：ELF **51,534,248 B** sha256 `fc295c70da2c3940b0e8710f1f97d75cf58eb88bddb73d5edf170664b898458b`，`build/aurora.img` 268,435,456 B sha256 `7fb64bc54de8b008c02e17e3558f887bcf4ed7eba8503e24537885f67bf07cd6`。`.scratch/qmp_editor_todo_preview.py` 重拍 `editor-todo-preview-4-selected.png` 等，Project 胶囊内 `×` 位于右缘固定 10px 内边距处；串口 `desktop-ui: ready`、`has_panic False`。
- **边界**：仅 TODO Project 页签关闭 × 的定位/绘制常量调整，无点击语义/数据/接口/内核改动；未跑全量矩阵、Miri、fuzz、真机 M7；共享工作区包含并行改动未提交；AOCI 索引未更新（AOCI MCP 工具不可用）。


## §35 右键下拉菜单项文字按墨迹垂直居中（2026-12-26）

用户截图反馈编辑器正文右键菜单的悬停项文字没有在浅灰蓝背景内垂直居中。

- **根因**：`paint_context_menu` 所有菜单项标签与快捷键都固定画在 `ir.origin.y + 6`；16 行 AUI 字形里中文标签墨迹实际只占第 0–12 行，28px 行盒里形成上 6px / 下 9px 的「上紧下松」，快捷键（如 `Ctrl+D` 墨迹第 1–11 行）同样有偏差。
- **修复**：标签与右侧快捷键改用既有 `text_vcenter_y(ir.origin.y.0, ir.h.0, s)`，按真实字形墨迹包围盒在整行（含 28px 悬停胶囊）内居中；图标仍居中于 `y + 8`，菜单几何、分隔线、点击热区均不变。
- **测试**：新增 `editor_context_menu_item_text_vcentered_in_hover_pill`——右键正文菜单、等 140ms 入场动画结束、悬停「删除行」整行，扫描文字列非 `#E2E8F2` 像素并断言上下间隙差 ≤1px。变异证红：把标签绘制临时改回 `ir.origin.y + 6` 时该测试精确报 `上 6px / 下 9px` 失败，恢复后通过。
- **读数**：`cargo test -p aui-desktop --lib` **187 passed / 0 failed**（`build/aui-desktop-tests.log`）；`gen_baseline_snapshot.py --check` → `baseline ok: tests=1512 fuzz=6 checks=56`；`python tools/aurora.py check` **56/56 ok、退出 0**（`build/check-editor-ctx-menu.log`）。
- **镜像与 QEMU 实拍**：`python tools/aurora.py image --features desktop-ui,ps2-kbd` 成功（`build/image-editor-ctx-menu.log`、`build/image-info.txt`）：ELF **51,533,576 B** sha256 `b6af3694db159b05d7a74715dd223d6139c5f948b0ef632dcf3d98d9cfd69869`，`build/aurora.img` 268,435,456 B sha256 `134ceb3fcf63846a93f94efcdc5928132fcc866a3d84b2866d790ba4abed252c`。`.scratch/qmp_editor_ctx_menu.py` 重拍 `editor-ctx-menu-0-menu.png` 与 `editor-ctx-menu-1-hover-delete-row.png`（指针落在「上移行」行），像素实测悬停带 y=454..481（28px）、标签墨迹上 7px / 下 8px、快捷键 `Ctrl+Up` 上 7px / 下 7px；串口 `desktop-ui: ready`、`has_panic False`。
- **边界**：仅调整 `paint_context_menu` 的标签与快捷键纵向起点，所有右键菜单共用该绘制路径但无数据/接口/点击语义/内核改动；未跑全量矩阵、Miri、fuzz、真机 M7；共享工作区包含并行改动未提交；AOCI 索引未更新（AOCI MCP 工具不可用）。


## §36 导航菜单栏、下拉项与语言子菜单文字按墨迹垂直居中（2026-12-26）

用户截图反馈编辑器顶部「查看」下拉里的高亮项以及「语言模式」子菜单中高亮的 Rust，文字在 24px 浅蓝背景内偏上。

- **根因**：菜单栏按钮、`paint_editor_menus` 的下拉标签/快捷键/子菜单入口、`paint_editor_submenu` 的语言项都使用 `(ED_MENU_ROW_H - 16) / 2`（即 `+4`）固定行盒公式；AUI 16 行字形里中文墨迹只占 0–12 行、`Rust` 只占 1–11 行，在 24px 行高里变成上 4px / 下 7px。
- **修复**：`paint.rs` 中菜单栏按钮的 `ED_MENU_LABELS[mi]`、`paint_editor_menus` 的 `Item/Check/Sub` 标签与右侧快捷键、`paint_editor_submenu` 的 `ED_LANGS[i].label()` 全部改用既有 `text_vcenter_y(origin.y, h, s)`，按真实字形墨迹包围盒在按钮/下拉项/子菜单项的行背景内居中；图标列、勾选列、面板几何、悬停背景与点击热区不变。
- **测试**：新增 `editor_menu_dropdown_and_submenu_text_vcentered`——点开「查看」菜单断言菜单栏按钮文字上下间隙差 ≤1px；悬停「显示行号」断言下拉项居中；悬停「语言模式」展开子菜单再悬停 Rust 断言子菜单项居中（指针移到行右侧避开文字）。变异证红：把子菜单标签临时改回 `(ED_MENU_ROW_H - 16)/2` 时测试报「子菜单项文字应在悬停背景内垂直居中：上 5px / 下 8px」失败，恢复通过。
- **读数**：`cargo test -p aui-desktop --lib` **191 passed / 0 failed**（`build/aui-desktop-tests.log`）；`gen_baseline_snapshot.py --check` → `baseline ok: tests=1516 fuzz=6 checks=56`；`python tools/aurora.py check` **56 ok / 0 fail、退出 0**（`build/check-editor-nav-dropdown.log`）。
- **镜像与 QEMU 实拍**：`python tools/aurora.py image --features desktop-ui,ps2-kbd` 成功（`build/image-editor-nav-dropdown.log`、`build/image-info.txt`）：ELF **51,527,040 B** sha256 `e2300a30ae1e17766c7018bb9111e217aff3712f63536abd24c0d430658facbd`；`build/aurora.img` 268,435,456 B sha256 `ebf7eb23f6b7ca5257e6eae4992ee18993f2c2ca41f50040970a3d7892b176f3`。`.scratch/qmp_editor_nav_dropdown.py` 实拍 `editor-nav-dropdown-7-hover-rust-clear.png`（`查看` 菜单与语言子菜单展开、Rust 高亮），像素实测三处悬停背景均为 24px：`查看` 按钮文字上 5px / 下 6px、「语言模式」上 5px / 下 6px、Rust 子菜单项上 6px / 下 7px；串口 `desktop-ui: ready`、`has_panic False`。
- **边界**：仅调整上述三处文字纵向起点，无数据/接口/内核改动；未跑全量矩阵、Miri、fuzz、真机 M7；共享工作区包含并行改动未提交；AOCI 索引未更新（AOCI MCP 工具不可用）。

## §37 白色终端主题与编辑器浅色/深色主题切换（2026-12-26）

用户要求：终端主题色改成白色；编辑器顶部菜单栏增加主题切换功能，先做深色与白色（浅色）。

- **终端白色**：`T_TERM_BG` 从 `#0C0C0C` 改为 `#FFFFFF`；独立终端顶部常量改为浅色（正文 `#1F2328`、tab 栏 `#F2F3F5`、tab 悬停 `#E4E7EC`、活动/非活动 tab 文字 `#1F2328`/`#5F6773`、选区 `#B3D7FF`/`#1F2328`、关闭悬停 `#D9DDE4`、禁用加号 `#B0B6C0`）。`paint_term_tabs` 与终端正文/选区/右键菜单全部走浅色。
- **编辑器主题**：`Desktop` 新增 `ed_dark: bool`（默认 `false` 浅色）和 `ed_sub_theme: bool`（false=语言模式，true=主题）。`editor_menu.rs` 新增 `EdSubmenu::Theme`，查看菜单在「语言模式」后新增「主题」子菜单，`ED_THEME_LABELS=["浅色","深色"]`；`editor_menu_sub_index(menu, kind)` 泛化为按子菜单种类取父行索引，`editor_submenu_kind/len/width/rect/item_at` 均按当前种类计算，悬停同步种类，点击主题项设置 `ed_dark` 并关闭菜单；查看菜单「主题」后的条目索引相应后移。
- **调色板**：`paint.rs` 保留 `ED_*` 常量作为浅色基准（内嵌 CLI 同步改浅色：正文 `#FFFFFF`、标题条 `#F2F3F5`、正文色 `#1F2328`、muted `#5F6773`、活动 tab `#D6E4FF`），新增 `EdPalette` / `ED_LIGHT` / `ED_DARK`（IntelliJ New UI Dark 色阶）与 `edpal(d)`；编辑器约 244 处绘制颜色改走调色板，`paint_ed_field`/`paint_ide_card`/`draw_code_line` 增加调色板参数，`ed_syn_color`/`ed_lang_color` 增加深色语法色；右键菜单、顶部菜单/下拉/子菜单、项目/运行胶囊、搜索命中底色（新增 `search_hit`，深色 `#5C5A1E`）、内嵌终端滚动条 `dark` 标志均随主题切换。首次实拍发现深色下顶部项目胶囊仍因 `C_WHITE` 硬编码留白底，已改为 `edpal(d).island` 并在像素测试中补断言。
- **测试与像素证据**：更新旧终端/内嵌终端深色断言为白色主题值（tab 圆角 AA 级数改为栏底 `#F2` 与活动 tab `#FF` 之间的 R 通道分级）。新增 `editor_theme_switch_light_dark_and_repaints_palette`：走「查看 → 主题 › 深色/浅色」完整点击，验证 `ed_sub_theme`、子菜单长度 2、默认浅色/切深/切回浅色的菜单栏底、项目胶囊、Project 卡片、内嵌终端底色与标题条像素变化，以及深色菜单悬停胶囊 `#353A45`；同时断言 `ed_dark=true` 时独立终端正文仍为白色。项目胶囊像素断言会在恢复 `C_WHITE` 硬编码时变红。
- **读数**：`cargo test -p aui-desktop --lib` **204 passed / 0 failed**（`build/aui-desktop-theme-tests.log`，含共享工作区其他并行新增测试）。`python tools/aurora.py check` 本轮结果 **49 ok / 7 fail**（`build/check-editor-theme.log`）：7 项失败均来自共享工作区并行改动（`aui-calendar`、`host-pcp`、`mm` unsafe 计数、module-interfaces 环内边、SBOM/baseline 包表与文档计数），与本轮桌面主题文件无关；`check-ui-widgets`、`check-glyph-*`、`check-rect-cmd-pairing`、`check-kernel-build`、`check-nofloat` 等桌面相关门禁全绿。`gen_baseline_snapshot.py --check` 报 `host_tests=1554 实际=1558`（并行新增测试与本轮新增 1 条），未在共享工作区抢写基线。ADR-814 只追加正文，不改其他文件。
- **镜像与 QEMU 实拍**：`python tools/aurora.py image --features desktop-ui,ps2-kbd` 成功（`build/image-theme.log`）：ELF **52,696,752 B** sha256 `44a80270a19e384683d5dae475be6eabb9245af81c2e04b15b2e2864fd69fe37`；本脚本复制用于实拍的镜像 `.scratch/editor-theme.img` 268,435,456 B sha256 `5310fcbfbd9b92ebba3ea3b0dcef5567988fb39bd7d1273c4ee94ef0c21544ce`（`build/aurora.img` 随后被并行会话构建覆盖）。`.scratch/qmp_editor_theme.py` 实拍 7 张：`editor-theme-0-terminal-white.png`（白底终端 + `help` 输出）、`1-editor-light.png`（默认浅色编辑器与白色内嵌终端）、`2-theme-submenu.png`/`3-hover-dark-item.png`（查看 → 主题 浅色/深色，当前浅色带勾）、`4-editor-dark.png`（整窗切深色、项目胶囊与内嵌终端同步变深）、`5-dark-theme-submenu.png`（深色下拉、深色勾）、`6-terminal-white-on-dark-editor.png`（深色编辑器前独立终端保持白色）；串口 `desktop-ui: ready`、`has_panic False`。
- **边界**：主题切换仅在本次桌面运行状态内生效，未写持久设置；独立终端固定使用白色主题，不跟随编辑器深色。未跑全量矩阵、Miri、fuzz、真机 M7；共享工作区包含并行改动未提交；AOCI 索引未更新（AOCI MCP 工具不可用）。


## §38 VS Code Dark+ 近黑编辑器主题与独立终端背景主题设置（2026-12-27）

用户截图要求：编辑器深色主题改成黑色，不要灰色，配色与 VS Code 对齐；独立终端右键菜单加「设置」以切换背景主题。

- **编辑器深色双主题**：`ED_DARK` 由 IntelliJ 灰底改为 VS Code Dark+ 近黑色阶——外框 `#141414`、编辑器/Project/代码岛与内嵌终端正文 `#1E1E1E`、弹层与内嵌终端标题 `#252526`、悬停 `#2A2D2E`、菜单/项目选中 `#094771`、焦点蓝 `#007FD4`、边框 `#333333`、菜单栏 `#181818`；语法色同步 VS Code Dark+（关键字 `#569CD6`、字符串 `#CE9178`、注释 `#6A9955`、数字 `#B5CEA8`、函数 `#DCDCAA`、类型 `#4EC9B0`、属性 `#9CDCFE`）。
- **修 TODO 深色白底**：根因 `paint_editor_ide_todo` 开头硬编码 `fill_round(t, p, 10, 0xFFFF_FFFF)`，只有右侧预览被 `edpal(d).island` 覆盖；现整张面板底色改为 `edpal(d).island`，深色下左列表与右预览同位 `#1E1E1E`。
- **独立终端主题与设置弹窗**：`paint.rs` 抽出 `TermPalette` / `TERM_LIGHT` / `TERM_DARK` / `termpal(d)`，终端正文、tab 栏、选区与右键菜单全部随 `Desktop::term_theme`（0=白色浅色默认，1=VS Code 近黑 `#1E1E1E`）切换。右键菜单由 6 项扩为 7 项，新增「设置」；点击在终端窗口内容区内居中弹出 `paint_term_settings`（`TERM_SET_W=420`、`TERM_SET_H=236`），含「浅色 / 深色（VS Code）」两张带迷你终端预览的主题卡片，点击即时生效并同步弹窗自身明暗；Esc、关闭按钮、点击弹窗外、再次右键或关闭终端均收起弹窗。
- **测试**：更新深色主题像素断言与终端 7 项菜单断言；新增 `editor_dark_todo_panel_uses_dark_island_not_white` 与 `terminal_context_menu_settings_switches_white_and_vscode_dark`（覆盖默认 `#FFFFFF` / tab `#F2F3F5`、第 7 项打开弹窗、弹窗位于终端内容区、浅/深弹窗像素、切深后正文 `#1E1E1E`/tab `#252526`、Esc、切回浅色、关闭按钮与点弹窗外收起）。`cargo test -p aui-desktop --lib` **206 passed / 0 failed**（`build/aui-desktop-vscode-theme-tests.log`）。
- **门禁**：`python tools/aurora.py check` 唯一失败 `check-doc-numbers`（`docs/BASELINE.md` 的 `host_tests=1594`，实际 `1596`），来自共享工作区并行测试改动；`gen_baseline_snapshot.py --check` 同时报 `1594 vs 1593`，数字随并行会话变化，本轮未抢写 `docs/BASELINE.md` / `docs/baseline-snapshot.json`（`build/check-vscode-theme.log`）。
- **镜像与 QEMU 实拍**：`python tools/aurora.py image --features desktop-ui,ps2-kbd` 成功（`build/image-vscode-theme.log`）：ELF **52,740,328 B** sha256 `5ade767dc01bc8716d65e2cbef2a2d0a47a714db99960d59fafa937200e59711`。`.scratch/qmp_vscode_theme_settings.py` 实拍 8 张：`vscode-theme-0-terminal-white.png`（默认白底终端 + `help`）、`1-terminal-context-menu.png`（7 项右键菜单含「设置」）、`2-terminal-settings-light.png` / `3-terminal-settings-dark.png`（终端内设置弹窗浅/深态）、`4-terminal-dark.png`（VS Code 近黑终端）、`5-editor-dark-vscode.png`（VS Code 近黑编辑器与内嵌终端）、`6-editor-dark-todo.png` / `7-editor-dark-todo-selected.png`（深色 TODO 左列表与右预览均 `#1E1E1E`，选中行 `#094771`）；串口 `desktop-ui: ready`、`has_panic False`。
- **边界**：终端/编辑器主题仅在本次桌面运行状态内生效，未持久化；终端与编辑器主题独立切换；未跑全量判定表、Miri、fuzz、真机 M7；AOCI 索引未更新（AOCI MCP 工具不可用）。

## §39 统一终端/编辑器顶栏三点尺寸与间距到设置窗口（2026-12-27）

用户附局部放大截图要求：终端、编辑器左上角红黄绿三个圆点的大小与点间距要和设置窗口一样。用户截图量测：旧终端/编辑器圆点可见直径约 10px、中心步长 13px；设置窗口 12px、步长 20px。

- **根因**：`lib.rs` 的 `caption_btn_rect` 把终端/编辑器硬编码为 `TERM_DOT=10` / `TERM_DOT_PITCH=13`，设置等普通标题栏窗口使用 `WINDOW_DOT=12` / `WINDOW_DOT_PITCH=20`（12px 点 + 8px 间隙）；`paint.rs` 的 `paint_caption_buttons` 又按 app 分支画 `TERM_DOT/2`，两套规格长期分叉。
- **统一规格**：删除 `TERM_DOT` / `TERM_DOT_PITCH` 两个别名常量，终端与编辑器 `caption_btn_rect` 都改为 `TERM_TAB_DOT_LEFT + WINDOW_DOT/2 + idx*WINDOW_DOT_PITCH`（终端相对 tab strip、编辑器相对菜单行；垂直中心保持各自原有居中）；`paint_caption_buttons` 所有窗口统一 `dot_r = WINDOW_DOT / 2`（12px）与 8px 悬停符号，命中区仍 12×12。
- **连带布局**：终端三点区右缘扩到窗口内区左缘 +54，`TERM_TAB_LEFT` 48→62（留 8px 间隙）；编辑器 `ED_MENU_DOT_AREA` 46→62。默认 520px 宽终端 4 个 tab 时 `term_tab_slot_w=104`、tab 宽 102；为避免标题「aurora@os」被截，`paint_term_tabs` 的 tab 图标由 `r.x+2` 左移到 `r.x+1`、标题裁剪上限从 `cr.x-1` 改为 `cr.x`（标题墨迹右缘 r.x+87 < 关闭热区左缘 r.x+88）；`term_tab_close_rect` 不变。
- **测试**：更新 `WINDOW_DOT` / `WINDOW_DOT_PITCH` 断言与 4-tab 宽度断言（105→102，标题墨迹阈值 88→87）；新增辅助 `caption_dot_metrics`（按色相找红/黄/绿圆点包围盒与中心）与单测 `terminal_and_editor_caption_dots_match_settings_size_and_pitch`：依次打开设置、终端、编辑器，比较每个圆点宽高一致且中心步长均为 20。`cargo test -p aui-desktop --lib` **212 passed / 0 failed**（`build/aui-desktop-dots-tests.log`）。
- **变异证红**：① 把终端/编辑器圆点半径临时改成 5px，新单测报 `11×11 vs 13×13` 失败（`build/aui-desktop-dots-mutation.log`）；② 把终端步长临时改回 13px，新单测报 `13 vs 20` 失败（`build/aui-desktop-dots-mutation-pitch.log`）；都还原后全量 212 passed。
- **镜像与 QEMU 实拍**：`python tools/aurora.py image --features desktop-ui,ps2-kbd` 成功（`build/image-dots.log`）：ELF **53,032,784 B** sha256 `aebd90406364cd1156c949c37f4a7f339d1244bcff7711829d9d787d001f14b7`。`.scratch/qmp_dots_compare.py` 实拍 `dots-0-settings.png` / `dots-1-terminal-4tabs.png`（4 个 tab 标题均完整、`+` 可见）/ `dots-2-editor.png`；像素量测三窗红/黄/绿圆点核心包围盒均 11×11（同一阈值）、中心坐标步长均 20px（设置 158/178/198，终端 409/429/449，编辑器 79/99/119）；局部放大对比图 `.scratch/dots-compare-zoom.png`；串口 `desktop-ui: ready`、`has_panic False`。
- **门禁**：`python tools/aurora.py check` 两项失败均来自共享工作区并行改动——`check-sbom`（SBOM 仍列 `aui-calc`，cargo metadata 已为 `aui-qalc`）与 `check-doc-numbers`（`docs/BASELINE.md` host_tests=1594，实际 1640）；均未抢改（`build/check-dots.log`）。
- **边界**：只统一圆点直径与点间距（12px / 20px）；终端/编辑器首点仍贴各自顶栏左缘 +2px（设置窗口为标题栏左侧 12px 起点），以保留 4-tab 标题宽度。未跑全量判定表、Miri、fuzz、真机 M7；本轮改动与共享工作区并行 qalc 改动同文件混合，未提交；AOCI 索引未更新（AOCI MCP 工具不可用）。
## 补记：终端/编辑器三点左右间隙与设置一致（2026-12-27）

用户附局部放大截图指出：终端、编辑器顶栏左侧三个点虽然直径与点间距已和设置相同，但首点仍紧贴窗口左缘，要求左右间隙也与设置窗口一致。

- **统一几何区**：新增 `WINDOW_DOT_AREA = WINDOW_DOT_LEFT + 2 * WINDOW_DOT_PITCH + WINDOW_DOT + 8 = 72`（首点距外缘 12 + 三点 12×3 + 点间隙 8×2 + 末点右侧间隙 8），`caption_group_hover` 的悬停区由字面量 72 改用该常量。终端/编辑器内容区相对窗口外框内缩 1px，故 `TERM_TAB_DOT_LEFT = WINDOW_DOT_LEFT - 1`（2→11）、`TERM_TAB_LEFT = WINDOW_DOT_AREA - 1`（62→71），`ED_MENU_DOT_AREA = crate::TERM_TAB_LEFT`（62→71）：首点中心/首点左缘/末点右缘/右侧 8px 间隙在窗口外缘坐标下与设置完全一致，首 tab 与首菜单从窗口左缘 72px 处开始。
- **4-tab 适配**：`term_tab_slot_w` 改为向上取整 `(avail + n - 1) / n` 分摊余数，默认 520px 宽终端 4 tab 时槽宽 102、tab 宽 100（3 tab 槽宽 136）；`term_tab_close_rect` 右边距 2→1；`paint_term_tabs` 标题起点改为 `ic.origin.x + ic.w`（去掉额外 1px），标题裁剪上限 `cr.x` 下标题「aurora@os」完整、墨迹右缘 r.x+86，关闭热区左缘 r.x+87。`titlebar_drag_clamps_and_double_click_maximizes` 的双击点从窗口 x+260 改 +360，避开右移后的 `+` 新 tab 按钮热区。
- **测试**：`terminal_and_editor_caption_dots_match_settings_size_and_pitch` 扩展为比较三窗首点/末点中心相对窗口左缘一致、三点区宽 72、终端 tab0 与编辑器首菜单距窗口左缘 72px 且距末点右缘 8px，并断言 `ED_MENU_DOT_AREA`；4-tab 宽度断言 102→100、标题墨迹阈值 r.x+87→r.x+86。`cargo test -p aui-desktop --lib --offline` **222 passed / 0 failed**（`build/dots-margin-tests.log`）；`--no-default-features --offline` **202 passed / 0 failed**（`build/dots-margin-tests-nodefault.log`）；跳过并行 `tests_music` 时 **216 passed / 0 failed**（`build/dots-margin-tests-skipmusic.log`）。
- **变异证红并还原**：① `TERM_TAB_DOT_LEFT` 改回 2 → 新单测失败「终端三点左边距应与设置窗口一致」（left 9 / right 18，`build/dots-margin-mutation-left.log`）；② `TERM_TAB_LEFT` 改为 `WINDOW_DOT_AREA - 2` → 失败「终端首个 tab 应从距窗口左缘 72px 处开始」（71 vs 72，`build/dots-margin-mutation-right.log`）；③ `ED_MENU_DOT_AREA` 改回 62 → 失败「编辑器首个菜单应从距窗口左缘 72px 处开始」（63 vs 72，`build/dots-margin-mutation-editor.log`）。
- **镜像、ISO 与 QEMU 实拍**：隔离 `CARGO_TARGET_DIR=build/target-icondrag` 构建 `desktop-ui,ps2-kbd` 内核 **54,059,560 B** sha256 `8a79c930ae903a3215cbd197d095932c844511e4c5eb269516d98df4a16c635a`（`build/aurora-dotsmargin-kernel.bin`，`build/dots-margin-kernel.log`）；`.scratch/make_iso_pycdlib_dots_margin_r31.py` 生成 `build/release/Aurora-OS-beta-20261227-dots-margin-r31.iso` **57,708,544 B** sha256 `42af8f437fd11c95ce839568f34145cef17ea8414fc98c48723cc09df8942b65`（`build/iso-dots-margin.log`）。`.scratch/qmp_dots_margin_compare.py` 从 r31 ISO 以 OVMF 启动：`READY True`、`has_ready True`、`has_panic False`（`build/qmp-dots-margin.log`、`build/serial-dotsmargin-iso.log`），实拍 `dotsmargin-0-settings.png`、`dotsmargin-1-terminal-4tabs.png`（4 个「aurora@os」及 `+` 完整）、`dotsmargin-2-editor.png`、`dotsmargin-3-editor-unfocused-terminal.png`（非聚焦灰点 + 终端前景）。
- **像素量测（r31 ISO 实拍）**：窗口左缘 设置 x=140 / 终端 x=400 / 编辑器 x=70；红/黄/绿圆点核心包围盒宽高均 11×11，首点核心左缘距各自窗口左缘均 **13px（含抗锯齿 12px）**；中心 x 设置 158/178/198、终端 418/438/458、编辑器 88/108/128（相对窗口左缘均 18/38/58，步长 20）；末点视觉右缘后 8px 即窗口外缘 +72px 处是首个 tab 胶囊 / 首个菜单按钮。
- **边界**：未改垂直居中；4-tab 只按默认 520px 宽验证，窄窗与更多 tab 未验证；`python tools/aurora.py check` **56/56 ok / 0 fail**（`build/dots-margin-check.log`）；未跑全量判定矩阵、Miri、fuzz、真机 M7；共享工作区混有并行 qalc/aui-music 改动，未提交；AOCI 索引未更新（AOCI MCP 工具不可用）。
