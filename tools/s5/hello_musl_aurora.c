/* Real musl CRT/libc caller. This file deliberately defines no syscall,
 * startup, write, or exit symbol; all of them must come from the ported musl. */
#include <unistd.h>

static const char message[] = "hello from real musl 1.2.5 via Aurora int 0x80\n";

int main(void)
{
    ssize_t written = write(1, message, sizeof(message) - 1);
    return written == (ssize_t)(sizeof(message) - 1) ? 0 : 111;
}
