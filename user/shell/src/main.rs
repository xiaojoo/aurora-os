//! S5c：第一个**交互式**用户程序——串口 shell。
//!
//! 与 hello/probe 的三条约定相同（ADR-025 / §10.2 / elf.rs）：
//! 1. 入口走 `int 0x80`，所以**不**声明 `rcx`/`r11` 被破坏（那是 SYSCALL 的硬件行为）。
//! 2. 号在 `rax`，参数 `rdi/rsi/rdx`，返回 `rax`，负数是 `-ErrorCode`。
//! 3. 段地址与对齐由 `link.ld` 保证，不靠"我记得链接脚本怎么排的"。
//!
//! **控制台句柄从哪来**：`process_start` 的第④步 `set_thread_arg(gidx, si_va)`
//! 把 StartupInfo 那一页在**子 AS 里的 VA** 作为首参交进来（`user.rs` 的注释明写
//! "首参 = 那一页在子 AS 里的 VA"）。所以 `_start` 的第一个参数就是它。
//! 内核按 `role == ROLE_LOG(5)` 把控制台句柄转移给我们（`main.rs` 的 S5b 段），
//! 我们**只认角色号**，不认"第几条"——顺序不是契约，角色才是。
//!
//! **命令只用真实存在的 syscall**：help/echo/ping/abi/exit。
//! `ps`/`mem`/`reboot` 需要新号，本片**不做**，也不假装做了。
//!
//! A3：命令分发重构为"解析器 + 注册表"——`parser.rs` 负责切词，
//! `registry.rs` 持有全部命令与 unknown 输出；本文件只剩读行循环。
//! A2 接线：串口底座（int 0x80 入口 / con_read/con_write / SI 页解析）迁到
//! `aurora-user-runtime`，本 crate 不再持有任何 syscall 底座 unsafe。
//! 五个命令与 unknown 提示的串口输出保持**逐字节不变**（回归安全线）。

#![no_std]
#![no_main]

use aurora_user_runtime as rt;

mod env;
mod parser;
mod redir;
mod registry;

// A2 接线：调用号（SYS_*）与 StartupInfo 布局（SI_*）随 syscall 底座一起迁到
// `aurora-user-runtime`——本文件不再直接打 int 0x80，也不再解析 SI 页。
// shell 侧保留的 unsafe 只剩：panic/收尾的自跳转与对 `rt::find_console`（unsafe fn）
// 的那一处调用，见 unsafe-census.md 的 user/shell 节。

/// 所有提示串拼成一个静态 blob。**为什么不用字符串字面量**：镜像基址在 4 GiB 之上，
/// `relocation-model=static` 下字面量地址会退化成 `R_X86_64_32S` 绝对重定位，链接期 out of range
/// （hello/probe 的模块头都记过这个坑，本轮实测又撞一次）。改成 RIP 相对 lea 取基址 + 常量偏移。
/// S6u：横幅的前导 `\x0a` 去掉了——那是当年为了跟上面的内核日志隔开留的，
/// ADR-096 之后画面正文只有会话输出，前面什么都没有，那一格就成了纯粹的空行。
static MSGS: [u8; 2382] = *b"dmesg: usage\x0admesg: err=\x0admesg: tail\x0acommands: help | echo <text> | ping | abi | ps | free | top | kill | exit\x0aAurora OS 6.1.0-aurora (tty1)\x0aaurora@os:~$ \x0aline too long, discarded\x0aunknown command:  (try help)\x0aping=abi_info=bye\x0a\x08 \x08^C\x0arun:  exit= (timeout) error=usage: run <path>\x0a-PID GEN THR ST PAGES\x0aps: no job handle\x0alivedead ps: error=free: procs= threads= pages=#\x0atop: usage\x0aframe kill: usage\x0akilled=dmesg: usage\x0admesg: err=dmesg: tail\x0alspci: usage\x0auptime: sleep <ms>\x0aping <ip>\x0afrom \x20\x0ap\x2e\x0a: seq=\x0atimeout\x0aip: usage\x0alink addr mtu=state=up\x0adown\x0amac gw dns \x3als: cat: d f  entries bytes= fnv=pwd: cd:  not a directoryusage: cd <path>usage: cat <path> | cd | pwdneigh neigh: empty\x0aip: usage\x0a\x0aroute default via  mask=/lsdev usage\x0aclass 0x count=devctl status\x0adevctl usage\x0apciblknetdisplaybridgeotheruid= gid= caps=whoami: id: usage: whoami\x0ano creddenied: part: entries= used= usable= lba=type=0xpart: no disk\x0aclear: no fb\x0aclear: done\x0apipe: empty segment\x0apipe: input truncated\x0agrep: usage <pattern>\x0agrep: no input\x0awc: usage\x0a lines= words= bytes=\x0astat: usage <path>\x0astat: kind= size= fnv=head: usage [-n N] <path>\x0atail: usage [-n N] <path>\x0afile: usage <path>\x0afile: ELF\x0afile: empty\x0afile: text\x0afile: binary\x0ausage: uname\x0aaurora usage: arch\x0ax86_64 usage: meminfo\x0a total= free= used= page=nslookup: usage <name>\x0anslookup: name= ip= ancount= rcode=nslookup: no answer\x0awrite: usage <path> <text>\x0awrite: ok bytes=write: err=write: read-only vol\x0aexport: usage: export NAME=VALUE\x0aexport: bad name\x0aexport: name too long\x0aexport: value too long\x0aexport: table full\x0aunset: usage: unset NAME\x0amounts: usage\x0amounts: none\x0amount: / fat ro\x0amount: /w fat rw ready\x0aunavailable\x0amounts: count=lease dhcp ip=lease static ip=lease none ip= server= lease=s age=s left=s lease=unknown age= gw= dns=nslookup: bad name\nnslookup: no route\ncommands: help echo ping ip ifconfig ipconfig nslookup ls ll cd pwd cat stat file head tail grep write clear mounts lsdev devctl lspci part dmesg ps free top kill run abi uname arch meminfo whoami id uptime sleep export unset exit\nip: link addr route neigh leaseusage: ifconfig | ipconfig\ncommands: help echo ping ip ifconfig ipconfig nslookup ls ll cd pwd cat stat\ncommands: file head tail grep write clear mounts lsdev devctl lspci part dmesg\ncommands: ps free top kill run abi uname arch meminfo whoami id uptime sleep\ncommands: export unset exit\nip: link addr route neigh lease";
/// ADR-795: Linux 风格 CLI 输出新增文案。独立 blob，既有 MSGS 偏移一字不动。
static MSGS2: [u8; 1648] = *b"Usage: <command> [args]\x0aCommands:\x0a  abi       arch      cat       cd        clear     devctl    dmesg\x0a  echo      exit      export    file      free      grep      head\x0a  help      id        ifconfig  ip        ipconfig  kill      ll\x0a  ls        lsdev     meminfo   mounts    nslookup  part      ping\x0a  ps        pwd       run       sleep     stat      tail      top\x0a  uname     unset     uptime    whoami    write\x0aabi:   : No such file or directory\x0a: Not a directory\x0a: Permission denied\x0a: Input/output error\x0a: error   File:   Size:   Type:   FNV-1a64: regular filedirectoryroot directoryunknownfile: : ELF\x0a: empty\x0a: ASCII text\x0a: data\x0a  PID  GEN  THR  STAT  PAGES\x0atop - frame               total        used        free\x0aMem:MemTotal:MemFree:MemUsed:PageSize: kB\x0a B\x0aAuroraOS uid= gid= caps=Server:         Address:        #53\x0a\x0aNon-authoritative answer:\x0aName:   Address: Answers: Rcode:   PING  () 16(44) bytes of data.\x0a16 bytes from : icmp_seq= ttl= time= ms\x0aRequest timeout for icmp_seq 1\x0a?1: eth0: <> mtu  state UPDOWN    link/ether     inet  brd  scope global eth0\x0a    gateway     dns default via  dev eth0\x0a dev eth0 proto kernel scope link src  dev eth0 lladdr eth0: flags=<UP>  mtu eth0: flags=<DOWN>  mtu         inet   netmask   broadcast         ether         gateway   dns type: ip: gateway: dns: server: lease: unknown age:  left: skill: () - No such process\x0aOperation not permitted\x0aerror .: -wrote  bytes to write: : Read-only file system\x0a: error Disk: entries= used= usable=  Start        End  Type\x0aCLASS  TYPE      COUNT\x0aCLASS  COUNT\x0aTotal: none on / type fat (ro)\x0anone on /w type fat (rw)\x0amounts: /w: not mounted\x0aup  sec\x0adhcpstaticnone";
const M_MOUNTS_USAGE: (usize, usize) = (1570, 14);
const M_MOUNTS_NONE: (usize, usize) = (1584, 13);
const M_MOUNT_W_PFX: (usize, usize) = (1613, 17);
const M_MOUNT_READY: (usize, usize) = (1630, 6);
const M_MOUNT_UNAVAIL: (usize, usize) = (1636, 12);
const M_MOUNTS_COUNT: (usize, usize) = (1648, 14);
// ip lease（ADR-791）：只读租约诊断.
const M_LEASE_DHCP_IP: (usize, usize) = (1662, 14);
const M_LEASE_STATIC_IP: (usize, usize) = (1676, 16);
const M_LEASE_NONE_IP: (usize, usize) = (1692, 14);
const M_LEASE_SERVER: (usize, usize) = (1706, 8);
const M_LEASE_LEASE: (usize, usize) = (1714, 7);
const M_LEASE_AGE: (usize, usize) = (1721, 6);
const M_LEASE_LEFT: (usize, usize) = (1727, 7);
const M_LEASE_S: (usize, usize) = (1734, 1);
const M_LEASE_UNKNOWN: (usize, usize) = (1735, 19);
const M_LEASE_GW: (usize, usize) = (1754, 4);
const M_LEASE_DNS: (usize, usize) = (1758, 5);
const M_NS_BADNAME: (usize, usize) = (1763, 19);
const M_NS_NOROUTE: (usize, usize) = (1782, 19);
const M_IF_USAGE: (usize, usize) = (2063, 27);

