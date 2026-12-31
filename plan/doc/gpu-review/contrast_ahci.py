"""Generate the AHCI probe for a disposable gpu-async desktop copy only."""
from textwrap import indent


# The desktop's synchronous reads and history saves run between frame samples.
# Snapshotting these atomics is not a transaction across concurrent I/O threads.
_PROBE = """
#[cfg(feature = "quiet-ahci")]
compile_error!("desktop contrast controls logging itself; use gpu-async alone");

static CONTRAST_FRAME: AtomicU64 = AtomicU64::new(0);
// r4, w4, r5, w5, last write sector, last write FNV-1a, anomalies, omitted lines.
static CONTRAST_IO: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];

pub(crate) fn contrast_snapshot(n: u64) -> [u64; 8] {
    CONTRAST_FRAME.store(n, Ordering::Relaxed);
    core::array::from_fn(|i| CONTRAST_IO[i].load(Ordering::Relaxed))
}

fn contrast_skip(port: u8, fis: [u8; 8], hash: u64, valid: bool) -> bool {
    let n = CONTRAST_FRAME.load(Ordering::Relaxed);
    if n == 0 {
        return false;
    }
    let io = &CONTRAST_IO;
    if !valid || !matches!(port, 4 | 5) || !matches!(fis[2], ATA_READ_DMA_EXT | ATA_WRITE_DMA_EXT)
        || fis[0] != FIS_TYPE_H2D || fis[1] != 0x80 || fis[3] != 0 || fis[7] != 0xe0
    {
        io[6].fetch_add(1, Ordering::Relaxed);
        return false;
    }
    let write = fis[2] == ATA_WRITE_DMA_EXT;
    let slot = 2 * usize::from(port - 4) + write as usize;
    let previous = io[slot].fetch_add(1, Ordering::Relaxed);
    if write {
        // As in audit_soak, the entire fixture fits in the low 24 LBA bits.
        let lba = u64::from(u32::from_le_bytes([fis[4], fis[5], fis[6], 0]));
        let old = io[4].swap(lba, Ordering::Relaxed);
        io[5].store(hash, Ordering::Relaxed);
        if port != 4 || (previous != 0 && old != lba) {
            io[6].fetch_add(1, Ordering::Relaxed);
            return false;
        }
    }
    // Keep logging the UI tail, including writes after the final sample.
    let skip = @QUIET@ && n < @END@;
    if skip {
        io[7].fetch_add(1, Ordering::Relaxed);
    }
    skip
}
"""


def instrument(ahci_source: str, quiet: bool, end: int) -> str:
    """Count after completion #1, suppress only routine lines through #end."""
    if type(quiet) is not bool or type(end) is not int or not 1 < end < 2**64:
        raise ValueError("invalid AHCI contrast window")
    if "contrast_snapshot" in ahci_source:
        raise ValueError("AHCI already instrumented")
    entry = "fn collect_transfer(num: u8, issued: &Issued) -> Result<Xfer, AhciError> {"
    gate = '    #[cfg(not(feature = "quiet-ahci"))]\n'
    head, _, rest = ahci_source.partition(entry)
    body, close, tail = rest.partition("\n}\n")
    before, _, gated = body.partition(gate)
    log, stop, verdict = gated.partition("\n    );\n")
    if (ahci_source.count(entry) != 1 or not close or body.count(gate) != 1
            or not stop or not log.startswith("    crate::log_info!(\n")
            or log.count("ahci: 取证 口") != 1 or log.count("r32(ci)?") != 1
            or log.count("r32(port_off(num, P_IS))?") != 1 or log.count("?") != 2
            or "hash = fnv1a_step(hash, b);" not in before
            or "Ok(Xfer {" not in verdict or "r32(port_off(num, P_SIG))?" not in verdict):
        raise ValueError("AHCI completion or log changed")

    # The stock quiet-ahci gate removes both register reads in the log arguments.
    # Keep their order in both arms. Evaluate the original completion checks in a
    # closure so even late failures keep their evidence and original Result.
    log = (log + stop).replace("r32(ci)?", "contrast_ci").replace(
        "r32(port_off(num, P_IS))?", "contrast_is")
    replaced = """    let contrast_ci = r32(ci)?;
    let contrast_is = r32(port_off(num, P_IS))?;
    let contrast_result = (|| -> Result<Xfer, AhciError> {
""" + indent(verdict, "    ") + """
    })();
    let valid = contrast_result.is_ok() && bytes == 512 && dw1 == 512
        && want_lo == 1 && want_hi == 0 && (prd_dw3 & 0x001f_ffff) == 511;
    if !contrast_skip(num, cfis8, hash, valid) {
""" + indent(log, "    ") + """    }
    contrast_result"""
    probe = _PROBE.replace("@QUIET@", str(quiet).lower()).replace("@END@", str(end))
    return head + entry + before + replaced + close + tail + probe
