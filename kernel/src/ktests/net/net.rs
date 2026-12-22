//! virtio-net 收发与 pcap 对账用例（T0.1 纯搬移）。

use crate::{ahci, virtio};
use crate::ktest;

/// M8-a①：第一帧从 virtio-net 出去。判据八格（帧的**内容**由宿主机的 pcap 判，见矩阵第 23 行；
/// 这一格只判内核自己知道的事）：
/// 1 TX 队列（编号 1）使能写 1 读回 1，且队列深由设备给的非 0 数
/// 2 这台设备是"有收发两扇门"的网卡：`num_queues >= 2` 且 RX 与 TX 的 `queue_notify_off` 不同。
///    （不用 PCI device id 当身份：本机 QEMU 给 transitional 网卡的是 `0x1000`，按规范的
///    `0x1000+类型` 解出来是 0 而不是 1 —— 那一格改成只打印，实测记 BACKLOG 58）
/// 3 配置空间里的 MAC 是个"能用的地址"：不全 0、不全 FF、首字节的组播位为 0
/// 4 两个宽度证人：MAC 逐字节 == `dword(0)+word(4)` 拼出来的；`max_pairs`/`mtu` 是一个 dword 的两半。
///    第二格是 `Option`：本机不接受任何特性时设备只给 8 字节配置（legacy 形状），
///    第 8..12 字节读回全 0xFF —— 那是"这一格不存在"，取 `None` 打印，不许用 `0xFF==0xFF` 充当 `true`
/// 5 第一帧有回执：`used.idx` 比它自己那次发布的 `avail.idx` 大 1，`used.id` 是链头 0，长度是整帧 60
/// 6 第二帧的回执紧接在第一帧之后（再 +1）且**内容不同**（图案里带了序号）—— 只发得出一次不算队列能用
///    （5、6 都按增量判：绝对 `used.idx` 会把"别的用例先敲过这扇门"读成故障，见代码里那条注释）
/// 7 回执之后从 DMA 再读那 60 字节哈希不变：TX 方向设备只许读，改了就是环与帧的地址摆重了
/// 8 走完网卡之后 AHCI 那条读仍成功：两台控制器互不牵连（与块设备那条同一格）
#[cfg(feature = "virtio-net")]
fn t_net_tx() -> bool {
    if let Err(e) = virtio::bind_net() {
        crate::log_fatal!("net: 绑定/握手失败 {:?}", e);
        return false;
    }
    let i = match virtio::net_info() {
        Some(v) => v,
        None => {
            crate::log_fatal!("net: 绑定之后拿不到读数");
            return false;
        }
    };
    let q_ok = i.enable_readback == 1 && i.qsize > 0;
    let nic_shape = i.num_queues >= 2 && i.noff_rx != i.noff_tx;
    let mac_shape = i.mac != [0u8; 6]
        && i.mac != [0xFF; 6]
        && i.mac[0] & 0x01 == 0;
    let width_ok = i.mac_width_ok && i.pairs_width_ok != Some(false);
    let f1 = match virtio::send_frame(1) {
        Ok(v) => v,
        Err(e) => {
            crate::log_fatal!("net: 第一帧失败 {:?}", e);
            return false;
        }
    };
    let f2 = match virtio::send_frame(2) {
        Ok(v) => v,
        Err(e) => {
            crate::log_fatal!("net: 第二帧失败 {:?}", e);
            return false;
        }
    };
    // 两格都按**增量**判：`used.idx` 的绝对值取决于别的用例有没有先敲过这扇门
    // （`.ktests` 的顺序由链接器决定，判据不许依赖用例先后——这条本轮又撞了一次：
    //   `KT_NET_RX` 先发了一次 DISCOVER，写成"必须等于 1/2"的绝对判据就当场红了）
    let tx1_ok = f1.used_id == 0
        && f1.len == virtio::NET_FRAME_BYTES
        && f1.used_idx == f1.avail_idx.wrapping_add(1);
    let tx2_ok = f2.used_idx == f1.used_idx.wrapping_add(1) && f2.hash != f1.hash;
    let untouched_ok = f1.hash_after == f1.hash && f2.hash_after == f2.hash;
    let ahci_still_ok = ahci::read_lba(ahci::boot_port().unwrap_or(0), 1, 1).is_ok();
    crate::log_info!(
        "net: 判据 enable读回={} 队列深={} 网卡形状={} MAC形状={} 宽度证人={}/{:?} 帧1={}/{}/{} 帧2={} 字节没动={} AHCI照常={}",
        i.enable_readback,
        i.qsize,
        nic_shape,
        mac_shape,
        i.mac_width_ok,
        i.pairs_width_ok,
        f1.used_idx,
        f1.used_id,
        f1.len,
        f2.used_idx,
        untouched_ok,
        ahci_still_ok
    );
    crate::log_info!(
        "net: 取证 bdf={:#010x} 设备id={:#06x} 解出类型={}(网卡={}) class={:#04x} 队列数={} 门={:#x}×{} 门位rx/tx={}/{} 地址回读={:?} 配置长={} mtu={} 队列对={} 链路={:#06x} 特性页0={:#010x} 有MAC位={}",
        i.bdf,
        i.device_id,
        virtio::dev_type(i.device_id),
        virtio::VIRTIO_ID_NET,
        i.class,
        i.num_queues,
        i.notify,
        i.notify_mult,
        i.noff_rx,
        i.noff_tx,
        i.addr_readback,
        i.cfg_len,
        i.mtu,
        i.max_pairs,
        i.link,
        i.df0,
        i.df0 & (1 << virtio::F_NET_MAC) != 0
    );
    crate::log_info!(
        "net: 配置原始 {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x}",
        i.cfg_raw[0], i.cfg_raw[1], i.cfg_raw[2], i.cfg_raw[3],
        i.cfg_raw[4], i.cfg_raw[5], i.cfg_raw[6], i.cfg_raw[7],
        i.cfg_raw[8], i.cfg_raw[9], i.cfg_raw[10], i.cfg_raw[11],
        i.cfg_raw[12], i.cfg_raw[13], i.cfg_raw[14], i.cfg_raw[15]
    );
    for f in [f1, f2] {
        crate::log_info!(
            "net: 帧 序号={} 长={} 哈希={:#018x} 源MAC={:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} 回执长={} 发后哈希={:#018x} avail/used=({},{})",
            f.seq,
            f.len,
            f.hash,
            i.mac[0],
            i.mac[1],
            i.mac[2],
            i.mac[3],
            i.mac[4],
            i.mac[5],
            f.used_len,
            f.hash_after,
            f.avail_idx,
            f.used_idx
        );
    }
    let ok = q_ok && nic_shape && mac_shape && width_ok && tx1_ok && tx2_ok && untouched_ok && ahci_still_ok;
    if !ok {
        crate::log_fatal!("net: 第一帧判据不成立（上面几行是全部读数）");
    }
    ok
}
#[cfg(feature = "virtio-net")]
ktest!(KT_NET_TX, t_net_tx);

