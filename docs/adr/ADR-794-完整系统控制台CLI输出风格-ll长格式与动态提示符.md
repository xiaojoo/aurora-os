# ADR-794：完整系统控制台 CLI 输出风格第一片——`ll`/`ls -l` 长格式与动态提示符

状态：已采纳（2026-12-22；`ll`/`ls -l` 长格式与动态提示符已落地并用 QMP `cli794` 实测；`cargo test -p aurora-shell-core` 30/30、`check` 57/57、live-iso 构建 0 warning；两条展示映射变异均证红后还原）
- 范围：`user/shell-core/src/lib.rs`、`user/runtime/src/lib.rs`、`user/shell/src/main.rs`、`user/shell/src/registry.rs`、`tools/make_live_root.py`、`kernel/fixtures/live-root.fat`、`kernel/fixtures/shell.elf`、`kernel/fixtures/heapprobe.elf`
- 关联：ADR-781～789（控制台交互/选区/滚动/Ctrl+L）、ADR-790/791/792/793（完整系统控制台接入切片）

## 背景

用户问“输出之类的格式能做成 Linux CLI 界面一样吗”。当时实时控制台的可见输出仍是调试形态：

- `ll` 是 `ls` 的硬编码别名，只打 `ls: /` 表头、`f NAME SIZE` / `d NAME` 行和 `ls: <N> entries` 尾巴；
- 提示符固定为 `aurora@os:~$ `，`cd /w`、`cd /docs` 之后仍显示 `~`；
- 实时终端渲染层只保存字节流，每个会话一个固定墨色，没有 ANSI/SGR 颜色属性；选区和复制也直接操作字节流，颜色支持需要改内核字符环/文本格模型，不是本片范围。

同时仓库的 57 道门禁与 QMP 回归锚点大量逐字依赖默认 `ls`/`cat`/`ip`/`nslookup` 的机器可对账形态（如 `ls: 5 entries`、`cat: N bytes= fnv=...`、`link mac ...`/`addr ...`），不能为了观感直接改掉这些契约。

## 决策

1. **纯展示映射放进 `aurora-shell-core`，可宿主单测**（`user/shell-core/src/lib.rs`）：
   - `ls_mode(kind, attr, out) -> 10`：把目录项类型与 FAT 属性位映射为 10 字符模式串。FAT 只提供只读位（attr bit0），因此只做最小语义投影：目录 `d` + 可写 `rwx`/只读 `r-x` + `r-x` + `r-x`；文件 `-` + `rw-`/`r--` + `r--` + `r--`。文档明确这是**展示映射，不是 POSIX ACL**，不参与权限判断。
   - `fat_datetime(date, time, out) -> len`：把 FAT `write_date`/`write_time` 按位解包成 `YYYY-MM-DD HH:MM`（16 字节）。两字段都为 0 时只输出 `-`，不编一个纪元时间；不做时区换算（FAT 时间本来就是本地时间语义）。`1980-01-01 00:00` 是合法零点组合，不当作缺失。
2. **runtime 暴露已存在的目录项字段，不改 ABI**（`user/runtime/src/lib.rs`）：
   - 内核 `dirent_record` 的 512 字节固定记录本来就在偏移 12 带 `attr`、30/32 带 `write_time`/`write_date`，只是 `DirEnt` 没暴露。
   - `DirEnt` 新增 `attr: u8`、`write_time: u16`、`write_date: u16`，`dir_list` 从记录原字段读取；不新增 syscall、不改记录布局、不改内核 VFS/FAT 解析。
3. **`ll [path]` 与 `ls -l [path]` 走 Linux 风格长格式**（`user/shell/src/registry.rs`）：
   - 每行只打印真实存在的字段：`<10 字符模式>  <右对齐 size，宽 8>  <YYYY-MM-DD HH:MM 或 ->  <名字（长名优先）>`；不打印表头与 `entries` 尾巴。没有属主/属组/硬链接列——FAT 不提供这些字段，不用占位符编造。
   - `cmd_ll`/`ll_run` 标 `#[inline(never)]` 控 dispatch 栈帧；`ls` 开头识别精确的 `-l` 后调用 `ll_run(c, 1)`。**`ls` 默认输出保持旧机器格式不变**，因此现有门禁与 QMP 回归线无需改写。
   - 路径解析失败与 `dir_list` 失败均用 `ls:` 前缀并置 `status=1`，与 `ls` 一致。
4. **动态提示符**（`user/shell/src/main.rs`）：
   - 根目录保持既有 `aurora@os:~$ `（作为锚点不变）；子目录显示真实 cwd（如 `aurora@os:/docs$ `），`cd /` 后回到 `~`。
   - `write_prompt` 标 `#[inline(never)]`，前缀 `aurora@os:` 与 `$ ` 直接切既有 `M_PROMPT` 字节切片（偏移 0..10 与 11..13），不新增字符串常量，避免 4 GiB 基址下的 `R_X86_64_32S` 重定位。
   - 初始提示符、回车后提示符、Ctrl+C 与 Ctrl+L 重画提示符统一走 `write_prompt(console, &st)`，Ctrl+L 清屏后保留当前输入且提示符仍带 cwd。
