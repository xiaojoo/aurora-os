#!/usr/bin/env bash
# Rebuild the S5 musl/C proof fixtures from pinned sources.
set -euo pipefail
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
SRC="$ROOT/tools/s5"
WORK="$ROOT/build/s5-musl"
CACHE="$ROOT/build/s5-cache"
NDK="${AURORA_NDK:-/mnt/d/Program/AndroidSdk/ndk/26.2.11394342}"
export AURORA_CC="$NDK/toolchains/llvm/prebuilt/windows-x86_64/bin/clang.exe"
WINPY="${AURORA_PYTHON:-/mnt/d/Program/Python3.12/python.exe}"
export TMPDIR="$WORK/tmp" TEMP="$WORK/tmp" TMP="$WORK/tmp"
export SOURCE_DATE_EPOCH=0 LC_ALL=C PYTHONIOENCODING=utf-8 PYTHONUTF8=1
mkdir -p "$WORK" "$CACHE" "$WORK/tmp"
cp "$SRC"/*.py "$SRC"/*.c "$SRC"/*.ld "$SRC"/aurora-musl-clang "$SRC"/busybox-s5.config "$WORK/"
cp "$SRC/ar_chunked.py" "$WORK/src/ar_chunked.py" 2>/dev/null || { mkdir -p "$WORK/src"; cp "$SRC/ar_chunked.py" "$WORK/src/ar_chunked.py"; }

printf '%s  %s\n' a9a118bbe84d8764da0ea0d28b3ab3fae8477fc7e4085d90102b8596fc7c75e4 musl-1.2.5.tar.gz | (cd "$CACHE" && sha256sum -c -)
printf '%s  %s\n' b8cc24c9574d809e7279c3be349795c5d5ceb6fdf19ca709f80cde50e47de314 busybox-1.36.1.tar.bz2 | (cd "$CACHE" && sha256sum -c -)
cp "$CACHE/musl-1.2.5.tar.gz" "$CACHE/busybox-1.36.1.tar.bz2" "$WORK/"
WINWORK=$(wslpath -w "$WORK" | tr '\\' '/')
"$WINPY" "$WINWORK/port_musl.py" > "$WORK/port-musl.log"
"$WINPY" "$WINWORK/prepare_busybox.py" > "$WORK/prepare-busybox.log"

make -C "$WORK/src/musl-1.2.5-aurora" clean >/dev/null 2>&1 || true
AURORA_LLVM_AR="$NDK/toolchains/llvm/prebuilt/windows-x86_64/bin/llvm-ar.exe" \
make -C "$WORK/src/musl-1.2.5-aurora" -j4 lib/libc.a lib/crt1.o lib/crti.o lib/crtn.o install-headers \
  CC="$NDK/toolchains/llvm/prebuilt/windows-x86_64/bin/clang.exe --target=x86_64-linux-musl" \
  AR="$WINPY $WINWORK/ar_chunked.py" \
  RANLIB="$NDK/toolchains/llvm/prebuilt/windows-x86_64/bin/llvm-ranlib.exe" \
  DESTDIR="$WORK/prefix" includedir=/include > "$WORK/musl-build.log" 2>&1
mkdir -p "$WORK/toolchain-aurora/include" "$WORK/toolchain-aurora/lib"
cp -a "$WORK/prefix/include/." "$WORK/toolchain-aurora/include/"
cp "$WORK/src/musl-1.2.5-aurora/lib/libc.a" "$WORK/toolchain-aurora/lib/"
cp "$WORK/src/musl-1.2.5-aurora/lib/crt1.o" "$WORK/src/musl-1.2.5-aurora/lib/crti.o" "$WORK/src/musl-1.2.5-aurora/lib/crtn.o" "$WORK/toolchain-aurora/lib/"
cp "$NDK/toolchains/llvm/prebuilt/windows-x86_64/lib/clang/17/lib/linux/libclang_rt.builtins-x86_64-android.a" "$WORK/toolchain-aurora/lib/libclang_rt.builtins.a"

cd "$WORK"
./aurora-musl-clang -std=c11 -O2 -Wall -Wextra -Werror -c busybox_stubs.c -o busybox_stubs.o
./aurora-musl-clang -std=c11 -O2 -Wall -Wextra -Werror -c busybox_alloc.c -o busybox_alloc.o
AURORA_LINK_MAP="$WINWORK/chello.map" ./aurora-musl-clang -std=c11 -O2 -Wall -Wextra -Werror -o chello.elf hello_musl_aurora.c
./aurora-musl-clang -std=c11 -O2 -Wall -Wextra -Werror -o cpipe.elf pipe_io.c

BB="$WORK/src/busybox-1.36.1-aurora"
make -C "$BB" clean >/dev/null
make -C "$BB" allnoconfig > "$WORK/busybox-config.log" 2>&1
python3 "$WORK/configure_busybox.py" "$BB/.config"
make -C "$BB" oldconfig > "$WORK/busybox-oldconfig.log" 2>&1
AURORA_LINK_MAP="$WINWORK/src/busybox-1.36.1-aurora/busybox.map" \
make -C "$BB" -j1 CC="$WORK/aurora-musl-clang" \
  LDFLAGS="-Wl,--allow-multiple-definition $WINWORK/busybox_alloc.o" > "$WORK/busybox-build.log" 2>&1

A="$CACHE/phc-winner-argon2-670229c849b9fe882583688b74eb7dfdc846f9f6"
if [ ! -d "$A" ]; then
  mkdir -p "$CACHE"
  tar -xzf "$CACHE/argon2-20171227-670229c.tar.gz" -C "$CACHE"
  mv "$CACHE/phc-winner-argon2-670229c849b9fe882583688b74eb7dfdc846f9f6" "$A" 2>/dev/null || true
fi
WINAR=$(wslpath -w "$A" | tr '\\' '/')
./aurora-musl-clang -std=c11 -O2 -Wall -Wextra -Werror -DARGON2_NO_THREADS \
  -I"$WINAR/include" -I"$WINAR/src" -o login.elf login.c \
  "$WINAR/src/argon2.c" "$WINAR/src/core.c" "$WINAR/src/blake2/blake2b.c" \
  "$WINAR/src/thread.c" "$WINAR/src/ref.c" argon2_stubs.c
gcc -static -O2 -std=c99 -Wall -Wextra -Werror -Wno-type-limits -DARGON2_NO_THREADS \
  -I"$A/include" -I"$A/src" -o gen_login gen_login.c \
  "$A/src/argon2.c" "$A/src/core.c" "$A/src/blake2/blake2b.c" \
  "$A/src/thread.c" "$A/src/encoding.c" "$A/src/ref.c"
(cd "$WORK" && ./gen_login)

"$WINPY" "$WINWORK/verify_elf.py" "$WINWORK/chello.elf" --profile aurora --link-map "$WINWORK/chello.map" --json "$WINWORK/verification-chello.json"
"$WINPY" "$WINWORK/verify_elf.py" "$WINWORK/src/busybox-1.36.1-aurora/busybox_unstripped" --profile busybox --link-map "$WINWORK/src/busybox-1.36.1-aurora/busybox.map" --json "$WINWORK/verification-busybox.json"
cp "$WORK/chello.elf" "$ROOT/kernel/fixtures/chello.elf"
cp "$WORK/cpipe.elf" "$ROOT/kernel/fixtures/cpipe.elf"
cp "$BB/busybox_unstripped" "$ROOT/kernel/fixtures/busybox.elf"
cp "$WORK/login.elf" "$ROOT/kernel/fixtures/login.elf"
cp "$WORK/LOGIN.DAT" "$ROOT/kernel/fixtures/login.dat"
sha256sum "$ROOT/kernel/fixtures/chello.elf" "$ROOT/kernel/fixtures/cpipe.elf" \
  "$ROOT/kernel/fixtures/busybox.elf" "$ROOT/kernel/fixtures/login.elf" "$ROOT/kernel/fixtures/login.dat"
