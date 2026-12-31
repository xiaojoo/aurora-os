"""Inject a bounded block-read fault sequence in a disposable reuse build."""
from pathlib import Path
import re


PROBES = """

// Only the three monitor calls and the explicit witness use this shim.
static TRIAL_TICK: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

pub fn trial_begin(tick: u64, sec: u32) {
    TRIAL_TICK.store(tick, core::sync::atomic::Ordering::Relaxed);
    if tick <= 7 {
        crate::log_info!("root-trial: begin {} {}", tick, sec);
    }
}

struct RejectRead<'a>(&'a dyn Block);

impl Block for RejectRead<'_> {
    fn read_sectors(&self, lba: u64, dst: &mut [u8]) -> Result<(), super::vfs::BlockError> {
        self.0.read_sectors(lba, dst)?;
        Err(super::vfs::BlockError::DeviceError)
    }
}

pub fn trial_probe(role: u8) -> Result<VolumeUsage, VfsError> {
    let tick = TRIAL_TICK.load(core::sync::atomic::Ordering::Relaxed);
    let reject = match tick {
        2 => role == 0,
        3 => role == 0 || role == 1,
        4 => role == 0 || role == 2,
        5 => role != 0,
        6 => true,
        _ => false,
    };
    let result = if reject {
        super::fs_open::with_root_block(|b| measure(&RejectRead(b)))
    } else {
        root_usage()
    };
    if tick <= 7 {
        crate::log_info!("root-trial: probe {} {}", role, result.is_ok() as u8);
    }
    result
}
"""


def inject(source):
    def once(old, new):
        nonlocal source
        if source.count(old) != 1:
            raise ValueError(f"unexpected anchor: {old[:48]}")
        source = source.replace(old, new)

    if "root-trial:" in source or "let contrast_reuse = true;" not in source:
        raise ValueError("expected clean reuse instrumentation")
    for role, kind in enumerate(("perf", "service", "startup")):
        start = source.index(f"fn kernel_{kind}_snapshot(")
        body = source[start:source.index("\n}", start)]
        call = "crate::filesystem::usage::root_usage()"
        if body.count(call) != 1:
            raise ValueError(f"{kind} no longer calls root_usage once")
        once(body, body.replace(call, f"crate::filesystem::usage::trial_probe({role})"))

    first = "let perf0 = kernel_perf_snapshot();"
    once(first, "crate::filesystem::usage::trial_begin(0, 0);\n    " + first)
    last = "let _ = desktop.apply_startup_snapshot(&st0);"
    once(last, last + """
    crate::log_info!("root-trial: end 0 {} {} {}", perf0.root_mounted as u8,
        svc0.running_mask & 1, st0.active_mask & 1);""")
    tick = "let perf = kernel_perf_snapshot();"
    once(tick, """crate::filesystem::usage::trial_begin(contrast_ticks, info_sec.unwrap_or(0));
            let perf = kernel_perf_snapshot();
            if contrast_ticks == 5 {
                let _ = crate::filesystem::usage::trial_probe(3);
            }""")
    for kind in ("service", "startup"):
        expr = f"kernel_{kind}_snapshot(contrast_reuse && perf.root_mounted)"
        apply = f"dirty.merge(desktop.apply_{kind}_snapshot(&{expr}));"
        once(apply, f"let trial_{kind} = {expr};\n            " + apply.replace(expr, f"trial_{kind}"))
    end = "dirty.merge(desktop.apply_startup_snapshot(&trial_startup));"
    once(end, end + """
            if contrast_ticks <= 7 {
                crate::log_info!("root-trial: end {} {} {} {}", contrast_ticks,
                    perf.root_mounted as u8, trial_service.running_mask & 1, trial_startup.active_mask & 1);
            }""")
    return source


def prepare():
    if not re.fullmatch(r"/var/tmp/aurora-soak\.[a-zA-Z0-9]+", str(Path.cwd())):
        raise ValueError("use an independent /var/tmp/aurora-soak.XXXXXXXX copy")
    files = {Path("kernel/src/main.rs"): inject,
             Path("kernel/src/filesystem/usage.rs"): lambda s: s + PROBES}
    patched = {}
    for path, fn in files.items():
        raw = path.read_bytes()
        eol = "\r\n" if b"\r\n" in raw else "\n"
        patched[path] = fn(raw.decode().replace(eol, "\n")).replace("\n", eol).encode()
    for path in files:
        with Path("build", path.name + ".before-trial").open("xb") as backup:
            backup.write(path.read_bytes())
    for path, data in patched.items():
        path.write_bytes(data)


if __name__ == "__main__":
    prepare()
