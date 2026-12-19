# ADR-765：virtio-net 收包中断驱动 —— 顶半记待收、下半部投递、轮询兜底

状态：已采纳（2026-12-19；使用者在优化清单第 4 项方向后答复「批准按这个方向先起草 ADR-765 再实现」）
关联：ADR-184 §未决 2（中断收包；本 ADR 落地其中 virtio-net RX 一路，NDP 缓存与通用协议层不变）、
ADR-032（RX 中断认领未做；本 ADR 只做 virtio-net）、ADR-081 决策 2（ISR 取锁判据）、
ADR-053（等待/唤醒）、ADR-166/171（网络与驱动依赖方向）、ADR-267（防火墙挂载点）、
ADR-201/202/204（timer 下半部队列与 `sched::drain_bottom`）、ADR-259（异步块设备）、ADR-760（unsafe 收拢）

## 1 背景

外部评估指出：`network/socket.rs::poll_once` 只在 syscall 路径触发，网卡 RX 没有接到
virtio-net 中断与下半部，收包完全依赖用户态轮询（`sys_sock_recv` → `poll_once(0)`）。
用户批准按「virtio-net RX 中断顶半部只确认设备并记录待收，唤醒内核网络工作线程/底半部，
`deliver_frame` 仍在非 ISR 上下文执行，`poll_once` 保留兜底」的方向先起草 ADR 再实现。

勘察发现仓库已有合适的下半部基础设施，无需新增常驻阻塞任务：

- `time/timer.rs` 已有 `Kind` 枚举、`post(kind, token)`（ISR 可调，锁 `BOTTOM` 用
  `IrqSpinLock::new_isr_taken(RANK_TIMER)`，满则计 dropped 回 false）、`drain(&mut [BottomItem])`；
- `sched/mod.rs::idle_entry` 在 `hlt` 前调用 `drain_bottom()`，逐项调用
  `network/socket.rs::dispatch_timer(kind, token)`，返回 true 才计 handled；有活干就不 `hlt`；
  任意中断（含 MSI-X）能把 `hlt` 叫醒；
- `finish_sweep` 会把任何 `Blocked` 任务（即使 resident）判为泄漏，因此**不新建**常驻阻塞
  等待任务，复用下半部队列（上限 `MAX_BOTTOM=32`，有界、不分配）。

## 2 决策

1. **新增 `timer::Kind::NetRx`**（`tag = "net-rx"`），只承载「网卡 RX 待处理」通知；
   `socket::dispatch_timer` 增 `NetRx` 分支，在**非 ISR** 上下文消费网卡 RX。
2. **顶半部 `driver/virtio.rs::virtio_net_rx_isr() -> bool` 只做三件事**：
   `NET_RX_IRQ_CALLS` 计数加一、置 `NET_RX_PENDING`、`timer::post(Kind::NetRx, 0)`
   （失败计 `NET_RX_IRQ_POST_DROPS`）。**不取 `RANK_NET`、不取 `RANK_NET_RX`、不调
   `deliver_frame`、不分配、不打日志**，始终返回 `true`（认领本向量）。
3. **重启 RX 队列为常驻 posted 单缓冲**：
   - `bind_net` 在 DRIVER_OK 后先填哨兵并挂出描述符链 `0(头,10B,WRITE|NEXT)` →
     `1(数据,1514B,WRITE)`，写 avail ring 并通知 RX 队列 0；
   - 每次消费 `used` 条目后，在**同一把 `RANK_NET_RX` 锁内**先 `dma_copy_out` 拷出帧，
     再重填哨兵、重写描述符、重挂到下一个 avail slot 并 notify；
   - `used.len` 仍做下界（> `NET_HDR_BYTES`）与上界（`min(RX_MAX_BYTES)`）校验；坏长度
     仍先重挂缓冲再回 `BadLen`，不把设备留在无缓冲状态。
