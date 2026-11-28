#![no_main]

use libfuzzer_sys::fuzz_target;


fuzz_target!(|data: &[u8]| {
    let _ = host_fw::parse::parse_eth(data, host_fw::Dir::In);
});
