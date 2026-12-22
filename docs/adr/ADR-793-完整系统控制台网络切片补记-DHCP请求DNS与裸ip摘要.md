# ADR-793：完整系统控制台网络切片补记——DHCP 请求 DNS/租约与裸 `ip` 摘要

状态：已采纳（2026-12-22；DHCP option 55 与裸 `ip` 已落地并用 QMP `net794` 实测；`cargo test -p aurora-shell-core` 28/28、`check` 57/57、构建 0 warning；`check-net-pattern` 变异证红后还原）
- 范围：`kernel/src/network/dhcp.rs`、`tools/aurora.py`、`user/shell/src/parser.rs`、`user/shell/src/registry.rs`、`kernel/fixtures/shell.elf`
- 关联：ADR-791（网络切片与 `ip lease`）、ADR-792（`ifconfig`/`ipconfig` 与全量 `help`）、ADR-143/144/148（`ip` 子命令）

## 背景

ADR-792 交付 `vscode23` 后，用户发来 VMware 控制台截图（无文字）：会话 1 中 `ll` 正常列出 `/`，但 `ip` 输出 `ip: usage`，`nslookup localhost` 输出 `nslookup: no route`。

排查出两个独立问题：

1. **DHCP DISCOVER 没请求 DNS（option 6）与租约（option 51）**：`build_dhcp_discover` 的 option 55 Parameter Request List 只写了 `[1, 3]`，`BOOTP_OPT_LEN=8`（帧长 290）。按 PRL 严格回包的 DHCP 服务器（VMware/部分路由器）不会返回 option 6，导致 `net_routes()` 的 `dns=0.0.0.0`；`sys_dns_resolve` 在 `our_ip==0 || dns==0` 分支返回 `E_IO`，shell 映射为 `nslookup: no route`。QEMU `-netdev user` 的 slirp 不管 PRL 都会回 DNS，所以 ADR-791/792 的 QMP 验收没有暴露这一点。
2. **裸 `ip` 走到 usage 而不是地址摘要**：`parser::Args::get(0)` 在 `count==0` 时仍返回 `Some(&[])`（`lens[0]` 初始为 0，函数未检查 `i >= count`），与它自己的注释“越界回 None”不符。`cmd_ip` 的 `(true, Some(a))` 因此匹配到空参数，随后 `is_link/is_addr/is_route` 全假，落到 `M_IP_USAGE`。第一版修复在 `cmd_ip` 里加 `bare` 分支但未改 `Args::get`，QMP 实测仍输出 `ip: usage`（天然负样本），补上 parser 计数检查后才通过。

## 决策

1. **DHCP DISCOVER 请求 DNS 与租约**（`kernel/src/network/dhcp.rs`、`tools/aurora.py`）：
   - `BOOTP_OPT_LEN` 8→10，option 55 改为 `55 04 01 03 06 33`（1=子网掩码、3=路由器、6=DNS、51=租约），帧长 290→292。
   - `tools/aurora.py` 的宿主机重算镜像同步：`DHCP_FRAME_BYTES=292`、`bootp = bytearray(250)`、新常量 `DHCP_PRL = (1, 3, 6, 51)` 并生成 option 55；`bootp_of()` 最小回复长度检查 248→250。
   - `check-net-pattern` 新增双向对账：解析内核 `dhcp.rs` 的 `BOOTP_OPT_LEN` 与 `f[b + BOOTP_OPT + N]` 赋值（含 `OPT_LEASE_TIME`/`OPT_END` 常量解析），逐偏移核对必须等于宿主机 `DHCP_PRL` 与 option 55 形状。少请求 option 6 或长度不符即红。
2. **裸 `ip` 输出 link + addr 摘要**（`user/shell/src/parser.rs`、`user/shell/src/registry.rs`）：
   - `Args::get` 开头增加 `if i >= self.count { return None; }`，恢复“越界回 None”的契约；无参命令不再拿到伪空参数。
   - `cmd_ip` 识别 `c.p.err.is_none() && c.p.args.count() == 0`，走 `addr` 分支并在最后调 `ip_show_link` + `ip_show_addr` 两行（与 `ifconfig`/`ipconfig` 同口径）；带未知子命令仍 `ip: usage` 并置 `status=1`。
3. **不做**：不改 DHCP 续租/T1/T2/过期、不改 `sys_dns_resolve` 超时返回 0 的 47 号旧契约、不新增 syscall/ABI/锁/unsafe、不接入设备/系统电源切片；本轮未改 `dns.rs`/`e1000.rs`。

