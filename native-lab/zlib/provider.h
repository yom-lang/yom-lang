#ifndef YOM_ZLIB_PROVIDER_H
#define YOM_ZLIB_PROVIDER_H
#include <stdint.h>

int32_t package_zlib_compress(const uint8_t *, uint64_t, uint8_t *, uint64_t, uint64_t *);
int32_t package_zlib_decompress(const uint8_t *, uint64_t, uint8_t *, uint64_t, uint64_t *);

/* Only the generated adapter needs these local spellings. */
#ifndef ZLIB_PROVIDER_IMPLEMENTATION
#define compress package_zlib_compress
#define decompress package_zlib_decompress
#endif
#endif
