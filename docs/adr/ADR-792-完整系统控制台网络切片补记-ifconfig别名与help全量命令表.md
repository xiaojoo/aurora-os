# ADR-792：完整系统控制台网络切片补记——`ifconfig`/`ipconfig` 别名与 `help` 全量命令表

状态：已采纳（2026-12-22；`ifconfig`/`ipconfig` 与分行 `help` 已落地并用 QMP 实测；`ip lease` 老 ISO 现象已核对为旧镜像。`cargo test -p aurora-shell-core` 28/28、`check` 57/57、构建 0 warning、QMP `net792` 实测）
- 范围：`user/shell/src/main.rs`、`user/shell/src/registry.rs`、`kernel/fixtures/shell.elf`，以及因 ADR-791 改 `user/runtime` 后随构建同步刷新的 11 个用户态夹具（`auicalc/execprobe/fileprobe/heapprobe/mlprobe/mlprobeb/probe/sdkdemo/sseprobe/sseprobeb/syncprobe`）
- 关联：ADR-790（存储切片）、ADR-791（网络切片与 `ip lease`）、ADR-143/144/148（`ip` 子命令）

## 背景

ADR-791 交付后，用户发来一张 VMware 控制台截图（无文字）：`ip lease` 显示 `ip: usage`，`ifconfig`/`ipconfig` 均报 `unknown command`，`help` 只列出旧版 11 条命令（`help | echo <text> | ping | abi | ps | free | top | kill | exit | cd | pwd`）。

核对结论：

1. `ip lease` 在 `vscode22`（ADR-791）的 QMP 实测已正常；截图里 `ip: usage` 是 `vscode21` 及更早镜像的行为（旧 shell 只认 `link/addr/neigh/route`）。这是**旧镜像现象**，但说明用户手里的镜像版本与命令预期容易混淆。
2. `ifconfig` / `ipconfig` 在 shell `dispatch` 里确实没有分支，两者都走 `unknown command`；用户 ping 通 192.168.31.251 后想查看网卡/IP，却习惯性输入了常见别名。
3. `help` 文案自早期版本起只列出 11 条命令；后续陆续加入的 `ip`、`nslookup`、`mounts`、`ls`/`ll`/`cat`、`lsdev`/`devctl`、`lspci`、`part`、`dmesg`、`write`、`export`/`unset` 等都不在表里。ADR-790 已把这条列为“文档欠账”。

## 决策

1. **网络配置别名**：在 `registry.rs::dispatch` 的 `CMD_IP` 分支后新增 `ifconfig` / `ipconfig`（8 字节，按既有 32S 规避约束走 `cmd_is`）。新增 `#[inline(never)] cmd_ifconfig`：无参时先调 `ip_show_link` 再调 `ip_show_addr`，输出 `link mac … mtu=… state=up|down` 与 `addr … gw … dns …` 两行；带参数或解析错误时输出 `usage: ifconfig | ipconfig` 并置 `status=1`。
2. **展示层抽函数控栈**：把原 `cmd_ip` 内的 `link` / `addr` 两段输出抽成 `#[inline(never)] ip_show_link(c, &info)` 与 `ip_show_addr(c, &info)`，`cmd_ip` 与 `cmd_ifconfig` 复用；`dispatch` 只多一次直接调用，不把 `net_info` 缓冲区或格式化局部量塞进 `dispatch` 帧。无新 syscall / ABI / 锁 / unsafe。
3. **`help` 改为分行全量命令表**：`main.rs` 在 `MSGS` 尾部追加新表（不移动既有偏移），重指 `M_HELP`/`M_HELP2`：4 行 `commands:`（每行 ≤78 列，避免 80 列终端里长行难读）列出 `help echo ping ip ifconfig ipconfig nslookup ls ll cd pwd cat stat file head tail grep write clear mounts lsdev devctl lspci part dmesg ps free top kill run abi uname arch meminfo whoami id uptime sleep export unset exit`，第 5 行为 `ip: link addr route neigh lease`；`registry.rs` 保持 CRLF。
4. **不做**：不改网络内核路径、DHCP/DNS 逻辑、`ip` 子命令语义；不新增 `ipconfig /all` 等参数；不在本片接入设备/电源切片。

## 判据与读数（2026-12-22）

- **宿主 / 门禁 / 构建**：`cargo test -p aurora-shell-core` **28 passed**；WSL 副本与 H 盘 `python3 tools/aurora.py check` 均 **57/57**（rc=0，57 个 `[ ok ]`）；`aurora.py build --features live-iso` **0 warning**。H 盘首次在真实树重跑 `check` 时 `check-assembly-fresh` 红：ADR-791 改了 `user/runtime`，但上轮只回流了 `shell.elf`，其余 11 个链接 runtime 的夹具仍是旧产物（如 `shell.elf` 169,752 B vs 旧 target 161,544 B）；在 H 盘执行 `aurora.py build` 同步刷新后 `check` 复绿 57/57。
- **QMP `net792`**（OVMF q35 KVM，`vscode23` ISO，`qmp792.py`，串口留档 `.scratch/net792-serial.txt`）：
  - `help` 输出 5 行：4 行 `commands:` 全量表 + `ip: link addr route neigh lease`（旧 11 条文案不再出现）。
  - `ifconfig` → `link mac 52:54:00:12:34:56 mtu=1500 state=up` 与 `addr 10.0.2.15 gw 10.0.2.2 dns 10.0.2.3`；`ipconfig` 同输出。
  - `ip addr` 仍 `addr 10.0.2.15 gw 10.0.2.2 dns 10.0.2.3`；`ip lease` 仍 `lease dhcp ip=10.0.2.15 gw=10.0.2.2 dns=10.0.2.3 server=10.0.2.2 lease=86400s age=0s left=86400s`（未回退）。
  - 负样本：`ifconfig extra` → `usage: ifconfig | ipconfig` 且置失败状态；旧 ISO 上 `ifconfig`/`ipconfig` 报 `unknown command` 的前后对照即本改动的证红基线。
- **产物**：
  - `kernel/fixtures/shell.elf`：169,752 B，sha256 `af2681f6e132280c0022e797f6c3ff66ea5af71384edb0695a9803f15ba17e16`；
  - live-iso 内核 bin（H 盘最终树重建）：35,755,840 B，sha256 `fe93a04dae9e66169d0eec15f3ab7f5df02b856464f2a9ab3f0b6c5c83239e30`；
  - ISO `build/release/Aurora-OS-beta-20261222-vscode23.iso`：39,718,912 B，sha256 `7d662042a88a45c7723d698cc0b716880f80f48db6f8ad75e4f8bf45b944f323`。

## 未做 / 未验证

- VMware 内真实键鼠输入本轮未由代理执行；QMP 串口验证只证明命令行输出，不证明 VMware 启动的 ISO 就是 `vscode23`；用户需确认引导的是新交付镜像。
- `ifconfig`/`ipconfig` 仅无参形态；`/all`、指定接口名等参数未实现。
- `help` 是静态表，后续新增命令仍需同步维护；`ip lease` 依赖 ADR-791 内核 44 字节 `SYS_NET_INFO`，树外旧 shell/内核不能混配。
- 全量 `test` 矩阵 / Miri / CI、真机未复跑；AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。