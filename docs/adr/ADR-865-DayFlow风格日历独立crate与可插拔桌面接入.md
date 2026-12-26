# ADR-865：参考 DayFlow 实现独立可插拔日历 `aui-calendar`

状态：已采纳（2026-12-26，用户要求「参考这个项目，把日历功能进行实现 https://github.com/dayflow-js/calendar.git」）
- 范围：新增独立 crate `crates/aui-calendar`（no_std、零堆、零 `unsafe`，只依赖 `aui-core`）；`crates/aui-desktop` 默认开启 `calendar` feature 接入（`App::Calendar`、启动器 tile 8、默认窗 1040×680、输入/滚轮/UI 键/绘制适配器）；新增 `tests_calendar.rs`；基线/门禁/SBOM/CI 登记；r26 live ISO/QEMU 实拍。无新 syscall、无新 `unsafe`、无浮点、不改内核调度/内存/中断语义。
- 边界：本轮是**会话内日历**（日期运算、农历/节气/节日、固定容量内存日程、月/周/日/年视图与新建/编辑/删除弹窗），**不写盘、不持久化、不读真实 RTC**（今天固定 2026-12-26）；DayFlow 的拖拽改期/缩放与真实第三方日历同步未做。插拔是编译期独立文件夹 + `calendar` feature，不是运行期热插拔。

## 背景

- 参考仓库：`H:\aurora-os\.scratch\calendar-ref`（Shallow clone of `dayflow-js/calendar`）；采用其信息架构：7 个彩色日历分类、左侧迷你月历、顶部「新建 / 日周月年分段 / 搜索」工具栏、月格事件条、周时间网格 + 全天栏、日时间轴 + 右侧迷你月历/农历/议程、年视图 12 小月卡、新建/编辑弹窗；本地 `H:\host-ui-local\host-ui\src\lunar.rs` 已有农历表/节气/节日逻辑，移植为栈缓冲 API 并保留农历小字/日详情农历与节气/节日标签。
- 与软件中心 `aui-store` 保持同一工程边界：独立目录、默认开启的 feature、关闭 feature 时枚举位保留、启动器入口不打开、正文退化纯底色。

## 决策

### 1. 独立 crate `crates/aui-calendar`

- `Cargo.toml` 仅依赖 `aui-core`，workspace lints；`lib.rs` 顶部 `#![cfg_attr(not(test), no_std)]`、`#![forbid(unsafe_code)]`、`#![allow(missing_docs)]`；目录 `src/{lib.rs,lunar.rs,ui.rs,tests.rs,ui/tests.rs}` 可整体删除。
- 模型（`lib.rs`）：`CAL_COUNT=7`、`EVENT_CAP=96`（种子 58 条 + 38 个新建空位）、`TITLE_CAP=48`、`QUERY_CAP=32`、`TODAY=Date{2026,12,26}`；`View::{Day,Week,Month,Year}`、`CAL_NAMES`、`WEEKDAY_NAMES`、`VIEW_NAMES`；`Date` 日期运算；`Event` 固定标题缓冲；`Calendar` 固定容量状态机：7 分类过滤、视图/光标/选中日、`navigate`、`goto_today`、`select_date`、`search` 聚焦/查询/清除、`open_new/open_edit/save_edit/delete_edit/cancel_edit`、`click` 命中、`key`（弹窗标题输入/Enter 保存/Esc 取消、搜索输入/Esc 失焦、N/T// 快捷键）、`handle_ui_key`（方向键/PageUp/PageDown/Home）、`wheel`、`hover_rect`。
- 农历（`lunar.rs`）：从 host-ui 移植 1900–2100 农历表与节气/节日表，改为无堆栈缓冲 API（`day_name/month_name/label/detail/weekday/solar_term`），不引入 `String/Vec`；自测覆盖农历日、腊月/冬月、闰月、节气、公历/农历节日与星期。
- UI（`ui.rs`）：`Layout`（侧栏 196、工具栏 46、标题行 44/日视图 58、周星期行 30、月星期行 24、全天栏 30、右侧面板 232、时间刻度槽 56、迷你月历高 170、弹窗 420×376）；`Hit` 命中枚举；`CalendarDraw` trait 解耦像素后端；`paint` 绘制月/周/日/年与弹窗；`hit_at` 命中；所有控件可点击区经 `clickable` 登记并由裁剪后的矩形交回桌面。月视图 6×7 月格含农历小字、最多 3 行事件条（窄格自动 `…` 截断）与 `+N more`；周视图 08:00–20:00 网格 + 全天栏；日视图时间轴 + 右侧迷你月历/农历/议程；年视图 4×3 小月卡（含事件圆点）；弹窗含标题输入、7 色分类、日期步进、起止时间 ±30min、全天、删除、取消、保存、遮罩点击取消。

