# ADR-796：自研 AUI 系统桌面——host-ui 界面语义移植、内核 `desktop-ui` 启动档与桌面 ISO

状态：已采纳（2026-12-22；`aui-desktop` 宿主测试 **29 passed / 0 failed**，`aurora.py check` **57/57**，`desktop-ui` 档内核构建与 OVMF/KVM QMP 交互实测通过；默认档与既有判定档构建产物不变）

- 范围：`crates/aui-desktop/**`、`kernel/Cargo.toml`、`kernel/src/main.rs`、`Cargo.toml`、`Cargo.lock`、`docs/architecture/crates.toml`、`tools/gen_baseline_snapshot.py`、`docs/BASELINE.md`、`docs/baseline-snapshot.json`、`docs/release/sbom*.json`、`.github/workflows/s1.yml`
- 关联：ADR-277（host-ui 暂不进 workspace）、ADR-350（容量基线）、ADR-461/466/467/468/471/473/474（AUI L0/控件/壳/文本/合成器/输入/计算器）、ADR-437（基线包门禁）、ADR-694/719（文档数字门禁）、ADR-795（live-iso 时钟标定，本轮在其后接入）

## 背景

用户先问“这个项目中的 gui 框架是不是已经完善”，随后要求“继续完善，并把 `crates/host-ui` 的界面 UI 接上自研 GUI，实现系统桌面 UI，并打包镜像”。

盘点结果：AUI 线 B 的库层已经齐全（`aui-core` / `aui-render` / `aui-host` / `aui-widgets` / `aui-shell` / `aui-app` / `aui-text` / `aui-compositor` / `aui-input` / `aui-calc` / `aui-ime` 共 11 个 crate），但缺的是**整机系统桌面**：

- `crates/host-ui` 是 Slint 桌面原型（主题、六个桌面图标、图标大小/排序、顶栏、Dock、启动器、控制中心、六个应用窗口），按 ADR-277 不进 workspace；既有 live ISO 实际进入的是 `fbcon-live` 文本终端，不是 GUI 桌面。
- ring3 全屏 surface 路径受容量基线约束：表面映射按 16 页块计入 `OwnedSet`，而 `MAX_OWNED = 24`，1280×800×4B 全屏突破该上限会被 `E_EXHAUSTED` 拒绝；本轮不改 `mm`/`sched`/`trap`、不改 syscall ABI、不改锁序与中断语义。

## 决策

1. **新增纯 `no_std`、零 `unsafe`、零堆的 `crates/aui-desktop`**（`#![cfg_attr(not(test), no_std)]`、`#![warn(missing_docs)]`，4 个源文件约 4.4k 行，依赖 `aui-core/aui-render/aui-text/aui-widgets/aui-shell/aui-calc`）：
   - `apps.rs`：host-ui 桌面语义移植——六个图标（此电脑/文档/终端/回收站/项目资料/待办.txt）、三档图标大小（Small/Medium/Large，格子 78×92 / 97×115 / 117×138，图标盒 54/68/84）、四种排序（Name/Size/Kind/Modified）及稳定插入排序顺序、默认顺序 `[0..6]`；终端 `TermState`（20 行×56 B、输入上限 40、`help/ls/uname/about/date/echo/clear`、滚轮回看）；静态演示文件目录（Root/Docs/Project/Trash，4 个目录共 10 项）；编辑器 `EditorState`（384 B、`TODO_INIT` 待办.txt、UTF-8 安全退格、行号/滚动）。
   - `lib.rs`：`Desktop` 状态机与几何函数；事件入口 `on_click` / `on_pointer_move` / `on_right_click` / `on_wheel` / `on_key` / `tick`，统一返回 `Update`（最多 4 个脏矩形，满后并入最后一条）；`ClipTarget` 统一裁剪；`Desktop::render(target, clip)` 重画单个脏矩形；六个应用 Files/Terminal/Settings/Calculator/Editor/About；三套壁纸（极光/黎明/青川）与三套强调色（靛蓝/珊瑚/薄荷）；`fmt_uptime` 输出“运行 HH:MM:SS”。
   - `paint.rs`：壁纸三段渐变、顶栏、Dock 七槽、启动器 3×2 磁贴、控制中心、桌面图标、窗口阴投影与三色标题栏、六个应用内容、右键菜单、白色箭头指针；所有文案只使用 `aui-text` 已有字形（`·` 缺字形改为 `—`；“青岚”因“岚”缺字形改名“青川”）。
   - **诚实标注**：文件管理器页脚“演示目录模型 — 未接 VFS”；终端横幅“auish — 演示终端（进程内，未连接 shell 进程）”；关于页写明“自研内核 — 自研图形界面”。不伪装已接真实 VFS/shell。