const M_HELP: (usize, usize) = (2090, 76);
const M_BANNER: (usize, usize) = (111, 30);
const M_PROMPT: (usize, usize) = (141, 13);
const M_NL: (usize, usize) = (110, 1);
const M_TOOLONG: (usize, usize) = (155, 25);
const M_UNKNOWN: (usize, usize) = (180, 17);
const M_TRYHELP: (usize, usize) = (197, 12);
const M_PING: (usize, usize) = (209, 5);
const M_ABI: (usize, usize) = (214, 9);
const M_BYE: (usize, usize) = (223, 4);
const M_BS: (usize, usize) = (227, 3);
const M_INT: (usize, usize) = (230, 3);
const M_RUN_PREFIX: (usize, usize) = (233, 5);
const M_RUN_EXIT: (usize, usize) = (238, 6);
const M_RUN_TIMEOUT: (usize, usize) = (244, 10);
const M_RUN_ERR: (usize, usize) = (254, 7);
const M_RUN_USAGE: (usize, usize) = (261, 18);
const M_MINUS: (usize, usize) = (279, 1);
const M_PS_HDR: (usize, usize) = (280, 21);
const M_PS_NOJOB: (usize, usize) = (301, 18);
const M_LIVE: (usize, usize) = (319, 4);
const M_DEAD: (usize, usize) = (323, 4);
const M_SP: (usize, usize) = (327, 1);
const M_PS_ERR: (usize, usize) = (328, 10);
const M_FREE_PFX: (usize, usize) = (338, 12);
const M_FREE_THR: (usize, usize) = (350, 9);
const M_FREE_PAGES: (usize, usize) = (359, 7);
// `top`（ADR-133）：表头与 ps 同列名，另加"快照序号"前缀行与 usage。
const M_TOP_USAGE: (usize, usize) = (368, 11);
const M_TOP_FRAME: (usize, usize) = (379, 6);
// `kill`（ADR-134）：usage 与成功后的收掉线程数。
const M_KILL_USAGE: (usize, usize) = (385, 12);
const M_KILLED: (usize, usize) = (397, 7);
// `lspci`（ADR-136）：usage。
const M_LSPCI_USAGE: (usize, usize) = (440, 13);
// `uptime`（ADR-137）：参数被拒时的提示；成功路径打数字（put_u64）+ 换行。
const M_UPTIME_USAGE: (usize, usize) = (453, 8);
// `sleep`（ADR-137 续）：usage。
const M_SLEEP_USAGE: (usize, usize) = (461, 11);
// `ping`（ADR-143）：usage。
const M_PING_USAGE: (usize, usize) = (472, 10);
// `ping` 的输出件：来自/点/序号/超时。
const M_PING_FROM: (usize, usize) = (482, 5);
const M_PING_DOT: (usize, usize) = (490, 1);  // "." 单字节（带\n 的那个是坑位）
const M_PING_SEQ: (usize, usize) = (492, 6);
const M_PING_TIMEOUT: (usize, usize) = (499, 7);
// `ip link` / `ip addr`（ADR-144）：子命令与显示件。
const M_IP_USAGE: (usize, usize) = (507, 10);
const M_IP_LINK: (usize, usize) = (517, 5);
const M_IP_ADDR: (usize, usize) = (522, 5);
const M_IP_MTU: (usize, usize) = (527, 4);
const M_IP_STATE: (usize, usize) = (531, 6);
const M_IP_UP: (usize, usize) = (537, 3);
const M_IP_DOWN: (usize, usize) = (540, 5);
const M_IP_MAC: (usize, usize) = (545, 4);
const M_IP_GW: (usize, usize) = (549, 3);
const M_IP_DNS: (usize, usize) = (552, 4);
const M_COLON: (usize, usize) = (556, 1);
// `ip neigh`（ADR-145）：子命令 + 空表提示。
const M_NEIGH: (usize, usize) = (659, 6);
const M_NEIGH_EMPTY: (usize, usize) = (665, 13);
// `ip route`（ADR-147）：一行默认路由。
const M_ROUTE_NL: (usize, usize) = (688, 1);
// ADR-148：掩码前缀显示件（" mask=/"）。
const M_ROUTE_MASK_EQ: (usize, usize) = (707, 6);
const M_ROUTE_SLASH: (usize, usize) = (713, 1);
const M_ROUTE_DEFAULT: (usize, usize) = (689, 18);
const M_IP_USAGE2: (usize, usize) = (678, 10);
// `dmesg`（ADR-135）：usage 与读取失败前缀。
const M_LS: (usize, usize) = (557, 4);
const M_CAT: (usize, usize) = (561, 5);
const M_D: (usize, usize) = (566, 2);
const M_F: (usize, usize) = (568, 2);
const M_ENTRIES: (usize, usize) = (570, 8);
const M_BYTES: (usize, usize) = (578, 7);
const M_FNV: (usize, usize) = (585, 5);
const M_PWD: (usize, usize) = (590, 5);
const M_CD: (usize, usize) = (595, 4);
const M_NOTDIR: (usize, usize) = (599, 16);
const M_CD_USAGE: (usize, usize) = (615, 16);
const M_CAT_USAGE: (usize, usize) = (631, 17);
const M_HELP2: (usize, usize) = (2166, 216);
const M_DMESG_USAGE: (usize, usize) = (0, 13);
// lsdev / devctl（ADR-149）：设备类只读视图。
const M_LSDEV_USAGE: (usize, usize) = (714, 12);
// whoami / id（ADR-150）：凭据显示件。
const M_CRED_UID: (usize, usize) = (795, 4);
const M_CRED_GID: (usize, usize) = (799, 5);
const M_CRED_CAPS: (usize, usize) = (804, 6);
const M_WHOAMI_PFX: (usize, usize) = (810, 8);
const M_ID_PFX: (usize, usize) = (818, 4);
const M_WHOAMI_USAGE: (usize, usize) = (822, 14);
const M_CRED_NONE: (usize, usize) = (836, 7);
// 授权拒绝（ADR-151）。
const M_DENIED: (usize, usize) = (843, 8);
// `part`（ADR-152）：分区只读查询。
const M_PART_ENTRIES: (usize, usize) = (851, 14);
const M_PART_USED: (usize, usize) = (865, 6);
const M_PART_USABLE: (usize, usize) = (871, 8);
const M_PART_LBA: (usize, usize) = (879, 5);
const M_PART_TYPE: (usize, usize) = (884, 7);
const M_PART_NODISK: (usize, usize) = (891, 14);
// `clear`（ADR-153，D3）：清屏。
const M_CLEAR_NOFB: (usize, usize) = (905, 13);
const M_CLEAR_DONE: (usize, usize) = (918, 12);
// 管道（ADR-155）。
const M_PIPE_EMPTY: (usize, usize) = (930, 20);
const M_PIPE_TRUNC: (usize, usize) = (950, 22);
// grep / wc（ADR-155：管道的两个真实消费者）。
const M_GREP_USAGE: (usize, usize) = (972, 22);
const M_GREP_NOIN: (usize, usize) = (994, 15);
const M_WC_USAGE: (usize, usize) = (1009, 10);
const M_WC_LINES: (usize, usize) = (1019, 7);
const M_WC_WORDS: (usize, usize) = (1026, 7);
const M_WC_BYTES: (usize, usize) = (1033, 7);
// stat / head / tail / file（ADR-156：§10.2 的四个只读命令）。
const M_STAT_USAGE: (usize, usize) = (1041, 19);
const M_STAT_KIND: (usize, usize) = (1060, 11);
const M_STAT_SIZE: (usize, usize) = (1071, 6);
const M_STAT_FNV: (usize, usize) = (1077, 5);
const M_HEAD_USAGE: (usize, usize) = (1082, 26);
const M_TAIL_USAGE: (usize, usize) = (1108, 26);
const M_FILE_USAGE: (usize, usize) = (1134, 19);
const M_FILE_ELF: (usize, usize) = (1153, 10);
const M_FILE_EMPTY: (usize, usize) = (1163, 12);
const M_FILE_TEXT: (usize, usize) = (1175, 11);
const M_FILE_BIN: (usize, usize) = (1186, 13);
// uname / arch / meminfo（ADR-157，§10.3 的三条）。
const M_UNAME_USAGE: (usize, usize) = (1199, 13);
const M_UNAME_OUT: (usize, usize) = (1212, 6);
const M_ARCH_USAGE: (usize, usize) = (1218, 13);
const M_ARCH_OUT: (usize, usize) = (1231, 6);
const M_MEM_USAGE: (usize, usize) = (1237, 16);
const M_MEM_TOTAL: (usize, usize) = (1253, 7);
const M_MEM_FREE: (usize, usize) = (1260, 6);
const M_MEM_USED: (usize, usize) = (1266, 6);
const M_MEM_PAGE: (usize, usize) = (1272, 6);
// nslookup（ADR-158，§10.4 的第三条）。
const M_NS_USAGE: (usize, usize) = (1278, 23);
const M_NS_NAME: (usize, usize) = (1301, 15);
const M_NS_IP: (usize, usize) = (1316, 4);
const M_NS_AN: (usize, usize) = (1320, 9);
const M_NS_RC: (usize, usize) = (1329, 7);
const M_NS_NOANS: (usize, usize) = (1336, 20);
// write（ADR-160：23 号的用户态出口，只覆盖已有区间）。
const M_WR_USAGE: (usize, usize) = (1356, 27);
const M_WR_OK: (usize, usize) = (1383, 16);
const M_WR_ERR: (usize, usize) = (1399, 11);
const M_WR_RO: (usize, usize) = (1410, 21);
// S-B 环境变量（本片）：export / unset 的用法与四类失败。**四类失败各占一条串**——
// 合并成一条"export failed"之后，"名字太长"与"表满"在串口上就分不出来，
// 而判据要按原因对账（env.rs 的 EnvError 也是同一个理由分成四个变体）。
const M_EXPORT_USAGE: (usize, usize) = (1431, 33);
const M_EXPORT_BADNAME: (usize, usize) = (1464, 17);
const M_EXPORT_NAME_LONG: (usize, usize) = (1481, 22);
const M_EXPORT_VAL_LONG: (usize, usize) = (1503, 23);
const M_EXPORT_FULL: (usize, usize) = (1526, 19);
const M_UNSET_USAGE: (usize, usize) = (1545, 25);
const M_CLASS_PREFIX: (usize, usize) = (726, 8);
const M_COUNT: (usize, usize) = (734, 7);
const M_DEVCTL_STATUS: (usize, usize) = (741, 13);
const M_DEVCTL_USAGE: (usize, usize) = (755, 13);
const M_CLASS_PCI: (usize, usize) = (768, 3);
const M_CLASS_BLK: (usize, usize) = (771, 3);
const M_CLASS_NET: (usize, usize) = (774, 3);
const M_CLASS_DISPLAY: (usize, usize) = (777, 7);
const M_CLASS_BRIDGE: (usize, usize) = (784, 6);
const M_CLASS_OTHER: (usize, usize) = (790, 5);
const M_DMESG_ERR: (usize, usize) = (13, 11);
const M_DMESG_HDR: (usize, usize) = (25, 12);
/// blob 的真实基址（RIP 相对 lea，不产生 32 位绝对重定位）。
// ADR-795 MSGS2 常量（偏移相对 MSGS2）。
const M2_HELP: (usize, usize) = (0, 415);
const M2_ABI: (usize, usize) = (415, 5);
const M2_SP2: (usize, usize) = (420, 2);
const M2_ERR_NOPE: (usize, usize) = (422, 28);
const M2_ERR_NOTDIR: (usize, usize) = (450, 18);
const M2_ERR_DENIED: (usize, usize) = (468, 20);
const M2_ERR_EIO: (usize, usize) = (488, 21);
const M2_ERR_ERR: (usize, usize) = (509, 8);
const M2_STAT_FILE: (usize, usize) = (517, 8);
const M2_STAT_SIZE: (usize, usize) = (525, 8);
const M2_STAT_TYPE: (usize, usize) = (533, 8);
const M2_STAT_FNV: (usize, usize) = (541, 12);
const M2_T_REG: (usize, usize) = (553, 12);
const M2_T_DIR: (usize, usize) = (565, 9);
const M2_T_ROOT: (usize, usize) = (574, 14);
const M2_T_UNKNOWN: (usize, usize) = (588, 7);
const M2_FILE_PFX: (usize, usize) = (595, 6);
const M2_FILE_ELF: (usize, usize) = (601, 6);
const M2_FILE_EMPTY: (usize, usize) = (607, 8);
const M2_FILE_TEXT: (usize, usize) = (615, 13);
const M2_FILE_BINARY: (usize, usize) = (628, 7);
const M2_PS_HDR: (usize, usize) = (635, 29);
const M2_TOP_FRAME: (usize, usize) = (664, 12);
const M2_FREE_HDR: (usize, usize) = (676, 44);
const M2_FREE_MEM: (usize, usize) = (720, 4);
const M2_MEM_TOTAL: (usize, usize) = (724, 9);
const M2_MEM_FREE: (usize, usize) = (733, 8);
const M2_MEM_USED: (usize, usize) = (741, 8);
const M2_MEM_PAGE: (usize, usize) = (749, 9);
const M2_KB: (usize, usize) = (758, 4);
const M2_BYTES: (usize, usize) = (762, 3);
const M2_UNAME_PFX: (usize, usize) = (765, 9);
const M2_ID_UID: (usize, usize) = (774, 4);
const M2_ID_GID: (usize, usize) = (778, 5);
const M2_ID_CAPS: (usize, usize) = (783, 6);
const M2_NS_SERVER: (usize, usize) = (789, 16);
const M2_NS_ADDR: (usize, usize) = (805, 16);
const M2_NS_PORT: (usize, usize) = (821, 5);
const M2_NS_ANSWER: (usize, usize) = (826, 26);
const M2_NS_NAME: (usize, usize) = (852, 8);
const M2_NS_ADDR2: (usize, usize) = (860, 9);
const M2_NS_ANS: (usize, usize) = (869, 9);
const M2_NS_RC: (usize, usize) = (878, 9);
const M2_PING_HDR: (usize, usize) = (887, 5);
const M2_PING_LP: (usize, usize) = (892, 2);
const M2_PING_HDR2: (usize, usize) = (894, 24);
const M2_PING_FROM: (usize, usize) = (918, 14);
const M2_PING_SEQ: (usize, usize) = (932, 11);
const M2_PING_TTL: (usize, usize) = (943, 5);
const M2_PING_TIME: (usize, usize) = (948, 6);
const M2_PING_MS: (usize, usize) = (954, 4);
const M2_PING_TIMEOUT: (usize, usize) = (958, 31);
const M2_PING_Q: (usize, usize) = (989, 1);
const M2_IP_IF: (usize, usize) = (990, 10);
const M2_IP_IF_MID: (usize, usize) = (1000, 6);
const M2_IP_STATE: (usize, usize) = (1006, 7);
const M2_IP_UP: (usize, usize) = (1013, 2);
const M2_IP_DOWN: (usize, usize) = (1015, 4);
const M2_IP_ETHER: (usize, usize) = (1019, 15);
const M2_IP_INET: (usize, usize) = (1034, 9);
const M2_IP_BRD: (usize, usize) = (1043, 5);
const M2_IP_SCOPE: (usize, usize) = (1048, 19);
const M2_IP_GW: (usize, usize) = (1067, 12);
const M2_IP_DNS: (usize, usize) = (1079, 8);
const M2_IP_ROUTE_DEF: (usize, usize) = (1087, 12);
const M2_IP_ROUTE_DEV: (usize, usize) = (1099, 10);
const M2_IP_ROUTE_NET: (usize, usize) = (1109, 38);
const M2_IP_NEIGH_DEV: (usize, usize) = (1147, 17);
const M2_IF_FLAGS_UP: (usize, usize) = (1164, 22);
const M2_IF_FLAGS_DOWN: (usize, usize) = (1186, 24);
const M2_IF_INET: (usize, usize) = (1210, 13);
const M2_IF_NETMASK: (usize, usize) = (1223, 10);
const M2_IF_BCAST: (usize, usize) = (1233, 12);
const M2_IF_ETHER: (usize, usize) = (1245, 14);
const M2_IF_GW: (usize, usize) = (1259, 16);
const M2_IF_DNS: (usize, usize) = (1275, 6);
const M2_LEASE_TYPE: (usize, usize) = (1281, 6);
const M2_LEASE_K_DHCP: (usize, usize) = (1634, 4);
const M2_LEASE_K_STATIC: (usize, usize) = (1638, 6);
const M2_LEASE_K_NONE: (usize, usize) = (1644, 4);
const M2_LEASE_IP: (usize, usize) = (1287, 4);
const M2_LEASE_GW: (usize, usize) = (1291, 9);
const M2_LEASE_DNS: (usize, usize) = (1300, 5);
const M2_LEASE_SERVER: (usize, usize) = (1305, 8);
const M2_LEASE_LEASE: (usize, usize) = (1313, 7);
const M2_LEASE_UNKNOWN: (usize, usize) = (1320, 7);
const M2_LEASE_AGE: (usize, usize) = (1327, 6);
const M2_LEASE_LEFT: (usize, usize) = (1333, 7);
const M2_LEASE_S: (usize, usize) = (1340, 1);
const M2_KILL_PFX: (usize, usize) = (1341, 7);
const M2_KILL_MID: (usize, usize) = (1348, 4);
const M2_KILL_NOPROC: (usize, usize) = (1352, 16);
const M2_KILL_PERM: (usize, usize) = (1368, 24);
const M2_KILL_ERR: (usize, usize) = (1392, 6);
const M2_DOT: (usize, usize) = (1398, 1);
const M2_COLON_SP: (usize, usize) = (1399, 2);
const M2_DASH: (usize, usize) = (1401, 1);
const M2_WRITE_OK_PFX: (usize, usize) = (1402, 6);
const M2_WRITE_OK_MID: (usize, usize) = (1408, 10);
const M2_WRITE_ERR_PFX: (usize, usize) = (1418, 7);
const M2_WRITE_RO: (usize, usize) = (1425, 24);
const M2_WRITE_ERR_MID: (usize, usize) = (1449, 8);
const M2_PART_HEAD: (usize, usize) = (1457, 14);
const M2_PART_USED: (usize, usize) = (1471, 6);
const M2_PART_USABLE: (usize, usize) = (1477, 8);
const M2_PART_COLS: (usize, usize) = (1485, 25);
const M2_LSDEV_HDR: (usize, usize) = (1510, 23);
const M2_DEVCTL_HDR: (usize, usize) = (1533, 13);
const M2_DEVCTL_TOTAL: (usize, usize) = (1546, 7);
const M2_MOUNT_ROOT: (usize, usize) = (1553, 24);
const M2_MOUNT_W: (usize, usize) = (1577, 25);
const M2_MOUNT_W_ERR: (usize, usize) = (1602, 24);
const M2_UP_PFX: (usize, usize) = (1626, 3);
const M2_UP_SUF: (usize, usize) = (1629, 5);

