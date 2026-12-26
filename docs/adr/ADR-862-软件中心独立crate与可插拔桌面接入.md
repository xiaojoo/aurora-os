# ADR-862：软件中心移植为独立可插拔 crate `aui-store`

状态：已采纳（2026-12-26，用户要求「将软件管理的 移植过来，H:\host-ui-local，要单独一个文件夹，都可以单独删除，安装的那种插拔是，想主流软件安装、卸载」）
- 范围：新增独立 crate `crates/aui-store`（no_std、零堆、零 `unsafe`，只依赖 `aui-core`）；`crates/aui-desktop` 默认开启 `store` feature 接入（`App::Store`、启动器 tile 13、默认窗 780×480、输入/滚动/80ms tick/绘制适配器）；桌面集成与像素测试 `tests_store.rs`；gate/基线/SBOM/CI 登记；r25 live ISO 实拍。无新 syscall、无新 `unsafe`、无浮点、不改内核调度/内存/中断语义。
- 边界：本轮是 host-ui 软件管理的 **UI 与内存目录状态机** 移植：独立 crate + 编译期 feature 可插拔，软件目录 10 条的安装/更新/卸载是会话内状态机，**不写盘、不持久化、不动态装载 ELF**；系统内置应用锁定，社区软件可逐个安装/卸载，更新页支持全部更新。不是真实包管理器。

## 背景

- host-ui 参考源（只读）：`H:\host-ui-local\host-ui\src\store.rs` 是固定 10 条目录的状态机（4 个分区：推荐 / 全部应用 / 已安装 / 更新；5 个分类：全部 / 系统 / 工具 / 媒体 / 开发；搜索；安装/更新进度每 80ms 推进），`ui\apps\store-app.slint` 与 `ui\theme\theme.slint` 给出 780×480 窗口布局（左 rail 64、内边距 16、卡片 2 列 70 高、横幅 90 高、按钮 78×28 等）。
- 用户要求软件管理「单独一个文件夹，都可以单独删除」「安装的那种插拔式，像主流软件安装、卸载」；AUI 桌面已有 `App` 枚举 / 启动器 / 窗口栈 / 输入与脏区重绘 / 主题 token 体系，但没有独立软件中心应用。

## 决策

### 1. 独立 crate `crates/aui-store`

- 目录独立、可单独移除：`crates/aui-store/{Cargo.toml,src/lib.rs,src/ui.rs}`；`#![cfg_attr(not(test), no_std)]`、`#![forbid(unsafe_code)]`、只依赖 `aui-core`，不依赖 `aui-desktop` 或内核，因此可以整体删除而不牵动其它 AUI crate。根 `Cargo.toml` members 增加 `crates/aui-store`，`docs/architecture/crates.toml` 登记 `crate.aui-store`。
- 模型（`lib.rs`）：`STORE_APP_COUNT=10`、`STORE_SECTIONS=4`、`STORE_CATEGORIES=5`；`AppState{NotInstalled,Installing,Installed,UpdateAvailable,Updating}`、`Section`、`StoreIcon`、`App`、`Store`；目录种子与 host-ui 一致（终端/浏览器/文本编辑/音乐/相机/安全中心/图片/磁盘工具/代码编辑器/调试器，名称/版本/分类/系统内置标记/初始状态全对齐）。
- 状态机：`click` 命中 `Rail / Search / Category / UpdateAll / Action / None`；未安装→安装中（进度 0）、可更新→更新中、已安装且非系统内置→卸载回未安装；系统内置按钮不可点、不参与 hover/手形。`tick` 每步 `progress += 30 + (i % 10) * 2`，达到 1000 转 `Installed` 并归零。`wheel/scroll_by_pixels` 按视口夹紧滚动；搜索折叠 ASCII 大小写，匹配名称/说明文字；`busy()` 表示任一应用在安装或更新。
- 公共面收窄到桌面真正需要的部分：`Store`（`new / hover_rect / click / key / wheel / scroll_by_pixels / busy / tick / search_focus / blur_search`）、`StoreIcon`、`Palette`、`StoreDraw`、`TextAlign`、`paint`；`Section/AppState/App/Layout/Hit` 保持 `pub(crate)`，补齐 `missing_docs`。
- UI（`ui.rs`）：`Layout` 按 host-ui 几何计算（左 rail 64、内边距 16、标题行 30、分类行 26 / 胶囊 52×26 间距 6、卡片 2 列 70 高间距 10 圆角 10、横幅 90 高圆角 12、操作按钮 78×28 圆角 7、侧栏按钮 44×44 圆角 12、悬停气泡 28 高圆角 8）；`StoreDraw` trait 解耦绘制后端，宿主与内核共用同一套布局/文案/命中；滚动内容保留完整高度交给视口裁剪。
- 插拔语义：`aui-desktop` 的 `Cargo.toml` 增加 `default=["store"]` 与 `store=["dep:aui-store"]`，`aui-store` 为 optional 依赖。关闭 `store` feature（如 `cargo check -p aui-desktop --no-default-features`）时无需编译 `aui-store`：`App::Store` 枚举位保留（保持窗口/应用编号稳定），启动器 tile 13 不再返回 `Some(App::Store)`，`paint_store` 退化为纯底色，点击/滚轮/键/滚动入口是空实现。

