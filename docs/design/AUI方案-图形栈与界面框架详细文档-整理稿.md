# Aurora OS 图形栈与界面框架(AUI)方案详细文档

> 本文件是 AUI 方案(草案 V1.1,见同目录《AUI方案-Slint可行性验证与自研轻量UI-草案.md》)的结构化整理稿。
> 完整版(含排版、表格、提示框样式)为 docx 格式,原件见会话工作区;本文件为可在仓库内检索/diff 的 Markdown 纯文本版,内容与 docx 版一致。
> 状态:**草案 / 待使用者批准**(与原始草案状态一致,§12 的未决事项见同目录《AUI方案-待裁决清单.md》,其中大部分已由使用者裁决,详见该文件)。
> 版本:V1.1 整理版(2026-12-05)

---

## 0 摘要、范围与证据等级

### 0.1 一页纸摘要

本文档整理 Aurora OS 图形用户界面(GUI)方向的技术方案,基础材料是《AUI 方案草案(含可选安装)V1.1》(2026-12-04 依据实测与事故重写),并与仓库当前代码逐条核对。核心结论如下:

- **现状(实测)**:内核侧已有帧缓冲(含双缓冲 present)、PS/2 键鼠、文本控制台;用户态目前只有 SYS_FB_TEXT(44)、SYS_FB_CLEAR(45) 两个已实现的显示号。SYS_INPUT_*(56–59)已声明。**【ADR-533 更正】四条全部已实现**（user.rs:6201-6204 四条都有真实臂；旧文写的「全部 → nosys()」已过期）。
- **L0 真正的缺口不是 syscall 数量,是三块地基**:可共享的大块像素内存、跨进程句柄传递、事件通知。三者现有原语容量/通道都不够,必须先补,否则后续里程碑无法开工。
- 界面上两条线并存:线 A 保留 Slint 做 no_std 可行性验证(不进主线);线 B 自研 AuroraUI 是长期路线。两线共用窗口缓冲协议。
- "每窗口独立缓冲"决定了预览能不能做:Dock 悬停预览、Alt-Tab、最小化动画在"每窗口一块缓冲"的架构下是缩放合成;在"单窗口内画所有东西"的架构下做不到。
- "CLI 是完整产品、GUI 是可选层"成立,但落地位置要从内核 main.rs 改到用户态 user/init + host-svc:实测服务监督器与 MAX_SVCS=4 都在 user/runtime/src/supervise.rs,内核只负责把 /init 装起来并 spawn。
- 本文档要拍板的是 §12 的 15 个点,其中前 4 个(范围变更、像素缓冲方案、句柄传递方案、事件通知方案)是硬前提——不拍板,后面所有里程碑都无法开工。**此 4 项及其余 11 项裁决结果见同目录《AUI方案-待裁决清单.md》。**

### 0.2 范围与边界

**本文覆盖**:
- 目标与非目标;现状盘点(每条标实测出处)
- L0 前置三块地基(§2);系统层 L0 设计(§3)
- 可选安装与启动目标 cli/gui(§4);与既有约定对齐(§5)
- 线 A:Slint no_std 最小可行性验证(§6,不进主线)
- 线 B:AuroraUI 自研轻量 UI(§7,长期主线);控件与组件拆分规范(§8)
- host-ui 的迁移拆分(§9);里程碑、判据与负样本(§10);风险与红线(§11);未决事项(§12)

**不碰的东西**:
- mm / sched / trap 的既有语义(AGENTS.md 硬约束 1)。注意:§2 要动 VMO/映射的容量与对象形状,那是"新增对象"而不是"改既有语义",但必须走 ADR 并重做容量基线——这不是可以顺手的改动。
- display/fbcon.rs 的现有行为与日志契约(S6b 冻结契约的载体,保留不重写);CLI 形态下它就是控制台。
- qoder 在做的块层、AuroraFS 写路径(23 号)。
- 完整 pkg、installer、可写根文件系统(总设计 §4.21 列为后期):§4 首期只用只读的、构建期决定的安装形态。

**非目标**:
- GPU 加速与 3D、Wayland/X11 协议兼容、多显示器、触摸与手写、无障碍完整实现(只留接口)、输入法完整实现(只留接口,**注:输入法范围已在裁决中扩大为必须有拼音候选框,见待裁决清单第9条**)、网页内核、音视频解码。
- 不做内核态合成器——合成器是用户进程,内核只做"受限的显示提交"。
- 不做 GPU 显存管理(没有 GPU 加速,就不需要 dma-buf;但接口形状要留得下它)。
- 不做多 GPU / 多扫描输出。

### 0.3 证据等级与数字来路约定

按仓库 AGENTS.md 的权威优先级:已采纳 ADR 与有测试证据的事实 > V1.2 强制规范 > 架构规范的目标设计 > 建议。本文档内每条结论标注来源属性:

| 标注 | 含义 | 处理方式 |
|---|---|---|
| 【实测】 | 给出文件路径与行号/日志依据 | 可直接作为设计前提 |
| 【推断/建议】 | 未验证的设计提议或估算 | 需要验证才能升级为前提 |
| 【待裁决】 | 方案草案中列出但未拍板 | 见待裁决清单,需使用者批准 |

行数口径统一用 wc -l(即文件末尾换行数);不用 split("\n") 的口径,两者会差 1。引用任何"未做"之前必须 grep 一遍——仓库里已经出现过"文档说未接链,实测已经接了"的情况(ADR-170 的 QMP screendump 判据)。

数字引用须写清来自哪一跑/哪份日志/哪个文件;拆不开的差值显式写"不归因"。**本方案不是授权:任何代码改动都要先经使用者批准并有 ADR。**

---

## 1 现状盘点(逐条实测)

### 1.1 内核侧实测能力表

| 能力 | 今天有什么 | 出处 |
|---|---|---|
| 帧缓冲映射 | memmap 的 Framebuffer 物理段走 hw::MmioRegion：PAT5=WC 就绪时 `PageFlags::MMIO_WC`（写合并，用于线性显存），未就绪退回 `PageFlags::DEVICE`（PCD/UC-）；均不缓存/不可执行/不给用户态（ADR-769） | display/frame.rs:5-7 |
| 双缓冲 | `enable_double_buffer()` 开启双缓冲，`present_checked()` 按脏矩形提交，失败保留待提交区域 | frame.rs:188/212 |
| 像素写入 | put / put_raw / put_mix(alpha 15级) / put_alpha(alpha 8位) / fill / get | frame.rs（**599 行**，22 个 pub fn，2026-12-31 源码计数） |
| 文本控制台 | Term:字符网格8×19、标题栏、标签页、菜单、设置面板、指针、WinRect/hit_test/win_hit、默认单窗全局标签条、右键选中 tab 才分屏的可嵌套 LayoutTree（左右与上下可同时存在，split_leaf/remove_pane/layout_rects，ADR-775）、可自由拖动分隔线调整窗格比例（SplitHandle/divider_at/drag_node/paint_split_highlight，千分比 ratio 按子树最小尺寸夹紧，ADR-776）、每窗格多 tab 等宽条（pane_strip_geom/pane_tab_hit）、tab 右键分屏菜单（ctx_menu_rect/ctx_menu_hit）与右键空白标签栏/输出会话区会话弹框（pane_menu_spot/open_pop，ADR-777）、去掉单窗与窗格 `+` 与 `∨` 控件并新增标签溢出横向滚动（bar_scroll_geom/pane_strip_geom_off/pane_scroll_geom/ScrollBar，ADR-778/779）、终端正文铺满整屏并新增竖向滚动条回看（VScrollBar/vscroll_bar_geom/vscroll_off_from_thumb/redraw_window_off/redraw_pane_off，ADR-779）、正文竖向滚动条加宽为 8px 且右侧预留同宽槽位、命中区向左放宽到底（vscroll_hit_x/VSCROLL_W=8/clear_vscroll_gutter）并恢复单窗与分屏窗格 `+` 新建按钮且保持无 `∨`（BAR_PLUS_W/PANE_PLUS_W/BarLayout::plus_col/pane_plus_hit/paint_pane_plus_off，ADR-780）、鼠标滚轮回看正文（wheel_off_step 每格 3 行、饱和夹紧，配合 input/mouse.rs 的 IntelliMouse 4 字节包切换与 WHEEL_DELTA 队列 take_wheel/has_wheel/inject_wheel，ADR-781；ADR-782 方向翻转为正=回最新 off 减/负=回看 off 增、滑块四角 r=4 小圆角、滚动条左移到 x=1263..1270 使指针尖可停在条上、正文 157 列）、旧扁平工具（tile_rects/tile_at/redraw_pane，ADR-770；paint_pane_tab_item/paint_pane_ctrl_geom/paint_tile_dividers，ADR-773/774 修订）、正文选区（左键拖动/双击整行/三击全选，Sel/sel_normalize/sel_row_span/sel_line/sel_all、半透明蓝叠加 paint_sel、内容变化/滚动/切 tab 自动作废）与内核剪贴板（4 KiB 静态环 clip_clear/clip_len/clip_byte/clip_push/clip_line_span、按视口行口径 body_view_line 与选区复制 clip_copy_view、kbd 快捷键旁路 set_shortcut_capture/shortcut_claims/take_shortcut、正文右键菜单追加复制 Ctrl+C/粘贴 Ctrl+V/剪切 Ctrl+X，ADR-786；ADR-787 回滚视图 body_off>0 也可选可画可按同一 off 复制、滚动翻页保留选区（滚轮/拖条不 drop_sel）、开菜单不再拉回底部、选区按正文内容行数 body_content_rows 夹紧不再选中底部未输出的黑屏行；ADR-788 选区改为内容锚定：sel_doc 文档行坐标、视口投影 project_sel、滚出视口不画、滚动时高亮随内容平移、复制按文档行 clip_copy_doc 取原选区文字，配套 body_total_lines/body_view_first_doc/body_view_doc_line/body_doc_line） | display/fbcon.rs（**5 128 行**，138 个 pub fn，0 处 unsafe，2026-12-31 源码计数） |
| 图形设备层 | ModeInfo、GpuKind::from_ids、Bochs/QEMU 寄存器常量 | display/gpu.rs(270行,ADR-239) |
| 键盘 | PS/2 i8042 + IRQ1,字符环;set_ui_capture / take_ui_key | input/kbd.rs |
| 鼠标 | PS/2 第二口 + IRQ12,3字节包;pos/buttons/take_click/take_moved;无滚轮、无 IntelliMouse 扩展包 | input/mouse.rs |
| **已实现的显示号** | **44 SYS_FB_TEXT、45 SYS_FB_CLEAR** | user.rs:5487/5489 |
| **G0.5–G0.7 硬前置（全部已实现）** | 88 SURFACE_CREATE、89 DESTROY、90 HANDLE_SEND、91 RECV、92 EVENT_CREATE、93 EVENT_WAIT、94–97 DISPLAY_* | user.rs:1112/1149/分派臂（【ADR-555 更正】旧注释写的「未实现」已过期）|
| **输入四号（已全部实现）** | 56 SYS_INPUT_READ、57 POLL、58 GRAB、59 RELEASE | user.rs:6201-6204（【ADR-533 更正】旧表写的「全部 → nosys()」已过期）|
| 用户态内存/线程/时间 | 64/65 MMAP/MUNMAP、66 MPROTECT、15/84 线程、32 CLOCK_UPTIME、85 PIPE2、14 ASPACE_MAP | user.rs |
| syscall 总数 | **119 个 pub const SYS_***（ADR-903 S2.4 续新增 getcwd@128/chdir@129；ADR-896 S3.2 新增 blockdev 122–125：blk_enum/blk_read/blk_write/blk_flush 与 reboot@126；ADR-900 S3.3 新增 store_install@127；ADR-894 新增 mmap_file@121；ADR-893 S2.5b 新增 arch_prctl@120；ADR-892 新增 mount@110/umount2@111/switch_root@112；ADR-885 新增 *at 与 ftruncate 共 6 号；ADR-752 新增 fsync@98；ADR-877 新增 sigaltstack@100；实测 2026-12-29）| user.rs |

> **更正（两次）**：早期草案把 56–59 列为「用户态可用」；随后又改成「实测四条全是 nosys()」。**【ADR-533】第二次也过期了**——实测：四条全部已实现（user.rs:6201-6204）。这是本仓库第四次「文档说未做、实测已做」。**引用任何「未做」之前必须 grep 一遍**。
>
> **【ADR-555】第五次**：88–97 十个号在 `user.rs` 里注释一律写着「未实现」，
> 而实测：`sys_surface_create`、`sys_handle_send`、`sys_event_create` 等**全都有真实分派臂**，
> 且 `t_syscall_abi_arms` 里写明「88/89 在 `framebuffer` 档已实现」、「92/93 在 `handles` 档已实现」。
> **这是本仓库第五次「文档写着没实现、代码已实现」** —— 而且它直接误导了 ADR-553/554 的判断。

### 1.2 内核侧没有的

- 没有图形 API:用户态只能写文本到帧缓冲(GAP C4)。
- 没有合成器、窗口树、桌面会话:fbcon 里有窗口/菜单/设置面板的绘制代码,但没有用户态入口(审计 D3)。
- 没有 USB / 音频 / GPU 加速(xHCI 字节层已交付,HID 未做)。

> 总设计把完整 GUI 定为后期;AUR-KERNEL-NEXT-1.0 把显示/GUI 列为非目标。本文档是把这条线提前,属于需要拍板的范围变更(**已裁决批准,见待裁决清单第①条**)。

### 1.3 用户态运行时现状

- user/runtime:最小 ELF 装载器(只收 ET_EXEC,段4 KiB 对齐)、exec.rs、supervise.rs、sync.rs。
- 有(实测,ADR-263):纯用户态同步原语,无新增 syscall,只用 32 号与 19 号 object_wait(signals=0)。策略是自旋1ms后退避睡眠1/2/4/8/16ms(封顶16)。没有 wake:持有者 unlock 叫不醒等待者。
- 没有(实测):用户态堆。user/ 全树 0 处 global_allocator、0 处 extern crate alloc。Slint 与 AuroraUI 都需要 alloc,这是两条线共同的前置缺口。

### 1.4 host-ui 宿主端规模实测

