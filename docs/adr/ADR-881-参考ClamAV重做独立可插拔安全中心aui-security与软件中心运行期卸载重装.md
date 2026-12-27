# ADR-881：参考 ClamAV 重做独立可插拔安全中心 `aui-security`，并在软件中心实现运行期卸载/重装

状态：已采纳（2026-12-27，用户要求「参考一下这个杀毒软件，改下当前 安全中心 https://github.com/Cisco-Talos/clamav.git；也新建一个文件夹，可以完全卸载、安装」）

- 范围：新增独立 crate `crates/aui-security`（`#![cfg_attr(not(test), no_std)]`、`#![forbid(unsafe_code)]`、零堆、只依赖 `aui-core`）；`crates/aui-desktop` 默认开启 `security` feature 接入（`App::Security = 12`、`APP_COUNT` 12→13、启动器 tile 14「安全中心」、默认窗 `rect(90, 54, 1100, 660)`、最小 `(860, 600)`、`SecurityDraw` 绘制适配器、点击/悬停/滚轮/键盘/`on_ui_key`/`tick`）；`crates/aui-store` 把安全中心条目改为社区可卸载应用并提供 `Store::is_installed(name)`，桌面在软件中心点击卸载/重装完成时同步关闭安全中心窗口并清空全部会话状态。无新 syscall、无新 `unsafe`、不改内核调度/内存/中断语义。
- 参考边界：只参考 ClamAV 的组件划分与概念（`clamscan` / `clamd` / `freshclam` / `clamonacc` / `clamdtop` / `sigtool`，GPLv2，官方文档 https://docs.clamav.net/ ），不复制任何 GPL 代码、不集成 `libclamav`、不联网更新特征库、不扫描真实磁盘字节。界面和文档明示「本地签名引擎原型」；扫描目标为固定 12 项，其中 2 项为内置无害测试样本（`/tmp/eicar.com` 的 EICAR 特征名、`/w/下载/setup_patch.bin` 的合成打包样本名），不包含真实恶意代码。
- 与 ADR-871 的区别：音乐播放器是编译期独立 crate + feature 接入；本轮按用户「可以完全卸载、安装」要求，把安全中心在软件中心做成**运行期**可卸载/重装：卸载即关闭安全中心窗口并清空会话状态，卸载后启动器入口和 `open_app(App::Security)` 改开软件中心，重装完成后不自动打开、再次打开是全新初始状态；`Installing` 不算已安装。

## 背景

- 原 Aurora OS 安全中心只是 `aui-desktop` 里一个静态占位窗口；上游没有独立文件夹，也没有软件中心安装态联动。
- ClamAV 是开源反病毒引擎，核心组件覆盖命令行扫描、守护进程、特征库更新、实时防护、统计与签名工具；其架构适合作为「安全中心」信息架构参考：总览、病毒扫描、隔离区、特征库更新、防护日志、安全设置。
- 既有 ADR-862（`aui-store` 软件中心独立 crate + 默认开启 feature）已经提供社区软件目录、安装/更新/卸载状态机与 80ms 进度推进；ADR-871（`aui-music`）提供了独立 AUI 应用 crate 的接入范式。

## 决策

### 1. 独立 crate `crates/aui-security`

- `Cargo.toml` 仅依赖 `aui-core`，workspace lints；`src/{lib.rs,ui.rs,ui/paint.rs,tests.rs}` 可整体删除；workspace 根 `Cargo.toml` 与 `Cargo.lock` 已加入。
- 模型（`lib.rs`）：固定容量状态机。六页 `Page { Dashboard, Scan, Quarantine, Updates, Logs, Settings }`；扫描类型 `ScanKind { Quick, Full, Custom }`（快速 5 项、全盘 12 项、自定义 `/w` 3 项）；扫描状态 `Idle/Scanning/Done/Stopped`；特征更新状态 `Idle/Checking`，完成后 daily/main/bytecode 三个版本各 +1；隔离区最多 8 条、待处理发现最多 8 条、日志固定 32 条（5 类筛选：全部/威胁/扫描/更新/系统）、6 个设置开关、3 档启发式；`tick(dt_ms)` 每次最多按 600ms 预算推进扫描/更新（快速扫描每 180ms 一项，更新进度每 1280ms 一步）；`Esc` 停止扫描。默认预置 3 条状态日志（最新在前）。
- 组件展示：`clamscan/clamd/freshclam/clamonacc/clamdtop/sigtool` 六项均为展示概念名，不代表已集成对应上游程序。
- UI（`ui.rs` + `ui/paint.rs`）：`SecurityDraw` trait 解耦像素后端，`SecurityCanvas` 在桌面实现；ClamAV 红 `#D23A2C` + 深色侧栏 `#15191F` + 浅色主画布 `#F3F5F8`；`hover_rect/click/wheel/control_rect` 共享同一套布局几何；默认 1098×621 与最小 860×560 内容区六页绘制不越界。
- `crates/aui-security/src/tests.rs` 22 条宿主测试：模型状态、六页导航、扫描/停止/隔离/忽略/恢复/删除/清空、更新版本递增、日志筛选/滚动、设置开关/启发式、滚轮边界、最小窗口布局控件不越界、`MockDraw` 记录式绘制与 `Security` 交互。

