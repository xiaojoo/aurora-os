//! M4：用户态闭环 —— 进得去、回得来、越界只杀这个任务。
//!
//! 两条入口：`int 0x80`（IDT 门，硬件按 `TSS.rsp0` 换内核栈并自动关 IF）与
//! `syscall`/`sysret` 快路径（不查 IDT、不换栈，第一条指令是 `swapgs`）。
//! 本文件还留着 M4-1 那页**手写机器码**镜像（测试脚手架），容器那条走真 ELF（`load`）。
//!
//! 决定这段代码形状的规则不在这里重复，在文档里：入口与 GS 窗口 ADR-025、
//! 生效位与架构偏移 ADR-026、结束与回收 ADR-027、地址分区与落脚页 ADR-028，
//! 手册 §10.1 / §10.2 / §10.3.1 / §10.7。

#[cfg(feature = "fault-thread-grant-fail")]
use core::sync::atomic::AtomicBool;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::{elf, mm};
use crate::mm::{ModuleId, PageFlags, VirtAddr};
#[cfg(feature = "handles")]
use crate::sync::{WaitError, WaitOutcome};

pub const MOD_USER: ModuleId = ModuleId(16);

/// 系统调用号（§10.2 的 ABI：号在 rax，参数 rdi/rsi/…，返回值 rax，负数是 -ErrorCode）
pub const SYS_PING: u64 = 1;
/// 读用户给的一个 `u64`（§10.3 `copy_from_user` 的最小心智模型：
/// 校验 → 持锁 → 开 SMAP 窗口 → 读 → 关窗口）。
/// **指向内核地址不是"越界"，是"坏参数"**：回 `-EFAULT`，任务继续跑。
/// 这条区分是整个 §10.3 的目的：内核如果因为用户传了个坏指针就杀掉用户，那是拒绝服务；
/// 如果因为传了个坏指针就自己去读了内核页，那是提权。两种都不许发生。
pub const SYS_PEEK: u64 = 4;
/// 把用户给的一段缓冲区读进内核暂存，返回它的 FNV-1a 校验和（§10.3 的跨页形状）。
/// 校验和而不是"拷贝成功与否"：用例要能证明**逐字节准确**，而只看返回值证不了这件事。
pub const SYS_PEEK_BUF: u64 = 5;
/// 内核把 `0xA5 ^ j` 这个模式写进用户给的缓冲区，返回写成的字节数。
/// 程序侧自己按同一个函数核对每一个字节 —— 跨页拷贝"只写满第一页"这种错法只有对面能抓到。
pub const SYS_POKE_BUF: u64 = 6;
/// 返回 ABI 版本与特性位（§10.6）。程序**必须先看到 bit0 才敢用 `syscall`**：
/// LSTAR 没装就打 `syscall` 会跳到 rip=0，那是 ring0 的取指故障 ——
/// 一个用户程序不该有能力把整机打死（§9.2）。
pub const SYS_ABI_INFO: u64 = 7;
/// P7（ADR-007 决定 5）：关闭一个句柄。`rdi`=句柄；成功 `0`。
pub const SYS_HANDLE_CLOSE: u64 = 8;
/// P7：`dup` 到新权限（只能收窄）。`rdi`=句柄、`rsi`=新权限；成功返回新句柄。
pub const SYS_HANDLE_DUP: u64 = 9;
/// P7：从游标继续读。`rdi`=句柄、`rsi`=用户缓冲、`rdx`=长度；成功返回字节数，`0`=EOF。
pub const SYS_FILE_READ: u64 = 10;
/// 12 `vmo_create(pages) -> handle`（ADR-074 / Q1 的号表）。页数 1..=MAX_VMO_PAGES，越界 -1。
pub const SYS_VMO_CREATE: u64 = 12;
/// 13 `vmo_write(h, offset, buf, len) -> n`。第四个参数走 **r10**（syscall 指令吃掉 rcx/r11）。
/// len 0 ⇒ -1，len > COPY_MAX ⇒ -3，对象里放不下 ⇒ -1（**整段先校验，不留半截写**）。
pub const SYS_VMO_WRITE: u64 = 13;
/// 14 `aspace_map(h, writable) -> va`。**VA 由内核从动态区发**，不接受用户指定地址
/// （那会与装载器的窗口撞）；writable 非 0 ⇒ USER_RW，否则 USER_R。**永远不给 X**，
/// 所以 W^X 在这一层就不可能被违反。返回的映射挂进当前任务的资源袋，退出时归还。
pub const SYS_ASPACE_MAP: u64 = 14;
pub const SYS_CONSOLE_WRITE: u64 = 20;
pub const SYS_CONSOLE_READ: u64 = 21;
// ---- FS-03（ADR-108）。23 留给未来 write，不空占。----
/// 22 `open(path,len,flags) -> handle`。flags 目前必须为 0（只读）。
pub const SYS_FILE_OPEN: u64 = 22;
/// ADR-111：写。只做"覆盖已有区间"，不创建/截断/扩展。
pub const SYS_FILE_WRITE: u64 = 23;
/// 24 `seek(handle,newpos,whence) -> offset`。whence：0=SET、1=CUR、2=END。
pub const SYS_FILE_SEEK: u64 = 24;
/// 25 `stat(handle,buf,len) -> 0`，写一份 StatV1。
pub const SYS_FILE_STAT: u64 = 25;
/// 26 `readdir(dir_handle,buf,len) -> count`，0=EOF。
pub const SYS_DIR_READ: u64 = 26;
pub const CONSOLE_MAX: usize = 256;
pub const F_CONSOLE: u64 = 256;

/// ABI 版本。minor=4 对应用户态闭环这一段（M4）；minor=5 追加 capability 句柄族（P7）；
/// minor=6 追加 VMO 三个号（12/13/14）与 `F_VMO` 位（W3 P4b，ADR-074）。
/// minor=15：9 号 `dup` 改为**共享读取位置**（ADR-108 补记二，2026-11-17 使用者裁决）。
/// 号只追加不复用（Q1）。
pub const ABI_MAJOR: u64 = 0;
#[cfg(feature = "pipe")]
pub const ABI_MINOR: u64 = 18;
#[cfg(not(feature = "pipe"))]
pub const ABI_MINOR: u64 = 17;
pub const F_FASTPATH: u64 = 1;
pub const F_SMAP: u64 = 2;
pub const F_SMEP: u64 = 4;
/// §9.4 的安全模式。手册反复要的那条是"少了什么必须看得见"：
/// 进安全模式不是"悄悄少起几台设备"，而是让调用方能从这一位读出"现在就是少起的状态"。
/// 位的值直接读 `boot_guard` 的真实状态，不读"我打算开"
pub const F_SAFE_MODE: u64 = 8;
/// P7：capability 句柄表在这份构建里存在（设计 §4.3）。**读回真实状态**：
/// 表只在 `handles` 特性里编译，正常构建这一位必须是 0，8/9/10 也必须走默认分支回 `-1`。
pub const F_HANDLES: u64 = 16;
/// P4b（ADR-074）：VMO 三个号在这份构建里可用。它依赖句柄表，所以与 `F_HANDLES` 同一条件；
/// 读回真实状态，不读"我打算开"。
pub const F_VMO: u64 = 32;
/// P5c-3（ADR-075 决策 1/8）：11/15/16 三个号在这份构建里可用。依赖句柄表，
/// 与 `F_HANDLES`/`F_VMO` 同一条件、同样**读回真实状态**。
pub const F_PROC: u64 = 64;

// ---- 11/15/16 三个号（ADR-075 决策 1/3/5/8）----
/// 11：`rdi` = 带 `CREATE` 的 Job 句柄 → `rax` = **Proc 句柄**（决策 8：只返回一个名字，
/// 子进程的 AS 由内核建并记在 proc 表里；父进程要往子 AS 铺映射就用 14 号的 `rdx` 出示这个 Proc 句柄）。
pub const SYS_PROCESS_CREATE: u64 = 11;
/// 15：`rdi` = Proc 句柄（要 `WRITE`）、`rsi` = 子 AS 里的入口 VA、`rdx` = 子 AS 里的用户栈顶、
/// `r10` = 首参 → `rax` = Thread 句柄。**建出来就停住**（`Blocked`），等 16 号回填完才放它跑。
pub const SYS_THREAD_CREATE: u64 = 15;
/// 18：`rdi` = Proc 句柄（要 `WRITE`）→ `rax` = 真收掉的线程数。
/// **枚举方式是全文扫 72 格按 `proc_id` 认**（使用者裁决 2026-11-10），不新加每进程线程名单。
/// 杀自己的进程一律 `-4`：那条路要交给 `SYS_EXIT`，在 syscall 里把自己标 Free 会让返回路径踩空槽。
pub const SYS_PROCESS_KILL: u64 = 18;
/// ADR-134 (29): rdi=pid -> rax = threads killed.
/// pid is only an address; authority comes from a RIGHT_WRITE Proc handle
/// found in the CALLER OWN name table, then the same kill path as syscall 18.
pub const SYS_PROC_KILL_BY_PID: u64 = 29;
/// 30 `log_read(buf, len) -> (lines<<32)|bytes`（ADR-135，`handles` 档）。
/// 把**串口日志环**里最近的一段**整行**日志拷进用户缓冲区（`serial::recent_tail` 的
/// 同一份规则：开头半行丢掉、结尾半行丢掉，绝不截半行）。
/// 返回 0 行是**成功**（环里还没有完整行），不是错误——调用方不该把它读成失败。
/// len 0 ⇒ -1、len > COPY_MAX ⇒ -3；用户页不可写 ⇒ -2（与 5/6 号同口径）。
pub const SYS_LOG_READ: u64 = 30;
/// 31 `pci_enum(buf, cap) -> (next<<32)|n`（ADR-136，`handles` 档）。
/// 把启动时扫好的 PCI 设备清单按 32 字节定长记录拷给用户（`APC1` 魔数）。
/// 形状与 27 号 `proc_enum` 同族：rdi=用户缓冲、rsi=容量字节、r10=字节长度。
/// PCI 表是启动设施（`pci::info()/dev(i)` 只读快照），**无 capability 要求**，
/// 但仍要求调用者有任务身份（与 27 号同口径）。
pub const SYS_PCI_ENUM: u64 = 31;
/// 32 `clock_uptime() -> micros`（ADR-137，`handles` 档）。
/// 返回启动以来的微秒数（u64）。无参数、无缓冲、无 capability——纯读数。
/// 锚点没记 / 频率没标定 ⇒ `-1`：**绝不回退成默认频率**（clock.rs 的纪律：
/// "返回一个差不多的默认值会让读数看起来是测出来的，而它其实是猜的"）。
pub const SYS_CLOCK_UPTIME: u64 = 32;
/// 33：一帧交给网卡（virtio-net TX）。rdi=帧指针、rsi=长（≤ 1514）。返回 0 / 错误码。（ADR-143）
pub const SYS_NET_SEND: u64 = 33;
/// 34：有界等待一帧（virtio-net RX）。rdi=buf、rsi=len、rdx=timeout_ms；返回收到的字节数（0=超时）。返回 0 / 错误码。（ADR-143）
pub const SYS_NET_RECV: u64 = 34;
/// 35：网卡读数一包读回。rdi=buf（固定 18 字节：MAC6+guest_ip4+gateway4+dns4）。返回 0 / 错误码。（ADR-143）
pub const SYS_NET_INFO: u64 = 35;
/// 36（ADR-145）：ARP 表表项计数（`ip neigh` 分页的上界）。
pub const SYS_NET_ARP_LEN: u64 = 36;
/// 37（ADR-145）：ARP 表按游标读项（rdi=cursor、rsi=buf、rdx=len、r10=宽度）。
pub const SYS_NET_ARP_ENUM: u64 = 37;
/// 38（ADR-150）：读**当前任务**的凭据。`rdi`=buf（28 字节定长）。
/// 返回 0 / 错误码。任务没有凭据（内核任务）⇒ `E_BAD_HANDLE`。
pub const SYS_CRED_SELF: u64 = 38;
/// 39（ADR-150）：凭据表按游标读项。`rdi`=cursor、`rsi`=want、`r10`=写入地址。
/// 返回 `(next<<32)|n`（与 27/31/37 同族）。
pub const SYS_CRED_LIST: u64 = 39;
/// 40（ADR-150）：授权判定。`rdi`=cap 位、返回 1=允许 / 0=拒绝 / 负=错误。
/// **这是"可验证的授权差异"的判据入口**。
pub const SYS_CRED_ALLOWS: u64 = 40;
/// 41（ADR-150）：凭据判据读数（四计数，4×4=16 字节）。
pub const SYS_CRED_STATS: u64 = 41;
/// 42（ADR-152）：分区表只读查询。`rdi`=cursor、`rsi`=want、`r10`=写入地址。
/// 返回 `(next<<32)|n`（与 27/31/37/39 同族，`n == 0` 是表尾）。
pub const SYS_PART_ENUM: u64 = 42;
/// 43（ADR-152）：分区表头读数（32 字节：entries4/used4/first_usable8/last_usable8/保留8）。
pub const SYS_PART_INFO: u64 = 43;
/// 一条分区记录的定长（index4 + first8 + last8 + attrs8 + type_guid16 = 44，垫到 48）。
pub const PART_RECORD_LEN: usize = 48;
/// 44（ADR-153）：把用户态文本写到帧缓冲。`rdi`=col、`rsi`=row、`rdx`=len、`r10`=文本指针。
/// 返回写入字符数；没有帧缓冲 ⇒ `E_IO`。
pub const SYS_FB_TEXT: u64 = 44;
/// 45（ADR-153）：清屏（把正文视口刷成底色）。无参数。
pub const SYS_FB_CLEAR: u64 = 45;
/// 46（ADR-157）：内核身份与内存读数（64 字节定长记录，含魔数）。
/// `rdi`=buf、`rsi`=len。返回写入字节数。
pub const SYS_SYSINFO: u64 = 46;
/// 47（ADR-158）：DNS 解析（核内完成 构造→发送→等应答→取 A 记录）。
/// `rdi`=名字、`rsi`=名字长、`rdx`=超时毫秒、`r10`=4 字节输出缓冲。
/// 返回 `(rcode<<16)|ancount`；名字非法/发送失败/无应答都是错误码。
pub const SYS_DNS_RESOLVE: u64 = 47;
/// 每条 ARP 表项的定长记录（10 字节：IP4 + MAC6）。与 27/31 号的 32 字节记录不同：这里的内容就是 10 字节，不垫到 32。
pub const ARP_RECORD_LEN: usize = 10;

// ------------------------------------------------------------------ 预留号段 48–63
// ADR-165 决策 4（2026-11-20 使用者裁决）：**一次预留 16 个号，按族分段**，
// 因为 ADR-162/163/164 推翻三条裁决之后要新增的族至少三组，每加一个号裁决一次不现实。
//
// 规则（写在这里，因为它是一条 ABI 纪律而不是某段代码的实现细节）：
//   * **族内不跳号** —— 跳号会让「下一个可用号」又变成需要查表的问题；
//   * **64 及以上重新裁决**，不自动延续；
//   * 号一旦实现就是 ABI 承诺，**改号等于破坏兼容**。
//
// 下面这些常量**今天没有实现**：它们先把号占住，让「号被谁用了」可被机器检查。
// 实现在各自 ADR 的分片里落地（网络见 ADR-166 的 network 模块、
// 输入见 ADR-162 的 USB HID、音频见 ADR-163）。

/// 48–55：**socket 族**（8 个，顺序固定，不跳号）。
///
/// 与 33/34 号的 `SYS_NET_SEND`/`SYS_NET_RECV` **不是同一件事**：
/// 那两个是**原始以太网帧**收发（无连接概念，判定表第 32/33 行的帧对账用它）；
/// 这一族有连接、有状态、有 fd 语义。前缀用 `SOCK_` 就是为了让两族一眼分得开。
pub const SYS_SOCK_CREATE: u64 = 48;
pub const SYS_SOCK_BIND: u64 = 49;
pub const SYS_SOCK_LISTEN: u64 = 50;
pub const SYS_SOCK_CONNECT: u64 = 51;
pub const SYS_SOCK_ACCEPT: u64 = 52;
pub const SYS_SOCK_SEND: u64 = 53;
pub const SYS_SOCK_RECV: u64 = 54;
pub const SYS_SOCK_CLOSE: u64 = 55;

/// 56–59：输入事件族（4 个）。
///
/// 今天键盘字符只能经 21 号 `console_read` 读（与串口共用），鼠标事件
/// 只被 UI 内部消费、用户程序读不到。这一族就是那条缺口。
pub const SYS_INPUT_READ: u64 = 56;
pub const SYS_INPUT_POLL: u64 = 57;
pub const SYS_INPUT_GRAB: u64 = 58;
pub const SYS_INPUT_RELEASE: u64 = 59;

/// 60–61：音频族（2 个）。
pub const SYS_AUDIO_STREAM: u64 = 60;
pub const SYS_AUDIO_CONTROL: u64 = 61;

/// 64–66：**内存映射族**（ADR-177 决策 1，2026-11-21 使用者裁决开 64+ 新段）。
///
/// 与 12/13/14 号（VMO）**不是同一件事**：那三个走句柄、走 VMO，语义是「共享一块有名字的内存」；
/// 这一族补的是**没有句柄**的那一半——调用方只想要一块可写内存（匿名）。
/// 两件事分开写而不是给 14 号加 flag，是因为 14 号的返回集合已被判定行钉住
/// （ADR-106 §3：旧号的返回集合一个字不改）。
pub const SYS_MMAP: u64 = 64;
/// 65：释放 64 号返回的那一段。`rdi`=VA（**不收长度**，惰性区间的粒度是整段）。
pub const SYS_MUNMAP: u64 = 65;
/// 66：改一段的权限。`rdi`=VA、`rsi`=长度、`rdx`=新 flags（bit0 可写）。
///
/// **它是 COW 的第一个真实消费者**：只读化之后写入会落进 `cow_try`，
/// 引用计数为 1 时原地恢复可写、不分配新帧（ADR-177 切片 2 落的机制）。
pub const SYS_MPROTECT: u64 = 66;

/// 70：`fs_create` —— 在可写卷根目录建一个空文件。`rdi`=路径、`rsi`=路径长 → 0。
///
/// **返回 0 不是句柄**（ADR-177 决策 2 的落地选择）：调用方下一步必然是 `open`，
/// 给它一个句柄等于让它多占一格全局 16 格表却不用它。
pub const SYS_FS_CREATE: u64 = 70;
/// 71：`fs_unlink` —— 删一个文件。`rdi`=路径、`rsi`=路径长 → 0。
pub const SYS_FS_UNLINK: u64 = 71;
/// 80：`file_append` —— 把一段字节追加到可写卷根目录下已存在文件的末尾。
/// `rdi`=路径指针、`rsi`=路径长、`rdx`=数据指针、`r10`=数据长 → 追加的字节数。
/// 单次数据长度 ≤ `SECTOR_BYTES`(512)；不放宽 23 号的 EOF 语义。
pub const SYS_FILE_APPEND: u64 = 80;
/// 81（ADR-267）：`fw_load` —— 验证并装载一份防火墙字节码。
/// `rdi`=字节码指针、`rsi`=字节数（1..=1024，8 的倍数）、`rdx`=标志（bit0=装载后启用，其余位必须 0）→ 新世代号（≥1）。
///
/// 顺序固定：形状检查 → **权限**（`CAP_ADMIN|CAP_WRITE`，无凭据 `E_BAD_HANDLE`、缺位 `E_DENIED`）
/// → **先拷后验**（`copy_from_user` 进内核栈缓冲，验证的是内核副本，无 TOCTOU；拷贝时不持任何锁）
/// → 验证（纯函数，锁外）→ 取 `RANK_FW` 换入。验证失败回 `E_INVALID` 且现有规则、开关、世代号都不动。
pub const SYS_FW_LOAD: u64 = 81;
/// 82（ADR-267）：`fw_ctl` —— `rdi`=子命令：0 清空 / 1 启用（无程序 `E_NOT_FOUND`）/ 2 停用 / 3 读统计（`rsi`=64 字节缓冲、`rdx` 必须 = 64）。
/// 0/1/2 要 `CAP_ADMIN|CAP_WRITE`；3 只要有凭据。其它子命令 `E_INVALID`。
pub const SYS_FW_CTL: u64 = 82;
/// 83（ADR-270）：`proc_reap` —— 收走一个**已终止**的进程（僵尸），还它占的进程槽、Job 额度、子 AS 与 fd 表。
/// `rdi` = Proc 句柄（要 `RIGHT_WRITE`）→ 成功返回**退出码**（`u32` 零扩展；与 17/19 号等到的退出码同一个值）。
///
/// 语义（对应 POSIX `waitpid` 的"收尸"半边；17/19 号仍只"等"不"收"）：
/// * 进程**还在跑** ⇒ `E_DENIED`（-4），**什么都不动**（不是杀）。
/// * 句柄不是 Proc / 缺 `WRITE` ⇒ `E_DENIED`；句柄已失效 / 进程世代不符（已被收过）⇒ `E_BAD_HANDLE`。
/// * 杀自己的进程 ⇒ `E_DENIED`（与 18 号同口径；自己不可能是已终止态，这一条是纵深防御）。
/// * 成功后**调用方持有的这个 Proc 句柄被关闭**（再用它 ⇒ `E_BAD_HANDLE`）；其它由 `dup` 派生的副本靠
///   `(slot, gen)` 世代失效（`proc_reap` 保留 gen 防 ABA），**不会**指到后来复用该槽的新进程。
pub const SYS_PROC_REAP: u64 = 83;
/// 84（ADR-275）：放行一条由 15 号创建、当前仍以 start token 停住的线程。
/// `rdi` = Thread 句柄（要 `WRITE`）、`rsi` = 首参 → 成功 0；陈旧/已放行/已终止回 `E_BAD_HANDLE`。
/// 与 16 号不同：不转移句柄、不回填 StartupInfo、不搬迁 AS 映射，只设置首参并 wake。
pub const SYS_THREAD_START: u64 = 84;
/// 84 号可用。**值取 32_768**：16_384 在合并后的主线已被 `F_PIPE` 占用（ADR-279），
/// ADR-275 原文写的 16_384 只在它自己那条线上成立；本片按“PIPE 不动、THREAD_START 让位”重编号。
pub const F_THREAD_START: u64 = 32_768;
/// 84（ADR-275）：放行一条由 15 号创建、当前仍以 start token 停住的线程。
/// `rdi` = Thread 句柄（要 `WRITE`）、`rsi` = 首参 → 成功 0；陈旧/已放行/已终止回 `E_BAD_HANDLE`。
/// 与 16 号不同：不转移句柄、不回填 StartupInfo、不搬迁 AS 映射，只设置首参并 wake。
/// 85（ADR-279）：`pipe2(flags, int[2]*)`。
pub const SYS_PIPE2: u64 = 85;
/// 86（ADR-279）：`dup2(oldfd, newfd)`。
pub const SYS_DUP2: u64 = 86;
/// 87（ADR-279）：Pipe `fcntl(F_GETFL/F_SETFL)`。
pub const SYS_FCNTL: u64 = 87;
// ---- ADR-186：fd 号段（72–75）
/// 把一个句柄装进当前进程的 fd 表，返回 fd。
pub const SYS_FD_INSTALL: u64 = 72;
/// fd → 句柄。
pub const SYS_FD_LOOKUP: u64 = 73;
/// 释放 fd（**不销毁对象**，对象仍归句柄层）。
pub const SYS_FD_CLOSE: u64 = 74;
/// 枚举当前进程的 fd（每条 8 字节：fd + kind）。
pub const SYS_FD_LIST: u64 = 75;
/// `read(fd, buf, len)`（ADR-188）。
pub const SYS_FD_READ: u64 = 76;
/// `write(fd, buf, len)`（ADR-188）。
pub const SYS_FD_WRITE: u64 = 77;

/// 67：`sigaction` —— 注册信号处理函数。`rdi`=signo、`rsi`=handler、`rdx`=flags → 旧 handler。
///
/// `handler == 0` 表示恢复默认动作。`signo` 范围 1..=32（`signal::NSIG`）。
/// **flags 自 ADR-877 起只接受 `SA_ONSTACK | SA_NODEFER`**，其它位明确回 `-15`；
/// 不接受未实现的 `SA_RESTART` 等语义。
pub const SYS_SIGACTION: u64 = 67;
/// 68：`sigreturn` —— 从信号处理函数返回，恢复被中断的上下文。无参数 → 0。
///
/// 它读的是**用户栈顶那份信号帧**（投递时压的），校验双魔数后整份覆盖当前 frame，
/// 并恢复进入 handler 前保存的 active/mask（ADR-877），于是 `iretq` 自然回到被中断的指令。
pub const SYS_SIGRETURN: u64 = 68;
/// 69：`sigmask` —— 设置信号屏蔽字。`rdi`=how、`rsi`=mask → 旧 mask。
///
/// `how` 仍只收 0（`SIG_SETMASK` 语义）；屏蔽字自 ADR-858 起在投递路径生效。
pub const SYS_SIGMASK: u64 = 69;
/// 100：`sigaltstack` —— 设置/查询备用信号栈（ADR-877）。
/// `rdi`=`const stack_t *ss`（可空）、`rsi`=`stack_t *old_ss`（可空）→ 0。
/// `stack_t` 按 Linux x86-64 布局 24 字节：`ss_sp`@0、`ss_flags`@8、`ss_size`@16。
pub const SYS_SIGALTSTACK: u64 = 100;

/// 101/102/103：Linux x86-64 同形 rt 信号族（ADR-880）。旧 67/68/69/100 语义保留不动。
pub const SYS_RT_SIGACTION: u64 = 101;
pub const SYS_RT_SIGPROCMASK: u64 = 102;
pub const SYS_RT_SIGRETURN: u64 = 103;

/// 62–63：**保留，不分配**。留给下一个未预见的族。
///
/// 不在这里定义具体常量——定义了就等于暗示「已经想好给谁」。
pub const SYS_RESERVED_FIRST: u64 = 62;
pub const SYS_RESERVED_LAST: u64 = 63;
/// 16：`rdi` = Proc 句柄、`rsi` = Thread 句柄、`rdx` = StartupInfo 那一页的 VMO 句柄、
/// `r10` = 它在**子 AS** 里的只读 VA → 成功返回 0。顺序固定：校验 → 转移 → 回填 → 放线程跑。
pub const SYS_PROCESS_START: u64 = 16;

// ---- StartupInfo 布局（ADR-075 决策 3；用户侧要独立声明同一组偏移，靠读回对账）----
/// 魔数：证明读到的确实是这一页（与 `.slots` 的魔数同一手法）。
pub const SI_MAGIC: u32 = 0x4155_524F;
pub const SI_OFF_MAGIC: usize = 0;
pub const SI_OFF_ABI_MAJOR: usize = 4;
pub const SI_OFF_ABI_MINOR: usize = 6;
/// 调用方写"我传了几条"，内核回填成"总共几条"（= 调用方的条数 + 内核自己 grant 的三个 SELF_*）。
pub const SI_OFF_NHANDLES: usize = 8;
pub const SI_OFF_ARGS_OFF: usize = 12;
pub const SI_OFF_ARGS_LEN: usize = 16;
pub const SI_OFF_HANDLES: usize = 24;
/// `HandleDesc { role: u32, kind: u32, handle: u64 }`
pub const SI_DESC_BYTES: usize = 16;
pub const SI_DESC_ROLE: usize = 0;
pub const SI_DESC_KIND: usize = 4;
pub const SI_DESC_HANDLE: usize = 8;
/// 使用者裁决（2026-11-10）：照设计举例取 16，不留返工。代价是会有空槽 ⇒
/// **读取方只许信 `handles[0..nhandles]`**，内核校验"nhandles 之后必须全零"。
pub const MAX_STARTUP_HANDLES: usize = 16;
/// 内核自己 grant 三个 SELF_*，所以调用方最多传 13 条。
pub const MAX_STARTUP_TRANSFERS: usize = MAX_STARTUP_HANDLES - 3;
pub const ROLE_SELF_PROC: u32 = 0;
pub const ROLE_SELF_ASPACE: u32 = 1;
pub const ROLE_SELF_THREAD: u32 = 2;
pub const ROLE_JOB: u32 = 3;
pub const ROLE_PARENT_CHAN: u32 = 4;
pub const ROLE_LOG: u32 = 5;
pub const ROLE_NS_ROOT: u32 = 6;
/// ADR-098 补记三：si 页本身也交给子任务持有（`revoke_task(child)` 才会连带 `vmo_unref`）。
pub const ROLE_SI: u32 = 7;
/// ADR-098 补记三：`console-probe` 的反例句柄同样归子任务，免得每轮漏一格。
pub const ROLE_CONSOLE_ECHO: u32 = 8;

// ADR-130（A2 切片）：标准句柄角色。机制面零改动——16 号 transfer 对任意 role 可用，
// 这里只把"stdin/stdout/stderr"从约定升格成常量；用户侧（runtime）有逐字同源的声明。
pub const ROLE_STDIN: u32 = 9;
pub const ROLE_STDOUT: u32 = 10;
pub const ROLE_STDERR: u32 = 11;
/// kind 编号与 `handle::ObjRef` 一一对应，用户侧独立声明。
pub const KIND_FILE: u32 = 1;
pub const KIND_VMO: u32 = 2;
pub const KIND_JOB: u32 = 3;
pub const KIND_PROC: u32 = 4;
pub const KIND_ASPACE: u32 = 5;
pub const KIND_THREAD: u32 = 6;
pub const KIND_CONSOLE: u32 = 7;
/// FS-03：目录句柄（只供 readdir）。文件仍复用 KIND_FILE，legacy FileObj 与 VfsFile 对用户同类。
pub const KIND_DIR: u32 = 8;
/// ADR-181：socket 句柄的种类号。
pub const KIND_SOCKET: u32 = 9;
/// ADR-279：内核 Pipe 端。
pub const KIND_PIPE: u32 = 10;
/// ADR-352：表面对象。
pub const KIND_SURFACE: u32 = 11;
/// ADR-354：事件对象。
pub const KIND_EVENT: u32 = 12;
/// ADR-892：挂载能力句柄（mount 特性档）。
#[cfg(feature = "mount")]
pub const KIND_MOUNT: u32 = 13;

/// `(major << 32) | (minor << 16) | features`。位一律**读回真实状态**，不读"我打算开"。
pub fn abi_word() -> u64 {
    let (smep, smap) = crate::arch::x86_64::cpu::user_protections_active();
    let mut f = 0u64;
    if crate::arch::x86_64::trap::fastpath_on() {
        f |= F_FASTPATH;
    }
    if smap {
        f |= F_SMAP;
    }
    if smep {
        f |= F_SMEP;
    }
    if crate::boot_guard::mode() == crate::boot_guard::BootMode::Safe {
        f |= F_SAFE_MODE;
    }
    #[cfg(feature = "handles")]
    {
        f |= F_HANDLES | F_VMO | F_PROC | F_WAIT | F_CONSOLE | F_PROCINFO | F_THREAD_START;
    }
    #[cfg(feature = "fs-open")]
    {
        f |= F_FS_OPEN | F_FS_VERIFY_EXEC;
    }
    #[cfg(feature = "fs-rw")]
    {
        f |= F_FS_WRITE_OPEN | F_FS_WRITE_ROOT;
    }
    #[cfg(feature = "pipe")]
    {
        f |= F_PIPE;
    }
    (ABI_MAJOR << 32) | (ABI_MINOR << 16) | f
}
/// 故意留一个没人认领的号，用来测"未知调用号返回错误码而不是崩"
// ---------------------------------------------------------------- 88..=101：GUI 地基号段（ADR-356）
//
// **一次性预留、只留号不实现**：每个号的分派臂都是 `nosys()`，返回 `-18 ENOSYS`。
// 这是 AGENTS.md 与 ADR-176 的既有做法："号在、功能不在"必须能被诚实地表达出来——
// 落到 `_ =>` 会被读成"参数错"（-1），那是**错误的归因**。
//
// 为什么一次性预留而不是"用到了再加"：AUI 方案 §2 的三块地基（表面/句柄/事件）与 §3.5 的
// 显示提交**互相依赖**，分四次加号会让 `check-syscall-abi-arms` 的号值/臂顺序被改四遍，
// 每遍都要重跑全量门禁。一次定下来，后面每片只填实现、不动号表。
//
// 号段取 88 起：87（`fcntl`）是当前最大号；78/79 已被 ADR-263 明确作废、不复用。
/// 88（ADR-352）：`surface_create(w, h, format)` → 表面句柄。**已实现**（`framebuffer` 档）。
pub const SYS_SURFACE_CREATE: u64 = 88;
/// 89（ADR-352）：`surface_destroy(h)`。**已实现**（`framebuffer` 档）。
pub const SYS_SURFACE_DESTROY: u64 = 89;
/// 90（ADR-353）：`handle_send(channel, handle)` —— 对齐 SCM_RIGHTS。**已实现**（`handles`+`pipe` 档）。
pub const SYS_HANDLE_SEND: u64 = 90;
/// 91（ADR-353）：`handle_recv(channel, &out)`。**已实现**（`handles`+`pipe` 档）。
pub const SYS_HANDLE_RECV: u64 = 91;
/// 92（ADR-354）：`event_create(init)` → 事件句柄（对齐 eventfd）。**已实现**（`handles` 档）。
pub const SYS_EVENT_CREATE: u64 = 92;
/// 93（ADR-354）：`event_wait(h, timeout_ms)`。**已实现**（`handles` 档）。
pub const SYS_EVENT_WAIT: u64 = 93;
/// 94（ADR-355）：`display_info(buf)` → 写入 DisplayInfoV1。**已实现**（`framebuffer` 档）。
pub const SYS_DISPLAY_INFO: u64 = 94;
/// 95（ADR-355）：`display_present(surface, rect)` —— 只有持显示权限的进程可调。**已实现**（`framebuffer` 档）。
pub const SYS_DISPLAY_PRESENT: u64 = 95;
/// 96（ADR-355）：`display_acquire()` —— 合成器独占显示，fbcon 停写。**已实现**（`framebuffer` 档）。
pub const SYS_DISPLAY_ACQUIRE: u64 = 96;
/// 97（ADR-355）：`display_release()` —— 归还显示，fbcon 接管。**已实现**（`framebuffer` 档）。
pub const SYS_DISPLAY_RELEASE: u64 = 97;
/// 98 (ADR-752): fsync(handle) commits the Aurora write buffer immediately.
/// Does not release the write slot; close still commits/releases.
pub const SYS_FSYNC: u64 = 98;
/// ADR-885：`*at` 命名空间族（104–109，避开 62/63 与 99 哨兵）。显式路径长度 ABI，非 C NUL 串。
pub const SYS_OPENAT: u64 = 104;
pub const SYS_MKDIRAT: u64 = 105;
pub const SYS_RENAMEAT: u64 = 106;
pub const SYS_UNLINKAT: u64 = 107;
pub const SYS_TRUNCATE: u64 = 108;
pub const SYS_FTRUNCATE: u64 = 109;
/// ADR-892（D2）：挂载族 110–119 预留；本片用 110/111/112，113–119 未实现回 NOSYS。
pub const SYS_MOUNT: u64 = 110;
pub const SYS_UMOUNT2: u64 = 111;
pub const SYS_SWITCH_ROOT: u64 = 112;
/// ADR-893 S2.5b：arch_prctl（TLS FS 基址）。
pub const SYS_ARCH_PRCTL: u64 = 120;
/// ADR-894（S2.5c 前置）：文件背/固定 VA 映射。rdi=文件句柄（RIGHT_READ，u64::MAX=匿名）、
/// rsi=页对齐偏移、rdx=长度、r10=prot（bit0=W、bit1=X）、r8=addr（0=内核发）。
pub const SYS_MMAP_FILE: u64 = 121;
/// ADR-896（S3.2）：Ring3 块设备族 122–125（`blockdev` 特性档）。
/// 122 `blk_enum`：rdi=游标、rsi=字节数（64 的倍数，≤512）、rdx=写入地址；
///   返回 `(next<<32)|n`，每条记录 64 字节（port/u8+保留7、sectors/u64、model24、serial20、保留4）。
/// 123 `blk_read`：rdi=端口、rsi=LBA、rdx=字节数（512 的倍数，≤65536）、r10=缓冲地址。
/// 124 `blk_write`：同 123，但要求 CAP_DEV|CAP_WRITE。
/// 125 `blk_flush`：rdi=端口，要求 CAP_DEV|CAP_WRITE。
pub const SYS_BLK_ENUM: u64 = 122;
pub const SYS_BLK_READ: u64 = 123;
pub const SYS_BLK_WRITE: u64 = 124;
pub const SYS_BLK_FLUSH: u64 = 125;
/// ADR-898 S3.2：126 `reboot` —— 要求 CAP_ADMIN，读取 FADT reset register 触发 ACPI 复位。
pub const SYS_REBOOT: u64 = 126;
/// ADR-900 S3.3：127 `store_install(device, root_lba, pkg_ptr, pkg_len)` ——
/// 需 `CAP_DEV|CAP_WRITE`，整包一次 COW 发布（仅 `aurorafs-store` + `blockdev` 档）。
pub const SYS_STORE_INSTALL: u64 = 127;
/// ADR-903（S2.4 续）：每进程 cwd。128 `getcwd(buf, size)`：把当前进程 cwd
/// 以 NUL 结尾写进用户缓冲（size 不足回 `E_TOO_LONG`）；129 `chdir(ptr, len)`：
/// 校验目录存在后更新当前进程 cwd（相对路径基于旧 cwd 归一化）。
pub const SYS_GETCWD: u64 = 128;
pub const SYS_CHDIR: u64 = 129;
/// 一条块设备记录的定长（用户侧独立声明同一组偏移）。
pub const BLK_RECORD_LEN: usize = 64;

pub const SYS_NOT_A_NUMBER: u64 = 99;
/// 任务自己结束（§10.2 的 ABI：号在 rax）。
///
/// 为什么必须有一条"自己结束"：没有它，跑完的用户任务会以 Runnable 的身份永远留在
/// run queue 里吃时间片，而它名下的页框、VA 保留与那个槽位**有去无回**
/// （M4-1/M4-2 的台账就是这条）。槽位/页框/保留的归还路径见 `sched::terminate_task`
/// 与 `sched::reap`——两边分开是硬性的：结束的动作在任务自己的栈上做，
/// 释放必须等到"本 CPU 上跑的已经不是它"。
pub const SYS_EXIT: u64 = 3;
/// §10.2 的返回约定：`rax` 里的负数就是 `-ErrorCode`。这张表里**每个号都要有一条真实的
/// 调用走到它**，否则那个号就是装饰（§12.4.1 规则 3：尺子先要能分辨）。
///
/// 编号规则与 §10.2 那句"只增不改"是同一条：新码只能追加在末尾；已公开的号永远不许换含义
///（换含义 = 旧程序把失败读成成功）。
///
/// 为什么**不**在这里预先摆出 `Denied` / `NoMemory` / `WouldBlock` 那一族：capability、
/// 内存压力与阻塞语义今天都没有会返回它们的代码。预先编号只有两种下场——真做的时候撞上已占用的
/// 数字，或者留下一堆"看起来公开过却没人走过"的码。每加一条返回分支，就同时加一条判据。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AbiError {
    /// -1：未知调用号，或参数的形状就不对。
    /// 证人：`KT_ELF_LOAD` 的 `unk` 槽（程序故意打 `SYS_NOT_A_NUMBER`）
    Invalid = 1,
    /// -2：指针是坏的——不在用户半区 / 没映射 / 不对用户开放 / 往不可写页里写，
    /// 以及跨页拷贝中途被恢复路径接住的故障。
    /// 证人：`KT_USER_POINTER` 的 `peek_kernel` 与 `peek_unmapped` 两格
    Fault = 2,
    /// -3：长度超过 `COPY_MAX`。与 -2 分开是因为**处置方向不同**：调用方把 -2 读成
    /// "我递了个坏地址"，把 -3 读成"我要得太多，换个长度再来"。合成一个号就是把这两种
    /// 混成一种（而 M4-3 第二段刚因为"被截短"与"拷贝坏了"读不出来改过一次）。
    /// 证人：`KT_COPY_USER` 的 `buf_err` 槽（程序故意拿 `COPY_MAX + 1` 打一次）
    TooLong = 3,
    /// -4：句柄权限不够 / 不是主人 / 表项已撤销（P7，设计 §5.1）。
    Denied = 4,
    /// -5：槽不存在或世代号不对（核内 `NoSuch`/`Stale` 分开计数、对用户合成一个）。
    BadHandle = 5,
    /// -6：64 格全满（第一版无配额）。
    Exhausted = 6,
    /// -7：存储/VFS 设备或坏卷失败。ADR-106 把它从旧的临时 `-2` 分流出来。
    Io = 7,
    /// -8：路径分量或文件不存在。
    NotFound = 8,
    /// -10：路径分量不是目录。
    NotDir = 10,
    /// -11：对目录做了文件读取。
    IsDir = 11,
    /// -15：ABI 形状合法但本构建不支持（FS-03 的非零 flags 与目录 seek）。
    NotSupported = 15,
    /// -18：**号登记了，但这份构建没实现它**（ADR-176，2026-11-21 使用者裁决）。
    ///
    /// 为什么必须与 `Invalid`(-1) 分开：**归因方向相反**。`-1` 的语义是"参数形状不对"，
    /// 调用方拿到它会去检查自己的参数——而真相是内核根本没写这个功能。
    /// 一个正确的程序被引导去改一个没写错的地方，而且它**永远不报错**，只会让每个
    /// 调用方各自困惑一次。48–61 那 14 个预留号今天正是这个形状。
    ///
    /// 号位为什么是 18 而不是 16：`-16 EBUSY`/`-17 EEXIST` 已被 ADR-118 占走，
    /// `-9/-12/-13/-14` 已被 ADR-106 批了号位。新码一律**追加在末尾**——
    /// 插在中间会让 `as i64` 的判别值整体位移，那是一次静默的 ABI 破坏。
    ///
    /// 证人：`KT_SYSCALL_ABI_ARMS` 的 53/54/56/60 四格（真调一次，看 rax 与 nosys_nr）
    NoSys = 18,
    /// -19：阻塞等待被未屏蔽的待处理信号打断（ADR-872，对应 Linux `EINTR`）。
    ///
    /// 为什么追加在 19 而不是用 Linux 的 -4：Aurora ABI 的 `-4` 早已被 `Denied`
    /// 占用（见上方）；改旧码号会静默破坏既有 ABI。新码只能追加在末尾。
    /// 证人：`KT_SIGNAL_ROUNDTRIP` K 段（`event_wait` 真阻塞后被 SIGUSR1 打断，
    /// `rax == -19`）与 `t_wait_timeout` 场景 3/4（`wait_while`/`sleep_until` 中断）。
    Interrupted = 19,
    /// -20：写缓存槽/磁盘块空间不足（ADR-885，末尾追加不改旧号）。
    NoSpace = 20,
    /// -21：命名空间目标已存在（`EEXIST` 语义，ADR-885）。
    Exists = 21,
    /// -22：跨挂载或跨文件系统 rename（`EXDEV` 语义，ADR-885）。
    CrossDevice = 22,
    /// -23：文件/写请求超过缓存单文件容量上限（`EFBIG` 语义，ADR-885）。
    TooBig = 23,
}

/// `ErrorCode` → `rax` 里那个补码。写成 `const fn` 是为了让下面三个公开常量在编译期就算出来，
/// 而不是运行时各自拼一遍——拼错一个符号的现场是"错误码全是正的"，而调用方会当成成功值。
pub const fn err_ret(e: AbiError) -> u64 {
    (-(e as i64)) as u64
}

impl AbiError {
    pub fn describe(e: AbiError) -> &'static str {
        match e {
            AbiError::Invalid => "-EINVAL（未知调用号或参数形状不对）",
            AbiError::Fault => "-EFAULT（指针是坏的）",
            AbiError::TooLong => "-ETOOLONG（长度超过上限）",
            AbiError::Denied => "-EDENIED（权限不够 / 不是主人 / 已撤销）",
            AbiError::BadHandle => "-EBADHANDLE（槽不存在或世代不符）",
            AbiError::Exhausted => "-EEXHAUSTED（句柄表满）",
            AbiError::Io => "-EIO（设备或坏卷失败）",
            AbiError::NotFound => "-ENOENT（不存在）",
            AbiError::NotDir => "-ENOTDIR（不是目录）",
            AbiError::IsDir => "-EISDIR（是目录）",
            AbiError::NotSupported => "-ENOTSUP（本构建不支持该操作）",
            AbiError::NoSys => "-ENOSYS（号登记了，但这份构建没实现它）",
            AbiError::Interrupted => "-EINTR（被信号打断；Aurora ABI 为 -19）",
            AbiError::NoSpace => "-ENOSPC（空间不足；Aurora ABI 为 -20）",
            AbiError::Exists => "-EEXIST（已存在；Aurora ABI 为 -21）",
            AbiError::CrossDevice => "-EXDEV（跨设备 rename；Aurora ABI 为 -22）",
            AbiError::TooBig => "-EFBIG（对象过大；Aurora ABI 为 -23）",
        }
    }
}

/// §10.2 冻结的三个返回值。**判据里写的是数字本身**（-1 / -2 / -3），不是"等于 `E_TOO_LONG`"——
/// 常量自己也会被人改，改错了要能被看见（同一条纪律见 `elf.rs`：不可想的地方要 checked）。
pub const E_OPNOTSUPP: u64 = u64::MAX - 94; // -95 EOPNOTSUPP
pub const E_INVALID: u64 = err_ret(AbiError::Invalid);
pub const E_FAULT: u64 = err_ret(AbiError::Fault);
pub const E_TOO_LONG: u64 = err_ret(AbiError::TooLong);
pub const E_DENIED: u64 = err_ret(AbiError::Denied);
pub const E_BAD_HANDLE: u64 = err_ret(AbiError::BadHandle);
pub const E_EXHAUSTED: u64 = err_ret(AbiError::Exhausted);
pub const E_IO: u64 = err_ret(AbiError::Io);
pub const E_NOT_FOUND: u64 = err_ret(AbiError::NotFound);
pub const E_NOT_DIR: u64 = err_ret(AbiError::NotDir);
pub const E_IS_DIR: u64 = err_ret(AbiError::IsDir);
pub const E_NOT_SUPPORTED: u64 = err_ret(AbiError::NotSupported);
/// ADR-872：阻塞等待被信号打断。Aurora ABI 新增末尾码 -19（不复用 `Denied` 的 -4）。
pub const E_INTR: u64 = err_ret(AbiError::Interrupted);
pub const E_NOSPACE: u64 = err_ret(AbiError::NoSpace);
pub const E_EXISTS: u64 = err_ret(AbiError::Exists);
pub const E_CROSS_DEV: u64 = err_ret(AbiError::CrossDevice);
pub const E_TOO_BIG: u64 = err_ret(AbiError::TooBig);
/// ADR-279：非阻塞 Pipe 暂时不可读/不可写。
pub const E_AGAIN: u64 = u64::MAX - 16;
/// ADR-279：Pipe 已无读端。
pub const E_PIPE: u64 = u64::MAX - 31;
/// ADR-176：号登记了但没实现。**不是** `E_INVALID`——见 `AbiError::NoSys` 的注释。
pub const E_NOSYS: u64 = err_ret(AbiError::NoSys);

/// 句柄层错误 → 用户可见的 `rax`。`pub(crate)` 只为 ktest 能拿**同一张表**验 `-7` 那一格
/// （`sys_file_read` 自己的分支用它）；用例里另抄一份映射就是在给这张表写第三个副本。
#[cfg(feature = "handles")]
pub(crate) fn handle_err(e: crate::capability::handle::HErr) -> u64 {
    use crate::capability::handle::HErr;
    match e {
        HErr::Invalid => E_INVALID,
        HErr::NoSuch | HErr::Stale => E_BAD_HANDLE,
        HErr::NotOwner | HErr::Denied => E_DENIED,
        HErr::Exhausted => E_EXHAUSTED,
        // **ADR-429：并发写隔离** —— 同路径已有写者在写。
        //
        // **为什么不是 `E_DENIED`**：调用方没做错什么，它只是碰上了
        // 一个正在进行的写。`E_AGAIN`是「稍后再试」的正确语义。
        HErr::Busy => E_AGAIN,
        // 块设备/VFS 的盘失败对用户统一 `-7`（用户裁决 2026-11-16，BACKLOG §364）：
        // 分区越界、设备报错、超时/取消都从 `BlockError` 原样上来，不再降级成"参数坏了"(-2)。
        // 旧口径曾是 -2（避免 10 号旧调用方的返回集合变宽）；全仓没有一格钉 -2，这次换掉。
        HErr::Io(e) => {
            crate::log_info!("abi: 块设备失败（{}）⇒ -7 EIO", e.tag());
            E_IO
        }
        #[cfg(feature = "fs-open")]
        HErr::Vfs(e) => {
            let r = vfs_err_ret(e);
            crate::log_info!("abi: VFS 拒绝 成因={} ret={}", e.tag(), r);
            r
        }
    }
}

/// `SYS_FILE_READ`：rdi=句柄，rsi=用户缓冲，rdx=长度。长度是用户给的数：先判形状再碰盘。
/// 读是**分块**的（一块一个扇区）：表锁不在盘 I/O 内，复制失败时票作废、游标一格不动。
#[cfg(feature = "handles")]
/// 12：建一个 VMO 并把创建者那一份引用**交给句柄**（所以 refs 最终是 1，不是 2）。
#[cfg(feature = "handles")]
/// 同上：分派器不该替每个号背自己的缓冲（`sys_file_read` 的落盘块、`sys_process_start` 的
/// StartupInfo 页、`sys_object_wait` 的等待格……）。整批内联时它的序言峰值实测 10,584 字节，
/// 逐号拆开后降到只剩分派本身。
// ---------------------------------------------------------------- 64/65/66（ADR-177 切片 2b）

/// 64：`mmap` —— 匿名映射。`rdi`=长度（字节）、`rsi`=flags、`rdx`=建议 VA（0=内核挑）。
///
/// 返回映射起始 VA（页对齐）；失败返回负的错误码。
///
/// ## flags（与 14 号同一套位，便于调用方只记一次）
///
/// | 位 | 含义 | 今天 |
/// | --- | --- | --- |
/// | bit0 | 可写 | 支持 |
/// | bit1 | 可执行 | **拒**（匿名页可执行 = 把 W^X 拆了，ADR-070） |
///
/// ## 为什么只做匿名
///
/// 文件/VMO 的映射已经有 14 号（`SYS_ASPACE_MAP`），它走句柄、走 VMO，语义完整。
/// 这里补的是**没有句柄**的那一半：调用方只想要一块可写内存。
/// 两件事分开写而不是给 14 号加 flag，是因为 14 号的返回集合已经被判定行钉住
/// （ADR-106 §3：旧号的返回集合一个字不改）。
///
/// ## 容量（如实说，不粉饰）
///
/// 惰性区间表是 `MAX_LAZY_REGIONS = 8` 格、每格 `MAX_LAZY_PAGES = 16` 页（64 KiB）。
/// 超出返回 `E_EXHAUSTED`。这个上限是 ADR-067 定的，不是本切片引入的；
/// 它是「够用一轮接缝」的容量，不是产品容量——要扩得另开 ADR。
#[cfg(feature = "handles")]
fn sys_mmap(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(_owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let len = frame.rdi;
    if len == 0 {
        return E_INVALID;
    }
    // 长度向上取整到页；溢出即拒（不 saturating：那会把一个荒谬的长度变成一个正常长度）
    let Some(pages_u64) = len.checked_add(mm::PAGE as u64 - 1).map(|v| v / mm::PAGE as u64) else {
        return E_INVALID;
    };
    let Ok(pages) = usize::try_from(pages_u64) else { return E_INVALID };
    if pages == 0 || pages > mm::MAX_LAZY_PAGES {
        // 超上限明确报 -6（表/名额耗尽），不是 -1（参数错）——
        // 调用方看到 -1 会去检查自己的长度，而真相是这张表就这么大。
        return E_EXHAUSTED;
    }
    // 可执行位拒：匿名页给 X 等于允许运行**刚写进去的字节**，那是 W^X 的反面
    if frame.rsi & 2 != 0 {
        return E_DENIED;
    }
    // 建议 VA：今天只接受 0（内核挑）。非 0 明确拒，不静默忽略——
    // 静默忽略会让调用方以为自己拿到了指定地址（同 14 号「要么原样拿到、要么明确拒绝」）。
    if frame.rdx != 0 {
        return E_NOT_SUPPORTED;
    }
    // **ADR-730**：记下归属任务 —— 退出时由 `lazy_release_task` 收回。
    let task_gi = crate::sched::current_of(crate::arch::x86_64::cpu::self_slot()) as u32;
    let Some(h) = mm::lazy_new_tagged(pages, crate::vmo::MOD_VMO, task_gi) else {
        return E_EXHAUSTED;
    };
    let Some(base) = h.base() else {
        return E_IO;
    };
    // 柄交给「表」持有：mmap 的 VA 是调用方的，munmap 用 lazy_free_at 按 VA 找回。
    // forget 掉柄是因为 Drop 会释放区间，而我们要让它活到 munmap。
    core::mem::forget(h);
    MMAP_CALLS.fetch_add(1, Ordering::Relaxed);
    MMAP_PAGES.fetch_add(pages as u64, Ordering::Relaxed);
    base
}

/// 121：`mmap_file` —— 文件背/固定 VA 映射（ADR-894，S2.5c 前置）。
///
/// rdi=文件句柄（RIGHT_READ；`u64::MAX`=匿名清零）、rsi=页对齐文件偏移、
/// rdx=长度（字节，向上圆整到页）、r10=prot（bit0=W、bit1=X）、r8=addr（0=内核发，
/// 非 0=固定 VA，复用 14 号保留链，冲突明确拒）。
///
/// 与 64 号的分工：64 号只做匿名惰性（返回集合钉死，ADR-106 §3/ADR-177）；
/// 121 号做文件背＋固定 VA＋可执行（文件背 RX，匿名 X 仍拒，W^X 由 PageFlags
/// 构造期兜底）。内容在 **syscall 上下文预填**（故障路径不读盘，ADR-894 §一.5），
/// 登记进惰性表（prot/group），munmap 按组整收、退出按 task 回收。
///
/// fd 位置不变：票内私有游标重定位（ReadTicket::reposition），映射完 abort 弃票。
#[cfg(all(feature = "handles", feature = "mmap-file"))]
fn sys_mmap_file(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let len = frame.rdx;
    if len == 0 {
        return E_INVALID;
    }
    let Some(pages_u64) = len.checked_add(mm::PAGE as u64 - 1).map(|v| v / mm::PAGE as u64) else {
        return E_INVALID;
    };
    let Ok(pages) = usize::try_from(pages_u64) else { return E_INVALID };
    if pages == 0 || pages > mm::MAX_FILE_GROUP_PAGES {
        return E_EXHAUSTED;
    }
    let prot = frame.r10;
    if prot & !3 != 0 {
        return E_INVALID;
    }
    let anon = frame.rdi == u64::MAX;
    // 匿名 X 仍拒（ADR-070 W^X）；文件背 X 由内核 read+copy＋封存保住安全理由。
    if anon && prot & 2 != 0 {
        return E_DENIED;
    }
    if prot & 3 == 3 {
        return E_DENIED; // W+X（PageFlags::new 同拒，这里先拒给明确错误码）
    }
    let addr = frame.r8;
    if addr != 0 && addr % mm::PAGE as u64 != 0 {
        return E_INVALID;
    }
    let task_gi = crate::sched::current_of(crate::arch::x86_64::cpu::self_slot()) as u32;
    let err_map = |e: mm::LazyFileErr| -> u64 {
        match e {
            mm::LazyFileErr::Invalid => E_INVALID,
            mm::LazyFileErr::VaConflict => E_NOT_SUPPORTED,
            mm::LazyFileErr::Exhausted => E_EXHAUSTED,
            mm::LazyFileErr::Fill | mm::LazyFileErr::Map => E_IO,
        }
    };
    if anon {
        return match mm::lazy_new_file_group(pages, crate::vmo::MOD_VMO, task_gi, prot as u16, addr, None) {
            Ok(base) => {
                MMAP_FILE_CALLS.fetch_add(1, Ordering::Relaxed);
                MMAP_FILE_PAGES.fetch_add(pages as u64, Ordering::Relaxed);
                base
            }
            Err(e) => err_map(e),
        };
    }
    let off = frame.rsi;
    if off % mm::PAGE as u64 != 0 {
        return E_INVALID;
    }
    let h = crate::capability::handle::Handle(frame.rdi);
    let mut ticket = match crate::capability::handle::begin_read(h, owner) {
        Ok(t) => t,
        Err(e) => return handle_err(e),
    };
    let size = ticket.size() as u64;
    let size_rounded = (size + mm::PAGE as u64 - 1) & !(mm::PAGE as u64 - 1);
    // 偏移越 EOF / 长度超圆整后文件尾 → 拒（ADR-409 BeyondEof 语义；末页不足零填）。
    if size == 0 || off >= size_rounded || off + len > size_rounded {
        crate::capability::handle::abort(ticket);
        return E_INVALID;
    }
    let disk = crate::filesystem::vfs::AhciDisk { port: ticket.port() };
    let part = ticket.partition();
    let repos = match part {
        None => ticket.reposition(&disk, off as u32),
        Some(p) => ticket.reposition(&crate::filesystem::vfs::PartitionView { inner: &disk, part: p }, off as u32),
    };
    if repos.is_err() {
        crate::capability::handle::abort(ticket);
        return E_IO;
    }
    // 内容提供者：顺序读票内游标（已重定位到 off），末页不足零填。
    // mm 不认识文件系统（依赖倒置）；读盘在 mm 锁外（syscall 上下文）。
    let mut fill = |buf: &mut [u8]| -> bool {
        let r = match part {
            None => ticket.read_chunk(&disk, buf),
            Some(p) => ticket.read_chunk(&crate::filesystem::vfs::PartitionView { inner: &disk, part: p }, buf),
        };
        match r {
            Ok(n) => {
                for b in &mut buf[n..] {
                    *b = 0;
                }
                true
            }
            Err(_) => false,
        }
    };
    let res = mm::lazy_new_file_group(pages, crate::vmo::MOD_VMO, task_gi, prot as u16, addr, Some(&mut fill));
    // 弃票不回写游标：fd 位置不变（Linux mmap 语义）。
    crate::capability::handle::abort(ticket);
    match res {
        Ok(base) => {
            MMAP_FILE_CALLS.fetch_add(1, Ordering::Relaxed);
            MMAP_FILE_PAGES.fetch_add(pages as u64, Ordering::Relaxed);
            base
        }
        Err(e) => err_map(e),
    }
}

/// 65：`munmap` —— 释放 64 号返回的那段。`rdi`=VA。
///
/// **不校验长度**：惰性区间的粒度是整段（ADR-067 决策 1），部分释放会把
/// 「哪几页填充过」这件事拆成两半，而表里没有第二份记录。所以只收 VA，整段释放。
/// 传长度会被忽略——这一点写在这里而不是静默吞掉，因为它是一个**语义选择**。
#[cfg(feature = "handles")]
fn sys_munmap(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(_owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    if frame.rdi == 0 {
        return E_INVALID;
    }
    if mm::lazy_free_at(frame.rdi) {
        MMUNMAP_CALLS.fetch_add(1, Ordering::Relaxed);
        0
    } else {
        // 不是惰性区间：明确报 -8（找不到），不是 -1。
        // 调用方看到 -8 知道「这段不是我 mmap 来的」，看到 -1 会去查参数。
        E_NOT_FOUND
    }
}

/// 66：`mprotect` —— 改一段惰性区间的权限。`rdi`=VA、`rsi`=长度、`rdx`=新 flags。
///
/// ## 今天支持的范围（如实说）
///
/// 只支持「可写 → 只读」与「只读 → 可写」两种，且**只对已填充的页**生效。
/// 未填充的页是「还不存在」，给它改权限没有意义（它下次缺页时会按当时的 flags 建）。
///
/// **只读化之后写入会触发 COW 吗**：会。这正是切片 2 落的机制——降权后 `cow_try`
/// 发现引用计数是 1，原地恢复可写、不分配新帧。所以 mprotect 在这里是 COW 的**第一个真实消费者**。
#[cfg(feature = "handles")]
fn sys_mprotect(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(_owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let va = frame.rdi;
    let len = frame.rsi;
    if va == 0 || len == 0 {
        return E_INVALID;
    }
    // 可执行位今天拒（同 mmap）
    if frame.rdx & 2 != 0 {
        return E_DENIED;
    }
    let writable = frame.rdx & 1 != 0;
    let Some((_slot, base, pages)) = mm::lazy_find(va) else {
        // ADR-894 片 b：非惰性映射（rt 14 号铺的 VMO 段，ld.so RELRO 的目标）
        // 走 AS-aware 直接 PTE 修改兜底。
        let n = mm::mprotect_range(va, len, writable);
        if n == 0 {
            return E_NOT_FOUND;
        }
        MPROTECT_CALLS.fetch_add(1, Ordering::Relaxed);
        return n as u64;
    };
    // 区间必须整段覆盖：部分 mprotect 要拆区间，而表里没有拆分记录（同 munmap 的理由）
    let want_end = match va.checked_add(len) {
        Some(e) => e,
        None => return E_INVALID,
    };
    let have_end = base + pages as u64 * mm::PAGE as u64;
    if va != base || want_end != have_end {
        return E_NOT_SUPPORTED;
    }
    let n = mm::lazy_protect(base, writable);
    if n == 0 && pages != 0 {
        // 一页都没改：区间里全是未填充页，或者页表改失败。
        // 报 0 会让调用方以为成功，所以报 -15（本构建不支持这种形状）。
        return E_NOT_SUPPORTED;
    }
    MPROTECT_CALLS.fetch_add(1, Ordering::Relaxed);
    n as u64
}
// ---------------------------------------------------------------- 70/71（ADR-177 文件族）

/// 可写卷根目录文件名：`/NAME` 保留旧行为，`/w/NAME` 与 22 号挂载表对称。
#[cfg(all(feature = "handles", feature = "fs-open", feature = "fs-rw"))]
fn writable_root_name(path: &str) -> Result<&str, u64> {
    if path == "/w" {
        return Err(E_NOT_SUPPORTED);
    }
    let name = path.strip_prefix("/w/").or_else(|| path.strip_prefix('/')).ok_or(E_INVALID)?;
    if name.is_empty() || name.contains('/') {
        return Err(E_NOT_SUPPORTED);
    }
    Ok(name)
}

/// 70：`fs_create` —— 在可写卷上建一个**空文件**（size 0）。
///
/// `rdi`=路径、`rsi`=路径长 → 成功返回 0。
///
/// ## 为什么返回 0 而不是句柄
///
/// ADR-118 原意是「返回带 RIGHT_READ|RIGHT_WRITE 的句柄」。这里改成返回 0：
/// 句柄要把 `VfsFile` 塞进全局 16 格表，而 `create` 的调用方下一步必然是 `open`
/// （它自己就是那条路径）。给一个句柄等于**让调用方多持一个槽却不用它**，
/// 而那张表是全系统共用的 16 格（AGENTS.md 已列为脆性）。
/// 少一个句柄，少一处泄漏可能。
///
/// ## 只写可写卷
///
/// 走 `fs_rw::mount()` 那一份（口 4）。只读卷上回 `-15`（本构建不支持写）。
#[cfg(all(feature = "handles", feature = "fs-open", feature = "fs-rw"))]
fn sys_fs_create(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let len = frame.rsi as usize;
    if len == 0 {
        return E_INVALID;
    }
    if len > crate::filesystem::vfs_ro::PATH_MAX {
        return E_TOO_LONG;
    }
    if crate::sched::current_identity().is_none() {
        return E_BAD_HANDLE;
    }
    let mut buf = [0u8; crate::filesystem::vfs_ro::PATH_MAX];
    match copy_from_user(frame.rdi, &mut buf[..len]) {
        Ok(n) if n == len => {}
        Ok(_) => return E_FAULT,
        Err(e) => {
            BAD_PTRS.fetch_add(1, Ordering::Relaxed);
            return ptr_err_to_ret(e);
        }
    }
    let Ok(path) = core::str::from_utf8(&buf[..len]) else {
        return E_INVALID;
    };
    let name = match writable_root_name(path) {
        Ok(name) => name,
        Err(e) => return e,
    };
    let Some(_fsw) = crate::filesystem::fsw_lock::lock() else { return E_EXHAUSTED };
    let fs = match crate::filesystem::fs_rw::mount() {
        Ok(f) => f,
        Err(_) => return E_IO,
    };
    let bpb = fs.bpb();
    let root = fs.root();
    match crate::filesystem::vfs_ro::create_in_dir(crate::filesystem::fs_rw::disk(), &bpb, root.first_cluster, name.as_bytes()) {
        Ok(_) => {
            FS_CREATE_CALLS.fetch_add(1, Ordering::Relaxed);
            0
        }
        Err(crate::filesystem::vfs_ro::VfsError::BadName) => E_INVALID,
        Err(crate::filesystem::vfs_ro::VfsError::AlreadyExists) => E_INVALID,
        Err(crate::filesystem::vfs_ro::VfsError::DirFull) => E_EXHAUSTED,
        Err(crate::filesystem::vfs_ro::VfsError::IsDir) => E_IS_DIR,
        Err(e) => vfs_err_ret(e),
    }
}

/// 71：`fs_unlink` —— 删一个文件。`rdi`=路径、`rsi`=路径长 → 成功返回 0。
///
/// 目录项先落盘、再放簇链（顺序在 `unlink_in_dir` 里写明了理由）。
#[cfg(all(feature = "handles", feature = "fs-open", feature = "fs-rw"))]
fn sys_fs_unlink(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let len = frame.rsi as usize;
    if len == 0 {
        return E_INVALID;
    }
    if len > crate::filesystem::vfs_ro::PATH_MAX {
        return E_TOO_LONG;
    }
    if crate::sched::current_identity().is_none() {
        return E_BAD_HANDLE;
    }
    let mut buf = [0u8; crate::filesystem::vfs_ro::PATH_MAX];
    match copy_from_user(frame.rdi, &mut buf[..len]) {
        Ok(n) if n == len => {}
        Ok(_) => return E_FAULT,
        Err(e) => {
            BAD_PTRS.fetch_add(1, Ordering::Relaxed);
            return ptr_err_to_ret(e);
        }
    }
    let Ok(path) = core::str::from_utf8(&buf[..len]) else {
        return E_INVALID;
    };
    let name = match writable_root_name(path) {
        Ok(name) => name,
        Err(e) => return e,
    };
    let Some(_fsw) = crate::filesystem::fsw_lock::lock() else { return E_EXHAUSTED };
    let fs = match crate::filesystem::fs_rw::mount() {
        Ok(f) => f,
        Err(_) => return E_IO,
    };
    let bpb = fs.bpb();
    let root = fs.root();
    match crate::filesystem::vfs_ro::unlink_in_dir(crate::filesystem::fs_rw::disk(), &bpb, root.first_cluster, name.as_bytes()) {
        Ok(()) => {
            FS_UNLINK_CALLS.fetch_add(1, Ordering::Relaxed);
            0
        }
        Err(crate::filesystem::vfs_ro::VfsError::NotFound) => E_NOT_FOUND,
        Err(crate::filesystem::vfs_ro::VfsError::BadName) => E_INVALID,
        Err(crate::filesystem::vfs_ro::VfsError::IsDir) => E_IS_DIR,
        Err(crate::filesystem::vfs_ro::VfsError::Busy) => E_DENIED,
        Err(e) => vfs_err_ret(e),
    }
}

/// 80：按路径追加到根目录下已存在文件。单次 ≤512 B，先拷后锁。

/// 98: fsync(handle) - commit Aurora write buffer immediately (ADR-752).
/// Only Aurora writable file handles; others return E_INVALID.
#[cfg(all(feature = "handles", feature = "fs-open", feature = "aurorafs-rw"))]
#[inline(never)]
fn sys_fsync(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let h = crate::capability::handle::Handle(frame.rdi);
    let Some((port, part, path, path_len)) = crate::capability::handle::aurora_writable_handle_route(h, owner) else { return E_INVALID };
    if fso_ns::fsync_aurora_path_on(port, part, &path[..path_len]) { 0 } else { E_IO }
}
#[cfg(not(all(feature = "handles", feature = "fs-open", feature = "aurorafs-rw")))]
#[inline(never)]
fn sys_fsync(_frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 { E_NOSYS }

// ===================== ADR-885（S1.2）：`*at` 命名空间 syscall（104–109） =====================
// 模块别名 import（`as` 后短名不以 `::` 结尾，不增加 ADR-044 环内棘轮站点）
#[cfg(all(feature = "handles", feature = "fs-open", feature = "aurorafs-rw"))]
use crate::{filesystem as fsys_ns_root};
#[cfg(all(feature = "handles", feature = "fs-open", feature = "aurorafs-rw"))]
use crate::{capability as cap_ns_root};
#[cfg(all(feature = "handles", feature = "fs-open", feature = "aurorafs-rw"))]
use crate::{arch as ar_ns_root};
#[cfg(all(feature = "handles", feature = "fs-open", feature = "aurorafs-rw"))]
use fsys_ns_root::{fs_open as fso_ns, root_arg as ra_ns, aurorafs as au_ns_root};
#[cfg(all(feature = "handles", feature = "fs-open", feature = "aurorafs-rw"))]
use au_ns_root::{NsError as NsErrAt};
#[cfg(all(feature = "handles", feature = "fs-open", feature = "aurorafs-rw"))]
use cap_ns_root::{handle as hmod_ns};
#[cfg(all(feature = "handles", feature = "fs-open", feature = "aurorafs-rw"))]
use ar_ns_root::{x86_64 as ar_ns_x86};
#[cfg(all(feature = "handles", feature = "fs-open", feature = "aurorafs-rw"))]
use ar_ns_x86::{trap as ar_ns_trap};
#[cfg(all(feature = "handles", feature = "fs-open", feature = "aurorafs-rw"))]
use ar_ns_trap::{TrapFrame as TrapAt};

#[cfg(all(feature = "handles", feature = "fs-open", feature = "aurorafs-rw"))]
const AT_FDCWD: u64 = (-100i64) as u64;

#[cfg(all(feature = "handles", feature = "fs-open", feature = "aurorafs-rw"))]
fn ns_err_ret(e: NsErrAt) -> u64 {
    match e {
        NsErrAt::BadPath => E_INVALID,
        NsErrAt::TooLong => E_TOO_LONG,
        NsErrAt::NotFound => E_NOT_FOUND,
        NsErrAt::Exists => E_EXISTS,
        NsErrAt::IsDir => E_IS_DIR,
        NsErrAt::TooLarge => E_TOO_BIG,
        NsErrAt::NoSpace => E_NOSPACE,
        NsErrAt::Unsupported => E_NOT_SUPPORTED,
        NsErrAt::CrossDevice => E_CROSS_DEV,
        NsErrAt::Io => E_IO,
    }
}

/// 解析 dirfd + 用户路径字节为 VFS 完整路径字节（绝对路径忽略 dirfd；相对路径基于 Aurora 目录句柄）。
#[cfg(all(feature = "handles", feature = "fs-open", feature = "aurorafs-rw"))]
fn resolve_at_user_path(dirfd: u64, ptr: u64, len: usize, out: &mut [u8]) -> Result<usize, u64> {
    if len == 0 || len > 256 {
        return Err(if len == 0 { E_INVALID } else { E_TOO_LONG });
    }
    let mut raw = [0u8; 256];
    if len > raw.len() {
        return Err(E_TOO_LONG);
    }
    match copy_from_user(ptr, &mut raw[..len]) {
        Ok(n) if n == len => {}
        _ => return Err(E_FAULT),
    }
    let joined = if raw[0] == b'/' {
        ra_ns::join_at_path(None, &raw[..len], out)
    } else {
        if dirfd == AT_FDCWD {
            // ADR-903：相对路径相对当前进程 cwd；归一化（含 `..`）由同一纯函数完成。
            let mut cwd = [0u8; 256];
            let clen = crate::proc::current_cwd(&mut cwd);
            let mut tmp = [0u8; 512];
            let n = ra_ns::join_at_path(Some(&cwd[..clen]), &raw[..len], &mut tmp)
                .map_err(|_| E_INVALID)?;
            if n > out.len() { return Err(E_TOO_LONG); }
            out[..n].copy_from_slice(&tmp[..n]);
            return Ok(n);
        }
        let Some(owner) = crate::sched::current_identity() else { return Err(E_BAD_HANDLE) };
        match hmod_ns::aurora_dir_vfs_base_for_fd(hmod_ns::Handle(dirfd), owner) {
            hmod_ns::AtDirFdBase::Base(base, blen) => {
                // 路径基串长度受 128 限制；拼接交给纯函数，结果写进 256B 临时区再拷回 out
                let mut tmp = [0u8; 512];
                let n = ra_ns::join_at_path(Some(&base[..blen]), &raw[..len], &mut tmp)
                    .map_err(|_| E_INVALID)?;
                if n > out.len() { return Err(E_TOO_LONG); }
                out[..n].copy_from_slice(&tmp[..n]);
                return Ok(n);
            }
            hmod_ns::AtDirFdBase::NotDir => return Err(E_NOT_DIR),
            hmod_ns::AtDirFdBase::OtherFsDir => return Err(E_NOT_SUPPORTED),
            hmod_ns::AtDirFdBase::BadHandle => return Err(E_BAD_HANDLE),
        }
    };
    match joined {
        Ok(n) if n <= out.len() => Ok(n),
        Ok(_) => Err(E_TOO_LONG),
        Err(_) => Err(E_INVALID),
    }
}

#[cfg(all(feature = "handles", feature = "fs-open"))]
#[inline(never)]
/// ADR-903：`getcwd(buf, size)`。路径最大 256 字节，要求 `size >= len+1`。
fn sys_getcwd(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let size = frame.rsi as usize;
    if size == 0 {
        return E_INVALID;
    }
    let mut cwd = [0u8; crate::proc::CWD_MAX];
    let n = crate::proc::current_cwd(&mut cwd);
    if n == 0 || n > cwd.len() {
        return E_IO;
    }
    let need = n + 1;
    if size < need {
        return E_TOO_LONG;
    }
    let mut tmp = [0u8; crate::proc::CWD_MAX + 1];
    tmp[..n].copy_from_slice(&cwd[..n]);
    tmp[n] = 0;
    match copy_to_user(&tmp[..need], frame.rdi) {
        Ok(k) if k == need => need as u64,
        Ok(_) => {
            BAD_PTRS.fetch_add(1, Ordering::Relaxed);
            E_FAULT
        }
        Err(e) => {
            BAD_PTRS.fetch_add(1, Ordering::Relaxed);
            ptr_err_to_ret(e)
        }
    }
}

#[cfg(all(feature = "handles", feature = "fs-open"))]
#[inline(never)]
/// ADR-903：`chdir(ptr, len)`。绝对路径忽略 cwd；相对路径基于当前 cwd 归一化。
/// 先按真实挂载解析并确认目标是目录，再提交 cwd；失败不改旧 cwd。
fn sys_chdir(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let len = frame.rsi as usize;
    if len == 0 {
        return E_INVALID;
    }
    if len > crate::proc::CWD_MAX {
        return E_TOO_LONG;
    }
    let mut raw = [0u8; crate::proc::CWD_MAX];
    match copy_from_user(frame.rdi, &mut raw[..len]) {
        Ok(n) if n == len => {}
        Ok(_) => {
            BAD_PTRS.fetch_add(1, Ordering::Relaxed);
            return E_FAULT;
        }
        Err(e) => {
            BAD_PTRS.fetch_add(1, Ordering::Relaxed);
            return ptr_err_to_ret(e);
        }
    }
    let mut joined = [0u8; crate::proc::CWD_MAX];
    let n = if raw[0] == b'/' {
        match crate::filesystem::root_arg::join_at_path(None, &raw[..len], &mut joined) {
            Ok(n) => n,
            Err(_) => return E_INVALID,
        }
    } else {
        let mut cwd = [0u8; crate::proc::CWD_MAX];
        let clen = crate::proc::current_cwd(&mut cwd);
        match crate::filesystem::root_arg::join_at_path(Some(&cwd[..clen]), &raw[..len], &mut joined) {
            Ok(n) => n,
            Err(_) => return E_INVALID,
        }
    };
    let Ok(pathstr) = core::str::from_utf8(&joined[..n]) else { return E_INVALID };
    let opened = {
        #[cfg(feature = "fs-rw")]
        let _fsw = match crate::filesystem::fsw_lock::lock() {
            Some(g) => g,
            None => return E_EXHAUSTED,
        };
        crate::filesystem::fs_open::open(pathstr, 0)
    };
    use crate::filesystem::fs_open::Opened;
    match opened {
        Ok(Opened::Dir { .. }) => {}
        #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
        Ok(Opened::AuroraDir { .. }) => {}
        Ok(_) => return E_NOT_DIR,
        Err(e) => return vfs_err_ret(e),
    }
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let pid = crate::sched::proc_id_of(owner.0);
    if pid == crate::proc::NO_PROC {
        return E_BAD_HANDLE;
    }
    match crate::proc::proc_set_cwd(pid, &joined[..n]) {
        Ok(()) => 0,
        Err(crate::proc::ProcError::NoMem) => E_EXHAUSTED,
        Err(crate::proc::ProcError::InvalidArgument) => E_TOO_LONG,
        Err(_) => E_BAD_HANDLE,
    }
}

#[cfg(all(feature = "handles", feature = "fs-open", feature = "aurorafs-rw"))]
fn sys_openat(frame: &TrapAt) -> u64 {
    let mut path = [0u8; 256];
    let n = match resolve_at_user_path(frame.rdi, frame.rsi, frame.rdx as usize, &mut path) {
        Ok(n) => n,
        Err(e) => return e,
    };
    open_vfs_path_bytes(&path[..n], frame.r10)
}

#[cfg(all(feature = "handles", feature = "fs-open", feature = "aurorafs-rw"))]
fn sys_mkdirat(frame: &TrapAt) -> u64 {
    let mut path = [0u8; 256];
    let n = match resolve_at_user_path(frame.rdi, frame.rsi, frame.rdx as usize, &mut path) {
        Ok(n) => n,
        Err(e) => return e,
    };
    match fso_ns::aurora_ns_vfs_op(1, &path[..n], b"", 0) {
        Ok(_) => 0,
        Err(e) => ns_err_ret(e),
    }
}

#[cfg(all(feature = "handles", feature = "fs-open", feature = "aurorafs-rw"))]
fn sys_renameat(frame: &TrapAt) -> u64 {
    let mut oldp = [0u8; 256];
    let mut newp = [0u8; 256];
    let on = match resolve_at_user_path(frame.rdi, frame.rsi, frame.rdx as usize, &mut oldp) {
        Ok(n) => n,
        Err(e) => return e,
    };
    let nn = match resolve_at_user_path(frame.r10, frame.r8, frame.r9 as usize, &mut newp) {
        Ok(n) => n,
        Err(e) => return e,
    };
    match fso_ns::aurora_ns_vfs_op(2, &oldp[..on], &newp[..nn], 0) {
        Ok(_) => 0,
        Err(e) => ns_err_ret(e),
    }
}

#[cfg(all(feature = "handles", feature = "fs-open", feature = "aurorafs-rw"))]
fn sys_unlinkat(frame: &TrapAt) -> u64 {
    let mut path = [0u8; 256];
    let n = match resolve_at_user_path(frame.rdi, frame.rsi, frame.rdx as usize, &mut path) {
        Ok(n) => n,
        Err(e) => return e,
    };
    match fso_ns::aurora_ns_vfs_op(3, &path[..n], b"", 0) {
        Ok(_) => 0,
        Err(e) => ns_err_ret(e),
    }
}

#[cfg(all(feature = "handles", feature = "fs-open", feature = "aurorafs-rw"))]
fn sys_truncate(frame: &TrapAt) -> u64 {
    let mut path = [0u8; 256];
    let n = match resolve_at_user_path(AT_FDCWD, frame.rdi, frame.rsi as usize, &mut path) {
        Ok(n) => n,
        Err(e) => return e,
    };
    match fso_ns::aurora_ns_vfs_op(4, &path[..n], b"", frame.rdx) {
        Ok(_) => 0,
        Err(e) => ns_err_ret(e),
    }
}

#[cfg(all(feature = "handles", feature = "fs-open", feature = "aurorafs-rw"))]
fn sys_ftruncate(frame: &TrapAt) -> u64 {
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let Some((_port, raw_path, raw_len)) = hmod_ns::aurora_writable_handle_path(hmod_ns::Handle(frame.rdi), owner) else {
        return E_INVALID;
    };
    let mut vfs = [0u8; 256];
    let pref = b"/aurora";
    if pref.len() + raw_len > vfs.len() {
        return E_TOO_LONG;
    }
    vfs[..pref.len()].copy_from_slice(pref);
    vfs[pref.len()..pref.len() + raw_len].copy_from_slice(&raw_path[..raw_len]);
    match fso_ns::aurora_ns_vfs_op(4, &vfs[..pref.len() + raw_len], b"", frame.rsi) {
        Ok(_) => 0,
        Err(e) => ns_err_ret(e),
    }
}

#[cfg(all(feature = "handles", feature = "fs-open", feature = "fs-rw"))]
fn sys_file_append(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let plen = frame.rsi as usize;
    let dlen = frame.r10 as usize;
    if plen == 0 || dlen == 0 {
        return E_INVALID;
    }
    if plen > crate::filesystem::vfs_ro::PATH_MAX {
        return E_TOO_LONG;
    }
    if dlen > crate::filesystem::vfs::SECTOR_BYTES {
        return E_TOO_LONG;
    }
    if crate::sched::current_identity().is_none() {
        return E_BAD_HANDLE;
    }
    let mut pbuf = [0u8; crate::filesystem::vfs_ro::PATH_MAX];
    match copy_from_user(frame.rdi, &mut pbuf[..plen]) {
        Ok(n) if n == plen => {}
        Ok(_) => return E_FAULT,
        Err(e) => {
            BAD_PTRS.fetch_add(1, Ordering::Relaxed);
            return ptr_err_to_ret(e);
        }
    }
    let Ok(path) = core::str::from_utf8(&pbuf[..plen]) else {
        return E_INVALID;
    };
    let name = match writable_root_name(path) {
        Ok(name) => name,
        Err(e) => return e,
    };
    let mut dbuf = [0u8; crate::filesystem::vfs::SECTOR_BYTES];
    match copy_from_user(frame.rdx, &mut dbuf[..dlen]) {
        Ok(n) if n == dlen => {}
        Ok(_) => return E_FAULT,
        Err(e) => {
            BAD_PTRS.fetch_add(1, Ordering::Relaxed);
            return ptr_err_to_ret(e);
        }
    }
    let Some(_fsw) = crate::filesystem::fsw_lock::lock() else { return E_EXHAUSTED };
    let fs = match crate::filesystem::fs_rw::mount() {
        Ok(f) => f,
        Err(_) => return E_IO,
    };
    let (bpb, root) = (fs.bpb(), fs.root());
    match crate::filesystem::vfs_ro::append_in_dir(
        crate::filesystem::fs_rw::disk(), &bpb, root.first_cluster, name.as_bytes(), &dbuf[..dlen],
    ) {
        Ok(n) => {
            FS_APPEND_CALLS.fetch_add(1, Ordering::Relaxed);
            n as u64
        }
        Err(crate::filesystem::vfs_ro::VfsError::NotFound) => E_NOT_FOUND,
        Err(crate::filesystem::vfs_ro::VfsError::IsDir) => E_IS_DIR,
        Err(crate::filesystem::vfs_ro::VfsError::BadName) => E_INVALID,
        Err(e) => vfs_err_ret(e),
    }
}
// ---------------------------------------------------------------- 67/68/69（ADR-177 信号族）

/// 信号帧在用户栈上的布局：**整份 `TrapFrame` + 一个魔数**。
///
/// 魔数在**最高地址**（压栈顺序：先压 frame，再压魔数，所以 rsp 指向魔数）。
/// 为什么需要它：`sigreturn` 要从用户给的 rsp 读回一份 184 字节的上下文，
/// 而用户可以把 rsp 指到任何地方。魔数让「这看起来像一份信号帧」变成一个**可判**的事，
/// 而不是「读回来什么都信」。没有它，一个野 rsp 会让内核按垃圾值 `iretq`——
/// 那是把用户态的错误变成内核的任意跳转。
const SIG_MAGIC: u64 = 0x5149_4746_5241_4D45; // "QIGFRAME"
/// ADR-877 v2 信号帧第二魔数（防止把无元数据的旧帧/野数据当新帧恢复）。
const SIG_META_MAGIC: u64 = 0x5149_4746_4D45_5441; // "QIGFMETA"
/// 信号帧 v2 总字节数：`TrapFrame`(184)+`SIG_MAGIC`(8)+`SIG_META_MAGIC`(8)
/// +`saved_active`(8)+`saved_mask`(8)+`frame_flags`(8) = 224（16 字节对齐）。
const SIG_FRAME_TOTAL: u64 = 224;
/// v2 帧 `frame_flags` 的 bit0：本帧压在备用信号栈上。
const SIGFRAME_ON_ALT: u64 = 1;
/// 旧代码/测试与 `TrapFrame` 真实尺寸对账用；变化必须显式拒而不是静默读错。
const SIG_TRAPFRAME_BYTES: u64 = 184;

/// 在 ring3 返回路径上投递一个待处理信号。**返回 true = 已经改好 frame，直接 iretq**。
///
/// **屏蔽字（ADR-858）**：取信号走 `signal::take_pending`，它只在未被 `sigmask` 屏蔽的
/// 待处理位里取最低一位。被屏蔽的信号留在 pending 里不取走、不计数；解除屏蔽后的
/// 下一次返回路径再投递。没有可投递的信号时返回 false，frame 原样不动。
///
/// **默认动作表（ADR-869/876）**：没有 handler（或取走后 handler 被清 0）时按
/// `sigdefault::default_action` 执行：`Ignore` 消费并计 `IGNORED`；`Terminate`/`Core`
/// 按 `exit_code(signo)` 终止当前任务（`park_fields`，不回到用户态）；`Stop` 把当前任务
/// 停进 `Blocked(STOP_TOKEN)` 并计 `STOPPED`、返回 true（由紧随其后的 `preempt_point` 换出）；
/// `Continue` 消费并计 `CONTINUED`（SIGCONT 的继续语义已在 `raise` 完成）。
///
/// ## 信号嵌套与备用栈（ADR-877）
///
/// 普通信号不再因为 `active_of != 0` 早退：handler 内可再投递未屏蔽信号。每层信号帧
/// 是 224 字节 v2 帧（见上方常量），内嵌进入 handler 前的 `saved_active` 与
/// `saved_mask`；`sigreturn` 用它们恢复嵌套链。没有 `SA_NODEFER` 时投递自动把当前
/// 信号位并入 mask；有 `SA_ONSTACK` 且备用栈已启用、当前 rsp 不在备用栈内时，把帧压到
/// 备用栈顶部（已在备用栈上则沿当前 rsp 向下，不覆盖外层帧）。
///
/// ## 调用前提（由 `trap.rs` 保证）
///
/// 来自 ring3（内核任务没有信号）。`SIGKILL`(9) 仍在最前面单独消费：ADR-874 起
/// handler-active 时也立即按默认动作终止，不依赖 18/29 的超时兜底。
///
/// ## 失败处置
///
/// 栈空间不足或压栈失败（普通栈/备用栈不可写）⇒ **丢弃这个信号 + 计数 + 返回 false**，
/// frame 与 mask/active 原样不动，任务继续跑。不杀任务：投递失败是内核这边的条件
/// 不满足，不是这个任务做错了什么。
pub fn deliver(frame: &mut crate::arch::x86_64::trap::TrapFrame) -> bool {
    use crate::sched::sigdefault::{Action, default_action, exit_code};
    use crate::sched::signal::{
        SA_NODEFER, SA_ONSTACK, SS_DISABLE, active_of, altstack_of, flags_of, handler_of,
        mask_of, note_default_ignored, note_default_terminated, note_delivered, note_dropped,
        note_stopped, note_continued, set_active, set_mask, take_kill_pending,
        take_pending,
    };
    let task = crate::sched::current_id();
    if task >= crate::sched::MAX_TASKS_TOTAL {
        return false;
    }
    // ADR-874：SIGKILL 不可捕获、不可屏蔽，且不受信号嵌套限制。
    // 必须排在普通 `take_pending` 之前：handler 里挂着 9 号时立即按默认动作终止
    // （128+9），既不能先取低号普通信号，也不能等待任何墙钟兜底（ADR-878 已删除）。
    if take_kill_pending(task) {
        note_default_terminated();
        park_fields(&mut frame.rip, &mut frame.rflags, exit_code(9));
        return true;
    }
    let signo = take_pending(task);
    if signo == 0 {
        return false;
    }
    let handler = handler_of(task, signo);
    if handler == 0 {
        match default_action(signo) {
            Some(Action::Ignore) => {
                note_default_ignored();
                return false;
            }
            Some(Action::Terminate) => {
                note_default_terminated();
                park_fields(&mut frame.rip, &mut frame.rflags, exit_code(signo));
                return true;
            }
            Some(Action::Core) => {
                // ADR-879：Core 默认动作 ≠ Terminate —— 先抓现场写 `/CORE.DMP`，再标 Done 交既有 reap。
                note_default_terminated();
                crate::sched::coredump::dump_current(frame, signo);
                park_fields_ex(&mut frame.rip, &mut frame.rflags, exit_code(signo), true);
                return true;
            }
            Some(Action::Stop) => {
                // ADR-876：真实作业控制停止点。置 Blocked(STOP_TOKEN) 并立重调度牌；
                // `trap.rs` 紧接着调用 `preempt_point`，当次异常出口就会换出，
                // 被 SIGCONT 唤醒后从保存的同一帧继续返回用户态。
                if crate::sched::stop_current() {
                    note_stopped();
                    return true;
                }
                note_dropped();
                return false;
            }
            Some(Action::Continue) => {
                note_continued();
                return false;
            }
            None => {
                note_dropped();
                return false;
            }
        }
    }
    #[cfg(feature = "handles")]
    if crate::sched::signal::is_rt_abi(task, signo) {
        return deliver_rt(task, frame, signo);
    }
    let frame_bytes = core::mem::size_of::<crate::arch::x86_64::trap::TrapFrame>() as u64;
    if frame_bytes != SIG_TRAPFRAME_BYTES {
        note_dropped();
        return false;
    }
    let flags = flags_of(task, signo);
    let (alt_sp, alt_size, alt_cfg_flags) = altstack_of(task);
    let alt_enabled = alt_cfg_flags & SS_DISABLE == 0 && alt_size != 0 && alt_sp != 0;
    let alt_end = if alt_enabled { alt_sp.checked_add(alt_size) } else { None };
    let on_alt_now = matches!(alt_end, Some(end) if frame.rsp >= alt_sp && frame.rsp < end);
    let use_alt = flags & SA_ONSTACK != 0 && alt_enabled && !on_alt_now;
    let (sp, on_alt) = if use_alt {
        let Some(top_raw) = alt_end else {
            note_dropped();
            return false;
        };
        let top = top_raw & !0xF;
        let Some(sp) = top.checked_sub(SIG_FRAME_TOTAL) else {
            note_dropped();
            return false;
        };
        if sp < alt_sp {
            note_dropped();
            return false;
        }
        (sp, true)
    } else {
        let sp0 = frame.rsp & !0xF;
        if sp0 < SIG_FRAME_TOTAL + 64 {
            note_dropped();
            return false;
        }
        (sp0 - SIG_FRAME_TOTAL, false)
    };
    let old_active = active_of(task) as u64;
    let old_mask = mask_of(task) as u64;
    let frame_flags = if on_alt { SIGFRAME_ON_ALT } else { 0 };
    // 先写整份 v2 帧（184 B TrapFrame + 5 个 u64）；任一步失败都按丢信号处理，
    // 不改 mask/active/frame。
    // SAFETY: `frame` 是栈上真实的 TrapFrame；`copy_to_user` 做指针校验与映射检查，
    // 失败会返回 Err 而不是越界写。这里按字节切片读它——它全是 u64，没有填充。
    let raw = unsafe {
        core::slice::from_raw_parts(frame as *const _ as *const u8, frame_bytes as usize)
    };
    if copy_to_user(raw, sp).is_err() {
        note_dropped();
        return false;
    }
    let meta = [
        (frame_bytes, SIG_MAGIC),
        (frame_bytes + 8, SIG_META_MAGIC),
        (frame_bytes + 16, old_active),
        (frame_bytes + 24, old_mask),
        (frame_bytes + 32, frame_flags),
    ];
    for (off, val) in meta {
        if copy_to_user(&val.to_le_bytes(), sp + off).is_err() {
            note_dropped();
            return false;
        }
    }
    // 自动屏蔽当前信号（SA_NODEFER 除外）；saved_mask 已在帧里留存，sigreturn 恢复。
    if flags & SA_NODEFER == 0 {
        set_mask(task, (old_mask as u32) | (1u32 << (signo - 1)));
    }
    // 改 frame：rip 跳 handler、rsp 指到信号帧、rdi 传信号号（handler(signo) 的形状）
    frame.rip = handler;
    frame.rsp = sp;
    frame.rdi = signo as u64;
    set_active(task, signo);
    note_delivered();
    true
}

/// 67：注册信号处理函数（ADR-877 起接受 `SA_ONSTACK|SA_NODEFER`）。
#[cfg(feature = "handles")]
fn sys_sigaction(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(_owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let signo = frame.rdi as u32;
    if signo == 0 || signo > crate::sched::signal::NSIG {
        return E_INVALID;
    }
    let allowed = (crate::sched::signal::SA_ONSTACK | crate::sched::signal::SA_NODEFER) as u64;
    // 其它位（含旧的 flags=1 负样本）明确拒，不假装支持 SA_RESTART 等语义。
    if frame.rdx & !allowed != 0 {
        return E_NOT_SUPPORTED;
    }
    let task = crate::sched::current_id();
    match crate::sched::signal::sigaction_ex(task, signo, frame.rsi, frame.rdx as u32) {
        Some((old, _old_flags)) => {
            SIGACTION_CALLS.fetch_add(1, Ordering::Relaxed);
            old
        }
        None => E_INVALID,
    }
}

/// 68：从信号处理函数返回。**整份恢复** v2 信号帧保存的上下文与嵌套状态（ADR-877）。
///
/// 它读的是**当前用户 rsp 指向的那份 v2 信号帧**（投递时压的）：双魔数校验通过后
/// 恢复整份 `TrapFrame`，并把 `saved_active` / `saved_mask` 写回当前任务，
/// 使嵌套内层返回外层 handler、最外层返回被中断的指令流。
#[cfg(feature = "handles")]
fn sys_sigreturn(frame: &mut crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(_owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let task = crate::sched::current_id();
    let frame_bytes = core::mem::size_of::<crate::arch::x86_64::trap::TrapFrame>() as u64;
    let sp = frame.rsp;
    if frame_bytes != SIG_TRAPFRAME_BYTES {
        return E_NOT_SUPPORTED; // 结构变了而这里没跟上：明确拒，不按旧尺寸读
    }
    let mut buf = [0u8; SIG_FRAME_TOTAL as usize];
    match copy_from_user(sp, &mut buf) {
        Ok(n) if n == buf.len() => {}
        _ => return E_FAULT,
    }
    // 先验两个魔数：把「这看起来像一份 v2 信号帧」变成可判的事；旧 192 B 帧/野 rsp 拒绝。
    let mut w = [0u8; 8];
    w.copy_from_slice(&buf[SIG_TRAPFRAME_BYTES as usize..SIG_TRAPFRAME_BYTES as usize + 8]);
    if u64::from_le_bytes(w) != SIG_MAGIC {
        return E_INVALID;
    }
    w.copy_from_slice(&buf[SIG_TRAPFRAME_BYTES as usize + 8..SIG_TRAPFRAME_BYTES as usize + 16]);
    if u64::from_le_bytes(w) != SIG_META_MAGIC {
        return E_INVALID;
    }
    w.copy_from_slice(&buf[SIG_TRAPFRAME_BYTES as usize + 16..SIG_TRAPFRAME_BYTES as usize + 24]);
    let saved_active = u64::from_le_bytes(w);
    w.copy_from_slice(&buf[SIG_TRAPFRAME_BYTES as usize + 24..SIG_TRAPFRAME_BYTES as usize + 32]);
    let saved_mask = u64::from_le_bytes(w);
    w.copy_from_slice(&buf[SIG_TRAPFRAME_BYTES as usize + 32..SIG_TRAPFRAME_BYTES as usize + 40]);
    let saved_flags = u64::from_le_bytes(w);
    if saved_active > crate::sched::signal::NSIG as u64
        || saved_mask > u32::MAX as u64
        || saved_flags & !SIGFRAME_ON_ALT != 0
    {
        return E_INVALID;
    }
    // 整份覆盖。**注意不覆盖 vector/error_code**：那是「这次陷进内核的原因」，
    // 由硬件决定；用户给的副本里这两个字段可能是上次的值。
    let saved: &crate::arch::x86_64::trap::TrapFrame =
        unsafe { &*(buf.as_ptr() as *const crate::arch::x86_64::trap::TrapFrame) };
    frame.r15 = saved.r15;
    frame.r14 = saved.r14;
    frame.r13 = saved.r13;
    frame.r12 = saved.r12;
    frame.r11 = saved.r11;
    frame.r10 = saved.r10;
    frame.r9 = saved.r9;
    frame.r8 = saved.r8;
    frame.rbp = saved.rbp;
    frame.rdi = saved.rdi;
    frame.rsi = saved.rsi;
    frame.rdx = saved.rdx;
    frame.rcx = saved.rcx;
    frame.rbx = saved.rbx;
    frame.rax = saved.rax;
    frame.rip = saved.rip;
    frame.cs = saved.cs;
    frame.rflags = saved.rflags;
    frame.rsp = saved.rsp;
    frame.ss = saved.ss;
    crate::sched::signal::set_active(task, saved_active as u32);
    crate::sched::signal::set_mask(task, saved_mask as u32);
    crate::sched::signal::note_returned();
    SIGRETURN_CALLS.fetch_add(1, Ordering::Relaxed);
    0
}

/// 100：`sigaltstack` —— 设置/查询备用信号栈（ADR-877）。`rdi`=ss、`rsi`=old_ss → 0。
///
/// `stack_t` 24 字节：`ss_sp`@0、`ss_flags`@8、`ss_size`@16。先读请求并校验、
/// 再写 `old_ss`、最后才应用修改：坏 `old_ss` 回 `-2` 且不修改当前配置。当前
/// 用户 rsp 落在已启用备用栈区间内时，任何修改请求回 `-1`（数值同 -EPERM）。
#[cfg(feature = "handles")]
fn sys_sigaltstack(rdi: u64, rsi: u64, rsp: u64) -> u64 {
    const STACK_T_BYTES: usize = 24;
    let Some(_owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let task = crate::sched::current_id();
    let (cur_sp, cur_size, cur_flags) = crate::sched::signal::altstack_of(task);
    let cur_enabled = cur_flags & crate::sched::signal::SS_DISABLE == 0 && cur_size != 0;
    let on_alt = cur_enabled
        && match cur_sp.checked_add(cur_size) {
            Some(end) => rsp >= cur_sp && rsp < end,
            None => false,
        };
    let mut req_sp = 0u64;
    let mut req_size = 0u64;
    let mut req_flags = 0u32;
    if rdi != 0 {
        let mut inbuf = [0u8; STACK_T_BYTES];
        match copy_from_user(rdi, &mut inbuf) {
            Ok(n) if n == STACK_T_BYTES => {}
            _ => return E_FAULT,
        }
        let mut w = [0u8; 8];
        w.copy_from_slice(&inbuf[0..8]);
        let sp = u64::from_le_bytes(w);
        let mut f4 = [0u8; 4];
        f4.copy_from_slice(&inbuf[8..12]);
        let fl = u32::from_le_bytes(f4);
        w.copy_from_slice(&inbuf[16..24]);
        let size = u64::from_le_bytes(w);
        if on_alt {
            return E_INVALID;
        }
        if fl == crate::sched::signal::SS_DISABLE {
            req_flags = crate::sched::signal::SS_DISABLE;
        } else if fl == 0 {
            if sp == 0
                || size < crate::sched::signal::MINSIGSTKSZ
                || sp.checked_add(size).is_none()
            {
                return E_INVALID;
            }
            req_sp = sp;
            req_size = size;
        } else {
            return E_INVALID;
        }
    }
    if rsi != 0 {
        let out_flags = if !cur_enabled {
            crate::sched::signal::SS_DISABLE
        } else if on_alt {
            crate::sched::signal::SS_ONSTACK
        } else {
            0
        };
        let out_sp = if cur_enabled { cur_sp } else { 0 };
        let out_size = if cur_enabled { cur_size } else { 0 };
        let mut outbuf = [0u8; STACK_T_BYTES];
        outbuf[0..8].copy_from_slice(&out_sp.to_le_bytes());
        outbuf[8..12].copy_from_slice(&out_flags.to_le_bytes());
        outbuf[16..24].copy_from_slice(&out_size.to_le_bytes());
        match copy_to_user(&outbuf, rsi) {
            Ok(n) if n == STACK_T_BYTES => {}
            _ => return E_FAULT,
        }
    }
    if rdi != 0 && !crate::sched::signal::set_altstack(task, req_sp, req_size, req_flags) {
        return E_INVALID;
    }
    SIGALTSTACK_CALLS.fetch_add(1, Ordering::Relaxed);
    0
}

/// 69：设置信号屏蔽字。
///
/// **ADR-858 起在投递路径生效**：`deliver` 通过 `signal::take_pending` 只在未被屏蔽的
/// 待处理位里取信号；被屏蔽的留在 pending，解除屏蔽后再投。`SIGKILL`/`SIGSTOP` 两位
/// 按 Linux 口径不受屏蔽字影响。`how` 仍只收 0（`SIG_SETMASK`）：`SIG_BLOCK`/`SIG_UNBLOCK`
/// 没实现就明确拒，不假装支持。
/// 仍不做：没有 handler 的信号仍由 `raise` 直接丢弃（默认动作不是「杀」而是忽略）。
#[cfg(feature = "handles")]
fn sys_sigmask(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(_owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    // how 只接受 0（SIG_SETMASK 的语义）。SIG_BLOCK/SIG_UNBLOCK 没有实现。
    if frame.rdi != 0 {
        return E_NOT_SUPPORTED;
    }
    let task = crate::sched::current_id();
    let old = crate::sched::signal::set_mask(task, frame.rsi as u32);
    SIGMASK_CALLS.fetch_add(1, Ordering::Relaxed);
    old as u64
}

#[cfg(feature = "handles")]
use crate::{arch as ax_rt_root};
#[cfg(feature = "handles")]
use ax_rt_root::{x86_64 as ax_rt_sub};
#[cfg(feature = "handles")]
use ax_rt_sub::{trap as rt_trap_leaf};
#[cfg(feature = "handles")]
use ax_rt_sub::fpu as fpu_rt_leaf;
#[cfg(feature = "handles")]
use crate::sched::sigabi as sigabi_rt;

static RT_SIGACTION_CALLS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static RT_SIGPROCMASK_CALLS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static RT_SIGRETURN_CALLS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

pub fn rt_sigaction_calls() -> u64 {
    RT_SIGACTION_CALLS.load(Ordering::Relaxed)
}
pub fn rt_sigprocmask_calls() -> u64 {
    RT_SIGPROCMASK_CALLS.load(Ordering::Relaxed)
}
pub fn rt_sigreturn_calls() -> u64 {
    RT_SIGRETURN_CALLS.load(Ordering::Relaxed)
}

/// ADR-880：投递 rt_sigframe（1040 B），handler `ret` 弹 pretcode 进 restorer 后由 103 恢复。
/// `copy_to_user` 失败时 mask/active/frame 原样不动、丢弃信号并计数。
#[cfg(feature = "handles")]
#[inline(never)]
fn deliver_rt(task: usize, frame: &mut rt_trap_leaf::TrapFrame, signo: u32) -> bool {
    use crate::sched::signal::{
        SS_DISABLE, SS_ONSTACK, active_of, altstack_of, handler_of, mask_of, note_delivered,
        note_dropped, restorer_of, rt_flags_of, sa_mask_of, set_active, set_mask, take_siginfo,
    };
    let handler = handler_of(task, signo);
    let restorer = restorer_of(task, signo);
    let rt_flags = rt_flags_of(task, signo) as u64;
    if handler == 0 || restorer == 0 || restorer >= sigabi_rt::USER_ADDR_LIMIT {
        note_dropped();
        return false;
    }
    let (alt_sp, alt_size, alt_cfg_flags) = altstack_of(task);
    let alt_enabled = alt_cfg_flags & SS_DISABLE == 0 && alt_size != 0 && alt_sp != 0;
    let alt_end = if alt_enabled { alt_sp.checked_add(alt_size) } else { None };
    let on_alt_now = matches!(alt_end, Some(end) if frame.rsp >= alt_sp && frame.rsp < end);
    let use_alt = rt_flags & sigabi_rt::SA_ONSTACK != 0 && alt_enabled && !on_alt_now;
    let sp = if use_alt {
        let Some(top) = alt_end else { note_dropped(); return false };
        if top < sigabi_rt::RT_FRAME_SIZE as u64 + 16 {
            note_dropped();
            return false;
        }
        let sp = (top - sigabi_rt::RT_FRAME_SIZE as u64) & !0xF;
        if sp < alt_sp {
            note_dropped();
            return false;
        }
        sp
    } else {
        let top = frame.rsp & !0xF;
        if top < sigabi_rt::RT_FRAME_SIZE as u64 + 64 {
            note_dropped();
            return false;
        }
        top - sigabi_rt::RT_FRAME_SIZE as u64
    };
    let on_alt = use_alt || on_alt_now;

    let mut gregs = [0u64; 23];
    gregs[sigabi_rt::G_R8] = frame.r8;
    gregs[sigabi_rt::G_R9] = frame.r9;
    gregs[sigabi_rt::G_R10] = frame.r10;
    gregs[sigabi_rt::G_R11] = frame.r11;
    gregs[sigabi_rt::G_R12] = frame.r12;
    gregs[sigabi_rt::G_R13] = frame.r13;
    gregs[sigabi_rt::G_R14] = frame.r14;
    gregs[sigabi_rt::G_R15] = frame.r15;
    gregs[sigabi_rt::G_RDI] = frame.rdi;
    gregs[sigabi_rt::G_RSI] = frame.rsi;
    gregs[sigabi_rt::G_RBP] = frame.rbp;
    gregs[sigabi_rt::G_RBX] = frame.rbx;
    gregs[sigabi_rt::G_RDX] = frame.rdx;
    gregs[sigabi_rt::G_RAX] = frame.rax;
    gregs[sigabi_rt::G_RCX] = frame.rcx;
    gregs[sigabi_rt::G_RSP] = frame.rsp;
    gregs[sigabi_rt::G_RIP] = frame.rip;
    gregs[sigabi_rt::G_EFL] = frame.rflags;
    gregs[sigabi_rt::G_CSGSFS] = sigabi_rt::pack_csgsfs(frame.cs as u64, frame.ss as u64);
    gregs[sigabi_rt::G_ERR] = frame.error_code as u64;
    gregs[sigabi_rt::G_TRAPNO] = frame.vector as u64;
    let old_mask = mask_of(task);
    gregs[sigabi_rt::G_OLDMASK] = old_mask as u64;
    gregs[sigabi_rt::G_CR2] = frame.cr2 as u64;

    let info_bytes = take_siginfo(task, signo).to_bytes();
    let mut fx = [0u8; 512];
    if !fpu_rt_leaf::save_fx(&mut fx) {
        note_dropped();
        return false;
    }
    let spec = sigabi_rt::RtFrameSpec {
        restorer,
        gregs,
        info: &info_bytes,
        fx: &fx,
        ss_sp: alt_sp,
        ss_flags: if on_alt { SS_ONSTACK } else { 0 },
        ss_size: alt_size,
        saved_mask: (old_mask & !sigabi_rt::UNBLOCKABLE_BITS) as u64,
        saved_active: active_of(task),
        frame_flags: if on_alt { sigabi_rt::RT_FRAME_FLAG_ONALT } else { 0 },
    };
    let mut buf = [0u8; sigabi_rt::RT_FRAME_SIZE];
    if sigabi_rt::write_rt_frame(&mut buf, sp, &spec).is_err() {
        note_dropped();
        return false;
    }
    if !matches!(copy_to_user(&buf, sp), Ok(n) if n == buf.len()) {
        note_dropped();
        return false;
    }

    let mut new_mask = old_mask & !sigabi_rt::UNBLOCKABLE_BITS;
    new_mask |= sa_mask_of(task, signo);
    if rt_flags & sigabi_rt::SA_NODEFER == 0 {
        new_mask |= 1u32 << (signo - 1);
    }
    new_mask &= !sigabi_rt::UNBLOCKABLE_BITS;
    set_mask(task, new_mask);

    frame.rip = handler;
    frame.rsp = sp;
    frame.rdi = signo as u64;
    frame.rsi = sp + sigabi_rt::INFO_OFFSET as u64;
    frame.rdx = sp + sigabi_rt::UC_OFFSET as u64;
    set_active(task, signo);
    note_delivered();
    true
}

/// 101：`rt_sigaction(signo, act, oldact, sigsetsize)`（Linux 返回 0，非旧 handler 值）。
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_rt_sigaction(frame: &rt_trap_leaf::TrapFrame) -> u64 {
    let Some(_owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    if frame.r10 != sigabi_rt::SIGSET_BYTES {
        return E_INVALID;
    }
    let signo = frame.rdi as u32;
    if signo == 0 || signo > crate::sched::signal::NSIG || crate::sched::sigdefault::is_uncatchable(signo) {
        return E_INVALID;
    }
    let task = crate::sched::current_id();
    let mut have_new = false;
    let (mut nh, mut nf, mut nr, mut nm) = (0u64, 0u64, 0u64, 0u64);
    if frame.rsi != 0 {
        let mut inbuf = [0u8; 32];
        if !matches!(copy_from_user(frame.rsi, &mut inbuf), Ok(n) if n == 32) {
            return E_FAULT;
        }
        nh = sigabi_rt::rd_u64(&inbuf, 0);
        nf = sigabi_rt::rd_u64(&inbuf, 8);
        nr = sigabi_rt::rd_u64(&inbuf, 16);
        nm = sigabi_rt::rd_u64(&inbuf, 24);
        if nf & !sigabi_rt::ALLOWED_RT_FLAGS != 0 {
            return E_NOT_SUPPORTED;
        }
        if nh == 1 || nm >> 32 != 0 {
            return E_INVALID;
        }
        if nh != 0 {
            if nh >= sigabi_rt::USER_ADDR_LIMIT
                || nr == 0
                || nr >= sigabi_rt::USER_ADDR_LIMIT
                || nf & sigabi_rt::SA_RESTORER == 0
            {
                return E_INVALID;
            }
        }
        have_new = true;
    }
    if frame.rdx != 0 {
        let old = crate::sched::signal::rt_state_of(task, signo);
        let mut outbuf = [0u8; 32];
        sigabi_rt::wr_u64(&mut outbuf, 0, old.handler);
        sigabi_rt::wr_u64(&mut outbuf, 8, old.flags);
        sigabi_rt::wr_u64(&mut outbuf, 16, old.restorer);
        sigabi_rt::wr_u64(&mut outbuf, 24, old.mask);
        if !matches!(copy_to_user(&outbuf, frame.rdx), Ok(n) if n == 32) {
            return E_FAULT;
        }
    }
    if have_new {
        if crate::sched::signal::rt_sigaction_ex(
            task,
            signo,
            nh,
            nf as u32,
            nr,
            (nm as u32) & !sigabi_rt::UNBLOCKABLE_BITS,
        )
        .is_none()
        {
            return E_INVALID;
        }
    }
    RT_SIGACTION_CALLS.fetch_add(1, Ordering::Relaxed);
    0
}

/// 102：`rt_sigprocmask(how, set, oldset, sigsetsize)` —— BLOCK 或 / UNBLOCK 非 / SETMASK 替换，9/19 永不屏蔽。
#[cfg(feature = "handles")]
fn sys_rt_sigprocmask(frame: &rt_trap_leaf::TrapFrame) -> u64 {
    let Some(_owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    if frame.r10 != sigabi_rt::SIGSET_BYTES {
        return E_INVALID;
    }
    let task = crate::sched::current_id();
    let cur = crate::sched::signal::mask_of(task);
    let old_eff = cur & !sigabi_rt::UNBLOCKABLE_BITS;
    let mut next = cur;
    if frame.rsi != 0 {
        let mut b = [0u8; 8];
        if !matches!(copy_from_user(frame.rsi, &mut b), Ok(n) if n == 8) {
            return E_FAULT;
        }
        let bits = sigabi_rt::rd_u64(&b, 0);
        if bits >> 32 != 0 {
            return E_INVALID;
        }
        let Some(calc) = sigabi_rt::apply_mask_op(cur, frame.rdi, bits) else {
            return E_INVALID;
        };
        next = calc;
    }
    if frame.rdx != 0 {
        let outb = (old_eff as u64).to_le_bytes();
        if !matches!(copy_to_user(&outb, frame.rdx), Ok(n) if n == 8) {
            return E_FAULT;
        }
    }
    if frame.rsi != 0 {
        crate::sched::signal::set_mask(task, next);
    }
    RT_SIGPROCMASK_CALLS.fetch_add(1, Ordering::Relaxed);
    0
}

/// 103：`rt_sigreturn` —— `rsp-8` 整帧 1040 B 校验通过后再恢复 FPU/GPR/active/mask，坏帧零部分恢复。
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_rt_sigreturn(frame: &mut rt_trap_leaf::TrapFrame) -> u64 {
    let Some(_owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let task = crate::sched::current_id();
    let Some(frame_va) = frame.rsp.checked_sub(8) else {
        return E_FAULT;
    };
    let mut buf = [0u8; sigabi_rt::RT_FRAME_SIZE];
    if !matches!(copy_from_user(frame_va, &mut buf), Ok(n) if n == buf.len()) {
        return E_FAULT;
    }
    let Ok(v) = sigabi_rt::validate_rt_frame(&buf, frame_va, frame.cs as u64, frame.ss as u64) else {
        return E_INVALID;
    };
    let mut gregs = [0u64; 23];
    for (i, g) in gregs.iter_mut().enumerate() {
        *g = sigabi_rt::rd_u64(&buf, sigabi_rt::UC_OFFSET + 40 + i * 8);
    }
    let mut fx = [0u8; 512];
    for (i, b) in fx.iter_mut().enumerate() {
        *b = buf[sigabi_rt::FPREGS_OFFSET + i];
    }
    if !fpu_rt_leaf::restore_fx(&fx) {
        return E_NOT_SUPPORTED;
    }
    frame.r8 = gregs[sigabi_rt::G_R8];
    frame.r9 = gregs[sigabi_rt::G_R9];
    frame.r10 = gregs[sigabi_rt::G_R10];
    frame.r11 = gregs[sigabi_rt::G_R11];
    frame.r12 = gregs[sigabi_rt::G_R12];
    frame.r13 = gregs[sigabi_rt::G_R13];
    frame.r14 = gregs[sigabi_rt::G_R14];
    frame.r15 = gregs[sigabi_rt::G_R15];
    frame.rdi = gregs[sigabi_rt::G_RDI];
    frame.rsi = gregs[sigabi_rt::G_RSI];
    frame.rbp = gregs[sigabi_rt::G_RBP];
    frame.rbx = gregs[sigabi_rt::G_RBX];
    frame.rdx = gregs[sigabi_rt::G_RDX];
    frame.rax = gregs[sigabi_rt::G_RAX];
    frame.rcx = gregs[sigabi_rt::G_RCX];
    frame.rip = v.rip;
    frame.rflags = v.rflags;
    frame.rsp = v.rsp;
    // cs/ss 已验证与当前帧选择子相等，保持当前 frame 的选择子不引入新值。
    crate::sched::signal::set_active(task, v.saved_active);
    crate::sched::signal::set_mask(task, v.saved_mask & !sigabi_rt::UNBLOCKABLE_BITS);
    crate::sched::signal::note_returned();
    RT_SIGRETURN_CALLS.fetch_add(1, Ordering::Relaxed);
    0
}
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_vmo_create(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let pages = frame.rdi as usize;
    if pages == 0 || pages > crate::vmo::MAX_VMO_PAGES {
        return E_INVALID;
    }
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let id = match crate::vmo::vmo_create(pages) {
        Ok(v) => v,
        // 表满与帧不够都按 -6 带出：今天 ABI 没有单独的 ENOMEM（新增要 ADR 级批准）
        Err(_) => return E_EXHAUSTED,
    };
    let rights = crate::capability::handle::RIGHT_READ | crate::capability::handle::RIGHT_WRITE
        | crate::capability::handle::RIGHT_MAP | crate::capability::handle::RIGHT_DUP;
    let r = crate::capability::handle::grant_vmo(owner, id, rights);
    // 句柄拿到了自己那份引用，创建者这份必须交出去；grant 失败也一样要还，否则漏帧
    crate::vmo::vmo_unref(id);
    match r {
        Ok(h) => h.0,
        Err(e) => handle_err(e),
    }
}


// ---------------------------------------------------------------- ADR-352：表面对象

/// 88：`surface_create(width, height, format)` → 表面句柄。
///
/// 返回：成功 = 新句柄（`> 0`）；失败 = `E_INVALID`(-1 形状) / `E_TOO_LONG`(-3 太大) /
/// `E_EXHAUSTED`(-6 表满或无页)。**每种拒绝各有一个计数器**（`surface::reject_counters`），
/// 否则"起不来"会看起来像"卡住"。
#[cfg(feature = "framebuffer")]
#[inline(never)]
fn sys_surface_create(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let width = frame.rdi as u32;
    let height = frame.rsi as u32;
    let format = frame.rdx as u16;
    // 高 32 位必须为 0：形状检查不静默忽略（与 14 号"要么原样拿到、要么明确拒绝"同口径）。
    if frame.rdi >> 32 != 0 || frame.rsi >> 32 != 0 || frame.rdx >> 16 != 0 {
        return E_INVALID;
    }
    let (slot, gen) = match crate::display::surface::create(width, height, format) {
        Ok(v) => v,
        Err(crate::display::surface::SurfError::BadFormat)
        | Err(crate::display::surface::SurfError::ZeroSize) => return E_INVALID,
        Err(crate::display::surface::SurfError::TooBig)
        | Err(crate::display::surface::SurfError::TooManyPages) => return E_TOO_LONG,
        Err(crate::display::surface::SurfError::TableFull)
        | Err(crate::display::surface::SurfError::NoPages) => return E_EXHAUSTED,
        Err(crate::display::surface::SurfError::NoSuch) => return E_BAD_HANDLE,
    };
    // 句柄层：与 `ObjRef::Socket` 同一形状（槽号 + 世代号）。
    let rights = crate::capability::handle::RIGHT_READ | crate::capability::handle::RIGHT_WRITE | crate::capability::handle::RIGHT_MAP
        | crate::capability::handle::RIGHT_DUP | crate::capability::handle::RIGHT_TRANSFER;
    match crate::capability::handle::grant_surface(owner, slot, gen, rights) {
        Ok(h) => h.0,
        Err(_) => {
            // 句柄发不出去 ⇒ 表面必须还回去，否则表项泄漏。
            let _ = crate::display::surface::destroy(slot, gen);
            E_EXHAUSTED
        }
    }
}

/// 89：`surface_destroy(handle)`。**只有主人能调**（句柄层校验 `RIGHT_WRITE`）。
///
/// 语义是"撤名字 + 销毁本体"：本号显式销毁，`8` 号 close 只撤名字（与 Socket 同律）。
#[cfg(feature = "framebuffer")]
#[inline(never)]
fn sys_surface_destroy(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let h = crate::capability::handle::Handle(frame.rdi);
    let (obj, _) = match crate::capability::handle::resolve(h, owner, crate::capability::handle::RIGHT_WRITE) {
        Ok(v) => v,
        Err(e) => return handle_err(e),
    };
    let crate::capability::handle::ObjRef::Surface { slot, gen } = obj else { return E_INVALID };
    if !crate::display::surface::destroy(slot, gen) {
        return E_BAD_HANDLE;
    }
    // 名字也撤掉：销毁了本体却留着句柄，会让后续 resolve 拿到一个死引用。
    let _ = crate::capability::handle::close(h, owner);
    0
}


// ---------------------------------------------------------------- ADR-354：事件通知

/// 92：`event_create(init)` → 事件句柄。`init` 是计数器初值（**允许 0**）。
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_event_create(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    use crate::capability::{event, handle};
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let init = frame.rdi;
    let id = match event::create(init) {
        Ok(v) => v,
        Err(event::EventError::Exhausted) => return E_EXHAUSTED,
        Err(_) => return E_INVALID,
    };
    let rights = handle::RIGHT_READ | handle::RIGHT_WRITE | handle::RIGHT_DUP | handle::RIGHT_TRANSFER;
    match handle::grant_event(owner, id, rights) {
        Ok(h) => h.0,
        Err(_) => {
            // 句柄发不出去 ⇒ 引用要还，否则槽位泄漏。
            let _ = event::release(id);
            E_EXHAUSTED
        }
    }
}

/// ADR-875：把 `event_wait` 的毫秒超时换算成 TSC 周期绝对截止点。
///
/// `wait_while_until` 的 timer wheel 用 `deadline <= tsc::now()` 比较，所以这里必须给
/// TSC cycles，不能把微秒值直接喂进去（旧实现因此让有限 `timeout_ms` 几乎立即到期）。
/// 复用同文件既有的 `wait_cycles`（它已持有唯一的 `crate::clock::hz()` 站点，保持
/// ADR-044 的 `sched->time` 环内边不增）做整数定点换算；未标定回 `None`（调用方按既有
/// 降级立即超时），饱和到 `u64::MAX` 时随 `saturating_add` 保持无限等待。
#[cfg(feature = "handles")]
fn event_wait_deadline(timeout_ms: u64) -> Option<u64> {
    let cycles = wait_cycles(timeout_ms)?;
    Some(crate::tsc::now().saturating_add(cycles))
}

/// 93：`event_wait(h, timeout_ms)` —— 计数 > 0 就**取走全部并清零**、立刻返回；
/// 计数 == 0 就睡到超时或被写叫醒。返回取走的计数（超时回 0）。
///
/// `timeout_ms == 0` = **不阻塞**（立刻返回当前计数），与 Linux eventfd 的
/// 非阻塞语义同口径，也是 ADR-354 判据 E1 的靶子。
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_event_wait(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    use crate::capability::{event, handle};
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let h = handle::Handle(frame.rdi);
    let id = match handle::resolve(h, owner, handle::RIGHT_READ) {
        Ok((handle::ObjRef::Event { id }, _)) => id,
        Ok(_) => return E_DENIED,
        Err(e) => return handle_err(e),
    };
    let timeout_ms = frame.rsi;
    // 快路径：有计数就立刻取走，不进等待队列。
    if event::ready(id) {
        return match event::take(id) {
            Ok(v) => v,
            Err(_) => E_BAD_HANDLE,
        };
    }
    if timeout_ms == 0 {
        // 不阻塞：回 0（"这一瞬间没有计数"），不是错误。
        return 0;
    }
    // 慢路径：进等待队列。谓词是"计数 > 0"；唤醒由 76 号的 Event 臂负责。
    let Some(q) = crate::sync::wait_queue(EVENT_QID) else { return E_EXHAUSTED };
    // ADR-875：截止时刻按 TSC cycles 给 wheel（旧实现误传微秒导致有限超时立即到期）。
    let deadline = match event_wait_deadline(timeout_ms) {
        Some(d) => d,
        // 未标定：不猜频率，按既有降级立即按超时返回 0。
        None => return 0,
    };
    match q.wait_while_until(EVENT_QID, || event::ready(id), deadline) {
        Ok(WaitOutcome::Condition) => match event::take(id) {
            Ok(v) => v,
            Err(_) => E_BAD_HANDLE,
        },
        // 超时：回 0（不是错误——"没等到"与"等错了"要分开）。
        Ok(WaitOutcome::TimedOut) => 0,
        // ADR-872：被未屏蔽信号打断，返回 ABI 新增的 -19（Linux 语义对应 EINTR，但不复用 -4）。
        Ok(WaitOutcome::Interrupted) => E_INTR,
        Err(WaitError::Interrupted) => E_INTR,
        Err(WaitError::NoCapacity) => E_EXHAUSTED,
        Err(_) => E_EXHAUSTED,
    }
}

/// ADR-872：当前任务是否有可投递的 pending 信号（只读，不消费）。
#[cfg(feature = "handles")]
fn wait_interrupted_now() -> bool {
    crate::sched::signal::interrupt_pending(crate::sched::current_id())
}

/// 事件等待队列编号。0 给调度器、8/9 给 pipe，这里用 **10**（ADR-354 §2.6）。
#[cfg(feature = "handles")]
const EVENT_QID: u8 = 10;

/// 向事件对象累加计数（76 号 `fd_write` 的 Event 臂调用）。
///
/// 返回写入的字节数（8），失败返回错误码。长度**必须是 8 字节**——那是 u64 的宽度，
/// 与 Linux eventfd 的 `write` 契约一致；不是 8 就拒，不猜。
#[cfg(feature = "handles")]
#[inline(never)]
fn event_write(id: crate::capability::event::EventId, ptr: u64, len: usize) -> u64 {
    use crate::capability::event;
    if len != 8 {
        return E_INVALID;
    }
    // 从用户态拷 8 字节（走既有的 copy_from_user，不自己拼指针）。
    let mut buf = [0u8; 8];
    match copy_from_user(ptr, &mut buf) {
        Ok(8) => {}
        Ok(_) => return E_INVALID,
        Err(e) => return ptr_err_to_ret(e),
    }
    let n = u64::from_le_bytes(buf);
    match event::add(id, n) {
        Ok(_) => {
            // 计数涨了 ⇒ 叫醒一个等待者（**只一个**：它会把计数全部取走）。
            if let Some(q) = crate::sync::wait_queue(EVENT_QID) {
                if q.wake_one() > 0 {
                    event::note_wake();
                }
            }
            8
        }
        Err(event::EventError::NoSuch) => E_BAD_HANDLE,
        Err(_) => E_INVALID,
    }
}


// ---------------------------------------------------------------- ADR-353：句柄传递（90/91）

/// 通道句柄解析：接受 pipe（主用）与 socket（将来）。
///
/// 返回通道槽号对应的 `ChannelId`。**今天只给 pipe 开**：socket 的 `ObjRef::Socket` 没有"端"
/// 概念，而队列必须挂在**一端**上（读端收、写端发），所以 socket 要先定端语义。
/// 这条写进 ADR-361 未决 1，不假装支持。
#[cfg(all(feature = "handles", feature = "pipe"))]
#[inline(never)]
fn channel_of(obj: &crate::capability::handle::ObjRef) -> Option<crate::capability::handle_queue::ChannelId> {
    use crate::capability::handle::ObjRef;
    match obj {
        ObjRef::Pipe { id, .. } => Some(crate::capability::handle_queue::ChannelId {
            slot: id.slot,
            gen: id.gen,
        }),
        _ => None,
    }
}

/// 90：`handle_send(channel, handle)` —— 把一个句柄转移进通道队列。
///
/// 三件事按顺序：①解析 channel（不是 pipe 就 `E_DENIED`）；②`transfer` 到"队列"这个中间主人；
/// ③入队（满则 `E_EXHAUSTED`，**不丢不覆盖**，已转移的要回滚）。
#[cfg(all(feature = "handles", feature = "pipe"))]
#[inline(never)]
fn sys_handle_send(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    use crate::capability::{handle, handle_queue as hq};
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    // ① 解析通道句柄（要 RIGHT_WRITE：发是"写"通道）。
    let ch = handle::Handle(frame.rdi);
    let chan = match handle::resolve(ch, owner, handle::RIGHT_WRITE) {
        Ok((obj, _)) => match channel_of(&obj) {
            Some(c) => c,
            None => return E_DENIED,
        },
        Err(e) => return handle_err(e),
    };
    if !hq::live(chan) {
        return E_BAD_HANDLE;
    }
    // 队列满**先判**：先 transfer 再判满会让"满了"变成"句柄已经被转走但没入队"。
    if hq::depth(chan) >= hq::MAX_HANDLE_QUEUE {
        return E_EXHAUSTED;
    }
    // ② 转移到"队列"名下。队列用通道的 (slot, gen) 当身份，与任何任务身份都不冲突。
    let to = (QUEUE_OWNER_GIDX, chan.gen);
    let h = handle::Handle(frame.rsi);
    let moved = match handle::transfer(h, owner, to) {
        Ok(v) => v,
        Err(e) => return handle_err(e),
    };
    // ③ 入队。到这里不该失败（刚判过深度），但真失败必须回滚转移。
    match hq::push(chan, moved.0, to) {
        Ok(()) => 0,
        Err(hq::QueueError::Full) => {
            // 回滚：把那个已转移的句柄再转回去，让发送方还能用。
            let _ = handle::transfer_rollback(moved, to, owner);
            E_EXHAUSTED
        }
        Err(_) => E_BAD_HANDLE,
    }
}

/// 队列主人的 `owner_gidx`。取一个**不可能是真实任务下标**的值（`MAX_TASKS_TOTAL` 之上），
/// 这样 `revoke_task` 永远不会把它当成某个任务的句柄去撤——
/// 队列的回收必须走 `drain`（ADR-353 §2.4："这是最容易漏的一处"）。
#[cfg(all(feature = "handles", feature = "pipe"))]
const QUEUE_OWNER_GIDX: usize = 0xFFFE;

/// 91：`handle_recv(channel, &out)` —— 从通道队列取一个句柄，转到接收方名下。
#[cfg(all(feature = "handles", feature = "pipe"))]
#[inline(never)]
fn sys_handle_recv(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    use crate::capability::{handle, handle_queue as hq};
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let ch = handle::Handle(frame.rdi);
    let chan = match handle::resolve(ch, owner, handle::RIGHT_READ) {
        Ok((obj, _)) => match channel_of(&obj) {
            Some(c) => c,
            None => return E_DENIED,
        },
        Err(e) => return handle_err(e),
    };
    let item = match hq::pop(chan) {
        Ok(v) => v,
        // 空：回 E_AGAIN（非阻塞语义；阻塞版要等待队列，见 ADR-361 未决 2）。
        Err(hq::QueueError::Empty) => return E_AGAIN,
        Err(_) => return E_BAD_HANDLE,
    };
    // 从"队列"转到接收方名下。
    let got = match handle::transfer(handle::Handle(item.h), item.owner, owner) {
        Ok(v) => v,
        Err(_) => {
            // 转移失败（例如接收方配额满）：把这条放回队头，不丢。
            // **注意**：这一步会退化成"队尾"，不是"队头"——顺序变了但一条不丢，
            // 与"丢一条"相比这个代价可以接受（ADR-361 未决 3 记着）。
            let _ = hq::push(chan, item.h, item.owner);
            return E_EXHAUSTED;
        }
    };
    // 写回用户指针（8 字节句柄值）。
    let buf = got.0.to_le_bytes();
    match copy_to_user(&buf, frame.rsi) {
        Ok(8) => 0,
        Ok(_) => E_INVALID,
        Err(e) => ptr_err_to_ret(e),
    }
}


// ---------------------------------------------------------------- ADR-355：显示提交

/// 94：`display_info(buf)` —— 写 `DisplayInfoV1`（32 字节）到用户缓冲。
#[cfg(feature = "framebuffer")]
#[inline(never)]
fn sys_display_info(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    use crate::display::submit;
    let mut buf = [0u8; submit::DISPLAY_INFO_BYTES];
    let n = match submit::info_bytes(&mut buf) {
        Some(n) => n,
        None => return E_NOT_SUPPORTED,
    };
    match copy_to_user(&buf[..n], frame.rdi) {
        Ok(k) if k == n => n as u64,
        Ok(_) => E_INVALID,
        Err(e) => ptr_err_to_ret(e),
    }
}

/// 95：`display_present(surface, rects, count)` —— 把表面的脏矩形拷到帧缓冲。
///
/// **两道持有者判据**（ADR-355 §2.2）：①已 ACQUIRE；②是持有者。任一不过回 `E_DENIED`。
#[cfg(feature = "framebuffer")]
#[inline(never)]
fn sys_display_present(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    use crate::capability::handle;
    use crate::display::{submit, surface};
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    // ① 必须先 ACQUIRE。
    if !submit::gfx_owns_display() {
        return E_DENIED;
    }
    // ② 表面句柄（要 RIGHT_READ：PRESENT 是读表面）。
    let id = match handle::resolve(handle::Handle(frame.rdi), owner, handle::RIGHT_READ) {
        Ok((handle::ObjRef::Surface { slot, gen }, _)) => (slot, gen),
        Ok(_) => return E_DENIED,
        Err(e) => return handle_err(e),
    };
    let count = frame.rdx as usize;
    if count > submit::MAX_DIRTY_RECTS {
        return E_TOO_LONG;
    }
    // 从用户态读脏矩形数组（每条 16 字节）。
    let mut rects = [submit::DirtyRect { w: 0, h: 0, x: 0, y: 0 }; submit::MAX_DIRTY_RECTS];
    let mut i = 0usize;
    while i < count {
        let mut raw = [0u8; submit::DIRTY_RECT_BYTES];
        let addr = frame.rsi + (i * submit::DIRTY_RECT_BYTES) as u64;
        match copy_from_user(addr, &mut raw) {
            Ok(k) if k == submit::DIRTY_RECT_BYTES => {}
            Ok(_) => return E_INVALID,
            Err(e) => return ptr_err_to_ret(e),
        }
        if let Some(r) = rects.get_mut(i) {
            *r = submit::DirtyRect::from_bytes(&raw);
        }
        i += 1;
    }
    // 表面存在性先核（`present_rects` 里也会核，这里是为了错误码更准）。
    if surface::info(id.0, id.1).is_none() {
        return E_BAD_HANDLE;
    }
    match submit::present_rects(id.0, id.1, &rects[..count]) {
        Ok(bytes) => bytes,
        Err(submit::PresentError::Denied) => E_DENIED,
        Err(submit::PresentError::TooMany) => E_TOO_LONG,
        Err(submit::PresentError::OutOfBounds) => E_INVALID,
        Err(submit::PresentError::NoFramebuffer) => E_NOT_SUPPORTED,
    }
}

/// 96：`display_acquire()` —— 合成器独占显示，fbcon 停写。
#[cfg(feature = "framebuffer")]
#[inline(never)]
fn sys_display_acquire(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let _ = frame;
    use crate::display::submit;
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    match submit::acquire(owner.0, owner.1) {
        Ok(()) => 0,
        // 已被别人持有 / 同一持有者重复 ACQUIRE。
        Err(submit::AcquireError::Busy) => E_DENIED,
        // **红线**：FROZEN 已置位 ⇒ 拒。见 ADR-355 §2.4。
        Err(submit::AcquireError::Frozen) => {
            crate::log_fatal!("display: ACQUIRE 被拒 —— FROZEN 已置位（不可逆，见 ADR-355 §2.4）");
            E_DENIED
        }
        Err(submit::AcquireError::NotOwner) => E_DENIED,
    }
}

/// 97：`display_release()` —— 归还显示，fbcon 恢复。
#[cfg(feature = "framebuffer")]
#[inline(never)]
fn sys_display_release(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let _ = frame;
    use crate::display::submit;
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    match submit::release(owner.0, owner.1) {
        Ok(()) => 0,
        Err(_) => E_DENIED,
    }
}

/// 13：把用户缓冲写进 VMO。512 字节一块搬（与 `sys_file_read` 同一手法，不按用户的数开缓冲）。
/// **整段先校验长度**：放不下就一个字节都不写，不留"写了一半再报错"的中间态。
#[cfg(feature = "handles")]
/// 同上：分派器不该替每个号背自己的缓冲（`sys_file_read` 的落盘块、`sys_process_start` 的
/// StartupInfo 页、`sys_object_wait` 的等待格……）。整批内联时它的序言峰值实测 10,584 字节，
/// 逐号拆开后降到只剩分派本身。
#[inline(never)]
fn sys_vmo_write(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let want = frame.r10 as usize;
    if want == 0 {
        return E_INVALID;
    }
    if want > COPY_MAX {
        return E_TOO_LONG;
    }
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let id = match crate::capability::handle::vmo_of(crate::capability::handle::Handle(frame.rdi), owner, crate::capability::handle::RIGHT_WRITE) {
        Ok(v) => v,
        Err(e) => return handle_err(e),
    };
    let offset = frame.rsi as usize;
    let pages = match crate::vmo::vmo_pages(id) {
        Some(n) => n,
        None => return E_BAD_HANDLE,
    };
    match offset.checked_add(want) {
        Some(end) if end <= pages * mm::PAGE => {}
        _ => return E_INVALID,
    }
    let mut chunk = [0u8; crate::filesystem::vfs::SECTOR_BYTES];
    let mut done = 0usize;
    while done < want {
        let ask = core::cmp::min(chunk.len(), want - done);
        match copy_from_user(frame.rdx + done as u64, &mut chunk[..ask]) {
            Ok(n) if n == ask => {}
            _ => {
                BAD_PTRS.fetch_add(1, Ordering::Relaxed);
                crate::log_info!("abi: vmo_write 读用户缓冲失败，已搬 {}/{} 字节", done, want);
                return E_FAULT;
            }
        }
        match crate::vmo::vmo_write(id, offset + done, &chunk[..ask]) {
            Ok(n) => done += n,
            Err(crate::vmo::VmoError::Sealed) => return E_DENIED,
            Err(_) => return E_BAD_HANDLE,
        }
    }
    done as u64
}

/// 14：把 VMO 铺进某个 AS 的用户半区。**ADR-075 决策 6 的兼容扩展形**（`ABI_MINOR` 6 → 7）：
///
/// | 寄存器 | 扩展后语义 | 传旧值时 |
/// | --- | --- | --- |
/// | `rdi` | VMO 句柄 | 不变 |
/// | `rsi` | flags 位图：bit0 可写、bit1 可执行 | `0`⇒`USER_R`、`1`⇒`USER_RW`，与 P4b 逐字相同 |
/// | `rdx` | AS 句柄（`ObjRef::ASpace`） | `0` = 调用者自己的 AS（今天 = 内核那份，即 `aspace_map_self`） |
/// | `r10` | 请求的用户 VA | `0` = 内核从动态区发（P4b 的行为） |
///
/// 三条不许打折：①W+X 在**构造期**失败（`PageFlags::new` ⇒ `WxViolation` ⇒ `-1`），
/// 所以这一刀虽然开始给 X，仍然给不出 RWX；②请求的 VA **要么原样拿到、要么明确拒绝**，
/// 绝不静默改地址——这是"ELF 的 `p_vaddr` 搬不动"与"两个主人不能同信一段 VA"的交点；
/// ③失败路径必须把刚登记的 VA 保留还回去，否则动态区被失败调用吃光。
/// 映射挂进当前任务的资源袋 ⇒ 任务退出时由 `release_owned` 在锁外 drop（清叶子 + 还参考 + 放手 VA）。
#[cfg(feature = "handles")]
/// 同上：分派器不该替每个号背自己的缓冲（`sys_file_read` 的落盘块、`sys_process_start` 的
/// StartupInfo 页、`sys_object_wait` 的等待格……）。整批内联时它的序言峰值实测 10,584 字节，
/// 逐号拆开后降到只剩分派本身。
#[inline(never)]
/// 把一块**表面**铺进一个 AS（ADR-352 §2.6）。返回**每 16 页一块**的映射列表。
///
/// ## 为什么返回 Vec 而不是一个 `AspaceMapping`
///
/// `AspaceMapping` 内嵌 `frames: [u64; MAX_AS_MAP_PAGES=16]`，**表达不了 64 页的段**。
/// 而表面按段记（每段 ≤ `SEG_PAGES=64` 页）。所以一条表面要拆成多个 ≤16 页的块，
/// 每块一个 `AspaceMapping`，**全部**进资源袋——这样每一块都由它自己的 Drop 解映射，
/// 不存在"前 15 段泄漏"。
///
/// **代价**：一块 1000 页的表面 = ceil(1000/16) = **63 块**，即 63 个 `AspaceMapping`，
/// 而 `OwnedSet` 的容量是 `MAX_OWNED=24` ⇒ **装不下**。这条是硬限制，
/// 已写进 ADR-352 未决 6：表面映射要真正可用，必须先解决"资源袋装不下 63 项"。
/// 本片**明确拒绝**超过 `MAX_OWNED` 的表面映射（返回 `E_EXHAUSTED`），而不是静默泄漏。
/// 给 ktest 用的稳定入口（`t_surface_map` 直接调它）。
///
/// **为什么单独开一个**：`surface_map_blocks` 的签名里有 `mm::AspaceMapping` 与
/// `alloc::vec::Vec`，把 `pub` 铺到它上面等于把这两个类型也变成 ABI 的一部分。
/// 这里只加一层薄壳，语义一字不差。
#[cfg(all(feature = "framebuffer", feature = "handles"))]
pub(crate) fn surface_map_blocks_pub(
    slot: u16,
    gen: u32,
    as_slot: Option<u16>,
    va: mm::VirtAddr,
    flags: mm::PageFlags,
    out: &mut alloc::vec::Vec<mm::AspaceMapping>,
) -> Result<(), crate::vmo::VmoError> {
    surface_map_blocks(slot, gen, as_slot, va, flags, out)
}

#[cfg(all(feature = "framebuffer", feature = "handles"))]
#[inline(never)]
fn surface_map_blocks(
    slot: u16,
    gen: u32,
    as_slot: Option<u16>,
    va: mm::VirtAddr,
    flags: mm::PageFlags,
    out: &mut alloc::vec::Vec<mm::AspaceMapping>,
) -> Result<(), crate::vmo::VmoError> {
    use crate::display::surface;
    let info = match surface::info(slot, gen) {
        Some(i) => i,
        None => return Err(crate::vmo::VmoError::NoSuch),
    };
    let mut seg_i = 0usize;
    let mut va_off = 0u64;
    while seg_i < info.segs_len as usize {
        let seg = match surface::seg_at(slot, gen, seg_i) {
            Some(s) => s,
            None => return Err(crate::vmo::VmoError::NoSuch),
        };
        let mut done_in_seg = 0usize;
        let seg_n = seg.n as usize;
        while done_in_seg < seg_n {
            let left = seg_n - done_in_seg;
            let take = if left > mm::MAX_AS_MAP_PAGES { mm::MAX_AS_MAP_PAGES } else { left };
            let mut frames = [0u64; mm::MAX_AS_MAP_PAGES];
            let mut k = 0usize;
            while k < take {
                frames[k] = seg.base_page + (done_in_seg + k) as u64;
                k += 1;
            }
            let block_va = match mm::VirtAddr::new(va.0 + va_off * mm::PAGE as u64) {
                Some(v) => v,
                None => return Err(crate::vmo::VmoError::Mm(mm::MmError::InvalidAddress)),
            };
            let m = match as_slot {
                None => mm::aspace_map_self(&frames[..take], block_va, flags, crate::vmo::MOD_VMO),
                Some(s) => mm::aspace_map_slot(s, &frames[..take], block_va, flags, crate::vmo::MOD_VMO),
            };
            match m {
                // 已成功的块由 `out` 持有；本函数失败时调用方 drop `out` 即整批回滚。
                Ok(v) => out.push(v),
                Err(_) => return Err(crate::vmo::VmoError::Mm(mm::MmError::OutOfMemory)),
            }
            done_in_seg += take;
            va_off += take as u64;
        }
        seg_i += 1;
    }
    crate::log_info!("surface_map: 段数={} 块数={}", info.segs_len, out.len());
    Ok(())
}

#[cfg(feature = "handles")]
fn sys_aspace_map(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    // 句柄可以是 **VMO** 或 **表面**（ADR-352 §2.6：不新增映射号，给 14 号加一条臂）。
    //
    // 表面按段映射：一段最多 `SEG_PAGES=64` 页，而 `aspace_map_slot` 收的是任意长度切片，
    // 所以整段一次铺完，不需要像 VMO 那样受 `MAX_VMO_PAGES=16` 限制。
    // 代价仍在：**一块 1000 页的表面要按段调用 16 次**（16 段），而不是一次。
    // 这条写进 ADR-352 §4 负面，不藏。
    let (id, surf): (Option<crate::vmo::VmoId>, Option<(u16, u32)>) = {
        let h = crate::capability::handle::Handle(frame.rdi);
        match crate::capability::handle::resolve(h, owner, crate::capability::handle::RIGHT_MAP) {
            Ok((crate::capability::handle::ObjRef::Vmo { slot }, _)) => (Some(crate::vmo::VmoId::from_slot(slot)), None),
            #[cfg(feature = "framebuffer")]
            Ok((crate::capability::handle::ObjRef::Surface { slot, gen }, _)) => (None, Some((slot, gen))),
            Ok(_) => return E_DENIED,
            Err(e) => return handle_err(e),
        }
    };
    // 页数：VMO 查表，表面由 `pages` 字段给。
    let pages = match (id, surf) {
        (Some(v), _) => match crate::vmo::vmo_pages(v) {
            Some(n) => n,
            None => return E_BAD_HANDLE,
        },
        #[cfg(feature = "framebuffer")]
        (None, Some((slot, gen))) => match crate::display::surface::info(slot, gen) {
            Some(i) => i.pages as usize,
            None => return E_BAD_HANDLE,
        },
        _ => return E_BAD_HANDLE,
    };
    let flags = match mm::PageFlags::new(frame.rsi & 1 != 0, frame.rsi & 2 != 0, true) {
        Ok(f) => f,
        // W+X 与非法位都在这一格拒掉：给的是 -1（形状非法），不是 -4（权限）
        Err(_) => return E_INVALID,
    };
    // 先认 AS 再要 VA：句柄不对就不该占用动态区（失败路径要留零残留）
    // `rdx` 兼收两种 kind（ADR-075 决策 8）：ASpace 句柄直接用；**Proc 句柄**换成它名下那张 AS。
    // 解析放在这里（`user.rs` 属 `sched` 模块组）而不是 `handle.rs`：后者引用 `proc` 会与既有的
    // `sched → capability` 合成新的强连通分量，把 `sched` 拖进冻结的核心环（P5c-1 实测）。
    let (as_slot, map_job) = if frame.rdx == 0 {
        (None, None)
    } else {
        let (obj, _) = match crate::capability::handle::resolve(crate::capability::handle::Handle(frame.rdx), owner, crate::capability::handle::RIGHT_MAP) {
            Ok(v) => v,
            Err(e) => return handle_err(e),
        };
        match obj {
            crate::capability::handle::ObjRef::ASpace { slot, .. } => (Some(slot), None),
            crate::capability::handle::ObjRef::Proc { slot, gen } => {
                if !crate::proc::proc_live(slot, gen) {
                    return E_BAD_HANDLE;
                }
                match crate::proc::proc_aspace(slot, gen) {
                    Some((s, _)) => (Some(s), crate::proc::job_of(slot)),
                    None => return E_BAD_HANDLE,
                }
            }
            // 类型不符按 -4（与"槽不存在"分开计数，口径同 `vmo_of`）
            _ => return E_DENIED,
        }
    };
    // 显式 VA 是否占了**全局** VA 账：归还（失败回滚）与会话记账都按它走。
    let (va, va_reserved) = if frame.r10 == 0 {
        match mm::alloc_user_va_range(pages) {
            Some(v) => (v, true),
            None => return E_EXHAUSTED,
        }
    } else {
        let want = frame.r10;
        // 对齐自己判：`reserve_va_at` 也会拒非对齐，但那是"要不到地址"（-6），
        // 而**请求本身非法**应该是 -1——两种拒绝在判据里要分得开。
        if want % mm::PAGE as u64 != 0 {
            return E_INVALID;
        }
        let end = want.checked_add(pages as u64 * mm::PAGE as u64);
        // 页对齐由 `reserve_va_at` 判；这里判的是"必须落在用户半区"，
        // 高 256 项的下层表与内核共享，写那里就是违反 ADR-070 的冻结。
        if want < mm::USER_VA_BASE || end.is_none_or(|e| e > mm::USER_VA_TOP) {
            return E_INVALID;
        }
        // **固定镜像区（[USER_VA_BASE, USER_MMAP_BASE)）按 AS 记账，不占全局 VA 表**：
        // 这一段的地址就是 ET_EXEC 的 `p_vaddr`，每个进程镜像都从 `USER_VA_BASE` 起
        // （hello 与 execprobe 都在 0x1_0000_0000）。全局表若也登记它，第二个进程永远
        // 装不进同一段 VA——A3 实测：execprobe（自己坐在 0x1_0000_0000）经 14 号把 hello
        // 铺进子 AS 时回 -6，卡死在第一段。冲突判定由 `aspace_map_slot` 的**目标 AS 整段
        // 查重**兜底（`map_shared` 先整段查再铺），与内核装载器 `load_into` 同一口径
        // ——它从不进全局表。动态区（>= USER_MMAP_BASE）仍占全局账：那里是内核发号，
        // 跨 AS 也不该重号。
        let reserved = if want < mm::USER_MMAP_BASE {
            false
        } else {
            if !mm::reserve_va_at(want, pages) {
                return E_EXHAUSTED;
            }
            true
        };
        match mm::VirtAddr::new(want) {
            Some(v) => (v, reserved),
            None => {
                if reserved {
                    mm::release_va(want);
                }
                return E_INVALID;
            }
        }
    };
    // **表面按段铺**：每段最多 `SEG_PAGES=64` 页，而 `AspaceMapping` 只装得下 16 页，
    // 所以一条表面会拆成**多个块**（每块 ≤16 页）。VMO 仍走原来那一条，行为一字不变。
    //
    // `blocks` 持有全部块：成功时逐块进资源袋，失败时整批 Drop 自动回滚。
    let mut blocks: alloc::vec::Vec<mm::AspaceMapping> = alloc::vec::Vec::new();
    #[cfg(feature = "framebuffer")]
    let is_surface = surf.is_some();
    #[cfg(not(feature = "framebuffer"))]
    let is_surface = false;
    if is_surface {
        #[cfg(feature = "framebuffer")]
        if let Some((slot, gen)) = surf {
            if let Err(_) = surface_map_blocks(slot, gen, as_slot, va, flags, &mut blocks) {
                // 已铺的块随 `blocks` 一起 drop（自动解映射），VA 也要还。
                if va_reserved {
                    mm::release_va(va.0);
                }
                return E_EXHAUSTED;
            }
        }
    } else {
        let m = match id {
            Some(v) => match as_slot {
                None => crate::vmo::vmo_map_self(v, va, flags),
                Some(s) => crate::vmo::vmo_map_slot(v, s, va, flags),
            },
            None => return E_BAD_HANDLE,
        };
        match m {
            Ok(v) => blocks.push(v),
            Err(_) => {
                if va_reserved {
                    mm::release_va(va.0);
                }
                return E_EXHAUSTED;
            }
        }
    }
    // 页额度与资源袋按**块**走：先算总页数（额度记账用），再逐块登记。
    let total_pages: usize = blocks.iter().map(|b| b.pages()).sum();
    let m = match blocks.pop() {
        Some(m) => m,
        None => {
            if va_reserved {
                mm::release_va(va.0);
            }
            return E_EXHAUSTED;
        }
    };
    // **页额度记账（P6b 余下，Q7 的第二项）**：只有铺进"某个进程名下的 AS"才记，
    // 内核自己的 AS 与用例自建的 AS 不属于任何 Job ⇒ 不记。记账在映射成功之后：
    // 额度不够就把这份映射当场丢掉（还没进资源袋，所以直接 drop 是安全的，不持锁），
    // 并把刚登记的 VA 还回去 ⇒ 失败不留半截。
    // ADR-098：这个 VA 是从**全局**表里占的（动态区/固定地址都算），会话装载作用域里要记账。
    // **记在这里而不是 `own_current` 之后**：那一步把映射塞进调用者的袋子，而调用者
    // （park 主任务）永不退出 ⇒ 袋不落地 ⇒ 这条 VA 的 `release_va` 等于永远不执行。
    if va_reserved {
        let _ = note_va_current(va.0);
    }
    if let Some(s) = as_slot {
        let job = map_job.or_else(|| crate::proc::job_of_aspace(s));
        if let Some(job) = job {
            if crate::proc::job_charge_pages(job, total_pages as u64).is_err() {
                drop(m);
                drop(blocks);
                if va_reserved {
                    mm::release_va(va.0);
                }
                return E_EXHAUSTED;
            }
        }
    }
    // **逐块进袋**：一块表面可能拆成多个 `AspaceMapping`，每块各自 Drop 解映射。
    // 袋子满了（`MAX_OWNED=24`）就整体失败——**不静默漏掉后面的块**。
    // 一块 1000 页的表面要 63 块，今天**必然装不下**，这是 ADR-352 未决 6 的硬限制。
    for b in blocks.drain(..) {
        if crate::sched::own_current(crate::sched::OwnedItem::AsMap(b)).is_err() {
            drop(m);
            if va_reserved {
                mm::release_va(va.0);
            }
            return E_EXHAUSTED;
        }
    }
    match crate::sched::own_current(crate::sched::OwnedItem::AsMap(m)) {
        Ok(()) => va.0,
        // 袋子满了：own_current 会**先放 RUNQ 再 drop**，映射与 VA 都由那个 Drop 还掉
        Err(_) => {
            E_EXHAUSTED
        }
    }
}

/// 给一个**刚绑定的**进程预置 0/1/2 三个标准流（ADR-187）。
///
/// ## 为什么在 `process_start` 而不在 `proc_create`
///
/// 句柄的 owner 是 `(任务全局下标, 任务 id)`，而 `proc_create` 时**还没有线程**——
/// 没有 owner 就无法建句柄。
///
/// POSIX 的语义也是这样：`fork` 出来的子进程继承父进程的 fd 表，而「这个进程真的能跑」
/// 是 `exec` 之后的事。我们的 `process_start` 正好是那个时刻。
///
/// ## 三个 fd 都指向同一个 Console 句柄
///
/// 今天没有「输入流」与「输出流」的区分——Console 对象同时支持读写。
/// 所以 0/1/2 指向**同一个**句柄是正确的最小实现。
///
/// 将来要做「stderr 单独重定向」时，需要三个独立句柄（`dup` 出三份），那是未决 1。
///
/// ## 失败不阻断启动
///
/// 预置失败（内存不足）只记日志，**不阻止进程启动**——
/// 一个没有 stdio 但能跑的程序，比一个起不来的程序有用。
/// 惰性预置 stdio（ADR-187 决策 3）。
///
/// ## 为什么惰性
///
/// 建 Console 句柄会让 `handle::live()` 涨 1，而 `psys` 的收场判据是 `live == h0`。
/// 那个判据是对的——**启动一个进程不该凭空多占句柄名额**。
///
/// 所以只在「真的要用 fd 0/1/2」时才建。
#[cfg(feature = "handles")]
fn ensure_stdio(gidx: usize, tid: u32, pid: u16, pgen: u32) {
    // 状态住在 `ProcEntry` 里（见 `proc::proc_stdio_claim`）：按 `(槽, 世代)` 认领，
    // 没有 pid 上限，槽被 reap 复用时状态随 `PROC_EMPTY` 复位。
    //
    // 三态：同一进程的多个线程同时第一次碰 stdio 时，只有一个 `Mine` 去预置；
    // 其余看到 `Busy` 就让出 CPU 等它做完——否则它们会带着空 fd 表继续走、回 `E_BAD_FD`。
    // 循环有界：认领者的预置是一次句柄分配 + 几次写，不会长时间占用；
    // 即使认领者被杀（进程 reap ⇒ 状态变 `Gone`），循环也会因 `Gone` 而退出。
    use crate::proc::StdioClaim;
    let mut spins = 0u32;
    loop {
        match crate::proc::proc_stdio_claim(pid, pgen) {
            StdioClaim::Mine => {
                preset_std_for(gidx, tid, pid, pgen);
                let _ = crate::proc::proc_stdio_finish(pid, pgen);
                return;
            }
            StdioClaim::Done | StdioClaim::Gone => return,
            StdioClaim::Busy => {
                spins += 1;
                if spins > 100_000 {
                    // 认领者没在合理时间内收尾：不无限等，按"没有 stdio 但能跑"退出（ADR-187 决策 3）。
                    crate::log_warn!("stdio: 进程 {} 等预置超时，放弃等待", pid);
                    return;
                }
                crate::sched::yield_now();
            }
        }
    }
}

#[cfg(feature = "handles")]
fn preset_std_for(gidx: usize, tid: u32, pid: u16, pgen: u32) {
    let owner = (gidx, tid);
    // **只建一个 Console 句柄，三个 fd 都指向它**（ADR-187 决策 2）。
    //
    // 第一版建了三个（`dup` 出三份），结果 `handle::live()` 涨了 3 ⇒
    // `psys` 的 `live == h0` 收场判据红，而且 `start_ok` 的 `nhandles == 4`
    // 也跟着红。**判据没错**：stdio 不该凭空多占句柄名额。
    //
    // POSIX 里 0/1/2 是三个**独立的**打开文件描述，但我们的 Console 对象
    // 同时支持读写，所以一个句柄服务三个 fd 是正确的最小实现。
    let rights = crate::capability::handle::RIGHT_READ | crate::capability::handle::RIGHT_WRITE;
    let Ok(h) = crate::capability::handle::grant_console(owner, rights, 0) else {
        crate::log_warn!("stdio: 预置 0/1/2 失败（进程 {} 起来但没有 stdio）", pid);
        return;
    };
    let (h_in, h_out, h_err) = (h, h, h);
    let Some(mut t) = crate::proc::proc_fd_table(pid, pgen) else {
        crate::log_warn!("stdio: 取不到 fd 表（进程 {}）", pid);
        return;
    };
    if t.preset_std(h_in, h_out, h_err).is_err() {
        crate::log_warn!("stdio: preset_std 失败（进程 {}）", pid);
        return;
    }
    // 扩容之后容量可能变了，写回主人（ADR-180 补记二）
    let _ = crate::proc::proc_set_fd_table(pid, pgen, t.base(), t.cap());
    crate::log_info!(
        "stdio: 进程 {} 预置 0/1/2 完成 used={} cap={}",
        pid, t.used(), t.cap()
    );
}

/// 16 号停线程用的 token：**不注册任何等待队列项**（它不等事件，只等 16 号），
/// 所以 `terminate_task` 里那两句摘链天然是无效操作。seq 由 `(gidx, id)` 确定性推出，
/// 15 号与 16 号各自算一遍就必然相同，不需要把 token 存在任何表里。
#[cfg(feature = "handles")]
fn start_token(gidx: usize, id: u32) -> crate::sync::WaitToken {
    crate::sync::WaitToken { queue: 15, seq: ((gidx as u64) << 32) | u64::from(id) }
}

#[cfg(feature = "handles")]
fn kind_of(o: &crate::capability::handle::ObjRef) -> u32 {
    match o {
        crate::capability::handle::ObjRef::Console(_) => KIND_CONSOLE,
        crate::capability::handle::ObjRef::File(_) => KIND_FILE,
        #[cfg(feature = "fs-open")]
        crate::capability::handle::ObjRef::VfsFile { .. } => KIND_FILE,
        #[cfg(feature = "fs-open")]
        crate::capability::handle::ObjRef::VfsDir { .. } => KIND_DIR,
        #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
        crate::capability::handle::ObjRef::AuroraFile { .. } => KIND_FILE,
        #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
        crate::capability::handle::ObjRef::AuroraDir { .. } => KIND_DIR,
        #[cfg(feature = "proc-dev")]
        crate::capability::handle::ObjRef::SynthFile { .. } => KIND_FILE,
        #[cfg(feature = "proc-dev")]
        crate::capability::handle::ObjRef::SynthDir { .. } => KIND_DIR,
        #[cfg(feature = "mount")]
        crate::capability::handle::ObjRef::Mount { .. } => KIND_MOUNT,
        crate::capability::handle::ObjRef::Vmo { .. } => KIND_VMO,
        crate::capability::handle::ObjRef::Job { .. } => KIND_JOB,
        crate::capability::handle::ObjRef::Proc { .. } => KIND_PROC,
        crate::capability::handle::ObjRef::ASpace { .. } => KIND_ASPACE,
        crate::capability::handle::ObjRef::Thread { .. } => KIND_THREAD,
        crate::capability::handle::ObjRef::Socket { .. } => KIND_SOCKET,
        #[cfg(feature = "pipe")]
        crate::capability::handle::ObjRef::Pipe { .. } => KIND_PIPE,
        #[cfg(feature = "framebuffer")]
        crate::capability::handle::ObjRef::Surface { .. } => KIND_SURFACE,
        #[cfg(feature = "handles")]
        crate::capability::handle::ObjRef::Event { .. } => KIND_EVENT,
    }
}

/// 16 号失败路径的回滚（ADR-075 决策 3 的"②③任一步失败必须回滚②"）。
/// `transfer_rollback` **交回一个可用名字**：bump 之后发送方原来那个句柄也死了，
/// 只有这个新名字 close 得掉那格；不 close 就是永久漏一份对象引用（P5c-3a 实测：
/// 漏一份 VMO 引用与一帧，并把后面 14 格用例的收尾闸全打红）。
#[cfg(feature = "handles")]
fn undo_transfers(newvals: &[u64], done: usize, child: (usize, u32), parent: (usize, u32)) {
    for v in newvals.iter().take(done) {
        if let Ok(restored) = crate::capability::handle::transfer_rollback(crate::capability::handle::Handle(*v), child, parent) {
            let _ = crate::capability::handle::close(restored, parent);
        }
    }
}

/// 11：造一个进程（要带 `CREATE` 的 Job 句柄）。**只返回 Proc 句柄**（ADR-075 决策 8）：
/// 子进程的 AS 由内核建、记在 proc 表里，父进程要往子 AS 铺映射就用 14 号的 `rdx` 出示这个 Proc 句柄。
/// 每一步失败都把前面几步收干净（AS → 进程名额），不留半截。
#[cfg(feature = "handles")]
/// 同上：分派器不该替每个号背自己的缓冲（`sys_file_read` 的落盘块、`sys_process_start` 的
/// StartupInfo 页、`sys_object_wait` 的等待格……）。整批内联时它的序言峰值实测 10,584 字节，
/// 逐号拆开后降到只剩分派本身。
#[inline(never)]
fn sys_process_create(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let (obj, _) = match crate::capability::handle::resolve(crate::capability::handle::Handle(frame.rdi), owner, crate::capability::handle::RIGHT_CREATE) {
        Ok(v) => v,
        Err(e) => return handle_err(e),
    };
    let (job, jgen) = match obj {
        crate::capability::handle::ObjRef::Job { slot, gen } => (slot, gen),
        _ => return E_DENIED,
    };
    if !crate::proc::job_live(job, jgen) {
        return E_BAD_HANDLE;
    }
    let parent_pid = crate::sched::proc_id_of(owner.0);
    let pid = match crate::proc::proc_create_with_parent(job, parent_pid) {
        Ok(p) => p,
        Err(_) => { crate::log_info!("11: proc_create Exhausted"); return E_EXHAUSTED; }
    };
    let pgen = crate::proc::proc_gen(pid).unwrap_or(0);
    let (aslot, agen) = match crate::mm::aspace_new_kernel() {
        Some(v) => v,
        None => {
            let _ = crate::proc::proc_discard(pid);
            crate::log_info!("11: aspace_new Exhausted"); return E_EXHAUSTED;
        }
    };
    if crate::proc::proc_set_aspace(pid, aslot, agen).is_err() {
        crate::mm::aspace_destroy(aslot);
        let _ = crate::proc::proc_discard(pid);
        crate::log_info!("11: set_aspace fail Exhausted"); return E_EXHAUSTED;
    }
    let rights = crate::capability::handle::RIGHT_READ | crate::capability::handle::RIGHT_WRITE | crate::capability::handle::RIGHT_MAP
        | crate::capability::handle::RIGHT_DUP | crate::capability::handle::RIGHT_TRANSFER;
    match crate::capability::handle::grant_proc(owner, pid, pgen, rights) {
        Ok(h) => h.0,
        Err(e) => {
            crate::mm::aspace_destroy(aslot);
            let _ = crate::proc::proc_discard(pid);
            handle_err(e)
        }
    }
}

#[cfg(feature = "fault-thread-grant-fail")]
static THREAD_GRANT_FAIL: AtomicBool = AtomicBool::new(false);

#[cfg(feature = "fault-thread-grant-fail")]
pub(crate) fn set_thread_grant_fail_for_test(fail: bool) {
    THREAD_GRANT_FAIL.store(fail, Ordering::Release);
}

/// 15：在子进程的 AS 里建一条线程，**建出来就停住**，等 16 号回填完 `StartupInfo` 才放它跑。
///
/// 为什么 spawn 与 block 之间不会被抢走：两条用户→内核入口都关 IF——`int 0x80` 是**中断门**
/// （`idt_gate` 的 `trap_gate = (v == 2)`，0x80 不在其中），SYSCALL 快路径的 `SFMASK` 含 `0x200`。
/// 所以这一段没有 tick 能插进来把刚建好的线程换上去跑（那会让它看到没回填的表）。
#[cfg(feature = "handles")]
/// 同上：分派器不该替每个号背自己的缓冲（`sys_file_read` 的落盘块、`sys_process_start` 的
/// StartupInfo 页、`sys_object_wait` 的等待格……）。整批内联时它的序言峰值实测 10,584 字节，
/// 逐号拆开后降到只剩分派本身。
#[inline(never)]
fn sys_thread_create(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let (obj, _) = match crate::capability::handle::resolve(crate::capability::handle::Handle(frame.rdi), owner, crate::capability::handle::RIGHT_WRITE) {
        Ok(v) => v,
        Err(e) => return handle_err(e),
    };
    let (pid, pgen) = match obj {
        crate::capability::handle::ObjRef::Proc { slot, gen } => (slot, gen),
        _ => return E_DENIED,
    };
    if !crate::proc::proc_live(pid, pgen) {
        return E_BAD_HANDLE;
    }
    let Some((aslot, _)) = crate::proc::proc_aspace(pid, pgen) else { return E_BAD_HANDLE };
    let entry = frame.rsi;
    let sp = frame.rdx;
    if entry < mm::USER_VA_BASE || entry >= mm::USER_VA_TOP || sp < mm::USER_VA_BASE || sp > mm::USER_VA_TOP {
        return E_INVALID;
    }
    // 第二台仪器：读**子 AS** 的生效位，不是"调用方说它映了"。入口要可执行、栈顶那一页要可写。
    let ok_code = mm::aspace_effective_flags(aslot, entry).is_some_and(|f| f.user && f.executable);
    let ok_stack = sp > mm::USER_VA_BASE
        && mm::aspace_effective_flags(aslot, sp - 1).is_some_and(|f| f.user && f.writable);
    if !ok_code || !ok_stack {
        return E_INVALID;
    }
    // PML4 必须在 spawn 前取好：spawn 后新任务已可运行，再等 VMM 可能被 tick 换入。
    let pml4 = match mm::aspace_pml4_of(aslot) {
        Some(root) => root,
        None => return E_BAD_HANDLE,
    };
    // 先登记再 spawn（ADR-073 的顺序：反序的话任务可能两步之间就跑完，那条边看到 NO_PROC）
    if crate::proc::proc_attach_thread(pid).is_err() {
        return E_EXHAUSTED;
    }
    let g = match crate::sched::spawn_user_parked(entry, sp, frame.r10, crate::sched::OwnedSet::new()) {
        Ok(v) => v,
        Err(_) => {
            let _ = crate::proc::proc_detach_thread(pid);
            return E_EXHAUSTED;
        }
    };
    let id = crate::sched::id_of(g);
    if !crate::sched::set_aspace_root(g, aslot, pml4) {
        let _ = crate::sched::terminate_task(g);
        let _ = crate::proc::proc_detach_thread(pid);
        return E_EXHAUSTED;
    }
    if !crate::sched::set_proc_id(g, pid) {
        let _ = crate::sched::terminate_task(g);
        let _ = crate::proc::proc_detach_thread(pid);
        return E_EXHAUSTED;
    }
    // **stdio 不在启动路径上无条件建**（ADR-187 实测教训）：
    //
    // 建一个 Console 句柄会让 `handle::live()` 涨 1，而 `psys` 的收场判据是
    // `live == h0`（「比基线，不比 0」）。那个判据是对的：**启动一个进程不该
    // 凭空多占句柄名额**。
    //
    // 所以 stdio 走**惰性**：进程第一次真的要用 fd 0/1/2 时，由 `fd_lookup` 触发。
    // 见 `ensure_stdio`。
    let _ = (pid, pgen);
    // 线程在 spawn 时已经是 start-token 停住态（spawn_user_parked），16/84 号负责放行。
    // 要带 WRITE：16/84 号“放它跑”是对这条线程的写操作，只有 READ/TRANSFER 的名字不该能启动它
    let rights = crate::capability::handle::RIGHT_READ | crate::capability::handle::RIGHT_WRITE
        | crate::capability::handle::RIGHT_DUP | crate::capability::handle::RIGHT_TRANSFER;
    #[cfg(feature = "fault-thread-grant-fail")]
    let granted: Result<crate::capability::handle::Handle, crate::capability::handle::HErr> =
        if THREAD_GRANT_FAIL.load(Ordering::Acquire) {
            Err(crate::capability::handle::HErr::Exhausted)
        } else {
            crate::capability::handle::grant_thread(owner, g, id, rights)
        };
    #[cfg(not(feature = "fault-thread-grant-fail"))]
    let granted = crate::capability::handle::grant_thread(owner, g, id, rights);
    match granted {
        Ok(h) => h.0,
        Err(e) => {
            let _ = crate::sched::terminate_task(g);
            handle_err(e)
        }
    }
}



#[cfg(feature = "handles")]
#[inline(never)]
fn sys_thread_start(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let (obj, _) = match crate::capability::handle::resolve(crate::capability::handle::Handle(frame.rdi), owner, crate::capability::handle::RIGHT_WRITE) {
        Ok(v) => v,
        Err(e) => return handle_err(e),
    };
    let (gidx, tid) = match obj {
        crate::capability::handle::ObjRef::Thread { gidx, id } => (gidx, id),
        _ => return E_DENIED,
    };
    if !crate::sched::thread_live(gidx, tid) {
        return E_BAD_HANDLE;
    }
    if !crate::sched::set_thread_arg(gidx, frame.rsi)
        || !crate::sched::wake_task(gidx, start_token(gidx, tid))
    {
        return E_BAD_HANDLE;
    }
    0
}

#[cfg(feature = "handles")]
fn si_put32(vid: crate::vmo::VmoId, off: usize, v: u32) -> bool {
    crate::vmo::vmo_write(vid, off, &v.to_le_bytes()) == Ok(4)
}

#[cfg(feature = "handles")]
fn si_put64(vid: crate::vmo::VmoId, off: usize, v: u64) -> bool {
    crate::vmo::vmo_write(vid, off, &v.to_le_bytes()) == Ok(8)
}

/// 16 号失败路径的全套回滚：转移逐条回滚并 close 掉交回来的名字，内核自己 grant 的那几个也关掉。
#[cfg(feature = "handles")]
fn undo_start(
    newvals: &[u64],
    done: usize,
    granted: &[u64],
    ng: usize,
    child: (usize, u32),
    parent: (usize, u32),
) {
    undo_transfers(newvals, done, child, parent);
    for v in granted.iter().take(ng) {
        let _ = crate::capability::handle::close(crate::capability::handle::Handle(*v), child);
    }
}



// ---------------------------------------------------------------- S4：执行字节的绑定（ADR-116）

/// 一条 `PT_LOAD` 的"文件偏移 ↔ 用户 VA"对：绑定比对按它把盘上字节映射到子 AS 的地址上。
#[cfg(feature = "fs-open")]
#[derive(Clone, Copy)]
struct LoadSeg {
    off: u64,
    va: u64,
    len: u64,
}

#[cfg(feature = "fs-open")]
const LOAD_SEGS_MAX: usize = 8;
/// 用户 PTE 里的物理帧号掩码（4 KiB 粒度）。与 `mm.rs` 的页表常量同源，这里只借它取帧。
#[cfg(feature = "fs-open")]
const PTE_FRAME: u64 = 0x000F_FFFF_FFFF_F000;

/// 从镜像前缀（磁盘上的 `ehdr` + 程序头表）读出 `PT_LOAD` 段表（只收可执行段）。
/// 只吃前缀、**不要求整份镜像在内存**（16 号是流式读的）；任何越界/畸形都给 `None`。
#[cfg(feature = "fs-open")]
fn exec_segments(prefix: &[u8], file_len: usize) -> Option<([LoadSeg; LOAD_SEGS_MAX], usize)> {
    fn le16(b: &[u8], at: usize) -> Option<u16> {
        let s = b.get(at..at + 2)?;
        Some(u16::from_le_bytes([s[0], s[1]]))
    }
    fn le32(b: &[u8], at: usize) -> Option<u32> {
        let s = b.get(at..at + 4)?;
        Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }
    fn le64(b: &[u8], at: usize) -> Option<u64> {
        let s = b.get(at..at + 8)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(s);
        Some(u64::from_le_bytes(a))
    }
    if prefix.len() < 64 || prefix[0..4] != [0x7f, b'E', b'L', b'F'] || prefix[4] != 2 {
        return None;
    }
    let phoff = le64(prefix, 32)? as usize;
    let phentsize = le16(prefix, 54)? as usize;
    let phnum = le16(prefix, 56)? as usize;
    if phentsize < 56 {
        return None;
    }
    let table_end = phoff.checked_add(phnum.checked_mul(phentsize)?)?;
    if table_end > prefix.len() {
        return None;
    }
    let mut segs = [LoadSeg { off: 0, va: 0, len: 0 }; LOAD_SEGS_MAX];
    let mut n = 0usize;
    for i in 0..phnum {
        let at = phoff + i * phentsize;
        if le32(prefix, at)? != 1 {
            continue;
        }
        // 只比**可执行段**：绑定管的是"指令流"，数据段在运行期本来就会被合法改写
        // （装载器写标志、将来的重定位），拿它当"换字节"会把正常装载判成撒谎。
        let flags = le32(prefix, at + 4)?;
        if flags & 1 == 0 {
            continue;
        }
        let off = le64(prefix, at + 8)?;
        let va = le64(prefix, at + 16)?;
        let filesz = le64(prefix, at + 32)?;
        if filesz == 0 {
            continue;
        }
        let end = off.checked_add(filesz)?;
        if end > file_len as u64 {
            return None;
        }
        if va < crate::mm::USER_VA_BASE || va.checked_add(filesz)? > crate::mm::USER_VA_TOP {
            return None;
        }
        if n >= LOAD_SEGS_MAX {
            return None;
        }
        segs[n] = LoadSeg { off, va, len: filesz };
        n += 1;
    }
    Some((segs, n))
}

/// 子 AS 里 `[va, va+bytes.len())` 与给定字节逐个相等？逐页取叶子、要 present+user、
/// 走 HHDM 别名读物理帧；未映射、巨页、字节不同都返回 `false`。
#[cfg(feature = "fs-open")]
fn child_bytes_eq(as_slot: u16, mut va: u64, mut want: &[u8]) -> bool {
    while !want.is_empty() {
        let off_in_page = (va & (crate::mm::PAGE as u64 - 1)) as usize;
        let take = core::cmp::min(crate::mm::PAGE - off_in_page, want.len());
        let Some(pte) = crate::mm::aspace_leaf_slot(as_slot, crate::mm::VirtAddr(va)) else {
            crate::log_warn!("exec-verify: 绑定叶子缺 va={:#x} slot={}", va, as_slot);
            return false;
        };
        if pte & 1 == 0 || pte & (1 << 2) == 0 || pte & (1 << 7) != 0 {
            return false;
        }
        let phys = crate::mm::PhysAddr((pte & PTE_FRAME) + off_in_page as u64);
        // SAFETY: 帧号来自**目标 AS 的叶子 PTE**（present|user、非巨页），加了页内偏移的物理地址
        //         仍在这一页内；HHDM 覆盖全部物理内存（RW 恒等映射），`take` 不超过页内剩余字节。
        //         借用只在本次比较内活着，不解引用出 `want` 的长度。
        let got = unsafe { core::slice::from_raw_parts(phys.via_hhdm().0 as *const u8, take) };
        if got != &want[..take] {
            let mut k = 0usize;
            while k < take && got[k] == want[k] {
                k += 1;
            }
            crate::log_warn!(
                "exec-verify: 绑定字节不符 va={:#x} 差在第 {} 字节",
                va + k as u64, k
            );
            return false;
        }
        va += take as u64;
        want = &want[take..];
    }
    true
}

/// S4c（ADR-116）：把子 AS 里**可执行段**的帧封存起来——16 号返回后，父进程即便还握着
/// 段 VMO 的写句柄，`vmo_write` 也会撞上 `Sealed`（TOCTOU 窗口就此关掉，不再是"只在 16 那一刻"）。
#[cfg(feature = "fs-open")]
fn seal_exec_frames(as_slot: u16, segs: &[LoadSeg]) -> bool {
    for s in segs {
        let mut va = s.va;
        let end = match s.va.checked_add(s.len) {
            Some(e) => e,
            None => return false,
        };
        while va < end {
            let Some(pte) = crate::mm::aspace_leaf_slot(as_slot, crate::mm::VirtAddr(va)) else {
                return false;
            };
            if pte & 1 == 0 || pte & (1 << 2) == 0 || pte & (1 << 7) != 0 {
                return false;
            }
            let frame = (pte & PTE_FRAME) / crate::mm::PAGE as u64;
            if !crate::mm::frame_seal(frame) {
                return false;
            }
            va = (va & !(crate::mm::PAGE as u64 - 1)) + crate::mm::PAGE as u64;
        }
    }
    true
}

/// 一段盘上字节（文件偏移 `file_off` 起）与它落在的每个 `PT_LOAD` 在子 AS 里的副本比。
#[cfg(feature = "fs-open")]
fn exec_binding_chunk(as_slot: u16, segs: &[LoadSeg], file_off: u64, data: &[u8]) -> bool {
    let end = match file_off.checked_add(data.len() as u64) {
        Some(e) => e,
        None => return false,
    };
    for s in segs {
        let a = core::cmp::max(file_off, s.off);
        let b = core::cmp::min(end, s.off + s.len);
        if a >= b {
            continue;
        }
        let va = s.va + (a - s.off);
        let slice = &data[(a - file_off) as usize..(b - file_off) as usize];
        if !child_bytes_eq(as_slot, va, slice) {
            crate::log_warn!(
                "exec-verify: 绑定段 seg_va={:#x} seg_len={} 块 file_off={:#x}",
                s.va, s.len, file_off
            );
            return false;
        }
    }
    true
}
// ---------------------------------------------------------------- S2：16 号的验签闸（ADR-115）

#[cfg(feature = "fs-open")]
static EXEC_VERIFIED: AtomicU64 = AtomicU64::new(0);
#[cfg(feature = "fs-open")]
static EXEC_DENIED: AtomicU64 = AtomicU64::new(0);
#[cfg(feature = "fs-open")]
static EXEC_UNSIGNED: AtomicU64 = AtomicU64::new(0);

/// 三本账：通过 / 拒启 / 无覆盖放行。S3 的判定行与宿主注入读的就是这三个数。
#[cfg(feature = "fs-open")]
#[must_use]
pub fn exec_verify_counters() -> (u64, u64, u64) {
    (
        EXEC_VERIFIED.load(Ordering::Relaxed),
        EXEC_DENIED.load(Ordering::Relaxed),
        EXEC_UNSIGNED.load(Ordering::Relaxed),
    )
}

#[cfg(feature = "fs-open")]
fn exec_deny(name: &str, why: &str) -> u64 {
    EXEC_DENIED.fetch_add(1, Ordering::Relaxed);
    crate::log_warn!("exec-verify: 判=拒 原因={} 名={}", why, name);
    E_INVALID
}

/// args 区首串（argv[0]）。形状：非空、NUL 结尾、可打印 ASCII、以 '/' 开头。
/// 不满足 ⇒ `None`：它不可能等于内核绝对覆盖名，按"无覆盖"处理（ADR-115 未决 1）。
#[cfg(feature = "fs-open")]
fn argv0_of(args: &[u8]) -> Option<&str> {
    let end = args.iter().position(|b| *b == 0)?;
    if end == 0 || end > crate::sign::PATH_BYTES - 1 {
        return None;
    }
    let name = &args[..end];
    if name[0] != b'/' || !name.iter().all(|b| (0x21..=0x7e).contains(b)) {
        return None;
    }
    core::str::from_utf8(name).ok()
}

/// 包在且包名 == argv[0] ⇒ 按内核路径开文件、流式摘要、与已验证记录比；任一不符 ⇒ `Some(-1)`。
/// `None` = 放行（通过，或这名字不被任何包覆盖）。
///
/// 签名本身在 BOOT 阶段对同一块盘上的包验过（`sign::publish_cover`）；这里比的是它承诺的
/// 名字与载荷摘要。**不重读 24 KiB 公钥/签名**：那需要每个 CPU 一份静态区，而"验的与跑的是
/// 同一块盘"的性质由启动阶段那一次验签已经给出（ADR-115 补记三记这笔取舍）。
#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
use crate::{filesystem as fsys_exec_ns};
#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
use fsys_exec_ns::aurorafs as afs_exec_mod;
#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
use fsys_exec_ns::vfs as vfs_exec_mod;
#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
use crate::{sign as sign_exec_mod};

/// ADR-886：AuroraFS 文件的签名覆盖执行校验。与 FAT 分支同一判据：流式读盘算 SHA-256、
/// 解析可执行段并比对子 AS 内实际映射字节、封存可执行帧；任何不符 fail-closed 拒启。
#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
fn exec_gate_aurora(
    name: &str,
    port: u8,
    part: Option<crate::filesystem::vfs::Partition>,
    cursor: afs_exec_mod::AuroraCursor,
    size: usize,
    as_slot: u16,
) -> Option<u64> {
    // ADR-895 S3.1：exec 验签读块必须与打开时同一分区视图（与 FAT 分支 with_mounted_fs
    // 同判据）——分区根上游标是分区内相对 LBA，退回整盘会读到保护性 MBR。闭包类型由
    // 内层函数签名推导。
    let whole = vfs_exec_mod::AhciDisk { port };
    match part {
        None => exec_gate_aurora_view(name, &whole, cursor, size, as_slot),
        Some(p) => exec_gate_aurora_view(
            name,
            &vfs_exec_mod::PartitionView { inner: &whole, part: p },
            cursor,
            size,
            as_slot,
        ),
    }
}

#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
fn exec_gate_aurora_view(
    name: &str,
    disk: &dyn vfs_exec_mod::Block,
    mut cursor: afs_exec_mod::AuroraCursor,
    size: usize,
    as_slot: u16,
) -> Option<u64> {
    let cov = sign_exec_mod::cover();
    if size != cov.pay_len {
        return Some(exec_deny(name, "大小不符"));
    }
    let mut buf = [0u8; 512];
    let mut plen = 0usize;
    while plen < buf.len() {
        match cursor.read_chunk(disk, &mut buf[plen..]) {
            Ok(0) => break,
            Ok(n) => plen += n,
            Err(_) => return Some(exec_deny(name, "读盘失败")),
        }
    }
    let mut h = sign_exec_mod::Hasher::new();
    h.update(&buf[..plen]);
    let Some((segs, nseg)) = exec_segments(&buf[..plen], size) else {
        return Some(exec_deny(name, "镜像头不符"));
    };
    if !exec_binding_chunk(as_slot, &segs[..nseg], 0, &buf[..plen]) {
        return Some(exec_deny(name, "映射不符"));
    }
    let mut got = plen;
    if got > cov.pay_len {
        return Some(exec_deny(name, "超长"));
    }
    if cursor.seek(disk, plen as u32).is_err() {
        return Some(exec_deny(name, "读盘失败"));
    }
    loop {
        match cursor.read_chunk(disk, &mut buf) {
            Ok(0) => break,
            Ok(n) => {
                h.update(&buf[..n]);
                if !exec_binding_chunk(as_slot, &segs[..nseg], got as u64, &buf[..n]) {
                    return Some(exec_deny(name, "映射不符"));
                }
                got += n;
                if got > cov.pay_len {
                    return Some(exec_deny(name, "超长"));
                }
            }
            Err(_) => return Some(exec_deny(name, "读盘失败")),
        }
    }
    let d = h.finish();
    if got != cov.pay_len || d != cov.pay_digest {
        return Some(exec_deny(name, "摘要不符"));
    }
    if !seal_exec_frames(as_slot, &segs[..nseg]) {
        return Some(exec_deny(name, "封存失败"));
    }
    EXEC_VERIFIED.fetch_add(1, Ordering::Relaxed);
    crate::log_info!("exec-verify: 判=通过 名={} 字节={}", name, got);
    None
}

#[cfg(feature = "fs-open")]
#[inline(never)]
fn exec_gate(name: &str, as_slot: u16) -> Option<u64> {
    use crate::filesystem::fs_open::{self, Opened};

    let cov = crate::sign::cover();
    // 裁决（2026-11-18）：读不到包 ⇒ 无法证明覆盖 ⇒ 对任何绝对名字 fail-closed。
    if cov.state == crate::sign::COVER_UNKNOWN {
        return Some(exec_deny(name, "包读不到"));
    }
    let covered = cov.state != crate::sign::COVER_ABSENT
        && crate::sign::path_in_field(&cov.path_field) == Some(name.as_bytes());
    if !covered {
        EXEC_UNSIGNED.fetch_add(1, Ordering::Relaxed);
        crate::log_info!("exec-verify: 判=无覆盖 名={}", name);
        return None;
    }
    if cov.state != crate::sign::COVER_VERIFIED {
        return Some(exec_deny(name, "包无效"));
    }
    let (port, part, cursor, size) = match fs_open::open(name, fs_open::OPEN_READ_ONLY) {
        Ok(Opened::File { port, part, cursor, stat }) => (port, part, cursor, stat.size as usize),
        Ok(Opened::Dir { .. }) => return Some(exec_deny(name, "不是文件")),
        #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
        Ok(Opened::AuroraFile { port, part, cursor, stat }) =>
            return exec_gate_aurora(name, port, part, cursor, stat.size as usize, as_slot),
        // ADR-890 修复既有缺陷：ADR-886 拆合臂时漏了本臂的 cfg，纯 fs-open 档
        // （无 aurorafs）编译 E0599。与上一条同门控。
        #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
        Ok(Opened::AuroraDir { .. }) =>
            return Some(exec_deny(name, "不是文件")),
        #[cfg(feature = "proc-dev")]
        Ok(Opened::Synth { .. }) =>
            return Some(exec_deny(name, "合成节点不可执行")),
        Err(e) => {
            crate::log_warn!("exec-verify: 打开失败 tag={}", e.tag());
            return Some(exec_deny(name, "打不开"));
        }
    };
    if size != cov.pay_len {
        return Some(exec_deny(name, "大小不符"));
    }
    // ADR-883：exec 验签读块必须与打开时一致——经 fs_open::with_mounted_fs 在同一分区视图上读写，
    // 不能退回去重建整盘 AhciDisk 去读 LBA 0 保护性 MBR；闭包类型由助手签名推导。
    match fs_open::with_mounted_fs(port, part, cursor, |fs, mut cursor| {
        // S4（ADR-116）：一个 512 字节缓冲走两遍用途——头/程序头表在这一块里解析，
        // 之后原地复用为流式块（16 号的栈只剩 4 页，缓冲按 512 起步，不再开第二块）。
        let mut buf = [0u8; 512];
        let mut plen = 0usize;
        while plen < buf.len() {
            match fs.read(&mut cursor, &mut buf[plen..]) {
                Ok(0) => break,
                Ok(n) => plen += n,
                Err(_) => return Some(exec_deny(name, "读盘失败")),
            }
        }
        let mut h = crate::sign::Hasher::new();
        h.update(&buf[..plen]);
        let Some((segs, nseg)) = exec_segments(&buf[..plen], size) else {
            return Some(exec_deny(name, "镜像头不符"));
        };
        // ADR-893 D5：签名档遇动态对象 fail-closed（多对象签名清单 D5-B 后补）。
        #[cfg(feature = "dynlink")]
        if crate::sched::elf::has_interp(&buf[..plen]) {
            return Some(exec_deny(name, "签名动态对象未支持(ADR-893 D5-B)"));
        }
        if !exec_binding_chunk(as_slot, &segs[..nseg], 0, &buf[..plen]) {
            return Some(exec_deny(name, "映射不符"));
        }
        let mut got = plen;
        if got > cov.pay_len {
            return Some(exec_deny(name, "超长"));
        }
        if fs.seek(&mut cursor, plen as u32).is_err() {
            return Some(exec_deny(name, "读盘失败"));
        }
        loop {
            match fs.read(&mut cursor, &mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    h.update(&buf[..n]);
                    if !exec_binding_chunk(as_slot, &segs[..nseg], got as u64, &buf[..n]) {
                        return Some(exec_deny(name, "映射不符"));
                    }
                    got += n;
                    if got > cov.pay_len {
                        return Some(exec_deny(name, "超长"));
                    }
                }
                Err(_) => return Some(exec_deny(name, "读盘失败")),
            }
        }
        let d = h.finish();
        if got != cov.pay_len || d != cov.pay_digest {
            return Some(exec_deny(name, "摘要不符"));
        }
        // S4c：比过之后把可执行帧封上——之后谁再想写这几页（包括父进程手里的段 VMO）都拒。
        if !seal_exec_frames(as_slot, &segs[..nseg]) {
            return Some(exec_deny(name, "封存失败"));
        }
        EXEC_VERIFIED.fetch_add(1, Ordering::Relaxed);
        crate::log_info!("exec-verify: 判=通过 名={} 字节={}", name, got);
        None
    }) {
        Ok(r) => r,
        Err(_) => Some(exec_deny(name, "挂载失败")),
    }
}

/// 16：校验 → 转移 → 回填 → 放线程跑（ADR-075 决策 3 的四步，顺序不可换）。
///
/// **不是真原子**（使用者裁决 2026-11-10）：②③之间另一个 CPU 能看到"句柄已转移但表还没填"。
/// 子线程看不到——它到最后一步才被 `wake_task` 放出来；父进程若并发查自己的旧句柄会看到 `Stale`，
/// 而 `Stale` 本来就是"转移"的语义。②③任一步失败都走 `undo_start` 回到基线。
///
/// 回填走 **VMO 的帧（HHDM）**，不需要子 AS 的写权限——那一页在子 AS 里是**只读**的，
/// 这正是"只读页也能被内核填"的实现点，也是子进程改不了自己角色表的安全前提。
#[cfg(feature = "handles")]
/// 同上：分派器不该替每个号背自己的缓冲（`sys_file_read` 的落盘块、`sys_process_start` 的
/// StartupInfo 页、`sys_object_wait` 的等待格……）。整批内联时它的序言峰值实测 10,584 字节，
/// 逐号拆开后降到只剩分派本身。
#[inline(never)]
fn sys_process_start(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(parent) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    // ① 校验：进程、线程、页、形状
    let (pobj, _) = match crate::capability::handle::resolve(crate::capability::handle::Handle(frame.rdi), parent, crate::capability::handle::RIGHT_WRITE) {
        Ok(v) => v,
        Err(e) => return handle_err(e),
    };
    let (pid, pgen) = match pobj {
        crate::capability::handle::ObjRef::Proc { slot, gen } => (slot, gen),
        _ => return E_DENIED,
    };
    if !crate::proc::proc_live(pid, pgen) {
        return E_BAD_HANDLE;
    }
    let Some((aslot, _)) = crate::proc::proc_aspace(pid, pgen) else { return E_BAD_HANDLE };
    let (tobj, _) = match crate::capability::handle::resolve(crate::capability::handle::Handle(frame.rsi), parent, crate::capability::handle::RIGHT_WRITE) {
        Ok(v) => v,
        Err(e) => return handle_err(e),
    };
    let (gidx, tid) = match tobj {
        crate::capability::handle::ObjRef::Thread { gidx, id } => (gidx, id),
        _ => return E_DENIED,
    };
    if !crate::sched::thread_live(gidx, tid) || crate::sched::proc_id_of(gidx) != pid {
        return E_DENIED;
    }
    let vid = match crate::capability::handle::vmo_of(crate::capability::handle::Handle(frame.rdx), parent,
        crate::capability::handle::RIGHT_READ | crate::capability::handle::RIGHT_WRITE) {
        Ok(v) => v,
        Err(e) => return handle_err(e),
    };
    if crate::vmo::vmo_pages(vid) != Some(1) {
        return E_INVALID;
    }
    let va = frame.r10;
    if va < mm::USER_VA_BASE || va >= mm::USER_VA_TOP || va % mm::PAGE as u64 != 0 {
        return E_INVALID;
    }
    // 那一页必须在**子 AS** 里已映射且**只读**（可写就意味着子进程能改自己的角色表）
    let page_ok = mm::aspace_effective_flags(aslot, va).is_some_and(|f| f.user && !f.writable);
    if !page_ok {
        return E_INVALID;
    }
    let mut hdr = [0u8; SI_OFF_HANDLES];
    if crate::vmo::vmo_read(vid, 0, &mut hdr) != Ok(SI_OFF_HANDLES) {
        return E_FAULT;
    }
    let magic = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
    let major = u16::from_le_bytes([hdr[4], hdr[5]]);
    let minor = u16::from_le_bytes([hdr[6], hdr[7]]);
    let n = u32::from_le_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]) as usize;
    if magic != SI_MAGIC || u64::from(major) != ABI_MAJOR || u64::from(minor) != ABI_MINOR {
        return E_INVALID;
    }
    if n > MAX_STARTUP_TRANSFERS {
        return E_INVALID;
    }
    // ADR-130 决策 2：argv 区（页内 args_off 起 args_len 字节）的**校验**，不搬运不解析——
    // SI 页整页已映射给子进程（只读），子进程直接读内存。`0/0` = 无 argv，既有产物全如此
    // ⇒ 向后兼容；console-probe 的探针参数（512/8）恰好落进这套校验，天然合法。
    let args_off = u32::from_le_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]) as usize;
    let args_len = u32::from_le_bytes([hdr[16], hdr[17], hdr[18], hdr[19]]) as usize;
    if (args_off, args_len) != (0, 0) {
        const ARGS_MAX: usize = 512;
        let handles_end = SI_OFF_HANDLES + n * SI_DESC_BYTES;
        let page_bytes = crate::vmo::vmo_pages(vid).unwrap_or(0) * crate::mm::PAGE;
        if args_len == 0
            || args_off < handles_end
            || args_off + args_len > page_bytes
            || args_len > ARGS_MAX
        {
            return E_INVALID;
        }
    }
    // S2（ADR-115）：argv[0] 若被签名包覆盖，执行前先比盘上文件；不过 ⇒ -1。
    // 无 argv（`0/0`）只计数不记日志：内核自己起的那些任务全都走这条路，逐条打会把串口淹掉。
    #[cfg(feature = "fs-open")]
    {
        if (args_off, args_len) == (0, 0) {
            EXEC_UNSIGNED.fetch_add(1, Ordering::Relaxed);
        } else {
            let mut name = [0u8; crate::sign::PATH_BYTES];
            let take = core::cmp::min(args_len, crate::sign::PATH_BYTES);
            if crate::vmo::vmo_read(vid, args_off, &mut name[..take]) != Ok(take) {
                return E_FAULT;
            }
            match argv0_of(&name[..take]) {
                Some(argv0) => {
                    if let Some(ret) = exec_gate(argv0, aslot) {
                        return ret;
                    }
                }
                None => {
                    EXEC_UNSIGNED.fetch_add(1, Ordering::Relaxed);
                    crate::log_info!("exec-verify: 判=无覆盖 原因=名字不是内核绝对路径");
                }
            }
        }
    }
    // ADR-893：AT_RANDOM 16 字节（SI 页偏移 512，dynlink 档）；熵不足 fail-closed。
    #[cfg(feature = "dynlink")]
    {
        let mut rnd = [0u8; 16];
        if crate::security::rand::fill(&mut rnd).is_err() {
            crate::log_warn!("dynlink: AT_RANDOM 熵不足，fail-closed");
            return E_DENIED;
        }
        if crate::vmo::vmo_write(vid, 512, &rnd).is_err() {
            return E_IO;
        }
    }
    let mut area = [0u8; MAX_STARTUP_HANDLES * SI_DESC_BYTES];
    if crate::vmo::vmo_read(vid, SI_OFF_HANDLES, &mut area) != Ok(area.len()) {
        return E_FAULT;
    }
    let mut olds = [0u64; MAX_STARTUP_TRANSFERS];
    let mut std_roles = 0u8;
    let mut std_indices = [0usize; 3];
    for i in 0..MAX_STARTUP_HANDLES {
        let b = i * SI_DESC_BYTES;
        let role = u32::from_le_bytes([area[b], area[b + 1], area[b + 2], area[b + 3]]);
        let mut hb = [0u8; 8];
        hb.copy_from_slice(&area[b + SI_DESC_HANDLE..b + SI_DESC_HANDLE + 8]);
        let hv = u64::from_le_bytes(hb);
        if i >= n {
            // `MAX_STARTUP_HANDLES = 16` 的代价：会有空槽。**nhandles 之后必须全零**，
            // 否则"空槽"与"该传但没传"就分不开（使用者选 16 时同轮定下的口径）
            let kind_zero = area[b + SI_DESC_KIND..b + SI_DESC_HANDLE].iter().all(|&x| x == 0);
            if role != 0 || hv != 0 || !kind_zero {
                return E_INVALID;
            }
            continue;
        }
        // 三个 SELF_* 由内核自己 grant，调用方不许替它填（否则就能把别人的名字塞进子进程的角色表）
        if role == ROLE_SELF_PROC || role == ROLE_SELF_ASPACE || role == ROLE_SELF_THREAD || hv == 0 {
            return E_INVALID;
        }
        if (ROLE_STDIN..=ROLE_STDERR).contains(&role) {
            let bit = 1u8 << (role - ROLE_STDIN);
            if std_roles & bit != 0 { return E_INVALID; }
            if let Some(slot) = std_indices.get_mut((role - ROLE_STDIN) as usize) { *slot = i; }
            std_roles |= bit;
        }
        olds[i] = hv;
    }

    // ② 转移：owner 改成子线程那两格 + bump 世代（发送方当场 Stale）
    let child = (gidx, tid);
    let mut newvals = [0u64; MAX_STARTUP_TRANSFERS];
    let mut kinds = [0u32; MAX_STARTUP_TRANSFERS];
    let mut done = 0usize;
    for i in 0..n {
        let h = crate::capability::handle::Handle(olds[i]);
        let (obj, _) = match crate::capability::handle::resolve(h, parent, crate::capability::handle::RIGHT_TRANSFER) {
            Ok(v) => v,
            Err(e) => {
                undo_transfers(&newvals, done, child, parent);
                return handle_err(e);
            }
        };
        kinds[i] = kind_of(&obj);
        match crate::capability::handle::transfer(h, parent, child) {
            Ok(nh) => {
                newvals[i] = nh.0;
                done += 1;
            }
            Err(e) => {
                undo_transfers(&newvals, done, child, parent);
                return handle_err(e);
            }
        }
    }

    // ③ 回填：先 grant 三个 SELF_*（失败就把②整套回滚），再经帧的 HHDM 写进那一页
    let mut granted = [0u64; 3];
    let mut ng = 0usize;
    let rr = crate::capability::handle::RIGHT_READ | crate::capability::handle::RIGHT_DUP | crate::capability::handle::RIGHT_TRANSFER;
    let selfs = [
        (ROLE_SELF_PROC, crate::capability::handle::grant_proc(child, pid, pgen, rr).map(|h| h.0)),
        (ROLE_SELF_ASPACE, crate::capability::handle::grant_aspace(child, aslot, rr | crate::capability::handle::RIGHT_MAP).map(|h| h.0)),
        (ROLE_SELF_THREAD, crate::capability::handle::grant_thread(child, gidx, tid, rr).map(|h| h.0)),
    ];
    for (role, r) in selfs {
        match r {
            Ok(v) => {
                granted[ng] = v;
                ng += 1;
                let b = SI_OFF_HANDLES + (n + ng - 1) * SI_DESC_BYTES;
                let k = match role {
                    ROLE_SELF_PROC => KIND_PROC,
                    ROLE_SELF_ASPACE => KIND_ASPACE,
                    _ => KIND_THREAD,
                };
                if !si_put32(vid, b + SI_DESC_ROLE, role)
                    || !si_put32(vid, b + SI_DESC_KIND, k)
                    || !si_put64(vid, b + SI_DESC_HANDLE, v)
                {
                    undo_start(&newvals, done, &granted, ng, child, parent);
                    return E_FAULT;
                }
            }
            Err(e) => {
                undo_start(&newvals, done, &granted, ng, child, parent);
                return handle_err(e);
            }
        }
    }
    for i in 0..n {
        let b = SI_OFF_HANDLES + i * SI_DESC_BYTES;
        if !si_put32(vid, b + SI_DESC_KIND, kinds[i]) || !si_put64(vid, b + SI_DESC_HANDLE, newvals[i]) {
            undo_start(&newvals, done, &granted, ng, child, parent);
            return E_FAULT;
        }
    }
    if !si_put32(vid, SI_OFF_NHANDLES, (n + 3) as u32) {
        undo_start(&newvals, done, &granted, ng, child, parent);
        return E_FAULT;
    }

    if std_roles != 0 {
        let mut std_fds = [crate::capability::handle::Handle(0); 3];
        for fd in 0..3 {
            if std_roles & (1u8 << fd) != 0 {
                if let Some(&i) = std_indices.get(fd) {
                    if let Some(&h) = newvals.get(i) { std_fds[fd] = crate::capability::handle::Handle(h); }
                }
            }
        }
        let Some(mut fd_table) = crate::proc::proc_fd_table(pid, pgen) else {
            undo_start(&newvals, done, &granted, ng, child, parent);
            return E_EXHAUSTED;
        };
        for (fd, h) in std_fds.into_iter().enumerate() {
            if h.0 != 0 {
                if let Err(e) = fd_table.install_at(h, fd as u32) {
                    undo_start(&newvals, done, &granted, ng, child, parent);
                    return handle_err(e);
                }
            }
        }
        if !crate::proc::proc_set_fd_table(pid, pgen, fd_table.base(), fd_table.cap())
            || !crate::proc::proc_stdio_finish(pid, pgen)
        {
            undo_start(&newvals, done, &granted, ng, child, parent);
            return E_EXHAUSTED;
        }
    }

    // ③b **归属搬迁（P6b）**：把创建者袋里"目标 AS = 子 AS"的共享映射搬进子线程的袋。
    // 搬完之后父先退不再带走子进程的代码/栈。两个任务同 CPU（15 号就在调用者 CPU 上建的），
    // 所以一次 RUNQ 够；失败在放行之前，仍然可以整套回滚。
    // **勘误**：P5c-3b 那格"父先退"的 `代码页没了true` 半边是**空转的绿**——判据里把
    // 探针基址 `0x3_0000_0000` 写成了 `0x3000_0000`（两个不同的地址），读的是一个从没映射过的 VA。
    // 当时只有 `kills0->1` 那半是真的（M35 证的也是那半）。本轮改对地址之后，
    // 判据翻成"父先退子仍活"，并由 M39（去掉本搬迁）证它会红。
    let me = crate::sched::current_id();
    match crate::sched::adopt_asmaps(me, gidx, aslot) {
        Ok(_) => {}
        Err(_) => {
            undo_start(&newvals, done, &granted, ng, child, parent);
            return E_EXHAUSTED;
        }
    }
    // ④ 最后才放它跑：首参 = 那一页在子 AS 里的 VA。
    // 这一格失败仍然回滚（线程还没被放出来）；**wake 成功之后就没有失败路径了**。
    if !crate::sched::set_thread_arg(gidx, va) {
        undo_start(&newvals, done, &granted, ng, child, parent);
        return E_EXHAUSTED;
    }
    // ADR-150：子进程**继承父的凭据 id**。凭据是对象、任务只存引用——
    // 继承同一个 id 意味着父子共享权限，销毁由凭据表统一管（未决 2：
    // 引用计数与"最后一个持有者退出"还没做）。
    #[cfg(feature = "handles")]
    {
        if let Some(pid_of_child) = crate::sched::proc_id_of(gidx).into() {
            let _ = pid_of_child;
        }
        let parent_cred = crate::sched::current_cred();
        let _ = crate::sched::set_cred(gidx, parent_cred);
    }
    if !crate::sched::wake_task(gidx, start_token(gidx, tid)) {
        undo_start(&newvals, done, &granted, ng, child, parent);
        return E_EXHAUSTED;
    }
    0
}/// P6a（ADR-071 决策 1、Q3）：17/19 两个等待号在这份构建里可用。依赖句柄表，
/// 与 `F_HANDLES` 同一条件、读回真实状态。`F_PROC` 仍只覆盖 11/15/16。
pub const F_WAIT: u64 = 128;
/// FS-03（ADR-108）：22/24/25/26 与 VFS 句柄对象在这份构建里可用。
/// 它只在 `fs-open` 置位；`handles`/`wm` 不得从这一位推断文件 API 存在。
pub const F_FS_OPEN: u64 = 512;
/// S2（ADR-115）：16 号会按"包名 == argv[0]"比盘上文件，不过就 `-1`。只在 `fs-open` 置位。
pub const F_FS_VERIFY_EXEC: u64 = 4096;
/// ADR-111 决策 1（2026-11-17 裁决）：22 号的 `flags=1`（写意图）在这份构建里可用。
/// 只在 `fs-rw` 置位：**只读构建里写意图 open 一律 `-15`**，不能从 `F_FS_OPEN` 推断它可用。
/// 置位时写意图 open 路由到可写卷（口 4）并授 `READ|WRITE`；读意图仍走只读根（口 5）。
pub const F_FS_WRITE_OPEN: u64 = 1024;
/// ADR-114：挂载表里的 `/w`（可写根，口 4）在这份构建里存在。只在 `fs-rw` 置位；
/// 没有它时写意图只能落在只读根上 ⇒ `-15`。
pub const F_FS_WRITE_ROOT: u64 = 2048;
/// 17：`rdi` = Proc 句柄（要 `READ`），`rsi` = 时限毫秒（0 = 只查一次不阻塞）→
/// `rax` = `(observed << 32) | 退出码`；**0 = 超时**（不升 L4，"目标永远不收工"是业务事实）。
pub const SYS_PROCESS_WAIT: u64 = 17;
/// 27（ADR-132）：**枚举自己 Job 名下的进程**。`rdi` = Job 句柄（要 `RIGHT_READ`）、
/// `rsi` = 游标（0 起）、`rdx` = 用户缓冲、`r10` = 缓冲字节数。
/// 返回 `rax = (下一个游标 << 32) | 本次写入条数`；**下一个游标为 0 = 扫完了**。
/// 每条是 32 字节的 `ProcEnumV1`（见 `proc_enum_record`）。**不是一致快照**：
/// 扫描期间表在变，调用方按游标重试即可。
pub const SYS_PROC_ENUM: u64 = 27;
/// 28（ADR-132）：**取一个进程的统计**。`rdi` = Proc 句柄（要 `RIGHT_READ`）、
/// `rsi` = 用户缓冲、`rdx` = 缓冲字节数 → `rax` = 0（记录已写）或负错误码。
/// 记录是 32 字节的 `ProcStatV1`（见 `proc_stat_record`）。
pub const SYS_PROC_STAT: u64 = 28;
/// ADR-132 的能力位：27/28 在这份构建里可用（与 `F_WAIT` 同一条件：依赖句柄表）。
/// **取值 8192 是合并时改的**：wb 树里用的是 1024，而 ABI 0.13 起 1024 已经是
/// `F_FS_WRITE_OPEN`（按位读，不许一数两位）。
pub const F_PROCINFO: u64 = 8192;
/// ADR-279：85/86/87 Pipe/dup2/fcntl 可用。
pub const F_PIPE: u64 = 16_384;
/// 19：`rdi` = 对象句柄，`rsi` = 要等的信号位图（今天只有 bit0 = 已终止），
/// `rdx` = 时限毫秒 → 与 17 同一个返回形状。它是通用原语，17 是它的薄壳（Q3 裁决）。
/// **今天只支持 Proc 对象**：Thread 的等待留给后面（设计 §10.6 第 3 条"由用例逼出来再定"），
/// 拿别的 kind 来等 ⇒ `-4`，不静默当成"等不到"。
pub const SYS_OBJECT_WAIT: u64 = 19;
/// 用户侧的信号位：bit0 = 对象已终止。与内核 `SIG_TERMINATED` 不是同一个数，
/// 这里是 ABI 的稳定位图，内核内部怎么摆布局都不影响它。
pub const WAIT_TERMINATED: u64 = 1;
/// 时限上限（毫秒）。**必须有界**（ADR-071 决策 1 继承 ADR-059 决策 3 的口径）：
/// 无限等待会让"目标永远不收工"变成一次永久挂死，而不是一个可判的超时。
pub const WAIT_MAX_MS: u64 = 60_000;

/// 毫秒 → TSC 周期（ADR-875：向上取整，`u128` 防溢出，超过 `u64::MAX` 饱和）。
/// 时钟没标定就换算不了 ⇒ `-1`（请求解释不了），不猜一个数。
#[cfg(feature = "handles")]
fn wait_cycles(ms: u64) -> Option<u64> {
    let hz = crate::clock::hz()?;
    let cycles = (ms as u128)
        .saturating_mul(hz as u128)
        .saturating_add(999)
        / 1000;
    if cycles >= u64::MAX as u128 {
        return Some(u64::MAX);
    }
    Some(cycles as u64)
}

/// 17/19 共用的实体：等一个进程收工，返回 `(observed << 32) | 退出码`，超时返回 0。
#[cfg(feature = "handles")]
fn wait_on_proc(h: crate::capability::handle::Handle, owner: (usize, u32), signals: u64, ms: u64) -> u64 {
    if signals & !WAIT_TERMINATED != 0 {
        return E_INVALID; // 不认识的信号位：明确拒，不静默忽略
    }
    if ms > WAIT_MAX_MS {
        return E_INVALID;
    }
    let (obj, _) = match crate::capability::handle::resolve(h, owner, crate::capability::handle::RIGHT_READ) {
        Ok(v) => v,
        Err(e) => return handle_err(e),
    };
    let (pid, pgen) = match obj {
        crate::capability::handle::ObjRef::Proc { slot, gen } => (slot, gen),
        _ => return E_DENIED,
    };
    if !crate::proc::proc_live(pid, pgen) {
        return E_BAD_HANDLE;
    }
    // 0 = 只查一次：不进等待表，也不阻塞
    if ms == 0 {
        return if crate::proc::proc_is_terminated(pid) {
            (WAIT_TERMINATED << 32) | u64::from(crate::proc::proc_exit_code(pid))
        } else {
            0
        };
    }
    let Some(cycles) = wait_cycles(ms) else { return E_INVALID };
    if signals == 0 {
        let now = crate::tsc::now();
        let _ = crate::sched::sleep_until(now.wrapping_add(cycles));
        return if wait_interrupted_now() { E_INTR } else { 0 };
    }
    match crate::sched::wait_for_proc(pid, cycles) {
        Some(code) => (WAIT_TERMINATED << 32) | u64::from(code),
        None if wait_interrupted_now() => E_INTR,
        None => 0,
    }
}

/// 17：`process_wait` 是 19 的薄壳（Q3）——参数少一个信号位图，默认等"已终止"。
#[cfg(feature = "handles")]
/// 同上：分派器不该替每个号背自己的缓冲（`sys_file_read` 的落盘块、`sys_process_start` 的
/// StartupInfo 页、`sys_object_wait` 的等待格……）。整批内联时它的序言峰值实测 10,584 字节，
/// 逐号拆开后降到只剩分派本身。
#[inline(never)]
fn sys_process_wait(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    wait_on_proc(crate::capability::handle::Handle(frame.rdi), owner, WAIT_TERMINATED, frame.rsi)
}

/// 19：通用对象等待。今天只支持 Proc（见常量注释），其余 kind 明确 `-4`。
#[cfg(feature = "handles")]
/// 同上：分派器不该替每个号背自己的缓冲（`sys_file_read` 的落盘块、`sys_process_start` 的
/// StartupInfo 页、`sys_object_wait` 的等待格……）。整批内联时它的序言峰值实测 10,584 字节，
/// 逐号拆开后降到只剩分派本身。
#[inline(never)]
fn sys_object_wait(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    wait_on_proc(crate::capability::handle::Handle(frame.rdi), owner, frame.rsi, frame.rdx)
}
/// 18：收掉一个进程的全部线程。返回真收掉的条数；杀自己的进程回 `-4`（交给 `SYS_EXIT`）。
/// 进程本身随最后一条线程收工而被置 signal（`terminate_task` → `proc_thread_exited`），
/// 所以调用方接着用 17/19 等它、或用 `proc_reap` 收名额与它名下的 AS，都是既有路径。
#[cfg(feature = "handles")]
/// 同上：分派器不该替每个号背自己的缓冲（`sys_file_read` 的落盘块、`sys_process_start` 的
/// StartupInfo 页、`sys_object_wait` 的等待格……）。整批内联时它的序言峰值实测 10,584 字节，
/// 逐号拆开后降到只剩分派本身。
#[inline(never)]
fn sys_process_kill(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    sys_process_kill_core(crate::capability::handle::Handle(frame.rdi), owner)
}

/// ADR-134 (29): rdi=pid. Find a RIGHT_WRITE Proc handle in the CALLER OWN
/// name table, then take the same kill path as syscall 18. pid is only an
/// address; authority still comes from the capability.
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_proc_kill_by_pid(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let pid = frame.rdi as u16;
    let Some(gen) = crate::proc::proc_gen(pid) else { return E_BAD_HANDLE };
    let h = match crate::capability::handle::find_proc(owner, pid, gen, crate::capability::handle::RIGHT_WRITE) {
        Ok(h) => h,
        Err(e) => return handle_err(e),
    };
    sys_process_kill_core(h, owner)
}

/// Shared tail of 18 and 29: the part after a Proc handle is resolved.
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_process_kill_core(h: crate::capability::handle::Handle, owner: (usize, u32)) -> u64 {
    let (obj, _) = match crate::capability::handle::resolve(h, owner, crate::capability::handle::RIGHT_WRITE) {
        Ok(v) => v,
        Err(e) => return handle_err(e),
    };
    let (pid, pgen) = match obj {
        crate::capability::handle::ObjRef::Proc { slot, gen } => (slot, gen),
        _ => return E_DENIED,
    };
    if !crate::proc::proc_live(pid, pgen) {
        return E_BAD_HANDLE;
    }
    let me = crate::sched::current_id();
    if crate::sched::proc_id_of(me) == pid {
        return E_DENIED;
    }
    if let Some((aslot, _)) = crate::proc::proc_aspace(pid, pgen) {
        // 启动失败时段映射可能还在调用者的 owned 袋里（16 号还没走到 adopt）。
        // 先摘走并在锁外 Drop，否则重复启动只会把父袋填满。
        crate::sched::discard_asmaps(me, aslot);
    }
    let killed = crate::sched::kill_process_threads(pid);
    if killed == 0 {
        // 启动失败可能只造出 Proc/AS，线程还没建。18 号仍要把这条半成品置成僵尸，
        // 否则父侧 proc_reap 会被 Denied 挡住，进程槽与 Job 额度永久泄漏。
        // ADR-873：空进程终止同样给父进程发 SIGCHLD。
        if let Ok(parent) = crate::proc::proc_terminate_empty(pid, pgen, 1) {
            crate::sched::notify_child_exit(parent);
        }
    }
    killed as u64
}

/// ADR-135（30 号）：把串口日志环的"最近整行"拷进用户缓冲区。
///
/// **为什么不给用户态一个指向环的指针**：环是内核静态数组，用户态拿到它的 VA
/// 就等于拿到一段可读内核内存；而且环是**滑动**的，指针语义会随写入漂移。
/// 这里走既有的 `copy_to_user` 通道（与 5/6 号同一条校验：目标页必须可写、
/// 跨页逐页校验、一次不超过 `COPY_MAX`），方向是内核→用户。
///
/// **`recent_tail` 的整行规则在这里被继承而不是重写**：半行日志会伪装成一条
/// 没打完的记录，所以开头/结尾的半行一律丢掉。
///
/// 返回 `(lines << 32) | bytes`。**0 行是成功**（环里还没有完整行）。
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_log_read(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let len = frame.rsi as usize;
    if len == 0 {
        return E_INVALID;
    }
    if len > COPY_MAX {
        return E_TOO_LONG;
    }
    // 借一段内核栈缓冲（`COPY_MAX` = 4096 与环等长）。**不上堆、不 static**：
    // 本函数是 `#[inline(never)]` 的独立帧，4 KiB 在 BSP 内核栈里是既有量的同阶
    // （`sys_file_read` 的落盘块与它同尺寸）。
    // **1024 而不是 COPY_MAX(4096)**：本函数的内核栈预算只有几 KiB（sched.rs 的
    // STACK_PAGES = 4 = 16 KiB，扣掉 trap 帧与调用链），4 KiB 局部数组实测把返回
    // 路径踩坏——用户态 log_read 返回后该任务的 con_write 全部静默失败
    // （本轮实测：shell 正常退出码 0、dmesg 一个字都打不出来）。
    // 1024 够 dmesg 用（环 4096，最近 1 KiB 的整行本来就够读一屏）。
    const LOG_READ_MAX: usize = 256;
    let mut buf = [0u8; LOG_READ_MAX];
    let want = len.min(LOG_READ_MAX);
    let slice = match buf.get_mut(..want) {
        Some(s) => s,
        None => return E_INVALID,
    };
    let t = crate::serial::recent_tail(slice);
    if t.bytes == 0 {
        return 0; // 0 行 / 0 字节：成功，环里还没有完整行
    }
    let Some(src) = buf.get(..t.bytes as usize) else { return E_INVALID };
    match copy_to_user(src, frame.rdi) {
        Ok(n) if n == src.len() => (u64::from(t.lines) << 32) | n as u64,
        Ok(_) => E_FAULT,
        Err(e) => ptr_err_to_ret(e),
    }
}

// ---- PCI 枚举（ADR-136，31 号）----
/// `PciDevV1` 的定长。字段按小端写死，用户侧 runtime 独立声明同一组偏移。
#[cfg(feature = "handles")]
const PCI_ENUM_LEN: usize = 32;
/// 记录魔数（"APC1"）：用户侧先核它，再按版本解析。
#[cfg(feature = "handles")]
const PCI_ENUM_MAGIC: u32 = 0x3150_4341;

/// 一张 PCI 枚举记录（32 字节）：bdf/vendor/device/class 三元组/hdr/bar0。
#[cfg(feature = "handles")]
fn pci_enum_record(d: &crate::pci::Dev) -> [u8; PCI_ENUM_LEN] {
    let mut r = [0u8; PCI_ENUM_LEN];
    put_u32(&mut r, 0, PCI_ENUM_MAGIC);
    r[4] = 1; // version
    r[5] = 1; // kind：枚举条目
    put_u32(&mut r, 6, PCI_ENUM_LEN as u32);
    put_u32(&mut r, 8, d.bdf);
    put_u32(&mut r, 12, u32::from(d.vendor) | (u32::from(d.device) << 16));
    put_u32(&mut r, 16, d.cfg08);
    put_u32(&mut r, 20, u32::from(d.hdr));
    put_u32(&mut r, 24, d.bar0);
    // 28..32 保留（对齐到 32）
    r
}

/// 31：PCI 枚举。见 [`SYS_PCI_ENUM`] 的形状说明。
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_pci_enum(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let len = frame.r10 as usize;
    if len < PCI_ENUM_LEN || len > COPY_MAX {
        return E_TOO_LONG;
    }
    if crate::sched::current_identity().is_none() {
        return E_BAD_HANDLE;
    }
    let Some(info) = crate::pci::info() else { return 0 }; // PCI 还没初始化：0 台，不是错误
    let cap = len / PCI_ENUM_LEN;
    let cursor = frame.rsi as usize;
    let mut n = 0usize;
    let mut idx = cursor;
    while n < cap && idx < info.n {
        let Some(d) = crate::pci::dev(idx) else { idx += 1; continue };
        let rec = pci_enum_record(&d);
        let at = frame.rdi + (n * PCI_ENUM_LEN) as u64;
        match copy_to_user(&rec, at) {
            Ok(k) if k == PCI_ENUM_LEN => n += 1,
            _ => {
                BAD_PTRS.fetch_add(1, Ordering::Relaxed);
                return E_FAULT;
            }
        }
        idx += 1;
    }
    let next = if idx >= info.n { 0u64 } else { idx as u64 };
    (next << 32) | n as u64
}

/// 32：uptime。见 [`SYS_CLOCK_UPTIME`] 的形状说明。
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_clock_uptime(_frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    match crate::clock::uptime_micros() {
        Some(us) => us,
        None => E_INVALID, // 没锚点/没标定 ⇒ -1，不编数字
    }
}

/// 33（ADR-143）：帧交给网卡。形状检查在 safe 层（长≤ 1514、指针在用户半区），不检内容——内容是协议层的事。
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_net_send(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    // 惰性 bind（幂等）：shell 会话里没有人先调 bind_net（实测 35 号回 -5）。
    if crate::virtio::bind_net().is_err() {
        return E_IO;
    }
    let len = frame.rsi as usize;
    if len == 0 || len > crate::virtio::NET_TX_MAX {
        return E_INVALID;
    }
    let mut buf = [0u8; crate::virtio::NET_TX_MAX];
    match copy_from_user(frame.rdi, &mut buf[..len]) {
        Ok(n) if n == len => {}
        _ => return E_FAULT,
    }
    match crate::virtio::send_raw(&buf[..len]) {
        Ok(_) => 0,
        Err(_) => E_IO,
    }
}

/// 34（ADR-143）：有界等一帧。超时回 0，收到回字节数（帧从 eth 头起，与 pcap 同形）。
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_net_recv(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    if crate::virtio::bind_net().is_err() {
        return E_IO;
    }
    let cap = frame.rsi as usize;
    if cap == 0 || cap > 2048 { return E_INVALID; }
    let ms = frame.rdx;
    if ms > 60_000 { return E_INVALID; }
    match crate::virtio::receive(ms) {
        Ok((data, n, ..)) => {
            let n = n.min(cap).min(data.len());
            // RFC 826 的被动学习（ADR-146）：原帧里是 ARP 就按 sender 学进内核表。
            // 这是"用户态发帧、内核学表"的那一半：用户态不用上报，`ip neigh` 就有内容。
            let _ = crate::virtio::arp_learn_from_frame(&data[..n]);
            match copy_to_user(&data[..n], frame.rdi) {
                Ok(w) => w as u64,
                Err(_) => E_FAULT,
            }
        }
        Err(_) => 0, // 超时
    }
}

/// 35（ADR-143，ADR-144 扩到 24、ADR-148 扩到 28、ADR-791 扩到 44）：网卡读数写回用户。
///
/// 布局（小端，44 字节定长）：
/// `MAC6 | 本机IP4 | 网关4 | DNS4 | mtu2 | link2 | 预留2 | mask4 |
///  lease_secs4 | lease_age_secs4 | dhcp_server4 | 预留4`。
/// `mtu`/`link` 是 `net_info()` 的原始读数（`ip link` 要打它们）——
/// **不猜默认值**：设备说多少就是多少，读不到时 handler 直接返回错误而不是填 0。
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_net_info(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    if let Err(e) = crate::virtio::bind_net() {
        crate::log_info!("net-info: bind 失败 {:?}", e);
        return E_IO;
    }
    let Some(v) = crate::virtio::net_info() else { return E_BAD_HANDLE };
    let (ip, gateway, mask, dns) = crate::virtio::net_routes();
    let mut blk = [0u8; 44];
    blk[0..6].copy_from_slice(&v.mac);
    blk[6..10].copy_from_slice(&ip);
    blk[10..14].copy_from_slice(&gateway);
    blk[14..18].copy_from_slice(&dns);
    blk[18..20].copy_from_slice(&v.mtu.to_le_bytes());
    blk[20..22].copy_from_slice(&v.link.to_le_bytes());
    // 22..24 预留（保持 8 字节对齐的读数块）
    // 24..28：子网掩码（ADR-148）。virtio 路径沿用 QEMU user-net 常量；
    // e1000 路径用初始化时 DHCP 拿到的掩码（ADR-767 补记）。
    blk[24..28].copy_from_slice(&mask);
    // 28..40：ADR-791 DHCP 租约只读诊断；非 DHCP/未提供时为 0。
    blk[28..32].copy_from_slice(&v.lease_secs.to_le_bytes());
    blk[32..36].copy_from_slice(&v.lease_age_secs.to_le_bytes());
    blk[36..40].copy_from_slice(&v.dhcp_server);
    // 40..44 预留（44 字节定长，尾部保持扩展位）。
    match copy_to_user(&blk, frame.rdi) {
        Ok(w) => w as u64,
        Err(_) => E_FAULT,
    }
}

/// 36（ADR-145）：ARP 表项数（`ip neigh` 的上界）。
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_net_arp_len(_frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    if crate::virtio::bind_net().is_err() {
        return E_IO;
    }
    u64::from(crate::virtio::arp_len())
}

/// 37（ADR-145）：ARP 表按游标读项。返回与 27 号同形：`(下游游标 << 32) | 本次条数`。
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_net_arp_enum(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    if crate::virtio::bind_net().is_err() {
        return E_IO;
    }
    let cursor = frame.rdi as u32;
    let cap = frame.rsi as usize;
    let want = frame.rdx as usize;
    if want == 0 || want > 128 || cap < want {
        return E_INVALID;
    }
    let mut buf = [0u8; 128];
    let n = crate::virtio::arp_read_from(cursor, &mut buf[..want]);
    let got = n * ARP_RECORD_LEN;
    if got > 0 {
        match copy_to_user(&buf[..got], frame.r10) {
            Ok(w) if w == got => {}
            _ => return E_FAULT,
        }
    }
    let next = cursor.saturating_add(n as u32);
    (u64::from(next) << 32) | (n as u64)
}

/// 38（ADR-150）：读当前任务的凭据。
///
/// 凭据**不放在 Task 里**（那是身份标签不是对象）：任务持有 `CredId`，
/// 这里按 id 查表。查不到（内核任务 / 凭据已销毁）⇒ `E_BAD_HANDLE`，
/// **不返回一个"默认 root"**。
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_cred_self(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(id) = crate::sched::current_cred() else { return E_BAD_HANDLE };
    let Some(c) = crate::cred::cred_lookup(id) else { return E_BAD_HANDLE };
    let mut blk = [0u8; crate::cred::CRED_RECORD_LEN];
    blk[0] = c.id.slot;
    blk[1..5].copy_from_slice(&c.id.gen.to_le_bytes());
    blk[5..9].copy_from_slice(&c.uid.to_le_bytes());
    blk[9..13].copy_from_slice(&c.gid.to_le_bytes());
    blk[13..17].copy_from_slice(&c.caps.to_le_bytes());
    blk[17] = c.name_len;
    let mut k = 0usize;
    while k < crate::cred::NAME_MAX {
        blk[18 + k] = c.name[k];
        k += 1;
    }
    match copy_to_user(&blk, frame.rdi) {
        Ok(w) => w as u64,
        Err(_) => E_FAULT,
    }
}

/// 39（ADR-150）：凭据表分页读。
///
/// **约定与 37 号一致**：返 `(next, n)`，`n == 0` 是表尾（`next` 此时等于 cursor）。
/// （31 号是 `next == 0`——两个号的约定不同，抄之前先看那个号自己的注释。）
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_cred_list(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let cursor = frame.rdi as u32;
    let want = frame.rsi as usize;
    if want == 0 || want > 256 || want % crate::cred::CRED_RECORD_LEN != 0 {
        return E_INVALID;
    }
    let mut buf = [0u8; 256];
    let n = crate::cred::cred_read_from(cursor, &mut buf[..want]);
    let got = n * crate::cred::CRED_RECORD_LEN;
    if got > 0 {
        match copy_to_user(&buf[..got], frame.r10) {
            Ok(w) if w == got => {}
            _ => return E_FAULT,
        }
    }
    let next = cursor.saturating_add(n as u32);
    (u64::from(next) << 32) | (n as u64)
}

/// 40（ADR-150）：授权判定。返回 1=允许 / 0=拒绝。
///
/// **拒绝不是错误**：0 与负错误码是两种不同的结果（前者是策略，后者是故障）。
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_cred_allows(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let cap = frame.rdi as u32;
    if cap == 0 { return E_INVALID; }
    let Some(id) = crate::sched::current_cred() else { return E_BAD_HANDLE };
    u64::from(crate::cred::cred_allows(id, cap))
}

/// ADR-267：防火墙写操作的权限闸。**在任何拷贝与取锁之前调**。
///
/// `current_cred()` 内部取 RUNQ(8)，必须在 `RANK_FW(42)` 之外（42→8 是反向嵌套）。
/// `cred_allows(id, A|B)` 是"两位都要"（cred.rs:191 `c.caps & cap == cap`）。
/// root（`CAP_ALL`）通过；`a3-cred-guest` 的 guest（只有 `CAP_READ`）被拒；内核任务没有凭据 ⇒ `E_BAD_HANDLE`
/// （内核自己装规则走 `network::fw::load`，不经 syscall）。
#[cfg(feature = "fw")]
fn fw_privileged() -> Result<(), u64> {
    let Some(id) = crate::sched::current_cred() else { return Err(E_BAD_HANDLE) };
    if crate::cred::cred_allows(id, crate::cred::CAP_ADMIN | crate::cred::CAP_WRITE) {
        Ok(())
    } else {
        Err(E_DENIED)
    }
}

/// 81（ADR-267）：验证并装载防火墙字节码。见常量 `SYS_FW_LOAD` 的注释。
#[cfg(feature = "fw")]
#[inline(never)]
fn sys_fw_load(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    use crate::network::fw;
    let len = frame.rsi as usize;
    let flags = frame.rdx;
    if len == 0 || flags & !fw::FW_LOAD_ENABLE != 0 {
        return E_INVALID;
    }
    if len > fw::FW_PROG_BYTES_MAX {
        return E_TOO_LONG;
    }
    if let Err(e) = fw_privileged() {
        return e;
    }
    let mut buf = [0u8; fw::FW_PROG_BYTES_MAX];
    match copy_from_user(frame.rdi, &mut buf[..len]) {
        Ok(n) if n == len => {}
        Ok(_) => return E_FAULT,
        Err(e) => {
            BAD_PTRS.fetch_add(1, Ordering::Relaxed);
            return ptr_err_to_ret(e);
        }
    }
    match fw::load(&buf[..len], flags & fw::FW_LOAD_ENABLE != 0) {
        Ok(gen) => u64::from(gen),
        Err(_) => E_INVALID,
    }
}

/// 82（ADR-267）：防火墙控制。见常量 `SYS_FW_CTL` 的注释。
#[cfg(feature = "fw")]
#[inline(never)]
fn sys_fw_ctl(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    use crate::network::fw;
    match frame.rdi {
        fw::FW_CTL_STATS => {
            if crate::sched::current_cred().is_none() {
                return E_BAD_HANDLE;
            }
            if frame.rdx as usize != fw::FW_STATS_LEN {
                return E_INVALID;
            }
            // 快照在锁内取、锁外拷：copy_to_user 自己取 VMM(20)，不能在 RANK_FW 里。
            let blk = fw::stats_record();
            match copy_to_user(&blk, frame.rsi) {
                Ok(w) if w == blk.len() => w as u64,
                Ok(_) => E_FAULT,
                Err(e) => {
                    BAD_PTRS.fetch_add(1, Ordering::Relaxed);
                    ptr_err_to_ret(e)
                }
            }
        }
        fw::FW_CTL_CLEAR | fw::FW_CTL_ENABLE | fw::FW_CTL_DISABLE => {
            if let Err(e) = fw_privileged() {
                return e;
            }
            match frame.rdi {
                fw::FW_CTL_CLEAR => {
                    fw::clear();
                    0
                }
                fw::FW_CTL_ENABLE => {
                    if fw::enable() { 0 } else { E_NOT_FOUND }
                }
                _ => {
                    fw::disable();
                    0
                }
            }
        }
        _ => E_INVALID,
    }
}

/// 83（ADR-270）：收走已终止进程。见常量 `SYS_PROC_REAP` 的注释。
///
/// 顺序（每一步都有理由）：
/// 1. `resolve(h, owner, RIGHT_WRITE)`：句柄层校验（权限/世代/所有权）。**不持 HANDLE 锁进后面**——`resolve` 内部取放。
/// 2. 类型必须是 `Proc`；`proc_live(pid,pgen)` 核世代（已被收过 ⇒ `E_BAD_HANDLE`）。
/// 3. 不许收自己。
/// 4. `proc_info.terminated` 为假 ⇒ `E_DENIED`（还在跑，不动）。**先查后收**而不是依赖 `proc_reap` 自己回 `Denied`：
///    错误码要能区分"还在跑"与"别的失败"，判据才能点名是哪一格拒的。
/// 5. `proc_reap(pid)`（内部：VMM(20) 内清槽还额度 → 锁外 `aspace_destroy` 与 `release_fd_table`）。
/// 6. **最后**才 `handle::close(h)`：先关句柄再 reap 的话，reap 失败时调用方已经丢了句柄、僵尸永远收不掉。
///    关句柄失败（并发被撤销）不影响 reap 结果，退出码照回。
/// 锁序：`resolve`(35 放掉) → `proc_info/proc_reap`(20) → 锁外 PMM(30) → `handle::close`(35)。无嵌套，不新增锁。
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_proc_reap(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let h = crate::capability::handle::Handle(frame.rdi);
    let (obj, _) = match crate::capability::handle::resolve(h, owner, crate::capability::handle::RIGHT_WRITE) {
        Ok(v) => v,
        Err(e) => return handle_err(e),
    };
    let (pid, pgen) = match obj {
        crate::capability::handle::ObjRef::Proc { slot, gen } => (slot, gen),
        _ => return E_DENIED,
    };
    if !crate::proc::proc_live(pid, pgen) {
        return E_BAD_HANDLE;
    }
    let me = crate::sched::current_id();
    if crate::sched::proc_id_of(me) == pid {
        return E_DENIED;
    }
    match crate::proc::proc_info(pid as usize) {
        Some(info) if info.gen == pgen && info.terminated => {}
        Some(info) if info.gen == pgen => return E_DENIED, // 还在跑
        _ => return E_BAD_HANDLE,
    }
    let code = match crate::proc::proc_reap_gen(pid, pgen) {
        Ok(c) => c,
        // 并发下被别人先收了 / 状态在两次读之间变了：按"句柄已失效"报，不吞成成功。
        Err(crate::proc::ProcError::NoSuchProc) => return E_BAD_HANDLE,
        Err(_) => return E_DENIED,
    };
    PROC_REAP_CALLS.fetch_add(1, Ordering::Relaxed);
    let _ = crate::capability::handle::close(h, owner);
    u64::from(code)
}

/// 83 号成功次数（判据读数：防空转证人）。
#[cfg(feature = "handles")]
static PROC_REAP_CALLS: AtomicU64 = AtomicU64::new(0);

/// 读 83 号成功次数。
#[cfg(feature = "handles")]
pub fn proc_reap_calls() -> u64 {
    PROC_REAP_CALLS.load(Ordering::Relaxed)
}

/// 41（ADR-150）：凭据判据读数（16 字节：lookups/hits/misses/denies）。
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_cred_stats(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let s = crate::cred::cred_stats();
    let mut blk = [0u8; 16];
    blk[0..4].copy_from_slice(&s.lookups.to_le_bytes());
    blk[4..8].copy_from_slice(&s.hits.to_le_bytes());
    blk[8..12].copy_from_slice(&s.misses.to_le_bytes());
    blk[12..16].copy_from_slice(&s.denies.to_le_bytes());
    match copy_to_user(&blk, frame.rdi) {
        Ok(w) => w as u64,
        Err(_) => E_FAULT,
    }
}

/// 42（ADR-152）：分区表只读枚举。
///
/// `rdx` = 端口号（`0xFF` = 用根卷那块盘）。**盘选择必须由调用方给**：
/// 故障盘存在时"扫全盘找一个有 GPT 的"不是能终止的策略。
///
/// **约定与 37/39 号一致**：返 `(next, n)`，`n == 0` 是表尾。
/// 扫不出表 ⇒ 错误码（**不返回"零个分区"**：那是把"读盘失败"伪装成"盘上没分区"）。
#[cfg(all(feature = "handles", feature = "fs-open"))]
#[inline(never)]
fn sys_part_enum(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let cursor = frame.rdi as u32;
    let want = frame.rsi as usize;
    if want == 0 || want > 480 || want % PART_RECORD_LEN != 0 {
        return E_INVALID;
    }
    let mut buf = [0u8; 480];
    // rdx = 端口号（调用方给；不给就 0xFF = "用根卷的盘"）
    let port = if frame.rdx == 0xFF {
        crate::filesystem::fs_open::port()
    } else {
        frame.rdx as u8
    };
    match crate::filesystem::part::part_read_from(port, cursor, &mut buf[..want]) {
        Ok((_info, n)) => {
            let got = n * PART_RECORD_LEN;
            if got > 0 {
                match copy_to_user(&buf[..got], frame.r10) {
                    Ok(w) if w == got => {}
                    _ => return E_FAULT,
                }
            }
            let next = cursor.saturating_add(n as u32);
            (u64::from(next) << 32) | (n as u64)
        }
        Err(_) => E_IO,
    }
}

/// 43（ADR-152）：分区表头读数（32 字节）。
#[cfg(all(feature = "handles", feature = "fs-open"))]
#[inline(never)]
fn sys_part_info(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    // 用 cursor=0、want=0 的探针调用拿 info 会绕过 want 校验，所以单独走一次扫表。
    let mut buf = [0u8; PART_RECORD_LEN];
    let port = if frame.rsi == 0xFF {
        crate::filesystem::fs_open::port()
    } else {
        frame.rsi as u8
    };
    match crate::filesystem::part::part_read_from(port, 0, &mut buf) {
        Ok((info, _n)) => {
            let mut blk = [0u8; 32];
            blk[0..4].copy_from_slice(&info.entries.to_le_bytes());
            blk[4..8].copy_from_slice(&info.used.to_le_bytes());
            blk[8..16].copy_from_slice(&info.first_usable.to_le_bytes());
            blk[16..24].copy_from_slice(&info.last_usable.to_le_bytes());
            match copy_to_user(&blk, frame.rdi) {
                Ok(w) => w as u64,
                Err(_) => E_FAULT,
            }
        }
        Err(_) => E_IO,
    }
}

/// 块设备族的权限判据（ADR-896）：读/枚举要 `CAP_DEV`，写/刷盘要 `CAP_DEV|CAP_WRITE`。
#[cfg(feature = "blockdev")]
pub(super) fn blk_privileged(write: bool) -> Result<(), u64> {
    let Some(id) = crate::sched::current_cred() else { return Err(E_BAD_HANDLE) };
    let need = if write {
        crate::cred::CAP_DEV | crate::cred::CAP_WRITE
    } else {
        crate::cred::CAP_DEV
    };
    if crate::cred::cred_allows(id, need) {
        Ok(())
    } else {
        Err(E_DENIED)
    }
}

/// 块设备号约定（ADR-896，S3.2 补齐）：`0..=31` 是 AHCI 端口；`0x40..=0x7F` 是
/// virtio-blk 槽（槽号 = id - 0x40）；`0x80` 是 NVMe 命名空间 0。
#[cfg(feature = "blockdev")]
pub const BLK_TAG_VIRTIO: u64 = 0x40;
#[cfg(feature = "blockdev")]
pub const BLK_TAG_NVME: u64 = 0x80;

#[cfg(feature = "blockdev")]
#[derive(Clone, Copy)]
pub(super) enum BlkBackend {
    Ahci(u8),
    Virtio(usize),
    Nvme,
}

#[cfg(feature = "blockdev")]
pub(super) fn blk_backend(id: u64) -> Option<BlkBackend> {
    if id <= 31 {
        return Some(BlkBackend::Ahci(id as u8));
    }
    if (BLK_TAG_VIRTIO..BLK_TAG_VIRTIO + crate::driver::virtio::MAX_VBLK as u64).contains(&id) {
        let i = (id - BLK_TAG_VIRTIO) as usize;
        return (i < crate::driver::virtio::dev_count()).then_some(BlkBackend::Virtio(i));
    }
    #[cfg(feature = "nvme")]
    if id == BLK_TAG_NVME && crate::driver::nvme::reading().is_some() {
        return Some(BlkBackend::Nvme);
    }
    let _ = id;
    None
}

#[cfg(feature = "blockdev")]
fn blk_dev_error(e: &'static str) -> u64 {
    let _ = e;
    E_IO
}

/// 122（ADR-896）：块设备枚举。每条记录 64 字节由 `SYS_BLK_ENUM` 的注释定义。
/// 顺序：AHCI 在线口 → virtio-blk 槽 → NVMe（若该档启用并已初始化）。
#[cfg(feature = "blockdev")]
#[inline(never)]
fn sys_blk_enum(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    if let Err(e) = blk_privileged(false) {
        return e;
    }
    let cursor = frame.rdi as usize;
    let want = frame.rsi as usize;
    if want == 0 || want > 512 || want % BLK_RECORD_LEN != 0 {
        return E_INVALID;
    }
    let max_records = want / BLK_RECORD_LEN;
    let (ports, ahci_count) = crate::driver::ahci::online_running_ports();
    let vblk_count = crate::driver::virtio::dev_count();
    #[cfg(feature = "nvme")]
    let nvme = crate::driver::nvme::reading();
    #[cfg(not(feature = "nvme"))]
    let nvme: Option<()> = None;
    let total = ahci_count + vblk_count + usize::from(nvme.is_some());
    let mut buf = [0u8; 512];
    let mut n = 0usize;
    let mut pos = cursor;
    while pos < total && n < max_records {
        let rec = &mut buf[n * BLK_RECORD_LEN..(n + 1) * BLK_RECORD_LEN];
        rec.fill(0);
        if pos < ahci_count {
            let port = ports[pos];
            pos += 1;
            let Ok(dev) = crate::driver::ahci::identify(port) else { continue };
            rec[0] = port;
            rec[8..16].copy_from_slice(&dev.sectors.to_le_bytes());
            let mlen = usize::from(dev.model_len).min(24);
            rec[16..16 + mlen].copy_from_slice(&dev.model[..mlen]);
            let slen = usize::from(dev.serial_len).min(20);
            rec[40..40 + slen].copy_from_slice(&dev.serial[..slen]);
        } else if pos < ahci_count + vblk_count {
            let i = pos - ahci_count;
            pos += 1;
            let Some(sectors) = crate::driver::virtio::dev_capacity(i) else { continue };
            rec[0] = (BLK_TAG_VIRTIO + i as u64) as u8;
            rec[8..16].copy_from_slice(&sectors.to_le_bytes());
            rec[16..26].copy_from_slice(b"virtio-blk");
            let label = [b'V', b'B', b'L', b'K', b'0' + i as u8];
            rec[40..45].copy_from_slice(&label);
        } else {
            pos += 1;
            #[cfg(feature = "nvme")]
            if let Some(r) = nvme {
                rec[0] = BLK_TAG_NVME as u8;
                rec[8..16].copy_from_slice(&r.nsze.to_le_bytes());
                let mut mlen = r.model.len().min(24);
                while mlen > 0 && (r.model[mlen - 1] == 0 || r.model[mlen - 1] == b' ') {
                    mlen -= 1;
                }
                rec[16..16 + mlen].copy_from_slice(&r.model[..mlen]);
                let mut slen = r.serial.len().min(20);
                while slen > 0 && (r.serial[slen - 1] == 0 || r.serial[slen - 1] == b' ') {
                    slen -= 1;
                }
                rec[40..40 + slen].copy_from_slice(&r.serial[..slen]);
            }
        }
        n += 1;
    }
    let got = n * BLK_RECORD_LEN;
    if got > 0 {
        match copy_to_user(&buf[..got], frame.rdx) {
            Ok(w) if w == got => {}
            _ => return E_FAULT,
        }
    }
    let next = pos as u32;
    (u64::from(next) << 32) | (n as u64)
}

/// 123/124（ADR-896）：块设备按扇区读写。参数：rdi=设备号、rsi=LBA、rdx=字节数、r10=用户缓冲。
#[cfg(feature = "blockdev")]
#[inline(never)]
fn sys_blk_rw(frame: &crate::arch::x86_64::trap::TrapFrame, write: bool) -> u64 {
    if let Err(e) = blk_privileged(write) {
        return e;
    }
    let Some(dev) = blk_backend(frame.rdi) else {
        return E_INVALID;
    };
    let lba = frame.rsi;
    let len = frame.rdx as usize;
    if len == 0 || len > 65536 || len % 512 != 0 {
        return E_INVALID;
    }
    let sectors = len / 512;
    if lba.checked_add(sectors as u64).is_none() {
        return E_INVALID;
    }
    let mut sector = [0u8; 512];
    let mut done = 0usize;
    while done < sectors {
        let addr = frame.r10 + (done as u64) * 512;
        let at = lba + done as u64;
        if write {
            match copy_from_user(addr, &mut sector) {
                Ok(512) => {}
                Ok(_) | Err(_) => return E_FAULT,
            }
            let r = match dev {
                BlkBackend::Ahci(port) => crate::driver::ahci::write_bytes(port, at, &sector)
                    .map(|_| ())
                    .map_err(|_| blk_dev_error("ahci-w")),
                BlkBackend::Virtio(i) => {
                    crate::driver::virtio::write_block_at(i, at, &sector)
                        .map(|_| ())
                        .map_err(|_| blk_dev_error("virtio-w"))
                }
                BlkBackend::Nvme => {
                    #[cfg(feature = "nvme")]
                    {
                        crate::driver::nvme::write_lba(at, &sector).map_err(|_| blk_dev_error("nvme-w"))
                    }
                    #[cfg(not(feature = "nvme"))]
                    {
                        Err(blk_dev_error("nvme-off"))
                    }
                }
            };
            if r.is_err() {
                return E_IO;
            }
        } else {
            let r = match dev {
                BlkBackend::Ahci(port) => crate::driver::ahci::read_bytes(port, at, &mut sector)
                    .map(|_| ())
                    .map_err(|_| blk_dev_error("ahci-r")),
                BlkBackend::Virtio(i) => {
                    crate::driver::virtio::read_block_at(i, at, &mut sector)
                        .map(|_| ())
                        .map_err(|_| blk_dev_error("virtio-r"))
                }
                BlkBackend::Nvme => {
                    #[cfg(feature = "nvme")]
                    {
                        crate::driver::nvme::read_lba(at, &mut sector).map_err(|_| blk_dev_error("nvme-r"))
                    }
                    #[cfg(not(feature = "nvme"))]
                    {
                        Err(blk_dev_error("nvme-off"))
                    }
                }
            };
            if r.is_err() {
                return E_IO;
            }
            match copy_to_user(&sector, addr) {
                Ok(512) => {}
                Ok(_) | Err(_) => return E_FAULT,
            }
        }
        done += 1;
    }
    len as u64
}

#[cfg(feature = "blockdev")]
#[inline(never)]
fn sys_blk_read(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    sys_blk_rw(frame, false)
}

#[cfg(feature = "blockdev")]
#[inline(never)]
fn sys_blk_write(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    sys_blk_rw(frame, true)
}

/// 125（ADR-896）：块设备刷盘。
#[cfg(feature = "blockdev")]
#[inline(never)]
fn sys_blk_flush(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    if let Err(e) = blk_privileged(true) {
        return e;
    }
    let Some(dev) = blk_backend(frame.rdi) else {
        return E_INVALID;
    };
    let ok = match dev {
        BlkBackend::Ahci(port) => crate::driver::ahci::flush(port).is_ok(),
        BlkBackend::Virtio(i) => crate::driver::virtio::flush_block_at(i).is_ok(),
        BlkBackend::Nvme => {
            #[cfg(feature = "nvme")]
            {
                crate::driver::nvme::flush().is_ok()
            }
            #[cfg(not(feature = "nvme"))]
            {
                false
            }
        }
    };
    if ok { 0 } else { E_IO }
}

/// 126（ADR-898）：经 FADT reset register 触发 ACPI 复位。
/// 只接受 CAP_ADMIN；没有 FADT reset 寄存器时回 E_NOSYS（不猜测端口）。
/// 若构建未启用 `acpi-reset-probe`（FADT.reset 字段在该档才解析），退回 Q35/PIIX
/// 的 reset-control 口 0xcf9（写 0x06=硬复位），这是同一寄存器在 ADR-301 实测的端口。
#[cfg(feature = "handles")]
fn sys_reboot(_frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(cred) = crate::sched::current_cred() else {
        return E_DENIED;
    };
    if !crate::cred::cred_allows(cred, crate::cred::CAP_ADMIN) {
        return E_DENIED;
    }
    #[cfg(feature = "acpi-reset-probe")]
    {
        let Some(summary) = crate::bus::acpi::summary() else {
            return E_NOSYS;
        };
        let Some(reg) = summary.fadt.and_then(|f| f.reset) else {
            return E_NOSYS;
        };
        crate::serial::out8(reg.address, reg.value);
        return 0;
    }
    #[cfg(not(feature = "acpi-reset-probe"))]
    {
        crate::serial::out8(0xcf9, 0x06);
        0
    }
}

/// 44（ADR-153，D3）：用户态文本上屏。
///
/// **每帧重新 `Frame::init()`**：帧缓冲的映射在 `frame.rs` 里是幂等的（同一块物理
/// 内存再映射一次拿到同样的 VA），所以这里不需要一个全局 `Frame` 单例——那会让
/// "帧缓冲只在测试图案阶段存在"这个既有事实变成一个新约束。
#[cfg(all(feature = "handles", feature = "framebuffer"))]
#[inline(never)]
fn sys_fb_text(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let col = frame.rdi;
    let row = frame.rsi;
    let len = frame.rdx as usize;
    if len == 0 || len > 256 {
        return E_INVALID;
    }
    let mut buf = [0u8; 256];
    if copy_from_user(frame.r10, &mut buf[..len]).is_err() {
        return E_FAULT;
    }
    // 只接受 ASCII：位图字体只有 95 个可打印字符（`0x20..=0x7E`），
    // 非 ASCII 一律当 `?`——**不静默丢弃**（那会让"写了 5 个字只出来 3 个"
    // 看起来像内核吞了字节）。
    let mut s = [b'?'; 256];
    let mut k = 0usize;
    while k < len {
        let b = buf[k];
        s[k] = if (0x20..=0x7E).contains(&b) { b } else { b'?' };
        k += 1;
    }
    let Ok(text) = core::str::from_utf8(&s[..len]) else { return E_INVALID };
    let Ok(f) = crate::frame::Frame::init() else { return E_IO };
    let Some(term) = crate::fbcon::Term::new(&f) else { return E_IO };
    let (n, _r) = term.puts(&f, col, row, text);
    n
}

/// 45（ADR-153，D3）：清屏。
#[cfg(all(feature = "handles", feature = "framebuffer"))]
#[inline(never)]
fn sys_fb_clear(_frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Ok(f) = crate::frame::Frame::init() else { return E_IO };
    let Some(term) = crate::fbcon::Term::new(&f) else { return E_IO };
    u64::from(term.clear_viewport(&f))
}

/// 46（ADR-157）：内核身份与内存读数。
///
/// **一次给全**：`uname`/`arch`/`meminfo` 读的是同一组事实，分三个号会让
/// "版本读到了但架构读到空"这种半截状态变得可能。
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_sysinfo(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let len = frame.rsi as usize;
    if len < crate::sysinfo::SYSINFO_LEN || len > 256 {
        return E_TOO_LONG;
    }
    let mut buf = [0u8; 256];
    let n = crate::sysinfo::fill(&mut buf[..len], ABI_MAJOR, ABI_MINOR);
    if n == 0 {
        return E_INVALID;
    }
    match copy_to_user(&buf[..n], frame.rdi) {
        Ok(w) if w == n => w as u64,
        Ok(_) => E_FAULT,
        Err(_) => E_FAULT,
    }
}

// ---------------------------------------------------------------- ADR-186：fd 号段（72–75）

/// 取当前进程的 `(proc_id, gen)`。**fd 表挂在进程上，不挂在任务上**。
///
/// 链路：`current_identity()` → `(任务全局下标, 任务 id)` → `proc_id_of` → `proc_gen`。
#[cfg(feature = "handles")]
fn current_proc() -> Option<(u16, u32)> {
    let (gi, _tid) = crate::sched::current_identity()?;
    let pid = crate::sched::proc_id_of(gi);
    if pid == crate::proc::NO_PROC {
        return None;
    }
    let gen = crate::proc::proc_gen(pid)?;
    Some((pid, gen))
}

/// 76：`fd_read(fd, buf, len)` → 读到的字节数（ADR-188）。
///
/// 按 fd 指向的对象类型分派。**本轮只接 Console**，其余回 `-95` 并记日志点名。
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_fd_read(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    fd_io(frame, false)
}

/// 77：`fd_write(fd, buf, len)` → 写出的字节数（ADR-188）。
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_fd_write(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    fd_io(frame, true)
}

/// `fd_read`/`fd_write` 的共同实现（ADR-188 决策 2）。
///
/// ## 为什么不新写一套 IO
///
/// 每种对象的 IO 都已经有实现，而且都带实测过的边界检查（`COPY_MAX`/`CONSOLE_MAX`/
/// `UDP_PAYLOAD_MAX`）。重写一遍等于把那些检查再写一次，漏一处就是一个越界。
///
/// ## 为什么只接 Console
///
/// Console 是 stdio 的载体，**接上它 `printf` 就能用**。文件与 socket 的分派留着但
/// **不假装实现**：遇到它们回 `-95` 并打日志点名。
///
/// **不静默降级成 Console**：那会把文件内容写到串口上。
#[cfg(feature = "handles")]
fn fd_io(frame: &crate::arch::x86_64::trap::TrapFrame, write: bool) -> u64 {
    use crate::capability::handle::{ObjRef, RIGHT_READ, RIGHT_WRITE};
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let Some((pid, gen)) = current_proc() else { return E_BAD_HANDLE };
    // 惰性 stdio：第一次 IO 时 0/1/2 可能还没建（ADR-187）
    ensure_stdio(owner.0, owner.1, pid, gen);
    let fd = frame.rdi as u32;
    let Some(t) = crate::proc::proc_fd_table(pid, gen) else {
        return crate::network::socket::E_BAD_FD;
    };
    let Some(h) = t.lookup(fd) else {
        return crate::network::socket::E_BAD_FD;
    };
    let need = if write { RIGHT_WRITE } else { RIGHT_READ };
    let obj = match crate::capability::handle::resolve(h, owner, need) {
        Ok((o, _)) => o,
        Err(e) => return handle_err(e),
    };
    match obj {
        ObjRef::Console(sid) => {
            // **复用 20/21 号的核心逻辑**（不复制 frame：它不是 Copy）
            console_io_sid(sid, frame.rsi, frame.rdx as usize, write)
        }
        #[cfg(feature = "fs-open")]
        ObjRef::VfsFile { .. } => {
            // **复用 10/23 号的核心逻辑**（ADR-189）：`file_read_h`/`file_write_h`
            // 走 `begin_read`/`begin_write`，取票之后全程锁外做磁盘 IO。
            //
            // **锁序**：`fd_io` 自己只持 `RANK_NET(36)` 到「解出对象」为止，
            // 解完就放锁（`resolve` 内部取放），然后才调这里。
            // 反过来（先 begin_read 35 再取 NET 36）就是反向嵌套 ⇒ L4。
            let want = frame.rdx as usize;
            if want == 0 {
                return E_INVALID;
            }
            if want > COPY_MAX {
                return E_TOO_LONG;
            }
            if write {
                #[cfg(feature = "fs-rw")]
                {
                    return file_write_h(h, frame.rsi, want);
                }
                #[cfg(not(feature = "fs-rw"))]
                {
                    crate::log_warn!("fd_io: 本档没开 fs-rw，fd {} 写不了", fd);
                    return E_OPNOTSUPP;
                }
            } else {
                file_read_h(h, frame.rsi, want)
            }
        }
        #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
        ObjRef::AuroraFile { .. } => {
            let want = frame.rdx as usize;
            if want == 0 { return E_INVALID; }
            if want > COPY_MAX { return E_TOO_LONG; }
            if write {
                // ADR-902：AuroraFS 可写根（aurorafs-rw）的 fd_write 走同一句柄写路径；
                // 此前只放行 fs-rw，导致 BusyBox cp 等通过 write(fd) 写盘得到 EOPNOTSUPP。
                #[cfg(any(feature = "fs-rw", feature = "aurorafs-rw"))]
                { return file_write_h(h, frame.rsi, want); }
                #[cfg(not(any(feature = "fs-rw", feature = "aurorafs-rw")))]
                { return E_OPNOTSUPP; }
            }
            file_read_h(h, frame.rsi, want)
        }
        // ADR-890：合成文件 fd IO。读走 file_read_h；写走 file_write_h
        // （proc-dev 档已把 begin_write/write_chunk 的闸扩到本特性）。
        #[cfg(feature = "proc-dev")]
        ObjRef::SynthFile { .. } => {
            let want = frame.rdx as usize;
            if want == 0 { return E_INVALID; }
            if want > COPY_MAX { return E_TOO_LONG; }
            if write {
                return file_write_h(h, frame.rsi, want);
            }
            file_read_h(h, frame.rsi, want)
        }
        ObjRef::Event { id } => {
            // ADR-354 §2.2：写走 76 号累加计数；读走取走并清零。
            // **不新开 SYS_EVENT_SET**：事件经 72 号装进 fd 表后天然是一个 fd，
            // 给它加一条臂比新开一个号少一份"两种写路径"的分叉。
            let want = frame.rdx as usize;
            if write {
                event_write(id, frame.rsi, want)
            } else {
                // 读：非阻塞语义（fd 读没有超时参数），有计数就取走。
                match crate::capability::event::take(id) {
                    Ok(v) => {
                        if v == 0 { return E_AGAIN; }
                        // 把一个 u64 写回用户缓冲（8 字节）。
                        let buf = v.to_le_bytes();
                        match copy_to_user(&buf, frame.rsi) {
                            Ok(8) => 8,
                            Ok(_) => E_INVALID,
                            Err(e) => ptr_err_to_ret(e),
                        }
                    }
                    Err(_) => E_BAD_HANDLE,
                }
            }
        }
        #[cfg(feature = "pipe")]
        ObjRef::Pipe { id, end } => {
            let pinned = match crate::capability::handle::pin_pipe(h, owner, need) {
                Ok(v) => v,
                Err(e) => return handle_err(e),
            };
            let result = (|| {
            use crate::capability::pipe as pipe;
            let want = frame.rdx as usize;
            if want == 0 { return 0; }
            if want > COPY_MAX { return E_TOO_LONG; }
            let nonblock = match pipe::is_nonblock(id) { Ok(v) => v, Err(e) => return pipe_err(e) };
            if write {
                let mut buf = [0u8; COPY_MAX];
                if copy_from_user(frame.rsi, &mut buf[..want]).ok() != Some(want) { return E_FAULT; }
                loop {
                    match pipe::write(id, end, &buf[..want]) {
                        Ok(pipe::WriteOutcome::Written(n)) => return n as u64,
                        Ok(pipe::WriteOutcome::Broken) => {
                            // ADR-869：SIGPIPE 统一走信号生成；有无 handler 由默认动作表分流
                            // （有 handler 投递；无 handler 在本次 syscall 返回 ring3 时按
                            // 默认终止动作退出 128+13=141），不再在这里直接 kill。
                            let task = crate::sched::current_id();
                            let _ = crate::sched::signal::raise(task, 13);
                            return E_PIPE;
                        }
                        Ok(pipe::WriteOutcome::Full) => {
                            if nonblock { return E_AGAIN; }
                            let Some(q) = crate::sync::wait_queue(9) else { return E_EXHAUSTED };
                            match q.wait_while(9, || pipe::write_ready(id)) {
                                Ok(_) => {}
                                Err(WaitError::Interrupted) => return E_INTR,
                                Err(_) => return E_EXHAUSTED,
                            }
                        }
                        Err(e) => return pipe_err(e),
                    }
                }
            }
            let mut buf = [0u8; COPY_MAX];
            loop {
                match pipe::read(id, end, &mut buf[..want]) {
                    Ok(pipe::ReadOutcome::Data(n)) => {
                        return if copy_to_user(&buf[..n], frame.rsi).ok() == Some(n) { n as u64 } else { E_FAULT };
                    }
                    Ok(pipe::ReadOutcome::Eof) => return 0,
                    Ok(pipe::ReadOutcome::Empty) => {
                        if nonblock { return E_AGAIN; }
                        let Some(q) = crate::sync::wait_queue(8) else { return E_EXHAUSTED };
                        match q.wait_while(8, || pipe::read_ready(id)) {
                            Ok(_) => {}
                            Err(WaitError::Interrupted) => return E_INTR,
                            Err(_) => return E_EXHAUSTED,
                        }
                    }
                    Err(e) => return pipe_err(e),
                }
            }
            })();
            let _ = crate::capability::handle::close(pinned, owner);
            result
        }
        ObjRef::Socket { .. } => {
            crate::log_warn!(
                "fd_io: fd {} 是 Socket，本轮未接（ADR-188 未决 2），回 -95", fd
            );
            E_OPNOTSUPP
        }
        _ => {
            crate::log_warn!("fd_io: fd {} 的对象类型不支持 IO，回 -95", fd);
            E_OPNOTSUPP
        }
    }
}

#[cfg(feature = "pipe")]
fn pipe_err(e: crate::capability::pipe::PipeError) -> u64 {
    use crate::capability::pipe::PipeError;
    match e {
        PipeError::NoSuch => E_BAD_HANDLE,
        PipeError::Exhausted => E_EXHAUSTED,
        PipeError::Invalid => E_INVALID,
        PipeError::WrongEnd => E_DENIED,
    }
}

/// 85：创建 Pipe，并把读/写 fd 写回用户缓冲。
#[cfg(feature = "pipe")]
#[inline(never)]
fn sys_pipe2(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    use crate::capability::pipe as pipe;
    let flags = frame.rdi as u32;
    if flags & !pipe::O_NONBLOCK != 0 { return E_INVALID; }
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let Some((pid, gen)) = current_proc() else { return E_BAD_HANDLE };
    let id = match pipe::create(flags & pipe::O_NONBLOCK != 0) { Ok(v) => v, Err(e) => return pipe_err(e) };
    let rights = crate::capability::handle::RIGHT_DUP | crate::capability::handle::RIGHT_TRANSFER;
    let hr = match crate::capability::handle::grant_pipe(owner, id, pipe::End::Read, rights | crate::capability::handle::RIGHT_READ) {
        Ok(h) => h,
        Err(e) => { pipe::abort(id); return handle_err(e); }
    };
    let hw = match crate::capability::handle::grant_pipe(owner, id, pipe::End::Write, rights | crate::capability::handle::RIGHT_WRITE) {
        Ok(h) => h,
        Err(e) => { let _ = crate::capability::handle::close(hr, owner); pipe::abort(id); return handle_err(e); }
    };
    let Some(mut t) = crate::proc::proc_fd_table(pid, gen) else {
        let _ = crate::capability::handle::close(hr, owner); let _ = crate::capability::handle::close(hw, owner); return E_BAD_HANDLE;
    };
    let fr = match t.install(hr) {
        Ok(v) => v,
        Err(e) => { let _ = crate::capability::handle::close(hr, owner); let _ = crate::capability::handle::close(hw, owner); return handle_err(e); }
    };
    let fw = match t.install(hw) {
        Ok(v) => v,
        Err(e) => {
            let _ = t.release(fr);
            let _ = crate::capability::handle::close(hr, owner); let _ = crate::capability::handle::close(hw, owner);
            return handle_err(e);
        }
    };
    let _ = crate::proc::proc_set_fd_table(pid, gen, t.base(), t.cap());
    let mut out = [0u8; 8];
    out[..4].copy_from_slice(&fr.to_le_bytes());
    out[4..].copy_from_slice(&fw.to_le_bytes());
    if copy_to_user(&out, frame.rsi).is_err() {
        let _ = t.release(fr); let _ = t.release(fw);
        let _ = crate::capability::handle::close(hr, owner); let _ = crate::capability::handle::close(hw, owner);
        let _ = crate::proc::proc_set_fd_table(pid, gen, t.base(), t.cap());
        return E_FAULT;
    }
    0
}

/// 86：原子替换目标 fd；Pipe 目标按 close 语义消费旧名字。
#[cfg(feature = "pipe")]
#[inline(never)]
fn sys_dup2(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let Some((pid, gen)) = current_proc() else { return E_BAD_HANDLE };
    let oldfd = frame.rdi as u32;
    let newfd = frame.rsi as u32;
    let Some(mut t) = crate::proc::proc_fd_table(pid, gen) else { return crate::network::socket::E_BAD_FD };
    let Some(old) = t.lookup(oldfd) else { return crate::network::socket::E_BAD_FD };
    let (_obj, rights) = match crate::capability::handle::resolve(old, owner, crate::capability::handle::RIGHT_DUP) {
        Ok(v) => v,
        Err(e) => return handle_err(e),
    };
    if oldfd == newfd { return newfd as u64; }
    let dup = match crate::capability::handle::dup(old, owner, rights) { Ok(h) => h, Err(e) => return handle_err(e) };
    let replaced = match t.install_at(dup, newfd) {
        Ok(v) => v,
        Err(e) => { let _ = crate::capability::handle::close(dup, owner); return handle_err(e); }
    };
    let _ = crate::proc::proc_set_fd_table(pid, gen, t.base(), t.cap());
    if let Some(oldh) = replaced {
        let _ = crate::capability::handle::close(oldh, owner);
    }
    newfd as u64
}

/// 87：Pipe 的 F_GETFL/F_SETFL，只接受 O_NONBLOCK。
#[cfg(feature = "pipe")]
#[inline(never)]
fn sys_fcntl(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    use crate::capability::pipe as pipe;
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let Some((pid, gen)) = current_proc() else { return E_BAD_HANDLE };
    let Some(t) = crate::proc::proc_fd_table(pid, gen) else { return crate::network::socket::E_BAD_FD };
    let Some(h) = t.lookup(frame.rdi as u32) else { return crate::network::socket::E_BAD_FD };
    let id = match crate::capability::handle::resolve(h, owner, 0) {
        Ok((crate::capability::handle::ObjRef::Pipe { id, .. }, _)) => id,
        Ok(_) => return E_NOT_SUPPORTED,
        Err(e) => return handle_err(e),
    };
    let pinned = match crate::capability::handle::pin_pipe(h, owner, 0) {
        Ok(v) => v,
        Err(e) => return handle_err(e),
    };
    let result = (|| match frame.rsi {
        3 => match pipe::is_nonblock(id) {
            Ok(v) if v => u64::from(pipe::O_NONBLOCK),
            Ok(_) => 0,
            Err(e) => pipe_err(e),
        },
        4 => {
            if frame.rdx as u32 & !pipe::O_NONBLOCK != 0 { return E_INVALID; }
            match pipe::set_nonblock(id, frame.rdx as u32 & pipe::O_NONBLOCK != 0) { Ok(()) => 0, Err(e) => pipe_err(e) }
        }
        _ => E_INVALID,
    })();
    let _ = crate::capability::handle::close(pinned, owner);
    result
}

/// 72：`fd_install(h)` → fd。
///
/// 把句柄装进当前进程的 fd 表，返回最小的空闲 fd（0/1/2 是标准流，从 3 起）。
///
/// **句柄本身不被消费**：它仍然可以用旧号（8/9/10/22…）操作。
/// fd 只是它的另一个名字。
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_fd_install(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let Some((pid, gen)) = current_proc() else { return E_BAD_HANDLE };
    // 先验句柄有效（不然会把垃圾装进 fd 表）
    if crate::capability::handle::resolve(crate::capability::handle::Handle(frame.rdi), owner, 0).is_err() {
        return E_BAD_HANDLE;
    }
    let Some(mut t) = crate::proc::proc_fd_table(pid, gen) else {
        return E_BAD_HANDLE;
    };
    match t.install(crate::capability::handle::Handle(frame.rdi)) {
        Ok(fd) => {
            // 扩容之后容量变了，必须写回主人（ADR-180 补记二）
            let _ = crate::proc::proc_set_fd_table(pid, gen, t.base(), t.cap());
            fd as u64
        }
        Err(e) => handle_err(e),
    }
}

/// 73：`fd_lookup(fd)` → 句柄。
///
/// fd 不存在或那一格是空的 ⇒ `-9`（EBADF）。
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_fd_lookup(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some((pid, gen)) = current_proc() else { return E_BAD_HANDLE };
    // **惰性预置 stdio**（ADR-187）：第一次查 fd 时才建 Console 句柄。
    // 这样「启动一个进程」不占句柄名额，而「真的要用 stdio」时它就在。
    if let Some(owner) = crate::sched::current_identity() {
        ensure_stdio(owner.0, owner.1, pid, gen);
    }
    let Some(t) = crate::proc::proc_fd_table(pid, gen) else {
        return crate::network::socket::E_BAD_FD;
    };
    match t.lookup(frame.rdi as u32) {
        Some(h) => h.0,
        None => crate::network::socket::E_BAD_FD,
    }
}

/// 74：`fd_close(fd)` → 0。
///
/// ## 只释放 fd，不销毁对象（ADR-186 决策 4）
///
/// POSIX 的 `close` 是「减少一个引用」。我们的句柄层**没有引用计数**，
/// 所以保守地只清 fd 那一格——**泄漏一个句柄比误销毁好**。
///
/// 真正的销毁仍走 8 号（`handle_close`）。
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_fd_close(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    #[cfg(feature = "pipe")]
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let Some((pid, gen)) = current_proc() else { return E_BAD_HANDLE };
    let Some(mut t) = crate::proc::proc_fd_table(pid, gen) else {
        return crate::network::socket::E_BAD_FD;
    };
    match t.release(frame.rdi as u32) {
        Some(_h) => {
            #[cfg(feature = "pipe")]
            if let Ok((crate::capability::handle::ObjRef::Pipe { .. }, _)) = crate::capability::handle::resolve(_h, owner, 0) {
                let _ = crate::capability::handle::close(_h, owner);
            }
            0
        }
        None => crate::network::socket::E_BAD_FD,
    }
}

/// 75：`fd_list(buf, cap)` → 条数。
///
/// 每条 8 字节：`fd: u32 | kind: u32`。
///
/// **带 kind**：用户态光知道「fd 3 存在」没用，它要知道「这是 socket 还是文件」。
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_fd_list(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let Some((pid, gen)) = current_proc() else { return E_BAD_HANDLE };
    ensure_stdio(owner.0, owner.1, pid, gen);
    let cap = frame.rsi as usize;
    let want = cap / 8;
    if want == 0 {
        return E_INVALID;
    }
    let Some(t) = crate::proc::proc_fd_table(pid, gen) else {
        return 0; // 还没分配 fd 表 ⇒ 零条，不是错误
    };
    let total = t.cap();
    let mut out = [0u8; 8 * 16];
    let mut n = 0usize;
    let limit = want.min(16);
    for fd in 0..total {
        if n >= limit {
            break;
        }
        let Some(h) = t.lookup(fd as u32) else { continue };
        let kind = match crate::capability::handle::resolve(h, owner, 0) {
            Ok((o, _)) => kind_of(&o),
            // 句柄已失效但 fd 还在：报 KIND_FILE 不对，报 0 表示「未知」
            Err(_) => 0,
        };
        out[n * 8..n * 8 + 4].copy_from_slice(&(fd as u32).to_le_bytes());
        out[n * 8 + 4..n * 8 + 8].copy_from_slice(&kind.to_le_bytes());
        n += 1;
    }
    if n == 0 {
        return 0;
    }
    match copy_to_user(&out[..n * 8], frame.rdi) {
        Ok(m) if m == n * 8 => n as u64,
        _ => E_FAULT,
    }
}

// ---------------------------------------------------------------- ADR-181：socket 族（48–55）

/// 从用户内存读一个 `sockaddr`（双族，ADR-182 决策 5）。
///
/// 布局与 Linux **字节级一致**：
///
///     struct sockaddr_in {            // 16 字节
///         u16 sin_family;             // 偏移 0
///         u16 sin_port;               // 偏移 2，网络序
///         u32 sin_addr;               // 偏移 4，网络序
///         u8  sin_zero[8];            // 偏移 8
///     };
///
///     struct sockaddr_in6 {           // 28 字节
///         u16 sin6_family;            // 偏移 0
///         u16 sin6_port;              // 偏移 2，网络序
///         u32 sin6_flowinfo;          // 偏移 4
///         u8  sin6_addr[16];          // 偏移 8
///         u32 sin6_scope_id;          // 偏移 24
///     };
///
/// **两族的偏移不同**（IPv4 地址在 4、IPv6 在 8），这是最容易读错位的地方。
#[cfg(feature = "handles")]
fn read_sockaddr(ptr: u64, len: u64) -> Result<crate::network::socket::SockAddr, u64> {
    use crate::network::socket::{SockAddr, AF_INET, AF_INET6};
    if len < 2 {
        return Err(E_INVALID);
    }
    // 先只读 2 字节拿族号——族决定了后面要读多少
    let mut fam = [0u8; 2];
    match copy_from_user(ptr, &mut fam) {
        Ok(2) => {}
        _ => return Err(E_FAULT),
    }
    let family = u16::from_ne_bytes(fam);
    if family == AF_INET {
        if len < 16 {
            return Err(E_INVALID);
        }
        let mut b = [0u8; 16];
        match copy_from_user(ptr, &mut b) {
            Ok(16) => {}
            _ => return Err(E_FAULT),
        }
        Ok(SockAddr::V4 {
            port: u16::from_be_bytes([b[2], b[3]]),
            ip: [b[4], b[5], b[6], b[7]],
        })
    } else if family == AF_INET6 {
        if len < 28 {
            return Err(E_INVALID);
        }
        let mut b = [0u8; 28];
        match copy_from_user(ptr, &mut b) {
            Ok(28) => {}
            _ => return Err(E_FAULT),
        }
        let mut ip = [0u8; 16];
        ip.copy_from_slice(&b[8..24]);
        Ok(SockAddr::V6 {
            port: u16::from_be_bytes([b[2], b[3]]),
            ip,
        })
    } else {
        // 未知族 ⇒ 参数写错（-1），不是「没实现」（-38）
        Err(E_INVALID)
    }
}

/// 48：`socket(domain, type, protocol)` → 句柄。
///
/// ## 为什么回句柄而不是 fd
///
/// ADR-181 决策 3 说「返回 fd」，但**fd 号段还没分配**（那是未决 1 的后半）。
/// 今天先回**句柄**，与 8/9/22/24/25/26 那批一致——这样：
///
/// - 用户态拿到的东西与别的对象同形（可以 `dup`、可以传、可以 `close`）；
/// - 等 fd 号段定了，只需在句柄外面包一层 fd 表，**不用改 socket 层**。
///
/// 返回 `-38` 的情形（`AF_INET6` / `SOCK_STREAM`）是「这个族/类型还没实现」，
/// 不是「参数写错」（那是 `-1`）——ADR-181 决策 2 要求调用方能分辨这两件事。
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_sock_create(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let domain = frame.rdi as u16;
    let ty = frame.rsi as u16;
    let proto = frame.rdx;
    // protocol 只收 0（"由内核选"）；UDP 显式传 17 也接受
    if proto != 0 && proto != 17 {
        return E_INVALID;
    }
    let (slot, gen) = match crate::network::socket::create(domain, ty) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let h = match crate::capability::handle::grant_socket(
        owner, slot, gen,
        crate::capability::handle::RIGHT_READ | crate::capability::handle::RIGHT_WRITE,
    ) {
        Ok(h) => h,
        Err(e) => {
            // 授句柄失败要把 socket 槽还回去，否则每次失败漏一格
            crate::network::socket::destroy(slot, gen);
            return handle_err(e);
        }
    };
    // **返回 fd，不是句柄**（ADR-186 决策 3）：POSIX 的 `socket()` 返回 fd。
    // 句柄仍然存在（可以用 73 号从 fd 查回来），只是不再直接暴露给用户态。
    let Some((pid, pgen)) = current_proc() else {
        let _ = crate::capability::handle::close(h, owner);
        crate::network::socket::destroy(slot, gen);
        return E_BAD_HANDLE;
    };
    let Some(mut t) = crate::proc::proc_fd_table(pid, pgen) else {
        let _ = crate::capability::handle::close(h, owner);
        crate::network::socket::destroy(slot, gen);
        return E_BAD_HANDLE;
    };
    match t.install(h) {
        Ok(fd) => {
            let _ = crate::proc::proc_set_fd_table(pid, pgen, t.base(), t.cap());
            fd as u64
        }
        Err(e) => {
            let _ = crate::capability::handle::close(h, owner);
            crate::network::socket::destroy(slot, gen);
            handle_err(e)
        }
    }
}

/// 49：`bind(h, addr_ptr, addr_len)`。
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_sock_bind(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    // 长度由 `read_sockaddr` 按族自己判（IPv4 16 / IPv6 28）
    let (slot, gen) = match socket_arg(frame.rdi, owner) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let ep = match read_sockaddr(frame.rsi, frame.rdx) {
        Ok(v) => v,
        Err(e) => return e,
    };
    match crate::network::socket::bind(slot, gen, ep) {
        Ok(()) => 0,
        Err(e) => e,
    }
}

/// 50：`listen` —— 对 `SOCK_DGRAM` 无意义，回 `-95` 并记日志点名。
///
/// **不静默返回 0**：那样调用方会以为监听成功了，然后 `accept` 永远等不到连接，
/// 排查时完全看不出是哪一步错了。
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_sock_listen(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    match socket_arg(frame.rdi, owner) {
        Ok((slot, _)) => {
            crate::log_warn!("sock: listen 在 DGRAM socket 上无意义（槽 {}），回 -95", slot);
            crate::network::socket::E_OPNOTSUPP
        }
        Err(e) => e,
    }
}

/// 51：`connect(h, addr_ptr, addr_len)` —— UDP 的 connect 只是记住默认对端。
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_sock_connect(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    // 长度由 `read_sockaddr` 按族自己判（IPv4 16 / IPv6 28）
    let (slot, gen) = match socket_arg(frame.rdi, owner) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let ep = match read_sockaddr(frame.rsi, frame.rdx) {
        Ok(v) => v,
        Err(e) => return e,
    };
    match crate::network::socket::connect(slot, gen, ep) {
        Ok(()) => 0,
        Err(e) => e,
    }
}

/// 52：`accept` —— 对 `SOCK_DGRAM` 无意义，回 `-95` 并记日志点名。
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_sock_accept(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    match socket_arg(frame.rdi, owner) {
        Ok((slot, gen)) => {
            // **stream socket 走 TCP accept**（ADR-200）
            if crate::network::socket::tcp_info(slot, gen).is_some() {
                match crate::network::socket::tcp_accept(slot, gen) {
                    Ok((ns, ng)) => {
                        // 把新槽装进 fd 表并返回 fd（与 `socket()` 同一条路）
                        let Some((pid, pgen)) = current_proc() else {
                            let _ = crate::network::socket::destroy(ns, ng);
                            return E_BAD_HANDLE;
                        };
                        let Ok(h) = crate::capability::handle::grant_socket(
                            owner, ns, ng,
                            crate::capability::handle::RIGHT_READ | crate::capability::handle::RIGHT_WRITE,
                        ) else {
                            let _ = crate::network::socket::destroy(ns, ng);
                            return E_BAD_HANDLE;
                        };
                        let Some(mut t) = crate::proc::proc_fd_table(pid, pgen) else {
                            let _ = crate::capability::handle::close(h, owner);
                            let _ = crate::network::socket::destroy(ns, ng);
                            return E_BAD_HANDLE;
                        };
                        match t.install(h) {
                            Ok(fd) => {
                                let _ = crate::proc::proc_set_fd_table(pid, pgen, t.base(), t.cap());
                                fd as u64
                            }
                            Err(e) => {
                                let _ = crate::capability::handle::close(h, owner);
                                let _ = crate::network::socket::destroy(ns, ng);
                                handle_err(e)
                            }
                        }
                    }
                    Err(e) => e,
                }
            } else {
                crate::log_warn!("sock: accept 在 DGRAM socket 上无意义（槽 {}），回 -95", slot);
                crate::network::socket::E_OPNOTSUPP
            }
        }
        Err(e) => e,
    }
}

/// **TCP 发送的 syscall 侧实现**（ADR-200）。
///
/// ## 与 UDP 路径的区别
///
/// UDP 的 `send` 构造「以太 + IPv4 + UDP + 载荷」一整帧。TCP 的段是**状态机驱动的**：
///
/// 1. `tcp_send_payload` 取「当前 `snd_nxt` + 要回的标志」并推进序号；
/// 2. 这里把段装进 IPv4 帧发出去。
///
/// **顺序不能反**：序号必须来自状态机，而状态机在 `TABLE`（`RANK_NET`）里，
/// 所以「取序号」与「发帧」是两步（发帧要碰设备，不该在锁内）。
#[cfg(feature = "handles")]
fn tcp_send(slot: u16, gen: u32, uptr: u64, len: usize) -> u64 {
    use crate::network::{socket, tcp};
    if len == 0 || len > tcp::TCP_PAYLOAD_MAX {
        return E_INVALID;
    }
    let (local, peer) = match socket::endpoints(slot, gen) {
        Ok(v) => v,
        Err(e) => return e,
    };
    // TCP 必须有对端（`connect` 过）
    if peer.port() == 0 {
        return u64::MAX - 88; // EDESTADDRREQ
    }
    // 只支持 IPv4（IPv6 的 TCP 没做，明确拒而不是静默按 v4 发）
    let (sip, sp) = match local.as_v4() {
        Some(e) => (e.ip, e.port),
        None => return E_OPNOTSUPP,
    };
    let (dip, dp) = match peer.as_v4() {
        Some(e) => (e.ip, e.port),
        None => return E_OPNOTSUPP,
    };
    // ① 从状态机取段（推进 snd_nxt）
    let reply = match socket::tcp_send_payload(slot, gen, len) {
        Ok(r) => r,
        Err(e) => return e,
    };
    // ② 读用户载荷
    let mut payload = [0u8; tcp::TCP_PAYLOAD_MAX];
    match copy_from_user(uptr, &mut payload[..len]) {
        Ok(n) if n == len => {}
        _ => return E_FAULT,
    }
    // ③ 装帧
    if crate::virtio::bind_net().is_err() {
        return E_IO;
    }
    let our_mac = crate::virtio::net_info().map(|i| i.mac).unwrap_or([0u8; 6]);
    let Some((dst_mac, _)) = net_macs_for(dip) else { return E_IO };
    let mut f = [0u8; 1536];
    // 以太(14) + IPv4(20) + TCP(20) + 载荷
    let total = 14 + 20 + tcp::TCP_HDR_MIN + len;
    if total > f.len() {
        return E_INVALID;
    }
    // 以太头
    f[0..6].copy_from_slice(&dst_mac);
    f[6..12].copy_from_slice(&our_mac);
    f[12..14].copy_from_slice(&crate::network::dhcp::NET_TYPE_IPV4);
    // IPv4 头
    let ip = &mut f[14..34];
    ip[0] = 0x45; // version 4, IHL 5
    ip[1] = 0;
    ip[2..4].copy_from_slice(&((20 + tcp::TCP_HDR_MIN + len) as u16).to_be_bytes());
    ip[4..6].copy_from_slice(&0u16.to_be_bytes()); // id
    ip[6..8].copy_from_slice(&0x4000u16.to_be_bytes()); // DF
    ip[8] = 64; // TTL
    ip[9] = 6; // TCP
    ip[10..12].copy_from_slice(&0u16.to_be_bytes());
    ip[12..16].copy_from_slice(&sip);
    ip[16..20].copy_from_slice(&dip);
    let ipck = crate::network::ipv4::ip_cksum(ip);
    ip[10..12].copy_from_slice(&ipck.to_be_bytes());
    // TCP 段
    let n = match tcp::build_segment(
        &mut f[34..],
        &sip,
        &dip,
        sp,
        dp,
        reply.seq,
        reply.ack,
        reply.flags,
        reply.window,
        &payload[..len], &[],
    ) {
        Some(n) => n,
        None => return E_INVALID,
    };
    let _ = reply.payload_len;
    if crate::virtio::send_raw(&f[..34 + n]).is_err() {
        return E_IO;
    }
    // **发出成功才存载荷**（ADR-205）：发之前存会让「发送失败」也留下
    // 一个假的待重传段，而那个段永远发不出去、也永远不会被 ACK 取消。
    socket::retx_buf_store_at(socket::tcp_last_retx_pid(slot), &payload[..len]);
    // 登记重传定时器（时钟未标定时回 None —— 那条连接没有重传保护）
    let _ = socket::tcp_arm_retx_timer(slot);
    len as u64
}

/// 53：`send(h, buf, len, flags)` → 发出的字节数。
///
/// 需要先 `connect`（UDP 的 send 没有对端参数；`sendto` 是未决 3）。
/// 本地端口未 `bind` 时**自动分配一个临时端口**（Linux 的行为）。
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_sock_send(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let len = frame.rdx as usize;
    let (slot, gen) = match socket_arg(frame.rdi, owner) {
        Ok(v) => v,
        Err(e) => return e,
    };
    // **TCP 分流**（ADR-200）：stream socket 走段构造，不是 UDP 帧。
    //
    // 判据是「这个槽有没有 tcp 状态」，不是「frame 里的 type」—— 后者可伪造。
    if crate::network::socket::tcp_info(slot, gen).is_some() {
        return tcp_send(slot, gen, frame.rsi, len);
    }
    if len == 0 || len > crate::network::udp::UDP_PAYLOAD_MAX {
        return E_INVALID;
    }
    let (mut local, peer) = match crate::network::socket::endpoints(slot, gen) {
        Ok(v) => v,
        Err(e) => return e,
    };
    if peer.port() == 0 {
        // 没 connect 就 send：Linux 回 EDESTADDRREQ（-89）。
        return u64::MAX - 88;
    }
    // 临时端口（ADR-266，RFC 6056 算法 3）：PRF(目的地, per-boot secret) + 递增计数器，不再按槽号顺序。
    // `in_use` 传恒假：socket 层没有"端口占用查询"，新增一个要碰 TABLE 锁序（AGENTS：改锁序须先裁决）。
    // 因此**冲突仍由下面的 `bind` 判定**（同端口被占会回错，调用方可重试）；本处只负责"不可预测"。
    // secret 未就绪时 `ephemeral` 自行降级为旧公式 `49152+slot` 并计 `ISN_WEAK`。
    if local.port() == 0 {
        let (lip4, rip4, rport) = match (local, peer) {
            (crate::network::socket::SockAddr::V4 { ip: l, .. }, crate::network::socket::SockAddr::V4 { ip: r, port: rp }) => (l, r, rp),
            _ => ([0u8; 4], [0u8; 4], peer.port()), // V6：无 4 字节地址，仍用 peer 端口打散
        };
        let p = crate::network::isn_source::ephemeral(lip4, rip4, rport, slot, &|_| false);
        local = match local {
            crate::network::socket::SockAddr::V4 { ip, .. } => {
                crate::network::socket::SockAddr::V4 { ip, port: p }
            }
            crate::network::socket::SockAddr::V6 { ip, .. } => {
                crate::network::socket::SockAddr::V6 { ip, port: p }
            }
        };
        if let Err(e) = crate::network::socket::bind(slot, gen, local) {
            return e;
        }
    }
    let mut payload = [0u8; crate::network::udp::UDP_PAYLOAD_MAX];
    match copy_from_user(frame.rsi, &mut payload[..len]) {
        Ok(n) if n == len => {}
        _ => return E_FAULT,
    }
    // 惰性 bind 网卡（与 33 号同一条：shell 会话里没人先 bind_net）
    if crate::virtio::bind_net().is_err() {
        return E_IO;
    }
    let our_mac = crate::virtio::net_info().map(|i| i.mac).unwrap_or([0u8; 6]);
    let mut f = [0u8; 1536];
    // **按族分流**（ADR-182 决策 5）：两个族的帧格式完全不同，不能混。
    let flen = match (local, peer) {
        (
            crate::network::socket::SockAddr::V4 { ip: sip, port: sp },
            crate::network::socket::SockAddr::V4 { ip: dip, port: dp },
        ) => {
            let Some((dst_mac, _)) = net_macs_for(dip) else { return E_IO };
            let l = crate::network::udp::UdpEndpoint { ip: sip, port: sp };
            let r = crate::network::udp::UdpEndpoint { ip: dip, port: dp };
            match crate::network::udp::build_frame(&mut f, &dst_mac, &our_mac, l, r, &payload[..len]) {
                Some(n) => n,
                None => return E_INVALID,
            }
        }
        (
            crate::network::socket::SockAddr::V6 { ip: sip, port: sp },
            crate::network::socket::SockAddr::V6 { ip: dip, port: dp },
        ) => {
            // IPv6 的目标 MAC：先查 NDP 缓存（本轮用 ARP 表按低 32 位复用，
            // 真正的 NDP 缓存是未决），查不到就用被请求节点组播的组播 MAC。
            let dst_mac = ndp_mac_for(&dip);
            match crate::network::ipv6::build_udp6_frame(
                &mut f, &dst_mac, &our_mac, &sip, &dip, sp, dp, &payload[..len],
            ) {
                Some(n) => n,
                None => return E_INVALID,
            }
        }
        // 族不一致 ⇒ 参数写错。**不静默按 IPv4 发**：
        // 那会把一个 IPv6 地址的低 32 位当 IPv4 发出去，对端收到的是垃圾。
        _ => return E_INVALID,
    };
    if crate::virtio::send_raw(&f[..flen]).is_err() {
        return E_IO;
    }
    len as u64
}

/// 取发往某个 IPv6 地址的目标 MAC。
///
/// 本轮**没有独立的 NDP 邻居缓存**（ADR-182 未决）：
/// 用「被请求节点组播」的组播 MAC 作为默认目标。
///
/// 这在链路本地单跳场景下**能工作**：目标主机一定会收到发给它自己组播组的帧，
/// 然后按 IPv6 头里的单播目的地址决定收不收。代价是同一链路上所有同组播组的
/// 主机都会收到一份——比真正的 NDP 缓存低效，但正确。
#[cfg(feature = "handles")]
/// 取发往某个 IPv6 地址的目标 MAC（ADR-184：查 NDP 邻居缓存）。
///
/// ## 三级回退
///
/// 1. **缓存命中**（`Reachable`）⇒ 用学到的 MAC（单播，最高效）；
/// 2. **缓存未命中** ⇒ 发一个 NS（主动去问），同时用被请求节点组播的组播 MAC 把这一帧发出去；
/// 3. 下一帧就能命中缓存了。
///
/// ## 第 2 步为什么既发 NS 又发数据
///
/// 严格按 RFC 4861 应该「等 NA 回来再发数据」。但那要阻塞（等几十毫秒），
/// 而 `send` 是非阻塞语义。折中是：**同时发**——NS 让对端回 NA 把缓存填上，
/// 数据帧走组播仍然能到（目标主机一定在自己的组播组里）。
///
/// 这样第一帧多绕一圈，第二帧起就是单播。
#[cfg(feature = "handles")]
/// **MAC 解析的对外包装**（ADR-204）：给 `network/socket.rs` 的注入点用。
///
/// `None` = 查不到（ARP 表里没有且 NDP 也无解）—— **不猜一个默认 MAC**，
/// 那会把重传段发给错误的机器。
///
/// 与 `net_macs_for` 的区别：那个返回 `Option<(mac, port)>`（UDP 用），
/// 这个只返回 MAC，且**失败就是失败**（重传不该静默降级）。
#[cfg(feature = "handles")]
pub fn mac_for_retx(ip: [u8; 4]) -> Option<[u8; 6]> {
    net_macs_for(ip).map(|(m, _)| m)
}


fn ndp_mac_for(dst_ip: &[u8; 16]) -> [u8; 6] {
    use crate::network::ndp;
    if let Some(mac) = ndp::nd_lookup(dst_ip) {
        return mac;
    }
    // 未命中：发 NS 去问（尽力而为，失败不影响本帧）
    let our_mac = crate::virtio::net_info().map(|i| i.mac).unwrap_or([0u8; 6]);
    let our_ip = crate::network::ipv6::link_local_from_mac(&our_mac);
    let mut ns = [0u8; 256];
    if let Some(n) = ndp::build_ns(&mut ns, &our_mac, &our_ip, dst_ip) {
        let _ = crate::virtio::send_raw(&ns[..n]);
        ndp::nd_mark_incomplete(dst_ip);
    }
    // 本帧走组播：目标主机一定在自己的被请求节点组播组里
    let mcast = crate::network::ipv6::solicited_node_multicast(dst_ip);
    [0x33, 0x33, mcast[12], mcast[13], mcast[14], mcast[15]]
}/// 54：`recv(h, buf, len, flags)` → 收到的字节数。
///
/// **非阻塞**：队列空回 `-11`（EAGAIN）。阻塞版要等 `RANK_WAITQ` 接入，是未决。
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_sock_recv(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let cap = frame.rdx as usize;
    if cap == 0 {
        return E_INVALID;
    }
    // r10 = 源地址输出指针（0 = 不要），r8 = 超时 ms（0 = 非阻塞）。
    // 这两个参数用 r10/r8 而不是 rcx/r9：SYSCALL 会覆盖 rcx（返回地址），
    // 而 Linux 的 syscall ABI 本来就把第 4 参放 r10。
    let src_out = frame.r10;
    let wait_ms = frame.r8;
    let (slot, gen) = match socket_arg(frame.rdi, owner) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let mut buf = [0u8; crate::network::udp::UDP_PAYLOAD_MAX];
    let want = cap.min(crate::network::udp::UDP_PAYLOAD_MAX);
    // 先试队列；空了就轮询一次网卡再试。
    //
    // **为什么先试队列**：轮询要碰设备寄存器（贵），而队列里可能已经有包。
    let mut got = crate::network::socket::dequeue(slot, gen, &mut buf[..want]);
    if got.is_err() && wait_ms > 0 {
        // 有超时 ⇒ 轮询一次（非阻塞），再试
        let _ = crate::network::socket::poll_once(0);
        got = crate::network::socket::dequeue(slot, gen, &mut buf[..want]);
    }
    let (src, n) = match got {
        Ok(v) => v,
        Err(e) => return e,
    };
    // 源地址回填（recvfrom 语义）。`src_out == 0` 表示调用方不要。
    if src_out != 0 {
        if let Err(e) = write_sockaddr(src_out, src) {
            return e;
        }
    }
    match copy_to_user(&buf[..n], frame.rsi) {
        Ok(n2) if n2 == n => n as u64,
        _ => E_FAULT,
    }
}

/// 把源地址写回用户内存（`recvfrom` 的输出参数，ADR-184）。
///
/// 布局与 `read_sockaddr` 严格对称：IPv4 写 16 字节（地址在偏移 4），
/// IPv6 写 28 字节（地址在偏移 8）。
#[cfg(feature = "handles")]
fn write_sockaddr(ptr: u64, addr: crate::network::socket::SockAddr) -> Result<(), u64> {
    use crate::network::socket::{SockAddr, AF_INET, AF_INET6};
    match addr {
        SockAddr::V4 { ip, port } => {
            let mut b = [0u8; 16];
            b[0..2].copy_from_slice(&AF_INET.to_ne_bytes());
            b[2..4].copy_from_slice(&port.to_be_bytes());
            b[4..8].copy_from_slice(&ip);
            match copy_to_user(&b, ptr) {
                Ok(16) => Ok(()),
                _ => Err(E_FAULT),
            }
        }
        SockAddr::V6 { ip, port } => {
            let mut b = [0u8; 28];
            b[0..2].copy_from_slice(&AF_INET6.to_ne_bytes());
            b[2..4].copy_from_slice(&port.to_be_bytes());
            // b[4..8] = flowinfo（0）
            b[8..24].copy_from_slice(&ip);
            // b[24..28] = scope_id（本轮忽略，ADR-183 未决 4）
            match copy_to_user(&b, ptr) {
                Ok(28) => Ok(()),
                _ => Err(E_FAULT),
            }
        }
    }
}
/// 55：`close(h)` —— 撤 socket 名字并销毁槽。
#[cfg(feature = "handles")]
#[inline(never)]
fn sys_sock_close(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    // **先解出真正的句柄**（ADR-186）：用户态传的可能是 fd，不是句柄。
    let h = match resolve_arg_to_handle(frame.rdi, owner) {
        Ok(h) => h,
        Err(e) => return e,
    };
    let (slot, gen) = match socket_slot_of(h.0, owner) {
        Ok(v) => v,
        Err(e) => return e,
    };
    // 先撤名字（close 的语义），再**减引用**
    if let Err(e) = crate::capability::handle::close(h, owner) {
        return handle_err(e);
    }
    // **减引用，不是无条件销毁**（ADR-192）：`dup` 出两条名字时，关一条不该
    // 把本体撤掉 —— 那样另一条名字就悬空了（实测 `sockref` 用例抓到）。
    // 减到 0 才真的销毁，这是 POSIX 的 `close` 语义。
    let _destroyed = crate::network::socket::sock_unref(slot, gen);
    // 若是 fd 传进来的，fd 那一格也要清掉（否则留着指向已销毁的 socket）
    if frame.rdi < 0x1_0000 {
        if let Some((pid, pgen)) = current_proc() {
            if let Some(mut t) = crate::proc::proc_fd_table(pid, pgen) {
                let _ = t.release(frame.rdi as u32);
            }
        }
    }
    0
}

/// 把「fd 或句柄」统一解析成句柄（ADR-186）。
#[cfg(feature = "handles")]
fn resolve_arg_to_handle(arg: u64, owner: (usize, u32)) -> Result<crate::capability::handle::Handle, u64> {
    if arg < 0x1_0000 {
        if let Some((pid, gen)) = current_proc() {
            if let Some(t) = crate::proc::proc_fd_table(pid, gen) {
                if let Some(h) = t.lookup(arg as u32) {
                    return Ok(h);
                }
            }
        }
        return Err(crate::network::socket::E_BAD_FD);
    }
    // 句柄路径：验一下有效性
    match crate::capability::handle::resolve(crate::capability::handle::Handle(arg), owner, 0) {
        Ok(_) => Ok(crate::capability::handle::Handle(arg)),
        Err(e) => Err(handle_err(e)),
    }
}
/// 把「用户态传进来的参数」解析成 socket 的 `(slot, gen)`。
///
/// ## 为什么需要这个
///
/// ADR-186 起 `socket()` 返回 **fd**，但用户态后续调 `bind`/`send`/`recv`/`close`
/// 传的还是那个 fd。而 `socket_slot_of` 要的是**句柄**。
///
/// ## 兼容两种输入
///
/// - **fd**（小整数，`< 1<<32` 且 fd 表里有那一格）：走 fd → 句柄 → socket；
/// - **句柄**（带世代号的 64 位值）：直接按句柄解。
///
/// **为什么保留句柄路径**：旧的 `t_socket_family` 用例、以及「先 `fd_lookup` 再调」的写法
/// 都还在用句柄。两种并存没有歧义：fd 的值域是小整数，句柄的值域是 `(gen<<16)|slot`，
/// 两者的位宽差得很远（实测句柄最小也是 0x10001）。
#[cfg(feature = "handles")]
pub(crate) fn socket_arg(arg: u64, owner: (usize, u32)) -> Result<(u16, u32), u64> {
    // fd 只可能是小整数；句柄至少 0x10000（gen 从 1 起、左移 16）
    if arg < 0x1_0000 {
        if let Some((pid, gen)) = current_proc() {
            if let Some(t) = crate::proc::proc_fd_table(pid, gen) {
                if let Some(h) = t.lookup(arg as u32) {
                    return socket_slot_of(h.0, owner);
                }
            }
        }
        // fd 表里没有 ⇒ 按 EBADF 回，不要退化成「按句柄试」
        return Err(crate::network::socket::E_BAD_FD);
    }
    socket_slot_of(arg, owner)
}

/// 从句柄解出 `(slot, gen)`。**只接受 `ObjRef::Socket`**。
#[cfg(feature = "handles")]
fn socket_slot_of(h: u64, owner: (usize, u32)) -> Result<(u16, u32), u64> {
    let (obj, _) = match crate::capability::handle::resolve(
        crate::capability::handle::Handle(h), owner, crate::capability::handle::RIGHT_READ,
    ) {
        Ok(v) => v,
        Err(e) => return Err(handle_err(e)),
    };
    match obj {
        crate::capability::handle::ObjRef::Socket { slot, gen } => Ok((slot, gen)),
        _ => Err(E_BAD_HANDLE),
    }
}

/// 取发往 `dst_ip` 的目标 MAC 与本机 MAC。
///
/// 先查 ARP 表；查不到就发广播帧（`FF:FF:FF:FF:FF:FF`）——
/// 这在同一广播域里能到，跨网段要靠网关（由 `connect` 的地址决定）。
#[cfg(feature = "handles")]
fn net_macs_for(dst_ip: [u8; 4]) -> Option<([u8; 6], [u8; 6])> {
    let our_mac = crate::virtio::net_info().map(|i| i.mac).unwrap_or([0u8; 6]);
    // ARP 表里没有就发广播：同一广播域能到，跨网段要靠网关（由 connect 的地址决定）。
    let dst_mac = crate::virtio::arp_lookup(&dst_ip).unwrap_or([0xFF; 6]);
    Some((dst_mac, our_mac))
}

/// 47（ADR-158）：DNS 解析。
///
/// **全链在核内**：用户态只给名字、收 4 字节地址。理由——用户态发帧要走
/// 33（send）+34（recv）两次调用，中间它得自己拼 DNS 报文；而构造/解析
/// 已经有内核实现（`build_dns_query_name` / `parse_dns_reply`），
/// 让用户态再拼一遍就是两份实现两个答案。
///
/// 返回 `(rcode << 16) | ancount`：两个数都要让用户态看见——
/// `rcode != 0` 是"服务器拒绝了"，`ancount == 0` 是"没有这条记录"，
/// 合成一个错误码就把这两种情况混成一样了（总设计 §12.2 禁止）。
/// ADR-791：查/发一次 ARP，返回 `hop` 的 MAC（有界等待，不猜 MAC）。
///
/// `nslookup` 在刚启动、从未 ping 过的会话里也要能用，所以 DNS 路径不能要求
/// 用户事先把网关 ARP 表预热；收到 reply 后走和 `sys_net_recv` 同一条被动学习。
#[cfg(feature = "handles")]
fn net_resolve_arp(hop: [u8; 4], our_mac: &[u8; 6], our_ip: [u8; 4]) -> Option<[u8; 6]> {
    if let Some(m) = crate::virtio::arp_lookup(&hop) {
        return Some(m);
    }
    let (req, _h) = crate::virtio::build_arp_request_for(our_mac, &our_ip, &hop);
    if crate::virtio::send_raw(&req).is_err() {
        return None;
    }
    let mut tries = 0usize;
    while tries < 4 {
        let Ok((data, n, uidx, ulen, uid)) = crate::virtio::receive(400) else { break };
        let n = n.min(data.len());
        let _ = crate::virtio::arp_learn_from_frame(&data[..n]);
        if let Ok(a) = crate::virtio::parse_arp_reply(&data[..n], uidx, ulen, uid) {
            if a.sender_ip == hop {
                return Some(a.sender_mac);
            }
        }
        tries += 1;
    }
    crate::virtio::arp_lookup(&hop)
}

#[cfg(feature = "handles")]
#[inline(never)]
fn sys_dns_resolve(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    if crate::virtio::bind_net().is_err() {
        return E_IO;
    }
    let nlen = frame.rsi as usize;
    if nlen == 0 || nlen > 128 {
        return E_INVALID;
    }
    let ms = frame.rdx;
    if ms > 60_000 {
        return E_INVALID;
    }
    let mut name = [0u8; 128];
    match copy_from_user(frame.rdi, &mut name[..nlen]) {
        Ok(n) if n == nlen => {}
        _ => return E_FAULT,
    }
    let Some(info) = crate::virtio::net_info() else { return E_IO };
    // ADR-791：使用当前网卡配置（e1000 是 DHCP 结果，virtio 是既有固定配置），
    // 目标 DNS 服务器/源地址/子网掩码不再写死 10.0.2.x。
    let (our_ip, gateway, mask, dns) = crate::virtio::net_routes();
    if our_ip == [0; 4] || dns == [0; 4] {
        return E_IO;
    }
    let hop = if crate::virtio::is_local_subnet(&our_ip, &mask, &dns) { dns } else { gateway };
    if hop == [0; 4] {
        return E_IO;
    }
    // 目标 MAC：先查 ARP 表，miss 时有界发 ARP 并等 reply（fresh boot 也能查）。
    let Some(hop_mac) = net_resolve_arp(hop, &info.mac, our_ip) else {
        return E_IO;
    };
    // txid 用时钟低位：同一个名字连查两次不会撞 id
    let txid = (crate::clock::uptime_micros().unwrap_or(0) & 0xFFFF) as u16;
    let Some((f, flen, _h)) = crate::virtio::build_dns_query_to(
        &hop_mac, &info.mac, &our_ip, &dns, txid, name.get(..nlen).unwrap_or(&[]),
    ) else {
        return E_INVALID;
    };
    if crate::virtio::send_raw(&f[..flen]).is_err() {
        return E_IO;
    }
    // 等应答：只认 txid、源端口（parse 已验 53）与源 IP 都对得上的那一包。
    let mut got: Option<crate::virtio::DnsReply> = None;
    let mut tries = 0usize;
    while tries < 4 && got.is_none() {
        match crate::virtio::receive(ms) {
            Ok((data, n, uidx, ulen, uid)) => {
                let n = n.min(data.len());
                if let Ok(r) = crate::virtio::parse_dns_reply(&data[..n], uidx, ulen, uid) {
                    if r.txid == txid && r.src_ip == dns {
                        got = Some(r);
                        break;
                    }
                }
            }
            Err(_) => break, // 超时
        }
        tries += 1;
    }
    // 超时**返回 0**：与 34 号的约定一致（"0 = 没有应答"），不新造错误码。
    let Some(r) = got else { return 0 };
    // 把 A 记录写回用户态（4 字节）。**没有 A 记录也写全 0**——
    // 让用户态看到"这次查到了 0 条"，而不是"写失败"。
    let a = r.a_record;
    match copy_to_user(&a, frame.r10) {
        Ok(4) => {}
        _ => return E_FAULT,
    }
    (u64::from(r.rcode) << 16) | u64::from(r.ancount)
}

/// 键盘字符的读取入口。拆成小函数是为了让上面那条 `or_else` 在没开 `ps2-kbd` 时
/// 也能编译（此时它恒返回 None，等价于原行为），而调用点不必铺 `cfg!`。
#[cfg(not(feature = "ps2-kbd"))]
fn kbd_char() -> Option<u8> {
    None
}

#[cfg(feature = "ps2-kbd")]
fn kbd_char() -> Option<u8> {
    crate::kbd::read_char()
}

/// 当前活动会话（S6p）。控制台的**输入**只给活动会话；画面也只画活动会话。
/// 放在这里而不是 fbcon：它是控制台策略 —— 句柄里带的就是会话号。
static ACTIVE_SESSION: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);

pub fn active_session() -> u8 {
    ACTIVE_SESSION.load(core::sync::atomic::Ordering::Acquire)
}

/// 切会话。越界一律落回 0 号（这是用户点出来的一个坐标，不能 panic）。
pub fn set_active_session(sid: u8) {
    let n = crate::serial::SESSIONS as u8;
    ACTIVE_SESSION.store(if sid < n { sid } else { 0 }, core::sync::atomic::Ordering::Release);
}

#[cfg(feature = "handles")]
fn sys_console_io(frame: &crate::arch::x86_64::trap::TrapFrame, write: bool) -> u64 {
    use crate::capability::handle::{self, Handle, RIGHT_READ, RIGHT_WRITE};
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let need = if write { RIGHT_WRITE } else { RIGHT_READ };
    let sid = match handle::resolve(Handle(frame.rdi), owner, need) {
        Ok((crate::capability::handle::ObjRef::Console(sid), _)) => sid,
        Ok(_) => return E_DENIED,
        Err(e) => return handle_err(e),
    };
    console_io_sid(sid, frame.rsi, frame.rdx as usize, write)
}

/// Console 的实际 IO：`sid` + 用户缓冲指针 + 长度（ADR-188 决策 2）。
///
/// **从 `sys_console_io` 抽出来**：fd 版要复用这段，而 `TrapFrame` 不是 `Copy`，
/// 没法「换个 rdi 再调一遍」。抽成独立函数是唯一干净的做法。
#[cfg(feature = "handles")]
pub(crate) fn console_io_sid(sid: u8, uptr: u64, want: usize, write: bool) -> u64 {
    if want > CONSOLE_MAX {
        return E_TOO_LONG;
    }
    if want == 0 {
        return 0;
    }
    let mut buf = [0u8; CONSOLE_MAX];
    if write {
        match copy_from_user(uptr, &mut buf[..want]) {
            Ok(n) if n == want => crate::serial::write_bytes_sid(sid as usize, &buf[..n]) as u64,
            _ => {
                BAD_PTRS.fetch_add(1, Ordering::Relaxed);
                E_FAULT
            }
        }
    } else {
        // S6p：**只有活动会话能取输入**（键盘环与串口环是全局的，会话靠这里分流）。
        // 非活动会话读到的永远是 0 字节 —— shell 本来就是非阻塞轮询，语义不变。
        if sid != active_session() {
            return 0;
        }
        // VMM 同时串行化各任务的消费，并保证坏目标指针不会取走输入。
        let result = mm::with_vmm_lock(|| {
            validate_range(uptr, want as u64, true)?;
            let mut n = 0;
            while n < want {
                // S6c：控制台输入源从"只有串口"变成"串口或键盘"（裁决记在 ADR-083 决策 5）。
                // **不新增 syscall**：还是同一个 Console 句柄、同一个 21 号、同一套 READ 权限，
                // 先取串口环再取键盘环，谁有数据取谁。
                let Some(b) = crate::serial::read_byte()
                    .or_else(kbd_char)
                else { break };
                buf[n] = b;
                n += 1;
            }
            copy_to_user_locked(&buf[..n], uptr).map(|copied| (n, copied))
        });
        match result {
            Ok((taken, copied)) if copied == taken || copied > 0 => copied as u64,
            _ => {
                BAD_PTRS.fetch_add(1, Ordering::Relaxed);
                E_FAULT
            }
        }
    }
}

#[cfg(feature = "handles")]
/// 同上：分派器不该替每个号背自己的缓冲（`sys_file_read` 的落盘块、`sys_process_start` 的
/// StartupInfo 页、`sys_object_wait` 的等待格……）。整批内联时它的序言峰值实测 10,584 字节，
/// 逐号拆开后降到只剩分派本身。
#[inline(never)]
/// 23 号：从用户缓冲写进文件（ADR-111 决策 1）。
///
/// 与 `sys_file_read` 对称：分块、每块成功才推进；中途用户内存不可读就**不提交游标**
/// （先前那几块已经落盘，这是"覆盖写"语义下唯一诚实的做法——已写的字节不会因为后面的失败回滚）。
#[cfg(any(feature = "fs-rw", feature = "aurorafs-rw", feature = "proc-dev"))]
fn sys_file_write(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let want = frame.rdx as usize;
    if want == 0 {
        return E_INVALID;
    }
    if want > COPY_MAX {
        return E_TOO_LONG;
    }
    file_write_h(crate::capability::handle::Handle(frame.rdi), frame.rsi, want)
}

/// 文件写的核心：句柄 + 用户缓冲 + 长度（ADR-189）。
///
/// 与 [`file_read_h`] 同一条锁序纪律：`begin_write` 取 `RANK_HANDLE(35)`，
/// 返回票之后全程锁外做磁盘 IO。
///
/// **`fs-rw` 门控**：`begin_write`/`write_chunk` 只在开了写方向的档里存在。
/// 没开的档里 `sys_file_write` 也不该被调到（分派表同样门控）。
#[cfg(all(feature = "handles", any(feature = "fs-rw", feature = "aurorafs-rw", feature = "proc-dev")))]
fn file_write_h(h: crate::capability::handle::Handle, uptr: u64, want: usize) -> u64 {
    let Some(owner) = crate::sched::current_identity() else {
        return E_BAD_HANDLE;
    };
    let mut ticket = match crate::capability::handle::begin_write(h, owner) {
        Ok(t) => t,
        Err(e) => return handle_err(e),
    };
    let disk = crate::filesystem::vfs::AhciDisk { port: ticket.port() };
    // 与读同一条：分区区间在翻译之前判（S2b）。
    let part = ticket.partition();
    let mut buf = [0u8; crate::filesystem::vfs::SECTOR_BYTES];
    let mut done = 0usize;
    while done < want {
        let ask = core::cmp::min(buf.len(), want - done);
        match copy_from_user(uptr + done as u64, &mut buf[..ask]) {
            Ok(n) if n == ask => {}
            _ => {
                // 用户缓冲读不回来：票作废，游标一格不动（与读路径同一条纪律）。
                BAD_PTRS.fetch_add(1, Ordering::Relaxed);
                crate::capability::handle::abort(ticket);
                crate::log_info!("abi: file_write 读用户缓冲失败，游标未提交");
                return E_FAULT;
            }
        }
        let wrote = match part {
            None => crate::capability::handle::write_chunk(&mut ticket, &disk, &buf[..ask]),
            Some(p) => crate::capability::handle::write_chunk(
                &mut ticket,
                &crate::filesystem::vfs::PartitionView { inner: &disk, part: p },
                &buf[..ask],
            ),
        };
        match wrote {
            Ok(n) => done += n,
            Err(e) => {
                crate::capability::handle::abort(ticket);
                return handle_err(e);
            }
        }
    }
    match crate::capability::handle::finish(ticket, done) {
        Ok(()) => done as u64,
        Err(e) => handle_err(e),
    }
}
#[cfg(feature = "handles")]
fn sys_file_read(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let want = frame.rdx as usize;
    if want == 0 {
        return E_INVALID;
    }
    if want > COPY_MAX {
        return E_TOO_LONG;
    }
    file_read_h(crate::capability::handle::Handle(frame.rdi), frame.rsi, want)
}

/// 文件读的核心：句柄 + 用户缓冲 + 长度（ADR-189）。
///
/// **从 `sys_file_read` 抽出来**：76 号（`fd_read`）要复用这段，而 `TrapFrame` 不是 `Copy`，
/// 没法「换个 rdi 再调一遍」。
///
/// ## 锁序
///
/// `begin_read` 取 `RANK_HANDLE(35)`，返回票之后**全程在锁外做磁盘 IO**。
/// 这与 `fd_io` 的形状兼容（`fd_io` 自己持 `RANK_NET(36)` 只到「解出对象」为止，
/// 解完就放锁，然后才调这里）。
///
/// **若顺序反过来**（先 begin_read 再取 NET），就是 35 → 36 的反向嵌套 ⇒ L4。
#[cfg(feature = "handles")]
fn file_read_h(h: crate::capability::handle::Handle, uptr: u64, want: usize) -> u64 {
    let Some(owner) = crate::sched::current_identity() else {
        return E_BAD_HANDLE;
    };
    let mut ticket = match crate::capability::handle::begin_read(h, owner) {
        Ok(t) => t,
        Err(e) => return handle_err(e),
    };
    let disk = crate::filesystem::vfs::AhciDisk { port: ticket.port() };
    // 分区是对象身份的一部分（S2b）：句柄说它在哪个区间，syscall 这条路径也必须按它翻地址。
    let part = ticket.partition();
    let mut chunk = [0u8; crate::filesystem::vfs::SECTOR_BYTES];
    let mut done = 0usize;
    while done < want {
        let ask = core::cmp::min(chunk.len(), want - done);
        let got = match part {
            None => ticket.read_chunk(&disk, &mut chunk[..ask]),
            Some(p) => ticket
                .read_chunk(&crate::filesystem::vfs::PartitionView { inner: &disk, part: p }, &mut chunk[..ask]),
        };
        match got {
            Ok(0) => break, // EOF
            Ok(n) => match copy_to_user(&chunk[..n], uptr + done as u64) {
                Ok(m) if m == n => done += n,
                _ => {
                    // 中途写用户内存失败：**不提交游标**（重试会重新交付这几字节）。
                    BAD_PTRS.fetch_add(1, Ordering::Relaxed);
                    crate::capability::handle::abort(ticket);
                    crate::log_info!(
                    "abi: file_read 写用户缓冲失败，游标未提交（目标 va={:#x} 长度={} done={}）",
                    uptr + done as u64, n, done
                );
                    return E_FAULT;
                }
            },
            Err(e) => {
                // 盘读失败：票作废，游标一格不动
                crate::capability::handle::abort(ticket);
                return handle_err(e);
            }
        }
    }
    match crate::capability::handle::finish(ticket, done) {
        Ok(()) => done as u64,
        Err(e) => handle_err(e),
    }
}
#[cfg(feature = "fs-open")]
fn node_err_ret(e: crate::filesystem::vfs_ro::NodeError) -> u64 {
    use crate::filesystem::vfs_ro::NodeError;
    match e {
        NodeError::NotMounted => E_IO,
        NodeError::NoInode => E_EXHAUSTED,
        NodeError::Vfs(e) => vfs_err_ret(e),
    }
}

#[cfg(feature = "fs-open")]
fn vfs_err_ret(e: crate::filesystem::vfs_ro::VfsError) -> u64 {
    use crate::filesystem::fat32::FsError;
    use crate::filesystem::vfs_ro::VfsError as V;
    match e {
        V::BadFlags => E_NOT_SUPPORTED,
        V::BadPath | V::NotAbsolute | V::BadOffset => E_INVALID,
        V::TooLong => E_TOO_LONG,
        V::NotFound => E_NOT_FOUND,
        V::NotDir => E_NOT_DIR,
        V::IsDir => E_IS_DIR,
        V::DirTooLong => E_IO,
        V::Fs(FsError::NoEntry) => E_NOT_FOUND,
        // ADR-177 文件族：卷满与「名字不合 8.3」「已存在」「目录满」各有自己的处置方向，
        // 但今天没有对应的错误码（ADR-177 决策 4：不预先编号）。
        // 卷满报 -6（名额耗尽，让调用方去删东西）；其余三个报 -1（参数/状态错）。
        V::Fs(FsError::NoFreeCluster) => E_EXHAUSTED,
        V::Fs(_) => E_IO,
        V::BadName | V::AlreadyExists => E_INVALID,
        V::DirFull => E_EXHAUSTED,
        V::Busy => E_DENIED,
        V::Aurora => E_IO,
    }
}

#[cfg(feature = "handles")]
/// `ProcEnumV1` 的定长（ADR-132）。字段按小端写死，用户侧 `runtime` 独立声明同一组偏移。
const PROC_ENUM_LEN: usize = 32;
/// `ProcStatV1` 的定长。
const PROC_STAT_LEN: usize = 32;
/// 记录魔数（"AUP1" / "AUS1"）：用户侧先核它，再按版本解析。
const PROC_ENUM_MAGIC: u32 = 0x3150_5541;
const PROC_STAT_MAGIC: u32 = 0x3153_5541;

/// 把一个 u32 写到记录的 `off` 处（小端）。缓冲长度由调用方保证（常量 32）。
#[cfg(feature = "handles")]
fn put_u32(rec: &mut [u8], off: usize, v: u32) {
    if let Some(s) = rec.get_mut(off..off + 4) {
        s.copy_from_slice(&v.to_le_bytes());
    }
}

/// 一张枚举记录（32 字节）：见 ADR-132 §2.2 的布局。
#[cfg(feature = "handles")]
fn proc_enum_record(info: &crate::proc::ProcInfo, pages: u32) -> [u8; PROC_ENUM_LEN] {
    let mut r = [0u8; PROC_ENUM_LEN];
    put_u32(&mut r, 0, PROC_ENUM_MAGIC);
    r[4] = 1; // version
    r[5] = 1; // kind：枚举条目
    put_u32(&mut r, 6, PROC_ENUM_LEN as u32); // 本记录字节数（自描述，便于将来加字段）
    put_u32(&mut r, 8, u32::from(info.pid));
    put_u32(&mut r, 12, info.gen);
    put_u32(&mut r, 16, u32::from(info.threads));
    put_u32(&mut r, 20, u32::from(info.terminated)); // state：0=活，1=已终止
    put_u32(&mut r, 24, pages);
    put_u32(&mut r, 28, u32::from(info.job));
    r
}

/// 一张统计记录（32 字节）：比枚举多一个退出码。
#[cfg(feature = "handles")]
fn proc_stat_record(info: &crate::proc::ProcInfo, pages: u32) -> [u8; PROC_STAT_LEN] {
    let mut r = [0u8; PROC_STAT_LEN];
    put_u32(&mut r, 0, PROC_STAT_MAGIC);
    r[4] = 1;
    r[5] = 2; // kind：统计
    put_u32(&mut r, 6, PROC_STAT_LEN as u32);
    put_u32(&mut r, 8, u32::from(info.pid));
    put_u32(&mut r, 12, info.gen);
    put_u32(&mut r, 16, u32::from(info.threads));
    put_u32(&mut r, 20, u32::from(info.terminated));
    put_u32(&mut r, 24, info.exit_code);
    put_u32(&mut r, 28, pages);
    r
}

/// 27：枚举。见 [`SYS_PROC_ENUM`] 的形状说明。
#[cfg(feature = "handles")]
fn sys_proc_enum(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let len = frame.r10 as usize;
    if len < PROC_ENUM_LEN || len > COPY_MAX {
        return E_TOO_LONG;
    }
    let cap = len / PROC_ENUM_LEN;
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let (job, jgen) = match crate::capability::handle::resolve(crate::capability::handle::Handle(frame.rdi), owner, crate::capability::handle::RIGHT_READ) {
        Ok((crate::capability::handle::ObjRef::Job { slot, gen }, _)) => (slot, gen),
        Ok(_) => return E_DENIED,   // 类型不符按 -4：别把"拿错句柄"读成"没有进程"
        Err(e) => return handle_err(e),
    };
    if !crate::proc::job_live(job, jgen) {
        return E_BAD_HANDLE;
    }
    let mut cursor = frame.rsi as usize;
    let slots = crate::proc::proc_slots();
    let mut n = 0usize;
    while n < cap && cursor < slots {
        let idx = cursor;
        cursor += 1;
        let Some(info) = crate::proc::proc_info(idx) else { continue };
        if info.job != job {
            continue;
        }
        // 页数在锁外查（`aspace_mapped_pages` 自己要取 VMM）。
        let pages = crate::mm::aspace_mapped_pages(info.aspace).unwrap_or(0);
        let rec = proc_enum_record(&info, pages);
        let at = frame.rdx + (n * PROC_ENUM_LEN) as u64;
        match copy_to_user(&rec, at) {
            Ok(k) if k == PROC_ENUM_LEN => n += 1,
            _ => {
                BAD_PTRS.fetch_add(1, Ordering::Relaxed);
                return E_FAULT;
            }
        }
    }
    let next = if cursor >= slots { 0u64 } else { cursor as u64 };
    (next << 32) | n as u64
}

/// 28：单进程统计。见 [`SYS_PROC_STAT`]。
#[cfg(feature = "handles")]
fn sys_proc_stat(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let len = frame.rdx as usize;
    if len < PROC_STAT_LEN || len > COPY_MAX {
        return E_TOO_LONG;
    }
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let (pid, pgen) = match crate::capability::handle::resolve(crate::capability::handle::Handle(frame.rdi), owner, crate::capability::handle::RIGHT_READ) {
        Ok((crate::capability::handle::ObjRef::Proc { slot, gen }, _)) => (slot, gen),
        Ok(_) => return E_DENIED,
        Err(e) => return handle_err(e),
    };
    if !crate::proc::proc_live(pid, pgen) {
        return E_BAD_HANDLE;
    }
    let Some(info) = crate::proc::proc_info(usize::from(pid)) else { return E_BAD_HANDLE };
    let pages = crate::mm::aspace_mapped_pages(info.aspace).unwrap_or(0);
    let rec = proc_stat_record(&info, pages);
    match copy_to_user(&rec, frame.rsi) {
        Ok(k) if k == PROC_STAT_LEN => 0,
        _ => {
            BAD_PTRS.fetch_add(1, Ordering::Relaxed);
            E_FAULT
        }
    }
}


/// ADR-892：挂载操作错误 → ABI 码。
#[cfg(feature = "mount")]
fn mount_err(e: crate::filesystem::fs_open::MountError) -> u64 {
    use crate::filesystem::fs_open::MountError;
    match e {
        MountError::BadArgument => E_NOT_SUPPORTED,
        MountError::NotFound => E_NOT_FOUND,
        MountError::Exists => E_EXISTS,
        MountError::Exhausted => E_EXHAUSTED,
        MountError::Busy => E_AGAIN,
        MountError::Io => E_IO,
        MountError::NotDir => E_NOT_DIR,
    }
}

/// ADR-892：验挂载权（r8 句柄须带 RIGHT_MOUNT 的 Mount 对象）。
#[cfg(feature = "mount")]
fn check_mount_authority(h: u64, owner: (usize, u32)) -> u64 {
    match crate::capability::handle::resolve(crate::capability::handle::Handle(h), owner, crate::capability::handle::RIGHT_MOUNT) {
        Ok((crate::capability::handle::ObjRef::Mount { .. }, _)) => 0,
        Ok(_) => E_DENIED,
        Err(e) => handle_err(e),
    }
}

/// 110 mount：rdi=source ptr, rsi=source len, rdx=target ptr, r10=target len,
/// r8=挂载能力句柄, r9=flags(bit0 RDONLY) | fstype tag<<8（1=fat32, 2=aurorafs）。
#[cfg(feature = "mount")]
#[inline(never)]
fn sys_mount(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let auth = check_mount_authority(frame.r8, owner);
    if auth != 0 {
        return auth;
    }
    let slen = frame.rsi as usize;
    let tlen = frame.r10 as usize;
    if slen == 0 || slen > 91 || tlen < 2 || tlen > 32 {
        return E_INVALID;
    }
    let mut src = [0u8; 91];
    let mut tgt = [0u8; 32];
    match copy_from_user(frame.rdi, &mut src[..slen]) {
        Ok(n) if n == slen => {}
        _ => { BAD_PTRS.fetch_add(1, Ordering::Relaxed); return E_FAULT; }
    }
    match copy_from_user(frame.rdx, &mut tgt[..tlen]) {
        Ok(n) if n == tlen => {}
        _ => { BAD_PTRS.fetch_add(1, Ordering::Relaxed); return E_FAULT; }
    }
    let Ok(target) = core::str::from_utf8(&tgt[..tlen]) else { return E_INVALID };
    let fstype = match frame.r9 >> 8 {
        1 => "fat32",
        2 => "aurorafs",
        _ => return E_NOT_SUPPORTED,
    };
    let flags = frame.r9 & 0xff;
    match crate::filesystem::fs_open::mount_volume(&src[..slen], target, fstype, flags) {
        Ok(()) => 0,
        Err(e) => mount_err(e),
    }
}

/// 111 umount2：rdi=target ptr, rsi=len, rdx=flags(=0), r8=挂载能力句柄。
#[cfg(feature = "mount")]
#[inline(never)]
fn sys_umount2(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let auth = check_mount_authority(frame.r8, owner);
    if auth != 0 {
        return auth;
    }
    if frame.rdx != 0 {
        return E_NOT_SUPPORTED;
    }
    let tlen = frame.rsi as usize;
    if tlen < 2 || tlen > 32 {
        return E_INVALID;
    }
    let mut tgt = [0u8; 32];
    match copy_from_user(frame.rdi, &mut tgt[..tlen]) {
        Ok(n) if n == tlen => {}
        _ => { BAD_PTRS.fetch_add(1, Ordering::Relaxed); return E_FAULT; }
    }
    let Ok(target) = core::str::from_utf8(&tgt[..tlen]) else { return E_INVALID };
    match crate::filesystem::fs_open::umount_volume(target) {
        Ok(()) => 0,
        Err(e) => mount_err(e),
    }
}

/// 112 switch_root：rdi=new_root ptr, rsi=len, rdx=put_old ptr, r10=len, r8=挂载能力句柄。
/// 不自动 exec；调用方自行经 16 号从新根重 exec。
#[cfg(feature = "mount")]
#[inline(never)]
fn sys_switch_root(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(owner) = crate::sched::current_identity() else { return E_BAD_HANDLE };
    let auth = check_mount_authority(frame.r8, owner);
    if auth != 0 {
        return auth;
    }
    let nlen = frame.rsi as usize;
    let olen = frame.r10 as usize;
    if nlen < 2 || nlen > 32 || olen < 2 || olen > 32 {
        return E_INVALID;
    }
    let mut nr = [0u8; 32];
    let mut po = [0u8; 32];
    match copy_from_user(frame.rdi, &mut nr[..nlen]) {
        Ok(n) if n == nlen => {}
        _ => { BAD_PTRS.fetch_add(1, Ordering::Relaxed); return E_FAULT; }
    }
    match copy_from_user(frame.rdx, &mut po[..olen]) {
        Ok(n) if n == olen => {}
        _ => { BAD_PTRS.fetch_add(1, Ordering::Relaxed); return E_FAULT; }
    }
    let Ok(new_root) = core::str::from_utf8(&nr[..nlen]) else { return E_INVALID };
    let Ok(put_old) = core::str::from_utf8(&po[..olen]) else { return E_INVALID };
    match crate::filesystem::fs_open::switch_root_volume(new_root, put_old) {
        Ok(()) => 0,
        Err(e) => mount_err(e),
    }
}

/// 120 arch_prctl（ADR-893 S2.5b）：SET_FS=0x1002 / GET_FS=0x1003（Linux 同值）。
/// SET_FS 校验用户低半区；FS 每任务保存恢复见 sched::preempt_point。
#[cfg(feature = "dynlink")]
#[inline(never)]
fn sys_arch_prctl(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    const ARCH_SET_FS: u64 = 0x1002;
    const ARCH_GET_FS: u64 = 0x1003;
    match frame.rdi {
        ARCH_SET_FS => {
            let addr = frame.rsi;
            if addr >= crate::sched::elf::USER_VA_TOP {
                return E_INVALID;
            }
            crate::arch::x86_64::cpu::wrmsr(crate::arch::x86_64::cpu::MSR_FS_BASE, addr);
            0
        }
        ARCH_GET_FS => {
            let v = crate::arch::x86_64::cpu::rdmsr(crate::arch::x86_64::cpu::MSR_FS_BASE);
            match copy_to_user(&v.to_le_bytes(), frame.rsi) {
                Ok(k) if k == 8 => 0,
                _ => {
                    BAD_PTRS.fetch_add(1, Ordering::Relaxed);
                    E_FAULT
                }
            }
        }
        _ => E_NOT_SUPPORTED,
    }
}

#[cfg(feature = "fs-open")]
/// 分派器把每个分支都内联进自己一帧，序言峰值实测 10,584 字节（rustc 的 >1 页栈探测是
/// `sub 0x1000` 再 `sub 余量` 两段，上一轮只读了一段，所以记成了 4,096）。ring3 打 22 号
/// 这条链后面还要走 `fs_open::open`(1,496) → `Volume::mount`(1,656) → `lookup`(4,520)，
/// 4 页栈（16,384）装不下；这四个号自己没有任何理由替别的号买单，所以拆出来。
#[inline(never)]
fn sys_file_open(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let len = frame.rsi as usize;
    if len == 0 {
        return E_INVALID;
    }
    if len > crate::filesystem::vfs_ro::PATH_MAX {
        return E_TOO_LONG;
    }
    let mut buf = [0u8; crate::filesystem::vfs_ro::PATH_MAX];
    match copy_from_user(frame.rdi, &mut buf[..len]) {
        Ok(n) if n == len => {}
        Ok(n) => {
            BAD_PTRS.fetch_add(1, Ordering::Relaxed);
            crate::log_info!("abi: file_open 路径只搬成 {}/{} 字节", n, len);
            return E_FAULT;
        }
        Err(e) => {
            BAD_PTRS.fetch_add(1, Ordering::Relaxed);
            return ptr_err_to_ret(e);
        }
    }
    let mut resolved = [0u8; crate::filesystem::vfs_ro::PATH_MAX];
    let path_bytes: &[u8] = if buf[0] == b'/' {
        &buf[..len]
    } else {
        // ADR-903：SYS_FILE_OPEN 的相对路径相对当前进程 cwd；归一化后绝对路径。
        let mut cwd = [0u8; crate::proc::CWD_MAX];
        let clen = crate::proc::current_cwd(&mut cwd);
        let n = match crate::filesystem::root_arg::join_at_path(
            Some(&cwd[..clen]), &buf[..len], &mut resolved,
        ) {
            Ok(n) => n,
            Err(crate::filesystem::root_arg::AtJoinError::TooLong) => return E_TOO_LONG,
            Err(_) => return E_INVALID,
        };
        &resolved[..n]
    };
    open_vfs_path_bytes(path_bytes, frame.rdx)
}


#[cfg(feature = "fs-open")]
fn open_vfs_path_bytes(raw: &[u8], flags: u64) -> u64 {
    let Some(owner) = crate::sched::current_identity() else {
        return E_BAD_HANDLE;
    };
    let Ok(path) = core::str::from_utf8(raw) else {
        return E_INVALID;
    };
    // 落哪个根由**路径**决定（挂载表，ADR-114）；flags 只表达写意图并对挂载可写性做闸。
    let opened = {
        #[cfg(all(feature = "handles", feature = "fs-open", feature = "fs-rw"))]
        let _fsw = match crate::filesystem::fsw_lock::lock() {
            Some(g) => g,
            None => return E_EXHAUSTED,
        };
        crate::filesystem::fs_open::open_node_product(path, flags)
    };
    let opened = match opened {
        Ok(o) => o,
        Err(e) => return node_err_ret(e),
    };
    use crate::filesystem::fs_open::OpenedNode;
    let rights = if flags == crate::filesystem::fs_open::OPEN_WRITE {
        crate::capability::handle::RIGHT_READ | crate::capability::handle::RIGHT_WRITE
    } else {
        crate::capability::handle::RIGHT_READ
    };
    let (node, granted) = match opened {
        OpenedNode::File { port, part, cursor, stat, node, .. } => (
            Some(node),
            crate::capability::handle::grant_vfs_file_node(owner, port, part, cursor, stat, rights, node),
        ),
        OpenedNode::Dir { port, part, state, stat, node, .. } => (
            Some(node),
            crate::capability::handle::grant_vfs_dir_node(owner, port, part, stat, state, rights, node),
        ),
        #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
        OpenedNode::AuroraFile { port, part, cursor, stat, .. } => (
            None,
            crate::capability::handle::grant_aurora_file(owner, port, part, cursor, stat, rights),
        ),
        #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
        OpenedNode::AuroraDir { port, part, state, stat, .. } => (
            None,
            crate::capability::handle::grant_aurora_dir(owner, port, part, stat, state, rights),
        ),
        // ADR-890：合成节点在这里解析（storage 不引用内容层）；lookup 失败回 E_NOT_FOUND，
        // 写政策（目录写/只读节点写）由 grant_synth 判。
        #[cfg(feature = "proc-dev")]
        OpenedNode::Synth { ns, sub, len } => {
            let Ok(s) = core::str::from_utf8(&sub[..len as usize]) else { return E_INVALID };
            let Some(node) = crate::proc_dev::lookup(ns, s) else { return E_NOT_FOUND };
            (None, crate::capability::handle::grant_synth(owner, node, rights))
        }
    };
    match granted {
        Ok(h) => {
            // ADR-892：开计数校验（动态项须仍 Active 且 gen 相符；失败关句柄回 -16）。
            #[cfg(feature = "mount")]
            {
                let vol = match opened {
                    OpenedNode::File { port, part, mgen, .. } => Some((port, part, mgen)),
                    OpenedNode::Dir { port, part, mgen, .. } => Some((port, part, mgen)),
                    #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
                    OpenedNode::AuroraFile { port, part, mgen, .. } => Some((port, part, mgen)),
                    #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
                    OpenedNode::AuroraDir { port, part, mgen, .. } => Some((port, part, mgen)),
                    #[cfg(feature = "proc-dev")]
                    OpenedNode::Synth { .. } => None,
                };
                if let Some((p, pt, mg)) = vol {
                    if crate::filesystem::fs_open::mount_open_inc(p, pt, mg).is_err() {
                        let _ = crate::capability::handle::close(h, owner);
                        return E_AGAIN;
                    }
                }
            }
            h.0
        }
        Err(e) => {
            if let Some(node) = node {
                if !crate::filesystem::vfs_ro::close_node(&node) {
                    crate::log_fatal!("file_open: grant 失败后 close_node 失败 vol={:#x} cluster={}", node.vol, node.cluster);
                }
            }
            handle_err(e)
        }
    }
}

#[cfg(feature = "fs-open")]
/// 分派器把每个分支都内联进自己一帧，序言峰值实测 10,584 字节（rustc 的 >1 页栈探测是
/// `sub 0x1000` 再 `sub 余量` 两段，上一轮只读了一段，所以记成了 4,096）。ring3 打 22 号
/// 这条链后面还要走 `fs_open::open`(1,496) → `Volume::mount`(1,656) → `lookup`(4,520)，
/// 4 页栈（16,384）装不下；这四个号自己没有任何理由替别的号买单，所以拆出来。
#[inline(never)]
fn sys_file_seek(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let Some(owner) = crate::sched::current_identity() else {
        return E_BAD_HANDLE;
    };
    let h = crate::capability::handle::Handle(frame.rdi);
    let stat = match crate::capability::handle::stat(h, owner) {
        Ok(s) => s,
        Err(e) => return handle_err(e),
    };
    if !stat.is_file() {
        return E_NOT_SUPPORTED;
    }
    let ticket = match crate::capability::handle::begin_read(h, owner) {
        Ok(t) => t,
        Err(e) => return handle_err(e),
    };
    let pos = ticket.position() as i64;
    // StatV1 的 size 是文件视图的权威大小；未落盘 Aurora 写缓存句柄的 cursor.size 仍为 0，
    // 若用 ticket.size() 会把对 pending 归档的 lseek（tar 对齐下一块）误拒成 EINVAL。
    let stat_record = stat.record();
    let size = u32::from_le_bytes([
        stat_record[8], stat_record[9], stat_record[10], stat_record[11],
    ]) as i64;
    crate::capability::handle::abort(ticket);
    let offset = frame.rsi as i64;
    let base = match frame.rdx {
        0 => 0,
        1 => pos,
        2 => size,
        _ => return E_INVALID,
    };
    let Some(newpos) = base.checked_add(offset) else { return E_INVALID };
    if newpos < 0 || newpos > size {
        return E_INVALID;
    }
    match crate::capability::handle::seek(h, owner, newpos as u32) {
        Ok(n) => n as u64,
        Err(e) => handle_err(e),
    }
}

#[cfg(feature = "fs-open")]
/// 分派器把每个分支都内联进自己一帧，序言峰值实测 10,584 字节（rustc 的 >1 页栈探测是
/// `sub 0x1000` 再 `sub 余量` 两段，上一轮只读了一段，所以记成了 4,096）。ring3 打 22 号
/// 这条链后面还要走 `fs_open::open`(1,496) → `Volume::mount`(1,656) → `lookup`(4,520)，
/// 4 页栈（16,384）装不下；这四个号自己没有任何理由替别的号买单，所以拆出来。
#[inline(never)]
fn sys_file_stat(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let len = frame.rdx as usize;
    if len < crate::filesystem::fs_open::STAT_RECORD_LEN as usize {
        return E_TOO_LONG;
    }
    if len > COPY_MAX {
        return E_TOO_LONG;
    }
    let Some(owner) = crate::sched::current_identity() else {
        return E_BAD_HANDLE;
    };
    let stat = match crate::capability::handle::stat(crate::capability::handle::Handle(frame.rdi), owner) {
        Ok(s) => s,
        Err(e) => return handle_err(e),
    };
    let record = stat.record();
    match copy_to_user(&record, frame.rsi) {
        Ok(n) if n == record.len() => 0,
        _ => {
            BAD_PTRS.fetch_add(1, Ordering::Relaxed);
            E_FAULT
        }
    }
}

#[cfg(feature = "fs-open")]
/// 分派器把每个分支都内联进自己一帧，序言峰值实测 10,584 字节（rustc 的 >1 页栈探测是
/// `sub 0x1000` 再 `sub 余量` 两段，上一轮只读了一段，所以记成了 4,096）。ring3 打 22 号
/// 这条链后面还要走 `fs_open::open`(1,496) → `Volume::mount`(1,656) → `lookup`(4,520)，
/// 4 页栈（16,384）装不下；这四个号自己没有任何理由替别的号买单，所以拆出来。
#[inline(never)]
fn sys_dir_read(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let len = frame.rdx as usize;
    if len == 0 {
        return 0;
    }
    if len > COPY_MAX || len % crate::filesystem::fs_open::DIRENT_RECORD_LEN as usize != 0 {
        return E_TOO_LONG;
    }
    let Some(owner) = crate::sched::current_identity() else {
        return E_BAD_HANDLE;
    };
    let limit = len / crate::filesystem::fs_open::DIRENT_RECORD_LEN as usize;
    let mut ticket = match crate::capability::handle::begin_dir_read(crate::capability::handle::Handle(frame.rdi), owner) {
        Ok(t) => t,
        Err(e) => return handle_err(e),
    };
    let mut count = 0usize;
    while count < limit {
        let entry = match crate::capability::handle::next_dir_entry(&mut ticket) {
            Ok(Some(e)) => e,
            Ok(None) => break,
            Err(e) => return handle_err(e),
        };
        let record = entry.record();
        let va = frame.rsi + (count * record.len()) as u64;
        match copy_to_user(&record, va) {
            Ok(n) if n == record.len() => count += 1,
            _ => {
                BAD_PTRS.fetch_add(1, Ordering::Relaxed);
                crate::log_info!("abi: readdir 写用户缓冲失败，游标未提交");
                return E_FAULT;
            }
        }
    }
    match crate::capability::handle::commit_dir_read(ticket) {
        Ok(()) => count as u64,
        Err(e) => handle_err(e),
    }
}

/// 容器镜像里 `.slots` 的布局（§10.7）。这一份与 `user/hello/src/main.rs` 里那一份是
/// **两次独立声明**：程序侧用 `offset_of!` 在编译期核对字段顺序，内核侧靠装载之后
/// 读回来的魔数核对。两边都写死同一组数字不是重复——那正是这条 ABI 的两个取证点，
/// 少一个就变成"只有写字节的人自己说它对"。
///
/// 上一版的教训是具体的：把三个 peek 格子插在 `flag` 前面，内核写的 48 落在了
/// `peek_ok` 上、真的 `flag` 停在 72 没人写，表现是"一个实验都没跑"，
/// 读起来像退出路径坏了。字段顺序 = ABI，它必须由两台仪器分别量。
pub const ABI_SLOT_MAGIC: u64 = 0;
pub const ABI_SLOT_PING: u64 = 8;
pub const ABI_SLOT_ADD: u64 = 16;
pub const ABI_SLOT_UNKNOWN: u64 = 24;
pub const ABI_SLOT_RODATA: u64 = 32;
pub const ABI_SLOT_LOOPS: u64 = 40;
/// **输入**格：内核在装载之后写进来，决定这个任务跑完调用序列之后怎么走。
pub const ABI_SLOT_FLAG: u64 = 48;
pub const ABI_SLOT_PEEK_OK: u64 = 56;
pub const ABI_SLOT_PEEK_KERNEL: u64 = 64;
pub const ABI_SLOT_PEEK_UNMAPPED: u64 = 72;
/// 内核在装载之后把**可写段自己的页基址**写进来。程序要算一段跨页缓冲区的地址，
/// 而 `relocation-model=static` 下"取某个静态量的地址"会退化成 32 位绝对重定位
/// （镜像基址在 4 GiB 之上，`R_X86_64_32S` 直接装不下——M4-2 踩过一次）。
/// 由内核把地址递进来，程序只做加法：这既绕开重定位，也更接近真实 ABI
/// （参数由调用方给，不由被调用方猜）。
pub const ABI_SLOT_SELF_VA: u64 = 80;
/// `SYS_POKE_BUF` 的核对结果：`1` = 每个字节都对，其余 = 第一个不对的字节序号 + 1。
pub const ABI_SLOT_BUF_OK: u64 = 88;
/// `SYS_PEEK_BUF` 的返回值（内核算出的校验和），程序原样存回来。
pub const ABI_SLOT_BUF_SUM: u64 = 96;
/// 缓冲区实验里内核报回的字节数（`SYS_POKE_BUF` 那一次）。
pub const ABI_SLOT_BUF_N: u64 = 104;
/// 故意要一个超限长度时内核回的错误码（`AbiError::TooLong` = `-3`）。
/// 这一格存在的理由是"每个号都要有人走过"：没有它，`-3` 就只是一个写在表里的数。
pub const ABI_SLOT_BUF_ERR: u64 = 112;
/// `sys_abi_info()` 的字、以及快路径回来后**程序自己读回的 CS/SS** 与第一次快调用的返回值。
pub const ABI_SLOT_ABI_WORD: u64 = 120;
pub const ABI_SLOT_FAST_CS: u64 = 128;
pub const ABI_SLOT_FAST_SS: u64 = 136;
pub const ABI_SLOT_FAST_PING: u64 = 144;
/// P7：装载器授予容器的文件句柄（指向容器自己的镜像），以及 ring3 那六格的读数。
/// 偏移与程序侧 `OFF_H*` 是**两次独立声明**（同 `.slots` 的既有纪律）。
pub const ABI_SLOT_HANDLE: u64 = 152;
pub const ABI_SLOT_H_MAGIC: u64 = 160;
pub const ABI_SLOT_H_DONE: u64 = 168;
/// `flag` 的位（与程序侧 `FLAG_*` 同一套编号）
pub const FLAG_EXIT: u64 = 1;
pub const FLAG_GUARD_STORE: u64 = 2;
pub const FLAG_PEEK: u64 = 4;
/// 跨页缓冲区实验：内核写一段模式进来、程序核对；程序再写另一段模式、让内核读走算校验和。
pub const FLAG_BUF: u64 = 8;
/// 快路径那一档（`sys_abi_info` + 八次 `syscall`）。
pub const FLAG_FASTPATH: u64 = 16;
/// P7：ring3 句柄实验（读自己镜像 / dup 收窄 / 越权 / close / 旧句柄）。
pub const FLAG_HANDLE: u64 = 32;
/// 跨页实验用的缓冲区：从可写段第一页的 `0xF00` 开始、长 `0x200` 字节 ⇒ **最后 0x100 字节在第 2 页**。
pub const BUF_OFF: u64 = 0xF00;
pub const BUF_LEN: usize = 0x200;

/// 用户页的布局（一个 blob + 三个结果槽 + 一条用户栈）
const CODE_OFF: u64 = 0;
pub const SLOT_PING: u64 = 0x00;
pub const SLOT_ADD: u64 = 0x08;
pub const SLOT_UNKNOWN: u64 = 0x10;
/// `jmp .`（机器码 EB FE）在代码页里的偏移：手写镜像打完三次调用之后就停在这儿等换出。
/// **它不是 kill 的落脚处**——那是 `TRAMPOLINE_VA` 的职责（见那里的注释：让被杀的容器任务
/// 跳进"只有测试脚手架才会建的页"，是一条看不见也保不住的依赖）。
const PARK_OFF: u64 = 64;
/// RFLAGS.IF（bit9）。`park_current` 要按本 CPU 的窗口把它写进返回用户态的那张帧。
const RFLAGS_IF: u64 = 1 << 9;

// ---------------------------------------------------------------- ADR-098：每会话 VA 表
//
// **为什么要这张表**：`si_va` / 各段 / 栈都是 `mm::reserve_va_at` 或者
// `alloc_user_va_range` 从**全局** VA 保留表里拿的；会话被关掉时没人逐条放手（BACKLOG §268），
// 于是同一个会话第二次装载在同一个地址上必 -6（实测 `si_va=0xfffffffffffffffa`）。
// 这张表就是"这个会话占了哪些保留"的唯一记录，关会话时按它逐条 `release_va`。
//
// 定长 + 原子量 ⇒ 零新锁、零新 unsafe（与镜像环同一条选型理由）。
pub const SESSION_VA_CAP: usize = 8;
/// 没有会话在装载（ktests 的装载走这条）。
const NO_SESSION: u8 = 0xFF;
static SVA: [[core::sync::atomic::AtomicU64; SESSION_VA_CAP]; crate::serial::SESSIONS] =
    [const { [const { core::sync::atomic::AtomicU64::new(0) }; SESSION_VA_CAP] };
        crate::serial::SESSIONS];
static SVA_N: [core::sync::atomic::AtomicUsize; crate::serial::SESSIONS] =
    [const { core::sync::atomic::AtomicUsize::new(0) }; crate::serial::SESSIONS];
/// 当前正在给哪个会话装载。**只有 `stage_init_user` 会起这个作用域**。
static LOADING_SID: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(NO_SESSION);

fn sid_ok(sid: u8) -> Option<usize> {
    if (sid as usize) < crate::serial::SESSIONS {
        Some(sid as usize)
    } else {
        None
    }
}

/// 记一页保留区。返回 `false` = 表满，**调用方必须把这条打出来**（不静默丢）。
pub fn session_note_va(sid: u8, base: u64) -> bool {
    let Some(k) = sid_ok(sid) else { return false };
    let n = SVA_N[k].load(core::sync::atomic::Ordering::Relaxed);
    // 重复登记同一个基址不是容量问题：按"已记"返回真（读数里看不出来重复这件事，
    // 但重复本身就是调用方的错，不该被这里当成表满的假象）。
    for i in 0..n.min(SESSION_VA_CAP) {
        if SVA[k][i].load(core::sync::atomic::Ordering::Relaxed) == base {
            return true;
        }
    }
    if n >= SESSION_VA_CAP {
        return false;
    }
    SVA[k][n].store(base, core::sync::atomic::Ordering::Relaxed);
    SVA_N[k].store(n + 1, core::sync::atomic::Ordering::Release);
    true
}

/// 进入/离开"给会话装载"的作用域（装载器内部按它决定记不记）。
pub fn begin_session_load(sid: u8) {
    LOADING_SID.store(sid, core::sync::atomic::Ordering::Release);
}

pub fn end_session_load() {
    LOADING_SID.store(NO_SESSION, core::sync::atomic::Ordering::Release);
}

/// 装载器内部用：在会话作用域里就记账，否则什么都不做（ktests）。
fn note_va_current(base: u64) -> bool {
    let sid = LOADING_SID.load(core::sync::atomic::Ordering::Acquire);
    if sid == NO_SESSION {
        return true;
    }
    let ok = session_note_va(sid, base);
    if !ok {
        crate::log_warn!(
            "session-va: 会话={} 的表满了（CAP={}），{:#x} 没记上 ⇒ 关会话时这一条不会放手",
            sid, SESSION_VA_CAP, base
        );
    }
    ok
}

/// 这个会话记了几条、第 i 条是什么（读数用：登了几条/放了几条是这一刀的判据面）。
pub fn session_va_count(sid: u8) -> usize {
    match sid_ok(sid) {
        Some(k) => SVA_N[k].load(core::sync::atomic::Ordering::Acquire),
        None => 0,
    }
}

/// ADR-098：**关会话时把这张表里的保留逐条还回去**。返回 `(放掉, 没放掉)`。
/// `没放掉 > 0` 时调用方**必须**打进串口：没放掉的保留就是下一次同址装载的 -6，
/// 而且它是静默的——第二次 `si_va` 报 -6 时看不出是哪一条没放。
pub fn session_release_va(sid: u8) -> (usize, usize) {
    let Some(k) = sid_ok(sid) else { return (0, 0) };
    // 先取走条数再逐条清：这样"表里已经没有它了"与"还没还"两件事分开，
    // 中途被打断也不会把同一条还两次（`release_va` 对没登记过的基址返回 false）。
    let n = SVA_N[k]
        .swap(0, core::sync::atomic::Ordering::AcqRel)
        .min(SESSION_VA_CAP);
    let mut ok = 0usize;
    let mut bad = 0usize;
    for i in 0..n {
        let base = SVA[k][i].swap(0, core::sync::atomic::Ordering::Relaxed);
        if base != 0 && mm::release_va(base) {
            ok += 1;
        } else {
            bad += 1;
        }
    }
    (ok, bad)
}

pub fn session_va_at(sid: u8, i: usize) -> u64 {
    match sid_ok(sid) {
        Some(k) if i < SESSION_VA_CAP => SVA[k][i].load(core::sync::atomic::Ordering::Relaxed),
        _ => 0,
    }
}

pub struct UserProg {
    pub code_va: u64,
    pub data_va: u64,
    pub stack_va: u64,
    pub stack_top: u64,
    pub entry: u64,
}

/// 脚手架镜像只建一次（ADR-760 第四十一片）。
///
/// 原来这里是 `AtomicU64` 标志 + `ProgCell(UnsafeCell<Option<UserProg>>)`：
/// 一句 `unsafe impl Sync` 加一手 `(*cell.get()).as_ref()`，安全性靠"只在启动期
/// 单核写一次"这句约定。`Once<T>` 说的是同一件事，但"只有一个写者"由 CAS 保证，
/// 而不是由注释保证。
///
/// 不需要像 ahci 的 `Ring` 那样退回"只快照几个 Copy 字段"：`UserProg` 是五个 `u64`，
/// `Send + Sync` 自动成立。
static PROG: crate::once::Once<UserProg> = crate::once::Once::new();

static SYSCALLS_SERVED: AtomicU64 = AtomicU64::new(0);
static UNKNOWN_NR: AtomicU64 = AtomicU64::new(0);
/// ADR-176：**号登记了但没实现**的次数，与 `UNKNOWN_NR` 分开数。
///
/// 为什么必须分开：`UNKNOWN_NR` 是靠 `_ =>` 自增的。一旦给 48–61 加了显式臂，
/// 这些号就再也走不到 `_`，于是 `UNKNOWN_NR` 数不到它们了——而
/// `t_syscall_abi_arms` 断言"53/54 必须未知且 unknown_nr 涨"。两个计数器混用会让
/// 那条断言要么变红、要么被改成一句不再有意义的断言。
///
/// 分开之后语义干净：`UNKNOWN_NR` = **号根本没登记**，`NOSYS_NR` = **号登记了但没实现**。
/// 两者之和才是"内核没服务这个调用"，而分开之后"号表缺了一格"与"实现欠了一刀"
/// 可以被分别数出来（同 ADR-030 决定 2：`no_such`/`stale` 分开计数的那种形状）。
static NOSYS_NR: AtomicU64 = AtomicU64::new(0);
/// ADR-177 切片 2b：内存映射族三个号的调用计数。**分开数**：
/// 合成一个数会让「mmap 成功了但 munmap 一次没调」这种泄漏在读数上看不出来。
static MMAP_CALLS: AtomicU64 = AtomicU64::new(0);
static MMUNMAP_CALLS: AtomicU64 = AtomicU64::new(0);
static MPROTECT_CALLS: AtomicU64 = AtomicU64::new(0);
/// mmap 累计发出去的页数（判据要能与 munmap 的归还对账）。
static MMAP_PAGES: AtomicU64 = AtomicU64::new(0);
/// ADR-894：121 号调用/页数计数（判据与宿主机对账用，64 号同律）。
#[cfg(all(feature = "handles", feature = "mmap-file"))]
static MMAP_FILE_CALLS: AtomicU64 = AtomicU64::new(0);
#[cfg(all(feature = "handles", feature = "mmap-file"))]
static MMAP_FILE_PAGES: AtomicU64 = AtomicU64::new(0);
/// ADR-177 文件族：`create`/`unlink` 的成功次数。**分开数**：合成一个数看不出
/// 「建了 10 个删了 9 个」与「建了 1 个删了 0 个」的区别。
static FS_CREATE_CALLS: AtomicU64 = AtomicU64::new(0);
static FS_UNLINK_CALLS: AtomicU64 = AtomicU64::new(0);
static FS_APPEND_CALLS: AtomicU64 = AtomicU64::new(0);
/// ADR-177 信号族：三个号各自的调用次数；ADR-877 新增 100 号 `sigaltstack`。
static SIGACTION_CALLS: AtomicU64 = AtomicU64::new(0);
static SIGRETURN_CALLS: AtomicU64 = AtomicU64::new(0);
static SIGMASK_CALLS: AtomicU64 = AtomicU64::new(0);
static SIGALTSTACK_CALLS: AtomicU64 = AtomicU64::new(0);
static KILLS: AtomicU64 = AtomicU64::new(0);
static EXITS: AtomicU64 = AtomicU64::new(0);
/// 被指针校验挡下来的次数（判据要能区分"内核拒了"与"内核根本没检查"）
static BAD_PTRS: AtomicU64 = AtomicU64::new(0);

pub fn served() -> u64 {
    SYSCALLS_SERVED.load(Ordering::Relaxed)
}
pub fn unknown_nr() -> u64 {
    UNKNOWN_NR.load(Ordering::Relaxed)
}
/// ADR-176：号登记了但没实现的次数（与 `unknown_nr` 分开数，理由见 `NOSYS_NR`）。
pub fn nosys_nr() -> u64 {
    NOSYS_NR.load(Ordering::Relaxed)
}
/// ADR-177 切片 2b：内存映射族三个号各自的调用次数。
pub fn mmap_calls() -> u64 {
    MMAP_CALLS.load(Ordering::Relaxed)
}
pub fn munmap_calls() -> u64 {
    MMUNMAP_CALLS.load(Ordering::Relaxed)
}
pub fn mprotect_calls() -> u64 {
    MPROTECT_CALLS.load(Ordering::Relaxed)
}
pub fn mmap_pages() -> u64 {
    MMAP_PAGES.load(Ordering::Relaxed)
}
/// ADR-177 文件族：`create`/`unlink` 各自的成功次数。
pub fn fs_create_calls() -> u64 {
    FS_CREATE_CALLS.load(Ordering::Relaxed)
}
pub fn fs_unlink_calls() -> u64 {
    FS_UNLINK_CALLS.load(Ordering::Relaxed)
}
/// 80 号成功调用次数（判据读数）。
pub fn fs_append_calls() -> u64 {
    FS_APPEND_CALLS.load(Ordering::Relaxed)
}
/// ADR-177 信号族：三个号各自的调用次数。
pub fn sigaction_calls() -> u64 {
    SIGACTION_CALLS.load(Ordering::Relaxed)
}
pub fn sigreturn_calls() -> u64 {
    SIGRETURN_CALLS.load(Ordering::Relaxed)
}
pub fn sigmask_calls() -> u64 {
    SIGMASK_CALLS.load(Ordering::Relaxed)
}
/// ADR-877：100 号 `sigaltstack` 的成功调用次数。
pub fn sigaltstack_calls() -> u64 {
    SIGALTSTACK_CALLS.load(Ordering::Relaxed)
}

/// ADR-176：**"号登记了，但这份构建没实现它"的唯一出口**。
///
/// 14 条 `SYS_* => nosys()` 臂共用它，避免 14 份 `fetch_add + E_NOSYS` 的重复
/// （重复的那 14 份里只要有一份忘了自增，那个号就永远不进 `nosys_nr`，
/// 而"14 个号都进过计数器"正是 ktest 要证的）。
///
/// 自增用 `Relaxed`：这个计数器只被读数与断言用，不参与任何同步决策
/// （与 `UNKNOWN_NR` 同一种口径）。
fn nosys() -> u64 {
    NOSYS_NR.fetch_add(1, Ordering::Relaxed);
    E_NOSYS
}
pub fn kills() -> u64 {
    KILLS.load(Ordering::Relaxed)
}

/// 自己结束的任务数（与 `kills` 分开数：**被杀**与**自己退出**是两件事，
/// 混成一个数就看不出"隔离生效"和"生命周期走完"哪个还在欠账）。
pub fn exits() -> u64 {
    EXITS.load(Ordering::Relaxed)
}

/// 被 `validate_user_ptr` 拒绝过几次。
pub fn bad_ptrs() -> u64 {
    BAD_PTRS.load(Ordering::Relaxed)
}

fn reset_counters() {
    SYSCALLS_SERVED.store(0, Ordering::Relaxed);
    UNKNOWN_NR.store(0, Ordering::Relaxed);
    // ADR-176：**必须一起清**。漏掉的后果是计数器跨用例累积，而累积的计数器对
    // "这一格涨了没有"这种断言是假绿——用例会看着它涨而分不清是不是自己涨的。
    NOSYS_NR.store(0, Ordering::Relaxed);
    MMAP_CALLS.store(0, Ordering::Relaxed);
    MMUNMAP_CALLS.store(0, Ordering::Relaxed);
    MPROTECT_CALLS.store(0, Ordering::Relaxed);
    MMAP_PAGES.store(0, Ordering::Relaxed);
    FS_CREATE_CALLS.store(0, Ordering::Relaxed);
    FS_UNLINK_CALLS.store(0, Ordering::Relaxed);
    SIGACTION_CALLS.store(0, Ordering::Relaxed);
    SIGRETURN_CALLS.store(0, Ordering::Relaxed);
    SIGMASK_CALLS.store(0, Ordering::Relaxed);
    SIGALTSTACK_CALLS.store(0, Ordering::Relaxed);
    crate::sched::signal::reset_counters();
    KILLS.store(0, Ordering::Relaxed);
    EXITS.store(0, Ordering::Relaxed);
    BAD_PTRS.store(0, Ordering::Relaxed);
}

/// **内核拥有的用户态落脚页**（vsyscall 那一族的形状）：`USER_RX` 一页，内容只有 `jmp .`，
/// 建好之后永不撤销。kill 的出口必须跳进一个**不属于任何任务**的可执行用户地址，
/// 否则同一个故障每秒重演几千次；它不能由测试脚手架提供，否则"容器被杀往哪儿跳"
/// 取决于 `.ktests` 的链接顺序。论证、现场与判据（`tramp_ok`）：ADR-028、§10.7。
///
/// **W3 P5b（ADR-075 决策 7，使用者裁决）：从用户窗口顶端搬进内核半区共享一份。**
/// 原来它是 `USER_VA_TOP - PAGE`，每个 AS 都得各自映一份，而 VA 保留表是**全局一张**
/// （3a 裁决）⇒ N 个进程要 N 条保留、`TRAMPOLINE_VA` 也不再是常量。
/// 搬进内核半区之后：所有 AS 的高 256 项复制自 AS_KERNEL、下层表本来就共享（ADR-070 决策 2），
/// 一份就够，且不占动态区的保留格。选址在动态分配区的**上界之下一页**
/// （`alloc_va_range` 扫到 `0xffff_ffff_7000_0000` 为止），既不在镜像（`0xffffffff80000000` 起）
/// 也不在 HHDM 里；`reserve_va_at` 占住它之后分配器会跳过。
/// **必须在第一个非内核 AS 创建之前建**（否则就是往冻结后的内核半区铺新映射），
/// 这条下面变成显式拒绝，不靠调用顺序的运气。
pub const TRAMPOLINE_VA: u64 = 0xffff_ffff_6ff0_0000;

static TRAMP: AtomicU64 = AtomicU64::new(0);

/// 已经建好时返回它的 VA，否则现场建一页。**幂等**，失败返回 None（调用方必须拒绝建任务）。
///
/// 只在**进程上下文**调用（`init` / `load` 的开头）：这里要拿 VMM 锁、要发页框，
/// 而 §6.3 那条"中断上下文不许分配"的约束就是针对这种动作。
/// 不做并发保护是有前提的：今天只有 BSP 跑用例，两条入口都在持锁的那一段里；
/// 真正多任务 exec 的时候这一页改由启动序列建（已记 BACKLOG）。
pub fn ensure_trampoline() -> Option<u64> {
    let got = TRAMP.load(Ordering::Acquire);
    if got != 0 {
        return Some(got);
    }
    // 冻结前置（ADR-070 决策 2 / ADR-075 决策 7）：跳板现在住内核半区，
    // 已有非内核 AS 之后再建它就是往冻结后的共享表里铺新映射 ⇒ 明确拒绝，不静默。
    let aspaces = mm::aspace_count();
    if aspaces != 0 {
        crate::log_fatal!(
            "user: trampoline 必须在第一个 AS 之前建（此刻已有 {} 个非内核 AS）", aspaces);
        return None;
    }
    if !mm::reserve_va_at(TRAMPOLINE_VA, 1) {
        crate::log_fatal!("user: trampoline 的 VA 被占了（{:#x}）", TRAMPOLINE_VA);
        return None;
    }
    let f = match mm::phys_alloc(0, MOD_USER) {
        Ok(f) => f,
        Err(e) => {
            mm::release_va(TRAMPOLINE_VA);
            crate::log_fatal!("user: trampoline 发不出页框 {:?}", e);
            return None;
        }
    };
    // 内容经 HHDM 直写，再来装叶子——与 `init()` 里同一条理由：`USER_RX` 装完叶子就写不进去，
    // 而直写路径不碰 SMAP 窗口。整页清零 + 头两条字节是 `jmp .`。
    // SAFETY: HHDM 别名、恰好一页、这块帧除了我们没有任何主人（还没装叶子）
    unsafe {
        core::ptr::write_bytes(f.base().via_hhdm().0 as *mut u8, 0, mm::PAGE);
        core::ptr::write_volatile(
            f.base().via_hhdm().0 as *mut u16,
            u16::from_le_bytes([0xEB, 0xFE]),
        );
    }
    let m = match mm::map(VirtAddr(TRAMPOLINE_VA), f, PageFlags::USER_RX) {
        Ok(m) => m,
        Err(e) => {
            mm::release_va(TRAMPOLINE_VA);
            crate::log_fatal!("user: trampoline 映射失败 {:?}", e);
            return None;
        }
    };
    // 这一页的所有权**故意不交给任何任务**：它是内核的设施，不是任务名下的资源。
    core::mem::forget(m);
    TRAMP.store(TRAMPOLINE_VA, Ordering::Release);
    // 快路径与落脚页同批装：两条都是"让 ring3 进得来"的设施，装不装不该看调用顺序。
    // 不在 `init_cpu_tables` 里装，是因为那一刻 MM 还没接管，GS 基址指向的内核 VA
    // 与换页表之后的含义还没对上。快路径是**可选**的：CPUID 不支持就返回 false 照常跑。
    crate::arch::x86_64::trap::install_fastpath(crate::arch::x86_64::cpu::self_slot());
    Some(TRAMPOLINE_VA)
}

/// 用例读的那一格：0 = 还没建。
pub fn trampoline() -> u64 {
    TRAMP.load(Ordering::Acquire)
}

/// 手写机器码。每段后面注的就是它对应的指令，偏移要和 `PARK_OFF` 对得上。
/// `moffs` 形式（`48 A3` + 8 字节绝对地址）避开了 RIP 相对位移的计算：
/// 用户页的 VA 在建页时才知道，绝对地址直接填进去，少一处只有跑起来才会暴露的错。
fn blob(store: u64) -> [u8; 66] {
    let d0 = (store + SLOT_PING).to_le_bytes();
    let d1 = (store + SLOT_ADD).to_le_bytes();
    let d2 = (store + SLOT_UNKNOWN).to_le_bytes();
    let mut b = [0u8; 66];
    let mut i = 0usize;
    // mov rax, 1
    b[i..i + 7].copy_from_slice(&[0x48, 0xC7, 0xC0, 1, 0, 0, 0]);
    i += 7;
    // int 0x80
    b[i..i + 2].copy_from_slice(&[0xCD, 0x80]);
    i += 2;
    // mov [SLOT_PING], rax
    b[i..i + 2].copy_from_slice(&[0x48, 0xA3]);
    b[i + 2..i + 10].copy_from_slice(&d0);
    i += 10;
    // mov rax, 2
    b[i..i + 7].copy_from_slice(&[0x48, 0xC7, 0xC0, 2, 0, 0, 0]);
    i += 7;
    // mov rdi, 0x2a
    b[i..i + 7].copy_from_slice(&[0x48, 0xC7, 0xC7, 0x2a, 0, 0, 0]);
    i += 7;
    // int 0x80
    b[i..i + 2].copy_from_slice(&[0xCD, 0x80]);
    i += 2;
    // mov [SLOT_ADD], rax
    b[i..i + 2].copy_from_slice(&[0x48, 0xA3]);
    b[i + 2..i + 10].copy_from_slice(&d1);
    i += 10;
    // mov rax, 99（一个没人认领的号）
    b[i..i + 7].copy_from_slice(&[0x48, 0xC7, 0xC0, 99, 0, 0, 0]);
    i += 7;
    // int 0x80
    b[i..i + 2].copy_from_slice(&[0xCD, 0x80]);
    i += 2;
    // mov [SLOT_UNKNOWN], rax
    b[i..i + 2].copy_from_slice(&[0x48, 0xA3]);
    b[i + 2..i + 10].copy_from_slice(&d2);
    i += 10;
    // jmp .（ park：任务被杀掉之后就停在这儿，等下一次 tick 把它换下去）
    b[i..i + 2].copy_from_slice(&[0xEB, 0xFE]);
    i += 2;
    // 长度必须正好填满到 PARK_OFF + 2：不等就说明上面某段的字节数写错了，
    // 而写错的后果是"park 落在别人的指令中间"，读起来像随机 #UD。
    // （第一次跑就把这条撞上了：断言写成 `i == PARK_OFF`，而 `i` 是加完 jmp 之后的
    // 总长，于是每次 init 都 panic —— 断言自己也会错，错了要能看见。）
    assert!(i == (PARK_OFF + 2) as usize, "blob 长度与 PARK_OFF 不一致");
    b
}

/// 建脚手架镜像：一页代码（USER_RX）、一页数据（USER_RW）、一页栈（USER_RW，下面留 guard 页）。
/// **内容一律经 HHDM 写好，再来装叶子**：`USER_RX` 装完叶子就写不进去（W^X），
/// 而直写路径不需要 SMAP 窗口，于是"内核构造用户内存"与"内核事后读用户内存"分成两条路。
/// 两条理由与实测现场：§10.7 的 HHDM 那一行、ADR-026 决策一。
pub fn init() -> Result<&'static UserProg, mm::MmError> {
    if let Some(p) = PROG.get() {
        return Ok(p);
    }
    // 先有落脚页，再建用户任务：`init` 建的镜像不再是 kill 的前提，但它自己也要有
    // 一条"故障时往哪儿跳"的路（顺序在这里没有特例——两条入口做同一件事）。
    if ensure_trampoline().is_none() {
        return Err(mm::MmError::OutOfMemory);
    }
    // 栈：保留 2 页，低那一页永不映射当 guard。
    // **三段都走 `alloc_user_va_range`**：用户页的整条页表链必须带 U/S=1，
    // 而内核半区的上级表项是为内核建的（见 mm::USER_VA_BASE 的注释）。
    let swin = mm::alloc_user_va_range(2).ok_or(mm::MmError::OutOfMemory)?;
    let stack_guard = swin.0;
    let stack_va = swin.0 + mm::PAGE as u64;
    // 代码 + 数据：两段独立的单页保留（不是一段两页：W^X 要求它们各自只有自己的属性）
    let cwin = mm::alloc_user_va_range(1).ok_or(mm::MmError::OutOfMemory)?;
    let dwin = mm::alloc_user_va_range(1).ok_or(mm::MmError::OutOfMemory)?;
    let sf = mm::phys_alloc(0, MOD_USER)?;
    let cf = mm::phys_alloc(0, MOD_USER)?;
    let df = mm::phys_alloc(0, MOD_USER)?;

    let bytes = blob(dwin.0);
    // SAFETY: 三个 `base().via_hhdm()` 落在内核的直接映射里（RW、恒等覆盖全部物理内存），
    // 每个恰好一页；这些页框刚由 phys_alloc 发出来，还没有别的主人，也还没有被映射成
    // 用户页——所以这段写既不碰 SMAP（不是 U/S 页），也不碰 W^X（不是 RX 页）。
    unsafe {
        core::ptr::copy_nonoverlapping(bytes.as_ptr(), cf.base().via_hhdm().0 as *mut u8, bytes.len());
        // 三个槽先填"没写过"的哨兵，用例才能区分"用户真写了"与"页本来就是 0"
        for k in 0..3u64 {
            core::ptr::write_volatile((df.base().via_hhdm().0 + k * 8) as *mut u64, 0xdead_beef);
        }
        core::ptr::write_volatile(sf.base().via_hhdm().0 as *mut u64, 0);
    }
    let m = mm::map(VirtAddr(stack_va), sf, PageFlags::USER_RW)?;
    // 手写镜像这一份**故意不交给任务**：它是测试脚手架，两个任务共用同一套页
    // （blob 的代码页 + 数据页），交给其中一个就会在它退出时把另一个还在用的页抽掉。
    // 容器那条路径不一样：`load` 一次一份，所以那份资源归装它的任务所有。
    core::mem::forget(m);
    let mc = mm::map(cwin, cf, PageFlags::USER_RX)?;
    core::mem::forget(mc);
    let md = mm::map(dwin, df, PageFlags::USER_RW)?;
    core::mem::forget(md);

    let code_va = cwin.0;
    let data_va = dwin.0;
    let stack_top = stack_va + mm::PAGE as u64 - 16;
    let p = UserProg {
        code_va,
        data_va,
        stack_va,
        stack_top,
        entry: code_va + CODE_OFF,
    };
    // 入口已经 `get()` 到 None，而本函数只在启动期单核路径上被调 —— 所以这里没有
    // 第二个写者，`init` 必然成功。
    //
    // **为什么用 `debug_assert` 而不是 `log_fatal!` + `exit::boot_invalid`**：
    // `sched -> diagnostics` 是 ADR-044 棘轮上的**环内边**（只许减不许增，当前登记 11 站），
    // 而这条边只为一支不可达的分支加站点不划算。`panic = "abort"` 下 panic 走本 crate 的
    // panic 处理器，同样打一行 `fatal:` 并以 39 退出——停机语义一样，边不涨。
    // 三档 ktest 跑的是 debug 构建，所以"真有人开第二条初始化路径"会被当场咬住。
    let published = PROG.init(p);
    debug_assert!(published.is_ok(), "用户镜像被初始化了第二次");
    // guard 页必须真的没映射，否则"栈溢出"会变成"写到别人的页上"
    if mm::is_mapped(stack_guard) {
        return Err(mm::MmError::AlreadyMapped);
    }
    // 上一行要么自己发布成功、要么别人先发布了 —— 两条路都保证槽里有值。
    Ok(PROG.get().expect("init 刚返回，槽里必然有值"))
}

/// 读用户页里的一个槽。**这条路径就是 §10.3 的最小版本**：
/// 内核直接碰用户页必须开 SMAP 窗口（STAC/CLAC），否则就是 #PF。
///
/// 现在它是 `peek_u64` 的一层薄封装（以前这里是**自己开窗口**、不校验任何事，
/// 唯一把关人是函数头上那句 SAFETY 注释——而注释拦不住下一个调用点）。
/// 改成走校验之后，内核里"不经校验就能开窗口读用户页"的入口只剩两个，
/// 而且都是写明用途的探针：`probe_slot_without_window`（故意**不**开窗，验 SMAP 生效）
/// 与 `probe_copy_from`（故意跳过校验，验恢复路径）。
pub fn read_slot(off: u64) -> Option<u64> {
    let p = prog()?;
    read_at(p.data_va + off)
}

/// 内核**经校验地写**用户页的一个 `u64`（走 `copy_to_user`，所以带校验、带恢复登记）。
///
/// 这一条以前是"自己 `stac`/`clac` 包一次裸写"，唯一把关人是函数头上那句 SAFETY 注释。
/// **注释拦不住下一个调用点**：它不检查目标是不是用户页、可不可写，也不管窗口里会不会故障。
/// 现在两条入口（读 / 写）都必须过校验，而"被拒"是要被看见的：这里打 `fatal` 行并计数，
/// 因为调用方是用例，用例的铺垫没落地就必须留下名字，不能安静地变成一个"没跑成的实验"
///（M4-2 撞过一次：flag 没写进去，表现是"退出路径坏了"）。
pub fn write_at(va: u64, v: u64) {
    match copy_to_user(&v.to_le_bytes(), va) {
        Ok(n) if n == 8 => {}
        Ok(n) => {
            BAD_PTRS.fetch_add(1, Ordering::Relaxed);
            crate::log_fatal!("abi: 内核写用户页只落地 {n}/8 字节 va={va:#x}（中途被恢复路径接住）");
        }
        Err(e) => {
            BAD_PTRS.fetch_add(1, Ordering::Relaxed);
            crate::log_fatal!("abi: 拒绝了一次内核侧的用户页写 va={va:#x} —— {}", PtrError::describe(e));
        }
    }
}

/// 故意**不开** SMAP 窗口去读用户页：CR4.SMAP 打开时这必须故障。
/// 返回"故不故障"由用例判：没故障 = 隔离根本没生效（§5.1 R17 的必需项就是靠这条撑着）。
pub fn probe_slot_without_window(off: u64) -> Option<u64> {
    let p = prog()?;
    crate::arch::x86_64::trap::probe_page_fault(p.data_va + off)
}

pub fn prog() -> Option<&'static UserProg> {
    PROG.get()
}

/// `int 0x80` 的内核侧。只读寄存器、不读用户内存 —— M4-1 的参数都在寄存器里，
/// 所以这条路径今天**不需要** SMAP 窗口；这也是一条要守住的设计约束
/// （入口里一开窗口，故障归属就复杂一倍）。
/// 返回 `true` = 这个任务要求结束（分发层据此给 `Action::Exit`）。
///
/// 这里**只立请求，不释放任何东西**：此刻的上下文就是要求结束的那个任务，
/// 它正站在自己要交出去的内核栈上。真正的解映射与归还由 `sched::reap` 在
/// 本 CPU 换别人上来之后做（§6.3 R13 的主人负责 + §9.2 的"别在故障点上自杀")。
pub fn syscall_dispatch(frame: &mut crate::arch::x86_64::trap::TrapFrame) -> bool {
    let n = SYSCALLS_SERVED.fetch_add(1, Ordering::Relaxed) + 1;
    // `exit` 是一个显式的控制流状态，**不是**"看返回值像不像 0"。
    // 后者是拿值的巧合当控制流：将来任何一个回 0 的调用（`sys_nop`、成功的
    // `sys_close(0)`……）都会顺手把调用它的任务杀掉，那种 bug 不会报错，只会少进程。
    let mut exit = false;
    let nr = frame.rax;
    let ret = match nr {
        SYS_PING => n,
        2 => frame.rdi.wrapping_add(frame.rsi), // 参数确实穿过来了：0x2a + 0x12
        SYS_EXIT => {
            EXITS.fetch_add(1, Ordering::Relaxed);
            // ADR-130（A2 切片）：`rdi` 从此有语义 = **退出码**。分派跑在本任务上下文，
            // 记进退出码寄存器，收尸点（terminate_task）按它写进程结局——17/19 号的
            // 等待者由此拿到真实退出码。此前 3 号不记 rdi，收尸写死 1（execprobe 实测）。
            // 旧调用方传 0/任意值的兼容性由判定表整链重验兜底。
            crate::sched::record_exit_code(
                crate::sched::current_id(),
                u32::try_from(frame.rdi).unwrap_or(0),
            );
            exit = true;
            0 // §10.2：非负为成功值
        }
        SYS_PEEK => {
            // 参数是**用户给的指针**：坏指针回 -EFAULT，绝不因为"传了个坏值"就杀任务，
            // 也绝不去读内核半区的地址（那是提权）。见 SYS_PEEK 的注释。
            match peek_u64(frame.rdi) {
                Ok(v) => v,
                Err(e) => {
                    BAD_PTRS.fetch_add(1, Ordering::Relaxed);
                    match e {
                        PtrError::NotUserRange | PtrError::NotSharedWithUser => {
                            crate::log_info!("abi: 拒绝了一个指向内核侧的用户指针（{}）", PtrError::describe(e))
                        }
                        _ => {}
                    }
                    E_FAULT
                }
            }
        }
        SYS_PEEK_BUF => {
            // rdi = 缓冲区地址，rsi = 长度。**长度也是用户给的数**，所以两件事都要判：
            // 超过 `COPY_MAX` 明确拒绝（不是悄悄截短），跨页的每一页各自校验。
            let want = frame.rsi as usize;
            match copy_into_scratch(frame.rdi, want) {
                Ok((n, sum)) if n == want => sum,
                Ok((n, _)) => {
                    BAD_PTRS.fetch_add(1, Ordering::Relaxed);
                    crate::log_info!("abi: 跨页拷贝中途故障，只搬成 {}/{} 字节", n, want);
                    E_FAULT
                }
                Err(e) => {
                    BAD_PTRS.fetch_add(1, Ordering::Relaxed);
                    crate::log_info!("abi: 拒绝了一个缓冲区指针（{}）", PtrError::describe(e));
                    ptr_err_to_ret(e)
                }
            }
        }
        SYS_ABI_INFO => abi_word(),
        #[cfg(feature = "handles")]
        SYS_HANDLE_CLOSE => match crate::sched::current_identity() {
            Some(owner) => match crate::capability::handle::close(crate::capability::handle::Handle(frame.rdi), owner) {
                Ok(()) => 0,
                Err(e) => handle_err(e),
            },
            None => E_BAD_HANDLE,
        },
        #[cfg(feature = "handles")]
        SYS_HANDLE_DUP => match crate::sched::current_identity() {
            Some(owner) => match crate::capability::handle::dup(
                crate::capability::handle::Handle(frame.rdi),
                owner,
                frame.rsi as u32,
            ) {
                Ok(h) => h.0,
                Err(e) => handle_err(e),
            },
            None => E_BAD_HANDLE,
        },
        #[cfg(feature = "handles")]
        SYS_FILE_READ => sys_file_read(frame),
        #[cfg(any(feature = "fs-rw", feature = "aurorafs-rw", feature = "proc-dev"))]
        SYS_FILE_WRITE => sys_file_write(frame),
        #[cfg(feature = "handles")]
        SYS_VMO_CREATE => sys_vmo_create(frame),
        #[cfg(feature = "handles")]
        SYS_VMO_WRITE => sys_vmo_write(frame),
        #[cfg(feature = "handles")]
        SYS_ASPACE_MAP => sys_aspace_map(frame),
        #[cfg(feature = "handles")]
        SYS_PROCESS_CREATE => sys_process_create(frame),
        #[cfg(feature = "handles")]
        SYS_THREAD_CREATE => sys_thread_create(frame),
        #[cfg(feature = "handles")]
        SYS_PROCESS_START => sys_process_start(frame),
        #[cfg(feature = "handles")]
        SYS_PROCESS_WAIT => sys_process_wait(frame),
        #[cfg(feature = "handles")]
        SYS_OBJECT_WAIT => sys_object_wait(frame),
        #[cfg(feature = "handles")]
        SYS_PROCESS_KILL => sys_process_kill(frame),
        #[cfg(feature = "handles")]
        SYS_PROC_KILL_BY_PID => sys_proc_kill_by_pid(frame),
        #[cfg(feature = "handles")]
        SYS_LOG_READ => sys_log_read(frame),
        #[cfg(feature = "handles")]
        SYS_PCI_ENUM => sys_pci_enum(frame),
        #[cfg(feature = "handles")]
        SYS_CLOCK_UPTIME => sys_clock_uptime(frame),
        // 33/34 是 **ADR-143 的原始以太网帧**收发（`user/runtime` 的 `net_send`/`net_recv`
        // 打的就是这两个号）。
        //
        // **2026-11-20 这里被改成 `SYS_SOCK_SEND/RECV`(53/54)，而用户态没跟着改** ⇒
        // 33 落到 `_ => E_INVALID`，`cmd_ping` 把每次发送失败都打成 `ping <ip>`，
        // `ip neigh` 恒空。1248 份跑后日志里 0 次 ICMP 回话（此前 7865 份里 153 次）。
        // 53/54 属于 socket 族（有连接/有状态），今天**没有实现**——不许拿它当 33/34 的别名。
        // 判据：`t_syscall_abi_arms`（33/34 必须已知、53/54 必须未知）。
        #[cfg(feature = "handles")]
        SYS_NET_SEND => sys_net_send(frame),
        #[cfg(feature = "handles")]
        SYS_NET_RECV => sys_net_recv(frame),
        #[cfg(feature = "handles")]
        SYS_NET_INFO => sys_net_info(frame),
        #[cfg(feature = "handles")]
        SYS_NET_ARP_LEN => sys_net_arp_len(frame),
        #[cfg(feature = "handles")]
        SYS_NET_ARP_ENUM => sys_net_arp_enum(frame),
        #[cfg(feature = "handles")]
        SYS_CRED_SELF => sys_cred_self(frame),
        #[cfg(feature = "handles")]
        SYS_CRED_LIST => sys_cred_list(frame),
        #[cfg(feature = "handles")]
        SYS_CRED_ALLOWS => sys_cred_allows(frame),
        #[cfg(feature = "handles")]
        SYS_CRED_STATS => sys_cred_stats(frame),
        #[cfg(all(feature = "handles", feature = "fs-open"))]
        SYS_PART_ENUM => sys_part_enum(frame),
        #[cfg(all(feature = "handles", feature = "fs-open"))]
        SYS_PART_INFO => sys_part_info(frame),
        #[cfg(feature = "blockdev")]
        SYS_BLK_ENUM => sys_blk_enum(frame),
        #[cfg(feature = "blockdev")]
        SYS_BLK_READ => sys_blk_read(frame),
        #[cfg(feature = "blockdev")]
        SYS_BLK_WRITE => sys_blk_write(frame),
        #[cfg(feature = "blockdev")]
        SYS_BLK_FLUSH => sys_blk_flush(frame),
        #[cfg(all(feature = "aurorafs-store", feature = "blockdev"))]
        SYS_STORE_INSTALL => crate::sched::store_abi::sys_store_install(frame),
        #[cfg(not(all(feature = "aurorafs-store", feature = "blockdev")))]
        SYS_STORE_INSTALL => nosys(),
        #[cfg(feature = "handles")]
        SYS_REBOOT => sys_reboot(frame),
        #[cfg(not(feature = "handles"))]
        SYS_REBOOT => nosys(),
        #[cfg(all(feature = "handles", feature = "fs-open"))]
        SYS_GETCWD => sys_getcwd(frame),
        #[cfg(not(all(feature = "handles", feature = "fs-open")))]
        SYS_GETCWD => nosys(),
        #[cfg(all(feature = "handles", feature = "fs-open"))]
        SYS_CHDIR => sys_chdir(frame),
        #[cfg(not(all(feature = "handles", feature = "fs-open")))]
        SYS_CHDIR => nosys(),
        #[cfg(all(feature = "handles", feature = "framebuffer"))]
        SYS_FB_TEXT => sys_fb_text(frame),
        #[cfg(all(feature = "handles", feature = "framebuffer"))]
        SYS_FB_CLEAR => sys_fb_clear(frame),
        #[cfg(feature = "handles")]
        SYS_SYSINFO => sys_sysinfo(frame),
        #[cfg(feature = "handles")]
        SYS_DNS_RESOLVE => sys_dns_resolve(frame),
        #[cfg(feature = "handles")]
        SYS_CONSOLE_WRITE => sys_console_io(frame, true),
        #[cfg(feature = "handles")]
        SYS_CONSOLE_READ => sys_console_io(frame, false),
        #[cfg(feature = "fs-open")]
        SYS_FILE_OPEN => sys_file_open(frame),
        #[cfg(feature = "fs-open")]
        SYS_FILE_SEEK => sys_file_seek(frame),
        #[cfg(feature = "fs-open")]
        SYS_FILE_STAT => sys_file_stat(frame),
        #[cfg(feature = "fs-open")]
        SYS_DIR_READ => sys_dir_read(frame),
        #[cfg(feature = "handles")]
        SYS_PROC_ENUM => sys_proc_enum(frame),
        #[cfg(feature = "handles")]
        SYS_PROC_STAT => sys_proc_stat(frame),
        // ---- 48–61 与 72–77：**逐族核对现状**（2026-12-12 重写；上一版整段已过期 20+ 个 ADR）
        //
        // 上一版这里写"这 14 个号今天只有常量、没有实现"——**那句话已经不对了**，
        // 而且它害过人：有人据此判断"56–59 input 还是空壳"，实际早就实现了。
        // 逐族现状（`check-syscall-abi-arms` 只对账"有没有臂"，不证臂里干的对不对）：
        //
        //   48–55  socket 族  ✅ **有真实现**（`handles` 档）：SYS_SOCK_CREATE/BIND/LISTEN/
        //                      CONNECT/ACCEPT/SEND/RECV/CLOSE 各有真 handler；
        //                      无 `handles` 时落 `nosys()`（这是"档位不支持"，不是"没写"）。
        //   56–59  input 族   ✅ **有真实现，且无 `#[cfg]` 门控**：sys_input_read/poll/grab/release。
        //                      依赖 `ps2-kbd`/`ps2-mouse` 才有事件源；没源时 read 回 0（无事件），
        //                      不是错误——判据见 ADR-392 的 I1–I4。
        //   60–61  audio 族   ❌ **仍是 `nosys()`**：等 ADR-163 的 HDA。
        //   72–77  fd 族      ✅ 有真实现（`handles` 档）：install/lookup/close/list/read/write。
        //
        // **为什么 `nosys()` 必须是 `-18 ENOSYS` 而不是 `-1 EINVAL`**（ADR-176）：
        // `-1` 的语义是"参数形状不对"，会把用户程序引去检查一个没写错的参数——
        // **归因方向完全相反**。现在 `nosys()` 记进 `NOSYS_NR`（与 `UNKNOWN_NR` 分开）。
        //
        // **为什么 60/61 的臂不挂 `#[cfg(feature = "audio")]`**（这是刻意的，不是漏写）：
        // 挂了之后，在**别的 feature 组合下这个臂会消失**，于是「声明的号必有臂」
        // （`check-syscall-abi-arms` 规则 3，ADR-176 决策 5）会在那个组合下漏掉同一批号——
        // 门禁随构建配置时绿时红，而它的红会被读成"这次改动坏了"。
        // 这些臂必须**无条件存在**：它们声明的正是"这个号在、功能不在"。
        //
        // 落地时把对应那一行换成真 handler，并按 ADR-176「验收」重写
        // `t_syscall_abi_arms` 里那一格（**不许直接删**）。
        #[cfg(feature = "handles")]
        SYS_FD_INSTALL => sys_fd_install(frame),
        #[cfg(not(feature = "handles"))]
        SYS_FD_INSTALL => nosys(),
        #[cfg(feature = "handles")]
        SYS_FD_LOOKUP => sys_fd_lookup(frame),
        #[cfg(not(feature = "handles"))]
        SYS_FD_LOOKUP => nosys(),
        #[cfg(feature = "handles")]
        SYS_FD_CLOSE => sys_fd_close(frame),
        #[cfg(not(feature = "handles"))]
        SYS_FD_CLOSE => nosys(),
        #[cfg(feature = "handles")]
        SYS_FD_LIST => sys_fd_list(frame),
        #[cfg(not(feature = "handles"))]
        SYS_FD_LIST => nosys(),
        #[cfg(feature = "handles")]
        SYS_FD_READ => sys_fd_read(frame),
        #[cfg(not(feature = "handles"))]
        SYS_FD_READ => nosys(),
        #[cfg(feature = "handles")]
        SYS_FD_WRITE => sys_fd_write(frame),
        #[cfg(not(feature = "handles"))]
        SYS_FD_WRITE => nosys(),
        #[cfg(feature = "handles")]
        SYS_SOCK_CREATE => sys_sock_create(frame),
        #[cfg(not(feature = "handles"))]
        SYS_SOCK_CREATE => nosys(),
        #[cfg(feature = "handles")]
        SYS_SOCK_BIND => sys_sock_bind(frame),
        #[cfg(not(feature = "handles"))]
        SYS_SOCK_BIND => nosys(),
        #[cfg(feature = "handles")]
        SYS_SOCK_LISTEN => sys_sock_listen(frame),
        #[cfg(not(feature = "handles"))]
        SYS_SOCK_LISTEN => nosys(),
        #[cfg(feature = "handles")]
        SYS_SOCK_CONNECT => sys_sock_connect(frame),
        #[cfg(not(feature = "handles"))]
        SYS_SOCK_CONNECT => nosys(),
        #[cfg(feature = "handles")]
        SYS_SOCK_ACCEPT => sys_sock_accept(frame),
        #[cfg(not(feature = "handles"))]
        SYS_SOCK_ACCEPT => nosys(),
        #[cfg(feature = "handles")]
        SYS_SOCK_SEND => sys_sock_send(frame),
        #[cfg(not(feature = "handles"))]
        SYS_SOCK_SEND => nosys(),
        #[cfg(feature = "handles")]
        SYS_SOCK_RECV => sys_sock_recv(frame),
        #[cfg(not(feature = "handles"))]
        SYS_SOCK_RECV => nosys(),
        #[cfg(feature = "handles")]
        SYS_SOCK_CLOSE => sys_sock_close(frame),
        #[cfg(not(feature = "handles"))]
        SYS_SOCK_CLOSE => nosys(),
        // **ADR-392**：G5 输入事件族（原来四个全是 nosys）。
        SYS_INPUT_READ => sys_input_read(frame),
        SYS_INPUT_POLL => sys_input_poll(frame),
        SYS_INPUT_GRAB => sys_input_grab(frame),
        SYS_INPUT_RELEASE => sys_input_release(frame),
        SYS_AUDIO_STREAM => nosys(),
        SYS_AUDIO_CONTROL => nosys(),
        // ---- 64–66：内存映射族（ADR-177 切片 2b）。
        // 与 48–61 那批不同，这三个**有实现**——所以它们是显式的 handler，不是 `nosys()`。
        #[cfg(feature = "handles")]
        SYS_MMAP => sys_mmap(frame),
        #[cfg(feature = "handles")]
        SYS_MUNMAP => sys_munmap(frame),
        #[cfg(feature = "handles")]
        SYS_MPROTECT => sys_mprotect(frame),
        // ---- 70/71：文件族（ADR-177 决策 1）。需要 fs-rw 档：只读卷上没有写路径。
        #[cfg(all(feature = "handles", feature = "fs-open", feature = "fs-rw"))]
        SYS_FS_CREATE => sys_fs_create(frame),
        #[cfg(all(feature = "handles", feature = "fs-open", feature = "fs-rw"))]
        SYS_FS_UNLINK => sys_fs_unlink(frame),
        #[cfg(all(feature = "handles", feature = "fs-open", feature = "fs-rw"))]
        SYS_FILE_APPEND => sys_file_append(frame),
        #[cfg(not(all(feature = "handles", feature = "fs-open", feature = "fs-rw")))]
        SYS_FILE_APPEND => nosys(),
        #[cfg(all(feature = "handles", feature = "fs-open", feature = "aurorafs-rw"))]
        SYS_FSYNC => sys_fsync(frame),
        #[cfg(not(all(feature = "handles", feature = "fs-open", feature = "aurorafs-rw")))]
        SYS_FSYNC => nosys(),
        #[cfg(all(feature = "handles", feature = "fs-open", feature = "aurorafs-rw"))]
        SYS_OPENAT => sys_openat(frame),
        #[cfg(not(all(feature = "handles", feature = "fs-open", feature = "aurorafs-rw")))]
        SYS_OPENAT => nosys(),
        #[cfg(all(feature = "handles", feature = "fs-open", feature = "aurorafs-rw"))]
        SYS_MKDIRAT => sys_mkdirat(frame),
        #[cfg(not(all(feature = "handles", feature = "fs-open", feature = "aurorafs-rw")))]
        SYS_MKDIRAT => nosys(),
        #[cfg(all(feature = "handles", feature = "fs-open", feature = "aurorafs-rw"))]
        SYS_RENAMEAT => sys_renameat(frame),
        #[cfg(not(all(feature = "handles", feature = "fs-open", feature = "aurorafs-rw")))]
        SYS_RENAMEAT => nosys(),
        #[cfg(all(feature = "handles", feature = "fs-open", feature = "aurorafs-rw"))]
        SYS_UNLINKAT => sys_unlinkat(frame),
        #[cfg(not(all(feature = "handles", feature = "fs-open", feature = "aurorafs-rw")))]
        SYS_UNLINKAT => nosys(),
        #[cfg(all(feature = "handles", feature = "fs-open", feature = "aurorafs-rw"))]
        SYS_TRUNCATE => sys_truncate(frame),
        #[cfg(not(all(feature = "handles", feature = "fs-open", feature = "aurorafs-rw")))]
        SYS_TRUNCATE => nosys(),
        // ---- ADR-892：挂载族 110/111/112（mount 特性档；113–119 预留未实现走兑底 NOSYS）。
        #[cfg(all(feature = "handles", feature = "fs-open", feature = "mount"))]
        SYS_MOUNT => sys_mount(frame),
        #[cfg(not(all(feature = "handles", feature = "fs-open", feature = "mount")))]
        SYS_MOUNT => nosys(),
        #[cfg(all(feature = "handles", feature = "fs-open", feature = "mount"))]
        SYS_UMOUNT2 => sys_umount2(frame),
        #[cfg(not(all(feature = "handles", feature = "fs-open", feature = "mount")))]
        SYS_UMOUNT2 => nosys(),
        #[cfg(all(feature = "handles", feature = "fs-open", feature = "mount"))]
        SYS_SWITCH_ROOT => sys_switch_root(frame),
        #[cfg(not(all(feature = "handles", feature = "fs-open", feature = "mount")))]
        SYS_SWITCH_ROOT => nosys(),
        #[cfg(all(feature = "handles", feature = "dynlink"))]
        SYS_ARCH_PRCTL => sys_arch_prctl(frame),
        #[cfg(not(all(feature = "handles", feature = "dynlink")))]
        SYS_ARCH_PRCTL => nosys(),
        #[cfg(all(feature = "handles", feature = "mmap-file"))]
        SYS_MMAP_FILE => sys_mmap_file(frame),
        #[cfg(not(all(feature = "handles", feature = "mmap-file")))]
        SYS_MMAP_FILE => nosys(),
        #[cfg(all(feature = "handles", feature = "fs-open", feature = "aurorafs-rw"))]
        SYS_FTRUNCATE => sys_ftruncate(frame),
        #[cfg(not(all(feature = "handles", feature = "fs-open", feature = "aurorafs-rw")))]
        SYS_FTRUNCATE => nosys(),
        // ---- 81/82：最小防火墙（ADR-267）。未开 `fw` 档回 E_NOSYS（ADR-176：号在、功能不在）。
        #[cfg(feature = "fw")]
        SYS_FW_LOAD => sys_fw_load(frame),
        #[cfg(not(feature = "fw"))]
        SYS_FW_LOAD => nosys(),
        #[cfg(feature = "fw")]
        SYS_FW_CTL => sys_fw_ctl(frame),
        #[cfg(not(feature = "fw"))]
        SYS_FW_CTL => nosys(),
        // ---- 83：proc_reap（ADR-270）。handles 档才有进程表；其它档回 E_NOSYS（ADR-176：号在、功能不在）。
        #[cfg(feature = "handles")]
        SYS_PROC_REAP => sys_proc_reap(frame),
        #[cfg(feature = "handles")]
        SYS_THREAD_START => sys_thread_start(frame),
        #[cfg(not(feature = "handles"))]
        SYS_PROC_REAP => nosys(),
        #[cfg(feature = "pipe")]
        SYS_PIPE2 => sys_pipe2(frame),
        #[cfg(feature = "pipe")]
        SYS_DUP2 => sys_dup2(frame),
        #[cfg(feature = "pipe")]
        SYS_FCNTL => sys_fcntl(frame),
        #[cfg(not(feature = "pipe"))]
        SYS_PIPE2 => nosys(),
        #[cfg(not(feature = "pipe"))]
        SYS_DUP2 => nosys(),
        #[cfg(not(feature = "pipe"))]
        SYS_FCNTL => nosys(),
        // ---- 67/68/69：信号族（ADR-177 决策 1）。
        // **注意 sigreturn 收 `&mut`**：它要整份覆盖当前 frame，`iretq` 才能回到被中断处。
        #[cfg(feature = "handles")]
        SYS_SIGACTION => sys_sigaction(frame),
        #[cfg(feature = "handles")]
        SYS_SIGRETURN => sys_sigreturn(frame),
        #[cfg(feature = "handles")]
        SYS_SIGMASK => sys_sigmask(frame),
        #[cfg(feature = "handles")]
        SYS_SIGALTSTACK => sys_sigaltstack(frame.rdi, frame.rsi, frame.rsp),
        #[cfg(feature = "handles")]
        SYS_RT_SIGACTION => sys_rt_sigaction(frame),
        #[cfg(not(feature = "handles"))]
        SYS_RT_SIGACTION => nosys(),
        #[cfg(feature = "handles")]
        SYS_RT_SIGPROCMASK => sys_rt_sigprocmask(frame),
        #[cfg(not(feature = "handles"))]
        SYS_RT_SIGPROCMASK => nosys(),
        #[cfg(feature = "handles")]
        SYS_RT_SIGRETURN => sys_rt_sigreturn(frame),
        #[cfg(not(feature = "handles"))]
        SYS_RT_SIGRETURN => nosys(),
        SYS_POKE_BUF => {
            // 内核 → 用户。写成 `Ok(n)` 而不是布尔：`n != want` 就是"中途被接住的故障"，
            // 程序核对字节时看得见的差异与内核报回的数必须一致（两台仪器不能各说各话）。
            let want = frame.rsi as usize;
            match poke_pattern_into(frame.rdi, want) {
                Ok(n) => n as u64,
                Err(e) => {
                    BAD_PTRS.fetch_add(1, Ordering::Relaxed);
                    crate::log_info!("abi: 拒绝了一个写缓冲区指针（{}）", PtrError::describe(e));
                    ptr_err_to_ret(e)
                }
            }
        }
// ---- 88..=97：GUI 地基号段（ADR-356）。**只留号、不实现**，全部回 E_NOSYS。
        //
        // 每个号一条显式臂，不是靠 `_ =>` 兜：`_ =>` 回的是 E_INVALID(-1)，
        // 而"号登记了但这份构建没实现它"是 E_NOSYS(-18)。两者混同会让调用方
        // 去检查自己的参数，而真相是功能不在（ADR-176 的原话）。
        //
        // 实现落地时把对应的 `=> nosys()` 换成真 handler 即可，**号值不动**。
        #[cfg(feature = "framebuffer")]
        SYS_SURFACE_CREATE => sys_surface_create(frame),
        #[cfg(not(feature = "framebuffer"))]
        SYS_SURFACE_CREATE => nosys(),
        #[cfg(feature = "framebuffer")]
        SYS_SURFACE_DESTROY => sys_surface_destroy(frame),
        #[cfg(not(feature = "framebuffer"))]
        SYS_SURFACE_DESTROY => nosys(),
        #[cfg(all(feature = "handles", feature = "pipe"))]
        SYS_HANDLE_SEND => sys_handle_send(frame),
        #[cfg(not(all(feature = "handles", feature = "pipe")))]
        SYS_HANDLE_SEND => nosys(),
        #[cfg(all(feature = "handles", feature = "pipe"))]
        SYS_HANDLE_RECV => sys_handle_recv(frame),
        #[cfg(not(all(feature = "handles", feature = "pipe")))]
        SYS_HANDLE_RECV => nosys(),
        #[cfg(feature = "handles")]
        SYS_EVENT_CREATE => sys_event_create(frame),
        #[cfg(not(feature = "handles"))]
        SYS_EVENT_CREATE => nosys(),
        #[cfg(feature = "handles")]
        SYS_EVENT_WAIT => sys_event_wait(frame),
        #[cfg(not(feature = "handles"))]
        SYS_EVENT_WAIT => nosys(),
        #[cfg(feature = "framebuffer")]
        SYS_DISPLAY_INFO => sys_display_info(frame),
        #[cfg(not(feature = "framebuffer"))]
        SYS_DISPLAY_INFO => nosys(),
        #[cfg(feature = "framebuffer")]
        SYS_DISPLAY_PRESENT => sys_display_present(frame),
        #[cfg(not(feature = "framebuffer"))]
        SYS_DISPLAY_PRESENT => nosys(),
        #[cfg(feature = "framebuffer")]
        SYS_DISPLAY_ACQUIRE => sys_display_acquire(frame),
        #[cfg(not(feature = "framebuffer"))]
        SYS_DISPLAY_ACQUIRE => nosys(),
        #[cfg(feature = "framebuffer")]
        SYS_DISPLAY_RELEASE => sys_display_release(frame),
        #[cfg(not(feature = "framebuffer"))]
        SYS_DISPLAY_RELEASE => nosys(),
        _ => {
            UNKNOWN_NR.fetch_add(1, Ordering::Relaxed);
            E_INVALID
        }
    };
    if (nr != SYS_SIGRETURN && nr != SYS_RT_SIGRETURN) || ret != 0 { frame.rax = ret; }
    exit
}

/// 从 ring3 来的故障：终止这个任务，内核继续跑。三件事，顺序有意义：
/// ①`kill_current` 标结束**并登记待回收**——只标 Done 是静默的漏（BACKLOG ⑫）；
/// ②立重调度牌，让同一次异常出口就把 CPU 换给别人——少了它"杀掉"只是一条注释；
/// ③把出口 `iretq` 要回去的 rip 换成内核的落脚页——不改 rip 回内核，是替用户造一个
/// 新的未验证状态；跳进一条内核拥有的 `jmp .` 什么都做不了，只等下一次抢占换下去。
/// `rsp/cs/ss` 保持故障帧原样：那是这个任务自己的用户栈与选择子。论证与现场见 ADR-028。
pub fn park_current(frame: &mut crate::arch::x86_64::trap::TrapFrame) {
    park_fields(&mut frame.rip, &mut frame.rflags, 1);
}

/// 按指定退出码终止当前用户任务并把出口 rip 指到内核落脚页（ADR-869）。
///
/// 与 `park_current` 同一条收尾链，差别只在 `kill_current_code(code)`：
/// 默认终止动作传 `128+signo`，故障杀任务仍传 1，二者都增 `KILLS` 并立重调度牌。
/// 只拿 `rip/rflags` 两个字段是为了不新增 `arch` 类型路径站点（门禁棘轮）。
fn park_fields(rip: &mut u64, rflags: &mut u64, code: u32) {
    park_fields_ex(rip, rflags, code, false);
}

fn park_fields_ex(rip: &mut u64, rflags: &mut u64, code: u32, dumped: bool) {
    KILLS.fetch_add(1, Ordering::Relaxed);
    if dumped {
        crate::sched::kill_current_dumped_code(code);
    } else {
        crate::sched::kill_current_code(code);
    }
    crate::sched::mark_need(crate::arch::x86_64::cpu::self_slot());
    let tramp = match TRAMP.load(Ordering::Acquire) {
        0 => {
            // 走到这里说明有用户任务在跑却没有落脚页——`init()` / `load()` 两条入口
            // 都先建它，所以这一刻只能是内核自己的不变量破了。按原样返回会把整机拖进
            // 故障风暴（那就是 §9.2 说的"一个用户的错变成整台机器的错"），
            // 所以宁可在这里停机并说清楚缺的是哪一格。
            crate::log_fatal!("user: kill 没有落脚页（trampoline 没建起来）rip={:#x}", *rip);
            crate::exit::finish(crate::exit::Code::ExceptionFatal);
            #[allow(unreachable_code)]
            return;
        }
        t => t,
    };
    *rip = tramp;
    // **IF 由 CPU 的窗口决定，不是由这张帧自己决定**（ADR-021），而这条出口走的是
    // 异常桩的 `iretq`，**不经过 `if_patch`**——所以这里必须自己按 `CPU_IF` 写对。
    // 写错的下场是实测过的：留给用户态 IF=0，那个被标结束的任务就在 `jmp .` 里关着中断
    // 死转，本 CPU 再也没有 tick，启动上下文永远回不来（整机判成"挂死"，一条读数都拿不到）。
    *rflags = if crate::arch::x86_64::apic::interrupts_enabled(crate::arch::x86_64::cpu::self_slot()) {
        0x2 | RFLAGS_IF
    } else {
        0x2
    };
}


/// **`SYS_EXIT` 的「不返回用户态」收尾**（ADR-236）。
///
/// ## 为什么需要它
///
/// `Action::Exit` 原来只调 `exit_current(cpu)`，那是「标结束 + 立牌」，
/// **然后返回**。`iretq` 把用户态恢复回去，探针继续 `loop { SYS_EXIT }`。
///
/// 而槽已经被标成 `Free`/`Done` ⇒ 下一个抢占点换人后，`reap` 看到
/// 「`Free` 且 `gi != cur`」就回收它 —— **撤掉它还在用的页**。
/// 实测（ADR-228~234）：`t_fs_open_ring3` 约 1/7 失败，`reap` 回收的 `gi`
/// 与探针的 `gi` 完全相同。
///
/// ## 做法
///
/// 与 `park_current` 同形：把 `frame.rip` 指向内核落脚页（`jmp .`），
/// 让这个任务**不再回到用户态**，只等下一次抢占被换下。
///
/// **与 `park_current` 的两点差别**：
///
/// 1. 不调 `kill_current`（它会把退出码写成 1），退出码已由 `SYS_EXIT` 自记；
/// 2. 不增 `KILLS`（那不是「被杀」）。
pub fn exit_park(frame: &mut crate::arch::x86_64::trap::TrapFrame) {
    crate::sched::exit_current(crate::arch::x86_64::cpu::self_slot());
    let tramp = match TRAMP.load(Ordering::Acquire) {
        0 => {
            // 与 `park_current` 同一条理由：没有落脚页就是内核不变量破了。
            crate::log_fatal!("user: exit 没有落脚页（trampoline 没建起来）rip={:#x}", frame.rip);
            crate::exit::finish(crate::exit::Code::ExceptionFatal);
            #[allow(unreachable_code)]
            return;
        }
        t => t,
    };
    frame.rip = tramp;
    // IF 按 `CPU_IF` 写对（同 `park_current`：这条出口不经过 `if_patch`）。
    frame.rflags = if crate::arch::x86_64::apic::interrupts_enabled(crate::arch::x86_64::cpu::self_slot()) {
        0x2 | RFLAGS_IF
    } else {
        0x2
    };
}

// ------------------------------------------------------------ M4-2：按容器加载
//
/// 一次加载的产物：入口、可写段的起点（结果槽就在那一页的开头）、装了多少页与用户栈顶。
pub struct Loaded {
    pub entry: u64,
    /// 第一个可写段的页基址。`.slots` 是它的第一页开头，而魔数会证明这一点
    ///（`KT_ELF_LOAD` 先把魔数读回来再按固定偏移取结果——不靠"我记得链接脚本怎么排的"）。
    pub data_va: u64,
    pub stack_top: u64,
    pub segs: usize,
    pub pages: u64,
    /// 镜像占的跨度：`[image_lo, image_hi)`。判据用它证明"固定段确实待在镜像区里"，
    /// 而不是只相信"装载成功了"（成功也可能是因为脚手架那次没先跑）。
    pub image_lo: u64,
    pub image_hi: u64,
    /// 这些页的**所有权**，交给 `sched::spawn_user` 之后由任务带着；
    /// 任务结束时由 `sched::reap` 释放（解映射 + 归还页框 + 放手 VA 保留，§6.3 R13）。
    pub owned: crate::sched::OwnedSet,
}

/// 用户指针的校验结果。**每一条都是一次明确的拒绝**，不是一个"大概不行"。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PtrError {
    /// 地址不在低半区（内核地址空间）——传这种东西进来就是想让内核替它读自己的内存
    NotUserRange,
    /// 整条页表链走完某一级的 P 位是 0（`effective_flags` 给 None）
    NotMapped,
    /// 生效位里没有 U/S=1：这一页是内核页，用户态读不到，内核也不该替它读
    NotSharedWithUser,
    /// 往**不可写**的用户页里写。`copy_to_user` 专用：读只需要"在 + 对用户开放"，
    /// 写还要那一页真的可写——否则就是内核替用户绕过 W^X（§6.4）。
    NotWritable,
    /// 一次拷贝超过 `COPY_MAX`。这是**容量**边界，不是"跨页"边界（跨页从 M4-3 第二段起是支持的）
    TooLong,
}

impl PtrError {
    pub fn describe(e: PtrError) -> &'static str {
        match e {
            PtrError::NotUserRange => "地址不在用户半区",
            PtrError::NotMapped => "页表链没走完（没映射）",
            PtrError::NotSharedWithUser => "这一页没对用户开放（U/S=0）",
            PtrError::NotWritable => "往不可写的用户页里写",
            PtrError::TooLong => "一次拷贝超过 COPY_MAX",
        }
    }
}

/// 校验失败 → ABI 返回值。**两个缓冲区调用共用这一个函数**：
/// "回哪个号"是一条规则，而这条规则今天已经因为"写在两处、只改了一处"错过一次
///（BACKLOG 的 ⑧：P5 的分流我只加在出口记账，漏了换出路径，总数只差 1 看不出来）。
pub fn ptr_err_to_ret(e: PtrError) -> u64 {
    match e {
        // 长度超限与地址坏掉分开回：调用方对这两种的处置方向不一样（见 `AbiError::TooLong`）
        PtrError::TooLong => E_TOO_LONG,
        _ => E_FAULT,
    }
}

/// 一次拷贝的上限（也是内核侧那块定长暂存的大小）。
///
/// 为什么是定长而不是"调用方给多少就开多少"：本内核的分配器上限是 `heap::LARGE_MAX = 2048`，
/// 而系统调用的 `len` 是**用户给的数**。"按外部输入的大小开缓冲"这条写法 M4-2 已经踩过一次
/// （`HELLO_ELF.to_vec()` → 串口只剩一行 `kernel panic at .../alloc.rs`，判定 39）。
/// 所以这里要么明确拒绝（`TooLong`），要么用这块静态暂存——两条都不给用户开"用一个数打死内核"的门。
pub const COPY_MAX: usize = 4096;

/// 内核侧的定长暂存。**只在 `with_vmm_lock` 里面碰**，所以跨 CPU 的串行化由那把锁给出；
/// 不用 `Vec` 的理由同 `COPY_MAX`。
///
/// 以前这是本文件私有的一份 `UnsafeCell<[u8; COPY_MAX]>` + `unsafe impl Sync`，与
/// `main` 的 `BOOT_PKG_BUF`、`update_gate` 的 `TUF_REGION`、ktest 的两份夹具缓冲是
/// 同一个形状的第五遍写法。ADR-760 第二十六片把它收进 `crate::scratch::Scratch`，
/// 本文件是最后一个迁过来的（第四十一片）：`&mut` 只能从 `with` 的闭包里拿到，
/// "借用不出本次调用"从注释变成编译器检查。
static SCRATCH: crate::scratch::Scratch<[u8; COPY_MAX]> =
    crate::scratch::Scratch::new([0u8; COPY_MAX]);

/// 取那块暂存。**被占用只可能是重入** —— 三个调用点整段都在 `with_vmm_lock` 里，
/// 跨 CPU 已由那把锁串行化，剩下唯一可能是本文件自己重入了自己。这种情况不该编一个
/// `PtrError` 返回（那一档叫"用户传错了"，这里叫"内核写错了"），直接停机。
fn with_scratch<R>(f: impl FnOnce(&mut [u8; COPY_MAX]) -> R) -> R {
    // 不用 `log_fatal!` + `exit::finish`：见 `init` 里那段——`sched -> diagnostics` 是
    // ADR-044 棘轮上的环内边，只许减不许增。panic 在本 crate 里同样以 39 停机。
    SCRATCH.with(f).expect("COPY_MAX 暂存被重入")
}

/// 逐页校验 `[va, va+len)` 能不能被内核访问。三点不显然：
/// 判据用 `mm::effective_flags`（整条链相与之后的生效位）而不是 `is_mapped`（ADR-026 的教训）；
/// 读不检查 X/W，写额外要求可写；跨页要**每一页各自校验**而不是只看第一页。
/// 全部页的校验与后面的拷贝必须在同一次持锁期内完成，否则第二页的结论在拷贝之前就过期。见 §10.3.1。
fn validate_range(va: u64, len: u64, need_write: bool) -> Result<(), PtrError> {
    let end = va.checked_add(len).ok_or(PtrError::NotUserRange)?;
    if va >= elf::USER_VA_TOP || end > elf::USER_VA_TOP {
        return Err(PtrError::NotUserRange);
    }
    let pg = mm::PAGE as u64;
    let mut page = va / pg * pg;
    while page < end {
        let eff = mm::current_effective_flags(page).ok_or(PtrError::NotMapped)?;
        if !eff.user {
            return Err(PtrError::NotSharedWithUser);
        }
        if need_write && !eff.writable {
            return Err(PtrError::NotWritable);
        }
        page += pg;
    }
    Ok(())
}

/// 用户 → 内核：一次持锁、一段窗口、逐页搬。`Ok(n)` 的 `n` 是**实际搬成的字节数**——
/// `n < len` 只有一种成因：窗口里故障并被恢复路径接住（`trap::COPY_RECOVERED` 数着这件事）。
/// 部分长度不折成 `Err`："半页进了内核"与"一页都没进"是两种结果，藏进错误码就是把区别丢掉。
/// **校验与拷贝在同一次持锁期内**是这一层真正修的东西：上一版是锁外校验、锁内读，
/// 而注释承诺的恰好相反（BACKLOG ⑮"注释在承诺代码没做的事"）。
/// `VMM` 锁是关中断的 guard，所以"窗口里 IF=0"是持锁的推论而不是自觉。详见 §10.3.1。
pub fn copy_from_user(va: u64, dst: &mut [u8]) -> Result<usize, PtrError> {
    if dst.len() > COPY_MAX {
        return Err(PtrError::TooLong);
    }
    // 校验在锁*里面*：见函数头那句"校验与拷贝必须在同一次持锁期内"
    mm::with_vmm_lock(|| {
        validate_range(va, dst.len() as u64, false)?;
        let mut done = 0usize;
        while done < dst.len() {
            let at = va + done as u64;
            // 这一页里还剩多少字节 —— `rep movsb` 一次只跨一页，故障与部分长度才好归因
            let room = (mm::PAGE as u64 - at % mm::PAGE as u64) as usize;
            let want = room.min(dst.len() - done);
            let got = unsafe { ucopy_from(dst.as_mut_ptr().add(done), at as *const u8, want) };
            done += got;
            if got < want {
                break;
            }
        }
        Ok(done)
    })
}

/// 内核 → 用户。方向反过来，多要求一条：目标页必须**可写**。
/// SAFETY 与持锁纪律同 `copy_from_user`。
pub fn copy_to_user(src: &[u8], va: u64) -> Result<usize, PtrError> {
    if src.len() > COPY_MAX {
        return Err(PtrError::TooLong);
    }
    mm::with_vmm_lock(|| copy_to_user_locked(src, va))
}

// 调用方持 VMM；校验与拷贝之间不能让目标映射被撤销。
fn copy_to_user_locked(src: &[u8], va: u64) -> Result<usize, PtrError> {
    validate_range(va, src.len() as u64, true)?;
    let mut done = 0usize;
    while done < src.len() {
        let at = va + done as u64;
        let room = (mm::PAGE as u64 - at % mm::PAGE as u64) as usize;
        let want = room.min(src.len() - done);
        let got = unsafe { ucopy_to(at as *mut u8, src.as_ptr().add(done), want) };
        done += got;
        if got < want {
            break;
        }
    }
    Ok(done)
}

/// 内核 → 用户，**按指定 AS** 写（ADR-175 §八 未决 3 的补做）。
///
/// 与读方向的 `copy_from_user_in` 同一条路（走物理地址、不切 CR3），
/// 但有**三点差别**：
///
/// 1. **多一条校验**：目标页必须 `eff.writable`。读只要「在 + 对用户开放」，
///    写还要那一页真的可写——否则就是内核替用户绕过 W^X（§6.4）。
/// 2. 写的是 HHDM 别名（内核页，U/S=0，SMAP 不管）。
/// 3. **整段在 VMM 锁里**：校验说「可写」与真去写之间不能有窗口，
///    否则另一颗 CPU 可以在这中间撤销映射或改 W 位。
///
/// **用 `_locked` 版的两个查询**：外层已持 VMM 锁，自取锁那版会撞
/// 「重入获取 rank=20」（BACKLOG §466 踩过两次）。
///
/// **页内偏移自己加**：`phys_of_in` 返回页基址（`entry & ADDR_MASK` 只有页框号），
/// 漏了它会「第一个字节对、后面全错」（§466 修过同样的错）。
pub fn copy_to_user_in(aslot: u16, va: u64, src: &[u8]) -> Result<usize, PtrError> {
    if src.len() > COPY_MAX {
        return Err(PtrError::TooLong);
    }
    let end = va.checked_add(src.len() as u64).ok_or(PtrError::NotUserRange)?;
    if va >= elf::USER_VA_TOP || end > elf::USER_VA_TOP {
        return Err(PtrError::NotUserRange);
    }
    mm::with_vmm_lock(|| {
        let root = mm::aspace_root_locked(aslot).ok_or(PtrError::NotMapped)?;
        let pg = mm::PAGE as u64;
        let mut done = 0usize;
        while done < src.len() {
            let at = va + done as u64;
            let page = at / pg * pg;
            let eff =
                mm::aspace_effective_flags_locked(aslot, page).ok_or(PtrError::NotMapped)?;
            if !eff.user {
                return Err(PtrError::NotSharedWithUser);
            }
            // **写方向独有的那一条**：目标页必须可写。
            if !eff.writable {
                return Err(PtrError::NotWritable);
            }
            let pa = mm::phys_of_in(root, at).ok_or(PtrError::NotMapped)?;
            // SAFETY: `pa` 由 `phys_of_in` 从**那台 AS 的页表**翻译得出；
            // 上面 `aspace_effective_flags_locked` 已确认那一页 present、对用户开放、
            // **且可写**；`via_hhdm` 给出的是该物理帧的内核别名（U/S=0，SMAP 不管）；
            // `at % pg` 保证不越出页边界。校验与写在同一次持锁期内。
            unsafe {
                let kva = mm::PhysAddr(pa + (at % pg)).via_hhdm();
                core::ptr::write_volatile(kva.0 as *mut u8, src[done]);
            }
            done += 1;
        }
        Ok(done)
    })
}

/// `SYS_POKE_BUF` 写进用户缓冲区的模式：`j` 是**这次拷贝内的字节序号**，不是绝对地址。
/// 两边（内核与用户程序）各自独立实现同一个函数，跨页拷贝是否逐字节准确就由它证明。
pub fn poke_pattern(j: usize) -> u8 {
    0xA5 ^ (j as u8)
}

/// 内核 → 用户的一段模式写。与 `copy_into_scratch` 同一套持锁纪律：
/// 暂存的 `&mut` 在锁*里面*造，校验与写在同一次持锁期内。
pub fn poke_pattern_into(va: u64, len: usize) -> Result<usize, PtrError> {
    if len > COPY_MAX {
        // **明确拒绝，不悄悄截短**：用户要求 8 KiB 而内核只写 4 KiB，程序核对字节时会看见
        // "后半段没写"，那读起来像拷贝坏了，而真相是这次调用被截了。长度是用户给的数，
        // 所以它的上限必须是**拒绝**而不是"取小"（§10.3）。
        return Err(PtrError::TooLong);
    }
    mm::with_vmm_lock(|| {
        validate_range(va, len as u64, true)?;
        with_scratch(|buf| -> Result<usize, PtrError> {
            for (j, b) in buf[..len].iter_mut().enumerate() {
                *b = poke_pattern(j);
            }
            let mut done = 0usize;
            while done < len {
                let at = va + done as u64;
                let room = (mm::PAGE as u64 - at % mm::PAGE as u64) as usize;
                let want = room.min(len - done);
                let got = unsafe { ucopy_to(at as *mut u8, buf.as_ptr().add(done), want) };
                done += got;
                if got < want {
                    break;
                }
            }
            Ok(done)
        })
    })
}

/// 用例的第二台仪器：同一个 FNV-1a，跑在**期望的**模式上。
/// 内核那边算的是"我实际看到了什么"，这里算的是"我应该看到什么"；
/// 两个数相等才叫跨页读逐字节准确——只看返回的字节数 `n` 是看不出内容的。
pub fn fnv1a_over_pattern(len: usize, f: impl Fn(usize) -> u8) -> u64 {
    let mut sum: u64 = 0xcbf2_9ce4_8422_2325;
    for j in 0..len {
        sum ^= f(j) as u64;
        sum = sum.wrapping_mul(0x100_0000_01b3);
    }
    sum
}

/// 把用户内存读进内核的静态暂存，并返回它的 FNV-1a 校验和。
/// 两个用途：系统调用 `SYS_PEEK_BUF` 递给用户一个"内核确实看到了什么"的数，
/// 以及用例自己拿同一份期望值算一遍作**第二台仪器**（拷贝是不是逐字节准确，
/// 只看返回值是看不出来的）。
///
/// 那块静态只在**这一次持锁期内**被取用（`&mut` 由 `with_scratch` 在锁*里面*借出，
/// 不是借好再进锁）；现在这条约束由 `Scratch::with` 强制执行，不再只是注释。
pub fn copy_into_scratch(va: u64, len: usize) -> Result<(usize, u64), PtrError> {
    if len > COPY_MAX {
        return Err(PtrError::TooLong);
    }
    mm::with_vmm_lock(|| {
        validate_range(va, len as u64, false)?;
        with_scratch(|buf| -> Result<(usize, u64), PtrError> {
            let mut done = 0usize;
            while done < len {
                let at = va + done as u64;
                let room = (mm::PAGE as u64 - at % mm::PAGE as u64) as usize;
                let want = room.min(len - done);
                let got = unsafe { ucopy_from(buf.as_mut_ptr().add(done), at as *const u8, want) };
                done += got;
                if got < want {
                    break;
                }
            }
            let mut sum: u64 = 0xcbf2_9ce4_8422_2325;
            for b in buf[..done].iter() {
                sum ^= *b as u64;
                sum = sum.wrapping_mul(0x100_0000_01b3);
            }
            Ok((done, sum))
        })
    })
}

/// **只走恢复路径**的探针：跳过校验，直接从 `va` 读 `len` 字节进暂存，返回搬成的字节数。
/// 恢复机器必须能被证明存在过，否则它就是一条没有证据的分支；而真路径在校验阶段就拒绝了，轮不到它。
/// 与 `trap::probe_page_fault` 同地位、同约束：**只有用例调它**。见 §10.3.1 与 BACKLOG ⑰。
pub fn probe_copy_from(va: u64, len: usize) -> usize {
    let len = len.min(COPY_MAX);
    mm::with_vmm_lock(|| with_scratch(|buf| unsafe { ucopy_from(buf.as_mut_ptr(), va as *const u8, len) }))
}

/// 从用户内存读一个 `u64`：**校验 → 持 VMM 锁 → 开 SMAP 窗口 → 读 → 立刻关窗口**。
///
/// 它就是 `copy_from_user` 的 8 字节特例（同一份窗口代码，见 `ucopy_from` 那条注释：
/// AC 位的开关动作必须和 `read_slot`/拷贝用的是**同一份**）。
///
/// SAFETY: 见 `copy_from_user`。
pub fn peek_u64(va: u64) -> Result<u64, PtrError> {
    let mut b = [0u8; 8];
    if copy_from_user(va, &mut b)? != 8 {
        // 校验都过了还搬不满，只剩"中途故障被接住了"这一种解释。对 8 字节的读取来说
        // 没有"部分有用"这回事，所以直接报没映射，而不是发明第三种错误码。
        return Err(PtrError::NotMapped);
    }
    Ok(u64::from_le_bytes(b))
}

/// 本 CPU 现在的 AC 位（SMAP 窗口是否开着）。**这是一台独立仪器**：
/// 判据不能只信"代码里 clac() 写在最后一行"——那行可能被提前 return 跳过、
/// 也可能被优化顺序挪走。读回真实的 rflags 才算"窗口关上了"这件事被验证过。
pub fn ac_active() -> bool {
    let f: u64;
    // SAFETY: pushfq 压一个标志值再取出，不碰内存语义、不动栈之外的事
    unsafe { core::arch::asm!("pushfq", "pop {}", out(reg) f, options(nomem, preserves_flags)) };
    f & (1 << 18) != 0
}

#[derive(Clone, Copy, Debug)]
pub enum LoadError {
    /// 容器本身没过解析（每条理由由 `elf::describe` 给出）
    Elf(elf::ElfError),
    /// 页框/映射这一层拒绝（`OutOfMemory`、`AlreadyMapped`……）
    Mm(mm::MmError),
    /// 段不在加载器的窗口里。窗口比 `elf::parse` 允许的"低半区"**更窄**，
    /// 这是刻意的：窗口之外、低半区之内的地址会落在**为内核建的页表链**上，
    /// 装用户页就得去放宽共享的上级表项（ADR-026 把这条列为要避免的做法）。
    SegmentOutsideWindow { va: u64, end: u64 },
    /// 固定段落在**动态分配区**里（`>= mm::USER_MMAP_BASE`）。
    ///
    /// 这条与 `VaTaken` 的区别是要点：`VaTaken` 是"这一刻有人占着"（跟顺序有关），
    /// 这一条是"这段地址根本不该由固定镜像来要"（跟顺序无关，分区规则直接拒）。
    /// M4-3 的第一版没有这条，于是同一份容器能不能装上取决于 `.ktests` 段里
    /// 谁先跑——那种"绿与红由链接顺序决定"的判据不能留。
    ImageInDynamicRegion { va: u64, end: u64 },
    /// 段不是从页边界开始。支持它要做"半个页属于这个段、另半个属于那个段"的处理，
    /// 而本版本没有那种处理；明确拒绝而不是悄悄把整页都给出去（那多给了权限）。
    SegmentNotPageAligned { va: u64 },
    /// 目标 VA 落在一条**已登记的保留**里（ADR-721：与「已映射」分开报）。
    ///
    /// 这是「顺序决定红绿」那一族的实际形状：前一个容器还没放手，后一个就来要同一段。
    VaReserved { va: u64, res_base: u64, res_end: u64 },
    /// 目标 VA 在**当前地址空间**里已经映射、且没有覆盖它的保留（防御分支）。
    ///
    /// `map` 直铺不登记保留时才会走到；它说明有人绕过 `reserve_va_at` 铺了页。
    VaMapped { va: u64 },
    /// 目标 VA 不能登记（参数不成立 / 保留表满 / 分配器未就绪）。
    VaTaken { va: u64 },
    /// `elf::parse` 已经保证 `offset + filesz <= 文件长度`，所以取不到这段切片
    /// **只可能是解析器与加载器对同一份字节的判断不一致**。那种不一致必须报出来，
    /// 不能当成"不可能发生"而省掉（§9.2 的一致态度）。
    FileSliceGone { at: u64, len: usize },
}

/// 装页之前的**地址分区**检查（`mm::USER_MMAP_BASE`）。
/// 按**整份镜像的跨度**判而不是逐段判：这条规则是"固定段与动态分配不许抢同一段地址"。
/// 落在动态区 ⇒ `ImageInDynamicRegion`（与运行顺序无关）；窗口外 ⇒ `SegmentOutsideWindow`
/// （那些地址坐在为内核建的页表链上，放宽它就是 ADR-026 要避免的事）。两种失败理由不同，所以分开拒。
/// 病因、现场与负样本：ADR-028、§10.7、BACKLOG ⑪。
fn check_image_span(p: &elf::Program) -> Result<(u64, u64, u64), LoadError> {
    let mut lo = u64::MAX;
    let mut hi = 0u64;
    let mut pages = 0u64;
    for seg in p.segments() {
        if seg.vaddr < mm::USER_VA_BASE || seg.va_end() > mm::USER_VA_TOP {
            return Err(LoadError::SegmentOutsideWindow { va: seg.vaddr, end: seg.va_end() });
        }
        if seg.vaddr >= mm::USER_MMAP_BASE || seg.va_end() > mm::USER_MMAP_BASE {
            return Err(LoadError::ImageInDynamicRegion { va: seg.vaddr, end: seg.va_end() });
        }
        lo = lo.min(seg.vaddr);
        hi = hi.max(seg.va_end());
        pages += (seg.memsz + (mm::PAGE as u64 - 1)) / mm::PAGE as u64;
    }
    if lo == u64::MAX {
        // 一条 PT_LOAD 都没有是解析器的职责（`NoLoadSegment`）；这里不往下算，避免把
        // `lo = u64::MAX` 当成"镜像跨度"报出去。
        return Err(LoadError::Elf(elf::ElfError::NoLoadSegment));
    }
    Ok((lo, hi, pages))
}

/// 按 ELF 容器把程序装进窗口，并配一条用户栈（含 guard）。三条规则决定这段代码的形状：
/// ①逐页流式，**不开段大小的缓冲**（`heap::LARGE_MAX = 2048`，超了当场 39）；
/// ②每页先整页清零再拷文件字节（bss 尾巴必须为 0，新页框也不能把上一个主人的内容交给 ring3）；
/// ③填内容一律经 HHDM，装完叶子不再写（ADR-026 决策一）。
/// 三条的实测现场与各自判据：§10.7 的规则表。
pub fn load(bytes: &[u8]) -> Result<Loaded, LoadError> {
    // 装容器之前先有落脚页：被杀的容器任务往哪儿跳，不能取决于"某条用例是否先跑过"。
    if ensure_trampoline().is_none() {
        return Err(LoadError::Mm(mm::MmError::OutOfMemory));
    }
    let p = elf::parse(bytes).map_err(LoadError::Elf)?;
    let (image_lo, image_hi, image_pages) = check_image_span(&p)?;
    let mut data_va = 0u64;
    // 装出来的每一段都由**要运行它的任务**持有（`spawn_user` 再加一条内核栈）。
    // 之前这里 `forget`，于是 exec/exit 循环会把 `MAX_VA_RESERVATIONS` 吃光，
    // 现场是一句 `L4: VA 保留登记表已满` —— 进程生命周期的问题被报成内核故障。
    let mut owned = crate::sched::OwnedSet::new();

    for seg in p.segments() {
        if seg.vaddr % mm::PAGE as u64 != 0 {
            return Err(LoadError::SegmentNotPageAligned { va: seg.vaddr });
        }
        // 地址分区（窗口 + 镜像区/动态区）已经在 `check_image_span` 里按**整份跨度**判过了，
        // 这里不再逐段重复：重复的两条规则一旦有一边改了，就会出现"跨度合格、单页不合格"
        // 这种只在某条顺序下才成立的形状（M4-3 那次 `VaTaken` 就是"两条规则各管一段地址、
        // 却共用一条前沿"的账，不该再用第二处 `if` 糊起来）。
        let pages = (seg.memsz + (mm::PAGE as u64 - 1)) / mm::PAGE as u64;
        if pages == 0 {
            // 零长度段（`memsz == 0`）不需要映射，也不该登记一段空保留
            continue;
        }
        match mm::reserve_va_at_checked(seg.vaddr, pages as usize) {
            Ok(()) => {}
            Err(mm::VaDenied::Reserved { va, res_base, res_end }) =>
                return Err(LoadError::VaReserved { va, res_base, res_end }),
            Err(mm::VaDenied::Mapped { va }) => return Err(LoadError::VaMapped { va }),
            Err(_) => return Err(LoadError::VaTaken { va: seg.vaddr }),
        }
        // ADR-098：这一段是从**全局**表里占的，关会话时得有人放手 ⇒ 记账。
        let _ = note_va_current(seg.vaddr);
        // 权限按容器给**最小的一组**：可执行 → RX，可写 → RW，其余 → 只读。
        // `elf::parse` 已经排除了 W+X，所以这三个分支互斥。
        let flags = if seg.executable {
            PageFlags::USER_RX
        } else if seg.writable {
            PageFlags::USER_RW
        } else {
            PageFlags::USER_R
        };
        // **一段一次连续分配**（M4 容量欠账的第一条）：页框按"剩余页数里最大的 2 的幂"
        // 贪心切成若干块，一块一条 `Mapping`。为什么是贪心而不是"整段向上取整到 2 的幂"：
        // 向上取整会**多占 VA**——那几页不属于这条段，却已经被这条段的分配吃掉，
        // 下一条段的 `reserve_va_at` 就会撞 `VaTaken`，又变回"顺序决定谁赢"那个形状
        //（ADR-028 的同一条病因换了地方复发）。贪心不多占一页，代价是长段会切成
        // popcount 量级的几块（5 页 = 4+1 两块），仍然远好于"一页一块"。
        // 效果实测：夹具原来 5 页 ⇒ 5 条映射，现在 ⇒ 4 条（`kt` 那行 `released` 是证人）。
        let mut k = 0u64;
        while k < pages {
            // **ADR-370**：块大小必须同时受两个上限约束 ——
            // ① 物理分配器能拿到的 2 的幂（`(pages-k).ilog2()`）；
            // ② `MAX_AS_MAP_PAGES`（`aspace_map_slot` 单次能铺的页数，16）。
            //
            // 原来只看了 ①。shell 涨到 132 KiB（33 页）之后，①给出 order=5（32 页），
            // 而 `map_shared` 的 `frames.len() > MAX_AS_MAP_PAGES` 直接回 `InvalidAddress` ——
            // 表现为 `load_into 失败 内存层拒绝（其它错误码）`，看不出是块太大。
            // 实测：`Mm::InvalidAddress`，段 vaddr=0x100000000 memsz=0x204ee。
            let max_order = (mm::MAX_AS_MAP_PAGES as u64).ilog2() as u8;
            let want = (pages - k).ilog2() as u8;
            let order = if want > max_order { max_order } else { want };
            let block = 1u64 << order;
            let frame = mm::phys_alloc(order, MOD_USER).map_err(LoadError::Mm)?;
            let block_base = frame.base().via_hhdm().0;
            for j in 0..block {
                let page_in_seg = k + j;
                let fill = block_base + j * mm::PAGE as u64;
                let copy = seg
                    .filesz
                    .saturating_sub(page_in_seg * mm::PAGE as u64)
                    .min(mm::PAGE as u64) as usize;
                // SAFETY: `fill` 是刚拿到手的连续页框块里第 j 页在 HHDM 下的别名，恰好一页；
                // 这块帧除了我们没有任何主人（phys_alloc 刚发出来，还没装叶子）
                unsafe { core::ptr::write_bytes(fill as *mut u8, 0, mm::PAGE) };
                if copy > 0 {
                    let at = seg.offset + page_in_seg * mm::PAGE as u64;
                    let src = bytes
                        .get(at as usize..at as usize + copy)
                        .ok_or(LoadError::FileSliceGone { at, len: copy })?;
                    // SAFETY: `src` 是文件缓冲里 `copy` 个字节（上面刚 checked），
                    // 目标是刚清零的那一页内部，`copy <= PAGE`
                    unsafe { core::ptr::copy_nonoverlapping(src.as_ptr(), fill as *mut u8, copy) };
                }
            }
            let m = mm::map(VirtAddr(seg.vaddr + k * mm::PAGE as u64), frame, flags).map_err(LoadError::Mm)?;
            owned.push(m).map_err(LoadError::Mm)?;
            k += block;
        }
        if seg.writable && data_va == 0 {
            data_va = seg.vaddr;
        }
    }

    // 用户栈：**动态区**里取 2 页，低那一页永不映射当 guard（与 `init()` 同一条形状）。
    // 它和镜像分属两段，所以"动态分配把镜像的位置吃掉"这类事在结构上不会发生
    // （见 `mm::USER_MMAP_BASE`——这一刀就是 M4-3 那次 `VaTaken` 换来的）。
    let swin = mm::alloc_user_va_range(2).ok_or(mm::MmError::OutOfMemory).map_err(LoadError::Mm)?;
    // ADR-098：栈那两页（guard + 数据）也是全局保留，一起记上。
    let _ = note_va_current(swin.0);
    if mm::is_mapped(swin.0) {
        return Err(LoadError::VaMapped { va: swin.0 });
    }
    let stack_va = swin.0 + mm::PAGE as u64;
    let sf = mm::phys_alloc(0, MOD_USER).map_err(LoadError::Mm)?;
    // SAFETY: 同 `init()` 里那条——HHDM 别名、恰好一页、还没有别的主人
    unsafe { core::ptr::write_volatile(sf.base().via_hhdm().0 as *mut u64, 0) };
    let m = mm::map(VirtAddr(stack_va), sf, PageFlags::USER_RW).map_err(LoadError::Mm)?;
    owned.push(m).map_err(LoadError::Mm)?;

    Ok(Loaded {
        entry: p.entry,
        data_va,
        stack_top: stack_va + mm::PAGE as u64 - 16,
        segs: p.n,
        pages: image_pages,
        image_lo,
        image_hi,
        owned,
    })
}

/// S4b-1（ADR-082 后续，BACKLOG §231）：把一份真 ELF 装进**指定的子地址空间**。
///
/// **为什么需要它**：`load()` 只往**当前** AS 映射（走 `mm::map`），所以此前所有用户程序
/// 都跑在 boot AS 里；子 AS 那条路只映过 `jmp .` 桩。"权限只从句柄来"要求真 ELF 进子 AS，
/// 这个入口就是那个前置（§231 勘察结论）。
///
/// 与 `load()` 的三点不同，每点都有理由：
/// 1. **不做全局 VA 保留**：`reserve_va_at`/`alloc_user_va_range` 查的是**当前 AS** 的映射与
///    全局登记表，而 ADR-070 A4 明写"同一 VA 在两个 AS 里各自映射互不影响"。
///    子 AS 的镜像 VA 由 ELF 自己指定，冲突在**那棵树**里判（`aspace_map_slot` 的 `AlreadyMapped`）。
/// 2. **逐段走 `aspace_map_slot`**：它按槽号核 `used`、在那棵 PML4 里铺叶子，返回 `AspaceMapping`
///    （不拥有帧，Drop 里 `frame_put`），所以 `OwnedSet` 用 `push_asmap` 收。
/// 3. **栈 VA 固定从 `USER_MMAP_BASE` 起**：子 AS 没有自己的动态区分配器，
///    而镜像按设计落在 `[USER_VA_BASE, USER_MMAP_BASE)`，所以动态区第一段不会与镜像撞。
///    低那一页永不映射当 guard（与 `load()` 同形状）。
///
/// 失败不留半截：已铺的映射都在 `owned` 里，调用方丢弃它即逐条 Drop 退还。
pub fn load_into(aslot: u16, bytes: &[u8]) -> Result<Loaded, LoadError> {
    let p = elf::parse(bytes).map_err(LoadError::Elf)?;
    let (image_lo, image_hi, image_pages) = check_image_span(&p)?;
    let mut data_va = 0u64;
    let mut owned = crate::sched::OwnedSet::new();

    for seg in p.segments() {
        if seg.vaddr % mm::PAGE as u64 != 0 {
            return Err(LoadError::SegmentNotPageAligned { va: seg.vaddr });
        }
        let pages = (seg.memsz + (mm::PAGE as u64) - 1) / mm::PAGE as u64;
        if pages == 0 {
            continue;
        }
        let flags = if seg.executable {
            PageFlags::USER_RX
        } else if seg.writable {
            PageFlags::USER_RW
        } else {
            PageFlags::USER_R
        };
        let mut k = 0u64;
        while k < pages {
            // **ADR-370**：块大小必须同时受两个上限约束 ——
            // ① 物理分配器能拿到的 2 的幂（`(pages-k).ilog2()`）；
            // ② `MAX_AS_MAP_PAGES`（`aspace_map_slot` 单次能铺的页数，16）。
            //
            // 原来只看了 ①。shell 涨到 132 KiB（33 页）之后，①给出 order=5（32 页），
            // 而 `map_shared` 的 `frames.len() > MAX_AS_MAP_PAGES` 直接回 `InvalidAddress` ——
            // 表现为 `load_into 失败 内存层拒绝（其它错误码）`，看不出是块太大。
            // 实测：`Mm::InvalidAddress`，段 vaddr=0x100000000 memsz=0x204ee。
            let max_order = (mm::MAX_AS_MAP_PAGES as u64).ilog2() as u8;
            let want = (pages - k).ilog2() as u8;
            let order = if want > max_order { max_order } else { want };
            let block = 1u64 << order;
            let frame = mm::phys_alloc(order, MOD_USER).map_err(LoadError::Mm)?;
            let block_base = frame.base().via_hhdm().0;
            let mut pas: [u64; 64] = [0; 64];
            if block as usize > pas.len() {
                return Err(LoadError::Mm(mm::MmError::Unsupported));
            }
            for j in 0..block {
                let page_in_seg = k + j;
                let fill = block_base + j * mm::PAGE as u64;
                let copy = seg
                    .filesz
                    .saturating_sub(page_in_seg * mm::PAGE as u64)
                    .min(mm::PAGE as u64) as usize;
                // SAFETY: `fill` 是刚拿到手的连续页框块里第 j 页的 HHDM 别名，恰好一页；
                // 这块帧除了我们没有别的主人（phys_alloc 刚发出来，还没装叶子）。
                unsafe { core::ptr::write_bytes(fill as *mut u8, 0, mm::PAGE) };
                if copy > 0 {
                    let at = seg.offset + page_in_seg * mm::PAGE as u64;
                    let src = bytes
                        .get(at as usize..at as usize + copy)
                        .ok_or(LoadError::FileSliceGone { at, len: copy })?;
                    // SAFETY: src 是文件缓冲里刚 checked 的 copy 字节，目标是刚清零那一页内部。
                    unsafe { core::ptr::copy_nonoverlapping(src.as_ptr(), fill as *mut u8, copy) };
                }
                // `aspace_map_slot` 收的是**帧号**不是物理地址（它自己乘 PAGE，见 mm.rs 的
                // `f * PAGE`）。传 PA 进去不会报错：叶子会指向 PA*4096 那个不存在的帧，
                // 而 `frame_get` 还会拿它当下标越界写 FrameInfo 数组（S5c 实测两件事都发生了）。
                pas[j as usize] = frame.base().0 / mm::PAGE as u64 + j;
            }
            let m = mm::aspace_map_slot(
                aslot,
                &pas[..block as usize],
                VirtAddr(seg.vaddr + k * mm::PAGE as u64),
                flags,
                MOD_USER,
            )
            .map_err(LoadError::Mm)?;
            owned.push_asmap(m).map_err(LoadError::Mm)?;
            k += block;
        }
        if seg.writable && data_va == 0 {
            data_va = seg.vaddr;
        }
    }

    // 用户栈：动态区第一段起 3 页数据 + guard（第一页永不映射）。
    // **从 1 页涨到 3 页**（ADR-137 续实测）：shell 43.9 KB 后
    // `dispatch → cmd_run → elf::parse` 的帧深把一页栈穿出
    // （rip/cr2=0x100103000 栈区取指，err=0x15）——与 load() 同一轮的事故。
    // aspace_map_slot 逐页映射；guard 页永远不映射，判据形状不变。
    let stack_va = mm::USER_MMAP_BASE + 7 * mm::PAGE as u64;
    // **栈一次块分配 + 一次 AsMap**（adopt_asmaps 的预检是
    // child.owned.count() + n > MAX_OWNED；栈拆单页条目撞上限 ⇒ 16 号回 -6）。
    let stack_frames = mm::phys_alloc(3, MOD_USER).map_err(LoadError::Mm)?;
    // SAFETY: HHDM 别名，恰好 8 页、没有别的主人（phys_alloc 刚发）。
    // 清零整块（栈上不能留别的任务的残字）;这是原单页循环里 write_volatile 清零的替代。
    unsafe { core::ptr::write_bytes(stack_frames.base().via_hhdm().0 as *mut u8, 0, 8 * mm::PAGE) };
    let mut pas: [u64; 8] = [0; 8];
    for j in 0..7u64 {
        pas[j as usize] = stack_frames.base().0 / mm::PAGE as u64 + j;
    }
    let m = mm::aspace_map_slot(aslot, &pas[..7],
        VirtAddr(stack_va - 6 * mm::PAGE as u64), PageFlags::USER_RW, MOD_USER)
        .map_err(LoadError::Mm)?;
    owned.push_asmap(m).map_err(LoadError::Mm)?;

    Ok(Loaded {
        entry: p.entry,
        data_va,
        stack_top: stack_va - 16,
        segs: p.n,
        pages: image_pages,
        image_lo,
        image_hi,
        owned,
    })
}

/// 内核开 SMAP 窗口读用户页里的**任意**一个 VA（`read_slot` 的通用版，
/// 容器加载出来的程序槽位地址不固定，所以按 VA 而不是按段内偏移）。
///
/// 走 `peek_u64` ⇒ 每一次这样的读都带"逐页校验 + 一次持锁 + 可恢复窗口"。
/// 读不出来就是 `None`，并把理由留下：调用方是用例，`None` 与"读到了 0"必须能分开，
/// 而只有日志能把"为什么没读到"说清楚。
/// 用户 → 内核，**按指定 AS** 读（ADR-175）。
///
/// ## 为什么需要它
///
/// `copy_from_user` 走 `mm::current_effective_flags`，而它读的是**当前 CR3**。
/// 用例跑在**内核上下文**里，CR3 是内核页表；用户容器的映射在容器自己的 AS 里
/// ⇒ 读不到。实测（BACKLOG §461）整链里 7 次 `读用户页被拒`，两个地址组
/// （`elfdisk` 的数据段、`fs-open` 探针的数据段），后果是
/// `sdkdemo: 读得到=false` 与 `fs-open-ring3: 不成立 done 哨兵`。
///
/// 间歇性的成因：用例与容器**同在一个 CPU 上轮转**——容器跑时 CR3 是容器的
/// （读得到），用例跑时是内核的（读不到）。落在哪一侧取决于 tick。
///
/// ## 怎么读（走物理地址，不切 CR3）
///
/// Linux 的 `access_process_vm` 对这件事的说法是一句话：
/// **Do not walk the page table directly, use get_user_pages** ——
/// 拿到页框再经 direct map 访问。这里照同一条路：
///
///     aslot → aspace_root → phys_of_in(root, va) → via_hhdm() → 读
///
/// **不切 CR3**：切了要处理 TLB shootdown、要保证持锁期不被打断，
/// 而且在 PTI 下还要走 shadow PGD。只为读几个字节不值得。
///
/// ## 为什么不需要 stac/clac
///
/// HHDM 别名是**内核页**（U/S=0），SMAP 不拦内核页。读的是「那台 AS 的物理页
/// 经 direct map 的别名」，**不是用户映射本身**。
///
/// **但这是唯一一条不经 stac/clac 读用户内存的路径**，所以：
/// - 校验**不跳过**：仍逐页问 `aspace_effective_flags`，必须是用户页；
/// - 它已登记进 `docs/security/unsafe-whitelist.toml`（U4），
///   理由与地址范围写在那里，改这里要同步改那边。
pub fn copy_from_user_in(aslot: u16, va: u64, dst: &mut [u8]) -> Result<usize, PtrError> {
    if dst.len() > COPY_MAX {
        return Err(PtrError::TooLong);
    }
    let end = va.checked_add(dst.len() as u64).ok_or(PtrError::NotUserRange)?;
    if va >= elf::USER_VA_TOP || end > elf::USER_VA_TOP {
        return Err(PtrError::NotUserRange);
    }
    // **取根、校验、翻译、读全在同一次持锁期里**（与 `copy_from_user` 同一条纪律）。
    //
    // 不这样的话，「校验说这一页对用户开放」与「按翻译出来的帧去读」之间有一个窗口：
    // 另一颗 CPU 可以在这中间 `aspace_destroy` 并归还帧，于是读到的是**已被复用的
    // 物理内存**——那是把别人的数据当这个容器的数据交出去。
    //
    // 用 `aspace_root_locked` 而不是 `aspace_root`：后者自己取锁，
    // 而 `VMM_LOCK` 是 rank 锁、不可重入，外层再包会撞「重入获取 rank=20」。
    mm::with_vmm_lock(|| {
        let root = mm::aspace_root_locked(aslot).ok_or(PtrError::NotMapped)?;
        let pg = mm::PAGE as u64;
        let mut done = 0usize;
        while done < dst.len() {
            let at = va + done as u64;
            let page = at / pg * pg;
            // 校验与 `copy_from_user` 同一条规则，只是问的是**那台 AS**。
            // **必须用 `_locked` 版**：外层已持 VMM 锁，而自取锁的那版会撞
            // 「重入获取 rank=20」（BACKLOG §466 实测崩在 L4 sync）。
            let eff =
                mm::aspace_effective_flags_locked(aslot, page).ok_or(PtrError::NotMapped)?;
            if !eff.user {
                return Err(PtrError::NotSharedWithUser);
            }
            let pa = mm::phys_of_in(root, at).ok_or(PtrError::NotMapped)?;
            // **`phys_of_in` 返回的是页基址，不是精确地址**（`mm.rs:1617` 的
            // `entry & ADDR_MASK` 只有页框号）。所以页内偏移要自己加。
            //
            // 漏这一步的症状很隐蔽（实测）：读 `va=0x100001000` 期望
            // `0xa701020304050607`，实际得到 `0xa7a7a7a7a7a7a7a7`——
            // **第一个字节对、后面 7 个错**，因为 8 个字节全落在页基址那一格。
            //
            // 不改 `phys_of_in` 的语义：它被 ADR-066 的「翻译等价」仪器依赖
            // （注释写「返回 4 KiB 页的物理基址」）。在调用侧加偏移改动更小。
            // SAFETY: `pa` 由 `phys_of_in` 从**那台 AS 的页表**翻译得出，
            // 而上面 `aspace_effective_flags_locked` 已确认那一页 present 且对用户开放；
            // `via_hhdm` 给出的是该物理帧的内核别名（U/S=0，SMAP 不管），
            // `at % pg` 保证不越出页边界。
            // 校验与读在**同一次持锁期**内，所以「校验后帧被回收」那个窗口不存在。
            let b = unsafe {
                let kva = mm::PhysAddr(pa + (at % pg)).via_hhdm();
                core::ptr::read_volatile(kva.0 as *const u8)
            };
            dst[done] = b;
            done += 1;
        }
        Ok(done)
    })
}

/// 从**指定 AS** 读一个 `u64`（ADR-175）。与 `read_at` 的关系见 `copy_from_user_in`。
///
/// **跨 AS 读应该用这个，不是 `read_at`。** 今天出错的正是「两套并存、用的人选错」。
pub fn read_at_in(aslot: u16, va: u64) -> Option<u64> {
    let mut b = [0u8; 8];
    match copy_from_user_in(aslot, va, &mut b) {
        Ok(8) => Some(u64::from_le_bytes(b)),
        Ok(_) => {
            // 校验都过了还搬不满，只剩「中途故障被接住了」这一种解释。
            crate::log_info!("abi: 按AS读不满 aslot={} va={:#x}", aslot, va);
            None
        }
        Err(e) => {
            crate::log_info!(
                "abi: 按AS读被拒 aslot={} va={:#x} —— {}",
                aslot,
                va,
                PtrError::describe(e)
            );
            None
        }
    }
}

/// 这条日志的**上界**（§486）。
///
/// ## 为什么必须有上界（一次实测的自激）
///
/// `read_at` 会被**循环**调用：`fs_open` 的 `slot()` 每轮读 5 个格，
/// 而窗口内循环了 5413 轮。失败时每格打一行 ⇒ **2561 行**。
/// 每行约 150 字节、115200 8N1 下约 **13 ms/行** ⇒ **33 秒**，
/// 而那个窗口只有 **0.5 秒**。
///
/// **于是失败路径把自己锁死**：
///
///     读失败 → 打一行(13ms) → 探针拿不到 CPU → 更读失败 → 更多日志
///
/// 判据被自己的诊断输出淹死了。实测（`run-9794`）：失败跑 2561 行、成功跑 **1 行**。
///
/// ## 为什么是「上限」而不是「删掉」
///
/// 前几行仍然要打：它是「为什么读不到」的唯一现场（`NotMapped` / `NotSharedWithUser` /
/// `NotUserRange` 三种成因的处置方向完全不同）。**无界**才是问题，有界不是。
///
/// 上限取 8：一次失败调用链里前 8 格足够说明成因，之后计数、不再打。
const READ_AT_LOG_MAX: u64 = 8;
static READ_AT_REFUSED: AtomicU64 = AtomicU64::new(0);
// ADR-224：`READ_AT_REFUSED` 的**分类**。五个分开数，因为处置方向完全不同。
static REFUSED_NOT_USER: AtomicU64 = AtomicU64::new(0);
static REFUSED_NOT_MAPPED: AtomicU64 = AtomicU64::new(0);
static REFUSED_NOT_SHARED: AtomicU64 = AtomicU64::new(0);
static REFUSED_NOT_WRITABLE: AtomicU64 = AtomicU64::new(0);
static REFUSED_TOO_LONG: AtomicU64 = AtomicU64::new(0);


pub fn read_at(va: u64) -> Option<u64> {
    match peek_u64(va) {
        Ok(v) => Some(v),
        Err(e) => {
            // 先计数再判要不要打：**计数器永远准确**，日志有上界。
            // 两者分开是刻意的——判据要的是计数，读的人要的是成因。
            //
            // **分类计数**（ADR-224）：只知道「被拒 41613 次」不够 ——
            // 五种成因的处置方向完全不同（见 `PtrError`）。
            // 判据可以直接读分类，不必靠日志前 8 行去猜。
            match e {
                PtrError::NotUserRange => REFUSED_NOT_USER.fetch_add(1, Ordering::Relaxed),
                PtrError::NotMapped => REFUSED_NOT_MAPPED.fetch_add(1, Ordering::Relaxed),
                PtrError::NotSharedWithUser => REFUSED_NOT_SHARED.fetch_add(1, Ordering::Relaxed),
                PtrError::NotWritable => REFUSED_NOT_WRITABLE.fetch_add(1, Ordering::Relaxed),
                PtrError::TooLong => REFUSED_TOO_LONG.fetch_add(1, Ordering::Relaxed),
            };
            let n = READ_AT_REFUSED.fetch_add(1, Ordering::Relaxed) + 1;
            if n <= READ_AT_LOG_MAX {
                crate::log_info!("abi: 读用户页被拒 va={va:#x} —— {}", PtrError::describe(e));
            } else if n == READ_AT_LOG_MAX + 1 {
                crate::log_warn!(
                    "abi: 读用户页被拒已超过 {} 次，之后只计数不再打（避免日志把自己刷超时）",
                    READ_AT_LOG_MAX
                );
            }
            None
        }
    }
}

/// 累计被拒次数（判据用它，不用日志行数——日志有上界，计数没有）。
pub fn read_at_refused() -> u64 {
    READ_AT_REFUSED.load(Ordering::Relaxed)
}

/// `(不在用户区, 没映射, 不共享, 不可写, 太长)` 分类计数（ADR-224）。
///
/// 判据用它把「读不到」拆成五种，而不是只知道一个总数。
pub fn read_at_refused_by_kind() -> (u64, u64, u64, u64, u64) {
    (
        REFUSED_NOT_USER.load(Ordering::Relaxed),
        REFUSED_NOT_MAPPED.load(Ordering::Relaxed),
        REFUSED_NOT_SHARED.load(Ordering::Relaxed),
        REFUSED_NOT_WRITABLE.load(Ordering::Relaxed),
        REFUSED_TOO_LONG.load(Ordering::Relaxed),
    )
}


/// 容器加载那条路径的判据要能自己说明失败原因，这里给一份人话（同 `elf::describe`）。
/// 带具体值的版本（归因用）。
///
/// `describe_load` 返回静态字符串，把 `Mm(_)` 归并成一句话 —— 那句话**无法归因**。
/// 本函数把具体的 `MmError` 变体名放进一个定长缓冲，保留可归因的细节。
pub fn debug_load(e: LoadError) -> [u8; 96] {
    let mut out = [0u8; 96];
    let s = match e {
        LoadError::Mm(m) => match m {
            mm::MmError::OutOfMemory => "Mm::OutOfMemory",
            mm::MmError::AlreadyMapped => "Mm::AlreadyMapped",
            mm::MmError::HugeConflict => "Mm::HugeConflict",
            mm::MmError::InvalidAddress => "Mm::InvalidAddress",
            mm::MmError::NotMapped => "Mm::NotMapped",
            _ => "Mm::<other>",
        },
        LoadError::SegmentOutsideWindow { .. } => "SegmentOutsideWindow",
        LoadError::ImageInDynamicRegion { .. } => "ImageInDynamicRegion",
        LoadError::SegmentNotPageAligned { .. } => "SegmentNotPageAligned",
        LoadError::VaReserved { .. } => "VaReserved",
        LoadError::VaMapped { .. } => "VaMapped",
        LoadError::VaTaken { .. } => "VaTaken",
        LoadError::FileSliceGone { .. } => "FileSliceGone",
        LoadError::Elf(_) => "Elf(<detail>)",
    };
    let b = s.as_bytes();
    let n = if b.len() < 96 { b.len() } else { 96 };
    let mut i = 0usize;
    while i < n {
        if let (Some(d), Some(&src)) = (out.get_mut(i), b.get(i)) { *d = src; }
        i += 1;
    }
    out
}
pub fn describe_load(e: LoadError) -> &'static str {
    match e {
        LoadError::Elf(x) => elf::describe(x),
        LoadError::Mm(mm::MmError::OutOfMemory) => "页框或页表页不够（PMM 拒绝）",
        LoadError::Mm(mm::MmError::AlreadyMapped) => "目标页已经有映射",
        LoadError::Mm(mm::MmError::HugeConflict) => "目标 VA 落在 2 MiB 大页里",
        LoadError::Mm(_) => "内存层拒绝（其它错误码）",
        LoadError::SegmentOutsideWindow { .. } => "段不在加载器的用户窗口里",
        LoadError::ImageInDynamicRegion { .. } => "固定段落在了动态分配区里（分区规则拒绝）",
        LoadError::SegmentNotPageAligned { .. } => "段不是从页边界开始",
        LoadError::VaReserved { .. } => "目标 VA 落在已登记的保留里（前一个容器还没放手）",
        LoadError::VaMapped { .. } => "目标 VA 已在当前地址空间映射，但没有保留覆盖它",
        LoadError::VaTaken { .. } => "目标 VA 不能登记（参数不成立 / 保留表满 / 未就绪）",
        LoadError::FileSliceGone { .. } => "解析器与加载器对文件长度的判断不一致",
    }
}

/// 用例用：把计数器清零，好让"这一轮新增了多少"成为可判定的读数。
pub fn clear_counters() {
    reset_counters();
}

core::arch::global_asm!(
    r#"
    .text
    .code64
    // STAC/CLAC 各是一条指令，但必须成对出现在同一个 asm 块外面由 Rust 顺序保证；
    // 这里分开两个符号而不是写成一个"包一层闭包"的宏，是因为 IF 在窗口里必须是关的
    // （开着一个"能访问用户页"的窗口被打断，中断处理就白拿了这个权限）。
    .global stac
stac:
    pushfq
    pop rax
    or rax, 0x40000        // RFLAGS.AC（bit18）
    push rax
    popfq
    ret

    .global clac
clac:
    pushfq
    pop rax
    and rax, ~0x40000
    push rax
    popfq
    ret

// §10.3 的拷贝路径：一次一页，整段在 SMAP 窗口里，并把"这一段地址内的页故障可恢复"
// 登记进 trap 的区间表（PF_LO/PF_HI/PF_RESUME，见 trap.rs）。
// 用 `rep movsb`：它故障时不写那一个元素、`rcx` 还计着它，所以 `copied = len - rcx` 是精确的部分长度。
// `call stac`/`call clac` 复用上面两个符号——AC 的开关动作必须与别的窗口同一份代码；
// 它们会毁掉 rax，所以下面登记用的临时值都在 `call stac` 之后才算。
// `.Lucopy_from_fail` 复活时 rdi/rsi/rcx/rdx 保持故障那一刻的值，但必须自己关窗口并清登记。
    .global ucopy_from
ucopy_from:                      // rdi = 内核侧目标, rsi = 用户侧源, rdx = 长度 → rax = 实际搬成
    push rbp
    mov  rbp, rsp
    cld
    call stac
    mov  [rip + PF_LO], rsi      // 读的是用户侧：故障地址落在 [src, src+len)
    mov  rax, rsi
    add  rax, rdx
    mov  [rip + PF_HI], rax
    lea  rax, [rip + .Lucopy_from_fail]
    mov  [rip + PF_RESUME], rax
    mov  rcx, rdx
    rep  movsb
    call clac
    jmp  .Lucopy_from_out
.Lucopy_from_fail:
    call clac
.Lucopy_from_out:
    mov  rax, rdx
    sub  rax, rcx
    mov  qword ptr [rip + PF_RESUME], 0
    mov  qword ptr [rip + PF_LO], 0
    mov  qword ptr [rip + PF_HI], 0
    pop  rbp
    ret

    // 反方向。唯一的实质区别是**故障落在写的那一侧**，所以登记的是 `[dst, dst+len)`。
    .global ucopy_to
ucopy_to:                        // rdi = 用户侧目标, rsi = 内核侧源, rdx = 长度 → rax = 实际搬成
    push rbp
    mov  rbp, rsp
    cld
    call stac
    mov  [rip + PF_LO], rdi
    mov  rax, rdi
    add  rax, rdx
    mov  [rip + PF_HI], rax
    lea  rax, [rip + .Lucopy_to_fail]
    mov  [rip + PF_RESUME], rax
    mov  rcx, rdx
    rep  movsb
    call clac
    jmp  .Lucopy_to_out
.Lucopy_to_fail:
    call clac
.Lucopy_to_out:
    mov  rax, rdx
    sub  rax, rcx
    mov  qword ptr [rip + PF_RESUME], 0
    mov  qword ptr [rip + PF_LO], 0
    mov  qword ptr [rip + PF_HI], 0
    pop  rbp
    ret
"#
);

extern "C" {
    // `stac` / `clac` 不在这里声明：Rust 侧已经没有"自己开窗口"的入口了
    //（`read_slot`/`read_at`/`write_at` 全部改走带校验的拷贝路径）。它们只被下面
    // `ucopy_from` / `ucopy_to` 用 `call` 复用，所以留在 asm 里，不进 Rust 的符号表——
    // 少一个声明就少一个"看起来可以随手开窗"的入口。
    fn ucopy_from(dst: *mut u8, src: *const u8, len: usize) -> usize;
    fn ucopy_to(dst: *mut u8, src: *const u8, len: usize) -> usize;
}

// ---------------------------------------------------------------- ADR-392：G5 输入事件族
//
// 四个 handler 放在**文件末尾**：它们只依赖 `crate::input::*` 与 `copy_to_user`，
// 插在中间会打断相邻函数的边界（第一版插在 `sys_sock_recv` 前面，把它的函数头吞掉了，
// 报「unclosed delimiter」）。末尾追加不会与任何既有函数相邻。

/// **ADR-392**：56 号 `INPUT_READ` —— 取一个事件写进用户缓冲。
///
/// 返回：`1` 表示取到了一条（写了 16 字节）；`0` 表示暂无事件（**不写缓冲**）；
/// `E_INVALID` 表示指针或长度不对。
///
/// **无事件时不写缓冲**（判据 I4）：写 16 字节垃圾比返回 0 坏得多 ——
/// 用户态无法区分「垃圾」与「一个 kind 非法的真事件」。
fn sys_input_read(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    let dst = frame.rdi;
    let want = frame.rsi;
    if dst == 0 || want < crate::input::input_event::EVENT_BYTES as u64 {
        return E_INVALID;
    }
    let ev = match take_event() {
        Some(e) => e,
        None => return 0, // 暂无事件：一个字节都不写
    };
    let bytes = ev.encode();
    match copy_to_user(&bytes, dst) {
        Ok(n) if n == crate::input::input_event::EVENT_BYTES => 1,
        _ => E_INVALID,
    }
}

/// **ADR-392**：57 号 `INPUT_POLL` —— 有没有待取事件（不回内容）。
///
/// **必须与 `READ` 一致**（判据 I2）：`POLL` 说 1，紧接着 `READ` 就该取到。
/// 两者都走同一个 `has_*` 判定（`take_event` 与 `peek_event` 同源），
/// 所以「不一致」在结构上不可能 —— 但判据仍然逐条核
///（「同一个函数」不等于「同一个结论」，ADR-372 的教训）。
fn sys_input_poll(_frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    if peek_event() { 1 } else { 0 }
}

/// **ADR-392**：58 号 `INPUT_GRAB` —— 抢键盘焦点。
///
/// **不新增第二套焦点机制**：直接调 `kbd::set_ui_capture(true)`。
///
/// **已知局限**：只有「UI 抢到了」一个布尔，**没有「是哪个进程抢的」**。
/// 所以两个进程同时 GRAB 时第二次是 no-op（不是排队）。已记进 ADR-392 未决 1。
fn sys_input_grab(_frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    #[cfg(feature = "ps2-kbd")]
    crate::input::kbd::set_ui_capture(true);
    0
}

/// **ADR-392**：59 号 `INPUT_RELEASE` —— 放键盘焦点。
fn sys_input_release(_frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    #[cfg(feature = "ps2-kbd")]
    crate::input::kbd::set_ui_capture(false);
    0
}

/// 取一个待处理的输入事件。
///
/// **顺序固定**：键盘优先，然后鼠标点击，最后鼠标移动。
/// 为什么键盘优先：按键是**不可丢**的（用户期望看到的字符），
/// 而鼠标移动是可丢的（丢了下一帧还有）。
fn take_event() -> Option<crate::input::input_event::Event> {
    #[cfg(feature = "ps2-kbd")]
    {
        if let Some(ch) = crate::input::kbd::read_char() {
            return Some(crate::input::input_event::Event::key(ch));
        }
    }
    #[cfg(feature = "ps2-mouse")]
    {
        if let Some((x, y)) = crate::input::mouse::take_click() {
            return Some(crate::input::input_event::Event::click(x, y, crate::input::mouse::buttons()));
        }
        if crate::input::mouse::take_moved() {
            let (x, y) = crate::input::mouse::pos();
            return Some(crate::input::input_event::Event::moved(x, y));
        }
    }
    None
}

/// 有没有待处理事件。**与 [`take_event`] 必须同源**（判据 I2）。
///
/// 为什么不直接 `take_event().is_some()`：那会**消费**事件。
/// `POLL` 的语义是「看一眼」，不是「取一个」。
fn peek_event() -> bool {
    #[allow(unused_mut)] // 默认档两个输入源都没开，any 无二次赋值
    let mut any = false;
    #[cfg(feature = "ps2-kbd")]
    {
        any |= crate::input::kbd::has_char();
    }
    #[cfg(feature = "ps2-mouse")]
    {
        any |= crate::input::mouse::has_click() || crate::input::mouse::has_moved();
    }
    any
}