4. **驱动侧新增 RX 状态与公共原语**（`#![forbid(unsafe_code)]` 不变）：
   - 新锁 `RANK_NET_RX = LockRank(43)`（位于 `RANK_FW(42)` 与 `RANK_DRIVER_TABLE(45)` 之间，
     目前 43 空闲）。`static RX_STATE: IrqSpinLock<RxTap> = IrqSpinLock::new(RANK_NET_RX, …)`
     保护已消费待取帧的 8 格 FIFO、计数与 `RX_USED_SEEN` 更新；临界区只做 DMA 访问
     （`DriverCtx` 取 `RANK_DRIVER_TABLE(45)`，43 < 45 合法），不调用 `deliver_frame`、
     socket、`RANK_NET(36)` 或防火墙。ISR 不取此锁（`new`，锁序表 ISR 列写「否」），
     与 `RANK_TIMER(6)` 的 `post` 是两把不同锁，不构成嵌套。
   - `pub struct NetRxFrame { data:[u8;1514], len:usize, used_idx:u16, used_len:u32, used_id:u32 }`
     （`Clone, Copy`）；
   - `pub fn rx_poll_raw() -> Result<Option<NetRxFrame>, VirtioError>`：锁内查
     `O_RUSED+2 != seen`，读 used 条目、拷数据、重挂缓冲，`Ok(None)` 表示当前无可取；
   - `pub fn rx_push_tap(&NetRxFrame)`（8 格满丢最旧并计 `NET_RX_TAP_DROPS`，`RX_TAP_COUNT`
     同步供有界等待观察）；
   - `pub fn rx_drain_tap() -> usize`：`virtio-net` 非 `handles` 档把设备帧搬进 tap FIFO；
   - `pub fn rx_wait(wait_ms) -> bool`：用现有 `wait_u16` 等 `used.idx` 前进或 tap 计数非 0；
   - `receive(wait_ms)` 改为先取 tap FIFO，再非阻塞 poll 一次；`wait_ms>0` 时用
     `wait_u16` 等 RX 事件（tap 计数优先），再取 tap 或 poll 一次，超时回 `UsedTimeout`。
     原每次现挂描述符的逻辑被常驻 posted 取代，返回值五元组不变。
   - `pub struct NetRxStats { pub armed: bool, pub irq_calls: u64, pub frames: u64,
     pub tap_drops: u64, pub post_drops: u64 }` 与 `pub fn net_rx_stats() -> NetRxStats`；
     `pub fn net_rx_irq_counts() -> Option<(usize, usize)>` 用 `Net.rx_irq` 调
     `DriverCtx::irq_counts` 给判据对账。
5. **`bind_net` 武装 MSI-X RX 中断**（仿 `msix_probe_at` 的既有模式）：
   - 仅当设备暴露 `irq_caps().msix` 且 `table_size >= 2` 才武装；映射表 BAR（`ctx.map_mmio`），
     先 `set_fn_mask(true)` 全遮并逐条写 mask，再 `request_irq(virtio_net_rx_isr)`、
     `irq_message(h)` 写条目 `MSIX_QUEUE0=1` 的 alo/ahi/data/ctrl，`set_fn_mask(false)` 后
     对条目 1 先写 mask 再写 0（QEMU 只在从遮到放翻转时 `msix_unmask_vector`）；
   - 选 RX 队列 0（`write16(CC_QUEUE_SELECT, NET_QUEUE_RX)`），写 `CC_QUEUE_MSIX = 1`
     并读回确认，再释放临时表映射 `ctx.release_mmio(th)`；成功则把 `IrqHandle` 存进
     `Net.rx_irq` 并置 `NET_RX_IRQ_ARMED=true`；
   - 不可用/编程失败则回退纯轮询（不使 `bind_net` 失败），`armed=false` 可被新 ktest 抓出；
   - 先编程 MSI-X 与 queue vector、再投第一个 RX 缓冲，避免首包中断丢失。
6. **`socket` 侧底半部与兜底**：
   - `poll_once(wait_ms)` 改为先 `bootstrap_addrs`/`bind_net`，再调私有
     `net_rx_service(8)`（`handles` 档：循环 `rx_poll_raw` → `rx_push_tap` 保留原始帧副本 →
     `arp_learn_from_frame` → `deliver_frame`，最多 8 帧）；`wait_ms>0` 且本轮 0 帧时
     `rx_wait` 后重试一次；返回投递成功帧数。`sys_sock_recv` 的 `poll_once(0)` 调用点不变。
   - `dispatch_timer(Kind::NetRx)`：`handles` 档调用同一 `net_rx_service(8)` 并返回是否处理了
     大于 0 帧；非 `handles` 档调用 `virtio::rx_drain_tap()` 并返回是否搬运了帧。
   - `deliver_frame` 仍在任务/下半部上下文（`drain_bottom` 或 syscall），不在 ISR 中执行；
     `RANK_NET(36)` 的 ISR 列保持「否」，不改 `RANK_NET` 属性。