### 2. AUI 桌面接入

- `lib.rs`：`APP_COUNT=10`、`App::Store=9`、`All/from_index/title("软件中心")`；启动器 `LAUNCHER_APPS[13]` 在开启 feature 时可打开；默认窗口 `rect(250,110,780,480)`、最小 `(640,360)`；`hover_rect_at` 走 `Store::hover_rect`，`on_wheel` 传 `-delta` 匹配 AUI 滚轮方向，`on_key` 在搜索聚焦时先处理输入 / Esc 失焦，`on_ui_key` 支持上下 60px、PageUp/PageDown 240px；`tick(now_ms)` 每 80ms 推进 `store.tick()`，可见且有变化时把 `content_rect(App::Store)` 加入脏区；`store_app_click` 点击后若由空闲进入忙碌则对齐 `store_tick_ms`。
- `paint.rs`：`Icon` 增加 `Refresh` / `Activity`；`store_palette` 把 AUI 主题 token（bg1/bg2/bg3/line/tx/tx2/tx3、当前 accent 与 accent_dark/accent_soft/accent_ink/on_accent、T_WARN、气泡色、T_GLASS_INK、T_BTN_HOVER）映射到 `aui_store::Palette`；`StoreCanvas` 实现 `StoreDraw`，并处理圆角、渐变、图标映射、文字对齐和视口裁剪；`paint_window` 调度 `App::Store => paint_store`。
- **悬停气泡脏区修复**：侧栏悬停会在按钮右侧 8px 画出 28 高气泡，而气泡不属于点击命中矩形。ADR-862 集成测试抓到局部重绘只重画按钮导致气泡残留/漏画（首差像素 `(327,220)`）。`hover_rect_at` 对 Store 侧栏悬停返回「按钮 ∪ 气泡区域（x+72..正文右缘，高 28，垂直居中）」的联合脏区；手形光标仍由绘制时 `clickable` 登记决定。

### 3. 测试

