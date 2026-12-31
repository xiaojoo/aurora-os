"""Run from a disposable Aurora source copy after building the lab image.

Use a separate AURORA_BUILD for each accelerator. Each board gets a new
subdirectory. The boot disk is read through a temporary QEMU snapshot.
"""
import argparse
from hashlib import sha256
from pathlib import Path
import socket, subprocess, sys, time
sys.path.insert(0, 'tools')
import aurora as a
import esp_image
from gpu_flip import check_flip_trace
from gpu_matrix import get_config
from gpu_desktop import desktop_trace_events

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('board', choices=('virtio-vga', 'virtio-gpu-pci'))
parser.add_argument('--accel', choices=('kvm', 'tcg'), required=True)
args = parser.parse_args()
board = args.board
root = a.BUILD / board
info = dict(line.split('=', 1) for line in (a.BUILD / 'image-info.txt').read_text().splitlines())
with a.IMAGE.open('rb') as disk:
    disk.seek(esp_image.ESP_START_LBA * esp_image.SECTOR)
    boot = esp_image.read_back(disk.read(262144 * esp_image.SECTOR))
elf = sha256(boot['/boot/aurora.bin']).hexdigest()
if (info['variant'] != 'gpu-async' or info['elf_sha256'] != elf
        or info['limine_sha256'] != sha256(boot['/limine.conf']).hexdigest()):
    sys.exit('Wrong lab image or stale image metadata')
del boot
root.mkdir()
(root / 'boot.sha256').write_text(f'{elf}  /boot/aurora.bin\n', encoding='ascii')
code, template = a.ovmf_files()
vars = root/'vars.fd'
vars.write_bytes(template.read_bytes())
serial = root/'serial.log'
trace = root/'trace.log'
with socket.socket() as sock:
    sock.bind(('127.0.0.1',0))
    port = sock.getsockname()[1]
cmd = [str(a.QEMU), '-M','q35','-accel',args.accel,'-m','512M','-smp','4',
       '-cpu','host' if args.accel == 'kvm' else a.QEMU_CPU,
       '-drive',f'if=pflash,format=raw,readonly=on,file={code}',
       '-drive',f'if=pflash,format=raw,file={vars}',
       '-drive',f'format=raw,snapshot=on,file={a.IMAGE}', '-serial',f'file:{serial}',
       '-device','isa-debug-exit,iobase=0xf4,iosize=0x04','-display','none','-no-reboot','-monitor','none',
       *get_config(board).qemu_args, '-qmp',f'tcp:127.0.0.1:{port},server=on,wait=off']
for event in desktop_trace_events(board)+['virtio_gpu_cmd_res_flush','virtio_gpu_cmd_set_scanout']:
    cmd += ['-trace','enable='+event]
cmd += ['-trace',f'file={trace}']
start=time.monotonic()
with subprocess.Popen(cmd) as proc:
    try:
        shots=[0,1,10000]
        while proc.poll() is None:
            if time.monotonic()-start > (180 if args.accel == 'kvm' else 300): raise TimeoutError()
            log=serial.read_bytes() if serial.exists() else b''
            if shots and f'flip-lab: hold={shots[0]}\r'.encode() in log.replace(b'\r\n',b'\r').replace(b'\n',b'\r'):
                n=shots.pop(0)
                error=a.qmp_screendump(port, root/f'{n}.ppm', device='aurora-gpu')
                print('QMP', n, error or 'OK',flush=True)
            time.sleep(.025)
    finally:
        if proc.poll() is None: proc.kill()
print('exit',proc.returncode,'time',round(time.monotonic()-start,3))
for line in serial.read_text(errors='replace').splitlines():
    if 'flip-lab:' in line or '[panic]' in line or '[fatal]' in line:
        print(line[:180])
assert proc.returncode==33 and not shots
assert 'run=Ok(()) reset=Ok(())' in serial.read_text(errors='replace')
events=trace.read_text()
print('batches, rectangles',check_flip_trace(events))
assert check_flip_trace(events)==(10000,19999)
lines=events.splitlines()
j=lines.index('virtio_gpu_cmd_res_back_attach res 0x3')+1
for n in range(1,10001):
    rid=3 if n%2 else 1
    match=[f'virtio_gpu_cmd_res_xfer_toh_2d res 0x{rid}']*(1 if n==1 else 2)
    if n==1: match+=['virtio_gpu_update_cursor scanout 0, x 650, y 400, move, res 0x2']
    match+=[f'virtio_gpu_cmd_set_scanout id 0, res 0x{rid}, w 1280, h 800, x 0, y 0']
    if n==1: match+=['virtio_gpu_cmd_res_flush res 0x3, w 1280, h 800, x 0, y 0']
    else:
        for x in ((200,900) if n%2 else (900,200)):
            match+=[f'virtio_gpu_cmd_res_flush res 0x{rid}, w 1, h 1, x {x}, y 350']
    assert lines[j:j+len(match)]==match,(n,j+1,lines[j:j+len(match)])
    j+=len(match)
assert j==len(lines)
for n in (0,1,10000):
    w,h,pix=a.ppm_read(root/f'{n}.ppm')
    assert (w,h)==(1280,800)
    ref=bytearray(w*h*3)
    for x,k in ((200, n if n%2 else n-1),(900,n-n%2)):
        if k>0:
            off=3*(350*w+x)
            ref[off:off+3]=(0x800000+k).to_bytes(3,'big')
    assert ref==pix,n
    print('pixels',n,w*h,'OK')
print('verified',board)