| 项 | 数量 |
|---|---|
| .slint 合计 | 95 个文件 / 13 693 行(wc -l) |
| 通用控件 ui/components | 35 个 / 2 026 行 |
| 壳层 ui/shell | 18 个 / 2 238 行（`ui/boot/` 目录当前不存在，0 个 0 行）|
| 应用 ui/apps | 17 个 / 4 671 行 |
| 设置子页 ui/apps/settings | 23 个 / 3 380 行 |
| theme.slint | 56 行 |
| main.slint | 1 322 行 |
| Rust 模块（实测 2026-12-09）| **14 个 / 6 792 行**（browser calc desktop dock editor files lunar mail maps model monitor photos store + main）|
| 其中纯逻辑 / 用 `std::` / 用 `slint::` | **3 814 / 1 592 / 1 386 行** |

这是迁移的最大利好:业务逻辑已经和界面分开,
**13 个模块带单元测试（实测共 127 个）**；**只有 `main.rs` 是 0 个**（它是接线，不是逻辑）。
desktop.rs 32 个、editor.rs 12、lunar.rs 12、calc.rs 10、files.rs 10 —— 那些是真的。

但两条质量证据要打折扣:
- crates/host-ui/src/main.rs:3 有 `#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic)]`——这是 crate 级内层属性,对全部 14 个模块生效。所以"工作区 unwrap_used = deny"在这里并未实际约束。代码里确实 0 处(实测非测试区),但那是自觉,不是门禁。
- 依赖是 slint = "=1.19.0" + std + winit + 系统字体 ⇒ 只能跑在有 OS 窗口系统的宿主上。

### 1.5 并存的第二套界面(native-ui)

**实测（2026-12-09）：**

| 项 | 数量 |
|---|---|
| 目录下全部文件 | **7 195 个** |
| 其中 `.h` / `.dll` / `.exe` / `.mui` / `.winmd` | **5 723 个**（**SDK 与 `packages/` 的产物**）|
| **顶层工程源码**（`.cpp/.h/.xaml/.vcxproj/.idl`，排除生成物）| **60 个 / 4 464 行** |

**为什么要写这个数**：实测——目录下有 **259 万行**，但那几乎全是
`x64/*/Generated Files/winrt/*.h`（单文件 79 053 行）与 `packages/` 里的第三方库。
**真正的工程源码只有顶层那 60 个文件。**

推断：只能在 Windows 上构建（WinUI 3 + `Microsoft.WindowsAppSDK`）。**本机未验证它能不能构建**。

### 1.6 现状盘点的两条纪律教训

- "文档里的未做会过期":docs/hardware/display/Framebuffer设计.md §2.2 写"显示域今天不在链里",而 ADR-170 早已落地:tools/aurora.py:3708 有 qmp_screendump,判定表 :12510 有"帧缓冲图案与显存对账"这一行。引用任何"未做"之前必须 grep 一遍。
- 按 `check_doc_counts` 的 `splitlines()` 口径，fbcon.rs 是 **5 128 行**，gpu.rs 是 270 行。frame.rs 末行没有换行符，`wc -l` 只数到 598 个换行符，实际有 599 行。

---

## 2 L0 前置:三块地基(必须先补)

> 本章是相对旧版本的结构性重写:旧版本把 L0 写成"几个显示号 + 一个合成器进程",实测显示缺的是三样东西。这三块都不属于可以顺手做的改动:都要 ADR、都要改容量基线、都要负样本。

### 2.1 为什么必须先补:一次完整的窗口提交需要什么

一次 Wayland 式的提交,最少需要:
① 客户端分配一块像素内存(1280×800×4 = 4 096 000 字节 = 1000 页);
② 客户端把这块内存映射进自己,往里画;
③ 客户端把这"同一块物理内存"的句柄交给合成器;
④ 合成器映射进自己(只读),合成到自己的缓冲;
⑤ 合成器把结果提交给内核写帧缓冲;
⑥ 合成器通知客户端"这一帧用完了",客户端才能画下一帧。

Aurora 今天在第 ①、③、⑥ 步上都缺。

### 2.2 地基一:可共享的大块像素内存

**主流怎么做**:

| 系统 | 机制 | 关键点 |
|---|---|---|
| Linux/Wayland | wl_shm 池(一个 fd + mmap);GPU 时用 dma-buf | 池是一个可 mmap 的对象,不是"一页一页要" |
| Linux/X11 | MIT-SHM(shmget/shmat) | 同上,SysV 共享内存段 |
| Windows | D3D 共享表面 + DuplicateHandle | 表面是内核对象,句柄可跨进程 |
| macOS | IOSurface | 同样是内核对象 |

共同点:一个大对象 + 一个可跨进程的名字。Aurora 现有的两样都不够大:

| 原语 | 上限 | 出处 | 1000 页需要多少 |
|---|---|---|---|
| VMO 单对象 | 16 页 = 64 KiB | vmo.rs:37 MAX_VMO_PAGES | 16 个 VMO 才够一块,且要拼装 |
| VMO 表(全系统) | 16 个对象 ≈ 1 MiB | vmo.rs:36 MAX_VMOS | 8 个窗口就满 |
| mmap 单区间 | 64 页 = 256 KiB,且匿名、不可跨进程 | mm.rs:2753 MAX_LAZY_PAGES | 不够 |
| aspace_map 单次铺页 | 16 页 | mm.rs:2408 MAX_AS_MAP_PAGES | 要调用 63 次 |

**结论**:1280×800 的一块缓冲,今天的原语一块都给不出来。V1.0 版本把问题写成"用户态缺 alloc",方向指错了——缺的是可共享的大块物理内存容量,alloc 只是"要多少给多少"的表层。

**建议方案(三选一,【已裁决:方案 B】)**:
- A. 只扩容量:MAX_VMO_PAGES 16→1024、MAX_VMOS 16→64。改动最小,但 VmoEntry.frames:[u64;MAX_VMO_PAGES] 会变成 8 KiB/条 × 64 = 512 KiB 静态表,与"栈数组不许跟容量走"那条纪律(ADR-179)同类风险。不推荐单独采用。
- **B.(采纳)新增"表面对象"**:SYS_SURFACE_CREATE(w,h,format) -> handle,内核按页持有、按需分配,句柄与 VMO 同形(可 dup、可传、可 close),但元数据是宽高/步长/格式而不是裸页数。这更接近 dma-buf/GEM 的形状,也给将来 GPU 留了位置。
- C. 让合成器直写帧缓冲的物理页:最省内存,但把"合成器崩溃不黑屏"这条红线变成不可能。明确不选。

**容量预算(须进 capacity-baseline.toml,已裁决登记值)**:目标 1280×800,双缓冲,**10 个窗口 ⇒ 10 × 2 × 1000 页 = 20 000 页 ≈ 78 MiB**。目标机下限 1 GiB(target_min_ram_mib = 1024),可接受,但必须登记并给出"超了怎么办"(建议:窗口数上限,而不是静默失败)。

与主流的一处重要差异:主流允许客户端给任意格式(dma-buf),合成器必须校验并拒绝不识别的格式——因为"客户端说它是 ARGB8888"与"它真的是"是两件事。Aurora 首期只收 XRGB8888 与 ARGB8888 两种,且由内核在 SURFACE_CREATE 时校验,而不是让合成器信任客户端的自述。

### 2.3 地基二:跨进程句柄传递

**主流怎么做**:

| 系统 | 机制 |
|---|---|
| Unix | SCM_RIGHTS:在 Unix domain socket 上随消息传 fd,内核负责把"同一个打开文件"装进接收方的 fd 表 |
| Windows | DuplicateHandle:显式把句柄复制进目标进程 |
| Fuchsia | zx_handle_duplicate + channel 消息附带句柄 |

**Aurora 今天有什么(实测)**:
- handle::transfer(h, from, to) 存在(handle.rs:1920；1915 是文档注释),有 RIGHT_TRANSFER 权限位;
- 但唯一调用者是 SYS_PROCESS_START(16) 的 StartupInfo 回填(user.rs:2066-2091),一次性最多 MAX_STARTUP_TRANSFERS = 13 个(user.rs:332);
- SYS_FD_INSTALL/LOOKUP(72/73) 是每进程 fd 表,只能在同一个进程里装/查,不跨进程。

**结论**:运行期"客户端把 buffer 句柄交给合成器"没有通道。

**建议方案(【已裁决:采纳,对齐 SCM_RIGHTS】)**:新增一对 SYS_HANDLE_SEND(channel, handle) / SYS_HANDLE_RECV(channel, &out),channel 复用已有的 socket 或 pipe 句柄(不需要新造 IPC 原语)。语义上等价于 SCM_RIGHTS:
- 只允许传 RIGHT_TRANSFER 的句柄;
- 接收方拿到的是新句柄(transfer),发送方的原句柄当场失效(与 16 号同一口径,避免两个主人);
- 有队列上限(**已裁决:8**),满了返回 E_EXHAUSTED 而不是丢消息;
- 失败必须能归因:E_DENIED(缺 TRANSFER)、E_BAD_HANDLE(句柄死了)、E_EXHAUSTED(队列满)三个码分开。

**为什么不用"启动期预授"作为长期方案**:如果所有窗口的 buffer 都在 spawn 时预授,那么"客户端运行中新建窗口""客户端把窗口交给另一个进程"这两件事都做不了,而且每个客户端要吃掉 13 个句柄份额里的若干个。它能当首期过渡(T3/G4 之前),不能当架构。

### 2.4 地基三:事件通知

**主流怎么做**:

| 系统 | 机制 |
|---|---|
| Linux | eventfd(一个计数器,可 read/write)+ epoll 等待多个 fd |
| Windows | WaitForMultipleObjects(等一组内核事件对象) |
| Wayland | wl_display.sync / wl_callback.done(帧回调);socket 本身就绪即可读 |

**Aurora 今天有什么(实测)**:
- object_wait(19) 只接受 ObjRef::Proc,其余 kind 回 -16 E_DENIED(user.rs:2271-2273);signals == 0 那条路只是纯睡眠(sleep_until),不涉及任何对象;
- 因此"等共享缓冲上的信号位"已经可以判定为不行,不是"待核实";
- 但 pipe2(85)+fcntl(87) 已落地:非阻塞读无数据返回 E_AGAIN(user.rs:3116),容量4096字节、最多16根(pipe.rs:6-7)。

**结论与建议(【已裁决:直接做 SYS_EVENT_CREATE/WAIT,对齐 Linux eventfd,不采用 pipe 过渡方案】)**:新增 SYS_EVENT_CREATE / SYS_EVENT_WAIT,语义对齐 eventfd:一个64位计数器,write 累加、read 取走并清零、可被多个等待者等。理由:pipe 当 eventfd 有三个实际缺陷——(a) 每次 frame_done 要占一个字节的管道容量,高频下会写满;(b) 管道是字节流,无法表达"计数";(c) 一根管道只能表达一个事件源,窗口多了要 N 根。

不做 epoll 级别的多路等待(首期合成器可以用"轮询 + 有界退避")。

### 2.5 三块地基与里程碑的对应

| 地基 | 阻塞哪些里程碑 | 必须先做的片 |
|---|---|---|
| 大块像素内存 | G1 之后的全部 | G0.5 |
| 跨进程句柄传递 | G4(窗口缓冲协议) | G0.6 |
| 事件通知 | G4 的 frame_done 节流 | G0.7 |

G0.5–G0.7 是硬前置。T0–T4(可选安装/启动目标)不依赖图形栈,可与 G 系列并行、也可更早开始。**已裁决:GUI 范围提前,与服务器化/CLI 现代化计划并行推进。**

---

## 3 系统层 L0 设计

> 本章全部是设计提议。号、名、结构体布局都是建议,不预分配;落地前逐项起草 ADR。

### 3.1 分层与进程模型

用户态(Ring 3)按进程划分为:多个应用进程(各跑 AuroraUI / Slint 运行时)、一个桌面壳进程(任务栏/Dock/启动台等)、一个合成器进程 aurora-comp。要点:
- 合成器是普通用户进程,不是内核代码;它通过受限的显示 syscall 提交合成结果。
- 一个应用 = 一个进程 = 一个或多个窗口;窗口缓冲是进程与合成器之间的共享对象(§2.2)。
- 应用持有自己的窗口缓冲(共享内存),自己画自己,提交脏矩形。
- 桌面壳也是合成器的客户端,只是带"壳"角色权限(可请求窗口列表、预览、置顶)。

数据流向:应用 → (窗口协议:消息 + 表面句柄) → 合成器 → (显示 syscall,提交脏区) → 内核:display/frame · input/kbd+mouse · gpu。

### 3.2 合成器的事件循环(本方案最容易踩坑的地方)

基础材料只写了"合成器维护窗口树、捡脏区、提交"。实测告诉我们:循环的形状比功能列表更重要——这个仓库已经因为"在 UI 主循环里做同步长等待"栽过三次。

**三次事故(实测,全部来自 BACKLOG)**:

| 事故 | 根因 | 读数 |
|---|---|---|
| §305 S9h | stage_init_user 在 park 主循环里同步 spawn,windows 参数 1000 ⇒ 堵 16 秒 | 关闭/添加响应 16 s → 0.03 s |
| §312 S9o | present() 每 tick 整帧搬 4 MB 到 MMIO | 点击卡顿;改为只搬脏行 |
| S6u | mirror_newlines_sid 每次扫完整段 8 KiB 环当字节拍 | 约 140 ms,"鼠标移动卡顿"就是这个数 |

因此循环必须满足四条硬约束:
1. **单线程事件循环,且任何一步都不许阻塞超过一帧预算(建议 16 ms)。** spawn/加载/文件 I/O 一律异步投递 + 轮询状态,不许在循环里同步等。
2. **输入优先**:先取输入事件,再做合成。反过来会出现"点在旧画面上"。
3. **脏区驱动**:没有脏区就一个字都不写(与 present() 的 dirty 闸门同形)。
4. **不能依赖"事件到了立刻醒"**:sync.rs 没有 wake,p99 唤醒延迟约 16 ms(ADR-263 模型值)。动画用帧时钟驱动不受影响;输入延迟必须实测。


#### 3.2.1 实现状态（实测 2026-12-09，ADR-654–681）

**上面四条是设计约束。而 `aui-compositor` 已经真的跑在 `auicalc` 里了。**

| 层面 | 状态 | 证据 |
|---|---|---|
| `aui-compositor` 本体 | 62 个宿主测试（按 `#[test]` 计数） | `crates/aui-compositor` |
| **装进用户程序** | ✅ **实测** | `auicalc.elf` 含 `aui_compositor` / `Compositor` / `add_window` / `damage` 符号 |
| **在内核里跑完** | ✅ **`done=1`** | ADR-654（根因是栈溢出，改静态量后 `served` 回到 2014）|
| **合成结果对** | ✅ **W1–W17 十七条内核判据全绿** | 见下表 |
| **合成到真屏** | ✅ **已实现** | ADR-667：`composite(&mut target)` 合成到 `base`（屏幕映射内存），真屏(40,40)=0xffff0000 |

