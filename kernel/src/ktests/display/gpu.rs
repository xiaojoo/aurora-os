use crate::ktest;

/// ADR-239：**图形设备层字节部分**的证人（切片 I 第一层）。
///
/// ## 要证什么
///
/// GPU 与前面几片一样，先做**能被纯函数完整证伪**的部分：
/// `ModeInfo` 的自洽性、pitch 推导、设备识别。
///
/// ## 判据八格
///
/// 1. 合法模式 `validate` 通过；
/// 2. **`bpp=0` 报 `ZeroBpp`**（不是 `NotRgb` —— 根因优先级）；
/// 3. **`bpp` 非 8 倍数报 `BppNotByteMultiple`**（不截断）；
/// 4. **`pitch` 太小报 `PitchTooSmall`** 且带出 `need`；
/// 5. **非 RGB 报 `NotRgb`**；
/// 6. **`bochs_mode` 的 pitch 按 4 对齐**（`1280x800@32` => pitch=5120）；
/// 7. **设备识别**：四个已知 ID 各回对应 `GpuKind`，未知显示类回 `UnknownDisplay`，非显示类回 `None`；
/// 8. `fb_bytes` = `pitch * height`。
///
/// **负样本**：把 `validate` 的 `bpp == 0` 检查去掉 ⇒ 第 2 格红。
fn t_gpu_mode() -> bool {
    use crate::display::gpu::{bochs_mode, GpuKind, ModeError, ModeInfo};
    let mut ok = true;

    let good = ModeInfo { width: 1280, height: 800, pitch: 5120, bpp: 32, memory_model: 1 };

    // ① 合法
    let valid_ok = good.validate().is_ok();
    if !valid_ok {
        crate::log_fatal!("gpu: 合法模式被拒 {:?}", good.validate());
        ok = false;
    }

    // ② bpp = 0
    let zero = ModeInfo { bpp: 0, ..good };
    let zero_ok = zero.validate() == Err(ModeError::ZeroBpp);
    if !zero_ok {
        crate::log_fatal!("gpu: bpp=0 报错不对 {:?}", zero.validate());
        ok = false;
    }

    // ③ bpp 非 8 倍数
    let odd = ModeInfo { bpp: 12, ..good };
    let odd_ok = odd.validate() == Err(ModeError::BppNotByteMultiple(12));
    if !odd_ok {
        crate::log_fatal!("gpu: bpp=12 报错不对 {:?}", odd.validate());
        ok = false;
    }

    // ④ pitch 太小
    let narrow = ModeInfo { pitch: 100, ..good };
    let narrow_ok = narrow.validate() == Err(ModeError::PitchTooSmall { pitch: 100, need: 5120 });
    if !narrow_ok {
        crate::log_fatal!("gpu: pitch 太小报错不对 {:?}", narrow.validate());
        ok = false;
    }

    // ⑤ 非 RGB
    let bgr = ModeInfo { memory_model: 2, ..good };
    let bgr_ok = bgr.validate() == Err(ModeError::NotRgb(2));
    if !bgr_ok {
        crate::log_fatal!("gpu: 非 RGB 报错不对 {:?}", bgr.validate());
        ok = false;
    }

    // ⑥ bochs_mode 的 pitch 对齐
    let bm = bochs_mode(1280, 800, 32);
    let bm_ok = bm.pitch == 5120 && bm.validate().is_ok();
    // 800x600@24 => 800*3 = 2400，已 4 对齐
    let bm2 = bochs_mode(800, 600, 24);
    let bm2_ok = bm2.pitch == 2400 && bm2.validate().is_ok();
    // 801x600@24 => 2403 => 向上对齐 2404
    let bm3 = bochs_mode(801, 600, 24);
    let bm3_ok = bm3.pitch == 2404;
    if !bm_ok || !bm2_ok || !bm3_ok {
        crate::log_fatal!("gpu: bochs_mode pitch 不对 {} / {} / {}", bm.pitch, bm2.pitch, bm3.pitch);
        ok = false;
    }

    // ⑦ 设备识别
    let ids_ok = GpuKind::from_ids(0x1234, 0x1111, 0x03) == Some(GpuKind::Bochs)
        && GpuKind::from_ids(0x1013, 0x00B8, 0x03) == Some(GpuKind::Cirrus)
        && GpuKind::from_ids(0x1B36, 0x0100, 0x03) == Some(GpuKind::Qxl)
        && GpuKind::from_ids(0x1AF4, 0x1050, 0x03) == Some(GpuKind::VirtioGpu)
        && GpuKind::from_ids(0x1AF4, 0x1050, 0x02) == None
        && GpuKind::from_ids(0xABCD, 0x1234, 0x03) == Some(GpuKind::UnknownDisplay)
        && GpuKind::from_ids(0xABCD, 0x1234, 0x02) == None;
    if !ids_ok {
        crate::log_fatal!("gpu: 设备识别不对");
        ok = false;
    }

    // ⑧ fb_bytes
    let bytes_ok = good.fb_bytes() == Some(5120 * 800);
    if !bytes_ok {
        crate::log_fatal!("gpu: fb_bytes 不对 {:?}", good.fb_bytes());
        ok = false;
    }

    crate::log_info!(
        "gpu: 合法={} 零bpp={} 非8倍={} pitch小={} 非RGB={} bochs={} 识别={} 字节={} ⇒ {}",
        valid_ok, zero_ok, odd_ok, narrow_ok, bgr_ok, bm_ok && bm2_ok && bm3_ok, ids_ok, bytes_ok, ok
    );
    ok
}