### 2. AUI 桌面接入（`security` feature）

- `crates/aui-desktop/Cargo.toml`：`default = ["store", "calendar", "qalc", "music", "security"]`、`security = ["dep:aui-security"]`、optional path 依赖 `aui-security`。
- `lib.rs`：`APP_COUNT` 12→13、`App::Security = 12`（`ALL`/`from_index`/`title`「安全中心」）；`launcher_app(14)` 开启 `security` feature 时为 `Some(App::Security)`，关闭时为 `None`；`Desktop` 持有 `security: aui_security::Security`、`security_tick_ms`、`security_present`；`win_min_size` → `(860, 600)`；`hover_rect_at`/`on_wheel`/`Esc`/`on_key`/`on_ui_key`（上下/PageUp/PageDown 按行滚动日志与隔离区）/`tick`（窗口可见时按真实经过毫秒推进，dt 上限 250ms，并标脏内容区）/`app_click` 全部转发到安全中心。
- `paint.rs`：新增 `SecurityCanvas`（实现 `SecurityDraw`：裁剪/圆角填充描边/文字/图标映射到既有 `Icon`/点击区登记）与 `paint_security`；窗口绘制匹配 `App::Security => paint_security(...)`；关闭 feature 时退化为 `C_BG2` 纯底色，窗口编号与枚举位保持稳定。

### 3. 软件中心运行期卸载/重装联动

- `crates/aui-store/src/lib.rs`：目录中「安全中心」条目由「系统内置 · 0.9.3 / UpdateAvailable / system=true」改为「社区软件 · 1.0.0 / Installed / system=false / category=2 工具」；新增 `pub fn is_installed(&self, name: &str) -> bool`，把 `Installed | UpdateAvailable | Updating` 视为已安装，`Installing | NotInstalled` 不算。
- `aui-desktop` 的同步规则：`security_installed()` 在同时启用 `store` 时读取 `store.is_installed("安全中心")`，未启用 `store` 时恒为可用；`sync_security_install()` 只在「已安装 → 未安装」切换时调用 `close_app(App::Security)`、重置 `Security::new()` 并合并关窗脏区；`store_app_click` 在每次软件中心点击后立即同步（卸载点击当帧关窗并返回覆盖旧窗口阴影的脏区）；桌面 `tick` 在软件中心进度推进后同步（重装完成只恢复可打开，不自动开窗）。
- 卸载后的入口：`open_app(App::Security)` 检查 `security_installed()`，未安装时改开 `App::Store`，不打开安全中心窗口；软件中心重新安装完成后，启动器 tile 14 再次打开安全中心，状态为全新初始值（Dashboard / Idle / 默认开关 / 默认特征库版本）。
- 软件中心条目卸载沿用现有点击即卸载、无确认弹窗的交互；安装中 `is_installed` 为 false，不会提前开放安全中心。

### 4. 测试

- `crates/aui-security`：22 passed（`cargo test -p aui-security --offline`）。
- `crates/aui-store`：22 passed（`cargo test -p aui-store --offline`，含安全中心卸载/重装往返、安装中不算已安装）。
- `crates/aui-desktop/src/tests_security.rs` 新增 5 条桌面集成测试：启动器 tile 14 入口/窗口几何/最小尺寸/六页导航手形光标；六页渲染与局部脏区逐像素等于全屏；总览主按钮启动快速扫描 → 桌面 tick 完成 → 隔离发现 → Esc 停止全盘扫描；滚轮/UI 键边界与设置开关；软件中心卸载 → 立即关窗且脏区覆盖旧窗口 → 状态清空 → 未安装时改开软件中心 → 重装安装中不算已安装 → 安装完成不自动打开 → 再次打开为全新状态。
- 变异证红（均已还原并复绿）：M1 软件中心点击后不合并立即同步的关窗脏区 → 脏区覆盖断言红；M2 去掉 `open_app` 未安装改开软件中心的检查 → 「未安装时不应打开安全中心窗口」红；M3 卸载时不清空安全中心会话状态 → 页面仍为 Scan 红；M4 启动器 tile 14 不映射安全中心 → `launcher_app(14)` 断言红。

## 验证

