#include "provider.h"

static int64_t calls;

int32_t offset(const uint8_t *p, uint64_t n, int64_t *value) {
    ++calls;
    if (!p) return 1;
    if (!n) return 2;
    *value = n == 3 && p[1] == 0 && p[2] == 'b' ? 42 : -7;
    return 0;
}

int32_t mix(int64_t a, const uint8_t *p, uint64_t n, int64_t b,
            const uint8_t *q, uint64_t m, int64_t *value) {
    ++calls;
    if (!p || !q || a != -4 || b != 6 || n != 5 || m != 2) return 1;
    *value = 34;
    return 0;
}

int32_t status(int64_t x, int64_t *value) {
    ++calls;
    *value = 99; /* Deliberately dirty the private slot on failure. */
    return x == 0 ? 3 : (int32_t)x;
}

int32_t out(int64_t x, int64_t *value) {
    if (x != 0) return 1;
    *value = calls;
    return 0;
}
