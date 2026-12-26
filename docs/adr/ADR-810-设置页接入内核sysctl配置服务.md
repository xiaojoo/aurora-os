# ADR-810: 设置页接入内核 sysctl 配置服务

状态：已采纳（2026-12-24，ADR-796/800 之后续；BACKLOG 本轮新增条目）

关联：ADR-796（AUI 系统桌面）、ADR-800（no_std / 零堆 / 无 GPU 约束下的设置界面实现）、ADR-392/781（输入事件与滚轮）

## 背景

AUI 设置界面的 12 个主页面 / 9 个二级页面此前全部是 `aui-desktop` 进程内状态
（`SettingsUi` / `OverviewState`），点击与滑块只改绘制状态：输入页的指针速度、
主按键、自然滚动不会影响内核 PS/2 鼠标驱动或桌面滚轮方向；系统诊断页的
「处理器 8 核 / 内存 16 GB」是设计稿占位值。用户要求把设置页功能接到
Aurora 系统内核接口上，缺少的接口要开发。

`desktop-ui` 档的 `Desktop` 运行在内核态（`kernel/src/main.rs::desktop_ui_loop`），
不存在 ring3 syscall 边界；AGENTS 协议要求新增 syscall 号前先停下询问，因此本轮
不新增 syscall 号、不改既有 ABI，而是在内核内新增独立配置服务模块。

## 决策

1. 新增内核逻辑模块 `sysctl`（`kernel/src/sysctl.rs`），作为设置项的内核控制面：
   - **零堆、零锁、零 unsafe**：每个字段一枚独立原子量（bool/u8/u16/u32），
     单字段读写不撕裂；不提供跨字段事务，桌面循环是单写者。
   - 18 组强类型快照：`DisplaySettings`、`SoundSettings`、`InputSettings`、
     `NetworkSettings`、`WifiSettings`、`VpnSettings`、`FirewallSettings`、
     `PowerSettings`、`StorageSettings`、`OverviewSettings`、`AppsSettings`、
     `ApplistSettings`、`AccountSettings`、`UsersSettings`、`PoolSettings`、
     `TimeSettings`、`AccessSettings`、`UpdatesSettings`，全部派生
     `Copy + Debug + PartialEq + Eq`，不依赖 UI 类型。
   - 写入先整组校验（千分比 ≤1000、选项下标/位图边界、备份分钟 ≤1439）再落盘；
     越界返回 `SettingError(&'static str)` 且不产生半写状态、不静默夹取。
   - 仅 `apply_ui_snapshot` 在 `desktop-ui` 特性下做 `SettingsUi + OverviewState`
     → 18 组内核快照的映射（先校验全部组，再写入）。
2. 桥接方式：`aui-desktop` 新增 `settings_rev` 修订号（设置点击/下拉回写/滑块
   拖动后自增）与只读快照访问器；`desktop_ui_loop` 发现修订号变化即调用
   `sysctl::apply_ui_snapshot`，不轮询全量差分、不分配内存。
3. 真正接入运行期消费者的组：
   - `input`：`pointer_speed_permille` → 内核 `input::mouse` 新增的
     `set_pointer_speed_permille`（设置页默认 550=1.0×，0=0.5×，1000=1.5×，带跨包
     亚像素余数，`scale_pointer_axis` 纯函数在 `sysctl` 内供驱动与用例共用）；`primary_button_left`
     → `mouse::set_primary_button_left`（ISR 内 `map_primary_buttons` 交换 bit0/bit1，
     中键保留）；`natural_scroll` → 桌面循环用 `sysctl::apply_wheel_delta` 反转
     `mouse::take_wheel()` 的增量后再交给 `desktop.on_wheel`。
   - `SystemInfo`：`Desktop::apply_system_info` 接收内核回填的真实 `cpu::online_count()`、
     `mm::total_frames()` / `mm::free_frames()`（折算 MiB），系统诊断页动态格式化；
     `desktop_ui_loop` 启动时回填一次、之后每秒（uptime 秒变化）刷新。
     CPU 在线数与帧账本是内核事实；`SystemInfo::design_default()` 只用于宿主测试/首帧。