fn msgs_base() -> u64 {
    let b: u64;
    // SAFETY: lea 只算地址不访存、不动栈；RIP 相对 => 无绝对重定位。
    unsafe {
        core::arch::asm!("lea {}, [rip + {sym}]", out(reg) b, sym = sym MSGS,
                         options(nomem, nostack, preserves_flags));
    }
    b
}

/// 按 (偏移,长度) 取一条消息。
fn msg(m: (usize, usize)) -> &'static [u8] {
    // SAFETY: 基址来自 msgs_base()（本程序 .rodata 里的 MSGS），m 是上面那组常量，
    // 偏移+长度都落在 blob 内；只读、生命周期是整个程序。
    unsafe { core::slice::from_raw_parts((msgs_base() + m.0 as u64) as *const u8, m.1) }
}

fn msgs2_base() -> u64 {
    let b: u64;
    // SAFETY: lea 只算地址不访存、不动栈；RIP 相对 => 无绝对重定位。
    unsafe {
        core::arch::asm!("lea {}, [rip + {sym}]", out(reg) b, sym = sym MSGS2,
                         options(nomem, nostack, preserves_flags));
    }
    b
}

/// ADR-795：按 (偏移,长度) 取 MSGS2 里的一条文案。
fn msg2(m: (usize, usize)) -> &'static [u8] {
    // SAFETY: 基址来自 msgs2_base()（本程序 .rodata 里的 MSGS2），m 是 M2_* 常量，
    // 偏移+长度都落在 blob 内；只读、生命周期是整个程序。
    unsafe { core::slice::from_raw_parts((msgs2_base() + m.0 as u64) as *const u8, m.1) }
}

