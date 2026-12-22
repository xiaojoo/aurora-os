# ADR-795：完整系统控制台 CLI 输出风格第二片——全部命令 Linux 化、长输出分块与 live-iso 时钟标定

状态：已采纳（2026-12-22；默认 shell 命令输出已改 Linux CLI 风格；A3 shell/deep/guest 三档定向 QEMU 与 QMP live `vscode26` 实测通过；`check-assembly-fresh`/`check-unsafe` 绿；`check` 在本切片收尾时为 57/57，随后因工作区外部并发加入 `crates/aui-desktop` 使与 aui 相关的三项基线门禁变红，与本片无关）
- 范围：`user/shell/src/main.rs`、`user/shell/src/registry.rs`、`kernel/src/main.rs`、`tools/aurora.py`、`kernel/fixtures/shell.elf`、`docs/security/unsafe-whitelist.toml`、`docs/security/unsafe-census.md`
- 关联：ADR-794（第一片 `ll`/`ls -l` 与动态提示符）、ADR-781～793（控制台交互/存储/网络切片）

## 背景

用户要求“输出之类的格式能做成 Linux CLI 界面一样吗”，并确认“全部都改”。ADR-794 只做了 `ll`/`ls -l` 与动态 cwd 提示符，其余默认命令仍是调试形态：`ps`/`free`/`top` 是自定义字段、`ls` 有 `ls: /` 表头与条数尾巴、`cat` 有 FNV 尾巴、`ip`/`ifconfig` 是 `link mac ...` 摘要、`stat`/`file`/`nslookup`/`ping`/`write` 等各自一套键值格式。

同时 `rt::console_write` 的单次上限是 `CONSOLE_MAX = 256` 字节；旧 `con_write` 把整段交给 syscall 并忽略错误，导致 415 字节的 `help` 在 live ISO 中整段丢成空输出。另外 `live-iso` 产品档跳过 ktests，但没有调用 `calibrate_clock_once()`，使 `SYS_CLOCK_UPTIME` 返回 `-1`、`uptime` 打 `-1`、`ping` 打 `time=? ms`。

## 决策

1. **文案集中到只读 `MSGS2`，不新增 32 位绝对重定位**（`user/shell/src/main.rs`）：
   - 新增长度 1648 的 `static MSGS2` 与 `msgs2_base()`/`msg2((offset, len))`；全部 Linux 风格文案（含 `help` 5 行全表、`ip lease` 的 `dhcp/static/none` 类型词）只放这里，通过 RIP 相对 `lea` 取基址，偏移/长度均为常量。
   - 新增的两处 unsafe（U1 `msg2_base` 的 `lea`、U5 `msg2` 的 `from_raw_parts`）按硬约束登记：`unsafe-whitelist.toml` 的 `user/shell` U1 5→6、U5 10→11，总计 668→670（U1 148、U5 234）；`unsafe-census.md` 同步汇总行与现场行。
