# ADR-767: 完整版 beta live ISO —— 内嵌只读根、e1000 轮询网卡与 shell 补全

状态：已采纳（2026-12-20；VMware Workstation Pro 验收遇到 shell 缺文件系统与网卡后实施）
日期：2026-12-20
关联：ADR-030（DriverCtx）、ADR-179（容量基线）、ADR-259（块设备异步，本片未涉及）、
ADR-765（virtio-net 收包中断，本片未改动其语义）

## 1. 背景

`live-iso` 此前只启用 `wm` + `resident-init`，内核没有挂载文件系统，也没有
VMware 默认的 e1000 网卡驱动。实际在 VMware Workstation Pro 中启动后：

- `help` 只输出截断的 `commands: help`；
- `ls` 报 `ls: / error=-1`，没有 `ll`；
- `ping` 返回 `-7`（没有绑定网卡）；
- `ip link` 的 `mtu/link` 按大端读取，显示 `mtu=56325 state=down`。

目标是把最小 live ISO 补齐到可用的 beta 桌面：能演示文件读写、帮助和 ping。

## 2. 决策

### 2.1 内嵌只读根文件系统

- 新增 `tools/make_live_root.py` 生成确定性 FAT32 镜像
  `kernel/fixtures/live-root.fat`（17,408 字节，8.3 文件名），包含
  `README.TXT`、`WELCOME.TXT`、`HELLO.TXT`、`NOTES.TXT` 与 `DOCS/GUIDE.TXT`。
- `filesystem/vfs.rs` 的 `AhciDisk` 在 `live-iso` 档实现端口 5：
  从 `LIVE_ROOT_IMG` 内存读取，写返回拒绝、flush 成功，`disk_key=DiskKey::Mem`，
  `as_async=None`；不伪造真实磁盘写入。
- `kernel/Cargo.toml` 让 `live-iso = ["wm", "resident-init", "fs-open"]`，
  `main.rs` 设 `s5_volume=true`；live-iso 档 Job 配额放宽到 1024/4096，
  支持多个会话与新建 shell。

### 2.2 e1000 轮询驱动与 DHCP

- 新增 `driver/e1000.rs`，只使用 `DriverCtx` 的 MMIO/DMA 访问并 `#![forbid(unsafe_code)]`。
  支持 Intel 0x1000/1001/1004/100E/100F/1026/1027/1028/10D3；BAR0 映射、
  8 页连续 DMA（TX/RX 各 8 个 legacy 描述符，2 KiB RX 缓冲）、轮询收发。
- 初始化时运行一次 DHCP DISCOVER/REQUEST，取得 IP、掩码、网关、DNS；
  `network/dhcp.rs` 增加 `build_dhcp_request()`、`server_id` 与 `dns` 解析。
- `virtio.rs` 的 `bind_net()` 在没有 virtio-net 时回退 `e1000::bind()`；
  `net_info/send_raw/rx_poll_raw/rx_wait/receive/net_rx_stats` 按 `NET_DEV`
  是否绑定分流；新增 `net_routes()`，`sys_net_info` 使用它。
- 为守住模块接口棘轮，e1000 的 PCI 认领、超时等待与 DHCP 构造复用
  `virtio.rs` 同模块辅助（`claim_intel_net`、`wait_u16`、重导出的
  `build_dhcp_request`），不新增 `driver -> time/pci/network` 跨模块站点；
  `module-interfaces.toml` 的 `sched->driver` 棘轮按实测从 38 收紧到 35。

### 2.3 shell 与系统信息

- `user/shell`：`cmd_help` 输出完整 `M_HELP + M_HELP2`；新增 `CMD_LL`，
  与 `ls` 共用列表实现；`ip link` 按小端读取 `mtu/link`。
- 这些改动只影响用户态 shell 与 live-iso 配置，不改已实测的 `mm/sched/trap`
  语义。

## 3. 验证

- WSL：`python3 tools/aurora.py build --features live-iso` 与默认 `build`
  均成功、0 warning；shell 夹具 `kernel/fixtures/shell.elf` 已重建为
  161,544 字节并同提交。
- WSL QEMU（q35 + OVMF + `-device e1000` + user net）串口实测：
  `help` 输出完整一行；`ls` 列出 5 个根条目；`cat README.TXT` 与
  `cat /README.TXT` 输出 194 字节；`ll`、`cd DOCS`、`cat GUIDE.TXT` 成功；
  `ip link` 显示 `mac 52:54:00:12:34:56 mtu=1500 state=up`；
  `ip addr` 显示 `10.0.2.15 gw 10.0.2.2 dns 10.0.2.3`；
  `ping 10.0.2.2` 输出 `from 10.0.2.2: seq=1` 并回到提示符。
- 打包产物 `build/release/Aurora-OS-beta-20261220.iso`：
  38,436,864 字节，sha256 `fd4fc5281cfb0d6e273bc02bc531cd39ab6ea7a03edceecf6735a9100ed269eb`
  （本次打包产物，待 VMware 重启验收）。
- 门禁：`check-module-interfaces` 与 `check-kernel-build` 通过；
  `check-syzkaller-desc` 在重新生成数字表后通过。
  `check-assembly-fresh` 在 Windows 本机仍报夹具与 Windows 产物差异，
  属既有环境差异，未在本片修正。

## 4. 未验证与风险

- 尚未在 VMware Workstation Pro 中重启新 ISO 实测真实局域网
  `ping 192.168.31.251`；QEMU user-net 只验证到网关 `10.0.2.2`。
- e1000 为纯轮询单队列，不处理中断、多队列、链路抖动与 DHCP 续租/超时退避；
  DHCP 失败时保留 0.0.0.0 并继续。
- DNS 地址只写入系统信息，未对真实 DNS 服务器发起查询验证。