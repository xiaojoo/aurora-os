#![no_main]

use libfuzzer_sys::fuzz_target;


fuzz_target!(|data: &[u8]| {
    if let Ok(fs) = host_initramfs::Initramfs::mount(data) {
        let _ = fs.lookup("/a");
        let _ = fs.open("/a");
    }
});