4. 其余组（声音、网络、防火墙、电源、时间、辅助功能等）由 `sysctl` 提供已校验的
   内核配置面并保持与设置页同步；在没有对应硬件/驱动（如 HDA）前不伪造运行效果。
   `SoundSettings` 等是给后续驱动/服务读取的稳定接口，不等于「已能出声/已联网过滤」。
5. 不新增 syscall 号、不改分派表、不改锁序、不新增 unsafe、不新增 heap 分配、
   不改日志契约。模块登记同步更新 `module-interfaces.toml` 与 `module-dependencies.md`。

## 备选方案

- **新增 `SYS_SYSCTL` 系统调用**：需要新增 syscall 号并修改 ABI/门禁与用户态 ABI
  清单；协议要求先停下询问，且 `Desktop` 已在内核态，绕道 ring3 只增加拷贝与
  ABI 冻结成本。本轮不选；未来 ring3 应用需要读写配置时可另立 ADR 包装本模块。
- **把设置状态直接提升为全局并让驱动读 `aui-desktop` 类型**：会让 HAL 依赖 UI crate，
  破坏模块依赖方向且不可在无桌面档复用。未选。
- **给每个 UI 字段加回调函数指针**：需要动态分发且增加空回调路径；修订号 +
  整组快照映射更简单、可测，失败整组拒绝。未选。

## 影响

- 正面：设置页的输入配置开始真正改变内核鼠标/滚轮行为；系统诊断页显示真实内核
  CPU/内存数据；所有持久设置项有了统一、可校验、可被其他内核模块查询的接口。
- 负面：当前快照同步是「UI 状态 → 内核配置」单向，内核侧外部修改不会自动回写
  已渲染 UI；`SoundSettings` 等尚无硬件消费者，属于配置面先行。
- 不改变既有默认行为：指针速度 550=1.0×、主按键左、自然滚动关时，`scale_pointer_axis`
  与 `map_primary_buttons` 均为恒等（默认 550 特意选为 1.0×，避免已有指针脚本/手感漂移）。

## 验收与负样本

- 宿主测试 `cargo test -p aui-desktop`：新增 `settings_revision_and_snapshot_track_click_and_slider_drag`
  （点击/拖动推进修订号、快照读回、松手不推进）与 `system_info_bridge_updates_diagnostics_and_repaints`
  （诊断页回填脏区与像素变化、相同快照不产生脏区）。
- 内核用例 `t_sysctl_settings`（`kernel/src/ktests/diag/sysctl.rs`）：S1 默认/写读回、
  S2 三组越界拒绝且不污染旧值、S3 缩放 0.5×/1×（550）/1.5× 与余数守恒及负方向、S4 主按键
  交换、S5 滚轮反转与 `i32::MIN` 不溢出；结束时恢复默认值。
- 负样本形状：把 `scale_pointer_axis` 改成 `delta` 直通 → S3 红；去掉 `map_primary_buttons`
  交换 → S4 红；越界校验改成静默夹取 → S2 红；`apply_wheel_delta` 用裸 `-raw` → S5 红。
- 构建验证：`cargo build --target x86_64-unknown-none -p aurora-kernel --features live-iso,desktop-ui`；
  门禁 `python tools/aurora.py check`。QEMU 实拍验证与 ISO 重打包读数见 BACKLOG。

## 迁移与回滚

旧调用点不需迁移：设置页的点击/拖动状态机保持原样，只在入口处推进修订号；
`Desktop` 的公开构造与事件方法签名不变。若需回滚，移除 `desktop_ui_loop` 的修订号
同步块与 `SystemInfo` 回填即可恢复纯 UI 状态；`sysctl` 与鼠标纯函数可独立保留。

## 未决

- 声音/网络防火墙/电源/更新/存储池等组尚无对应硬件驱动或后台服务消费，不能宣称
  「已生效到硬件」；HDA 波形、真实防火墙程序装载、断电持久化仍需各自 ADR。
- 设置持久化（跨重启保存）尚未实现，当前配置只在本次内核运行期有效。
- 真实指针速度带来的手感、真实主按键交换在 QEMU 实拍中需再确认；真机 M7 仍未验证。
- 键盘重复延迟/速度、辅助功能（减少动画/指针大小/高对比度）、时间显示格式等
  字段只进入内核配置面，尚未接对应渲染/输入消费者。