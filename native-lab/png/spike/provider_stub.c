/* SPIKE ONLY (PNG-01 B5 gate): coherent stub provider, no libpng.
   Proves Yom wrapper mechanics through the real generator/archive
   pipeline. Deleted once the real provider lands. */
#define PNG_PROVIDER_IMPLEMENTATION
#include "provider.h"
#include <string.h>

int32_t package_png_dimensions(const uint8_t *src, uint64_t len,
                               uint8_t *dst, uint64_t cap,
                               uint64_t *written) {
    (void)src;
    (void)len;
    if (cap != 8) return 2;
    dst[0] = 44;  /* 300 little-endian */
    dst[1] = 1;
    dst[2] = 0;
    dst[3] = 0;
    dst[4] = 1;   /* height 1 */
    dst[5] = 0;
    dst[6] = 0;
    dst[7] = 0;
    *written = 8;
    return 0;
}

int32_t package_png_decode(const uint8_t *src, uint64_t len,
                           uint8_t *dst, uint64_t cap,
                           uint64_t *written) {
    (void)src;
    (void)len;
    if (cap < 1200) return 2;
    for (uint64_t i = 0; i < 1200; i++)
        dst[i] = (uint8_t)(i % 251);
    *written = 1200;
    return 0;
}

int32_t package_png_encode(const uint8_t *src, uint64_t len,
                           int64_t width, int64_t height,
                           uint8_t *dst, uint64_t cap,
                           uint64_t *written) {
    if (width != 300 || height != 1 || len != 1200) return 1;
    if (cap < len) return 2;
    memcpy(dst, src, (size_t)len);
    *written = len;
    return 0;
}
