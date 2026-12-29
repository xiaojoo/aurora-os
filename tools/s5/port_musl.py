#!/usr/bin/env python3
"""Create the build-local musl 1.2.5 Aurora int 0x80 port and patch ledger.

The pristine source tree is never edited. Every changed file is emitted as a
unified patch and recorded with before/after SHA-256 hashes.
"""
from __future__ import annotations

import difflib
import hashlib
import json
import os
import re
import shutil
import sys
import tarfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent
ARCHIVE = ROOT / "musl-1.2.5.tar.gz"
ARCHIVE_SHA256 = "a9a118bbe84d8764da0ea0d28b3ab3fae8477fc7e4085d90102b8596fc7c75e4"
PRISTINE = ROOT / "src" / "musl-1.2.5"
PORT = ROOT / "src" / "musl-1.2.5-aurora"
PATCHES = ROOT / "patches"
LEDGER = ROOT / "reports" / "musl-patch-ledger.json"


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def replace_once(text: str, old: str, new: str, label: str) -> str:
    count = text.count(old)
    if count != 1:
        raise RuntimeError(f"{label}: expected one match, found {count}")
    return text.replace(old, new, 1)


def port_syscall_arch(text: str) -> str:
    tags = {
        "READ": 0x2001,
        "WRITE": 0x2002,
        "CLOSE": 0x2003,
        "OPEN": 0x2004,
        "LSEEK": 0x2005,
        "FSTAT": 0x2006,
        "MMAP": 0x2007,
        "MUNMAP": 0x2008,
        "MPROTECT": 0x2009,
        "EXIT": 0x200A,
        "EXIT_GROUP": 0x200B,
        "CLOCK_GETTIME": 0x200C,
        "FD_LOOKUP": 0x200D,
        "FD_INSTALL": 0x200E,
        "HANDLE_CLOSE": 0x200F,
        # ADR-893 S2.5b：ld.so / 动态 libc 所需。-100/-101 是包装层 stub（见 __syscallN）。
        "ARCH_PRCTL": 0x2010,
        "SET_TID_ADDRESS": 0x2011,
        "SET_ROBUST_LIST": 0x2012,
        "PRLIMIT64": 0x2013,
        "MADVISE": 0x2014,
        "GETRANDOM": 0x2015,
        "FUTEX": 0x2016,
        "IOCTL": 0x2017,
        # ADR-894（S2.5c 前置）：文件背/固定 VA 映射。
        "MMAP_FILE": 0x2018,
        # ADR-902（S2.4）：文件/目录基础工具所需的 Aurora 原生 *at 与目录读取。
        "AURORA_DIR_READ": 0x2019,
        "AURORA_MKDIRAT": 0x201A,
        "AURORA_RENAMEAT": 0x201B,
        "AURORA_UNLINKAT": 0x201C,
        "AURORA_FTRUNCATE": 0x201D,
        # ADR-903（S2.4 续）：每进程 cwd（chdir/getcwd）。
        "AURORA_CHDIR": 0x201E,
        "AURORA_GETCWD": 0x201F,
    }
    lines = [
        "/* Aurora build-local port: Linux-facing musl syscall tags are translated",
        " * to Aurora's int 0x80 ABI. Unknown tags return -ENOSYS without entering",
        " * the kernel. Aurora preserves rdi/rsi/rdx/r10/r8/r9 across int 0x80. */",
        "#define __SYSCALL_LL_E(x) (x)",
        "#define __SYSCALL_LL_O(x) (x)",
        "",
    ]
    for name, value in tags.items():
        lines.append(f"#define AURORA_TAG_{name} 0x{value:x}")
    lines += [
        "",
        "static __inline long __aurora_syscall_number(long n)",
        "{",
        "\tswitch (n) {",
        "\tcase AURORA_TAG_READ: return 76;",
        "\tcase AURORA_TAG_WRITE: return 77;",
        "\tcase AURORA_TAG_CLOSE: return 74;",
        "\tcase AURORA_TAG_OPEN: return 22;",
        "\tcase AURORA_TAG_LSEEK: return 24;",
        "\tcase AURORA_TAG_FSTAT: return 25;",
        "\tcase AURORA_TAG_MMAP: return 64;",
        "\tcase AURORA_TAG_MUNMAP: return 65;",
        "\tcase AURORA_TAG_MPROTECT: return 66;",
        "\tcase AURORA_TAG_MMAP_FILE: return 121;",
        "\tcase AURORA_TAG_AURORA_DIR_READ: return 26;",
        "\tcase AURORA_TAG_AURORA_MKDIRAT: return 105;",
        "\tcase AURORA_TAG_AURORA_RENAMEAT: return 106;",
        "\tcase AURORA_TAG_AURORA_UNLINKAT: return 107;",
        "\tcase AURORA_TAG_AURORA_FTRUNCATE: return 109;",
        "\tcase AURORA_TAG_AURORA_CHDIR: return 129;",
        "\tcase AURORA_TAG_AURORA_GETCWD: return 128;",
        "\tcase AURORA_TAG_EXIT:",
        "\tcase AURORA_TAG_EXIT_GROUP: return 3;",
        "\tcase AURORA_TAG_CLOCK_GETTIME: return 32;",
        "\tcase AURORA_TAG_FD_LOOKUP: return 73;",
        "\tcase AURORA_TAG_FD_INSTALL: return 72;",
        "\tcase AURORA_TAG_HANDLE_CLOSE: return 8;",
        "\tcase AURORA_TAG_ARCH_PRCTL: return 120;",
        "\tcase AURORA_TAG_SET_TID_ADDRESS: return -101; /* stub: 返回 tid=1（S2.5c 接真 tid） */",
        "\tcase AURORA_TAG_SET_ROBUST_LIST: return -100; /* stub: 无 robust list，返回 0 */",
        "\tcase AURORA_TAG_PRLIMIT64: return -100; /* stub: 返回 0，rlim 留零（S2.5c 核 TLS 栈尺寸） */",
        "\tcase AURORA_TAG_MADVISE: return -100; /* stub: 无 madvise，返回 0 */",
        "\tcase AURORA_TAG_GETRANDOM: return -38; /* S2.5c：接熵源或 AT_RANDOM 回退 */",
        "\tcase AURORA_TAG_FUTEX: return -38; /* S2.5c：多线程前接等待队列 */",
        "\tcase AURORA_TAG_IOCTL: return -38;",
        "\tdefault: return -38;",
        "\t}",
        "}",
        "",
    ]
    for arity in range(7):
        lines.append(f"static __inline long __syscall{arity}(long n{''.join(f', long a{i}' for i in range(1, arity + 1))})")
        lines.append("{")
        lines.append("\tlong nr = __aurora_syscall_number(n);")
        lines.append("\tif (nr == -100) return 0; /* Aurora stub: 无对应内核能力，返回成功 */")
        lines.append("\tif (nr == -101) return 1; /* Aurora stub: tid */")
        lines.append("\tunsigned long ret;")
        lines.append("\tif (nr < 0) return nr;")
        inputs = ['"a"(nr)']
        for i in range(1, arity + 1):
            reg = {1: "D", 2: "S", 3: "d", 4: "r10", 5: "r8", 6: "r9"}[i]
            if i <= 3:
                inputs.append(f'"{reg}"(a{i})')
            else:
                lines.append(f'\tregister long r{reg} __asm__("{reg}") = a{i};')
                inputs.append(f'"r"(r{reg})')
        lines.append(f'\t__asm__ __volatile__("int $0x80" : "=a"(ret) : {", ".join(inputs)} : "memory");')
        lines.append("\t/* ADR-894：66 号内核返回改动页数；musl 裸 __syscall 期望 0/-errno。 */")
        lines.append("\tif (nr == 66 && ret > 0) ret = 0;")
        lines.append("\treturn ret;")
        lines.append("}")
        lines.append("")
    lines += [
        "/* No Linux VDSO is present in the Aurora static image. */",
        "#define IPC_64 0",
        "",
        "/* ADR-894 片 b：__syscall_cp 汇编路径绕过 __syscallN 内联翻译，",
        " * 直接拿原始 tag 进 int 0x80 ⇒ 未知号 -1（write/read 全败，ld.so 错误",
        " * 消息写不出、RELRO 之外的失败被吞）。这里给汇编一个全局翻译入口，",
        " * 复用同一份 __aurora_syscall_number，不另维一张表。weak：头文件多 TU 包含。 */",
        "__attribute__((__weak__)) long __aurora_nr_c(long n) { return __aurora_syscall_number(n); }",
        "",
    ]
    return "\n".join(lines)