ktest!(KT_GPU_MODE, t_gpu_mode);


/// ADR-240：**GPU 真设备探测**的证人（切片 I 第二层）。
///
/// ## 要证什么
///
/// ADR-239 是纯函数（喂 ID 回型号）。这一层**真的去读 QEMU 的显卡**。
///
/// ## 判据七格
///
/// 1. PCI 枚举里**能找到** class 0x03 的设备；
/// 2. `probe_device` 成功（ID 能读、目标 BAR 是内存型）；
/// 3. **识别出的型号与 vendor/device 自洽**（`from_ids` 的返回值与读数一致）；
/// 4. **BAR 长度是 2 的幂且非 0**（尺寸成形状）；
/// 5. **`class == 0x03`**（显示类）；
/// 6. `probe_first` 找到的与 `probe_device` 直接调的**一致**；
/// 7. **负样本**：拿一个非显示类设备喂 `probe_device` ⇒ `NotDisplay`。
///
/// **负样本（外部）**：把 QEMU 的 `-vga none` 打开 ⇒ 第 1 格红。
fn t_gpu_probe() -> bool {
    use crate::display::gpu::{probe_device, GpuKind, GpuProbeError};
    let mut ok = true;

    // ① 找设备
    let found = crate::display::gpu::probe_first();
    let (rd, dev) = match found {
        Some(x) => x,
        // Only the standalone GPU variant permits serial-only boot. A present
        // display with a broken BAR must still fail the ADR-240 probe.
        #[cfg(feature = "virtio-gpu")]
        None if crate::pci::info().is_some_and(|i| !i.truncated)
            && crate::pci::first_of_class(0x03).is_none() =>
        {
            crate::log_info!("gpu-probe: no PCI display, serial fallback");
            return true;
        }
        None => {
            crate::log_fatal!("gpu-probe: PCI 里没有可探测的显示设备");
            return false;
        }
    };
    let found_ok = true;

    // ②③④⑤ 读数自洽
    let kind_ok = GpuKind::from_ids(rd.vendor, rd.device, rd.class) == Some(rd.kind);
    let bar_ok = rd.bar_index < 6 && rd.bar != 0 && rd.bar_len.is_power_of_two();
    let class_ok = rd.class == 0x03;
    if !kind_ok || !bar_ok || !class_ok {
        crate::log_fatal!(
            "gpu-probe: 读数不自洽 kind={} bar_len={:#x} class={:#x}",
            kind_ok, rd.bar_len, rd.class
        );
        ok = false;
    }

    // ⑥ probe_first 与 probe_device 一致
    let again = probe_device(&dev);
    let same_ok = again == Ok(rd);
    if !same_ok {
        crate::log_fatal!("gpu-probe: probe_first 与 probe_device 不一致");
        ok = false;
    }

    // ⑦ 负样本：非显示类设备
    let mut not_display_ok = false;
    if let Some(n) = crate::pci::info().map(|i| i.n) {
        for i in 0..n {
            if let Some(d) = crate::pci::dev(i) {
                if d.class() != 0x03 {
                    not_display_ok = probe_device(&d) == Err(GpuProbeError::NotDisplay);
                    break;
                }
            }
        }
    }
    if !not_display_ok {
        crate::log_fatal!("gpu-probe: 非显示类设备没被拒");
        ok = false;
    }

    crate::log_info!(
        "gpu-probe: 找到={} 型号={} vendor={:#06x} device={:#06x} class={:#04x}/{:#04x} bar{}={:#x} len={:#x} 64={} 自洽={} 一致={} 非显示拒={} ⇒ {}",
        found_ok, rd.kind.name(), rd.vendor, rd.device, rd.class, rd.subclass,
        rd.bar_index, rd.bar, rd.bar_len, rd.bar_64, kind_ok && bar_ok && class_ok, same_ok, not_display_ok, ok
    );
    ok
}