/// ADR-794：交互提示符。根目录保持既有 `aurora@os:~$ `（回归锚点不变），
/// 子目录按 Linux shell 习惯显示真实 cwd（如 `aurora@os:/w$ `）。
/// 前缀与 `$ ` 直接切既有 M_PROMPT 字节，不新增字符串常量（避免 4 GiB 基址下的 32S 重定位）。
#[inline(never)]
fn write_prompt(h: u64, st: &ShellState) {
    let full = msg(M_PROMPT);
    let cwd = st.cwd.get(..st.cwd_len).unwrap_or(&[]);
    if cwd.len() == 1 && cwd.first().copied() == Some(b'/') {
        con_write(h, full);
        return;
    }
    con_write(h, full.get(..10).unwrap_or(&[]));
    con_write(h, cwd);
    con_write(h, full.get(11..13).unwrap_or(&[]));
}

/// 一行命令的上限。超了就丢弃整行并提示——不静默截断成另一条命令。
const LINE_MAX: usize = 128;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    // 用户态没有停机权，也不能用 hlt/cli（ring3 下都是 #GP，hello 的注释里记过实测）。
    loop {
        unsafe { core::arch::asm!("2: jmp 2b", options(nomem, nostack, noreturn)) };
    }
}

/// 去掉首尾的空格/Tab（脚本模式下 `;` 两侧常带空格）。
fn trim_ascii(mut b: &[u8]) -> &[u8] {
    while let Some((&c, rest)) = b.split_first() {
        if c == b' ' || c == b'\t' {
            b = rest;
        } else {
            break;
        }
    }
    while let Some((&c, rest)) = b.split_last() {
        if c == b' ' || c == b'\t' {
            b = rest;
        } else {
            break;
        }
    }
    b
}

/// 往控制台写一段字节。
/// A2 接线：本体迁到 `rt::console_write`。旧版返回 syscall rax，但**全仓没有调用方
/// 读它**（逐处核对过）——签名顺势改 `()`，错误也和旧版一样不上抛（旧版忽略 rax，
/// 交互程序对写失败没有可恢复动作；`let _` 是显式声明"与旧版同口径地忽略"，不是吞错）。
fn con_write(h: u64, s: &[u8]) {
    // ADR-155：管道左段的输出先落进 sink 缓冲，右段再从缓冲读。
    // **在这里拦一层**而不是改 216 个调用点：`con_write` 是唯一输出入口，
    // 一处拦截就让全部命令自动支持管道。
    if let Some(n) = sink_write(s) {
        let _ = n;
        return;
    }
    // 单次 `SYS_CONSOLE_WRITE` 的长度上限是 `rt::CONSOLE_MAX`（256）；超过会被
    // safe 层直接拒成 TOOLONG。帮助页等长输出必须按上限分块写，不能整段丢。
    let mut off = 0usize;
    while off < s.len() {
        let end = match off.checked_add(rt::CONSOLE_MAX) {
            Some(v) if v < s.len() => v,
            _ => s.len(),
        };
        let chunk = match s.get(off..end) {
            Some(c) => c,
            None => return,
        };
        match rt::console_write(h, chunk) {
            Ok(0) => return,
            Ok(n) => off = off.saturating_add(n),
            Err(_) => return,
        }
    }
}

