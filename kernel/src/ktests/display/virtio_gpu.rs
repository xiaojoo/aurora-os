//! ADR-905～908：VirtIO-GPU 2D 驱动内核侧判据（`virtio-gpu` 特性）。
//!
//! 宿主机侧第二台仪器：`tools/gpu_probe.py --live-check <aurora.py 的 QMP 日志>` 或
//! `tools/aurora.py run --features virtio-gpu` 的 `virtio-gpu` QMP 分支会抓
//! `screendump` 并核对这里的四象限 + 中心锚点颜色。

use crate::ktest;

fn t_virtio_gpu_transport() -> bool {
    use crate::driver::virtio_gpu::{init, info, proto_selftest, read_status};
    let mut ok = true;

    let pure = proto_selftest();
    if !pure {
        crate::log_fatal!("virtio-gpu(transport): proto_selftest 失败（fence/响应类型/长度负样本必须拒绝）");
        ok = false;
    }
    let ev_read0 = crate::driver::virtio_gpu::events_read();
    let ev_ok = match ev_read0 {
        Ok(mask) => crate::driver::virtio_gpu::events_clear(mask).is_ok(),
        Err(_) => false,
    };

    let inf = match init() {
        Ok(i) => i,
        Err(e) => {
            crate::log_fatal!("virtio-gpu(transport): init 失败 {}", e.name());
            crate::log_info!("virtio-gpu(transport): init_err={} proto={} ⇒ false", e.name(), pure);
            return false;
        }
    };
    let live = info().is_some();
    let id_ok = inf.vendor == 0x1AF4 && inf.device == 0x1050;
    let ver_ok = inf.df1 & 1 == 1;
    let q_ok = inf.num_queues >= 2
        && inf.q0_size == 64
        && inf.q1_size == 16
        && inf.q0_max >= 64
        && inf.q1_max >= 16
        && inf.q0_size <= inf.q0_max
        && inf.q1_size <= inf.q1_max;
    let st_ok = inf.status & 0x04 != 0 // DRIVER_OK
        && inf.status & 0x08 != 0 // FEATURES_OK
        && inf.status & 0x80 == 0; // FAILED
    let st_now = read_status().unwrap_or(0);
    let mode_ok = inf.screen_w > 0
        && inf.screen_h > 0
        && inf.screen_w <= 1280
        && inf.screen_h <= 800
        && inf.enabled_modes >= 1
        && inf.pmodes.iter().any(|m| m.enabled && m.w == inf.screen_w && m.h == inf.screen_h);

    if !live || !id_ok || !ver_ok || !q_ok || !st_ok || !mode_ok || !ev_ok || st_now != inf.status {
        crate::log_fatal!(
            "virtio-gpu(transport): live={} id={} ver={} q={} st={} st_now={:#x} mode={}",
            live, id_ok, ver_ok, q_ok, st_ok, st_now, mode_ok
        );
        crate::log_fatal!("virtio-gpu(transport): events_read/clear={} ev={:?}", ev_ok, ev_read0);
        ok = false;
    }
    crate::log_info!(
        "virtio-gpu(transport): vendor={:#06x} device={:#06x} df0={:#x} df1={:#x} queues={} q0_max={} q0_size={} q1_max={} q1_size={} notify_off=({},{}) status={:#04x} screen={}x{} modes={} proto={} events={} ⇒ {}",
        inf.vendor, inf.device, inf.df0, inf.df1, inf.num_queues,
        inf.q0_max, inf.q0_size, inf.q1_max, inf.q1_size,
        inf.q0_notify_off, inf.q1_notify_off, inf.status,
        inf.screen_w, inf.screen_h, inf.enabled_modes, pure, ev_ok, ok
    );
    ok
}

ktest!(KT_VIRTIO_GPU_TRANSPORT, t_virtio_gpu_transport);

