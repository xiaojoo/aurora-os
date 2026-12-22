# ADR-791：完整系统控制台网络切片——DNS 自动 ARP/动态配置/长域名与只读租约链路诊断

状态：已采纳（2026-12-22；网络切片已落地并实测；设备/系统电源切片未实现。`cargo test -p aurora-shell-core` 28/28、snapshot `tests=1270 fuzz=6 checks=57`、`check` 57/57、framebuffer `run-339` 182/182 PASS ELF `e4e3668e2b71`、QMP `net791` 实测、宿主与内核变异证红后还原）
- 范围：`kernel/src/network/dns.rs`、`kernel/src/network/arp.rs`、`kernel/src/network/dhcp.rs`、`kernel/src/driver/e1000.rs`、`kernel/src/driver/virtio.rs`、`kernel/src/sched/user.rs`、`user/runtime/src/lib.rs`、`user/shell-core/src/lib.rs`、`user/shell/src/main.rs`、`user/shell/src/registry.rs`、`kernel/fixtures/shell.elf`、`docs/architecture/module-interfaces.toml`
- 关联：ADR-767（e1000 轮询/DHCP 产品路径）、ADR-158（DNS 解析与 47 号 `SYS_DNS_RESOLVE`）、ADR-143/144/148（35 号 `SYS_NET_INFO` 与 `ip link/addr`）、ADR-790（存储切片与接入清单）

## 背景

存储切片（ADR-790）交付后，按清单进入**网络切片**。先核对既有实现，纠正“网络未接”的旧误判：ADR-767 已有 e1000 轮询、DHCP、ARP/DNS/ICMP 与 `ip`/`ping`/`nslookup` 命令入口。用上一版 `vscode21` ISO 在 QMP `-netdev user,id=n0 -device e1000,netdev=n0,id=nic0` 下做基线探测，实测到以下缺陷：

1. **`nslookup` 依赖事先预热 ARP**：fresh boot 直接 `nslookup localhost` / `nslookup example.com` 全打 `nslookup: no answer`；先 `ping 10.0.2.2` 后才能解析。`sys_dns_resolve` 只查 `arp_lookup(gateway)`，查不到直接 `E_IO`，不主动发 ARP。
2. **非法域名偷偷回退 `localhost`**：`nslookup bad..name` 竟然输出 `ip=127.0.0.1 ancount=1 rcode=0`——`build_dns_query_name` 在编码失败时回退查询 `localhost`（ADR-158 未决 1）。
3. **DNS 固定 10.0.2.x 常量与 72 字节帧**：`sys_dns_resolve` 硬编码 `DHCP_GUEST_IP=10.0.2.15`、`NET_DNS_IP=10.0.2.3`、网关 `10.0.2.2`，不读 `net_routes()`；`DNS_FRAME_BYTES=72` 对长域名不够；应答只校验 txid，不校验源 IP。
4. **shell 参数上限挡住长域名**：`parser::ARG_LEN=32`，合法长域名在 `nslookup` 里直接 `usage <name>`；而用户栈只剩约 80 字节余量（见 `env.rs` 注释），不能简单地全局放大 `ARG_LEN`。
5. **`e1000::info()` 缓存 bind 时的 link 状态**：`set_link down` 后 `ip link` 仍显示 `state=up`。
6. **DHCP 租约不可见**：`dhcp::parse_reply` 不解析 option 51，`ip lease` 不存在；无 DHCP 配置时 `virtio::net_routes()` 还会在 e1000 bound 但 DHCP 失败时错误回退 QEMU 固定常量。

## 决策

