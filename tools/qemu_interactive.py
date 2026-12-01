"""交互式启动 `aurora.py image` 造好的镜像：带窗口、键盘可用、串口落文件。

为什么另写一个：`aurora.py run` 写死 `-display none` 且串口只落文件——那是判定用的，
不是给人敲键盘用的。这里**复用同样的盘与口号**（口 5=fat32-deep、口 4=fat32-rw，与
`aurora.py::do_run` 的 `wanted_volumes` 同一张表），只把显示改成窗口。

用法：
    python tools/aurora.py image --features "resident-init,fs-rw,fbcon-live"
    python tools/qemu_interactive.py

`image` 只造引导镜像；两块 FAT 卷由 `run` 路径造。若提示缺卷，先跑一次
`python tools/aurora.py run --features resident-init,fs-rw --timeout 20`（会超时，没关系，
目的只是让 build/fat32-deep.img 与 build/fat32-rw.img 落盘）。

只读取 aurora.py 的常量，不改它，所以不触碰 CRLF 与 21 道静态闸。**未在你的机器上跑过。**
"""
import pathlib
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tools"))
import aurora as A  # noqa: E402  只读取常量，不调用任何会改盘的函数

need = [A.QEMU, A.IMAGE, A.FAT_IMG["fat32-deep"], A.FAT_IMG["fat32-rw"]]
miss = [str(x) for x in need if not pathlib.Path(x).exists()]
if miss:
    sys.exit("缺文件：\n  " + "\n  ".join(miss))

code, tpl = A.ovmf_files()
vars_run = A.BUILD / "ovmf-vars-interactive.fd"
vars_run.write_bytes(pathlib.Path(tpl).read_bytes())
serial = A.BUILD / "interactive-serial.log"

cmd = [
    str(A.QEMU), "-M", "q35", "-m", A.QEMU_MEM, "-smp", A.QEMU_SMP, "-cpu", A.QEMU_CPU,
    "-drive", f"if=pflash,format=raw,readonly=on,file={code}",
    "-drive", f"if=pflash,format=raw,file={vars_run}",
    "-drive", f"format=raw,file={A.IMAGE}",
    "-drive", f"if=ide,index=5,format=raw,file={A.FAT_IMG['fat32-deep']}",
    "-drive", f"if=ide,index=4,format=raw,file={A.FAT_IMG['fat32-rw']}",
    "-serial", f"file:{serial}",
    "-device", f"isa-debug-exit,iobase={A.DEBUGEXIT_IOBASE},iosize=0x04",
    "-display", "gtk", "-vga", "std", "-no-reboot",
]
print("串口日志：", serial)
print("命令：", " ".join(cmd))
sys.exit(subprocess.call(cmd, cwd=str(ROOT)))