fn t_virtio_gpu_resource() -> bool {
    use crate::driver::virtio_gpu::{
        ensure_primary, flush_rect, info, gpu_proto as proto, release_primary, send_nodata, write_rect_with, Rect,
    };
    let mut ok = true;
    let inf = match crate::driver::virtio_gpu::init() {
        Ok(i) => i,
        Err(e) => {
            crate::log_fatal!("virtio-gpu(resource): init 失败 {}", e.name());
            return false;
        }
    };
    let p = match ensure_primary() {
        Ok(p) => p,
        Err(e) => {
            crate::log_fatal!("virtio-gpu(resource): ensure_primary 失败 {}", e.name());
            crate::log_info!("virtio-gpu(resource): ensure_err={} ⇒ false", e.name());
            return false;
        }
    };
    let p2 = ensure_primary().unwrap_or(p);
    let idem = p == p2;
    let shape_ok = p.id == 1
        && p.w == inf.screen_w
        && p.h == inf.screen_h
        && p.stride == p.w * 4
        && p.bytes == p.stride * p.h
        && p.bytes as usize <= crate::driver::virtio_gpu::BACKING_BYTES
        && p.backing_pages == 1024
        && p.bus != 0
        && p.bus & 0xfff == 0;
    let off_ok = p.row_off(0, 0) == Some(0)
        && p.row_off(p.w - 1, p.h - 1) == Some((p.bytes - 4) as usize)
        && p.row_off(p.w, 0).is_none()
        && p.row_off(0, p.h).is_none();
    // 设备错误必须被翻译成 DeviceResp(err_code)，不能吞成成功。
    // 用未知控制类型 0xDEAD 触发 ERR_UNSPEC（DETACH 不存在的 id 在 QEMU 里未必报错，
    // 拿它当负样本会红得没有意义）。
    let mut bad = [0u8; 24];
    bad[0..4].copy_from_slice(&0x0000_DEADu32.to_le_bytes());
    let err_resp = match send_nodata(&bad[..]) {
        Err(crate::driver::virtio_gpu::GpuError::DeviceResp(t)) => proto::is_error_resp(t),
        _ => false,
    };
    let zero_flush = flush_rect(Rect::new(p.w, p.h, 10, 10)) == Ok(Rect::new(0, 0, 0, 0));
    // 越界写必须先裁剪：右下越界 8 像素的 16×16 → 只剩 8×8。
    let clipped = write_rect_with(Rect::new(p.w - 8, p.h - 8, 16, 16), |_, _| 0);
    let clip_ok = clipped == Ok(Rect::new(p.w - 8, p.h - 8, 8, 8));
    // G3 生命周期：创建 → Ready → InFlight/Ready → Quarantined(保留 DMA) → 清理 → 代次递增旧句柄失效。
    use crate::driver::virtio_gpu::{
        create_resource, quarantine_resource, release_quarantined, release_resource, resource_count,
        resource_flush, resource_info, GpuError, ResourceHandle, ResourceState,
    };
    let mut cycle_ok = true;
    let r1 = match create_resource(64, 64) {
        Ok(r) => r,
        Err(e) => {
            crate::log_fatal!("virtio-gpu(resource): create_resource 失败 {}", e.name());
            cycle_ok = false;
            // 占位避免后续使用未初始化；下面据此跳过 cycle 检查。
            crate::driver::virtio_gpu::ResourceInfo {
                handle: ResourceHandle { id: 0, generation: 0 }, state: ResourceState::Free,
                w: 0, h: 0, stride: 0, bytes: 0, bus: 0, pages: 0, dma_kept: false,
            }
        }
    };
    let created_ok = cycle_ok && r1.state == ResourceState::Ready && r1.w == 64 && r1.h == 64
        && r1.stride == 256 && r1.bytes == 16384 && r1.pages == 4 && r1.dma_kept && r1.bus != 0;
    let fl = resource_flush(r1.handle, Rect::new(0, 0, 16, 16));
    let flush_ok = fl == Ok(Rect::new(0, 0, 16, 16))
        && resource_info(r1.handle).map(|i| i.state == ResourceState::Ready).unwrap_or(false);
    let q_ok = match quarantine_resource(r1.handle) {
        Ok(q) => q.state == ResourceState::Quarantined && q.dma_kept && q.bus == r1.bus,
        Err(_) => false,
    };
    let q_stats = resource_count();
    let qstat_ok = q_stats.quarantined >= 1 && q_stats.live >= 1;
    let cleanup_ok = release_quarantined(r1.handle).is_ok();
    let r2 = match create_resource(64, 64) {
        Ok(r) => r,
        Err(e) => {
            crate::log_fatal!("virtio-gpu(resource): 二次 create_resource 失败 {}", e.name());
            cycle_ok = false;
            r1
        }
    };
    let gen_ok = cycle_ok && r2.handle.id == r1.handle.id && r2.handle.generation == r1.handle.generation + 1
        && r2.state == ResourceState::Ready;
    let stale_ok = matches!(release_resource(r1.handle), Err(GpuError::StaleGeneration));
    let illegal_ok = matches!(release_resource(ResourceHandle { id: 0xDEAD, generation: 1 }), Err(GpuError::InvalidResource));
    let release_ok = release_resource(r2.handle).is_ok();
    let gone_ok = matches!(resource_info(r2.handle), Err(GpuError::InvalidResource));
    let stats_end = resource_count();
    let end_ok = stats_end.live == 0 && stats_end.quarantined == 0 && stats_end.max_generation >= 2;
    // G3 验收：连续创建、释放 1000 次，资源表占用必须回到零。
    let mut loop_ok = true;
    let mut i = 0usize;
    while i < 1000 {
        match create_resource(64, 64) {
            Ok(r) => {
                if r.state != ResourceState::Ready || r.pages != 4 || !r.dma_kept || r.bus == 0
                    || release_resource(r.handle).is_err()
                {
                    loop_ok = false;
                    break;
                }
            }
            Err(_) => {
                loop_ok = false;
                break;
            }
        }
        i += 1;
    }
    let loop_stats = resource_count();
    let loop_done = loop_ok && i == 1000 && loop_stats.live == 0 && loop_stats.quarantined == 0;
    if !idem || !shape_ok || !off_ok || !err_resp || !zero_flush || !clip_ok
        || !created_ok || !flush_ok || !q_ok || !qstat_ok || !cleanup_ok || !gen_ok
        || !stale_ok || !illegal_ok || !release_ok || !gone_ok || !end_ok || !loop_done
    {
        crate::log_fatal!(
            "virtio-gpu(resource): idem={} shape={} off={} err_resp={} zero_flush={} clip={} lifecycle=[created={} flush={} quarantine={} qstat={} cleanup={} gen={} stale={} illegal={} release={} gone={} end={} loop1000={} loops={}]",
            idem, shape_ok, off_ok, err_resp, zero_flush, clip_ok,
            created_ok, flush_ok, q_ok, qstat_ok, cleanup_ok, gen_ok, stale_ok, illegal_ok, release_ok, gone_ok, end_ok,
            loop_done, i
        );
        ok = false;
    }
    crate::log_info!(
        "virtio-gpu(resource): res={} {}x{} stride={} bytes={} pages={} bus={:#x} idem={} off={} err_resp={} zero_flush={} clip={} cycle=[id={:#x} gen={}→{} ready={} flush={} quarantine={} dma_kept={} cleanup={} stale={} illegal={} release={} live={} quar={} loop1000={} loops={}] ⇒ {}",
        p.id, p.w, p.h, p.stride, p.bytes, p.backing_pages, p.bus, idem, off_ok, err_resp, zero_flush, clip_ok,
        r2.handle.id, r1.handle.generation, r2.handle.generation, created_ok, flush_ok, q_ok, q_ok, cleanup_ok,
        stale_ok, illegal_ok, release_ok, stats_end.live, stats_end.quarantined, loop_done, i, ok
    );
    // 本用例不释放主资源：后续 scanout/光标测试与产品路径要复用它。
    let _ = release_primary; // 让清理入口在特性档里有调用点；真正释放留给退出/重初始化。
    ok
}

