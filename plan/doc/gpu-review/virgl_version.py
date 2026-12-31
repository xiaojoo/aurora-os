"""Check the G7 renderer package, upstream headers and optional live Windows guest."""
import argparse
from contextlib import ExitStack
from hashlib import sha256
import io
import json
from pathlib import Path
import socket
import struct
import subprocess
import sys
import tarfile
import tomllib
import urllib.request

import virgl_probe as probe
from virgl_probe import require

HERE = Path(__file__).resolve().parent
LOCK = tomllib.loads((HERE.parents[1] / "aurora-os/tools/versions.toml").read_text("utf-8"))["virgl"]
VERSION = LOCK["release"]
REVISION = f"{VERSION}-{LOCK['msys2_revision']}"
PACKAGE = f"mingw-w64-x86_64-virglrenderer-{REVISION}-any.pkg.tar.zst"
SOURCE = f"release-{VERSION}.tar.bz2"
DLL = "libvirglrenderer-1.dll"
RECIPE = "https://raw.githubusercontent.com/msys2/MINGW-packages/" + LOCK["msys2_commit"] + "/mingw-w64-virglrenderer/"
PATCHES = ("001-void-param.patch", "002-no-ioccom.patch")
URLS = {
    PACKAGE: "https://repo.msys2.org/mingw/mingw64/" + PACKAGE,
    SOURCE: f"https://gitlab.freedesktop.org/virgl/virglrenderer/-/archive/{VERSION}/virglrenderer-{VERSION}.tar.bz2",
    "release-tag.json": "https://gitlab.freedesktop.org/api/v4/projects/virgl%2Fvirglrenderer/repository/tags/" + VERSION,
    **{name: RECIPE + name for name in ("PKGBUILD", *PATCHES)},
}


def checked(data, digest, name):
    require(sha256(data).hexdigest() == digest, f"{name}: SHA-256 mismatch")
    return data


def download(directory):
    directory.mkdir()
    for name, url in URLS.items():
        with urllib.request.urlopen(url, timeout=30) as response:
            require(response.url.startswith("https://"), "insecure redirect")
            data = response.read(4_000_001)
            require(len(data) <= 4_000_000, f"{name}: oversized input")
            (directory / name).write_bytes(data)


def package_files(data):
    # Only unpack a package whose entire compressed file matched the lock.
    if sys.version_info >= (3, 14):
        return tarfile.open(fileobj=io.BytesIO(data), mode="r:zst")
    import zstandard
    with zstandard.ZstdDecompressor().stream_reader(io.BytesIO(data)) as reader:
        return tarfile.open(fileobj=io.BytesIO(reader.read()), mode="r:")


def sources(directory):
    tag = json.loads((directory / "release-tag.json").read_bytes())
    require(tag["name"] == VERSION and tag["commit"]["id"] == LOCK["commit"], "upstream tag drift")
    recipe = checked((directory / "PKGBUILD").read_bytes(), LOCK["pkgbuild_sha256"], "PKGBUILD").decode()
    require(f"pkgver={VERSION}" in recipe.splitlines()
            and f"pkgrel={LOCK['msys2_revision']}" in recipe.splitlines()
            and LOCK["source_sha256"] in recipe, "wrong MSYS2 recipe")
    for name in PATCHES:
        data = (directory / name).read_bytes()
        require(name in recipe and sha256(data).hexdigest() in recipe, f"changed patch: {name}")
        require(not any(h.encode() in data for h in LOCK["headers"]), "patch touches protocol")
    src = checked((directory / SOURCE).read_bytes(), LOCK["source_sha256"], SOURCE)
    with tarfile.open(fileobj=io.BytesIO(src), mode="r:bz2") as archive:
        headers = {name: checked(archive.extractfile(f"virglrenderer-{VERSION}/src/{name}").read(),
                                 digest, name) for name, digest in LOCK["headers"].items()}
    package = checked((directory / PACKAGE).read_bytes(), LOCK["package_sha256"], PACKAGE)
    with package_files(package) as archive:
        info = archive.extractfile(".PKGINFO").read().decode().splitlines()
        require("pkgname = mingw-w64-x86_64-virglrenderer" in info
                and f"pkgver = {REVISION}" in info, "wrong renderer package")
        require(archive.extractfile("mingw64/include/virgl/virglrenderer.h").read()
                == headers["virglrenderer.h"], "public renderer header mismatch")
        dll = checked(archive.extractfile("mingw64/bin/" + DLL).read(), LOCK["windows"][DLL], DLL)
    return headers, dll


def capabilities(wire):
    checked(wire, LOCK["wire_sha256"], "VirGL recording")
    lines = wire.decode("ascii").splitlines()
    payloads = [bytes.fromhex(lines[i].split()[1])[24:] for i in (2, 4)]
    require([len(p) for p in payloads] == [308, 1408]
            and [struct.unpack_from("<I", p)[0] for p in payloads] == [1, 2]
            and struct.unpack_from("<I", payloads[1], 556)[0] == 23, "VirGL capability layout")
    return b"".join(payloads)


