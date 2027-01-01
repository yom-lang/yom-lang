#ifndef YOM_PNG_PROVIDER_H
#define YOM_PNG_PROVIDER_H
#include <stdint.h>

int32_t package_png_decode(const uint8_t *, uint64_t, uint8_t *, uint64_t, uint64_t *);
int32_t package_png_dimensions(const uint8_t *, uint64_t, uint8_t *, uint64_t, uint64_t *);
int32_t package_png_encode(const uint8_t *, uint64_t, int64_t, int64_t, uint8_t *, uint64_t, uint64_t *);

/* Only the generated adapter needs these local spellings. */
#ifndef PNG_PROVIDER_IMPLEMENTATION
#define decode package_png_decode
#define dimensions package_png_dimensions
#define encode package_png_encode
#endif
#endif
