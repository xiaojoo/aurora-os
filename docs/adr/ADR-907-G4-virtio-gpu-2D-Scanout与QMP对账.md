# ADR-907：G4——VirtIO-GPU 2D Scanout 与 QMP 截图宿主机对账

状态：已采纳
实现状态：已实现并通过验证（2026-12-30）
关联：ADR-906（资源与 backing）、ADR-170/ADR-364（既有 framebuffer QMP 对账）、`tools/gpu_probe.py`。

## 决策

1. **扫描测试图案**：`t_virtio_gpu_scanout` 用 `present_rect_with` 写满 1280×800：四象限红/绿/蓝/黄，中心 32×32 白；随后只对中心局部矩形再 `flush_rect`，打锚点 `virtio-gpu(scanout): 扫描锚点就绪` 并驻留约 1.2 秒供宿主机截图。
2. **宿主机第二仪器**：`tools/aurora.py` 在 `virtio-gpu` 档启用 QMP worker：删除旧 `build/qmp-shot-gpu.ppm`，等串口锚点后调用 `qmp_inject_and_shoot(..., inject_key=False)` 执行 QMP `screendump`。QEMU 仍用 `-vga none -device virtio-gpu-pci,xres=1280,yres=800`。
3. **独立像素判据**：`tools/gpu_probe.py` 新增 `read_ppm`、`check_scanout_pixels(w,h,rgb)`、`check_scanout_ppm` 与 CLI `--check-ppm PATH [--width 1280 --height 800]`；按独立几何采样左上红、右上绿、左下蓝、右下黄、中心白及中心外左上象限红，不读取内核日志里的坐标。`--self-test` 扩展到三配置正向、6 条配置变异、合成 32×20 像素正向、3 条像素变异与截断缓冲拒绝。
4. **已知缺陷与修正**：首轮 M4 截图中心判红；定位为 `TRANSFER_TO_HOST_2D.offset` 写成 0（应为中心矩形左上角字节偏移），修正 `gpu_res.rs` 的 `transfer_locked` 后中心变白并通过。该缺陷只有宿主机像素采样能看出，内核自报全真，是第二台仪器的直接价值证据。

## 验证读数

- 正向：WSL `build/m4-run.log` `判定=PASS qemu_rc=33`；`build/qmp-shot-gpu.ppm` 1280×800（3,072,016 字节）；`python3 tools/gpu_probe.py --check-ppm build/qmp-shot-gpu.ppm` → `PASS（1280x800 四象限+中心锚点符合）`。
- 变异 1：`gpu_res.rs` 中 transfer offset 改回 0 → `build/m4-mut1.log` `--check-ppm` FAIL（中心红）；还原后复绿。
- 变异 2：ktest 中心白改红 → `build/m4-mut2.log` `--check-ppm` FAIL；还原后复绿。
- `gpu_probe.py --self-test` PASS（含新增 PPM/像素变异）。
- 未验证：真实设备、非 1280×800 模式、fence/完成中断、截图以外的页面撕裂或性能；完整判定矩阵与真机未跑。

## 边界

本片明确为 **VirtIO-GPU 2D 显示驱动，像素仍由 CPU 生成**，不是 GPU 加速渲染；窗口系统与产品显示路径接入见 ADR-908。