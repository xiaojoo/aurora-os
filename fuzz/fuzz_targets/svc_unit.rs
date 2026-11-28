#![no_main]

use libfuzzer_sys::fuzz_target;


fuzz_target!(|data: &[u8]| {
    if let Ok(unit) = host_svc::parse_unit(data) {
        let mut breaker = host_svc::Breaker::new();
        let _ = host_svc::on_exit(&unit, &mut breaker, 0, host_svc::Exit::Failed, 0);
        let _ = host_svc::next_delay(0, unit.backoff());
    }
});
