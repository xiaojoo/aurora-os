# ADR-798：DHCP REQUEST IPv4 校验和清零修复——消除 `ip` 获取的 3 秒 ACK 超时

状态：已采纳（2026-12-23；`ip` 卡顿根因已由 pcap 第二仪器对账；`dhcp.rs` 校验和清零修复、`t_net_rx` 新增 REQUEST 合法性断言通过；QEMU/OVMF/KVM live-iso 实测 `ip` 1.032 s，修复前 pcap 显示 REQUEST 后等满 3 s 无 ACK 才回退 OFFER；VMware 实机耗时未由代理实测）

- 范围：`kernel/src/network/dhcp.rs`、`kernel/src/ktests/net/net.rs`
- 关联：ADR-793（网络补记：DHCP 请求 DNS/租约与裸 `ip` 摘要）、ADR-795（控制台全命令 Linux 化）

## 背景

用户反馈在 VMware 控制台执行裸 `ip` 时，要卡顿很久才输出 `eth0` 的 MAC、`inet 192.168.31.76/24` 与网关/DNS `192.168.31.1`。裸 `ip` 走
`registry.rs::cmd_ip` → `rt::net_info()` → 内核 35 号 `sys_net_info` → 惰性 `virtio::bind_net()` → `e1000::bind()`，其中 DHCP 协商在 `dhcp_negotiate()` 中依次等待 OFFER 与 ACK，各 3000 ms 上限。表面上像是“链路等待 + DHCP 超时”的固有开销，实际抓包定位到一处真实协议缺陷。

修复前的 live ISO 抓包（`.scratch/net794.pcap`）里，客户端 DHCP 消息只有 `[DISCOVER(1), OFFER(2), REQUEST(3)]`，**没有 ACK(5)**：

- DISCOVER 与 OFFER 的 IPv4 首部校验和合法；
- REQUEST 的 IPv4 首部校验和字段是 `0xfff9`，但按其 20 字节首部重新反码求和并不为 0（正确值应为 `0x39d1`）；
- 对端（QEMU slirp 与 VMware 的 DHCP 服务同走标准校验和检查）丢弃了校验和错误的 REQUEST，客户端在 `dhcp_wait_reply(net, DHCP_ACK, ..., 3000)` 等满 3 秒后 `unwrap_or(offer)` 回退到 OFFER 里的地址，所以最终 `ip` 仍能显示地址，却先白等约 3 秒（叠加 link 等待等开销后，用户体感“卡顿很久”）。

根因在 `kernel/src/network/dhcp.rs::build_dhcp_request`：函数先把 DISCOVER 的固定首部复制到 `f[..fixed]`，其中 `f[24..26]` 仍带着 DISCOVER 的旧校验和；随后改了 IPv4 总长，直接在这 20 字节（校验和位置非零）上调用 `ip_cksum(&f[14..34])`。`ip_cksum` 只是对给定字节做反码和求反，不会先清零校验和字段，因此新校验和把旧校验和一起算了进去。

## 决策

1. **在重算 IPv4 首部校验和前显式清零 `f[24]`/`f[25]`**（`kernel/src/network/dhcp.rs::build_dhcp_request`）：
   - 在写入 `ip_len`（`f[16]`/`f[17]`）之后、调用 `ip_cksum(&f[14..34])` 之前执行 `f[24] = 0; f[25] = 0;`。
   - 附注释说明“`f[..fixed]` 从 DISCOVER 拷来带旧校验和”这一根因与 3 秒 ACK 超时的表现，防止后续改包构造时再次漏掉清零。
   - 不改 DHCP 状态机、超时常量、重试策略、地址/租约语义，也不改任何 syscall/驱动语义。
2. **内核 ktest 增加 REQUEST 合法性断言**（`kernel/src/ktests/net/net.rs::t_net_rx`）：
   - 用收到的 OFFER 的 `yiaddr`/`server_id` 调用 `virtio::build_dhcp_request` 构造 REQUEST，以独立反码和验证整段 IPv4 首部含校验和求和取反应为 `0x0000`；
   - 同时断言 option 53 在固定偏移 `42+240..+3` 为 `[53, 1, 3]`（REQUEST）；
   - 新增日志 `rx: 请求 IP校验和=0x.... option53=true 合法=true`，并把 `请求合法={}` 追加到 `rx: 判据` 行、把 `req_ok` 纳入 `t_net_rx` 最终 `ok`。旧有 `rx: 收到`/`rx: 发 DISCOVER` 行与正则保持不变。