ktest!(KT_VIRTIO_GPU_RESOURCE, t_virtio_gpu_resource);

fn t_virtio_gpu_scanout() -> bool {
    use crate::driver::virtio_gpu::{ensure_primary, present_rect_with, set_scanout_full, Rect};
    let mut ok = true;
    let p = match ensure_primary() {
        Ok(p) => p,
        Err(e) => {
            crate::log_fatal!("virtio-gpu(scanout): ensure_primary 失败 {}", e.name());
            return false;
        }
    };
    let full = Rect::new(0, 0, p.w, p.h);
    let scan = set_scanout_full(full);
    if scan.is_err() {
        crate::log_fatal!("virtio-gpu(scanout): set_scanout 失败");
        ok = false;
    }
    let w = p.w;
    let h = p.h;
    let (cx, cy) = (w / 2, h / 2);
    let drawn = present_rect_with(full, |x, y| {
        // 四象限 + 中心白色 32×32；像素值 0xAARRGGBB（BGRA 内存序）。
        if x >= cx - 16 && x < cx + 16 && y >= cy - 16 && y < cy + 16 {
            0xFFFF_FFFF
        } else if y < h / 2 {
            if x < w / 2 { 0xFFFF_0000 } else { 0xFF00_FF00 }
        } else if x < w / 2 {
            0xFF00_00FF
        } else {
            0xFFFF_FF00
        }
    });
    let drawn_ok = drawn == Ok(full);
    // 只重画中心 32×32 再 flush 一次，验证局部脏矩形链路（G5 预演）。
    let center = Rect::new(cx - 16, cy - 16, 32, 32);
    let center_ok = present_rect_with(center, |_, _| 0xFFFF_FFFF) == Ok(center);
    if !drawn_ok || !center_ok {
        crate::log_fatal!("virtio-gpu(scanout): 绘制失败 full={:?} center={}", drawn, center_ok);
        ok = false;
    }
    crate::log_info!(
        "virtio-gpu(scanout): 扫描锚点就绪 res=1 scanout=0 rect={}x{} TL=0xFFFF0000 TR=0xFF00FF00 BL=0xFF0000FF BR=0xFFFFFF00 中心=0xFFFFFFFF 画={} 局部={} ⇒ {}",
        w, h, drawn_ok, center_ok, ok
    );
    // 宿主 QMP 截图要在这帧还在屏上时抓到：锚点行打出后停留 ~1.2 s，
    // 然后才让后续用例与 exit 继续（否则锚点行与退出之间可能不到 50 ms，截到空屏）。
    let t0 = crate::tsc::now();
    let budget = crate::clock::hz().map_or(1_200_000, |hz| hz * 1200 / 1000);
    while crate::tsc::now().wrapping_sub(t0) < budget {
        core::hint::spin_loop();
    }
    // G6 验收：连续上屏 10000 帧不泄漏资源表/DMA 句柄（每帧只写中心 1×1 并 FLUSH）。
    // 精确合区：两块水平相接的 1×1 合并为一块 2×1，面积不变（仅 framebuffer 档编入 submit）。
    let mut merge_ok = true;
    #[cfg(feature = "framebuffer")]
    {
        let mut merged = [crate::display::submit::DirtyRect { x: 0, y: 0, w: 0, h: 0 }; 2];
        let mn = crate::display::submit::coalesce_rects(
            &[
                crate::display::submit::DirtyRect { x: 4, y: 7, w: 1, h: 1 },
                crate::display::submit::DirtyRect { x: 5, y: 7, w: 1, h: 1 },
            ], &mut merged);
        merge_ok = mn == 1 && merged[0].x == 4 && merged[0].y == 7 && merged[0].w == 2 && merged[0].h == 1;
        if !merge_ok {
            crate::log_fatal!("virtio-gpu(scanout): coalesce=false n={} {:?}", mn, merged[0]);
            ok = false;
        }
    }
    let before = crate::driver::virtio_gpu::resource_count();
    let mut frames_ok = true;
    let mut f = 0usize;
    while f < 10000 {
        if present_rect_with(Rect::new(cx, cy, 1, 1), |_, _| 0xFFFF_FFFF) != Ok(Rect::new(cx, cy, 1, 1)) {
            frames_ok = false;
            break;
        }
        f += 1;
    }
    let after = crate::driver::virtio_gpu::resource_count();
    let frames10000 = frames_ok && f == 10000
        && after.live == before.live && after.quarantined == before.quarantined;
    if !frames10000 {
        crate::log_fatal!(
            "virtio-gpu(scanout): frames10000=false frames={} live={}→{} quar={}→{}",
            f, before.live, after.live, before.quarantined, after.quarantined
        );
        ok = false;
    }
    crate::log_info!(
        "virtio-gpu(scanout): merge={} frames10000={} frames={} live={}→{} quar={}→{} ⇒ {}",
        merge_ok, frames10000, f, before.live, after.live, before.quarantined, after.quarantined, ok
    );
    ok
}