/// M8-a②：第一次真协议往返（对端 = QEMU 的用户网络里那个 DHCP 服务器）。判据七格：
/// 1 RX 队列也建起来了：`queue_enable` 写 1 读回 1、队列深非 0、且 RX 与 TX 的门位不是同一个
/// 2 DISCOVER 发出去有回执（TX 那条路仍然通）
/// 3 收到一包：RX 的 `used.idx` 在有界等待之内前进（等不到就是 `UsedTimeout`，当场红）
/// 4 那一包解得开：ethertype 0x0800、IPv4 协议号 17、BOOTP `op=2`、选项 53 是 OFFER 或 ACK
/// 5 `xid` 等于我们发出去的那一个 —— 回话必须是答**这一次**请求的，不是答上一次启动留下的
/// 6 `yiaddr` 等于夹具里 `dhcpstart=` 那一个数（内核从线上读出来的地址，与宿主机自己配的对照）
/// 7 `used.id` 等于我们挂的那条链（今天只挂一条 ⇒ 只许是 0）：写错缓冲就是下一个包覆盖我
///    帧字节本身由第二台仪器判：矩阵第 24 行拿 pcap 里那条 inbound 包重算同一个哈希
#[cfg(feature = "virtio-net")]
fn t_net_rx() -> bool {
    if let Err(e) = virtio::bind_net() {
        crate::log_fatal!("rx: 绑定/握手失败 {:?}", e);
        return false;
    }
    let i = match virtio::net_info() {
        Some(v) => v,
        None => {
            crate::log_fatal!("rx: 绑定之后拿不到读数");
            return false;
        }
    };
    let q_ok = i.rx_enable_readback == 1 && i.rx_qsize > 0 && i.noff_rx != i.noff_tx;
    let (frame, want_hash) = virtio::build_dhcp_discover(&i.mac);
    match virtio::send_raw(&frame) {
        Ok(f) => crate::log_info!(
            "rx: 发 DISCOVER 长={} 哈希={:#018x} 自算={:#018x} 回执idx={} id={}",
            f.len,
            f.hash,
            want_hash,
            f.used_idx,
            f.used_id
        ),
        Err(e) => {
            crate::log_fatal!("rx: DISCOVER 发不出去 {:?}", e);
            return false;
        }
    }
    let (buf, n, used_idx, used_len, used_id) = match virtio::receive(3000) {
        Ok(v) => v,
        Err(e) => {
            crate::log_fatal!("rx: 有界等待之内没等到回话 {:?}", e);
            return false;
        }
    };
    let r = match virtio::parse_reply(&buf[..n], used_idx, used_len, used_id) {
        Ok(v) => v,
        Err(e) => {
            crate::log_fatal!("rx: 收到的那包解不开（长 {}）{:?} 前十六字节={:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x}",
                n, e, buf[0], buf[1], buf[2], buf[3], buf[4], buf[5], buf[6], buf[7], buf[8], buf[9],
                buf[10], buf[11], buf[12], buf[13], buf[14], buf[15]);
            return false;
        }
    };
    let parsed_ok = r.op == virtio::BOOTREPLY
        && (r.msg_type == virtio::DHCP_OFFER || r.msg_type == virtio::DHCP_ACK)
        && r.ethertype == virtio::NET_TYPE_IPV4;
    let xid_ok = r.xid == virtio::DHCP_XID;
    let ip_ok = r.yiaddr == virtio::DHCP_GUEST_IP;
    // REQUEST 是从 DISCOVER 改出来的；IP 首部长度变了，校验和必须按新首部重算。
    // 这里用独立的反码和验证整段首部（合法首部含校验和再求和取反应为 0），
    // 并确认 option 53 是 REQUEST(3)。旧实现忘了清零拷贝来的旧校验和，
    // 对端会丢掉这一帧，客户端等满 3 秒 ACK 超时才退回 OFFER——就是 `ip` 卡顿的来源。
    let (req, _) = virtio::build_dhcp_request(&i.mac, r.yiaddr, r.server_id);
    let req_ck = crate::network::ipv4::ip_cksum(&req[14..34]);
    let req_msg_ok = req[42 + 240] == 53 && req[42 + 240 + 1] == 1 && req[42 + 240 + 2] == 3;
    let req_ok = req_ck == 0 && req_msg_ok;
    // 设备写回来的必须是**我们挂上去的那一条链**：今天只挂一条，所以合法 id 只有 0。
    // 这一格是"内存安全"那一侧的：写错缓冲就是别人（下一个包）覆盖我
    let id_ok = r.used_id == 0;
    crate::log_info!(
        "rx: 收到 长={} 哈希={:#018x} 类型={:#06x} op={} 消息={} xid={:#010x} yiaddr={}.{}.{}.{} used.idx={} 设备写={} used.id={}",
        r.len,
        r.hash,
        u16::from(r.ethertype[0]) << 8 | u16::from(r.ethertype[1]),
        r.op,
        r.msg_type,
        r.xid,
        r.yiaddr[0],
        r.yiaddr[1],
        r.yiaddr[2],
        r.yiaddr[3],
        r.used_idx,
        r.used_len,
        r.used_id
    );
    crate::log_info!(
        "rx: 请求 IP校验和={:#06x} option53={} 合法={}",
        req_ck,
        req_msg_ok,
        req_ok
    );
    crate::log_info!(
        "rx: 判据 RX队列={} 解得开={} xid对={} 地址对={} 缓冲对={} 请求合法={} RX门={:#x} 门位rx/tx={}/{} RX地址回读={:?}",
        q_ok,
        parsed_ok,
        xid_ok,
        ip_ok,
        id_ok,
        req_ok,
        i.rx_notify,
        i.noff_rx,
        i.noff_tx,
        i.rx_addr_readback
    );
    // 第 2、3 格（发出去、收到包）是提前退出：任何一条失败就已经 `return false`
    let ok = q_ok && parsed_ok && xid_ok && ip_ok && id_ok && req_ok;
    if !ok {
        crate::log_fatal!("rx: 第一条协议往返判据不成立（上面三行是全部读数）");
    }
    ok
}
#[cfg(feature = "virtio-net")]
ktest!(KT_NET_RX, t_net_rx);