**十七条内核判据 W1–W17（`kernel/src/ktests/diag/auicalc.rs`）：**

| 判据 | 它验的 | 实测值 |
|---|---|---|
| **W1** | **表面真的映射了** | `mapped_va > 0` |
| **W2** | **锚点 (2,2) 是窗口底色** | `px_a == CALC_BG` |
| **W3** | **锚点 (12,2) 是窗口底色** | `px_b == CALC_BG`（两个锚点分开在 x=2 与 x=12）|
| **W4** | **按键事件真被处理** | `handled >= 3`（仅 `ps2-kbd` 档）|
| **W5** | **鼠标点击真被处理** | `clicks >= 1`（仅 `ps2-mouse` 档）|
| **W6** | **候选框框底与选中格颜色对** | `ime_box == IME_BG && ime_sel == IME_SEL` |
| **W7** | **候选框里真的有字形** | `ime_glyphs >= 3 && ime_ink` 非底非选色 |
| **W8** | 写了背景 | 合成第0像素 = 0xff202020 |
| **W9** | 把窗口内容 blit 上去 | 合成缓冲(40,40) = 0xff103060 |
| **W10** | 两窗口重叠时上层盖住下层 | 重叠区(16,16) = 0xffff0000 |
| **W11** | 窗口部分在屏外时不越界 | 裁剪(60,60) = 0xff00ff00，边界(63,63) = 0xff00ff00 |
| **W12** | **移动窗口后旧位不留残影** | 旧位(0,0) = 0xff202020，新位(28,28) = 0xffff0000 |
| **W13** | 关闭窗口后那块还回下层 | 关闭后(60,60) = 0xff404040 |
| **W14** | **合成到真屏** | 真屏(0,0) = 0xff202020，真屏(40,40) = 0xffff0000 |
| **W15** | **事件循环 tick 真跑了** | fb 档 inputs=0/deferred=0；kbd 档 inputs=3/deferred=1 |
| **W16** | **真实设备路径不报错** | POLL/READ 都没返 E_INVALID |
| **W17** | **`acquire` 槽不被三棵树统计覆盖** | tree3_stats=0x1000000002，acquire=0 |

**四条硬约束里已实现的：**

| 约束 | 状态 |
|---|---|
| ③ 脏区驱动：没有脏区就一个字都不写 | ✅ **`composite()` 第 597 行 `if self.damage_n == 0 { return st; }`**；W8–W13 均靠它 |
| ① 单线程不阻塞 | ✅ 事件循环已接入（W15），`tick()` 不做任何等待 |
| ② 输入优先 | ✅ **已接入且实跑**（`aui-app` 的 `Loop::tick`，ADR-676，W15）|
| ④ 不依赖立刻唤醒 | ✅ **`tick()` 由调用方驱动**（已接入）|

**所以§3.2 的真实状态是：合成器已跑在真用户程序里且 W1–W17 十七条判据全绿。**

**四条硬约束的实际完成度（实测 2026-12-09）：**

| 约束 | 状态 | 证据 |
|---|---|---|
| ① 单线程不阻塞 | ✅ **已实现** | W15：`tick()` 不做任何等待 |
| ② 输入优先 | ✅ **已实现** | W15/W16：`Loop::tick`（ADR-676）；kbd 档 inputs=3/deferred=1 |
| ③ 脏区驱动 | ✅ **已实现** | `composite()` 在等待重试或没有脏区时直接返回，见 `aui-compositor/src/lib.rs:654` 与 W8–W13。`aui-app` 也有脏区驱动（ADR-467，14 个测试，按 `#[test]` 计数）|
| ④ 不依赖立刻唤醒 | ✅ **已实现** | `tick()` 由调用方驱动 |
| **帧时钟（VSync 节拍）** | ❌ **未实现** | 无 `deadline` 参数，无 VSync 基础设施 |

**而「合成到真屏」已在 ADR-667 完成（W14）。**

**所以 §3.2 剩下的缺口只有一条：帧时钟。**
主流的对照:Wayland 合成器(wlroots/Sway)就是"单线程 + poll 多路 + 每帧一个 deadline";Windows DWM 是独立合成线程 + VSync。Aurora 首期取前者,因为不需要内核侧的 VSync 基础设施。

### 3.3 窗口缓冲与协议(Wayland 式最小子集)

**对象(建议名,未预分配)**:

| 对象 | 说明 |
|---|---|
| Surface | 一块可见内容的抽象;持有当前已提交的缓冲、脏区、层级、缩放 |
| Buffer / Surface 对象 | §2.2 的表面对象:宽、高、步长、像素格式(XRGB8888/ARGB8888),内核持有物理页 |
| Window | 顶层窗口语义:标题、状态(正常/最大化/最小化/全屏)、焦点、装饰 |
| Seat | 输入源集合(键盘+鼠标),合成器持有,按焦点投递 |

**消息(客户端↔合成器,建议)**:

| 方向 | 消息 | 语义 |
|---|---|---|
| C→S | create_window(w,h,title,flags) → window_id | 创建;返回的缓冲由客户端按 §2.2 申请 |
| C→S | attach(window_id, surface_handle) | 指定下一帧用哪块表面(句柄走 §2.3) |
| C→S | damage(window_id, x,y,w,h) | 声明脏矩形(可多条) |
| C→S | commit(window_id) | 原子提交:attach + damage 生效 |
| C→S | set_title / set_state / set_min_size … | 属性 |
| S→C | configure(window_id, w,h,state) | 要求改尺寸/状态(客户端须重画后 commit) |
| S→C | frame_done(window_id, time) | 上一帧已被使用,可画下一帧(节流;首期走 pipe 或 eventfd,§2.4) |
| S→C | pointer_enter/leave/motion/button/axis、key、modifiers | 输入事件 |
| S→C | focus_in / focus_out / close_request | 焦点与关闭请求 |

为什么用共享内存而不是消息里带像素:1280×800×4 ≈ 4 MiB;放进 pipe 每帧复制 4 MiB 不可行(pipe 容量只有 4096 字节)。

### 3.4 合成器职责与合成顺序

- 维护窗口树与层级(z 序)、焦点、最大化/最小化/全屏;
- **脏区合成**:只重绘受影响区域;整屏重绘仅在模式切换/全屏变化时;
- **合成顺序**:背景(壁纸)→ 窗口自下而上 → 壳层(Dock/任务栏)→ 浮层(菜单、气泡)→ 指针;
- **透明与阴影**:ARGB8888 预乘 alpha 混合;阴影与毛玻璃默认关闭;
- **输入分发**:命中测试 → 目标窗口;鼠标抓取(拖动期间锁定发起窗口);键盘焦点;
- **提交到显示**:把合成结果的脏矩形通过显示 syscall 提交给内核;
- **预览提供者**:对壳客户端提供"某窗口的缩放缓冲"。

性能预算(推断,未验证,必须实测):帧缓冲是 UC- 映射,逐像素直写很慢 ⇒ 合成必须在普通内存做,最后块拷贝。present() 已是这个形状。1280×800 整屏 4 MiB;全屏 30 fps ≈ 120 MiB/s,QEMU TCG 下是否可行是 MVP 的第一个指标。但注意 S9o 的读数:整帧 4 MB 搬到 MMIO 就是卡顿主因。所以合成器的提交必须是脏区,不是整帧。

### 3.5 显示 syscall 与内核侧改动(建议,未预分配)

| 建议名 | 形状 | 语义 |
|---|---|---|
| SYS_DISPLAY_INFO | buf → 写入 DisplayInfoV1(宽/高/步长/像素格式/是否双缓冲) | 只读查询 |
| SYS_DISPLAY_PRESENT | surface(句柄), rect | 把表面的一块矩形拷到帧缓冲并翻页;只有持"显示权限"的进程可调 |
| SYS_DISPLAY_ACQUIRE/RELEASE | — | 合成器独占显示;释放后回退 fbcon 文本控制台 |

红线与共存:
1. **fbcon 与新栈互斥**:ACQUIRE 成功后内核停止向帧缓冲写文本;RELEASE(或合成器退出)后恢复。这样 S6b 冻结契约与 QMP 对账不受影响(不 ACQUIRE 就逐字节同今天)。
2. **FROZEN 是单向闩,必须在 ACQUIRE 之前显式排除**(见 §3.6)。
3. 不新增裸指针:用户缓冲通过句柄传入,内核用既有映射接口取视图;新增 unsafe 按白名单登记。
4. 每个新号的判据与负样本见 §10;新显示结论用 QMP 取 PPM 的第二台仪器。

### 3.6 FROZEN 单向闩:一个会破坏"永不黑屏"的既有实现细节

fbcon::freeze_band() 会 FROZEN.store(true)(fbcon.rs:见注),而全文件没有复位点(实测:只有一处 store,frozen() 只被读)。一旦冻结,所有 print_line/put_char 都是 no-op。

**后果**:如果 gui 路径(或它的测试)触发过 freeze_band,那么 RELEASE 之后 fbcon 再也画不出字——cli 回退会得到一个永远黑着的屏幕,而串口日志一切正常。这正是"永不黑屏"要防的事,却由一条既有实现细节造成。

**处理(三选一,建议 A+B)**:
- A. 红线:gui 启动路径禁止调用 freeze_band(它是"取一张确定静止画面"的测试证人闸门,与产品显示无关)。
- B. 加一个 thaw():只在 ACQUIRE/RELEASE 配对里、且只在 gui 特性档可用,配负样本:不 thaw 就 RELEASE ⇒ 文本不回 ⇒ 判据红。
- C. 把 FROZEN 改成 ACQUIRE 进入即忽略:不选,因为会掩盖真实用例。

### 3.7 输入事件模型

现状(实测):键盘走字符环(read_char),鼠标走"位置/按键/点击";56–59 全部 nosys()。图形界面需要的是事件。建议:

```
InputEventV1 { kind: u8, mods: u8, code: u16, x: i32, y: i32, time_ms: u32 }
kind: KeyDown / KeyUp / Text / PointerMove / PointerDown / PointerUp / Scroll
```

- KeyDown/KeyUp 带扫描码与修饰键;Text 带已组合的 UTF-32 字符(为输入法预留;**注:输入法范围已裁决扩大为必须有拼音候选框**)。
- PointerDown/Up 带按键号;Scroll 带滚轮增量——但 PS/2 鼠标必须先启用 IntelliMouse 扩展包(3字节包 → 4字节包),今天一行都没写(实测 mouse.rs 全文无 wheel/IntelliMouse)。这是 G5 的一项实际工作。
- 56–59 必须先实现。建议语义:INPUT_GRAB 按会话独占(合成器用它),INPUT_RELEASE 归还;与 kbd::set_ui_capture 的既有行为不能冲突(后者是内核内 UI 抢键,前者是用户态独占),两者的仲裁必须写进 ADR。
- 事件队列:内核侧环形缓冲,用户态批量读取;溢出计数而不是静默丢弃。

### 3.8 预览与最小化

- 合成器持有每个窗口最后一次提交的表面。窗口被遮挡:表面仍在,预览不受影响;最小化:保留最后一帧。
- 壳客户端请求 get_window_preview(window_id, max_w, max_h),合成器返回一块缩放后的只读表面(或共享表面 + 缩放参数)。
- 视频/动画窗口:客户端继续按帧提交,缩略图随之更新;预览可订阅脏区通知,限制 ≤ 10 fps。
- 不依赖任何界面框架:线 A 与线 B 都得到它。

### 3.9 会话与桌面

- 会话 = 一个合成器实例 + 一组客户端 + 一个壳。首期单会话。
- 壳由 init 在服务监督下拉起;合成器崩溃 ⇒ init 重启并让 fbcon 接管,不能让屏幕卡死。
- 是否拉起这一切,取决于启动目标(§4)。

---

## 4 可选安装与启动目标(cli / gui)

> 本章是设计提议;号、键名、命令名都是建议。

### 4.1 目标

- 同一个系统,两种形态:CLI(内核 + init + shell + 工具)与 GUI(在 CLI 之上再装图形桌面)。
- 安装时可选,安装后也可以加装或卸载。
- 启动时可选:装了桌面也可以默认只进 CLI。
- **永不黑屏**:任何一种选择出错,都回退 CLI 并说明原因。
- CLI 形态必须是完整、能独立运行的产品。

### 4.2 主流对比

| 系统 | 两个独立开关 | 回退 |
|---|---|---|
| Ubuntu/Debian | 装哪些包 + 默认 target(multi-user.target/graphical.target) | 桌面起不来就停在 TTY |
| Windows | 可选功能(Optional Features)+ 默认 shell | 资源管理器崩溃:重启它;安全模式只起最小集 |
| Android | 系统镜像形态 + 默认 launcher | 频繁崩溃进 safe mode(只起系统应用) |
| macOS | 用户登录项 + 图形会话 | 登录窗口 / 单用户模式 |

共同点:"装不装"与"默认进哪个"是两个开关;回退是可观测事件,不是"悄悄降级"。

### 4.3 Aurora 的落点设计(更正:落在用户态,不在内核 main.rs)

早期版本把"init 的启动编排"写成内核 main.rs 里的硬编码(stage_init_user、/init、/etc/config)。这是把两层混成了一层(实测):

| 层 | 在哪 | 做什么 |
|---|---|---|
| 内核 | main.rs:2054 stage_init_user() | 从 initrd 取 /init、装进子 AS、spawn、授句柄。它不认识"目标" |
| 用户态 | user/init/src/main.rs | 读单元文件、Supervisor::add/start_all、重启与熔断 |
| 服务库 | user/runtime/src/supervise.rs | MAX_SVCS = 4、Breaker(复用 host-svc) |

所以:"按目标拉起服务清单"完全可以落在用户态,内核一行不用改。另一处早期版本的错误是说"MAX_SVCS 改大要重做容量基线",实测 check-capacity-baseline 只扫 kernel/src/**/*.rs(aurora.py:7170),而 MAX_SVCS 在 user/runtime/src/supervise.rs:11,根本不在扫描范围。真相不是"改它很贵",而是"改它没有任何门禁会咬"——这是一块未受管的容量,应当先把它纳入基线,再谈改值(**已裁决:先纳入容量基线**)。

### 4.4 对应关系表