2. **全部默认命令改为 Linux CLI 形态**（`user/shell/src/registry.rs`）：
   - `help`：`Usage: <command> [args]` + 对齐命令表；`abi`：`abi: <n>`；`pwd`：只输出当前路径。
   - `ls`：每行一个名字，无表头/条数尾巴；`cat`：只输出文件原始字节；错误统一 `<cmd>: <path>: <Linux 错误>` 并置 status=1。
   - `ps`/`top`：`  PID  GEN  THR  STAT  PAGES` 对齐表，STAT `R`/`Z`；`free`：`total/used/free` 与 `Mem:`；`kill`：成功静默，失败 `kill: (<pid>) - No such process` 等；`uptime`：`up <sec>.<6 位小数> sec`。
   - `ping`：`PING a.b.c.d (a.b.c.d) 16(44) bytes of data.`、`16 bytes from ...: icmp_seq= ttl= time=<ms>.<tenths> ms`、超时 `Request timeout for icmp_seq 1` 且置 status=1。
   - `ip`/`ip link`/`ip addr`/`ip route`/`ip neigh`：Linux `iproute2` 形状（`1: eth0: <UP> mtu ... state UP`、`link/ether`、`inet ... brd ... scope global eth0`、`default via ... dev eth0`、`<ip> dev eth0 lladdr <mac>`）；裸 `ip` 输出 link+addr；`ip lease` 多行 `type:`/`ip:`/`gateway:`/`dns:`/`server:`/`lease: ... age: ... left: ...`；`ifconfig`/`ipconfig` 输出 `flags=`/`inet/netmask/broadcast`/`ether`/`gateway dns`。
   - `lspci`：`BB:DD.F: CCCC: VVVV:DDDD`；`lsdev`/`devctl status`：对齐表与 `Total:`；`part`：`Disk:` + `Start End Type` 列头。
   - `stat`/`file`：`File/Size/Type/FNV-1a64`（FNV 由 `cat_each` 流式计算并与宿主对账）；`uname`：`AuroraOS <ver>`；`meminfo`：`MemTotal/MemFree/MemUsed kB` + `PageSize B`；`nslookup`：`Server/Address/Non-authoritative answer/Name/Address/Answers/Rcode`；`write`：`wrote <n> bytes to <path>` / `write: <path>: Read-only file system`；`mounts`：`none on / type fat (ro)`、`none on /w type fat (rw)` / `mounts: /w: not mounted`；`whoami` 只输出凭据名；`id` 输出 `uid= gid= caps=`；`dmesg` 只输出内核环原始字节。
   - `grep`/`head`/`tail`/`export`/`unset`/`echo`/`run`/`clear` 语义与既有契约保持。
3. **`con_write` 按 `rt::CONSOLE_MAX`（256）分块写控制台**（`user/shell/src/main.rs`）：
   - 管道 sink 分支不变；控制台分支循环以 256 字节为块调用 `rt::console_write`，返回 0 或错误即停止，避免长帮助页等输出被单次长度上限整段拒绝（`RTError::TOOLONG`）后静默丢失。
4. **live-iso 启动时补一次时钟标定**（`kernel/src/main.rs::live_boot`）：
   - 产品档跳过 ktests，但 `SYS_CLOCK_UPTIME` 依赖 `calibrate_clock_once()`；在 `live_boot()` 入口幂等调用它（失败保持原有的 `-1`，不编数字）。不改 syscall 语义、不改中断/TLB/任务回收/驱动语义，不新增日志契约。
5. **门禁与判据同步**（`tools/aurora.py`）：
   - `_lspci_rows`、`_write_row`、`_nslookup_row`、`_sysinfo_rows`、`_fs_cmd_rows`、`_pipe_rows`、`_part_row`、`_cred_rows`、`_lsdev_rows`、`_ip_rows`、`_ping_row` 全部只接受新 Linux 格式；`ash_ok`/深目录/`_dmesg_repeats`/`_top_sleep_gap`/`_sleep_gap` 等同步去旧表头/尾巴，并改用宿主真实 FNV 对账。
   - `A3_CMD_DEEP` 追加 `stat DOCS/NESTED.TXT`，让深目录档也验证 `stat` 的 FNV 与宿主一致。

## 判据与读数（2026-12-22）

- **A3 定向 QEMU**（WSL，`CARGO_INCREMENTAL=0`）：
  - `--features a3-shell,fat32-probe` → `build/run-275395.log`，**PASS** qemu_rc=33，152.5s；11 个新 helper 与 `ash_ok` 全部 True（`ls` 三个名字整行、`stat` FNV 与宿主一致、`ps/free/top/kill/lspci/ip/ifconfig/nslookup/write/mounts` 均匹配）。
  - `--features a3-ls-deep` → `build/run-275396.log`，**PASS** qemu_rc=33，113.1s；17 项长名列表、`pwd` 输出 `/PROJECT` 整行、`stat DOCS/NESTED.TXT` FNV `15377205761677747429` 与宿主相等。
  - `--features a3-cred-guest,fat32-probe` → `build/run-275397.log`，**PASS** qemu_rc=33，154.8s；`cat /NOTES` 原始字节输出且无 `Permission denied` 文本，`kill 9999`/`lspci`/`dmesg` 仍按能力位 `denied`（属既有能力拒绝契约，不属于输出格式）。
