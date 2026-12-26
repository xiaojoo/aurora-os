# ADR-812: 文件管理器接入内核 FAT32 根卷真实目录

状态：已采纳（2026-12-24，ADR-811 之后续）

关联：ADR-811（设置页接入内核文件系统真实用量）、ADR-810（设置页接入 sysctl）、ADR-107/108（只读 VFS 与 FAT32 根卷）

## 背景

ADR-811 把设置页的磁盘用量接进了真实根卷，但文件管理器（Files，窗口标题「文件 / 文档」）仍使用
`crates/aui-desktop/src/apps/files.rs` 里的进程内演示文件树：`/home/aurora/Documents` 下的
`内核文档`、`设计稿`、`开发文档.docx` 2 MB、`桌面截图.png` 860 KB、`main.rs` 18 KB、`README.md` 4 KB
全部写死，没有查询 VFS。用户截图要求「这个界面也接入真实接口」。

`live-iso,desktop-ui` 档的真实根卷是内嵌 `kernel/fixtures/live-root.fat`（口 5 只读 FAT32）：
根目录 4 个文件（`README.TXT` 194 B、`WELCOME.TXT` 131 B、`HELLO.TXT` 19 B、`NOTES.TXT` 121 B）
与子目录 `DOCS`，`DOCS` 下 1 个文件 `GUIDE.TXT` 101 B。

## 决策

1. 不新增 syscall 号、不改 ABI、不引入堆/浮点/unsafe。`aui-desktop` 新增固定容量快照协议：
   - `FileEntry` 增加精确字节数字段（0 表示沿用设计稿 KB 口径），新增 `FileEntry::from_fs(name, is_dir, bytes, child)`
     按扩展名推断 `FK_*` 图标类型与精确大小；
   - `FsSnapshotDir { slot, parent, len, entries }`（每目录最多 8 项）与
     `FsSnapshot { mounted, read_only, len, dirs }`（最多 4 个目录槽）；
   - `FilesState::apply_snapshot(&FsSnapshot)` 清空演示树后按槽位回填真实目录，保留当前目录（默认「文档」槽 4），
     重置历史/选择/剪贴板；`read_only` 标记写操作守卫；
   - `Desktop::apply_fs_snapshot(&FsSnapshot)` 在 Files 窗口可见时返回整窗脏区。
2. 内核桥接（`kernel/src/main.rs`，`desktop-ui`）：`kernel_fs_snapshot()` 通过
   `ReadOnlyFs::mount(AhciDisk { port: fs_open::PORT })` 真实挂载根卷，遍历根目录与 `DOCS`
   构造零堆快照；`DOCS` 映射到「文档」槽（根目录条目 `DOCS` 的 `child=4`，路径自然显示 `/DOCS`），
   其余条目原样回填真实名称与字节数；`desktop_ui_loop` 启动时调用并打日志
   `desktop-ui: 文件管理器已接入内核 FAT32 根卷 根目录=5项 文档目录=1项 只读=true`；
   挂载失败回填未挂载空快照并告警（显示「根文件系统未挂载」，不留下演示假数据）。
3. 渲染（`crates/aui-desktop/src/paint.rs`）：行大小与底部「N 个项目 · X」改用精确字节格式化
   `fmt_size_bytes`（<1024 显示 `B`，否则沿用 KB/MB）；路径栏显示真实 `/DOCS` 或 `/`。
4. 只读语义：真实快照 `read_only=true` 时，新建文件夹/文件、重命名、粘贴、删除、回收站恢复/清空
   一律拒绝并在状态栏提示「只读根卷：写操作未接入内核」，不修改内存目录树；主机测试使用的
   设计稿演示树（`read_only=false`）行为不变。

## 验证

- 宿主机：`cargo test -p aui-desktop` **76 passed / 0 failed**（新增
  `fs_snapshot_bridge_replaces_demo_tree_and_blocks_writes`：验证回填后 `/DOCS` 路径、精确 101 B、
  写操作被拒、未挂载快照清空演示树并提示）；`docs/BASELINE.md` host_tests 1364。
- 内核：`cargo build --target x86_64-unknown-none -p aurora-kernel --features live-iso,desktop-ui` 成功。
- 静态门禁：`aurora.py check` **56/56 ok**。
- QEMU/OVMF/KVM 实拍（ISO `build/release/Aurora-OS-beta-20261223-desktop-ui.iso` 50,130,944 B
  sha256 `1e6ce04ebb3d49a618040ffcd173a299499748047974b028101c5d4f681f46ca`；kernel sha256
  `66f985bb2158575341bd48b451e489bedbbd2ceb4cbd9469c80212a568dafc53`）：
  串口 `文件管理器已接入内核 FAT32 根卷 根目录=5项 文档目录=1项 只读=true`；
  `.scratch/desk803-adr812-docs.png` 显示 `/DOCS` 下真实 `GUIDE.TXT 101 B`、`1 个项目 · 101 B`；
  `.scratch/desk803-adr812-root.png` 显示根目录 5 项真实文件（`README.TXT 194 B` 等）与 `DOCS` 目录、
  `5 个项目 · 465 B`。

## 边界

- 只接入只读根卷的真实目录列表与大小；`/w` 可写卷与 AuroraFS 卷未挂载/未显示；
- 真实快照目前只映射根目录与 `DOCS` 子目录（快照协议预留 4 个目录槽），更深层子目录或额外根目录
  仅显示为条目，尚未递归填充；
- 双击文件打开编辑器仍走原演示编辑内容，未接真实文件读写；只读卷上的写入操作仅提示拒绝，
  未实现真实写回；
- 修改日期沿用「刚刚」档位，未解析 FAT 时间戳；隐藏/系统属性未按 FAT 属性过滤，只跳过卷标与 `.`/`..`；
- 全量判定表/Miri/真机未复跑；AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。

## 追加（2026-12-24）：搜索框聚焦样式与失焦

- 搜索框聚焦时去掉底部额外强调下划线，仅保留外框聚焦色；点击搜索框之外的任意位置（标题栏空白、别的窗口、桌面/Dock 等）立即清除 search_focus 并重绘搜索框。
- 测试：files_ui_menus_rename_search_zoom_and_trash 增加“点击标题栏空白后 search_focus=false 且返回非空重绘”。aui-desktop 76 passed；QEMU 实拍 .scratch/desk803-files-search-focus.png / desk803-files-search-blur.png；ISO sha256 87cb66bfea920e404dd80a0349dae9a1f7d8ece149462054cd76f15b59e1eeb6。