5. **生成的只读根 FAT 携带确定性时间戳**（`tools/make_live_root.py`、`kernel/fixtures/live-root.fat`）：
   - 原生成器写出的目录项时间字段全 0，导致 `ll` 日期列全是 `-`。`dentry()` 现在把 FAT 创建/访问/写回时间写入真实目录项偏移（14/16/18/22/24），默认固定 `2026-01-01 00:00`，可用标准 `SOURCE_DATE_EPOCH` 覆盖，保持镜像逐字节可复现。
   - 重新生成 `kernel/fixtures/live-root.fat`（17,408 B，sha256 `353db33a6361c164b6cacf9fb0ecfbbbbf27f6e9d23a6d863d47a44d593fedac`）；这些是 FAT 目录项里的真实字段，不是显示层伪造时间。
6. **不做 / 留待后续切片**：
   - 不做 ANSI/SGR 颜色、彩色提示符、`ls` 目录着色：需要内核实时终端增加属性单元并改造选区/复制对字节流的假设，另开 ADR。
   - 不改默认 `ls`、`cat`（含 FNV 尾巴）、`ip`/`ifconfig`、`nslookup`、`ps`/`free`/`meminfo`/`mounts` 的输出契约；它们目前是门禁与第二仪器的逐字锚点。
   - 不输出伪造的属主/属组/硬链接/permission ACL；不新增 syscall/ABI/锁/unsafe；不触碰设备与系统电源切片。

## 判据与读数（2026-12-22）

- **宿主单测**：`cargo test -p aurora-shell-core` **30 passed**（原 28 + `ls_mode_projects_fat_attr`、`fat_datetime_unpacks_fields`）；`docs/BASELINE.md` 与 `docs/baseline-snapshot.json` 已重生为 host_tests **1272**、fuzz 6、checks 57。
- **变异证红**：
  - `ls_mode` 的只读映射 `out[2] = if read_only { b'-' } else { b'w' }` 改成 `out[2] = b'w'` → `ls_mode_projects_fat_attr FAILED`（29 passed / 1 failed）；
  - `fat_datetime` 的零字段守卫 `if date == 0 && time == 0` 改成 `if false && ...` → `fat_datetime_unpacks_fields FAILED`（29 passed / 1 failed）；
  - 两者还原后 `cargo test -p aurora-shell-core` 恢复 **30 passed**。
- **门禁 / 构建**：H 盘 `python3 tools/aurora.py check` **57/57**（rc=0）；`aurora.py build --features live-iso` **0 warning**；`check-assembly-fresh` 绿（`shell.elf` 与 `heapprobe.elf` 夹具随运行时改动刷新后入库）。
- **QMP `cli794`**（OVMF q35 KVM，`vscode25` ISO，`-netdev user -device e1000`，脚本 `.scratch/qmp795.py`，串口 `.scratch/cli794-serial.txt`）8/8 PASS：
  - `ll` 在 `/` 输出：
    - `-rw-r--r--       194  2026-01-01 00:00  README.TXT`
    - `drwxr-xr-x         0  2026-01-01 00:00  DOCS`
  - `ls -l` 输出同上（第二份副本），`ll /docs` 输出 `-rw-r--r--       101  2026-01-01 00:00  GUIDE.TXT`；
  - `cd /docs` 后提示符为 `aurora@os:/docs$ `，`ll` 输出 `GUIDE.TXT` 长格式行；Ctrl+L 清屏后提示符仍为 `aurora@os:/docs$ ` 且保留输入 `echo ok`，回车输出 `ok`；
  - `cd /` 后提示符回到 `aurora@os:~$ `，`ll` 正常；
  - 断言 `ls: /` 表头不出现在 `ll` 输出中。
- **产物**：
  - `kernel/fixtures/shell.elf`：173,864 B，sha256 `cf987d27f97557e91f9c24b7cd974cc86de9e3d6fa969182afb258facaa9585b`；
  - `kernel/fixtures/heapprobe.elf`：随 `user/runtime` 改动由构建刷新为 1,155,824 B，sha256 `3a5bf6ab2fbc3237f4ece8b0dd4a7eb531d668260cbaf578ea7d8c5dddf1d217`；
  - live-iso 内核 bin（打包 `vscode25` 时产物）：35,763,616 B，sha256 `2a2d4b5411e09bd4c901da4938d701284b88261c1183c3794e3c7ba777a89327`；
  - ISO `build/release/Aurora-OS-beta-20261222-vscode25.iso`：39,727,104 B，sha256 `e25ef39484637fdeef942c196e40875b0ca5810e950f9b7fc1f297033c454bcb`。

## 未做 / 未验证

- 颜色/ANSI、彩色提示符、`ls` 着色、光标定位未实现；实时终端目前只有固定墨色字节流。要做得先改内核 live 终端和选区/复制模型，属于后续 ADR。
- 默认 `ls`/`cat`/`ip`/`nslookup`/`mounts`/`ps`/`free` 的 Linux 化排版未改，仍保持机器可对账旧格式；属主/属组/硬链接/POSIX 权限位当前 VFS 不提供，也未伪造。
- 本轮只在 QMP `vscode25` 上验证；VMware 窗口验收未由代理执行（桌面键盘注入限制同前），全量 `test` 矩阵 / Miri / CI / 真机未复跑；设备与系统电源切片未开始；AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。