"""Prepare one A.12 factorial arm in a disposable, already soak-instrumented tree."""
import argparse
from pathlib import Path
import re

import contrast_ahci


START, END = 200, 1200
MOVES = END + 20
ARMS = {"baseline": (False, False), "reuse": (True, False),
        "quiet": (False, True), "both": (True, True)}


def gpu_trace(trace):
    """Keep the unmodified combined trace on disk for the independent DMA audit."""
    return "".join(s for s in trace.splitlines(keepends=True) if not s.startswith("dma_blk_io "))


def patch_main(source, reuse, quiet):
    def once(old, new):
        nonlocal source
        if source.count(old) != 1:
            raise ValueError(f"missing or ambiguous contrast anchor: {old}")
        source = source.replace(old, new)

    for kind in ("service", "startup"):
        name = f"kernel_{kind}_snapshot"
        start = source.index(f"fn {name}()")
        body = source[start:source.index("\n}\n", start)]
        check = "if crate::filesystem::usage::root_usage().is_ok()"
        if body.count(check) != 1:
            raise ValueError(f"{name} root check changed")
        # Never carry a cached result over to the next tick. On error, let
        # each consumer independently retry as before. Leave startup cold.
        once(body, body.replace(name + "()", name + "(root_ok: bool)")
             .replace(check, "if root_ok || " + check[3:]))
        once(f"= {name}();", f"= {name}(false);")
        once(f"&{name}()", f"&{name}(contrast_reuse && perf.root_mounted)")
    once("let mut soak_n = 0u64;", f"""let contrast_reuse = {str(reuse).lower()};
    let mut contrast_ticks = 0u64;
    let mut contrast_saves = 0u64;
    let mut soak_n = 0u64;""")
    once("last_info_sec = info_sec;", "last_info_sec = info_sec;\n            contrast_ticks += 1;")
    once("let ok = history_save(&hist);", """let ok = history_save(&hist);
                if ok { contrast_saves += 1; }""")
    once("soak_n += 1;", """soak_n += 1;
            let io = crate::ahci::contrast_snapshot(soak_n);""")
    fmt = "desktop-soak:" + " {}" * 18
    once(fmt, fmt + f" | {int(reuse)} {int(quiet)}" + " {}" * 10)
    once("crate::ktests::soak_pages(), crate::mm::reservation_count()", """crate::ktests::soak_pages(), crate::mm::reservation_count(),
                contrast_ticks, contrast_saves, io[0], io[1], io[2], io[3],
                io[4], io[5], io[6], io[7]""")
    return source


def prepare(arm):
    root = Path.cwd()
    if not re.fullmatch(r"/var/tmp/aurora-soak\.[a-zA-Z0-9]+", str(root)):
        raise ValueError("use an independent /var/tmp/aurora-soak.XXXXXXXX copy")
    reuse, quiet = ARMS[arm]
    changes = {}
    for name, patch in (("main.rs", lambda s: patch_main(s, reuse, quiet)),
                        ("driver/ahci.rs", lambda s: contrast_ahci.instrument(s, quiet, END))):
        path = root / "kernel/src" / name
        if path.resolve() != path or not path.is_file() or path.stat().st_nlink != 1:
            raise ValueError("need independent source files")
        data = path.read_bytes()
        eol = "\r\n" if b"\r\n" in data else "\n"
        changes[path] = patch(data.decode().replace(eol, "\n")).replace("\n", eol).encode()
    for path, data in changes.items():
        with (root / "build" / (path.name + ".before-contrast")).open("xb") as saved:
            saved.write(path.read_bytes())
        path.write_bytes(data)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("arm", choices=ARMS)
    prepare(parser.parse_args().arm)
