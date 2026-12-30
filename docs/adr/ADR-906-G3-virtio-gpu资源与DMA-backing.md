# ADR-906：G3——VirtIO-GPU 资源与 DMA backing

状态：已采纳
实现状态：已实现并通过验证（2026-12-30）
关联：ADR-904（`alloc_dma` 页数 2 的幂硬校验）、ADR-905（控制队列/协议）、ADR-760。

## 决策

1. **单主资源**：固定 `RES_PRIMARY=1`，4 MiB（`BACKING_BYTES = 1024 * PAGE`，1024 页，页数为 2 的幂，满足 ADR-904 新增的 `alloc_dma` 契约）。`ensure_primary()` 幂等创建：`RESOURCE_CREATE_2D(1280×800, B8G8R8A8_UNORM)` → 分配 DMA → `RESOURCE_ATTACH_BACKING` 单段 → `SET_SCANOUT` 绑定 scanout 0 并全屏显示。失败路径释放已分配 DMA，不把半建立状态标成就绪。
2. **写入与上屏分离**：`write_rect_with(rect, f)` 只把回调像素写进 backing（按行分块 256 像素调用 `DriverCtx::dma_copy_in`，不按整屏开栈缓冲）；`present_rect_with(rect, f)` 再执行 `TRANSFER_TO_HOST_2D` 与 `RESOURCE_FLUSH`。`flush_rect(rect)` 单独 flush 已写入区域；`set_scanout_full()` 绑定整屏；`release_primary()` 释放主资源与 backing。
3. **矩形裁剪与偏移**：所有矩形先 `clip_rect` 到资源边界；零面积矩形返回 `Ok(Rect(0,0,0,0))` 不发命令。**关键修正（ADR-907 实测）**：`TRANSFER_TO_HOST_2D.offset` 必须是矩形左上角在 backing 中的字节偏移 `c.y*stride + c.x*4`，不能写 0；否则 QEMU 会把 backing 左上角内容复制到局部矩形位置（中心白块被截成红色）。
4. **状态与计数**：`PrimaryInfo` 暴露资源 id、宽高、pitch、字节数与页数；`CORE` 初始化用 `Once`，状态锁 `OpenSpinLock<RANK_GROW(4)>` 同时保护控制队列与资源字段；`TRIED` 防止重复探测。失败日志锚点 `virtio-gpu(init): fail ...`。
5. **通用资源表与生命周期（M3 补做）**：`ResourceTable` 固定 `MAX_GPU_RESOURCES=8` 槽（登记 `capacity-baseline.toml`），`ResourceSlot` 同时保存表逻辑 `id`（`RESOURCE_ID_BASE+槽号`）与单调递增的设备 `dev_id`（避免 QEMU 在 `UNREF` 后立即复用同一设备 resource_id 返回 `0x1203 INVALID_RESOURCE_ID`，实测 `build/run-032.log`），以及 `generation`。状态机 `Free → Created → BackingAttached → Ready → InFlight → Ready`，释放走 `Ready/BackingAttached → Retired`（复用槽时 `generation+1`）；`Quarantined` 保留 DMA 不提前释放，`release_quarantined` 先尽力 DETACH+UNREF 再归还 DMA 并 `Retired`。设备命令失败或命令路径错误进入 `Quarantined`。公开 API：`create_resource(w,h)`（页数向上取 2 的幂再 `alloc_dma`，CREATE_2D→ATTACH_BACKING）、`resource_flush(handle,rect)`（TRANSFER+FLUSH，Ready→InFlight→Ready）、`release_resource`（DETACH→UNREF→归还 DMA→Retired，任一失败 Quarantined 保留 DMA）、`quarantine_resource`、`release_quarantined`、`resource_info`、`resource_count`、`ResourceHandle{id,generation}`、`ResourceInfo{handle,state,w,h,stride,bytes,bus,pages,dma_kept}`、`ResourceStats{live,quarantined,max_generation}`。旧代次句柄返回 `StaleGeneration`，不存在/已释放句柄返回 `InvalidResource`，表满返回 `ResourceTableFull`。

## 未纳入本片

未实现多 scanout、多段 backing、`RESOURCE_UUID`、fence 超时隔离（当前命令轮询超时会返回错误并进入 `Quarantined`，真实设备超时路径未注入验证）；主资源仍固定单资源单段 4 MiB，通用资源表与主资源分开管理。`RESOURCE_UNREF` 已接入释放/隔离清理路径。

## 验证

- `build/run-017.log`（`--features virtio-gpu`）：`virtio-gpu(resource)` 与 `virtio-gpu(scanout)` 通过；`t_virtio_gpu_resource` 覆盖幂等 `ensure_primary`、越界/零矩形裁剪、`DETACH` 不存在 id 的设备错误翻译。
- `t_virtio_gpu_scanout` 绘制四象限并对局部中心矩形再 flush；在 ADR-907 的 QMP 像素对账中成为第二台仪器的被测对象。
- `t_virtio_gpu_resource` 增生命周期循环：`create_resource(64,64)` → Ready/stride256/bytes16384/pages4/dma_kept；`resource_flush(16,16)` 后仍 Ready；`quarantine_resource` 后 Quarantined 且 `bus`/`dma_kept` 不变、`resource_count.quarantined>=1/live>=1`；`release_quarantined` 后二次 `create_resource(64,64)` 同逻辑 id、`generation+1`、Ready；旧代次 `release_resource` 返回 `StaleGeneration`；非法 id 返回 `InvalidResource`；释放后 `resource_info` 返回 `InvalidResource`、`live==0/quarantined==0/max_generation>=2`。实测 `build/run-033.log` ktests **122/122/0** PASS，资源行 `cycle=[id=0x100 gen=1→2 ... live=0 quar=0] ⇒ true`；组合档 `run-038.log` **194/194/0** PASS。
- 变异：隔离时提前清掉槽内 DMA → `build/run-036.log` `quarantine=false dma_kept=false`、`t_virtio_gpu_resource failed`、判定 FAIL；还原后 `run-037.log`/`run-038.log` 复绿。
- 未验证：真实设备上的 DMA 一致性/IOMMU、4 MiB 以上资源、多资源并发、真实设备命令超时未注入、DMA 分配失败回滚（仅代码路径审查，未单跑故障注入）。

## 风险

- 主资源与 cursor 资源均假设 `DriverCtx` 分配成功且设备即时响应；设备错误后的恢复策略未做隔离态。
- QEMU TCG 验证通过不代表真实 GPU/IOMMU 行为。
## 补记（2026-12-30）：G3 连续 1000 次创建/释放

`t_virtio_gpu_resource` 在既有生命周期循环后追加 1000 次 `create_resource(64,64)` → 校验 Ready/pages=4/dma_kept/bus 非零 → `release_resource`；任一步失败即提前退出并判红。QEMU 10.2.1 TCG 实测 `virtio-gpu` 档 `build/run-039.log`：`loop1000=true loops=1000 live=0 quar=0`，ktests **122/122/0**、`判定=PASS qemu_rc=33`（用时 9.5s）。组合档 `virtio-gpu,framebuffer` 复测 `g5-combo-run.log` **194/194/0** PASS，同一行仍为 `loop1000=true loops=1000`。