1. **DNS 路径改用真实配置、自动 ARP、拒绝非法名字**（`dns.rs`、`arp.rs`、`sched/user.rs`）：
   - 新增 `DNS_FRAME_MAX = 14+20+8+12+DNS_NAME_MAX+4 = 186` 与 `build_dns_query_to(dst_mac, our_mac, our_ip, dns_ip, txid, name) -> Option<([u8; DNS_FRAME_MAX], usize, u64)>`；名字为空、连续点、段超 63、编码超限时返回 `None`，**不回退到 localhost**。旧 `build_dns_query_name` 保留 72 字节签名只为兼容既有调用/用例，产品路径不再使用。
   - `DnsReply` 增加 `src_ip: [u8; 4]`；`sys_dns_resolve` 从 `net_routes()` 读 `(our_ip, gateway, mask, dns)`，按 `is_local_subnet` 选下一跳（同子网用 dns，否则网关），任一必要地址为 0 返回 `E_IO`。
   - 新增 `arp::build_arp_request_for` 与 `sched::user::net_resolve_arp`：ARP miss 时主动发请求，`receive(400ms)` 至多 4 次，回包经 `arp_learn_from_frame` 学习并核对 `sender_ip == hop`；`nslookup` 不再要求先 `ping` 预热。
   - 应答应同时满足 `r.txid == txid` 与 `r.src_ip == dns`；编码/名字非法返回 `E_INVALID`，超时仍按 47 号既有约定返回 0（不把无应答写成已解析）。
   - `nslookup` 命令改为直接借用 `p.rest`（与 `echo` 同口径），绕开 `ARG_LEN=32`，仍校验单参数、无空白/Tab、≤128 字节；非法名打 `nslookup: bad name`，无路由/ARP 失败打 `nslookup: no route`，两者均置 status=1。`ns_run` 只对 `RTError::INVALID`/`RTError::IO` 做上述区分，其余错误保留 `nslookup: no answer`。
2. **实时链路状态与 DHCP 租约只读诊断**（`e1000.rs`、`dhcp.rs`、`virtio.rs`、`sched/user.rs`、runtime、shell-core、shell）：
   - `E1000Net` 不再缓存 `link`，`info()` 每次 `mmio_read32(REG_STATUS)` 读取 `STATUS_LU`；bind 时只做有界等待。`dhcp::parse_reply` 解析 option 51（4 字节大端）存入 `Reply.lease_secs`；`E1000Net` 保存 `dhcp_server`、`lease_secs` 与 DHCP 完成时刻 `obtained_us`，`info()` 用 `uptime_micros - obtained_us` 计算 age 秒数（饱和，不借位）。
   - `virtio::net_routes()` 在 e1000 bound 时只返回 `e1000::ip_config()`，不再回退 QEMU 固定常量；DHCP 失败时为全 0，让 DNS/ping 明确报无路由。
   - 35 号 `SYS_NET_INFO` 读数块由 28 字节扩为 **44 字节定长**（沿 ADR-144/148 的扩块先例，所有在树 runtime/shell 同步重建）：原有字段偏移不变，新增 `28..32 lease_secs | 32..36 age_secs | 36..40 dhcp_server | 40..44 预留`。不新增 syscall/ABI 号、锁或 unsafe。
   - `user/runtime` `NET_INFO_BYTES` 28→44；`user/shell-core` 新增 `NetLeaseKind{None,Static,Dhcp}`、`NetLeaseView`、`decode_net_lease(&[u8]) -> Option<NetLeaseView>`（短块返回 `None`；`left_secs = lease_secs.saturating_sub(age_secs)`；地址全 0 判 `None`，服务器与租约都为 0 判 `Static`，否则 `Dhcp`）与宿主测试 `net_lease_decode_classifies_and_clamps_left`。
   - shell 新增 `ip lease` 只读子命令：`lease dhcp ip=… gw=… dns=… server=… lease=Ns age=Ns left=Ns`；`static`/`none` 明示来源；DHCP 缺 option 51 时打 `lease=unknown age=Ns`，不拿 0 冒充已知租约。字符串 blob 仅尾部追加，`registry.rs` 保持 CRLF，既有偏移不动。
3. **跨模块调用登记**（`docs/architecture/module-interfaces.toml`）：登记 `arp::build_arp_request_for`、`dns::DNS_FRAME_MAX`、`dns::build_dns_query_to`、`dhcp::OPT_LEASE_TIME`；按 ADR-044 棘轮显式登记实测增长：`driver->time` 20→22（e1000 两次 `uptime_micros`）、`sched->driver` 35→40（DNS 自动 ARP/长帧查询与 44 字节读数的新调用点）。
4. **不做**：网络配置写（静态 IP/网关/DNS）、DHCP 续租、链路断开恢复、抓包/统计命令；系统电源动作按安全边界不接。

## 判据与读数（2026-12-22）

- **宿主测试 / 基线 / 门禁**：
  - `cargo test -p aurora-shell-core`：**28 passed**（新增 `net_lease_decode_classifies_and_clamps_left`）。
  - `python3 tools/gen_baseline_snapshot.py --write`：`tests=1270 fuzz=6 checks=57`；`docs/BASELINE.md` host_tests 1269→1270。
  - `python3 tools/aurora.py check`：**57/57**（登记更新与 syzkaller 号码表重生后；此前 `check-module-interfaces`、`check-doc-numbers`、`check-syzkaller-desc` 分别红过，全部修复后才绿）。
