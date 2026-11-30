use core::sync::atomic::{AtomicU32, Ordering};

use host_pvclock::{PvclockError, Reading};

#[repr(C, align(4096))]
pub struct PvclockPage {
    words: [AtomicU32; 8],
}

impl PvclockPage {
    pub const fn new() -> Self {
        Self { words: [const { AtomicU32::new(0) }; 8] }
    }

    pub fn set_word(&self, index: usize, value: u32) {
        self.words[index].store(value, Ordering::Relaxed);
    }

    fn read_word(&self, offset: usize) -> u32 {
        self.words[offset / 4].load(Ordering::Relaxed)
    }
}

pub fn read_stable(page: &PvclockPage, now_tsc: u64, max_retries: u32) -> Result<Reading, PvclockError> {
    host_pvclock::read_stable_with(|offset| page.read_word(offset), now_tsc, max_retries)
}