7. **不做的**：不改 `RANK_NET` 的 ISR 属性、不在 ISR 里投递协议栈、不新增常驻阻塞任务、
   不新增 syscall/ABI、不改日志契约关键锚点、不处理 virtio-net TX 中断、不改 NDP 缓存语义、
   不引入新 `unsafe`、不在故障路径分配内存。

## 3 锁序与模块接口

- `lock-order.md` 新增 `RANK_NET_RX(43)` 行：保护驱动 RX 已消费帧 FIFO 与 RX 消费进度；
  允许内部获取 `RANK_DRIVER_TABLE(45)`；中断取 = **否**（`IrqSpinLock::new`）。
- `module-interfaces.toml`：driver `public_api` 增 `virtio::NetRxFrame`、`virtio::rx_poll_raw`、
  `virtio::rx_push_tap`、`virtio::rx_drain_tap`、`virtio::rx_wait`、`virtio::net_rx_stats`、
  `virtio::NetRxStats`、`virtio::net_rx_irq_counts`；network `public_api` 已登记
  `socket::poll_once`/`dispatch_timer`。实测同步 `[baseline].ring_edge_sites`：`driver->sync` 8→9、
  `driver->time` 19→20、`network->driver` 9→12（仅改实测站点数，不借机放水）。
- 不新增 crate、不改 `kernel/Cargo.toml` 特性划分；驱动仍 `#![forbid(unsafe_code)]`，
  socket 仍 `#![forbid(unsafe_code)]`。

## 4 测试与负样本（计划与实测回填）

1. 新 ktest `t_net_rx_irq`（`#[cfg(feature = "virtio-net")]`，`KT_NET_RX_IRQ`）：
   - `bind_net` 后 `net_rx_stats().armed == true`（本机 QEMU virtio-net MSI-X 必须真的武装）；
   - `build_dhcp_discover` 发送后在中断开启窗口内有界等待 `irq_calls` 增长；
   - `timer::bottom_pending() > 0`（顶半 post 了下半部）；
   - 调 `sched::drain_bottom()`（模拟 idle 下半部消费者），断言 RX 有处理；
   - `receive(0)` 从 tap FIFO 取到帧，`parse_reply` 校验 `op=BOOTREPLY`、`msg=OFFER/ACK`、
     `ethertype=IPv4`、`xid=DHCP_XID`、`yiaddr=DHCP_GUEST_IP`、`used_id=0`；
   - 统计 `irq_calls` 增长、`post_drops == 0`、`tap_drops == 0`。
2. `#[cfg(all(feature = "virtio-net", feature = "handles"))]` 新 ktest `t_net_rx_bh_deliver`
   （`KT_NET_RX_BH_DELIVER`）：先 `socket::create(AF_INET, SOCK_DGRAM)` 并 bind 端口
   `DHCP_CLIENT_PORT(68)`（地址表用 `bootstrap_addrs`/`DHCP_GUEST_IP`），发 DISCOVER，
   等 ISR 后只调用 `sched::drain_bottom()`（不直接调 `deliver_frame`/`poll_once`），断言
   `socket::dequeue` 能取出 DHCP payload，证明投递发生在非 ISR 的下半部且经真实中断路径；
   同时断言 `timer::post` 的 NetRx 项被消费、无残留 Blocked 任务。
3. 负样本（变异证红，记录 `.scratch/mutation-*.txt`）：
   - 变异 A：`virtio_net_rx_isr` 去掉 `timer::post` ⇒ `bottom_pending()==0` / 下半部不处理，
     `t_net_rx_irq` 红；
   - 变异 B：`bind_net` 去掉武装 MSI-X（或让 `armed=false`）⇒ `irq_calls` 不增、
     `t_net_rx_irq` 红；
   - 变异 C（逐项实测）：`rx_poll_raw` 消费后不重挂缓冲 ⇒ 第二帧收不到/后续用例红；
   - 还原后 touch mtime 强制重编，核对 ELF sha 并重跑正向复绿。
4. 回归：`cargo build --features framebuffer` 构建、`run --features framebuffer` ktests、
   `run --features virtio-net`（若单独档可跑）与 `handles,virtio-net` 档实测、`check` 全绿；
   现有 `t_net_tx/rx/arp/ping/udp/route` 与 `t_idle_drain` 不回归。
5. 未验证：127 行全量 `aurora.py test` 矩阵、其他 feature 档、跨核/MSI-X 多队列、
   真实硬件 0/51、真实掉电/中断风暴与长压；本机 QEMU TCG 下也只能证明该设备配置。

