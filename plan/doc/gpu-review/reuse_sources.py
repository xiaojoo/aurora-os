"""Bind the G6 long run and its separate fault trial to the same source snapshot."""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import sys
import tarfile

from audit_contrast import check_sources, read, require
import root_trial
from soak_instrument import LEDGER


# The four-line build manifests omit usage.rs and the external Cargo wrapper.
SOURCE_SHA = "42b0ee47f062f686c700d7640ed541e00580ffdff0428c9610b0a5ae6965240a"
WRAPPER_SHA = "50ee95b8ac1789ee5ece1ec482a46470167c3a2e574a36f34d0bbe887b457a91"
START_SHA = "64b024f7697fe04ea7843069cf8743d2a5b58158aabb975d654823e43b1c460e"
MAIN = "kernel/src/main.rs"
AHCI = "kernel/src/driver/ahci.rs"
TESTS = "kernel/src/ktests/mod.rs"
USAGE = "kernel/src/filesystem/usage.rs"
RUNNER = "tools/aurora.py"
BUILD_FILES = (MAIN, AHCI, TESTS, RUNNER)
ORIGINALS = {MAIN: "build/main.before-soak.rs", AHCI: "build/ahci.rs.before-contrast",
             TESTS: "build/ktests.before-soak.rs", RUNNER: RUNNER, USAGE: USAGE}


def snapshot(path):
    with path.open("rb") as stream:
        digest = sha256()
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
        require(digest.hexdigest() == SOURCE_SHA, "changed source.tar")
        stream.seek(0)
        with tarfile.open(fileobj=stream, mode="r:") as tar:
            return {name: tar.extractfile(name).read() for name in ORIGINALS}


def exact(folder, name, expected):
    require((folder / name).read_bytes() == expected, f"{folder.parent.name}: changed {name}")


def crlf(text):
    return text.replace("\n", "\r\n").encode()


def check_chain(archive, long_run):
    """Verify the saved inputs and outputs, without running code from the archive."""
    base = snapshot(archive / "source.tar")
    live = long_run / "source"
    trial = archive / "trial/source"
    start = (archive / "long-start.sha256").read_bytes()
    require(sha256(start).hexdigest() == START_SHA, "changed long-start.sha256")
    exact(long_run, "arm.sha256", start)
    # This already replays soak_instrument, contrast and contrast_ahci in memory
    # and checks all four output hashes against arm.sha256.
    *_, wrapper = check_sources(long_run, "reuse")
    require(sha256(wrapper).hexdigest() == WRAPPER_SHA, "changed cargo-kernel")
    for name, backup in ORIGINALS.items():
        exact(live, backup, base[name])
        if name != USAGE:
            exact(trial, backup, base[name])
    # check_sources reads text with universal newlines. The intermediate
    # main.rs isn't in either manifest and must keep the snapshot's CRLF.
    intermediate = "build/main.rs.before-contrast"
    for src in (live, trial):
        exact(src, intermediate, crlf(read(live / intermediate)))
    exact(live, TESTS, base[TESTS] + LEDGER.encode())
    for name in (AHCI, TESTS, "build/cargo-kernel"):
        exact(trial, name, (live / name).read_bytes())

    # Only these two files change when root_trial.prepare runs in the copy.
    for name, patch in ((MAIN, root_trial.inject), (USAGE, lambda s: s + root_trial.PROBES)):
        exact(trial, f"build/{Path(name).name}.before-trial", (live / name).read_bytes())
        exact(trial, name, crlf(patch(read(live / name))))
    hashes = {arm: {name: sha256((src / name).read_bytes()).hexdigest() for name in ORIGINALS}
              for arm, src in (("reuse", live), ("trial", trial))}
    manifest = "".join(f"{hashes['trial'][name]}  {name}\n" for name in BUILD_FILES)
    exact(archive / "trial", "arm.sha256", manifest.encode())
    return dict(source_tar=SOURCE_SHA, cargo_kernel=WRAPPER_SHA, **hashes)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    root = parser.parse_args().directory
    try:
        print(json.dumps(check_chain(root, root / "live"), indent=2))
    except (OSError, ValueError, KeyError, tarfile.TarError) as error:
        sys.exit(f"Reuse source audit failed: {error}")