ktest!(KT_GPU_PROBE, t_gpu_probe);

#[cfg(any(
    all(feature = "gpu-virgl", feature = "framebuffer"),
    all(feature = "gpu-virgl-lifecycle", feature = "framebuffer"),
))]
compile_error!("VirGL control probes require an unbound GPU, without framebuffer");

// MMIO and DMA slots, backing frames and VA reservations are separate ledgers.
#[cfg(all(feature = "virtio-gpu", not(feature = "framebuffer")))]
fn usage() -> ((usize, usize), usize, usize) {
    use crate::{driver, mm, resource, virtio};
    (driver::occupancy(), resource::live_of(virtio::MOD_VIRTIO), mm::reservation_count())
}

#[cfg(all(feature = "gpu-virgl", not(feature = "framebuffer")))]
fn t_gpu_virgl() -> bool {
    use crate::{driver, pci, sign};
    let Some(info) = pci::info().filter(|info| !info.truncated) else { return false };
    let Some(dev) = (0..info.n).filter_map(pci::dev).find(|d| {
        d.class() == 3 && d.vendor == 0x1af4 && d.device == 0x1050
    }) else {
        crate::log_fatal!("gpu-virgl: missing VirtIO GPU");
        return false;
    };
    let before = usage();
    let run = driver::virtio_gpu::probe_virgl(&dev, |index, cap, payload| {
        let w = sign::words(&sign::digest(payload));
        crate::log_info!(
            "gpu-virgl: index={} id={} version={} bytes={} sha256={:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}",
            index, cap.id, cap.max_version, payload.len(),
            w[0], w[1], w[2], w[3], w[4], w[5], w[6], w[7]
        );
    });
    let after = usage();
    if run.is_err() || before != after {
        crate::log_fatal!("gpu-virgl: run={:?} before={:?} after={:?}", run, before, after);
        return false;
    }
    crate::log_info!("gpu-virgl: reset=true reclaimed=true before={:?} after={:?}", before, after);
    true
}

#[cfg(all(feature = "gpu-virgl", not(feature = "framebuffer")))]
ktest!(KT_GPU_VIRGL, t_gpu_virgl);

#[cfg(all(feature = "gpu-virgl-lifecycle", not(feature = "framebuffer")))]
fn t_gpu_virgl_lifecycle() -> bool {
    use crate::{driver, pci};
    let Some(info) = pci::info().filter(|info| !info.truncated) else { return false };
    let Some(dev) = (0..info.n).filter_map(pci::dev).find(|d| {
        d.class() == 3 && d.vendor == 0x1af4 && d.device == 0x1050
    }) else {
        crate::log_fatal!("gpu-virgl-lifecycle: missing VirtIO GPU");
        return false;
    };
    let before = usage();
    let mut steps = 0usize;
    let run = driver::virtio_gpu::probe_virgl_lifecycle(&dev, |step, _fence| {
        steps += 1;
        let _ = step;
    });
    let after = usage();
    if run.is_err() || steps != 6 || before != after {
        crate::log_fatal!(
            "gpu-virgl-lifecycle: run={:?} steps={} before={:?} after={:?}",
            run, steps, before, after
        );
        return false;
    }
    crate::log_info!(
        "gpu-virgl-lifecycle: reset=true reclaimed=true steps={} before={:?} after={:?}",
        steps, before, after
    );
    true
}

