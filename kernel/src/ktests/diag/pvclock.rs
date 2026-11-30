use crate::arch::x86_64::pvclock::{self, PvclockPage};
use crate::ktest;
use host_pvclock::PvclockError;

static PAGE: PvclockPage = PvclockPage::new();

fn seed() {
    for index in 0..8 {
        PAGE.set_word(index, 0);
    }
    PAGE.set_word(0, 2);
    PAGE.set_word(2, 1_000);
    PAGE.set_word(4, 5_000);
    PAGE.set_word(6, 1_000_000_000);
    PAGE.set_word(7, (host_pvclock::TSC_STABLE as u32) << 8);
}

fn t_pvclock_synthetic() -> bool {
    seed();
    let aligned = core::mem::align_of::<PvclockPage>() == 4096;
    let stable = match pvclock::read_stable(&PAGE, 1_500, 0) {
        Ok(reading) => reading.system_ns == 5_116 && reading.flags == host_pvclock::TSC_STABLE,
        Err(_) => false,
    };
    PAGE.set_word(0, 3);
    let odd_rejected = matches!(pvclock::read_stable(&PAGE, 1_500, 0), Err(PvclockError::RetryExhausted));
    PAGE.set_word(0, 2);
    PAGE.set_word(7, 64);
    let shift_rejected = matches!(pvclock::read_stable(&PAGE, 1_500, 0), Err(PvclockError::InvalidShift));
    let ok = aligned && stable && odd_rejected && shift_rejected;
    crate::log_info!(
        "pvclock-synthetic: 对齐={} 稳定读={} 奇版本拒={} 坏shift拒={} ⇒ {}",
        aligned, stable, odd_rejected, shift_rejected, ok
    );
    ok
}

ktest!(KT_PVCLOCK_SYNTHETIC, t_pvclock_synthetic);
