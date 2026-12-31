"""Independent offline check of the two PCI images in the Rust host tests."""

import argparse
import hashlib
from pathlib import Path
import re
import subprocess
import sys
import tempfile


SOURCE = Path(__file__).resolve().parents[2] / 'aurora-os/kernel/src/driver/virtio/transport.rs'
CHANGES = {
    1: (b'0x0110_0009, 4, 0, 4096,', b'0x0110_0009, 1, 0, 4096,'),
    2: (b'dev.words[32] = 12;', b'dev.words[32] = 13;'),
}


def image(source, case):
    """Reconstruct the PCI image from the actual test's DWORD initializers."""
    words = [0] * 64
    split = source.split('fn split() -> Self {', 1)[1].split('Self { hdr:', 1)[0]
    if case == 1:
        setup = source.split('fn pci_shared_bar_reuses_mapping_and_rejects_overlap()', 1)[1]
    else:
        setup = source.split('fn pci_range_uses_the_selected_bar_and_wide_arithmetic()', 1)[1]
        setup = setup.split('let mut dev = Dev::split();')[2]
    for block in [split, setup.split('let ctx = DriverCtx::new(dev);', 1)[0]]:
        for match in re.finditer(r'words\[(\w+(?: / 4)?)(?:\.\.(\w+))?\](.*?);', block, re.S):
            start, end, expr = match.groups()
            start = int(start[:-4], 0) // 4 if start.endswith(' / 4') else int(start, 0)
            if end:
                data = expr.split('&[', 1)[1].split(']', 1)[0]
                values = [int(v.strip(), 0) for v in data.split(',') if v.strip()]
                assert len(values) == int(end, 0) - start
                words[start:int(end, 0)] = values
            else:
                value = expr.split('=', 1)[1].strip()
                if '<<' in value:
                    number, shift = value.split('<<')
                    words[start] = int(number) << int(shift)
                else:
                    words[start] = int(value, 0)
    return b''.join(word.to_bytes(4, 'little') for word in words)


def check(path, case):
    data = image(path.read_text(encoding='utf-8'), case)
    pointer = data[0x34]
    assert pointer == (0x84 if case == 1 else 0x40)
    seen = set()
    bars = {}
    regions = {}
    failure = None
    while pointer:
        assert pointer not in seen and 0x40 <= pointer <= 0xfc and pointer % 4 == 0
        seen.add(pointer)
        ident, following, length, kind, bar = data[pointer:pointer + 5]
        assert ident == 9 and pointer + length <= 256
        start = int.from_bytes(data[pointer + 8:pointer + 12], 'little')
        size = int.from_bytes(data[pointer + 12:pointer + 16], 'little')
        pointer = following
        if kind == 5:
            continue
        limit = {1: 4096, 2: 4096, 3: 4096, 4: 16384}[bar]
        bars.setdefault(bar, 10 + bar)
        end = start + size
        print(f'cap={kind} BAR{bar} start={start} length={size} end={end} limit={limit}')
        if end > limit:
            failure = f'cap={kind} BAR{bar} end={end} exceeds {limit} by {end-limit}'
            break
        for other, low, high in regions.values():
            assert other != bar or end <= low or high <= start
        regions[kind] = (bar, start, end)
    print('expected mapped BARs', list(bars), 'expected releases', sorted(bars.values()))
    if failure:
        print('FAIL', failure)
        return 1
    actual = tuple(bars[regions[k][0]] for k in (1, 4, 2))
    expected = (14, 14, 14) if case == 1 else (14, 13, 12)
    if actual != expected:
        print(f'FAIL handles={actual} expected={expected}')
        return 1
    print('PASS handles', actual)
    return 0


def exercise(case):
    original = SOURCE.read_bytes()
    before, after = CHANGES[case]
    assert original.count(before) == 1
    print('Python', sys.version.split()[0], 'offline PCI image check', case)
    print('source SHA256', hashlib.sha256(original).hexdigest())
    with tempfile.TemporaryDirectory(prefix='g1-pci-') as tmp:
        trial = Path(tmp) / SOURCE.name
        trial.write_bytes(original.replace(before, after))
        for state, expected in [('injected', 1), ('restored', 0)]:
            if state == 'restored':
                trial.write_bytes(original)
                assert trial.read_bytes() == original == SOURCE.read_bytes()
                print('rollback SHA256', hashlib.sha256(trial.read_bytes()).hexdigest())
            process = subprocess.run(
                [sys.executable, '-B', __file__, str(case), '--check', str(trial)],
                capture_output=True, text=True, encoding='utf-8',
            )
            print(state, 'exit', process.returncode)
            print(process.stdout, end='')
            assert not process.stderr and process.returncode == expected, process.stderr
            if state == 'injected':
                reason = 'handles=(11, 14, 14)' if case == 1 else 'end=4097 exceeds 4096 by 1'
                assert reason in process.stdout
    print('PASS exact error and byte-for-byte restoration')


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('case', type=int, choices=CHANGES)
    parser.add_argument('--check', type=Path)
    args = parser.parse_args()
    if args.check:
        sys.exit(check(args.check, args.case))
    exercise(args.case)
