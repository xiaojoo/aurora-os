#include <limits.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#define ARENA_BYTES (128u * 1024u)
#define ALIGN_BYTES 16u

typedef struct Block Block;
struct Block {
    size_t capacity;
    size_t offset;
    Block *next;
    int used;
};

static _Alignas(ALIGN_BYTES) unsigned char arena[ARENA_BYTES];
static Block *head;

static size_t align_up(size_t n, size_t align)
{
    return (n + align - 1) & ~(align - 1);
}

static Block *block_of(void *ptr, size_t *offset)
{
    Block *b = (Block *)((unsigned char *)ptr - sizeof(Block));
    *offset = b->offset;
    return b;
}

static void init_arena(void)
{
    if (head) return;
    head = (Block *)arena;
    head->capacity = ARENA_BYTES - sizeof(Block);
    head->offset = 0;
    head->next = NULL;
    head->used = 0;
}

static void split_block(Block *b, size_t need)
{
    if (b->capacity < need + sizeof(Block) + ALIGN_BYTES) return;
    Block *next = (Block *)((unsigned char *)(b + 1) + need);
    next->capacity = b->capacity - need - sizeof(Block);
    next->offset = 0;
    next->next = b->next;
    next->used = 0;
    b->next = next;
    b->capacity = need;
}

void *malloc(size_t size)
{
    if (size == 0) size = 1;
    if (size > ARENA_BYTES - sizeof(Block) - ALIGN_BYTES) return NULL;
    init_arena();
    size_t need = align_up(size, ALIGN_BYTES);
    for (Block *b = head; b; b = b->next) {
        if (!b->used && b->capacity >= need) {
            split_block(b, need);
            b->used = 1;
            b->offset = 0;
            return b + 1;
        }
    }
    return NULL;
}

void free(void *ptr)
{
    if (!ptr) return;
    size_t offset;
    Block *b = block_of(ptr, &offset);
    (void)offset;
    b->used = 0;
    for (Block *it = head; it; it = it->next) {
        if (!it->used && it->next && !it->next->used &&
            (unsigned char *)(it + 1) + it->capacity == (unsigned char *)it->next) {
            it->capacity += sizeof(Block) + it->next->capacity;
            it->next = it->next->next;
        }
    }
}

void *calloc(size_t count, size_t size)
{
    if (size && count > SIZE_MAX / size) return NULL;
    size_t total = count * size;
    void *p = malloc(total);
    if (p) memset(p, 0, total);
    return p;
}

void *realloc(void *ptr, size_t size)
{
    if (!ptr) return malloc(size);
    if (size == 0) {
        free(ptr);
        return NULL;
    }
    size_t offset;
    Block *b = block_of(ptr, &offset);
    if (b->capacity - offset >= size) return ptr;
    void *next = malloc(size);
    if (!next) return NULL;
    memcpy(next, ptr, b->capacity - offset);
    free(ptr);
    return next;
}

void *reallocarray(void *ptr, size_t count, size_t size)
{
    if (size && count > SIZE_MAX / size) return NULL;
    return realloc(ptr, count * size);
}

void *memalign(size_t align, size_t size)
{
    if (align == 0 || (align & (align - 1)) != 0 || align > ARENA_BYTES) return NULL;
    if (align < ALIGN_BYTES) align = ALIGN_BYTES;
    if (size == 0) size = 1;
    size_t need = align_up(size, ALIGN_BYTES);
    if (need > ARENA_BYTES - sizeof(Block) - align) return NULL;
    init_arena();
    for (Block *b = head; b; b = b->next) {
        if (b->used || b->capacity < need + sizeof(Block)) continue;
        uintptr_t raw = (uintptr_t)(b + 1);
        uintptr_t aligned = align_up(raw, align);
        size_t offset = aligned - raw;
        if (b->capacity < offset + need) continue;
        if (offset) {
            Block *aligned_block = (Block *)aligned;
            size_t remaining = b->capacity - offset;
            aligned_block->capacity = remaining;
            aligned_block->offset = offset;
            aligned_block->next = b->next;
            aligned_block->used = 0;
            b->capacity = offset - sizeof(Block);
            b->next = aligned_block;
            b = aligned_block;
        }
        split_block(b, need);
        b->used = 1;
        b->offset = offset;
        return (unsigned char *)(b + 1) + offset;
    }
    return NULL;
}

int posix_memalign(void **out, size_t align, size_t size)
{
    if (align < sizeof(void *) || (align & (align - 1)) != 0) return 22;
    void *p = memalign(align, size);
    if (!p) return 12;
    *out = p;
    return 0;
}

void *aligned_alloc(size_t align, size_t size)
{
    return memalign(align, size);
}

size_t malloc_usable_size(void *ptr)
{
    if (!ptr) return 0;
    size_t offset;
    Block *b = block_of(ptr, &offset);
    return b->capacity - offset;
}