2. **事件循环与脏矩形契约收紧**（由 QMP 实测与新增宿主测试逼出）：
   - 光标黑色描边在热区上方多画一行（`y - 1`），`cursor_rect` 必须覆盖 `y-1..y+20`；`on_click` / `on_right_click` 若改变了指针位置，也要把旧/新光标矩形并入 `Update`。
   - 窗口阴投影向右下各多画 3 px，窗口打开/聚焦/最小化/关闭/最大化/还原/标题栏拖动返回的脏矩形统一用 `win_dirty_rect`（窗口矩形右下各扩 3 px，夹在屏幕内），不再只报 `win_rect`。
   - 终端欢迎语原句 59 UTF-8 字节超过 56 B 行缓冲会截断“令”字，改为 44 B 的“AuroraUI 终端 — 输入 help 查看命令”。
   - 新增宿主测试 `dirty_rect_updates_match_full_render`：持久帧缓冲按 `Update` 逐块裁剪重绘，每一步与“整屏重绘”逐像素比对；覆盖指针移动（含屏幕边缘）、图标选中/双击开终端、终端键入/回车、计算器点击、启动器/设置/换壁纸/大图标、拖动窗口、右键菜单、控制中心、最大化/还原/关闭、文件导航、编辑器、最小化/恢复/关闭、终端滚轮。
3. **内核新增可选特性 `desktop-ui`（默认关闭）**：
   - `kernel/Cargo.toml` 新增 optional 依赖 `aui-desktop` 与 `aui-core`，`desktop-ui = ["live-iso", "dep:aui-desktop", "dep:aui-core"]`。
   - `kernel/src/main.rs` 新增 `FrameTarget` 实现 `aui_core::PixelTarget`：`fill_span` 每个 span 只做一次 `Frame::packed(rgba & 0x00FF_FFFF)`，再逐像素 `put_raw` 写入离屏缓冲，零裸指针、零新增 `unsafe`。
   - 新增 `desktop_ui_loop()`：`Frame::init()` 失败或几何为 0 返回 `false`（回退既有文本档）；开 `enable_double_buffer()`；首帧整屏渲染并 `present()`；`kbd::set_ui_capture(false)` / `set_shortcut_capture(false)`；确保 APIC 定时器在跑；每拍开中断自旋约 16 ms，读取 `mouse::pos()/buttons()` 驱动移动与拖动、消费 `take_click()/take_right_click()/take_wheel()`、排空 `kbd::read_char()` 驱动键盘、丢弃 `take_ui_key()`、调用 `tick(clock::uptime_micros())`；对每个脏矩形裁剪重画后一次 `present()`。
   - `live_boot()` 在 `calibrate_clock_once()` 后按 `#[cfg(feature = "desktop-ui")]` 优先进入桌面；若桌面未能启动则 warn 并继续既有 live-iso 文本路径。串口新增四条只在该特性下出现的日志锚点：
     `desktop-ui: beta 产品档：跳过 ktests，直接进入 AUI 系统桌面（自研 GUI）`
     `desktop-ui: AUI 桌面启动 分辨率=1280x800 双缓冲=true`
     `desktop-ui: ready 事件循环进入（PS/2 键鼠 + 脏矩形重绘）`
     `desktop-ui: 首帧脏矩形提交 n=1`
   - 未开 `desktop-ui` 时两个 optional 依赖不进入内核依赖图；不改锁序、不加锁、不加内核模块文件、不新增 `unsafe` 白名单项。
4. **工程门禁与基线同步**：
   - 根 `Cargo.toml` members 加入 `crates/aui-desktop`；`docs/architecture/crates.toml` 登记 `crate.aui-desktop = "aui-desktop"`；`Cargo.lock` 同步。
   - `tools/gen_baseline_snapshot.py` 的 `PACKAGES` 加入 `aui-desktop`；`.github/workflows/s1.yml` 的 `cargo test` 行与 miri 行加入 `-p aui-desktop`；`docs/BASELINE.md` 宿主测试数 1272→1301、包数口径改 25；用 `--write` 重生 `docs/baseline-snapshot.json`（workspace_members 41→42）。
   - 重生 `docs/release/sbom.json`（workspace_packages 42、packages 90）并用 `tools/sbom_convert.py` 重生成 `sbom.spdx.json` / `sbom.cdx.json`；保留上次默认档 release 写入的 `kernel_elf_sha256` / `image_sha256` / `image_file_digests` 字段（本片未重跑默认档 release 构建）。
5. **打包桌面 ISO**：沿用 `/root/iso-root` 的 Limine 配置（1280×800×32、timeout 0、serial yes），将 `live-iso,desktop-ui` 构建的内核替换 `/root/iso-root/boot/aurora.bin`，`xorriso` 生成桌面 ISO 并复制到 `build/release/`。

## 判据与读数（2026-12-22）