#[cfg(all(feature = "gpu-virgl-lifecycle", not(feature = "framebuffer")))]
ktest!(KT_GPU_VIRGL_LIFECYCLE, t_gpu_virgl_lifecycle);

// The combined variant has already bound the device. Never reset a live display.
#[cfg(all(feature = "virtio-gpu", not(any(feature = "framebuffer", feature = "gpu-virgl"))))]
mod scanout {
    use super::usage;
    use crate::display::buffer::{BufferLayout, PixelFormat};
    use crate::display::gpu::GpuKind;
    use crate::driver::virtio_gpu::{Error, Rect, Scanout};
    use crate::{driver, mm, pci};

    const CYCLES: usize = 1000;
    const FORMAT: PixelFormat = PixelFormat::B8G8R8X8Unorm;

    fn exercise_resources(gpu: &mut Scanout) -> Result<(), Error> {
        let baseline = usage();
        // A valid payload shorter than u32::MAX rounds up to 4 GiB. Exercise
        // the allocator's refusal only where this cannot consume real memory.
        let huge = BufferLayout::new(32768, 32767, 131072, FORMAT).map_err(|_| Error::Geometry)?;
        let pages = huge.dma_size(mm::PAGE).ok_or(Error::Geometry)? / mm::PAGE;
        if pages > mm::free_frames() {
            match gpu.create(huge) {
                Err(Error::Driver(driver::DriverError::ResourceExhausted)) if usage() == baseline => {
                    crate::log_info!("gpu: oom=refused pages={} reclaimed=true", pages);
                }
                Err(e) => return Err(e),
                Ok(_) => return Err(Error::InvalidResource),
            }
        }

        let small = BufferLayout::new(32, 32, 128, FORMAT).map_err(|_| Error::Geometry)?;
        let mut previous = None;
        for cycle in 1..=CYCLES {
            let key = gpu.create(small)?;
            // Check the stale key *after* reusing the device resource ID.
            let pixel = Rect::new(0, 0, 1, 1);
            if let Some(old) = previous {
                if !matches!(gpu.fill(old, pixel, 0), Err(Error::InvalidResource)) {
                    crate::log_fatal!("gpu: stale key accepted cycle={}", cycle);
                    return Err(Error::InvalidResource);
                }
            }
            gpu.fill(key, pixel, 0)?;
            gpu.retire(key)?;
            if usage() != baseline {
                crate::log_fatal!("gpu: resource leak cycle={} before={:?} after={:?}", cycle, baseline, usage());
                return Err(Error::InvalidResource);
            }
            previous = Some(key);
        }
        Ok(())
    }

    // ADR-758: QMP captures before releasing the guest. Different make codes
    // ('a', 'b') prevent a repeated first key from releasing the second frame.
    fn wait_for_capture(frame: u8, fence: u64, make: u8) {
        if cfg!(feature = "ps2-kbd") {
            // IRQ1 already belongs to the keyboard driver. Don't steal input.
            crate::log_info!("gpu: frame={} release=ps2-kbd", frame);
            return;
        }
        let (released, _, _) = super::super::capture_barrier(make, || {
            crate::log_info!(
                "gpu: frame={} ready fence={} skip_transfer={}",
                frame, fence, cfg!(feature = "fault-gpu-skip-transfer")
            );
        });
        if released {
            crate::log_info!("gpu: frame={} release=key", frame);
        } else {
            crate::log_warn!("gpu: frame={} release=timeout", frame);
        }
    }