## 5 备选方案（未选）

- **新建常驻内核网络工作线程阻塞在 WaitQueue**：`finish_sweep` 把任何 `Blocked` 任务判泄漏，
  需改任务回收/收尾语义并新增调度实体，超出本轮；现有 `timer` 下半部 + idle `drain_bottom`
  已能保证有活干时不 `hlt`，不选。
- **ISR 直接调 `deliver_frame`/取 `RANK_NET`**：会把整套 socket/防火墙/协议解析拖进中断上下文，
  违反 ADR-081 锁序并放大 ISR 时长，不选。
- **把 `RANK_NET(36)` 改成 ISR 可取**：本次不把 `deliver_frame` 放进 ISR，因此无需改它的属性；
  改它会迫使重跑全量 ADR-081 判据，不选。
- **只做轮询兜底、不加中断**：不能解决评估指出的「只在 syscall 路径收包」，不选。

## 6 实测结果（2026-12-19 回填）

（以下为 2026-12-19 本机 Windows + QEMU TCG 实跑回填。）

- **构建**：`aurora.py build` 的 default / `virtio-net` / `handles,virtio-net` / `framebuffer` 四档均通过。
- **正向基线**：
  - `run --features virtio-net --accel tcg` **PASS**（`build/run-274807.log`，ELF `91194c76f59f6e1c…`，
    ktests **117/117**）：`netrx: 判据 armed=true 中断到过=true（0→1，向量计数 1 到/1 认） pending=1
    下半部处理=1 设备帧=5→6 回话长=590 解得开=true 丢弃 post=0 tap=0 ⇒ true`，`t_net_rx_irq -> ok`。
  - `run --features handles,virtio-net --accel tcg` **PASS**（`build/run-274808.log`，ELF
    `df5fadd352af0459…`，ktests **176/176**）：`t_net_rx_irq -> ok` 且 `netrxbh: 判据 中断=true pending=1
    下半部处理=1 payload长=548 payload对=true 设备帧=6→7 armed=true ⇒ true`，`t_net_rx_bh_deliver -> ok`。
  - `run --features framebuffer --accel tcg` **PASS**（`build/run-274809.log`，ELF `73786d8bbb56…`，
    ktests **179/179**，与 ADR-764 收口数一致）。
  - 默认 `run --accel tcg` **PASS**（`build/run-274810.log`，ELF `8b16e2714863…`）。
  - `python tools/aurora.py check`：**57/57 rc=0**（`build/check-adr765-3.log`）。
- **负样本（变异证红，记录 `.scratch/mutation-adr765.txt`）**：
  - A（顶半部去掉 `timer::post`）：`build/run-274804.log`（ELF `ec1a7c9fbca7…`）**FAIL qemu_rc=35**，
    ktests **116/117**，`t_net_rx_irq -> failed`；日志 `pending=0 下半部处理=0 设备帧=5→5 ⇒ false`
    （注：本次 `receive(0)` 仍取到 tap 里上一轮残留帧，因此判据靠 pending/handled/frames 三格抓住）。
  - B（`arm_net_rx_irq` 直接返回 None，只留轮询）：`build/run-274805.log`（ELF `dae5393fc0c9…`）
    **FAIL qemu_rc=35**，ktests **116/117**，`t_net_rx_irq` 在 `armed=false` 处提前失败。
  - C（`rx_poll_with` 消费后不重挂缓冲）：`build/run-274806.log`（ELF `9507a770586c…`）
    **FAIL qemu_rc=35**，ktests **113/117**，`t_net_udp` / `t_net_ping` / `t_net_rx_irq` / `t_net_rx` 四条红。
  - 还原（脚本反向替换保留新 mtime，另清一次 incremental）后 `run-274807/274808/274809/274810` 复绿。
- **插曲**：并行运行 `build` 与 `check` 时 Windows 上 rustc 写增量 `pre-lto.bc` 报文件占用
  （os error 32）呈 ICE；清 `target/x86_64-unknown-none/debug/incremental/aurora_kernel-*` 后串行构建通过，
  不是代码故障。**未验证**：127 行全量 `aurora.py test` 矩阵、其它 feature 组合、跨核唤醒/RX 与
  MSI-X 多队列、真实硬件 0/51、真实掉电/中断风暴/长压；本机 QEMU TCG 只证明该设备配置。