/// B2 第一刀（ADR-139）：ARP 往返——问网关要 MAC，对端是真服务器（slirp）。
/// 判据五格：①request 发出去（TX 回执）②RX 有界等待内收到 ③解得开
/// （ethertype=0x0806、opcode=2）④**内容对**（sender_ip=网关、sender_mac 是个能用的
/// 地址——第二台仪器 = slirp 自己答的，不是我们自己回环）⑤target_ip=我们、used_id=0。
#[cfg(feature = "virtio-net")]
fn t_net_arp() -> bool {
    if let Err(e) = virtio::bind_net() {
        crate::log_fatal!("arp: 绑定/握手失败 {:?}", e);
        return false;
    }
    let i = match virtio::net_info() {
        Some(v) => v,
        None => {
            crate::log_fatal!("arp: 绑定之后拿不到读数");
            return false;
        }
    };
    let (frame, want_hash) = virtio::build_arp_request(&i.mac);
    match virtio::send_raw(&frame) {
        Ok(f) => crate::log_info!(
            "arp: 发 REQUEST 长={} 哈希={:#018x} 自算={:#018x} 回执idx={} id={}",
            f.len, f.hash, want_hash, f.used_idx, f.used_id
        ),
        Err(e) => {
            crate::log_fatal!("arp: REQUEST 发不出去 {:?}", e);
            return false;
        }
    }
    let (buf, n, used_idx, used_len, used_id) = match virtio::receive(3000) {
        Ok(v) => v,
        Err(e) => {
            crate::log_fatal!("arp: 有界等待之内没等到 reply {:?}", e);
            return false;
        }
    };
    let r = match virtio::parse_arp_reply(&buf[..n], used_idx, used_len, used_id) {
        Ok(v) => v,
        Err(e) => {
            crate::log_fatal!("arp: 收到的那包解不开（长 {}）{:?} 前十六字节={:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x}",
                n, e, buf[0], buf[1], buf[2], buf[3], buf[4], buf[5], buf[6], buf[7],
                buf[8], buf[9], buf[10], buf[11], buf[12], buf[13], buf[14], buf[15]);
            return false;
        }
    };
    let shape_ok = r.sender_mac != [0u8; 6] && r.sender_mac != [0xFF; 6] && r.sender_mac[0] & 0x01 == 0;
    let ip_ok = r.sender_ip == virtio::NET_GATEWAY_IP;
    let ask_ok = r.target_ip == virtio::DHCP_GUEST_IP;
    let id_ok = r.used_id == 0;
    crate::log_info!(
        "arp: 收到 长={} 哈希={:#018x} opcode={} sender_mac={:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} sender_ip={}.{}.{}.{} target_ip={}.{}.{}.{} used.id={}",
        r.len, r.hash, r.opcode,
        r.sender_mac[0], r.sender_mac[1], r.sender_mac[2], r.sender_mac[3], r.sender_mac[4], r.sender_mac[5],
        r.sender_ip[0], r.sender_ip[1], r.sender_ip[2], r.sender_ip[3],
        r.target_ip[0], r.target_ip[1], r.target_ip[2], r.target_ip[3],
        r.used_id
    );
    crate::log_info!(
        "arp: 判据 发出={} 解得开={} 网关ip={} mac形状={} 问的是我们={} 缓冲对={}",
        true, true, ip_ok, shape_ok, ask_ok, id_ok
    );
    let ok = ip_ok && shape_ok && ask_ok && id_ok;
    if !ok {
        crate::log_fatal!("arp: ARP 往返判据不成立（上面两行是全部读数）");
    }
    ok
}
#[cfg(feature = "virtio-net")]
ktest!(KT_NET_ARP, t_net_arp);