- **live QMP `cli795`**（OVMF q35 KVM，`vscode26` ISO，`qmp796.py`，串口 `.scratch/cli795-serial.txt`）：
  - `help` 输出 5 行 `Usage: <command> [args]` + 对齐命令表（修复分块后不再为空）；
  - `ls`/`ls -l`/`cat`/`ls /docs`/`cd`/`cd /` 正常且提示符随 cwd 变化；`pwd` 只输出路径；
  - `ps`/`free`/`top 2`/`kill 9999`/`lspci`/`uptime`/`ip`/`ip link`/`ip addr`/`ip route`/`ip lease`/`ifconfig`/`ipconfig`/`lsdev`/`devctl status`/`whoami`/`id`/`stat`/`file`/`uname`/`arch`/`meminfo`/`nslookup`/`mounts`/`write`/`ping`/`ip neigh`/`clear`/`dmesg` 全部按新格式返回；
  - `uptime` → `up 28.369393 sec`；`ping 10.0.2.2` → `16 bytes from 10.0.2.2: icmp_seq=1 ttl=255 time=0.2 ms`（修复 live 标定后，不再出现 `-1` / `time=? ms`）。
- **负样本 / 变异证红**：
  - 分块修复前 QMP（旧 `vscode26`）`help` 发完只剩提示符、输出为空；补分块后同命令输出 5 行帮助页。
  - live 标定前 QMP 实测 `uptime`→`-1`、`ping`→`time=? ms`；补 `calibrate_clock_once()` 后同命令输出 `up 28.369393 sec` 与 `time=0.2 ms`。
  - `.scratch/neg795.py` 把旧调试格式样本逐条喂给 11 个新 helper，全部返回 False（11/11 拒绝旧格式）；真实旧日志在改版后 `ash_ok`/deep 判据也曾红，是判据同步的直接依据。
  - `check-unsafe` 在登记前实测红：`user/shell U1 5→6、U5 10→11`；登记并更新 totals 后绿。
- **门禁**：
  - `aurora.py check` 在 19:31 本片改动后为 **57/57**（rc=0）；本轮最终复跑 54 项 ok，`check-unsafe`、`check-assembly-fresh` 等本片相关门禁全绿。同一时间工作区出现非本轮的外部并发改动（`Cargo.toml`/`Cargo.lock`/`docs/architecture/crates.toml` 新增未跟踪 `crates/aui-desktop`，工作区成员 41→42），导致 `check-sbom`、`check-baseline-packages`、`check-doc-numbers` 三项因 aui-desktop 未入 SBOM/PACKAGES/基线快照而红；本片未触碰这些文件，也未把它们纳入提交。
  - 差异范围实测：`tools/aurora.py` 517 行变动、`user/shell/src/registry.rs` 897 行变动，无整文件行尾噪音（`aurora.py` 仓库 blob 为 LF；`registry.rs` 按 `text=auto` 归一化，工作区保持 CRLF）。

## 产物

- `kernel/fixtures/shell.elf`：198,440 B，sha256 `8058f90cc7d3785bc0495053024e58d852ea71a6374006af744c4484dc88d80d`（live-iso 构建自动刷新）。
- live-iso 内核 bin（`/root/iso-root/boot/aurora.bin`）：35,788,128 B，sha256 `c2831dd132dc3a87bdde57107a1f0b5d5568930889f27c3e7a871f635bf15612`。
- ISO `build/release/Aurora-OS-beta-20261222-vscode26.iso`：39,751,680 B，sha256 `42e726b71091d69f575174ec9073628a8ab7c6c2a4e2c2f2531a33fb939c6466`。

## 未做 / 未验证

- 未做 ANSI/SGR 颜色、彩色提示符、`ls` 不区分颜色；live 终端目前是纯字节环，要做得先改内核 live 终端属性模型与选区/复制对字节流的假设。
- `uptime` 只输出秒数（`up N.NNNNNN sec`），未转成 `N days HH:MM:SS`；`ping` 仅发 1 个 seq，超时文案里的 `icmp_seq 1` 写死；`dmesg` 在 live 下受 256 B 栈缓冲与整行规则影响可能无输出（既有缺陷，不在本片改内核栈预算）。
- 未跑全量 `aurora.py test`、宿主 Miri、CI、真机；VMware 手动验收未由代理执行（此前桌面键盘注入不可用）；设备与系统电源切片未开始；AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。