/// 执行一段命令行（可能是管道）。返回 false = 收到退出请求。
///
/// **交互模式与脚本模式（argv）共用这一个函数**：之前两条路径各写一份，
/// 管道只在交互路径里生效，argv 档静默把 `|` 当成参数（实测 `ls | grep NOTES`
/// 打 `ls: /|`）。共用一份就不会再分叉。
fn run_segments(console: u64, si_va: u64, raw: &[u8], st: &mut ShellState) -> bool {
    let (segs, nseg) = parser::split_pipe(raw);
    if nseg <= 1 {
        return run_one_redirected(console, si_va, raw, st);
    }
    if external_segments(&segs, nseg) {
        return run_external_pipeline(console, si_va, &segs, nseg, st);
    }
    let mut carry: &[u8] = &[];
    let mut trunc = false;
    let mut i = 0usize;
    let mut quit = false;
    while i < nseg {
        let last = i + 1 == nseg;
        let seg = segs.get(i).copied().unwrap_or(&[]);
        if last {
            // 最后一段允许 `> f` / `>> f`；`<` 只允许首段（见下）。
            registry::set_stdin(if i == 0 { &[] } else { carry });
            if !run_one_redirected_with_stdin(console, si_va, seg, st, i != 0) {
                quit = true;
            }
            i += 1;
            continue;
        }
        let mut cbuf = [0u8; LINE_MAX];
        let sp = redir::strip(seg, &mut cbuf);
        if sp.n != 0 || sp.err.is_some() {
            // 非末段带重定向：`a > f | b` 在 POSIX 里合法，但本 shell 的管道是顺序缓冲，
            // 此处明确拒绝而不是静默忽略（不假装成功）。
            redir_err(console, RM_PIPE);
            break;
        }
        let parsed = parser::parse(seg);
        if parsed.cmd.is_empty() {
            con_write(console, msg(M_PIPE_EMPTY));
            break;
        }
        registry::set_stdin(if i == 0 { &[] } else { carry });
        sink_begin();
        let _ = registry::dispatch(console, si_va, &parsed, st);
        let (buf, tr) = sink_take();
        carry = buf;
        trunc = trunc || tr;
        i += 1;
    }
    registry::set_stdin(&[]);
    if trunc {
        con_write(console, msg(M_PIPE_TRUNC));
    }
    !quit
}

#[inline(never)]
fn external_segments(segs: &[&[u8]; parser::PIPE_MAX], nseg: usize) -> bool {
    let mut i = 0usize;
    while i < nseg {
        let Some(seg) = segs.get(i) else { return false };
        let parsed = parser::parse(seg);
        if parsed.err.is_some() || !matches!(parsed.cmd.first(), Some(b'/')) { return false; }
        i += 1;
    }
    true
}

fn close_pipeline_pipes(pipes: &[[u32; 2]; parser::PIPE_MAX - 1], n: usize) {
    let mut i = 0usize;
    while i < n {
        if let Some(p) = pipes.get(i) {
            let _ = rt::fd_close(p[0]);
            let _ = rt::fd_close(p[1]);
        }
        i += 1;
    }
}

fn abort_external_pipeline(
    console: u64,
    procs: &[u64; parser::PIPE_MAX],
    started: usize,
    pipes: &[[u32; 2]; parser::PIPE_MAX - 1],
    npipes: usize,
    error: rt::RTError,
) -> bool {
    close_pipeline_pipes(pipes, npipes);
    let mut i = 0usize;
    while i < started {
        if let Some(&p) = procs.get(i) {
            if p != 0 {
                let _ = rt::process_kill(p);
                let _ = rt::exec::wait_and_reap(p, 1_000);
            }
        }
        i += 1;
    }
    con_write(console, msg(M_RUN_ERR));
    registry::put_i64(console, error.0);
    con_write(console, msg(M_NL));
    true
}

#[inline(never)]
/// 外部命令的真实内核管道；父进程只创建/转移 fd，不搬运管道字节。
fn run_external_pipeline(
    console: u64,
    si_va: u64,
    segs: &[&[u8]; parser::PIPE_MAX],
    nseg: usize,
    _st: &mut ShellState,
) -> bool {
    // SAFETY: si_va 是内核校验并映射的 StartupInfo 页。
    let Some(job) = (unsafe { rt::handle_of_role(si_va, rt::ROLE_JOB) }) else {
        con_write(console, msg(M_RUN_ERR));
        registry::put_i64(console, rt::RTError::DENIED.0);
        con_write(console, msg(M_NL));
        return true;
    };
    let mut pipes = [[0u32; 2]; parser::PIPE_MAX - 1];
    let mut raw = [[0u64; 2]; parser::PIPE_MAX - 1];
    let mut procs = [0u64; parser::PIPE_MAX];
    let mut npipes = 0usize;
    while npipes + 1 < nseg {
        let fds = match rt::pipe2(0) {
            Ok(v) => v,
            Err(e) => return abort_external_pipeline(console, &procs, 0, &pipes, npipes, e),
        };
        if let Some(slot) = pipes.get_mut(npipes) { *slot = fds; }
        npipes += 1;
        let mut end = 0usize;
        while end < 2 {
            let fd = if end == 0 { fds[0] } else { fds[1] };
            match rt::fd_lookup(fd) {
                Ok(h) => { if let Some(slot) = raw.get_mut(npipes - 1).and_then(|p| p.get_mut(end)) { *slot = h; } }
                Err(e) => return abort_external_pipeline(console, &procs, 0, &pipes, npipes, e),
            }
            end += 1;
        }
    }
    let full = rt::RIGHT_READ | rt::RIGHT_WRITE | rt::RIGHT_DUP | rt::RIGHT_TRANSFER;
    let mut started = 0usize;
    let mut i = 0usize;
    while i < nseg {
        let Some(seg) = segs.get(i) else {
            return abort_external_pipeline(console, &procs, started, &pipes, npipes, rt::RTError::INVALID);
        };
        let mut cbuf = [0u8; LINE_MAX];
        let sp = redir::strip(seg, &mut cbuf);
        if sp.err.is_some() || sp.n != 0 {
            return abort_external_pipeline(console, &procs, started, &pipes, npipes, rt::RTError::INVALID);
        }
        let cmd = match cbuf.get(..sp.cmd_len) { Some(v) => v, None => {
            return abort_external_pipeline(console, &procs, started, &pipes, npipes, rt::RTError::INVALID);
        } };
        let parsed = parser::parse(cmd);
        if parsed.err.is_some() || parsed.cmd.is_empty() {
            return abort_external_pipeline(console, &procs, started, &pipes, npipes, rt::RTError::INVALID);
        }
        let mut argv = [&[] as &[u8]; parser::ARG_MAX + 1];
        let busybox = parsed.cmd == b"/BBOX.ELF";
        let argc;
        if busybox {
            let Some(applet) = parsed.args.get(0) else {
                return abort_external_pipeline(console, &procs, started, &pipes, npipes, rt::RTError::INVALID);
            };
            if let Some(slot) = argv.get_mut(0) { *slot = applet; }
            let mut a = 1usize;
            while a < parsed.args.count() {
                if let (Some(slot), Some(arg)) = (argv.get_mut(a), parsed.args.get(a)) { *slot = arg; }
                a += 1;
            }
            argc = parsed.args.count();
        } else {
            if let Some(slot) = argv.get_mut(0) { *slot = parsed.cmd; }
            let mut a = 0usize;
            while a < parsed.args.count() {
                if let (Some(slot), Some(arg)) = (argv.get_mut(a + 1), parsed.args.get(a)) { *slot = arg; }
                a += 1;
            }
            argc = parsed.args.count() + 1;
        }
        let stdin = if i == 0 { console } else { raw.get(i - 1).and_then(|p| p.get(0)).copied().unwrap_or(0) };
        let stdout = if i + 1 == nseg { console } else { raw.get(i).and_then(|p| p.get(1)).copied().unwrap_or(0) };
        let stdin_rights = if i == 0 { full } else { rt::RIGHT_READ | rt::RIGHT_DUP | rt::RIGHT_TRANSFER };
        let stdout_rights = if i + 1 == nseg { full } else { rt::RIGHT_WRITE | rt::RIGHT_DUP | rt::RIGHT_TRANSFER };
        let handles = [
            rt::exec::SpawnHandle { role: rt::ROLE_STDIN, handle: stdin, rights: stdin_rights },
            rt::exec::SpawnHandle { role: rt::ROLE_STDOUT, handle: stdout, rights: stdout_rights },
            rt::exec::SpawnHandle { role: rt::ROLE_STDERR, handle: console, rights: full },
        ];
        let attr = rt::exec::SpawnAttr {
            argv: match argv.get(..argc) { Some(v) => v, None => &[] },
            handles: &handles,
            stack_pages: 4,
        };
        let loaded = match rt::exec::load(parsed.cmd) {
            Ok(v) => v,
            Err(e) => return abort_external_pipeline(console, &procs, started, &pipes, npipes, e),
        };
        match rt::exec::spawn(loaded, job, &attr) {
            Ok(p) => {
                if let Some(slot) = procs.get_mut(i) { *slot = p; }
                started += 1;
            }
            Err(e) => return abort_external_pipeline(console, &procs, started, &pipes, npipes, e),
        }
        i += 1;
    }
    close_pipeline_pipes(&pipes, npipes);
    let mut last_code = 0u32;
    i = 0;
    while i < started {
        let Some(&p) = procs.get(i) else { break };
        match rt::exec::wait_and_reap(p, 5_000) {
            Ok(Some(code)) => last_code = code,
            _ => {
                last_code = 124;
                let _ = rt::process_kill(p);
                let _ = rt::exec::wait_and_reap(p, 1_000);
            }
        }
        i += 1;
    }
    if last_code != 0 {
        con_write(console, msg(M_RUN_EXIT));
        put_u64(console, u64::from(last_code));
    }
    true
}