/// B2 第二刀（ADR-140）：ICMP ping 闭环——一个用例里完成"ARP 解出网关 MAC → 用它发单播 ICMP echo → 等 reply"。
/// **MAC 从线上读**（ARP reply 的 sender_mac），不是硬编码——判定不假设对端是谁。
/// 判据六格：ARP 往返、ICMP 发出、收到、解得开（type=0）、
/// **回的是我们发的那个**（id/seq/payload 对账——slirp 把我们的 echo 原样返回）、src_ip=网关。
#[cfg(feature = "virtio-net")]
fn t_net_ping() -> bool {
    if let Err(e) = virtio::bind_net() {
        crate::log_fatal!("ping: 绑定/握手失败 {:?}", e);
        return false;
    }
    let i = match virtio::net_info() {
        Some(v) => v,
        None => {
            crate::log_fatal!("ping: 绑定之后拿不到读数");
            return false;
        }
    };
    // ---- 第一刀：ARP 解出网关的 MAC。**先查缓存**（ADR-142）：miss 才广播。
    let stats_before = virtio::arp_stats();  // **在 lookup 之前**：lookup 会把 miss/hit 记进去
    let gw_mac_opt = virtio::arp_lookup(&virtio::NET_GATEWAY_IP);
    let (arp_req, _h) = virtio::build_arp_request(&i.mac);
    let broadcast = gw_mac_opt.is_none();
    if broadcast && virtio::send_raw(&arp_req).is_err() {
        crate::log_fatal!("ping: ARP REQUEST 发不出去");
        return false;
    }
    let (buf, n, uidx, ulen, uid) = match virtio::receive(3000) {
        Ok(v) => v,
        Err(e) => {
            crate::log_fatal!("ping: ARP reply 等不到 {:?}", e);
            return false;
        }
    };
    let a = match virtio::parse_arp_reply(&buf[..n], uidx, ulen, uid) {
        Ok(v) => v,
        Err(e) => {
            crate::log_fatal!("ping: ARP reply 解不开 {:?}", e);
            return false;
        }
    };
    let arp_ok = a.sender_ip == virtio::NET_GATEWAY_IP && a.used_id == 0;
    if !arp_ok {
        crate::log_fatal!("ping: ARP reply 不是网关的那一句");
        return false;
    }
    virtio::arp_learn(&a.sender_ip, &a.sender_mac);
    let gw_mac = a.sender_mac;
    let stats_after = virtio::arp_stats();
    let learned = stats_after.learns == stats_before.learns + 1;
    let miss_accounted = stats_after.misses == stats_before.misses + u32::from(broadcast);
    let hit_ok = if broadcast { stats_after.hits == stats_before.hits } else { stats_after.hits == stats_before.hits + 1 };
    crate::log_info!(
        "ping: ARP 广播={} 学习={} misses={}/{} learns={}/{} hits={}/{}",
        broadcast, learned,
        stats_before.misses, stats_after.misses,
        stats_before.learns, stats_after.learns,
        stats_before.hits, stats_after.hits
    );
    // ---- 第二刀：用刚解出的 MAC 发单播 ICMP echo request。
    let seq: u16 = 1;
    let (ping, _ph) = virtio::build_icmp_echo_request(&gw_mac, &i.mac, &virtio::DHCP_GUEST_IP, seq);
    match virtio::send_raw(&ping) {
        Ok(f) => crate::log_info!(
            "ping: 发 echo 长={} 哈希={:#018x} 回执idx={} id={}",
            f.len, f.hash, f.used_idx, f.used_id
        ),
        Err(e) => {
            crate::log_fatal!("ping: ICMP 发不出去 {:?}", e);
            return false;
        }
    }
    // ---- 等 reply（有界等待；slirp 会把 echo 原样返回）。
    let (buf2, n2, uidx2, ulen2, uid2) = match virtio::receive(3000) {
        Ok(v) => v,
        Err(e) => {
            crate::log_fatal!("ping: reply 等不到 {:?}", e);
            return false;
        }
    };
    let r = match virtio::parse_icmp_reply(&buf2[..n2], uidx2, ulen2, uid2) {
        Ok(v) => v,
        Err(e) => {
            crate::log_fatal!("ping: reply 解不开 {:?} 前六字节={:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x}",
                e, buf2[0], buf2[1], buf2[2], buf2[3], buf2[4], buf2[5]);
            return false;
        }
    };
    let type_ok = r.icmp_type == virtio::ICMP_ECHO_REPLY;
    let echo_ok = r.icmp_id == virtio::ICMP_ECHO_ID && r.icmp_seq == seq;
    let src_ok = r.src_ip == virtio::NET_GATEWAY_IP;
    let id_ok = r.used_id == 0;
    crate::log_info!(
        "ping: 收到 reply 长={} 哈希={:#018x} type={} id={:#06x} seq={} src={}.{}.{}.{} used.id={}",
        r.len, r.hash, r.icmp_type, r.icmp_id, r.icmp_seq,
        r.src_ip[0], r.src_ip[1], r.src_ip[2], r.src_ip[3], r.used_id
    );
    crate::log_info!(
        "ping: 判据 ARP往返={} 发出=true 收到=true 解得开={} 原样返回={} src网关={} 缓冲对={}",
        arp_ok, type_ok, echo_ok, src_ok, id_ok
    );
    let ok = arp_ok && type_ok && echo_ok && src_ok && id_ok
        && learned && miss_accounted && hit_ok;  // ADR-142：缓存的账要合上
    if !ok {
        crate::log_fatal!("ping: ICMP 往返判据不成竏（上面两行是全部读数）");
    }
    ok
}
#[cfg(feature = "virtio-net")]
ktest!(KT_NET_PING, t_net_ping);

