#![no_main]

use libfuzzer_sys::fuzz_target;


fuzz_target!(|data: &[u8]| {
    if data.len() < 20 {
        return;
    }
    let word = |o: usize| u32::from_le_bytes(data[o..o + 4].try_into().unwrap());
    let mut r = host_tcp::reasm::Reasm::<8>::new(word(12));
    let _ = r.insert(word(4), word(8), word(0));
    let _ = r.insert(word(4), word(8).wrapping_add(1), word(16).min(64));
    for range in r.ranges() {
        let _ = range.start.wrapping_sub(range.end);
    }
});
