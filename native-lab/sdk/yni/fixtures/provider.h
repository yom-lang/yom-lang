#include <stdint.h>
int32_t offset(const uint8_t *, uint64_t, int64_t *);
int32_t mix(int64_t, const uint8_t *, uint64_t, int64_t, const uint8_t *, uint64_t, int64_t *);
int32_t status(int64_t, int64_t *);
int32_t out(int64_t, int64_t *);