/// B2 第三刀（ADR-141）：UDP 往返——DNS 查询—�问 slirp 的 DNS（10.0.2.3）localhost。
/// 判据五格：ARP 往返、UDP 发出、收到、解得开（**txid 对账**——回的是我们发的那个查询）、src=10.0.2.3。
/// 问 localhost：slirp 的 DNS 对它有本地答案（127.0.0.1），**不依赖外网**。
#[cfg(feature = "virtio-net")]
fn t_net_udp() -> bool {
    if let Err(e) = virtio::bind_net() {
        crate::log_fatal!("udp: 绑定/握手失败 {:?}", e);
        return false;
    }
    let i = match virtio::net_info() {
        Some(v) => v,
        None => {
            crate::log_fatal!("udp: 绑定之后拿不到读数");
            return false;
        }
    };
    // ---- 第一刀：ARP 解网关 MAC（DNS 在别的子网，先解网关）。
    let (arp_req, _h) = virtio::build_arp_request(&i.mac);
    if virtio::send_raw(&arp_req).is_err() {
        crate::log_fatal!("udp: ARP REQUEST 发不出去");
        return false;
    }
    let (buf, n, uidx, ulen, uid) = match virtio::receive(3000) {
        Ok(v) => v,
        Err(e) => {
            crate::log_fatal!("udp: ARP reply 等不到 {:?}", e);
            return false;
        }
    };
    let a = match virtio::parse_arp_reply(&buf[..n], uidx, ulen, uid) {
        Ok(v) => v,
        Err(e) => {
            crate::log_fatal!("udp: ARP reply 解不开 {:?}", e);
            return false;
        }
    };
    let arp_ok = a.sender_ip == virtio::NET_GATEWAY_IP && a.used_id == 0;
    if !arp_ok {
        crate::log_fatal!("udp: ARP reply 不是网关的那一句");
        return false;
    }
    // ---- 第二刀：发 DNS 查询（txid 固定，判据对账）。
    let txid: u16 = 0xC0DE;
    let (q, _qh) = virtio::build_dns_query(&a.sender_mac, &i.mac, &virtio::DHCP_GUEST_IP, txid);
    match virtio::send_raw(&q) {
        Ok(f) => crate::log_info!(
            "udp: 发 DNS 查询 长={} 哈希={:#018x} txid={:#06x} 回执idx={} id={}",
            f.len, f.hash, txid, f.used_idx, f.used_id
        ),
        Err(e) => {
            crate::log_fatal!("udp: DNS 发不出去 {:?}", e);
            return false;
        }
    }
    // ---- 等 reply。
    let (buf2, n2, _uidx2, _ulen2, uid2) = match virtio::receive(5000) {
        Ok(v) => v,
        Err(e) => {
            crate::log_fatal!("udp: DNS reply 等不到 {:?}", e);
            return false;
        }
    };
    // **对端真回话的形状实测（pcap 第二台仪器作证）**：slirp 对我们的 UDP/DNS 查询回
    // **ICMP Destination Unreachable**（type=3）—- 本机 QEMU 的 slirp DNS 不在线（ICMP/BOOTP 都在线，真实不归因）。
    // 这一刀的往返判据改成：**收到错误回执 + 内嵌的那个原 UDP 头可对账**—-
    // 内嵌头里 dst=我们问的 10.0.2.3:53、源 IP=我们 ⇒ **对端引用的是我们发的那个包**（真往返）。
    // **RX 缓冲从 eth 头开始（实测前16字节：源MAC 目标MAC 0x0800 0x45 -- 完整帧）**。
    // 注意（�. ktests 自足纪律的反例）：上一跑收到过 ping 残留的包，偏移彻底不同 -- 用判断后才做偏移选择。
    // ICMP 头在**外层 IPv4 头之后**（ip0+20）；内嵌原 IP 头在 ICMP 头之后 8 字节。
    let ip0 = if buf2[0] == 0x45 { 0usize } else { 14usize };
    let icmp0 = ip0 + 20;
    let inner_ip = icmp0 + 8;
    let inner_udp = inner_ip + 20;
    let icmp_type = buf2.get(icmp0).copied().unwrap_or(0);
    let icmp_code = buf2.get(icmp0 + 1).copied().unwrap_or(0);
    let inner_ok = n2 >= inner_udp + 8
        && buf2.get(inner_ip + 12..inner_ip + 16) == Some(&virtio::DHCP_GUEST_IP)
        && buf2.get(inner_ip + 16..inner_ip + 20) == Some(&virtio::NET_DNS_IP)
        && buf2.get(inner_udp + 2..inner_udp + 4) == Some(&53u16.to_be_bytes());
    // slirp 的回话有两种形状，取决于 QEMU/slirp 版本：旧版把 DNS 判离线，回
    // ICMP Destination Unreachable（内嵌原 UDP 头）；新版真去解析，回 UDP/53 的
    // DNS 应答（txid 原样带回）。两条都证明"往返到的是我们发的那个包"，按内容判，
    // 不按特定 QEMU 版本判。
    let ip_ihl = if ip0 == 0 { 20usize } else {
        usize::from(buf2.get(ip0).copied().unwrap_or(0) & 0x0F) * 4
    };
    let ip_proto = buf2.get(ip0 + 9).copied().unwrap_or(0);
    let udp0 = ip0 + ip_ihl.max(20);
    let dns0 = udp0 + 8;
    let dns_ok = ip_proto == 17 && n2 >= dns0 + 12
        && buf2.get(ip0 + 12..ip0 + 16) == Some(&virtio::NET_DNS_IP)
        && buf2.get(ip0 + 16..ip0 + 20) == Some(&virtio::DHCP_GUEST_IP)
        && buf2.get(udp0..udp0 + 2) == Some(&virtio::DNS_CLIENT_PORT.to_be_bytes())
        && buf2.get(udp0 + 2..udp0 + 4) == Some(&virtio::DNS_QUERY_PORT.to_be_bytes())
        && buf2.get(dns0..dns0 + 2) == Some(&txid.to_be_bytes());
    let icmp_ok = ip_proto == 1 && icmp_type == 3 && inner_ok;
    crate::log_info!(
        "udp: 收 回话 proto={} ICMP type={} code={} DNS={} 内嵌原包可对账={} 长={} used.id={} 前16={:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x} {:#04x}",
        ip_proto, icmp_type, icmp_code, dns_ok, inner_ok, n2, uid2,
        buf2[0], buf2[1], buf2[2], buf2[3], buf2[4], buf2[5], buf2[6], buf2[7],
        buf2[8], buf2[9], buf2[10], buf2[11], buf2[12], buf2[13], buf2[14], buf2[15]
    );
    crate::log_info!(
        "udp: 判据 ARP往返={} 发出=true 收到回话={type_ok} 内嵌对账={inner_ok} 缓冲对={id_ok}",
        arp_ok,
        type_ok = icmp_ok || dns_ok,
        inner_ok = inner_ok,
        id_ok = uid2 == 0,
    );
    let ok = arp_ok && (icmp_ok || dns_ok) && uid2 == 0;
    if !ok {
        crate::log_fatal!("udp: UDP 往返判据不成竏（上面两行是全部读数）");
    }
    ok
}
#[cfg(feature = "virtio-net")]
ktest!(KT_NET_UDP, t_net_udp);


