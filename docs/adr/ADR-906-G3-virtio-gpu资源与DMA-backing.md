# ADR-906：G3——VirtIO-GPU 资源与 DMA backing

状态：已采纳
实现状态：已实现并通过验证（2026-12-30）
关联：ADR-904（`alloc_dma` 页数 2 的幂硬校验）、ADR-905（控制队列/协议）、ADR-760。

## 决策

1. **单主资源**：固定 `RES_PRIMARY=1`，4 MiB（`BACKING_BYTES = 1024 * PAGE`，1024 页，页数为 2 的幂，满足 ADR-904 新增的 `alloc_dma` 契约）。`ensure_primary()` 幂等创建：`RESOURCE_CREATE_2D(1280×800, B8G8R8A8_UNORM)` → 分配 DMA → `RESOURCE_ATTACH_BACKING` 单段 → `SET_SCANOUT` 绑定 scanout 0 并全屏显示。失败路径释放已分配 DMA，不把半建立状态标成就绪。
2. **写入与上屏分离**：`write_rect_with(rect, f)` 只把回调像素写进 backing（按行分块 256 像素调用 `DriverCtx::dma_copy_in`，不按整屏开栈缓冲）；`present_rect_with(rect, f)` 再执行 `TRANSFER_TO_HOST_2D` 与 `RESOURCE_FLUSH`。`flush_rect(rect)` 单独 flush 已写入区域；`set_scanout_full()` 绑定整屏；`release_primary()` 释放主资源与 backing。
3. **矩形裁剪与偏移**：所有矩形先 `clip_rect` 到资源边界；零面积矩形返回 `Ok(Rect(0,0,0,0))` 不发命令。**关键修正（ADR-907 实测）**：`TRANSFER_TO_HOST_2D.offset` 必须是矩形左上角在 backing 中的字节偏移 `c.y*stride + c.x*4`，不能写 0；否则 QEMU 会把 backing 左上角内容复制到局部矩形位置（中心白块被截成红色）。
4. **状态与计数**：`PrimaryInfo` 暴露资源 id、宽高、pitch、字节数与页数；`CORE` 初始化用 `Once`，状态锁 `OpenSpinLock<RANK_GROW(4)>` 同时保护控制队列与资源字段；`TRIED` 防止重复探测。失败日志锚点 `virtio-gpu(init): fail ...`。

## 未纳入本片

未实现通用资源表、多资源/多 scanout、资源代次与 Quarantined 状态机、`RESOURCE_UNREF` 完整回收、多段 backing 与 fence 超时隔离；当前 backing 固定单资源、单段 4 MiB。上述属于后续 G3 扩展，不冒充已完成。

## 验证

- `build/run-017.log`（`--features virtio-gpu`）：`virtio-gpu(resource)` 与 `virtio-gpu(scanout)` 通过；`t_virtio_gpu_resource` 覆盖幂等 `ensure_primary`、越界/零矩形裁剪、`DETACH` 不存在 id 的设备错误翻译。
- `t_virtio_gpu_scanout` 绘制四象限并对局部中心矩形再 flush；在 ADR-907 的 QMP 像素对账中成为第二台仪器的被测对象。
- 未验证：真实设备上的 DMA 一致性/IOMMU、4 MiB 以上资源、多资源并发、DMA 分配失败回滚（仅代码路径审查，未单跑故障注入）。

## 风险

- 主资源与 cursor 资源均假设 `DriverCtx` 分配成功且设备即时响应；设备错误后的恢复策略未做隔离态。
- QEMU TCG 验证通过不代表真实 GPU/IOMMU 行为。