- 特性隔离：`cargo check -p aui-desktop --offline`、`--no-default-features`、`--no-default-features --features security`、`--no-default-features --features store,security` 均通过。
- 桌面测试（`store,security` 特性）：`tests_security` 5/5 passed；全量 219 passed / 0 failed（`cargo test -p aui-desktop --no-default-features --features store,security --offline`）。
- 最终共享树复测（2026-12-27）：`cargo test -p aui-security --offline` **22 passed / 0 failed**；`cargo test -p aui-desktop --offline` 默认特性 **238 passed / 0 failed**（`build` 外日志 `.scratch/security-desktop-test-final.log`）；`tests_security` 5/5 passed。
- 静态门禁：`python tools/gen_baseline_snapshot.py --write/--check` 为 `tests=1732 fuzz=6 checks=56`；`python tools/aurora.py check` **56/56 ok / 0 failed**（`build/security-check-final.log`），其中 `check-sbom`、`check-sbom-formats`、`check-baseline-packages`、`check-crates`、`check-doc-numbers` 全部通过。
- live ISO（r36，共享工作树快照）：隔离 target `build/target-security` 构建 `--features desktop-ui,ps2-kbd` 内核 **55,326,280 B** sha256 `e47ba53df64b952f0dd5c34816399583f924bf759407e880e9c2f036a7382499`（`build/aurora-security-kernel.bin`）；`.scratch/make_iso_pycdlib_security_r36.py` 生成 `build/release/Aurora-OS-beta-20261227-security-r36.iso` **58,974,208 B** sha256 `fd807f3073e31b39707e67eca4c006929ce99f70a53b868b87b6b48aabb3013d`；`.scratch/qmp_security_r36.py` 在 QEMU/OVMF 从 ISO 启动 `READY True`、串口含 `boot stack: ... pages=64` 与 `desktop-ui: ready`、`has_panic False`（`.scratch/qmp-security-r36.log`、`build/serial-security-iso.log`）。
- 实拍（`.scratch/security-r36-00-desktop.png` … `-17-reinstalled-fresh-settings.png`）：启动器 tile 14 打开安全中心、总览/快速扫描完成/隔离发现/隔离区 1 条/特征库更新/防护日志筛选/安全设置关闭实时防护；软件中心已安装页安全中心卡片「卸载」→ 关闭安全中心窗口并从已安装列表移除 → 点启动器安全中心入口改开软件中心（推荐页出现安全中心「安装」）→ 安装中进度条 → 再次打开安全中心为全新初始总览与默认开启的实时防护开关。
- 实拍发现的视觉缺陷已修：`aui-desktop::paint::security_text` 的 `scale > 1` 文字原先只按 1× 字形墨迹居中，2× 页面标题/侧栏品牌标题偏下约 9px 压住下方副标题；改为按 `scale` 放大墨迹包围盒后垂直居中，并调整侧栏品牌标题/副标题与页头副标题行高。同步把 `aui-security` 日志文本容量收到 `LOG_TEXT_CAP=64` 并按 UTF-8 整字符截断。
- 共享集成启动栈：r36 首轮两次 `#DF` 是 `Desktop::new`/`MonitorState::design_default` 调用链压穿 128 KiB guarded boot stack；共享树 §50（ADR-881 并行桌面改动）把 `kernel/src/memory/mm.rs` 的启动栈 `PAGES` 32→64（256 KiB）后本次 r36 实拍通过，本轮未再改启动栈。

## 边界与未验证

- 安全中心是**会话内本地签名引擎原型**：不集成 `libclamav`、不读取或扫描真实磁盘字节、不联网更新 `freshclam` 特征库、不做真实隔离文件移动（仅内存条目）、不接系统通知或守护进程；所有扫描目标、威胁判定与隔离均为内置演示数据。
- 「完全卸载/安装」按 Aurora OS 当前工程边界实现为**运行期 UI/状态开关**：不删除磁盘上的 crate 二进制或内核镜像文件，重装不执行真实下载/安装，桌面与软件中心共享同一进程内存状态；跨重启持久化未实现。
- 卸载时安全中心正在扫描/更新会被直接中止并清空状态；未做卸载确认弹窗、卸载进度展示或与音乐/日历等其他社区应用的统一运行期联动（本轮只联动安全中心）。
- r36 live ISO 为共享工作树快照，包含并行会话的桌面/内核改动，未提交 git；完整判定表、Miri、fuzz、真机 M7 未跑；实拍仅 1280×800；AOCI 索引未更新（AOCI MCP 工具不可用）。

## 移植入库与实测补记（2026-12-28）

- 本 ADR 在并行工作区原稿编号为 ADR-872（与上游信号片 ADR-872 重号），整理入库时改号为 **ADR-881**；只移植安全中心组，未携带同一旧工作区里的平行音乐稿、旧信号稿与临时工具垃圾。
- 栈容量修正：因 `aui-desktop` 在原 32 页引导 guard 栈上启动出现 #DF（`cr2` 落入 guard 页），`mm.rs` 的 `relocate_to_guarded_stack` `PAGES` 改为 **64**（256 KiB 数据栈）；修后 KVM 启动打出 `desktop-ui: ready`、零异常，默认 ktests **115/115 PASS(33)**。
- 验证：宿主 `aui-desktop` 219/219、`aui-security` 22/22、`aui-store` 22/22；Miri strict `aui-security` **22/22**；官方 `aurora.do_check` **56/56**；`host_tests` 基线更新为 **1711**（35 包）。完整判定表整链未在本片重跑。
