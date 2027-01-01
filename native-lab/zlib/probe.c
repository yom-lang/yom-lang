#include <stdint.h>
#include <stdio.h>
#include <string.h>

typedef int32_t operation(const uint8_t *, uint64_t, uint8_t *, uint64_t, uint64_t *);
extern operation yni3_zlib_v1_compress;
extern operation yni3_zlib_v1_decompress;

int main(int argc, char **argv) {
    static uint8_t input[131072], output[65536];
    if (argc != 2) return 10;
    operation *call = strcmp(argv[1], "compress") == 0
        ? yni3_zlib_v1_compress : yni3_zlib_v1_decompress;
    uint64_t written = UINT64_MAX;
    if (call(input, UINT64_C(4294967296), output, sizeof output, &written) != 2
        || written != UINT64_MAX) return 11;
    FILE *file = fopen("input.bin", "rb");
    if (!file) return 12;
    size_t n = fread(input, 1, sizeof input, file);
    if (!feof(file) || ferror(file) || fclose(file)) return 13;
    int32_t rc = call(input, n, output, sizeof output, &written);
    if (rc) return written == UINT64_MAX ? rc : 14;
    if (written > sizeof output) return 15;
    file = fopen("output.bin", "wb");
    if (!file || fwrite(output, 1, (size_t)written, file) != written || fclose(file)) return 16;
    return 0;
}