| Ubuntu | Aurora 建议 | 现状(实测) |
|---|---|---|
| 桌面元包 | aurora-desktop(合成器、壳、应用、字体) | 签名包格式 PKGA 已有;pkg 命令是后期,depends 恒为空 |
| 服务单元 | 沿用 host-svc 的 key=value 单元 | 已有:name/exec/restart/backoff_ms/max_per_minute;解析器拒绝未知键与重复键 |
| target | 启动目标 cli/gui,各是一份服务清单 | 没有目标概念;init 只监督 /INIT.SVC 一个单元 |
| systemctl set-default/isolate | initctl … | 未实现(总设计 §4.19 P2/P3) |
| 显示管理器 | 合成器 + 登录壳,作为 gui 目标里的服务单元 | 合成器本身是 §3 的新东西 |

### 4.5 启动流程

```
引导 → 内核 → /init(用户态 PID 1)
                ├─ 读 /etc/config 的 target(cli | gui),缺省 cli
                │
                ├─ target=cli :拉起 CLI 清单(日志、网络配置、login、shell …)
                │
                └─ target=gui :
                     ① 检查 aurora-desktop 是否已安装且校验通过 —— 否 → 回退 cli,打印原因
                     ② 检查显示能力(SYS_DISPLAY_INFO 可用、帧缓冲存在) —— 否 → 回退 cli
                     ③ 拉起 CLI 清单 + GUI 清单(合成器 → 登录壳/桌面壳)
                     ④ 合成器崩溃 → 监督重启;熔断后 → 回退 cli,RELEASE 显示,fbcon 接管
```

默认目标放哪:建议放 /etc/config 的一个独立键(格式沿用 key=value)。但可写根现在还没有(initrd 是只读根,ADR-337;AuroraFS 写路径是 qoder 在做的),所以首期只读,改它要重新打包(**已裁决:采纳**)。

**一条硬约束**:改 /etc/config 会同时改三处——①夹具字节 tools/make_initramfs.py:45(字节序列 mode=product,11字节)②ktest 期望 kernel/src/ktests/storage/initramfs.rs:14(`entry_count()==6`)、17(`config_meta` 11 字节)、43-44(读回 11 字节)③判定行对账 tools/aurora.py:12566（`int(_irm.group(4),16) == _ird["config_sha"]`；12223 处是 fat32 代码，不是这一行）。加一个 target=cli 键会同时改这三处。判定行仍会绿(两台仪器各自重算),但任何钉住旧值的基线会漂。T1 的判据必须把这三处列进去,否则第一次跑就是"改一行配置,红两格不相干的用例"。

### 4.6 安装形态与介质

| 形态 | 包含 | 不包含 |
|---|---|---|
| minimal(CLI) | 内核、init、shell、coreutils、网络/文件工具、pkg | 合成器、桌面壳、图形应用、中文字体、图标壁纸 |
| desktop(GUI) | minimal 全部 + aurora-desktop | — |

- 体积是分开的真正理由:中文字体与界面资源可达数 MB 到数十 MB;不得进 minimal。
- 内核镜像是同一个:图形能力只是几个显示号,不 ACQUIRE 就不起作用。
- 构建侧:tools/aurora.py image 现有变体概念;新增 --profile 属于改统一入口,需要先看清现有变体逻辑。

### 4.7 回退规则("永不黑屏"的具体化)

| 情况 | 行为 | 日志(建议,属日志契约,改格式走 ADR) |
|---|---|---|
| 目标 gui,但 aurora-desktop 未安装 | 回退 cli;打印原因与修复命令 | init: target=gui 回退 cli: aurora-desktop 未安装 |
| 已安装但校验失败 | 回退 cli,拒绝启动该包里的任何程序 | init: target=gui 回退 cli: aurora-desktop 校验失败 (reason) |
| 无帧缓冲/显示号不可用 | 回退 cli | init: target=gui 回退 cli: 无显示设备 |
| 合成器启动即崩溃 | 退避重启;熔断后回退 cli | init: gui 熔断 → cli |
| 运行中合成器崩溃 | 重启,期间 fbcon 接管,屏幕不得冻结 | init: compositor 重启 n/m |
| 读不到默认目标 | 按 cli 启动 | init: 缺省目标 cli |

关于"打印到哪":纯串口机器上没有屏幕。判据必须写成"屏幕文本 或 串口行,二者之一";QMP 在无 display 时不是仪器(拿不到 PPM)。

关于 FROZEN:见 §3.6。gui 路径绝不许触发 freeze_band,否则 RELEASE 之后文本永远回不来,"永不黑屏"就是一句空话。

### 4.8 与现有代码的接口约束(实测约束)

| 约束 | 影响 | 处理建议 |
|---|---|---|
| supervise.rs 最多同时监督 4 个服务 | GUI+CLI 服务数很可能超过 4 | 先纳入容量基线;再决定扩上限还是桌面会话作为一个服务自己管子进程(**已裁决:先纳入基线**) |
| 单元文件没有依赖键,也没有"属于哪个目标"的键;解析器拒绝未知键 | 无法表达合成器先于壳、只在 gui 起 | 建议 B:目标清单是一份纯文本,顺序即依赖,不改 parse_unit(**已裁决:采纳**) |
| pkg/installer/initctl/runlevel 全未实现 | 用户可见命令今天都不存在 | 首期只做目标 + 回退;是否安装用"initrd 里有没有该目录"判 |
| depends 恒为空 | 元包依赖无法表达 | 首期 aurora-desktop 做成单个大包 |
| 总设计 §4.21:包管理依赖写路径/验签/网络/事务 | 不能偷偷实现假 pkg | 首期只读:安装 = 构建期决定(**已裁决:只做构建期**) |

### 4.9 实施分片 T0–T6

| 片 | 内容 | 主判据 | 负样本 |
|---|---|---|---|
| T0 | ADR:目标、清单格式、回退规则;MAX_SVCS 纳入基线的决定 | ADR 已采纳 | — |
| T1 | user/init 读目标(缺省 cli)并按清单拉起;只实现 cli | 串口 init: target=cli;判定表一行不变;哈希对账不变(含 §4.5 三处联动) | 目标写未知值 ⇒ 回退 cli 且有日志;清单缺失 ⇒ 内置缺省 |
| T2 | --profile minimal/desktop | 镜像内容清单对账 | 故意把图形文件放进 minimal ⇒ 清单门禁红 |
| T3 | gui 前置检查与回退;GUI 清单先只拉起"假合成器" | desktop+gui ⇒ target=gui;minimal+gui ⇒ 回退未安装 | minimal 强设 gui ⇒ 必须回退,不得黑屏/挂起;坏哈希 ⇒ 回退并报校验失败 |
| T4 | 熔断回退:假合成器连续崩溃 ⇒ Breaker 熔断 ⇒ 回退 | 串口 gui 熔断 → cli;之后 shell 可交互 | 熔断阈值调到不可达 ⇒ 不回退 |
| T5 | initctl set-default/isolate/get-default;可写默认目标 | 重启后保持 | 写非法目标 ⇒ 被拒 |
| T6 | 真合成器接入;isolate 往返时 ACQUIRE/RELEASE 配对 | QMP:cli→gui→cli 画面各自正确;显示权限无泄漏 | 切 cli 不 RELEASE ⇒ 文本不回 ⇒ 红;不 thaw(若采用 §3.6 B)⇒ 红 |

---

## 5 与既有约定的对齐

| 约定 | 本方案的对应 |
|---|---|
| 硬约束2:不为了引入 C 而引入 C;无真实调用者不建空模块 | 不引入 LVGL/C(**注:§12第7条已提出修订提案 ADR-345,正在仓库评审流程中,尚未批准**);每个新 crate 必须有真实调用者;不预建空 crate |
| 硬约束3:驱动只经 DriverCtx 访问 MMIO/DMA | 帧缓冲写入仍在 display/frame.rs;合成器不碰 MMIO |
| 硬约束4:新锁同步改 lock-order.md | 显示提交与输入队列若引入新锁,同步登记 |
| 硬约束5:新增 unsafe 登记白名单 | 用户缓冲映射、帧缓冲拷贝是两个明确站点,各写来源/范围/对齐/生命周期/并发规则 |
| 硬约束6:故障路径不分配;堆上限 LARGE_MAX=2048 | 合成器与 UI 在用户态,用户态堆另算;内核侧提交路径不分配大缓冲 |
| 工作区 lints | 新 Rust 代码遵守 unwrap_used/expect_used = deny、missing_docs = warn |
| 门禁 | 新 crate 登记 crates.toml 与根 Cargo.toml;check-syscall-abi-arms 要求每个新号有分派臂 |
| 判据纪律 | 每条新判据配负样本;显示结论用 QMP 取 PPM 的第二台仪器 |

---

## 6 线 A:Slint no_std 最小可行性验证(不进主线)

**目的**:只回答一个问题——同一份 .slint 界面能不能在 Aurora 的用户态里跑起来。不进主线;失败即丢弃。

**关键假设**:

| # | 假设 | 依据 | 若不成立 |
|---|---|---|---|
| H1 | Slint 1.19 能以 default-features=false + renderer-software(无 std)编译 | 官方 MCU 文档 | 线 A 终止,转线 B |
| H2 | 能用 include_bytes! 内嵌字体并显示中文 | 软件渲染器支持内嵌字体 | 中文显示不了 ⇒ 线 A 终止 |
| H3 | 用户态能提供 alloc、时间、Timer | 时钟已有;堆没有 | 缺堆 ⇒ 先补分配器(独立工作,需 ADR) |
| H4 | 渲染到普通内存再块拷贝,帧率可接受 | present() 已有此形状 | 需要脏区合成才能达标 |
| H5 | 同一份 .slint 既跑宿主 winit 也跑 Aurora | .slint 与后端无关 | 需抽出后端相关属性 |

**验证步骤与判据**:关键更正:A0 的特性列表必须与 Slint 官方 MCU 文档一致,否则会因为缺特性而失败,然后被读成"Slint 不行"。

| 步 | 做什么 | 判据(可机械判定) | 负样本 |
|---|---|---|---|
| A0 | 独立 crate,slint 取 default-features=false,特性 compat-1-2 + unsafe-single-threaded + libm + renderer-software(四个,缺一不可) | 编译通过;cargo tree 里没有 winit、没有 std 特性 | 故意打开 backend-winit ⇒ 红;故意去掉 unsafe-single-threaded ⇒ 必须红 |
| A1 | 最小界面(标题 + 按钮 + 中文)渲染到内存,存 PPM | 像素哈希与基线一致;中文字形非空 | 换字体 ⇒ 哈希变 ⇒ 红 |
| A2 | 搬进用户态 ELF,渲染到 SYS_MMAP 缓冲 | 串口打印校验和,与 A1 一致 | 少映射一页 ⇒ 校验和变 |
| A3 | 经显示提交号上屏(依赖 §2 的最小提交号) | QMP 取 PPM 与 A1 逐像素对账 | 提交后立刻 RELEASE ⇒ 画面回退文本 ⇒ 红 |
| A4 | 接输入:把 §3.7 的最小事件送进 MinimalSoftwareWindow::dispatch_event | 串口 slint-mvp: clicked;QMP 画面标题已变 | 不送事件 ⇒ 标题不变 ⇒ 红 |
| A5 | 实测:1280×800 整屏/脏区渲染耗时、内存占用 | 写进 docs/testing/baselines/(UTC 时间戳) | — |

**A2 的容量硬约束**:SYS_MMAP 单区间上限 64 页 = 256 KiB(mm.rs:2753),1280×800×4 要 1000 页,放不下。所以 A2 只能:(a) 用 256×192×4 = 192 KiB——这是首期唯一能塞进 mmap 的像样尺寸;(b) 或等 §3.2(即前述 §2.2)的表面对象落地。

**中文字形**：位图资产已重构为**正文与界面各一套**（`kernel/assets/font16x16_body.hex` 3 788 行、`font16x16_ui.hex` 3 777 行；ADR-570），与代码里的表由 `check-glyph-assets` 守着一致。**旧的 `font16x16.hex` 571 条已不存在**。

**停止与完成条件**:停止:A0 或 A1 失败 ⇒ 线 A 终止,不影响线 B。完成:A1–A4 全绿,A5 有读数;随后以"线 A 只作验证与对照,线 B 为长期路线"结案(**已裁决:同意此建议**)。

---

## 7 线 B:AuroraUI 自研轻量 UI(长期主线)

### 7.1 设计目标与原则

- 小:只做 Aurora 桌面需要的子集,总代码量先按 ≤ 15 000 行 Rust 规划(推断)。
- no_std + alloc,零 C,零外部运行时依赖。
- 声明式组件树 + 保留模式:状态变化 → 标记脏 → 只重算受影响区域。静止时零开销(不学 egui)。
- 渲染器只面向一个 PixelTarget:既能画到用户缓冲,也能画到宿主内存 ⇒ 界面逻辑可在宿主 cargo test 全覆盖。
- 每个控件可单独测试:布局结果与绘制命令是数据(Vec<DrawCmd>),可断言。
- 与 .slint 共存期:host-ui 继续用 Slint;AuroraUI 的外观以宿主截图为视觉基线。

### 7.2 crate 划分(建议;登记前不建)

```
aui-core      布局、组件树、事件、动画、主题令牌          no_std + alloc,无后端依赖
aui-render    PixelTarget trait、绘制命令、栅格化、字体    no_std + alloc
aui-widgets   控件库                                   只依赖 aui-core
aui-shell     桌面壳控件(任务栏、Dock、启动台、窗口框架)  依赖 aui-widgets
aui-app       应用框架:事件循环、窗口协议客户端           依赖 aui-core + 窗口协议
aui-host      宿主端后端:画到内存/PNG/winit             仅预览与测试(std)
```

依赖方向:aui-host → aui-app → aui-shell → aui-widgets → aui-core ← aui-render;禁止反向;aui-core 不得依赖 aui-render。规则进 module-dependencies.md 并配门禁。

### 7.3 三棵树

| 树 | 谁拥有 | 何时重建 |
|---|---|---|
| 视图描述(View) | 应用代码 | 状态变化时重新生成 |
| 组件树(Widget/Element) | aui-core | 与 View 做差异比对,只更新变化节点 |
| 渲染对象(Render Object) | aui-render | 仅在布局/样式脏时重算 |

### 7.4 布局契约:把宿主端踏过的坑写成约束

两遍约束布局(父给约束、子报尺寸、父定位置),与 Flutter/Slint/CSS 的最小公共子集:

| 容器 | 对应 .slint | 说明 |
|---|---|---|
| Row/Column | HorizontalLayout/VerticalLayout | 主轴/交叉轴对齐、间距、内边距、flex |
| Stack | 绝对定位容器 | 显式 x/y/w/h |
| Grid | GridLayout | 拉伸分配规则写死、可测 |
| Scroll | Flickable/ScrollArea | 视口 + 内容尺寸 |
| Overlay | PopupWindow | 浮层独立层级 |