// ---------------------------------------------------------------- S3 补完：`>` `>>` `<` 执行
//
// 词法层（`redir.rs`）早已就绪，但此前 `run_segments` 从不调用它，三种重定向在产品里都是死的。
// 这里把它接上，**复用既有 sink 缓冲**捕获命令输出，命令结束后一次性落盘：
//   `>`  → `rt::overwrite_file`（非原子，R9 待裁决，见 runtime 注释）
//   `>>` → `rt::append_file`
//   `<`  → `rt::read_file_into` 读进 STDIN_BUF，经 `registry::set_stdin` 交给命令
// 输出超过 SINK_CAP(4096) 时 sink 会置截断标志——重定向到文件时**拒绝落盘并报错**，
// 绝不把被截断的内容当完整结果写进去。

/// `<` 输入缓冲（与 SINK_CAP 同量级）。
const IN_CAP: usize = 4096;
static mut IN_BUF: [u8; IN_CAP] = [0; IN_CAP];

/// RIP 相对取 IN_BUF 基址（理由同 `sink_base`：避免 32 位绝对重定位）。
#[inline]
fn in_base() -> *mut u8 {
    let p: *mut u8;
    // SAFETY: lea 只算地址；IN_BUF 是 'static 定长数组。
    unsafe {
        core::arch::asm!("lea {0}, [rip + {1}]", out(reg) p, sym IN_BUF,
                         options(nostack, preserves_flags));
    }
    p
}

/// 重定向错误提示：独立 blob + RIP 相对 lea 取址（与 `MSGS` 同一纪律，避免 `R_X86_64_32S`）。
/// **不并入 MSGS**：并入要重排全部偏移常量。码：0 空目标 1 引号未闭合 2 条数过多 3 非末段带重定向
/// 4 写入失败 5 输出被截断拒绝落盘 6 读入失败 7 `<` 与管道输入冲突。
static RMSGS: [u8; 228] = *b"redirect: empty target\x0aredirect: unterminated quote\x0aredirect: too many\x0aredirect: not allowed before pipe\x0aredirect: write failed\x0aredirect: output truncated, not written\x0aredirect: read failed\x0aredirect: input only on first segment\x0a";
const RM_EMPTY: (usize, usize) = (0, 23);
const RM_QUOTE: (usize, usize) = (23, 29);
const RM_MANY: (usize, usize) = (52, 19);
const RM_PIPE: (usize, usize) = (71, 34);
const RM_WRITE: (usize, usize) = (105, 23);
const RM_TRUNC: (usize, usize) = (128, 40);
const RM_READ: (usize, usize) = (168, 22);
const RM_INPUT: (usize, usize) = (190, 38);

#[inline(never)]
fn redir_err(console: u64, m: (usize, usize)) {
    let (off, len) = m;
    let b: u64;
    // SAFETY: lea 只算地址不访存；RMSGS 是本程序 .rodata 里的 'static 数组。
    unsafe {
        core::arch::asm!("lea {}, [rip + {sym}]", out(reg) b, sym = sym RMSGS,
                         options(nomem, nostack, preserves_flags));
    }
    // SAFETY: (off,len) 取自上面 RM，均落在 RMSGS 内；只读、'static。
    let m = unsafe { core::slice::from_raw_parts((b + off as u64) as *const u8, len) };
    let _ = rt::console_write(console, m);
}

/// 单段（无管道）执行，带重定向。
fn run_one_redirected(console: u64, si_va: u64, seg: &[u8], st: &mut ShellState) -> bool {
    run_one_redirected_with_stdin(console, si_va, seg, st, false)
}

/// `piped_in`：本段 stdin 已由管道设置，此时再出现 `<` 视为冲突。
fn run_one_redirected_with_stdin(console: u64, si_va: u64, seg: &[u8], st: &mut ShellState, piped_in: bool) -> bool {
    let mut cbuf = [0u8; LINE_MAX];
    let sp = redir::strip(seg, &mut cbuf);
    if let Some(e) = sp.err {
        redir_err(console, match e {
            redir::RedirError::EmptyTarget => RM_EMPTY,
            redir::RedirError::UnterminatedQuote => RM_QUOTE,
            redir::RedirError::TooMany => RM_MANY,
        });
        return true;
    }
    let cmd = cbuf.get(..sp.cmd_len).unwrap_or(&[]);
    if sp.n == 0 {
        let parsed = parser::parse(cmd);
        return registry::dispatch(console, si_va, &parsed, st);
    }
    // 取最后一个 `<` 与最后一个 `>`/`>>`（与 POSIX 一致：后者覆盖前者）
    let mut in_t: Option<&[u8]> = None;
    let mut out_t: Option<(redir::Kind, &[u8])> = None;
    let mut k = 0usize;
    while k < sp.n {
        if let Some(r) = sp.redirs.get(k) {
            match r.kind {
                redir::Kind::In => in_t = Some(r.target),
                _ => out_t = Some((r.kind, r.target)),
            }
        }
        k += 1;
    }
    if in_t.is_some() && piped_in {
        redir_err(console, RM_INPUT);
        return true;
    }
    // 路径解析成绝对路径（与 cat/write 同一规则）
    let mut ibuf = [0u8; 160];
    let mut obuf = [0u8; 160];
    // `<`：读入 IN_BUF，交给命令当 stdin
    if let Some(t) = in_t {
        let Some(il) = registry::resolve_redir_path(st, t, &mut ibuf) else { redir_err(console, RM_READ); return true; };
        let ip = ibuf.get(..il).unwrap_or(&[]);
        // SAFETY: IN_BUF 单线程独占；`in_base` 是 RIP 相对取址；长度 IN_CAP 即数组长。
        let dst = unsafe { core::slice::from_raw_parts_mut(in_base(), IN_CAP) };
        match rt::read_file_into(ip, dst) {
            Ok(n) => {
                // SAFETY: 同上；n <= IN_CAP；'static 数组，下一次 `<` 前命令已结束。
                let data: &'static [u8] = unsafe { core::slice::from_raw_parts(in_base() as *const u8, n) };
                registry::set_stdin(data);
            }
            Err(_) => { redir_err(console, RM_READ); return true; }
        }
    }
    let parsed = parser::parse(cmd);
    let keep_going;
    match out_t {
        None => {
            keep_going = if parsed.cmd.is_empty() { true } else { registry::dispatch(console, si_va, &parsed, st) };
        }
        Some((kind, t)) => {
            let Some(ol) = registry::resolve_write_path(st, t, &mut obuf) else { redir_err(console, RM_WRITE); registry::set_stdin(&[]); return true; };
            let op = obuf.get(..ol).unwrap_or(&[]);
            sink_begin();
            keep_going = if parsed.cmd.is_empty() { true } else { registry::dispatch(console, si_va, &parsed, st) };
            let (data, trunc) = sink_take();
            if trunc {
                redir_err(console, RM_TRUNC);
            } else {
                let res = if kind == redir::Kind::Append { rt::append_file(op, data) } else { rt::overwrite_file(op, data) };
                if res.err.is_some() { redir_err(console, RM_WRITE); }
            }
        }
    }
    registry::set_stdin(&[]);
    keep_going
}

