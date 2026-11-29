#define _POSIX_C_SOURCE 200809L
#include "argon2.h"
#include <fcntl.h>
#include <stdint.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#define MEM_BYTES (32u * 1024u)
static _Alignas(64) uint8_t argon_mem[MEM_BYTES];
static int used;

static int alloc_cb(uint8_t **memory, size_t bytes)
{
    if (used || bytes > sizeof(argon_mem)) return -1;
    *memory = argon_mem;
    used = 1;
    return 0;
}

static void free_cb(uint8_t *memory, size_t bytes)
{
    (void)memory;
    (void)bytes;
    used = 0;
}

static int verify(const uint8_t salt[16], const uint8_t expected[32], const char *pwd, size_t pwdlen)
{
    uint8_t actual[32];
    argon2_context ctx;
    memset(&ctx, 0, sizeof(ctx));
    memset(actual, 0, sizeof(actual));
    ctx.out = actual;
    ctx.outlen = sizeof(actual);
    ctx.pwd = (uint8_t *)pwd;
    ctx.pwdlen = (uint32_t)pwdlen;
    ctx.salt = (uint8_t *)salt;
    ctx.saltlen = 16;
    ctx.t_cost = 3;
    ctx.m_cost = 32;
    ctx.lanes = 1;
    ctx.threads = 1;
    ctx.version = ARGON2_VERSION_13;
    ctx.allocate_cbk = alloc_cb;
    ctx.free_cbk = free_cb;
    if (argon2_ctx(&ctx, Argon2_id) != ARGON2_OK) return -1;
    uint8_t diff = 0;
    for (size_t i = 0; i < sizeof(actual); i++) diff |= actual[i] ^ expected[i];
    memset(actual, 0, sizeof(actual));
    return diff == 0;
}

static void pause_ms(long ms)
{
    (void)ms;
    for (volatile long i = 0; i < 200000; i++) { }
}

static int read_password(char *buf, size_t cap)
{
    size_t n = 0;
    while (n + 1 < cap) {
        char c;
        ssize_t k = read(0, &c, 1);
        if (k < 0) return -1;
        if (k == 0) {
            pause_ms(1);
            continue;
        }
        if (c == '\n') break;
        if (c != '\r') buf[n++] = c;
    }
    buf[n] = 0;
    return (int)n;
}

static void put_num(size_t n)
{
    char b[20];
    size_t i = sizeof(b);
    do {
        b[--i] = (char)('0' + n % 10);
        n /= 10;
    } while (n);
    (void)write(1, b + i, sizeof(b) - i);
}

int main(void)
{
    uint8_t record[48];
    int fd = open("/LOGIN.DAT", O_RDONLY);
    if (fd < 0) return 10;
    size_t got = 0;
    while (got < sizeof(record)) {
        ssize_t k = read(fd, record + got, sizeof(record) - got);
        if (k <= 0) return 11;
        got += (size_t)k;
    }
    close(fd);
    size_t ok = 0, bad = 0;
    for (int phase = 0; phase < 2; phase++) {
        const char prompt0[] = "login: ready phase=0\n";
        const char prompt1[] = "login: ready phase=1\n";
        (void)write(1, phase ? prompt1 : prompt0, phase ? sizeof(prompt1) - 1 : sizeof(prompt0) - 1);
        char pwd[65];
        int n = read_password(pwd, sizeof(pwd));
        if (n < 0) return 12;
        int rc = verify(record, record + 16, pwd, (size_t)n);
        memset(pwd, 0, sizeof(pwd));
        if (rc < 0) return 13;
        if (rc) ok++; else bad++;
    }
    const char tail[] = "\nlogin: ok=";
    (void)write(1, tail, sizeof(tail) - 1);
    put_num(ok);
    const char mid[] = " bad=";
    (void)write(1, mid, sizeof(mid) - 1);
    put_num(bad);
    (void)write(1, "\n", 1);
    memset(record, 0, sizeof(record));
    return ok == 1 && bad == 1 ? 0 : 14;
}
