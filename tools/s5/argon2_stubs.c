#include "encoding.h"

int encode_string(char *dst, size_t dst_len, argon2_context *ctx, argon2_type type)
{
    (void)dst; (void)dst_len; (void)ctx; (void)type;
    return ARGON2_ENCODING_FAIL;
}

int decode_string(argon2_context *ctx, const char *str, argon2_type type)
{
    (void)ctx; (void)str; (void)type;
    return ARGON2_DECODING_FAIL;
}

size_t b64len(uint32_t len) { (void)len; return 0; }
size_t numlen(uint32_t num) { (void)num; return 0; }
