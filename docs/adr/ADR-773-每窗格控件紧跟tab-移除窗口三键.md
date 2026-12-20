# ADR-773：每扇窗格的 +/∨ 紧跟会话 tab 右侧——移除右上角窗口三键

状态：已采纳（2026-12-21；WSL `framebuffer` 182/182、`check` 57/57、QEMU/QMP 与 VMware 内启动目视实测；全量矩阵、Miri/CI 未验证）
日期：2026-12-21
关联：ADR-772（平铺分屏贴顶标签栏、去掉独立全局顶栏）、ADR-771（分屏窗格自带标签条）、ADR-770（多会话平铺分屏）

## 1. 背景

ADR-772 把平铺分屏做成整屏格网、每扇窗格各自贴顶标签栏，但把 `+`/`∨` 与窗口三键（`—` `□` `×`）
统一画在顶行最右端。用户对上下分屏上窗格顶行截图后反馈：

> 这两个一直在 会话tab右边， 分栏的 窗口也有； 右边的最小化 最大化 关闭 不要了

即 `+`/`∨` 应当始终紧跟在**各自窗格自己的会话 tab 右边**（单会话与分屏每个窗格都要有），
并且右上角的最小化/最大化/关闭三键不再显示。

## 2. 决策

1. **去掉右上窗口三键**：*显示与命中*都不再提供最小化/最大化/关闭。`BarLayout::of` 的
   `strip_r` 从 `cols - 3*BTN_W` 改为 `cols`，标签栏右侧不再为窗控留位；删除 `btn_hit`、`paint_tiled_chrome`
   和 `tiled_plus_left/tiled_chev_left/tiled_tab_limit_px/tiled_ctrl_hit`；`hit_test` 不再对顶栏右侧
   返回 `Hit::Min/Max/Close`。`tab_bar` 的全局标签条不再绘制窗控与窗控 hover；`paint_pane_tab`
   的右边界夹取也去掉。遗留的 `Hit::Min/Max/Close`、`paint_title`、`win_buttons` 仅留给浮窗路径，
   主标签栏和平铺路径均不绘制、不命中。
2. **每扇窗格各自一组 `+`/`∨`**：新增 `pub fn pane_ctrl_left(rects, i) -> Option<(plus_left, chev_left)>`：
   以该窗格 `x0 = r.x * CELL_W`、`tab_w = min(PANE_TAB_CELLS*CELL_W, pane_w)` 计算，
   `plus_left = x0 + tab_w + 4`，`chev_left = plus_left + 32`；放不下（`chev+28 > x0+pane_w`）时返回
   `None`，不画也不命中。1280×800 左右 2 扇实测：左窗格 `(108,140)`、右窗格 `(748,780)`；
   上下分屏下窗格 y 起点为 399，控件 y 居中于该窗格 38 px 标签栏。
   新增 `pub fn tiled_ctrl_at(rects, x_px, y_px) -> Option<(usize, u8)>`（返回 `(槽号, 0=+/1=∨)`），
   命中盒各 28×28 px；`tiled_hit` 先判 `tiled_ctrl_at`（`+`→`Hit::NewTab`、`∨`→`Hit::Layout`），
   再判窗格 tab `×`，其余落在窗格内为 `Hit::Body`。
3. **绘制同源**：新增 `Term::paint_pane_ctrl(f, rects, i, ctrl)`，`ctrl=0` 普通、`1` 为 `+` hover、
   `2` 为 `∨` hover；`main.rs::tiled_frame` 在 `paint_pane_tab` 后逐窗格绘制，按 `tile_ctrl`
   决定当前窗格悬停态；不再调用 `paint_tiled_chrome`。
4. **接口精简**：`paint_pane_tab`、`tile_tab_close`、`tiled_hit` 去掉 `fb_w` 参数；
   `bar_only`/`menu_only`/`repaint` 等单会话路径同步去掉窗控参数使用。
5. **平铺菜单锚定到被点的 `∨`**：`main.rs::LiveTerm` 新增 `tile_ctrl: Option<(u8,u8)>` 与
   `menu_anchor: u64`。`tick` 在平铺模式用 `tiled_ctrl_at` 更新每窗格控件悬停并单独重绘标签栏；
   `Hit::Layout` 打开菜单时用 `tiled_ctrl_at`→`pane_ctrl_left` 取该 `∨` 左缘作为 `menu_anchor`。
   `tiled_menu_rect(cols, n_rows, anchor_px)` 的 x 列改为 `(anchor_px / CELL_W).min(cols - MENU_W).max(1)`，
   `tiled_menu_hit`、`menu_row_tiled`、`menu_panel_tiled` 全部增加 `anchor_px` 参数，绘制与命中同源。
6. **文档与接口登记**：`docs/architecture/module-interfaces.toml` 删除 4 个已删符号、登记
   `fbcon::pane_ctrl_left` / `fbcon::tiled_ctrl_at`；AUI 文档更新为 `fbcon.rs` **3 705 行 / 74 个 `pub fn`**。

## 3. 判据与负样本