    // An invalid or duplicate stress request must not silently run the two-frame test.
    fn stress_requested() -> Option<bool> {
        use crate::boot::limine::{boot_cmdline, BootCmdline};
        let args = match boot_cmdline() {
            BootCmdline::Absent => return Some(false),
            BootCmdline::Invalid => return None,
            BootCmdline::Present(args) => args,
        };
        let mut stress = false;
        for arg in args.split(u8::is_ascii_whitespace) {
            if arg == b"aurora.gpu-stress" || arg.starts_with(b"aurora.gpu-stress=") {
                if stress || arg != b"aurora.gpu-stress=10000" || cfg!(feature = "fault-gpu-skip-transfer") {
                    return None;
                }
                stress = true;
            }
        }
        Some(stress)
    }

    fn draw_frames(gpu: &mut Scanout, stress: bool) -> Result<(), Error> {
        let layout = BufferLayout::new(1280, 800, 5120, FORMAT).map_err(|_| Error::Geometry)?;
        let key = gpu.create(layout)?;
        for (x, y, color) in [
            (0, 0, 0xff0000), (640, 0, 0x00ff00),
            (0, 400, 0x0000ff), (640, 400, 0xffffff),
        ] {
            gpu.fill(key, Rect::new(x, y, 640, 400), color)?;
        }
        gpu.fill(key, Rect::new(23, 41, 64, 16), 0xff00ff)?;
        let first = gpu.present(key, Rect::new(0, 0, layout.width, layout.height))?;
        wait_for_capture(1, first, 0x1e);

        // Move a magenta tile inside the white quadrant, then clear the whole
        // square to black. Each update changes pixels and the final PPM stays G4.
        let dirty = Rect::new(1001, 701, 32, 32);
        let baseline = usage();
        let mut last = first;
        let updates = if stress { 10_000 } else { 1 };
        for step in 0..updates {
            let (area, color) = if stress && step % 2 == 0 {
                (Rect::new(dirty.x + (step / 2) % 17, dirty.y, 16, 16), 0xff00ff)
            } else {
                (dirty, 0)
            };
            gpu.fill(key, area, color)?;
            let fence = gpu.present(key, area)?;
            // Once bound, every stress update needs exactly TRANSFER and FLUSH.
            if fence <= last || (stress && (fence - last != 2 || usage() != baseline)) {
                return Err(Error::InvalidResource);
            }
            last = fence;
        }
        wait_for_capture(2, last, 0x30);
        gpu.retire(key)
    }

    fn t_gpu_scanout() -> bool {
        let Some(stress) = stress_requested() else { return false };
        let Some(info) = pci::info() else {
            crate::log_fatal!("gpu: PCI enumeration unavailable");
            return false;
        };
        let dev = (0..info.n).filter_map(pci::dev).find(|d| {
            GpuKind::from_ids(d.vendor, d.device, d.class()) == Some(GpuKind::VirtioGpu)
        });
        let Some(dev) = dev else {
            if info.truncated {
                crate::log_fatal!("gpu: PCI enumeration truncated");
                return false;
            }
            crate::log_info!("gpu: fallback=serial reason=no-device");
            return !stress;
        };
        let baseline = usage();
        let mut gpu = match Scanout::open(&dev) {
            Ok(gpu) => gpu,
            Err(Error::NoScanout) if usage() == baseline => {
                crate::log_info!("gpu: fallback=serial reason=no-scanout");
                return !stress;
            }
            Err(e) => {
                crate::log_fatal!("gpu: open failed {:?} before={:?} after={:?}", e, baseline, usage());
                return false;
            }
        };
        let run = exercise_resources(&mut gpu).and_then(|()| draw_frames(&mut gpu, stress));
        // Always try a confirmed reset, even on a command timeout. The driver
        // retains possibly device-owned mappings if reset fails.
        let shutdown = gpu.shutdown();
        let after = usage();
        if run.is_err() || shutdown.is_err() || after != baseline {
            crate::log_fatal!(
                "gpu: run={:?} shutdown={:?} before={:?} after={:?}",
                run, shutdown, baseline, after
            );
            return false;
        }
        crate::log_info!("gpu: scanout=ok cycles={} stale=true reclaimed=true", CYCLES);
        true
    }

    crate::ktest!(KT_GPU_SCANOUT, t_gpu_scanout);
}