- **内核 ktests（默认产品外回归）**：WSL `python3 tools/aurora.py run --features framebuffer --accel kvm --timeout 240` → `run-339.log`，`ktests: total=182 passed=182 failed=0 table_invalid=false`，判定 PASS，用时 61.0s，ELF `e4e3668e2b71`。
- **QMP `net791`**（OVMF q35 KVM，`vscode22` ISO，`-netdev user,id=n0 -device e1000,netdev=n0,id=nic0`，脚本 `.scratch/qmp791.py`，串口留档 `.scratch/net791-serial.txt`）：
  - fresh boot **未先 ping**：`nslookup localhost` → `nslookup: name=localhost ip=127.0.0.1 ancount=1 rcode=0`；`nslookup example.com` → `nslookup: name=example.com ip=172.66.147.243 ancount=2 rcode=0`；`ip neigh` 显示 `10.0.2.3 52:55:0a:00:02:03`（DNS 服务器 ARP 由 DNS 路径自动学习）。
  - 非法名负样本：`nslookup bad..name` → `nslookup: bad name`，**不再**返回 127.0.0.1。
  - 长域名：`nslookup averylonghostnamefortesting-dns.example.com`（46 字节，超过 `ARG_LEN=32`）整名进入解析，输出 `nslookup: name=averylonghostnamefortesting-dns.example.com ip=0.0.0.0 ancount=0 rcode=0`（无 A 记录，不解释为已解析；证明未截断、未回退 usage）。
  - 链路实时读数：QMP `set_link up=false` 后 `ip link` → `state=down`；再 `set_link up=true` → `state=up`。
  - 租约只读：`ip lease` → `lease dhcp ip=10.0.2.15 gw=10.0.2.2 dns=10.0.2.3 server=10.0.2.2 lease=86400s age=0s left=86400s`；`ip addr` 仍为 `addr 10.0.2.15 gw 10.0.2.2 dns 10.0.2.3`。
- **变异证红**：
  - 宿主（WSL 副本）：`decode_net_lease` 的 `saturating_sub` 改 `wrapping_sub` → `net_lease_decode_classifies_and_clamps_left FAILED`（1 failed/27 passed）；还原后 28 passed。
  - 内核（WSL 副本，`vscode22-mut.iso`）：`e1000::info()` 的 link 改为常量 `1` → QMP `set_link down` 后 `ip link` 仍 `state=up`（预期 `down` 的判据红）；还原 `e1000.rs`（sha 与 H 盘一致）后最终树 `run-339` 复绿。
- **产物**：
  - 内核 bin：35,751,320 B，sha256 `0a6a763b7009aad97a3ba0f5b7fdd94a6800131421053e0a39939636fe91c5b5`；
  - `kernel/fixtures/shell.elf`：165,656 B，sha256 `3e714082f26c8a460757d464ca46fe4f036855885f6caeecd040d3b395e10d54`；
  - ISO `build/release/Aurora-OS-beta-20261222-vscode22.iso`：39,714,816 B，sha256 `f7eb2a67776581549e22a78c2d4fe0762bd7c32258bd01998ef5c42257f1d39d`；构建 0 warning。

## 未做 / 未验证

- 未在真实 VMware 网卡/NAT/桥接局域网验证 `ping`/`nslookup`/DHCP/租约；上述 QMP 读数只代表 QEMU `-netdev user` + e1000 路径。
- DHCP 仍只在 bind 时协商一次：无续租、无 T1/T2、无过期失效、无租约释放；`lease=unknown` 分支仅宿主解析测试覆盖，未做真实无 option 51 服务器 QMP 取证。
- DNS 超时仍按 47 号旧约定返回 0，shell 会显示 `rcode=0 ancount=0 ip=0.0.0.0`，与 NODATA 应答不可区分；本轮未改 47 号返回契约，记未决。
- 35 号块扩到 44 字节为定长扩块先例；树外旧用户二进制若仍按 28 字节缓冲调用 35 号会有覆盖风险，必须随树重建；本轮未新增缓冲长度参数。
- `nslookup` 只支持单参数域名，不做 CNAME 链/AAAA/反查；长域名只证不截断，未证真实长域名 A 记录解析（测试名无记录）。
- 设备、系统电源切片未开始；全量 `test` 矩阵、Miri、CI、真机未验证；VMware vscode22 真实键鼠交互未验证；AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。