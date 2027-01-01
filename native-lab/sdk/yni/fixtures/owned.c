#include "provider.h"
#include <string.h>

int32_t echo(const uint8_t *p, uint64_t n, uint8_t *dst, uint64_t cap, uint64_t *out) {
    if (n > cap) return 2;
    if (n) memcpy(dst, p, (size_t)n);
    *out = n;
    return 0;
}

int32_t text(const uint8_t *p, uint64_t n, uint8_t *dst, uint64_t cap, uint64_t *out) {
    return echo(p, n, dst, cap, out);
}

int32_t probe(int64_t op, const uint8_t *s, uint64_t n, const uint8_t *b, uint64_t m,
              int64_t last, uint8_t *dst, uint64_t cap, uint64_t *out) {
    static unsigned calls;
    ++calls;
    dst[0] = 255;
    if (last != -7) return 1;
    switch (op) {
        case 0: return echo(s, n, dst, cap, out);
        case 1: return echo(b, m, dst, cap, out);
        case 2: *out = cap + 1; return 0;
        case 3: return 0;
        case 4: *out = 1; return 1;
        case 5: *out = 1; return -8;
        case 6: dst[0] = (uint8_t)calls; *out = 1; return 0;
        default: return 2;
    }
}
