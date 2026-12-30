#include <stddef.h>

#include "bytecount.h"

/*
 * C provider for NI-01. Exports yom_bytecount_v1_count, or only
 * yom_bytecount_v2_count when built with -DNI01_V2_ONLY=1 for the
 * negative-link fixture. Never dereferences data, never reads *out,
 * and retains neither pointer. Null output is checked first.
 */
#ifdef NI01_V2_ONLY
#define NI01_COUNT_FN yom_bytecount_v2_count
#else
#define NI01_COUNT_FN yom_bytecount_v1_count
#endif

int32_t NI01_COUNT_FN(const uint8_t *data, uint64_t len, uint64_t *out)
{
    if (out == NULL) {
        return 1;
    }
    if (data == NULL && len != 0) {
        return 1;
    }
    *out = len;
    return 0;
}