**把宿主端踏过的坑写成布局契约**:
- 子元素默认不垂直居中:交叉轴对齐必须显式指定,默认 start。(宿主实测:HorizontalLayout 不会把子元素拉伸到整行高度,默认顶对齐。)
- 布局内元素不许手动 x/y:构造期直接拒绝。(宿主实测:在 HorizontalLayout/VerticalLayout 内的元素上设置由布局管理的位置属性会编译报错;修复用内部 Rectangle 包一层。)
- 整数与长度类型不混算:长度用 Px,与 i32 不隐式转换。
- 等分宽度语义先写死,且对等权重不保证等宽的坑要有专门测试:Row 的 flex 子项宽度按权重分配可用宽度,不受内容最小宽度影响,除非声明 min_width;与 Slint 不同,必须有单元测试固定语义。
- 文本换行高度可预测:最大行数与是否换行是显式属性;高度 = 行数 × 行高,布局阶段可算。
- 滚动容器内容尺寸是显式属性。
- 外层容器高度不得在内层布局已含上下内边距的基础上再加一份内边距。

### 7.5 渲染接口

```
trait PixelTarget {
    fn size(&self) -> (u32, u32);
    fn blend_span(&mut self, y: u32, x0: u32, x1: u32, color: Rgba);
    fn blit(&mut self, dst: Rect, src: &Image, src_rect: Rect);
    // ...
}
```

- 绘制命令是数据;测试直接比较命令列表(无需像素)。
- 按行渲染 + 脏区:给定脏矩形,逐行生成扫描线。
- 抗锯齿:圆角/路径用覆盖率(0..255),复用 Frame::put_mix 的思路。
- 阴影默认关;毛玻璃用"半透明 + 预模糊壁纸"近似。
- 不做:GPU、矢量字体的任意变换、复杂混合模式、滤镜。
- 内部统一 Rgba8888 预乘,输出到目标时转换。

### 7.6 文本方案(最大的单项工作量)

| 项 | 方案 | 取舍与风险 |
|---|---|---|
| 字形来源 | 预栅格化位图(固定字号)+ 可选矢量轮廓运行时栅格化 | 位图最简单最快最可测;中文体积大;矢量要写栅格化器 |
| 字符集 | 先覆盖 ASCII + 常用 3500 汉字 + 本项目符号 | 全 CJK 约 2 万字,位图数十 MB,不可行 |
| 整形 | 首期不做复杂整形;只做 LTR、等宽/比例字距、CJK 全角 | 与 fbcon 双宽格一致 |
| 换行 | 按字符宽度贪心;CJK 可任意字间断行,西文按空格 | 单元测试覆盖标点避头尾最小集 |
| 度量 | 字体度量表常量化,布局阶段可算 | 解决宿主行高不可靠问题 |
| 输入法 | 事件模型预留 Text/Preedit;**已裁决:必须有拼音候选框**(范围扩大,工作量显著增加) | 需在后续方案修订中单独估算 |

### 7.7 动画与时间

- 动画 = 随时间变化的属性(f32 插值 + 缓动);由应用事件循环的帧时钟驱动。
- 静止时不请求下一帧(无动画 = 零重绘)。
- 缓动只做 linear/ease-out/ease-in-out。
- 拖动中禁用属性动画(对应宿主实测:桌面图标拖动闪烁的根因):Interaction::Dragging 自动旁路动画插值。

### 7.8 主题与样式

- 令牌化:颜色、间距、圆角、字号、阴影、动画时长全部来自 Theme;控件不得写字面量。
- 宿主 theme.slint 只有 56 行,而大量尺寸散落在各控件里。AuroraUI 要求尺寸也走令牌,并支持整体缩放系数。
- 暗/亮两套 + 毛玻璃强度 + 减少透明度开关。

### 7.9 输入与交互

- 命中测试在合成器(窗口级)与组件树(窗口内)各做一次;
- 手势:点击、双击、右键、拖动(带阈值)、悬停(带延迟)、滚轮、键盘焦点遍历;
- 指针抓取:按下后后续移动/拾起锁定到该控件;
- 无障碍:每个控件有 role/label/value(只做数据结构,首期不接读屏)。

### 7.10 GUI 能力范围归属

| 能力 | 归属 | 首期 |
|---|---|---|
| 桌面(壁纸、图标网格、框选、拖动、右键菜单) | aui-shell | 含大/中/小图标、自动排列、网格对齐、排序(逻辑已在宿主 desktop.rs,可整体搬) |
| 窗口框架(标题栏、三键、拖动、缩放、最大化/全屏) | aui-shell + 合成器 | 装饰客户端画(**已裁决**),与宿主一致、主题统一;合成器只给命中区域与行为 |
| Dock / 任务栏 | aui-shell | 悬停预览走 §3.8 |
| 启动台、控制中心、通知中心、日历/网络弹层、电源菜单 | aui-shell | 逻辑与布局可平移 |
| 17 个应用 | 应用 crate | 按 §8.3 顺序迁 |
| 终端 | 应用 | 复用内核 Term/TTY 语义;不直接依赖 fbcon 内部 |

---

## 8 控件与组件拆分规范

### 8.1 粒度与分层(五层)

| 层 | 名称 | 内容 | 例子 | 依赖规则 |
|---|---|---|---|---|
| T | 令牌 | 颜色/间距/圆角/字号/动画 | theme/theme.slint | 无依赖 |
| P | 原子 | 无业务、无子控件的最小视觉单元 | Label Divider Card GlassPanel Avatar ProgressBar RowIcon IconTile | 只依赖 T |
| W | 控件 | 有交互状态的通用控件 | Toggle Segmented AccentSlider SearchBox MiniSelect LinkButton ConfirmDialog ScrollArea Breadcrumb WindowDot | 依赖 T、P;不依赖应用或壳 |
| C | 复合组件 | 可复用区块 | Section OptionRow SidebarRow PageHeader FileRow SettingsTile ControlTile NotificationCard | 依赖 T、P、W;不依赖具体应用 |
| S | 壳 | 桌面级结构 | Dock TaskBar Launcher DesktopIcons ContextMenu ControlCenter WindowFrame | 依赖 T、P、W、C |
| A | 应用 | 一个应用的全部界面与状态绑定 | FilesApp SettingsApp | 依赖以上全部;应用之间互不依赖 |

规则:只许向下依赖;同层只在 C 层允许有限依赖(须登记);W 层以下不得出现业务词。

### 8.2 控件规格模板(docs/ui/widgets/<name>.md)

```
# <Name>
层级:W | C | S
职责:一句话
属性(in):名称 / 类型 / 默认 / 取值范围 / 说明
状态(内部):默认 / 悬停 / 按下 / 聚焦 / 禁用 / 选中 / 加载
回调(out):名称 / 参数 / 触发时机
令牌:用到的 Theme 令牌(不允许字面量)
布局契约:最小/首选/最大尺寸;溢出行为(裁剪/省略/滚动)
交互:点击/双击/右键/拖动/键盘/滚轮
动画:哪些属性动画、时长、缓动、拖动中是否旁路
无障碍:role / label / value
视觉基线:截图文件名 + 像素对账容差
已知坑:从宿主端迁移时踏过的坑(可选)
测试:布局 / 命中 / 绘制命令 各至少一条
```

### 8.3 现有控件归类与迁移优先级

| 层 | 控件 | 优先级 |
|---|---|---|
| T | theme.slint | P0(先于一切) |
| P | label divider card section-title avatar row-icon icon-tile progress-bar glass-panel boot-glass wallpaper-swatch wallpaper-preview | P0 |
| W | toggle segmented segmented3 accent-slider search-box mini-select link-button scroll-area breadcrumb confirm-dialog drag-area window-dot tray-button | P1 |
| C | section option-row sidebar-row page-header file-row settings-tile control-tile | P1 |
| S(构件) | dock-button desktop-icon window-frame | P2 |
| S(壳) | dock task-bar launcher desktop-icons context-menu control-center notification-center notification-card calendar-popup network-popup power-menu widgets | P2 |
| A | 17 个应用(先迁 calculator trash monitor,最后 files settings) | P3:先迁无复杂文本输入的 |

### 8.4 命名规范

- 控件 PascalCase,不带前缀;crate 名带 aui- 前缀。
- 属性 snake_case(Rust)/kebab-case(.slint);回调以动词开头。
- 文件:一个文件一个公开控件,文件名 = 控件名 kebab-case。
- 令牌 `<类别>.<语义>`(color.surface、space.md、radius.control)。

### 8.5 状态管理规范

- 控件无业务状态:W/C 只持有瞬时交互状态;值与选中项由父级传入、变化通过回调上报。
- 应用状态机放纯 Rust 模块并带单元测试(沿用 calc.rs/desktop.rs 的模式)。
- 跨组件共享状态走应用级 Model;壳与应用之间走窗口协议,不共享内存状态。
- 所有长度/次数/容量上限在构造期校验。

---

## 9 host-ui 的迁移拆分

目标:让同一份业务逻辑与界面描述同时服务宿主端预览与 Aurora 端运行。

### 9.1 迁移对应表

| **现状(实测 2026-12-09)** | 拆成 | 说明 |
|---|---|---|
| **14 个模块，6 792 行** | 见下面的三类（三类之和 = 3 814 + 1 592 + 1 386 = 6 792）| **上一版写的「12 个、 5 382 行」已过期** |
| **8 个纯逻辑模块**（browser/calc/desktop/editor/lunar/mail/maps/store，**3 814 行**）| `aui-logic`(no_std + alloc) 或各应用 crate 的 logic 子模块 | **它们不用 `slint::`，也不用 `std::`** |
| **4 个用 `std::` 的模块**（dock/files/model/monitor，**1 592 行**）| 同上，但**需先抽掉 std 依赖** | `files.rs` 与真实文件系统耦合，是唯一需真改结构的 |
| **2 个用 `slint::` 的模块**（main/photos，1 386 行）| `host-shell`（Windows，保留 Slint）| **不是迁移对象** |
| `ui/**/*.slint` | 线 A 验证期不动；线 B 期间作为视觉基线 | 两条线都不删 |
| crates/host-svc / host-fw / host-tcp / host-aurorafs / host-initramfs / host-pvclock | 不动 | 与 UI 无关 |

### 9.2 迁移门禁与前置要求

- 每搬一个模块,cargo test 读数前后一致;宿主 host-ui 构建与截图对比不变;一个模块一个提交。
- **前置要求**:迁移前先把 main.rs:3 的 crate 级 allow 拆成模块级,否则新 crate 会继承一个"lints 全部关闭"的起点,与 §13.2 的 deny 要求互相打架。必须先让宿主端受管,再谈迁移。

---

## 10 里程碑、判据与负样本

每条判据配一个能让它变红的负样本。下列"读数"都是待取,本文档不预填。T0–T4 不依赖图形栈,可与 G 系列并行、也可更早开始;G0.5–G0.7 是硬前置。

### 10.1 里程碑表 G0–G11

| 里程碑 | 内容 | 主判据 | 负样本 | 依赖 |
|---|---|---|---|---|
| G0 | 本方案评审通过;§12 拍板;起草 ADR | 使用者批准 + ADR 已采纳 | — | — |
| G0.5 | 像素缓冲容量:表面对象;登记容量基线 | 一块 1280×800×4 能创建、能被两个进程映射;check-capacity-baseline 绿 | 窗口数超上限 ⇒ 明确报错;容量不登记 ⇒ 门禁红 | G0 |
| G0.6 | 跨进程句柄传递:HANDLE_SEND/RECV | 客户端把表面句柄传给合成器,合成器能只读映射;发送方原句柄失效 | 缺 RIGHT_TRANSFER ⇒ E_DENIED;队列满 ⇒ E_EXHAUSTED;传死句柄 ⇒ E_BAD_HANDLE | G0.5 |
| G0.7 | 事件通知:SYS_EVENT_CREATE/WAIT | 客户端拿到"帧用完";无忙等 | 不写通知 ⇒ 客户端永久拿不到下一帧 ⇒ 红 | G0.6 |
| G1 | L0 第一片:SYS_DISPLAY_INFO + PRESENT + ACQUIRE/RELEASE,用户态提交一块纯色矩形 | QMP 取 PPM:指定矩形像素 == 预期色;RELEASE 后文本回来 | 不 ACQUIRE 直接 PRESENT ⇒ 返回错误且画面不变;越界矩形 ⇒ 被拒 | G0.5 |
| G2 | 线 A:A0–A2 | 见 §6 表 | 同表 | G0.5、G0 |
| G3 | 线 A:A3–A5 或判定终止 | 见 §6 表 | 同表 | G1、G2 |
| G4 | L0 第二片:窗口缓冲协议最小子集 + 合成器雏形 | QMP:重叠区像素 == 预期叠加;移动窗口后露出区正确 | 不 commit ⇒ 画面不更新;越界 damage ⇒ 被拒 | G1、G0.6、G0.7 |
| G5 | L0 第三片:输入——56–59 真实实现、滚轮、焦点、指针抓取 | 点 A 只让 A 收到;拖动期间锁定 A;输入延迟实测读数 | 点空白 ⇒ 无窗口收到;抓取中切走 ⇒ 抬起仍回 A;不实现 59 ⇒ 键永远被独占 ⇒ 红 | G4 |
| G6 | 线 B:aui-core + aui-render + aui-host,宿主 cargo test 全绿 | 绘制命令断言 + 宿主 PNG 与截图像素对账 | 改一个令牌值 ⇒ 命令变 ⇒ 红;改权重 ⇒ 宽度断言红 | G0 |
| G7 | 线 B:P/W/C/S 层 **47 个控件**迁完 | `ALL_WIDGETS` 47 个名字；`check-ui-widgets` 门禁绿 | 删一个规格 ⇒ 门禁红 | G6 |
| G8 | 线 B:壳 + 第一个应用(计算器)跑在 Aurora 上 | QMP 截图与宿主同一场景对账 | 少注册一个协议消息 ⇒ 应用起不来 | G5、G7 |
| G9 | Dock 预览 / Alt-Tab / 最小化 | **三项都实现且有测试**：`preview`+`dock_preview_rect`；`AltTab`+`finish_alttab`（ADR-552）；`set_visible(id,false)`+`minimize_keeps_preview` | ✅ `close_invalidates_preview` 已实测返错不是野指针 | G8 |
| G10 | 其余应用逐个迁移;files/settings 最后 | 每个应用:宿主与 Aurora 同一场景对账 | 同上 | G8 |
| G11 | 性能回归门 | 单帧合成耗时 < 16 ms;present 搬运字节 < 整帧 1/10;空闲时每秒写入字节数 ≈ 0 | 故意改回整帧搬 ⇒ 前两条同时红;故意每 tick 全量扫 ⇒ 第三条红 | G4、G8 |