- `ktests/display/mod.rs::t_tile_geom` 新增/更新判据（160×42 整屏格网，左右 2 扇）：
  - `pane_ctrl_left(&lr,0)==Some((108,140))`、`pane_ctrl_left(&lr,1)==Some((748,780))`（`贴tab`/`右贴tab`）；
  - 左右窗格各自 `plus+14` / `chev+14` 命中 `Hit::NewTab` / `Hit::Layout`，且 `tiled_ctrl_at` 返回
    `Some((0,0))/(0,1)` 与 `(1,0)/(1,1)`；
  - 原右上窗控三键位置 `1280-23` / `1280-69` / `1280-115`, y=19 全部命中 `Hit::Body`（`无窗控`）；
  - 菜单锚：`tiled_menu_rect(160,5,x0).0 == x0/8`、`tiled_menu_hit(160,5,x0,62,x0)==Some(0)`（`菜单锚`/`菜单行`）；
  - `tile_tab_close` 改为 3 参，窗格标签关闭 `×` 与空白标签正文命中原判据保留。
- 变异证红：
  1. 把 `pane_ctrl_left` 的 `plus_left` 从 `+4` 改为 `+40` → `build/run-218.log`：
     `贴tab=false 右贴tab=false ⇒ false`、`t_tile_geom -> failed`、`verdict: FAIL`；
  2. 在 `tiled_hit` 临时让 `x>=1150 && y<38` 返回 `Hit::Close` → `build/run-220.log`：
     `无窗控=false ⇒ false`、`t_tile_geom -> failed`、`verdict: FAIL`。
  两次变异后均从仓库副本还原 `fbcon.rs`（sha256 与源一致）。

## 4. 验证

- WSL `CARGO_INCREMENTAL=0 python3 tools/aurora.py build --features live-iso`：0 warning，
  内核 34,645,944 字节，sha256 `3e5161a4e76c98b9696a862484eccd2509b825f726f3a06c4297392136e35abb`。
- `run --features framebuffer --accel kvm --timeout 240` → `build/run-217.log`：
  `tilegeom: 左右2=true 上下2=true 三扇=true 四扇=true 退化回退=true 命中左=true 右=true 边界左=true 右=true 顶=true 关×左=true 右=true 外=true 正文=true 控件+=true ∨=true 右控件+=true ∨=true 贴tab=true 右贴tab=true 无窗控=true 标签=true 关×=true 菜单锚=true 菜单行=true ⇒ true`；
  `ktests: total=182 passed=182 failed=0`，`verdict: PASS`，`判定=PASS qemu_rc=33`。
- WSL `check` **57/57 ok**（`/tmp/check-773c.log`）。
- 最终 ISO：`build/release/Aurora-OS-beta-20261221-vscode3.iso`，38,610,944 字节，
  sha256 `8a70a9d9a8db44bc9bf3b76bed1f6de3833b7bba7f472c9815ae17dc61cad6b3`（卷标 `AuroraOS_BETA`）。
- QEMU KVM + OVMF 无盘 live-iso + QMP（`.scratch/qmp_vscode3_test.py`）：
  - `v3-0-initial.png`：左右两扇各自的标签栏紧跟 `+`/`∨`（左 `会话1 × + ∨`、右 `会话2 × + ∨`），
    屏幕最右端不再有窗口三键；中央 1 px 竖线贯穿到底；
  - `v3-4-menu.png`：点击右窗格 `∨` 后菜单锚定在该 `∨` 下方（x≈776 px），不再贴屏幕最右端；
  - `v3-5-vertical.png`：菜单选“上下分屏”后上下两扇各自在顶行/ y=399 起带 tab + `+`/`∨`，无全局顶栏、无窗控；
  - `v3-6-after-close.png`：点下窗格标签 `×` 关闭会话 1 后回退单会话全局标签条，仍无窗口三键；
  - `v3-7-after-plus.png`：单会话 `+` 新建会话并恢复上下分屏。串口证据 `.scratch/vscode3-serial.txt`：
    `分屏: 点击窗格 1 ⇒ 聚焦`、`分屏: 点击窗格 0 ⇒ 聚焦`、`菜单: 开=true`、`菜单: 分屏方向=上下 ⇒ 关`、
    `窗口: 关闭会话 1 终止任务=true …`、`mouse: 点击 x=260 y=20 命中=新建标签`。
- VMware Workstation Pro 实测：先把 VM 停机，再将 VMX 光驱切到 `Aurora-OS-beta-20261221-vscode3.iso`
  并启动（VMware 停机时会回写运行时配置，热改 VMX 会被覆盖），窗口截图 `.scratch/vmware-vscode3.png`：
  每扇窗格的标签后紧跟 `+`/`∨`，右侧无最小化/最大化/关闭三键。
- 尚未验证：4 会话逐窗格截图、窗格 `×`/`+`/`∨` 悬停高亮连拍、全量 `aurora.py test` 矩阵、Miri、CI；
  AOCI 索引未更新（AOCI MCP 本会话不可用）。