ktest!(KT_VIRTIO_GPU_SCANOUT, t_virtio_gpu_scanout);

fn t_virtio_gpu_cursor() -> bool {
    use crate::driver::virtio_gpu::cursor::{arrow_pixel, ensure_cursor, hide_cursor, move_cursor, stats};
    let mut ok = true;
    if crate::driver::virtio_gpu::init().is_err() {
        crate::log_fatal!("virtio-gpu(cursor): init 失败");
        return false;
    }
    let pure = arrow_pixel(0, 0) == 0xFF00_0000
        && arrow_pixel(2, 5) == 0xFFFF_FFFF
        && arrow_pixel(63, 63) == 0
        && arrow_pixel(12, 0) == 0;
    if !pure {
        crate::log_fatal!("virtio-gpu(cursor): arrow_pixel 自检失败");
        ok = false;
    }
    let c1 = match ensure_cursor(100, 80) {
        Ok(s) => s,
        Err(e) => {
            crate::log_fatal!("virtio-gpu(cursor): ensure_cursor 失败 {}", e.name());
            crate::log_info!("virtio-gpu(cursor): ensure_err={} ⇒ false", e.name());
            return false;
        }
    };
    let shape_ok = c1.id == 2 && c1.w == 64 && c1.h == 64 && c1.bytes == 16384 && c1.updates >= 1;
    let updated = ensure_cursor(120, 90).map(|s| s.updates >= c1.updates + 1).unwrap_or(false);
    let moved = move_cursor(200, 160).map(|s| s.moves >= 1).unwrap_or(false);
    let st = stats();
    let stats_ok = st.map(|s| s.updates >= 2 && s.moves >= 1).unwrap_or(false);
    let hide_ok = hide_cursor().is_ok();
    if !shape_ok || !updated || !moved || !stats_ok || !hide_ok {
        crate::log_fatal!(
            "virtio-gpu(cursor): pure={} shape={} update={} move={} stats={} hide={}",
            pure, shape_ok, updated, moved, stats_ok, hide_ok
        );
        ok = false;
    }
    crate::log_info!(
        "virtio-gpu(cursor): res={} {}x{} bytes={} pure={} shape={} update={} move={} stats={} hide={} ⇒ {}",
        c1.id, c1.w, c1.h, c1.bytes, pure, shape_ok, updated, moved, stats_ok, hide_ok, ok
    );
    ok
}