**上表未列、但 §3.2 四条硬约束里要求的一项（实测 2026-12-09）：**

| 项 | 状态 | 说明 |
|---|---|---|
| **帧时钟（每帧一个 deadline / VSync 节拍）** | ❌ **未实现** | 上表没有它的行：G4/G5 只要求「能合成」与「输入对」，而 §3.2 的第四条硬约束只要求「不依赖立刻唤醒」。**帧时钟是一个独立未实现项**，不属于 G0–G11 任何一行的完成判据。|
| 它为什么没进表 | 主流合成器（wlroots/Sway）靠 poll 多路 + deadline 实现节拍；Aurora 首期取「单线程 + 不阻塞」，**帧时钟是后续增强，不是首期完成判据** | 如果把它当判据，会让 G4/G5 永远不能“完成” —— 那是把设计取舍误写成缺陷。|

### 10.2 像素对账容差与读数项

像素对账容差(建议):宿主 Slint 与 AuroraUI 抗锯齿算法不同,不可能逐像素一致;约定"结构相似",容差写进 docs/testing/p4-tolerance.md 风格文件。

G5 的输入延迟读数项:输入延迟必须实测(sync.rs 无 wake 的 p99 ≈ 16 ms 是模型值,不是仓库实测)。

G11 的由来:这个仓库三次性能事故都是"功能对了、性能坏了、没人量"。所以把"量"做成一条独立里程碑。

### 10.3 G11 三条判据的读数现状(ADR-633)

**下面只写实测到的。没测到的写未验证。**

| # | 判据 | 阈值 | 读数 | 来路 |
|---|---|---|---|---|
| 1 | 单帧合成耗时 | < 16 ms | **0.0064 ms（6400 ns）** | **实测**：`aui-calc` 宿主测试，20 次取最小，`Instant` 真实时钟 |
| 2 | present 搬运字节 | < 整帧 1/10 | **1%（1408 px / 5632 B / 307200 B）** | **实测**：ADR-638，`CountingTarget` 交叉验证 |
| 3 | 空闲每秒写入 | ≤ 64 B/s | **0 B/s（空闲帧一字不写）** | **实测**：ADR-634，`CountingTarget` 数真写像素 |

### 10.3.1 第 1 条的读数必须带来路

**6400 ns 是宿主 Windows 上的读数，不是 Aurora 的运行环境。**

它能说明的只有一件事:这个合成实现在**一个通用 x86-64 上执行 240×320 的三棵树合成**
只需微秒级。它不能说明 Aurora 的帧预算达标 —— 因为
真正的成本在 `present` 与驱动侧，而那两部分本机没有。

**判据的写法因此是「测到了，且远低于阈值」，不是「G11 第一条达标」。**

### 10.3.2 第 3 条：测的是「空闲帧写不写」，不是「一秒写多少」

ADR-634 引入 `CountingTarget`：一个包装任意 `PixelTarget` 的计数器。
它在 `fill_span` 里只数**真正写的**那些像素（`x1 > x0` 才计）。

判据实测的是：**一个空闲帧写 0 字节** ⇒ `IdleBudget { idle_ms: 1000, bytes_written: 0 }`
⇒ `bytes_per_sec() == Some(0)` ⇒ `idle_ok() == true`。

**它不能说的：**一个真正跑着的事件循环在一整秒里写了多少。
那需要事件循环本身，而宿主测试与内核侧都没有。

**所以这一条的状态是「判据被测到了（空闲 ⇒ 0），而事件循环下的真实写入率仍未验证」。

### 10.3.3 第 2 条现在有交叉验证了(ADR-638)

ADR-596 的 1% 来自 `CalcFrame.written`。而那个数是 `execute_regions` **自己报**的。
一个自报的分子不能直接当判据 —— 它必须被另一个仪器对账。

ADR-638 用 `CountingTarget` 包了一层，断言两者相等：

```text
let mut ct = aui_core::CountingTarget::new(&mut mt);
let f = render_calc_frame(&a, &b, &mut ct, ...)?
assert_eq!(f.written as u64, ct.pixels());   // 自报的 == 实测的
```

**实测：两者相等（都是 1408 px）。**
**变异（`written: stats.written + 1`）精确变红：`left: 1409, right: 1408`。**

**所以 1% 这个读数现在有两个仪器对账 —— 而不是一个自报值。**

---

## 11 风险与红线

### 11.1 风险表(均为推断,未验证;标★的是已经在这个仓库发生过的同类事故)

| 风险 | 影响 | 缓解 |
|---|---|---|
| ★ 合成器主循环被同步长等待堵死 | 点击延迟数秒到十几秒(§305 实测16秒) | 一切 I/O/加载异步 + 轮询;一帧预算16ms;G11 加"单帧耗时"读数 |
| ★ 整帧搬 MMIO | 点击卡顿(§312 实测) | 脏区合成;判据 = present 搬的字节数 < 整帧的1/10 |
| ★ 每节拍全量扫描缓冲 | 约140ms的鼠标移动卡顿(S6u实测) | 增量签名;扫描成本进benchmark |
| ★ 容量表满(VMO 16 / 句柄 16 / 服务 4) | "起不来"看起来像"卡住" | §2/§4 扩容量并登记;所有上限在构造期拒绝并报名字 |
| UX 与 fbcon 冻结契约互斥 | 现有判据变红;RELEASE 后黑屏 | §3.5 红线1 + §3.6 FROZEN 单向闩 |
| Slint no_std 能力不足 | 线 A 终止 | A0 用正确特性集;失败不影响线 B |
| 中文字体体积与栅格化工作量 | 线 B 最大工作量 | 子集化 + 矢量;先用 font16x16.hex 的 571 字做基线 |
| 帧缓冲 UC- 写慢;TCG 下帧率低 | 体验差 | 普通内存合成 + 块拷贝;G1/G4 实测 |
| 用户态无堆、同步原语无 wake | 无法 alloc;事件循环不能"事件一到就醒" | 先补分配器;通知走 eventfd;动画用帧时钟 |
| 共享缓冲生命周期(客户端崩溃) | 合成器读到悬垂映射 | 表面归内核对象;客户端退出句柄回收;合成器持独立引用 + 世代校验 |
| 合成器崩溃黑屏 | 不可用 | init 监督重启 + fbcon 接管(§3.6 前提) |
| MAX_SVCS = 4 未受门禁管 | 改了没人咬,漂了没人知 | §4.3:先纳入 capacity-baseline.toml |
| /etc/config 改动连带三处 | 红在两格不相干用例 | §4.5 三处联动写进 T1 判据 |
| 工作量远超预期 | 项目拖延 | 严格分片:每片一个ADR、一个判据、一个负样本;线A随时可终止 |
| 两条线文档/代码漂移 | 浪费 | .slint 只读作为基线;规格以 §8.2 模板为准 |
| 引入 LVGL(C)带来的 FFI/门禁/并存成本不确定 | 若 ADR-345 被批准,会新增一整套工具链与审查成本 | 先做最小可行性验证(见 ADR-345 提案稿 §5);AuroraUI(线B)不等结果 |

### 11.2 红线(违反即停)

① 不改 mm/sched/trap 的既有语义(新增对象不算改语义,但要走 ADR + 容量基线)。
② 不预分配 syscall 号;每个新号由真实调用者 + 正反用例逼出,一次批准、一起定。
③ ACQUIRE 之前现有行为逐字节不变;任何让现有判定表变红的改动先回退。
④ gui 路径不许调用 freeze_band(§3.6),除非同时有 thaw 与负样本。
⑤ 不为通过门禁而放宽判据;"检测到"不等于"已恢复";"能跑"不等于"值得选"。
⑥ 没验证过的一律写"未验证"。
⑦ 新增 unsafe 必须登记白名单;新增锁必须改 lock-order.md。
⑧ 不引入 C(**注:§12第7条已提出修订提案,正在评审,尚未批准生效**);新增第三方 crate 必须过 SBOM 与许可审查。
⑨ 本文不是授权:任何代码改动都要先经使用者批准并有 ADR。

---

## 12 未决事项(15 个待拍板点)— 已裁决,详见《AUI方案-待裁决清单.md》

本章原列 15 个待拍板点,**全部已由使用者裁决**,详细裁决内容与状态见同目录《AUI方案-待裁决清单.md》。简要汇总:

- 前 4 项硬前提:① GUI 范围提前,与服务器化计划并行;② 像素缓冲采用表面对象方案(窗口数上限 10,≈78MiB);③ 句柄传递新增 SYS_HANDLE_SEND/RECV(对齐 SCM_RIGHTS,队列上限8);④ 事件通知直接做 SYS_EVENT_CREATE/WAIT(对齐 eventfd)。
- 第 7 条(LVGL/引入C):已提出 ADR-345 修订提案,**正在仓库评审流程中,尚未批准**,当前仍维持"不引入C"的硬约束。
- 第 9 条(输入法):范围扩大为"必须有拼音候选框",超出原建议,工作量需单独估算。
- 其余各条均按文档原建议(即当前主流系统的共同做法)裁定。

---

## 13 文档与代码规范

### 13.1 文档规范

| 项 | 规定 |
|---|---|
| 位置 | 设计草案 docs/design/;ADR docs/adr/ADR-NNN-<一句话>.md;控件规格 docs/ui/widgets/<name>.md;协议 docs/ui/protocol/;基线 docs/testing/baselines/<UTC>-<名>.txt |
| 头部 | 标题;状态(草案/提议/已采纳/废弃 + 日期 + 证据);关联;写作纪律引用块 |
| 结论标注 | 每条结论标【实测】(给文件与行号/日志)或【推断】;"字段已声明"≠"已支持";"方案可行"≠"方案已验证" |
| 数字来路 | 引用数字写清来自哪一跑/哪份日志/哪个文件;拆不开的差值显式写"不归因" |
| 行数口径 | 统一用 wc -l;不用 split("\n") 的口径,两者差 1 |
| 冲突处理 | 与已采纳 ADR 冲突:以 ADR 为准,差异记入"未决",不自行改已验证的结论 |
| "未做"复核 | 引用任何"未接/未做"之前先 grep 一遍 |
| 副本 | 同一份草案只保存一份;桌面副本、.bak 一律删掉,提交用显式文件名 |

### 13.2 代码规范

| 项 | 规定 |
|---|---|
| 语言与 edition | Rust 2021;#![no_std] + extern crate alloc(aui-host 例外,标 std) |
| Lints | 工作区统一:unwrap_used/expect_used/dbg_macro = deny;panic = warn;missing_docs = warn;unsafe_op_in_unsafe_fn/undocumented_unsafe_blocks = deny |
| 禁止 crate 级 allow | 不许像 host-ui/src/main.rs:3 那样用内层 #![allow(...)] 关掉整套 lints;需要豁免就逐处 #[allow] 并写理由 |
| 错误 | 不吞错;Result 往上传;不用 unwrap_or_default 掩盖失败;错误分类沿用 A/B/C/D |
| 容量 | 所有列表/缓冲有显式上限,构造期校验并拒绝;不写"按段开缓冲"式大分配;上限报名字 |
| 纯逻辑与副作用分离 | 业务状态机放纯模块并带单元测试 |
| 注释 | 说明为什么与踏过的坑;每个 pub 项有文档注释 |
| 提交 | 一个切片一个提交,显式文件名;提交信息写:改了什么、读数前后、负样本一句话 |
| 门禁 | 新 crate 登记 crates.toml 与根 Cargo.toml;新依赖边登记 module-dependencies.md |
| 视觉基线 | 控件外观以宿主截图为基线;改视觉必须更新基线并说明原因 |
| 目标清单 | 纯文本,每行一个单元名,# 注释,/etc/targets/<cli\|gui>.list;依赖顺序 = 清单顺序 |
| 元包 | aurora-desktop 只含清单与依赖声明;minimal 不得含其任何文件 |
| 回退日志 | 任何目标回退必须屏幕或串口打印 init: target=<x> 回退 <y>: <原因>;该行属日志契约 |
| 测试三件套 | 每个控件:布局、命中、绘制命令各至少一条 |

---

## 附录

### A 术语表

| 术语 | 含义 |
|---|---|
| 表面(surface)/ 缓冲(buffer) | 窗口的可见内容抽象 / 其像素存储 |
| 合成器(compositor) | 把各窗口合成为最终画面并分发输入的进程 |
| 脏区(damage) | 自上次提交以来发生变化的矩形 |
| 保留模式 / 立即模式 | 控件树长期存在并局部更新 / 每帧重新描述整个界面 |
| 令牌(token) | 命名的设计常量(颜色、间距、圆角等) |
| eventfd | 一个64位计数器,可 read/write,用作"有事发生"的通知 |
| dma-buf | Linux 下跨设备/进程共享 GPU 缓冲的内核对象;Aurora 无 GPU 加速,首期不需要,但接口形状留出位置 |
| L0 | 本文档对"系统层最小可用图形栈"的分期代号,对应 §2/§3 的地基与设计 |

### B 参考文献

- 《AUI 方案草案(含可选安装)V1.1》(2026-12-04,内部文档,本文档的主要基础材料)。
- 《Aurora OS 完整化开发文档 v1.2》(内部文档,总设计 §4.19/§4.21 等章节的出处)。
- AGENTS.md、BACKLOG.md、COORD.md(仓库根,权威优先级与逐轮实测记录)。
- docs/adr/ADR-170、ADR-176、ADR-179、ADR-239、ADR-263、ADR-266、ADR-277、ADR-313/314/315、ADR-317、ADR-336、ADR-337(各决策出处,详见正文引用)。
- docs/architecture/capacity-baseline.toml、crates.toml、lock-order.md、module-interfaces.toml(容量与依赖基线)。
- docs/hardware/display/Framebuffer设计.md、docs/hardware/bringup.md(硬件相关现状文档)。
- Wayland 协议文档、Linux wl_shm/MIT-SHM/eventfd/epoll 手册页(主流机制对比参考)。
- Slint 官方文档(no_std/MCU 渲染后端说明,1.19 版本)。

---
## 附:事实核对与修订记录(2026-12-05)

并入仓库前做了一次逐条核对。核对对象是仓库 HEAD `52a4205` 的源码、资产与
`docs/baseline-snapshot.json`;行数一律 `wc -l`。

**已改正(原稿 → 实测,出处)**