- **宿主测试**：`cargo test -p aui-desktop` → **29 passed / 0 failed / 0 ignored**；`cargo fmt -p aui-desktop -- --check` 通过；`cargo clippy -p aui-desktop --all-targets --no-deps` 对 `aui-desktop` 零警告（`aui-text` 3 条、`aui-calc` 1 条为既有依赖警告，未在本片改动）。
- **内核构建**：`cargo build --target x86_64-unknown-none -p aurora-kernel --features live-iso,desktop-ui` 成功，`aui-desktop` 无警告；桌面档内核 ELF 38,513,552 B，sha256 `be90e0617d5119031df360ca636a03aec34d3148daa00be13625dc8c0ca9e871`（打包进最终 ISO 的那一份）。
- **QEMU / QMP 实测**（WSL，q35 / OVMF / KVM / 4 核 / 2 GiB，`-vnc :96`，QMP `input-send-event` 相对移动分块 ≤60 px 校准后 1:1）：
  - 启动后约 **3.20 s** 串口出现 `desktop-ui: ready`，四条锚点齐全；首张截图 1280×800 正确显示极光壁纸、顶栏“A Aurora OS | 桌面/运行 00:00:02/控制中心”、左侧 6 个桌面图标、底部 7 槽 Dock 与箭头指针。
  - 交互截图序列（`.scratch/desk796-01..18.png`，`run796_interact.py`）：双击“终端”桌面图标打开窗口并键盘输入 `help` / `echo aurora desktop`；Dock 打开计算器并鼠标点 `7 + 8 =`（15）、`× 3 =`（45）；Dock 启动器开设置；外观页换壁纸“黎明”；桌面页切“大”图标（图标网格重排）；Dock 文件管理器切“文档”并选中 `NESTED.TXT`；桌面右键菜单展开并点“更换壁纸”切到“青川”。
  - 最终 ISO 重跑整套交互，`01-desktop` 与 `06-calculator-open` 在窗口外区域（x=100..430,y=40..690）逐像素 diff = 0，确认光标拖影已消失；终端首行完整显示“查看命令”。
- **负样本 / 变异证红**：
  - 首轮 QMP 截图在每次 60 px 相对移动落点留下 3×1 深色像素（(7,10,17)）；定位为 `draw_cursor` 的 `y-1` 行不在 `cursor_rect` 内。修复前新增的 `dirty_rect_updates_match_full_render` 在“选中终端图标”处红：`diff=120 first=(200,199)`；修复该条后在“打开终端窗口”处红：`diff=2679 first=(998,171)`，暴露窗口阴投影超出 `win_rect`；再修 `win_dirty_rect` 后全绿，QMP 最终截图 diff=0。
  - 终端欢迎语截断：原 59 B 行在 56 B 行缓冲处截断为“查看命”，改 44 B 后截图完整显示“查看命令”。
  - 门禁同步前 `aurora.py check` 精确红三项：`check-sbom`（SBOM 缺 aui-desktop）、`check-baseline-packages`（aui-desktop 不在 PACKAGES）、`check-doc-numbers`（workspace_members 41 vs 42）；登记并重生后 **57/57 全绿**（日志 `.scratch/check796.log`，`[ ok ]` 57 条、`[FAIL]` 0 条）。
- **未验证**：默认档 `ktests` 与全量 QEMU 判定矩阵未重跑（本轮只构建 desktop-ui 档内核、跑 aui-desktop 宿主测试与 57 道静态门禁）；窗口拖动/最大化/最小化/关闭、编辑器、关于/文件等交互仅有宿主增量渲染等价测试，未在 QEMU 中逐项 QMP 实点；Shift 大写、中文输入法、真实键鼠硬件未验证。

## 产物

- `crates/aui-desktop/`：`Cargo.toml`、`src/lib.rs`、`src/apps.rs`、`src/paint.rs`、`src/tests.rs`（29 条测试）。
- 内核与清单改动：`kernel/Cargo.toml`、`kernel/src/main.rs`、`Cargo.toml`、`Cargo.lock`、`docs/architecture/crates.toml`、`tools/gen_baseline_snapshot.py`、`.github/workflows/s1.yml`、`docs/BASELINE.md`、`docs/baseline-snapshot.json`、`docs/release/sbom*.json`。
- 桌面 ISO：`build/release/Aurora-OS-beta-20261222-desktop-ui.iso`，**42,477,568 B**，sha256 `ff6ef5117fca25aa6414141a3ec367a87a7d95233ce3c8639ddc9e356cc282ca`（内含 `live-iso,desktop-ui` 内核 38,513,552 B，sha256 `be90e0617d5119031df360ca636a03aec34d3148daa00be13625dc8c0ca9e871`）。
- 实测截图：`.scratch/desk796-01-desktop.png`、`04-terminal-help.png`、`08-calculator-45.png`、`11-settings-wallpaper-dawn.png`、`13-settings-large-icons.png`、`16-files-selected.png`、`17-context-menu.png`、`18-context-wallpaper-next.png` 等 18 张；串口日志 `.scratch/desk796-serial.txt`。

## 未做 / 诚实边界

- 桌面图标拖动/自由摆放、窗口缩放、多桌面/工作区、通知中心/日历弹层、剪贴板、中文输入法未实现；文件管理器与终端仍是进程内静态演示模型，未接内核 VFS 与真实 shell 进程（已在界面内标注）。
- 仍在 QEMU 验证阶段；真机 0/51 条未测；桌面 ISO 未签名；默认档全矩阵判定链、桌面档 ktests 未在本轮重跑。
- `docs/design/AUI文档逐节完成度对照表.md` 保留其历史统计口径未改；§4/§9 的完整“gui 启动目标 + host-ui 正式迁移”仍不能宣称完成（本片交付的是自研 AUI 系统桌面的首个可启动镜像与真实交互切片）。
- AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。