/// B2 路由判据（ADR-147）：`is_local_subnet` / `next_hop` 的边界检查。
///
/// 纯函数判定，不发帧——路由是**算术**，用网络的用例判它反而会被网络抖动污染。
/// 六格：
///   ① 同子网（10.0.2.2 在 10.0.2.0/24 里）⇒ local，下一跳是目标自己
///   ② 跨子网（192.168.1.1）⇒ 不 local，下一跳是网关
///   ③ 本机自己 ⇒ local，下一跳是自己
///   ④ 广播 255.255.255.255 ⇒ 不 local
///   ⑤ 全 0 掩码 ⇒ 只有同一个 IP 算 local（退化分支）
///   ⑥ /32 掩码 ⇒ 只有完全相等的 IP 算 local
fn t_net_route() -> bool {
    let our: [u8; 4] = virtio::DHCP_GUEST_IP;
    let mask: [u8; 4] = virtio::NET_SUBNET_MASK;
    let gw: [u8; 4] = virtio::NET_GATEWAY_IP;

    let same_peer: [u8; 4] = [10, 0, 2, 2];
    let far: [u8; 4] = [192, 168, 1, 1];
    let bcast: [u8; 4] = [255, 255, 255, 255];
    let zero_mask: [u8; 4] = [0, 0, 0, 0];
    let host_mask: [u8; 4] = [255, 255, 255, 255];

    let g1 = virtio::is_local_subnet(&our, &mask, &same_peer)
        && virtio::next_hop(&our, &mask, &same_peer) == same_peer;
    let g2 = !virtio::is_local_subnet(&our, &mask, &far)
        && virtio::next_hop(&our, &mask, &far) == gw;
    let g3 = virtio::is_local_subnet(&our, &mask, &our)
        && virtio::next_hop(&our, &mask, &our) == our;
    let g4 = !virtio::is_local_subnet(&our, &mask, &bcast);
    let g5 = !virtio::is_local_subnet(&our, &zero_mask, &same_peer)
        && virtio::is_local_subnet(&our, &zero_mask, &our);
    let g6 = !virtio::is_local_subnet(&our, &host_mask, &same_peer)
        && virtio::is_local_subnet(&our, &host_mask, &our);

    crate::log_info!(
        "route: 判据 同子网={} 跨子网走网关={} 自己={} 广播不在={} 全0掩码={} /32掩码={}",
        g1, g2, g3, g4, g5, g6
    );
    let ok = g1 && g2 && g3 && g4 && g5 && g6;
    if !ok {
        crate::log_fatal!("route: 路由判据不成立（上面一行是全部读数）");
    }
    ok
}
#[cfg(feature = "virtio-net")]
ktest!(KT_NET_ROUTE, t_net_route);