- `crates/aui-store` 自带 21 条宿主测试（模型 10 + UI/布局/命中/绘制 11）：目录种子、分区/分类/搜索/滚动、安装/更新/全部更新/卸载独立、系统内置锁定、host-ui 几何度量、空态、进度、tooltip、强调色/busy 等。
- 新增 `crates/aui-desktop/src/tests_store.rs`（5 条桌面集成测试，`#[cfg(all(test, feature="store"))]` 注册）：
  1. `store_launches_from_launcher_with_hostui_window_geometry`：启动器 tile 13 打开、780×480/最小 640×360、content rect、侧栏/正文/卡片描边/横幅渐变/强调按钮/警告角标像素。
  2. `store_installs_progresses_and_uninstalls_independently`：安装 → 系统内置按钮不可点且画面不变 → 80ms 推进到完成 → 已安装分区 slot3 变「卸载」→ 卸载后回推荐可再安装 → 浏览器更新到完成。
  3. `store_search_keyboard_esc_and_wheel_scroll`：搜索聚焦/输入/空态/切分区保留查询、Esc 失焦、退格清空、滚轮向下/到底不再更新、方向键/PageUp/PageDown。
  4. `store_hover_cursor_and_partial_redraw_match_full`：侧栏悬停联合脏区（按钮+气泡）、安装按钮悬停手形、禁用的系统内置按钮箭头、安装进度每拍、已安装/分类/全部/滚轮/PageUp/PageDown 逐步局部重绘与整屏逐像素一致。
  5. `store_empty_state_and_update_all_render`：搜索空态、更新页「全部更新」按钮 hover/点击后 busy 并重绘。
- `crates/aui-desktop/src/tests.rs` 同步 `APP_COUNT 9→10`、默认窗口几何与启动器 tile 13 的 feature 断言。

## 测试与变异

- 还原后宿主测试：
  - `cargo test -p aui-store --offline` → **21 passed / 0 failed**（`build/test-store-crate2.log`）。
  - `cargo test -p aui-desktop --offline` → **200 passed / 0 failed**（原 195 + 新 5；`build/test-store-desktop3.log`）。
  - `cargo check -p aui-desktop --offline` → EXIT 0（`build/check-861-desktop.log`）；`cargo check -p aui-desktop --no-default-features --offline` → EXIT 0（`build/check-861-desktop-nostore.log`）。
- 基线：`tools/gen_baseline_snapshot.py` 的 `PACKAGES` 增加 `aui-store`（26→27 包），`.github/workflows/s1.yml` 的宿主测试与 Miri 包列表同步加 `-p aui-store`；`docs/BASELINE.md` host_tests 1520→**1546**；`--write/--check` → `tests=1546 fuzz=6 checks=56`（`build/baseline-861-write.log` / `check.log`；by_crate: aui-store=21、aui-desktop=200）。
- 门禁与 SBOM：`docs/release/sbom.json` 重新生成（workspace 43→44、external 48 不变，保留现有 image 摘要字段），`sbom.spdx.json` / `sbom.cdx.json` 重新生成；`python tools/aurora.py check` → **56/56、退出 0**（`build/check-861.log`）。
- 变异证红（临时改 `lib.rs`、单测失败后逐字节还原；日志 `build/test-store-mut1.log`、`mut2`、`mut3`）：

| 变异 | 触发的失败断言 |
|---|---|
| M1 启动器 tile 13 的 `Some(App::Store)` 改为 `None` | `store_launches_from_launcher_with_hostui_window_geometry` FAILED（点 tile 后未聚焦 Store，rc=101） |
| M2 Store 滚轮参数 `-delta` 改回 `delta` | `store_search_keyboard_esc_and_wheel_scroll` FAILED（向下滚轮无更新，rc=101） |
| M3 侧栏悬停脏区去掉气泡联合矩形，只返回按钮矩形 | `store_hover_cursor_and_partial_redraw_match_full` FAILED（`侧栏悬停脏区应同时覆盖按钮与右侧气泡`，rc=101） |

## r25 ISO 实拍（QEMU/OVMF）