def port_syscall_header(text: str) -> str:
    mapping = {
        "read": "AURORA_TAG_READ",
        "write": "AURORA_TAG_WRITE",
        "close": "AURORA_TAG_CLOSE",
        "open": "AURORA_TAG_OPEN",
        "lseek": "AURORA_TAG_LSEEK",
        "fstat": "AURORA_TAG_FSTAT",
        "mmap": "AURORA_TAG_MMAP",
        "munmap": "AURORA_TAG_MUNMAP",
        "mprotect": "AURORA_TAG_MPROTECT",
        "exit": "AURORA_TAG_EXIT",
        "exit_group": "AURORA_TAG_EXIT_GROUP",
        "clock_gettime": "AURORA_TAG_CLOCK_GETTIME",
    }
    for name, tag in mapping.items():
        pattern = rf"(?m)^#define __NR_{name}\s+\d+\s*$"
        text, count = re.subn(pattern, f"#define __NR_{name}\t\t\t{tag}", text)
        if count != 1:
            raise RuntimeError(f"syscall header: {name} count={count}")
    text += (
        "\n/* Aurora-only fd/handle operations use private tags to avoid colliding\n"
        " * with unsupported Linux syscall numbers. */\n"
        "#define __NR_fd_lookup AURORA_TAG_FD_LOOKUP\n"
        "#define __NR_fd_install AURORA_TAG_FD_INSTALL\n"
        "#define __NR_handle_close AURORA_TAG_HANDLE_CLOSE\n"
    )
    return text


def port_crt_arch(text: str) -> str:
    return '''__asm__(
".text \\n"
".global " START " \\n"
START ": \\n"
"\txor %rbp,%rbp \\n"
"\tandq $-16,%rsp \\n"
"\tcall __aurora_start \\n"
"\tud2 \\n"
);
'''


def port_crt1(text: str) -> str:
    text = text.replace('#include <features.h>\n', '#include <features.h>\n#include <stdint.h>\n#include <sys/auxv.h>\n', 1)
    marker = 'int main();\n'
    addition = '''/* Aurora passes StartupInfo in RDI. Reconstruct the Linux initial stack from
 * its validated argv area; no environment, ASLR or entropy is invented. */
static const char __aurora_argv0[] __attribute__((used)) = "aurora";
/* The StartupInfo page is read-only (it carries the child role table), while
 * Linux argv strings are writable stack memory; BusyBox tools such as awk
 * rewrite their option text in place, so copy the bounded argv image. */
static char __aurora_argv_copy[512] __attribute__((used));
void _start_c(long *) __attribute__((noinline, used));

void __aurora_start(uintptr_t si)
{
    const unsigned char *base = (const unsigned char *)si;
    uint32_t off = *(const uint32_t *)(base + 12);
    uint32_t len = *(const uint32_t *)(base + 16);
    const char *args = (const char *)(base + off);
    size_t n = 0;
    int have_args = 0;
    if (off && len && base[off + len - 1] == 0) {
        size_t i = 0;
        while (i < len) {
            if (args[i++] == 0) n++;
        }
        have_args = n != 0;
    }
    if (!n) n = 1;
    uintptr_t *p = __builtin_alloca((n + 7) * sizeof(*p));
    p[0] = n;
    if (!have_args) {
        p[1] = (uintptr_t)__aurora_argv0;
    } else {
        if (len > sizeof(__aurora_argv_copy)) len = sizeof(__aurora_argv_copy);
        for (size_t i = 0; i < len; i++) __aurora_argv_copy[i] = args[i];
        size_t at = 0;
        for (size_t i = 0; i < n; i++) {
            p[1 + i] = (uintptr_t)(__aurora_argv_copy + at);
            while (at < len && __aurora_argv_copy[at]) at++;
            at++;
        }
    }
    p[n + 1] = 0; /* argv NULL */
    p[n + 2] = 0; /* envp NULL：Aurora 无环境，但 Linux 初始栈必须有这一项 */
    p[n + 3] = AT_PAGESZ;
    p[n + 4] = 4096;
    p[n + 5] = AT_NULL;
    p[n + 6] = 0;
    _start_c((long *)p);
}

'''
    text = replace_once(text, marker, addition + marker, "crt StartupInfo argv reconstruction")
    old = '''void _start_c(long *p)
{
\tint argc = p[0];
\tchar **argv = (void *)(p+1);
\t__libc_start_main(main, argc, argv, _init, _fini, 0);
}
'''
    new = '''void __attribute__((noinline, used)) _start_c(long *p)
{
\tint argc = p[0];
\tchar **argv = (void *)(p+1);
\t__libc_start_main(main, argc, argv, _init, _fini, 0);
\t__builtin_unreachable();
}
'''
    return replace_once(text, old, new, "crt start tail")