3. **宿主机侧第二台仪器独立对账 pcap**（`.scratch/verify797.py`，scratch 未入库）：
   - 不依赖内核日志，直接解析 pcap 中的 UDP 67/68 帧，检查每个客户端/服务端 DHCP 包的 IPv4 首部反码和、四步消息是否齐全以及 REQUEST 的 IPv4/UDP 长度字段（284/264）。

## 判据与读数（2026-12-23）

- **根因负样本（修复前 pcap `.scratch/net794.pcap`）**：`verify797.py` 判红——`3 个 DHCP 包，消息类型=[1, 2, 3]，校验和=[True, True, False]`，报 `缺 ACK` 与 `msg 3 IP 校验和错 field=fff9 len=284/264`。
- **修复后正向 pcap（`.scratch/ip797.pcap`）**：`verify797.py` 判绿——`4 个 DHCP 包，消息类型=[1, 2, 3, 5]，校验和=[True, True, True, True]`；串口与 pcap 时间戳显示 ACK 紧跟 REQUEST，此后 ACK 步骤不再出现 3 秒空窗。
- **内核 ktest（`virtio-net` 档）**：`python3 tools/aurora.py run --features virtio-net --timeout 240 --accel kvm`，`build/run-275399.log` 判定 **PASS**，qemu_rc=33，99.8 s；其中
  `rx: 请求 IP校验和=0x0000 option53=true 合法=true`、`rx: 判据 ... 请求合法=true`、`t_net_rx -> ok`。
- **QEMU/OVMF/KVM QMP 实测**（在基于 `d1e601a` + 本片两文件的独立 worktree 中构建，排除工作区外部未提交 GUI 改动；live-iso 内核 35,788,440 B，sha256 `e8fcd496fb4e76677be06ff9c292dadad946d193733b2bb6600688daf9e607ed`）：`CMD 'ip' dt=1.030s`，随后 `ifconfig` 0.020 s、`ip lease` 0.041 s、`nslookup localhost` 0.020 s；`ip` 输出 `inet 10.0.2.15/24` 等完整信息。最终产物：`build/release/Aurora-OS-beta-20261223-ip797.iso`，39,751,680 B，sha256 `655bed37b1e143096e18fda5795c8ee07738824a5dd204ccaec442a8c36fcb3c`。
- **剩余 1 s 的来源（与本次缺陷无关）**：QEMU v8.2.0 `hw/net/e1000.c` 的 `set_rx_control()` 写 `RCTL` 后启动 1000 ms `flush_queue_timer`，期间 `e1000_can_receive()` 返回 false 把入站包排在外部队列，定时器到才投递；因此 QEMU 下修复后 `ip` 仍约 1.03 s。这是 QEMU e1000 模拟行为，不是本仓库驱动校验和缺陷；VMware 上是否不存在这 1 s 延迟未实测，不能把 QEMU 的 1 s 当作 VMware 的读数。
- **调试文件回滚**：排查期间对 `kernel/src/driver/e1000.rs` 的临时时间日志、`RDT` 写序与 `REG_RDH` 门实验改动已全部 `git checkout --` 回滚，当前该文件无 diff。
- **静态门禁**：`aurora.py check` 复跑中 `check-unsafe`、`check-assembly-fresh` 等本片相关门禁均 ok；仅两项与外部未提交 GUI 改动相关的门禁红——`check-doc-numbers`（`docs/BASELINE.md` 写 `host_tests=1306`，当前工作区实测 1305）与 `check-doc-counts`（`doc says frame.rs lines=527 but source has 560`）。两项均来自外部并发工作区，本片未修改 `docs/BASELINE.md` 或 `kernel/src/display/frame.rs`，未把外部漂移混入本提交。

## 未做 / 未验证

- VMware 实机耗时未由代理实测；用户体感改善需在 VMware 启动新 ISO 后复测。
- 全量 QEMU 判定矩阵、宿主 Miri/CI、真机 M7（0/51）未在本片复跑。
- QEMU e1000 写 `RCTL` 后的 1 s 投递延迟是否也存在于 VMware 网卡模型未验证；若用户仍感到明显延迟，下一步可在不改变驱动语义前提下排查 link 等待与启动期预绑定。
- 本片未新增 ADR 之外的协议行为、未改锁序/未新增 syscall 号/未新增 unsafe。