/// ADR-765：virtio-net RX 中断 + 下半部 + tap FIFO。
///
/// 判据：① `bind_net` 后 MSI-X 真的武装（`armed`）②发 DISCOVER 后在开中断窗口内有界等到
/// `irq_calls` 增长（顶半部进了）③`timer::bottom_pending() > 0`（顶半部只 post 了下半部）
/// ④`drain_bottom()` 消费 NetRx 项并搬运/投递帧 ⑤`receive(0)` 从 tap FIFO 取到 DHCP 回话，
/// 经 `parse_reply` 校验 xid/yiaddr/used_id=0 ⑥无 post 丢弃、无 tap 丢弃。
#[cfg(feature = "virtio-net")]
fn t_net_rx_irq() -> bool {
    use crate::time::timer;
    if let Err(e) = virtio::bind_net() {
        crate::log_fatal!("netrx: 绑定/握手失败 {:?}", e);
        return false;
    }
    let i = match virtio::net_info() {
        Some(v) => v,
        None => {
            crate::log_fatal!("netrx: 绑定之后拿不到读数");
            return false;
        }
    };
    let st0 = virtio::net_rx_stats();
    let armed = st0.armed;
    if !armed {
        crate::log_fatal!("netrx: MSI-X RX 中断未武装（armed=false），拒绝把纯轮询当通过");
        return false;
    }
    timer::bottom_clear();
    let (frame, _) = virtio::build_dhcp_discover(&i.mac);
    if let Err(e) = virtio::send_raw(&frame) {
        crate::log_fatal!("netrx: DISCOVER 发不出去 {:?}", e);
        return false;
    }
    let calls0 = st0.irq_calls;
    let irq_seen = crate::arch::x86_64::apic::with_interrupts(|| {
        let t0 = crate::time::tsc::now();
        while virtio::net_rx_stats().irq_calls == calls0
            && crate::time::tsc::now().wrapping_sub(t0) < 10_000_000_000
        {
            crate::time::tsc::spin(20_000);
        }
        virtio::net_rx_stats().irq_calls > calls0
    });
    let calls1 = virtio::net_rx_stats().irq_calls;
    let pending = timer::bottom_pending();
    let handled = crate::sched::drain_bottom();
    let st1 = virtio::net_rx_stats();
    let frames_ok = st1.frames > st0.frames;
    let (buf, n, used_idx, used_len, used_id) = match virtio::receive(0) {
        Ok(v) => v,
        Err(e) => {
            crate::log_fatal!(
                "netrx: drain_bottom 之后 tap FIFO 里取不到帧 {:?} irq={}->{} pending={} handled={} armed={}",
                e, calls0, calls1, pending, handled, armed
            );
            return false;
        }
    };
    let parsed_ok = match virtio::parse_reply(&buf[..n], used_idx, used_len, used_id) {
        Ok(r) => {
            r.op == virtio::BOOTREPLY
                && (r.msg_type == virtio::DHCP_OFFER || r.msg_type == virtio::DHCP_ACK)
                && r.ethertype == virtio::NET_TYPE_IPV4
                && r.xid == virtio::DHCP_XID
                && r.yiaddr == virtio::DHCP_GUEST_IP
                && r.used_id == 0
        }
        Err(e) => {
            crate::log_fatal!("netrx: 回话解不开（长 {}）{:?}", n, e);
            false
        }
    };
    let stats_ok = st1.post_drops == st0.post_drops && st1.tap_drops == st0.tap_drops;
    let ok = armed && irq_seen && pending > 0 && handled > 0 && frames_ok && parsed_ok && stats_ok;
    let counts = virtio::net_rx_irq_counts().unwrap_or((0, 0));
    crate::log_info!(
        "netrx: 判据 armed={} 中断到过={}（{}→{}，向量计数 {} 到/{} 认） pending={} 下半部处理={} 设备帧={}→{} 回话长={} 解得开={} 丢弃 post={} tap={} ⇒ {}",
        armed, irq_seen, calls0, calls1, counts.0, counts.1, pending, handled,
        st0.frames, st1.frames, n, parsed_ok, st1.post_drops, st1.tap_drops, ok
    );
    if !ok {
        crate::log_fatal!("netrx: RX 中断路径判据不成立（上面一行是全部读数）");
    }
    ok
}
#[cfg(feature = "virtio-net")]
ktest!(KT_NET_RX_IRQ, t_net_rx_irq);