def port_pthread_arch(text: str) -> str:
    return '''/* Aurora has no arch_prctl(SET_FS). This port is deliberately single-process:
 * musl's internal pthread pointer lives in ordinary static storage. */
extern uintptr_t __aurora_main_tp;

static inline uintptr_t __get_tp()
{
    return __aurora_main_tp;
}

#define MC_PC gregs[REG_RIP]
'''


def port_init_tls(text: str) -> str:
    text = replace_once(text, 'volatile int __thread_list_lock;\n', 'volatile int __thread_list_lock;\nuintptr_t __aurora_main_tp;\n', "main TLS pointer")
    pattern = r"int __init_tp\(void \*p\)\n\{.*?\n\}\n\nstatic struct builtin_tls"
    new = '''int __init_tp(void *p)
{
    pthread_t td = p;
    td->self = td;
    /* No SET_FS and no thread-ID syscall exist in Aurora. Keep musl's internal
     * self pointer in static storage and explicitly disable thread support. */
    __aurora_main_tp = (uintptr_t)p;
    libc.can_do_threads = 0;
    td->detach_state = DT_JOINABLE;
    td->tid = 0;
    td->locale = &libc.global_locale;
    td->robust_list.head = &td->robust_list.head;
    td->sysinfo = __sysinfo;
    td->next = td->prev = td;
    return 0;
}

static struct builtin_tls'''
    text, count = re.subn(pattern, new, text, count=1, flags=re.S)
    if count != 1:
        raise RuntimeError(f"single-process TLS init: count={count}")
    return text


def port_internal_syscall(text: str) -> str:
    text = replace_once(text, '#include <errno.h>\n', '#include <errno.h>\n#include <sys/types.h>\n', "mode_t declaration include")
    text, count = re.subn(
        r"#ifdef SYS_open\n#define __sys_open2.*?#endif\n",
        "#define __sys_open2(x,pn,fl) __aurora_open(pn,fl,0)\n"
        "#define __sys_open3(x,pn,fl,mo) __aurora_open(pn,fl,mo)\n"
        "#define __sys_open_cp2(x,pn,fl) __aurora_open(pn,fl,0)\n"
        "#define __sys_open_cp3(x,pn,fl,mo) __aurora_open(pn,fl,mo)\n",
        text, count=1, flags=re.S,
    )
    if count != 1:
        raise RuntimeError("internal syscall open macro block not found")
    marker = 'hidden void *__vdsosym(const char *, const char *);\n'
    addition = '''hidden int __aurora_open(const char *, int, mode_t);
'''
    return replace_once(text, marker, addition + marker, "Aurora open helper declaration")


def port_open(text: str) -> str:
    return '''#include <fcntl.h>
#include <stdarg.h>
#include <string.h>
#include <errno.h>
#include "syscall.h"

hidden int __aurora_open(const char *filename, int flags, mode_t mode)
{
    (void)mode;
    int access = flags & O_ACCMODE;
    if (access != O_RDONLY && access != O_WRONLY && access != O_RDWR)
        return __syscall_ret(-ENOSYS);
    int allowed = O_RDONLY | O_WRONLY | O_RDWR | O_ACCMODE |
        O_CREAT | O_EXCL | O_TRUNC | O_APPEND | O_DIRECTORY | O_CLOEXEC |
        O_NONBLOCK | O_NOFOLLOW | O_LARGEFILE;
    if (flags & ~allowed)
        return __syscall_ret(-ENOSYS);

    size_t len = strlen(filename);
    if (!len || len > 256)
        return __syscall_ret(len ? -ENAMETOOLONG : -EINVAL);

    /* Aurora open has no O_EXCL flag; preserve exclusive-create semantics
     * for callers such as tar -x by probing for an existing entry first. */
    if ((flags & (O_CREAT | O_EXCL)) == (O_CREAT | O_EXCL)) {
        long probe = __syscall3(SYS_open, filename, len, 0);
        if (probe >= 0) {
            __syscall1(AURORA_TAG_HANDLE_CLOSE, probe);
            return __syscall_ret(-EEXIST);
        }
    }

    int write = access != O_RDONLY || (flags & (O_CREAT | O_TRUNC | O_APPEND));
    /* Aurora open(path,len,flags) returns a capability handle, not an fd. */
    long handle = __syscall3(SYS_open, filename, len, write ? 1 : 0);
    if (handle < 0) return __syscall_ret(handle);
    if (flags & O_TRUNC) {
        /* 109 ftruncate(handle,len)：新建 pending 文件可能返回 NotFound，保留空文件。 */
        (void)__syscall2(AURORA_TAG_AURORA_FTRUNCATE, handle, 0);
    }
    long fd = __syscall1(AURORA_TAG_FD_INSTALL, handle);
    if (fd < 0) {
        __syscall1(AURORA_TAG_HANDLE_CLOSE, handle);
        return __syscall_ret(fd);
    }
    return (int)fd;
}

int open(const char *filename, int flags, ...)
{
    mode_t mode = 0;
    if ((flags & O_CREAT) || (flags & O_TMPFILE) == O_TMPFILE) {
        va_list ap;
        va_start(ap, flags);
        mode = va_arg(ap, mode_t);
        va_end(ap);
    }
    return __aurora_open(filename, flags, mode);
}
'''


def port_openat(text: str) -> str:
    return '''#include <fcntl.h>
#include <stdarg.h>
#include <errno.h>
#include "syscall.h"

int openat(int fd, const char *filename, int flags, ...)
{
    mode_t mode = 0;
    if ((flags & O_CREAT) || (flags & O_TMPFILE) == O_TMPFILE) {
        va_list ap;
        va_start(ap, flags);
        mode = va_arg(ap, mode_t);
        va_end(ap);
    }
    if (fd != AT_FDCWD && filename[0] != '/') return __syscall_ret(-ENOSYS);
    return __aurora_open(filename, flags, mode);
}
'''


def port_lseek(text: str) -> str:
    return '''#include <unistd.h>
#include <errno.h>
#include "syscall.h"

off_t __lseek(int fd, off_t offset, int whence)
{
    if (fd < 0) return __syscall_ret(-EBADF);
    long handle = __syscall1(AURORA_TAG_FD_LOOKUP, fd);
    if (handle < 0) return __syscall_ret(handle);
    return syscall(SYS_lseek, handle, offset, whence);
}

weak_alias(__lseek, lseek);
'''