// ---------------------------------------------------------------- ADR-155 管道
//
// 设计：管道左段执行时把 `con_write` 的输出收进一个**定长内存缓冲**，
// 右段执行时从该缓冲取输入。**不建真管道对象、不开并发**——shell 是单线程，
// 两段顺序执行，所以"缓冲"就够。
//
// 容量 4 KiB：一条 `cat /NOTES` 的输出上限（NOTES 是 27 字节，但 `ls`/`dmesg`
// 会长）。超了**截断并记标志**，右段会看到"输入被截断"——不静默丢。

/// sink 缓冲容量。
const SINK_CAP: usize = 4096;

static mut SINK: [u8; SINK_CAP] = [0; SINK_CAP];
static mut SINK_LEN: usize = 0;
static mut SINK_ON: bool = false;
static mut SINK_TRUNC: bool = false;

/// 取 `SINK` 基址。**必须 RIP 相对 `lea`**：
///
/// `&SINK[..]` / `SINK.get_mut(i)` 这类写法会让编译器生成对 `shell::SINK`
/// 的**绝对地址**引用（`R_X86_64_32S`），而镜像基址在 4 GiB 之上 ⇒ 链接期
/// out of range（实测：`cat_each`/`dir_list` 的闭包实例化里各有几处，
/// 报错文本是 `references 'shell::SINK (.llvm.NNN)'`）。
/// 这与 ADR-154 记的 `MSGS` 是同一条纪律。
#[inline]
fn sink_base() -> *mut u8 {
    let p: *mut u8;
    // SAFETY: `lea` 只做地址计算，不读内存；`SINK` 是 'static 定长数组。
    unsafe {
        core::arch::asm!(
            "lea {0}, [rip + {1}]",
            out(reg) p,
            sym SINK,
            options(nostack, preserves_flags)
        );
    }
    p
}

/// 开启 sink（管道左段执行前调用）。
fn sink_begin() {
    // SAFETY: 单线程 shell；这三个静态量只在 `sink_begin`/`sink_write`/`sink_take`
    // 三处读写，都在同一个调用栈里顺序发生，没有并发。
    unsafe {
        SINK_LEN = 0;
        SINK_TRUNC = false;
        SINK_ON = true;
    }
}

/// 关闭 sink 并交出（切片, 是否截断）。
fn sink_take() -> (&'static [u8], bool) {
    // SAFETY: 同 `sink_begin`。返回 'static 切片：SINK 是 'static，且调用方在
    // 下一次 `sink_begin` 之前用完（右段执行期间不会再开 sink）。
    // 用裸指针构造切片，避免 `&SINK[..]` 的绝对地址引用。
    unsafe {
        SINK_ON = false;
        let base = sink_base() as *const u8;
        (core::slice::from_raw_parts(base, SINK_LEN), SINK_TRUNC)
    }
}

/// 若 sink 开着，把 `s` 收进缓冲并返回 `Some(写入字节数)`；否则 `None`。
fn sink_write(s: &[u8]) -> Option<usize> {
    // SAFETY: 同 `sink_begin`。
    unsafe {
        if !SINK_ON {
            return None;
        }
        let base = sink_base();
        let mut n = 0usize;
        while n < s.len() {
            if SINK_LEN >= SINK_CAP {
                SINK_TRUNC = true;
                break;
            }
            if let Some(src) = s.get(n) {
                core::ptr::write(base.add(SINK_LEN), *src);
                SINK_LEN += 1;
                n += 1;
            } else {
                break;
            }
        }
        Some(n)
    }
}

/// 从控制台读**一个**字节。返回 None 表示当前没有输入（21 号不阻塞）。
/// A2 接线：本体迁到 `rt::console_read`；判据与旧版逐字同义（成功且恰好 1 字节）。
/// 擦掉命令行上已有的 `n` 个字符（退格 + 空格 + 退格）。
///
/// **为什么要擦**：上/下箭头回填是「用新行替换旧行」。不擦的话新行会接在旧行后面，
/// 屏幕显示与内核里的 `line` 缓冲区不一致 —— 那正是 S-C 负样本的形状。
fn erase_line(h: u64, n: usize) {
    let mut i = 0usize;
    while i < n {
        con_write(h, msg(M_BS));
        i += 1;
    }
}

/// 把历史里的一条拷进 `line`，返回长度。`up=false` 时取 `down()`。
fn recall(
    hist: &mut aurora_shell_core::History,
    up: bool,
    line: &mut [u8; LINE_MAX],
) -> usize {
    let mut tmp = [0u8; LINE_MAX];
    let got = if up { hist.up(&mut tmp) } else { hist.down(&mut tmp) };
    let n = match got {
        Some(v) => v,
        None => return 0,
    };
    let mut i = 0usize;
    while i < n {
        if let (Some(dst), Some(&src)) = (line.get_mut(i), tmp.get(i)) {
            *dst = src;
        }
        i += 1;
    }
    n
}

fn con_read_byte(h: u64, slot: &mut u8) -> Option<u8> {
    match rt::console_read(h, core::slice::from_mut(slot)) {
        Ok(1) => Some(*slot),
        _ => None,
    }
}

/// Ctrl+C = **行内中断**（S6q）：丢弃已键入的内容、回显 `^C`、重新给提示符。
///
/// 口径写清楚：本内核还没有信号与前台进程组，命令也都是瞬间完成的，所以这里"中断"的是
/// **正在编辑的这一行**，不是某个进程（BACKLOG §261 记着）。
///
/// **为什么单独一个 `#[inline(never)]` 的函数**：把这个字节比较塞进 `_start` 里那串
/// 已有的字节比较（换行/退格/DEL），LLVM 会把整串降成 `switch` + 跳转表，而那张表落在
/// 4 GiB 之上的 `.rodata`——静态链接下取址是绝对重定位，链接器直接报
/// `R_X86_64_32S out of range`（本轮实测两次：加比较、加 xor 都一样）。把它关进一个
/// 只做一次比较的函数里，`_start` 里就只剩一次调用。
#[inline(never)]
fn ctrl_c(console: u64, b: u8, st: &ShellState) -> bool {
    if b != 0x03 {
        return false;
    }
    con_write(console, msg(M_INT));
    write_prompt(console, st);
    true
}

/// ADR-789：Ctrl+L（form feed 0x0C）清屏。发 0x0C 让终端（live 字符环）清画面，
/// 再重画提示符和当前输入行。独立 `#[inline(never)]` 防止 `_start` 出现跳转表
/// .rodata 绝对重定位（ADR-357 教训）。
#[inline(never)]
fn ctrl_l(console: u64, b: u8, line: &[u8], len: usize, st: &ShellState) -> bool {
    if !aurora_shell_core::is_ctrl_l(b) {
        return false;
    }
    let ff = [0x0Cu8];
    con_write(console, &ff);
    write_prompt(console, st);
    if let Some(s) = line.get(..len) {
        con_write(console, s);
    }
    true
}

/// 把一个小整数按十进制写出去（no_std 里没有格式化器可用，也不引依赖）。
fn put_u64(h: u64, mut v: u64) {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    if v == 0 {
        // 局部数组而不是 `&[b'0']`：后者是 const 提升，会在 .rodata 里落一个字节，
        // 取它的地址就是 32 位绝对重定位（本轮实测：链接器报的那个 .Lanon 段内容正是 b'0'）。
        let zero = [b'0'];
        con_write(h, &zero);
        return;
    }
    while v > 0 {
        i -= 1;
        // 用 get_mut 而不是索引：索引的边界检查在带调试断言的档里会生成 panic Location。
        if let Some(slot) = buf.get_mut(i) {
            *slot = b'0' + (v % 10) as u8;
        }
        v /= 10;
    }
    if let Some(tail) = buf.get(i..) {
        con_write(h, tail);
    }
}

// A2 接线：find_console（SI 页解析）整段迁到 `rt::find_console`——两边逐字同源
// （runtime 版注明了出处 main.rs 原实现），Si 页偏移常量也随之迁走。