ktest!(KT_VIRTIO_GPU_CURSOR, t_virtio_gpu_cursor);

/// ADR-908（M5）：统一显示输出 + 精确脏矩形 + 硬件光标产品路径的 ktest。
/// 仅在同时编入 `framebuffer` 与 `virtio-gpu` 时运行（产品组合档）。
#[cfg(all(feature = "framebuffer", feature = "virtio-gpu"))]
fn t_virtio_gpu_output() -> bool {
    use crate::display::output::{self, OutputKind};
    let mut ok = true;
    if crate::driver::virtio_gpu::init().is_err() {
        crate::log_fatal!("display-output: gpu init 失败");
        return false;
    }
    let kind = output::active_kind();
    let kind_ok = kind == OutputKind::VirtioGpu && output::use_gpu();
    let geo = output::geometry();
    let geo_ok = matches!(geo, Some((1280, 800, 5120)));
    // GPU 直接上屏一块 16×16（颜色由回调产生）；零矩形也必须 Ok（裁剪为空不发命令）。
    let block_ok = output::gpu_present_rect(64, 48, 16, 16, |x, y| {
        if (x + y) % 2 == 0 { 0xFFFF_0000 } else { 0xFF00_FF00 }
    })
    .is_ok();
    let zero_ok = output::gpu_present_rect(0, 0, 0, 0, |_, _| 0).is_ok();
    // 硬件光标：首次 ensure + 再移动；hide 后 hardware_cursor_active 变 false。
    let c1 = output::cursor_update(150, 120);
    let c2 = output::cursor_update(180, 140);
    let active = output::hardware_cursor_active();
    let hidden = output::cursor_hide();
    let inactive_after = !output::hardware_cursor_active();
    // Frame::present 在 GPU 激活时走 GPU 分支：开双缓冲写一像素再 present，必须不 panic 且
    // 清掉脏标记（再 present 一次是 no-op）。
    let frame_ok = match crate::display::frame::Frame::init() {
        Ok(mut f) => {
            let db = f.enable_double_buffer();
            let put = f.put(100, 100, 0x00FF_00).is_ok();
            f.present();
            f.present();
            db && put
        }
        Err(_) => false,
    };
    if !kind_ok || !geo_ok || !block_ok || !zero_ok || !c1 || !c2 || !active || !hidden || !inactive_after || !frame_ok {
        crate::log_fatal!(
            "display-output: kind={:?} geo={:?} block={} zero={} cursor={}/{} active={} hide={} after={} frame={}",
            kind, geo, block_ok, zero_ok, c1, c2, active, hidden, inactive_after, frame_ok
        );
        ok = false;
    }
    crate::log_info!(
        "display-output: kind={:?} geo={:?} gpu_block={} zero={} cursor={}/{} active={} hide={} inactive={} frame={} ⇒ {}",
        kind, geo, block_ok, zero_ok, c1, c2, active, hidden, inactive_after, frame_ok, ok
    );
    ok
}

#[cfg(all(feature = "framebuffer", feature = "virtio-gpu"))]
ktest!(KT_VIRTIO_GPU_OUTPUT, t_virtio_gpu_output);