def port_fstat(text: str) -> str:
    return '''#define _BSD_SOURCE
#include <sys/stat.h>
#include <errno.h>
#include <stdint.h>
#include <string.h>
#include "syscall.h"

struct aurora_stat_record {
    uint8_t bytes[48];
};

static uint16_t rd16(const uint8_t *p)
{
    return (uint16_t)p[0] | (uint16_t)p[1] << 8;
}

static uint32_t rd32(const uint8_t *p)
{
    return (uint32_t)p[0] | (uint32_t)p[1] << 8 |
        (uint32_t)p[2] << 16 | (uint32_t)p[3] << 24;
}

int __fstat(int fd, struct stat *st)
{
    if (fd < 0 || !st) return __syscall_ret(fd < 0 ? -EBADF : -EINVAL);
    long handle = __syscall1(AURORA_TAG_FD_LOOKUP, fd);
    if (handle < 0) return __syscall_ret(handle);

    struct aurora_stat_record record;
    long r = __syscall3(SYS_fstat, handle, &record, sizeof record.bytes);
    if (r < 0) return __syscall_ret(r);
    if (rd32(record.bytes) != 0x53465541 || rd16(record.bytes + 4) != 48 ||
        record.bytes[6] != 1)
        return __syscall_ret(-EIO);

    uint8_t kind = record.bytes[7];
    if (kind != 1 && kind != 2 && kind != 3)
        return __syscall_ret(-EIO);

    memset(st, 0, sizeof *st);
    uint32_t size = rd32(record.bytes + 8);
    st->st_mode = kind == 1 ? S_IFREG | 0444 : S_IFDIR | 0555;
    st->st_size = kind == 1 ? size : 0;
    st->st_nlink = 1;
    st->st_blksize = 512;
    st->st_blocks = ((uint64_t)size + 511) / 512;
    /* StatV1 has no Unix inode/device/ownership or Unix timestamps. Those
     * fields remain zero rather than being presented as measured metadata. */
    return 0;
}

weak_alias(__fstat, fstat);
'''


def port_fstatat(text: str) -> str:
    return '''#define _BSD_SOURCE
#include <sys/stat.h>
#include <fcntl.h>
#include <errno.h>
#include <string.h>
#include "syscall.h"

hidden int __aurora_open(const char *, int, mode_t);
hidden int __fstat(int, struct stat *);

int __fstatat(int fd, const char *restrict path, struct stat *restrict st, int flag)
{
    (void)flag;
    if (!path || !st) return __syscall_ret(-EINVAL);
    if (fd != AT_FDCWD && path[0] != '/') return __syscall_ret(-ENOSYS);
    int f = __aurora_open(path, O_RDONLY, 0);
    if (f < 0) return -1; /* __aurora_open 已通过 __syscall_ret 设好 errno，不能再二次翻译 */
    int r = __fstat(f, st);
    int e = errno;
    __syscall1(SYS_close, f);
    if (r < 0) {
        errno = e;
        return -1;
    }
    return 0;
}

weak_alias(__fstatat, fstatat);
'''


def port_mkdir(text: str) -> str:
    return '''#include <sys/stat.h>
#include <fcntl.h>
#include <errno.h>
#include <string.h>
#include "syscall.h"

int mkdir(const char *path, mode_t mode)
{
    if (!path) return __syscall_ret(-EINVAL);
    size_t len = strlen(path);
    if (!len || len > 256)
        return __syscall_ret(len ? -ENAMETOOLONG : -EINVAL);
    long r = __syscall4(AURORA_TAG_AURORA_MKDIRAT, AT_FDCWD, path, (long)len, (long)mode);
    return __syscall_ret(r);
}
'''


def port_mkdirat(text: str) -> str:
    return '''#include <sys/stat.h>
#include <fcntl.h>
#include <errno.h>
#include <string.h>
#include "syscall.h"

int mkdirat(int fd, const char *path, mode_t mode)
{
    if (!path) return __syscall_ret(-EINVAL);
    if (fd != AT_FDCWD && path[0] != '/') return __syscall_ret(-ENOSYS);
    size_t len = strlen(path);
    if (!len || len > 256)
        return __syscall_ret(len ? -ENAMETOOLONG : -EINVAL);
    long r = __syscall4(AURORA_TAG_AURORA_MKDIRAT, fd, path, (long)len, (long)mode);
    return __syscall_ret(r);
}
'''


def port_unlinkat(text: str) -> str:
    return '''#include <unistd.h>
#include <fcntl.h>
#include <errno.h>
#include <string.h>
#include "syscall.h"

int unlinkat(int fd, const char *path, int flag)
{
    if (!path) return __syscall_ret(-EINVAL);
    if (fd != AT_FDCWD && path[0] != '/') return __syscall_ret(-ENOSYS);
    size_t len = strlen(path);
    if (!len || len > 256)
        return __syscall_ret(len ? -ENAMETOOLONG : -EINVAL);
    long r = __syscall4(AURORA_TAG_AURORA_UNLINKAT, fd, path, (long)len, (long)flag);
    return __syscall_ret(r);
}
'''


def port_unlink(text: str) -> str:
    return '''#include <unistd.h>
#include <fcntl.h>

int unlink(const char *path)
{
    return unlinkat(AT_FDCWD, path, 0);
}
'''


def port_rmdir(text: str) -> str:
    return '''#include <unistd.h>
#include <fcntl.h>

int rmdir(const char *path)
{
    return unlinkat(AT_FDCWD, path, AT_REMOVEDIR);
}
'''


def port_rename(text: str) -> str:
    return '''#include <stdio.h>
#include <fcntl.h>
#include <errno.h>
#include <string.h>
#include "syscall.h"

int rename(const char *old, const char *new)
{
    if (!old || !new) return __syscall_ret(-EINVAL);
    size_t ol = strlen(old), nl = strlen(new);
    if (!ol || !nl) return __syscall_ret(-EINVAL);
    if (ol > 256 || nl > 256) return __syscall_ret(-ENAMETOOLONG);
    long r = __syscall6(AURORA_TAG_AURORA_RENAMEAT,
                        AT_FDCWD, old, (long)ol, AT_FDCWD, new, (long)nl);
    return __syscall_ret(r);
}
'''