/// 2026-11-18：shell 自己的**当前目录**（内核只认绝对路径，cwd 纯属 shell 状态）。
/// 初始 `/`；`cd` 校验目标真是目录后整串替换。单线程程序，一个实例在 `_start` 里。
pub struct ShellState {
    pub cwd: [u8; 128],
    pub cwd_len: usize,
    /// 上一条命令的退出码（`$?`）。0 = 成功，非 0 = 失败。
    ///
    /// **为什么不改 `dispatch` 的返回值**：那个 `bool` 是"要不要继续主循环"
    /// （`exit` 靠它返回 false 结束），与"命令成没成功"是两件事。混成一个字段
    /// 会让 `exit` 变成"失败"——实测过的坑不重踩。
    ///
    /// **为什么用 `Cell` 而不是改 `Ctx` 的 `&mut`**：`Ctx` 里 `st` 是
    /// `&'a mut ShellState`，而 `dispatch` 自己也要 `&mut` 传给 `cmd_cd`；
    /// 各处理函数在**已持有** `Ctx` 的前提下无法再借一次 `&mut c.st`。
    /// `Cell<u8>` 让 35 个处理函数都能写退出码，**一个函数签名都不用改**。
    /// 单线程程序，`Cell` 没有 Sync 要求，也不进 unsafe 白名单。
    pub last_status: core::cell::Cell<u8>,
    /// **上一条**命令的退出码，`$?` 读的就是它。
    ///
    /// 为什么必须分成两个字段（这是**实测**出来的，不是设计洁癖）：
    /// 第一版只有 `last_status`，在 `dispatch` 入口清 0、失败分支置 1。
    /// 结果 `cat /NOPE; echo s2=$?` 打出 `s2=0` —— 因为 `echo` 自己也要走 `dispatch`，
    /// 一进 dispatch 就把 `cat` 留下的 1 擦掉了。`$?` 于是永远是 0。
    /// 探针读数见 ADR-348（`run-21969`：s1=0 s2=0 s3=0 s4=0，五格里错两格）。
    ///
    /// 现在：`dispatch` 入口把 `last_status` 挪进 `prev_status` 再清 0；
    /// `$?` 读 `prev_status`。这正好是 POSIX 的"上一条命令的退出状态"语义。
    pub prev_status: core::cell::Cell<u8>,
}

impl ShellState {
    pub fn new() -> Self {
        let mut cwd = [0u8; 128];
        cwd[0] = b'/';
        ShellState {
            cwd,
            cwd_len: 1,
            last_status: core::cell::Cell::new(0),
            prev_status: core::cell::Cell::new(0),
        }
    }

    /// 记一条命令的成败。只接受 `u8`，超范围是调用方的事。
    pub fn set_status(&self, code: u8) {
        self.last_status.set(code);
    }

    /// 当前 `$?` —— **上一条**命令的退出码（不是正在跑的这一条）。
    pub fn status(&self) -> u8 {
        self.prev_status.get()
    }

    /// `dispatch` 入口调用：把上一条的状态存进 `prev_status`，再把 `last_status` 清 0。
    pub fn begin_command(&self) {
        self.prev_status.set(self.last_status.get());
        self.last_status.set(0);
    }
}
/// 入口。`rdi` = StartupInfo 那一页在子 AS 里的 VA（`process_start` 的 set_thread_arg）。
#[no_mangle]
pub extern "C" fn _start(si_va: u64) -> ! {
    // SAFETY: si_va 由内核校验并映射（user+只读）；`rt::find_console` 的 Safety 契约
    // 与旧 shell 版逐字相同（那一页在读取期间不被解映射）。
    // **ADR-369**：这里不用 `match` —— `_start` 里的 `match` 会被降成跳转表落在
    // 函数专属 `.rodata._start`，而 `.rodata` 在 4 GiB 之上 ⇒ `R_X86_64_32S` 撑爆
    // （ADR-357 教训③，本轮实测：`.rodata._start` 引用 4295097064）。用 `if` 链。
    let console = if let Some(h) = unsafe { rt::find_console(si_va) } {
        h
    } else {
        {
            // 没有控制台就什么都做不了。**不**静默自旋假装在跑：
            // 直接 exit(1)，让内核侧的收工读数能看出"shell 没拿到控制台"。
            // `rt::exit` 是 `-> !`：失败时 runtime 侧已带自旋兜底，不再手写第二份 asm。
            rt::exit(1);
        }
    };
    con_write(console, msg(M_BANNER));
    let mut st = ShellState::new();
    // A3（ADR-131）：SI 页的 **argv 区**若带了一条命令，就执行它一次然后退出
    // （`sh -c` 语义）。默认构建的内核不写 argv（0/0），所以交互行为**一字未变**；
    // 有 argv 时不打印提示符——脚本模式不该等输入。
    // SAFETY: si_va 契约同 `find_console`（内核 process_start 校验并映射、user+只读）。
    if let Some(argv) = unsafe { rt::args_at(si_va) } {
        let line = argv.split(|&b| b == 0).next().unwrap_or(&[]);
        // **`;` 分隔多条**：脚本模式（argv）与交互模式的差别只在这里——交互一次一行，
        // 脚本一行可以带几条。空段（`;;`、末尾 `;`）跳过，不产生输出。
        let mut any = false;
        for part in line.split(|&b| b == b';') {
            let cmd = trim_ascii(part);
            if cmd.is_empty() {
                continue;
            }
            any = true;
            con_write(console, cmd);
            con_write(console, msg(M_NL));
            // ADR-155：脚本模式（argv）同样支持管道——与交互模式**共用同一段逻辑**。
            // 之前这里直接 `parse` + `dispatch`，管道在 argv 档里静默失效
            // （实测 `ls | grep NOTES` 把 `|` 当成 `ls` 的参数）。
            //
            // 退出码：`run_segments` 内部已经写过 `last_status`（每条处理函数一行），
            // 这里**不再覆盖**——覆盖就等于把"上一段失败"擦成"这段成功"，`$?` 便永远读 0。
            let _ = run_segments(console, si_va, cmd, &mut st);
        }
        if any {
            rt::exit(0);
        }
    }
    let mut line = [0u8; LINE_MAX];
    let mut len = 0usize;
    let mut overflow = false;
    // ADR-369：历史游标 + 转义序列解析（纯逻辑在 `aurora-shell-core` 里，
    // 16 条判据在宿主上跑；这里只负责接到真实输入上）。
    let mut hist = aurora_shell_core::History::new();
    let mut esc = aurora_shell_core::EscParser::new();
    write_prompt(console, &st);
    loop {
        let mut b = 0u8;
        match con_read_byte(console, &mut b) {
            None => {
                // 没有输入就再问一次。**这是忙等，不是让出**：21 号不阻塞，而 syscall 表里
                // 没有 yield 号（新增号要裁决，本片不做）。占住的核靠时间片抢占轮转，
                // 所以别的任务仍跑得到；阻塞读/唤醒是 BACKLOG §235 记着的欠账。
                continue;
            }
            Some(c) => c,
        };
        // **ADR-369**：先过转义解析器。上/下箭头是三字节序列 `ESC [ A/B`，
        // 逐字节读必须跨调用记状态（解析器自己记）。
        match esc.feed(b) {
            aurora_shell_core::EscEvent::Pending => continue,
            aurora_shell_core::EscEvent::Discard => continue,
            aurora_shell_core::EscEvent::Up => {
                erase_line(console, len);
                len = recall(&mut hist, true, &mut line);
                if let Some(s) = line.get(..len) {
                    con_write(console, s);
                }
                continue;
            }
            aurora_shell_core::EscEvent::Down => {
                erase_line(console, len);
                len = recall(&mut hist, false, &mut line);
                if let Some(s) = line.get(..len) {
                    con_write(console, s);
                }
                continue;
            }
            aurora_shell_core::EscEvent::Literal => {}
        }
        if b == b'\n' || b == b'\r' {
            con_write(console, msg(M_NL));
            if overflow {
                con_write(console, msg(M_TOOLONG));
            } else {
                // ADR-155：切管道 → 逐段执行。单段走的就是原来的路径。
                let raw = line.get(..len).unwrap_or(&[]);
                // ADR-369：记历史（空行/重复由 `push` 自己挡）。
                if let Ok(text) = core::str::from_utf8(raw) {
                    let _ = hist.push(text);
                }
                if !run_segments(console, si_va, raw, &mut st) {
                    rt::exit(0);
                }
            }
            len = 0;
            overflow = false;
            write_prompt(console, &st);
            continue;
        }
        if ctrl_c(console, b, &st) {
            len = 0;
            overflow = false;
            continue;
        }
        if ctrl_l(console, b, &line, len, &st) {
            continue;
        }
        if b == 0x08 || b == 0x7f {
            if len > 0 {
                len -= 1;
                con_write(console, msg(M_BS));
            }
            continue;
        }
        if len < LINE_MAX {
            if let Some(slot) = line.get_mut(len) {
                *slot = b;
            }
            len += 1;
            // 回显
            let echo = [b];
            con_write(console, &echo);
        } else {
            overflow = true;
        }
    }
}
