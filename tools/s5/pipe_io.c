#include <string.h>
#include <unistd.h>

int main(int argc, char **argv)
{
    static const char out[5] = {'P', 'I', 'P', 'E', '\n'};
    char in[5];
    size_t n = 0;
    if (argc < 1) return 90;
    if (strcmp(argv[0], "/CPIPEW.ELF") == 0) {
        return write(1, out, sizeof(out)) == 5 ? 0 : 91;
    }
    if (strcmp(argv[0], "/CPIPER.ELF") == 0) {
        while (n < sizeof(in)) {
            ssize_t k = read(0, in + n, sizeof(in) - n);
            if (k < 0) return 92;
            if (k == 0) break;
            n += (size_t)k;
        }
        return n == sizeof(in) && write(1, in, sizeof(in)) == 5 ? 0 : 93;
    }
    return 94;
}