def port_readdir(text: str) -> str:
    return '''#include <dirent.h>
#include <errno.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>
#include "__dirent.h"
#include "syscall.h"

static uint32_t aurora_rd32(const unsigned char *p)
{
    return (uint32_t)p[0] | (uint32_t)p[1] << 8 |
        (uint32_t)p[2] << 16 | (uint32_t)p[3] << 24;
}

static int __aurora_fill_dirent(int fd, char *buf, size_t cap)
{
    if (fd < 0) return -EBADF;
    long handle = __syscall1(AURORA_TAG_FD_LOOKUP, fd);
    if (handle < 0) return (int)handle;
    unsigned char rec[512];
    long n = __syscall3(AURORA_TAG_AURORA_DIR_READ, handle, rec, sizeof rec);
    if (n <= 0) return (int)n;
    if (aurora_rd32(rec) != 0x44465541u || rec[6] != 1) return -EIO;
    unsigned nl = rec[8];
    if (nl == 0 || nl > 255) return -EIO;
    unsigned ll = (unsigned)rec[10] | ((unsigned)rec[11] << 8);
    const unsigned char *name = rec + 48;
    size_t len = nl;
    if (ll > 0 && ll <= 255) { name = rec + 64; len = ll; }
    struct dirent *de = (struct dirent *)buf;
    size_t base = offsetof(struct dirent, d_name);
    size_t reclen = (base + len + 1 + 7) & ~(size_t)7;
    if (reclen > cap) return -EINVAL;
    memset(buf, 0, reclen);
    de->d_ino = 0;
    de->d_off = 0;
    de->d_reclen = (unsigned short)reclen;
    de->d_type = rec[7] == 2 ? 4 : 8; /* DT_DIR / DT_REG */
    memcpy(de->d_name, name, len);
    de->d_name[len] = 0;
    return (int)reclen;
}

struct dirent *readdir(DIR *dir)
{
    int len;
    struct dirent *de;
    if (!dir) { errno = EBADF; return 0; }
    len = __aurora_fill_dirent(dir->fd, dir->buf, sizeof dir->buf);
    if (len <= 0) {
        if (len < 0) errno = -len;
        return 0;
    }
    dir->buf_pos = 0;
    dir->buf_end = len;
    de = (void *)(dir->buf + dir->buf_pos);
    dir->buf_pos += de->d_reclen;
    dir->tell = 0;
    return de;
}
'''


def port_chdir(text: str) -> str:
    return '''#include <unistd.h>
#include <errno.h>
#include <string.h>
#include "syscall.h"

int chdir(const char *path)
{
    if (!path) return __syscall_ret(-EINVAL);
    size_t len = strlen(path);
    if (!len || len > 256)
        return __syscall_ret(len ? -ENAMETOOLONG : -EINVAL);
    long r = __syscall2(AURORA_TAG_AURORA_CHDIR, path, (long)len);
    return __syscall_ret(r);
}
'''


def port_getcwd(text: str) -> str:
    return '''#include <unistd.h>
#include <errno.h>
#include <stdlib.h>
#include "syscall.h"

/* ADR-903：Aurora 每进程 cwd（129 chdir / 128 getcwd）。 */
char *getcwd(char *buf, size_t size)
{
    int allocated = 0;
    if (!buf) {
        if (size < 2) size = 256;
        buf = malloc(size);
        if (!buf) { errno = ENOMEM; return 0; }
        allocated = 1;
    }
    if (size < 2) { errno = ERANGE; return 0; }
    long r = __syscall2(AURORA_TAG_AURORA_GETCWD, buf, (long)size);
    if (r < 0) {
        errno = (r == -3) ? ERANGE : (int)-r;
        if (allocated) free(buf);
        return 0;
    }
    return buf;
}
'''


def port_mmap(text: str) -> str:
    if os.environ.get("AURORA_MUSL_DYNAMIC") == "1":
        return '''#include <unistd.h>
#include <sys/mman.h>
#include <errno.h>
#include <stdint.h>
#include <limits.h>
#include "syscall.h"
#include "libc.h"

static void dummy(void) { }
weak_alias(dummy, __vm_wait);

/* ADR-894 片 b：页粒度映射（动态模式）。内核 121/65/66 只接受整段操作，
 * port 把 musl 的范围请求拆成逐页调用，RELRO 的 partial mprotect 因此天然
 * 成为逐页整段。MAP_FIXED 替换语义：先卸目标页再映（内核冲突明确拒）。
 * 匿名 X 仍拒（W^X，ADR-070）；文件背 X 走 121＋内核封存。 */
void *__mmap(void *start, size_t len, int prot, int flags, int fd, off_t off)
{
    if (!len) return (void *)__syscall_ret(-EINVAL);
    if (len >= PTRDIFF_MAX || len > 8 * 1024 * 1024)
        return (void *)__syscall_ret(-ENOMEM);
    if (!(flags & MAP_PRIVATE) || (flags & ~(MAP_PRIVATE | MAP_FIXED | MAP_ANONYMOUS)))
        return (void *)__syscall_ret(-ENOSYS);
    if (prot & ~(PROT_READ | PROT_WRITE | PROT_EXEC))
        return (void *)__syscall_ret(-ENOSYS);
    if (((uintptr_t)start | (uintptr_t)off) & (PAGE_SIZE - 1))
        return (void *)__syscall_ret(-EINVAL);
    long h = -1;
    if (flags & MAP_ANONYMOUS) {
        if (prot & PROT_EXEC) return (void *)__syscall_ret(-EACCES);
    } else {
        if (fd < 0) return (void *)__syscall_ret(-EINVAL);
        h = __syscall1(AURORA_TAG_FD_LOOKUP, fd);
        if (h < 0) return (void *)__syscall_ret(h);
    }
    long abits = !!(prot & PROT_WRITE) | (!!(prot & PROT_EXEC) << 1);
    size_t pages = (len + PAGE_SIZE - 1) / PAGE_SIZE;
    uintptr_t base = (uintptr_t)start, got = 0;
    for (size_t i = 0; i < pages; i++) {
        uintptr_t va = base ? base + i * PAGE_SIZE : 0;
        if (va && (flags & MAP_FIXED)) __syscall1(AURORA_TAG_MUNMAP, (long)va);
        long r = __syscall6(AURORA_TAG_MMAP_FILE, h, (long)(off + (off_t)(i * PAGE_SIZE)),
                            PAGE_SIZE, abits, (long)va, 0);
        if (r < 0) {
            for (size_t j = 0; j < i; j++)
                __syscall1(AURORA_TAG_MUNMAP, (long)(got + j * PAGE_SIZE));
            return (void *)__syscall_ret(r);
        }
        if (!got) { got = (uintptr_t)r; base = got; }
    }
    return (void *)got;
}

weak_alias(__mmap, mmap);
'''
    return '''#include <unistd.h>
#include <sys/mman.h>
#include <errno.h>
#include <stdint.h>
#include <limits.h>
#include "syscall.h"

static void dummy(void) { }
weak_alias(dummy, __vm_wait);

void *__mmap(void *start, size_t len, int prot, int flags, int fd, off_t off)
{
    if (!len) return (void *)__syscall_ret(-EINVAL);
    if (len >= PTRDIFF_MAX || len > 1024 * 1024)
        return (void *)__syscall_ret(-ENOMEM);
    if (start || fd != -1 || off || flags != (MAP_ANONYMOUS | MAP_PRIVATE) ||
        (prot & PROT_EXEC) || (prot & ~(PROT_READ | PROT_WRITE)))
        return (void *)__syscall_ret(-ENOSYS);

    /* Aurora mmap(len, prot, 0) chooses the VA and only consumes bit0 of prot. */
    long ret = __syscall3(SYS_mmap, len, prot, 0);
    return (void *)__syscall_ret(ret);
}

weak_alias(__mmap, mmap);
'''


