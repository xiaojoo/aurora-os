# ADR-901：Live ISO 根文件系统的 Linux 目录树与文件管理器嵌套目录快照

- 状态：已采纳并完成本片（2026-12-29）
- 关联：ADR-812（文件管理器接入 FAT32 根卷）、ADR-838（可写卷 `/w`）、ADR-884（统一块源视图）、ADR-895（P3 安装器/软件包）、ADR-898/900（S3.2/S3.3）

## 一、背景与问题

用户启动 `Aurora-OS-beta-20261229-desktop.iso` 后，AUI 文件管理器仍看到旧的 live 根与空的 `/w`。原因是：

1. `kernel/fixtures/live-root.fat` 仍是旧版 live 示例根（`README.TXT`、`WELCOME.TXT`、`HELLO.TXT`、`NOTES.TXT` + `DOCS/GUIDE.TXT`），不是 Linux 目录树；
2. 文件管理器快照只把 `Root`、`DOCS`、`Usb` 三个槽位桥接给桌面（`FS_SNAPSHOT_DIRS=4`），没有 `/bin`、`/etc`、`/home` 等目录概念，也不能进入普通子目录；
3. P0–P3（S3.1–S3.3）做的是**硬盘安装路径**的 GPT/AuroraFS 根、`aurora-install`、`.aurpkg`/COW，不等于把 live ISO 的只读演示根自动换成了 AuroraFS；`/w` 仍是独立的 FAT32 可写数据卷，不是系统根。

## 二、决策

1. **Live 根夹具改为 Linux 目录布局**：`tools/make_live_root.py` 生成的 `kernel/fixtures/live-root.fat`（1,082,368 B，2048 簇）包含：
   - 根：`/bin`、`/etc`、`/home`、`/lib`、`/sbin`、`/tmp`、`/usr`、`/var`；
   - `/bin`：真实 BusyBox 夹具（`busybox`/`sh`/`cat`/`echo`/`grep`/`wc`/`true`/`false`，共享同一数据簇链）；
   - `/etc`：`os-release`/`motd`/`passwd`/`group`/`hosts`/`fstab`/`hostname`/`issue`；
   - `/home/aurora`：`Desktop`/`Documents`/`Downloads`/`Pictures`/`Music` + `.profile`/`README.md`/`notes.txt`，各子目录有真实内容（含 `logo.png`）；
   - `/sbin`：`init`/`login`；`/usr/bin`：8 个真实 ELF 夹具（`hello`/`echoargs`/`chello`/`cpipe`/`fileprobe`/`mlprobe`/`sigprobe`/`aurora-shell`）；`/var/log`：`boot.log`/`messages`；`/tmp`、`/lib`、`/usr` 有说明文件。
   - 生成器支持 FAT32 长文件名（LFN）目录项，文件管理器按原样显示小写 Linux 名称；旧的 `DOCS/GUIDE.TXT`、`README.TXT` 内容迁入 `/home/aurora/Documents`。
2. **文件管理器目录快照扩容到 18 个槽位**：`FS_SNAPSHOT_DIRS=18`、`DIR_POOL=18`，`FilesState` 仍满足 `size_of <= 8192` 约束（239/239 宿主测试通过）。`kernel/src/main.rs` 用 `FS_LINUX_DIRS` 映射表把 17 个真实目录挂到基础空闲槽（1/2/8/9/10/12）与 5 个动态槽（13–17），再挂 `/w` 到 Usb 槽 11；`fs_linux_child_slot` 负责父目录条目反查子槽位。
3. `FilesApp::place_name` 在快照模式下优先从父目录条目取目录名，因此 `/bin`、`/etc`、`/home` 及 `/home/aurora/Documents` 等在标题栏和路径框显示真实路径；侧栏设备标签改为「系统盘 /」「数据盘 /w」，避免把数据盘误认为系统根。

## 三、验证读数

- `cargo test -p aui-desktop --quiet`：**239 passed / 0 failed**（`build/aui-test.log`）。
- `cargo build --target x86_64-unknown-none -p aurora-kernel --features live-iso,desktop-ui`：通过（`build/kernel-build.log`）。
- QEMU/OVMF 启动新 ISO（`build/release/Aurora-OS-beta-20261229-desktop.iso`）：`READY True`；串口 `desktop-ui: 文件管理器已接入内核 FAT32 根卷 根目录=8项 文档目录=3项 只读=true`、`desktop-ui: ready`，无 PANIC/exception；截图 `.scratch/isor42-boot-desktop.png`（默认 `/home/aurora/Documents`）、`.scratch/isor42-fs-root.png`（根 `/` 显示 `bin`/`etc`/`home`/`lib`/`sbin`/`tmp`/`usr`/`var`）、`.scratch/isor42-fs-bin.png`（进入 `/bin` 显示 8 个程序，含大小与类型图标）。
- `python3 tools/aurora.py check`：**56/56 全绿**（`build/tmp-check-livefs.out`）。
- 最终 ISO：`build/release/Aurora-OS-beta-20261229-desktop.iso`，69,568,512 B，SHA-256 `D1625B5721C866A6F9BE3F3B31596CFEDEF98551C579167D431A41A3486E52A4`。

## 四、边界与未做

- 本片改的是 **live ISO 的只读 FAT32 演示根与文件管理器展示**；它仍不是 AuroraFS 可写根，也不是硬盘安装后的持久化根。真正的 AuroraFS 根启动/安装/`.aurpkg` 仍走 ADR-895/898/900 的硬盘路径，`aurora-install` 仍为 CLI，无桌面安装向导。
- `/w` 仍是独立 FAT32 可写数据卷（无盘/空白盘时为空），数据盘标签已明确；不自动改写用户盘。
- S2.4 的 `/bin` 应用集合仍限于当前 BusyBox 已构建的 7 个 applet（`ash/cat/echo/false/grep/true/wc`），未扩到完整 Linux 工具集；终端写入 `/home` 仍受 live 根只读限制。
- 未重跑完整 129 行判定矩阵、Miri/fuzz、真机/VMware 硬盘安装路径；ktests 未单独在本次改动后全量重跑（宿主 AUI 测试与 QEMU live 启动已验证根快照）。
- AOCI MCP 工具不在本会话，索引未更新。
