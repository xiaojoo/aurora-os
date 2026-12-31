"""Check the two framebuffer runs and three mutations from the P2 release trial."""

import argparse
from pathlib import Path
import re


MUTATIONS = {
    "connection": "旧连接释放新缓冲",
    "sequence": "旧序号释放新缓冲",
    "current": "释放当前帧",
}


def check_run(log, reason=None):
    def require(condition, what):
        if not condition:
            raise ValueError(f"{log}: {what}")

    digest = log.with_suffix(".sha256").read_text(encoding="ascii").strip()
    require(re.fullmatch(r"[0-9a-f]{64}  aurora-kernel", digest), "invalid ELF record")
    sha = digest[:64]
    verdict, rc = ("FAIL", 35) if reason else ("PASS", 33)
    rows = (log.parent / "run-times.tsv").read_text(encoding="utf-8").splitlines()
    number = int(log.stem.split("-")[1])
    require(1 <= number <= len(rows), "missing runner result")
    fields = rows[number - 1].split("\t")
    require(fields[1:3] == ["framebuffer", verdict] and fields[4:] == [sha[:12], "qemu"],
            "runner result does not match ELF or verdict")

    serial = log.read_text(encoding="utf-8")
    cases = re.findall(r"^\[(test|FAIL)\] 0x[0-9a-f]+ (\S+) -> (\S+)$", serial, re.M)
    names = {name for _, name, _ in cases}
    require(len(cases) == len(names) == 189 and "t_surface_map" in names, "ktest set")
    for tag, name, result in cases:
        expected = ("FAIL", "failed") if reason and name == "t_surface_map" else ("test", "ok")
        require((tag, result) == expected, f"unexpected {name} result")
    failed = int(reason is not None)
    summary = f"ktests: total=189 passed={189-failed} failed={failed} table_invalid=false"
    require(re.findall(r"ktests: total=.*", serial) == [summary], "ktest totals")
    require(re.findall(r" verdict: (.*)", serial) == [verdict] and
            re.findall(r" qemu-exit=(.*)", serial) == [str(rc)], "serial verdict or exit")

    fatal = re.findall(r"^\[fatal\] 0x[0-9a-f]+ (.*)", serial, re.M)
    if reason:
        require(len(fatal) == 1 and f'双客户 Err("{reason}")' in fatal[0], "wrong mutation")
        require(re.search(r"资源 (\([0-9, ]+\))→\1$", fatal[0]), "resources changed on failure")
    else:
        require(not fatal, "unexpected fatal")
        events = re.findall(r"surface-map: 双缓冲(.*)", serial)
        require(len(events) == 2 and events[1] == "清退 Job=0 服务=Some(0)", "cleanup")
        match = re.fullmatch(
            r" 连接=(0x[0-9a-f]+)→(0x[0-9a-f]+) 槽=0 序号=1→3 "
            r"A五帧 B三帧 Job=Some\(306\) 服务=Some\(300\)", events[0])
        require(match, "missing double-buffer replay")
        old, new = (int(value, 16) for value in match.groups())
        require(old != new and old & 0xffffffff == new & 0xffffffff, "expected reused PID")
    return sha, names


def verify(build):
    sha, names = check_run(build / "run-003.log")
    if check_run(build / "run-004.log") != (sha, names):
        raise ValueError("run-003 and run-004 have different ELFs or ktest sets")
    seen = {sha}
    results = [f"run-003/004  189/189 x 2  PASS(33)  {sha}"]
    for case, reason in MUTATIONS.items():
        mutant, tests = check_run(build / case / "build/run-001.log", reason)
        if mutant in seen or tests != names:
            raise ValueError(f"{case}: reused ELF or different ktest set")
        seen.add(mutant)
        results.append(f"{case}  188/189  FAIL(35)  {mutant}  t_surface_map  {reason}")
    return "\n".join(results)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("build", type=Path, help="trial build directory with raw logs and run records")
    try:
        print(verify(parser.parse_args().build))
    except (OSError, ValueError) as error:
        parser.exit(1, f"{error}\n")
