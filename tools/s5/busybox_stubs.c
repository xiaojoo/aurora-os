#include <stddef.h>
#include <stdlib.h>

__attribute__((weak)) int rand(void)
{
    static unsigned state = 1;
    state = state * 1103515245u + 12345u;
    return (int)(state & 0x7fffffff);
}

__attribute__((weak)) void srand(unsigned seed) { (void)seed; }

__attribute__((weak)) int __sigsetjmp(void *env, int save_mask)
{
    (void)env; (void)save_mask;
    return 0;
}

__attribute__((weak)) void __longjmp(void *env, int value)
{
    (void)env; (void)value;
    for (;;) { }
}

__attribute__((weak)) int __signbitl(long double value) { (void)value; return 0; }
__attribute__((weak)) int __fpclassifyl(long double value) { (void)value; return 0; }
__attribute__((weak)) long double frexpl(long double value, int *exponent)
{
    if (exponent) *exponent = 0;
    return value;
}