### 2. AUI 桌面接入

- `crates/aui-desktop/Cargo.toml`：`default = ["store", "calendar"]`，`calendar = ["dep:aui-calendar"]`，optional 依赖。
- `lib.rs`：`APP_COUNT=11`、`App::Calendar=10`、`ALL/from_index/title("日历")`；启动器 `LAUNCHER_APPS[8]` 在开启 feature 时打开；默认窗口 `rect(120,70,1040,680)`、最小 `(860,600)`；`hover_rect_at` 走 `Calendar::hover_rect`；`on_wheel` 把 AUI 滚轮方向映射为 `Calendar::wheel(+/-1)`；`on_key` 在焦点为日历且 Esc 时先交给 `Calendar::key(0x1B)`（关闭弹窗或搜索失焦），普通键/N/T// 走 `Calendar::key`；`on_ui_key` 转发 `Calendar::handle_ui_key`；`calendar_app_click` 转发 `Calendar::click` 并在变化时返回 `content_rect(App::Calendar)`。
- `paint.rs`：`calendar_palette` 映射 AUI 主题 token；`CalendarCanvas` 实现 `CalendarDraw`（填充/圆角描边/左中右对齐文字裁剪/图标映射 Plus/Search/Check/ChevronLeft/ChevronRight/CloseGlyph/Trash/裁剪/可点击登记）；`paint_window` 调度 `App::Calendar => paint_calendar`；关闭 feature 时 `paint_calendar` 退化为纯底色。
- feature 组合 `cargo check -p aui-desktop`（默认）、`--no-default-features`、`--features store`、`--features calendar` 均 EXIT 0。

### 3. 测试

- `crates/aui-calendar` 28 条宿主测试：模型 11 条（种子/日期/视图导航/过滤/搜索/弹窗新建编辑删除/滚轮/键盘/命中）+ UI 记录式测试 13 条（月/周/日/年结构、事件截断、农历小字、点击选日/切月/打开弹窗/删除/遮罩取消、悬停区、文本不越界）+ 农历 4 条。
- `crates/aui-desktop/src/tests_calendar.rs` 3 条接入测试：
  1. `calendar_launches_from_launcher_with_dayflow_window_geometry`：启动器 tile 8、1040×680/最小 860×600、content rect、侧栏 bg1/正文 bg2/强调色/分类色像素；可经 `AURORA_CAL_DUMP_DIR` 导出整屏 PPM。
  2. `calendar_views_search_modal_keyboard_and_wheel`：日周月年切换、搜索聚焦/键入/Esc 失焦、新建弹窗保存、N/Esc 取消、悬停手形/离开箭头、滚轮切上月、方向键导航；每步局部脏区重绘与全屏逐像素一致，并导出月/周/日/年/弹窗实拍。
  3. `calendar_feature_off_returns_none_for_launcher_tile`（feature 关闭断言）。
- `tests.rs` 同步 `APP_COUNT 10→11`、默认窗口几何、启动器 tile 8/9 feature 断言。

## 验证

- 还原后宿主测试：`cargo test -p aui-calendar --offline` → **28 passed / 0 failed**（`build/test-calendar-final.log`）；`cargo test -p aui-desktop --offline` → **204 passed / 0 failed**（`build/test-desktop-final.log`）。
- 基线：`tools/gen_baseline_snapshot.py` 的 `PACKAGES` 加 `aui-calendar`（当前 29 包，含并行会话 `host-pcp`）；`.github/workflows/s1.yml` 宿主测试与 Miri 行加 `-p aui-calendar`；`docs/BASELINE.md` host_tests 更新为 **1586**；`--write/--check` → `tests=1586 fuzz=6 checks=56`（`build/baseline-calendar.log`、`build/baseline-check.log`）。
- SBOM：`docs/release/sbom.json` 重生成（workspace 45→46含并行 `host-pcp` 的 45；加入 `aui-calendar` 后 46，external 48 不变，保留既有 image 摘要字段），`sbom.spdx.json`/`sbom.cdx.json` 重生成（`docs/release/sbom.{json,spdx.json,cdx.json}`）。
- 门禁：`python tools/aurora.py check` → **55/56**（`build/check-calendar2.log`）；唯一红项 `check-unsafe` 来自并行会话未提交的 `kernel/src/memory/mm.rs` U2 63→65 未同步 census（本轮无新增 `unsafe`，`crates/aui-calendar` 为 `#![forbid(unsafe_code)]`）；`check-crates` 已绿。
- 变异证红（临时改 `crates/aui-calendar/src/{ui,lib}.rs` 后逐字节还原，均 EXIT 101）：
  - M1 侧栏底色 `pal.bg1 → pal.bg2`：`calendar_launches_from_launcher_with_dayflow_window_geometry` 像素断言红。
  - M2 `Hit::View(i)` 一律切到 `View::Month`：`aui-calendar` 视图切换测试红。
