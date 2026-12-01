# ADR-277：宿主 Slint 桌面 UI 第一片

状态：部分采纳（2026-11-28，UI 构建、7 个模型测试、Clippy/Fmt、同尺寸截图与真实点击/拖拽通过；仓库门禁 20/22，剩余为并行内核改动的 unsafe 与 module-interfaces 登记）
关联：ADR-016（host 平台与统一入口）、ADR-096（画面正文只放会话输出）、ADR-102（UI 输入仲裁）、ADR-153（桌面会话未决）、ADR-239（图形设备层）、BACKLOG §604

## 背景

仓库当前没有宿主桌面 UI。guest 侧 `display` 只有 framebuffer 文本、窗口矩形与图形设备能力层，ADR-153 明确把合成器、窗口树和用户输入路由留作独立工作。用户提供 `Aurora Desktop v115(独立文件).html`，要求新建目录并用 Slint 还原。

已实测：设计稿首屏包含极光壁纸、左侧桌面图标、右侧天气/系统/日程小组件、底部悬浮 Dock 与系统栏、文件窗口和终端窗口；主色为 `#2DD4BF`，底色为 `#0B1220`。远端 `origin/main` 为本地 HEAD 的祖先，`git pull --ff-only` 确认已是最新。

## 决策

1. 新增独立宿主二进制包 `crates/host-ui`，包名 `host-ui`，产物名 `aurora-desktop`。它使用 `std`，不依赖 `aurora-kernel`、`capture` 或任何用户态 runtime。
2. 第一片实现设计稿首屏与核心桌面交互：启动台、文件/终端/设置窗口开关、最小化/最大化/关闭、标题栏拖拽、基础终端命令、设置总览/显示/系统页、控制中心、通知中心、电源菜单与退出入口。边缘贴靠、完整设置子页、真实 QEMU/QMP 控制不在本片。
3. Slint 固定为 `1.19.0`，使用软件渲染后端以降低 Windows 宿主验证的不确定性。图标使用仓库内 SVG；壁纸保留 SVG 源文件，但运行时加载预渲染 PNG，避免首帧执行模糊滤镜。
4. Slint 依赖按 `LicenseRef-Slint-Royalty-free-2.0` 路径使用；设置页的“系统与诊断”必须保留 `AboutSlint`，满足顶层可访问的归属要求。UI 包自身许可证仍随 ADR-009b 的项目发布政策确定。
5. 不新增 syscall，不改 `mm/sched/trap`，不改 guest 的日志/画面/输入契约。宿主 UI 的画面不是 guest 产品的像素证据；涉及硬件、存储、网络或签名的结论仍须独立仪器对账。
6. SBOM 门禁的组件身份改为 `(name, version)`。Slint 依赖图包含 `bitflags`、`syn`、`windows-sys` 等多个同名版本，旧实现只按包名比较会产生假红；本次修复不改变许可证策略。
7. 性能预算：时钟只显示分钟，因此每 60 秒更新一次；只保留文件/设置/启动台的 30px 大阴影，小组件/Dock/图标不再使用运行时模糊阴影。首屏验收以 Windows `PrintWindow` 从进程启动到首个非空帧计时，热启动目标 300ms。

## 备选方案

- **并入根 workspace 的普通 UI crate（采纳）**：可被现有 crate/lint/SBOM/基线门禁覆盖，代价是引入 Slint 传递依赖并更新许可证白名单。
- **独立嵌套 workspace 排除在根门禁外**：改动小，但会绕过仓库 crate 登记与 SBOM 纪律，不选。
- **直接改 guest framebuffer/compositor**：会触碰 ADR-153 的未决语义和已实测输入/画面契约，本片不做。

## 影响

正面：获得一个可原生运行、可逐步接 QEMU/QMP 的宿主桌面外壳；内核与用户产物构建链保持隔离。

负面：Slint 传递依赖显著增加编译时间和 SBOM 条目；软件渲染不覆盖 GPU 性能；首屏不是完整桌面系统，未实现的设计稿交互必须在后续 ADR 中逐项关闭。

## 验收与负样本

- `cargo test -p host-ui`：**7/7 PASS**，覆盖初始终端正文、`uname`、`lsdev`、`help`、`clear`、未知命令与实时时钟格式化。
- `cargo build -p host-ui`、`cargo fmt -p host-ui -- --check`、`cargo clippy -p host-ui --all-targets -- -D warnings`：全部通过。Clippy 仅对 Slint 生成模块放行 `unwrap/expect/panic/missing_docs`，手写模型与事件循环仍受 workspace lints 约束。
- 原生 Windows 截图：设计稿与 Slint 均在 1280×800 下复拍；首屏包含极光壁纸、完整 `aurora` 水印、中文桌面图标、500px 玻璃 Dock、系统栏、三张小组件、文件窗口与终端。启动台、控制中心、通知中心、设置总览均有点击截图。
- 真实输入回归：`SendInput` 验证文件窗口最小化/最大化/关闭、Dock 恢复、启动台/控制中心/通知切换；标题栏从 `(150,70)` 拖到 `(270,150)`。截图由 `PrintWindow` 直接读取 Slint 窗口。
- 性能回归：debug 基线首屏约 **390–442ms**、空闲 CPU **12.81%**；优化后 debug 热启动 **265–281ms**、空闲 CPU **4.06%**，release 热启动 **92–127ms**。负样本：恢复 1 秒时钟 CPU 回到 12.81%；恢复 60px 多层阴影首屏回到约 390ms。
- `python tools/aurora.py check`：**20/22**。剩余 `check-unsafe` 与 `check-module-interfaces` 指向并行内核改动的 census/接口登记；UI 自身相关门禁全部通过。
- SBOM 负样本：修复前真实依赖图产生 40 余条同名多版本误报；修复后逐 `(name, version)` 对账，多版本误报消失，最终 `check-sbom` 通过。
- 归属负样本：`AboutSlint` 已在设置总览/系统页保留；当前没有自动归属门禁，删除后需人工验收判红。

## 迁移与回滚

回滚 = 从根 `Cargo.toml` 移除 `crates/host-ui`，删除 `crates/host-ui` 与本 ADR，恢复 `crates.toml`、`Cargo.lock`、SBOM 和基线。内核与用户产物没有依赖本包，不受影响。

## 未决

1. 宿主 UI 与 QEMU/QMP 的连接协议、画面第二仪器与输入回放。
2. 边缘贴靠、启动台动画、控制中心/通知的完整数据源与电源菜单真实系统动作。
3. 设置页除总览/系统关于外的全部子页。
4. UI 包自身发布许可证与分发归属文案。
5. 当前真实输入回归覆盖核心点击与拖拽，但尚未覆盖所有设置子页、滑条拖拽边界和通知数据源。
6. 重新构建后的首次冷启动仍可能达到约 740ms，包含 Windows 文件扫描/缓存因素；性能结论只覆盖热启动与 release，不把冷启动漂移归因于 UI 渲染。
