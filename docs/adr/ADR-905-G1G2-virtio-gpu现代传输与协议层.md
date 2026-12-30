# ADR-905：G1/G2——VirtIO-GPU 现代 PCI 传输、特性协商与 2D 协议层

状态：已采纳
实现状态：已实现并通过验证（2026-12-30）
关联：ADR-904（G0 基线）、VirtIO 1.2 规范（PCI 现代能力、Split Virtqueue、GPU 2D 控制队列）、ADR-760（DriverCtx 零 unsafe）。

## 决策

1. **独立驱动模块**：新建 `kernel/src/driver/virtio_gpu/`（`mod.rs`、`transport.rs`、`gpu_proto.rs`），由默认关闭的 Cargo 特性 `virtio-gpu` 门控。只把既有 `driver/virtio.rs` 的 `read_caps`/`find_cap`/`wait_u16` 提升为 `pub(crate)` 复用，不改 blk/net 数据路径。
2. **现代 PCI 识别与能力链**：扫描 `1af4:1050 class 0x03`，解析 vendor 能力链中的 common/notify/device 配置，映射 common 与 notify BAR（允许 BAR0 缺失，沿用 ADR-904 的 `first_mem_bar` 探测）。日志锚点 `virtio-gpu(caps)`。
3. **特性协商**：读写 64 位设备/驱动特性（sel 0/1），强制要求 `VIRTIO_F_VERSION_1`（bit 32），写入后复读 `FEATURES_OK`；任一不满足拒绝初始化，不降级到 legacy。
4. **队列**：Split Virtqueue，controlq 64 项、cursorq 16 项（QEMU 实测 max=16）；建立 desc/avail/used 环并写 queue ready、notify。命令使用有界轮询 `used.idx`（不依赖中断），有界超时后返回错误。
5. **协议层**：`gpu_proto.rs` 显式小端编解码 24 字节 `GpuCtrlHeader`，覆盖 `GET_DISPLAY_INFO(0x0100)`、`RESOURCE_CREATE_2D(0x0101)`、`RESOURCE_UNREF(0x0102, 32 字节含 padding)`、`SET_SCANOUT(0x0103)`、`RESOURCE_FLUSH(0x0104)`、`TRANSFER_TO_HOST_2D(0x0105)`、`ATTACH/DETACH_BACKING(0x0106/0x0107)`、`GET_CAPSET_INFO(0x0108)`、`GET_CAPSET(0x0109)`、`GET_EDID(0x010A)`、`UPDATE_CURSOR(0x0300)`、`MOVE_CURSOR(0x0301)`；识别 `OK_NODATA=0x1100`、`OK_DISPLAY_INFO=0x1101`、`OK_CAPSET_INFO=0x1102`、`OK_CAPSET=0x1103`、`OK_EDID=0x1104` 与 `0x1200..` 错误码；`FORMAT_B8G8R8A8_UNORM=1`；`Rect` 提供 `new`/`clip_rect`。`set_fence`/`fence_of` 支持 fence id，`response_valid` 强制长度≥24、成功响应类型等于请求期望类型、错误响应放行、`fence` 必须与请求一致（`GpuError::BadFence`/`BadRespType`）；`GET_DISPLAY_INFO` 响应长度至少 408 字节。`transport.rs` 识别可选 `CAP_DEVICE_CFG`，提供 `events_read`（设备配置偏移 0 读 u32）与 `events_clear(mask)`（偏移 4 写 u32）；`control_cmd` 复制响应后执行同一校验。错误响应翻译为 `GpuError::DeviceResp`，不吞成成功。
6. **初始模式**：`GET_DISPLAY_INFO` 只选第一个 enabled 且不超过 1280×800 的模式；无合适模式拒绝初始化。

## 未纳入本片

未实现 `RESOURCE_UUID`、事件队列等待（`EVENT_GET` 挂起等待/中断通知）与 3D/VirGL；`GET_CAPSET_INFO`/`GET_CAPSET`/`GET_EDID` 仅提供编码与响应校验原语，未主动调用探测 capset/EDID；控制队列等待为轮询，不是中断驱动。

## 验证

- `build/run-017.log`（`--features virtio-gpu`）：ktests **122/122**；`virtio-gpu(transport)` 与 `virtio-gpu(resource)` 锚点通过；`virtio-gpu(caps): common bar=4 off=0x0 len=0x1000 notify bar=4 off=0x3000 len=0x1000 mult=4 caps=5`。
- `t_virtio_gpu_transport` 包含 `proto_selftest`、`VERSION_1` 与 `FEATURES_OK`、队列就绪、未知命令触发设备错误的负样本；新增 `proto_selftest` 负样本覆盖 fence 不匹配、响应类型错、20 字节截断响应，`t_virtio_gpu_transport` 实测 `events_read`/`events_clear(mask)` 并打印 `events=...`。
- 实测：`virtio-gpu` 档 `build/run-033.log` ktests **122/122/0** PASS，`transport` 行 `proto=true events=true`；组合档 `run-038.log` **194/194/0** PASS。变异（`response_valid` 忽略 fence 比较）`build/run-034.log` `proto=false`、`t_virtio_gpu_transport failed` 判定 FAIL，还原后 `run-035.log`/`run-037.log` 复绿。
- 未验证：真实硬件、MSI-X/中断路径、fence/事件队列、迁移或设备复位恢复。

## 风险

- 控制队列单锁 `RANK_GROW(4)` 为叶子锁，长命令若设备无响应只能靠有界轮询失败关闭。
- 现代 PCI 能力假设 BAR 映射由 `DriverCtx::alloc_mmio` 保证，未覆盖多函数/多队列配置。
## 补记（2026-12-30）：G2 主动探测 capset/EDID

初始化流程在 `GET_DISPLAY_INFO` 之后主动发送 `GET_CAPSET_INFO(index=0)`；若有返回则继续 `GET_CAPSET(id, max_ver)`，并发送 `GET_EDID(scanout=0)` 读取 1024 字节 EDID。设备不支持时只打印 `virtio-gpu(capset): ... ⇒ absent` / `virtio-gpu(edid): ... ⇒ absent`，不阻断 2D 启动。QEMU 10.2.1 `virtio-gpu-pci` 实测：capset index=0 返回 `ERR_UNSPEC`（该非 GL 设备无 capset），EDID 返回 `size=1024 head=0xffffff00 ⇒ true`。对应公开符号已登记 `docs/architecture/module-interfaces.toml`。
