#![no_main]

use libfuzzer_sys::fuzz_target;


fuzz_target!(|data: &[u8]| {
    if let Ok(program) = host_fw::verify(data) {
        let packet = host_fw::Packet::udp4([10, 0, 2, 15], [10, 0, 2, 2], 1234, 53, host_fw::Dir::In);
        let _ = host_fw::run(&program, &packet);
    }
});