def port_munmap(text: str) -> str:
    if os.environ.get("AURORA_MUSL_DYNAMIC") == "1":
        return '''#include <sys/mman.h>
#include <errno.h>
#include <stdint.h>
#include "syscall.h"
#include "libc.h"

static void dummy(void) { }
weak_alias(dummy, __vm_wait);

/* ADR-894 片 b：逐页整段释放；-8（未映射）容忍（Linux munmap 语义）。 */
int __munmap(void *start, size_t len)
{
    if (!start || !len) return __syscall_ret(-EINVAL);
    __vm_wait();
    uintptr_t a = (uintptr_t)start & -PAGE_SIZE;
    uintptr_t end = ((uintptr_t)start + len + PAGE_SIZE - 1) & -PAGE_SIZE;
    for (; a < end; a += PAGE_SIZE) {
        long r = __syscall1(AURORA_TAG_MUNMAP, (long)a);
        if (r < 0 && r != -8) return __syscall_ret(r);
    }
    return 0;
}

weak_alias(__munmap, munmap);
'''
    return '''#include <sys/mman.h>
#include <errno.h>
#include "syscall.h"

static void dummy(void) { }
weak_alias(dummy, __vm_wait);

int __munmap(void *start, size_t len)
{
    if (!start || !len) return __syscall_ret(-EINVAL);
    __vm_wait();
    /* Aurora tracks whole lazy regions and accepts only their base VA. */
    return syscall(SYS_munmap, start);
}

weak_alias(__munmap, munmap);
'''


def port_mprotect(text: str) -> str:
    if os.environ.get("AURORA_MUSL_DYNAMIC") == "1":
        return '''#include <sys/mman.h>
#include <errno.h>
#include <stdint.h>
#include "libc.h"
#include "syscall.h"

/* ADR-894 片 b：逐页整段 W→R（RELRO）；v1 无 W→X。 */
int __mprotect(void *addr, size_t len, int prot)
{
    if (!addr || !len) return __syscall_ret(-EINVAL);
    if ((prot & PROT_EXEC) || !(prot & PROT_READ) ||
        (prot & ~(PROT_READ | PROT_WRITE)))
        return __syscall_ret(-ENOSYS);
    uintptr_t a = (uintptr_t)addr & -PAGE_SIZE;
    uintptr_t end = ((uintptr_t)addr + len + PAGE_SIZE - 1) & -PAGE_SIZE;
    long w = !!(prot & PROT_WRITE);
    for (; a < end; a += PAGE_SIZE) {
        long r = __syscall3(AURORA_TAG_MPROTECT, (long)a, PAGE_SIZE, w);
        if (r < 0) return __syscall_ret(r);
    }
    return 0;
}

weak_alias(__mprotect, mprotect);
'''
    return '''#include <sys/mman.h>
#include <errno.h>
#include <stdint.h>
#include "libc.h"
#include "syscall.h"

int __mprotect(void *addr, size_t len, int prot)
{
    if (!addr || !len) return __syscall_ret(-EINVAL);
    if ((prot & PROT_EXEC) || !(prot & PROT_READ) ||
        (prot & ~(PROT_READ | PROT_WRITE)))
        return __syscall_ret(-ENOSYS);
    uintptr_t start = (uintptr_t)addr & -PAGE_SIZE;
    uintptr_t end = (uintptr_t)((char *)addr + len + PAGE_SIZE - 1) & -PAGE_SIZE;
    if (end < start) return __syscall_ret(-EINVAL);
    /* Aurora mprotect(base,len,flags) uses bit0 as writable, not POSIX prot. */
    return syscall(SYS_mprotect, start, end - start, !!(prot & PROT_WRITE));
}

weak_alias(__mprotect, mprotect);
'''


def port_clock_gettime(text: str) -> str:
    return '''#include <time.h>
#include <errno.h>
#include <stdint.h>
#include "syscall.h"

int __clock_gettime(clockid_t clk, struct timespec *ts)
{
    if (clk != CLOCK_MONOTONIC && clk != CLOCK_MONOTONIC_RAW)
        return __syscall_ret(-EINVAL);
    if (!ts) return __syscall_ret(-EINVAL);
    long micros = __syscall0(SYS_clock_gettime);
    if (micros < 0) return __syscall_ret(micros);
    ts->tv_sec = micros / 1000000;
    ts->tv_nsec = (micros % 1000000) * 1000;
    return 0;
}

weak_alias(__clock_gettime, clock_gettime);
'''


def port_syscall_ret(text: str) -> str:
    return '''#include <errno.h>
#include "syscall.h"

long __syscall_ret(unsigned long r)
{
    if (r > -4096UL) {
        int error = (int)-r;
        switch (error) {
        case 1: error = EINVAL; break;
        case 2: error = EFAULT; break;
        case 3: error = E2BIG; break;
        case 4: error = EACCES; break;
        case 5:
        case 9: error = EBADF; break;
        case 6: error = ENOMEM; break;
        case 7: error = EIO; break;
        case 8: error = ENOENT; break;
        case 10: error = ENOTDIR; break;
        case 11: error = EISDIR; break;
        case 15:
        case 95: error = EOPNOTSUPP; break;
        case 18: error = ENOSYS; break;
        default: error = EIO; break;
        }
        errno = error;
        return -1;
    }
    return r;
}
'''


def port_readv(text: str) -> str:
    return '''#include <sys/uio.h>
#include <unistd.h>
#include <errno.h>
#include <limits.h>

ssize_t readv(int fd, const struct iovec *iov, int count)
{
    if (fd < 0 || count < 0 || count > IOV_MAX) {
        errno = fd < 0 ? EBADF : EINVAL;
        return -1;
    }
    ssize_t total = 0;
    for (int i = 0; i < count; i++) {
        ssize_t n = read(fd, iov[i].iov_base, iov[i].iov_len);
        if (n < 0) return total ? total : -1;
        total += n;
        if ((size_t)n != iov[i].iov_len) break;
    }
    return total;
}
'''


def port_writev(text: str) -> str:
    return '''#include <sys/uio.h>
#include <unistd.h>
#include <errno.h>
#include <limits.h>

ssize_t writev(int fd, const struct iovec *iov, int count)
{
    if (fd < 0 || count < 0 || count > IOV_MAX) {
        errno = fd < 0 ? EBADF : EINVAL;
        return -1;
    }
    ssize_t total = 0;
    for (int i = 0; i < count; i++) {
        ssize_t n = write(fd, iov[i].iov_base, iov[i].iov_len);
        if (n < 0) return total ? total : -1;
        total += n;
        if ((size_t)n != iov[i].iov_len) break;
    }
    return total;
}
'''


