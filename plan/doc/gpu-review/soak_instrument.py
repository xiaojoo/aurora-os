"""Add passive telemetry to a disposable Linux copy of the live desktop."""
from pathlib import Path
import re


LEDGER = """
#[cfg(feature = "gpu-async")]
pub(crate) fn soak_pages() -> usize {
    crate::resource::live_of(crate::virtio::MOD_VIRTIO)
}
"""


def instrument(source: str) -> str:
    if "desktop-soak:" in source:
        raise ValueError("already instrumented")
    head, entry, rest = source.partition("fn desktop_ui_loop() -> bool {")
    body, tail, end = rest.partition("\n}\n")
    if not entry or not tail:
        raise ValueError("desktop loop not found")

    def insert(anchor, extra):
        nonlocal body
        if body.count(anchor) != 1:
            raise ValueError(f"desktop loop changed at {anchor!r}")
        body = body.replace(anchor, anchor + extra)

    insert("let mut first_dirty_logged = false;", """
    let mut soak_n = 0u64;
    let mut soak_xy = (0, 0);""")
    insert("let mut soak_xy = (0, 0);\n    loop {", """
        let mut soak_done = None;""")
    insert("presenter.poll()?;", """
                    if !presenter.pending() {
                        soak_done = Some(clock::uptime_micros().ok_or(frame::FrameError::Unavailable)?);
                    }""")
    # Sample outside the interruptible poll window, before consuming new input.
    insert("let mut dirty = aui_desktop::Update::none();", """
        if let Some(us) = soak_done {
            soak_n += 1;
            let h = crate::heap::stats();
            let (mmio, dma) = crate::driver::occupancy();
            crate::log_info!(
                "desktop-soak: {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {}",
                soak_n, us, soak_xy.0, soak_xy.1, crate::mm::free_frames(),
                h.live_bytes, h.live_count, h.peak_bytes, h.window_used, h.window_mapped,
                h.alloc_calls, h.dealloc_calls, h.oom_count, h.isr_refused, mmio, dma,
                crate::ktests::soak_pages(), crate::mm::reservation_count()
            );
        }
        """.rstrip())
    insert("let cursor_redrawn = false;", """
        if !presenter.pending() {
            soak_xy = last_ptr;
        }""")
    return head + entry + body + tail + end


if __name__ == "__main__":
    if not re.fullmatch(r"/var/tmp/aurora-soak\.[a-zA-Z0-9]+", str(Path.cwd())):
        raise SystemExit("Run only inside a new /var/tmp/aurora-soak.XXXXXXXX source copy")
    path, tests = Path("kernel/src/main.rs"), Path("kernel/src/ktests/mod.rs")
    for file in (path, tests):
        if file.resolve() != Path.cwd() / file or file.stat().st_nlink != 1:
            raise SystemExit("Need independent regular source files")
    raw = path.read_bytes()
    eol = "\r\n" if b"\r\n" in raw else "\n"
    patched = instrument(raw.decode().replace(eol, "\n")).replace("\n", eol)
    with Path("build/main.before-soak.rs").open("xb") as saved:
        saved.write(raw)
    # Keep the resource ledger query in the same test layer as the GPU probe.
    with Path("build/ktests.before-soak.rs").open("xb") as saved:
        saved.write(tests.read_bytes())
    with tests.open("a") as f:
        f.write(LEDGER)
    path.write_bytes(patched.encode())