| 位置 | 原稿 | 实测 | 出处 |
|---|---|---|---|
| §1.1 像素写入 | frame.rs 342 行 | **356 行**,16 个 `pub fn` | `wc -l kernel/src/display/frame.rs` |
| §1.4 .slint 合计 | 95 个 / 13 788 行 | **95 个 / 13 693 行** | `ui/**/*.slint` 递归 wc |
| §1.4 壳层 | 12 个 / 1 611 行(+ boot/ 6 个 / 633 行) | **18 个 / 2 238 行**;仓库**没有** `ui/boot/` | `ui/shell/**/*.slint` |
| §1.4 main.slint | ~~1 323~~ 行 | **1 322 行** | `wc -l` |
| §2.3 handle::transfer | handle.rs:1915 | **handle.rs:1920**(1915 是文档注释) | grep `pub fn transfer` |
| §4.5 判定行 | tools/aurora.py:12223 | **:12566** | grep `config_sha` 断言行 |
| §4.5 ktest 期望 | initramfs.rs:17,43-44 | 另加 **:14**(`entry_count()==6`) | 读该文件 |
| §6/§11 中文字形 | font16x16.hex 532 字 | **571 条**(`WIDE_CP` 同为 571);旧的 532 已过期,属**源码注释待修** | 资产逐行计数 |

**核对为正确、不需要改的**:MAX_VMO_PAGES=16、MAX_VMOS=16、MAX_LAZY_PAGES=64、
MAX_AS_MAP_PAGES=16、MAX_SVCS=4(`supervise.rs:11`)、MAX_STARTUP_HANDLES=16 与
MAX_STARTUP_TRANSFERS=13(`user.rs:330/332`)、fbcon.rs **5 128 行** / 138 个 `pub fn`（2026-12-31 复核，2026-12-21 ADR-788 后为 5 115 行，原 11 186 行） /
零 `unsafe`（仅注释提及）、gpu.rs 270 行（2026-12-30 复核，原 269 行）、mm.rs 4 116 行、
host-ui/src/main.rs 1 196 行、photos.rs 188 行、12 个纯逻辑模块合计 5 382 行、theme.slint 56 行、
components 35 个 / 2 026 行、apps 17 个 / 4 671 行、apps/settings 23 个 / 3 380 行、
desktop.rs 32 个测试、lunar.rs 12 个测试、`freeze_band` 在 fbcon.rs:见注 且全文件只有一处
`FROZEN.store`(单向闩成立)、56–59 号在 `user.rs:5583-5586` 全为 `nosys()`、
`nosys()` 在 :5043、44/45 号分派臂在 :5487/:5489、`pub const SYS_*` 共 85 个、
`user/` 全树 0 处 `global_allocator` 与 `extern crate alloc`、mouse.rs 全文无
wheel/IntelliMouse、gpu.rs 0 处 `read_volatile`/`write_volatile`、`native-ui/` 存在、
`check-capacity-baseline` 扫描范围确为 `kernel/src/**/*.rs`(aurora.py:7170)、
`sync.rs` 退避 1/2/4/8/16 ms 封顶 16(:20-21)、Slint 依赖 `=1.19.0`。

**仍是【推断】、本稿不改成结论的**:①"10 窗口 × 双缓冲 ≈ 78 MiB"的容量预算尚未登记进
`capacity-baseline.toml`;②G4/G11 的 16 ms 帧预算与"present 字节 < 整帧 1/10"未实测。

---

## 附：完成度声明（实测 2026-12-09，见 ADR-709）

**本节是本文档的最终交代：哪些已完成、哪些受限、为什么。**

### 一、已完成且实测通过的

| 项 | 读数 |
|---|---|
| **W1–W17 十七条内核判据** | `framebuffer` 档实测 **全 true**（`run-23231`）|
| **四条硬约束** | ①②③④ **已实现**；帧时钟未实现（设计取舍）|
| **合成到真屏** | W14 绿（ADR-667）|
| **事件循环** | W15/W16 绿（ADR-676）|
| **静态门禁** | `check 54/54` |
| **文档一致性** | 过期计数与矛盾全修（ADR-690/693/703/705/707）|

### 二、本机不可完成的（必须如实标出）

| 项 | 原因 |
|---|---|
| **§4.9 T0–T6** | 需真实 gui 启动目标，而它依赖 §9 的 host-ui 迁移 |
| **§9.1 / §9.2** | `crates/host-ui` **不在根 workspace**（`crates.toml` 写明随 WIP 推迟登记）|
| **帧时钟** | 设计取舍 —— 不属于 G0–G11 任何一行的完成判据 |
| **真机（M7）** | 51 条全是「待测/未验证」，本机没有真机 |
| **完整 `test` 判定表** | `make_fat32_rw.py` 造不出 NVMe 卷 |

### 三、仍未定位的（不假装已解决）

| 项 | 现象 |
|---|---|
| `t_heapprobe_heap` | **抖动**：`served` 32 vs 73；残留为 0 说明收尾修复仍在 |
| `t_elf_load_run` | 既有 FAIL（VA 已被登记）|
| W1–W14 | 抖动未定位 |
| `ExecStats.pixels` | 仍无读取者（ADR-648）|
| `wrap` / `for_each_line` | 仍两份实现（ADR-522/604）|

### 四、一句话结论

**本文档 13 章里 11 章完成；两章（§4 gui 启动目标、§9 host-ui 迁移）写完了设计，**
**但实现依赖本机不具备的条件 —— 那不是「没写」，是「本机做不到」。**

---

## 附：ADR-800 自研 AUI 桌面的 Files / Monitor 实现现状（2026-12-23）

> 以下是 `crates/aui-desktop` 当前实现快照，不改变上文 2026-12-05 的历史草案结论；权威实现与读数见 ADR-796..800 与 `BACKLOG.md`。

- **Files（`crates/aui-desktop/src/apps/files.rs`，`no_std`/零堆/零 unsafe）**：进程内固定容量可写文件树（13 个基础目录 + 3 个动态槽；每目录最多 8 项、回收站 6 项、剪贴板 4 项），支持导航/历史/路径编辑、搜索、隐藏项/扩展名/复选框/分隔线开关、多选/全选、名称/大小/日期排序（目录在前、日期升序=最新在前）、0–100 缩放、新建文件夹/文本、重命名、复制/剪切/粘贴（克隆/移动/防自身子树）、删除/还原/永久删除/清空与通知；右键菜单普通 10 项（188×319）/回收站 4 项（188×133）、“更多”4 项（210×140）。**边界**：演示树未接 VFS/不落盘。
- **Monitor（`crates/aui-desktop/src/apps/monitor.rs`）**：7 个初始进程（PID1/52 受保护）、最多 12 项、40 格 CPU/内存/磁盘/网络历史、4 核利用率、确定性 LCG `tick`；进程/性能双页、名称/CPU/内存/PID 排序、受保护进程拒绝结束、普通进程移出列表、2×2 性能卡与历史柱状图；通知不随每秒刷新清除。**边界**：演示数据，未接真实调度器/采样/kill。
- **视觉与交互**：`lib.rs` / `paint.rs` 按 `crates/host-ui/ui/apps/{files-app,monitor-app}.slint` 与 `crates/host-ui/src/{files,monitor}.rs` 的几何/颜色 token 对齐；`aui-desktop` 宿主测试 **36 passed**（含 `FilesState <= 8192`、`MonitorState <= 4096` 栈预算护栏），`aui-render` **61 passed**，`aurora.py check` **57/57 ok**；QEMU/OVMF/KVM 19 张截图复验 Files 菜单/搜索/缩放/回收站与 Monitor 进程/性能/结束进程。
- **关联记录**：ADR-796（desktop-ui 镜像）、ADR-797（脏区合并/窗口栈/悬停）、ADR-799（按 host-ui 重写渲染与 8 位 alpha）、ADR-800（本轮 Files/Monitor 升级）。


## 附：ADR-801 AUI 图标抗锯齿与解析软阴影（2026-12-23）

> 本条为最新实现快照，不改变上文历史草案结论；权威读数见 ADR-801 与 `BACKLOG.md`。

- **图标**：`crates/aui-desktop/src/paint.rs` 的 `Pen` 改为 SDF 抗锯齿图元（1/4 像素定点 `rrect_sd8`/`cov8`/`blend_cov`、`rrect_g`、`line_g`、`ring`/`ring_ex`/`ring_gap`、`arc_upper`/`arc_lower`/`arc_right`、`moon`）；`draw_icon` 签名与现有 60 余个 `Icon` 不变，桌面/Dock/启动器/内置应用图标统一获得平滑边缘。
- **阴影**：新增 `soft_shadow`（1/16 像素定点解析圆角矩形 SDF，无浮点/无堆/扫描线游程）与 `glass_panel_ex`；窗口聚焦 `(48,22,0xA6)`/非聚焦 `(32,22,0x66)`、面板 `(32,18,0x61)`、菜单 `(20,10,0x8C)` 对齐 host-ui `window-frame.slint`/`glass-panel.slint`/`Theme.shadow`；Dock 预览卡/气泡同步。脏区 `win_dirty_rect` x±48/顶 26/底 70、`panel_dirty_rect` x±36/顶 20/底 56；Esc 关闭右键菜单返回 `ctx_dirty_rect()` 覆盖外扩阴影。
- **读数**：`aui-desktop` 宿主测试 **38 passed**（新增 `desktop_icons_have_antialiased_coverage`、`window_shadow_gradient_is_soft`，并增 Esc 关闭脏区断言），`aui-render` **61 passed**，`aui-desktop` clippy 零告警，`aurora.py check` **57/57 ok**；QEMU/OVMF/KVM 8 张截图（`desk801-01..08.png`）复验图标 AA、窗口/面板/菜单/预览卡软阴影与关闭无鬼影。
- **关联记录**：ADR-796（desktop-ui 镜像）、ADR-797（脏区/栈/悬停）、ADR-799（host-ui 重写）、ADR-800（Files/Monitor）、ADR-801（本轮图标 AA + 软阴影）。


## 附：ADR-802 玻璃面板真实背景模糊与放大文字抗锯齿（2026-12-23）

> 本条为最新实现快照；用户明确裁决视觉观感按主流桌面优化、不再以 `host-ui` 为上限；权威读数见 ADR-802 与 `BACKLOG.md`。

- **像素读回**：`aui-core::PixelTarget` 新增默认 `read_pixel -> Option<u32>`（规范化 `0xFFRRGGBB`，默认 `None`，不破坏旧目标）；`MemoryTarget`/`ClipTarget`/`CountingTarget`/`TranslateTarget`/`RoundClip` 与内核 `FrameTarget`（`Frame::get` + `Frame::masks()` 解包 RGB）实现读回。
- **真实背景模糊**：`paint.rs` 新增 `blur_backdrop`——2 趟分隔式整数盒式模糊（半径 12px、32 槽栈环形 pending、无浮点/零堆/零 unsafe），圆角蒙版内写回；`glass_panel_ex` 先模糊背景再做软阴影与玻璃底，覆盖 Widgets/Dock/启动器/控制中心/右键菜单。
- **脏区一致性**：`render` 用 `expand_glass_clip` 对与裁剪包围盒相交的完整玻璃面板做不动点扩张并与屏幕求交，保证部分重绘先重画整块底图再模糊，与整屏渲染逐像素一致（含小屏 widget 与 Dock 重叠场景）。
- **放大文字 AA**：`draw_text_scaled_aa` 修正左/顶边缘钳制后仍保留小数权重的鬼影 bug（两采样点独立钳制），消除 clippy `manual_clamp`；`scale == 1` 路径不变。
- **读数**：`aui-desktop` 宿主测试 **40 passed**（新增 `scaled_text_bilinear_has_no_edge_ghost_and_keeps_gradient`、`glass_backdrop_blur_smooths_sharp_boundary_and_respects_rounding`），`aui-render` **61 passed**，`aui-desktop` clippy 零告警，`aurora.py check` **57/57 ok**；QEMU/OVMF/KVM 8 张截图（`desk802-01..08.png`）复验 Dock/启动器/右键菜单背景模糊、Widgets 磨砂玻璃、关闭无鬼影与时钟 AA。
- **诚实边界**：盒式模糊为近高斯非精确卷积，面板边缘 clamp 采样未读面板外一圈；部分重绘会按不动点扩张面板区域，未做背板缓存/分块调度；文字仍 4bit 位图双线性，无矢量字体；QEMU 仅 1280×800 稳定态，默认档 ktests/全量矩阵/Miri/真机/签名未验证；AOCI 索引未更新（MCP 不可用）。
- **关联记录**：ADR-796、ADR-797、ADR-799、ADR-800、ADR-801、ADR-802（本轮）。

## 附：ADR-803 Fluent 2 / Windows 11 视觉重做与圆角解析抗锯齿（2026-12-23）

> 本条为最新实现快照；权威读数见 ADR-803 与 `BACKLOG.md`。

- **主题与窗口壳**：Fluent 2 中性深灰表面（`#202020` 基底、`#2C2C2C/#2B2B2B` 分层、`#2D2D2D` 控件、三级文字白/`#C5C5C5`/`#8A8A8A`），默认强调色 `#4CC2FF`；窗口圆角 8px、标题栏 32px、聚焦/失焦 hairline `#484848/#343434`、左对齐图标+标题、右上 46×32 caption 按钮（关闭悬停 `#C42B1C`）、标题栏壁纸混色近似 Mica。
- **材质与控件**：保留背景模糊并改中性 Acrylic 底 + 低强度 `acrylic_noise` 颗粒；桌面图标彩色无底 + 下方投影，Dock 彩色图标/强调色活动线/彩色预览卡，启动器 Win11 开始菜单式搜索下划线 + 18 个彩色无框图标，控制中心强调色实心磁贴，右键菜单中性悬停；Files/Settings 导航改中性底+3px 强调竖条，控件/卡片 Fluent 圆角。
- **圆角解析 AA**：`capture_corners` 按像素抓取角块背景，`aa_round_corners` 用 `rrect_sd8`/`cov8` 将 `bg×(1-cov)+edge×cov` 写回（覆盖硬蒙版外侧半覆盖像素）；按像素 mask 支持局部脏区逐像素一致，不扩张 `render` 裁剪；弹层平移动画期间跳过。
- **读数**：`aui-desktop` 宿主测试 **41 passed**（新增 `round_corner_aa_blends_partial_coverage_and_skips_full_ones` 含硬边负样本），`aui-core` **105 passed**、`aui-render` **61 passed**，`aui-desktop` clippy 零告警，`aurora.py check` **57/57 ok**；内核 43,165,624 B、ISO 47,128,576 B，QEMU/OVMF/KVM 9 张截图（`desk803-01..09.png`）复验。
- **边界**：无 GPU/合成器，不宣称与 Win11 逐像素等价；文字仍 4bit 位图；Mica/Acrylic 为整数近似；AA 只覆盖半径 ≤8 四角；Dock+底部状态栏混合布局未重构；默认档 ktests/全量矩阵/Miri/真机/签名未复跑。
- **关联记录**：ADR-796、ADR-797、ADR-799、ADR-800、ADR-801、ADR-802、ADR-803（本轮）。