def verify_modules(qemu, mapped, packaged):
    expected = {qemu.parent / name for name in LOCK["windows"]}
    names = {p.name.lower() for p in expected}
    actual = {p.resolve() for p in mapped if p.name.lower() in names}
    require(qemu.name.lower() == "qemu-system-x86_64.exe" and actual == expected,
            "missing or unexpected QEMU module path")
    for name, digest in LOCK["windows"].items():
        data = checked((qemu.parent / name).read_bytes(), digest, name)
        if name == DLL:
            require(data == packaged, "renderer DLL differs from MSYS2 package")


def live(qemu, packaged):
    """Keep both sockets on loopback and inspect the same paused process that answered qtest."""
    import psutil
    qemu = qemu.resolve(strict=True)
    verify_modules(qemu, [qemu.parent / name for name in LOCK["windows"]], packaged)
    cmd = [str(qemu), "-no-user-config", "-nodefaults", "-machine", "q35,accel=tcg", "-m", "128M",
           "-S", "-vga", "none", "-device", "virtio-gpu-gl-pci,id=aurora-gpu,addr=1",
           "-display", "egl-headless", "-qtest-log", "none"]
    with ExitStack() as stack:
        listeners = []
        for option in ("-qmp", "-qtest"):
            sock = stack.enter_context(socket.socket())
            sock.bind(("127.0.0.1", 0))
            sock.listen(1)
            sock.settimeout(8)
            listeners.append(sock)
            cmd += [option, f"tcp:127.0.0.1:{sock.getsockname()[1]},server=off"]
        with subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL) as proc:
            try:
                streams = []
                for listener in listeners:
                    conn = stack.enter_context(listener.accept()[0])
                    conn.settimeout(8)
                    streams.append(stack.enter_context(conn.makefile("rwb")))
                qmp, qt = streams
                version = json.loads(qmp.readline(8192))["QMP"]["version"]
                fixture = json.loads((HERE / "virgl.json").read_bytes())["gl"]
                require(version["package"] == LOCK["qemu_build"] and version["qemu"] == fixture["qemu"],
                        "QEMU build mismatch")
                probe.exchange(qmp, "qmp_capabilities")
                status = probe.exchange(qmp, "query-status")
                require(status["running"] is False and status["status"] == "prelaunch", "guest running")
                adapter = probe.Adapter(qt)
                report = adapter.collect(True)
                require(all(report[k] == fixture[k] for k in report), "capset drift")
                mapped = [Path(m.path) for m in psutil.Process(proc.pid).memory_maps()]
                verify_modules(qemu, mapped, packaged)
                require(probe.exchange(qmp, "query-status") == status, "guest state changed")
                require(probe.exchange(qmp, "quit") == {} and proc.wait(timeout=8) == 0, "QEMU quit failed")
            finally:
                if proc.poll() is None:
                    proc.kill()
    return ("\n".join(adapter.wire) + "\n").encode("ascii")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    inputs = parser.add_mutually_exclusive_group(required=True)
    inputs.add_argument("--artifacts", type=Path)
    inputs.add_argument("--download", action="store_true", help="fetch pinned source and package inputs")
    parser.add_argument("--output", required=True, type=Path, help="new directory")
    parser.add_argument("--live", action="store_true", help="also verify loaded Windows modules and fresh qtest")
    args = parser.parse_args()
    out = args.output
    out.mkdir(parents=True, exist_ok=False)
    if args.download:
        args.artifacts = out / "inputs"
        download(args.artifacts)
    headers, dll = sources(args.artifacts)
    wire = (HERE / "virgl-wire.txt").read_bytes()
    if args.live:
        qemu = probe.find_qemu()
        require(sys.platform == "win32" and qemu, "set AURORA_QEMU on Windows")
        fresh = live(Path(qemu), dll)
        require(fresh == wire, "live controlq capture differs from A.15")
        wire = fresh
    payload = capabilities(wire)
    for name, data in headers.items():
        (out / name).write_bytes(data)
    (out / "caps.bin").write_bytes(payload)
    (out / "virgl-wire.txt").write_bytes(wire)
    result = dict(release=VERSION, commit=LOCK["commit"], package=PACKAGE, live=args.live,
                  modules=LOCK["windows"] if args.live else {}, wire_sha256=sha256(wire).hexdigest(),
                  headers=LOCK["headers"], capsets=[[1, 1, 308], [2, 2, 1408]], host_feature_check_version=23)
    (out / "result.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(f"VirGL {VERSION} / MSYS2 {REVISION}, capsets 1/1/308 and 2/2/1408, feature check 23, live={args.live}")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, ImportError, subprocess.SubprocessError, tarfile.TarError) as exc:
        sys.exit(f"VirGL verification failed: {exc}")