## 判据与读数（2026-12-22）

- **宿主 / 门禁 / 构建**：`cargo test -p aurora-shell-core` **28 passed**；H 盘 `python3 tools/aurora.py check` **57/57**（rc=0）；`aurora.py build --features live-iso` **0 warning**。
- **变异证红**：把 `dhcp.rs` 的 `f[b + BOOTP_OPT + 7] = 6;` 改成 `= 15;`，`aurora.py check` rc=1、`[FAIL] check-net-pattern` 并报 `DHCP option 55 偏移 +7 是 15，期望 6（PRL=[1, 3, 6, 51]）`；还原后 **57/57**。
- **裸 `ip` 复现/修复读数**：第一版只改 `cmd_ip`、未改 `Args::get` 时，`vscode24` 首轮 QMP 仍实测 `ip` → `ip: usage`；补 parser 检查重建后，同一命令输出 `link mac 52:54:00:12:34:56 mtu=1500 state=up` 与 `addr 10.0.2.15 gw 10.0.2.2 dns 10.0.2.3`。
- **QMP `net794`**（OVMF q35 KVM，最终 `vscode24` ISO，`-netdev user,id=n0 -device e1000` + `filter-dump`，脚本 `.scratch/qmp794.py`，串口留档 `.scratch/net794-serial.txt`，抓包 `.scratch/net794.pcap`）：
  - fresh boot：`ip` → link+addr 两行；`ifconfig`、`ipconfig` 同输出；`ip lease` → `lease dhcp ip=10.0.2.15 gw=10.0.2.2 dns=10.0.2.3 server=10.0.2.2 lease=86400s age=0s left=86400s`；`nslookup localhost` → `nslookup: name=localhost ip=127.0.0.1 ancount=1 rcode=0`。
  - `net794.pcap` 第二台仪器：实际发出的 DHCP DISCOVER 帧长 **292**，选项区 `35 01 01 37 04 01 03 06 33 ff`，option 55 长度 **4**、值 `[1, 3, 6, 51]`；随后 590 字节 OFFER（msg=2）与 298 字节 ACK（msg=5）与 DHCP 流程对应。
- **产物**：
  - `kernel/fixtures/shell.elf`：169,752 B，sha256 `1ddd9a42bc53c83b4cf97529ac13348189938202f98eeed6cbd58dc92c27dc8f`；
  - live-iso 内核 bin（H 盘最终树重建）：35,755,424 B，sha256 `71d6010bd3a918e21971407bedbd26d7b16fb04460a2ef8a1141d63125c900eb`；
  - ISO `build/release/Aurora-OS-beta-20261222-vscode24.iso`：39,718,912 B，sha256 `3b19a701c3f846ce9a2d5f9e2e3799cce4eab05e02ea112f187ad0fe699f8f66`。

## 未做 / 未验证

- **VMware 真实网络未由代理复测**：桌面键盘注入本轮未能把命令送进 VMware guest，因此未在 `vscode24` 上实读 VMware 的 `ip`/`ip lease`/`nslookup`。QMP + pcap 只证明本机发出的 DISCOVER 已请求 DNS/租约且 QEMU slirp 正常回答；VMware 是否按 PRL 返回 option 6 仍待用户在 VMware 引导 `vscode24` 后确认（可先用裸 `ip`/`ipconfig`/`ip lease` 查看 `dns=`）。
- 宿主侧观察：`G:\test\Other 64-bit.vmx` 在 `09:54:44` 记录了 `Unsetting "ethernet0.connectionType"`（从 NAT 断开后延迟重连），`vmnetdhcp.leases` 无该 MAC `00:0c:29:bf:24:b5` 的租约，`vmnetdhcp.conf` 的 VMnet1 网段没有 `option routers`、VMnet8 网段有 DNS `.2`/routers `.2`；实际 VMware 走桥接还是 NAT 未从 guest 内证实，不归因。
- 若 `vscode24` 在 VMware 中 `ip` 仍显示 `dns 0.0.0.0`，说明该虚拟网络提供 DHCP 服务器没有按 PRL 返回 option 6 或 DHCP 本身未完成；需要 guest 的 `ip`/`ip lease` 输出再定位，不把它写成已修复。
- `nslookup localhost` 在真实 VMware 网络中是否返回 127.0.0.1 取决于该网络 DNS 服务器对 `localhost` 的应答；本轮不把 QEMU slirp 的 `127.0.0.1` 当成 VMware 读数。
- 全量 `test` 矩阵 / Miri / CI、真机未复跑；设备与系统电源切片未开始；AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。