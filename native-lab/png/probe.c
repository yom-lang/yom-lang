#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef int32_t buffer_op(const uint8_t *, uint64_t, uint8_t *, uint64_t,
                          uint64_t *);
typedef int32_t encode_op(const uint8_t *, uint64_t, int64_t, int64_t,
                          uint8_t *, uint64_t, uint64_t *);
extern buffer_op yni3_png_v1_decode;
extern buffer_op yni3_png_v1_dimensions;
extern encode_op yni3_png_v1_encode;

#define OUT_CAP (16 * 1024 * 1024)
static uint8_t input[48 * 1024 * 1024];
static uint8_t second_input[48 * 1024 * 1024];
static uint8_t output[OUT_CAP];
static uint8_t pixels[4096];

static uint64_t slurp(const char *path, uint8_t *buffer, uint64_t cap) {
    FILE *file = fopen(path, "rb");
    size_t n;
    if (!file)
        return UINT64_MAX;
    n = fread(buffer, 1, (size_t)cap, file);
    if (ferror(file) || !feof(file)) {
        fclose(file);
        return UINT64_MAX;
    }
    if (fclose(file) != 0)
        return UINT64_MAX;
    return (uint64_t)n;
}

static int dump(const char *path, const uint8_t *buffer, uint64_t len) {
    FILE *file = fopen(path, "wb");
    if (!file)
        return 90;
    if (len && fwrite(buffer, 1, (size_t)len, file) != len)
        return 91;
    return fclose(file) == 0 ? 0 : 92;
}

/* One call through the generated adapter, checking the failure
   sentinel protocol exactly like the zlib probe. */
static int32_t call_buffer(buffer_op *call, const uint8_t *src,
                           uint64_t len, uint64_t cap,
                           uint64_t *written_out) {
    uint64_t written = UINT64_MAX;
    int32_t rc = call(src, len, output, cap, &written);
    if (rc != 0) {
        if (written != UINT64_MAX)
            return 94;
        return rc;
    }
    if (written > cap)
        return 95;
    *written_out = written;
    return 0;
}

/* Usage:
     probe decode     <in.png> <out>
     probe dimensions <in.png> <out>
     probe encode     <pixels> <out.png> <width> <height>
     probe stress     <valid.png> <corrupt.png> <pixels-2x1.rgba>
   Exit status is the YNI status on expected failures (1/2/3). */
int main(int argc, char **argv) {
    uint64_t written = 0;
    int32_t rc;

    if (argc < 4)
        return 10;

    /* Adapter width guard (fixture 40): a length above INT64_MAX is
       rejected with status 2 before the provider can read anything,
       and the written sentinel stays untouched. */
    {
        uint64_t sentinel = UINT64_MAX;
        rc = yni3_png_v1_decode(output, UINT64_MAX, output,
                                sizeof output, &sentinel);
        if (rc != 2 || sentinel != UINT64_MAX)
            return 11;
    }

    if (strcmp(argv[1], "stress") == 0) {
        /* Fixture 39: 200 iterations of success/error calls in one
           process, for the ASan/LSan leak check in check.py. The
           pixel file is the 2x1 RGBA input for encode. */
        uint64_t n1, n2, n3;
        int i;
        if (argc != 5)
            return 13;
        n1 = slurp(argv[2], input, sizeof input);
        n2 = slurp(argv[3], second_input, sizeof second_input);
        n3 = slurp(argv[4], pixels, sizeof pixels);
        if (n1 == UINT64_MAX || n2 == UINT64_MAX || n3 == UINT64_MAX)
            return 14;
        for (i = 0; i < 200; i++) {
            uint64_t w = 0;
            int32_t erc;
            if (call_buffer(yni3_png_v1_decode, input, n1,
                            sizeof output, &w) != 0)
                return 15;
            if (call_buffer(yni3_png_v1_decode, second_input, n2,
                            sizeof output, &w) != 1)
                return 16;
            w = UINT64_MAX;
            erc = yni3_png_v1_encode(pixels, n3, 2, 1, output,
                                     sizeof output, &w);
            if (erc != 0 || w == UINT64_MAX)
                return 17;
        }
        return 0;
    }

    {
        uint64_t n = slurp(argv[2], input, sizeof input);
        if (n == UINT64_MAX)
            return 20;
        if (strcmp(argv[1], "decode") == 0) {
            if (argc != 4)
                return 21;
            rc = call_buffer(yni3_png_v1_decode, input, n,
                             sizeof output, &written);
            if (rc != 0)
                return rc;
            return dump(argv[3], output, written);
        }
        if (strcmp(argv[1], "dimensions") == 0) {
            if (argc != 4)
                return 22;
            rc = call_buffer(yni3_png_v1_dimensions, input, n, 8,
                             &written);
            if (rc != 0)
                return rc;
            return dump(argv[3], output, written);
        }
        if (strcmp(argv[1], "encode") == 0) {
            uint64_t ew = UINT64_MAX;
            int64_t w, h;
            if (argc != 6)
                return 23;
            w = strtoll(argv[4], NULL, 10);
            h = strtoll(argv[5], NULL, 10);
            rc = yni3_png_v1_encode(input, n, w, h, output,
                                    sizeof output, &ew);
            if (rc != 0) {
                if (ew != UINT64_MAX)
                    return 24;
                return rc;
            }
            if (ew > sizeof output)
                return 25;
            return dump(argv[3], output, ew);
        }
        return 26;
    }
}