## 附：ADR-804 AUI 比例 UI 字体与真实 SemiBold（2026-12-23）

> 本条为最新实现快照；权威读数见 ADR-804 与 `BACKLOG.md`。

- **字体资产**：`tools/gen_aui_ui_font.py` 从 Noto Sans SC VF（OFL-1.1）生成 14px、基线 12、4-bit 灰度、Regular 450 / SemiBold 600 的 `crates/aui-text/assets/aui_ui_font.bin`（1,037,036 B），覆盖 3900 字形（ASCII 95 + 非 ASCII 3805，补入 28 个中文标点/排版符号）；每字形记录含 16 行位图 + left/width/advance，两档字重共用 advance。生成物 `aui_font.rs` 只 include_bytes! + 小常量；旧控制台 `font_ui.rs` 不动。
- **文本 API 与绘制**：`aui-text` 新增 `FontWeight`、`GlyphRows::Ui`、`ui_glyph`；`aui-desktop/src/paint.rs` 全量切到比例字体，宽度测量、搜索框/光标、居中/右对齐按 advance；scale=1 支持负左偏；scale>1 双线性采样按 advance×scale 与 left 平移、位图外按 0；`draw_text_semi` 用真实 SemiBold 代替 x+1 假描边；`— … “ ”` 优先真实字形。
- **读数**：`aui-text` **67 passed**、`aui-desktop` **41 passed**、`aui-render` **61 passed**，`aui-desktop` clippy 零告警，`aurora.py check` **57/57 ok**；内核 43,716,056 B / ISO 47,679,488 B，QEMU/KVM 9 张 `desk803-01..09.png` 复验。
- **边界**：无运行时 FreeType/ClearType，仍是 4-bit 位图；生成依赖本机 Noto 字体与 Pillow；内核控制台与 `aui-render` 保持旧等宽表；未复跑默认档 ktests/全量矩阵/Miri/真机/签名。
- **关联记录**：ADR-470、ADR-561、ADR-599、ADR-801、ADR-802、ADR-803、ADR-804（本轮）。

## 附：ADR-805 圆角/圆形解析抗锯齿与图标头像精修（2026-12-23）

> 本条为最新实现快照；权威读数见 ADR-805 与 `BACKLOG.md`。

- **解析 SDF AA**：`paint.rs` 新增 `norm_rad`、`RoundSdf`、`paint_cov_px`、`paint_round_row`、`paint_ring_range`；`fill_round`/`blend_round` 统一逐行整段 + 边界覆盖率混合，`stroke_round` 用内外双 SDF 环覆盖率，`fill_circle` 用圆 SDF，`glass_panel_ex` 顶部提亮改走 `paint_round_row`。
- **窗口圆角裁剪**：`RoundClip` 新增 `paint_pixel`/`paint_span` 解析 AA 裁剪，部分覆盖像素混到窗口底色 `C_BG2`；删除会被真实模糊/软阴影覆盖且留缺口的 `capture_corners`/`aa_round_corners`/`CornerBg`/`corner_origins`/`mix_cov` 及调用点。
- **图标与头像**：`Pen::stroke_r4` 提高最小描边半径（`vt=1`→`radius>=3`、`vt>=2`→`radius>=4`），`line_g` 投影整数除法四舍五入；新增 `draw_avatar`（AA 圆底 + `Pen` 矢量“X”），任务栏 `r=9`、启动器底部 `r=14` 替换旧硬边圆 + 点阵文字。
- **读数**：`aui-desktop` **43 passed**（新增/重写 3 条带硬边负样本的 AA 测试），`aui-render` **61 passed**，`aui-desktop` clippy 零告警，`aurora.py check` **57/57 ok**；内核 43,424,568 B / ISO 47,388,672 B，QEMU/OVMF/KVM 9 张 `desk803-01..09.png` 与 6× 裁剪 `crop_*2.png` 复验。
- **边界**：仍为 1280×800 @1× CPU 整数光栅、无 GPU/合成器；文字仍 4bit 比例位图；仅 QEMU/OVMF/KVM 稳定态与宿主测试，默认档 ktests/全量矩阵/Miri/真机/签名未复跑；SeaBIOS 传统 BIOS 路径仍在内核 `bootstrap_va_res` OOM，UEFI/OVMF 已实测可进桌面；AOCI 索引未更新（MCP 不可用）。
- **关联记录**：ADR-796、ADR-797、ADR-799、ADR-800、ADR-801、ADR-802、ADR-803、ADR-804、ADR-805（本轮）。

## 附：ADR-806 任务栏矢量图标与对称箭头光标（2026-12-23）

> 本条为最新实现快照；权威读数见 ADR-806 与 `BACKLOG.md`。

- **解析图元**：`Pen::arc_sector` 以半径带 SDF × 角度楔形覆盖率解析绘制上/下/右弧段，替换 `arc_upper`/`arc_lower`/`arc_right` 旧折线；`Pen::convex` 4×4 子采样填充凸多边形；删除 `fp_x4`/`fp_y4`。
- **托盘图标**：Wi-Fi=圆点+三段弧（r5/9/13，span80）；音量=实心凸多边形扬声器+r5/9 双声波；电池=圆角外壳+终端帽+约 82% 电量条；滑杆=旋钮半径 3；新增 `draw_ime_glyph`（圆角口字框+居中竖画）替代 14px 点阵“中”。
- **对称光标**：`cursor_inside` 1/16px 定点描述等腰三角形箭头+圆角竖柄，`draw_cursor` 8×8 子采样黑描边+白芯，关于热点 x 严格镜像并带 AA；`Desktop::cursor_rect` 同步为 x±10、y..y+22。
- **读数**：`aui-desktop` **45 passed**（新增镜像光标与 Wi-Fi 弧段对称两条测试），clippy 零告警，`aurora.py check` **57/57 ok**；内核 43,466,184 B / ISO 47,429,632 B；QEMU/OVMF/KVM `READY 3.203s`、9 张 `desk803-01..09.png` 与 `tray_qemu805b.png`/`cursor_qemu805b.png` 裁剪复验。
- **边界**：1280×800 @1× CPU 光栅、无 GPU/合成器；自研矢量图标/光标非 Fluent 字体或 Windows 光标主题；默认档 ktests/全量矩阵/Miri/真机/签名未复跑；AOCI 索引未更新（MCP 不可用）。
- **关联记录**：ADR-796、ADR-797、ADR-799、ADR-800、ADR-801、ADR-802、ADR-803、ADR-804、ADR-805、ADR-806（本轮）。

## 附：ADR-807 斜向对称箭头光标（Windows 同向）（2026-12-23）

> 本条为最新实现快照；权威读数见 ADR-807 与 `BACKLOG.md`。

- **轮廓**：`cursor_inside` 改用 `t=rx+ry`、`p=|rx-ry|`（1/16px 定点，原点在左上热点）；外轮廓 = 等腰三角形箭头（`t<=336 && p*336<=t*144`，底边端点 (15px,6px)/(6px,15px)）+ 居中斜柄（`|p|<=72`，`184<=t<=544`，平切端面）；内芯 = 内缩三角形（`t<=304 && p*336+8042<=t*144`）+ 白色斜柄（`|p|<=40`，`200<=t<=512`）。
- **绘制与脏区**：`draw_cursor` 只扫 `x..x+21`、`y..y+21`，8×8 子采样先黑后白保持 AA；`Desktop::cursor_rect` 同步 21×21，热点仍在左上尖端。
- **测试与读数**：`cursor_is_diagonal_symmetric_antialiased_and_has_white_core` 断言 21×21 关于 `y=x` 逐像素精确镜像、白芯/AA 计数、尾端黑色平切，并以经典非对称 Windows 箭头作负样本；`aui-desktop` **45 passed**，clippy 零告警，`aurora.py check` **57/57 ok**；内核 43,466,032 B、ISO 47,429,632 B，QEMU/OVMF/KVM `READY 4.004s`、9 张 `desk803-01..09.png` 与 `cursor_qemu807.png`（10×）复验。
- **边界**：1280×800 @1× CPU 光栅、无 GPU/合成器；自研解析 SDF 对称箭头非 Windows 光标主题；QMP 截图不含宿主光标；默认档 ktests/全量矩阵/Miri/真机/签名未复跑；AOCI 索引未更新（MCP 不可用）。
- **关联记录**：ADR-796、ADR-797、ADR-799、ADR-800、ADR-801、ADR-802、ADR-803、ADR-804、ADR-805、ADR-806、ADR-807（本轮）。


## 附：ADR-808 Windows 风格指针光标（2026-12-23）

> 本条为最新实现快照；权威读数见 ADR-808 与 `BACKLOG.md`。

- **轮廓**：`CURSOR_OUTER` 为 1/16px 定点 7 顶点凹多边形 `(0,0)→(0,264)→(64,200)→(108,304)→(170,288)→(112,208)→(192,208)`；左缘竖直、右缘斜切、右翼底边水平、右下斜尾，整数 winding number 做点内判定，正确排除两个凹口。
- **描边与内芯**：`cursor_inside` 先判外轮廓，内芯要求到每条边距离 ≥1px（16 定点单位）；线到点距离以 `i64` 精确比较 `num < 256*len2`（`t=clamp(v·d,0,len2)`），无浮点/开方/堆分配；`draw_cursor` 仍用 8×8 子采样先混 `C_BG0` 再混 `C_WHITE`。
- **绘制与脏区**：`draw_cursor` 扫 `x..x+15`、`y..y+21`（12×19px 轮廓 + AA 余量）；`Desktop::cursor_rect` 同步 15×21，热点仍在左上尖端。
- **测试与读数**：`cursor_is_windows_arrow_antialiased_with_white_core_and_negative_sample` 断言非对角线对称、左缘深描边/白芯、右斜边外侧背景、尾柄白芯连通到 `(7px,16px)`、尾端下方背景、白芯/AA 计数与足迹外背景，并以实心方块作负样本；`aui-desktop` **45 passed / 0 failed**，clippy 零告警，`aurora.py check` **57/57 ok**（`.scratch/check808.log`）；内核 **43,469,952 B** sha256 `d892a7914fe2405eee9d6dedca7108a1c239f40df857a26744a2d539dc1b94a9`、ISO **47,433,728 B** sha256 `26d8b04e4d6578e5a9e0b3c1717ec4cd02b297c1a53afaae6cb5d2632ccf53b2`；QEMU/OVMF/KVM `READY 3.003 s`、9 张 `desk803-01..09.png` 与 `.scratch/cursor_qemu808.png`（10×）复验。
- **边界**：1280×800 @1× CPU 光栅、无 GPU/合成器；自研解析多边形光标非 Windows 光标主题；QMP 截图不含宿主光标；默认档 ktests/全量矩阵/Miri/真机/签名未复跑；AOCI 索引未更新（MCP 不可用）。
- **关联记录**：ADR-796、ADR-797、ADR-799、ADR-800、ADR-801、ADR-802、ADR-803、ADR-804、ADR-805、ADR-806、ADR-807、ADR-808（本轮）。


## 附：ADR-809 Windows 指针修订——外侧描边与竖直对称尾柄（2026-12-23）

> 本条为最新实现快照；权威读数见 ADR-809 与 `BACKLOG.md`。

- **根因**：ADR-808 用外轮廓 + 内侧 1px 距离场求内芯，把约 3px 宽的手工尾柄两侧各吃掉 1px，白芯只剩约 1px 且左右黑边不等；尾柄四边形两边也不平行，低分辨率下显得歪斜。
- **修正**：改为“白色剪影 + 外侧 1px 黑描边”。`CURSOR_HEAD_WHITE` 5 顶点 `(16,16)→(16,256)→(104,200)→(112,192)→(176,192)`；`CURSOR_TAIL_WHITE` 矩形 `x=7..9px、y=12.5..18px`，关于 `x=8px` 严格左右对称。`cursor_near_edge` 用 `i64` 精确比较 `num < 256*len2` 求外侧 1px 描边；`cursor_inside` 返回 0 透明/1 描边/2 白芯，`draw_cursor` 仍 8×8 子采样先混 `C_BG0` 再混 `C_WHITE`。尾柄白芯 2px、左右黑边各 1px 等宽、底端水平黑边（外轮廓 x=6..10px、底端 y=19px）。
- **绘制与脏区**：`draw_cursor` 仍扫 `x..x+15`、`y..y+21`，`Desktop::cursor_rect` 不变，热点仍在左上尖端。
- **测试与读数**：`cursor_is_windows_arrow_with_symmetric_tail_outward_stroke_and_negative_sample` 断言箭头非 `y=x` 对称、左缘黑描边/白芯、右斜边外侧背景、左翼白芯到第 12 行、尾柄两列白芯、左右黑边相等、第 15..19 行/第 5..10 列关于 `x=8px` 逐像素镜像；负样本为“单侧多一列黑边的歪尾柄”（镜像判据拒绝）与“实心方块”（缺口/描边判据拒绝）。`aui-desktop` **45 passed / 0 failed**，clippy 零告警，`aurora.py check` **57/57 ok**（`.scratch/check809.log`）；内核 **43,471,664 B** sha256 `6f210164048bd52b3ccbdd1b4e0b595e8700073ca1b43dc893f0a7a26dbc4576`、ISO **47,435,776 B** sha256 `5c10ac85d04151e3d17b122184336fe594d8102bb25306495a7881164eae9d62`；QEMU/OVMF/KVM `READY 3.603 s`、9 张 `desk803-01..09.png` 与 `.scratch/cursor_qemu809.png`（10×）复验。
- **边界**：1280×800 @1× CPU 光栅、无 GPU/合成器；自研解析多边形光标非 Windows 光标主题；QMP 截图不含宿主光标；默认档 ktests/全量矩阵/Miri/真机/签名未复跑；AOCI 索引未更新（MCP 不可用）。
- **关联记录**：ADR-796、ADR-797、ADR-799、ADR-800、ADR-801、ADR-802、ADR-803、ADR-804、ADR-805、ADR-806、ADR-807、ADR-808、ADR-809（本轮）。

> AI生成