- 构建：`python tools/aurora.py image --features live-iso,desktop-ui` → 内核 ELF **52,033,952 B**，sha256 `62029c7b52caf17de86add5ff535e05113a629b9e6a6d82a8d5b4942d1edd617`（`build/image-861.log`）；固定到 `build/aurora-861-kernel.bin`，用 `.scratch/make_iso_pycdlib_r25.py`（私有暂存 `build/iso861-root`）生成 `build/release/Aurora-OS-beta-20261226-store-r25.iso` **55,683,072 B**，sha256 `8077550430adb83024e1f7ea7d72544d2394564d094aba8763ffcae892d508a6`（`build/iso-861.log`）。
- 运行：`.scratch/qmp861_local.py probe2`（q35 / 1G / 1 vCPU / OVMF，QMP 4621，VNC 5998，ISO 为上面 r25）→ `READY True`，串口无 PANIC/exception（`build/qmp861-probe2.log`、`build/serial-861.log`）。
- 实拍证据（`.scratch/iso861-*.png`）：
  - `iso861-boot-desktop.png`、`iso861-launcher-store-tile.png`：桌面启动与启动器第 13 项「软件中心」。
  - `iso861-store-featured.png`：推荐分区（音乐/图片/代码编辑器/调试器 + 横幅 + 侧栏角标 2）。
  - `iso861-store-installing.png`：点音乐「安装」后按钮变「安装中」并出现进度条。
  - `iso861-store-featured-after-install.png`：安装完成后音乐离开推荐列表（只剩 3 条）。
  - `iso861-store-rail-tooltip.png`：悬停「已安装」侧栏按钮显示「已安装」气泡 + 手形光标（ADR-862 悬停脏区修复的真实路径）。
  - `iso861-store-uninstall-hover.png` / `iso861-store-after-uninstall.png`：已安装分区里音乐（第 4 条）显示「卸载」，悬停/点击卸载后该条消失、剩 6 条系统应用。
  - `iso861-store-updates.png` / `iso861-store-updateall-hover.png` / `iso861-store-updating.png` / `iso861-store-updates-done.png`：更新页、全部更新按钮悬停、两款同时「更新中」进度条、完成后空态且侧栏角标消失。
  - `iso861-store-search.png`：搜索框聚焦并输入「0」显示无匹配空态（QEMU TCG 下客机时钟约为墙钟 1/11，键盘环只落进首字符；完整搜索字符串由宿主测试覆盖）。
- 说明：QEMU TCG 下 `clock::uptime_micros()` 走客机 TSC，80ms 的 Store 节拍约等于 0.9s 墙钟，因此安装/更新脚本等待 29s / 38s 墙钟才完成；这是 TCG 慢速而非节拍逻辑错误（串口 `clock` 标定 `tsc_hz=3.19GHz`，任务栏在整轮里从 `00:00` 走到 `00:02`）。

## 未验证与边界

- 本轮未跑完整 `aurora.py test` 矩阵、默认 `ktests`、Miri（新增 `aui-store` 已加入 CI Miri 包列表但本机未跑 `cargo +nightly miri`）与 fuzz；`aurora.py check` 与 `aui-store`/`aui-desktop`/`no-default-features` 宿主编译/测试已跑。
- 「插拔式」是**编译期**：独立文件夹 + `store` feature；不是运行期插件热插拔。关闭 feature 时 `App::Store` 枚举位仍在、启动器 tile 13 打不开、正文退化纯底色；若要从工作区彻底移除文件夹，还需同步删根 `Cargo.toml` member、`aui-desktop` 的 optional 依赖/feature、`docs/architecture/crates.toml` 登记与基线/CI 包列表。
- 安装/更新/卸载是内存状态机（与 host-ui 一致）：不写磁盘、不持久化、不下载、不动态装载 ELF、不新增桌面图标/启动器入口；重启回到种子目录；系统内置应用永远不可卸载。真实包管理、落盘与动态装载未做，若需要须另立 ADR。
- 编号说明：并行会话先后占用了 ADR-860（阶段 B 首片）与 ADR-861（阶段 B 第二片），本轮最终取 ADR-862；构建/取证日志与截图文件名沿用 `861`。
- AOCI 索引未更新（AOCI MCP 在本会话不可用）。