#include "argon2.h"
#include <stdint.h>
#include <stdio.h>
#include <string.h>

int main(void)
{
    static const uint8_t salt[16] = {2,2,2,2,2,2,2,2,2,2,2,2,2,2,2,2};
    static const char password[] = "correct horse battery staple";
    uint8_t hash[32];
    argon2_context ctx;
    memset(&ctx, 0, sizeof(ctx));
    ctx.out = hash; ctx.outlen = sizeof(hash);
    ctx.pwd = (uint8_t *)password; ctx.pwdlen = sizeof(password) - 1;
    ctx.salt = (uint8_t *)salt; ctx.saltlen = sizeof(salt);
    ctx.t_cost = 3; ctx.m_cost = 32; ctx.lanes = 1; ctx.threads = 1;
    ctx.version = ARGON2_VERSION_13;
    int rc = argon2_ctx(&ctx, Argon2_id);
    if (rc != ARGON2_OK) return 1;
    FILE *f = fopen("LOGIN.DAT", "wb");
    if (!f) return 2;
    if (fwrite(salt, 1, sizeof(salt), f) != sizeof(salt)) return 3;
    if (fwrite(hash, 1, sizeof(hash), f) != sizeof(hash)) return 4;
    return fclose(f) != 0;
}
