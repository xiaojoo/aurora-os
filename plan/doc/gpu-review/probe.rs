// Isolated lab entry only. Appended to output.rs in the throwaway build.
fn lab_usage() -> ((usize, usize), usize, usize) {
    (crate::driver::occupancy(), crate::resource::live_of(crate::virtio::MOD_VIRTIO), crate::mm::reservation_count())
}

fn hold(n: u32) {
    crate::log_info!("flip-lab: hold={}", n);
    let t = crate::tsc::now();
    while crate::tsc::now().wrapping_sub(t) < 6_000_000_000 {
        core::hint::spin_loop();
    }
}

fn lab_run() -> Result<(), FrameError> {
    let mut f = Frame::output()?;
    assert!(f.enable_double_buffer());
    cursor(640, 400, Some(&[0; 64*64]))?;
    f.present_checked()?;
    let mut presenter = super::frame::DesktopPresenter::new(&f)?;
    let baseline = lab_usage();
    crate::log_info!("flip-lab: pair={:?}", baseline);
    hold(0);
    f.put(200, 350, 0x800001)?;
    for n in 1..=10_000u32 {
        assert!(presenter.present(n == 1)?);
        assert!(presenter.pending());
        assert!(matches!(Frame::output(), Err(FrameError::Unavailable)));
        with_gpu(|gpu, key| {
            let rect = Rect::new(0,0,1,1);
            assert!(matches!(gpu.fill(*key, rect, 123), Err(Error::InvalidResource)));
            assert!(matches!(gpu.read_pixel(*key, 200,350), Err(Error::InvalidResource)));
            assert!(matches!(gpu.submit_flip(*key, super::frame::back_buffer(), core::iter::once(rect)), Err(Error::Queue(_))));
            Ok(())
        })?;
        if n == 1 {
            cursor(650, 400, None)?;
        }
        if n < 10_000 {
            let x = if n % 2 == 0 { 200 } else { 900 };
            f.put(x, 350, 0x123456)?;
            assert!(!presenter.present(true)?);
            f.put(x, 350, 0x800000 + n + 1)?;
            assert!(!presenter.present(true)?);
        }
        while presenter.pending() {
            presenter.poll()?;
            core::hint::spin_loop();
        }
        let odd = if n % 2 == 1 { n } else { n-1 };
        let even = n - n%2;
        assert_eq!(read_pixel(200, 350)?, 0x800000+odd);
        assert_eq!(read_pixel(900, 350)?, if even == 0 {0} else {0x800000+even});
        assert_eq!(lab_usage(), baseline);
        if n == 1 || n == 10_000 {
            hold(n);
        }
    }
    assert!(!presenter.present(false)?);
    Ok(())
}

pub(crate) fn lab() -> ! {
    let before = lab_usage();
    crate::log_info!("flip-lab: before={:?}", before);
    start();
    let run = lab_run();
    let slot = core::mem::replace(SCAN.lock().get(), DisplayOutput::InUse);
    let DisplayOutput::VirtioGpu(gpu, _) = slot else { panic!("missing gpu") };
    let reset = gpu.shutdown();
    let after = lab_usage();
    crate::log_info!("flip-lab: run={:?} reset={:?} after={:?}", run, reset, after);
    crate::exit::finish(if run.is_ok() && reset.is_ok() && before == after {
        crate::exit::Code::Success
    } else { crate::exit::Code::Failed })
}