- 视觉实拍（宿主 1280×800，经 `AURORA_CAL_DUMP_DIR=H:/aurora-os/.scratch` 导出并转 PNG）：`.scratch/calendar-{month,week,day,year,modal}.png`。

## r26 ISO 实拍（QEMU/OVMF）

- 构建：`python tools/aurora.py image --features live-iso,desktop-ui` → 内核 ELF **52,697,208 B**，sha256 `cdbb37982fbc3c10bfcae3ce7613d457ee0dd0aa0f8d92b228b0e4afce0e495b`（`build/image-865.log`）；固定到 `build/aurora-865-kernel.bin`，用 `.scratch/make_iso_pycdlib_r26.py`（私有暂存 `build/iso865-root`）生成 `build/release/Aurora-OS-beta-20261226-calendar-r26.iso` **56,346,624 B**，sha256 `c8441ad93da145ed4912f9d852f27486a16c0d70fe7cc0d69802735cd2ca55f5`（`build/iso-865.log`）。
- 运行：`.scratch/qmp865_local.py run`（q35 / 1G / 1 vCPU / OVMF，QMP 4625，VNC 5999，ISO 为上面 r26）→ `READY True`，串口 `desktop-ui: ready`，无 PANIC/exception（`build/qmp865-run.log`、`build/serial-865.log`）。
- 实拍证据（`.scratch/iso865-*.png`）：
  - `iso865-boot-desktop.png`、`iso865-launcher-calendar-tile.png`：桌面启动与启动器第 9 项「日历」。
  - `iso865-calendar-month.png`：月视图（侧栏 7 分类、左侧迷你月历、6×7 月格含农历小字/事件条/`+2 more`、今日 26 高亮）。
  - `iso865-calendar-week.png`：周视图（周六 26 高亮列、全天栏、08:00–19:00 时间网格与事件块）。
  - `iso865-calendar-day.png`：日视图（时间轴 + Aurora Release 全天条 + 右侧迷你月历/农历「冬月十八」/四条议程）。
  - `iso865-calendar-year.png`：年视图（4×3 小月卡，12 月含事件圆点与今日 26 高亮）。
  - `iso865-calendar-modal.png` / `iso865-calendar-modal-title.png`：新建日程弹窗（标题输入框、7 色分类、日期/起止时间±30min/全天/取消/保存），键盘注入 `n` 后标题框显示 `n`（QEMU TCG 下后续按键未落进，与 r25 观察一致）。
  - `iso865-calendar-search.png`：点击搜索框后聚焦；QEMU TCG 下 `a` 键注入未落进输入框（与 r25 键盘环落字慢一致），搜索输入/过滤/失焦由宿主集成测试覆盖。
- 说明：窗口默认 1040×680（y=70）下缘与 Dock 局部重叠，月视图第 6 行与年视图最后一排月卡底部被 Dock 遮挡，与现有 Monitor 等窗口几何一致（未改几何）。

## 未验证与边界

- 日程只存在内存中：不落盘、不持久化、不读真实 RTC（TODAY 固定 2026-12-26），重启回到 58 条种子；标题键盘输入只支持 ASCII 0x20..=0x7E。
- DayFlow 的拖拽改期/拖拽缩放、跨天事件条、真实日历同步/导入导出、多时区/循环规则、通知提醒未实现；月/周视图窄事件标题按宽度截断显示 `…`。
- 本轮未跑完整 `aurora.py test` 矩阵、Miri、fuzz 与真机；ISO 实拍中搜索框键盘输入未成功落字（宿主测试覆盖），未在真机验证。
- AOCI 索引未更新（AOCI MCP 在本会话不可用）。
- 编号说明：并行会话已占用 ADR-863（阶段 B 第三片）与 ADR-864（阶段 B 第四片，`crates.toml` 注释可见），本轮取 **ADR-865**。
