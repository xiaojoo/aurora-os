# ADR-909：G7 VirGL 3D 协议首片（特性协商与 3D 命令编码）

- 状态：部分实现（协议层与自检已落地，3D 渲染链路未完成）。
- `gpu_proto.rs` 增加 3D 命令号（`RESOURCE_CREATE_3D/TRANSFER_TO_HOST_3D/TRANSFER_FROM_HOST_3D/CTX_CREATE/CTX_DESTROY/RESOURCE_CREATE/RESOURCE_UNREF_3D/SUBMIT_3D`）与成功响应号（`OK_CTX/OK_RESOURCE_UUID`），新增 `ctx_create`（24 字节头 + nlen/context_init/padding + 名字，ctx_id 在头偏移 12）与 `submit_3d`（头 + size/padding + 命令缓冲）编码器，并在 `selftest()` 中校验字段偏移、长度与越界拒绝。
- `transport.rs` 协商第 0 字时按设备能力位接 `VIRTIO_GPU_F_VIRGL`（bit0）；非 GL 设备 `df0=0x30000002` 不提供 bit0，仍以 `want0=0` 正常完成 2D 初始化。
- 验证（WSL QEMU 10.2.1 TCG，验证树 `/root/adr904-verify`）：`virtio-gpu` 档 `build/g7-run.log` **122/122/0** PASS、`判定=PASS qemu_rc=33`，`gpu_proto selftest=true`；静态门禁 `check` RC=0。
- 未完成/未验证：无可用 `virtio-gpu-gl-pci` 与真实 GPU 宿主，未实现 VirGL/VirGL2 capset 校验、3D 资源与 DMA backing、execbuffer/命令缓冲提交、fence/等待、最小三角形与像素回读校验；G8～G11（`aui-gpu` 渲染器、用户态 GPU 服务/合成器、Mesa/Vulkan、Intel/AMD 原生物理显卡驱动）未开始。
