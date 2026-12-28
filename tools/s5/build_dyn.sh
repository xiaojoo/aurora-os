#!/usr/bin/env bash
# ADR-893 S2.5b：musl 动态管线（shared libc.so + ld-musl + 动态 hello）。
# 与 build.sh 同供应链（musl 1.2.5 钉版 + port_musl 端口），Linux NDK 预构建。
set -euo pipefail
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
SRC="$ROOT/tools/s5"
WORK="$ROOT/build/s5-dyn"
CACHE="$ROOT/build/s5-cache"
NDK="${AURORA_NDK:-/root/android-ndk-r26b}"
PRE="$NDK/toolchains/llvm/prebuilt/linux-x86_64"
CC="$PRE/bin/clang --target=x86_64-linux-musl"
export SOURCE_DATE_EPOCH=0 LC_ALL=C PYTHONIOENCODING=utf-8 PYTHONUTF8=1
export AURORA_MUSL_DYNAMIC=1
mkdir -p "$WORK" "$CACHE"
cp "$SRC/port_musl.py" "$SRC/ar_chunked.py" "$WORK/"
printf '%s  %s\n' a9a118bbe84d8764da0ea0d28b3ab3fae8477fc7e4085d90102b8596fc7c75e4 musl-1.2.5.tar.gz | (cd "$CACHE" && sha256sum -c -)
cp "$CACHE/musl-1.2.5.tar.gz" "$WORK/"
python3 "$WORK/port_musl.py" > "$WORK/port-musl.log" 2>&1
M="$WORK/src/musl-1.2.5-aurora"
make -C "$M" clean >/dev/null 2>&1 || true
make -C "$M" -j4 lib/libc.so lib/rcrt1.o lib/crti.o lib/crtn.o install-headers \
  CC="$CC" AR="$PRE/bin/llvm-ar" RANLIB="$PRE/bin/llvm-ranlib" \
  DESTDIR="$WORK/prefix" includedir=/include > "$WORK/musl-build.log" 2>&1
cp "$M/lib/libc.so" "$M/lib/ld-musl-x86_64.so.1" "$WORK/" 2>/dev/null || cp "$M/lib/libc.so" "$WORK/ld-musl-x86_64.so.1"
cat > "$WORK/hello_dyn.c" <<'EOF'
#include <stdio.h>
int main(void) { printf("DYN-MUSL-HELLO-OK\n"); return 0; }
EOF
BUILTINS=$(ls "$PRE"/lib/clang/*/lib/linux/libclang_rt.builtins-x86_64-android.a | head -1)
# 动态 hello 链接需 __aurora_start glue（port_musl 注入）与 shlib-undefined 处理——归 S2.5c。
# S2.5b 判据：shared libc.so / ld-musl 构建成功并通过 ELF 审计。
# ADR-894 片 b：PT_INTERP 直指 /lib/libc.so——musl 的 ld.so 就是 libc.so 本身，
# 卷上只存一份（两份 689KB 超 ADR-887 的 1MiB 卷容量，AllocData 实测拒）。
"$PRE/bin/clang" --target=x86_64-linux-musl -O2 -o "$WORK/hello_dyn.elf" "$WORK/hello_dyn.c" \
  -nostdlib -Wl,-dynamic-linker,/lib/libc.so \
  -Wl,--allow-shlib-undefined -Wl,--unresolved-symbols=ignore-in-shared-libs \
  "$M/lib/rcrt1.o" "$M/lib/crti.o" "$M/lib/crtn.o" \
  -L"$M/lib" -lc "$BUILTINS" -Wl,--allow-multiple-definition \
  && echo "hello_dyn linked" || echo "hello_dyn link deferred to S2.5c (needs __aurora_start glue)"
python3 - "$WORK/ld-musl-x86_64.so.1" "$M/lib/libc.so" <<'EOF'
import struct, sys
for p in sys.argv[1:]:
    b = open(p, "rb").read()
    etype = struct.unpack_from("<H", b, 16)[0]
    phoff = struct.unpack_from("<Q", b, 32)[0]
    phentsize, phnum = struct.unpack_from("<HH", b, 54)
    types = [struct.unpack_from("<I", b, phoff + i * phentsize)[0] for i in range(phnum)]
    print(f"{p}: type={etype} phnum={phnum} PT_DYNAMIC={2 in types}")
    assert etype == 3, f"{p} not ET_DYN"
EOF
echo "build_dyn: OK (shared libc.so + ld-musl built)"