def port_floatscan(text: str) -> str:
    if os.environ.get("AURORA_MUSL_DYNAMIC") != "1":
        # ADR-903：静态档开启 SSE 后恢复真实 strtod/floatscan（awk 数值解析需要）；
        # 动态档仍保持标量无 SSE 档案，继续用零 stub。
        return text
    return '''#include <stdio.h>
#include "libc.h"

/* Aurora's S5 C profile has no FPU/SSE support. Core applets do not parse
 * floating-point input; keep the link surface honest without SSE code. */
long double __floatscan(FILE *f, int prec, int pok)
{
    (void)f;
    (void)prec;
    (void)pok;
    return 0;
}
'''


def port_vfork(text: str) -> str:
    return '''.global vfork
.type vfork,@function
vfork:
\tmov $-38,%rax
\tret
'''


def port_restore(text: str) -> str:
    text = replace_once(text, 'mov $15, %rax', 'mov $68, %rax', 'sigreturn number')
    return text.replace('syscall', 'int $0x80')


def port_clone(text: str) -> str:
    return '''.text
.global __clone
.hidden __clone
.type __clone,@function
__clone:
\tmov $-38,%rax
\tret
'''


def port_syscall_cp_asm(text: str) -> str:
    text = replace_once(text, '\tsyscall', '\tint $0x80', 'cp assembly entry')
    # ADR-894 片 b：n 在 rsi→rax 后、参数搬移前，保参调用 __aurora_nr_c 翻译 tag。
    # 此刻 r11=cancel 指针、rdx/rcx/r8/r9=a1..a4、栈上 a5/a6；5 push 后 rsp 16 对齐。
    anchor = '\tmov %rsi,%rax\n'
    block = ('\tpush %rdx\n\tpush %rcx\n\tpush %r8\n\tpush %r9\n\tpush %r11\n'
             '\tmov %rax,%rdi\n\tcall __aurora_nr_c\n'
             '\tpop %r11\n\tpop %r9\n\tpop %r8\n\tpop %rcx\n\tpop %rdx\n')
    return replace_once(text, anchor, anchor + block, 'cp tag translation')


def port_makefile(text: str) -> str:
    if os.environ.get("AURORA_MUSL_DYNAMIC") == "1":
        # Dynamic libc.so resolves all exported relocations eagerly. Keep the
        # scalar profile, dropping atof (its only caller of strtod, whose C
        # double return ABI needs SSE), and add the three bit-level C helpers
        # printf/floatscan reference so libc.so has no unresolved symbols.
        text = replace_once(text,
            'LIBC_OBJS = $(filter obj/src/%,$(ALL_OBJS)) $(filter obj/compat/%,$(ALL_OBJS))',
            'LIBC_OBJS = $(filter-out obj/src/math/% obj/src/complex/% obj/src/prng/% obj/src/time/difftime.o obj/src/locale/strtod_l.o obj/src/stdlib/atof.o obj/src/stdlib/strtod.o obj/src/stdlib/strtof.o obj/src/stdlib/strtold.o obj/src/stdlib/wcstod.o,$(filter obj/src/%,$(ALL_OBJS)) $(filter obj/compat/%,$(ALL_OBJS))) $(filter obj/src/math/__signbitl.o obj/src/math/__fpclassifyl.o obj/src/math/frexpl.o,$(ALL_OBJS))',
            "dynamic scalar profile keeps bit-level long-double helpers")
    # ADR-903：静态档保留完整 obj/src（含 strtod/floatscan 与 long double 辅助），
    # 供 BusyBox awk 的数值解析与 printf 浮点格式使用；SSE 已由 ADR-393 验证可用。
    old = '''lib/libc.a: $(AOBJS)
\trm -f $@
\t$(AR) rc $@ $(AOBJS)
\t$(RANLIB) $@
'''
    new = '''lib/libc.a: $(AOBJS)
\trm -f $@
\tpython3 $(CURDIR)/../ar_chunked.py rc $@
\t$(RANLIB) $@
'''
    return replace_once(text, old, new, "Windows archive recipe")


def port_stdio_read(text: str) -> str:
    text = replace_once(text, '#include "stdio_impl.h"\n', '#include "stdio_impl.h"\n#include <unistd.h>\n', "stdio read include")
    text = replace_once(text, "syscall(SYS_readv, f->fd, iov, 2)", "readv(f->fd, iov, 2)", "stdio readv")
    return replace_once(text, "syscall(SYS_read, f->fd, iov[1].iov_base, iov[1].iov_len)",
                        "read(f->fd, iov[1].iov_base, iov[1].iov_len)", "stdio read")


def port_stdio_write(text: str) -> str:
    return replace_once(text, "syscall(SYS_writev, f->fd, iov, iovcnt)",
                        "writev(f->fd, iov, iovcnt)", "stdio writev")


def port_stdio_close(text: str) -> str:
    text = replace_once(text, '#include "stdio_impl.h"\n', '#include "stdio_impl.h"\n#include <unistd.h>\n', "stdio close include")
    return replace_once(text, "syscall(SYS_close, __aio_close(f->fd))",
                        "close(__aio_close(f->fd))", "stdio close")


def port_stdio_fopen(text: str) -> str:
    text = replace_once(text, '#include "stdio_impl.h"\n', '#include "stdio_impl.h"\n#include <unistd.h>\n', "fopen close include")
    return replace_once(text, "__syscall(SYS_close, fd)", "close(fd)", "fopen failure close")


def port_mallocng_brk(text: str) -> str:
    return replace_once(text, "#define brk(p) ((uintptr_t)__syscall(SYS_brk, p))",
                        "#define brk(p) ((uintptr_t)0)", "mallocng uses Aurora mmap")


def port_set_thread_area(text: str) -> str:
    # ADR-894 片 b：musl 的 __set_thread_area 是汇编，硬编码 Linux 158 号直接 syscall，
    # 绕过端口 tag 翻译；Aurora arch_prctl=120（ADR-893）。不改则 __init_tp 得 -1，
    # musl __dls2b 走 a_crash（hlt）——实测 #GP(0) 于用户态。
    return replace_once(text, "movl $158,%eax", "movl $120,%eax", "Aurora arch_prctl number")