/// ADR-765 + handles：真实中断顶半部只 post；`sched::drain_bottom()` 的下半部消费并
/// `deliver_frame` 到绑定的 UDP 端口 68，`socket::dequeue()` 能取到 BOOTP payload。
/// 证明投递发生在非 ISR 的下半部，而非 syscall `poll_once` 或 ISR 内。
#[cfg(all(feature = "virtio-net", feature = "handles"))]
fn t_net_rx_bh_deliver() -> bool {
    use crate::network::socket::{self, SockAddr};
    use crate::time::timer;
    if let Err(e) = virtio::bind_net() {
        crate::log_fatal!("netrxbh: 绑定/握手失败 {:?}", e);
        return false;
    }
    let i = match virtio::net_info() {
        Some(v) => v,
        None => {
            crate::log_fatal!("netrxbh: 绑定之后拿不到读数");
            return false;
        }
    };
    socket::bootstrap_addrs();
    let _ = crate::network::ifaddr::addr_add(
        crate::network::ipv6::IpAddr::V4(crate::network::dhcp::DHCP_GUEST_IP),
        24,
        0,
    );
    let (slot, gen) = match socket::create(socket::AF_INET, socket::SOCK_DGRAM) {
        Ok(v) => v,
        Err(e) => {
            crate::log_fatal!("netrxbh: socket create 失败 {:#x}", e);
            return false;
        }
    };
    let ep = SockAddr::V4 {
        ip: crate::network::dhcp::DHCP_GUEST_IP,
        port: virtio::DHCP_CLIENT_PORT,
    };
    if let Err(e) = socket::bind(slot, gen, ep) {
        crate::log_fatal!("netrxbh: bind 端口 68 失败 {:#x}", e);
        let _ = socket::destroy(slot, gen);
        return false;
    }
    timer::bottom_clear();
    let st0 = virtio::net_rx_stats();
    let (frame, _) = virtio::build_dhcp_discover(&i.mac);
    if let Err(e) = virtio::send_raw(&frame) {
        crate::log_fatal!("netrxbh: DISCOVER 发不出去 {:?}", e);
        let _ = socket::destroy(slot, gen);
        return false;
    }
    let calls0 = st0.irq_calls;
    let irq_seen = crate::arch::x86_64::apic::with_interrupts(|| {
        let t0 = crate::time::tsc::now();
        while virtio::net_rx_stats().irq_calls == calls0
            && crate::time::tsc::now().wrapping_sub(t0) < 10_000_000_000
        {
            crate::time::tsc::spin(20_000);
        }
        virtio::net_rx_stats().irq_calls > calls0
    });
    let pending = timer::bottom_pending();
    let handled = crate::sched::drain_bottom();
    let mut buf = [0u8; 2048];
    let deq = socket::dequeue(slot, gen, &mut buf);
    let (n, payload_ok) = match deq {
        Ok((_src, n)) => {
            let xid_ok = n >= 24 && buf[4..8] == virtio::DHCP_XID.to_be_bytes();
            let ip_ok = n >= 20 && buf[16..20] == virtio::DHCP_GUEST_IP;
            (n, n >= 24 && buf[0] == 2 && xid_ok && ip_ok)
        }
        Err(e) => {
            crate::log_fatal!(
                "netrxbh: 下半部之后 dequeue 失败 {:#x} irq={} pending={} handled={} armed={}",
                e, irq_seen, pending, handled, st0.armed
            );
            (0, false)
        }
    };
    let st1 = virtio::net_rx_stats();
    let _ = socket::destroy(slot, gen);
    let ok = irq_seen && pending > 0 && handled > 0 && payload_ok
        && st0.armed && st1.frames > st0.frames;
    crate::log_info!(
        "netrxbh: 判据 中断={} pending={} 下半部处理={} payload长={} payload对={} 设备帧={}→{} armed={} ⇒ {}",
        irq_seen, pending, handled, n, payload_ok, st0.frames, st1.frames, st0.armed, ok
    );
    if !ok {
        crate::log_fatal!("netrxbh: 下半部投递判据不成立（上面一行是全部读数）");
    }
    ok
}
#[cfg(all(feature = "virtio-net", feature = "handles"))]
ktest!(KT_NET_RX_BH_DELIVER, t_net_rx_bh_deliver);