def main() -> int:
    actual = sha256_file(ARCHIVE)
    if actual != ARCHIVE_SHA256:
        raise RuntimeError(f"musl archive hash mismatch: {actual}")
    PATCHES.mkdir(parents=True, exist_ok=True)
    for old_patch in PATCHES.glob("musl-*.patch"):
        old_patch.unlink()
    with tarfile.open(ARCHIVE, "r:gz") as archive:
        archive.extractall(ROOT / "src", filter="data")
    if PORT.exists():
        shutil.rmtree(PORT)
    shutil.copytree(PRISTINE, PORT)

    transformers = {
        "arch/x86_64/syscall_arch.h": port_syscall_arch,
        "arch/x86_64/bits/syscall.h.in": port_syscall_header,
        "arch/x86_64/crt_arch.h": port_crt_arch,
        "crt/crt1.c": port_crt1,
        "arch/x86_64/pthread_arch.h": port_pthread_arch,
        "src/env/__init_tls.c": port_init_tls,
        "src/internal/syscall.h": port_internal_syscall,
        "src/fcntl/open.c": port_open,
        "src/fcntl/openat.c": port_openat,
        "src/unistd/lseek.c": port_lseek,
        "src/stat/fstat.c": port_fstat,
        # ADR-902（S2.4）：BusyBox 文件/目录基础工具所需路径与目录 syscall 端口。
        "src/stat/fstatat.c": port_fstatat,
        "src/stat/mkdir.c": port_mkdir,
        "src/stat/mkdirat.c": port_mkdirat,
        "src/unistd/unlinkat.c": port_unlinkat,
        "src/unistd/unlink.c": port_unlink,
        "src/unistd/rmdir.c": port_rmdir,
        "src/stdio/rename.c": port_rename,
        "src/dirent/readdir.c": port_readdir,
        "src/unistd/chdir.c": port_chdir,
        "src/unistd/getcwd.c": port_getcwd,
        "src/mman/mmap.c": port_mmap,
        "src/malloc/mallocng/glue.h": port_mallocng_brk,
        "src/mman/munmap.c": port_munmap,
        "src/mman/mprotect.c": port_mprotect,
        "src/time/clock_gettime.c": port_clock_gettime,
        "src/internal/syscall_ret.c": port_syscall_ret,
        "src/unistd/readv.c": port_readv,
        "src/unistd/writev.c": port_writev,
        "src/stdio/__stdio_read.c": port_stdio_read,
        "src/stdio/__stdio_write.c": port_stdio_write,
        "src/stdio/__stdio_close.c": port_stdio_close,
        "src/stdio/fopen.c": port_stdio_fopen,
        "src/internal/floatscan.c": port_floatscan,
        "src/process/x86_64/vfork.s": port_vfork,
        "src/signal/x86_64/restore.s": port_restore,
        "src/thread/x86_64/clone.s": port_clone,
        "src/thread/x86_64/syscall_cp.s": port_syscall_cp_asm,
        "src/thread/x86_64/__set_thread_area.s": port_set_thread_area,
        "Makefile": port_makefile,
    }
    # ADR-893 S2.5c：动态模式跳过静态专用补丁——crt_arch/crt1（静态 exe 入口，动态用
    # rcrt1+ld.so dlstart）、pthread_arch/init_tls（静态单进程去 TLS/arch_prctl；动态
    # ld.so 须保留上游 FS-based TLS 与 arch_prctl→120）。
    if os.environ.get("AURORA_MUSL_DYNAMIC") == "1":
        for k in ("arch/x86_64/crt_arch.h", "crt/crt1.c",
                  "arch/x86_64/pthread_arch.h", "src/env/__init_tls.c"):
            transformers.pop(k, None)

    entries = []
    for index, (relative, transform) in enumerate(transformers.items(), 1):
        before_path = PRISTINE / relative
        after_path = PORT / relative
        before = before_path.read_text(encoding="utf-8")
        after = transform(before)
        after_path.write_text(after, encoding="utf-8", newline="\n")
        diff = "".join(difflib.unified_diff(
            before.splitlines(keepends=True), after.splitlines(keepends=True),
            fromfile=f"a/{relative}", tofile=f"b/{relative}",
        ))
        patch_path = PATCHES / f"musl-{index:04d}-{relative.replace('/', '-')}.patch"
        patch_path.write_text(diff, encoding="utf-8", newline="\n")
        entries.append({
            "index": index,
            "path": relative,
            "before_sha256": sha256_bytes(before.encode()),
            "after_sha256": sha256_bytes(after.encode()),
            "patch": str(patch_path.relative_to(ROOT)),
            "patch_sha256": sha256_file(patch_path),
            "changed": before != after,
        })

    scalar_softfloat = ("-mno-sse -mno-sse2 -mno-mmx -msoft-float "
                        "-fno-vectorize -fno-slp-vectorize ")
    if os.environ.get("AURORA_MUSL_DYNAMIC") != "1":
        # ADR-903：静态档使用 SSE2（用户态 SSE 上下文保存已由 ADR-373/393 验证），
        # 以便 awk 等需要 double 返回值的程序正确链接；动态档保持标量无 SSE 档案。
        scalar_softfloat = "-msse -msse2 -fno-vectorize -fno-slp-vectorize "
    config = f'''ARCH = x86_64
CC = {os.environ.get("AURORA_NDK", "D:/Program/AndroidSdk/ndk/26.2.11394342")}/toolchains/llvm/prebuilt/windows-x86_64/bin/clang.exe --target=x86_64-linux-musl
AR = {sys.executable} {ROOT / "ar_chunked.py"}
RANLIB = {os.environ.get("AURORA_NDK", "D:/Program/AndroidSdk/ndk/26.2.11394342")}/toolchains/llvm/prebuilt/windows-x86_64/bin/llvm-ranlib.exe
CFLAGS = -mcmodel=large -mno-red-zone {scalar_softfloat}-fno-pic -fno-pie -fno-stack-protector -fno-unwind-tables -fno-asynchronous-unwind-tables -ffunction-sections -fdata-sections
LDFLAGS = -mcmodel=large -fno-pic -fno-pie -static -nostdlib -Wl,--build-id=none -Wl,-z,max-page-size=0x1000
'''
    (PORT / "config.mak").write_text(config, encoding="utf-8", newline="\n")

    ledger = {
        "archive": str(ARCHIVE.relative_to(ROOT)),
        "archive_sha256": actual,
        "pristine_tree": str(PRISTINE.relative_to(ROOT)),
        "port_tree": str(PORT.relative_to(ROOT)),
        "patch_count": len(entries),
        "build_config": "config.mak",
        "build_config_sha256": sha256_bytes(config.encode()),
        "all_changed": all(entry["changed"] for entry in entries),
        "entries": entries,
    }
    LEDGER.parent.mkdir(parents=True, exist_ok=True)
    LEDGER.write_text(json.dumps(ledger, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    print(json.dumps({"archive_sha256": actual, "patch_count": len(entries), "ledger": str(LEDGER)}, indent=2))
    return 0 if ledger["all_changed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
